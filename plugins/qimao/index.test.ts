import { afterEach, describe, expect, it } from 'bun:test';
import type { PluginAPI, PluginManifest } from '../../src/scripts/core/plugin_types';
import { QimaoPlugin } from './index';

const READER_URL = '/shuku/222767-16480917400002/';

/** 等分页器绑定：happy-dom 没有 #__nuxt（按已完成 hydration 处理），
 * 随后是主题门（无站点偏好直通；有偏好最多等 400ms 上限）+ 100ms 收尾，
 * 取最坏路径再留余量。 */
const settlePagination = (): Promise<void> => new Promise(resolve => setTimeout(resolve, 650));

const readerMarkup = () => {
  document.body.innerHTML = `
    <div class="reader-header"><div class="reader-header-con">七猫</div></div>
    <ul class="reader-fixed-left">
      <li class="go-back"><a class="reader-fixed-left-link"><span class="title">返回</span></a></li>
    </ul>
    <div class="chapter-detail">
      <div class="chapter-detail-wrap reader-box">
        <div class="chapter-detail-wrap-info">
          <h2 class="chapter-title">第2章 一鸣惊人</h2>
          <dl class="chapter-tips"><dt>书名：</dt><dd>测试之书</dd></dl>
        </div>
        <div class="chapter-detail-wrap-content">
          <div class="chapter-detail-article"><div class="article"><p>正文</p></div></div>
        </div>
      </div>
    </div>
    <ul class="qm-fixed-right">
      <li class="qm-fixed-right-item click catalog">目录</li>
      <li class="clearfix ref-catalog-li-1">第1章</li>
      <li class="clearfix active ref-catalog-li-2">第2章</li>
      <li class="clearfix ref-catalog-li-3">第3章</li>
    </ul>
    <div class="qm-mod reader-setting">
      <div class="qm-mod-th"><a class="qm-btn important">恢复默认</a></div>
      <div class="qm-mod-tb">
        <ul class="reader-setting-list">
          <li class="reader-setting-list-item">
            <dt>字体大小：</dt>
            <dd><div class="fonst-size-set">30</div></dd>
          </li>
          <li class="reader-setting-list-item">
            <dt>正文字体：</dt>
            <dd class="font-family-set">
              <span class="font-family-set-item active">系统</span>
              <span class="font-family-set-item">宋体</span>
            </dd>
          </li>
        </ul>
      </div>
    </div>
    <a class="qm-btn" href="/shuku/222767-16480917400001/">上一章</a>
    <a class="qm-btn" href="/shuku/222767-16480917400003/">下一章</a>`;
};

const createApi = (settings: Record<string, unknown> = {}) => {
  const stored = new Map<string, unknown>();
  const toastMessages: string[] = [];
  const styleFiles: Record<string, string> = {
    'reader.css': 'body.atreader-qimao-paged { overflow: hidden; }',
    'progress.css': '.atreader-qimao-page-indicator { position: fixed; }',
    'wide.css': 'body.atreader-qimao-paged { --atreader-page-ratio: 90%; }',
    'toolbar.css': '.reader-fixed-left, .qm-fixed-right { display: none; }',
    'navbar.css': '.reader-header { display: none; }',
    'layout-toggle.css': '.atreader-qimao-layout-toggle { cursor: pointer; }',
    'theme-text.css': '.reader-layout-theme[data-theme=dark] .chapter-detail-article { color: #ccc; }',
    'theme-night.css': '.reader-layout-theme[data-theme=dark] .chapter-detail-wrap { background-color: #141517; }',
  };
  const api = {
    style: {
      inject(id: string, css: string) {
        let style = document.getElementById(`test-${id}`) as HTMLStyleElement | null;
        if (!style) {
          style = document.createElement('style');
          style.id = `test-${id}`;
          document.head.append(style);
        }
        style.textContent = css;
      },
      remove(id: string) { document.getElementById(`test-${id}`)?.remove(); },
      has(id: string) { return document.getElementById(`test-${id}`) !== null; },
      getFile(name: string) { return styleFiles[name] ?? null; },
      listFiles() { return Object.keys(styleFiles); },
    },
    settings: {
      get<T>(_key: string, defaultValue?: T) { return defaultValue as T; },
      async set() {},
      getAll() { return settings; },
      subscribe() { return () => undefined; },
    },
    storage: {
      async get<T>(key: string) { return (stored.get(key) as T | undefined) ?? null; },
      async set(key: string, value: unknown) { stored.set(key, value); },
      async remove(key: string) { stored.delete(key); },
      async keys() { return [...stored.keys()]; },
    },
    toast: { show(text: string) { toastMessages.push(text); } },
    log: { debug() {}, info() {}, warn() {}, error() {} },
  } as unknown as PluginAPI;
  return { api, stored, toastMessages };
};

