/**
 * 同源 iframe 事件转发（issue #5 通用修复，37617bf 复审后泛化）。
 *
 * 站点正文（微信读书 canvas 章节等）渲染在同源 iframe 内；两类事件在焦点/
 * 指针落入 frame 文档后不再冒泡到顶层 window：
 * - keydown：鼠标点击或划选 iframe 内文字后，键盘焦点进入该 iframe 文档
 *   （翻页/遥控器/Ctrl+H 快捷键处理收不到事件）。
 * - mousemove：指针位于 iframe 上方时事件派发给 frame 文档（全屏 hover
 *   唤出菜单栏的顶边命中带收不到事件——与 keydown 同构的断点）。
 *
 * 此工具把同一处理器挂到页面中全部同源 iframe 的文档上（capture 阶段），
 * 并对动态新增的 iframe 持续生效。mousemove 转发会附加 frame 修正：
 * 合成事件的 clientY 为「顶层视口坐标」（frame 顶偏移 + 事件原坐标），
 * 命中带的阈值判定因此与主文档一致。
 *
 * 事件驱动的 iframe 发现：MutationObserver 监听 DOM 新增节点，无轮询。
 * 跨域 iframe 的 contentDocument 访问会抛异常，静默跳过。
 */

interface FrameAwareMouseEvent extends MouseEvent {
  /** 顶层视口坐标（已按 frame 偏移换算）；主文档转发时与原值相同 */
  __atreaderTopClientY: number;
}

const topLevelClientY = (event: MouseEvent, frame: Element): number => {
  try {
    let y = event.clientY;
    let current: Element | null = frame;
    while (current) {
      y += current.getBoundingClientRect().top;
      current = current.ownerDocument === document
        ? null
        : current.ownerDocument.defaultView?.frameElement ?? null;
    }
    return y;
  } catch {
    return event.clientY;
  }
};

type SameOriginFrameEvent = 'keydown' | 'keyup' | 'mousemove' | 'pointermove' | 'pointerdown';

/**
 * 封闭 Shadow DOM（如本地阅读器 foliate-paginator / foliate-fxl）内的同源 iframe
 * 无法被 document.querySelectorAll('iframe') / MutationObserver 发现；
 * 仅对指针/鼠标类事件开放显式文档登记，刻意不包含 keydown/keyup，避免在本地阅读页
 * 与 LocalReader 自身键盘监听形成双活（见 AGENTS.md 硬规则 11）。
 */
const POINTER_FRAME_EVENTS: ReadonlySet<SameOriginFrameEvent> = new Set([
  'mousemove',
  'pointermove',
  'pointerdown',
]);

interface PointerDocSubscriber {
  attach(doc: Document): void;
  detach(doc: Document): void;
}

const registeredPointerDocs = new Set<Document>();
const pointerDocSubscribers = new Set<PointerDocSubscriber>();

/**
 * 显式登记无法经由顶层 DOM 枚举的同源子文档（如封闭 Shadow DOM 内的章节 iframe），
 * 使已存在及后续订阅的指针/鼠标转发器自动挂载；返回清理函数，文档卸载时亦自动注销。
 */
export const registerSameOriginPointerDocument = (
  doc: Document | null | undefined,
): (() => void) => {
  if (!doc) return () => {};
  const isNew = !registeredPointerDocs.has(doc);
  if (isNew) {
    registeredPointerDocs.add(doc);
    for (const subscriber of pointerDocSubscribers) {
      subscriber.attach(doc);
    }
  }
  let unregistered = false;
  const win = doc.defaultView;
  const unregister = (): void => {
    if (unregistered) return;
    unregistered = true;
    if (win && typeof win.removeEventListener === 'function') {
      win.removeEventListener('pagehide', unregister);
    }
    if (!registeredPointerDocs.delete(doc)) return;
    for (const subscriber of pointerDocSubscribers) {
      subscriber.detach(doc);
    }
  };
  if (isNew && win && typeof win.addEventListener === 'function') {
    win.addEventListener('pagehide', unregister, { once: true });
  }
  return unregister;
};

