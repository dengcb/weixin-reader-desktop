use encoding_rs::GB18030;
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const HISTORY_VERSION: u64 = 1;
const MAX_PROTOCOL_ENTRY_SIZE: u64 = 128 * 1024 * 1024;
const MAX_TXT_FILE_SIZE: u64 = 256 * 1024 * 1024;
const MAX_MOBI_FILE_SIZE: u64 = 128 * 1024 * 1024;
const MAX_PDF_FILE_SIZE: u64 = 128 * 1024 * 1024;
const MAX_EPUB_ENTRIES: usize = 20_000;
const MAX_EPUB_TOTAL_SIZE: u64 = 2 * 1024 * 1024 * 1024;
const LOCAL_READER_HTML: &[u8] = include_bytes!("../../src/windows/local-reader.html");
const LOCAL_READER_JS: &[u8] = include_bytes!("../../src/scripts/local_reader.js");
const LOCAL_READER_BOOTSTRAP_JS: &[u8] =
    include_bytes!("../../src/scripts/local_reader_bootstrap.js");
const LOCAL_READER_CSS: &[u8] = include_bytes!("../../src/windows/local-reader.css");
const FOLIATE_LICENSE: &[u8] = include_bytes!("../../third-party/foliate-js/LICENSE");
const THIRD_PARTY_NOTICES: &[u8] = include_bytes!("../../THIRD-PARTY-NOTICES.md");

static LOCAL_BOOKS_LOCK: Mutex<()> = Mutex::new(());
// 启动恢复时书已丢失：窗口就绪后弹确认框，避免 toast 在长文案下被截断。
static STARTUP_MISSING_BOOK: Mutex<Option<(String, String)>> = Mutex::new(None);
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
// macOS 冷启动时 Opened 事件可能先于主窗口 setup 到达，先暂存路径列表（支持一次打开多本）。
static PENDING_OPEN_BOOKS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LocalBookFormat {
    Txt,
    Epub,
    Mobi,
    Pdf,
}

impl LocalBookFormat {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Epub => "epub",
            Self::Mobi => "mobi",
            Self::Pdf => "pdf",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalBookRecord {
    pub book_id: String,
    pub path: PathBuf,
    pub format: LocalBookFormat,
    pub title: String,
    /// 首次重命名前的原始书名：改名直接覆盖 title（全 App 显示统一生效），
    /// 原名留存于此供「恢复默认」还原；None = 从未改过名。
    #[serde(default)]
    pub original_title: Option<String>,
    pub file_size: u64,
    pub modified_at: u64,
    pub last_opened_at: u64,
    #[serde(default)]
    pub fixed_layout: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalBookPublic {
    pub book_id: String,
    pub format: LocalBookFormat,
    pub title: String,
    pub file_size: u64,
    pub modified_at: u64,
    pub last_opened_at: u64,
    pub fixed_layout: bool,
}

/// 书架页条目：最近图书记录 + 该书进度摘要（书架展示「最后阅读时间 · 大概百分比」）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalBookShelfItem {
    #[serde(flatten)]
    pub book: LocalBookRecord,
    /// 进度文件缺失或无有效数据时为 None。
    pub progress: Option<LocalBookProgressInfo>,
    /// 有自定义书名或自定义封面（书架右键菜单据此显示「恢复默认」）。
    pub customized: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalBookProgressInfo {
    pub fraction: f64,
}

/// 读取单本书的进度摘要（书架无上限，逐文件小 JSON；开销随书架线性增长，
/// 几百本内可忽略）。只取大概章节比例，不追求精确（用户拍板：有个百分之多少即可）。
fn book_progress_summary<R: Runtime>(
    app: &AppHandle<R>,
    book_id: &str,
) -> Option<LocalBookProgressInfo> {
    let path = progress_dir(app).ok()?.join(format!("{book_id}.json"));
    let value = read_progress(&path).ok()??;
    let fraction = value
        .get("bookFraction")
        .and_then(Value::as_f64)
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    (fraction > 0.0).then_some(LocalBookProgressInfo { fraction })
}

impl From<&LocalBookRecord> for LocalBookPublic {
    fn from(value: &LocalBookRecord) -> Self {
        Self {
            book_id: value.book_id.clone(),
            format: value.format.clone(),
            title: value.title.clone(),
            file_size: value.file_size,
            modified_at: value.modified_at,
            last_opened_at: value.last_opened_at,
            fixed_layout: value.fixed_layout,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LocalBooksDocument {
    version: u64,
    books: Vec<LocalBookRecord>,
}

impl Default for LocalBooksDocument {
    fn default() -> Self {
        Self {
            version: HISTORY_VERSION,
            books: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct EpubEntryInfo {
    name: String,
    size: u64,
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn modified_millis(metadata: &fs::Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|value| value.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn config_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map_err(|error| format!("无法定位应用配置目录：{error}"))
}

fn history_path<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    Ok(config_dir(app)?.join("local-books.json"))
}

fn progress_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    Ok(config_dir(app)?.join("local-reading-progress"))
}

fn cache_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    Ok(config_dir(app)?.join("local-book-cache"))
}

pub(crate) fn validate_book_id(book_id: &str) -> Result<(), String> {
    if book_id.len() != 64 || !book_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("无效的本地图书 ID".to_string());
    }
    Ok(())
}

fn replace_file(source: &Path, target: &Path) -> Result<(), String> {
    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(source, target).map_err(|error| format!("无法替换本地图书数据：{error}"))
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let mut source_wide: Vec<u16> = source.as_os_str().encode_wide().collect();
        source_wide.push(0);
        let mut target_wide: Vec<u16> = target.as_os_str().encode_wide().collect();
        target_wide.push(0);
        let result = unsafe {
            MoveFileExW(
                source_wide.as_ptr(),
                target_wide.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if result == 0 {
            Err(format!(
                "无法替换本地图书数据：{}",
                std::io::Error::last_os_error()
            ))
        } else {
            Ok(())
        }
    }
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let parent = path.parent().ok_or("本地图书数据路径无父目录")?;
    fs::create_dir_all(parent).map_err(|error| format!("无法创建配置目录：{error}"))?;
    let sequence = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".local-books.{}.{}.tmp",
        std::process::id(),
        sequence
    ));
    let result: Result<(), String> = (|| {
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)
            .map_err(|error| format!("无法创建临时数据文件：{error}"))?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, value)
            .map_err(|error| format!("无法序列化本地图书数据：{error}"))?;
        writer
            .flush()
            .map_err(|error| format!("无法刷新本地图书数据：{error}"))?;
        writer
            .get_ref()
            .sync_all()
            .map_err(|error| format!("无法同步本地图书数据：{error}"))?;
        drop(writer);
        replace_file(&temporary, path)?;
        #[cfg(unix)]
        File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|error| format!("无法同步配置目录：{error}"))?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// 只有文件不存在或内容无效才视为空书架。文件暂时读不出来（被占用、无权限）
/// 必须报错：调用方随后会整份写回，当成空书架会清空用户的全部图书。
fn read_document(path: &Path) -> Result<LocalBooksDocument, String> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(LocalBooksDocument::default())
        }
        Err(error) => return Err(format!("无法读取本地书架：{error}")),
    };
    Ok(serde_json::from_slice(&bytes)
        .ok()
        .filter(|document: &LocalBooksDocument| document.version == HISTORY_VERSION)
        .unwrap_or_default())
}

fn with_document<R: Runtime, T>(
    app: &AppHandle<R>,
    operation: impl FnOnce(&mut LocalBooksDocument) -> Result<(T, bool), String>,
) -> Result<T, String> {
    let _guard = LOCAL_BOOKS_LOCK
        .lock()
        .map_err(|_| "本地图书仓储锁已损坏".to_string())?;
    let path = history_path(app)?;
    let mut document = read_document(&path)?;
    let (result, changed) = operation(&mut document)?;
    if changed {
        sort_recent(&mut document);
        atomic_write_json(&path, &document)?;
    }
    Ok(result)
}

/// 书架排序：最近阅读在前。书架与历史已分离——书架无上限、不驱逐，
/// 只有显式移除（remove_local_books / forget_book）才会下架并清理数据。
fn sort_recent(document: &mut LocalBooksDocument) {
    document
        .books
        .sort_by_key(|book| std::cmp::Reverse(book.last_opened_at));
}

pub fn list_recent<R: Runtime>(app: &AppHandle<R>) -> Vec<LocalBookRecord> {
    with_document(app, |document| Ok((document.books.clone(), false))).unwrap_or_default()
}

fn remove_book_data<R: Runtime>(app: &AppHandle<R>, book_id: &str) {
    if let Ok(progress) = progress_dir(app) {
        let _ = fs::remove_file(progress.join(format!("{book_id}.json")));
    }
    crate::local_covers::remove_cover(app, book_id);
    if let Ok(cache_root) = cache_dir(app) {
        remove_book_cache(&cache_root, book_id);
    }
}

fn pdf_text_cache_path(cache_root: &Path, book_id: &str) -> PathBuf {
    cache_root.join(format!("pdf-{book_id}.txt"))
}

fn remove_book_cache(cache_root: &Path, book_id: &str) {
    let _ = fs::remove_dir_all(cache_root.join(book_id));
    let pdf_text = pdf_text_cache_path(cache_root, book_id);
    let _ = fs::remove_file(pdf_text.with_extension("txt.part"));
    let _ = fs::remove_file(pdf_text);
}

fn find_record<R: Runtime>(app: &AppHandle<R>, book_id: &str) -> Result<LocalBookRecord, String> {
    let _guard = LOCAL_BOOKS_LOCK
        .lock()
        .map_err(|_| "本地图书仓储锁已损坏".to_string())?;
    find_record_locked(app, book_id)
}

/// 只校验文件是否仍在，不清理历史记录：文件缺失时由用户决定是否移除，
/// 避免启动恢复或后台请求把记录静默删掉。
fn find_record_locked<R: Runtime>(
    app: &AppHandle<R>,
    book_id: &str,
) -> Result<LocalBookRecord, String> {
    validate_book_id(book_id)?;
    let document = read_document(&history_path(app)?)?;
    let mut record = document
        .books
        .iter()
        .find(|book| book.book_id == book_id)
        .cloned()
        .ok_or_else(|| "本地图书记录不存在".to_string())?;
    match fs::metadata(&record.path) {
        Ok(metadata) if metadata.is_file() => {
            // 同一路径的文件可能在导入后被替换；MOBI 按 file_size 分段读取，
            // 沿用导入时的大小会截断或越界。
            record.file_size = metadata.len();
            record.modified_at = modified_millis(&metadata);
            Ok(record)
        }
        Ok(_) => Err("本地图书路径不是文件".to_string()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("MISSING:{}", record.title))
        }
        Err(error) => Err(format!("无法读取《{}》：{error}", record.title)),
    }
}

fn forget_record_from_document(document: &mut LocalBooksDocument, book_id: &str) -> bool {
    let before = document.books.len();
    document.books.retain(|book| book.book_id != book_id);
    before != document.books.len()
}

fn forget_book<R: Runtime>(app: &AppHandle<R>, book_id: &str) -> Result<(), String> {
    validate_book_id(book_id)?;
    let removed = with_document(app, |document| {
        let removed = forget_record_from_document(document, book_id);
        Ok((removed, removed))
    })?;
    if removed {
        remove_book_data(app, book_id);
    }
    Ok(())
}

pub(crate) fn read_zip_text(archive: &mut zip::ZipArchive<File>, name: &str) -> Result<String, String> {
    let mut entry = archive
        .by_name(name)
        .map_err(|error| format!("EPUB 缺少 {name}：{error}"))?;
    let mut text = String::new();
    entry
        .read_to_string(&mut text)
        .map_err(|error| format!("无法读取 EPUB 条目 {name}：{error}"))?;
    Ok(text)
}

pub(crate) fn resolve_epub_href(opf_path: &str, href: &str) -> Result<String, String> {
    let without_fragment = href.split_once('#').map_or(href, |(path, _)| path);
    let href = without_fragment
        .split_once('?')
        .map_or(without_fragment, |(path, _)| path);
    let decoded = percent_decode_str(href)
        .decode_utf8()
        .map_err(|_| "EPUB manifest 含有无效 URL 编码".to_string())?;
    if decoded.is_empty() || decoded.contains('\0') || decoded.contains('\\') {
        return Err("EPUB manifest 含有无效资源路径".to_string());
    }
    if decoded
        .split('/')
        .next()
        .is_some_and(|first| first.contains(':'))
    {
        return Err("EPUB spine 不支持外部资源".to_string());
    }
    let mut parts = opf_path
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    parts.pop();
    for part in decoded.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err("EPUB manifest 资源越过归档根目录".to_string());
                }
            }
            value => parts.push(value),
        }
    }
    let resolved = parts.join("/");
    validate_epub_entry_name(&resolved)?;
    Ok(resolved)
}

/// Parse the XML documents embedded in an EPUB package.
///
/// A large number of otherwise valid EPUB XHTML files contain the standard
/// `<!DOCTYPE ...>` declaration. `roxmltree::Document::parse` rejects every
/// DTD by default, which made those books fail during our preflight even
/// though the reader itself can render them. Allowing the declaration keeps
/// the XML well-formedness check while `roxmltree` still does not fetch
/// external resources and keeps its entity-expansion loop protections.
pub(crate) fn parse_epub_xml(markup: &str) -> Result<roxmltree::Document<'_>, roxmltree::Error> {
    roxmltree::Document::parse_with_options(
        markup,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..roxmltree::ParsingOptions::default()
        },
    )
}

/// 预检只做廉价的结构校验（存在、非空、媒体类型受支持）。spine 文件不做严格
/// XML 解析：万节书的逐文件解析是每次打开的秒级开销，且 `&nbsp;` 等 HTML 实体
/// 在严格 XML 下非法，会错杀 Apple Books 等阅读器都能打开的书；渲染层
/// foliate-js 对解析失败的 XHTML 自动回退 HTML 模式，单文件损坏只降级该节。
fn validate_spine_entry(
    archive: &mut zip::ZipArchive<File>,
    path: &str,
    media_type: &str,
) -> Result<(), String> {
    let entry = archive
        .by_name(path)
        .map_err(|_| format!("EPUB spine 资源不存在：{path}"))?;
    if entry.is_dir() || entry.size() == 0 {
        return Err(format!("EPUB spine 资源为空：{path}"));
    }
    let supported = media_type == "application/xhtml+xml"
        || media_type == "text/html"
        || media_type == "image/svg+xml"
        || media_type.starts_with("image/");
    if !supported {
        return Err(format!("EPUB spine 使用不支持的媒体类型：{media_type}"));
    }
    Ok(())
}

