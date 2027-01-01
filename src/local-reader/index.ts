import { AppRuntime } from '../scripts/core/app_runtime';
import { registerSameOriginPointerDocument } from '../scripts/core/iframe_keyboard';
import { createSiteContext } from '../scripts/core/site_context';
import { setLocalReaderController, type LocalReaderController } from '../scripts/core/local_runtime_bridge';
import { settingsStore } from '../scripts/core/settings_store';
import { buildCodeActionMap, resolveShortcutTokens, type ShortcutCatalog } from '../scripts/core/shortcuts';
import { invoke, listen, logToFile, waitForTauri } from '../scripts/core/tauri';
import type { Chapter, PluginAPI } from '../scripts/core/plugin_types';
import { EPUB_DOCUMENT_TYPES, chapterBreakCss as buildChapterBreakCss, sanitizeEpubMarkup, wrapSvgSpineDocument } from './epub_security';
import { resolveLocalKeyboardAction, shouldHandleLocalKeyboardAction } from './keyboard';
import { computeBookFraction, computeChapterPageProgress, locateBookFraction } from './progress';
import { PositionHistory } from './position_history';
import { RangedFile } from './ranged_file';
import { PDF_CHAPTER_HEADING, splitTxtChapters, txtChapterToXHTML, type TxtChapter } from './txt';
import { buildToc, findTopLevelGroup, type FlatTocItem, type TocTreeNode } from './toc';

// 固定提交的上游原生 ES modules；源码与 LICENSE 位于 third-party/foliate-js。
// @ts-expect-error vendored JavaScript module has no TypeScript declarations
import { EPUB } from '../../third-party/foliate-js/epub.js';
// @ts-expect-error vendored JavaScript module has no TypeScript declarations
import { MOBI } from '../../third-party/foliate-js/mobi.js';
// @ts-expect-error vendored JavaScript module has no TypeScript declarations
import * as CFI from '../../third-party/foliate-js/epubcfi.js';
import '../../third-party/foliate-js/paginator.js';
import '../../third-party/foliate-js/fixed-layout.js';

type LocalBookFormat = 'txt' | 'epub' | 'mobi' | 'pdf';

interface LocalBookMetadata {
  bookId: string;
  format: LocalBookFormat;
  title: string;
  fileSize: number;
  modifiedAt: number;
  lastOpenedAt: number;
  fixedLayout: boolean;
}

interface LocalProgress {
  format: LocalBookFormat;
  cfi?: string;
  sectionIndex: number;
  sectionFraction: number;
  bookFraction?: number;
  chapterId: string;
  characterOffset?: number;
  updatedAt: number;
}

interface TocItem {
  label: string | Record<string, string>;
  href: string;
  subitems?: TocItem[];
}

interface BookSection {
  id?: string;
  cfi?: string;
  size?: number;
  linear?: string;
  load(): string | Promise<string>;
  unload?(): void;
  createDocument?(): Document | Promise<Document>;
  resolveHref?(href: string): string;
}

interface FoliateBook {
  sections: BookSection[];
  toc?: TocItem[];
  metadata?: { title?: string | Record<string, string>; language?: string };
  rendition?: { layout?: string };
  transformTarget?: EventTarget;
  dir?: string;
  resolveHref?(href: string): { index: number; anchor?: (doc: Document) => Node | Range | number | null } | null;
  resolveCFI?(cfi: string): { index: number; anchor?: (doc: Document) => Node | Range | number | null } | null;
  /** foliate-js 的 EPUB/MOBI 提供内嵌封面提取；TXT/PDF 自建 book 无此方法 */
  getCover?(): Promise<Blob | null>;
  destroy?(): void;
}

interface RelocateDetail {
  reason?: string;
  range?: Range;
  index: number;
  fraction?: number;
  size?: number;
}

interface RendererElement extends HTMLElement {
  open(book: FoliateBook): void;
  goTo(target: { index: number; anchor?: unknown }): Promise<void>;
  next(): Promise<void>;
  prev(): Promise<void>;
  nextSection?(): Promise<void>;
  prevSection?(): Promise<void>;
  setStyles?(styles: string | [string, string]): void;
  destroy?(): void;
  /** foliate-paginator 公开 getter；固定版式渲染器无此属性。 */
  readonly page?: number;
  readonly pages?: number;
}

interface LocalTypography {
  columnMode: 'single' | 'double';
  theme: 'light' | 'dark';
  fontFamily: string;
  fontSize: number;
  lineHeight: number;
  paragraphSpacing: number;
  pagePaddingX: number;
  /** 文字亮度（深色主题生效）：柔和/标准/高亮，对齐微信读书样式面板档位。 */
  textBrightness: number;
  /** 背景黑度（深色主题生效）：柔黑/深黑/纯黑，对齐微信读书样式面板档位。 */
  backgroundBlackness: string;
}

// 系统默认字体：macOS 解析为苹方，Windows 解析为 Segoe UI + 微软雅黑，
// 无版权依赖，也无需缓存内置字体。
const SYSTEM_FONT = 'system-ui, -apple-system, PingFang SC, Microsoft YaHei, sans-serif';

// 文字亮度/背景黑度档位与微信读书样式面板（weread_style_panel.ts）完全一致。
const TEXT_BRIGHTNESS_PRESETS = [
  { label: '柔和', value: 1.1 },
  { label: '标准', value: 1.35 },
  { label: '高亮', value: 2.2 },
] as const;
const DEFAULT_TEXT_BRIGHTNESS = 1.35;
// 文字亮度直接定色（不做 brightness 叠加，旧基色近白会饱和看不出差异）：
// 柔和暗灰 / 标准暖白（原默认）/ 高亮纯白。键沿用亮度档位值。
const TEXT_BRIGHTNESS_COLORS: Record<number, string> = {
  1.1: '#a8a59d',
  1.35: '#dedbd2',
  2.2: '#ffffff',
};

const READING_BACKGROUND_PRESETS = [
  { label: '柔黑', value: '#232428' },
  { label: '深黑', value: '#16171a' },
  { label: '纯黑', value: '#000000' },
] as const;
const DEFAULT_READING_BACKGROUND = '#16171a';

const DEFAULT_TYPOGRAPHY: LocalTypography = {
  columnMode: 'double',
  theme: 'light',
  fontFamily: SYSTEM_FONT,
  fontSize: 28,
  lineHeight: 1.8,
  paragraphSpacing: 1,
  pagePaddingX: 20,
  textBrightness: DEFAULT_TEXT_BRIGHTNESS,
  backgroundBlackness: DEFAULT_READING_BACKGROUND,
};

// 正文默认细体：macOS 苹方/宋体、Windows 雅黑均有 Light 字重可用；
// 个别无 Light 变体的字体会由浏览器回退到最接近字重，属可接受的降级。
const CONTENT_FONT_WEIGHT = 300;

// 滑杆已选进度填充：把当前值换算成百分比写入 --fill，驱动轨道渐变。
const paintRangeFill = (input: HTMLInputElement): void => {
  const min = Number(input.min || 0);
  const max = Number(input.max || 100);
  const value = Number(input.value);
  const pct = max > min ? ((value - min) / (max - min)) * 100 : 0;
  input.style.setProperty('--fill', `${Math.min(100, Math.max(0, pct))}%`);
};

const LOCAL_FONTS = new Set([
  SYSTEM_FONT,
  'Songti SC, STSong, serif',
  'Kaiti SC, STKaiti, serif',
  'PingFang SC, Microsoft YaHei, sans-serif',
]);

const boundedNumber = (value: unknown, min: number, max: number, fallback: number): number => {
  const parsed = Number(value);
  return Number.isFinite(parsed) ? Math.min(max, Math.max(min, parsed)) : fallback;
};

const element = <T extends HTMLElement>(id: string): T => {
  const value = document.getElementById(id);
  if (!value) throw new Error(`缺少本地阅读界面元素：${id}`);
  return value as T;
};

const errorMessage = (error: unknown): string =>
  error instanceof Error ? error.message : String(error);

const localReaderLog = (stage: string, details?: Record<string, unknown>): void => {
  const suffix = details ? ` ${JSON.stringify(details)}` : '';
  const message = `[LocalReader] ${stage}${suffix}`;
  console.info(message);
  logToFile(message);
};

const localReaderError = (message: string): string => {
  if (/DRM/i.test(message)) {
    return '暂不支持受 DRM 保护的电子书，请使用无 DRM 的文件';
  }
  if (/Failed to load package document|No package document defined/i.test(message)) {
    return 'EPUB 缺少可读取的 package 文档';
  }
  if (/Failed to load section|Failed to load resource/i.test(message)) {
    return 'EPUB 章节资源无法读取';
  }
  if (/Invalid (?:archive|zip)|End of central directory|central directory/i.test(message)) {
    return 'EPUB 文件损坏或不是有效的 EPUB 文件';
  }
  if (
    /Missing MOBI header|Unknown compression type|Invalid (?:HUFF|CDIC|INDX|TAGX|FDST)(?: record| section)|Record index out of bounds/i.test(message)
  ) {
    return 'MOBI 文件损坏或不是有效的 MOBI/AZW3 文件';
  }
  if (/MISSING:/i.test(message)) return '图书文件已不存在';
  return message;
};

const EPUB_OPTIONAL_TEXT_ENTRIES = new Set([
  'META-INF/encryption.xml',
  'META-INF/com.apple.ibooks.display-options.xml',
  'META-INF/com.kobobooks.display-options.xml',
]);

const fetchChecked = async (url: string, stage = 'request'): Promise<Response> => {
  const response = await fetch(url);
  if (response.ok) return response;
  let message = `${response.status} ${response.statusText}`;
  try {
    const body = await response.text();
    message = (JSON.parse(body) as { error?: string }).error ?? message;
  } catch { /* noop */ }
  localReaderLog('request_failed', {
    stage,
    url,
    status: response.status,
    message,
  });
  throw new Error(localReaderError(message));
};

const withTimeout = <T>(promise: Promise<T>, milliseconds: number, message: string): Promise<T> => {
  let timer: ReturnType<typeof setTimeout> | null = null;
  const timeout = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(message)), milliseconds);
  });
  return Promise.race([promise, timeout]).finally(() => {
    if (timer) clearTimeout(timer);
  });
};

const createTxtBook = (chapters: TxtChapter[], title: string): FoliateBook => {
  const urls = new Map<number, string>();
  const parser = new DOMParser();
  const sections: BookSection[] = chapters.map((chapter, index) => ({
    id: chapter.id,
    cfi: CFI.fake.fromIndex(index),
    // size 只用于分页器跨章进度权重，字符数近似即可——逐章 TextEncoder
    // 全量编码是开书时的一次性 CPU/内存峰值（百万字书多一轮全量转码，
    // 2026-11 审计 L-P2-4）。
    size: chapter.text.length,
    load: () => {
      const old = urls.get(index);
      if (old) URL.revokeObjectURL(old);
      const url = URL.createObjectURL(new Blob([txtChapterToXHTML(chapter)], { type: 'application/xhtml+xml' }));
      urls.set(index, url);
      return url;
    },
    unload: () => {
      const url = urls.get(index);
      if (url) URL.revokeObjectURL(url);
      urls.delete(index);
    },
    createDocument: () => parser.parseFromString(txtChapterToXHTML(chapter), 'application/xhtml+xml'),
  }));
  return {
    sections,
    dir: 'ltr',
    metadata: { title, language: 'zh-CN' },
    toc: chapters.map((chapter, index) => ({ label: chapter.title, href: `txt:${index}` })),
    resolveHref: (href: string) => {
      const match = href.match(/^txt:(\d+)$/);
      return match ? { index: Number(match[1]), anchor: () => 0 } : null;
    },
    resolveCFI: (cfi: string) => {
      const parts = CFI.parse(cfi);
      const index = CFI.fake.toIndex((parts.parent ?? parts).shift());
      return { index, anchor: (doc: Document) => CFI.toRange(doc, parts) };
    },
    destroy: () => {
      for (const url of urls.values()) URL.revokeObjectURL(url);
      urls.clear();
    },
  };
};