/** 记录章节链接点击并阻止 happy-dom 触发导航。 */
const captureChapterClicks = (): { clicked: string[]; release: () => void } => {
  const clicked: string[] = [];
  const capture = (event: Event) => {
    const target = event.target as HTMLElement;
    if (target?.tagName === 'A') {
      clicked.push((target.textContent || '').trim());
      event.preventDefault();
    }
  };
  document.addEventListener('click', capture);
  return { clicked, release: () => document.removeEventListener('click', capture) };
};

describe('Qimao page detection', () => {
  afterEach(() => {
    history.replaceState({}, '', '/');
  });

  it('recognizes chapter pages and the reader index page', () => {
    const plugin = new QimaoPlugin();

    history.replaceState({}, '', READER_URL);
    expect(plugin.isReaderPage()).toBe(true);

    history.replaceState({}, '', '/reader/index/222767/');
    expect(plugin.isReaderPage()).toBe(true);

    history.replaceState({}, '', '/shuku/222767/');
    expect(plugin.isReaderPage()).toBe(false);

    history.replaceState({}, '', '/');
    expect(plugin.isReaderPage()).toBe(false);
    expect(plugin.isHomePage()).toBe(true);
  });
});

describe('Qimao reading progress from the native catalog', () => {
  afterEach(() => {
    history.replaceState({}, '', '/');
    document.body.replaceChildren();
  });

  it('derives chapter progress and book summary from the active catalog item', async () => {
    history.replaceState({}, '', READER_URL);
    readerMarkup();
    const plugin = new QimaoPlugin();

    expect(plugin.getChapterProgress()).toBe(67);
    expect(await plugin.getBookProgress()).toEqual({
      progress: 67,
      chapterIdx: 2,
      summary: '测试之书 · 第 2/3 章',
    });
  });

  it('returns zero progress when the catalog is missing or unpositioned', () => {
    history.replaceState({}, '', READER_URL);
    document.body.innerHTML = '<p>正文</p>';
    const plugin = new QimaoPlugin();

    expect(plugin.getChapterProgress()).toBe(0);
  });
});