fn parse_epub(path: &Path) -> Result<(String, bool), String> {
    log::info!(target: "local-books", "epub_parse_start");
    let result = parse_epub_inner(path);
    if let Err(error) = &result {
        log::warn!(target: "local-books", "epub_parse_failed error={error}");
        log::warn!(target: "frontend", "[LocalBooks] epub_parse_failed error={error}");
    } else {
        log::info!(target: "local-books", "epub_parse_succeeded");
    }
    result
}

fn parse_epub_inner(path: &Path) -> Result<(String, bool), String> {
    let file = File::open(path).map_err(|error| format!("无法打开 EPUB：{error}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|error| format!("EPUB 文件损坏：{error}"))?;
    validate_archive_bounds(&mut archive)?;
    let container = read_zip_text(&mut archive, "META-INF/container.xml")?;
    let container_doc =
        parse_epub_xml(&container).map_err(|error| format!("EPUB container.xml 无效：{error}"))?;
    let rootfile = container_doc
        .descendants()
        .find(|node| node.tag_name().name() == "rootfile")
        .ok_or("EPUB 未声明 package document")?;
    if rootfile
        .attribute("media-type")
        .is_some_and(|value| value != "application/oebps-package+xml")
    {
        return Err("EPUB package document 类型无效".to_string());
    }
    let opf_path = rootfile
        .attribute("full-path")
        .ok_or("EPUB 未声明 package document")?
        .to_string();
    validate_epub_entry_name(&opf_path)?;
    let opf = read_zip_text(&mut archive, &opf_path)?;
    let opf_doc =
        parse_epub_xml(&opf).map_err(|error| format!("EPUB package document 无效：{error}"))?;
    let title = opf_doc
        .descendants()
        .find(|node| node.is_element() && node.tag_name().name() == "title")
        .and_then(|node| node.text())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_default()
        .to_string();
    let fixed_layout = opf_doc.descendants().any(|node| {
        node.is_element()
            && node.tag_name().name() == "meta"
            && ((node.attribute("property") == Some("rendition:layout")
                && node
                    .text()
                    .is_some_and(|value| value.trim() == "pre-paginated"))
                || (node.attribute("name") == Some("fixed-layout")
                    && node.attribute("content") == Some("true")))
    });
    let manifest = opf_doc
        .descendants()
        .filter(|node| node.is_element() && node.tag_name().name() == "item")
        .filter_map(|node| {
            // manifest 可以合法列出远程音视频、字体等资源；条目是否可用只在
            // spine 真正引用它时才影响能否打开。
            let id = node.attribute("id")?;
            let item = (|| {
                let href = node
                    .attribute("href")
                    .ok_or("EPUB manifest item 缺少 href")?;
                let media_type = node
                    .attribute("media-type")
                    .ok_or("EPUB manifest item 缺少 media-type")?;
                Ok::<_, String>((resolve_epub_href(&opf_path, href)?, media_type.to_string()))
            })();
            Some((id.to_string(), item))
        })
        .collect::<HashMap<_, _>>();
    let spine = opf_doc
        .descendants()
        .filter(|node| {
            node.is_element()
                && node.tag_name().name() == "itemref"
                && node.attribute("linear") != Some("no")
        })
        .map(|node| {
            node.attribute("idref")
                .map(str::to_string)
                .ok_or_else(|| "EPUB spine itemref 缺少 idref".to_string())
        })
        .collect::<Result<Vec<_>, _>>()?;
    if spine.is_empty() {
        return Err("EPUB 没有可阅读的 spine 内容".to_string());
    }
    for idref in spine {
        let (entry_path, media_type) = manifest
            .get(&idref)
            .ok_or_else(|| format!("EPUB spine 引用了不存在的 manifest item：{idref}"))?
            .as_ref()
            .map_err(Clone::clone)?;
        validate_spine_entry(&mut archive, entry_path, media_type)?;
    }
    if let Ok(encryption) = read_zip_text(&mut archive, "META-INF/encryption.xml") {
        let allowed = [
            "http://www.idpf.org/2008/embedding",
            "http://ns.adobe.com/pdf/enc#RC",
        ];
        let encryption_doc = parse_epub_xml(&encryption)
            .map_err(|error| format!("EPUB encryption.xml 无效：{error}"))?;
        let methods = encryption_doc
            .descendants()
            .filter(|node| node.is_element() && node.tag_name().name() == "EncryptionMethod")
            .collect::<Vec<_>>();
        let unsupported = methods.is_empty()
            || methods.iter().any(|node| {
                node.attribute("Algorithm")
                    .is_none_or(|algorithm| !allowed.contains(&algorithm))
            });
        if unsupported {
            return Err("暂不支持受 DRM 保护的 EPUB".to_string());
        }
    }
    Ok((title, fixed_layout))
}

fn be_u16(bytes: &[u8]) -> Option<u16> {
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

fn be_u32(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

/// MOBI 导入只读取文件头部：校验 PDB/MOBI 魔数、拒绝 DRM、抽取书名；
/// 章节解析全部留给前端 mobi.js（与 EPUB 的 Rust 预解析职责对齐）。
fn parse_mobi(path: &Path) -> Result<String, String> {
    let result = parse_mobi_inner(path);
    if let Err(error) = &result {
        log::warn!(target: "local-books", "mobi_parse_failed error={error}");
        log::warn!(target: "frontend", "[LocalBooks] mobi_parse_failed error={error}");
    } else {
        log::info!(target: "local-books", "mobi_parse_succeeded");
    }
    result
}

fn parse_mobi_inner(path: &Path) -> Result<String, String> {
    const MOBI_HEAD_LIMIT: u64 = 64 * 1024;
    let mut file = File::open(path).map_err(|error| format!("无法打开 MOBI：{error}"))?;
    let file_len = file.metadata().map_err(|error| format!("无法读取 MOBI 文件信息：{error}"))?.len();
    let mut pdb = vec![0u8; 78];
    file.read_exact(&mut pdb)
        .map_err(|error| format!("MOBI 文件损坏：{error}"))?;
    if &pdb[60..68] != b"BOOKMOBI" {
        return Err("不是有效的 MOBI/AZW3 文件".to_string());
    }
    let num_records = usize::from(be_u16(&pdb[76..78]).unwrap_or(0));
    if num_records == 0 {
        return Err("MOBI 文件损坏：没有数据记录".to_string());
    }
    let mut offsets = vec![0u8; num_records * 8];
    file.read_exact(&mut offsets)
        .map_err(|error| format!("MOBI 文件损坏：{error}"))?;
    let record0_offset = u64::from(be_u32(&offsets[0..4]).unwrap_or(0));
    let record_end = if num_records > 1 {
        u64::from(be_u32(&offsets[8..12]).unwrap_or(0))
    } else {
        file_len
    };
    if record0_offset >= record_end || record_end > file_len {
        return Err("MOBI 文件损坏：记录表无效".to_string());
    }
    // 记录 0 = PalmDOC/MOBI 头 + EXTH + 内嵌标题，极端情况可超过一页；
    // 只读头部窗口，越界字段一律走书名回退而不是报错。
    let head_len = (record_end - record0_offset).min(MOBI_HEAD_LIMIT) as usize;
    file.seek(SeekFrom::Start(record0_offset))
        .map_err(|error| format!("无法读取 MOBI：{error}"))?;
    let mut record0 = vec![0u8; head_len];
    file.read_exact(&mut record0)
        .map_err(|error| format!("MOBI 文件损坏：{error}"))?;
    if record0.len() < 100 || &record0[16..20] != b"MOBI" {
        return Err("不是有效的 MOBI/AZW3 文件".to_string());
    }
    let encryption = be_u16(&record0[12..14]).unwrap_or(0);
    if encryption != 0 {
        return Err("暂不支持受 DRM 保护的 MOBI/AZW3".to_string());
    }
    // 书名：优先 MOBI 头内嵌标题（titleOffset 相对记录 0 起点），
    // 其次 PDB 头名称（前 32 字节 NUL 结尾），都没有则空串由调用方回退文件名。
    let decode = |bytes: &[u8]| -> String {
        let trimmed = bytes.split(|byte| *byte == 0).next().unwrap_or(bytes);
        if be_u32(&record0[28..32]) == Some(65001) {
            String::from_utf8_lossy(trimmed).trim().to_string()
        } else {
            encoding_rs::WINDOWS_1252.decode(trimmed).0.trim().to_string()
        }
    };
    let title_offset = be_u32(&record0[84..88]).unwrap_or(0) as usize;
    let title_length = be_u32(&record0[88..92]).unwrap_or(0) as usize;
    let title = record0
        .get(title_offset..title_offset.saturating_add(title_length))
        .map(decode)
        .unwrap_or_default();
    if !title.is_empty() {
        return Ok(title);
    }
    Ok(decode(&pdb[0..32]))
}

/// CJK 部首补充区（U+2E80..=U+2EFF）无 Unicode 兼容分解的简化部首 →
/// 统一表意文字显式映射（名称对照 Unicode NamesList，如 ⻓ C-SIMPLIFIED
/// LONG → 长）。繁体形态部首（⻑⻒⻇ 等）不映射：应用面向简体中文，
/// 且这些字形独立成字时几乎不出现。
fn radical_supplement_char(c: char) -> Option<char> {
    Some(match c {
        '\u{2E9F}' => '母', // ⺟
        '\u{2EB0}' => '纟', // ⺰
        '\u{2EC5}' => '见', // ⻅
        '\u{2EC6}' => '角', // ⻆
        '\u{2EC8}' => '讠', // ⻈
        '\u{2EC9}' => '贝', // ⻉
        '\u{2ECC}' => '辶', // ⻌
        '\u{2ED0}' => '钅', // ⻐
        '\u{2ED3}' => '长', // ⻓
        '\u{2ED4}' => '门', // ⻔
        '\u{2ED9}' => '韦', // ⻙
        '\u{2EDA}' => '页', // ⻚
        '\u{2EDB}' => '风', // ⻛
        '\u{2EDC}' => '飞', // ⻜
        '\u{2EE0}' => '饣', // ⻠
        '\u{2EE2}' => '马', // ⻢
        '\u{2EE5}' => '鱼', // ⻥
        '\u{2EE6}' => '鸟', // ⻦
        '\u{2EE7}' => '卤', // ⻧
        '\u{2EE8}' => '麦', // ⻨
        '\u{2EE9}' => '黄', // ⻩
        '\u{2EEA}' => '黾', // ⻪
        '\u{2EEC}' => '齐', // ⻬
        '\u{2EEE}' => '齿', // ⻮
        '\u{2EF0}' => '龙', // ⻰
        '\u{2EF3}' => '龟', // ⻳
        _ => return None,
    })
}

/// 打印管线（Chrome/Skia 等）常把与部首同形的汉字落在康熙部首区
/// （U+2F00..=U+2FD5，「⼀」而非「一」）或部首补充区（⻓⻔⻢等简化部
/// 首形）。字形无异但破坏「第X章」切分与全文搜索。康熙区逐字符 NFKC
/// 归一（该区 214 码位全部有兼容分解），补充区查显式映射表；NFKC 全局
/// 应用会把全角标点半角化，故绝不整串使用。
fn normalize_pdf_text(text: String) -> String {
    use unicode_normalization::UnicodeNormalization;
    text.chars()
        .map(|c| {
            if ('\u{2F00}'..='\u{2FD5}').contains(&c) {
                String::from(c).nfkc().collect::<String>()
            } else {
                radical_supplement_char(c).map(String::from).unwrap_or_else(|| c.to_string())
            }
        })
        .collect()
}

/// PDF 文本缓存：导入打开时提取一次，之后 /text 端点完全复用 TXT 阅读管线
/// （章节切分、进度、排版）。缓存以源文件 mtime 判定新鲜度。空文本（扫描
/// 版/纯图片）与加密文件给出友好错误；pdf-extract 对畸形文件可能 panic
/// （第三方解析器，不受我们控制），catch_unwind 兜底转成打开失败。
fn extract_pdf_text<R: Runtime>(
    app: &AppHandle<R>,
    record: &LocalBookRecord,
) -> Result<PathBuf, String> {
    let cache = pdf_text_cache_path(&cache_dir(app)?, &record.book_id);
    let cache_current = fs::metadata(&cache)
        .ok()
        .and_then(|meta| meta.modified().ok())
        .zip(fs::metadata(&record.path).ok().and_then(|meta| meta.modified().ok()))
        .is_some_and(|(cached_at, source_at)| cached_at >= source_at);
    if cache_current {
        return Ok(cache);
    }
    let started = std::time::Instant::now();
    let result = std::panic::catch_unwind(|| pdf_extract::extract_text_by_pages(&record.path));
    let pages = result
        .map_err(|_| "PDF 解析失败，文件可能已损坏或不受支持".to_string())?
        .map_err(|error| {
            log::warn!(target: "local-books", "pdf_extract_failed book_id={} error={error}", record.book_id);
            log::warn!(target: "frontend", "[LocalBooks] pdf_extract_failed book_id={} error={error}", record.book_id);
            if error.to_string().contains("assword") {
                "暂不支持带密码的 PDF".to_string()
            } else {
                format!("PDF 解析失败：{error}")
            }
        })?;
    let page_count = pages.len();
    let text = normalize_pdf_text(
        pages
            .into_iter()
            .map(|page| page.trim().to_string())
            .collect::<Vec<_>>()
            .join("\n\n"),
    );
    if text.trim().is_empty() {
        return Err("PDF 没有可提取的文字，可能是扫描版或纯图片 PDF".to_string());
    }
    let temporary = cache.with_extension("txt.part");
    // remove_local_books 会删除单书缓存目录，写入前先确保父目录存在
    if let Some(parent) = cache.parent() {
        fs::create_dir_all(parent).map_err(|error| format!("无法创建 PDF 缓存目录：{error}"))?;
    }
    fs::write(&temporary, &text).map_err(|error| format!("无法写入 PDF 文本缓存：{error}"))?;
    replace_file(&temporary, &cache)?;
    log::info!(
        target: "local-books",
        "pdf_extract_succeeded book_id={} pages={} chars={} elapsed_ms={}",
        record.book_id,
        page_count,
        text.len(),
        started.elapsed().as_millis()
    );
    Ok(cache)
}

pub fn decode_txt_bytes(bytes: &[u8]) -> Result<(String, &'static str), String> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8(bytes[3..].to_vec())
            .map(|text| (text, "UTF-8"))
            .map_err(|_| "TXT 的 UTF-8 BOM 后包含无效编码".to_string());
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        if !(bytes.len() - 2).is_multiple_of(2) {
            return Err("TXT 的 UTF-16LE 字节数无效".to_string());
        }
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]));
        return String::from_utf16(&units.collect::<Vec<_>>())
            .map(|text| (text, "UTF-16LE"))
            .map_err(|_| "TXT 包含无效 UTF-16LE 编码".to_string());
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        if !(bytes.len() - 2).is_multiple_of(2) {
            return Err("TXT 的 UTF-16BE 字节数无效".to_string());
        }
        let units = bytes[2..]
            .chunks_exact(2)
            .map(|chunk| u16::from_be_bytes([chunk[0], chunk[1]]));
        return String::from_utf16(&units.collect::<Vec<_>>())
            .map(|text| (text, "UTF-16BE"))
            .map_err(|_| "TXT 包含无效 UTF-16BE 编码".to_string());
    }
    if let Ok(text) = String::from_utf8(bytes.to_vec()) {
        if !text.contains('\0') {
            return Ok((text, "UTF-8"));
        }
    }
    if bytes.len() >= 4 && bytes.len().is_multiple_of(2) {
        let pairs = bytes.chunks_exact(2).collect::<Vec<_>>();
        let even_nuls = pairs.iter().filter(|pair| pair[0] == 0).count();
        let odd_nuls = pairs.iter().filter(|pair| pair[1] == 0).count();
        let threshold = pairs.len().max(1) / 3;
        if odd_nuls > threshold {
            let units = pairs
                .iter()
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>();
            if let Ok(text) = String::from_utf16(&units) {
                return Ok((text, "UTF-16LE"));
            }
        }
        if even_nuls > threshold {
            let units = pairs
                .iter()
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>();
            if let Ok(text) = String::from_utf16(&units) {
                return Ok((text, "UTF-16BE"));
            }
        }
        if let Some(decoded) = decode_utf16_without_bom(bytes) {
            return Ok(decoded);
        }
    }
    let (text, _, had_errors) = GB18030.decode(bytes);
    if had_errors {
        return Err("无法识别 TXT 编码（支持 UTF-8、UTF-16 和 GB18030）".to_string());
    }
    Ok((text.into_owned(), "GB18030"))
}

