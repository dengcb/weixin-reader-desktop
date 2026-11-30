/**
 * Web 书城插件共享基座（BaseWebPlugin）。
 *
 * 沉淀各站点插件高度重复的通用能力：
 * 1. 基于 `manifest.site.domain` 的 DNS 标签边界域名匹配；
 * 2. 基于 `manifest.site.readerPattern` / `homeUrl` 的阅读页与首页判定；
 * 3. 基于 `manifest.site.progressHeaderSelector` 的全书进度徽章锚点解析；
 * 4. 标准化样式文件注入/移除与卸载清理辅助；
 * 5. 合成左右方向键翻页（自动 defineProperty 注入 keyCode/which，跨引擎可靠）；
 * 6. 目录控制器（`tocController`）透传 `openToc()` / `closeToc()`。
 */

import type {
  PluginAPI,
  PluginManifest,
  PluginStyles,
  ReaderPlugin,
} from '../../src/scripts/core/plugin_types';
import type { TocController, TocOpenOutcome } from './toc_controller';

export abstract class BaseWebPlugin implements ReaderPlugin {
  readonly manifest: PluginManifest;
  protected api: PluginAPI | null = null;
  protected readonly tocController?: TocController;

  constructor(manifest: PluginManifest) {
    this.manifest = manifest;
  }

  abstract onLoad(api: PluginAPI): void;
  abstract onUnload(): void;
  abstract nextPage(): void | Promise<void>;
  abstract prevPage(): void | Promise<void>;

  matchesDomain(): boolean {
    const hostname = window.location.hostname.replace(/\.+$/, '').toLowerCase();
    const rawDomains = this.manifest.site?.domain;
    const domains = Array.isArray(rawDomains) ? rawDomains : [rawDomains];
    return domains.some((domain) => {
      if (typeof domain !== 'string') return false;
      const normalized = domain.trim().replace(/^\.+|\.+$/g, '').toLowerCase();
      if (!normalized) return false;
      return hostname === normalized || hostname.endsWith(`.${normalized}`);
    });
  }

  isReaderPage(): boolean {
    const pattern = this.manifest.site?.readerPattern;
    if (!pattern) return false;
    const pathname = window.location.pathname;
    try {
      return new RegExp(pattern).test(pathname);
    } catch {
      return pathname.includes(pattern);
    }
  }

  isHomePage(): boolean {
    const pathname = window.location.pathname;
    if (pathname === '/' || pathname === '') return true;
    const homeUrl = this.manifest.site?.homeUrl;
    if (!homeUrl) return false;
    try {
      const homePath = new URL(homeUrl).pathname;
      const trimmed = homePath.length > 1 ? homePath.replace(/\/+$/, '') : homePath;
      return pathname === homePath || pathname === trimmed;
    } catch {
      return false;
    }
  }

  getStyles(): PluginStyles {
    return {};
  }

  getProgressHeader(): HTMLElement | null {
    const selector = this.manifest.site?.progressHeaderSelector;
    if (!selector) return null;
    const header = document.querySelector<HTMLElement>(selector);
    if (!header || header.getBoundingClientRect().width <= 0) return null;
    return header;
  }

  openToc(): TocOpenOutcome | undefined {
    return this.tocController?.open(document);
  }

  closeToc(): boolean | undefined {
    return this.tocController?.close(document);
  }

  protected getStyleFile(name: string): string {
    return this.api?.style.getFile(name) ?? '';
  }

  protected applyStyleFile(id: string, css: string, enabled: boolean): void {
    if (!this.api) return;
    if (!enabled || !css) {
      this.api.style.remove(id);
      return;
    }
    this.api.style.inject(id, css);
  }

  protected removeStyleFiles(ids: readonly string[]): void {
    if (!this.api) return;
    for (const id of ids) {
      this.api.style.remove(id);
    }
  }

  /**
   * 合成左右方向键事件（显式 defineProperty 注入 keyCode/which，兼容
   * 仅读取 e.keyCode 的站点脚本——如多看、得到）。
   */
  protected dispatchArrowKey(key: 'ArrowLeft' | 'ArrowRight'): void {
    if (!this.isReaderPage()) return;
    const keyCode = key === 'ArrowRight' ? 39 : 37;
    const make = (type: 'keydown' | 'keyup'): KeyboardEvent => {
      const event = new KeyboardEvent(type, {
        key,
        code: key,
        bubbles: true,
        cancelable: true,
      });
      Object.defineProperty(event, 'keyCode', { value: keyCode });
      Object.defineProperty(event, 'which', { value: keyCode });
      return event;
    };
    document.dispatchEvent(make('keydown'));
    document.dispatchEvent(make('keyup'));
  }
}
