use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{AppHandle, Manager, Runtime};
use zip::ZipArchive;

const MAX_PACKAGE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_ARCHIVE_FILES: usize = 128;
const MAX_ARCHIVE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_ENTRY_BYTES: u64 = 4 * 1024 * 1024;
static INSTALL_COUNTER: AtomicU64 = AtomicU64::new(0);

/// 插件 ID 与站点 ID 共用同一命名空间。内置站点永远不能被外部插件覆盖。
pub const RESERVED_PLUGIN_IDS: &[(&str, &str)] = &[("local", "本地图书")];
pub const RESERVED_PLUGIN_DOMAINS: &[(&str, &str, &str)] =
    &[("local", "本地图书", "atreader.localhost")];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(rename = "sourceType")]
    pub source_type: String,
    #[serde(default)]
    pub site: Option<PluginSiteConfig>,
    #[serde(default)]
    pub capabilities: Option<Value>,
    #[serde(rename = "configSchema", default)]
    pub config_schema: Option<Value>,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub enabled: bool,
}

/// 首绘主题引导：站点 SSR 固定渲染默认主题、其 JS 启动后才把存储偏好写到
/// 主题宿主属性（七猫 .reader-layout-theme[data-theme] 实证），首绘会闪一帧
/// 默认浅色主题。声明此配置后，壳层引导在 documentStart 读站点自身
/// localStorage 并提前写同一属性——与站点 JS 稍后做的完全同一件事。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginBootThemeConfig {
    #[serde(rename = "hostSelector")]
    pub host_selector: String,
    #[serde(rename = "storageKey")]
    pub storage_key: String,
    pub attr: String,
    #[serde(rename = "valuePath")]
    pub value_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginSiteConfig {
    pub domain: Value,
    #[serde(rename = "homeUrl")]
    pub home_url: String,
    /// 书架页 URL（可选）：遥控器主页键长按「回书架」的目标；缺省回退 homeUrl
    #[serde(rename = "shelf", default)]
    pub shelf: Option<String>,
    #[serde(rename = "readerPattern")]
    pub reader_pattern: String,
    #[serde(rename = "bootTheme", default)]
    pub boot_theme: Option<PluginBootThemeConfig>,
    /// 整页导航（MPA）型分栏站点在 manifest 中声明此项为 true，壳层据此将其
    /// reader.css / wide.css 纳入首绘引导快照，消除切章单栏闪双栏。
    #[serde(rename = "readerBoot", default)]
    pub reader_boot: bool,
    /// 阅读页标题行 CSS 选择器：全书进度徽章优先挂到该元素右端。
    #[serde(
        rename = "progressHeaderSelector",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub progress_header_selector: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginInstallConflict {
    pub kind: String,
    pub blocking: bool,
    pub message: String,
    #[serde(default)]
    pub existing_id: Option<String>,
    #[serde(default)]
    pub existing_name: Option<String>,
    #[serde(default)]
    pub existing_version: Option<String>,
    #[serde(default)]
    pub domains: Vec<String>,
}

pub fn validate_plugin_id(plugin_id: &str) -> Result<(), String> {
    if plugin_id.is_empty()
        || plugin_id.len() > 64
        || plugin_id == "."
        || plugin_id == ".."
        || !plugin_id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'_'
        })
    {
        return Err("Invalid plugin ID".to_string());
    }
    Ok(())
}

pub fn validate_plugin_file_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 128
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(format!("Invalid plugin file name: {name}"));
    }
    Ok(())
}

fn validate_plugin_domain(domain: &str) -> Result<(), String> {
    let normalized = domain.strip_prefix("*.").unwrap_or(domain);
    if domain.trim() != domain
        || normalized.is_empty()
        || normalized.len() > 253
        || !normalized.contains('.')
        || normalized.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
    {
        return Err(format!("Invalid plugin domain: {domain}"));
    }
    Ok(())
}

pub fn validate_plugin_manifest(manifest: &PluginInfo) -> Result<(), String> {
    validate_plugin_id(&manifest.id)?;
    if manifest.name.trim().is_empty() || manifest.version.trim().is_empty() {
        return Err("Plugin name and version are required".to_string());
    }
    if manifest.source_type == "web" {
        let site = manifest
            .site
            .as_ref()
            .ok_or("Web plugin manifest is missing site configuration")?;
        let domains: Vec<&str> = match &site.domain {
            Value::String(value) => vec![value],
            Value::Array(values) if !values.is_empty() && values.len() <= 32 => values
                .iter()
                .map(|value| value.as_str().ok_or("Plugin domains must be strings"))
                .collect::<Result<_, _>>()?,
            _ => {
                return Err("Plugin domain must be a string or a non-empty string array".to_string())
            }
        };
        for domain in domains {
            validate_plugin_domain(domain)?;
        }
        let normalized = manifest_domains(manifest);
        for (index, domain) in normalized.iter().enumerate() {
            if normalized
                .iter()
                .skip(index + 1)
                .any(|other| domains_overlap(domain, other))
            {
                return Err(format!("插件清单包含重复或重叠域名：{domain}"));
            }
        }
        let home = tauri::Url::parse(&site.home_url)
            .map_err(|_| "Plugin homeUrl must be a valid URL".to_string())?;
        if !matches!(home.scheme(), "https" | "http") || home.host_str().is_none() {
            return Err("Plugin homeUrl must be an HTTP(S) URL".to_string());
        }
        if site.reader_pattern.is_empty() || site.reader_pattern.len() > 1024 {
            return Err("Plugin readerPattern is invalid".to_string());
        }
    }
    Ok(())
}