describe('Qimao native toolbar layout toggle', () => {
  afterEach(() => {
    history.replaceState({}, '', '/');
    sessionStorage.clear();
    document.body.replaceChildren();
    document.body.className = '';
    document.head.querySelectorAll('style[id^="test-"]').forEach(style => style.remove());
  });

  it('appends the action button and cycles double, single, double', async () => {
    history.replaceState({}, '', READER_URL);
    readerMarkup();
    const { api, stored } = createApi();
    const plugin = new QimaoPlugin();

    plugin.onLoad(api);
    await settlePagination();

    const toolbar = document.querySelector('.qm-fixed-right')!;
    const toggle = toolbar.firstElementChild as HTMLElement;
    expect(toggle.classList.contains('atreader-qimao-layout-toggle')).toBe(true);
    expect(toggle.lastElementChild?.textContent).toBe('单列');
    expect(document.body.classList.contains('atreader-qimao-paged')).toBe(true);
    expect(document.getElementById('test-progress')).not.toBeNull();

    toggle.click();
    expect(toggle.lastElementChild?.textContent).toBe('双栏');
    expect(document.body.classList.contains('atreader-qimao-paged')).toBe(false);
    expect(document.getElementById('test-progress')).toBeNull();
    expect(stored.get('double-column-enabled')).toBe(false);

    toggle.click();
    expect(toggle.lastElementChild?.textContent).toBe('单列');
    expect(document.body.classList.contains('atreader-qimao-paged')).toBe(true);
    expect(document.getElementById('test-progress')).not.toBeNull();

    plugin.onUnload();
    expect(document.querySelector('.atreader-qimao-layout-toggle')).toBeNull();
    expect(document.querySelector('.atreader-qimao-font-adjustable')).toBeNull();
  });

  it('injects 可调 + 字重大小 into the native reading settings panel', async () => {
    history.replaceState({}, '', READER_URL);
    readerMarkup();
    const { api, stored } = createApi();
    const plugin = new QimaoPlugin();

    plugin.onLoad(api);
    await settlePagination();

    const set = document.querySelector('.font-family-set')!;
    const adjustable = set.querySelector<HTMLElement>('.atreader-qimao-font-adjustable')!;
    const weightRow = document.querySelector<HTMLElement>('.atreader-qimao-weight-row')!;
    expect(adjustable).not.toBeNull();
    expect(adjustable.textContent).toBe('可调');
    expect(set.lastElementChild).toBe(adjustable);
    // 默认未开启可调：不覆盖站点字体，字重行隐藏、不注入样式
    expect(weightRow.style.display).toBe('none');
    expect(document.getElementById('test-font-adjustable')).toBeNull();

    adjustable.click();
    expect(adjustable.classList.contains('active')).toBe(true);
    expect(set.querySelector('.font-family-set-item.active')).toBe(adjustable);
    expect(weightRow.style.display).toBe('');
    expect(stored.get('adjustable-font')).toBe(true);
    const css = document.getElementById('test-font-adjustable')?.textContent ?? '';
    expect(css).toContain('font-weight: 400');
    expect(css).toContain('PingFang SC');

    const options = weightRow.querySelectorAll<HTMLElement>('.atreader-qimao-weight-option');
    expect(options.length).toBe(3);
    expect(Array.from(options).map(o => o.textContent)).toEqual(['粗', '中', '细']);
    expect(options[1].classList.contains('active')).toBe(true);

    options[0].click();
    expect(stored.get('font-weight-index')).toBe(0);
    expect(document.getElementById('test-font-adjustable')?.textContent)
      .toContain('font-weight: 600');
    expect(options[0].classList.contains('active')).toBe(true);

    options[2].click();
    const lightCss = document.getElementById('test-font-adjustable')?.textContent ?? '';
    expect(lightCss).toContain('font-weight: 300');
    // 不得顺带改字号（em/% 会按父级基字号解析，把文字压小）
    expect(lightCss).not.toContain('font-size');

    // 站点面板高度是定值，追加字重行后必须放开高度，否则溢出背景
    const panel = document.querySelector<HTMLElement>('.qm-mod.reader-setting')!;
    expect(panel.style.height).toBe('auto');

    // 点站点自带的「宋体」退出可调：移除覆盖样式、隐藏字重行
    const songti = Array.from(set.querySelectorAll<HTMLElement>('.font-family-set-item'))
      .find(item => item.textContent === '宋体')!;
    songti.click();
    expect(stored.get('adjustable-font')).toBe(false);
    expect(document.getElementById('test-font-adjustable')).toBeNull();
    expect(weightRow.style.display).toBe('none');
    expect(adjustable.classList.contains('active')).toBe(false);
    expect(panel.style.height).toBe('');

    // 可调 → 系统：站点内部状态认为系统已选中、不会重写选中态，
    // 插件要手动把选中态补到被点的项上
    adjustable.click();
    expect(adjustable.classList.contains('active')).toBe(true);
    const system = Array.from(set.querySelectorAll<HTMLElement>('.font-family-set-item'))
      .find(item => item.textContent === '系统')!;
    system.click();
    expect(stored.get('adjustable-font')).toBe(false);
    expect(system.classList.contains('active')).toBe(true);
    expect(adjustable.classList.contains('active')).toBe(false);
    expect(songti.classList.contains('active')).toBe(false);

    plugin.onUnload();
    expect(document.querySelector('.atreader-qimao-font-adjustable')).toBeNull();
    expect(document.querySelector('.atreader-qimao-weight-row')).toBeNull();
  });

  it('does not inject the button or pagination when the editor capability is off', async () => {
    history.replaceState({}, '', READER_URL);
    readerMarkup();
    const { api } = createApi();
    const plugin = new QimaoPlugin();
    const manifest: PluginManifest = {
      ...plugin.manifest,
      capabilities: { ...plugin.manifest.capabilities, doubleColumn: false },
    };
    Object.defineProperty(plugin, 'manifest', { value: manifest, configurable: true });

    plugin.onLoad(api);
    await Promise.resolve();

    expect(document.querySelector('.atreader-qimao-layout-toggle')).toBeNull();
    expect(document.body.classList.contains('atreader-qimao-paged')).toBe(false);
    plugin.onUnload();
  });

  it('keeps the page indicator when progress tracking is off and stops position memory', async () => {
    history.replaceState({}, '', READER_URL);
    readerMarkup();
    const { api, stored } = createApi();
    const plugin = new QimaoPlugin();
    const manifest: PluginManifest = {
      ...plugin.manifest,
      capabilities: { ...plugin.manifest.capabilities, progressTracker: false },
    };
    Object.defineProperty(plugin, 'manifest', { value: manifest, configurable: true });

    plugin.onLoad(api);
    await settlePagination();

    // 页码常显：进度追踪开关不再控制页码及其预留高度。
    expect(document.querySelector('.atreader-qimao-page-indicator')).not.toBeNull();
    expect(document.getElementById('test-progress')).not.toBeNull();

    // 位置记忆关闭：翻页不得写入 `spread:` 章节位置。
    plugin.nextPage();
    await settlePagination();
    expect([...stored.keys()].some(key => key.startsWith('spread:'))).toBe(false);

    plugin.onUnload();
  });

  it('manifest 声明 nativeTheme，壳层不注入反色滤镜', () => {
    const plugin = new QimaoPlugin();
    expect(plugin.manifest.capabilities.nativeTheme).toBe(true);
  });

  it('hides the site header through the navbar style file', async () => {
    history.replaceState({}, '', READER_URL);
    readerMarkup();
    const { api } = createApi({ hideNavbar: true });
    const plugin = new QimaoPlugin();

    plugin.onLoad(api);
    await Promise.resolve();

    expect(document.getElementById('test-navbar')?.textContent)
      .toContain('.reader-header { display: none; }');
    expect(plugin.getReaderMenuItems()).toContain('hide_navbar');
    plugin.onUnload();
    expect(document.getElementById('test-navbar')).toBeNull();
  });
});

