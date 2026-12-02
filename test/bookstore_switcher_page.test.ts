import { describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';

/**
 * 书城浮层是「应用自有窗口」的本地页面：这里直接驱动它的真实内联脚本，
 * 验证 ⌘/Ctrl+L 语义（弹出高亮下一个、连按前进、松修饰键提交）、Esc 收起、
 * 当前站绿框标识，以及壳层事件（TV 长按轮播/松手提交）——不需要真机 GUI。
 */
const html = readFileSync('src/windows/bookstore-switcher.html', 'utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/)?.[1] ?? '';
const body = (html.match(/<body>([\s\S]*?)<\/body>/)?.[1] ?? '')
  .replace(/<script>[\s\S]*?<\/script>/, '');

const LIST = [
  { id: 'local', name: '本地图书', icon: null, index: 0, current: false },
  { id: 'weread', name: '微信读书', icon: null, index: 1, current: true },
  { id: 'fanqie', name: '番茄小说', icon: null, index: 2, current: false },
];

const setup = async () => {
  document.body.innerHTML = body;
  const calls: Array<[string, unknown?]> = [];
  const listeners = new Map<string, (event: { payload?: unknown }) => void>();
  (window as unknown as Record<string, unknown>).__TAURI__ = {
    core: {
      invoke: (command: string, args?: unknown) => {
        calls.push([command, args]);
        return Promise.resolve(command === 'get_bookstore_list' ? LIST : null);
      },
    },
    event: {
      listen: (name: string, handler: (event: { payload?: unknown }) => void) => {
        listeners.set(name, handler);
        return Promise.resolve(() => undefined);
      },
    },
    window: { getCurrentWindow: () => ({ hide: () => calls.push(['hide']) }) },
  };
  new Function(script)();
  await Promise.resolve();
  await Promise.resolve();
  return { calls, listeners };
};

const keydown = (init: KeyboardEventInit) =>
  document.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, ...init }));
const keyup = (init: KeyboardEventInit) =>
  document.dispatchEvent(new KeyboardEvent('keyup', { bubbles: true, cancelable: true, ...init }));

const selectedName = () => document.querySelector('.item.selected .name')?.textContent ?? '';
const currentRing = () =>
  document.querySelectorAll('.item.current').length === 1
  && document.querySelector('.item.current .name')?.textContent === '微信读书';

describe('bookstore switcher overlay page', () => {
  it('marks the current site with a green ring class', async () => {
    const { listeners } = await setup();
    listeners.get('bookstore-switcher:show')?.({ payload: { advance: true } });
    await Promise.resolve();
    await Promise.resolve();
    expect(document.querySelectorAll('.item').length).toBe(3);
    expect(currentRing()).toBe(true);
  });

  it('highlights the next site when opened by Cmd/Ctrl+L', async () => {
    const { listeners } = await setup();
    listeners.get('bookstore-switcher:show')?.({ payload: { advance: true } });
    await Promise.resolve();
    await Promise.resolve();
    expect(selectedName()).toBe('番茄小说');
  });

  it('advances on repeated L while the modifier is held, ignoring OS repeat', async () => {
    const { listeners } = await setup();
    listeners.get('bookstore-switcher:show')?.({ payload: { advance: true } });
    await Promise.resolve();
    await Promise.resolve();
    keydown({ key: 'l', metaKey: true });
    expect(selectedName()).toBe('本地图书');
    keydown({ key: 'l', metaKey: true, repeat: true });
    expect(selectedName()).toBe('本地图书');
  });

  it('follows the customized cycle key delivered by the shell', async () => {
    const { listeners } = await setup();
    listeners.get('bookstore-switcher:show')?.({ payload: { advance: true, token: 'KeyK' } });
    await Promise.resolve();
    await Promise.resolve();
    keydown({ key: 'l', code: 'KeyL', metaKey: true });
    expect(selectedName()).toBe('番茄小说');
    keydown({ key: 'k', code: 'KeyK', metaKey: true });
    expect(selectedName()).toBe('本地图书');
  });

  it('commits the highlight when the modifier is released', async () => {
    const { calls, listeners } = await setup();
    listeners.get('bookstore-switcher:show')?.({ payload: { advance: true } });
    await Promise.resolve();
    await Promise.resolve();
    // 按住期间 L 自身 keyup 不提交
    keyup({ key: 'l', metaKey: true });
    expect(calls.some(([name]) => name === 'switch_bookstore_by_index')).toBe(false);
    // 松开修饰键：提交高亮（当前站微信读书的下一个＝番茄小说 index 2）
    keyup({ key: 'Meta' });
    expect(calls).toContainEqual(['switch_bookstore_by_index', { index: 2 }]);
  });

  it('drives TV long-press advance and release-commit from shell events', async () => {
    const { calls, listeners } = await setup();
    listeners.get('bookstore-switcher:show')?.({ payload: { advance: true } });
    await Promise.resolve();
    await Promise.resolve();
    listeners.get('bookstore-switcher:advance')?.({});
    expect(selectedName()).toBe('本地图书');
    listeners.get('bookstore-switcher:commit')?.({});
    expect(calls).toContainEqual(['switch_bookstore_by_index', { index: 0 }]);
  });

  it('closes itself with Escape without switching (even after releasing the modifier)', async () => {
    const { calls, listeners } = await setup();
    listeners.get('bookstore-switcher:show')?.({ payload: { advance: false } });
    await Promise.resolve();
    await Promise.resolve();
    keydown({ key: 'Escape' });
    expect(calls).toContainEqual(['hide', undefined]);
    // 取消后松开修饰键不得提交
    keyup({ key: 'Meta' });
    expect(calls.some(([name]) => name === 'switch_bookstore_by_index')).toBe(false);
  });

  it('commits a clicked site directly', async () => {
    const { calls, listeners } = await setup();
    listeners.get('bookstore-switcher:show')?.({ payload: { advance: false } });
    await Promise.resolve();
    await Promise.resolve();
    (document.querySelectorAll('.item')[0] as HTMLElement).click();
    expect(calls).toContainEqual(['switch_bookstore_by_index', { index: 0 }]);
  });

  it('browses with arrow keys without switching when the key is released', async () => {
    const { calls, listeners } = await setup();
    listeners.get('bookstore-switcher:show')?.({ payload: { advance: false } });
    await Promise.resolve();
    await Promise.resolve();
    keydown({ key: 'ArrowRight' });
    expect(selectedName()).toBe('番茄小说');
    keyup({ key: 'ArrowRight' });
    expect(calls.some(([name]) => name === 'switch_bookstore_by_index')).toBe(false);
  });

  it('commits exactly once on Enter (its keyup must not switch again)', async () => {
    const { calls, listeners } = await setup();
    listeners.get('bookstore-switcher:show')?.({ payload: { advance: false } });
    await Promise.resolve();
    await Promise.resolve();
    keydown({ key: 'Enter' });
    keyup({ key: 'Enter' });
    expect(calls.filter(([name]) => name === 'switch_bookstore_by_index'))
      .toEqual([['switch_bookstore_by_index', { index: 1 }]]);
  });
});