export const attachEventToSameOriginIframes = (
  eventType: SameOriginFrameEvent,
  handler: (event: never) => void,
): (() => void) => {
  const loadListeners = new Map<HTMLIFrameElement, EventListener>();
  // 缓存每个 doc 的 wrapped 监听器引用——removeEventListener 需要同一引用
  const attached = new Map<Document, EventListener>();
  // 每个已挂载文档对应的 DOM 观察器（按 doc 索引，注销单个文档时可精准断开）
  const docObservers = new Map<Document, MutationObserver>();

  const wrap = (doc: Document): EventListener => {
    if (eventType !== 'mousemove') return handler as EventListener;
    // mousemove 转发附加 frame 修正坐标（keyup/keydown 原样透传）
    return (event: Event) => {
      const frame = doc.defaultView?.frameElement;
      if (frame) {
        const enriched = event as FrameAwareMouseEvent;
        enriched.__atreaderTopClientY = topLevelClientY(event as MouseEvent, frame);
      }
      (handler as (e: Event) => void)(event);
    };
  };

  const detachDoc = (doc: Document): void => {
    const wrapped = attached.get(doc);
    if (wrapped) {
      doc.removeEventListener(eventType, wrapped, true);
      attached.delete(doc);
    }
    const docObserver = docObservers.get(doc);
    if (docObserver) {
      docObserver.disconnect();
      docObservers.delete(doc);
    }
  };

  const attachDoc = (doc: Document | null): void => {
    if (!doc || attached.has(doc)) return;
    const wrapped = wrap(doc);
    attached.set(doc, wrapped);
    doc.addEventListener(eventType, wrapped, true);
    // 该 doc 自身的 DOM 变更也可能新增（嵌套）iframe——微信读书正文实际
    // 渲染在多层 same-origin iframe 里；只观察顶层文档会漏掉深度>1 的 iframe
    // （真机取证：焦点落入深层正文后按键全灭的根因）。每个已挂载 doc 各配
    // 一份观察器，统一在 detach 时断开。
    const docObserver = new MutationObserver(records => {
      for (const record of records) {
        for (const node of record.addedNodes) {
          if (isIframe(node)) {
            instrument(node);
          } else if (node instanceof Element) {
            node.querySelectorAll?.('iframe').forEach(child => instrument(child));
          }
        }
      }
    });
    if (doc.documentElement) {
      docObserver.observe(doc.documentElement, { childList: true, subtree: true });
    }
    docObservers.set(doc, docObserver);
    // 观察器只报告新增节点，挂载时已存在的嵌套 iframe 需主动扫描
    doc.querySelectorAll('iframe').forEach(child => instrument(child));
  };

  const instrument = (iframe: Element): void => {
    const frame = iframe as HTMLIFrameElement;
    if (detached || loadListeners.has(frame)) return;
    let current: Document | null = null;
    const tryAttach = (): void => {
      let next: Document | null = null;
      try {
        next = frame.contentDocument;
      } catch {
        // 跨域 iframe：contentDocument 不可访问，无法转发
      }
      if (current && current !== next) detachDoc(current);
      current = next;
      attachDoc(next);
    };
    // 已加载完成的 iframe 立即挂载；之后每次 load（首次完成或换章重载）都会换成新文档
    loadListeners.set(frame, tryAttach);
    frame.addEventListener('load', tryAttach);
    tryAttach();
  };

  const isIframe = (node: Node): node is Element => node.nodeName === 'IFRAME';

  let detached = false;
  const observer = new MutationObserver(records => {
    for (const record of records) {
      for (const node of record.addedNodes) {
        if (isIframe(node)) {
          instrument(node);
        } else if (node instanceof Element) {
          node.querySelectorAll('iframe').forEach(child => instrument(child));
        }
      }
    }
  });

  // WebView2 在文档解析最早期执行注入脚本，此刻 <html> 尚未出现，
  // documentElement 为 null —— observer.observe(null) 会抛 TypeError
  // （dev.3 真机事故根因：一个异常炸穿 main()，整条注入链死亡，
  // 样式面板/快捷键/hover 唤出全部消失）。观察与初次扫描一样需要
  // documentElement 就绪：同步就绪立即执行，否则挂 DOMContentLoaded。
  const scan = (): void => {
    document.querySelectorAll('iframe').forEach(node => instrument(node));
    observer.observe(document.documentElement, { childList: true, subtree: true });
  };
  const onDomReady = (): void => {
    document.removeEventListener('DOMContentLoaded', onDomReady);
    if (!detached) scan();
  };
  if (document.documentElement) {
    scan();
  } else {
    document.addEventListener('DOMContentLoaded', onDomReady);
  }

  let pointerSubscriber: PointerDocSubscriber | null = null;
  if (POINTER_FRAME_EVENTS.has(eventType)) {
    pointerSubscriber = {
      attach: (doc) => {
        if (!detached) attachDoc(doc);
      },
      detach: (doc) => detachDoc(doc),
    };
    pointerDocSubscribers.add(pointerSubscriber);
    for (const doc of registeredPointerDocs) {
      attachDoc(doc);
    }
  }

  return () => {
    detached = true;
    observer.disconnect();
    document.removeEventListener('DOMContentLoaded', onDomReady);
    for (const [frame, listener] of loadListeners) {
      frame.removeEventListener('load', listener);
    }
    loadListeners.clear();
    if (pointerSubscriber) {
      pointerDocSubscribers.delete(pointerSubscriber);
      pointerSubscriber = null;
    }
    for (const docObserver of docObservers.values()) {
      docObserver.disconnect();
    }
    docObservers.clear();
    for (const [doc, wrapped] of attached) {
      doc.removeEventListener(eventType, wrapped, true);
    }
    attached.clear();
  };
};