class LocalReader implements LocalReaderController {
  private readonly bookId: string;
  private metadata: LocalBookMetadata | null = null;
  private book: FoliateBook | null = null;
  private renderer: RendererElement | null = null;
  private typography: LocalTypography = { ...DEFAULT_TYPOGRAPHY };
  private pluginAPI: PluginAPI | null = null;
  private unsubscribeSettings: (() => void) | null = null;
  private unsubscribeShortcuts: (() => void) | null = null;
  private ready = false;
  private fixedLayout = false;
  private currentSection = 0;
  private currentFraction = 0;
  private currentCFI: string | undefined;
  private currentCharacterOffset: number | undefined;
  private currentPage = 1;
  private totalPages = 1;
  private lastEpubError: string | null = null;
  private lastProgressUpdatedAt = 0;
  private toc: FlatTocItem[] = [];
  private tocTree: TocTreeNode[] = [];
  /** 各 spine 文档自带的 <title>（如「版权信息」「作者序（美国版）」）：
   * 目录未覆盖的文档用它做导航栏章节名的诚实兜底。 */
  private sectionTitles = new Map<number, string>();
  private tocRendered = false;
  /** 章节面板打开时的遥控/键盘光标行（null＝面板未开或无可见行）。 */
  private panelCursor: HTMLButtonElement | null = null;
  /** 当前 section 内各目录项的锚点节点，用于区分同文件内的多个章节。 */
  private sectionAnchors: Array<{ position: number; node: Node }> | null = null;
  private currentRange: Range | null = null;
  /** 目录点击意图：导航完成后直接采用所点目录项，不依赖可见范围反推。 */
  private overrideTocPosition: number | null = null;
  private readonly positionHistory = new PositionHistory<LocalProgress>();
  private saveTimer: ReturnType<typeof setTimeout> | null = null;
  private runtime: AppRuntime | null = null;
  private keyHandler: ((event: KeyboardEvent) => void) | null = null;
  private remoteMenuHoldTimer: ReturnType<typeof setTimeout> | null = null;
  private remoteMenuUnlisten: (() => void) | null = null;
  private menuActionUnlisten: (() => void) | null = null;
  /** 菜单键按下的墙钟时刻：定时器被系统节流时在释放按墙钟补判长按 */
  private remoteMenuPressedAt = 0;
  /** 音量/返回/主页的按住计时（按钮 → 定时器+按下时刻），与远程站点同款 0.5s 分流 */
  private holdTimers = new Map<string, { timer: ReturnType<typeof setTimeout>; pressedAt: number }>();
  /** 拦截 contextmenu（遥控器菜单键会引发 WebKit 默认菜单；iframe 内需单独挂） */
  private contextMenuGuard: ((event: MouseEvent) => void) | null = null;
  private contextMenuGuardObserver: MutationObserver | null = null;
  /** 封闭 Shadow DOM 内章节 iframe 的指针事件登记表（按 doc 索引，销毁或卸载时回收） */
  private sectionPointerDocs = new Map<Document, () => void>();
  private visibilityHandler: (() => void) | null = null;
  private resizeHandler: (() => void) | null = null;
  private destroyed = false;

  constructor(bookId: string) {
    this.bookId = bookId;
  }

  async initialize(): Promise<void> {
    localReaderLog('initialize_start', { bookId: this.bookId });
    localReaderLog('tauri_wait_start', { bookId: this.bookId });
    await waitForTauri();
    localReaderLog('tauri_api_state', { bookId: this.bookId, available: Boolean(window.__TAURI__) });
    if (!window.__TAURI__) throw new Error('本地阅读服务尚未就绪，请重新打开图书');
    await withTimeout(settingsStore.init(), 8_000, '本地阅读初始化超时，请重新打开图书');
    localReaderLog('settings_ready', { bookId: this.bookId });
    this.metadata = await withTimeout(
      invoke<LocalBookMetadata>('get_local_book', { bookId: this.bookId }),
      8_000,
      '读取本地图书信息超时，请重新打开图书',
    );
    localReaderLog('metadata_loaded', {
      bookId: this.bookId,
      format: this.metadata.format,
      fileSize: this.metadata.fileSize,
      fixedLayout: this.metadata.fixedLayout,
    });
    this.fixedLayout = this.metadata.fixedLayout;
    this.typography = this.readTypography();
    // TXT 与 PDF 共用文字流管线：PDF 已在壳层提取为纯文本（/text 端点）
    this.book = this.metadata.format === 'txt' || this.metadata.format === 'pdf'
      ? await this.loadTxtBook()
      : this.metadata.format === 'mobi'
        ? await this.loadMobiBook()
        : await this.loadEpubBook();
    localReaderLog('book_loaded', {
      bookId: this.bookId,
      format: this.metadata.format,
      sections: this.book.sections.length,
    });
    this.fixedLayout = this.book.rendition?.layout === 'pre-paginated' || this.fixedLayout;
    const toc = buildToc(this.book.toc ?? []);
    this.toc = toc.flat;
    this.tocTree = toc.tree;
    // MOBI6 目录项是 filepos: 锚点，init 时注入的 <a id="fileposN"> 可据此在
    // 同 section 内区分多章；KF8 的 kindle:pos: 无对应 DOM id，保持无 hash。
    for (const item of this.toc) {
      const match = item.href.match(/^filepos:(\d+)$/);
      if (match) item.hash = `filepos${match[1]}`;
    }
    await this.resolveTocIndices();
    this.createRenderer();
    localReaderLog('renderer_created', { bookId: this.bookId, fixedLayout: this.fixedLayout });
    this.bindUI();
    this.applyTypography();
    this.applyNavbarVisibility();
    this.applyToolbarVisibility();
    // 键盘监听必须在 restorePosition 之前就绪：恢复位置会触发首个 section
    // 加载，onSectionLoad 按 keyHandler 是否存在决定是否给章节 iframe 挂
    // keydown；拖选进行中按方向键才不会失灵（2026-11 审计 L-P2-7）。
    this.setupKeyboard();
    this.setupRemoteMenuHold();
    this.setupMenuActionListener();
    await this.restorePosition();
    localReaderLog('position_restored', { bookId: this.bookId });
    this.ready = true;
    setLocalReaderController(this);
    this.runtime = new AppRuntime('local');
    await this.runtime.initialize();
    this.unsubscribeSettings = settingsStore.subscribe(() => {
      this.typography = this.readTypography();
      this.applyTypography();
      this.applyNavbarVisibility();
      this.applyToolbarVisibility();
    });
    this.updateTitles();
    this.hideLoading();
    // 阅读页就绪后再后台提取封面，不占开书关键路径
    void this.saveBookCover();
    window.__ATREADER_RUNTIME__ = this;
  }

  private readTypography(): LocalTypography {
    const config = settingsStore.getPluginConfig('local');
    const fontFamily = typeof config.fontFamily === 'string' && LOCAL_FONTS.has(config.fontFamily)
      ? config.fontFamily
      : DEFAULT_TYPOGRAPHY.fontFamily;
    return {
      columnMode: config.columnMode === 'single' ? 'single' : 'double',
      theme: config.theme === 'dark' ? 'dark' : 'light',
      fontFamily,
      fontSize: boundedNumber(config.fontSize, 20, 36, DEFAULT_TYPOGRAPHY.fontSize),
      lineHeight: boundedNumber(config.lineHeight, 1.3, 2.5, DEFAULT_TYPOGRAPHY.lineHeight),
      paragraphSpacing: boundedNumber(config.paragraphSpacing, 0, 2.5, DEFAULT_TYPOGRAPHY.paragraphSpacing),
      pagePaddingX: boundedNumber(config.pagePaddingX, 0, 60, DEFAULT_TYPOGRAPHY.pagePaddingX),
      textBrightness: TEXT_BRIGHTNESS_PRESETS.some(preset => preset.value === config.textBrightness)
        ? (config.textBrightness as number)
        : DEFAULT_TEXT_BRIGHTNESS,
      backgroundBlackness: READING_BACKGROUND_PRESETS.some(preset => preset.value === config.backgroundBlackness)
        ? (config.backgroundBlackness as string)
        : DEFAULT_READING_BACKGROUND,
    };
  }

  /**
   * 封面缓存：EPUB/MOBI 由 foliate-js 提取内嵌封面，缩放为 ≤320×480 JPEG
   * 经 save_local_book_cover 落盘（Rust 侧已存在即跳过，删除图书时一并清理）。
   * TXT/PDF 无封面，书架回退占位封面。失败只落日志，不影响阅读。
   */
  private async saveBookCover(): Promise<void> {
    try {
      const format = this.metadata?.format;
      if (format !== 'epub' && format !== 'mobi') return;
      const blob = await this.book?.getCover?.();
      if (!blob || this.destroyed) return;
      const bitmap = await createImageBitmap(blob);
      const scale = Math.min(1, 320 / bitmap.width, 480 / bitmap.height);
      const width = Math.max(1, Math.round(bitmap.width * scale));
      const height = Math.max(1, Math.round(bitmap.height * scale));
      const canvas = document.createElement('canvas');
      canvas.width = width;
      canvas.height = height;
      const context = canvas.getContext('2d');
      if (!context) return;
      context.drawImage(bitmap, 0, 0, width, height);
      bitmap.close();
      const dataUrl = canvas.toDataURL('image/jpeg', 0.85);
      if (this.destroyed) return;
      await invoke('save_local_book_cover', { bookId: this.bookId, dataUrl });
    } catch (error) {
      localReaderLog('cover_extract_failed', { bookId: this.bookId, error: errorMessage(error) });
    }
  }

  private async loadTxtBook(): Promise<FoliateBook> {
    const response = await fetchChecked(`/local/books/${this.bookId}/text`, 'txt.text');
    const isPdf = this.metadata!.format === 'pdf';
    const chapters = splitTxtChapters(
      await response.text(), this.metadata!.title, isPdf ? [PDF_CHAPTER_HEADING] : []);
    localReaderLog('txt_loaded', { bookId: this.bookId, chapters: chapters.length });
    return createTxtBook(chapters, this.metadata!.title);
  }