describe('Qimao double-column chapter keyboard navigation', () => {
  afterEach(() => {
    history.replaceState({}, '', '/');
    sessionStorage.clear();
    document.body.replaceChildren();
    document.body.className = '';
    document.head.querySelectorAll('style[id^="test-"]').forEach(style => style.remove());
  });

  it('maps up and down to the native chapter links when enabled', async () => {
    history.replaceState({}, '', READER_URL);
    readerMarkup();
    const { api, toastMessages } = createApi();
    const plugin = new QimaoPlugin();
    const { clicked, release } = captureChapterClicks();

    plugin.onLoad(api);
    await settlePagination();

    const up = new KeyboardEvent('keydown', { key: 'ArrowUp', cancelable: true });
    document.body.dispatchEvent(up);
    const down = new KeyboardEvent('keydown', { key: 'ArrowDown', cancelable: true });
    document.body.dispatchEvent(down);

    expect(clicked).toEqual(['上一章', '下一章']);
    expect(toastMessages).toEqual(['上一章', '下一章']);
    expect(up.defaultPrevented).toBe(true);
    expect(down.defaultPrevented).toBe(true);
    // 显式跳章落章首，不能复用 ← 翻页溢出的“落章尾”标记
    expect(sessionStorage.getItem('atreader-qimao-open-chapter-at-start')).not.toBeNull();
    expect(sessionStorage.getItem('atreader-qimao-open-previous-at-end')).toBeNull();

    plugin.onUnload();
    release();
  });

  it('falls through to chapter links when paging past the chapter boundary', async () => {
    history.replaceState({}, '', READER_URL);
    readerMarkup();
    const { api } = createApi();
    const plugin = new QimaoPlugin();
    const { clicked, release } = captureChapterClicks();

    plugin.onLoad(api);
    await settlePagination();

    plugin.nextPage();
    expect(clicked).toEqual(['下一章']);

    plugin.prevPage();
    expect(clicked).toEqual(['下一章', '上一章']);
    // ← 翻页溢出的连续阅读流：新章节应落在末尾而不是开头
    expect(sessionStorage.getItem('atreader-qimao-open-previous-at-end')).not.toBeNull();

    plugin.onUnload();
    release();
  });

  it('leaves arrows untouched when chapter navigation capability is off', async () => {
    history.replaceState({}, '', READER_URL);
    readerMarkup();
    const { api } = createApi();
    const plugin = new QimaoPlugin();
    const manifest: PluginManifest = {
      ...plugin.manifest,
      capabilities: { ...plugin.manifest.capabilities, chapterNav: false },
    };
    Object.defineProperty(plugin, 'manifest', { value: manifest, configurable: true });
    const { clicked, release } = captureChapterClicks();

    plugin.onLoad(api);
    await settlePagination();

    const up = new KeyboardEvent('keydown', { key: 'ArrowUp', cancelable: true });
    document.body.dispatchEvent(up);
    const down = new KeyboardEvent('keydown', { key: 'ArrowDown', cancelable: true });
    document.body.dispatchEvent(down);

    expect(clicked).toEqual([]);
    expect(up.defaultPrevented).toBe(false);
    expect(down.defaultPrevented).toBe(false);

    plugin.onUnload();
    release();
  });
});

