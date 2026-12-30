import { describe, expect, it } from 'bun:test';
import { computeBookFraction, computeChapterPageProgress, locateBookFraction } from './progress';

describe('书级进度按篇幅加权', () => {
  it('等篇幅时与章节计数法一致', () => {
    const sections = [{ size: 100 }, { size: 100 }, { size: 100 }, { size: 100 }];
    expect(computeBookFraction(sections, 1, 0.5)).toBeCloseTo(0.375);
    expect(computeBookFraction(sections, 0, 0)).toBe(0);
  });

  it('短章在前不再虚高：进入正文章时进度贴近真实篇幅', () => {
    // 前言 5%、正文 95%：进入正文章开头 ≈ 5%，而非计数法的 1/10
    const sections = [{ size: 5 }, { size: 95 }];
    expect(computeBookFraction(sections, 1, 0)).toBeCloseTo(0.05);
    expect(computeBookFraction(sections, 1, 0.5)).toBeCloseTo(0.525);
  });

  it('size 缺失或非正数的 section 退回等权', () => {
    const sections = [{ size: 0 }, {}, { size: -3 }, { size: 40 }];
    // 退化权重 [1,1,1,40]：index 2 fraction 1 → (2 + 1)/43
    expect(computeBookFraction(sections, 2, 1)).toBeCloseTo(3 / 43);
  });

  it('越界索引与超范围 fraction 被钳制', () => {
    const sections = [{ size: 1 }, { size: 3 }];
    expect(computeBookFraction(sections, 9, 0)).toBeCloseTo(0.25);
    expect(computeBookFraction(sections, 9, 1)).toBe(1);
    expect(computeBookFraction(sections, 0, 5)).toBeCloseTo(0.25);
    expect(computeBookFraction(sections, -3, 0.5)).toBeCloseTo(0.125);
  });

  it('空书返回 0', () => {
    expect(computeBookFraction([], 0, 0.5)).toBe(0);
  });
});

describe('章节内页码计数对齐 foliate 分页器首尾缓冲', () => {
  it('单页章（pages=3，含首尾各 1 缓冲页）首屏显示 1 / 1 而非 2 / 2', () => {
    expect(computeChapterPageProgress(1, 3, 1, 0)).toEqual({ currentPage: 1, totalPages: 1 });
  });

  it('多页章（pages=5，3 页正文）按 1/3、2/3、3/3 从第 1 页递增', () => {
    expect(computeChapterPageProgress(1, 5, 1 / 3, 0)).toEqual({ currentPage: 1, totalPages: 3 });
    expect(computeChapterPageProgress(2, 5, 1 / 3, 0.5)).toEqual({ currentPage: 2, totalPages: 3 });
    expect(computeChapterPageProgress(3, 5, 1 / 3, 1)).toEqual({ currentPage: 3, totalPages: 3 });
  });

  it('经过首尾回弹缓冲页（page=0 或 page=pages-1）时钳制到有效正文范围', () => {
    expect(computeChapterPageProgress(0, 5, 1 / 3, 0)).toEqual({ currentPage: 1, totalPages: 3 });
    expect(computeChapterPageProgress(4, 5, 1 / 3, 1)).toEqual({ currentPage: 3, totalPages: 3 });
  });

  it('无分页器 page/pages 或非正 detailSize 时安全回退', () => {
    expect(computeChapterPageProgress(undefined, undefined, 0.25, 0)).toEqual({ currentPage: 1, totalPages: 4 });
    expect(computeChapterPageProgress(undefined, undefined, 0.25, 0.5)).toEqual({ currentPage: 3, totalPages: 4 });
    expect(computeChapterPageProgress(1, 5, 0, 0)).toEqual({ currentPage: 1, totalPages: 1 });
  });
});

describe('按全书进度反查位置', () => {
  it('与 computeBookFraction 互逆，且不越界', () => {
    const sections = [{ size: 10 }, { size: 30 }, { size: 60 }];
    for (const [index, fraction] of [[0, 0.5], [1, 0.25], [2, 0.9]] as const) {
      const located = locateBookFraction(sections, computeBookFraction(sections, index, fraction));
      expect(located.index).toBe(index);
      expect(located.fraction).toBeCloseTo(fraction);
    }
    expect(locateBookFraction(sections, 1)).toEqual({ index: 2, fraction: 1 });
    expect(locateBookFraction([], 0.5)).toEqual({ index: 0, fraction: 0 });
  });
});