pub fn manifest_domains(manifest: &PluginInfo) -> Vec<String> {
    let Some(site) = &manifest.site else {
        return Vec::new();
    };
    let values: Vec<&str> = match &site.domain {
        Value::String(value) => vec![value],
        Value::Array(values) => values.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    values
        .into_iter()
        .map(|value| {
            value
                .trim()
                .trim_start_matches("*.")
                .trim_start_matches('.')
                .to_ascii_lowercase()
        })
        .filter(|value| !value.is_empty())
        .collect()
}

fn domains_overlap(left: &str, right: &str) -> bool {
    left == right || left.ends_with(&format!(".{right}")) || right.ends_with(&format!(".{left}"))
}

/// 对所有安装入口执行同一套命名空间检查。
///
/// - 内置 ID 冲突不可继续；
/// - 已安装的相同外部 ID 可以由用户明确确认后整体替换；
/// - 不同 ID 声明重叠域名会导致运行时无法唯一选出插件，因此不可继续。
pub fn inspect_install_conflicts(
    candidate: &PluginInfo,
    installed: &[PluginInfo],
) -> Vec<PluginInstallConflict> {
    let mut conflicts = Vec::new();

    if let Some((_, name)) = RESERVED_PLUGIN_IDS
        .iter()
        .find(|(id, _)| *id == candidate.id)
    {
        conflicts.push(PluginInstallConflict {
            kind: "reserved-id".to_string(),
            blocking: true,
            message: format!(
                "插件 ID「{}」已由内置插件「{}」使用，请更换插件 ID。",
                candidate.id, name
            ),
            existing_id: Some(candidate.id.clone()),
            existing_name: Some((*name).to_string()),
            existing_version: None,
            domains: Vec::new(),
        });
    }

    let candidate_domains = manifest_domains(candidate);
    if !RESERVED_PLUGIN_IDS
        .iter()
        .any(|(id, _)| *id == candidate.id)
    {
        for (existing_id, existing_name, existing_domain) in RESERVED_PLUGIN_DOMAINS {
            let overlapping: Vec<String> = candidate_domains
                .iter()
                .filter(|candidate_domain| domains_overlap(candidate_domain, existing_domain))
                .cloned()
                .collect();
            if overlapping.is_empty() {
                continue;
            }
            conflicts.push(PluginInstallConflict {
                kind: "domain".to_string(),
                blocking: true,
                message: format!(
                    "站点域名 {} 已与内置插件「{}」重叠；每个网站只能由一个插件接管。",
                    overlapping.join("、"),
                    existing_name
                ),
                existing_id: Some((*existing_id).to_string()),
                existing_name: Some((*existing_name).to_string()),
                existing_version: None,
                domains: overlapping,
            });
        }
    }
    for existing in installed {
        if existing.id == candidate.id {
            conflicts.push(PluginInstallConflict {
                kind: "existing-id".to_string(),
                blocking: false,
                message: format!(
                    "已安装「{}」v{}；继续将完整覆盖现有插件。",
                    existing.name, existing.version
                ),
                existing_id: Some(existing.id.clone()),
                existing_name: Some(existing.name.clone()),
                existing_version: Some(existing.version.clone()),
                domains: Vec::new(),
            });
            // 同 ID 更新允许修改自己的域名，不与旧版本再判一次域名冲突。
            continue;
        }

        let overlapping: Vec<String> = candidate_domains
            .iter()
            .filter(|candidate_domain| {
                manifest_domains(existing)
                    .iter()
                    .any(|existing_domain| domains_overlap(candidate_domain, existing_domain))
            })
            .cloned()
            .collect();
        if overlapping.is_empty() {
            continue;
        }
        conflicts.push(PluginInstallConflict {
            kind: "domain".to_string(),
            blocking: true,
            message: format!(
                "站点域名 {} 已与插件「{}」重叠；每个网站只能由一个插件接管。",
                overlapping.join("、"),
                existing.name
            ),
            existing_id: Some(existing.id.clone()),
            existing_name: Some(existing.name.clone()),
            existing_version: Some(existing.version.clone()),
            domains: overlapping,
        });
    }

    conflicts
}

pub fn get_install_conflicts<R: Runtime>(
    app: &AppHandle<R>,
    candidate: &PluginInfo,
) -> Result<Vec<PluginInstallConflict>, String> {
    let installed = get_installed_plugins(app)?;
    Ok(inspect_install_conflicts(candidate, &installed))
}

pub fn reject_blocking_install_conflicts(
    conflicts: &[PluginInstallConflict],
) -> Result<(), String> {
    let messages: Vec<&str> = conflicts
        .iter()
        .filter(|conflict| conflict.blocking)
        .map(|conflict| conflict.message.as_str())
        .collect();
    if messages.is_empty() {
        Ok(())
    } else {
        Err(messages.join("\n"))
    }
}

pub fn manifest_matches_host(plugin: &PluginInfo, host: &str) -> bool {
    let Some(site) = &plugin.site else {
        return false;
    };
    let domains: Vec<&str> = match &site.domain {
        Value::String(value) => vec![value.as_str()],
        Value::Array(values) => values.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let host = host.to_ascii_lowercase();
    domains.into_iter().any(|domain| {
        let normalized = domain
            .trim()
            .trim_start_matches("*.")
            .trim_start_matches('.')
            .to_ascii_lowercase();
        !normalized.is_empty() && (host == normalized || host.ends_with(&format!(".{normalized}")))
    })
}

pub fn get_plugins_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let config_dir = app
        .path()
        .app_config_dir()
        .map_err(|error| format!("Failed to get app config dir: {error}"))?;
    Ok(config_dir.join("plugins"))
}

pub fn ensure_plugins_dir<R: Runtime>(app: &AppHandle<R>) -> Result<PathBuf, String> {
    let plugins_dir = get_plugins_dir(app)?;
    fs::create_dir_all(&plugins_dir)
        .map_err(|error| format!("Failed to create plugins dir: {error}"))?;
    let metadata = fs::symlink_metadata(&plugins_dir)
        .map_err(|error| format!("Failed to inspect plugins dir: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("Plugin root must be a real directory".to_string());
    }
    plugins_dir
        .canonicalize()
        .map_err(|error| format!("Failed to canonicalize plugins dir: {error}"))
}

pub fn installed_plugin_dir<R: Runtime>(
    app: &AppHandle<R>,
    plugin_id: &str,
) -> Result<PathBuf, String> {
    validate_plugin_id(plugin_id)?;
    let root = ensure_plugins_dir(app)?;
    let path = root.join(plugin_id);
    if path.exists() {
        let metadata = fs::symlink_metadata(&path)
            .map_err(|error| format!("Failed to inspect plugin: {error}"))?;
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err("Installed plugin path must be a real directory".to_string());
        }
        let canonical = path
            .canonicalize()
            .map_err(|error| format!("Failed to canonicalize plugin path: {error}"))?;
        if !canonical.starts_with(&root) {
            return Err("Plugin path escapes plugin root".to_string());
        }
        return Ok(canonical);
    }
    Ok(path)
}

fn validate_archive_path(path: &Path) -> Result<(), String> {
    let mut depth = 0;
    for component in path.components() {
        let Component::Normal(value) = component else {
            return Err("Plugin archive contains an unsafe path".to_string());
        };
        let name = value
            .to_str()
            .ok_or("Plugin archive contains a non-UTF-8 path")?;
        validate_plugin_file_name(name)?;
        depth += 1;
    }
    if depth == 0 || depth > 4 {
        return Err("Plugin archive path is too deeply nested".to_string());
    }
    Ok(())
}

fn is_zip_symlink(mode: Option<u32>) -> bool {
    mode.is_some_and(|value| value & 0o170000 == 0o120000)
}

pub(crate) fn replace_plugin_directory(
    staging: &Path,
    plugin_dir: &Path,
    backup: &Path,
) -> Result<(), String> {
    let had_existing = plugin_dir.exists();
    if had_existing {
        fs::rename(plugin_dir, backup)
            .map_err(|error| format!("Failed to stage existing plugin for replacement: {error}"))?;
    }
    if let Err(error) = fs::rename(staging, plugin_dir) {
        if had_existing {
            let _ = fs::rename(backup, plugin_dir);
        }
        let _ = fs::remove_dir_all(staging);
        return Err(format!("Failed to install validated plugin: {error}"));
    }
    if had_existing {
        let _ = fs::remove_dir_all(backup);
    }
    Ok(())
}

fn remove_plugin_directory(plugin_dir: &Path) -> Result<(), String> {
    if plugin_dir.exists() {
        fs::remove_dir_all(plugin_dir)
            .map_err(|error| format!("Failed to remove plugin: {error}"))?;
    }
    Ok(())
}

pub(crate) const MANIFEST_V2: &str = "manifest.v2.json";
pub(crate) const MANIFEST_V1: &str = "manifest.json";

pub(crate) fn plugin_manifest_name(directory: &Path) -> &'static str {
    let versioned = directory.join(MANIFEST_V2);
    match fs::symlink_metadata(&versioned) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => MANIFEST_V1,
        _ => MANIFEST_V2,
    }
}