describe('Qimao wheel paging yields to native popup scrolling', () => {
  afterEach(() => {
    history.replaceState({}, '', '/');
    sessionStorage.clear();
    document.body.replaceChildren();
    document.body.className = '';
    document.head.querySelectorAll('style[id^="test-"]').forEach(style => style.remove());
  });

  const appendCatalogPopup = (): HTMLElement => {
    // 模拟七猫章节目录弹窗：浮层内一个纵向溢出的滚动列表
    const list = document.createElement('div');
    list.className = 'qm-pop-list';
    list.style.overflowY = 'auto';
    list.innerHTML = '<p>第一章</p><p>第二章</p><p>第三章</p>';
    const popup = document.createElement('div');
    popup.className = 'qm-pop';
    popup.append(list);
    document.body.append(popup);
    Object.defineProperty(list, 'scrollHeight', { value: 1200, configurable: true });
    Object.defineProperty(list, 'clientHeight', { value: 400, configurable: true });
    return list;
  };

  it('lets the chapter popup list scroll instead of turning pages', async () => {
    history.replaceState({}, '', READER_URL);
    readerMarkup();
    const { api } = createApi();
    const plugin = new QimaoPlugin();

    plugin.onLoad(api);
    await settlePagination();

    const list = appendCatalogPopup();
    const popupWheel = new WheelEvent('wheel', { deltaY: 120, bubbles: true, cancelable: true });
    list.firstElementChild!.dispatchEvent(popupWheel);
    expect(popupWheel.defaultPrevented).toBe(false);

    // 正文上的滚轮仍被翻页接管
    const contentWheel = new WheelEvent('wheel', { deltaY: 120, bubbles: true, cancelable: true });
    document.querySelector('.chapter-detail-article')!.dispatchEvent(contentWheel);
    expect(contentWheel.defaultPrevented).toBe(true);

    plugin.onUnload();
  });
});

