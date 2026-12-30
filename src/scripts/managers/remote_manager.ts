import { settingsStore } from '../core/settings_store';
import { createSiteContext, SiteContext } from '../core/site_context';
import { log } from '../core/logger';
import { EventBus, Events } from '../core/event_bus';
import { showToast } from '../core/toast';
import { invoke } from '../core/tauri';
import { attachKeyboardToSameOriginIframes } from '../core/iframe_keyboard';
import { closeReaderToc, openReaderToc } from '../core/reader_toc';
import {
  RemoteHidButtonEvent,
  RemoteHidPhase,
  subscribeRemoteHidButtons,
} from '../core/remote_hid_source';

const MENU_HOLD_MS = 500;
const MENU_CONTEXT_GUARD_MS = 1500;
/** 音量/返回/主页的「长按」判定阈值，与菜单键一致 */
const BUTTON_HOLD_MS = 500;

/**
 * RemoteManager - 极简蓝牙遥控器管理器
 *
 * 支持：iReader 遥控器、小米蓝牙遥控器
 */
export class RemoteManager {
  private siteContext: SiteContext;
  private enabled = false;
  private keyboardHandler: ((e: KeyboardEvent) => void) | null = null;
  private keyupHandler: ((e: KeyboardEvent) => void) | null = null;
  private contextMenuHandler: ((e: MouseEvent) => void) | null = null;
  private detachIframeKeyboard: (() => void) | null = null;
  private unsubscribeRemoteHid: (() => void) | null = null;
  private menuHoldTimer: ReturnType<typeof setTimeout> | null = null;
  private menuLongFired = false;
  private menuPressActive = false;
  private menuHidActive = false;
  /** 音量/返回/主页的按住计时（按钮 → 定时器+按下时刻）；长按触发即删，迟到 release 自然早退 */
  private holdTimers = new Map<string, { timer: ReturnType<typeof setTimeout>; pressedAt: number }>();
  private lastMenuKeyAt = 0;
  private lastMenuReleaseAt = 0;
  /** 菜单键按下的墙钟时刻：定时器被系统节流时在释放按墙钟补判长按 */
  private menuPressAt = 0;
  private unsubscribeSettings: (() => void) | null = null;
  private unsubscribeReaderCommand: (() => void) | null = null;
  constructor() {
    this.siteContext = createSiteContext();
    this.init();
  }

  private init() {
    // 订阅设置
    this.unsubscribeSettings = settingsStore.subscribe((settings) => {
      const shouldEnable = settings.enableRemoteController !== false;
      if (shouldEnable && !this.enabled) this.enable();
      else if (!shouldEnable && this.enabled) this.disable();
    });
    this.unsubscribeReaderCommand = EventBus.on<{ action: string }>(
      Events.READER_COMMAND,
      ({ action }) => {
        if (!this.siteContext.isReaderPage) return;
        if (action === 'reader_prev_page') this.performPageTurn('backward');
        else if (action === 'reader_next_page') this.performPageTurn('forward');
        else if (action === 'reader_prev_chapter') this.navigateChapter(-1);
        else if (action === 'reader_next_chapter') this.navigateChapter(1);
      },
    );

    // 初始检查
    const settings = settingsStore.get();
    if (settings.enableRemoteController !== false) this.enable();

    log.info('[RemoteManager] 初始化完成');
  }

  private showChapterToast(label: string): void {
    showToast(label);
    // 强制提交一次布局，确保大字 Toast 在整页跳转前立即进入绘制帧
    void document.getElementById('wxrd-toast-container')?.offsetWidth;
  }

  private navigateChapter(direction: number): boolean {
    const runtime = this.siteContext.currentRuntime;
    const navigate = direction < 0 ? runtime?.prevChapter : runtime?.nextChapter;
    if (!navigate || !runtime) return false;
    const result = navigate.call(runtime);
    // 同步返回 false：章节表未就绪、已是首尾章。方向键交回网页（竖排滚动）。
    if (result === false) return false;
    const label = direction < 0 ? '上一章' : '下一章';
    if (result === true) {
      // 同步返回 true 时立即弹 Toast（不走微任务延迟），切章后不再重复补弹
      this.showChapterToast(label);
      return true;
    }
    Promise.resolve(result).then((changed) => {
      if (changed) this.showChapterToast(label);
    }).catch((error) => log.error('[RemoteManager] 本地章节切换失败', error));
    return true;
  }

