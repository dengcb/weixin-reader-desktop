/**
 * 同源 iframe 键盘转发（issue #5）单测。
 *
 * 用 document.implementation.createHTMLDocument() 模拟 iframe 的同源文档，
 * 覆盖：既有 iframe 挂载、动态 iframe 接入、防重复挂载、清理函数有效性。
 */

import { describe, it, expect, afterEach } from 'bun:test';
import {
  attachEventToSameOriginIframes,
  attachKeyboardToSameOriginIframes,
  attachKeyUpToSameOriginIframes,
  observeSameOriginPointerDocuments,
  registerSameOriginPointerDocument,
} from '../iframe_keyboard';

const stubIframeDocument = (iframe: HTMLIFrameElement): Document => {
  const doc = document.implementation.createHTMLDocument('iframe');
  Object.defineProperty(iframe, 'contentDocument', {
    configurable: true,
    get: () => doc,
  });
  return doc;
};

describe('attachKeyboardToSameOriginIframes', () => {
  const created: HTMLIFrameElement[] = [];
  const detachers: Array<() => void> = [];

  const makeIframe = (): HTMLIFrameElement => {
    const iframe = document.createElement('iframe');
    created.push(iframe);
    document.body.append(iframe);
    return iframe;
  };

  afterEach(() => {
    detachers.splice(0).forEach(detach => detach());
    created.splice(0).forEach(iframe => iframe.remove());
  });

  it('既有的同源 iframe 文档被挂上处理器', () => {
    const iframe = makeIframe();
    const doc = stubIframeDocument(iframe);
    let fired = 0;
    const handler = (): void => { fired += 1; };
    detachers.push(attachKeyboardToSameOriginIframes(handler));

    doc.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    expect(fired).toBe(1);
  });

  it('动态新增的 iframe 同样被接入（MutationObserver）', async () => {
    let fired = 0;
    const handler = (): void => { fired += 1; };
    detachers.push(attachKeyboardToSameOriginIframes(handler));

    const iframe = makeIframe();
    const doc = stubIframeDocument(iframe);
    // MutationObserver 回调是异步的，等一拍
    await new Promise(resolve => setTimeout(resolve, 0));

    doc.dispatchEvent(new KeyboardEvent('keydown', { key: 'PageDown', bubbles: true }));
    expect(fired).toBe(1);
  });

  it('同一文档只挂一次，重复事件不重复触发', () => {
    const iframe = makeIframe();
    const doc = stubIframeDocument(iframe);
    let fired = 0;
    const handler = (): void => { fired += 1; };
    detachers.push(attachKeyboardToSameOriginIframes(handler));
    detachers.push(attachKeyboardToSameOriginIframes(handler));

    doc.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', bubbles: true }));
    expect(fired).toBe(1);
  });

  it('iframe 每次重新加载后都接入新文档，并释放旧文档', () => {
    const iframe = makeIframe();
    stubIframeDocument(iframe);
    let fired = 0;
    detachers.push(attachKeyboardToSameOriginIframes(() => { fired += 1; }));

    let previous: Document | null = null;
    for (let load = 1; load <= 3; load++) {
      const doc = stubIframeDocument(iframe);
      iframe.dispatchEvent(new Event('load'));
      doc.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
      expect(fired).toBe(load);
      previous?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
      expect(fired).toBe(load);
      previous = doc;
    }
  });

  it('清理后迟到的 load 不会重新挂载', () => {
    const iframe = makeIframe();
    stubIframeDocument(iframe);
    let fired = 0;
    const detach = attachKeyboardToSameOriginIframes(() => { fired += 1; });
    detach();

    const doc = stubIframeDocument(iframe);
    iframe.dispatchEvent(new Event('load'));
    doc.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    expect(fired).toBe(0);
  });

  it('清理后 iframe 文档不再触发', () => {
    const iframe = makeIframe();
    const doc = stubIframeDocument(iframe);
    let fired = 0;
    const handler = (): void => { fired += 1; };
    const detach = attachKeyboardToSameOriginIframes(handler);
    detach();

    doc.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    expect(fired).toBe(0);
  });
});

describe('attachKeyUpToSameOriginIframes', () => {
  const created: HTMLIFrameElement[] = [];
  const detachers: Array<() => void> = [];

  const makeIframe = (): HTMLIFrameElement => {
    const iframe = document.createElement('iframe');
    created.push(iframe);
    document.body.append(iframe);
    return iframe;
  };

  afterEach(() => {
    detachers.splice(0).forEach(detach => detach());
    created.splice(0).forEach(iframe => iframe.remove());
  });

  it('iframe 文档内的 keyup 可达处理器（书城浮层松手依赖）', () => {
    const iframe = makeIframe();
    const doc = stubIframeDocument(iframe);
    const keys: string[] = [];
    detachers.push(attachKeyUpToSameOriginIframes(event => keys.push(event.key)));

    doc.dispatchEvent(new KeyboardEvent('keyup', { key: 'Meta', bubbles: true }));
    expect(keys).toEqual(['Meta']);
  });

  it('keydown 不经 keyup 转发器（各事件各管各的）', () => {
    const iframe = makeIframe();
    const doc = stubIframeDocument(iframe);
    let fired = 0;
    detachers.push(attachKeyUpToSameOriginIframes(() => { fired += 1; }));

    doc.dispatchEvent(new KeyboardEvent('keydown', { key: 'l', bubbles: true }));
    expect(fired).toBe(0);
  });

  it('清理后不再触发', () => {
    const iframe = makeIframe();
    const doc = stubIframeDocument(iframe);
    let fired = 0;
    const detach = attachKeyUpToSameOriginIframes(() => { fired += 1; });
    detach();

    doc.dispatchEvent(new KeyboardEvent('keyup', { key: 'Control', bubbles: true }));
    expect(fired).toBe(0);
  });
});

