/*!
 * 得到插件（dedao.cn）——裸站声明。
 *
 * 得到 PC 阅读器高度完善（SVG 预分页、单/双/三栏、四套主题、字号、目录、
 * 搜索、全屏、←/→/空格翻页、点击正文显隐工具栏），按「站点插件最小打扰
 * 原则」，当前不注入任何样式、不桥接任何交互，给用户一个裸的得到。
 *
 * 唯一保留的声明是 nativeTheme：告诉壳层本站深浅模式完全由站点自身控制，
 * 禁止 ThemeManager 注入 html 反色滤镜（该滤镜会破坏 WebKit 在 SPA 路由
 * 切换后的点击命中）。这不是一项「功能」，而是一条「请勿打扰」声明。
 *
 * nextPage/prevPage 桥接蓝牙遥控翻页：壳层拦截的 Space/PageUp/PageDown 与
 * 遥控音量键最终都汇聚到这两个方法，这里合成 ←/→ 键交给站点原生翻页
 *（方向键壳层本就不拦截，由站点自己监听）。合成事件必须 defineProperty
 * 注入 keyCode/which：WebKit 的 KeyboardEventInit 不认这两个字段。
 */

import manifest from './manifest.json';
import type { PluginManifest } from '../../src/scripts/core/plugin_types';
import { BaseWebPlugin } from '../shared/web_plugin_base';
import { createTocController, findDeepestByText } from '../shared/toc_controller';

export class DedaoPlugin extends BaseWebPlugin {
  protected override readonly tocController = createTocController({
    mode: 'click',
    siteId: 'dedao',
    findTrigger: (doc) => (
      doc.querySelector<HTMLElement>(
        'button.reader-tool-button.right-button-group-first-button',
      )
      ?? findDeepestByText(doc, '.iget-reader-toolbar', '目录')
      ?? findDeepestByText(doc, null, '目录')
    ),
    textFallback: false,
    // 得到的 slide-bar 本体打开时仍是 0 宽（宽度在子级面板上），检测子级
    panelSelector: '.reader-slide-bar .iget-reader-catalog-wrapper',
    clickMode: 'native',
    toolbarStyleId: null,
    autoHiddenToolbar: {
      selector: '.iget-reader-toolbar',
      revealCss:
        'html body .iget-reader-toolbar { display: flex !important; visibility: visible !important; opacity: 1 !important; pointer-events: auto !important; }',
    },
    revealHoldMs: 600,
  });

  constructor() {
    super(manifest as PluginManifest);
  }

  onLoad(): void {}

  onUnload(): void {}

  /*! @capability progressTracker [进度追踪] 由壳层按 manifest 声明记录并恢复得到阅读页位置（lastReaderUrl）。 */
  override isReaderPage(): boolean {
    return window.location.pathname === '/ebook/reader';
  }

  nextPage(): void {
    this.dispatchArrowKey('ArrowRight');
  }

  prevPage(): void {
    this.dispatchArrowKey('ArrowLeft');
  }

  getReaderMenuItems(): string[] {
    return [];
  }
}

export default DedaoPlugin;