  private async loadMobiBook(): Promise<FoliateBook> {
    // 惰性区间读取：mobi.js 只按 slice 取数，不再整本拉进内存（15MB 书实测
    // 整本传输 3~6 秒，100MB 书将达 30 秒+）。MOBI6 会在 open 时按记录顺序
    // 解压全书（~4KB/段），逐段发请求会产生数千次小请求，因此按 4MB 窗口
    // 顺序预读：头部探测与 MOBI6 的顺序解压各命中一两窗，KF8 按节取整窗。
    const fileUrl = `/local/books/${this.bookId}/file`;
    const WINDOW_BYTES = 4 * 1024 * 1024;
    const size = this.metadata!.fileSize;
    let windowStart = 0;
    let window: ArrayBuffer | null = null;
    const file = new RangedFile(async (start, end) => {
      if (!window || start < windowStart || end > windowStart + window.byteLength) {
        const response = await fetchChecked(
          `${fileUrl}?start=${start}&end=${Math.min(size, Math.max(end, start + WINDOW_BYTES))}`,
          'mobi.slice',
        );
        window = await response.arrayBuffer();
        windowStart = start;
      }
      return window.slice(start - windowStart, end - windowStart);
    }, size);
    localReaderLog('mobi_loaded', { bookId: this.bookId, bytes: file.size, ranged: true });
    // unzlib 仅用于内嵌字体的 zlib 解压：Safari 15 基线没有 DecompressionStream，
    // 内嵌字体（KF8 少见）直接降级为正文字体，不影响阅读。
    let book: FoliateBook;
    try {
      book = await new MOBI({
        unzlib: () => Promise.reject(new Error('embedded font decompression unsupported')),
      }).open(file) as FoliateBook;
    } catch (error) {
      localReaderLog('mobi_init_failed', { bookId: this.bookId, error: errorMessage(error) });
      throw new Error(localReaderError(errorMessage(error)));
    }
    localReaderLog('mobi_initialized', {
      bookId: this.bookId,
      sections: book.sections.length,
      toc: book.toc?.length ?? 0,
      layout: book.rendition?.layout ?? 'reflowable',
    });
    // mobi.js 没有 EPUB 的 transform 事件（MOBI6 无 transformTarget），消毒统一
    // 挂在 section.load：抓取序列化后的章节文档 → sanitizeEpubMarkup → 重新落
    // blob。原 blob 归 mobi.js 内部缓存所有，不可 revoke，只缓存消毒产物复用。
    const sanitizedURLs = new Map<string, Promise<string>>();
    book.sections = book.sections.map((section, sectionIndex) => {
      // KF8 的 linear=no 节没有 load（不参与渲染），原样透传
      if (!section.load) return section;
      const originalLoad = section.load.bind(section);
      return {
        ...section,
        load: () => {
          const pending = Promise.resolve(originalLoad()).then(async (source) => {
            const cached = sanitizedURLs.get(source);
            if (cached) return cached;
            const promise = (async (): Promise<string> => {
              const blob = await (await fetch(source)).blob();
              const mediaType = EPUB_DOCUMENT_TYPES.has(blob.type) ? blob.type : 'text/html';
              // 同 section 内多章（MOBI6 缺尾部 pagebreak 时）：目录 filepos
              // 锚点起新栏，语义与 EPUB 的 chapterBreakCss 一致。
              const hashes = this.toc
                .filter(item => item.index === sectionIndex && item.hash)
                .map(item => item.hash!);
              const sanitized = sanitizeEpubMarkup(
                await blob.text(), mediaType, buildChapterBreakCss(hashes),
                { stripLeadingWhitespace: true });
              return URL.createObjectURL(new Blob([sanitized], { type: mediaType }));
            })();
            sanitizedURLs.set(source, promise);
            // 分页器会吞掉 section 加载异常只留 console.warn（主窗口外不可见），
            // 这里落盘原始错误供排障（失败触发，健康加载零输出）。
            promise.catch(error => {
              localReaderLog('mobi_section_load_failed', {
                bookId: this.bookId,
                sectionIndex,
                error: errorMessage(error),
              });
            });
            return promise;
          });
          return pending;
        },
      };
    });
    const originalDestroy = book.destroy?.bind(book);
    book.destroy = () => {
      for (const promise of sanitizedURLs.values()) {
        void promise.then(url => URL.revokeObjectURL(url)).catch(() => {});
      }
      sanitizedURLs.clear();
      originalDestroy?.();
    };
    return book;
  }

  private async loadEpubBook(): Promise<FoliateBook> {
    this.lastEpubError = null;
    localReaderLog('epub_entries_start', { bookId: this.bookId });
    const response = await fetchChecked(`/local/books/${this.bookId}/entries`, 'epub.entries');
    const entries = await response.json() as Array<{ name: string; size: number }>;
    if (!entries.length) throw new Error('EPUB 没有可读取的资源');
    localReaderLog('epub_entries_loaded', {
      bookId: this.bookId,
      count: entries.length,
      totalBytes: entries.reduce((total, entry) => total + entry.size, 0),
    });
    const sizes = new Map(entries.map(entry => [entry.name, entry.size]));
    const entryURL = (name: string) => `/local/books/${this.bookId}/entry?name=${encodeURIComponent(name)}`;
    const loadEntry = async (name: string, stage: string): Promise<Response> => {
      const url = entryURL(name);
      try {
        return await fetchChecked(url, stage);
      } catch (error) {
        this.lastEpubError = errorMessage(error);
        localReaderLog('epub_entry_failed', {
          bookId: this.bookId,
          stage,
          name,
          error: errorMessage(error),
        });
        throw error;
      }
    };
    const loader = {
      loadText: async (name: string) => {
        try {
          const result = await loadEntry(name, 'epub.entry.text');
          return result.text();
        } catch (error) {
          // Foliate treats encryption.xml as optional. A normal, unencrypted
          // EPUB must continue initialization when this entry is absent.
          if (EPUB_OPTIONAL_TEXT_ENTRIES.has(name)) {
            this.lastEpubError = null;
            localReaderLog('epub_optional_entry_missing', { bookId: this.bookId, name });
            return null;
          }
          throw error;
        }
      },
      loadBlob: async (name: string) => {
        const result = await loadEntry(name, 'epub.entry.blob');
        return result.blob();
      },
      getSize: (name: string) => sizes.get(name) ?? 0,
      sha1: async (value: string) => new Uint8Array(await invoke<number[]>('local_sha1', { value })),
    };
    let book: FoliateBook;
    try {
      book = await new EPUB(loader).init() as FoliateBook;
    } catch (error) {
      localReaderLog('epub_init_failed', {
        bookId: this.bookId,
        error: errorMessage(error),
      });
      throw new Error(localReaderError(errorMessage(error)));
    }
    localReaderLog('epub_initialized', {
      bookId: this.bookId,
      sections: book.sections.length,
      toc: book.toc?.length ?? 0,
      layout: book.rendition?.layout ?? 'reflowable',
    });
    const spineDocuments = new Set(
      book.sections.map(section => section.id).filter((id): id is string => Boolean(id)),
    );
    book.sections = book.sections.map((section) => {
      const originalLoad = section.load.bind(section);
      return {
        ...section,
        load: async () => {
          try {
            const source = await originalLoad();
            if (!source) throw new Error(`EPUB 章节资源为空：${section.id ?? '未知章节'}`);
            return source;
          } catch (error) {
            this.lastEpubError = errorMessage(error);
            throw error;
          }
        },
      };
    });
    book.transformTarget?.addEventListener('load', (event) => {
      const detail = (event as CustomEvent<{ isScript?: boolean; allow: boolean }>).detail;
      if (detail.isScript) detail.allow = false;
    });
    book.transformTarget?.addEventListener('data', (event) => {
      const detail = (event as CustomEvent<{ data: unknown; type: string; readonly name: string }>).detail;
      // 纵深防御：spine 文档类型不在白名单时强制按 text/html 走消毒。正常
      // EPUB 到不了这里（壳层预检只放行 xhtml/html/svg/image），但消毒是
      // 本地阅读器的安全边界，不能依赖上游类型白名单（application/xml 类
      // 文档在渲染 iframe 同源沙箱内是经典脚本执行载体）。
      if (spineDocuments.has(detail.name) && !EPUB_DOCUMENT_TYPES.has(detail.type)) {
        detail.type = 'text/html';
      }
      if (!EPUB_DOCUMENT_TYPES.has(detail.type)) return;
      const mediaType = detail.type;
      const wrapSpineSvg = mediaType === 'image/svg+xml' && spineDocuments.has(detail.name);
      if (wrapSpineSvg) detail.type = 'application/xhtml+xml';
      detail.data = Promise.resolve(detail.data).then(data => {
        if (typeof data !== 'string') return data;
        return wrapSpineSvg
          ? wrapSvgSpineDocument(data)
          : sanitizeEpubMarkup(data, mediaType, this.chapterBreakCss(detail.name));
      }).catch(error => {
        this.lastEpubError = errorMessage(error);
        localReaderLog('epub_transform_failed', {
          bookId: this.bookId,
          name: detail.name,
          error: this.lastEpubError,
        });
        throw error;
      });
    });
    return book;
  }

  private createRenderer(): void {
    const tag = this.fixedLayout ? 'foliate-fxl' : 'foliate-paginator';
    const renderer = document.createElement(tag) as RendererElement;
    renderer.setAttribute('exportparts', 'head,foot,filter');
    if (this.fixedLayout) renderer.setAttribute('zoom', 'fit-page');
    else {
      renderer.setAttribute('flow', 'paginated');
      renderer.setAttribute('margin', '66px');
      renderer.setAttribute('gap', '3%');
      renderer.setAttribute('max-block-size', '1440px');
    }
    renderer.addEventListener('load', (event) => this.onSectionLoad(event as CustomEvent<{ doc: Document; index: number }>));
    renderer.addEventListener('relocate', (event) => this.onRelocate(event as CustomEvent<RelocateDetail>));
    renderer.open(this.book!);
    element('readerStage').append(renderer);
    this.renderer = renderer;
  }

