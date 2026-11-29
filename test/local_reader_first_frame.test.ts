import { describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { Window } from 'happy-dom';

/**
 * 本地阅读页首帧同步通道契约：主题/纸色/工具栏/导航栏隐藏态必须在首绘前
 * 由内联脚本落定（URL look/tb/nb 参数优先，window.name 兜底），否则进页会
 * 先闪浅色纸或先闪一下已隐藏的工具栏再藏起来。
 */
const html = readFileSync('src/windows/local-reader.html', 'utf8');
const script = html.match(/<script>([\s\S]*?)<\/script>/)?.[1] ?? '';

const boot = (url: string, name = '') => {
  const window = new Window({ url });
  window.name = name;
  // happy-dom 的 Window 无 eval：把脚本注入其 realm 的全局绑定执行。
  new Function('window', 'document', 'location', 'matchMedia', script)(
    window,
    window.document,
    window.location,
    window.matchMedia.bind(window),
  );
  return window;
};

describe('local reader first-frame look channel', () => {
  it('applies dark theme, paper and hidden bars from URL params before paint', () => {
    const window = boot(
      'atreader://localhost/local-reader?book=abc&look=dark.16171a&tb=1&nb=1',
    );
    const body = window.document.body;
    expect(body.dataset.theme).toBe('dark');
    expect(body.classList.contains('toolbar-hidden')).toBe(true);
    expect(body.classList.contains('navbar-hidden')).toBe(true);
    expect(window.document.documentElement.style.background).toBe('#16171a');
    expect(body.style.background).toBe('transparent');
    window.happyDOM.abort();
  });

  it('light theme keeps paper on body and shows bars when flags are 0', () => {
    const window = boot(
      'atreader://localhost/local-reader?book=abc&look=light.f5f1e8&tb=0&nb=0',
    );
    const body = window.document.body;
    expect(body.dataset.theme).toBe('light');
    expect(body.classList.contains('toolbar-hidden')).toBe(false);
    expect(body.classList.contains('navbar-hidden')).toBe(false);
    expect(body.style.background).toBe('#f5f1e8');
    window.happyDOM.abort();
  });

  it('falls back to window.name when URL carries no look (same-origin navs)', () => {
    const window = boot(
      'atreader://localhost/local-reader?book=abc',
      JSON.stringify({ atreaderLook: { theme: 'dark', paper: '#16171a', tb: true, nb: false } }),
    );
    const body = window.document.body;
    expect(body.dataset.theme).toBe('dark');
    expect(body.classList.contains('toolbar-hidden')).toBe(true);
    expect(body.classList.contains('navbar-hidden')).toBe(false);
    window.happyDOM.abort();
  });

  it('ignores malformed look and stale flags are stripped by the shell helper', () => {
    const window = boot('atreader://localhost/local-reader?book=abc&look=bogus&tb=1');
    // look 非法时主题跟随系统（happy-dom 默认 light），但 tb 仍生效。
    expect(window.document.body.classList.contains('toolbar-hidden')).toBe(true);
    expect(['light', 'dark']).toContain(window.document.body.dataset.theme);
    window.happyDOM.abort();
  });
});