  private enable() {
    if (this.enabled) return;
    this.setupKeyboardListener();
    // 鼠标划选/点击站点 iframe 内正文后，键盘焦点进入 iframe 文档，顶层 window
    // 收不到按键（issue #5）；把同一处理器挂到全部同源 iframe，动态新增亦生效
    if (this.keyboardHandler) {
      this.detachIframeKeyboard = attachKeyboardToSameOriginIframes(this.keyboardHandler);
    }
    this.enabled = true;
    log.info('[RemoteManager] 已启用');
  }

  private disable() {
    if (!this.enabled) return;
    if (this.keyboardHandler) {
      window.removeEventListener('keydown', this.keyboardHandler, true);
      this.keyboardHandler = null;
    }
    if (this.contextMenuHandler) {
      window.removeEventListener('contextmenu', this.contextMenuHandler, true);
      this.contextMenuHandler = null;
    }
    if (this.keyupHandler) {
      window.removeEventListener('keyup', this.keyupHandler, true);
      this.keyupHandler = null;
    }
    if (this.detachIframeKeyboard) {
      this.detachIframeKeyboard();
      this.detachIframeKeyboard = null;
    }
    if (this.unsubscribeRemoteHid) {
      this.unsubscribeRemoteHid();
      this.unsubscribeRemoteHid = null;
    }
    this.lastMenuKeyAt = 0;
    this.enabled = false;
    log.info('[RemoteManager] 已禁用');
  }

  private performPageTurn(direction: 'forward' | 'backward') {
    const runtime = this.siteContext.currentRuntime;
    if (!runtime) return;

    // 方向记录统一由 ProgressTracker 的 keydown 监听承担：
    // nextPage()/prevPage() 会派发合成 Arrow 键事件（triggerKey），
    // 若在此处再 emit PAGE_TURN_DIRECTION，同一次翻页会被记录两次，
    // 快速连按时 100ms 优先级门还会把多余记录丢弃，导致进度计算偏慢。
    if (direction === 'forward') runtime.nextPage();
    else runtime.prevPage();
  }

