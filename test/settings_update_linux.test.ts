import { afterEach, describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const html = readFileSync(join(import.meta.dir, '..', 'src', 'windows', 'settings.html'), 'utf8');
const originalUserAgent = navigator.userAgent;
type TrackedListener = {
  target: EventTarget;
  type: string;
  listener: EventListenerOrEventListenerObject;
  options?: boolean | AddEventListenerOptions;
};
const trackedListeners: TrackedListener[] = [];

function mountLinux() {
  Object.defineProperty(navigator, 'userAgent', {
    value: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15',
    configurable: true,
  });
  const body = html.match(/<body>([\s\S]*)<\/body>/)?.[1];
  if (!body) throw new Error('settings.html missing body');
  const scripts = [...body.matchAll(/<script>([\s\S]*?)<\/script>/g)].map((m) => m[1]);
  document.body.innerHTML = body.replace(/<script>[\s\S]*?<\/script>/g, '');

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

  const opened: string[] = [];
  (window as unknown as Record<string, unknown>).__TAURI__ = {
    core: {
      invoke: async (cmd: string) => {
        if (cmd === 'get_settings') return { schemaVersion: 2, _version: 1, global: {}, sites: {}, pluginConfigs: {} };
        if (cmd === 'get_app_name') return '艾特阅读';
        if (cmd === 'get_app_version') return '2.3.1';
        if (cmd === 'get_installed_plugins') return [];
        if (cmd === 'claim_settings_target') return { page: 'about' };
        return null;
      },
    },
    event: { listen: async () => () => {}, emit: async () => {} },
    window: { getCurrentWindow: () => ({ close: async () => {} }) },
    webviewWindow: { WebviewWindow: class { static async getByLabel() { return null; } } },
    opener: { openUrl: async (url: string) => { opened.push(url); } },
    dialog: {},
  };
  for (const script of scripts) new Function(script)();
  return opened;
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 30));

afterEach(() => {
  while (trackedListeners.length > 0) {
    const item = trackedListeners.pop()!;
    item.target.removeEventListener(item.type, item.listener, item.options);
  }
  Object.defineProperty(navigator, 'userAgent', { value: originalUserAgent, configurable: true });
  document.body.innerHTML = '';
  delete (window as unknown as Record<string, unknown>).__TAURI__;
});

describe('Linux manual update prompt', () => {
  it('shows a short manual-download dialog and opens the latest release page', async () => {
    const opened = mountLinux();
    await settle();

    // Linux 上自动更新开关禁用且有短说明，避免误导。
    expect((document.getElementById('autoUpdate') as HTMLInputElement).disabled).toBe(true);
    expect(document.getElementById('autoUpdate')!.closest('.setting-row')!.textContent).toContain('Linux 为手动更新，此项不生效。');

    (document.getElementById('updateBtn') as HTMLButtonElement).click();
    await settle();
    expect(document.getElementById('confirmOverlay')!.classList.contains('show')).toBe(true);
    expect((document.getElementById('updateBtn') as HTMLButtonElement).disabled).toBe(true);
    expect(document.getElementById('confirmTitle')!.textContent).toBe('手动更新');
    expect(document.getElementById('confirmMessage')!.textContent).toBe('请下载新版 deb 或 PKGBUILD 手动安装。');
    expect(document.getElementById('updateStatus')!.textContent).toBe('请手动下载更新');

    (document.getElementById('confirmOk') as HTMLButtonElement).click();
    await settle();
    expect(opened).toEqual(['https://github.com/dengcb/weixin-reader-desktop/releases/latest']);
    expect(document.getElementById('updateStatus')!.textContent).toBe('已打开下载页');
    expect((document.getElementById('updateBtn') as HTMLButtonElement).disabled).toBe(false);
  });
});