import { describe, expect, it } from 'bun:test';
import { assertWebkitCompatible } from '../webkit-guard';

describe('webkit-guard 共享兼容守卫', () => {
  it('放行符合 Safari 15.x 基线的经典脚本与 ESM 脚本', () => {
    expect(() =>
      assertWebkitCompatible('classic.js', 'const x = [1, 2, 3]; console.log(x.slice(-1));'),
    ).not.toThrow();

    expect(() =>
      assertWebkitCompatible(
        'plugin.js',
        'export default class Demo { run() { return /^\\/(?!admin)/.test("/read"); } }',
        { allowModuleSyntax: true },
      ),
    ).not.toThrow();
  });

  it('拦截正向/负向 lookbehind 正则与非 ASCII 命名捕获组', () => {
    const posLookbehind = `const r = /(${'?' + '<='}foo)bar/;`;
    const negLookbehind = `const r = /(${'?' + '<!'}foo)bar/;`;
    const nonAsciiGroup = `const r = /(${'?' + '<'}章>\\d+)/;`;
    expect(() => assertWebkitCompatible('a.js', posLookbehind)).toThrow(/lookbehind/);
    expect(() => assertWebkitCompatible('b.js', negLookbehind)).toThrow(/lookbehind/);
    expect(() => assertWebkitCompatible('c.js', nonAsciiGroup)).toThrow(/lookbehind/);
  });

  it('拦截 Safari 17.4+ 才引入的高版本标准 API', () => {
    expect(() =>
      assertWebkitCompatible('plugin.js', 'const items = Object.groupBy([], x => x);', {
        allowModuleSyntax: true,
      }),
    ).toThrow(/Object\.groupBy/);

    expect(() =>
      assertWebkitCompatible('plugin.js', 'const p = Promise.withResolvers();', {
        allowModuleSyntax: true,
      }),
    ).toThrow(/withResolvers/);
  });

  it('默认经典脚本模式拦截顶层 import/export，allowModuleSyntax 允许 ESM 导出', () => {
    expect(() => assertWebkitCompatible('inject.js', 'export default 1;')).toThrow(
      /经典脚本上下文/,
    );
    expect(() => assertWebkitCompatible('inject.js', 'export { foo };')).toThrow(
      /经典脚本上下文/,
    );
    expect(() =>
      assertWebkitCompatible('plugin.js', 'export default 1;', { allowModuleSyntax: true }),
    ).not.toThrow();
  });
});