  private onSectionLoad(event: CustomEvent<{ doc: Document; index: number }>): void {
    const { doc, index } = event.detail;
    localReaderLog('section_loaded', { bookId: this.bookId, index });
    doc.querySelectorAll('script').forEach(script => script.remove());
    const docTitle = doc.title?.trim();
    if (docTitle) this.sectionTitles.set(index, docTitle);
    // EPUB3 注脚正文块（epub:type 含 footnote/rearnote 的 aside）：规范要求
    // 默认阅读视图不渲染（配合正文 noteref 徽章的弹层交互），书内样式缺失时
    // 会带着注脚正文裸露在段落之间（马斯克传实证）。按规范隐藏，保留 #锚点；
    // 值可为空格分隔的多 token，按 token 匹配。
    doc.querySelectorAll('aside').forEach(aside => {
      const type = (aside.getAttributeNS('http://www.idpf.org/2007/ops', 'type')
        ?? aside.getAttribute('epub:type') ?? '').split(/\s+/);
      if (type.includes('footnote') || type.includes('rearnote')) aside.style.display = 'none';
    });
    // 焦点随鼠标点击/划选进入章节 iframe 后，方向键 keydown 会被 WKWebView 原生层
    // 吞掉（不派发 DOM 事件，顶层与 iframe 文档都收不到，issue #5）。划选结束
    // （pointerup）即把焦点归还顶层窗口：选区保留（变灰），右键复制不受影响。
    doc.addEventListener('pointerup', () => {
      try {
        if (window.top && window.top !== window) window.top.focus();
        else window.focus();
        localReaderLog('iframe_pointerup_refocused_top');
      } catch { /* 跨 frame 访问受限时静默 */ }
    }, true);
    // foliate-paginator / foliate-fxl 将章节 iframe 封装在封闭 Shadow DOM
    // （mode: 'closed'）内，顶层 DOM 扫描与 MutationObserver 均不可见；显式登记
    // 其 Document，确保 CursorHider 等指针转发器收到正文区移动与点击事件。
    for (const [trackedDoc, cleanup] of this.sectionPointerDocs) {
      if (!trackedDoc.defaultView) {
        this.sectionPointerDocs.delete(trackedDoc);
        cleanup();
      }
    }
    if (!this.sectionPointerDocs.has(doc)) {
      const unregister = registerSameOriginPointerDocument(doc);
      const cleanup = (): void => {
        this.sectionPointerDocs.delete(doc);
        unregister();
      };
      this.sectionPointerDocs.set(doc, cleanup);
      doc.defaultView?.addEventListener('pagehide', cleanup, { once: true });
    }
    if (this.keyHandler) doc.addEventListener('keydown', this.keyHandler, true);
    // 同一 section 内的多个目录项（整部一书、章为锚点）记录锚点节点，
    // 供 currentTocPosition 按文档顺序区分具体章节；无 hash 的项视为章节开头。
    const anchors: Array<{ position: number; node: Node }> = [];
    this.toc.forEach((item, position) => {
      if (item.index !== index) return;
      const node = item.hash
        ? doc.getElementById(item.hash)
          ?? doc.querySelector(`[name="${CSS.escape(item.hash)}"]`)
        : doc.body;
      if (node) anchors.push({ position, node });
    });
    this.sectionAnchors = anchors.length ? anchors : null;
    // 正文在 iframe 内，点击不会冒泡到外层 document；在文档内挂关闭面板钩子。
    doc.addEventListener('click', () => this.closePanels());
    doc.addEventListener('click', (clickEvent) => {
      const anchor = (clickEvent.target as Element | null)?.closest?.('a[href]');
      if (!anchor || !this.book?.resolveHref) return;
      const href = anchor.getAttribute('href');
      if (!href) return;
      clickEvent.preventDefault();
      void (async () => {
        const absoluteHref = this.book!.sections[index]?.resolveHref?.(href) ?? href;
        const resolved = await this.resolveBookHref(absoluteHref);
        if (!resolved) return;
        await this.navigate(resolved, true);
      })();
    });
  }

  private onRelocate(event: CustomEvent<RelocateDetail>): void {
    const detail = event.detail;
    const oldSection = this.currentSection;
    // 新的位置报告到来即取代点击意图；goTo 期间的中间报告发生在意图设置之前，不受影响。
    this.overrideTocPosition = null;
    this.currentSection = Number.isFinite(detail.index) ? detail.index : this.currentSection;
    this.currentFraction = Math.min(1, Math.max(0, detail.fraction ?? 0));
    const { currentPage, totalPages } = computeChapterPageProgress(
      this.renderer?.page,
      this.renderer?.pages,
      detail.size,
      this.currentFraction,
    );
    this.currentPage = currentPage;
    this.totalPages = totalPages;
    this.currentCFI = this.makeCFI(detail.index, detail.range);
    this.currentRange = detail.range ?? null;
    this.currentCharacterOffset = this.metadata?.format === 'txt' || this.metadata?.format === 'pdf'
      ? this.characterOffsetFromRange(detail.range)
      : undefined;
    element('pageProgress').textContent = `${this.currentPage} / ${this.totalPages}`;
    this.updateTitles();
    this.updateActiveChapter();
    this.positionHistory.replace(this.currentProgress());
    this.scheduleProgressSave();
    if (oldSection !== this.currentSection) {
      window.dispatchEvent(new CustomEvent('ipc:chapter-changed', {
        detail: { url: location.href, pathname: location.pathname },
      }));
    }
  }

  private makeCFI(index: number, range?: Range): string | undefined {
    const base = this.book?.sections[index]?.cfi ?? CFI.fake.fromIndex(index);
    try { return range ? CFI.joinIndir(base, CFI.fromRange(range)) : base; }
    catch { return base; }
  }

  private characterOffsetFromRange(range?: Range): number | undefined {
    if (!range) return undefined;
    const doc = range.startContainer.ownerDocument;
    if (!doc?.body) return undefined;
    try {
      const before = doc.createRange();
      before.selectNodeContents(doc.body);
      before.setEnd(range.startContainer, range.startOffset);
      return before.toString().length;
    } catch {
      return undefined;
    }
  }

  private textAnchor(characterOffset: number): (doc: Document) => Range | number {
    return (doc: Document) => {
      const walker = doc.createTreeWalker(doc.body, NodeFilter.SHOW_TEXT);
      let remaining = Math.max(0, characterOffset);
      let node: Node | null = walker.nextNode();
      while (node) {
        const length = node.textContent?.length ?? 0;
        if (remaining <= length) {
          const range = doc.createRange();
          range.setStart(node, remaining);
          range.collapse(true);
          return range;
        }
        remaining -= length;
        node = walker.nextNode();
      }
      return 1;
    };
  }

  private currentProgress(): LocalProgress {
    this.lastProgressUpdatedAt = Math.max(Date.now(), this.lastProgressUpdatedAt + 1);
    return {
      format: this.metadata!.format,
      cfi: this.metadata!.format === 'epub' ? this.currentCFI : undefined,
      sectionIndex: this.currentSection,
      sectionFraction: this.currentFraction,
      // 书级真实进度：按 section 篇幅（字节/字符数）加权，见 progress.ts。
      // 旧「章节序号/总章数」计数法在章节长短不均时严重偏离真实进度。
      bookFraction: computeBookFraction(
        this.book?.sections ?? [],
        this.currentSection,
        this.currentFraction,
      ),
      chapterId: this.book?.sections[this.currentSection]?.id ?? String(this.currentSection),
      characterOffset: this.metadata!.format === 'txt' || this.metadata!.format === 'pdf'
        ? this.currentCharacterOffset
        : undefined,
      updatedAt: this.lastProgressUpdatedAt,
    };
  }

  private async restorePosition(): Promise<void> {
    const enabled = settingsStore.getGlobal().lastPage !== false;
    const progress = enabled
      ? await invoke<LocalProgress | null>('get_local_reading_progress', { bookId: this.bookId })
      : null;
    let target: { index: number; anchor?: unknown } = { index: this.firstLinearSection() };
    if (progress) {
      target = this.progressTarget(progress);
      // 后端拒绝时间更早的进度：系统时钟回拨后仍须从已存时间继续递增
      this.lastProgressUpdatedAt = Number(progress.updatedAt) || 0;
    }
    localReaderLog('restore_start', {
      bookId: this.bookId,
      index: target.index,
      hasAnchor: target.anchor !== undefined,
    });
    let timeoutId = 0;
    const timeout = new Promise<never>((_, reject) => {
      timeoutId = window.setTimeout(() => reject(new Error('本地图书首章加载超时')), 12_000);
    });
    try {
      await Promise.race([this.renderer!.goTo(target), timeout]);
    } finally {
      window.clearTimeout(timeoutId);
    }
    if (this.lastEpubError) {
      throw new Error(`EPUB 章节无法读取：${this.lastEpubError}`);
    }
    this.positionHistory.reset(this.currentProgress());
  }

  private firstLinearSection(): number {
    const index = this.book?.sections.findIndex(section => section.linear !== 'no') ?? 0;
    return Math.max(0, index);
  }

  private scheduleProgressSave(): void {
    if (settingsStore.getGlobal().lastPage === false || !this.ready) return;
    if (this.saveTimer) clearTimeout(this.saveTimer);
    this.saveTimer = setTimeout(() => {
      this.saveTimer = null;
      this.persistProgressNow();
    }, 500);
  }

  private persistProgressNow(): Promise<void> {
    if (!this.ready || settingsStore.getGlobal().lastPage === false || !this.metadata || !this.book) {
      return Promise.resolve();
    }
    return invoke('save_local_reading_progress', {
      bookId: this.bookId,
      progress: this.currentProgress(),
    }).then(() => undefined, error => {
      console.warn('[LocalReader] 无法保存阅读进度', error);
    });
  }

  /** 返回本地图书书架：先落盘当前进度再导航，确保书架卡片展示最新阅读百分比。 */
  private async goToShelf(): Promise<void> {
    if (this.saveTimer) {
      clearTimeout(this.saveTimer);
      this.saveTimer = null;
    }
    this.closePanels();
    await this.persistProgressNow();
    window.location.href = `${window.location.origin}/local-shelf`;
  }

  private progressTarget(progress: LocalProgress): { index: number; anchor?: unknown } {
    if (progress.format === 'epub' && progress.cfi && this.book?.resolveCFI) {
      const resolved = this.book.resolveCFI(progress.cfi);
      if (resolved && this.isValidSectionIndex(resolved.index)) return resolved;
    }
    const fallbackIndex = this.fallbackSectionIndex(progress);
    if (progress.format === 'txt' || progress.format === 'pdf') {
      const chapterIndex = this.book?.sections.findIndex(section => section.id === progress.chapterId) ?? -1;
      const index = chapterIndex >= 0 ? chapterIndex : fallbackIndex;
      const sectionLength = this.book?.sections[index]?.size ?? 0;
      if (progress.characterOffset! > sectionLength && progress.bookFraction !== undefined) {
        // 偏移超出本章长度，说明保存之后分章方式变了，改按全书进度定位
        const located = locateBookFraction(this.book?.sections ?? [], progress.bookFraction);
        return { index: located.index, anchor: located.fraction };
      }
      if (Number.isInteger(progress.characterOffset) && progress.characterOffset! >= 0) {
        return { index, anchor: this.textAnchor(progress.characterOffset!) };
      }
      return { index, anchor: progress.sectionFraction };
    }
    return { index: fallbackIndex, anchor: progress.sectionFraction };
  }

  private isValidSectionIndex(index: number): boolean {
    return Number.isInteger(index) && index >= 0 && index < (this.book?.sections.length ?? 0);
  }

  private fallbackSectionIndex(progress: LocalProgress): number {
    if (this.isValidSectionIndex(progress.sectionIndex)) return progress.sectionIndex;
    const sections = Math.max(1, this.book?.sections.length ?? 1);
    const fraction = Math.min(.999999, Math.max(0, progress.bookFraction ?? 0));
    return Math.floor(fraction * sections);
  }

  private async navigate(target: { index: number; anchor?: unknown }, recordHistory: boolean): Promise<void> {
    if (!recordHistory) {
      await this.renderer?.goTo(target);
      return;
    }
    await this.positionHistory.record(
      this.currentProgress(),
      () => this.renderer?.goTo(target),
      () => this.currentProgress(),
    );
  }

  /**
   * 统一的站内链接解析：EPUB/TXT 的 resolveHref 是同步的，而 MOBI KF8 是
   * 异步的（foliate view.js 亦 await）；MOBI 解析遇到外部链接等非内部 URI
   * 会直接抛错，这里一并吞掉返回 null（不可导航）。
   */
  private async resolveBookHref(href: string): Promise<{ index: number; anchor?: unknown } | null> {
    try {
      const resolved = await this.book?.resolveHref?.(href);
      if (!resolved || !this.isValidSectionIndex(resolved.index)) return null;
      return resolved;
    } catch {
      return null;
    }
  }

