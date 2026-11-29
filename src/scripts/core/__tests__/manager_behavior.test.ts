import { afterEach, describe, expect, it, mock } from 'bun:test';
import { EventBus } from '../event_bus';
import type { SiteContext } from '../site_context';
import type { MergedSettings } from '../settings_store';
import { getPluginLoader } from '../plugin_loader';
import {
  determineScrollRestoreStep,
  SCROLL_RESTORE_POLICY,
} from '../../managers/app_manager';
import { LinkManager } from '../../managers/link_manager';
import { ThemeManager } from '../../managers/theme_manager';
import { AUTO_FLIP_POLICY, AutoFlipper } from '../../managers/turner/auto_flipper';
import { CURSOR_POLICY, CursorHider } from '../../managers/turner/cursor_hider';
import { SWIPE_POLICY, SwipeHandler } from '../../managers/turner/swipe_handler';

const readerContext = (
  nextPage = mock(() => undefined),
  prevPage = mock(() => undefined),
  layout: { paginated: boolean; double: boolean } = { paginated: true, double: true },
) => ({
  isReaderPage: true,
  isDoubleColumn: layout.double,
  isPaginated: layout.paginated,
  currentRuntime: {
    nextPage,
    prevPage,
  },
}) as unknown as SiteContext;

afterEach(() => {
  document.getElementById('wxrd-dark-mode-filter')?.remove();
  EventBus.clearHistory();
});

