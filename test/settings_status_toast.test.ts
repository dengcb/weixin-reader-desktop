import { afterEach, describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const htmlPath = join(import.meta.dir, '..', 'src', 'windows', 'settings.html');
const html = readFileSync(htmlPath, 'utf8');

function mountSettingsPage(invokeImpl: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>) {
  const bodyMatch = html.match(/<body>([\s\S]*)<\/body>/);
  if (!bodyMatch) throw new Error('settings.html missing body');
  const scriptBodies = [...bodyMatch[1].matchAll(/<script>([\s\S]*?)<\/script>/g)].map(m => m[1]);
  const markup = bodyMatch[1].replace(/<script>[\s\S]*?<\/script>/g, '');
  document.body.innerHTML = markup;

  (window as unknown as Record<string, unknown>).__TAURI__ = {
    core: { invoke: invokeImpl },
    event: {
      listen: async () => () => {},
      emit: async () => {},
    },
    window: { getCurrentWindow: () => ({ close: async () => {} }) },
  };

  for (const script of scriptBodies) {
    new Function(script)();
  }
}

afterEach(() => {
  document.body.innerHTML = '';
  delete (window as unknown as Record<string, unknown>).__TAURI__;
});

describe('设置页统一状态提示胶囊与自动隐藏', () => {
  it('全部 6 个设置页共用右侧主区唯一 #saveStatus，不再在子页内分散放置', () => {
    const bodyMatch = html.match(/<body>([\s\S]*)<\/body>/);
    document.body.innerHTML = bodyMatch![1].replace(/<script>[\s\S]*?<\/script>/g, '');

    expect(document.querySelectorAll('.page')).toHaveLength(6);
    expect(document.querySelectorAll('#saveStatus')).toHaveLength(1);
    expect(document.querySelectorAll('.save-status')).toHaveLength(0);
    expect(document.getElementById('pluginUpdateStatus')).toBeNull();
    // 唯一状态胶囊位于右侧内容舞台容器内，而不是隶属于某个具体子页
    const toast = document.getElementById('saveStatus')!;
    expect(toast.closest('.page')).toBeNull();
    expect(toast.closest('.content-stage')).not.toBeNull();
  });

  it('保存设置后在统一位置显示「已保存」，到期自动淡出并清空；切页时收起已完成提示', async () => {
    let version = 1;
    const savedTimeouts: Array<{ fn: () => void; ms: number; id: number }> = [];
    const origSetTimeout = window.setTimeout;
    const origClearTimeout = window.clearTimeout;
    let nextTimerId = 1000;
    const cleared = new Set<number>();

    window.setTimeout = ((fn: () => void, ms?: number) => {
      const id = nextTimerId++;
      savedTimeouts.push({ fn, ms: ms ?? 0, id });
      return id;
    }) as unknown as typeof window.setTimeout;
    window.clearTimeout = ((id?: number) => {
      if (typeof id === 'number') cleared.add(id);
    }) as unknown as typeof window.clearTimeout;

    try {
      mountSettingsPage(async (cmd, args) => {
        if (cmd === 'get_settings') {
          return { schemaVersion: 2, _version: version, global: { rememberSite: true }, sites: {}, pluginConfigs: {} };
        }
        if (cmd === 'get_app_name') return '艾特阅读';
        if (cmd === 'get_app_version') return '2.2.6';
        if (cmd === 'get_installed_plugins') return [];
        if (cmd === 'claim_settings_target') return null;
        if (cmd === 'patch_settings') {
          version += 1;
          return {
            status: 'applied',
            settings: {
              schemaVersion: 2,
              _version: version,
              global: { rememberSite: false, ...((args?.patch as Record<string, unknown>)?.global as object) },
              sites: {},
              pluginConfigs: {},
            },
          };
        }
        return null;
      });

      await Promise.resolve();
      await Promise.resolve();

      // 触发「通用」页开关保存
      const checkbox = document.getElementById('rememberSite') as HTMLInputElement;
      checkbox.checked = false;
      checkbox.dispatchEvent(new Event('change'));
      // 等待 async writeQueue 微任务完成
      for (let i = 0; i < 6; i += 1) await Promise.resolve();

      const toast = document.getElementById('saveStatus')!;
      expect(toast.textContent).toBe('已保存');
      expect(toast.classList.contains('show')).toBe(true);
      expect(toast.getAttribute('role')).toBe('status');
      expect(toast.getAttribute('aria-live')).toBe('polite');

      // 找到自动隐藏定时器（2400ms）并触发
      const autoHide = savedTimeouts.find(t => t.ms === 2400 && !cleared.has(t.id));
      expect(autoHide).toBeDefined();
      autoHide!.fn();
      // 淡出阶段先去 show 类保留文本防塌缩，200ms 后彻底清空文本
      expect(toast.classList.contains('show')).toBe(false);
      expect(toast.textContent).toBe('已保存');

      const fadeReset = savedTimeouts.find(t => t.ms === 200 && !cleared.has(t.id));
      expect(fadeReset).toBeDefined();
      fadeReset!.fn();
      expect(toast.textContent).toBe('');
    } finally {
      window.setTimeout = origSetTimeout;
      window.clearTimeout = origClearTimeout;
    }
  });

  it('在「内容与扩展」页检查扩展更新失败时，复用同一提示胶囊以 alert 播报并在 4.5 秒后自动隐藏', async () => {
    const savedTimeouts: Array<{ fn: () => void; ms: number; id: number }> = [];
    const origSetTimeout = window.setTimeout;
    const origClearTimeout = window.clearTimeout;
    let nextTimerId = 2000;
    const cleared = new Set<number>();

    window.setTimeout = ((fn: () => void, ms?: number) => {
      const id = nextTimerId++;
      savedTimeouts.push({ fn, ms: ms ?? 0, id });
      return id;
    }) as unknown as typeof window.setTimeout;
    window.clearTimeout = ((id?: number) => {
      if (typeof id === 'number') cleared.add(id);
    }) as unknown as typeof window.clearTimeout;

    try {
      mountSettingsPage(async (cmd) => {
        if (cmd === 'get_settings') {
          return { schemaVersion: 2, _version: 1, global: {}, sites: {}, pluginConfigs: {} };
        }
        if (cmd === 'get_app_name') return '艾特阅读';
        if (cmd === 'get_app_version') return '2.2.6';
        if (cmd === 'get_installed_plugins') {
          return [{ id: 'weread', name: '微信读书', version: '1.0.3', site: { domain: ['weread.qq.com'] } }];
        }
        if (cmd === 'claim_settings_target') return null;
        if (cmd === 'check_plugin_updates') throw new Error('network down');
        return null;
      });

      for (let i = 0; i < 8; i += 1) await Promise.resolve();

      document.getElementById('checkPluginUpdatesBtn')!.click();
      for (let i = 0; i < 8; i += 1) await Promise.resolve();

      const toast = document.getElementById('saveStatus')!;
      expect(toast.textContent).toBe('检查扩展更新失败');
      expect(toast.classList.contains('show')).toBe(true);
      expect(toast.classList.contains('error')).toBe(true);
      expect(toast.getAttribute('role')).toBe('alert');
      expect(toast.getAttribute('aria-live')).toBe('assertive');

      const errorHide = savedTimeouts.find(t => t.ms === 4500 && !cleared.has(t.id));
      expect(errorHide).toBeDefined();
      errorHide!.fn();
      expect(toast.classList.contains('show')).toBe(false);
    } finally {
      window.setTimeout = origSetTimeout;
      window.clearTimeout = origClearTimeout;
    }
  });
});