describe('Qimao plugin shell styles', () => {
  it('targets the qimao reading containers from the style files', async () => {
    const read = (name: string): Promise<string> =>
      Bun.file(new URL(`./styles/${name}`, import.meta.url)).text();
    const readerCss = await read('reader.css');
    const wideCss = await read('wide.css');
    const toolbarCss = await read('toolbar.css');
    const navbarCss = await read('navbar.css');
    const progressCss = await read('progress.css');
    const layoutToggleCss = await read('layout-toggle.css');
    const themeTextCss = await read('theme-text.css');
    const nightCss = await read('theme-night.css');

    expect(readerCss).toContain('body.atreader-qimao-paged .reader-wrapper > .book-info');
    expect(readerCss).toContain('body.atreader-qimao-paged .chapter-detail-wrap.reader-box');
    expect(readerCss).toContain('.atreader-qimao-page-viewport');
    expect(readerCss).toContain('column-count: 2 !important');
    expect(readerCss).toContain('--atreader-page-ratio: 80%');
    expect(readerCss).toContain('--atreader-shell-width: var(--atreader-page-ratio)');
    expect(readerCss).toContain('padding-right: var(--atreader-shell-padding) !important');
    expect(readerCss).toContain('body.atreader-qimao-paged .main');
    expect(readerCss).toContain('body.atreader-qimao-paged .reader-fixed-left');
    expect(readerCss).toContain('.reader-header .reader-header-con');
    expect(readerCss).toContain('transition: none !important');
    expect(readerCss).not.toContain('.atreader-qimao-page-indicator');
    expect(wideCss).toContain('--atreader-page-ratio: 90%');
    expect(wideCss).toContain('body.atreader-qimao-paged');
    expect(toolbarCss).toContain('.reader-fixed-left');
    expect(toolbarCss).toContain('.qm-fixed-right');
    expect(navbarCss).toContain('.reader-header');
    expect(navbarCss).toContain('.chapter-detail-wrap-info .chapter-title');
    expect(navbarCss).toContain('font-size: 12px !important');
    expect(navbarCss).toContain('.chapter-detail-wrap-info .chapter-tips');
    expect(progressCss).toContain('@foundation');
    expect(progressCss).toContain('页码常显');
    expect(progressCss).toContain('.atreader-qimao-page-indicator');
    expect(layoutToggleCss).toContain('.atreader-qimao-layout-toggle');
    expect(layoutToggleCss).toContain("data-theme='dark']");
    expect(layoutToggleCss).toContain('#cc6d29');
    expect(themeTextCss).toContain('.reader-layout-theme[data-theme=dark] .chapter-detail-article');
    expect(themeTextCss).toContain('color: #ccc');
    expect(nightCss).toContain('.reader-layout-theme[data-theme=dark] .chapter-detail-wrap');
    expect(nightCss).toContain('background-color: #141517');
  });
});