fn decode_utf16_without_bom(bytes: &[u8]) -> Option<(String, &'static str)> {
    let decode = |little_endian: bool| {
        let units = bytes
            .chunks_exact(2)
            .map(|pair| {
                if little_endian {
                    u16::from_le_bytes([pair[0], pair[1]])
                } else {
                    u16::from_be_bytes([pair[0], pair[1]])
                }
            })
            .collect::<Vec<_>>();
        String::from_utf16(&units).ok()
    };
    let mut candidates = [
        decode(true).map(|text| (text, "UTF-16LE")),
        decode(false).map(|text| (text, "UTF-16BE")),
    ]
    .into_iter()
    .flatten()
    .map(|candidate| {
        let score = utf16_text_score(&candidate.0);
        (candidate, score)
    })
    .collect::<Vec<_>>();
    candidates.sort_by_key(|(_, score)| std::cmp::Reverse(*score));
    let ((text, encoding), best_score) = candidates.first()?.clone();
    let character_count = text.chars().count() as i64;
    let runner_up = candidates
        .get(1)
        .map(|(_, score)| *score)
        .unwrap_or(i64::MIN);
    (character_count > 0
        && best_score >= character_count * 3
        && best_score.saturating_sub(runner_up) >= 2)
        .then_some((text, encoding))
}

fn utf16_text_score(text: &str) -> i64 {
    text.chars()
        .map(|character| match character {
            '\u{0009}' | '\u{000a}' | '\u{000d}' => 3,
            '\u{0020}'..='\u{007e}' => 3,
            '\u{3000}'..='\u{303f}' | '\u{ff01}'..='\u{ff65}' => 4,
            '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' => 4,
            value if value.is_control() => -12,
            '\u{e000}'..='\u{f8ff}' | '\u{fffe}' | '\u{ffff}' => -8,
            value if value.is_alphanumeric() => 1,
            _ => 0,
        })
        .sum()
}

fn ensure_txt_size(metadata: &fs::Metadata) -> Result<(), String> {
    if metadata.len() > MAX_TXT_FILE_SIZE {
        return Err(format!(
            "TXT 文件过大（最大支持 {} MB）",
            MAX_TXT_FILE_SIZE / 1024 / 1024
        ));
    }
    Ok(())
}

fn ensure_mobi_size(metadata: &fs::Metadata) -> Result<(), String> {
    if metadata.len() > MAX_MOBI_FILE_SIZE {
        return Err(format!(
            "MOBI 文件过大（最大支持 {} MB）",
            MAX_MOBI_FILE_SIZE / 1024 / 1024
        ));
    }
    Ok(())
}

// /file 区间读取的单次上限：mobi.js 按 PDB 记录/节取数，单段远小于此值；
// 上限只用于约束异常参数的内存占用。
const MOBI_RANGE_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// 解析 /file 的 ?start=&end= 区间（含头不含尾）。参数必须成对出现且合法；
/// 无 query 时返回 None 表示整本读取。
fn parse_mobi_byte_range(query: Option<&str>) -> Result<Option<(u64, u64)>, String> {
    let Some(query) = query else {
        return Ok(None);
    };
    let mut start = None;
    let mut end = None;
    for pair in query.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
            match key {
                "start" => start = value.parse::<u64>().ok(),
                "end" => end = value.parse::<u64>().ok(),
                _ => {}
            }
        }
    }
    match (start, end) {
        (None, None) => Ok(None),
        (Some(s), Some(e)) if s < e && e - s <= MOBI_RANGE_MAX_BYTES => Ok(Some((s, e))),
        _ => Err("MOBI 区间参数无效".to_string()),
    }
}

/// MOBI 文件按需读取：惰性 Blob 只按 mobi.js 的 slice 请求取字节，
/// 打开大书时不再整本读入内存。
fn read_mobi_bytes(record: &LocalBookRecord, query: Option<&str>) -> Result<Vec<u8>, String> {
    let metadata = fs::metadata(&record.path)
        .map_err(|error| format!("无法读取 MOBI 文件信息：{error}"))?;
    ensure_mobi_size(&metadata)?;
    let mut file = File::open(&record.path).map_err(|error| format!("无法读取 MOBI：{error}"))?;
    match parse_mobi_byte_range(query)? {
        Some((start, end)) => {
            if end > metadata.len() {
                return Err("MOBI 区间超出文件大小".to_string());
            }
            file.seek(SeekFrom::Start(start))
                .map_err(|error| format!("无法读取 MOBI：{error}"))?;
            let mut bytes = Vec::with_capacity((end - start) as usize);
            (&mut file)
                .take(end - start)
                .read_to_end(&mut bytes)
                .map_err(|error| format!("无法读取 MOBI：{error}"))?;
            Ok(bytes)
        }
        None => {
            let mut bytes = Vec::with_capacity(metadata.len() as usize);
            file.read_to_end(&mut bytes)
                .map_err(|error| format!("无法读取 MOBI：{error}"))?;
            Ok(bytes)
        }
    }
}

fn ensure_pdf_size(metadata: &fs::Metadata) -> Result<(), String> {
    if metadata.len() > MAX_PDF_FILE_SIZE {
        return Err(format!(
            "PDF 文件过大（最大支持 {} MB）",
            MAX_PDF_FILE_SIZE / 1024 / 1024
        ));
    }
    Ok(())
}

/// PDF 只读文件头魔数做轻校验；文本提取（可能秒级）延迟到打开流程，
/// 结果落缓存后经 /text 端点完全复用 TXT 阅读管线。
fn pdf_magic_valid(path: &Path) -> Result<(), String> {
    let mut magic = [0u8; 5];
    let mut file = File::open(path).map_err(|error| format!("无法打开 PDF：{error}"))?;
    file.read_exact(&mut magic)
        .map_err(|error| format!("PDF 文件损坏：{error}"))?;
    if &magic != b"%PDF-" {
        return Err("不是有效的 PDF 文件".to_string());
    }
    Ok(())
}

fn inspect_path(path: &Path) -> Result<LocalBookRecord, String> {
    let canonical = path
        .canonicalize()
        .map_err(|error| format!("无法读取所选文件：{error}"))?;
    let metadata =
        fs::metadata(&canonical).map_err(|error| format!("无法读取文件信息：{error}"))?;
    if !metadata.is_file() {
        return Err("所选路径不是文件".to_string());
    }
    let extension = canonical
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .ok_or("只支持 TXT、EPUB、MOBI/AZW3、PDF 文件")?;
    log::info!(
        target: "local-books",
        "inspect_start format={} size={}",
        extension,
        metadata.len()
    );
    log::info!(
        target: "frontend",
        "[LocalBooks] inspect_start format={} size={}",
        extension,
        metadata.len()
    );
    let fallback_title = canonical
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("未命名图书")
        .trim()
        .to_string();
    let (format, parsed_title, fixed_layout) = match extension.as_str() {
        "txt" => {
            ensure_txt_size(&metadata)?;
            let bytes = fs::read(&canonical).map_err(|error| format!("无法读取 TXT：{error}"))?;
            let _ = decode_txt_bytes(&bytes)?;
            (LocalBookFormat::Txt, fallback_title.clone(), false)
        }
        "epub" => {
            let (title, fixed_layout) = parse_epub(&canonical)?;
            (
                LocalBookFormat::Epub,
                if title.is_empty() {
                    fallback_title.clone()
                } else {
                    title
                },
                fixed_layout,
            )
        }
        "mobi" | "azw3" => {
            ensure_mobi_size(&metadata)?;
            let title = parse_mobi(&canonical)?;
            (
                LocalBookFormat::Mobi,
                if title.is_empty() {
                    fallback_title.clone()
                } else {
                    title
                },
                false,
            )
        }
        // PDF 导入只做轻校验；秒级文本提取延迟到打开流程（extract_pdf_text）
        "pdf" => {
            ensure_pdf_size(&metadata)?;
            pdf_magic_valid(&canonical)?;
            (LocalBookFormat::Pdf, fallback_title.clone(), false)
        }
        _ => return Err("只支持 TXT、EPUB、MOBI/AZW3、PDF 文件".to_string()),
    };
    let path_key = canonical.to_string_lossy();
    let digest = Sha256::digest(path_key.as_bytes());
    let book_id = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let record = LocalBookRecord {
        book_id,
        path: canonical,
        format,
        title: parsed_title,
        original_title: None,
        file_size: metadata.len(),
        modified_at: modified_millis(&metadata),
        last_opened_at: now_millis(),
        fixed_layout,
    };
    log::info!(
        target: "local-books",
        "inspect_succeeded book_id={} format={} fixed_layout={}",
        record.book_id,
        extension,
        record.fixed_layout
    );
    log::info!(
        target: "frontend",
        "[LocalBooks] inspect_succeeded book_id={} format={} fixed_layout={}",
        record.book_id,
        extension,
        record.fixed_layout
    );
    Ok(record)
}

fn upsert_records<R: Runtime>(
    app: &AppHandle<R>,
    records: Vec<LocalBookRecord>,
) -> Result<(), String> {
    if records.is_empty() {
        return Ok(());
    }
    with_document(app, |document| {
        for mut record in records {
            // 重复导入已自定义书名的书籍时保留用户修改的名称。
            if let Some(existing) = document
                .books
                .iter()
                .find(|book| book.book_id == record.book_id)
            {
                if existing.original_title.is_some() {
                    record.title = existing.title.clone();
                    record.original_title = existing.original_title.clone();
                }
            }
            document.books.retain(|book| book.book_id != record.book_id);
            document.books.push(record);
        }
        Ok(((), true))
    })
}

fn upsert_record<R: Runtime>(app: &AppHandle<R>, record: LocalBookRecord) -> Result<(), String> {
    upsert_records(app, vec![record])
}

#[cfg(target_os = "windows")]
pub fn local_reader_url(book_id: &str) -> tauri::Url {
    format!("http://atreader.localhost/local-reader?book={book_id}")
        .parse()
        .expect("valid local reader URL")
}

#[cfg(not(target_os = "windows"))]
pub fn local_reader_url(book_id: &str) -> tauri::Url {
    format!("atreader://localhost/local-reader?book={book_id}")
        .parse()
        .expect("valid local reader URL")
}

pub fn is_local_reader_url(url: &tauri::Url) -> bool {
    #[cfg(target_os = "windows")]
    let origin_matches = url.scheme() == "http"
        && url.host_str() == Some("atreader.localhost")
        && url.port().is_none();
    #[cfg(not(target_os = "windows"))]
    let origin_matches =
        url.scheme() == "atreader" && url.host_str() == Some("localhost") && url.port().is_none();
    origin_matches
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/local-reader"
}

pub fn book_id_from_url(url: &tauri::Url) -> Option<String> {
    if !is_local_reader_url(url) {
        return None;
    }
    url.query_pairs()
        .find(|(key, _)| key == "book")
        .map(|(_, value)| value.into_owned())
        .filter(|book_id| validate_book_id(book_id).is_ok())
}

pub fn current_book_id<R: Runtime>(app: &AppHandle<R>) -> Option<String> {
    app.get_webview_window("main")
        .and_then(|window| window.url().ok())
        .and_then(|url| book_id_from_url(&url))
}

