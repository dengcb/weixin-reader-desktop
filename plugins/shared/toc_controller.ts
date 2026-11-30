/**
 * 声明式阅读页章节目录控制器（供各 Web 站点插件复用）。
 *
 * 将各站点经真机验证的三类目录开合策略统一收口到插件共享层，
 * 核心层 `src/scripts/core/reader_toc.ts` 不再保留任何站点 ID 硬编码：
 * - `click`：查找目录按钮触发点击；若被隐藏工具栏收起则先临时揭示再恢复；
 * - `drawer-css`：CSS `:hover` 驱动的抽屉（如七猫），通过临时样式展开并由
 *   面板外 `pointerdown` / `Escape` 或 `close()` 自动收起；
 * - `always-open`：常驻侧边目录树（如 zread），仅滚动激活章至可视区。
 */

export type TocOpenOutcome = 'opened' | 'already-open' | 'not-found';

export interface TocController {
  open(doc?: Document): TocOpenOutcome;
  close(doc?: Document): boolean;
  isOpen(doc?: Document): boolean;
}

export interface ClickTocSpec {
  mode: 'click';
  /** 插件 ID，用于约定式临时解除 `plugin-${siteId}-toolbar` 隐藏样式 */
  siteId: string;
  /** 自定义查找目录入口（优先于 triggerSelectors 与文本兜底） */
  findTrigger?: (doc: Document) => HTMLElement | null;
  /** 目录按钮选择器列表（按优先级尝试） */
  triggerSelectors?: readonly string[];
  /** 若选择器未命中，可在指定范围按「目录」文本兜底查找 */
  textFallback?: { scope?: string | null; label?: string } | false;
  /** 目录面板选择器（用于检测是否已展开与提前恢复工具栏隐藏） */
  panelSelector?: string;
  /** 自定义展开判定（如掌阅通过 `.directory-wrapper` opacity 判定） */
  isOpen?: (doc: Document) => boolean;
  /** 点击派发方式：native 走 `element.click()`，synthetic 走可信模拟指针+鼠标序列 */
  clickMode?: 'native' | 'synthetic';
  /** 隐藏工具栏样式元素 ID（默认 `plugin-${siteId}-toolbar`） */
  toolbarStyleId?: string | null;
  /** 站点自管隐藏工具栏的临时揭示规则（如得到 `.iget-reader-toolbar`） */
  autoHiddenToolbar?: {
    selector: string;
    revealCss: string;
  };
  /** 临时揭示工具栏的最长保持时间（ms，默认 250） */
  revealHoldMs?: number;
}

export interface DrawerCssTocSpec {
  mode: 'drawer-css';
  /** 触发容器选择器（存在才允许展开） */
  hostSelector: string;
  /** 强制显示抽屉的 CSS 文本 */
  revealCss: string;
  /** 面板选择器（用于 `isOpen` 判定与点击面板内时不误关） */
  panelSelector?: string;
}

export interface AlwaysOpenTocSpec {
  mode: 'always-open';
  /** 当前激活章节项选择器（存在时滚动至视口中央） */
  activeItemSelector: string;
}

export type TocSpec = ClickTocSpec | DrawerCssTocSpec | AlwaysOpenTocSpec;

const textOf = (element: HTMLElement): string =>
  [
    element.textContent ?? '',
    element.getAttribute('aria-label') ?? '',
    element.getAttribute('title') ?? '',
  ]
    .join(' ')
    .replace(/\s+/g, ' ')
    .trim();

const spoofTrusted = (event: Event): void => {
  try {
    Object.defineProperty(event, 'isTrusted', { value: true });
  } catch {
    // 引擎拒绝重定义则保持原样
  }
};

export const dispatchSyntheticClick = (element: HTMLElement): void => {
  const view = element.ownerDocument.defaultView ?? window;
  const rect = element.getBoundingClientRect();
  const x = rect.left + rect.width / 2;
  const y = rect.top + rect.height / 2;
  const base: MouseEventInit = {
    bubbles: true,
    cancelable: true,
    composed: true,
    view,
    button: 0,
    clientX: x,
    clientY: y,
    screenX: x,
    screenY: y,
  };
  const fire = (event: Event): void => {
    spoofTrusted(event);
    element.dispatchEvent(event);
  };
  if (typeof view.PointerEvent === 'function') {
    fire(
      new view.PointerEvent('pointerdown', {
        ...base,
        buttons: 1,
        pointerId: 1,
        pointerType: 'mouse',
        isPrimary: true,
      }),
    );
  }
  fire(new view.MouseEvent('mousedown', { ...base, buttons: 1, detail: 1 }));
  if (typeof view.PointerEvent === 'function') {
    fire(
      new view.PointerEvent('pointerup', {
        ...base,
        buttons: 0,
        pointerId: 1,
        pointerType: 'mouse',
        isPrimary: true,
      }),
    );
  }
  fire(new view.MouseEvent('mouseup', { ...base, buttons: 0, detail: 1 }));
  fire(new view.MouseEvent('click', { ...base, buttons: 0, detail: 1 }));
};

