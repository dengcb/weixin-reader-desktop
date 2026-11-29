/**
 * 书城切换（遥控器 TV 短按）薄壳。
 *
 * 长按 TV 唤起浮层、⌘/Ctrl+L 唤起浮层，**全部由壳层处理**：浮层是应用自有窗口，
 * 页面既不渲染它、也不请求它、更控制不了它。壳层只把「短按」这一次事件转给页面，
 * 页面据此切到下一个书城。
 */

import { BaseManager } from '../core/base_manager';
import { subscribeRemoteHidButtons, type RemoteHidButtonEvent } from '../core/remote_hid_source';
import { invoke } from '../core/tauri';

interface BookstoreListItemPayload {
  id: string;
  name: string;
  icon: string | null;
  index: number;
  current: boolean;
}

export class BookstoreSwitcherManager extends BaseManager {
  private remoteUnlisten: (() => void) | null = null;

  constructor() {
    super();
    this.remoteUnlisten = subscribeRemoteHidButtons((event) => this.onRemoteHidButton(event));
  }

  destroy(): void {
    this.remoteUnlisten?.();
    this.remoteUnlisten = null;
    super.destroy();
  }

  private onRemoteHidButton(event: RemoteHidButtonEvent): void {
    // 壳层已完成长按判定：能到达这里的 TV 事件只会是短按。
    if (event.button !== 'tv' || event.phase !== 'release') return;
    void this.switchToNext();
  }

  /** 短按 TV：循环切到下一个书城。 */
  private async switchToNext(): Promise<void> {
    try {
      const list = await invoke<BookstoreListItemPayload[]>('get_bookstore_list');
      if (!Array.isArray(list) || list.length === 0) return;
      const currentIndex = list.findIndex((item) => item.current);
      const currentId = currentIndex >= 0 ? (list[currentIndex]?.id ?? null) : null;
      const nextIndex = currentIndex < 0 ? 0 : (currentIndex + 1) % list.length;
      const target = list[nextIndex];
      if (!target || target.id === currentId) return;
      // 过场由壳层在导航前瞬间 eval 铺进内容层，页面不再参与。
      void invoke('switch_bookstore_by_index', { index: target.index }).catch(() => undefined);
    } catch {
      // 列表读取失败时保持当前站点，不打断阅读。
    }
  }
}