describe('Qimao site theme re-assertion guard', () => {
  afterEach(() => {
    history.replaceState({}, '', '/');
    document.body.replaceChildren();
    localStorage.clear();
  });

  const mountReaderWithTheme = (dataTheme: string | null): HTMLElement => {
    document.body.innerHTML = `
      <div class="reader-layout-theme">
        <div class="chapter-detail">
          <div class="chapter-detail-article"><p>正文</p></div>
        </div>
      </div>`;
    const host = document.querySelector<HTMLElement>('.reader-layout-theme')!;
    if (dataTheme !== null) host.setAttribute('data-theme', dataTheme);
    return host;
  };

  it('存储偏好与落地主题不一致时（站点开机失败）代写一次 data-theme', async () => {
    history.replaceState({}, '', READER_URL);
    const host = mountReaderWithTheme('default');
    localStorage.setItem(
      'qimao_reader_setting_data',
      JSON.stringify({ theme: 'dark', fontSize: '18', fontFamily: '' }),
    );
    const plugin = new QimaoPlugin();
    const { api } = createApi();
    plugin.onLoad(api);

    await new Promise(resolve => setTimeout(resolve, 450));
    expect(host.getAttribute('data-theme')).toBe('dark');
    plugin.onUnload();
  });

  it('站点已自行落地主题时守卫空转不改动', async () => {
    history.replaceState({}, '', READER_URL);
    const host = mountReaderWithTheme('dark');
    localStorage.setItem(
      'qimao_reader_setting_data',
      JSON.stringify({ theme: 'dark', fontSize: '18', fontFamily: '' }),
    );
    const plugin = new QimaoPlugin();
    const { api } = createApi();
    plugin.onLoad(api);

    await new Promise(resolve => setTimeout(resolve, 450));
    expect(host.getAttribute('data-theme')).toBe('dark');
    plugin.onUnload();
  });

  it('无站点阅读偏好时不干预主题属性', async () => {
    history.replaceState({}, '', READER_URL);
    const host = mountReaderWithTheme('default');
    const plugin = new QimaoPlugin();
    const { api } = createApi();
    plugin.onLoad(api);

    await new Promise(resolve => setTimeout(resolve, 450));
    expect(host.getAttribute('data-theme')).toBe('default');
    plugin.onUnload();
  });
});

describe('Qimao site boot guard: article class re-assertion', () => {
  afterEach(() => {
    history.replaceState({}, '', '/');
    document.body.replaceChildren();
    localStorage.clear();
  });

  it('正文已渲染但类模板缺失（无类 DIV）时按结构补写 chapter-detail-article 与字号类', async () => {
    history.replaceState({}, '', READER_URL);
    document.body.innerHTML = `
      <div class="reader-layout-theme" data-theme="dark">
        <div class="chapter-detail-wrap reader-box">
          <div class="chapter-detail-wrap-content">
            <div>
              <div class="article"><p>正文</p></div>
            </div>
          </div>
        </div>
      </div>`;
    localStorage.setItem(
      'qimao_reader_setting_data',
      JSON.stringify({ theme: 'dark', fontSize: '18', fontFamily: '' }),
    );
    const plugin = new QimaoPlugin();
    const { api } = createApi();
    plugin.onLoad(api);

    await new Promise(resolve => setTimeout(resolve, 450));
    // 守卫补类后分页器随即把正文包进视口，正文不再是 wrap-content 的直接子节点
    const article = document.querySelector('.chapter-detail-wrap-content .chapter-detail-article');
    expect(article).not.toBeNull();
    expect(article!.classList.contains('font-18')).toBe(true);
    plugin.onUnload();
  });

  it('布局类已在但字号类落默认小字号（慢加载）时换成存储偏好字号类', async () => {
    history.replaceState({}, '', READER_URL);
    document.body.innerHTML = `
      <div class="reader-layout-theme" data-theme="dark">
        <div class="chapter-detail-wrap reader-box">
          <div class="chapter-detail-wrap-content">
            <div class="chapter-detail-article font-16">
              <div class="article"><p>正文</p></div>
            </div>
          </div>
        </div>
      </div>`;
    localStorage.setItem(
      'qimao_reader_setting_data',
      JSON.stringify({ theme: 'dark', fontSize: '18', fontFamily: '' }),
    );
    const plugin = new QimaoPlugin();
    const { api } = createApi();
    plugin.onLoad(api);

    await new Promise(resolve => setTimeout(resolve, 450));
    const article = document.querySelector('.chapter-detail-wrap-content .chapter-detail-article');
    expect(article).not.toBeNull();
    expect(article!.classList.contains('font-18')).toBe(true);
    expect(article!.classList.contains('font-16')).toBe(false);
    plugin.onUnload();
  });

  it('站点 fontSize 存数字（实测形态）且字号类缺失时按数字补写字号类', async () => {
    history.replaceState({}, '', READER_URL);
    document.body.innerHTML = `
      <div class="reader-layout-theme" data-theme="dark">
        <div class="chapter-detail-wrap reader-box">
          <div class="chapter-detail-wrap-content">
            <div class="chapter-detail-article">
              <div class="article"><p>正文</p></div>
            </div>
          </div>
        </div>
      </div>`;
    localStorage.setItem(
      'qimao_reader_setting_data',
      JSON.stringify({ theme: 'dark', fontSize: 28, fontFamily: '' }),
    );
    const plugin = new QimaoPlugin();
    const { api } = createApi();
    plugin.onLoad(api);

    await new Promise(resolve => setTimeout(resolve, 450));
    const article = document.querySelector('.chapter-detail-wrap-content .chapter-detail-article');
    expect(article).not.toBeNull();
    expect(article!.classList.contains('font-28')).toBe(true);
    plugin.onUnload();
  });

  it('正文未渲染（无 .article）时不凭空造节点，交给看门狗', async () => {
    history.replaceState({}, '', READER_URL);
    document.body.innerHTML = `
      <div class="reader-layout-theme" data-theme="dark">
        <div class="chapter-detail-wrap reader-box">
          <div class="chapter-detail-wrap-content"></div>
        </div>
      </div>`;
    localStorage.setItem(
      'qimao_reader_setting_data',
      JSON.stringify({ theme: 'dark', fontSize: '18', fontFamily: '' }),
    );
    const plugin = new QimaoPlugin();
    const { api } = createApi();
    plugin.onLoad(api);

    await new Promise(resolve => setTimeout(resolve, 450));
    expect(document.querySelector('.chapter-detail-wrap-content > div')).toBeNull();
    plugin.onUnload();
  });
});