pub fn resolve_saved_local_url<R: Runtime>(
    app: &AppHandle<R>,
    settings: &Value,
) -> Option<tauri::Url> {
    let remember_page = settings
        .get("global")
        .and_then(|global| global.get("lastPage"))
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !remember_page {
        return None;
    }
    let url = settings
        .get("sites")
        .and_then(|sites| sites.get("local"))
        .and_then(|site| site.get("lastReaderUrl"))
        .and_then(Value::as_str)
        .and_then(|value| value.parse::<tauri::Url>().ok())?;
    let book_id = book_id_from_url(&url)?;
    match find_record(app, &book_id) {
        Ok(_) => Some(local_reader_url(&book_id)),
        Err(error) => {
            // 与 navigate_away_after_local_history_clear 同步清理：书已丢时
            // 残留的 lastReaderUrl 会让后续回退链把过期地址当在线站点。
            let _ = crate::settings::update_setting(
                app,
                "sites.local.lastReaderUrl",
                serde_json::Value::Null,
            );
            if let Some(title) = error.strip_prefix("MISSING:") {
                if let Ok(mut pending) = STARTUP_MISSING_BOOK.lock() {
                    *pending = Some((book_id, title.to_string()));
                }
            }
            None
        }
    }
}

fn missing_notice(error: &str) -> Option<String> {
    error
        .strip_prefix("MISSING:")
        .map(|title| format!("找不到《{title}》"))
}

pub fn take_startup_missing_book() -> Option<(String, String)> {
    STARTUP_MISSING_BOOK.lock().ok()?.take()
}

/// 菜单打开或启动恢复最近图书但文件已丢失：先征询用户，确认后才删除历史记录。
pub(crate) fn prompt_remove_missing_book<R: Runtime>(
    app: &AppHandle<R>,
    book_id: &str,
    title: &str,
) {
    use tauri_plugin_dialog::{MessageDialogButtons, MessageDialogKind};

    let app_handle = app.clone();
    let book_id = book_id.to_string();
    let book_title = title.to_string();
    let message = format!(
        "找不到《{title}》。\n\n文件可能已被删除或移动到其他位置。是否将它从「最近打开」中移除？"
    );
    app.dialog()
        .message(message)
        .title("图书文件已丢失")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "删除记录".to_string(),
            "保留".to_string(),
        ))
        .kind(MessageDialogKind::Warning)
        .show(move |confirmed| {
            if !confirmed {
                log::info!(target: "frontend", "[LocalBooks] recent_open_missing_kept book_id={book_id}");
                return;
            }
            match forget_book(&app_handle, &book_id) {
                Ok(()) => {
                    log::info!(target: "frontend", "[LocalBooks] recent_open_missing_removed book_id={book_id}");
                    crate::commands::refresh_app_menu(&app_handle);
                }
                Err(error) => {
                    log::warn!(
                        target: "frontend",
                        "[LocalBooks] recent_open_missing_remove_failed book_id={} error={}",
                        book_id,
                        error
                    );
                    app_handle
                        .dialog()
                        .message(format!("无法删除《{book_title}》的阅读记录：\n{error}"))
                        .title("删除失败")
                        .kind(MessageDialogKind::Error)
                        .show(|_| {});
                }
            }
        });
}

fn ensure_default_settings<R: Runtime>(app: &AppHandle<R>) {
    let settings =
        crate::settings::read_settings(app).unwrap_or_else(|_| crate::settings::default_settings());
    let site = settings.get("sites").and_then(|sites| sites.get("local"));
    if site.is_none() {
        // 整子树一次写入：逐键写会触发 11 轮「读文件→写文件→fsync→广播」，
        // 是首次打开本地图书的可感卡顿点（2026-11 审计 R-P2-4）。
        let _ = crate::settings::update_setting(
            app,
            "sites.local",
            json!({
                "zoom": 1.0,
                "readerWide": false,
                "hideToolbar": false,
                "hideNavbar": false,
            }),
        );
    }
    let config = settings
        .get("pluginConfigs")
        .and_then(|configs| configs.get("local"));
    if config.is_none() {
        let _ = crate::settings::update_setting(
            app,
            "pluginConfigs.local",
            json!({
                "columnMode": "double",
                "theme": "light",
                "fontFamily": "system-ui, -apple-system, PingFang SC, Microsoft YaHei, sans-serif",
                "fontSize": 28,
                "lineHeight": 1.8,
                "paragraphSpacing": 1,
                "pagePaddingX": 20,
            }),
        );
    }
}

fn navigate_record<R: Runtime>(app: &AppHandle<R>, record: &LocalBookRecord) -> Result<(), String> {
    log::info!(
        target: "frontend",
        "[LocalBooks] navigation_start book_id={} format={}",
        record.book_id,
        record.format.as_str()
    );
    ensure_default_settings(app);
    let url = local_reader_url(&record.book_id);
    crate::settings::update_setting(app, "global.lastSiteId", json!("local"))?;
    crate::settings::update_setting(app, "sites.local.lastReaderUrl", json!(url.as_str()))?;
    let window = app.get_webview_window("main").ok_or("主阅读窗口不存在")?;
    // 窗底先换成本地纸色：commit 到首绘之间不露异色帧（含双击/拖拽/文件关联入口）。
    let _ = window.set_background_color(Some(crate::menu::local_paper_color_for_url(app, &url)));
    crate::menu::prime_local_look(app, &url);
    let (theme, paper) = crate::menu::local_look(app, &url);
    let (tb, nb) = crate::menu::local_bars_hidden(app);
    let nav_url = crate::menu::with_local_look(&url, theme, &paper, tb, nb);
    // 本地缩放由 PageLoadEvent::Started（本地阅读页 commit）按 URL 统一应用，
    // 避免离开高缩放在线站时旧页面在导航提交前闪缩。
    window
        .navigate(nav_url)
        .map_err(|error| format!("无法打开本地图书：{error}"))?;
    Ok(())
}

pub fn open_book_by_id<R: Runtime>(app: &AppHandle<R>, book_id: &str) -> Result<(), String> {
    log::info!(target: "frontend", "[LocalBooks] recent_open_start book_id={book_id}");
    match find_record(app, book_id) {
        Ok(mut record) => {
            log::info!(
                target: "frontend",
                "[LocalBooks] recent_open_found book_id={} format={}",
                record.book_id,
                record.format.as_str()
            );
            record.last_opened_at = now_millis();
            upsert_record(app, record.clone())?;
            navigate_record(app, &record)?;
            crate::commands::refresh_app_menu(app);
            Ok(())
        }
        Err(error) if error.starts_with("MISSING:") => {
            let title = error.strip_prefix("MISSING:").unwrap_or_default();
            log::warn!(target: "frontend", "[LocalBooks] recent_open_missing book_id={book_id}");
            prompt_remove_missing_book(app, book_id, title);
            Ok(())
        }
        Err(error) => {
            log::warn!(
                target: "frontend",
                "[LocalBooks] recent_open_failed book_id={} error={}",
                book_id,
                error
            );
            Err(error)
        }
    }
}

/// 校验单本图书文件并构建入架记录（PDF 同步提取文本缓存，确保上架即保证可读）。
fn import_book_record<R: Runtime>(
    app: &AppHandle<R>,
    path: &Path,
) -> Result<LocalBookRecord, String> {
    let record = inspect_path(path)?;
    // PDF 的文本提取（秒级）在导入流程执行并落缓存；纯扫描版或加密文件在此拒绝
    if record.format == LocalBookFormat::Pdf {
        extract_pdf_text(app, &record)?;
    }
    Ok(record)
}

/// 校验并导入一本书，随后把主窗口导航到本地阅读页。
/// 文件选择框、窗口拖拽、系统文件关联等入口共用。
pub fn open_book_from_path<R: Runtime>(app: &AppHandle<R>, path: &Path) -> Result<(), String> {
    let record = import_book_record(app, path)?;
    log::info!(target: "local-books", "history_upsert_start");
    log::info!(target: "frontend", "[LocalBooks] history_upsert_start");
    upsert_record(app, record.clone())?;
    log::info!(
        target: "local-books",
        "history_upsert_succeeded book_id={}",
        record.book_id
    );
    log::info!(
        target: "frontend",
        "[LocalBooks] history_upsert_succeeded book_id={}",
        record.book_id
    );
    navigate_record(app, &record)?;
    log::info!(
        target: "local-books",
        "navigation_succeeded book_id={}",
        record.book_id
    );
    log::info!(
        target: "frontend",
        "[LocalBooks] navigation_succeeded book_id={}",
        record.book_id
    );
    crate::commands::refresh_app_menu(app);
    Ok(())
}

#[derive(Debug, Default, PartialEq, Eq)]
struct BatchImportSummary {
    imported: usize,
    failures: Vec<(String, String)>,
}

fn path_display_name(path: &Path) -> String {
    path.file_name()
        .and_then(|value| value.to_str())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

/// 批量校验并上架多本本地图书（按 book_id 去重，一次持锁落盘）。
/// 不因单本损坏/DRM 加密中断整批，失败项收集在 `failures` 中统一反馈。
fn import_books_batch<R: Runtime>(app: &AppHandle<R>, paths: &[PathBuf]) -> BatchImportSummary {
    let mut summary = BatchImportSummary::default();
    let mut seen_ids = HashSet::new();
    let mut records = Vec::new();
    for path in paths {
        match import_book_record(app, path) {
            Ok(record) => {
                if seen_ids.insert(record.book_id.clone()) {
                    records.push(record);
                }
            }
            Err(error) => {
                log::warn!(
                    target: "local-books",
                    "batch_import_item_failed path={} error={error}",
                    path.display()
                );
                summary
                    .failures
                    .push((path_display_name(path), local_error_toast(&error)));
            }
        }
    }
    if records.is_empty() {
        return summary;
    }
    // 书架按 last_opened_at 降序展示：给先选中的书更高时间戳，保持批量导入顺序。
    let base = now_millis();
    let total = records.len() as u64;
    for (index, record) in records.iter_mut().enumerate() {
        record.last_opened_at = base.saturating_add(total.saturating_sub(index as u64));
    }
    let count = records.len();
    match upsert_records(app, records) {
        Ok(()) => {
            summary.imported = count;
            log::info!(
                target: "local-books",
                "batch_import_succeeded imported={} failed={}",
                summary.imported,
                summary.failures.len()
            );
            log::info!(
                target: "frontend",
                "[LocalBooks] batch_import_succeeded imported={} failed={}",
                summary.imported,
                summary.failures.len()
            );
        }
        Err(error) => {
            log::warn!(target: "local-books", "batch_import_save_failed error={error}");
            summary
                .failures
                .push(("本地书架存储".to_string(), local_error_toast(&error)));
        }
    }
    summary
}

fn format_batch_import_failure_message(imported: usize, failures: &[(String, String)]) -> String {
    const MAX_LISTED: usize = 5;
    let mut lines = Vec::new();
    if imported > 0 {
        lines.push(format!(
            "已成功导入 {imported} 本图书，以下 {} 本未能导入：",
            failures.len()
        ));
    } else {
        lines.push(format!("以下 {} 本图书未能导入：", failures.len()));
    }
    for (name, reason) in failures.iter().take(MAX_LISTED) {
        lines.push(format!("• {name}：{reason}"));
    }
    if failures.len() > MAX_LISTED {
        lines.push(format!(
            "……以及其余 {} 本文件",
            failures.len() - MAX_LISTED
        ));
    }
    lines.join("\n")
}

fn notify_batch_import_failures<R: Runtime>(
    app: &AppHandle<R>,
    imported: usize,
    failures: &[(String, String)],
) {
    use tauri_plugin_dialog::MessageDialogKind;

    if failures.is_empty() {
        return;
    }
    let title = if imported > 0 {
        "部分本地图书导入失败"
    } else {
        "无法导入本地图书"
    };
    app.dialog()
        .message(format_batch_import_failure_message(imported, failures))
        .title(title)
        .kind(MessageDialogKind::Error)
        .show(|_| {});
}

fn navigate_to_local_shelf<R: Runtime>(app: &AppHandle<R>, imported: usize) -> Result<(), String> {
    ensure_default_settings(app);
    let mut url = crate::local_shelf_page_url();
    if imported > 0 {
        url.set_query(Some(&format!("imported={imported}")));
    }
    crate::settings::update_setting(app, "global.lastSiteId", json!("local"))?;
    crate::settings::update_setting(app, "sites.local.lastReaderUrl", Value::Null)?;
    crate::menu::disable_reader_menu_items(app);
    let window = app.get_webview_window("main").ok_or("主阅读窗口不存在")?;
    let _ = window.set_theme(None);
    let _ = window.set_background_color(Some(crate::menu::local_paper_color_for_url(app, &url)));
    crate::menu::prime_local_look(app, &url);
    window
        .navigate(url)
        .map_err(|error| format!("无法打开本地书架：{error}"))?;
    Ok(())
}

/// 统一多本图书打开/导入入口（文件选择框、拖拽、文件关联共用）：
/// - 单本：直接导入并进入阅读正文页（保持原有阅读流）；
/// - 多本：批量上架全部有效图书；当前已在本地书架则原地刷新并提示，
///   否则自动切到本地书架页展示刚上架的图书，失败项统一汇总提示。
pub fn open_books_from_paths<R: Runtime>(app: &AppHandle<R>, paths: &[PathBuf]) {
    if paths.is_empty() {
        return;
    }
    if paths.len() == 1 {
        if let Err(error) = open_book_from_path(app, &paths[0]) {
            notify_open_failure(app, &error);
        }
        return;
    }
    let summary = import_books_batch(app, paths);
    if summary.imported > 0 {
        crate::commands::refresh_app_menu(app);
        crate::local_covers::start_backfill(app);
        let on_local_shelf = app
            .get_webview_window("main")
            .and_then(|window| window.url().ok())
            .is_some_and(|url| crate::is_local_shelf_url(&url));
        if on_local_shelf {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.emit(
                    "local-books-updated",
                    json!({
                        "imported": summary.imported,
                        "failed": summary.failures.len(),
                    }),
                );
            }
        } else if let Err(error) = navigate_to_local_shelf(app, summary.imported) {
            log::warn!(target: "local-books", "navigate_to_local_shelf_failed error={error}");
        }
    }
    notify_batch_import_failures(app, summary.imported, &summary.failures);
}