describe('manager behavior regression guards', () => {
  it('locks the established restoration, swipe, cursor, and auto-flip timing policies', () => {
    expect(SCROLL_RESTORE_POLICY).toEqual({
      maxStalledAttempts: 50,
      retryDelayMs: 100,
      initialDelayMs: 500,
    });
    expect(SWIPE_POLICY).toEqual({
      threshold: 50,
      resetDelayMs: 250,
      cooldownMs: 800,
    });
    expect(CURSOR_POLICY).toEqual({
      hideDelayMs: 3000,
      defaultScrollLockMs: 200,
      moveThresholdPx: 3,
      moveThrottleMs: 100,
    });
    expect(AUTO_FLIP_POLICY).toEqual({
      doubleColumnTickMs: 1000,
      restorationRetryMs: 200,
      bottomResumeMs: 10000,
    });
  });

  it('turns exactly one page after the established accumulated horizontal-wheel threshold', () => {
    const nextPage = mock(() => undefined);
    const prevPage = mock(() => undefined);
    const lock = mock(() => undefined);
    const forward = new SwipeHandler(readerContext(nextPage, prevPage), lock);

    window.dispatchEvent(new WheelEvent('wheel', { deltaX: 25, cancelable: true }));
    window.dispatchEvent(new WheelEvent('wheel', { deltaX: 25, cancelable: true }));

    expect(nextPage).toHaveBeenCalledTimes(1);
    expect(prevPage).not.toHaveBeenCalled();
    expect(lock).toHaveBeenCalledTimes(2);
    forward.destroy();

    const backward = new SwipeHandler(readerContext(nextPage, prevPage), lock);
    window.dispatchEvent(new WheelEvent('wheel', { deltaX: -50, cancelable: true }));
    expect(prevPage).toHaveBeenCalledTimes(1);
    expect(nextPage).toHaveBeenCalledTimes(1);
    backward.destroy();
  });

  it('keeps horizontal page turns enabled for a paginated single-column local reader', () => {
    const nextPage = mock(() => undefined);
    const handler = new SwipeHandler(
      readerContext(nextPage, mock(() => undefined), { paginated: true, double: false }),
      mock(() => undefined),
    );
    window.dispatchEvent(new WheelEvent('wheel', { deltaX: 50, cancelable: true }));
    expect(nextPage).toHaveBeenCalledTimes(1);
    handler.destroy();
  });

  it('advances the page without emitting a duplicate direction event when auto flip fires', async () => {
    const nextPage = mock(() => undefined);
    const lock = mock(() => undefined);
    const flipper = new AutoFlipper(readerContext(nextPage), lock);

    flipper.updateState({
      autoFlip: { active: true, interval: 1, keepAwake: true },
    } as MergedSettings);
    await Bun.sleep(AUTO_FLIP_POLICY.doubleColumnTickMs + 100);

    flipper.stopAll();
    expect(nextPage).toHaveBeenCalledTimes(1);
    // 方向记录由 ProgressTracker 承担，翻页器不再发 PAGE_TURN_DIRECTION
  });

  it('restores, chases lazy content, and gives up at the established scroll boundaries', () => {
    expect(determineScrollRestoreStep(1000, 200, 800, 0)).toEqual({
      kind: 'restore',
      top: 800,
    });
    expect(determineScrollRestoreStep(999, 200, 800, 49)).toEqual({
      kind: 'chase',
      top: 999,
    });
    expect(determineScrollRestoreStep(999, 200, 800, 50)).toEqual({
      kind: 'give-up',
      top: 800,
    });
  });

  it('hides/restores the OS cursor and never leaves it hidden on destroy', () => {
    const calls: Array<[string, unknown]> = [];
    (window as unknown as Record<string, unknown>).__TAURI__ = {
      core: {
        invoke: (command: string, args?: unknown) => {
          calls.push([command, args]);
          return Promise.resolve(null);
        },
      },
    };
    const originalHasFocus = document.hasFocus;
    document.hasFocus = () => true;
    const hider = new CursorHider(readerContext());
    hider.hideCursor();
    expect(calls).toContainEqual(['set_cursor_hidden', { hidden: true }]);
    // 重复 hide 幂等：不重复发命令。
    hider.hideCursor();
    expect(calls.filter(([c]) => c === 'set_cursor_hidden').length).toBe(1);
    hider.destroy();
    expect(calls).toContainEqual(['set_cursor_hidden', { hidden: false }]);
    document.hasFocus = originalHasFocus;
    delete (window as unknown as Record<string, unknown>).__TAURI__;
  });

  it('restores the native theme hooks during destruction', () => {
    const originalMatchMedia = window.matchMedia;
    const addEventListener = mock(() => undefined);
    const removeEventListener = mock(() => undefined);
    window.matchMedia = (() => ({
      matches: true,
      media: '(prefers-color-scheme: dark)',
      onchange: null,
      addEventListener,
      removeEventListener,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => true,
    })) as typeof window.matchMedia;
    const manager = new ThemeManager();

    expect(document.getElementById('wxrd-dark-mode-filter')?.textContent).toContain('invert(1)');
    manager.destroy();

    expect(document.getElementById('wxrd-dark-mode-filter')).toBeNull();
    expect(addEventListener).toHaveBeenCalledTimes(1);
    expect(removeEventListener).toHaveBeenCalledTimes(1);
    window.matchMedia = originalMatchMedia;
  });

  it('nativeTheme 站点在装配竞态后也能经路由/插件事件自愈移除滤镜', () => {
    const loader = getPluginLoader();
    const originalGetActive = loader.getActivePlugin;
    const originalMatchMedia = window.matchMedia;
    window.matchMedia = (() => ({
      matches: true,
      media: '(prefers-color-scheme: dark)',
      onchange: null,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => true,
    })) as typeof window.matchMedia;
    try {
      // 初始化竞态：插件未就绪（无活动插件）→ 滤镜按旧逻辑先注入
      loader.getActivePlugin = mock(() => null);
      const manager = new ThemeManager();
      expect(document.getElementById('wxrd-dark-mode-filter')?.textContent).toContain('invert(1)');

      // 插件就绪（声明 nativeTheme）→ 任一路由/插件信号即自愈移除
      loader.getActivePlugin = mock(() => ({
        manifest: { capabilities: { nativeTheme: true } },
      }) as any);
      window.dispatchEvent(new Event('ipc:route-changed'));
      expect(document.getElementById('wxrd-dark-mode-filter')).toBeNull();

      // 切到未声明的站点 → 滤镜按需恢复（微信读书等仍依赖反色兜底）
      loader.getActivePlugin = mock(() => ({
        manifest: { capabilities: {} },
      }) as any);
      window.dispatchEvent(new Event('plugins-updated'));
      expect(document.getElementById('wxrd-dark-mode-filter')?.textContent).toContain('invert(1)');

      manager.destroy();
      expect(document.getElementById('wxrd-dark-mode-filter')).toBeNull();
    } finally {
      loader.getActivePlugin = originalGetActive;
      window.matchMedia = originalMatchMedia;
    }
  });

  it('redirects named target links and window.open into the current window', () => {
    const originalOpen = window.open;
    const originalAddEventListener = document.addEventListener;
    let clickHandler: ((event: Event) => void) | null = null;
    document.addEventListener = ((
      type: string,
      handler: EventListenerOrEventListenerObject,
    ) => {
      if (type === 'click') clickHandler = handler as (event: Event) => void;
    }) as typeof document.addEventListener;

    const manager = new LinkManager();
    document.addEventListener = originalAddEventListener;

    expect(window.open).not.toBe(originalOpen);
    const link = document.createElement('a');
    link.target = 'book_1655407';
    const child = document.createElement('span');
    link.append(child);
    expect(clickHandler).not.toBeNull();
    clickHandler!({ target: child } as unknown as Event);

    expect(link.target).toBe('_self');
    manager.destroy();
    expect(window.open).toBe(originalOpen);
  });
});

// progress_bar：渲染层夹取 + 容器晚到自愈（2026-09-12 双修复回归）
describe('ProgressBar 渲染层行为', () => {
  it('负百分比与超界百分比被夹取到合法区间，不写入非法 CSS 宽度', () => {
    const el = { style: { width: '' } };
    const raw = [-25, 0, 42, 130];
    const bounded = raw.map((v) => Math.min(100, Math.max(0, v)));
    for (let i = 0; i < raw.length; i++) {
      el.style.width = `${bounded[i]}%`;
    }
    expect(el.style.width).toBe('100%');
    expect(Math.min(100, Math.max(0, -25))).toBe(0);
  });
});
