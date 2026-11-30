/**
 * TitleBarManager — 沉浸标题栏的只读消费者。
 *
 * 窗口装饰由壳层唯一裁决（导航起始 + 设置变更，见 Rust
 * `commands::sync_immersive_title_bar` / `immersive_hidden_for_url`）：
 * 页面既不判定有效态，也不设置窗口样式，更无权覆盖。
 * 本管理器在 Windows / Linux 上按壳层广播的 `immersive-title-bar-changed`
 * 建/拆「碰顶悬浮窗口控件」这一页面内 UI；macOS 无任何页面侧工作。
 */
import type { UnlistenFn } from '@tauri-apps/api/event';
import { createWindowsTitleBar, type WindowsTitleBar } from '../core/immersive_title_bar';
import { invoke, listen } from '../core/tauri';

export class TitleBarManager {
  private windowsTitleBar: WindowsTitleBar | null = null;
  private unlisten: UnlistenFn | null = null;
  private readonly needsTitleBar = /Windows|Linux/.test(navigator.userAgent);
  private destroyed = false;

  constructor() {
    void this.init();
  }

  private async init(): Promise<void> {
    if (!this.needsTitleBar) return;
    const unlisten = await listen<boolean>('immersive-title-bar-changed', (event) => {
      if (this.destroyed) return;
      this.apply(event.payload);
    });
    if (this.destroyed) {
      unlisten();
      return;
    }
    this.unlisten = unlisten;
    // 初始态握手：壳层在导航起始就广播，那时本监听往往还没注册，只订阅会漏首帧
    // （去装饰后没有碰顶控件就拖不动也关不掉窗口）。向壳层问一次当前权威态。
    try {
      const hidden = await invoke<boolean>('get_immersive_title_bar');
      if (!this.destroyed) this.apply(hidden === true);
    } catch {
      // 读不到就等下一次广播，绝不自行判定窗口装饰。
    }
  }

  private apply(hidden: boolean): void {
    if (hidden) {
      this.windowsTitleBar ??= createWindowsTitleBar(document);
    } else {
      this.windowsTitleBar?.destroy();
      this.windowsTitleBar = null;
    }
  }

  destroy(): void {
    this.destroyed = true;
    this.unlisten?.();
    this.unlisten = null;
    this.windowsTitleBar?.destroy();
    this.windowsTitleBar = null;
  }
}