/// 打开失败时弹出原生错误框：错误文案较长，注入层的 200px toast 会被截断。
pub fn notify_open_failure<R: Runtime>(app: &AppHandle<R>, error: &str) {
    use tauri_plugin_dialog::MessageDialogKind;

    log::warn!(target: "local-books", "open_book_failed error={error}");
    log::warn!(target: "frontend", "[LocalBooks] open_book_failed error={error}");
    app.dialog()
        .message(local_error_toast(error))
        .title("无法打开本地图书")
        .kind(MessageDialogKind::Error)
        .show(|_| {});
}

pub fn open_dialog<R: Runtime>(app: &AppHandle<R>) {
    log::info!(target: "frontend", "[LocalBooks] open_dialog_start");
    let app = app.clone();
    app.dialog()
        .file()
        .add_filter("本地图书", &["txt", "epub", "mobi", "azw3", "pdf"])
        .set_title("打开本地图书")
        .pick_files(move |selected| {
            let Some(selected) = selected else {
                log::info!(target: "local-books", "open_dialog_cancelled");
                log::info!(target: "frontend", "[LocalBooks] open_dialog_cancelled");
                return;
            };
            let paths: Vec<PathBuf> = selected
                .into_iter()
                .filter_map(|file| file.into_path().ok())
                .collect();
            if paths.is_empty() {
                log::warn!(target: "local-books", "open_dialog_path_conversion_failed");
                log::warn!(target: "frontend", "[LocalBooks] open_dialog_path_conversion_failed");
                return;
            }
            open_books_from_paths(&app, &paths);
        });
}

/// 路径扩展名是否为支持的本地图书格式（TXT / EPUB / MOBI/AZW3 / PDF，大小写不敏感）。
pub fn is_book_path(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("txt")
                || extension.eq_ignore_ascii_case("epub")
                || extension.eq_ignore_ascii_case("mobi")
                || extension.eq_ignore_ascii_case("azw3")
                || extension.eq_ignore_ascii_case("pdf")
        })
}

/// 与 plugin_installer::path_from_argument 同构：从命令行参数解析本地图书路径。
fn book_path_from_argument(argument: &str, cwd: &Path) -> Option<PathBuf> {
    let value = argument.trim();
    let raw = if value.starts_with("file://") {
        tauri::Url::parse(value).ok()?.to_file_path().ok()?
    } else {
        PathBuf::from(value)
    };
    let path = if raw.is_absolute() {
        raw
    } else {
        cwd.join(raw)
    };
    is_book_path(&path).then_some(path)
}

fn collect_book_paths_from_arguments(arguments: &[String], cwd: &Path) -> Vec<PathBuf> {
    arguments
        .iter()
        .filter_map(|argument| book_path_from_argument(argument, cwd))
        .collect()
}

/// macOS RunEvent::Opened 入口：双击关联的 EPUB 或拖多本书到 Dock 图标时接收文件 URL。
#[cfg(target_os = "macos")]
pub fn handle_opened_urls<R: Runtime>(app: &AppHandle<R>, urls: &[tauri::Url]) {
    let paths: Vec<PathBuf> = urls
        .iter()
        .filter_map(|url| {
            (url.scheme() == "file")
                .then(|| url.to_file_path().ok())
                .flatten()
                .filter(|path| is_book_path(path))
        })
        .collect();
    if paths.is_empty() {
        return;
    }
    open_books_when_main_ready(app, paths);
}

/// Windows/Linux 单实例回调与冷启动参数入口（支持一次传入多本图书路径）。
pub fn handle_external_arguments<R: Runtime>(app: &AppHandle<R>, arguments: &[String], cwd: &Path) {
    let paths = collect_book_paths_from_arguments(arguments, cwd);
    if paths.is_empty() {
        return;
    }
    open_books_when_main_ready(app, paths);
}

fn open_books_when_main_ready<R: Runtime>(app: &AppHandle<R>, paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    if app.get_webview_window("main").is_none() {
        if let Ok(mut pending) = PENDING_OPEN_BOOKS.lock() {
            pending.extend(paths);
        }
        return;
    }
    open_books_from_paths(app, &paths);
}

/// 主窗口创建后调用：补开先于 setup 到达的关联文件（支持多本）。
pub fn drain_pending_open_book<R: Runtime>(app: &AppHandle<R>) {
    let Ok(mut pending) = PENDING_OPEN_BOOKS.lock() else {
        return;
    };
    if pending.is_empty() {
        return;
    }
    let paths = std::mem::take(&mut *pending);
    drop(pending);
    log::info!(
        target: "local-books",
        "pending_open_books_drained count={}",
        paths.len()
    );
    open_books_from_paths(app, &paths);
}

fn local_error_toast(error: &str) -> String {
    if error.starts_with("MISSING:") {
        return "图书文件已不存在".to_string();
    }
    if error.starts_with("暂不支持受 DRM") {
        return error.to_string();
    }
    if error.starts_with("EPUB 文件损坏") || error.contains("End of central directory") {
        return "EPUB 文件损坏或不是有效的 EPUB 文件".to_string();
    }
    if error.starts_with("EPUB") || error.contains("EPUB") {
        return "EPUB 结构无效，无法打开".to_string();
    }
    if error.starts_with("无法打开 EPUB") || error.starts_with("无法读取 EPUB") {
        return "无法读取 EPUB 文件".to_string();
    }
    error.to_string()
}

fn validate_local_runtime<R: Runtime>(
    window: &WebviewWindow<R>,
    expected_book_id: Option<&str>,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("本地图书命令仅允许主阅读窗口调用".to_string());
    }
    let url = window
        .url()
        .map_err(|error| format!("无法读取窗口地址：{error}"))?;
    if !is_local_reader_url(&url) {
        return Err("当前页面不是本地阅读页".to_string());
    }
    if expected_book_id.is_some_and(|expected| book_id_from_url(&url).as_deref() != Some(expected))
    {
        return Err("当前页面无权访问这本本地图书".to_string());
    }
    Ok(())
}

#[tauri::command]
pub fn get_local_book<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    book_id: String,
) -> Result<LocalBookPublic, String> {
    log::info!(target: "frontend", "[LocalBooks] metadata_request book_id={book_id}");
    validate_local_runtime(&window, Some(&book_id))?;
    match find_record(&app, &book_id) {
        Ok(record) => {
            log::info!(target: "frontend", "[LocalBooks] metadata_succeeded book_id={book_id}");
            Ok(LocalBookPublic::from(&record))
        }
        Err(error) => {
            log::warn!(target: "frontend", "[LocalBooks] metadata_failed book_id={} error={}", book_id, error);
            Err(missing_notice(&error).unwrap_or(error))
        }
    }
}

#[tauri::command]
pub fn get_local_reading_progress<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    book_id: String,
) -> Result<Option<Value>, String> {
    validate_local_runtime(&window, Some(&book_id))?;
    let result = (|| {
        let _guard = LOCAL_BOOKS_LOCK
            .lock()
            .map_err(|_| "本地图书仓储锁已损坏".to_string())?;
        find_record_locked(&app, &book_id)?;
        read_progress(&progress_dir(&app)?.join(format!("{book_id}.json")))
    })();
    result
}

fn read_progress(path: &Path) -> Result<Option<Value>, String> {
    match fs::read(path) {
        // 进度损坏只应丢失位置：返回错误会让这本书再也打不开
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)
            .inspect_err(|error| {
                log::warn!(target: "local-books", "progress_corrupt error={error}");
            })
            .ok()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("无法读取本地阅读进度：{error}")),
    }
}

fn progress_updated_at(progress: &Value) -> Result<u64, String> {
    progress
        .get("updatedAt")
        .and_then(Value::as_u64)
        .ok_or_else(|| "本地阅读进度缺少有效更新时间".to_string())
}

fn write_progress_if_newer(path: &Path, progress: &Value) -> Result<bool, String> {
    let incoming_updated_at = progress_updated_at(progress)?;
    if let Some(existing) = read_progress(path).ok().flatten() {
        if progress_updated_at(&existing).unwrap_or(0) > incoming_updated_at {
            return Ok(false);
        }
    }
    atomic_write_json(path, progress)?;
    Ok(true)
}

#[tauri::command]
pub fn save_local_reading_progress<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    book_id: String,
    progress: Value,
) -> Result<(), String> {
    validate_local_runtime(&window, Some(&book_id))?;
    validate_book_id(&book_id)?;
    let serialized = serde_json::to_vec(&progress)
        .map_err(|error| format!("无法序列化本地阅读进度：{error}"))?;
    if serialized.len() > 16 * 1024 || !progress.is_object() {
        return Err("本地阅读进度无效".to_string());
    }
    progress_updated_at(&progress)?;
    let result: Result<(), String> = (|| {
        let _guard = LOCAL_BOOKS_LOCK
            .lock()
            .map_err(|_| "本地图书仓储锁已损坏".to_string())?;
        let record = find_record_locked(&app, &book_id)?;
        // 清除阅读历史后（last_opened_at 归零）拒绝进度回写：清历史会导航
        // 离开阅读页，pagehide 的退出保存、bfcache 返回继续翻页都可能把已
        // 删除的进度原样写回，违背「进度归零」承诺。正常阅读必经
        // open_book_by_id / inspect_path 盖时间戳，零值只可能来自清历史；
        // 静默跳过（重开该书后时间戳恢复，进度即可正常保存）。
        if record.last_opened_at == 0 {
            return Ok(());
        }
        write_progress_if_newer(
            &progress_dir(&app)?.join(format!("{book_id}.json")),
            &progress,
        )?;
        Ok(())
    })();
    result.map_err(|error| missing_notice(&error).unwrap_or(error))
}

/// 本地书架页读取最近图书列表（仅主窗口；书架页运行在主窗口内）。
/// 顺带触发封面后台补齐：历史书籍缺封面时直接从书文件提取，无需重开。
#[tauri::command]
pub fn get_local_books<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
) -> Vec<LocalBookShelfItem> {
    if window.label() != "main" {
        return Vec::new();
    }
    crate::local_covers::start_backfill(&app);
    list_recent(&app)
        .into_iter()
        .map(|book| {
            let progress = book_progress_summary(&app, &book.book_id);
            let customized = book.original_title.is_some()
                || crate::local_covers::custom_cover_exists(&app, &book.book_id);
            LocalBookShelfItem {
                book,
                progress,
                customized,
            }
        })
        .collect()
}

/// 在仓储锁内修改单本书记录；闭包返回 (结果, 是否有变更)。
fn update_record<R: Runtime, T>(
    app: &AppHandle<R>,
    book_id: &str,
    operation: impl FnOnce(&mut LocalBookRecord) -> Result<(T, bool), String>,
) -> Result<T, String> {
    validate_book_id(book_id)?;
    with_document(app, |document| {
        let record = document
            .books
            .iter_mut()
            .find(|book| book.book_id == book_id)
            .ok_or_else(|| "本地图书记录不存在".to_string())?;
        operation(record)
    })
}

/// 书架右键「修改名称」：直接覆盖记录 title（书架、最近打开菜单、阅读页
/// 标题全 App 统一生效）；首次改名前留存原名供恢复。
#[tauri::command]
pub fn rename_local_book<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    book_id: String,
    title: String,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("只有主窗口可以重命名本地图书".to_string());
    }
    let trimmed = title.trim();
    let length = trimmed.chars().count();
    if length == 0 || length > 120 {
        return Err("书名须为 1~120 个字符".to_string());
    }
    let new_title = trimmed.to_string();
    let renamed = update_record(&app, &book_id, |record| {
        if record.title == new_title {
            return Ok((false, false));
        }
        if record.original_title.is_none() {
            record.original_title = Some(record.title.clone());
        }
        record.title = new_title.clone();
        Ok((true, true))
    })?;
    if renamed {
        crate::commands::refresh_app_menu(&app);
    }
    Ok(())
}

/// 书架右键「修改封面」：系统文件框选 JPG（≤1MB），存为该书自定义封面
/// （读取优先于自动提取）。返回 false = 用户取消选择。
#[tauri::command]
pub async fn set_local_book_cover<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    book_id: String,
) -> Result<bool, String> {
    if window.label() != "main" {
        return Err("只有主窗口可以修改本地书封面".to_string());
    }
    validate_book_id(&book_id)?;
    if !book_record_exists(&app, &book_id) {
        return Err("本地图书记录不存在".to_string());
    }
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("JPEG 图片", &["jpg", "jpeg"])
        .set_title("选择图书封面")
        .pick_file(move |picked| {
            let _ = sender.send(picked);
        });
    let Some(picked) = receiver.await.map_err(|_| "文件选择器已关闭".to_string())? else {
        return Ok(false);
    };
    let path = picked
        .into_path()
        .map_err(|_| "所选文件不是本地文件".to_string())?;
    let bytes = std::fs::read(&path).map_err(|error| format!("无法读取所选图片：{error}"))?;
    crate::local_covers::write_custom_cover(&app, &book_id, &bytes)?;
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.emit("local-book-covers-updated", ());
    }
    Ok(true)
}

/// 书架右键「恢复默认」：一次还原书名与封面（封面回到自动提取结果）。
/// 返回是否有任何还原发生。
#[tauri::command]
pub fn reset_local_book_customization<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    book_id: String,
) -> Result<bool, String> {
    if window.label() != "main" {
        return Err("只有主窗口可以恢复本地图书默认信息".to_string());
    }
    let cover_reset = crate::local_covers::custom_cover_exists(&app, &book_id);
    let name_reset = update_record(&app, &book_id, |record| match record.original_title.take() {
        Some(original) => {
            record.title = original;
            Ok((true, true))
        }
        None => Ok((false, false)),
    })?;
    if cover_reset {
        crate::local_covers::remove_custom_cover(&app, &book_id);
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.emit("local-book-covers-updated", ());
        }
    }
    if name_reset {
        crate::commands::refresh_app_menu(&app);
    }
    Ok(cover_reset || name_reset)
}

/// 本地书架页点选图书：与「最近打开」同一链路（含缺失书清理弹窗）
#[tauri::command]
pub fn open_local_book_by_id<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    book_id: String,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("只有主窗口可以打开本地图书".to_string());
    }
    open_book_by_id(&app, &book_id)
}

