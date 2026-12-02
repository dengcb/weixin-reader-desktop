import { afterEach, describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const htmlPath = join(import.meta.dir, '..', 'src', 'windows', 'settings.html');
const html = readFileSync(htmlPath, 'utf8');

type TrackedListener = {
  target: EventTarget;
  type: string;
  listener: EventListenerOrEventListenerObject;
  options?: boolean | AddEventListenerOptions;
};

const trackedListeners: TrackedListener[] = [];

function mountSettingsForPlugins(options: {
  plugins: Array<{ id: string; name: string; version: string; site: { domain: string[] } }>;
  onWindowClose?: () => void;
  onCreateEditor?: (label: string, config: Record<string, unknown>) => void;
}) {
  const bodyMatch = html.match(/<body>([\s\S]*)<\/body>/);
  if (!bodyMatch) throw new Error('settings.html missing body');
  const scriptBodies = [...bodyMatch[1].matchAll(/<script>([\s\S]*?)<\/script>/g)].map(m => m[1]);
  const markup = bodyMatch[1].replace(/<script>[\s\S]*?<\/script>/g, '');
  document.body.innerHTML = markup;

  // 追踪脚本挂载在 document/window 上的监听，确保用例间零泄漏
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

  class MockWebviewWindow {
    static async getByLabel() {
      return null;
    }
    constructor(label: string, config: Record<string, unknown>) {
      options.onCreateEditor?.(label, config);
    }
  }

  (window as unknown as Record<string, unknown>).__TAURI__ = {
    core: {
      invoke: async (cmd: string) => {
        if (cmd === 'get_settings') {
          return { schemaVersion: 2, _version: 1, global: {}, sites: {}, pluginConfigs: {} };
        }
        if (cmd === 'get_app_name') return '艾特阅读';
        if (cmd === 'get_app_version') return '2.2.6';
        if (cmd === 'get_installed_plugins') return options.plugins;
        if (cmd === 'claim_settings_target') return { page: 'content' };
        return null;
      },
    },
    event: {
      listen: async () => () => {},
      emit: async () => {},
    },
    window: {
      getCurrentWindow: () => ({
        close: async () => {
          options.onWindowClose?.();
        },
      }),
    },
    webviewWindow: {
      WebviewWindow: MockWebviewWindow,
    },
  };

  try {
    for (const script of scriptBodies) {
      new Function(script)();
    }
  } finally {
    document.addEventListener = origDocAdd;
    window.addEventListener = origWinAdd;
  }
}

async function flushMicrotasks(rounds = 24) {
  for (let i = 0; i < rounds; i += 1) await Promise.resolve();
}

afterEach(() => {
  while (trackedListeners.length > 0) {
    const item = trackedListeners.pop()!;
    item.target.removeEventListener(item.type, item.listener, item.options);
  }
  document.body.innerHTML = '';
  delete (window as unknown as Record<string, unknown>).__TAURI__;
});

describe('设置页扩展「更多」菜单行为', () => {
  const samplePlugins = [
    { id: 'fanqie', name: '番茄小说', version: '1.0.3', site: { domain: ['fanqienovel.com'] } },
    { id: 'qidian', name: '起点中文', version: '1.0.1', site: { domain: ['qidian.com'] } },
  ];

  it('点击「编辑」打开插件编辑器后立即关闭「编辑 / 卸载」浮层', async () => {
    const opened: Array<{ label: string; config: Record<string, unknown> }> = [];
    mountSettingsForPlugins({
      plugins: samplePlugins,
      onCreateEditor: (label, config) => opened.push({ label, config }),
    });
    await flushMicrotasks();

    const more = document.querySelector<HTMLDetailsElement>('.plugin-more')!;
    more.open = true;
    expect(more.open).toBe(true);

    const editBtn = Array.from(more.querySelectorAll('button')).find(b => b.textContent === '编辑')!;
    expect(editBtn.type).toBe('button');
    editBtn.click();
    await flushMicrotasks();

    expect(more.open).toBe(false);
    expect(opened).toHaveLength(1);
    expect(opened[0].label).toBe('plugin-editor');
    expect(opened[0].config.url).toBe('editor.html?mode=edit&pluginId=fanqie');
  });

  it('点击「卸载」后立即关闭菜单，取消确认框后焦点归还触发按钮', async () => {
    mountSettingsForPlugins({ plugins: samplePlugins });
    await flushMicrotasks();

    const more = document.querySelector<HTMLDetailsElement>('.plugin-more')!;
    const summary = more.querySelector<HTMLElement>('summary')!;
    more.open = true;

    const uninstallBtn = Array.from(more.querySelectorAll('button')).find(b => b.textContent === '卸载')!;
    uninstallBtn.click();
    await flushMicrotasks();

    expect(more.open).toBe(false);
    const overlay = document.getElementById('confirmOverlay')!;
    expect(overlay.classList.contains('show')).toBe(true);

    document.getElementById('confirmCancel')!.click();
    await flushMicrotasks();
    expect(overlay.classList.contains('show')).toBe(false);
    expect(more.open).toBe(false);
    expect(document.activeElement).toBe(summary);
  });

  it('展开另一个扩展菜单时互斥关闭前一个；按 Escape 仅先关闭菜单而非关闭设置窗口', async () => {
    let windowClosed = 0;
    mountSettingsForPlugins({
      plugins: samplePlugins,
      onWindowClose: () => {
        windowClosed += 1;
      },
    });
    await flushMicrotasks();

    const menus = Array.from(document.querySelectorAll<HTMLDetailsElement>('.plugin-more'));
    expect(menus).toHaveLength(2);

    menus[0].open = true;
    menus[0].dispatchEvent(new Event('toggle'));
    menus[1].open = true;
    menus[1].dispatchEvent(new Event('toggle'));
    expect(menus[0].open).toBe(false);
    expect(menus[1].open).toBe(true);

    // 第一次按 Escape：只关闭菜单并把焦点还给 summary，不关闭设置窗口
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
    expect(menus[1].open).toBe(false);
    expect(document.activeElement).toBe(menus[1].querySelector('summary'));
    expect(windowClosed).toBe(0);

    // 菜单关闭后再次按 Escape：才关闭设置窗口
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
    expect(windowClosed).toBe(1);
  });

  it('窗口失焦或切换设置页时自动收起已展开的扩展菜单', async () => {
    mountSettingsForPlugins({ plugins: samplePlugins });
    await flushMicrotasks();

    const more = document.querySelector<HTMLDetailsElement>('.plugin-more')!;
    more.open = true;
    window.dispatchEvent(new Event('blur'));
    expect(more.open).toBe(false);

    more.open = true;
    document.querySelector<HTMLButtonElement>('.nav-item[data-page="general"]')!.click();
    expect(more.open).toBe(false);
  });
});