  private async resolveTocIndices(): Promise<void> {
    if (!this.book) return;
    // MOBI/KF8 的 splitTOCHref 返回 [节下标, 锚点]（字节偏移纯计算，零 I/O）；
    // resolveHref 则要对每个目录项现场解压 raw 节（实测 KF8 每项 150~500ms，
    // 目录越多越慢），现场解压只在真正需要锚点的导航时发生。
    // 注意：EPUB 也有同名 splitTOCHref，但上游语义是 [路径字符串, 锚点]，
    // 与 MOBI 完全不同——曾不加区分地把路径字符串写入 index，目录条目全部
    // 失配，导航栏永远显示假的「第 N 章」（2026-11-10 用户实证）；EPUB 走
    // resolveHref（manifest 纯查表，开销可忽略）。
    const book = this.book as FoliateBook & {
      splitTOCHref?(href: string): [number, string] | null;
    };
    const useSplit = this.metadata?.format === 'mobi'
      && typeof book.splitTOCHref === 'function';
    await Promise.all(this.toc.map(async (item) => {
      if (useSplit) {
        const [index] = book.splitTOCHref!(item.href) ?? [-1, ''];
        item.index = typeof index === 'number' ? index : -1;
        return;
      }
      item.index = (await this.resolveBookHref(item.href))?.index ?? -1;
    }));
  }

  /**
   * 收集指向该文档的目录锚点并生成“每章起新栏”样式；无锚点的文档返回空。
   * 分页器是原生 CSS 多栏，单列模式下新栏即新页，章节不再与上一章同页混排。
   */
  private chapterBreakCss(entryName: string): string {
    if (!entryName) return '';
    const normalize = (path: string): string => {
      try { return decodeURIComponent(path); } catch { return path; }
    };
    const hashes: string[] = [];
    for (const item of this.toc) {
      const hash = item.href.split('#')[1];
      if (!hash) continue;
      if (normalize(item.href.split('#')[0]) === normalize(entryName)) hashes.push(hash);
    }
    return buildChapterBreakCss(hashes);
  }

  private currentTocPosition(): number {
    // 目录点击后的首次展示直接采用点击意图：导航后的可见范围反推在章标题
    // 落于页尾时仍可能早一章，而点击行为本身就是最准确的位置声明。
    if (this.overrideTocPosition !== null) return this.overrideTocPosition;
    let position = -1;
    this.toc.forEach((item, index) => {
      if (item.index >= 0 && item.index < this.currentSection) position = index;
    });
    // 同一 section 内多个章节共享 index 时，用可见范围与锚点的文档顺序确定具体
    // 章节。foliate 的 relocate range 覆盖整个可见跨页：章标题落在右栏时，页首
    // 仍是上一章末尾几行，按“页首”判定会早一章；因此收最后一个已开始于可见
    // 范围内的锚点，点击第 N 章即定位 N。
    const range = this.currentRange;
    const doc = range?.endContainer.ownerDocument ?? null;
    if (this.sectionAnchors?.length && range && doc) {
      for (const { position: anchorPosition, node: anchorNode } of this.sectionAnchors) {
        if (this.toc[anchorPosition]?.index !== this.currentSection) continue;
        const anchorRange = doc.createRange();
        anchorRange.setStartBefore(anchorNode);
        anchorRange.collapse(true);
        // 锚点起点不晚于可见范围终点，即该章已开始于当前页。
        if (anchorRange.compareBoundaryPoints(Range.START_TO_END, range) <= 0) {
          position = anchorPosition;
        }
      }
    } else {
      this.toc.forEach((item, index) => {
        if (item.index >= 0 && item.index === this.currentSection) position = index;
      });
    }
    return position;
  }

  private updateTitles(): void {
    if (!this.metadata) return;
    // 分级书显示“一级名 | 二级名”：壳的窗口标题已含书名，导航栏不重复书名；
    // 平铺书或正停在一级分组自身锚点时保持书名。
    const position = this.currentTocPosition();
    element('bookTitle').textContent = findTopLevelGroup(this.tocTree, position) ?? this.metadata.title;
    // 章节名兜底链：目录标签 → 文档自带 <title> → 空。曾用「第 N 章」
    // （N=spine 序号）兜底——封面/前言/版权页全被计成“章”，与书的真实
    // 章节毫无关系（2026-11-10 用户实证），废弃。
    element('chapterTitle').textContent = this.toc[position]?.label.trim()
      || this.sectionTitles.get(this.currentSection)
      || '';
    document.title = `《${this.metadata.title}》 - 艾特阅读`;
  }

  private bindUI(): void {
    document.getElementById('homeLink')?.addEventListener('click', (event) => {
      event.preventDefault();
      void this.goToShelf();
    });
    element('columnButton').addEventListener('click', () => {
      if (this.fixedLayout) return;
      void this.updateTypography({ columnMode: this.typography.columnMode === 'double' ? 'single' : 'double' });
    });
    element('themeButton').addEventListener('click', () => {
      void this.updateTypography({ theme: this.typography.theme === 'light' ? 'dark' : 'light' });
    });
    element('chapterButton').addEventListener('click', () => this.togglePanel('chapterPanel'));
    element('styleButton').addEventListener('click', () => this.togglePanel('stylePanel'));
    document.getElementById('panelOverlay')?.addEventListener('click', () => this.closePanels());
    // 点击面板与开关按钮以外的区域关闭面板；正文 iframe 内的点击另挂钩子。
    document.addEventListener('click', (event) => {
      const target = event.target as HTMLElement | null;
      if (!target?.closest('.reader-panel, #chapterButton, #styleButton')) this.closePanels();
    });
    document.querySelectorAll('[data-close-panel]').forEach(button => {
      button.addEventListener('click', () => this.closePanels());
    });
    element('resetStyle').addEventListener('click', () => void this.updateTypography(DEFAULT_TYPOGRAPHY));
    this.bindStyleInput('fontFamily', 'fontFamily', value => value);
    this.bindStyleInput('fontSize', 'fontSize', Number);
    this.bindStyleInput('lineHeight', 'lineHeight', Number);
    this.bindStyleInput('paragraphSpacing', 'paragraphSpacing', Number);
    this.bindStyleInput('pagePaddingX', 'pagePaddingX', Number);
    this.bindStyleSegments('textBrightness', 'textBrightness', Number);
    this.bindStyleSegments('backgroundBlackness', 'backgroundBlackness', value => value);
    if (this.fixedLayout) {
      element<HTMLButtonElement>('columnButton').disabled = true;
      element('styleFields').classList.add('fixed-layout');
      element('styleFields').querySelectorAll<HTMLInputElement | HTMLSelectElement>('input, select')
        .forEach(input => input.disabled = true);
      element<HTMLButtonElement>('resetStyle').disabled = true;
    }
    // 窗口尺寸变化时重算百分比书页宽度；事件驱动，无轮询。
    this.resizeHandler = () => this.applyPageSize();
    window.addEventListener('resize', this.resizeHandler);
  }

  private bindStyleInput<K extends keyof LocalTypography>(
    id: string,
    key: K,
    convert: (value: string) => LocalTypography[K],
  ): void {
    const input = element<HTMLInputElement | HTMLSelectElement>(id);
    // range 滑杆：拖动过程实时预览数值与排版（input 事件），提交仍走 change
    // （松手/键盘）。select 只派发 change，不受影响。
    if (input instanceof HTMLInputElement && input.type === 'range') {
      const preview = document.getElementById(`${id}Value`);
      input.addEventListener('input', () => {
        const shown = convert(input.value);
        if (preview) {
          preview.textContent = key === 'fontSize' || key === 'pagePaddingX' ? `${shown}px` : String(shown);
        }
        this.typography = { ...this.typography, [key]: shown } as LocalTypography;
        this.applyTypography();
      });
    }
    input.addEventListener('change', () => void this.updateTypography({ [key]: convert(input.value) } as Pick<LocalTypography, K>));
  }

  private async updateTypography(partial: Partial<LocalTypography>): Promise<void> {
    this.typography = { ...this.typography, ...partial };
    this.applyTypography();
    createSiteContext().invalidate();
    await settingsStore.updatePluginConfig('local', partial);
  }

  /**
   * 书页宽度按窗口百分比计算（非宽屏 80%、宽屏 90%，对齐番茄范例），且百分比
   * 指的是“正文文字”的总宽。foliate 会在容器内叠加 iframe 两侧 gap/2 的硬
   * 编码 padding 与双栏栏间距（gap 实际值 = g/(1-g)，见 paginator.js），文字
   * 总宽 = 容器宽 × (1 - 栏数×gf)，这里按该公式反推容器宽度；外层 grid 两侧
   * 还需保留 gap 比例的边轨，取二者较小值。上下 margin 不在此函数职责内。
   */
  private applyPageSize(): void {
    if (this.fixedLayout || !this.renderer) return;
    const GAP_RATIO = 0.03;
    const gapFactor = GAP_RATIO / (1 - GAP_RATIO);
    const ratio = settingsStore.getSite('local').readerWide ? 0.9 : 0.8;
    const columns = this.typography.columnMode === 'double' ? 2 : 1;
    const stageWidth = element('readerStage').clientWidth;
    const target = stageWidth * ratio;
    const containerWidth = Math.min(
      target / (1 - columns * gapFactor),
      stageWidth * (1 - GAP_RATIO),
    );
    const perColumn = Math.max(280, Math.floor(containerWidth / columns));
    this.renderer.setAttribute('max-inline-size', `${perColumn}px`);
  }

