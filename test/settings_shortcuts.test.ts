import { afterEach, describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const html = readFileSync(join(import.meta.dir, '..', 'src', 'windows', 'settings.html'), 'utf8');

const CATALOG = {
  customizable: [
    { id: 'show_bookstore_switcher', label: '显示书城列表', defaultToken: 'KeyL', currentToken: 'KeyL' },
    { id: 'auto_flip', label: '自动翻页', defaultToken: 'KeyI', currentToken: 'KeyI' },
    { id: 'reader_wide', label: '阅读区域变宽', defaultToken: 'Digit9', currentToken: 'Digit9' },
    { id: 'hide_toolbar', label: '隐藏阅读工具栏', defaultToken: 'KeyO', currentToken: 'KeyO' },
    { id: 'hide_navbar', label: '隐藏顶部导航栏', defaultToken: 'KeyP', currentToken: 'KeyP' },
    { id: 'stealth', label: '快速隐藏', defaultToken: 'Backquote', currentToken: 'Backquote' },
    { id: 'show_memory', label: '内存占用', defaultToken: 'Digit8', currentToken: 'Digit8' },
  ],
  reserved: [
    { code: 'KeyR', label: '重新加载' },
    { code: 'KeyC', label: '复制' },
    { code: 'Digit3', label: '切换在线书城 3' },
  ],
};

type PatchCall = { expectedVersion: number; patch: Record<string, any> };
type TrackedListener = {
  target: EventTarget;
  type: string;
  listener: EventListenerOrEventListenerObject;
  options?: boolean | AddEventListenerOptions;
};

const trackedListeners: TrackedListener[] = [];

function mount(options: { shortcutKeys?: Record<string, string> | null } = {}) {
  const body = html.match(/<body>([\s\S]*)<\/body>/)?.[1];
  if (!body) throw new Error('settings.html missing body');
  const scripts = [...body.matchAll(/<script>([\s\S]*?)<\/script>/g)].map((m) => m[1]);
  document.body.innerHTML = body.replace(/<script>[\s\S]*?<\/script>/g, '');

  // 追踪 document/window 监听，用例间零泄漏（旧 handler 会查询活 document 误触新用例）
  const origDocAdd = document.addEventListener.bind(document);
  const origWinAdd = window.addEventListener.bind(window);
  document.addEventListener = ((type: string, listener: EventListenerOrEventListenerObject, opts?: boolean | AddEventListenerOptions) => {
    trackedListeners.push({ target: document, type, listener, options: opts });
    return origDocAdd(type, listener, opts);
  }) as typeof document.addEventListener;
  window.addEventListener = ((type: string, listener: EventListenerOrEventListenerObject, opts?: boolean | AddEventListenerOptions) => {
    trackedListeners.push({ target: window, type, listener, options: opts });
    return origWinAdd(type, listener, opts);
  }) as typeof window.addEventListener;

  let doc: Record<string, any> = {
    schemaVersion: 2,
    _version: 1,
    global: { shortcutKeys: options.shortcutKeys ?? {} },
    sites: {},
    pluginConfigs: {},
  };
  const patchCalls: PatchCall[] = [];
  const listeners = new Map<string, (event: { payload: any }) => void>();
  let closed = 0;

  (window as unknown as Record<string, unknown>).__TAURI__ = {
    core: {
      invoke: async (cmd: string, args?: Record<string, any>) => {
        if (cmd === 'get_settings') return doc;
        if (cmd === 'get_shortcut_catalog') return CATALOG;
        if (cmd === 'get_app_name') return '艾特阅读';
        if (cmd === 'get_app_version') return '2.3.0';
        if (cmd === 'get_installed_plugins') return [];
        if (cmd === 'claim_settings_target') return { page: 'reading' };
        if (cmd === 'patch_settings') {
          patchCalls.push({ expectedVersion: args?.expectedVersion, patch: args?.patch });
          const global = { ...doc.global, ...(args?.patch?.global ?? {}) };
          doc = { ...doc, _version: doc._version + 1, global };
          return { status: 'applied', settings: doc };
        }
        return null;
      },
    },
    event: {
      listen: async (name: string, handler: (event: { payload: any }) => void) => {
        listeners.set(name, handler);
        return () => {};
      },
      emit: async () => {},
    },
    window: { getCurrentWindow: () => ({ close: async () => { closed += 1; } }) },
    webviewWindow: { WebviewWindow: class { static async getByLabel() { return null; } } },
    opener: { openUrl: async () => {} },
    dialog: { open: async () => null },
  };
  for (const script of scripts) new Function(script)();
  return {
    patchCalls,
    listeners,
    closed: () => closed,
    emit: (name: string, payload: any) => listeners.get(name)?.({ payload }),
  };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 25));
const press = (target: EventTarget, init: KeyboardEventInit) =>
  target.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init }));
const row = (id: string) => document.querySelector(`#shortcutGrid [data-shortcut-id="${id}"]`) as HTMLElement;
const kbd = (id: string) => row(id).querySelector('kbd')!.textContent;
const overlayShown = () => document.getElementById('shortcutOverlay')!.classList.contains('show');
const saveDisabled = () => (document.getElementById('shortcutSave') as HTMLButtonElement).disabled;

afterEach(() => {
  while (trackedListeners.length > 0) {
    const item = trackedListeners.pop()!;
    item.target.removeEventListener(item.type, item.listener, item.options);
  }
  document.body.innerHTML = '';
  delete (window as unknown as Record<string, unknown>).__TAURI__;
});