pub fn inspect_plugin_package(file_path: &str) -> Result<PluginInfo, String> {
    if Path::new(file_path)
        .extension()
        .and_then(|value| value.to_str())
        .is_none_or(|extension| !extension.eq_ignore_ascii_case("atrd"))
    {
        return Err("Plugin package must use the .atrd extension".to_string());
    }
    let metadata = fs::metadata(file_path)
        .map_err(|error| format!("Failed to inspect plugin package: {error}"))?;
    if !metadata.is_file() || metadata.len() > MAX_PACKAGE_BYTES {
        return Err("Plugin package is not a regular file or is too large".to_string());
    }
    let file = fs::File::open(file_path)
        .map_err(|error| format!("Failed to open plugin file: {error}"))?;
    let mut archive =
        ZipArchive::new(file).map_err(|error| format!("Failed to read plugin archive: {error}"))?;
    if archive.is_empty() || archive.len() > MAX_ARCHIVE_FILES {
        return Err("Plugin archive has an invalid file count".to_string());
    }

    let mut total_size = 0_u64;
    let mut manifest_name = None;
    for index in 0..archive.len() {
        let entry = archive
            .by_index(index)
            .map_err(|error| format!("Failed to inspect archive entry: {error}"))?;
        let enclosed = entry
            .enclosed_name()
            .ok_or("Plugin archive contains an unsafe path")?;
        validate_archive_path(&enclosed)?;
        if let Some(name) = [MANIFEST_V1, MANIFEST_V2]
            .into_iter()
            .find(|name| enclosed == Path::new(name))
        {
            if entry.is_dir() || manifest_name.replace(name).is_some() {
                return Err("插件包必须包含且只包含一份清单".to_string());
            }
        }
        if is_zip_symlink(entry.unix_mode()) {
            return Err("Plugin archive cannot contain symbolic links".to_string());
        }
        if entry.size() > MAX_ENTRY_BYTES {
            return Err("Plugin archive contains an oversized file".to_string());
        }
        total_size = total_size.saturating_add(entry.size());
        if total_size > MAX_ARCHIVE_BYTES {
            return Err("Plugin archive expands beyond the size limit".to_string());
        }
    }

    let mut manifest_file = archive
        .by_name(manifest_name.ok_or("插件包缺少清单")?)
        .map_err(|_| "无法读取插件包清单")?;
    if manifest_file.size() > 256 * 1024 {
        return Err("Plugin manifest is too large".to_string());
    }
    let mut content = String::new();
    manifest_file
        .read_to_string(&mut content)
        .map_err(|error| format!("Failed to read manifest.json: {error}"))?;
    let manifest: PluginInfo = serde_json::from_str(&content)
        .map_err(|error| format!("Invalid manifest.json: {error}"))?;
    validate_plugin_manifest(&manifest)?;
    Ok(manifest)
}

