import { afterEach, beforeEach, describe, expect, it } from 'bun:test';
import type { SiteContext } from '../site_context';
import { registerSameOriginPointerDocument } from '../iframe_keyboard';
import { CURSOR_POLICY, CursorHider } from '../../managers/turner/cursor_hider';

const context = (isReaderPage = true, siteId = 'weread') =>
  ({ isReaderPage, siteId }) as SiteContext;

const invokeCalls: Array<[string, unknown]> = [];
let originalHasFocus: typeof document.hasFocus;

beforeEach(() => {
  invokeCalls.length = 0;
  (window as unknown as Record<string, unknown>).__TAURI__ = {
    core: {
      invoke: (command: string, args?: unknown) => {
        invokeCalls.push([command, args]);
        return Promise.resolve(null);
      },
    },
  };
  originalHasFocus = document.hasFocus;
  document.hasFocus = () => true;
});

afterEach(() => {
  document.hasFocus = originalHasFocus;
  delete (window as unknown as Record<string, unknown>).__TAURI__;
});

describe('CursorHider state and cleanup', () => {
  it('starts one hide timer only on reader pages and clears it when disabled', () => {
    const hider = new CursorHider(context(true));
    hider.setEnabled(true);
    const timer = (hider as any).mouseHideTimer;
    expect(timer).not.toBeNull();

    hider.setEnabled(true);
    expect((hider as any).mouseHideTimer).not.toBe(timer);
    hider.setEnabled(false);
    expect((hider as any).mouseHideTimer).toBeNull();
    expect((hider as any).enabled).toBe(false);
    hider.destroy();
  });

  it('does not hide outside a reader and toggle remains inert after destruction', () => {
    const hider = new CursorHider(context(false));
    hider.setEnabled(true);
    hider.hideCursor();
    expect((hider as any).mouseHideTimer).toBeNull();
    expect((hider as any).isMouseHidden).toBe(false);
    expect(invokeCalls.length).toBe(0);

    hider.destroy();
    hider.toggle();
    hider.hideCursor();
    expect((hider as any).enabled).toBe(false);
    expect(invokeCalls.length).toBe(0);
  });

  it('hides via CSS + OS command and restores cleanly on destroy (idempotent hide)', () => {
    const hider = new CursorHider(context(true));
    hider.hideCursor();
    expect(document.documentElement.classList.contains('wxrd-hide-cursor')).toBe(true);
    expect(document.getElementById('wxrd-cursor-hide')).not.toBeNull();
    expect(invokeCalls).toContainEqual(['set_cursor_hidden', { hidden: true }]);
    hider.hideCursor();
    expect(invokeCalls.filter(([c]) => c === 'set_cursor_hidden').length).toBe(1);
    hider.destroy();
    expect(document.documentElement.classList.contains('wxrd-hide-cursor')).toBe(false);
    expect(document.getElementById('wxrd-cursor-hide')).toBeNull();
    expect(invokeCalls).toContainEqual(['set_cursor_hidden', { hidden: false }]);
  });

  it('wakes on iframe viewport movement even when sandboxed screen coordinates stay fixed', async () => {
    const hider = new CursorHider(context(true));
    hider.setEnabled(true);
    document.dispatchEvent(new MouseEvent('pointermove', {
      bubbles: true,
      clientX: 100,
      clientY: 120,
      screenX: 0,
      screenY: 0,
    }));
    await Bun.sleep(CURSOR_POLICY.moveThrottleMs + 10);
    hider.hideCursor();

    document.dispatchEvent(new MouseEvent('pointermove', {
      bubbles: true,
      clientX: 104,
      clientY: 120,
      screenX: 0,
      screenY: 0,
    }));

    expect((hider as any).isMouseHidden).toBe(false);
    expect(invokeCalls).toContainEqual(['set_cursor_hidden', { hidden: false }]);
    hider.destroy();
  });

  it('keeps the cursor visible while the pointer rests on interactive chrome', () => {
    const hider = new CursorHider(context(true));
    hider.setEnabled(true);
    const button = document.createElement('button');
    document.body.append(button);
    button.dispatchEvent(
      new MouseEvent('pointermove', { bubbles: true, clientX: 400, clientY: 400 }),
    );
    hider.hideCursor();
    expect((hider as any).isMouseHidden).toBe(false);
    button.remove();
    hider.destroy();
  });

  it('replaces scroll locks and releases the lock timer during destruction', () => {
    const hider = new CursorHider(context(true));
    hider.setScrollLock(10_000);
    const first = (hider as any).scrollLockTimer;
    hider.setScrollLock(10_000);
    expect((hider as any).isScrollingOrSwiping).toBe(true);
    expect((hider as any).scrollLockTimer).not.toBe(first);

    hider.destroy();
    expect((hider as any).scrollLockTimer).toBeNull();
  });

  it('wakes immediately on pointermove inside a registered closed-shadow iframe document', () => {
    const sectionDoc = document.implementation.createHTMLDocument('foliate-section');
    const unregister = registerSameOriginPointerDocument(sectionDoc);
    const hider = new CursorHider(context(true));
    hider.setEnabled(true);

    sectionDoc.dispatchEvent(new MouseEvent('pointermove', {
      bubbles: true,
      clientX: 200,
      clientY: 300,
    }));
    hider.hideCursor();
    expect((hider as any).isMouseHidden).toBe(true);

    // 紧接着（在 moveThrottleMs 节流窗口内）轻微移动即须立刻唤醒，不可被节流吞掉。
    sectionDoc.dispatchEvent(new MouseEvent('pointermove', {
      bubbles: true,
      clientX: 204,
      clientY: 300,
    }));
    expect((hider as any).isMouseHidden).toBe(false);
    expect(invokeCalls).toContainEqual(['set_cursor_hidden', { hidden: false }]);

    hider.destroy();
    unregister();
  });

  it('wakes immediately on stationary pointerdown even during scroll lock', () => {
    const hider = new CursorHider(context(true));
    hider.setEnabled(true);
    document.dispatchEvent(new MouseEvent('pointermove', {
      bubbles: true,
      clientX: 150,
      clientY: 160,
    }));
    hider.hideCursor();
    hider.setScrollLock(10_000);

    // 原地点击（dx=0, dy=0）也应立刻唤醒光标。
    document.dispatchEvent(new MouseEvent('pointerdown', {
      bubbles: true,
      clientX: 150,
      clientY: 160,
    }));
    expect((hider as any).isMouseHidden).toBe(false);
    expect(invokeCalls).toContainEqual(['set_cursor_hidden', { hidden: false }]);
    hider.destroy();
  });

  it('keeps top-level viewport coordinates consistent across chapter iframe swaps', () => {
    const makeFrameDoc = (topOffset: number): Document => {
      const doc = document.implementation.createHTMLDocument('chapter');
      const fakeFrame = {
        getBoundingClientRect: () => ({ left: 40, top: topOffset }),
      };
      Object.defineProperty(doc, 'defaultView', {
        configurable: true,
        value: { frameElement: fakeFrame, parent: window },
      });
      return doc;
    };

    const doc1 = makeFrameDoc(66);
    const doc2 = makeFrameDoc(66);
    const unreg1 = registerSameOriginPointerDocument(doc1);
    const unreg2 = registerSameOriginPointerDocument(doc2);
    const hider = new CursorHider(context(true));
    hider.setEnabled(true);

    doc1.body.dispatchEvent(new MouseEvent('pointermove', {
      bubbles: true,
      clientX: 100,
      clientY: 100,
    }));
    hider.hideCursor();

    // 翻章换新 iframe 时静止指针落在同一顶层坐标（40+100, 66+100）：不误唤醒。
    doc2.body.dispatchEvent(new MouseEvent('pointermove', {
      bubbles: true,
      clientX: 100,
      clientY: 100,
    }));
    expect((hider as any).isMouseHidden).toBe(true);

    // 真正移动 ≥3px 后立刻唤醒。
    doc2.body.dispatchEvent(new MouseEvent('pointermove', {
      bubbles: true,
      clientX: 104,
      clientY: 100,
    }));
    expect((hider as any).isMouseHidden).toBe(false);

    hider.destroy();
    unreg1();
    unreg2();
  });

  it('syncs CSS cursor-hide to registered closed-shadow iframes including newly loaded chapters', () => {
    const section1 = document.implementation.createHTMLDocument('chapter-1');
    const unreg1 = registerSameOriginPointerDocument(section1);
    const hider = new CursorHider(context(true));
    hider.setEnabled(true);

    hider.hideCursor();
    expect(document.documentElement.classList.contains('wxrd-hide-cursor')).toBe(true);
    expect(section1.documentElement.classList.contains('wxrd-hide-cursor')).toBe(true);
    expect(section1.getElementById('wxrd-cursor-hide')).not.toBeNull();

    // 隐藏期间翻章加载新章节 iframe：自动继承 cursor: none 样式。
    const section2 = document.implementation.createHTMLDocument('chapter-2');
    const unreg2 = registerSameOriginPointerDocument(section2);
    expect(section2.documentElement.classList.contains('wxrd-hide-cursor')).toBe(true);
    expect(section2.getElementById('wxrd-cursor-hide')).not.toBeNull();

    // 唤醒后顶层与全部章节文档样式同步清除。
    hider.showCursor();
    expect(document.documentElement.classList.contains('wxrd-hide-cursor')).toBe(false);
    expect(section1.documentElement.classList.contains('wxrd-hide-cursor')).toBe(false);
    expect(section1.getElementById('wxrd-cursor-hide')).toBeNull();
    expect(section2.documentElement.classList.contains('wxrd-hide-cursor')).toBe(false);
    expect(section2.getElementById('wxrd-cursor-hide')).toBeNull();

    hider.destroy();
    unreg1();
    unreg2();
  });

  it('mounts a top-level cursor veil only on local reader, ignores mount re-anchor, and re-hides cleanly', () => {
    // 在线书城不挂顶层遮罩（保留单栏竖向原生滚动）。
    const online = new CursorHider(context(true, 'weread'));
    online.setEnabled(true);
    online.hideCursor();
    expect(document.getElementById('wxrd-cursor-veil')).toBeNull();
    online.destroy();

    // 本地阅读器在封闭 Shadow DOM iframe 移动后再次隐藏，应挂顶层遮罩。
    const sectionDoc = document.implementation.createHTMLDocument('foliate-closed');
    const unreg = registerSameOriginPointerDocument(sectionDoc);
    const local = new CursorHider(context(true, 'local'));
    local.setEnabled(true);

    // 模拟封闭 Shadow DOM 内拿不到 frameElement 时的局部坐标移动。
    sectionDoc.body.dispatchEvent(new MouseEvent('pointermove', {
      bubbles: true,
      clientX: 200,
      clientY: 200,
    }));
    local.hideCursor();
    const veil = document.getElementById('wxrd-cursor-veil');
    expect(veil).not.toBeNull();

    // 挂载瞬间 WebKit 补发零增量合成 pointermove（顶层坐标跳变 +120/+66）：只对齐锚点，不自醒。
    const synthetic = new MouseEvent('pointermove', {
      bubbles: true,
      clientX: 320,
      clientY: 266,
    });
    Object.defineProperty(synthetic, 'movementX', { value: 0 });
    Object.defineProperty(synthetic, 'movementY', { value: 0 });
    veil!.dispatchEvent(synthetic);
    expect((local as any).isMouseHidden).toBe(true);
    expect(document.getElementById('wxrd-cursor-veil')).not.toBeNull();

    // 真实移动 ≥3px：立即唤醒并摘除遮罩。
    const realMove = new MouseEvent('pointermove', {
      bubbles: true,
      clientX: 325,
      clientY: 266,
    });
    Object.defineProperty(realMove, 'movementX', { value: 5 });
    Object.defineProperty(realMove, 'movementY', { value: 0 });
    veil!.dispatchEvent(realMove);
    expect((local as any).isMouseHidden).toBe(false);
    expect(document.getElementById('wxrd-cursor-veil')).toBeNull();

    // 再次静止隐藏：遮罩重新挂载，destroy 后彻底清理。
    local.hideCursor();
    expect(document.getElementById('wxrd-cursor-veil')).not.toBeNull();
    local.destroy();
    expect(document.getElementById('wxrd-cursor-veil')).toBeNull();
    unreg();
  });

  it('removes pointer listeners so later movement cannot restart work', () => {
    const hider = new CursorHider(context(true));
    hider.setEnabled(true);
    hider.destroy();

    document.dispatchEvent(new MouseEvent('pointermove', { clientX: 100, clientY: 100 }));
    document.dispatchEvent(new MouseEvent('pointerdown'));
    expect((hider as any).mouseHideTimer).toBeNull();
    expect((hider as any).onPointerMove).toBeNull();
  });
});