describe('Qimao theme gate before pagination binding', () => {
  afterEach(() => {
    history.replaceState({}, '', '/');
    document.body.replaceChildren();
    document.body.className = '';
    localStorage.clear();
  });

  it('主题未落地时按住绑定（不抢补渲染窗口），过门上限后才包裹正文', async () => {
    history.replaceState({}, '', READER_URL);
    readerMarkup();
    localStorage.setItem('qimao_reader_setting_data', JSON.stringify({ theme: 'dark' }));
    const plugin = new QimaoPlugin();
    const { api } = createApi();
    plugin.onLoad(api);

    // 主题宿主不存在：门不放行，正文保持未绑（避免 150ms 抢跑白闪的同类窗口）
    await new Promise(resolve => setTimeout(resolve, 300));
    expect(document.body.classList.contains('atreader-qimao-paged')).toBe(false);

    // 超过门上限 + 收尾后照常绑定
    await settlePagination();
    expect(document.body.classList.contains('atreader-qimao-paged')).toBe(true);
    plugin.onUnload();
  });

  it('主题已自行落地时门即时放行，不必等满上限', async () => {
    history.replaceState({}, '', READER_URL);
    readerMarkup();
    localStorage.setItem('qimao_reader_setting_data', JSON.stringify({ theme: 'dark' }));
    const host = document.createElement('div');
    host.className = 'reader-layout-theme';
    host.setAttribute('data-theme', 'dark');
    document.body.prepend(host);
    const plugin = new QimaoPlugin();
    const { api } = createApi();
    plugin.onLoad(api);

    // 门直通 + 100ms 收尾：远早于上限窗口
    await new Promise(resolve => setTimeout(resolve, 250));
    expect(document.body.classList.contains('atreader-qimao-paged')).toBe(true);
    plugin.onUnload();
  });
});
