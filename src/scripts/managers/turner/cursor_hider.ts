import { SiteContext } from '../../core/site_context';
import {
  attachEventToSameOriginIframes,
  observeSameOriginPointerDocuments,
} from '../../core/iframe_keyboard';
import { invoke } from '../../core/tauri';
import { log } from '../../core/logger';

export const CURSOR_POLICY = Object.freeze({
  hideDelayMs: 3000,
  defaultScrollLockMs: 200,
  /** 小于该位移视为抖动，不唤醒光标。 */
  moveThresholdPx: 3,
  /** 唤醒/重置计时器的节流间隔。 */
  moveThrottleMs: 100,
});

/** 指针停在交互控件上时不隐藏光标（否则摸黑点按钮）。 */
const INTERACTIVE_SELECTOR =
  'a, button, input, select, textarea, summary, [role="button"], [role="link"], ' +
  '[role="slider"], [role="tab"], [contenteditable="true"], ' +
  '.local-toolbar, .local-navbar, .reader-panel, #panelOverlay';

const CURSOR_HIDE_CLASS = 'wxrd-hide-cursor';
const CURSOR_HIDE_STYLE_ID = 'wxrd-cursor-hide';
const CURSOR_VEIL_ID = 'wxrd-cursor-veil';
const CURSOR_VEIL_REANCHOR_WINDOW_MS = 80;
const CURSOR_HIDE_CSS =
  `html.${CURSOR_HIDE_CLASS}, html.${CURSOR_HIDE_CLASS} *, ` +
  `html.${CURSOR_HIDE_CLASS} *::before, html.${CURSOR_HIDE_CLASS} *::after { cursor: none !important; }`;

/**
 * 在单个同源文档（顶层或同源 iframe / foliate 封闭 Shadow DOM 章节文档）内切换
 * `cursor: none !important`：
 * - WebKit（WKWebView）在 macOS 15 下对静态覆盖区不主动刷新纯 OS 层
 *   `setHiddenUntilMouseMoves`，唯有文档内计算样式变化才会触发 WebContent
 *   派发 `SetCursor(noneCursor)` 并连带刷新硬件光标；
 * - 隐藏时注入样式表、显形时立即移除，正常阅读期间不留通配符规则。
 */
const applyCursorHideToDoc = (doc: Document, hidden: boolean): void => {
  try {
    const root = doc.documentElement;
    if (!root) return;
    if (hidden) {
      if (!doc.getElementById(CURSOR_HIDE_STYLE_ID)) {
        const style = doc.createElement('style');
        style.id = CURSOR_HIDE_STYLE_ID;
        style.textContent = CURSOR_HIDE_CSS;
        (doc.head || root).appendChild(style);
      }
      root.classList.add(CURSOR_HIDE_CLASS);
    } else {
      root.classList.remove(CURSOR_HIDE_CLASS);
      doc.getElementById(CURSOR_HIDE_STYLE_ID)?.remove();
    }
  } catch {
    // 子文档已脱离或访问受限时静默忽略
  }
};

interface TopViewportCoords {
  x: number;
  y: number;
  /**
   * 为 true 表示事件来自子文档且拿不到 frameElement（例如封闭 Shadow DOM 内的
   * foliate iframe），坐标仍为子文档局部系而非顶层视口系。
   */
  uncertainOffset: boolean;
}

/**
 * 将任意同源文档（顶层或嵌套 iframe，含封闭 Shadow DOM 内的 foliate 章节文档）
 * 的指针事件换算到顶层视口坐标：
 * - sandbox iframe 的 screenX/screenY 可能恒为 0，不可用；
 * - 统一到顶层视口后，跨 iframe 边界坐标连续，翻章换新 iframe 时静止指针坐标
 *   不变，不会因文档切换误判位移。
 */
const toTopViewportCoords = (e: PointerEvent): TopViewportCoords => {
  let x = e.clientX;
  let y = e.clientY;
  let uncertainOffset = false;
  try {
    const doc = (e.target as Node | null)?.ownerDocument ?? null;
    let win: Window | null = doc?.defaultView ?? null;
    if (doc && doc !== document && (!win || win === window)) {
      uncertainOffset = true;
    }
    while (win && win !== window) {
      const frame = win.frameElement;
      if (!frame) {
        uncertainOffset = true;
        break;
      }
      const rect = frame.getBoundingClientRect();
      x += rect.left;
      y += rect.top;
      if (win.parent === win) break;
      win = win.parent;
    }
  } catch {
    // 跨 frame 访问受限时退回当前文档坐标
    uncertainOffset = true;
  }
  return { x, y, uncertainOffset };
};