/// A successful first run consumes the bundled seed, including when a newer or edited
/// installation already exists. Explicit uninstallation leaves the receipt intact.
pub fn install_bundled_plugin<R: Runtime>(app: &AppHandle<R>) -> Result<(), String> {
    if !crate::update::github_channel(app) {
        return Ok(());
    }
    let package = app
        .path()
        .resource_dir()
        .map_err(|error| error.to_string())?
        .join("preinstalled/reader.atrd");
    seed_plugin_once(app, &package)
}

fn seed_plugin_once<R: Runtime>(app: &AppHandle<R>, package: &Path) -> Result<(), String> {
    let receipt = ensure_plugins_dir(app)?.join(".preinstall-v1");
    if receipt.try_exists().map_err(|error| error.to_string())? {
        return Ok(());
    }
    let path = package.to_str().ok_or("无效的预装插件路径")?;
    let manifest = inspect_plugin_package(path)?;
    if !installed_plugin_dir(app, &manifest.id)?
        .try_exists()
        .map_err(|error| error.to_string())?
    {
        install_plugin_from_file(app, path)?;
    }
    fs::write(receipt, []).map_err(|error| error.to_string())
}

pub fn install_plugin_from_file<R: Runtime>(
    app: &AppHandle<R>,
    file_path: &str,
) -> Result<PluginInfo, String> {
    let mut manifest = inspect_plugin_package(file_path)?;
    let conflicts = get_install_conflicts(app, &manifest)?;
    reject_blocking_install_conflicts(&conflicts)?;
    let root = ensure_plugins_dir(app)?;
    let plugin_dir = installed_plugin_dir(app, &manifest.id)?;
    let sequence = INSTALL_COUNTER.fetch_add(1, Ordering::Relaxed);
    let staging = root.join(format!(
        ".install-{}-{}-{sequence}",
        manifest.id,
        std::process::id()
    ));
    let backup = root.join(format!(
        ".backup-{}-{}-{sequence}",
        manifest.id,
        std::process::id()
    ));
    fs::create_dir(&staging)
        .map_err(|error| format!("Failed to create plugin staging directory: {error}"))?;

    let extraction = (|| {
        let package_metadata = fs::metadata(file_path)
            .map_err(|error| format!("Failed to re-inspect plugin package: {error}"))?;
        if !package_metadata.is_file() || package_metadata.len() > MAX_PACKAGE_BYTES {
            return Err("Plugin package changed or exceeds the size limit".to_string());
        }
        let file = fs::File::open(file_path)
            .map_err(|error| format!("Failed to reopen plugin file: {error}"))?;
        let mut archive = ZipArchive::new(file)
            .map_err(|error| format!("Failed to read plugin archive: {error}"))?;
        if archive.is_empty() || archive.len() > MAX_ARCHIVE_FILES {
            return Err("Plugin archive has an invalid file count".to_string());
        }
        let mut total_size = 0_u64;
        let mut extracted_size = 0_u64;
        for index in 0..archive.len() {
            let mut entry = archive
                .by_index(index)
                .map_err(|error| format!("Failed to read archive entry: {error}"))?;
            let relative = entry
                .enclosed_name()
                .ok_or("Plugin archive contains an unsafe path")?
                .to_path_buf();
            validate_archive_path(&relative)?;
            if is_zip_symlink(entry.unix_mode()) {
                return Err("Plugin archive cannot contain symbolic links".to_string());
            }
            if entry.size() > MAX_ENTRY_BYTES {
                return Err("Plugin archive contains an oversized file".to_string());
            }
            total_size = total_size.saturating_add(entry.size());
            if total_size > MAX_ARCHIVE_BYTES {
                return Err("Plugin archive expands beyond the size limit".to_string());
            }
            let output = staging.join(relative);
            if entry.is_dir() {
                fs::create_dir_all(&output)
                    .map_err(|error| format!("Failed to create plugin directory: {error}"))?;
            } else {
                if let Some(parent) = output.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|error| format!("Failed to create plugin directory: {error}"))?;
                }
                let mut output_file = fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&output)
                    .map_err(|error| format!("Failed to create plugin file: {error}"))?;
                let copied = io::copy(
                    &mut (&mut entry).take(MAX_ENTRY_BYTES + 1),
                    &mut output_file,
                )
                .map_err(|error| format!("Failed to write plugin file: {error}"))?;
                if copied > MAX_ENTRY_BYTES {
                    return Err("Plugin archive contains an oversized file".to_string());
                }
                extracted_size = extracted_size.saturating_add(copied);
                if extracted_size > MAX_ARCHIVE_BYTES {
                    return Err("Plugin archive expands beyond the size limit".to_string());
                }
                output_file
                    .flush()
                    .map_err(|error| format!("Failed to flush plugin file: {error}"))?;
            }
        }

        let staged_manifest = fs::read_to_string(staging.join(plugin_manifest_name(&staging)))
            .map_err(|error| format!("Failed to verify staged manifest: {error}"))?;
        let staged_info: PluginInfo = serde_json::from_str(&staged_manifest)
            .map_err(|error| format!("Invalid staged manifest: {error}"))?;
        validate_plugin_manifest(&staged_info)?;
        if staged_info.id != manifest.id {
            return Err("Plugin ID changed during installation".to_string());
        }
        let code = staging.join("plugin.js");
        if !code.is_file()
            || fs::symlink_metadata(&code).is_ok_and(|meta| meta.file_type().is_symlink())
        {
            return Err("Plugin package missing a regular plugin.js".to_string());
        }
        Ok(())
    })();

    if let Err(error) = extraction {
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }

    if plugin_manifest_name(&plugin_dir) == MANIFEST_V2
        && plugin_manifest_name(&staging) == MANIFEST_V1
    {
        if let Err(error) = fs::rename(staging.join(MANIFEST_V1), staging.join(MANIFEST_V2)) {
            let _ = fs::remove_dir_all(&staging);
            return Err(format!(
                "Failed to retain the plugin manifest format: {error}"
            ));
        }
    }
    replace_plugin_directory(&staging, &plugin_dir, &backup)?;

    manifest.enabled = true;
    Ok(manifest)
}