  private setupKeyboardListener() {
    if (this.keyboardHandler) return;

    this.keyboardHandler = (e: KeyboardEvent) => {
      if (!this.siteContext.isReaderPage) return;
      if ((e as KeyboardEvent & { __atreaderMenuChapterNavigation?: boolean }).__atreaderMenuChapterNavigation) return;

      const target = e.target as HTMLElement;
      if (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable) return;

      let handled = false;

      // PageUp/PageDown - 翻页；Space - 下一页（阅读软件惯例）
      if (e.code === 'PageUp') {
        this.performPageTurn('backward');
        handled = true;
      } else if (e.code === 'PageDown') {
        this.performPageTurn('forward');
        handled = true;
      } else if (e.code === 'Space' && !e.shiftKey) {
        // Shift+Space 保留给浏览器原生行为（部分网页用它向上翻页）
        this.performPageTurn('forward');
        handled = true;
      }
      // Numpad7 - 忽略
      else if (e.code === 'Numpad7') {
        handled = true;
      }
      // 上下键 - 切换章节
      else if (e.code === 'ArrowUp') {
        handled = this.navigateChapter(-1);
      } else if (e.code === 'ArrowDown') {
        handled = this.navigateChapter(1);
      }
      // Enter - 切换全屏
      // 遥控器确认键：全屏是高频操作（阅读变宽是一次性设置，不宜占用此键）。
      // 全屏逻辑在 Rust 端 handle_menu_action("toggle_fullscreen")，
      // 含 Windows 全屏自动隐藏菜单栏的同步，跨平台行为一致。
      else if (e.code === 'Enter') {
        invoke('simulate_menu_click', { action: 'toggle_fullscreen' }).catch(() => {});
        handled = true;
      }
      // Home 键：系统路径只拦截（防默认滚动），功能统一走 HID home 的
      // press/release（短按显隐导航栏、长按回书城首页），避免双路径重复触发。
      else if (e.code === 'Home') {
        handled = true;
      }
      // Windows 菜单键（VK_APPS / ContextMenu）：功能由 remote-hid-button 的 menu 承载，
      // 系统路径只拦截并开启 contextmenu 保护窗，防止 WebView2 弹出浏览器默认右键菜单。
      else if (e.code === 'ContextMenu' || e.key === 'ContextMenu') {
        this.lastMenuKeyAt = Date.now();
        handled = true;
      }
      // macOS 电源键经 UserKeyMapping 映射为 F20 防息屏：未授辅助功能权限时的前端兜底拦截。
      else if (e.code === 'F20' || e.key === 'F20') {
        handled = true;
      }
      // 小米遥控器菜单键：首个未知信号立即切换工具栏；后续重复信号只负责阻止默认右键菜单。
      else if (e.code === 'Unidentified' && e.keyCode === 0) {
        this.handleRemoteMenuSignal('system');
        handled = true;
      }

      if (handled) {
        e.preventDefault();
        e.stopImmediatePropagation();
      }
    };

    // macOS WebKit 将小米遥控器菜单键报告为左上角 (1,1) 的 contextmenu，
    // 松开后才补发 Unidentified keyup；壳在网页收到前完成识别和拦截。
    this.contextMenuHandler = (e: MouseEvent) => {
      if (!this.siteContext.isReaderPage) return;
      if (this.isRemoteMenuContextEvent(e)) {
        this.handleRemoteMenuSignal('system');
        e.preventDefault();
        e.stopImmediatePropagation();
        return;
      }
      // Windows 菜单键触发的键盘 contextmenu（button=0 且非 Ctrl+点击）或 HID 菜单按住期，
      // 一律拦截防弹浏览器原生右键菜单；真实鼠标右键（button=2）不受影响。
      if (this.menuHidActive || (e.button === 0 && !e.ctrlKey)) {
        e.preventDefault();
        e.stopImmediatePropagation();
        return;
      }
      if (Date.now() - this.lastMenuKeyAt > MENU_CONTEXT_GUARD_MS) return;
      e.preventDefault();
      e.stopImmediatePropagation();
    };

    this.keyupHandler = (e: KeyboardEvent) => {
      if (!this.siteContext.isReaderPage || !this.isRemoteMenuKeyboardEvent(e)) return;
      this.handleRemoteMenuRelease('system');
      e.preventDefault();
      e.stopImmediatePropagation();
    };

    window.addEventListener('keydown', this.keyboardHandler, { passive: false, capture: true });
    window.addEventListener('keyup', this.keyupHandler, { capture: true });
    window.addEventListener('contextmenu', this.contextMenuHandler, { capture: true });

    // 自有蓝牙识别层：只消费系统键盘路径给不到的按键（音量±/语音/返回/电源），
    // 既有键继续走上面的键盘事件路径，两条链路按 button 天然分工。
    this.unsubscribeRemoteHid = subscribeRemoteHidButtons((event) =>
      this.handleRemoteHidButton(event),
    );
  }