  private applyTypography(): void {
    document.body.dataset.theme = this.typography.theme;
    element('themeLabel').textContent = this.typography.theme === 'light' ? '深色' : '浅色';
    element('columnLabel').textContent = this.typography.columnMode === 'double' ? '单栏' : '双栏';
    element('columnButton').dataset.mode = this.typography.columnMode;
    if (!this.fixedLayout && this.renderer) {
      this.renderer.setAttribute('max-column-count', this.typography.columnMode === 'double' ? '2' : '1');
      this.applyPageSize();
      const dark = this.typography.theme === 'dark';
      // 深色：背景黑度档换底色（放 html），文字亮度档用 brightness 提亮正文
      // body（body 背景透明，底色不被提亮），与微信读书 canvas 提亮效果一致。
      const bgColor = dark ? this.typography.backgroundBlackness : '#f5f1e8';
      // 首帧同步通道：window.name 跨导航存活（atreader:// 下 localStorage 不可用），
      // 下次加载首绘前即可拿到主题与纸色（local-reader.html 内联脚本消费）。
      window.name = JSON.stringify({
        atreaderLook: { theme: this.typography.theme, paper: bgColor },
      });
      // 文字亮度直接定色：柔和暗灰 / 标准暖白 / 高亮纯白（深色生效）。
      const textColor = dark
        ? (TEXT_BRIGHTNESS_COLORS[this.typography.textBrightness] ?? '#dedbd2')
        : '#2e2b26';
      const style = `
        :root { color-scheme: ${dark ? 'dark' : 'light'}; background: ${bgColor} !important; }
        html { background: ${bgColor} !important; }
        body { background: ${dark ? 'transparent' : bgColor} !important; color: ${textColor} !important; box-sizing: border-box; padding-inline: ${this.typography.pagePaddingX}px !important; font-family: ${this.typography.fontFamily} !important; font-weight: ${CONTENT_FONT_WEIGHT} !important; font-size: ${this.typography.fontSize}px !important; line-height: ${this.typography.lineHeight} !important; }
        /* KindleGen 转制的书（MOBI7 常见）用 <font color> presentation hint
           或 inline style 钉死文字颜色：元素自身声明胜过继承的主题色，暗色
           主题下变成深底深字（「黑浮层」）。主题化阅读统一收回；链接例外，
           沿用下方 a 规则的主题链接色。 */
        font[color], [style*="color"] { color: inherit !important; }
        ${this.metadata?.format === 'mobi' ? `
        /* 转制噪声归一（仅 MOBI）：正文被整段 <b> 包裹（实测 1416 处）、
           段落被塞进多层 <blockquote>（831 处，目录缩进层）、目录残留 <u>。
           统一到与其他格式一致的无缩进+段距+细体排版。 */
        blockquote { margin: 0 0 ${this.typography.paragraphSpacing}em !important; }
        b, strong { font-weight: inherit !important; }
        u { text-decoration: none !important; }
        font[size] { font-size: inherit !important; }` : ''}
        p { margin-block: 0 ${this.typography.paragraphSpacing}em !important; text-align: justify; }
        h1, h2, h3 { break-after: avoid; line-height: 1.45; }
        img, svg, video { max-width: 100% !important; max-height: 100% !important; object-fit: contain; }
        /* 注脚标记图归一：多看（duokan-footnote）、Calibre（epub-footnote*）等
           事实标准类，以及 alt 带“注”的行内小图。必须直接定宽——不能用
           max-width/max-height 封顶：foliate 的 setImageSize 会给每张图内联
           写入 !important 的 max-*（行内 important 压过样式表 important），
           封顶会被掀翻回原始尺寸（2026-11-10 双书复现实证）；而 width 它
           从不设置，直接定宽稳定生效（首版 duokan 规则即此机制）。
           宽度取绝对像素而非 em：标记落在大字号语境（如《科技想要什么》
           第一章注标嵌在 <h4> 标题里）时 0.9em 随标题字号膨胀到与正文等大
           （2026-11-11 实证），像素宽与正文字号挂钩、不随语境缩放。 */
        p img[class*="footnote"], p img[class*="note" i], p img[alt*="注"],
        a[class*="footnote"] img, a[class*="note" i] img, a[href*="footnote"] img {
          width: ${Math.round(this.typography.fontSize * 0.7)}px !important;
          height: auto !important;
          vertical-align: -0.15em !important;
          margin-inline: 0.15em !important;
        }
        a { color: ${dark ? '#60c38e' : '#349f66'}; }
      `;
      this.renderer.setStyles?.(style);
      // 背景黑度铺满整个窗口（页面底 + 顶栏），与正文同色，不做留白层次。
      const pageBg = document.getElementById('wxrd-local-page-bg') ?? (() => {
        const node = document.createElement('style');
        node.id = 'wxrd-local-page-bg';
        document.head.appendChild(node);
        return node;
      })();
      pageBg.textContent = dark
        ? `body { background: ${this.typography.backgroundBlackness} !important; } .local-navbar { background: ${this.typography.backgroundBlackness} !important; } foliate-paginator::part(filter), foliate-fxl::part(filter) { background: ${this.typography.backgroundBlackness} !important; }`
        : '';
    }
    const values: Array<[string, string | number]> = [
      ['fontFamily', this.typography.fontFamily],
      ['fontSize', this.typography.fontSize],
      ['lineHeight', this.typography.lineHeight],
      ['paragraphSpacing', this.typography.paragraphSpacing],
      ['pagePaddingX', this.typography.pagePaddingX],
    ];
    for (const [id, value] of values) {
      const input = element<HTMLInputElement | HTMLSelectElement>(id);
      input.value = String(value);
      if (input instanceof HTMLInputElement && input.type === 'range') paintRangeFill(input);
      const output = document.getElementById(`${id}Value`);
      if (output) output.textContent = id === 'fontSize' || id === 'pagePaddingX' ? `${value}px` : String(value);
    }
    this.syncSegments('textBrightness', String(this.typography.textBrightness));
    this.syncSegments('backgroundBlackness', this.typography.backgroundBlackness);
  }

  private bindStyleSegments<K extends keyof LocalTypography>(
    id: string,
    key: K,
    convert: (value: string) => LocalTypography[K],
  ): void {
    element(id).querySelectorAll<HTMLButtonElement>('button[data-value]').forEach(button => {
      button.addEventListener('click', () => {
        void this.updateTypography({ [key]: convert(button.dataset.value ?? '') } as Pick<LocalTypography, K>);
      });
    });
  }

  private syncSegments(id: string, value: string): void {
    const group = document.getElementById(id);
    if (!group) return;
    group.querySelectorAll<HTMLButtonElement>('button[data-value]').forEach(button => {
      button.classList.toggle('selected', button.dataset.value === value);
      button.disabled = this.fixedLayout;
    });
  }

  private togglePanel(id: 'chapterPanel' | 'stylePanel'): void {
    const panel = element(id);
    const open = !panel.classList.contains('open');
    this.closePanels();
    if (open) {
      panel.classList.add('open');
      panel.setAttribute('aria-hidden', 'false');
      element(id === 'chapterPanel' ? 'chapterButton' : 'styleButton').classList.add('active');
      // 打开章节面板时重算展开路径：全部折叠后仅展开当前章节的祖先分组。
      if (id === 'chapterPanel') {
        // 目录 DOM 首次打开面板才构建：万节书（目录数千行）在 init 时构建会
        // 拖慢开书首屏，而多数阅读会话根本不展开目录。
        if (!this.tocRendered) {
          this.tocRendered = true;
          this.renderChapterList();
        }
        this.expandActivePath();
        this.updateActiveChapter();
        this.initPanelCursor();
      }
      document.getElementById('panelOverlay')?.classList.add('show');
    }
  }

  openReadingStyle(): boolean {
    const panel = element('stylePanel');
    if (!panel.classList.contains('open')) this.togglePanel('stylePanel');
    return true;
  }

  private closePanels(): boolean {
    let wasOpen = false;
    document.querySelectorAll('.reader-panel').forEach(panel => {
      if (panel.classList.contains('open')) wasOpen = true;
      panel.classList.remove('open');
      panel.setAttribute('aria-hidden', 'true');
    });
    element('chapterButton').classList.remove('active');
    element('styleButton').classList.remove('active');
    document.getElementById('panelOverlay')?.classList.remove('show');
    this.panelCursor?.classList.remove('kbd-cursor');
    this.panelCursor = null;
    // 关闭面板时把焦点收回外层文档：正文 iframe 一旦持有焦点，键盘事件只进入
    // iframe，window 级翻页处理收不到；仅在确实关闭了面板时收回，避免正文
    // 划选等常规交互被抢焦点。
    if (wasOpen) document.body.focus();
    return wasOpen;
  }

  private renderChapterList(): void {
    const container = element('chapterList');
    container.replaceChildren();
    this.renderTocNodes(this.tocTree, container);
    this.updateActiveChapter();
  }

  private renderTocNodes(nodes: TocTreeNode[], container: HTMLElement): void {
    nodes.forEach(node => container.append(this.createTocRow(node)));
  }

  /** 叶子渲染为普通章节行；带子级的目录项渲染为可折叠分组行 + 嵌套容器。 */
  private createTocRow(node: TocTreeNode): HTMLElement {
    const row = document.createElement('button');
    row.type = 'button';
    row.dataset.position = String(node.position);
    const index = document.createElement('span');
    index.className = 'chapter-index';
    index.textContent = String(node.position + 1).padStart(2, '0');
    const label = document.createElement('span');
    label.className = 'chapter-label';
    label.textContent = node.label;
    row.append(index, label);
    const navigateToNode = (): void => {
      void (async () => {
        const resolved = await this.resolveBookHref(node.href);
        if (!resolved) return;
        await this.navigate(resolved, true);
        this.overrideTocPosition = node.position;
        this.updateTitles();
        this.updateActiveChapter();
      })();
      this.closePanels();
    };

    if (!node.children.length) {
      row.className = 'chapter-item';
      row.addEventListener('click', navigateToNode);
      return row;
    }

    // 分组行整行切换展开/收起；跳到某部开头先展开再点第一章。
    row.className = 'chapter-item chapter-group-row';
    const group = document.createElement('div');
    group.className = 'chapter-group collapsed';
    const chevron = document.createElement('span');
    chevron.className = 'chapter-chevron';
    chevron.setAttribute('role', 'button');
    chevron.setAttribute('tabindex', '0');
    chevron.setAttribute('aria-expanded', 'false');
    chevron.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9.3 4.7 16.6 12l-7.3 7.3-1.8-1.8L13 12 7.5 6.5Z"/></svg>';
    const toggleGroup = (): void => {
      const collapsed = group.classList.toggle('collapsed');
      chevron.setAttribute('aria-expanded', String(!collapsed));
    };
    row.addEventListener('click', toggleGroup);
    chevron.addEventListener('click', event => {
      event.stopPropagation();
      toggleGroup();
    });
    chevron.addEventListener('keydown', event => {
      if (event.key !== 'Enter' && event.key !== ' ') return;
      event.preventDefault();
      event.stopPropagation();
      toggleGroup();
    });
    const children = document.createElement('div');
    children.className = 'chapter-children';
    row.append(chevron);
    group.append(row, children);
    this.renderTocNodes(node.children, children);
    return group;
  }

  private updateActiveChapter(): void {
    // 与顶栏章节标题同源：高亮“最后一个 index 不超过当前 section”的目录项。
    // 这里只切高亮不展开分组；展开路径在面板每次打开时重算，避免自动翻页
    // 把用户手动折叠的分组又展开。
    const activePosition = this.currentTocPosition();
    const buttons = Array.from(
      element('chapterList').querySelectorAll<HTMLButtonElement>('.chapter-item'),
    );
    buttons.forEach(button => {
      button.classList.toggle('active', Number(button.dataset.position) === activePosition);
    });
    buttons.find(button => button.classList.contains('active'))
      ?.scrollIntoView({ block: 'nearest' });
  }

  /** 面板内可见的章节行：折叠分组的头行自身可见，只藏其子级容器内的行
   * （若把头行也判为不可见，光标会被困在当前展开组内跨不出大章）。 */
  private visibleChapterItems(): HTMLButtonElement[] {
    return Array.from(
      element('chapterList').querySelectorAll<HTMLButtonElement>('.chapter-item'),
    ).filter(item => {
      for (let node = item.parentElement; node; node = node.parentElement) {
        if (node.classList.contains('chapter-children')
          && node.parentElement?.classList.contains('collapsed')) return false;
      }
      return true;
    });
  }

  /** 面板打开时光标落在当前章节行（无则首行）。 */
  private initPanelCursor(): void {
    const items = this.visibleChapterItems();
    this.setPanelCursor(items.find(item => item.classList.contains('active')) ?? items[0] ?? null);
  }

  private setPanelCursor(item: HTMLButtonElement | null): void {
    this.panelCursor?.classList.remove('kbd-cursor');
    this.panelCursor = item;
    if (item) {
      item.classList.add('kbd-cursor');
      item.scrollIntoView({ block: 'nearest' });
    }
  }

  private movePanelCursor(delta: number): void {
    const items = this.visibleChapterItems();
    if (!items.length) return;
    const current = this.panelCursor ? items.indexOf(this.panelCursor) : 0;
    const target = Math.min(items.length - 1, Math.max(0, current + delta));
    this.setPanelCursor(items[target]);
  }

