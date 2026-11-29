/**
 * 本地裸页（默认页 / 本地书架）的壳层提示与书城短按切换。
 *
 * 这些页面不跑注入运行时（AppRuntime 只装配在远程页与本地阅读页）。
 * 书城浮层是**应用自有窗口**：⌘/Ctrl+L 与遥控器长按都由壳层唤起，本页既不渲染
 * 也不请求它；壳层只把 TV「短按」转过来，本页据此切下一个书城。
 */

import { subscribeRemoteHidButtons } from './core/remote_hid_source';
import { invoke, listen } from './core/tauri';
import { showToast } from './core/toast';

interface BookstoreListItemPayload {
  id: string;
  name: string;
  icon: string | null;
  index: number;
  current: boolean;
}

const fetchList = async (): Promise<BookstoreListItemPayload[]> => {
  const list = await invoke<BookstoreListItemPayload[]>('get_bookstore_list');
  return Array.isArray(list) ? list : [];
};

// 本地裸页不跑 AppRuntime 的 Toast 管理器：壳发来的 show-toast（Cmd+8 内存占用等）
// 在此复用系统大字体 Toast，与注入页观感一致。
void listen<string>('show-toast', (event) => showToast(event.payload));

/** 短按 TV：循环切到下一个书城。 */
const switchToNext = async (): Promise<void> => {
  try {
    const items = await fetchList();
    if (items.length === 0) return;
    const currentIndex = items.findIndex(item => item.current);
    const currentId = currentIndex >= 0 ? (items[currentIndex]?.id ?? null) : null;
    const nextIndex = currentIndex < 0 ? 0 : (currentIndex + 1) % items.length;
    const target = items[nextIndex];
    if (!target || target.id === currentId) return;
    // 过场由壳层在导航前瞬间 eval 铺进内容层，页面不再参与。
    void invoke('switch_bookstore_by_index', { index: target.index }).catch(() => undefined);
  } catch {
    // 列表读取失败时保持当前站点，不打断使用。
  }
};

subscribeRemoteHidButtons(event => {
  // 壳层已完成长按判定：能到达这里的 TV 事件只会是短按。
  if (event.button !== 'tv' || event.phase !== 'release') return;
  void switchToNext();
});