  private handleRemoteHidButton(event: RemoteHidButtonEvent) {
    // 本地阅读页由 local-reader 自己的监听器全量接管（菜单/音量/返回/主页/电源，
    // 同 handleRemoteMenuSignal 的本地守卫）：这里再处理会双写站点设置——
    // 主页/返回短按的 hideNavbar、readerWide 各被翻转两次，表现为收起又展开、
    // 变宽又变窄；音量键双 nextPage 恰好落同一目标页而侥幸不显。TV 键由
    // BookstoreSwitcherManager 独立订阅，不受此守卫影响。
    if (this.siteContext.siteId === 'local') return;
    if (event.button === 'menu') {
      if (event.phase === 'press') {
        this.menuHidActive = true;
        this.handleRemoteMenuSignal('hid');
      } else if (event.phase === 'release') {
        this.menuHidActive = false;
        this.handleRemoteMenuRelease('hid');
      }
      return;
    }
    const isReaderPage = this.siteContext.isReaderPage;
    switch (event.button) {
      // 音量±：短按翻页（阅读页），长按 0.5s 页面放大/缩小（同 ⌘+/⌘−）
      case 'volume_up':
        this.handleButtonHold(event.button, event.phase, isReaderPage,
          () => void invoke('simulate_menu_click', { action: 'zoom_in' }).catch(() => {}),
          () => this.performPageTurn('backward'));
        return;
      case 'volume_down':
        this.handleButtonHold(event.button, event.phase, isReaderPage,
          () => void invoke('simulate_menu_click', { action: 'zoom_out' }).catch(() => {}),
          () => this.performPageTurn('forward'));
        return;
      // 返回：短按切换阅读区域宽窄，长按 0.5s 页面恢复 100%（同 ⌘0）
      case 'back':
        this.handleButtonHold(event.button, event.phase, true,
          () => void invoke('simulate_menu_click', { action: 'zoom_reset' }).catch(() => {}),
          () => void invoke('simulate_menu_click', { action: 'reader_wide' }).catch(() => {}));
        return;
      // 主页：短按显隐顶部导航栏（仅阅读页，原系统键盘路径语义），
      // 长按 0.5s 回默认页面（Rust 按全局「默认页面」设置裁决首页/书架；任意页面）
      case 'home':
        this.handleButtonHold(event.button, event.phase, true,
          () => {
            // 站点弹回守卫（如多看）据此放行用户主动离开
            try { sessionStorage.setItem('atreader-home-nav', String(Date.now())); } catch {}
            void invoke('simulate_menu_click', { action: 'bookstore_shelf' }).catch(() => {});
          },
          () => {
            if (!isReaderPage) return;
            const current = settingsStore.get();
            settingsStore.update({ hideNavbar: !current.hideNavbar }).catch(() => undefined);
          });
        return;
      // 电源键已升格至 Rust 壳层 remote_actions 统一处理（短按摸鱼 / 长按 1 秒退出应用），
      // 覆盖全页面与摸鱼隐藏态；此处不再响应，避免双触发。
      case 'power':
        return;
    }
    // 未绑定动作且系统路径也给不到的键：记日志便于后续映射（voice 留给三期 ATVV）。
    if (event.phase === 'press') {
      if (event.button === 'voice' || event.button.startsWith('usage_')) {
        log.info(`[RemoteHid] 按键 ${event.button}（暂未绑定动作）`);
      }
    }
  }