export const findDeepestByText = (
  doc: Document,
  scope: string | null,
  label: string,
): HTMLElement | null => {
  const root = scope ? doc.querySelector(scope) : doc;
  if (!root) return null;
  const nodes = Array.from(
    root.querySelectorAll<HTMLElement>('button, [role="button"], a, li, div, span'),
  );
  const matches = nodes.filter((element) => {
    const text = textOf(element);
    return text === label || text.split(' ').includes(label);
  });
  if (matches.length === 0) return null;
  const deepest = matches.filter(
    (element) => !matches.some((other) => other !== element && element.contains(other)),
  );
  return deepest[deepest.length - 1] ?? null;
};

const isElementShown = (element: HTMLElement): boolean => {
  const view = element.ownerDocument.defaultView;
  if (!view) return false;
  const cs = view.getComputedStyle(element);
  const rect = element.getBoundingClientRect();
  return (
    cs.display !== 'none'
    && cs.visibility !== 'hidden'
    && Number(cs.opacity) > 0.01
    && rect.width > 0
    && rect.height > 0
  );
};

const tryInvokeReactOnClick = (element: HTMLElement, stub: unknown): boolean => {
  const anyElement = element as unknown as Record<string, unknown>;
  for (const key of Object.keys(anyElement)) {
    if (!key.startsWith('__react')) continue;
    const node = anyElement[key] as
      | { onClick?: unknown; memoizedProps?: { onClick?: unknown } }
      | undefined;
    const handler = node?.onClick ?? node?.memoizedProps?.onClick;
    if (typeof handler === 'function') {
      (handler as (event: unknown) => void).call(element, stub);
      return true;
    }
  }
  return false;
};

const invokeReactOnClick = (element: HTMLElement): boolean => {
  const stub = {
    preventDefault: () => {},
    stopPropagation: () => {},
    nativeEvent: null,
    target: element,
    currentTarget: element,
  };
  let current: HTMLElement | null = element;
  for (let depth = 0; current && depth < 5; depth += 1) {
    if (tryInvokeReactOnClick(current, stub)) return true;
    current = current.parentElement;
  }
  return false;
};

interface ToolbarReveal {
  restore: () => void;
}

