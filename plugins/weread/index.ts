import manifest from './manifest.json';
import { WeReadAdapter } from './weread_adapter';
import { setupStylePanel } from './weread_style_panel';
import { chapterManager } from './chapter_manager';
import { detectWereadTheme } from './weread_theme';
import { openToc, closeToc } from './toc';
import type { BookProgress, PluginAPI, PluginManifest, PluginStyles, ReaderPlugin } from '../../src/scripts/core/plugin_types';

export default class WeReadPlugin implements ReaderPlugin {
  readonly manifest = manifest as PluginManifest;
  readonly id = this.manifest.id;
  readonly name = this.manifest.name;
  readonly styleOwner = 'manager' as const;

  private adapter: WeReadAdapter | null = null;
  private stylePanelTeardown: (() => void) | null = null;

  private getAdapter(): WeReadAdapter {
    this.adapter ??= new WeReadAdapter();
    return this.adapter;
  }

  onLoad(api: PluginAPI): void {
    // WeRead 的样式继续由 StyleManager 应用，进度跟踪器由适配器构造函数启动。
    this.getAdapter().start(api);
    // 阅读样式面板（issue #3 纯白正文 / #4 行距段间距）：右侧工具栏注入入口按钮
    this.stylePanelTeardown = setupStylePanel(api);
  }

  onUnload(): void {
    this.stylePanelTeardown?.();
    this.stylePanelTeardown = null;
    this.adapter?.destroy?.();
    this.adapter = null;
    chapterManager.reset();
    this.closeToc();
  }

  getWindowTheme() { return detectWereadTheme(); }
  openToc() { return openToc(); }
  closeToc() { return closeToc(); }
  getProgressPanel() {
    for (const selector of ['.renderTargetContainer', '.readerChapterContent']) {
      const panel = document.querySelector<HTMLElement>(selector);
      if (panel && panel.getBoundingClientRect().width > 0) return panel;
    }
    return null;
  }
  getProgressInset(parent: HTMLElement) {
    const rect = parent.getBoundingClientRect();
    const pager = document.querySelector('.renderTarget_pager');
    const inset = pager ? pager.getBoundingClientRect().left - rect.left : 0;
    return Math.round(inset > 0 ? inset : rect.width * 0.045);
  }
  /*! @capability chapterNav [功能能力：章节导航] 基于章节目录与 URL 段映射切换上一章/下一章。 */
  prevChapter() { return this.navigate(-1); }
  nextChapter() { return this.navigate(1); }
  private navigate(direction: number) {
    const current = this.currentChapterPosition();
    if (current < 0) return false;
    const target = chapterManager.getChapters()[current + direction];
    const url = target && chapterManager.buildChapterUrl(target.chapterIdx);
    if (!url) return false;
    // 先让当前帧完成大字 Toast 绘制并上屏，再在下一帧立刻并发发起整页跳转，
    // 避免 location.href 抢先打断旧页首帧渲染导致按键无即时反馈。
    if (typeof window.requestAnimationFrame === 'function') {
      window.requestAnimationFrame(() => {
        window.setTimeout(() => {
          window.location.href = url;
        }, 0);
      });
    } else {
      window.location.href = url;
    }
    return true;
  }

  matchesDomain(): boolean {
    const domains = this.manifest.site?.domain;
    const configured = Array.isArray(domains) ? domains : [domains];
    return configured.some(domain =>
      typeof domain === 'string'
      && (window.location.hostname === domain || window.location.hostname.endsWith(`.${domain}`))
    );
  }

  isReaderPage(): boolean {
    return this.getAdapter().isReaderPage();
  }

  isHomePage(): boolean {
    return this.getAdapter().isHomePage();
  }

  nextPage(): void | Promise<void> {
    return this.getAdapter().nextPage();
  }

  openReadingStyle(): boolean {
    const button = document.getElementById('wxrd-style-button') as HTMLButtonElement | null;
    if (!button) return false;
    const panel = document.getElementById('wxrd-style-panel') as HTMLElement | null;
    if (!panel || panel.hidden) button.click();
    return true;
  }