/**
 * 观察页面中全部同源子文档的挂载与卸载（包含常规 DOM 嵌套 iframe 以及经由
 * registerSameOriginPointerDocument 显式登记的封闭 Shadow DOM 章节文档）。
 * 用于需要在每个同源文档内同步样式/状态的模块（如 CursorHider 多文档 CSS 隐藏）。
 */
export const observeSameOriginPointerDocuments = (callbacks: {
  onAttach: (doc: Document) => void;
  onDetach?: (doc: Document) => void;
}): (() => void) => {
  const instrumented = new WeakSet<HTMLIFrameElement>();
  const loadListeners = new Map<HTMLIFrameElement, EventListener>();
  const trackedDocs = new Set<Document>();
  const docObservers = new Map<Document, MutationObserver>();

  const isIframe = (node: Node): node is Element => node.nodeName === 'IFRAME';

  const detachDoc = (doc: Document): void => {
    if (!trackedDocs.delete(doc)) return;
    const docObserver = docObservers.get(doc);
    if (docObserver) {
      docObserver.disconnect();
      docObservers.delete(doc);
    }
    callbacks.onDetach?.(doc);
  };

  const attachDoc = (doc: Document | null): void => {
    if (!doc || trackedDocs.has(doc)) return;
    trackedDocs.add(doc);
    callbacks.onAttach(doc);
    const docObserver = new MutationObserver(records => {
      for (const record of records) {
        for (const node of record.addedNodes) {
          if (isIframe(node)) {
            instrument(node);
          } else if (node instanceof Element) {
            node.querySelectorAll?.('iframe').forEach(child => instrument(child));
          }
        }
      }
    });
    if (doc.documentElement) {
      docObserver.observe(doc.documentElement, { childList: true, subtree: true });
    }
    docObservers.set(doc, docObserver);
    // 观察器只报告新增节点，挂载时已存在的嵌套 iframe 需主动扫描
    doc.querySelectorAll('iframe').forEach(child => instrument(child));
  };

  const instrument = (iframe: Element): void => {
    const frame = iframe as HTMLIFrameElement;
    if (instrumented.has(frame)) return;
    instrumented.add(frame);
    const tryAttach = (): void => {
      try {
        attachDoc(frame.contentDocument);
      } catch {
        // 跨域 iframe：contentDocument 不可访问，静默跳过
      }
    };
    tryAttach();
    frame.addEventListener('load', tryAttach);
    loadListeners.set(frame, tryAttach);
  };

  const observer = new MutationObserver(records => {
    for (const record of records) {
      for (const node of record.addedNodes) {
        if (isIframe(node)) {
          instrument(node);
        } else if (node instanceof Element) {
          node.querySelectorAll('iframe').forEach(child => instrument(child));
        }
      }
    }
  });

  const scan = (): void => {
    document.querySelectorAll('iframe').forEach(node => instrument(node));
    observer.observe(document.documentElement, { childList: true, subtree: true });
  };
  let detached = false;
  const onDomReady = (): void => {
    document.removeEventListener('DOMContentLoaded', onDomReady);
    if (!detached) scan();
  };
  if (document.documentElement) {
    scan();
  } else {
    document.addEventListener('DOMContentLoaded', onDomReady);
  }

  const subscriber: PointerDocSubscriber = {
    attach: (doc) => {
      if (!detached) attachDoc(doc);
    },
    detach: (doc) => detachDoc(doc),
  };
  pointerDocSubscribers.add(subscriber);
  for (const doc of registeredPointerDocs) {
    attachDoc(doc);
  }

  return () => {
    detached = true;
    observer.disconnect();
    document.removeEventListener('DOMContentLoaded', onDomReady);
    pointerDocSubscribers.delete(subscriber);
    for (const [frame, listener] of loadListeners) {
      frame.removeEventListener('load', listener);
    }
    loadListeners.clear();
    for (const doc of Array.from(trackedDocs)) {
      detachDoc(doc);
    }
  };
};

/** 兼容既有调用方（remote_manager）：keydown 专用形态 */
export const attachKeyboardToSameOriginIframes = (
  handler: (event: KeyboardEvent) => void,
): (() => void) => attachEventToSameOriginIframes('keydown', handler as (event: never) => void);

/** 书城切换浮层：按住修饰键期间焦点可能落入 iframe，keyup 必须同样可达 */
export const attachKeyUpToSameOriginIframes = (
  handler: (event: KeyboardEvent) => void,
): (() => void) => attachEventToSameOriginIframes('keyup', handler as (event: never) => void);