  /**
   * 通用长按分流：按住 holdMs 触发 onLong（仅一次），松开时若长按未触发
   * 则执行 onShort。enabled=false 时整颗按键不响应（如非阅读页的音量键）。
   * 墙钟兜底：WKWebView 在页面被误判为隐藏（摸鱼往返/启动揭示后 occlusion
   * 状态卡滞）会把定时器按整秒推迟，按住时长已达阈值时释放按墙钟补判长按。
   */
  private handleButtonHold(
    button: string,
    phase: RemoteHidPhase,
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
        }, BUTTON_HOLD_MS),
        pressedAt: Date.now(),
      });
      return;
    }
    const entry = this.holdTimers.get(button);
    if (!entry) return;
    clearTimeout(entry.timer);
    this.holdTimers.delete(button);
    if (Date.now() - entry.pressedAt >= BUTTON_HOLD_MS) {
      log.info(`[RemoteHid] ${button} 长按动作（墙钟兜底）`);
      onLong();
      return;
    }
    log.info(`[RemoteHid] ${button} 短按动作`);
    onShort();
  }

  private isRemoteMenuKeyboardEvent(e: KeyboardEvent): boolean {
    return e.code === 'Unidentified'
      && e.keyCode === 0
      && (e.key === '\u0010' || e.key === 'Unidentified' || e.key === '');
  }

  private isRemoteMenuContextEvent(e: MouseEvent): boolean {
    return e.type === 'contextmenu'
      && e.button === 2
      && e.buttons === 0
      && e.detail === 0
      && e.clientX === 1
      && e.clientY === 1;
  }

  /** 菜单键按下：短按在松开时显隐工具栏；按住 500ms 打开目录。 */
  private handleRemoteMenuSignal(source: 'hid' | 'system'): void {
    // 本地阅读器由自己的监听器处理，避免重复 toast/操作。
    if (this.siteContext.siteId === 'local') return;
    // 系统路径在 HID 按住期间不得抢先取消/重启计时。
    if (source === 'system' && this.menuHidActive) return;
    // 松开后迟到的系统 contextmenu 不再开启新一轮长按计时。
    if (
      source === 'system' &&
      !this.menuPressActive &&
      Date.now() - this.lastMenuReleaseAt < 300
    ) {
      return;
    }
    this.lastMenuKeyAt = Date.now();
    if (this.menuPressActive) return;
    this.menuPressActive = true;
    this.menuLongFired = false;
    this.menuPressAt = Date.now();
    this.menuHoldTimer = setTimeout(() => {
      this.menuHoldTimer = null;
      this.menuLongFired = true;
      const siteId = this.siteContext.siteId;
      if (!this.siteContext.isReaderPage) return;
      const outcome = this.siteContext.currentRuntime?.openToc?.() ?? openReaderToc(siteId);
      log.info(`[RemoteManager] 菜单长按 site=${siteId} outcome=${outcome}`);
      if (outcome === 'not-found') showToast('未找到目录入口');
    }, MENU_HOLD_MS);
  }

  private handleRemoteMenuRelease(source: 'hid' | 'system'): void {
    if (this.siteContext.siteId === 'local') return;
    // 系统 keyup 可能早于 HID release；HID 仍按住时以 HID 为准。
    if (source === 'system' && this.menuHidActive) return;
    if (!this.menuPressActive) return;
    this.menuPressActive = false;
    this.lastMenuReleaseAt = Date.now();
    if (this.menuHoldTimer !== null) {
      clearTimeout(this.menuHoldTimer);
      this.menuHoldTimer = null;
      // 节流兜底（同 handleButtonHold）：按满阈值但定时器被推迟，松开时补长按
      if (Date.now() - this.menuPressAt >= MENU_HOLD_MS) {
        const siteId = this.siteContext.siteId;
        if (this.siteContext.isReaderPage) {
          const outcome = this.siteContext.currentRuntime?.openToc?.() ?? openReaderToc(siteId);
          log.info(`[RemoteManager] 菜单长按(节流兜底) site=${siteId} outcome=${outcome}`);
          if (outcome === 'not-found') showToast('未找到目录入口');
        }
        return;
      }
    }
    const longPress = this.menuLongFired;
    this.menuLongFired = false;
    if (longPress) return;
    // 目录展开时，单击改为收起目录（长按开 → 单击关，可循环）；
    // 目录没开时维持原语义：切换工具栏显隐。
    if (this.siteContext.currentRuntime?.closeToc?.() ?? closeReaderToc(this.siteContext.siteId)) return;
    const current = settingsStore.get();
    settingsStore.update({ hideToolbar: !current.hideToolbar }).catch(() => undefined);
  }

  destroy() {
    if (this.menuHoldTimer) clearTimeout(this.menuHoldTimer);
    this.menuHoldTimer = null;
    for (const entry of this.holdTimers.values()) clearTimeout(entry.timer);
    this.holdTimers.clear();
    this.unsubscribeSettings?.();
    this.unsubscribeSettings = null;
    this.unsubscribeReaderCommand?.();
    this.unsubscribeReaderCommand = null;
    this.disable();
    log.info('[RemoteManager] 已销毁');
  }
}