describe('settings shortcut customization', () => {
  it('edit mode highlights exactly the seven customizable rows', async () => {
    mount();
    await settle();
    const grid = document.getElementById('shortcutGrid')!;
    expect(grid.classList.contains('editing')).toBe(false);
    expect(document.querySelectorAll('#shortcutGrid button.shortcut-row')).toHaveLength(7);
    (document.getElementById('shortcutEditToggle') as HTMLButtonElement).click();
    expect(grid.classList.contains('editing')).toBe(true);
    expect(document.getElementById('shortcutEditToggle')!.textContent).toBe('完成');
    // 非自定义行不可点：点击不弹浮层
    (document.querySelector('#shortcutGrid span.shortcut-row') as HTMLElement).click();
    expect(overlayShown()).toBe(false);
    (document.getElementById('shortcutEditToggle') as HTMLButtonElement).click();
    expect(grid.classList.contains('editing')).toBe(false);
  });

  it('captures a physical key and enables save only when valid and changed', async () => {
    const handle = mount();
    await settle();
    (document.getElementById('shortcutEditToggle') as HTMLButtonElement).click();
    row('stealth').click();
    expect(overlayShown()).toBe(true);
    expect(document.getElementById('shortcutDialogTitle')!.textContent).toBe('快速隐藏');
    expect(saveDisabled()).toBe(true); // 与当前键位相同
    press(document.getElementById('shortcutCapture')!, { key: 'Escape', code: 'Escape' });
    expect((document.getElementById('shortcutCapture') as HTMLInputElement).value).toBe('Esc');
    expect(saveDisabled()).toBe(false);
    expect(handle.closed()).toBe(0); // Escape 被捕获为键，不得关窗
    (document.getElementById('shortcutSave') as HTMLButtonElement).click();
    await settle();
    expect(handle.patchCalls.at(-1)?.patch.global.shortcutKeys.stealth).toBe('Escape');
    expect(handle.patchCalls.at(-1)?.patch.global.shortcutKeys.auto_flip).toBe('KeyI');
    expect(overlayShown()).toBe(false);
    expect(kbd('stealth')).toBe('⌘/Ctrl+Esc');
  });

  it('blocks save on fixed-key and mutual conflicts', async () => {
    mount({ shortcutKeys: { auto_flip: 'KeyK' } });
    await settle();
    (document.getElementById('shortcutEditToggle') as HTMLButtonElement).click();
    row('auto_flip').click();
    press(document.getElementById('shortcutCapture')!, { key: 'r', code: 'KeyR' });
    expect(document.getElementById('shortcutConflict')!.textContent).toContain('重新加载');
    expect(saveDisabled()).toBe(true);
    (document.getElementById('shortcutCancel') as HTMLButtonElement).click();
    row('stealth').click();
    press(document.getElementById('shortcutCapture')!, { key: 'k', code: 'KeyK' });
    expect(document.getElementById('shortcutConflict')!.textContent).toContain('自动翻页');
    expect(saveDisabled()).toBe(true);
  });

  it('rejects extra modifiers and pure modifier presses', async () => {
    mount();
    await settle();
    (document.getElementById('shortcutEditToggle') as HTMLButtonElement).click();
    row('stealth').click();
    press(document.getElementById('shortcutCapture')!, { key: 'K', code: 'KeyK', shiftKey: true });
    expect(document.getElementById('shortcutConflict')!.textContent).toContain('前缀已固定');
    expect(saveDisabled()).toBe(true);
    press(document.getElementById('shortcutCapture')!, { key: 'Shift', code: 'ShiftLeft' });
    expect(saveDisabled()).toBe(true);
    press(document.getElementById('shortcutCapture')!, { key: 'F5', code: 'F5' });
    expect((document.getElementById('shortcutCapture') as HTMLInputElement).value).toBe('F5');
    expect(saveDisabled()).toBe(false);
  });

  it('reset-all confirms then clears customs back to factory keys', async () => {
    const handle = mount({ shortcutKeys: { stealth: 'Escape' } });
    await settle();
    expect(kbd('stealth')).toBe('⌘/Ctrl+Esc');
    (document.getElementById('shortcutResetAll') as HTMLButtonElement).click();
    await settle();
    expect(document.getElementById('confirmOverlay')!.classList.contains('show')).toBe(true);
    (document.getElementById('confirmOk') as HTMLButtonElement).click();
    await settle();
    expect(handle.patchCalls.at(-1)?.patch.global.shortcutKeys).toBeNull();
    expect(kbd('stealth')).toBe('⌘/Ctrl+`');
  });

  it('refreshes labels from settings-updated and closes overlay on Escape outside capture', async () => {
    const handle = mount();
    await settle();
    handle.emit('settings-updated', {
      schemaVersion: 2,
      _version: 9,
      global: { shortcutKeys: { stealth: 'Escape' } },
      sites: {},
      pluginConfigs: {},
    });
    expect(kbd('stealth')).toBe('⌘/Ctrl+Esc');
    (document.getElementById('shortcutEditToggle') as HTMLButtonElement).click();
    row('stealth').click();
    (document.getElementById('shortcutCancel') as HTMLButtonElement).focus();
    press(document.body, { key: 'Escape', code: 'Escape' });
    expect(overlayShown()).toBe(false);
    expect(handle.closed()).toBe(0);
  });
});