  canOpenReadingStyle(): boolean { return true; }
  canNavigateChapter(): boolean { return chapterManager.isInitialized(); }
  private currentChapterPosition(): number {
    const chapters = chapterManager.getChapters();
    if (!chapters.length) return -1;
    const match = window.location.pathname.match(/\/web\/reader\/([^?#]+)/);
    const fullPath = match?.[1];
    const marker = fullPath?.indexOf('k') ?? -1;
    if (fullPath && marker > 0) {
      const segment = fullPath.slice(marker);
      const bySegment = chapters.findIndex(
        chapter => chapterManager.getChapterUrlSegment(chapter.chapterIdx) === segment,
      );
      if (bySegment >= 0) return bySegment;
    }
    // 刚从书架进书时 URL 可能不含 k<chapterSeg>，回落用页顶章节标题匹配（同名章取最后一个）
    const title = document
      .querySelector('.renderTargetPageInfo_header_chapterTitle')
      ?.textContent?.trim();
    if (!title) return -1;
    const normalized = title.replace(/\s+/g, '');
    if (!normalized) return -1;
    let matchedIndex = -1;
    for (let i = 0; i < chapters.length; i += 1) {
      const chapterTitle = (chapters[i].title ?? '').replace(/\s+/g, '');
      if (chapterTitle && (chapterTitle.endsWith(normalized) || normalized.endsWith(chapterTitle))) {
        matchedIndex = i;
      }
    }
    return matchedIndex;
  }
  canNavigatePreviousChapter(): boolean { return this.currentChapterPosition() > 0; }
  canNavigateNextChapter(): boolean {
    const position = this.currentChapterPosition();
    return position >= 0 && position < chapterManager.getChapters().length - 1;
  }

  prevPage(): void | Promise<void> {
    return this.getAdapter().prevPage();
  }

  getStyles(): PluginStyles {
    return {};
  }

  /*! @capability wideMode [功能能力：宽屏模式] 生成微信读书阅读区宽度覆盖样式，由 StyleManager 注入。 */
  getWideModeCSS(wide: boolean, wideWidthPercent?: number): string {
    return this.getAdapter().getWideModeCSS(wide, wideWidthPercent);
  }

  /*! @capability hideToolbar [功能能力：隐藏工具栏] 生成隐藏右侧浮动阅读工具栏的样式，由 StyleManager 注入。 */
  getToolbarCSS(hide: boolean): string {
    return this.getAdapter().getToolbarCSS(hide);
  }

  /*! @capability hideNavbar [功能能力：隐藏导航栏] 生成隐藏顶部导航栏的样式，由 StyleManager 注入。 */
  getNavbarCSS(hide: boolean): string {
    return this.getAdapter().getNavbarCSS?.(hide) ?? '';
  }

  getDarkThemeCSS(): string {
    return this.getAdapter().getDarkThemeCSS?.() ?? '';
  }

  getLightThemeCSS(): string {
    return this.getAdapter().getLightThemeCSS?.() ?? '';
  }

  /*! @capability doubleColumn [功能能力：双栏模式] 检测微信读书双栏横屏模式以配合翻页与宽屏排版。 */
  isDoubleColumn(): boolean {
    return this.getAdapter().isDoubleColumn();
  }

  isAtBottom(): boolean {
    return this.getAdapter().isAtBottom();
  }

  getChapterProgress(): number {
    return this.getAdapter().getChapterProgress?.() ?? 0;
  }

  /*! @capability progressTracker [功能能力：进度追踪] 由适配器跟踪并上报章节与全书阅读进度。 */
  getBookProgress(): Promise<BookProgress | null> {
    return this.getAdapter().getBookProgress?.() ?? Promise.resolve(null);
  }

  clickNextChapter(): void {
    this.getAdapter().clickNextChapter?.();
  }

  getReaderMenuItems(): string[] {
    return this.getAdapter().getReaderMenuItems?.() ?? ['reader_wide', 'hide_toolbar', 'auto_flip'];
  }
}