/**
 * 闲置隐藏鼠标指针（多文档 CSS + OS 层双层协同）。
 *
 * - 多文档 CSS：同时向顶层文档与全部同源 iframe（含本地 foliate 封闭 Shadow DOM
 *   章节文档）施加 `cursor: none !important`（Shadow DOM 容器本身自动继承顶层
 *   `cursor`），在 macOS WKWebView 与 Windows WebView2 中直接驱动渲染内核下发
 *   透明光标，不依赖页面额外重排（解决纯 `setHiddenUntilMouseMoves` 在静态页面
 *   不立即生效、必须切换工具栏才隐藏的问题）。
 * - OS 层协同：macOS 同步调用无引用计数的 `setHiddenUntilMouseMoves`（物理微动
 *   即刻自动显形，绝不出现 `[NSCursor hide]` 的冻结/盲移），Windows 同步调用严格
 *   配对的 `ShowCursor`，覆盖滚动条/跨域区域并在窗口失焦与导航切换时由壳层兜底收回。
 */
export class CursorHider {
  private mouseHideTimer: number | null = null;
  private isMouseHidden = false;
  private isScrollingOrSwiping = false;
  private scrollLockTimer: number | null = null;
  private hasLastPos = false;
  private lastCoordsUncertainOffset = false;
  private lastClientX = 0;
  private lastClientY = 0;
  private lastMoveAt = 0;
  private lastTarget: EventTarget | null = null;
  private siteContext: SiteContext;
  private enabled = false;
  private destroyed = false;
  private attached = false;
  private frameDocs = new Set<Document>();
  private cursorVeil: HTMLDivElement | null = null;
  private veilMountedAt = 0;
  private detachIframes: (() => void) | null = null;

  private onPointerMove: ((e: PointerEvent) => void) | null = null;
  private onPointerDown: ((e: PointerEvent) => void) | null = null;
  private onBlur: (() => void) | null = null;
  private onFocus: (() => void) | null = null;

  constructor(siteContext: SiteContext) {
    this.siteContext = siteContext;
  }

  public setEnabled(enabled: boolean) {
    if (this.destroyed) return;
    this.enabled = enabled;
    if (enabled) {
      this.attach();
      this.resetTimer();
    } else {
      this.showCursor();
      this.clearTimer();
    }
    log.debug(`[CursorHider] 隐藏光标功能: ${enabled ? '启用' : '禁用'}`);
  }

  public toggle() {
    this.setEnabled(!this.enabled);
  }

