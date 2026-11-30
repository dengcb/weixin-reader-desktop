import { afterEach, describe, expect, it, mock } from 'bun:test';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import type { PluginAPI, PluginManifest } from '../../src/scripts/core/plugin_types';
import { DuokanPlugin } from './index';

interface ApiStub {
  api: PluginAPI;
  storageMap: Map<string, unknown>;
  settingsMap: Map<string, unknown>;
  injectedStyles: Map<string, string>;
  emitSettings: (patch: Record<string, unknown>) => void;
}

const DEFAULT_STYLE_FILES: Record<string, string> = {
  'toolbar.css': '.m-reader .rd_other, .m-reader .rd_cntrl { display: none !important; }',
  'theme-night.css': '@media (prefers-color-scheme: dark) { .m-reader .rd_cnt { background-color: #1b1d1f !important; } }',
};

const createApi = (
  initialSettings: Record<string, unknown> = {},
  styleFiles: Record<string, string> = DEFAULT_STYLE_FILES,
): ApiStub => {
  const storageMap = new Map<string, unknown>();
  const settingsMap = new Map<string, unknown>(Object.entries(initialSettings));
  const injectedStyles = new Map<string, string>();
  const listeners = new Set<(settings: Record<string, unknown>) => void>();
  const api = {
    log: { debug() {}, info() {}, warn() {}, error() {} },
    style: {
      inject(id: string, css: string) {
        injectedStyles.set(id, css);
      },
      remove(id: string) {
        injectedStyles.delete(id);
      },
      getFile: (name: string) => styleFiles[name] ?? '',
    },
    storage: {
      get: async (key: string) => (storageMap.has(key) ? storageMap.get(key)! : null),
      set: async (key: string, value: unknown) => {
        storageMap.set(key, value);
      },
      remove: async (key: string) => {
        storageMap.delete(key);
      },
      keys: async () => [...storageMap.keys()],
    },
    settings: {
      get: (key: string, defaultValue?: unknown) =>
        settingsMap.has(key) ? settingsMap.get(key) : defaultValue,
      set: async (key: string, value: unknown) => {
        settingsMap.set(key, value);
      },
      getAll: () => Object.fromEntries(settingsMap),
      subscribe: (listener: (settings: Record<string, unknown>) => void) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
    },
    toast: { show() {} },
  } as unknown as PluginAPI;
  const emitSettings = (patch: Record<string, unknown>): void => {
    for (const [key, value] of Object.entries(patch)) {
      settingsMap.set(key, value);
    }
    const snapshot = Object.fromEntries(settingsMap);
    for (const listener of listeners) listener(snapshot);
  };
  return { api, storageMap, settingsMap, injectedStyles, emitSettings };
};

const withViewport = (width: number, height: number): void => {
  Object.defineProperty(window, 'innerWidth', { value: width, configurable: true });
  Object.defineProperty(window, 'innerHeight', { value: height, configurable: true });
};

const withManifestDomain = (plugin: DuokanPlugin, domain: string[]): void => {
  const site = plugin.manifest.site;
  const manifest: PluginManifest = {
    ...plugin.manifest,
    site: {
      domain,
      homeUrl: site?.homeUrl ?? 'https://www.duokan.com/pc/',
      readerPattern: site?.readerPattern ?? '/reader/www/app\\.html',
    },
  };
  Object.defineProperty(plugin, 'manifest', { value: manifest, configurable: true });
};

