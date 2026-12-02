import type { GlobalSettings } from './settings_store';

export interface ShortcutCatalogItem {
  id: string;
  label: string;
  defaultToken: string;
  currentToken: string;
}

export interface ShortcutCatalog {
  customizable: ShortcutCatalogItem[];
  reserved: { code: string; label: string }[];
}

/** 物理键码 → 展示 glyph（设置页 kbd 与捕获浮层共用）。 */
export const tokenGlyph = (token: string): string => {
  if (/^Key[A-Z]$/.test(token)) return token.slice(3);
  if (/^Digit[0-9]$/.test(token)) return token.slice(5);
  const named: Record<string, string> = {
    Backquote: '`', Quote: "'", Semicolon: ';', Comma: ',', Period: '.', Slash: '/',
    Backslash: '\\', BracketLeft: '[', BracketRight: ']', Minus: '-', Equal: '=',
    Space: 'Space', Escape: 'Esc', Enter: 'Enter', Tab: 'Tab', Backspace: 'Backspace',
    Delete: 'Delete', Insert: 'Insert', Home: 'Home', End: 'End',
    PageUp: 'PageUp', PageDown: 'PageDown',
    ArrowLeft: '←', ArrowRight: '→', ArrowUp: '↑', ArrowDown: '↓',
  };
  if (named[token]) return named[token];
  if (/^F[0-9]{1,2}$/.test(token)) return token;
  if (/^Numpad/.test(token)) return token.replace('Numpad', 'Num');
  return token;
};

export const resolveShortcutTokens = (
  global: GlobalSettings | undefined,
  catalog: ShortcutCatalog | null,
): Record<string, string> => {
  const tokens: Record<string, string> = {};
  for (const item of catalog?.customizable ?? []) {
    const custom = global?.shortcutKeys?.[item.id];
    tokens[item.id] = typeof custom === 'string' && custom ? custom : item.defaultToken;
  }
  return tokens;
};

/** Windows 前端 keydown 映射：物理键码 → 菜单动作。
 *  stealth 由全局热键覆盖（入表会双触发）；show_bookstore_switcher 归壳层原生
 *  快捷键，页面不得持有唤起命令（AGENTS.md 硬规则 12），两者均不入表。 */
export const buildCodeActionMap = (
  tokens: Record<string, string>,
  opts: { includeNavbar?: boolean } = {},
): Record<string, string> => {
  const map: Record<string, string> = {};
  for (const [id, token] of Object.entries(tokens)) {
    if (id === 'stealth' || id === 'show_bookstore_switcher') continue;
    if (id === 'hide_navbar' && opts.includeNavbar === false) continue;
    map[token] = id;
  }
  return map;
};