pub fn uninstall_plugin<R: Runtime>(app: &AppHandle<R>, plugin_id: &str) -> Result<(), String> {
    let plugin_dir = installed_plugin_dir(app, plugin_id)?;
    remove_plugin_directory(&plugin_dir)
}

pub fn get_installed_plugins<R: Runtime>(app: &AppHandle<R>) -> Result<Vec<PluginInfo>, String> {
    let root = ensure_plugins_dir(app)?;
    let mut plugins = Vec::new();
    for entry in
        fs::read_dir(&root).map_err(|error| format!("Failed to read plugins dir: {error}"))?
    {
        let entry = entry.map_err(|error| format!("Failed to read plugin entry: {error}"))?;
        let kind = entry
            .file_type()
            .map_err(|error| format!("Failed to inspect plugin entry: {error}"))?;
        if !kind.is_dir() || kind.is_symlink() {
            continue;
        }
        let directory_name = entry.file_name();
        let Some(plugin_id) = directory_name.to_str() else {
            continue;
        };
        if validate_plugin_id(plugin_id).is_err() {
            continue;
        }
        let directory = installed_plugin_dir(app, plugin_id)?;
        let manifest_path = directory.join(plugin_manifest_name(&directory));
        let Ok(metadata) = fs::symlink_metadata(&manifest_path) else {
            continue;
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            continue;
        }
        let content = fs::read_to_string(&manifest_path)
            .map_err(|error| format!("Failed to read manifest: {error}"))?;
        if let Ok(mut info) = serde_json::from_str::<PluginInfo>(&content) {
            if info.id != plugin_id || validate_plugin_manifest(&info).is_err() {
                continue;
            }
            info.enabled = true;
            plugins.push(info);
        }
    }
    Ok(plugins)
}

pub fn get_plugin_code<R: Runtime>(app: &AppHandle<R>, plugin_id: &str) -> Result<String, String> {
    let code_path = installed_plugin_dir(app, plugin_id)?.join("plugin.js");
    let metadata = fs::symlink_metadata(&code_path)
        .map_err(|_| format!("Plugin code not found for '{plugin_id}'"))?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("Plugin code must be a regular file".to_string());
    }
    fs::read_to_string(&code_path).map_err(|error| format!("Failed to read plugin code: {error}"))
}

fn read_plugin_styles_directory(styles_dir: &Path) -> Result<BTreeMap<String, String>, String> {
    if !styles_dir.exists() {
        return Ok(BTreeMap::new());
    }
    let metadata = fs::symlink_metadata(styles_dir)
        .map_err(|error| format!("Failed to inspect plugin styles: {error}"))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("Plugin styles path must be a real directory".to_string());
    }

    let mut styles = BTreeMap::new();
    for entry in fs::read_dir(styles_dir)
        .map_err(|error| format!("Failed to read plugin styles: {error}"))?
    {
        let entry = entry.map_err(|error| format!("Failed to read plugin style entry: {error}"))?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !name.ends_with(".css") {
            continue;
        }
        validate_plugin_file_name(&name)?;
        let metadata = fs::symlink_metadata(entry.path())
            .map_err(|error| format!("Failed to inspect plugin style '{name}': {error}"))?;
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err(format!("Plugin style must be a regular file: {name}"));
        }
        if metadata.len() > MAX_ENTRY_BYTES {
            return Err(format!("Plugin style is too large: {name}"));
        }
        let content = fs::read_to_string(entry.path())
            .map_err(|error| format!("Failed to read plugin style '{name}': {error}"))?;
        styles.insert(name, content);
    }
    Ok(styles)
}