  /** 展开当前章节的祖先分组：先全部折叠，再沿激活行向上展开，保证确定性。 */
  private expandActivePath(): void {
    const list = element('chapterList');
    list.querySelectorAll<HTMLElement>('.chapter-group').forEach(group => {
      group.classList.add('collapsed');
      group.querySelector('.chapter-chevron')?.setAttribute('aria-expanded', 'false');
    });
    const active = list.querySelector<HTMLButtonElement>('.chapter-item.active');
    if (!active) return;
    for (let parent = active.parentElement; parent && parent !== list; parent = parent.parentElement) {
      if (!parent.classList.contains('chapter-group')) continue;
      parent.classList.remove('collapsed');
      parent.querySelector('.chapter-chevron')?.setAttribute('aria-expanded', 'true');
    }
  }

  /** 左下工具列显隐跟随 sites.local.hideToolbar（菜单 ⌘O 与遥控器菜单键短按共用）。 */
  private applyToolbarVisibility(): void {
    let hidden = false;
    try {
      hidden = settingsStore.getSite('local')?.hideToolbar === true;
    } catch {
      hidden = false;
    }
    document.body.classList.toggle('toolbar-hidden', hidden);
    // 参数就绪才放行显示（CSS 默认拒绝）：杜绝「先显示再隐藏」的首帧闪。
    document.body.classList.add('bars-ready');
  }

  /** 顶部导航栏显隐跟随 sites.local.hideNavbar（遥控器主页键短按 / Home 键共用）。 */
  private applyNavbarVisibility(): void {
    let hidden = false;
    try {
      hidden = settingsStore.getSite('local')?.hideNavbar === true;
    } catch {
      hidden = false;
    }
    document.body.classList.toggle('navbar-hidden', hidden);
    document.body.classList.add('bars-ready');
  }

  /**
   * 菜单动作接线：Rust 菜单（⌘O / 菜单点击 / 遥控器菜单键短按经
   * simulate_menu_click）发 menu-action 到主窗口；inject 的 MenuManager
   * 不跑本地页，这里自行消费 hide_toolbar 翻转设置。
   */
  private setupMenuActionListener(): void {
    void listen<string>('menu-action', (event) => {
      if (this.destroyed) return;
      if (event.payload !== 'hide_toolbar') return;
      const site = settingsStore.getSite('local');
      void settingsStore
        .updateSite('local', { hideToolbar: !site.hideToolbar })
        .catch(() => undefined);
    })
      .then((unlisten) => {
        if (this.destroyed) unlisten();
        else this.menuActionUnlisten = unlisten;
      })
      .catch(() => undefined);
  }

  /** 遥控器菜单键：按住 0.5s 直接展开章节目录（短按维持原行为）。 */
  private setupRemoteMenuHold(): void {
    // 小米遥控器菜单键在 macOS WebKit 里伴随一个 contextmenu，弹出 WebKit
    // 默认菜单（返回/重新载入/检查元素）。焦点在正文 iframe 时事件派发到
    // iframe 文档、顶层监听器收不到——顶层 + 全部同源 iframe 都挂拦截。
    // 本地阅读器顶层是自研 UI，不需要右键菜单。
    const guard = (event: MouseEvent): void => {
      event.preventDefault();
      event.stopImmediatePropagation();
    };
    window.addEventListener('contextmenu', guard, { capture: true });
    this.contextMenuGuard = guard;
    const attachToFrame = (frame: HTMLIFrameElement): void => {
      try {
        frame.contentWindow?.addEventListener('contextmenu', guard, { capture: true });
      } catch {
        // 跨域 iframe 无权访问，忽略（正文 iframe 为同源 atreader://）
      }
    };
    document.querySelectorAll('iframe').forEach(attachToFrame);
    const observer = new MutationObserver(() => {
      document.querySelectorAll('iframe').forEach(attachToFrame);
    });
    observer.observe(document.documentElement, { childList: true, subtree: true });
    this.contextMenuGuardObserver = observer;
    const tauri = window.__TAURI__;
    const listen = tauri?.event?.listen;
    if (typeof listen !== 'function') return;
    void listen('remote-hid-button', (event) => {
      if (this.destroyed) return;
      const payload = event.payload as
        | { button?: string; phase?: string }
        | undefined;
      if (!payload?.button || !payload.phase) return;
      // 诊断链第一环：菜单键事件是否到达前端（音量键已证实链路通，此处只记 menu）
      if (payload.button === 'menu') {
        localReaderLog('remote_menu_signal', { phase: payload.phase });
      }
      if (payload.button !== 'menu') {
        // 与远程站点同款 0.5s 长按分流：音量±/返回/主页
        this.handleRemoteButtonHold(
          payload.button,
          payload.phase as 'press' | 'release',
        );
        return;
      }
      if (payload.phase === 'press') {
        if (this.remoteMenuHoldTimer !== null) return;
        this.remoteMenuPressedAt = Date.now();
        this.remoteMenuHoldTimer = setTimeout(() => {
          this.remoteMenuHoldTimer = null;
          const panel = document.getElementById('chapterPanel');
          if (panel && !panel.classList.contains('open')) {
            this.togglePanel('chapterPanel');
          }
          // 诊断链：事件到达 → 长按触发 → 面板类是否真的加上
          localReaderLog('remote_menu_hold_fired', {
            panelOpen: panel?.classList.contains('open') ?? false,
          });
        }, 500);
      } else if (payload.phase === 'release') {
        if (this.remoteMenuHoldTimer !== null) {
          clearTimeout(this.remoteMenuHoldTimer);
          this.remoteMenuHoldTimer = null;
          // 长按开过目录后，单击收起（长按开 → 单击关循环）；
          // 目录未开时空按菜单键不做事，与远程站点语义一致。
          const panel = document.getElementById('chapterPanel');
          const panelWasOpen = panel?.classList.contains('open') ?? false;
          const elapsed = Date.now() - this.remoteMenuPressedAt;
          if (elapsed >= 500) {
            // 节流兜底：按满阈值但定时器被推迟（页面被误判隐藏时 WKWebView
            // 按整秒推迟定时器），松开时按墙钟补开目录
            if (!panelWasOpen) this.togglePanel('chapterPanel');
            localReaderLog('remote_menu_hold_fired', {
              panelOpen: true,
              elapsed,
              fallback: true,
            });
          } else if (panelWasOpen) {
            this.togglePanel('chapterPanel');
            localReaderLog('remote_menu_short_release', { panelWasOpen });
          } else {
            // 与远程站点同语义：短按菜单键显隐阅读工具栏（左下工具列），
            // 经标准动作链路（Rust emit menu-action → 本页监听翻转设置）
            localReaderLog('remote_menu_short_release', { panelWasOpen });
            void invoke('simulate_menu_click', { action: 'hide_toolbar' }).catch(() => {});
          }
        }
      }
    })
      .then((unlisten) => {
        if (this.destroyed) unlisten();
        else this.remoteMenuUnlisten = unlisten;
      })
      .catch(() => undefined);
  }

  /**
   * 与远程站点同款 0.5s 长按分流：
   * 音量± 短按翻页 / 长按页面放大缩小，返回 长按恢复 100%（短按宽窄），
   * 主页 长按回本地书架（短按显隐导航栏同在此裁决）；
   * 电源键已由 Rust 壳层 remote_actions 全局承接（短按摸鱼 / 长按 1 秒退出应用）。
   */
  private handleRemoteButtonHold(button: string, phase: 'press' | 'release'): void {
    const shortcutsEnabled = settingsStore.get().enableRemoteController !== false;
    switch (button) {
      case 'volume_up':
        this.handleButtonHold(button, phase, shortcutsEnabled,
          () => void invoke('simulate_menu_click', { action: 'zoom_in' }).catch(() => {}),
          () => {
            // 翻页前清空选区：保留选区时 foliate 的选区联动会拦截翻页（issue #5）
            window.getSelection()?.removeAllRanges();
            void this.prevPage();
          });
        return;
      case 'volume_down':
        this.handleButtonHold(button, phase, shortcutsEnabled,
          () => void invoke('simulate_menu_click', { action: 'zoom_out' }).catch(() => {}),
          () => {
            window.getSelection()?.removeAllRanges();
            void this.nextPage();
          });
        return;
      case 'back':
        // 宽窄直接翻转设置（菜单「阅读变宽」同源）；Enter/OK 键已让位给全屏
        this.handleButtonHold(button, phase, shortcutsEnabled,
          () => void invoke('simulate_menu_click', { action: 'zoom_reset' }).catch(() => {}),
          () => {
            const site = settingsStore.getSite('local');
            void settingsStore.updateSite('local', { readerWide: !site.readerWide }).catch(() => undefined);
          });
        return;
      case 'home':
        // 长按回本地书架：本地书屋无首页，书架即首页，「默认页面」设置只
        // 对在线书城生效。短按显隐导航栏也由这里裁决——系统键盘路径只拦截，
        // 否则长按 0.5 秒内会先误触发一次导航栏开关
        this.handleButtonHold(button, phase, true,
          () => {
            void this.goToShelf();
          },
          () => {
            localReaderLog('system_action', { action: 'toggle-navbar' });
            const site = settingsStore.getSite('local');
            void settingsStore.updateSite('local', { hideNavbar: !site.hideNavbar }).catch(() => undefined);
          });
        return;
      case 'power':
        // 电源键已由 Rust 壳层 remote_actions 统一承接（短按摸鱼 / 长按 1 秒退出），此处不重复处理。
        return;
    }
  }

  /** 与 RemoteManager 同构的通用长按分流（含定时器被节流时的墙钟兜底）。 */
  private handleButtonHold(
    button: string,
    phase: 'press' | 'release',
    enabled: boolean,
    onLong: () => void,
    onShort: () => void,
  ): void {
    if (phase === 'press') {
      if (!enabled || this.holdTimers.has(button)) return;
      this.holdTimers.set(button, {
        timer: setTimeout(() => {
          this.holdTimers.delete(button);
          onLong();
        }, 500),
        pressedAt: Date.now(),
      });
      return;
    }
    const entry = this.holdTimers.get(button);
    if (!entry) return;
    clearTimeout(entry.timer);
    this.holdTimers.delete(button);
    if (Date.now() - entry.pressedAt >= 500) {
      localReaderLog('remote_action', { button, kind: 'long', fallback: true });
      onLong();
      return;
    }
    localReaderLog('remote_action', { button, kind: 'short' });
    onShort();
  }