describe('DuokanPlugin', () => {
  afterEach(() => {
    history.replaceState({}, '', '/');
    document.documentElement.className = '';
    document.body.id = '';
    document.body.replaceChildren();
    withViewport(1280, 720);
    sessionStorage.clear();
  });

  it('清单契约：声明隐藏工具栏、自动翻页与原生深浅接管', () => {
    const plugin = new DuokanPlugin();
    expect(plugin.manifest.id).toBe('duokan');
    expect(plugin.manifest.site?.domain).toEqual(['duokan.com']);
    expect(plugin.manifest.site?.homeUrl).toBe('https://www.duokan.com/pc/');
    expect(plugin.manifest.site?.readerPattern).toBe('/reader/www/app\\.html');
    expect(plugin.manifest.capabilities.hideToolbar).toBe(true);
    expect(plugin.manifest.capabilities.autoFlip).toBe(true);
    expect(plugin.manifest.capabilities.nativeTheme).toBe(true);
    expect(plugin.manifest.capabilities.doubleColumn).toBeFalsy();
    expect(plugin.manifest.capabilities.chapterNav).toBe(true);
    expect(plugin.manifest.capabilities.progressTracker).toBe(true);
    expect(plugin.getReaderMenuItems()).toEqual(['hide_toolbar', 'auto_flip']);
    const { api } = createApi();
    plugin.onLoad(api);
    const styles = plugin.getStyles();
    expect(styles.toolbar?.enabled).toBe(DEFAULT_STYLE_FILES['toolbar.css']);
    expect(styles.custom?.nightTone).toBe(DEFAULT_STYLE_FILES['theme-night.css']);
    plugin.onUnload();
  });

  it('隐藏工具栏与正文系统深色模式：仅在阅读页按开关与能力生效并在卸载时清理', () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    const { api, injectedStyles, emitSettings } = createApi({ hideToolbar: false });
    const plugin = new DuokanPlugin();
    plugin.onLoad(api);

    // 默认未开启隐藏工具栏：不注入 toolbar.css，但阅读页自动注入系统深色模式并挂根类
    expect(document.documentElement.classList.contains('atreader-duokan-reader')).toBe(true);
    expect(injectedStyles.has('toolbar')).toBe(false);
    expect(injectedStyles.get('theme-night')).toBe(DEFAULT_STYLE_FILES['theme-night.css']);

    // 开启「隐藏工具栏」：立即注入 toolbar.css；关闭后立即移除
    emitSettings({ hideToolbar: true });
    expect(injectedStyles.get('toolbar')).toBe(DEFAULT_STYLE_FILES['toolbar.css']);
    emitSettings({ hideToolbar: false });
    expect(injectedStyles.has('toolbar')).toBe(false);

    // 卸载时清理全部样式与根类
    emitSettings({ hideToolbar: true });
    plugin.onUnload();
    expect(injectedStyles.size).toBe(0);
    expect(document.documentElement.classList.contains('atreader-duokan-reader')).toBe(false);
  });

  it('非阅读页（书城/书架）与禁用 hideToolbar 能力时不得注入阅读页样式', () => {
    history.replaceState({}, '', '/pc/');
    const homeApi = createApi({ hideToolbar: true });
    const homePlugin = new DuokanPlugin();
    homePlugin.onLoad(homeApi.api);
    expect(homeApi.injectedStyles.size).toBe(0);
    expect(document.documentElement.classList.contains('atreader-duokan-reader')).toBe(false);
    homePlugin.onUnload();

    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    const readerApi = createApi({ hideToolbar: true });
    const disabledPlugin = new DuokanPlugin();
    Object.defineProperty(disabledPlugin, 'manifest', {
      value: {
        ...disabledPlugin.manifest,
        capabilities: { ...disabledPlugin.manifest.capabilities, hideToolbar: false },
      },
      configurable: true,
    });
    disabledPlugin.onLoad(readerApi.api);
    expect(readerApi.injectedStyles.has('toolbar')).toBe(false);
    expect(readerApi.injectedStyles.has('theme-night')).toBe(true);
    disabledPlugin.onUnload();
  });

  it('样式表契约：toolbar.css 覆盖左右工具栏，theme-night.css 跟随系统深色且隔离在阅读页', async () => {
    const dir = join(import.meta.dir, 'styles');
    const [toolbarCss, nightCss] = await Promise.all([
      readFile(join(dir, 'toolbar.css'), 'utf8'),
      readFile(join(dir, 'theme-night.css'), 'utf8'),
    ]);
    expect(toolbarCss).toContain('.m-reader .rd_other');
    expect(toolbarCss).toContain('.m-reader .rd_cntrl');
    expect(toolbarCss).toContain('display: none !important');

    expect(nightCss).toContain('html.atreader-duokan-reader');
    expect(nightCss).toContain('color-scheme: light dark');
    expect(nightCss).toContain('@media (prefers-color-scheme: dark)');
    expect(nightCss).toContain('.m-reader .rd_cnt .book_page_wrapper');
    expect(nightCss).toContain('.book_page_wrapper:not(.fullscreen) .book_page .text svg text');
    expect(nightCss).toContain('.book_page_wrapper:not(.fullscreen) .book_page .image .image-clip[note-data] img');
    // 绝不可裸写全局 html/body 背景规则，避免 boot_styles 在 /pc/ 书城页误伤非阅读页
    expect(nightCss).not.toMatch(/^\s*(html|body)\s*\{/m);
  });

  it('域名匹配遵循 DNS label 后缀且不误匹配父串', () => {
    history.replaceState({}, '', '/reader/www/app.html?id=x');
    const plugin = new DuokanPlugin();
    const host = window.location.hostname;

    withManifestDomain(plugin, [host]);
    expect(plugin.matchesDomain()).toBe(true);
    withManifestDomain(plugin, [`sub.${host}`]);
    expect(plugin.matchesDomain()).toBe(false);
    withManifestDomain(plugin, ['duokan.com']);
    expect(plugin.matchesDomain()).toBe(false);
  });

  it('阅读页与首页判定（带书号 query 也算阅读页）', () => {
    const plugin = new DuokanPlugin();
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    expect(plugin.isReaderPage()).toBe(true);
    expect(plugin.isHomePage()).toBe(false);
    history.replaceState({}, '', '/pc/');
    expect(plugin.isReaderPage()).toBe(false);
    expect(plugin.isHomePage()).toBe(true);
  });

  it('双页对开默认：单页态点击一次阅读模式键；窗口外的单页视为用户选择不再干预', async () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    document.body.id = 'vertical_reader';
    const patternClick = mock(() => undefined);
    const pattern = document.createElement('span');
    pattern.className = 'j-pattern';
    pattern.addEventListener('click', patternClick);
    document.body.append(pattern);

    const { api } = createApi();
    const plugin = new DuokanPlugin();
    // 注意：本测试环境的 MutationObserver 只交付 observe 同一任务内的变异
    //（happy-dom 限制，真实 WebKit 无此问题），断言前不做跨 tick 等待。
    plugin.onLoad(api);
    // 与翻页无关的单页（8 秒窗口外）：用户手动选择，尊重不再干预
    document.body.id = 'vertical_reader';
    await new Promise(resolve => setTimeout(resolve, 30));
    expect(patternClick).toHaveBeenCalledTimes(1);
    plugin.onUnload();
  });

  it('章节切换后的模式重置：翻页 8 秒窗口内自动修复（上限 5 次）', async () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    document.body.id = 'horizontal_reader';
    const patternClick = mock(() => undefined);
    const pattern = document.createElement('span');
    pattern.className = 'j-pattern';
    pattern.addEventListener('click', patternClick);
    document.body.append(pattern);

    const { api } = createApi();
    const plugin = new DuokanPlugin();
    // 观察器在 onLoad 内挂载，同一任务内的 id 变更在本环境也能交付
    plugin.onLoad(api);
    expect(patternClick).not.toHaveBeenCalled();

    // 翻页建立 8 秒重置窗口，随后站点把模式重置回单页 → 自动修复一次
    plugin.nextPage();
    document.body.id = 'vertical_reader';
    await new Promise(resolve => setTimeout(resolve, 30));
    expect(patternClick).toHaveBeenCalledTimes(1);
    plugin.onUnload();
  });

  it('双页对开默认：已是 horizontal_reader 时不点击', () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    document.body.id = 'horizontal_reader';
    const patternClick = mock(() => undefined);
    const pattern = document.createElement('span');
    pattern.className = 'j-pattern';
    pattern.addEventListener('click', patternClick);
    document.body.append(pattern);

    const { api } = createApi();
    const plugin = new DuokanPlugin();
    plugin.onLoad(api);
    expect(patternClick).not.toHaveBeenCalled();
    plugin.onUnload();
  });

  it('翻页桥接：阅读页上派发合成 ←/→ 方向键，非阅读页不派发', () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    const seen: Array<Record<string, unknown>> = [];
    const listener = (event: KeyboardEvent) => {
      seen.push({ type: event.type, key: event.key, keyCode: event.keyCode, defaultPrevented: event.defaultPrevented });
    };
    document.addEventListener('keydown', listener);
    document.addEventListener('keyup', listener);

    const plugin = new DuokanPlugin();
    plugin.nextPage();
    plugin.prevPage();
    document.removeEventListener('keydown', listener);
    document.removeEventListener('keyup', listener);
    // 桥接契约：合成事件必须携带真实 keyCode/which（defineProperty 注入），
    // 站点翻页处理读 e.keyCode（L-P1-3 处置修正：WebRunner 引擎支持 init
    // keyCode，删除曾致多看音量键翻页失效）。
    expect(seen).toEqual([
      { type: 'keydown', key: 'ArrowRight', keyCode: 39, defaultPrevented: false },
      { type: 'keyup', key: 'ArrowRight', keyCode: 39, defaultPrevented: false },
      { type: 'keydown', key: 'ArrowLeft', keyCode: 37, defaultPrevented: false },
      { type: 'keyup', key: 'ArrowLeft', keyCode: 37, defaultPrevented: false },
    ]);

    history.replaceState({}, '', '/pc/');
    seen.length = 0;
    plugin.nextPage();
    expect(seen).toEqual([]);
  });

  it('双页门槛补偿：纯函数档位计算（宽>1520 与矮窗≤888 天然双页，窄高窗越槛）', () => {
    // 1512×982 整窗（大屏单页档）→ 0.98 微缩越槛
    expect(DuokanPlugin.spreadZoomFor(1512, 982)).toBe(0.98);
    expect(DuokanPlugin.spreadZoomFor(1400, 900)).toBe(0.91);
    // 0.85 缩放下限：1293 尚可越槛，1292 恰好压线（1520.0 不大于 1520）
    expect(DuokanPlugin.spreadZoomFor(1300, 900)).toBe(0.85);
    expect(DuokanPlugin.spreadZoomFor(1293, 900)).toBe(0.85);
    expect(DuokanPlugin.spreadZoomFor(1292, 900)).toBeNull();
    // 宽窗天然双页、矮窗（≤888）站点小屏档天然双页、极窄窗放不下、非法输入
    expect(DuokanPlugin.spreadZoomFor(1600, 982)).toBeNull();
    expect(DuokanPlugin.spreadZoomFor(1200, 800)).toBeNull();
    expect(DuokanPlugin.spreadZoomFor(1512, 888)).toBeNull();
    expect(DuokanPlugin.spreadZoomFor(1000, 982)).toBeNull();
    expect(DuokanPlugin.spreadZoomFor(Number.NaN, 982)).toBeNull();
    expect(DuokanPlugin.spreadZoomFor(1400, 0)).toBeNull();
    // 每一档都必须真的越过站点门槛
    for (let width = 1293; width <= 1520; width++) {
      const zoom = DuokanPlugin.spreadZoomFor(width, 982);
      expect(zoom).not.toBeNull();
      expect(width / (zoom as number)).toBeGreaterThan(1520);
    }
  });

  it('双页门槛补偿：默认 zoom 自动档写入站点设置并记录档位', async () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    document.body.id = 'horizontal_reader';
    withViewport(1512, 982);
    const { api, storageMap, settingsMap } = createApi();
    const plugin = new DuokanPlugin();
    plugin.onLoad(api);
    await (plugin as unknown as { evaluateSpreadZoom(): Promise<void> }).evaluateSpreadZoom();

    expect(settingsMap.get('zoom')).toBe(0.98);
    expect(storageMap.get('spread-auto-zoom')).toBe(0.98);
    plugin.onUnload();
  });

  it('双页门槛补偿：矮窗（站点小屏档天然双页）不补偿', async () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    document.body.id = 'horizontal_reader';
    withViewport(1200, 800);
    const { api, storageMap, settingsMap } = createApi();
    const plugin = new DuokanPlugin();
    plugin.onLoad(api);
    await (plugin as unknown as { evaluateSpreadZoom(): Promise<void> }).evaluateSpreadZoom();

    expect(settingsMap.has('zoom')).toBe(false);
    expect(storageMap.has('spread-auto-zoom')).toBe(false);
    plugin.onUnload();
  });

  it('双页门槛补偿：用户手动档（zoom≠1.0 且无自动记录）绝不覆写', async () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    document.body.id = 'horizontal_reader';
    withViewport(1512, 982);
    const { api, storageMap, settingsMap } = createApi();
    settingsMap.set('zoom', 0.9);
    const plugin = new DuokanPlugin();
    plugin.onLoad(api);
    await (plugin as unknown as { evaluateSpreadZoom(): Promise<void> }).evaluateSpreadZoom();

    expect(settingsMap.get('zoom')).toBe(0.9);
    expect(storageMap.has('spread-auto-zoom')).toBe(false);
    plugin.onUnload();
  });

  it('双页门槛补偿：zoom 与自动档记录不一致 = 用户已接管，清除记录', async () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    document.body.id = 'horizontal_reader';
    withViewport(1512, 982);
    const { api, storageMap, settingsMap } = createApi();
    settingsMap.set('zoom', 0.75);
    storageMap.set('spread-auto-zoom', 0.98);
    const plugin = new DuokanPlugin();
    plugin.onLoad(api);
    await (plugin as unknown as { evaluateSpreadZoom(): Promise<void> }).evaluateSpreadZoom();

    expect(storageMap.has('spread-auto-zoom')).toBe(false);
    expect(settingsMap.get('zoom')).toBe(0.75);
    plugin.onUnload();
  });

  it('双页门槛补偿：自动档在位且物理窗口变宽 → 释放补偿回 1.0', async () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    document.body.id = 'horizontal_reader';
    // 0.98 生效下物理窗口 1600×982：CSS 视口 = 物理 / 0.98
    withViewport(1633, 1002);
    const { api, storageMap, settingsMap } = createApi();
    settingsMap.set('zoom', 0.98);
    storageMap.set('spread-auto-zoom', 0.98);
    const plugin = new DuokanPlugin();
    plugin.onLoad(api);
    await (plugin as unknown as { evaluateSpreadZoom(): Promise<void> }).evaluateSpreadZoom();

    expect(settingsMap.get('zoom')).toBe(1.0);
    expect(storageMap.has('spread-auto-zoom')).toBe(false);
    plugin.onUnload();
  });

  it('双页门槛补偿：自动档在位且视口未变 → 幂等不动作', async () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    document.body.id = 'horizontal_reader';
    withViewport(1542, 1002);
    const { api, storageMap, settingsMap } = createApi();
    settingsMap.set('zoom', 0.98);
    storageMap.set('spread-auto-zoom', 0.98);
    const plugin = new DuokanPlugin();
    plugin.onLoad(api);
    await (plugin as unknown as { evaluateSpreadZoom(): Promise<void> }).evaluateSpreadZoom();

    expect(settingsMap.get('zoom')).toBe(0.98);
    expect(storageMap.get('spread-auto-zoom')).toBe(0.98);
    plugin.onUnload();
  });

  it('上下切章：按页脚实时页码定位并跳转上一章/下一章，同页父子章去重且跳过 disable', () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    const clicked: string[] = [];
    document.body.innerHTML = `
      <div class="rd_footer j-md-footer"><div class="left">14/120</div><div class="right">15/120</div></div>
      <div class="u-side-layer j-md-toc" style="display:none">
        <div class="rd_dirct">
          <ul class="nav nav-list">
            <li><a class="j-itm" page_from="5" page_to="20">第一卷</a>
              <ul class="nav nav-list">
                <li><a class="j-itm" page_from="5" page_to="11">第一章</a></li>
                <li class="active"><a class="j-itm" page_from="12" page_to="20">第二章</a></li>
              </ul>
            </li>
            <li><a class="j-itm disable" page_from="21" page_to="30">未购章</a></li>
            <li><a class="j-itm" page_from="31" page_to="45">第四章</a></li>
          </ul>
        </div>
      </div>
    `;
    document.querySelectorAll<HTMLElement>('.j-itm').forEach((el) => {
      el.addEventListener('click', () => clicked.push(el.textContent?.trim() ?? ''));
    });

    const plugin = new DuokanPlugin();
    // 当前第 14 页落在第二章（page_from=12）：下一章应跳过 disable 落到第四章，上一章落到第一章
    expect(plugin.nextChapter()).toBe(true);
    expect(plugin.prevChapter()).toBe(true);
    expect(clicked).toEqual(['第四章', '第一章']);

    // 在首章（第 5 页）时上一章越界返回 false；切到尾章（第 35 页）时下一章越界返回 false
    document.querySelector('.j-md-footer .left')!.textContent = '5/120';
    expect(plugin.prevChapter()).toBe(false);
    document.querySelector('.j-md-footer .left')!.textContent = '35/120';
    expect(plugin.nextChapter()).toBe(false);
  });

  it('上下切章：首次未打开目录时静默拉起渲染并跳转，首尾越界时收起临时目录', () => {
    history.replaceState({}, '', '/reader/www/app.html?id=ed873c9e');
    let tocVisible = false;
    let tocToggleCount = 0;
    const jumpedTo: number[] = [];

    document.body.innerHTML = `
      <div class="j-md-ctrl"><span class="j-toc"></span></div>
      <div class="rd_footer j-md-footer"><div class="left">1/50</div></div>
      <div class="u-side-layer j-md-toc" style="display:none"><div class="rd_dirct"></div></div>
    `;
    const panel = document.querySelector<HTMLElement>('.u-side-layer.j-md-toc')!;
    const dirct = document.querySelector<HTMLElement>('.rd_dirct')!;
    const tocBtn = document.querySelector<HTMLElement>('.j-toc')!;
    tocBtn.addEventListener('click', () => {
      tocToggleCount += 1;
      tocVisible = !tocVisible;
      panel.style.display = tocVisible ? 'block' : 'none';
      if (tocVisible && dirct.children.length === 0) {
        dirct.innerHTML = `
          <ul class="nav nav-list">
            <li class="active"><a class="j-itm" page_from="1" page_to="10">第一章</a></li>
            <li><a class="j-itm" page_from="11" page_to="25">第二章</a></li>
          </ul>
        `;
        dirct.querySelectorAll<HTMLElement>('.j-itm').forEach((el) => {
          el.addEventListener('click', () => {
            jumpedTo.push(Number(el.getAttribute('page_from')));
            // 多看真实行为：点击目录项会自动隐藏抽屉
            tocVisible = false;
            panel.style.display = 'none';
          });
        });
      }
    });

    const plugin = new DuokanPlugin();
    // 首次在第一章按上一章：静默打开渲染后发现越界，应自动再关回目录且移除隐藏样式
    expect(plugin.prevChapter()).toBe(false);
    expect(tocToggleCount).toBe(2);
    expect(tocVisible).toBe(false);
    expect(document.querySelector('style[data-atreader-duokan-silent-toc]')).toBeNull();

    // 按下一章：直接复用已渲染的 .j-itm 跳到第二章（page_from=11）
    expect(plugin.nextChapter()).toBe(true);
    expect(jumpedTo).toEqual([11]);
    expect(tocVisible).toBe(false);
  });
});