describe('registerSameOriginPointerDocument（封闭 Shadow DOM 章节 iframe）', () => {
  const cleanups: Array<() => void> = [];

  afterEach(() => {
    cleanups.splice(0).forEach(fn => fn());
  });

  it('先登记后订阅也能收到 pointermove/pointerdown（首章早于 AppRuntime 就绪）', () => {
    const doc = document.implementation.createHTMLDocument('foliate-section');
    cleanups.push(registerSameOriginPointerDocument(doc));

    let moves = 0;
    let downs = 0;
    cleanups.push(attachEventToSameOriginIframes('pointermove', () => { moves += 1; }));
    cleanups.push(attachEventToSameOriginIframes('pointerdown', () => { downs += 1; }));

    doc.dispatchEvent(new MouseEvent('pointermove', { bubbles: true, clientX: 50, clientY: 60 }));
    doc.dispatchEvent(new MouseEvent('pointerdown', { bubbles: true, clientX: 50, clientY: 60 }));
    expect(moves).toBe(1);
    expect(downs).toBe(1);
  });

  it('先订阅后登记（翻章加载新 iframe）自动接入且注销后停止触发', () => {
    let moves = 0;
    cleanups.push(attachEventToSameOriginIframes('pointermove', () => { moves += 1; }));

    const doc = document.implementation.createHTMLDocument('foliate-next-section');
    const unregister = registerSameOriginPointerDocument(doc);
    cleanups.push(unregister);

    doc.dispatchEvent(new MouseEvent('pointermove', { bubbles: true, clientX: 10, clientY: 20 }));
    expect(moves).toBe(1);

    unregister();
    doc.dispatchEvent(new MouseEvent('pointermove', { bubbles: true, clientX: 30, clientY: 40 }));
    expect(moves).toBe(1);
  });

  it('仅桥接指针/鼠标事件，不向 keydown/keyup 转发（防本地阅读页键盘双活）', () => {
    const doc = document.implementation.createHTMLDocument('foliate-section');
    cleanups.push(registerSameOriginPointerDocument(doc));

    let keydowns = 0;
    let keyups = 0;
    cleanups.push(attachKeyboardToSameOriginIframes(() => { keydowns += 1; }));
    cleanups.push(attachKeyUpToSameOriginIframes(() => { keyups += 1; }));

    doc.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
    doc.dispatchEvent(new KeyboardEvent('keyup', { key: 'Meta', bubbles: true }));
    expect(keydowns).toBe(0);
    expect(keyups).toBe(0);
  });

  it('observeSameOriginPointerDocuments 同时覆盖常规同源 iframe 与封闭 Shadow DOM 登记文档', () => {
    const attached: Document[] = [];
    const detached: Document[] = [];

    const iframe = document.createElement('iframe');
    const normalDoc = stubIframeDocument(iframe);
    document.body.append(iframe);
    cleanups.push(() => iframe.remove());

    const shadowDoc = document.implementation.createHTMLDocument('foliate-shadow');
    const unregShadow = registerSameOriginPointerDocument(shadowDoc);
    cleanups.push(unregShadow);

    const stop = observeSameOriginPointerDocuments({
      onAttach: (doc) => attached.push(doc),
      onDetach: (doc) => detached.push(doc),
    });
    cleanups.push(stop);

    expect(attached).toContain(normalDoc);
    expect(attached).toContain(shadowDoc);

    unregShadow();
    expect(detached).toContain(shadowDoc);

    stop();
    expect(detached).toContain(normalDoc);
  });
});

describe('mousemove 顶层坐标换算', () => {
  const cleanups: Array<() => void> = [];
  afterEach(() => cleanups.splice(0).forEach(fn => fn()));

  const addFrame = (owner: Document, top: number, parentView: unknown): Document => {
    const iframe = owner.createElement('iframe');
    iframe.getBoundingClientRect = () => ({ top }) as DOMRect;
    const doc = stubIframeDocument(iframe);
    Object.defineProperty(doc, 'defaultView', {
      configurable: true,
      value: { frameElement: iframe, parent: parentView },
    });
    owner.body.append(iframe);
    cleanups.push(() => iframe.remove());
    return doc;
  };

  const topYOf = (doc: Document, clientY: number): number => {
    let topY = NaN;
    cleanups.push(attachEventToSameOriginIframes('mousemove', ((event: any) => {
      topY = event.__atreaderTopClientY;
    }) as (event: never) => void));
    doc.dispatchEvent(new MouseEvent('mousemove', { bubbles: true, clientY }));
    return topY;
  };

  it('一层 iframe 加上自身在顶层视口的偏移', () => {
    expect(topYOf(addFrame(document, 120, window), 1)).toBe(121);
  });

  it('多层 iframe 逐层累加偏移', () => {
    const outer = addFrame(document, 100, window);
    const inner = addFrame(outer, 30, outer.defaultView);
    expect(topYOf(inner, 1)).toBe(131);
  });
});