  private setupKeyboard(): void {
    const isWindows = navigator.userAgent.includes('Windows');
    const shortcutMap: Record<string, string> = {
      ',': 'settings', r: 'refresh', '[': 'back', ']': 'forward',
      '=': 'zoom_in', '-': 'zoom_out', '0': 'zoom_reset',
    };
    // 可自定义后缀按物理键码运行时解析；本地页故意不含 hide_navbar（契约测试钉死）。
    let shortcutCatalog: ShortcutCatalog | null = null;
    let customCodeMap: Record<string, string> = {};
    const refreshCustomShortcuts = () => {
      customCodeMap = buildCodeActionMap(
        resolveShortcutTokens(settingsStore.getGlobal(), shortcutCatalog),
        { includeNavbar: false },
      );
    };
    void invoke<ShortcutCatalog>('get_shortcut_catalog')
      .then((catalog) => {
        shortcutCatalog = catalog;
        refreshCustomShortcuts();
      })
      .catch(() => undefined);
    this.unsubscribeShortcuts = settingsStore.subscribe(refreshCustomShortcuts);
    refreshCustomShortcuts();
    this.keyHandler = (event: KeyboardEvent) => {
      // 按键原始键值落盘：用于裁决遥控器事件是否到达前端及键值形态
      localReaderLog('key_event', { key: event.key, code: event.code, keyCode: event.keyCode });
      const target = event.target as HTMLElement;
      if (target.matches('input, select, textarea') || target.isContentEditable) return;
      // 键盘 Tab 聚焦顶栏「首页」链接时放行回车，由原生链接/点击事件回到本地书架
      if (event.key === 'Enter' && target.closest?.('#homeLink')) return;
      if (event.key === 'Escape') { this.closePanels(); return; }
      // 主页键：系统键盘路径只拦截（防默认滚动与短按双触发）；短按显隐
      // 导航栏、长按开书架统一由 HID 长按分流裁决（与站点侧 Home 处理一致）
      if (event.code === 'Home' || event.key === 'Home') {
        event.preventDefault();
        event.stopImmediatePropagation();
        return;
      }
      // macOS 电源键防息屏重映射为 F20 时的前端兜底拦截
      if (event.code === 'F20' || event.key === 'F20') {
        event.preventDefault();
        event.stopImmediatePropagation();
        return;
      }
      // 章节面板打开时，↑↓（遥控 ↑↓ 的系统键值是 PageUp/PageDown）与
      // Enter（遥控 OK）归目录列表：移动光标/跳章，不触发翻页、切章或全屏
      if (element('chapterPanel').classList.contains('open')) {
        const cursorUp = event.key === 'ArrowUp' || event.code === 'PageUp';
        const cursorDown = event.key === 'ArrowDown' || event.code === 'PageDown';
        if (cursorUp || cursorDown) {
          event.preventDefault();
          event.stopImmediatePropagation();
          this.movePanelCursor(cursorUp ? -1 : 1);
          return;
        }
        if (event.key === 'Enter') {
          // 连发只认第一次：首次跳章即关面板，后续连发不得变成全屏切换
          event.preventDefault();
          event.stopImmediatePropagation();
          if (!event.repeat) this.panelCursor?.click();
          return;
        }
      }
      const localAction = resolveLocalKeyboardAction(event.key, isWindows, event.code);
      const readingShortcutsEnabled = settingsStore.get().enableRemoteController !== false;
      if (localAction && shouldHandleLocalKeyboardAction(localAction, readingShortcutsEnabled)) {
        event.preventDefault();
        event.stopImmediatePropagation();
        // 翻页前清空选区（含章节 iframe 内选区）：保留选区时 foliate 的选区联动
        //（selectionchange → scrollToAnchor / 拖选超界自动翻页）会拦截翻页，issue #5
        window.getSelection()?.removeAllRanges();
        const ownerDoc = event.target instanceof Document
          ? event.target
          : (event.target as Element).ownerDocument;
        ownerDoc?.getSelection?.()?.removeAllRanges();
        switch (localAction) {
          case 'previous-page': void this.prevPage(); break;
          case 'next-page': void this.nextPage(); break;
          case 'previous-chapter': void this.prevChapter(); break;
          case 'next-chapter': void this.nextChapter(); break;
          case 'toggle-fullscreen':
            void invoke('simulate_menu_click', { action: 'toggle_fullscreen' }).catch(() => undefined);
            break;
        }
        return;
      }
      if (!(event.metaKey || event.ctrlKey)) return;
      if (event.key >= '1' && event.key <= '7') {
        event.preventDefault();
        // 焦点门禁在设置/编辑器窗口聚焦时拒绝切换，静默即可
        invoke('switch_bookstore_by_index', { index: Number(event.key) }).catch(() => {});
        return;
      }
      if (isWindows && event.ctrlKey) {
        if (event.key.toLowerCase() === 'h') {
          event.preventDefault();
          void invoke('toggle_menu_bar').catch(() => undefined);
          return;
        }
        const normalizedKey = event.key.toLowerCase();
        const action = normalizedKey === 'o' && event.shiftKey
          ? 'open_local_book'
          : (shortcutMap[normalizedKey] ?? customCodeMap[event.code]);
        if (action) {
          event.preventDefault();
          event.stopImmediatePropagation();
          void invoke('simulate_menu_click', { action }).catch(() => undefined);
        }
      }
    };
    window.addEventListener('keydown', this.keyHandler, { capture: true });
    this.visibilityHandler = () => {
      if (document.visibilityState === 'hidden') this.persistProgressNow();
    };
    document.addEventListener('visibilitychange', this.visibilityHandler);
  }

  private hideLoading(): void {
    (window as unknown as { __ATREADER_LOADING_REVEAL__?: { cancel(): void } })
      .__ATREADER_LOADING_REVEAL__?.cancel();
    element('loadingLayer').classList.add('hidden');
    // 内容就绪才让正文舞台淡入：此前 iframe 白底不得露出（深色首帧纯黑）。
    element('readerStage').classList.add('is-ready');
  }
  isReady(): boolean { return this.ready; }
  isDoubleColumn(): boolean { return !this.fixedLayout && this.typography.columnMode === 'double'; }
  isAtBottom(): boolean {
    return this.currentSection >= (this.book?.sections.length ?? 1) - 1 && this.currentFraction >= .995;
  }
  getChapterProgress(): number { return Math.round(this.currentFraction * 1000) / 10; }
  getBookProgress(): { progress?: number } | null {
    if (!this.ready) return null;
    const fraction = computeBookFraction(this.book?.sections ?? [], this.currentSection, this.currentFraction);
    return { progress: Math.round(fraction * 100) };
  }
  getChapters(): Promise<Chapter[]> {
    return Promise.resolve(this.toc.map((item, index) => ({
      id: item.href,
      title: item.label.trim(),
      index,
    })));
  }
  attachPluginAPI(api: PluginAPI): void { this.pluginAPI = api; }
  detachPluginAPI(): void { this.pluginAPI = null; }
  nextPage(): void | Promise<void> { return this.renderer?.next(); }
  prevPage(): void | Promise<void> { return this.renderer?.prev(); }

  async nextChapter(): Promise<boolean> { return this.changeChapter(1); }
  async prevChapter(): Promise<boolean> { return this.changeChapter(-1); }
  private async changeChapter(direction: -1 | 1): Promise<boolean> {
    let index = this.currentSection + direction;
    while (index >= 0 && index < (this.book?.sections.length ?? 0)) {
      if (this.book!.sections[index].linear !== 'no') {
        // 显式跳章落在目标章节开头（与微信读书、目录跳转一致）；
        // ← 翻页溢出的连续阅读流由渲染器自然落到上一节末尾，不走这里。
        await this.navigate({ index, anchor: 0 }, true);
        return true;
      }
      index += direction;
    }
    this.pluginAPI?.toast.show(direction < 0 ? '已经是第一章' : '已经是最后一章');
    return false;
  }

  async back(): Promise<void> {
    await this.positionHistory.back(progress => this.renderer?.goTo(this.progressTarget(progress)));
  }

  async forward(): Promise<void> {
    await this.positionHistory.forward(progress => this.renderer?.goTo(this.progressTarget(progress)));
  }

  destroy(): void {
    if (this.destroyed) return;
    if (this.saveTimer) clearTimeout(this.saveTimer);
    this.saveTimer = null;
    this.persistProgressNow();
    this.destroyed = true;
    if (this.keyHandler) window.removeEventListener('keydown', this.keyHandler, { capture: true });
    this.keyHandler = null;
    if (this.remoteMenuHoldTimer !== null) clearTimeout(this.remoteMenuHoldTimer);
    this.remoteMenuHoldTimer = null;
    for (const entry of this.holdTimers.values()) clearTimeout(entry.timer);
    this.holdTimers.clear();
    this.remoteMenuUnlisten?.();
    this.remoteMenuUnlisten = null;
    this.menuActionUnlisten?.();
    this.menuActionUnlisten = null;
    if (this.contextMenuGuard) {
      window.removeEventListener('contextmenu', this.contextMenuGuard, { capture: true });
      this.contextMenuGuard = null;
    }
    this.contextMenuGuardObserver?.disconnect();
    this.contextMenuGuardObserver = null;
    for (const cleanup of Array.from(this.sectionPointerDocs.values())) {
      cleanup();
    }
    this.sectionPointerDocs.clear();
    if (this.visibilityHandler) document.removeEventListener('visibilitychange', this.visibilityHandler);
    this.visibilityHandler = null;
    if (this.resizeHandler) window.removeEventListener('resize', this.resizeHandler);
    this.resizeHandler = null;
    this.unsubscribeSettings?.();
    this.unsubscribeSettings = null;
    this.unsubscribeShortcuts?.();
    this.unsubscribeShortcuts = null;
    this.runtime?.destroy();
    this.runtime = null;
    this.renderer?.destroy?.();
    this.renderer = null;
    this.book?.destroy?.();
    this.book = null;
    setLocalReaderController(null);
    delete window.__ATREADER_RUNTIME__;
  }
}

declare global {
  interface Window {
    __ATREADER_RUNTIME__?: Pick<LocalReader, 'back' | 'forward'>;
  }
}

const showFatalError = (error: unknown): void => {
  const message = localReaderError(errorMessage(error));
  localReaderLog('fatal', { bookId: new URLSearchParams(location.search).get('book'), error: message });
  const layer = element('loadingLayer');
  (window as unknown as { __ATREADER_LOADING_REVEAL__?: { reveal(): void } })
    .__ATREADER_LOADING_REVEAL__?.reveal();
  layer.classList.add('error');
  element('loadingText').textContent = message;
  document.title = '本地图书打开失败 - 艾特阅读';
};

const main = async (): Promise<void> => {
  const bookId = new URLSearchParams(location.search).get('book');
  if (!bookId || !/^[a-f0-9]{64}$/i.test(bookId)) throw new Error('无效的本地图书地址');
  const reader = new LocalReader(bookId);
  // persisted=true 表示页面进了 Back-Forward Cache：Esc 返回时会原样恢复，
  // 此时销毁会让恢复出的页面变成「僵尸」（事件全拆、foliate 悬空回调报错，
  // 2026-11-09 真机日志实证）。真正卸载（persisted=false）才销毁。
  window.addEventListener('pagehide', (event: Event) => {
    if ((event as PageTransitionEvent).persisted) return;
    reader.destroy();
  });
  // 僵尸自愈（2026-11-10 实证）：WKWebView 进缓存时 pagehide 的 persisted
  // 可能为 falsy，destroy 照样执行——Esc 返回恢复出的页面监听/订阅全拆，
  // 但 invoke 仍通（工具栏/导航栏/宽屏/⌘L 全失效，设置却写入成功）。二次
  // pageshow 且运行时已摘除即僵尸恢复，整页刷新拿回干净实例。
  let firstShow = true;
  window.addEventListener('pageshow', () => {
    if (firstShow) {
      firstShow = false;
      return;
    }
    if (!window.__ATREADER_RUNTIME__) {
      localReaderLog('bfcache_zombie_reload', { bookId });
      window.location.reload();
    }
  });
  try {
    await reader.initialize();
  } catch (error) {
    localReaderLog('initialize_failed', { bookId, error: errorMessage(error) });
    throw error;
  }
};

void main().catch(showFatalError);
