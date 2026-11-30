import { afterEach, describe, expect, it } from 'bun:test';
import type { PluginAPI, PluginManifest } from '../../src/scripts/core/plugin_types';
import { BaseWebPlugin } from './web_plugin_base';
import { createTocController } from './toc_controller';

const DEMO_MANIFEST: PluginManifest = {
  id: 'demo',
  name: '示例书城',
  version: '1.0.0',
  description: '测试用示例插件',
  author: 'test',
  sourceType: 'web',
  renderMode: 'webview',
  site: {
    domain: ['example.com', 'read.demo.net'],
    homeUrl: 'https://example.com/books/',
    readerPattern: '^/chapter/\\d+',
    progressHeaderSelector: '.demo-chapter-header',
  },
  capabilities: {
    hideToolbar: true,
  },
};

class DemoPlugin extends BaseWebPlugin {
  protected override readonly tocController = createTocController({
    mode: 'click',
    siteId: 'demo',
    triggerSelectors: ['button.open-toc'],
    textFallback: false,
  });

  constructor() {
    super(DEMO_MANIFEST);
  }

  onLoad(api: PluginAPI): void {
    this.api = api;
  }

  onUnload(): void {
    this.removeStyleFiles(['toolbar', 'wide']);
    this.api = null;
  }

  nextPage(): void {
    this.dispatchArrowKey('ArrowRight');
  }

  prevPage(): void {
    this.dispatchArrowKey('ArrowLeft');
  }

  testApply(id: string, css: string, enabled: boolean): void {
    this.applyStyleFile(id, css, enabled);
  }
}

const setLocation = (url: string): void => {
  Object.defineProperty(window, 'location', {
    configurable: true,
    value: new URL(url),
  });
};

afterEach(() => {
  document.body.innerHTML = '';
  setLocation('https://example.com/');
});

describe('BaseWebPlugin 共享基类', () => {
  it('按 DNS 标签边界匹配域名，拒绝易混淆后缀域名', () => {
    const plugin = new DemoPlugin();
    setLocation('https://example.com/chapter/1');
    expect(plugin.matchesDomain()).toBe(true);
    setLocation('https://book.example.com/chapter/1');
    expect(plugin.matchesDomain()).toBe(true);
    setLocation('https://evilexample.com/chapter/1');
    expect(plugin.matchesDomain()).toBe(false);
    setLocation('https://example.com.attacker.test/');
    expect(plugin.matchesDomain()).toBe(false);
  });

  it('基于 manifest.site 自动判定阅读页、首页与进度标题行锚点', () => {
    const plugin = new DemoPlugin();
    setLocation('https://example.com/chapter/42');
    expect(plugin.isReaderPage()).toBe(true);
    expect(plugin.isHomePage()).toBe(false);

    setLocation('https://example.com/books');
    expect(plugin.isReaderPage()).toBe(false);
    expect(plugin.isHomePage()).toBe(true);

    document.body.innerHTML = '<header class="demo-chapter-header">第一章</header>';
    const header = document.querySelector<HTMLElement>('.demo-chapter-header')!;
    header.getBoundingClientRect = () => ({ width: 800, height: 40 } as DOMRect);
    expect(plugin.getProgressHeader()).toBe(header);

    header.getBoundingClientRect = () => ({ width: 0, height: 0 } as DOMRect);
    expect(plugin.getProgressHeader()).toBeNull();
  });

  it('dispatchArrowKey 在阅读页派发带 keyCode/which 的合成方向键，非阅读页不派发', () => {
    const plugin = new DemoPlugin();
    const events: Array<{ type: string; key: string; keyCode: number; which: number }> = [];
    const listener = (event: KeyboardEvent) => {
      events.push({
        type: event.type,
        key: event.key,
        keyCode: event.keyCode,
        which: event.which,
      });
    };
    document.addEventListener('keydown', listener);
    document.addEventListener('keyup', listener);

    setLocation('https://example.com/books');
    plugin.nextPage();
    expect(events).toHaveLength(0);

    setLocation('https://example.com/chapter/9');
    plugin.nextPage();
    plugin.prevPage();
    document.removeEventListener('keydown', listener);
    document.removeEventListener('keyup', listener);

    expect(events).toEqual([
      { type: 'keydown', key: 'ArrowRight', keyCode: 39, which: 39 },
      { type: 'keyup', key: 'ArrowRight', keyCode: 39, which: 39 },
      { type: 'keydown', key: 'ArrowLeft', keyCode: 37, which: 37 },
      { type: 'keyup', key: 'ArrowLeft', keyCode: 37, which: 37 },
    ]);
  });

  it('样式注入/移除辅助与 tocController 透传正常工作', () => {
    const injected = new Map<string, string>();
    const removed: string[] = [];
    const api = {
      style: {
        inject: (id: string, css: string) => injected.set(id, css),
        remove: (id: string) => {
          removed.push(id);
          injected.delete(id);
        },
        getFile: () => '',
      },
    } as unknown as PluginAPI;

    const plugin = new DemoPlugin();
    plugin.onLoad(api);
    plugin.testApply('toolbar', '.bar{display:none}', true);
    expect(injected.get('toolbar')).toBe('.bar{display:none}');
    plugin.testApply('toolbar', '.bar{display:none}', false);
    expect(injected.has('toolbar')).toBe(false);

    let clicked = 0;
    document.body.innerHTML = '<button class="open-toc">目录</button>';
    document.querySelector('button.open-toc')!.addEventListener('click', () => {
      clicked += 1;
    });
    expect(plugin.openToc()).toBe('opened');
    expect(clicked).toBe(1);

    plugin.onUnload();
    expect(removed).toContain('wide');
  });
});