/// 读取已安装插件 styles/ 下的 CSS；只返回当前插件目录内的普通文本文件。
pub fn get_plugin_styles<R: Runtime>(
    app: &AppHandle<R>,
    plugin_id: &str,
) -> Result<BTreeMap<String, String>, String> {
    let styles_dir = installed_plugin_dir(app, plugin_id)?.join("styles");
    read_plugin_styles_directory(&styles_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn web_manifest(domain: Value) -> PluginInfo {
        PluginInfo {
            id: "demo-reader".to_string(),
            name: "Demo Reader".to_string(),
            version: "1.2.3".to_string(),
            description: None,
            author: None,
            homepage: None,
            icon: None,
            source_type: "web".to_string(),
            site: Some(PluginSiteConfig {
                domain,
                home_url: "https://example.com/".to_string(),
                shelf: None,
                reader_pattern: "/reader/".to_string(),
                boot_theme: None,
                reader_boot: false,
                progress_header_selector: None,
            }),
            capabilities: None,
            config_schema: None,
            builtin: false,
            enabled: false,
        }
    }

    fn installed_manifest(id: &str, name: &str, domain: Value) -> PluginInfo {
        let mut manifest = web_manifest(domain);
        manifest.id = id.to_string();
        manifest.name = name.to_string();
        manifest.enabled = true;
        manifest
    }

    #[test]
    fn bundled_plugin_preserves_settings_retries_and_respects_uninstallation() {
        use tauri::test::{mock_builder, mock_context, noop_assets};
        let dir = std::env::temp_dir().join(format!("atreader-seed-test-{}", std::process::id()));
        let mut context = mock_context(noop_assets());
        context.config_mut().identifier = dir.to_string_lossy().into_owned();
        let app = mock_builder().build(context).unwrap();
        let handle = app.handle();
        let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugins/weread.atrd");
        crate::settings::update_setting(handle, "global.enabledPlugins", serde_json::json!([]))
            .unwrap();
        crate::settings::update_setting(handle, "sites.weread.zoom", serde_json::json!(1.4))
            .unwrap();
        let before = crate::settings::read_settings(handle).unwrap();

        assert!(seed_plugin_once(handle, &dir.join("missing.atrd")).is_err());
        seed_plugin_once(handle, &package).unwrap();
        let plugins = get_installed_plugins(handle).unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].id, "weread");
        let installed = installed_plugin_dir(handle, "weread").unwrap();
        assert!(installed.join(MANIFEST_V2).is_file());
        assert!(
            !installed.join(MANIFEST_V1).exists(),
            "旧版只读取 manifest.json"
        );
        assert!(manifest_matches_host(&plugins[0], "book.weread.qq.com"));
        assert!(!manifest_matches_host(&plugins[0], "other.example"));
        assert_eq!(crate::settings::read_settings(handle).unwrap(), before);

        let code = installed_plugin_dir(handle, "weread")
            .unwrap()
            .join("plugin.js");
        fs::write(&code, "// locally edited").unwrap();
        fs::remove_file(ensure_plugins_dir(handle).unwrap().join(".preinstall-v1")).unwrap();
        seed_plugin_once(handle, &package).unwrap();
        assert_eq!(fs::read_to_string(code).unwrap(), "// locally edited");
        uninstall_plugin(handle, "weread").unwrap();
        seed_plugin_once(handle, &package).unwrap();
        assert!(get_installed_plugins(handle).unwrap().is_empty());
        install_plugin_from_file(handle, package.to_str().unwrap()).unwrap();
        assert_eq!(crate::settings::read_settings(handle).unwrap(), before);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn install_conflicts_reserve_builtin_ids() {
        let mut candidate = web_manifest(json!("weread.qq.com"));
        candidate.id = "local".to_string();

        let conflicts = inspect_install_conflicts(&candidate, &[]);

        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].kind, "reserved-id");
        assert!(conflicts[0].blocking);
        assert!(conflicts[0].message.contains("内置插件"));
        assert!(reject_blocking_install_conflicts(&conflicts).is_err());
    }

    #[test]
    fn install_conflicts_allow_confirmed_same_id_replacement() {
        let candidate = web_manifest(json!("new.example.com"));
        let installed = installed_manifest("demo-reader", "旧版插件", json!("old.example.com"));

        let conflicts = inspect_install_conflicts(&candidate, &[installed]);

        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].kind, "existing-id");
        assert!(!conflicts[0].blocking);
        assert!(reject_blocking_install_conflicts(&conflicts).is_ok());
    }

    #[test]
    fn install_conflicts_block_equal_and_parent_child_domains() {
        let candidate = web_manifest(json!(["reader.example.com", "same.example.net"]));
        let installed = vec![
            installed_manifest("parent", "父域插件", json!("example.com")),
            installed_manifest("same", "同域插件", json!("same.example.net")),
        ];

        let conflicts = inspect_install_conflicts(&candidate, &installed);

        assert_eq!(conflicts.len(), 2);
        assert!(conflicts.iter().all(|conflict| conflict.blocking));
        assert!(conflicts
            .iter()
            .flat_map(|conflict| conflict.domains.iter())
            .any(|domain| domain == "reader.example.com"));
        assert!(conflicts
            .iter()
            .flat_map(|conflict| conflict.domains.iter())
            .any(|domain| domain == "same.example.net"));
    }

    #[test]
    fn install_conflicts_protect_builtin_domains_under_a_different_id() {
        let mut candidate = web_manifest(json!(["atreader.localhost"]));
        candidate.id = "lookalike".to_string();

        let conflicts = inspect_install_conflicts(&candidate, &[]);

        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].kind, "domain");
        assert_eq!(conflicts[0].existing_id.as_deref(), Some("local"));
        assert!(conflicts[0].blocking);
    }

    #[test]
    fn install_conflicts_allow_unrelated_domains() {
        let candidate = web_manifest(json!("reader.example.com"));
        let installed = installed_manifest("other", "其它插件", json!("example.org"));

        assert!(inspect_install_conflicts(&candidate, &[installed]).is_empty());
    }

    #[test]
    fn manifest_rejects_duplicate_or_overlapping_domains() {
        assert!(validate_plugin_manifest(&web_manifest(json!([
            "example.com",
            "reader.example.com"
        ])))
        .is_err());
        assert!(
            validate_plugin_manifest(&web_manifest(json!(["example.com", "example.com"]))).is_err()
        );
    }

    #[test]
    fn runtime_style_reader_returns_named_css_files_only() {
        let directory = std::env::temp_dir().join(format!(
            "wxrd-style-reader-{}-{}",
            std::process::id(),
            INSTALL_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("reader.css"), "body { overflow: hidden; }").unwrap();
        fs::write(directory.join("notes.txt"), "ignored").unwrap();

        let styles = read_plugin_styles_directory(&directory).unwrap();
        assert_eq!(styles.len(), 1);
        assert_eq!(
            styles.get("reader.css").map(String::as_str),
            Some("body { overflow: hidden; }")
        );

        fs::remove_dir_all(directory).unwrap();
    }

    fn temporary_archive(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "wxrd-plugin-{label}-{}-{}.atrd",
            std::process::id(),
            INSTALL_COUNTER.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn write_archive(path: &Path, files: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let mut archive = ZipWriter::new(file);
        for (name, content) in files {
            archive
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            archive.write_all(content).unwrap();
        }
        archive.finish().unwrap();
    }

    #[test]
    fn plugin_ids_cannot_escape_root() {
        for value in ["../demo", "/demo", "demo/child", "demo\\child", ".."] {
            assert!(
                validate_plugin_id(value).is_err(),
                "{value} should be rejected"
            );
        }
        assert!(validate_plugin_id("fanqie-reader_2").is_ok());
        assert!(validate_plugin_id("").is_err());
        assert!(validate_plugin_id("Uppercase").is_err());
        assert!(validate_plugin_id(&"a".repeat(65)).is_err());
        assert!(validate_plugin_id(&"a".repeat(64)).is_ok());
    }

    #[test]
    fn editor_file_names_are_flat_and_portable() {
        assert!(validate_plugin_file_name("theme.css").is_ok());
        assert!(validate_plugin_file_name("../theme.css").is_err());
        assert!(validate_plugin_file_name("styles/theme.css").is_err());
        assert!(validate_plugin_file_name("plugin name.js").is_err());
        assert!(validate_plugin_file_name(&"a".repeat(129)).is_err());
        assert!(validate_plugin_file_name("plugin.min-2_js").is_ok());
    }

    #[test]
    fn domains_cannot_expand_to_an_entire_public_suffix() {
        assert!(validate_plugin_domain("fanqienovel.com").is_ok());
        assert!(validate_plugin_domain("*.example.com").is_ok());
        for value in [
            "com",
            "https://example.com",
            "../example.com",
            ".example.com",
            "-bad.example.com",
            "bad-.example.com",
            " example.com",
        ] {
            assert!(
                validate_plugin_domain(value).is_err(),
                "{value} should be rejected"
            );
        }
    }

    #[test]
    fn web_manifest_validation_covers_required_site_contract() {
        assert!(validate_plugin_manifest(&web_manifest(json!("example.com"))).is_ok());
        assert!(
            validate_plugin_manifest(&web_manifest(json!(["example.com", "*.reader.test"])))
                .is_ok()
        );

        let mut missing_site = web_manifest(json!("example.com"));
        missing_site.site = None;
        assert!(validate_plugin_manifest(&missing_site).is_err());

        let mut empty_name = web_manifest(json!("example.com"));
        empty_name.name = "  ".to_string();
        assert!(validate_plugin_manifest(&empty_name).is_err());

        let mut non_http = web_manifest(json!("example.com"));
        non_http.site.as_mut().unwrap().home_url = "file:///tmp/book".to_string();
        assert!(validate_plugin_manifest(&non_http).is_err());

        let mut empty_pattern = web_manifest(json!("example.com"));
        empty_pattern.site.as_mut().unwrap().reader_pattern.clear();
        assert!(validate_plugin_manifest(&empty_pattern).is_err());

        assert!(validate_plugin_manifest(&web_manifest(json!([]))).is_err());
        assert!(validate_plugin_manifest(&web_manifest(json!(["example.com", 7]))).is_err());
        assert!(validate_plugin_manifest(&web_manifest(json!(vec!["a.example.com"; 33]))).is_err());

        let mut local = web_manifest(json!(null));
        local.source_type = "local".to_string();
        local.site = None;
        assert!(validate_plugin_manifest(&local).is_ok());
    }

    #[test]
    fn host_matching_is_case_insensitive_and_label_bounded() {
        let plugin = web_manifest(json!(["Example.COM", "*.Reader.Example.NET"]));
        assert!(manifest_matches_host(&plugin, "EXAMPLE.COM"));
        assert!(manifest_matches_host(&plugin, "book.example.com"));
        assert!(manifest_matches_host(&plugin, "reader.example.net"));
        assert!(manifest_matches_host(&plugin, "a.reader.example.net"));
        assert!(!manifest_matches_host(&plugin, "evilexample.com"));
        assert!(!manifest_matches_host(&plugin, "example.com.attacker.test"));

        let mut without_site = plugin.clone();
        without_site.site = None;
        assert!(!manifest_matches_host(&without_site, "example.com"));
    }

    #[test]
    fn valid_package_inspection_returns_the_validated_manifest() {
        let path = temporary_archive("valid");
        let manifest = serde_json::to_vec(&web_manifest(json!("example.com"))).unwrap();
        write_archive(
            &path,
            &[
                ("manifest.json", &manifest),
                ("plugin.js", b"export default class Demo {}"),
            ],
        );

        let inspected = inspect_plugin_package(path.to_str().unwrap()).unwrap();
        assert_eq!(inspected.id, "demo-reader");
        assert_eq!(inspected.site.unwrap().home_url, "https://example.com/");
        let _ = fs::remove_file(path);
    }

    #[test]
    fn package_inspection_rejects_wrong_extension_empty_zip_and_missing_manifest() {
        let wrong_extension = std::env::temp_dir().join(format!(
            "wxrd-plugin-wrong-{}-{}.zip",
            std::process::id(),
            INSTALL_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&wrong_extension, b"not used").unwrap();
        assert!(inspect_plugin_package(wrong_extension.to_str().unwrap()).is_err());
        let _ = fs::remove_file(wrong_extension);

        let empty = temporary_archive("empty");
        ZipWriter::new(fs::File::create(&empty).unwrap())
            .finish()
            .unwrap();
        assert!(inspect_plugin_package(empty.to_str().unwrap()).is_err());
        let _ = fs::remove_file(empty);

        let missing = temporary_archive("missing-manifest");
        write_archive(&missing, &[("plugin.js", b"export default {}")]);
        assert!(inspect_plugin_package(missing.to_str().unwrap()).is_err());
        let _ = fs::remove_file(missing);
    }

    #[test]
    fn package_inspection_rejects_oversized_entries_and_deep_paths() {
        let oversized = temporary_archive("oversized-entry");
        let content = vec![b'x'; MAX_ENTRY_BYTES as usize + 1];
        write_archive(&oversized, &[("large.js", &content)]);
        assert!(inspect_plugin_package(oversized.to_str().unwrap()).is_err());
        let _ = fs::remove_file(oversized);

        let deep = temporary_archive("deep-path");
        write_archive(&deep, &[("a/b/c/d/e.js", b"deep")]);
        assert!(inspect_plugin_package(deep.to_str().unwrap()).is_err());
        let _ = fs::remove_file(deep);
    }

    #[test]
    fn abnormal_archive_paths_are_rejected() {
        let path = std::env::temp_dir().join(format!(
            "wxrd-malformed-plugin-{}-{}.atrd",
            std::process::id(),
            INSTALL_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let file = fs::File::create(&path).unwrap();
        let mut archive = ZipWriter::new(file);
        archive
            .start_file("../escape.js", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(b"escape").unwrap();
        archive.finish().unwrap();
        assert!(inspect_plugin_package(path.to_str().unwrap()).is_err());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn archive_file_count_limit_is_enforced() {
        let path = std::env::temp_dir().join(format!(
            "wxrd-too-many-plugin-files-{}-{}.atrd",
            std::process::id(),
            INSTALL_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let file = fs::File::create(&path).unwrap();
        let mut archive = ZipWriter::new(file);
        for index in 0..=MAX_ARCHIVE_FILES {
            archive
                .start_file(format!("file-{index}.js"), SimpleFileOptions::default())
                .unwrap();
        }
        archive.finish().unwrap();
        assert!(inspect_plugin_package(path.to_str().unwrap()).is_err());
        let _ = fs::remove_file(path);
    }

    #[test]
    fn zip_symbolic_links_are_rejected() {
        assert!(is_zip_symlink(Some(0o120777)));
        assert!(!is_zip_symlink(Some(0o100644)));
        assert!(!is_zip_symlink(None));
    }

    #[test]
    fn failed_replacement_restores_the_previous_plugin() {
        let root = std::env::temp_dir().join(format!(
            "wxrd-plugin-rollback-{}-{}",
            std::process::id(),
            INSTALL_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let plugin_dir = root.join("plugins").join("fanqie");
        let missing_staging = root.join("plugins").join("missing-staging");
        let backup = root.join("plugins").join("backup");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(plugin_dir.join("plugin.js"), "old").unwrap();

        assert!(replace_plugin_directory(&missing_staging, &plugin_dir, &backup).is_err());
        assert_eq!(
            fs::read_to_string(plugin_dir.join("plugin.js")).unwrap(),
            "old"
        );
        assert!(!backup.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn successful_replacement_removes_old_version_and_backup() {
        let root = std::env::temp_dir().join(format!(
            "wxrd-plugin-success-{}-{}",
            std::process::id(),
            INSTALL_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let plugin_dir = root.join("plugins").join("fanqie");
        let staging = root.join("plugins").join("staging");
        let backup = root.join("plugins").join("backup");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::create_dir_all(&staging).unwrap();
        fs::write(plugin_dir.join("plugin.js"), "old").unwrap();
        fs::write(staging.join("plugin.js"), "new").unwrap();

        replace_plugin_directory(&staging, &plugin_dir, &backup).unwrap();
        assert_eq!(
            fs::read_to_string(plugin_dir.join("plugin.js")).unwrap(),
            "new"
        );
        assert!(!staging.exists());
        assert!(!backup.exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn uninstall_keeps_reading_progress_outside_the_plugin_root() {
        let root = std::env::temp_dir().join(format!(
            "wxrd-plugin-progress-{}-{}",
            std::process::id(),
            INSTALL_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let plugin_dir = root.join("plugins").join("fanqie");
        let progress_file = root
            .join("reading-progress")
            .join("fanqie")
            .join("url-hash.json");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::create_dir_all(progress_file.parent().unwrap()).unwrap();
        fs::write(plugin_dir.join("plugin.js"), "plugin").unwrap();
        fs::write(&progress_file, "123").unwrap();

        remove_plugin_directory(&plugin_dir).unwrap();
        assert!(!plugin_dir.exists());
        assert_eq!(fs::read_to_string(&progress_file).unwrap(), "123");
        let _ = fs::remove_dir_all(root);
    }
}
