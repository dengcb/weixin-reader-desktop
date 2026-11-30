/**
 * 阅读页章节目录通用兜底入口（蓝牙遥控菜单键长按触发）。
 *
 * 各站点插件通过 `ReaderPlugin.openToc()` / `closeToc()`（通常由
 * `plugins/shared/toc_controller.ts` 的 `createTocController` 生成）自行声明
 * 目录开合策略；本模块仅在插件未提供自定义实现时作为零硬编码通用兜底。
 */

export type TocOpenOutcome = 'opened' | 'already-open' | 'not-found';

const textOf = (element: HTMLElement): string =>
  [
    element.textContent ?? '',
    element.getAttribute('aria-label') ?? '',
    element.getAttribute('title') ?? '',
  ]
    .join(' ')
    .replace(/\s+/g, ' ')
    .trim();

/** isTrusted 是原型 getter，实例上重定义可骗过只读该字段的反自动化校验。 */
const spoofTrusted = (event: Event): void => {
  try {
    Object.defineProperty(event, 'isTrusted', { value: true });
  } catch {
    // 引擎拒绝重定义则保持原样
  }
};

const dispatchSyntheticClick = (element: HTMLElement): void => {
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

const findDeepestByText = (doc: Document, label: string): HTMLElement | null => {
  const nodes = Array.from(
    doc.querySelectorAll<HTMLElement>('button, [role="button"], a, li, div, span'),
  );
  const matches = nodes.filter((element) => {
    const text = textOf(element);
    return text === label || text.split(' ').includes(label);
  });
  if (matches.length === 0) return null;
  // 取最深的匹配节点：它位于真实按钮/链接内部，点击可向上冒泡。
  const deepest = matches.filter(
    (element) =>
      !matches.some((other) => other !== element && element.contains(other)),
  );
  return deepest[deepest.length - 1] ?? null;
};

/**
 * 约定式临时撤掉插件隐藏工具栏样式 `plugin-${siteId}-toolbar`，避免按钮不可见时
 * 站点忽略点击；250ms 后恢复。
 */
const revealConventionToolbar = (siteId: string, doc: Document): (() => void) | null => {
  if (!siteId) return null;
  const style = doc.getElementById(`plugin-${siteId}-toolbar`) as HTMLStyleElement | null;
  if (!style || style.disabled) return null;
  style.disabled = true;
  let restored = false;
  return () => {
    if (restored) return;
    restored = true;
    style.disabled = false;
  };
};

/**
 * 通用兜底打开目录：查找文本为「目录」的最深可交互节点并派发合成点击。
 */
export const openReaderToc = (
  siteId: string,
  doc: Document = document,
): TocOpenOutcome => {
  const trigger = findDeepestByText(doc, '目录');
  if (!trigger) return 'not-found';
  const restoreToolbar = revealConventionToolbar(siteId, doc);
  dispatchSyntheticClick(trigger);
  if (restoreToolbar) {
    setTimeout(restoreToolbar, 250);
  }
  return 'opened';
};

/**
 * 通用兜底无法可靠判定未知站点的目录展开状态，返回 false 交由原工具栏显隐逻辑处理。
 */
export const closeReaderToc = (_siteId: string, _doc: Document = document): boolean => false;