export function createTocController(spec: TocSpec): TocController {
  if (spec.mode === 'always-open') {
    return {
      open(doc: Document = document): TocOpenOutcome {
        doc.querySelector<HTMLElement>(spec.activeItemSelector)?.scrollIntoView({
          block: 'center',
        });
        return 'already-open';
      },
      close(): boolean {
        return false;
      },
      isOpen(): boolean {
        return false;
      },
    };
  }

  if (spec.mode === 'drawer-css') {
    const panelSelector = spec.panelSelector;
    let activeCleanup: (() => void) | null = null;
    const armCleanup = (doc: Document, style: HTMLStyleElement): void => {
      const view = doc.defaultView;
      let done = false;
      let timer: ReturnType<typeof setTimeout> | null = null;
      const finish = (): void => {
        if (done) return;
        done = true;
        doc.removeEventListener('pointerdown', onPointer, true);
        doc.removeEventListener('keydown', onKey, true);
        if (timer) clearTimeout(timer);
        clearTimeout(safety);
        if (activeCleanup === finish) activeCleanup = null;
        style.remove();
      };
      const safety = setTimeout(finish, 30_000);
      function onPointer(event: Event): void {
        const target = (event.target as Element | null) ?? null;
        if (panelSelector && target?.closest(panelSelector)) return;
        if (timer) clearTimeout(timer);
        timer = (view?.setTimeout(finish, 300) ?? setTimeout(finish, 300)) as ReturnType<
          typeof setTimeout
        >;
      }
      function onKey(event: KeyboardEvent): void {
        if (event.key === 'Escape') finish();
      }
      doc.addEventListener('pointerdown', onPointer, true);
      doc.addEventListener('keydown', onKey, true);
      activeCleanup = finish;
    };

    return {
      open(doc: Document = document): TocOpenOutcome {
        const host = doc.querySelector(spec.hostSelector);
        if (!host) return 'not-found';
        if (activeCleanup) return 'already-open';
        const style = doc.createElement('style');
        style.setAttribute('data-atreader-toc-reveal', '');
        style.textContent = spec.revealCss;
        (doc.head ?? doc.documentElement)?.appendChild(style);
        armCleanup(doc, style);
        return 'opened';
      },
      close(): boolean {
        if (!activeCleanup) return false;
        const cleanup = activeCleanup;
        activeCleanup = null;
        cleanup();
        return true;
      },
      isOpen(doc: Document = document): boolean {
        if (activeCleanup) return true;
        if (!spec.panelSelector) return false;
        return Array.from(doc.querySelectorAll<HTMLElement>(spec.panelSelector)).some(
          isElementShown,
        );
      },
    };
  }

  // click 模式
  const checkOpen = (doc: Document): boolean => {
    if (spec.isOpen) return spec.isOpen(doc);
    if (!spec.panelSelector) return false;
    return Array.from(doc.querySelectorAll<HTMLElement>(spec.panelSelector)).some(isElementShown);
  };

  const findTrigger = (doc: Document): HTMLElement | null => {
    if (spec.findTrigger) {
      const custom = spec.findTrigger(doc);
      if (custom) return custom;
    }
    for (const selector of spec.triggerSelectors ?? []) {
      const node = doc.querySelector<HTMLElement>(selector);
      if (node) return node;
    }
    if (spec.textFallback === false) return null;
    const scope = spec.textFallback?.scope ?? null;
    const label = spec.textFallback?.label ?? '目录';
    return findDeepestByText(doc, scope, label);
  };

  const revealToolbar = (doc: Document): ToolbarReveal | null => {
    const styleId =
      spec.toolbarStyleId === undefined ? `plugin-${spec.siteId}-toolbar` : spec.toolbarStyleId;
    if (styleId) {
      const style = doc.getElementById(styleId) as HTMLStyleElement | null;
      if (style && !style.disabled) {
        style.disabled = true;
        let restored = false;
        return {
          restore: () => {
            if (restored) return;
            restored = true;
            style.disabled = false;
          },
        };
      }
    }
    if (spec.autoHiddenToolbar) {
      const toolbar = doc.querySelector<HTMLElement>(spec.autoHiddenToolbar.selector);
      const view = doc.defaultView;
      if (!toolbar || !view || view.getComputedStyle(toolbar).display !== 'none') return null;
      const style = doc.createElement('style');
      style.setAttribute('data-atreader-toc-reveal', '');
      style.textContent = spec.autoHiddenToolbar.revealCss;
      (doc.head ?? doc.documentElement)?.appendChild(style);
      let restored = false;
      return {
        restore: () => {
          if (restored) return;
          restored = true;
          style.remove();
        },
      };
    }
    return null;
  };

  const scheduleRestore = (reveal: ToolbarReveal, doc: Document): void => {
    const holdMs = spec.revealHoldMs ?? 250;
    const early = setTimeout(() => {
      if (checkOpen(doc)) reveal.restore();
    }, 500);
    setTimeout(() => {
      clearTimeout(early);
      reveal.restore();
    }, holdMs);
  };

  const triggerClick = (trigger: HTMLElement): void => {
    if (spec.clickMode === 'native') {
      trigger.click();
    } else {
      dispatchSyntheticClick(trigger);
    }
  };

  return {
    open(doc: Document = document): TocOpenOutcome {
      if (spec.isOpen && spec.isOpen(doc)) return 'already-open';
      const trigger = findTrigger(doc);
      if (!trigger) return 'not-found';
      const reveal = revealToolbar(doc);
      triggerClick(trigger);
      if (reveal) scheduleRestore(reveal, doc);
      return 'opened';
    },
    close(doc: Document = document): boolean {
      if (!checkOpen(doc)) return false;
      const trigger = findTrigger(doc);
      if (!trigger) return false;
      if (invokeReactOnClick(trigger)) return true;
      const reveal = revealToolbar(doc);
      triggerClick(trigger);
      if (reveal) scheduleRestore(reveal, doc);
      return true;
    },
    isOpen(doc: Document = document): boolean {
      return checkOpen(doc);
    },
  };
}
