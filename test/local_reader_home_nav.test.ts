import { afterEach, describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const readerHtml = readFileSync(
  join(import.meta.dir, '..', 'src', 'windows', 'local-reader.html'),
  'utf8',
);
const readerCss = readFileSync(
  join(import.meta.dir, '..', 'src', 'windows', 'local-reader.css'),
  'utf8',
);
const readerTs = readFileSync(
  join(import.meta.dir, '..', 'src', 'local-reader', 'index.ts'),
  'utf8',
);
const shelfHtml = readFileSync(
  join(import.meta.dir, '..', 'src', 'windows', 'local-shelf.html'),
  'utf8',
);

const trackedListeners: Array<{
  target: EventTarget;
  type: string;
  listener: EventListenerOrEventListenerObject;
  options?: boolean | AddEventListenerOptions;
}> = [];

function mountShelfPage(options: {
  url: string;
  onInvoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
  eventHandlers: Map<string, (event: { payload?: unknown }) => void>;
}) {
  history.replaceState({}, '', options.url);
  const bodyMatch = shelfHtml.match(/<body>([\s\S]*)<\/body>/);
  if (!bodyMatch) throw new Error('local-shelf.html missing body');
  const scriptBodies = [...bodyMatch[1].matchAll(/<script>([\s\S]*?)<\/script>/g)].map(m => m[1]);
  const markup = bodyMatch[1]
    .replace(/<script>[\s\S]*?<\/script>/g, '')
    .replace(/<script src="[^"]+"><\/script>/g, '');
  document.body.innerHTML = markup;

  const origDocAdd = document.addEventListener.bind(document);
  const origWinAdd = window.addEventListener.bind(window);
  document.addEventListener = ((type: string, listener: EventListenerOrEventListenerObject, opts?: boolean | AddEventListenerOptions) => {
    trackedListeners.push({ target: document, type, listener, options: opts });
    return origDocAdd(type, listener, opts);
  }) as typeof document.addEventListener;
  window.addEventListener = ((type: string, listener: EventListenerOrEventListenerObject, opts?: boolean | AddEventListenerOptions) => {
    trackedListeners.push({ target: window, type, listener, options: opts });
    return origWinAdd(type, listener, opts);
  }) as typeof window.addEventListener;

  (window as unknown as Record<string, unknown>).__TAURI__ = {
    core: { invoke: options.onInvoke },
    event: {
      listen: async (name: string, handler: (event: { payload?: unknown }) => void) => {
        options.eventHandlers.set(name, handler);
        return () => options.eventHandlers.delete(name);
      },
    },
  };

  try {
    for (const script of scriptBodies) {
      new Function('HTMLInputElement', script)(window.HTMLInputElement);
    }
  } finally {
    document.addEventListener = origDocAdd;
    window.addEventListener = origWinAdd;
  }
}

afterEach(() => {
  while (trackedListeners.length > 0) {
    const item = trackedListeners.pop()!;
    item.target.removeEventListener(item.type, item.listener, item.options);
  }
  document.body.innerHTML = '';
  delete (window as unknown as Record<string, unknown>).__TAURI__;
  history.replaceState({}, '', '/');
});

describe('本地阅读正文顶栏「首页」入口', () => {
  it('在顶栏书名之前放置指向 /local-shelf 的语义「首页」链接', () => {
    const bodyMatch = readerHtml.match(/<body[^>]*>([\s\S]*)<\/body>/);
    document.body.innerHTML = bodyMatch![1].replace(/<script[\s\S]*?<\/script>/g, '');

    const navbar = document.getElementById('localNavbar')!;
    const children = Array.from(navbar.children);
    const home = document.getElementById('homeLink') as HTMLAnchorElement;
    const book = document.getElementById('bookTitle')!;
    const chapter = document.getElementById('chapterTitle')!;

    expect(home.tagName).toBe('A');
    expect(home.textContent?.trim()).toBe('首页');
    expect(home.getAttribute('href')).toBe('/local-shelf');
    expect(children.indexOf(home)).toBeLessThan(children.indexOf(book));
    expect(children.indexOf(book)).toBeLessThan(children.indexOf(chapter));
    expect(navbar.querySelector('.nav-rule-home')).not.toBeNull();
    expect(navbar.querySelector('.nav-rule-chapter')).not.toBeNull();
  });

  it('CSS 取消顶栏拖拽区对「首页」点击的拦截，保留焦点环与窄屏可见性', () => {
    expect(readerCss).toMatch(/\.nav-home\s*\{[\s\S]*?-webkit-app-region:\s*no-drag;/);
    expect(readerCss).toContain('.nav-home:focus-visible');
    expect(readerCss).toContain('.nav-chapter, .nav-rule-chapter { display: none; }');
  });

  it('点击「首页」复用 goToShelf 保存当前进度再跳转书架，且不吞掉聚焦回车', () => {
    expect(readerTs).toContain("document.getElementById('homeLink')?.addEventListener('click'");
    expect(readerTs).toContain('await this.persistProgressNow();');
    expect(readerTs).toContain("target.closest?.('#homeLink')");
  });
});

describe('本地书架页多本批量导入刷新与提示', () => {
  it('收到 local-books-updated 事件后原地重新拉取书目并展示已导入提示', async () => {
    let fetchCount = 0;
    const handlers = new Map<string, (event: { payload?: unknown }) => void>();
    mountShelfPage({
      url: '/local-shelf',
      eventHandlers: handlers,
      onInvoke: async (cmd) => {
        if (cmd === 'get_local_books') {
          fetchCount += 1;
          return fetchCount === 1
            ? []
            : [
                { bookId: 'a'.repeat(64), title: '第一本', format: 'txt', lastOpenedAt: 2 },
                { bookId: 'b'.repeat(64), title: '第二本', format: 'epub', lastOpenedAt: 1 },
              ];
        }
        if (cmd === 'has_online_sources') return true;
        return null;
      },
    });
    for (let i = 0; i < 6; i += 1) await Promise.resolve();
    expect(fetchCount).toBe(1);

    handlers.get('local-books-updated')?.({ payload: { imported: 2, failed: 0 } });
    for (let i = 0; i < 6; i += 1) await Promise.resolve();

    expect(fetchCount).toBe(2);
    expect(document.querySelectorAll('#shelf .book')).toHaveLength(2);
    expect(document.getElementById('shelf-hint')?.textContent).toBe('已导入 2 本图书');
  });

  it('带 ?imported=N 切入本地书架时展示已导入提示并清理 query 避免刷新重弹', async () => {
    const handlers = new Map<string, (event: { payload?: unknown }) => void>();
    mountShelfPage({
      url: '/local-shelf?imported=4',
      eventHandlers: handlers,
      onInvoke: async (cmd) => {
        if (cmd === 'get_local_books') return [];
        if (cmd === 'has_online_sources') return true;
        return null;
      },
    });
    for (let i = 0; i < 6; i += 1) await Promise.resolve();

    expect(document.getElementById('shelf-hint')?.textContent).toBe('已导入 4 本图书');
    expect(location.search).toBe('');
  });
});