/// 仅主窗口查询：书架页读取最近图书列表时的记录存在性检查也在此复用。
pub(crate) fn book_record_exists<R: Runtime>(app: &AppHandle<R>, book_id: &str) -> bool {
    if validate_book_id(book_id).is_err() {
        return false;
    }
    let Ok(path) = history_path(app) else {
        return false;
    };
    read_document(&path).is_ok_and(|document| {
        document
            .books
            .iter()
            .any(|book| book.book_id == book_id)
    })
}

/// 封面落盘（含阅读器前端路径与后台补齐路径）：必须在仓储锁内做「记录仍在」
/// 校验，与书架移除图书竞态时不会留下孤儿封面文件。
pub(crate) fn store_cover_if_book_known<R: Runtime>(
    app: &AppHandle<R>,
    book_id: &str,
    bytes: &[u8],
) -> Result<(), String> {
    validate_book_id(book_id)?;
    let _guard = LOCAL_BOOKS_LOCK
        .lock()
        .map_err(|_| "本地图书仓储锁已损坏".to_string())?;
    let document = read_document(&history_path(app)?)?;
    if !document.books.iter().any(|book| book.book_id == book_id) {
        return Err("本地图书记录不存在".to_string());
    }
    crate::local_covers::write_cover(app, book_id, bytes)
}

/// 书架页批量移除图书：删除阅读记录/进度/缓存/封面，源文件保留。
/// lastReaderUrl 指向被移除图书时一并清空，避免回退链把过期地址当在线站点。
#[tauri::command]
pub fn remove_local_books<R: Runtime>(
    app: AppHandle<R>,
    window: WebviewWindow<R>,
    book_ids: Vec<String>,
) -> Result<usize, String> {
    if window.label() != "main" {
        return Err("只有主窗口可以管理本地书架".to_string());
    }
    if book_ids.is_empty() {
        return Ok(0);
    }
    for book_id in &book_ids {
        validate_book_id(book_id)?;
    }
    let removed_ids: Vec<String> = {
        let _guard = LOCAL_BOOKS_LOCK
            .lock()
            .map_err(|_| "本地图书仓储锁已损坏".to_string())?;
        let path = history_path(&app)?;
        let mut document = read_document(&path)?;
        let mut removed_ids = Vec::with_capacity(book_ids.len());
        for book_id in &book_ids {
            if forget_record_from_document(&mut document, book_id) {
                removed_ids.push(book_id.clone());
            }
        }
        if !removed_ids.is_empty() {
            sort_recent(&mut document);
            atomic_write_json(&path, &document)?;
        }
        drop(_guard);
        removed_ids
    };
    if removed_ids.is_empty() {
        return Ok(0);
    }
    for book_id in &removed_ids {
        remove_book_data(&app, book_id);
    }
    let stale = crate::settings::read_settings(&app)
        .ok()
        .and_then(|settings| {
            settings
                .get("sites")?
                .get("local")?
                .get("lastReaderUrl")?
                .as_str()
                .map(str::to_owned)
        })
        .is_some_and(|url| removed_ids.iter().any(|book_id| url.contains(book_id)));
    if stale {
        crate::settings::update_setting(&app, "sites.local.lastReaderUrl", Value::Null)?;
    }
    crate::commands::refresh_app_menu(&app);
    Ok(removed_ids.len())
}

#[tauri::command]
pub fn local_sha1<R: Runtime>(window: WebviewWindow<R>, value: String) -> Result<Vec<u8>, String> {
    validate_local_runtime(&window, None)?;
    if value.len() > 4096 {
        return Err("SHA-1 输入过长".to_string());
    }
    use sha1::Digest as _;
    Ok(sha1::Sha1::digest(value.as_bytes()).to_vec())
}

/// 清除历史痕迹（书架保留）：阅读进度全删、各书 last_opened_at 归零；
/// 书架记录、封面（含自定义）、渲染缓存不动——书架是主体，历史只是阅读
/// 行为痕迹。移除书架书才走 remove_local_books 的全量清理。
/// 契约：归零的时间戳同时是「进度回写禁令」——save_local_reading_progress
/// 对 last_opened_at==0 的记录拒绝落盘，防止清历史时阅读页退出保存把
/// 进度复活。
#[tauri::command]
pub fn clear_local_history(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    if window.label() != "settings" {
        return Err("只有设置窗口可以清空本地阅读记录".to_string());
    }
    let _guard = LOCAL_BOOKS_LOCK
        .lock()
        .map_err(|_| "本地图书仓储锁已损坏".to_string())?;
    let path = history_path(&app)?;
    let mut document = read_document(&path)?;
    if reset_history_timestamps(&mut document) > 0 {
        atomic_write_json(&path, &document)?;
    }
    let progress = progress_dir(&app)?;
    if progress.exists() {
        fs::remove_dir_all(progress).map_err(|error| format!("无法清除本地阅读进度：{error}"))?;
    }
    drop(_guard);
    crate::settings::update_setting(&app, "sites.local.lastReaderUrl", Value::Null)?;
    crate::commands::refresh_app_menu(&app);
    crate::navigate_away_after_local_history_clear(&app);
    Ok(())
}

/// 清历史纯函数：全部记录的阅读时间归零，返回书架图书数量（供测试断言
/// 记录未随清理消失）。
fn reset_history_timestamps(document: &mut LocalBooksDocument) -> usize {
    for book in &mut document.books {
        book.last_opened_at = 0;
    }
    document.books.len()
}

fn response(
    status: u16,
    content_type: &str,
    body: Vec<u8>,
    local_reader: bool,
) -> tauri::http::Response<Vec<u8>> {
    let mut builder = tauri::http::Response::builder()
        .status(status)
        .header("content-type", content_type)
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer")
        .header("cache-control", "no-store");
    if local_reader {
        builder = builder.header(
            "content-security-policy",
            // connect-src 需含 blob:：MOBI 章节消毒管线要在页面上下文 fetch
            // mobi.js 生成的章节 blob 再重消毒；blob 为同实例内存数据，无网络面。
            // 书籍内容 iframe 另有 STRICT_EPUB_CSP（connect-src 'none'），不受影响。
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' blob: data:; font-src 'self' blob: data:; connect-src 'self' blob:; frame-src blob:; media-src 'self' blob:; object-src 'none'; base-uri 'none'; form-action 'none'",
        );
    }
    builder.body(body).expect("valid local protocol response")
}

fn error_response(status: u16, message: impl Into<String>) -> tauri::http::Response<Vec<u8>> {
    response(
        status,
        "application/json; charset=utf-8",
        serde_json::to_vec(&json!({ "error": message.into() })).unwrap_or_default(),
        true,
    )
}

fn mime_for_entry(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "xhtml" | "html" | "htm" => "application/xhtml+xml",
        "css" => "text/css",
        "svg" => "image/svg+xml",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "xml" | "opf" | "ncx" => "application/xml",
        _ => "application/octet-stream",
    }
}

pub(crate) fn validate_epub_entry_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.contains('\0')
        || name.contains('\\')
        || name.starts_with('/')
        || name.split('/').any(|part| part == "..")
    {
        return Err("EPUB 包含无效条目路径".to_string());
    }
    Ok(())
}

fn validate_archive_bounds(archive: &mut zip::ZipArchive<File>) -> Result<(), String> {
    validate_epub_size_limits(archive.len(), std::iter::empty())?;
    let mut sizes = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("无法读取 EPUB 目录：{error}"))?;
        validate_epub_entry_name(entry.name())?;
        sizes.push(entry.size());
    }
    validate_epub_size_limits(archive.len(), sizes)
}

fn validate_epub_size_limits(
    entry_count: usize,
    sizes: impl IntoIterator<Item = u64>,
) -> Result<(), String> {
    if entry_count > MAX_EPUB_ENTRIES {
        return Err("EPUB 条目数量过多".to_string());
    }
    let mut total = 0u64;
    for size in sizes {
        if size > MAX_PROTOCOL_ENTRY_SIZE {
            return Err("EPUB 单个资源过大".to_string());
        }
        total = total
            .checked_add(size)
            .ok_or_else(|| "EPUB 解压后大小溢出".to_string())?;
        if total > MAX_EPUB_TOTAL_SIZE {
            return Err("EPUB 解压后内容过大".to_string());
        }
    }
    Ok(())
}

fn epub_entries(record: &LocalBookRecord) -> Result<Vec<EpubEntryInfo>, String> {
    let file = File::open(&record.path).map_err(|error| format!("无法打开 EPUB：{error}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|error| format!("EPUB 文件损坏：{error}"))?;
    validate_archive_bounds(&mut archive)?;
    let mut entries = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("无法读取 EPUB 目录：{error}"))?;
        if !entry.is_dir() {
            entries.push(EpubEntryInfo {
                name: entry.name().to_string(),
                size: entry.size(),
            });
        }
    }
    Ok(entries)
}