  private attach() {
    if (this.attached) return;
    this.attached = true;

    const onMove = (e: PointerEvent) => {
      // 触摸/笔不驱动鼠标光标隐藏。
      if (e.pointerType && e.pointerType !== 'mouse') return;
      if (this.isScrollingOrSwiping) return;
      this.lastTarget = e.target;
      const { x, y, uncertainOffset } = toTopViewportCoords(e);
      // 本地阅读挂载顶层透明遮罩时，WebKit 可能在静止指针下立即补发一条
      // movementX/Y 均为 0 的合成 pointermove；若之前来自拿不到 frameElement 偏移的
      // 封闭 Shadow DOM iframe，仅把坐标锚点对齐到顶层视口，避免误判大位移而自醒。
      if (
        this.isMouseHidden &&
        this.cursorVeil &&
        e.target === this.cursorVeil &&
        this.lastCoordsUncertainOffset &&
        Date.now() - this.veilMountedAt < CURSOR_VEIL_REANCHOR_WINDOW_MS &&
        (e.movementX ?? 0) === 0 &&
        (e.movementY ?? 0) === 0
      ) {
        this.hasLastPos = true;
        this.lastCoordsUncertainOffset = false;
        this.lastClientX = x;
        this.lastClientY = y;
        return;
      }
      if (!this.hasLastPos) {
        this.hasLastPos = true;
        this.lastCoordsUncertainOffset = uncertainOffset;
        this.lastClientX = x;
        this.lastClientY = y;
        this.lastMoveAt = Date.now();
        this.showCursor();
        this.resetTimer();
        return;
      }
      const dx = Math.abs(x - this.lastClientX);
      const dy = Math.abs(y - this.lastClientY);
      if (dx < CURSOR_POLICY.moveThresholdPx && dy < CURSOR_POLICY.moveThresholdPx) {
        // macOS 的 setHiddenUntilMouseMoves 在极小物理微动时即可能由系统显形：
        // 若位移非零但未达唤醒阈值，不立即调用 showCursor（防 Windows 抖动误显），
        // 仅在 3s 静止后补发一次隐藏以保持状态收敛。
        if (this.isMouseHidden && (dx > 0 || dy > 0)) {
          this.scheduleResyncHide();
        }
        return;
      }
      const now = Date.now();
      // 唤醒隐藏光标不得被节流吞掉；仅光标已可见时按节流间隔重置计时器。
      if (!this.isMouseHidden && now - this.lastMoveAt < CURSOR_POLICY.moveThrottleMs) {
        return;
      }
      this.lastCoordsUncertainOffset = uncertainOffset;
      this.lastClientX = x;
      this.lastClientY = y;
      this.lastMoveAt = now;
      this.showCursor();
      this.resetTimer();
    };
    const onDown = (e: PointerEvent) => {
      // 触摸/笔不驱动鼠标光标隐藏。
      if (e.pointerType && e.pointerType !== 'mouse') return;
      this.lastTarget = e.target;
      const { x, y, uncertainOffset } = toTopViewportCoords(e);
      this.hasLastPos = true;
      this.lastCoordsUncertainOffset = uncertainOffset;
      this.lastClientX = x;
      this.lastClientY = y;
      this.lastMoveAt = Date.now();
      // 原地点击（dx=dy=0）同样是明确用户交互：绕过位移阈值、节流与滚动锁立即唤醒。
      this.showCursor();
      this.resetTimer();
    };
    this.onPointerMove = onMove;
    this.onPointerDown = onDown;
    this.onBlur = () => {
      // 失焦立即收回：不把光标藏到别的应用里。
      this.showCursor();
      this.clearTimer();
    };
    this.onFocus = () => this.resetTimer();

    document.addEventListener('pointermove', onMove, true);
    document.addEventListener('pointerdown', onDown, true);
    window.addEventListener('blur', this.onBlur);
    window.addEventListener('focus', this.onFocus);
    // 正文可能在同源 iframe（本地 foliate 封闭 Shadow DOM / 部分书城）：事件桥接进去，
    // 否则指针停在正文上时顶层收不到移动，计时与唤醒都失效。
    const detachMove = attachEventToSameOriginIframes(
      'pointermove',
      onMove as (event: never) => void,
    );
    const detachDown = attachEventToSameOriginIframes(
      'pointerdown',
      onDown as (event: never) => void,
    );
    const detachDocs = observeSameOriginPointerDocuments({
      onAttach: (doc) => {
        this.frameDocs.add(doc);
        if (this.isMouseHidden) applyCursorHideToDoc(doc, true);
      },
      onDetach: (doc) => {
        applyCursorHideToDoc(doc, false);
        this.frameDocs.delete(doc);
      },
    });
    this.detachIframes = () => {
      detachMove();
      detachDown();
      detachDocs();
      this.frameDocs.clear();
    };
  }

  private detach() {
    if (!this.attached) return;
    this.attached = false;
    if (this.onPointerMove) {
      document.removeEventListener('pointermove', this.onPointerMove, true);
      this.onPointerMove = null;
    }
    if (this.onPointerDown) {
      document.removeEventListener('pointerdown', this.onPointerDown, true);
      this.onPointerDown = null;
    }
    if (this.onBlur) {
      window.removeEventListener('blur', this.onBlur);
      this.onBlur = null;
    }
    if (this.onFocus) {
      window.removeEventListener('focus', this.onFocus);
      this.onFocus = null;
    }
    this.detachIframes?.();
    this.detachIframes = null;
  }

  private clearTimer() {
    if (this.mouseHideTimer) {
      window.clearTimeout(this.mouseHideTimer);
      this.mouseHideTimer = null;
    }
  }

  private resetTimer() {
    this.clearTimer();
    if (!this.enabled || this.destroyed) return;
    if (!this.siteContext.isReaderPage) return;
    if (!document.hasFocus()) return;
    this.mouseHideTimer = window.setTimeout(() => {
      this.mouseHideTimer = null;
      this.hideCursor();
    }, CURSOR_POLICY.hideDelayMs);
  }

