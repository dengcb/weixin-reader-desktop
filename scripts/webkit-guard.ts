/**
 * 共享 WebKit 兼容守卫（详见 docs/WEBKIT_COMPATIBILITY.md）。
 *
 * 供 inject.js、local_reader.js、local_page_overlay.js 与外部插件 plugin.js
 * 统一复用，以 Safari 15.x 为最低解析基线：
 * 1. 禁止 lookbehind 正则（(?<= / (?<!)）与非 ASCII 命名组——Safari < 16.4
 *    解析阶段即抛 SyntaxError 导致整页脚本死亡。
 * 2. 禁止 Safari 17.4+ / 16+ 新增但旧 WebKit 缺失的高风险标准 API。
 * 3. 经典脚本上下文（allowModuleSyntax=false，默认开启）禁止顶层 import/export。
 */

export interface WebkitGuardOptions {
  /** 是否允许顶层 ES Module import/export（仅外部插件动态 import 包开启） */
  allowModuleSyntax?: boolean;
}

export const FORBIDDEN_WEBKIT_APIS = [
  'Object.groupBy',
  'Map.groupBy',
  'withResolvers',
  'AbortSignal.any',
  'Promise.try',
  'RegExp.escape',
  'Array.fromAsync',
  '.toSorted(',
  '.toReversed(',
  '.toSpliced(',
] as const;

export const assertWebkitCompatible = (
  label: string,
  code: string,
  options: WebkitGuardOptions = {},
): void => {
  // (?< 后非 ASCII 字母涵盖 lookbehind 与非 ASCII 命名组；
  // 字符串字面量误报时用 '\\(\\?<' 拼接规避，切勿关闭守卫。
  if (/\(\?<(?![A-Za-z])/.test(code)) {
    throw new Error(
      `${label} 含旧 WebKit（Safari < 16.4）无法解析的正则语法（lookbehind 或非 ASCII 命名组），已中止。详见 docs/WEBKIT_COMPATIBILITY.md`,
    );
  }

  for (const api of FORBIDDEN_WEBKIT_APIS) {
    if (code.includes(api)) {
      throw new Error(
        `${label} 含旧 WebKit 缺失的 API：${api}（Safari 17.4+ / 16+），已中止。详见 docs/WEBKIT_COMPATIBILITY.md 禁用清单`,
      );
    }
  }

  // 经典脚本上下文（初始化脚本 / IIFE）：任何顶层 export/import 都是语法错误（dev.6 事故根因）。
  if (
    !options.allowModuleSyntax
    && /(?:^|[;\n])\s*(?:export\s*(?:[{*]|(?:default|const|let|var|function|class)\b)|import\s*[({'"*])/.test(
      code,
    )
  ) {
    throw new Error(
      `${label} 含顶层 import/export 语句——初始化脚本属于经典脚本上下文，模块语法会导致整个注入解析失败。`,
    );
  }
};