fn epub_entry(record: &LocalBookRecord, name: &str) -> Result<(Vec<u8>, &'static str), String> {
    validate_epub_entry_name(name)?;
    let file = File::open(&record.path).map_err(|error| format!("无法打开 EPUB：{error}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|error| format!("EPUB 文件损坏：{error}"))?;
    let mut entry = archive
        .by_name(name)
        .map_err(|_| format!("EPUB 条目不存在：{name}"))?;
    if entry.size() > MAX_PROTOCOL_ENTRY_SIZE {
        return Err("EPUB 单个资源过大".to_string());
    }
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry
        .read_to_end(&mut bytes)
        .map_err(|error| format!("无法读取 EPUB 条目：{error}"))?;
    Ok((bytes, mime_for_entry(name)))
}

fn local_resource_url_is_authorized(url: &tauri::Url, requested_book_id: Option<&str>) -> bool {
    let Some(current_book_id) = book_id_from_url(url) else {
        return false;
    };
    requested_book_id.is_none_or(|requested| requested == current_book_id)
}

#[cfg(test)]
pub fn protocol_response<R: Runtime>(
    app: &AppHandle<R>,
    webview_label: &str,
    path: &str,
    query: Option<&str>,
) -> tauri::http::Response<Vec<u8>> {
    protocol_response_with_referer(app, webview_label, path, query, None)
}

pub fn protocol_response_with_referer<R: Runtime>(
    app: &AppHandle<R>,
    webview_label: &str,
    path: &str,
    query: Option<&str>,
    referer: Option<&str>,
) -> tauri::http::Response<Vec<u8>> {
    if path == "/local-reader"
        || path == "/local-reader.js"
        || path == "/local-reader-bootstrap.js"
        || path == "/local-reader.css"
        || path.starts_with("/local/books/")
        || path == "/local-reader-diagnostic"
    {
        log::info!(
            target: "frontend",
            "[LocalBooks] protocol_request label={} path={} referer={}",
            webview_label,
            path,
            safe_referer_label(referer)
        );
    }
    if webview_label != "main" {
        log::warn!(target: "local-books", "protocol_denied_non_main label={} path={}", webview_label, path);
        log::warn!(target: "frontend", "[LocalBooks] protocol_denied_non_main label={} path={}", webview_label, path);
        return error_response(403, "本地阅读资源仅允许主窗口访问");
    }
    if path == "/local-reader" {
        return response(
            200,
            "text/html; charset=utf-8",
            LOCAL_READER_HTML.to_vec(),
            true,
        );
    }
    let current_url = app
        .get_webview_window(webview_label)
        .and_then(|window| window.url().ok());
    if !local_resource_request_is_authorized(current_url.as_ref(), referer, None) {
        log::warn!(target: "local-books", "protocol_denied_wrong_page path={}", path);
        log::warn!(target: "frontend", "[LocalBooks] protocol_denied_wrong_page path={} referer={}", path, safe_referer_label(referer));
        return error_response(403, "当前页面无权访问本地阅读资源");
    }
    match path {
        "/local-reader.js" => {
            return response(
                200,
                "text/javascript; charset=utf-8",
                LOCAL_READER_JS.to_vec(),
                true,
            )
        }
        "/local-reader-bootstrap.js" => {
            return response(
                200,
                "text/javascript; charset=utf-8",
                LOCAL_READER_BOOTSTRAP_JS.to_vec(),
                true,
            )
        }
        "/local-reader.css" => {
            return response(
                200,
                "text/css; charset=utf-8",
                LOCAL_READER_CSS.to_vec(),
                true,
            )
        }
        "/licenses/foliate-js" => {
            return response(
                200,
                "text/plain; charset=utf-8",
                FOLIATE_LICENSE.to_vec(),
                true,
            )
        }
        "/licenses/third-party" => {
            return response(
                200,
                "text/markdown; charset=utf-8",
                THIRD_PARTY_NOTICES.to_vec(),
                true,
            )
        }
        "/local-reader-diagnostic" => {
            let stage = query
                .and_then(|value| {
                    value
                        .split('&')
                        .find_map(|part| part.strip_prefix("stage="))
                })
                .and_then(|value| percent_decode_str(value).decode_utf8().ok())
                .map(|value| value.into_owned())
                .unwrap_or_else(|| "unknown".to_string());
            let detail = query
                .and_then(|value| {
                    value
                        .split('&')
                        .find_map(|part| part.strip_prefix("detail="))
                })
                .and_then(|value| percent_decode_str(value).decode_utf8().ok())
                .map(|value| value.into_owned())
                .unwrap_or_default();
            log::info!(
                target: "frontend",
                "[LocalReaderBootstrap] stage={} detail={}",
                stage,
                detail
            );
            return response(204, "text/plain; charset=utf-8", Vec::new(), true);
        }
        _ => {}
    }
    let Some(rest) = path.strip_prefix("/local/books/") else {
        return error_response(404, "Not Found");
    };
    let Some((book_id, resource)) = rest.split_once('/') else {
        return error_response(404, "Not Found");
    };
    if !local_resource_request_is_authorized(current_url.as_ref(), referer, Some(book_id)) {
        log::warn!(target: "local-books", "protocol_denied_book book_id={} resource={}", book_id, resource);
        log::warn!(target: "frontend", "[LocalBooks] protocol_denied_book book_id={} resource={} referer={}", book_id, resource, safe_referer_label(referer));
        return error_response(403, "当前页面无权访问这本本地图书");
    }
    let record = match find_record(app, book_id) {
        Ok(record) => record,
        Err(error) => {
            log::warn!(target: "local-books", "protocol_book_lookup_failed book_id={} error={}", book_id, error);
            log::warn!(target: "frontend", "[LocalBooks] protocol_book_lookup_failed book_id={} error={}", book_id, error);
            return error_response(
                if error.starts_with("MISSING:") {
                    410
                } else {
                    404
                },
                error,
            );
        }
    };
    match resource {
        "metadata" => response(
            200,
            "application/json; charset=utf-8",
            serde_json::to_vec(&LocalBookPublic::from(&record)).unwrap_or_default(),
            true,
        ),
        // PDF 文本缓存缺失时的兜底重建（extract_pdf_text 对新鲜缓存零开销）
        "text" if record.format == LocalBookFormat::Pdf => {
            match extract_pdf_text(app, &record).and_then(|cache| {
                fs::read(&cache).map_err(|error| format!("无法读取 PDF 文本缓存：{error}"))
            }) {
                Ok(bytes) => response(200, "text/plain; charset=utf-8", bytes, true),
                Err(error) => {
                    log::warn!(target: "local-books", "pdf_text_failed book_id={} error={}", book_id, error);
                    log::warn!(target: "frontend", "[LocalBooks] pdf_text_failed book_id={} error={}", book_id, error);
                    error_response(422, error)
                }
            }
        }
        "text" if record.format == LocalBookFormat::Txt => match fs::metadata(&record.path)
            .map_err(|error| format!("无法读取 TXT 文件信息：{error}"))
            .and_then(|metadata| ensure_txt_size(&metadata))
            .and_then(|()| fs::read(&record.path).map_err(|error| format!("无法读取 TXT：{error}")))
            .and_then(|bytes| decode_txt_bytes(&bytes).map(|value| value.0))
        {
            Ok(text) => response(200, "text/plain; charset=utf-8", text.into_bytes(), true),
            Err(error) => {
                log::warn!(target: "local-books", "txt_resource_failed book_id={} error={}", book_id, error);
                log::warn!(target: "frontend", "[LocalBooks] txt_resource_failed book_id={} error={}", book_id, error);
                error_response(422, error)
            }
        },
        "file" if record.format == LocalBookFormat::Mobi => match read_mobi_bytes(&record, query) {
            Ok(bytes) => response(200, "application/octet-stream", bytes, true),
            Err(error) => {
                log::warn!(target: "local-books", "mobi_resource_failed book_id={} error={}", book_id, error);
                log::warn!(target: "frontend", "[LocalBooks] mobi_resource_failed book_id={} error={}", book_id, error);
                error_response(422, error)
            }
        },
        "entries" if record.format == LocalBookFormat::Epub => match epub_entries(&record) {
            Ok(entries) => response(
                200,
                "application/json; charset=utf-8",
                serde_json::to_vec(&entries).unwrap_or_default(),
                true,
            ),
            Err(error) => {
                log::warn!(target: "local-books", "epub_entries_failed book_id={} error={}", book_id, error);
                log::warn!(target: "frontend", "[LocalBooks] epub_entries_failed book_id={} error={}", book_id, error);
                error_response(422, error)
            }
        },
        "entry" if record.format == LocalBookFormat::Epub => {
            let name = query
                .and_then(|value| value.strip_prefix("name="))
                .and_then(|value| percent_decode_str(value).decode_utf8().ok())
                .map(|value| value.into_owned())
                .unwrap_or_default();
            match epub_entry(&record, &name) {
                Ok((bytes, mime)) => response(200, mime, bytes, true),
                Err(error) => {
                    log::warn!(target: "local-books", "epub_entry_failed book_id={} name={} error={}", book_id, name, error);
                    log::warn!(target: "frontend", "[LocalBooks] epub_entry_failed book_id={} name={} error={}", book_id, name, error);
                    error_response(404, error)
                }
            }
        }
        _ => error_response(404, "Not Found"),
    }
}

fn local_resource_request_is_authorized(
    current_url: Option<&tauri::Url>,
    referer: Option<&str>,
    requested_book_id: Option<&str>,
) -> bool {
    if current_url.is_some_and(|url| local_resource_url_is_authorized(url, requested_book_id)) {
        return true;
    }
    referer
        .and_then(|value| value.parse::<tauri::Url>().ok())
        .is_some_and(|url| local_resource_url_is_authorized(&url, requested_book_id))
}

fn safe_referer_label(referer: Option<&str>) -> String {
    let Some(value) = referer else {
        return "<none>".to_string();
    };
    let Ok(url) = value.parse::<tauri::Url>() else {
        return "<invalid>".to_string();
    };
    format!(
        "{}://{}{}",
        url.scheme(),
        url.host_str().unwrap_or_default(),
        url.path()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    fn test_path(suffix: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "atreader-local-books-test-{}-{}-{suffix}",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn write_test_epub(opf: &str, spine: Option<&str>) -> PathBuf {
        let path = test_path("book.epub");
        let file = File::create(&path).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        let options = SimpleFileOptions::default();
        archive
            .start_file("META-INF/container.xml", options)
            .unwrap();
        archive
            .write_all(
                br#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OPS/package.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
            )
            .unwrap();
        archive.start_file("OPS/package.opf", options).unwrap();
        archive.write_all(opf.as_bytes()).unwrap();
        if let Some(spine) = spine {
            archive.start_file("OPS/chapter.xhtml", options).unwrap();
            archive.write_all(spine.as_bytes()).unwrap();
        }
        archive.finish().unwrap();
        path
    }

    #[test]
    fn decodes_supported_txt_encodings() {
        assert_eq!(decode_txt_bytes("第一章".as_bytes()).unwrap().1, "UTF-8");
        assert_eq!(decode_txt_bytes(&[0xFF, 0xFE, 0x2D, 0x4E]).unwrap().0, "中");
        assert_eq!(
            decode_txt_bytes(&[b'A', 0, b'B', 0, b'C', 0]).unwrap().0,
            "ABC"
        );
        assert_eq!(
            decode_txt_bytes(&[0x2d, 0x4e, 0x87, 0x65]).unwrap(),
            ("中文".to_string(), "UTF-16LE")
        );
        assert_eq!(
            decode_txt_bytes(&[0x4e, 0x2d, 0x65, 0x87]).unwrap(),
            ("中文".to_string(), "UTF-16BE")
        );
        let (gb, _, _) = GB18030.encode("中文");
        assert_eq!(
            decode_txt_bytes(&gb).unwrap(),
            ("中文".to_string(), "GB18030")
        );
    }

    #[test]
    fn rejects_invalid_book_ids() {
        assert!(validate_book_id("../book").is_err());
        assert!(validate_book_id(&"a".repeat(64)).is_ok());
    }

    #[test]
    fn book_argument_accepts_supported_book_paths() {
        let cwd = Path::new("/tmp/local-books-tests");
        assert_eq!(
            book_path_from_argument("三体.epub", cwd),
            Some(cwd.join("三体.epub"))
        );
        assert_eq!(
            book_path_from_argument("NOTES.TXT", cwd),
            Some(cwd.join("NOTES.TXT"))
        );
        assert_eq!(
            book_path_from_argument("书.mobi", cwd),
            Some(cwd.join("书.mobi"))
        );
        assert_eq!(book_path_from_argument("书.AZW3", cwd),
            Some(cwd.join("书.AZW3"))
        );
        assert_eq!(
            book_path_from_argument("论文.pdf", cwd),
            Some(cwd.join("论文.pdf"))
        );
        assert_eq!(
            book_path_from_argument(
                if cfg!(windows) {
                    "file:///D:/tmp/%E4%B8%89%E4%BD%93.epub"
                } else {
                    "file:///tmp/%E4%B8%89%E4%BD%93.epub"
                },
                cwd
            ),
            Some(if cfg!(windows) {
                PathBuf::from(r"D:\tmp\三体.epub")
            } else {
                PathBuf::from("/tmp/三体.epub")
            })
        );
        assert_eq!(book_path_from_argument("plugin.atrd", cwd), None);
        // PRC 是未支持的旧格式，即使内容是 MOBI 也不经由扩展名放行
        assert_eq!(book_path_from_argument("/abs/path/novel.prc", cwd), None);
    }

    /// 构造最小 MOBI：PDB 头 78 字节 + 记录表 8 字节 + 记录 0（256 字节，
    /// MOBI 头长 232 + 内嵌标题区）。
    fn write_test_mobi(title: Option<&str>, pdb_name: &str, encryption: u16) -> PathBuf {
        let mut data = vec![0u8; 86 + 256];
        let name_bytes = pdb_name.as_bytes();
        let name_len = name_bytes.len().min(32);
        data[0..name_len].copy_from_slice(&name_bytes[..name_len]);
        data[60..68].copy_from_slice(b"BOOKMOBI");
        data[76..78].copy_from_slice(&1u16.to_be_bytes());
        data[78..82].copy_from_slice(&86u32.to_be_bytes());
        let record0 = &mut data[86..];
        record0[0..2].copy_from_slice(&2u16.to_be_bytes());
        record0[12..14].copy_from_slice(&encryption.to_be_bytes());
        record0[16..20].copy_from_slice(b"MOBI");
        record0[20..24].copy_from_slice(&232u32.to_be_bytes());
        record0[28..32].copy_from_slice(&65001u32.to_be_bytes());
        if let Some(title) = title {
            let bytes = title.as_bytes();
            let len = bytes.len().min(24);
            record0[84..88].copy_from_slice(&232u32.to_be_bytes());
            record0[88..92].copy_from_slice(&(len as u32).to_be_bytes());
            record0[232..232 + len].copy_from_slice(&bytes[..len]);
        }
        let path = test_path("book.mobi");
        fs::write(&path, &data).unwrap();
        path
    }

    #[test]
    fn parses_mobi_title_and_rejects_drm() {
        let path = write_test_mobi(Some("测试书名"), "PalmName", 0);
        assert_eq!(parse_mobi(&path).unwrap(), "测试书名");

        let path = write_test_mobi(None, "PalmName", 0);
        assert_eq!(parse_mobi(&path).unwrap(), "PalmName");

        let path = write_test_mobi(Some("测试书名"), "PalmName", 1);
        let error = parse_mobi(&path).unwrap_err();
        assert!(error.contains("DRM"), "unexpected error: {error}");

        let path = test_path("book.mobi");
        fs::write(&path, vec![0u8; 40]).unwrap();
        assert!(parse_mobi(&path).is_err());
    }

    #[test]
    fn mobi_file_range_reads_exact_bytes_and_rejects_bad_params() {
        let path = write_test_mobi(Some("测试书名"), "PalmName", 0);
        let record = LocalBookRecord {
            book_id: "test".into(),
            path: path.clone(),
            format: LocalBookFormat::Mobi,
            title: "测试书名".into(),
            file_size: fs::metadata(&path).unwrap().len(),
            modified_at: 0,
            last_opened_at: 0,
            original_title: None,
        fixed_layout: false,
        };
        let whole = read_mobi_bytes(&record, None).unwrap();
        let ranged = read_mobi_bytes(&record, Some("start=60&end=68")).unwrap();
        assert_eq!(&whole[60..68], &ranged[..]);
        assert_eq!(
            read_mobi_bytes(&record, Some("start=78&end=78")).is_ok(),
            false
        );
        assert!(read_mobi_bytes(&record, Some("start=68&end=60")).is_err());
        assert!(read_mobi_bytes(&record, Some("start=0&end=999999999")).is_err());
        assert!(read_mobi_bytes(&record, Some("start=5")).is_err());
        assert!(parse_mobi_byte_range(None).unwrap().is_none());
        fs::remove_file(&path).unwrap();
    }

    /// 构造最小有效 PDF：单页 + Helvetica 文本对象，xref 偏移按实际字节
    /// 位置计算。content_stream 传非 BT/ET 操作符即模拟无文字层（扫描版）。
    fn write_test_pdf(content_stream: &str) -> PathBuf {
        let objects: [(&str, bool); 5] = [
            ("<</Type/Catalog/Pages 2 0 R>>", false),
            ("<</Type/Pages/Kids[3 0 R]/Count 1>>", false),
            (
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R/Resources<</Font<</F1 5 0 R>>>>>>",
                false,
            ),
            ("", true),
            ("<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>", false),
        ];
        let mut buf = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (index, (body, is_stream)) in objects.iter().enumerate() {
            offsets.push(buf.len() as u32);
            let entry = if *is_stream {
                format!("{0} 0 obj\n<</Length {1}>>\nstream\n{2}\nendstream\nendobj\n", index + 1, content_stream.len(), content_stream)
            } else {
                format!("{} 0 obj\n{}\nendobj\n", index + 1, body)
            };
            buf.extend_from_slice(entry.as_bytes());
        }
        let xref_pos = buf.len();
        buf.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
        for offset in &offsets {
            buf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        buf.extend_from_slice(
            format!("trailer\n<</Size 6/Root 1 0 R>>\nstartxref\n{xref_pos}\n%%EOF").as_bytes(),
        );
        let path = test_path("book.pdf");
        fs::write(&path, &buf).unwrap();
        path
    }

    #[test]
    fn extracts_pdf_text_and_rejects_empty_or_invalid() {
        let path = write_test_pdf("BT /F1 24 Tf 72 720 Td (Hello atreader) Tj ET");
        let pages = pdf_extract::extract_text_by_pages(&path).unwrap();
        assert!(pages.iter().any(|page| page.contains("Hello atreader")));
        assert!(pdf_magic_valid(&path).is_ok());

        // 无文字操作符 = 扫描版/纯图片形态：提取结果为空白
        let empty = write_test_pdf("0 0 0 RG");
        let pages = pdf_extract::extract_text_by_pages(&empty).unwrap();
        assert!(pages.iter().all(|page| page.trim().is_empty()));

        let bad = test_path("bad.pdf");
        fs::write(&bad, b"not a pdf at all........").unwrap();
        assert!(pdf_magic_valid(&bad).is_err());

        let record = inspect_path(&path).unwrap();
        assert_eq!(record.format, LocalBookFormat::Pdf);
        assert_eq!(record.fixed_layout, false);
    }

    #[test]
    fn normalizes_kangxi_radicals_in_pdf_text() {
        // Chrome 打印的 PDF 把「一/用/文」等与部首同形的字落在康熙部首区，
        // 「长/门」等简化部首形落在补充区
        assert_eq!(
            normalize_pdf_text("第⼀章 ⽤⼆ 中⽂ ⾜够 ⻓度 ⼊⻔ ⻢".to_string()),
            "第一章 用二 中文 足够 长度 入门 马"
        );
        // 全角标点与其余字符必须原样保留（NFKC 全局应用会半角化标点）
        assert_eq!(
            normalize_pdf_text("「你好」，！？；：１２３".to_string()),
            "「你好」，！？；：１２３"
        );
    }

    #[test]
    fn shelf_keeps_all_books_and_sorts_recent_first() {
        let mut document = LocalBooksDocument::default();
        for index in 0..12 {
            document.books.push(LocalBookRecord {
                book_id: format!("{index:064x}"),
                path: PathBuf::from(format!("book-{index}.txt")),
                format: LocalBookFormat::Txt,
                title: format!("Book {index}"),
                file_size: 1,
                modified_at: 1,
                last_opened_at: index,
                fixed_layout: false,
                original_title: None,
            });
        }
        // 书架与历史分离：不截断、不驱逐，仅按最近阅读排前
        sort_recent(&mut document);
        assert_eq!(document.books.len(), 12);
        assert_eq!(document.books[0].title, "Book 11");
        assert_eq!(document.books[11].title, "Book 0");
        // 清除历史：阅读时间全部归零，书架记录一本不少
        assert_eq!(reset_history_timestamps(&mut document), 12);
        assert!(document.books.iter().all(|book| book.last_opened_at == 0));
        assert_eq!(document.books.len(), 12);
    }

    #[test]
    fn forgetting_a_record_removes_only_that_book() {
        let mut document = LocalBooksDocument::default();
        for index in 0..2 {
            document.books.push(LocalBookRecord {
                book_id: format!("{index:064x}"),
                path: PathBuf::from(format!("book-{index}.txt")),
                format: LocalBookFormat::Txt,
                title: format!("Book {index}"),
                file_size: 1,
                modified_at: 1,
                last_opened_at: index,
                fixed_layout: false,
                original_title: None,
            });
        }
        let removed = format!("{:064x}", 0);
        assert!(forget_record_from_document(&mut document, &removed));
        assert_eq!(document.books.len(), 1);
        assert_eq!(document.books[0].book_id, format!("{:064x}", 1));
        assert!(!forget_record_from_document(&mut document, &removed));
    }

    #[test]
    fn rejects_unsafe_or_oversized_epub_entries() {
        assert!(validate_epub_entry_name("OPS/chapter.xhtml").is_ok());
        assert!(validate_epub_entry_name("../secret.txt").is_err());
        assert!(validate_epub_entry_name("OPS\\chapter.xhtml").is_err());
        assert!(validate_epub_size_limits(MAX_EPUB_ENTRIES + 1, []).is_err());
        assert!(validate_epub_size_limits(1, [MAX_PROTOCOL_ENTRY_SIZE + 1]).is_err());
        assert!(validate_epub_size_limits(17, [MAX_PROTOCOL_ENTRY_SIZE; 17]).is_err());
    }

    #[test]
    fn local_protocol_is_main_window_only_and_sets_strict_headers() {
        let app = tauri::test::mock_app();
        let denied = protocol_response(app.handle(), "settings", "/local-reader", None);
        assert_eq!(denied.status(), 403);

        let allowed = protocol_response(app.handle(), "main", "/local-reader", None);
        assert_eq!(allowed.status(), 200);
        assert_eq!(
            allowed.headers().get("x-content-type-options").unwrap(),
            "nosniff"
        );
        let csp = allowed
            .headers()
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(csp.contains("default-src 'none'"));
        assert!(csp.contains("object-src 'none'"));
        assert!(!csp.contains("'unsafe-eval'"));

        let protected = protocol_response(app.handle(), "main", "/local-reader.js", None);
        assert_eq!(protected.status(), 403);
    }

    #[test]
    fn local_protocol_accepts_local_reader_referer_during_navigation_race() {
        let app = tauri::test::mock_app();
        let book_id = "a".repeat(64);
        let referer = local_reader_url(&book_id);
        let response = protocol_response_with_referer(
            app.handle(),
            "main",
            "/local-reader.js",
            None,
            Some(referer.as_str()),
        );
        assert_eq!(response.status(), 200);
        let bootstrap = protocol_response_with_referer(
            app.handle(),
            "main",
            "/local-reader-bootstrap.js",
            None,
            Some(referer.as_str()),
        );
        assert_eq!(bootstrap.status(), 200);
        let diagnostic = protocol_response_with_referer(
            app.handle(),
            "main",
            "/local-reader-diagnostic",
            Some("stage=bootstrap_started"),
            Some(referer.as_str()),
        );
        assert_eq!(diagnostic.status(), 204);
    }

    #[test]
    fn local_resource_authorization_requires_exact_origin_and_matching_book() {
        let first = "a".repeat(64);
        let second = "b".repeat(64);
        let valid = local_reader_url(&first);
        assert!(is_local_reader_url(&valid));
        assert!(local_resource_url_is_authorized(&valid, None));
        assert!(local_resource_url_is_authorized(&valid, Some(&first)));
        assert!(!local_resource_url_is_authorized(&valid, Some(&second)));

        #[cfg(not(target_os = "windows"))]
        let wrong_origin: tauri::Url =
            format!("https://atreader.localhost/local-reader?book={first}")
                .parse()
                .unwrap();
        #[cfg(target_os = "windows")]
        let wrong_origin: tauri::Url = format!("atreader://localhost/local-reader?book={first}")
            .parse()
            .unwrap();
        assert!(!is_local_reader_url(&wrong_origin));
        assert!(!local_resource_url_is_authorized(&wrong_origin, None));
    }

    #[test]
    fn epub_preflight_requires_a_readable_existing_spine() {
        let opf = r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>测试书</dc:title></metadata><manifest><item id="chapter" href="chapter.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="chapter"/></spine></package>"#;
        let valid = write_test_epub(
            opf,
            Some(r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>正文</body></html>"#),
        );
        assert_eq!(parse_epub(&valid).unwrap(), ("测试书".to_string(), false));
        fs::remove_file(&valid).unwrap();

        let with_doctype = write_test_epub(
            opf,
            Some(
                r#"<!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.1//EN" "http://www.w3.org/TR/xhtml11/DTD/xhtml11.dtd"><html xmlns="http://www.w3.org/1999/xhtml"><body>正文</body></html>"#,
            ),
        );
        assert_eq!(
            parse_epub(&with_doctype).unwrap(),
            ("测试书".to_string(), false)
        );
        fs::remove_file(&with_doctype).unwrap();

        let missing = write_test_epub(opf, None);
        let error = parse_epub(&missing).unwrap_err();
        assert!(error.contains("spine 资源不存在"), "{error}");
        fs::remove_file(&missing).unwrap();

        // 损坏 XHTML 与 HTML 实体不再被预检错杀（渲染层有 HTML 回退），仅缺资源仍报错
        let broken = write_test_epub(opf, Some("<html><body>&nbsp;</body></html>"));
        assert_eq!(parse_epub(&broken).unwrap(), ("测试书".to_string(), false));
        fs::remove_file(&broken).unwrap();

        let empty = write_test_epub(opf, Some(""));
        let error = parse_epub(&empty).unwrap_err();
        assert!(error.contains("spine 资源为空"), "{error}");
        fs::remove_file(&empty).unwrap();
    }

    #[test]
    fn epub_remote_manifest_resources_only_matter_when_the_spine_uses_them() {
        let opf = |spine: &str| {
            format!(
                r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>测试书</dc:title></metadata><manifest><item id="chapter" href="chapter.xhtml" media-type="application/xhtml+xml"/><item id="audio" href="https://example.com/a.mp3" media-type="audio/mpeg"/></manifest><spine><itemref idref="{spine}"/></spine></package>"#
            )
        };
        let body = Some("<html><body>正文</body></html>");
        let readable = write_test_epub(&opf("chapter"), body);
        assert_eq!(parse_epub(&readable).unwrap(), ("测试书".to_string(), false));
        fs::remove_file(&readable).unwrap();

        let remote_spine = write_test_epub(&opf("audio"), body);
        assert!(parse_epub(&remote_spine).unwrap_err().contains("外部资源"));
        fs::remove_file(&remote_spine).unwrap();
    }

    #[test]
    fn removing_a_book_deletes_its_extracted_pdf_text() {
        let root = test_path("cache");
        let removed = "a".repeat(64);
        let kept = "b".repeat(64);
        fs::create_dir_all(root.join(&removed)).unwrap();
        fs::write(pdf_text_cache_path(&root, &removed), "正文").unwrap();
        fs::write(pdf_text_cache_path(&root, &kept), "正文").unwrap();
        remove_book_cache(&root, &removed);
        assert!(!root.join(&removed).exists());
        assert!(!pdf_text_cache_path(&root, &removed).exists());
        assert!(pdf_text_cache_path(&root, &kept).exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unreadable_shelf_is_an_error_instead_of_an_empty_shelf() {
        let path = test_path("shelf.json");
        assert!(read_document(&path).unwrap().books.is_empty());
        // 路径是目录：各平台都能稳定复现「存在但读不出来」
        fs::create_dir_all(&path).unwrap();
        assert!(read_document(&path).is_err());
        fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn stale_progress_cannot_overwrite_a_newer_position() {
        let directory = test_path("progress");
        let path = directory.join("book.json");
        let newer = json!({ "updatedAt": 20, "sectionIndex": 2 });
        let stale = json!({ "updatedAt": 10, "sectionIndex": 1 });
        assert!(write_progress_if_newer(&path, &newer).unwrap());
        assert!(!write_progress_if_newer(&path, &stale).unwrap());
        assert_eq!(read_progress(&path).unwrap(), Some(newer));
        assert!(write_progress_if_newer(&path, &json!({ "sectionIndex": 3 })).is_err());
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn corrupt_progress_is_treated_as_no_progress() {
        let directory = test_path("corrupt-progress");
        let path = directory.join("book.json");
        fs::create_dir_all(&directory).unwrap();
        fs::write(&path, "{broken").unwrap();
        assert_eq!(read_progress(&path).unwrap(), None);
        let progress = json!({ "updatedAt": 1, "sectionIndex": 2 });
        assert!(write_progress_if_newer(&path, &progress).unwrap());
        assert_eq!(read_progress(&path).unwrap(), Some(progress));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn rejects_txt_files_above_the_memory_safety_limit() {
        let path = test_path("oversized.txt");
        let file = File::create(&path).unwrap();
        file.set_len(MAX_TXT_FILE_SIZE + 1).unwrap();
        assert!(ensure_txt_size(&file.metadata().unwrap()).is_err());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn collects_all_supported_book_paths_from_arguments() {
        let cwd = Path::new("/tmp/local-books-multi-args");
        let args = vec![
            "app".to_string(),
            "first.epub".to_string(),
            "ignore.png".to_string(),
            "second.txt".to_string(),
            "third.pdf".to_string(),
        ];
        assert_eq!(
            collect_book_paths_from_arguments(&args, cwd),
            vec![
                cwd.join("first.epub"),
                cwd.join("second.txt"),
                cwd.join("third.pdf"),
            ]
        );
    }

    #[test]
    fn batch_import_deduplicates_preserves_order_and_collects_failures() {
        let app_dir = test_path("batch-app");
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.config_mut().identifier = format!(
            "com.dengcb.reader.test.{}",
            app_dir.file_name().unwrap().to_string_lossy()
        );
        let app = tauri::test::mock_builder().build(context).unwrap();

        let first = test_path("alpha.txt");
        let second = test_path("beta.txt");
        let broken = test_path("broken.epub");
        fs::write(&first, "第一章 第一本书").unwrap();
        fs::write(&second, "第一章 第二本书").unwrap();
        fs::write(&broken, b"not a zip archive").unwrap();

        let summary = import_books_batch(
            app.handle(),
            &[first.clone(), broken.clone(), second.clone(), first.clone()],
        );
        assert_eq!(summary.imported, 2);
        assert_eq!(summary.failures.len(), 1);
        assert!(summary.failures[0].0.ends_with("broken.epub"));

        let books = list_recent(app.handle());
        assert_eq!(books.len(), 2);
        // 保持批量导入的先后顺序（先选中的排在更前面）
        let first_title = first.file_stem().unwrap().to_string_lossy().into_owned();
        let second_title = second.file_stem().unwrap().to_string_lossy().into_owned();
        assert_eq!(books[0].title, first_title);
        assert_eq!(books[1].title, second_title);

        // 重命名后再次批量导入同一文件，不覆盖用户自定义书名
        let alpha_id = books[0].book_id.clone();
        update_record(app.handle(), &alpha_id, |record| {
            record.original_title = Some(record.title.clone());
            record.title = "我的自定义书名".to_string();
            Ok(((), true))
        })
        .unwrap();
        let reimport = import_books_batch(app.handle(), &[first.clone(), second.clone()]);
        assert_eq!(reimport.imported, 2);
        assert!(reimport.failures.is_empty());
        let after = list_recent(app.handle());
        let renamed = after.iter().find(|book| book.book_id == alpha_id).unwrap();
        assert_eq!(renamed.title, "我的自定义书名");
        assert_eq!(renamed.original_title.as_deref(), Some(first_title.as_str()));

        let _ = fs::remove_file(&first);
        let _ = fs::remove_file(&second);
        let _ = fs::remove_file(&broken);
        if let Ok(config_dir) = app.path().app_config_dir() {
            let _ = fs::remove_dir_all(config_dir);
        }
        let _ = fs::remove_dir_all(&app_dir);
    }

    #[test]
    fn batch_import_failure_message_summarizes_long_lists() {
        let failures: Vec<(String, String)> = (1..=7)
            .map(|index| (format!("book-{index}.epub"), "损坏".to_string()))
            .collect();
        let partial = format_batch_import_failure_message(3, &failures);
        assert!(partial.contains("已成功导入 3 本图书"));
        assert!(partial.contains("book-5.epub"));
        assert!(!partial.contains("book-6.epub"));
        assert!(partial.contains("其余 2 本文件"));

        let all_failed = format_batch_import_failure_message(0, &failures[..2]);
        assert!(all_failed.contains("以下 2 本图书未能导入"));
        assert!(!all_failed.contains("其余"));
    }
}