  private scheduleResyncHide() {
    this.clearTimer();
    if (!this.enabled || this.destroyed || !this.isMouseHidden) return;
    if (!this.siteContext.isReaderPage || !document.hasFocus()) return;
    this.mouseHideTimer = window.setTimeout(() => {
      this.mouseHideTimer = null;
      if (!this.enabled || this.destroyed || !this.isMouseHidden) return;
      if (!this.siteContext.isReaderPage || !document.hasFocus()) return;
      if (this.isPointerOverInteractive()) return;
      void invoke('set_cursor_hidden', { hidden: true }).catch(() => undefined);
    }, CURSOR_POLICY.hideDelayMs);
  }

  private isPointerOverInteractive(): boolean {
    // 指针停在交互控件上：保持可见，避免摸黑操作。
    // 不用全局 Element（happy-dom 不暴露）：鸭子类型判定 closest。
    const target = this.lastTarget as Element | null;
    return Boolean(
      target && typeof target.closest === 'function' && target.closest(INTERACTIVE_SELECTOR),
    );
  }

  public setScrollLock(duration: number = CURSOR_POLICY.defaultScrollLockMs) {
    if (this.destroyed) return;
    this.isScrollingOrSwiping = true;
    if (this.scrollLockTimer) {
      clearTimeout(this.scrollLockTimer);
    }
    this.scrollLockTimer = window.setTimeout(() => {
      this.isScrollingOrSwiping = false;
    }, duration);
  }

  private applyCssHidden(hidden: boolean) {
    applyCursorHideToDoc(document, hidden);
    for (const doc of this.frameDocs) {
      applyCursorHideToDoc(doc, hidden);
    }
    this.syncCursorVeil(hidden);
  }

  /**
   * 本地阅读正文位于封闭 Shadow DOM 的沙箱 iframe 内：macOS 15 WKWebView 在鼠标
   * 移动进入该子框架后，对静止指针下的子文档样式变更不再向顶层派发 SetCursor 刷新。
   * 仅本地页（全分页无竖向滚动）在隐藏期间于顶层铺设透明遮罩，直接把悬停目标切回
   * 顶层文档触发 WebKit 透明光标；移动或点击即刻摘除，不拦截任何阅读交互。
   */
  private syncCursorVeil(hidden: boolean) {
    if (!hidden) {
      this.cursorVeil?.remove();
      this.cursorVeil = null;
      document.getElementById(CURSOR_VEIL_ID)?.remove();
      return;
    }
    if (this.siteContext.siteId !== 'local') return;
    if (this.cursorVeil?.isConnected) return;
    const root = document.documentElement;
    if (!root) return;
    const veil = document.createElement('div');
    veil.id = CURSOR_VEIL_ID;
    veil.setAttribute('aria-hidden', 'true');
    veil.style.cssText =
      'position:fixed;inset:0;z-index:2147483646;background:transparent;' +
      'cursor:none !important;pointer-events:auto;';
    root.appendChild(veil);
    this.cursorVeil = veil;
    this.veilMountedAt = Date.now();
  }

  public hideCursor() {
    if (this.destroyed || this.isMouseHidden) return;
    if (!this.siteContext.isReaderPage) return;
    if (!document.hasFocus()) return;
    if (this.isPointerOverInteractive()) return;
    this.isMouseHidden = true;
    log.debug('[CursorHider] Hiding cursor (CSS + OS level)');
    this.applyCssHidden(true);
    void invoke('set_cursor_hidden', { hidden: true }).catch(() => undefined);
  }

  public showCursor() {
    if (!this.isMouseHidden) return;
    this.isMouseHidden = false;
    log.debug('[CursorHider] Showing cursor (CSS + OS level)');
    this.applyCssHidden(false);
    void invoke('set_cursor_hidden', { hidden: false }).catch(() => undefined);
  }

  public destroy() {
    if (this.destroyed) return;
    this.destroyed = true;
    this.showCursor();
    this.enabled = false;
    this.clearTimer();
    if (this.scrollLockTimer) {
      clearTimeout(this.scrollLockTimer);
      this.scrollLockTimer = null;
    }
    this.detach();
  }
}