/// 书级阅读进度：按 section 篇幅加权（EPUB=zip 条目字节、MOBI=记录长度、
/// TXT/PDF=字符数，loader/foliate 各自填好 section.size），替代旧的
/// 「章节序号/总章数」计数法——章节长短不均时计数法严重偏离真实阅读进度
/// （2026-11-09 用户实证：翻几页即显示 10%+）。size 缺失/非正数的 section
/// 退回等权 1，退化后仍单调、有界。
export const computeBookFraction = (
  sections: ReadonlyArray<{ size?: number }>,
  index: number,
  fraction: number,
): number => {
  const count = sections.length;
  if (!count) return 0;
  const safeIndex = Math.min(Math.max(0, Math.trunc(index)), count - 1);
  const weightAt = (i: number): number => {
    const size = sections[i]?.size;
    return Number.isFinite(size) && (size as number) > 0 ? (size as number) : 1;
  };
  const clampedFraction = Math.min(1, Math.max(0, fraction));
  let before = 0;
  let total = 0;
  for (let i = 0; i < count; i++) {
    const weight = weightAt(i);
    if (i < safeIndex) before += weight;
    total += weight;
  }
  if (total <= 0) return 0;
  return Math.min(1, Math.max(0, (before + clampedFraction * weightAt(safeIndex)) / total));
};

/** computeBookFraction 的逆运算：全书进度落在哪个 section 的什么位置。 */
export const locateBookFraction = (
  sections: ReadonlyArray<{ size?: number }>,
  bookFraction: number,
): { index: number; fraction: number } => {
  if (!sections.length) return { index: 0, fraction: 0 };
  const weights = sections.map(({ size }) => (Number.isFinite(size) && size! > 0 ? size! : 1));
  let remaining = Math.min(1, Math.max(0, bookFraction)) * weights.reduce((a, b) => a + b, 0);
  for (let index = 0; index < weights.length; index++) {
    const weight = weights[index]!;
    if (remaining < weight || index === weights.length - 1) {
      return { index, fraction: Math.min(1, remaining / weight) };
    }
    remaining -= weight;
  }
  return { index: 0, fraction: 0 };
};

/**
 * 章节内当前页 / 总页数计算。
 *
 * foliate-js 分页器（paginator.js）在章节首尾各保留 1 个回弹缓冲页：
 * - `page === 0` 为左缓冲，`page === pages - 1` 为右缓冲；
 * - 真实正文页数为 `pages - 2`，正文页码即 1 基的 `page`（`1 .. pages - 2`）。
 * 滚动模式或无分页器字段时按 `detailSize` 与 `fraction` 估算。
 */
export const computeChapterPageProgress = (
  spreadPage: number | undefined,
  spreadPages: number | undefined,
  detailSize: number | undefined,
  fraction: number,
): { currentPage: number; totalPages: number } => {
  if (!detailSize || detailSize <= 0) {
    return { currentPage: 1, totalPages: 1 };
  }
  if (
    typeof spreadPage === 'number'
    && Number.isFinite(spreadPage)
    && typeof spreadPages === 'number'
    && Number.isFinite(spreadPages)
    && spreadPages > 2
  ) {
    const totalPages = Math.max(1, Math.trunc(spreadPages) - 2);
    const currentPage = Math.max(1, Math.min(totalPages, Math.trunc(spreadPage)));
    return { currentPage, totalPages };
  }
  const clampedFraction = Math.min(1, Math.max(0, Number.isFinite(fraction) ? fraction : 0));
  const totalPages = Math.max(1, Math.round(1 / detailSize));
  const currentPage = Math.max(1, Math.min(totalPages, Math.floor(clampedFraction / detailSize) + 1));
  return { currentPage, totalPages };
};
