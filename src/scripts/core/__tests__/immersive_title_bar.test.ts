import { afterEach, beforeEach, describe, expect, it } from 'bun:test';
import {
  createWindowsTitleBar,
  TITLE_BAR_ID,
} from '../immersive_title_bar';
import { TitleBarManager } from '../../managers/title_bar_manager';

describe('createWindowsTitleBar', () => {
  const hadTauri = typeof (window as any).__TAURI__ !== 'undefined';
  const hadInternals = typeof (window as any).__TAURI_INTERNALS__ !== 'undefined';
  const savedTauri = (window as any).__TAURI__;
  const savedInternals = (window as any).__TAURI_INTERNALS__;
  let windowCalls: Array<{ cmd: string; args: unknown }>;

  beforeEach(() => {
    windowCalls = [];
    document.body.innerHTML = '';
    (window as any).__TAURI_INTERNALS__ = {
      metadata: { currentWindow: { label: 'main' } },
      invoke: async (cmd: string, args: unknown) => {
        windowCalls.push({ cmd, args });
        return undefined;
      },
      transformCallback: (cb: unknown) => cb,
    };
    (window as any).__TAURI__ = {
      core: {
        invoke: async (cmd: string, args: unknown) => {
          windowCalls.push({ cmd, args });
          return cmd === 'is_main_fullscreen' ? false : {};
        },
      },
      event: {
        listen: async () => () => {},
      },
    };
  });

  afterEach(() => {
    document.getElementById(TITLE_BAR_ID)?.remove();
    document.getElementById(`${TITLE_BAR_ID}-style`)?.remove();
    if (hadTauri) (window as any).__TAURI__ = savedTauri;
    else delete (window as any).__TAURI__;
    if (hadInternals) (window as any).__TAURI_INTERNALS__ = savedInternals;
    else delete (window as any).__TAURI_INTERNALS__;
  });

  it('建立控件：拖拽区 + 三个窗口按钮', () => {
    const bar = createWindowsTitleBar(document);
    expect(bar).not.toBeNull();
    const node = document.getElementById(TITLE_BAR_ID)!;
    expect(node.querySelector('[data-window-drag-region]')).not.toBeNull();
    expect(node.querySelectorAll('.wxrd-itb-btn').length).toBe(3);
    expect(document.getElementById(`${TITLE_BAR_ID}-style`)).not.toBeNull();
    bar!.destroy();
  });

  it('点击按钮调用对应窗口方法', () => {
    const bar = createWindowsTitleBar(document)!;
    const node = document.getElementById(TITLE_BAR_ID)!;
    (node.querySelector('[data-action="minimize"]') as HTMLElement).click();
    (node.querySelector('[data-action="maximize"]') as HTMLElement).click();
    (node.querySelector('[data-action="close"]') as HTMLElement).click();
    const cmds = windowCalls.filter((c) => c.cmd === 'simulate_menu_click').map((c) => (c.args as { action: string }).action);
    expect(cmds).toContain('window_minimize');
    expect(cmds).toContain('window_toggle_maximize');
    expect(cmds).toContain('window_close');
    bar.destroy();
  });

  it('顶边命中唤出（加 shown 类）', () => {
    const bar = createWindowsTitleBar(document)!;
    const node = document.getElementById(TITLE_BAR_ID)!;
    expect(node.classList.contains('wxrd-itb-shown')).toBe(false);
    window.dispatchEvent(new MouseEvent('mousemove', { clientY: 1 }));
    expect(node.classList.contains('wxrd-itb-shown')).toBe(true);
    bar.destroy();
  });

  it('主按钮拖拽标题栏，右键和窗口按钮不发起拖拽', () => {
    const bar = createWindowsTitleBar(document)!;
    const node = document.getElementById(TITLE_BAR_ID)!;
    const drag = node.querySelector('[data-window-drag-region]')!;
    drag.dispatchEvent(new MouseEvent('mousedown', { button: 0, detail: 1, bubbles: true }));
    drag.dispatchEvent(new MouseEvent('mousedown', { button: 2, detail: 1, bubbles: true }));
    node.querySelector('button')!.dispatchEvent(new MouseEvent('mousedown', { button: 0, detail: 1, bubbles: true }));
    expect(windowCalls.filter((call) => call.cmd === 'simulate_menu_click' && (call.args as { action: string }).action === 'window_drag')).toHaveLength(1);
    bar.destroy();
  });

  it('双击拖拽区最大化，不重复发起拖拽', () => {
    const bar = createWindowsTitleBar(document)!;
    const drag = document.querySelector(`#${TITLE_BAR_ID} [data-window-drag-region]`)!;
    drag.dispatchEvent(new MouseEvent('mousedown', { button: 0, detail: 1, bubbles: true }));
    drag.dispatchEvent(new MouseEvent('mousedown', { button: 0, detail: 2, bubbles: true }));
    const actions = windowCalls
      .filter((call) => call.cmd === 'simulate_menu_click')
      .map((call) => (call.args as { action: string }).action);
    expect(actions).toEqual(['window_drag', 'window_toggle_maximize']);
    bar.destroy();
  });

  it('Linux 沉浸模式恢复窗口控件，销毁后忽略迟到的初始态', async () => {
    const descriptor = Object.getOwnPropertyDescriptor(navigator, 'userAgent');
    Object.defineProperty(navigator, 'userAgent', { configurable: true, value: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15' });
    let resolveHidden: (value: boolean) => void = () => {};
    const pending = new Promise<boolean>((resolve) => { resolveHidden = resolve; });
    let handler: ((event: { payload: boolean }) => void) | undefined;
    let unlistened = false;
    (window as any).__TAURI__.event.listen = async (event: string, callback: typeof handler) => {
      if (event === 'immersive-title-bar-changed') handler = callback;
      return () => { unlistened = true; };
    };
    (window as any).__TAURI__.core.invoke = async (cmd: string) => cmd === 'get_immersive_title_bar' ? pending : false;
    const manager = new TitleBarManager();
    try {
      await Bun.sleep(0);
      handler?.({ payload: true });
      expect(document.getElementById(TITLE_BAR_ID)).not.toBeNull();
      handler?.({ payload: false });
      expect(document.getElementById(TITLE_BAR_ID)).toBeNull();
      manager.destroy();
      resolveHidden(true);
      await Bun.sleep(0);
      expect(document.getElementById(TITLE_BAR_ID)).toBeNull();
      expect(unlistened).toBe(true);
    } finally {
      manager.destroy();
      if (descriptor) Object.defineProperty(navigator, 'userAgent', descriptor);
      else Reflect.deleteProperty(navigator, 'userAgent');
    }
  });

  it('destroy 移除节点与样式', () => {
    const bar = createWindowsTitleBar(document)!;
    bar.destroy();
    expect(document.getElementById(TITLE_BAR_ID)).toBeNull();
    expect(document.getElementById(`${TITLE_BAR_ID}-style`)).toBeNull();
  });
});
