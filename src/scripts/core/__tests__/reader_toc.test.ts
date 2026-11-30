import { afterEach, describe, expect, it } from 'bun:test';
import { openToc, closeToc, isCatalogTitleMatch } from '../../../../plugins/weread/toc';
import { FanqiePlugin } from '../../../../plugins/fanqie';
import { QidianPlugin } from '../../../../plugins/qidian';
import { QimaoPlugin } from '../../../../plugins/qimao';
import { IreaderPlugin } from '../../../../plugins/ireader';
import { DedaoPlugin } from '../../../../plugins/dedao';
import { DuokanPlugin } from '../../../../plugins/duokan';
import { ZreadPlugin } from '../../../../plugins/zread';
import { closeReaderToc, openReaderToc } from '../reader_toc';

const mount = (html: string): void => {
  document.body.innerHTML = html;
};

afterEach(() => {
  document.body.innerHTML = '';
  document
    .querySelectorAll('style[data-atreader-toc-reveal], style[id^="plugin-"][id$="-toolbar"]')
    .forEach((style) => style.remove());
});

describe('核心通用兜底 openReaderToc / closeReaderToc', () => {
  it('按文本兜底取最深节点，避免点到包裹整页的容器', () => {
    mount('<div class="page"><div class="wrap">目录</div></div>');
    const target = document.querySelector<HTMLElement>('.wrap')!;
    let clicked = 0;
    target.addEventListener('click', () => {
      clicked += 1;
    });
    expect(openReaderToc('unknown-site')).toBe('opened');
    expect(clicked).toBe(1);
  });

  it('存在约定式 plugin-${siteId}-toolbar 隐藏样式时先临时禁用再恢复', async () => {
    mount('<button title="目录">目录</button>');
    const style = document.createElement('style');
    style.id = 'plugin-custom-site-toolbar';
    style.textContent = 'button { display: none !important; }';
    document.head.append(style);

    let disabledDuringClick = false;
    document.querySelector('button')!.addEventListener('click', () => {
      disabledDuringClick = style.disabled;
    });

    expect(openReaderToc('custom-site')).toBe('opened');
    expect(disabledDuringClick).toBe(true);
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(style.disabled).toBe(false);
  });

  it('找不到入口时返回 not-found，closeReaderToc 兜底保守返回 false', () => {
    mount('<div>正文</div>');
    expect(openReaderToc('unknown-site')).toBe('not-found');
    expect(closeReaderToc('unknown-site')).toBe(false);
  });
});

describe('各外部插件声明式目录控制器（openToc / closeToc）', () => {
  it('微信读书：点击链被无视，直接 CSS 强制目录面板（含遮罩）', () => {
    mount(
      '<div class="readerControls"><button class="readerControls_item catalog" title="目录"></button></div><div class="readerCatalog" style="display:none"></div>',
    );
    expect(openToc()).toBe('opened');
    const style = Array.from(
      document.querySelectorAll<HTMLStyleElement>('style[data-atreader-toc-reveal]'),
    ).find((candidate) => candidate.textContent?.includes('.readerCatalog'));
    expect(style).toBeTruthy();
    expect(document.querySelector('[data-atreader-toc-overlay]')).toBeTruthy();
    expect(closeToc()).toBe(true);
    expect(document.querySelector('[data-atreader-toc-overlay]')).toBeFalsy();
  });

  it('微信读书：直接调用 React onClick 处理器（无样式注入）', () => {
    document.body.innerHTML = '<div class="readerCatalog" style="display:none"></div>';
    const button = document.createElement('button');
    button.className = 'readerControls_item catalog';
    let clicked = 0;
    (button as unknown as Record<string, unknown>).__reactProps$test = {
      onClick: () => {
        clicked += 1;
      },
    };
    document.body.append(button);
    expect(openToc()).toBe('opened');
    expect(clicked).toBe(1);
    expect(document.querySelector('style[data-atreader-toc-reveal]')).toBeFalsy();
    button.remove();
  });

  it('微信读书：强制显示的站点清理注入样式收起目录', async () => {
    mount(
      '<div class="readerControls"><button class="readerControls_item catalog" title="目录"></button></div><div class="readerCatalog" style="display:none"></div>',
    );
    expect(openToc()).toBe('opened');
    await new Promise((resolve) => setTimeout(resolve, 800));
    expect(document.querySelector('style[data-atreader-toc-reveal]')).toBeTruthy();
    expect(closeToc()).toBe(true);
    expect(document.querySelector('style[data-atreader-toc-reveal]')).toBeFalsy();
    expect(closeToc()).toBe(false);
  });

  it('微信读书：目录项标题匹配带章号前缀与空白差异', () => {
    expect(isCatalogTitleMatch('第1397章 古殿', '古殿')).toBe(true);
    expect(isCatalogTitleMatch('第1397章　古殿', '古殿')).toBe(true);
    expect(isCatalogTitleMatch('扉页', '扉页')).toBe(true);
    expect(isCatalogTitleMatch('第1397章 古殿', '古殿深处')).toBe(false);
    expect(isCatalogTitleMatch('', '古殿')).toBe(false);
  });

  it('番茄：从章节菜单图标找到工具栏条目', () => {
    mount('<div class="reader-toolbar-item"><svg class="muyeicon-icon-chapter-menu"></svg><div>目录</div></div>');
    const plugin = new FanqiePlugin();
    let clicked = 0;
    document.querySelector('.reader-toolbar-item')!.addEventListener('click', () => {
      clicked += 1;
    });
    expect(plugin.openToc()).toBe('opened');
    expect(clicked).toBe(1);
  });

  it('起点：点击 #r-menu 内的目录项', () => {
    mount('<div id="r-menu"><button type="button">目录</button></div>');
    const plugin = new QidianPlugin();
    let clicked = 0;
    document.querySelector('#r-menu button')!.addEventListener('click', () => {
      clicked += 1;
    });
    expect(plugin.openToc()).toBe('opened');
    expect(clicked).toBe(1);
  });

  it('七猫：强制显示 catalog 抽屉并在 closeToc 时清理抽屉样式', () => {
    mount(
      '<ul class="qm-fixed-right"><li class="qm-fixed-right-item click catalog"><a class="qm-fixed-right-link"><span class="s-tit">目录</span></a><div class="qm-fixed-right-extend"><div class="qm-fixed-right-extend-con catalog"></div></div></li></ul>',
    );
    const plugin = new QimaoPlugin();
    expect(plugin.openToc()).toBe('opened');
    const style = Array.from(
      document.querySelectorAll<HTMLStyleElement>('style[data-atreader-toc-reveal]'),
    ).find((candidate) => candidate.textContent?.includes('.qm-fixed-right-extend'));
    expect(style).toBeTruthy();

    expect(plugin.closeToc()).toBe(true);
    expect(document.querySelector('style[data-atreader-toc-reveal]')).toBeFalsy();
  });

  it('掌阅：点击插件工具栏目录键，抽屉已展开时不重复点击', () => {
    const plugin = new IreaderPlugin();
    mount('<div class="atreader-ireader-toolbar"><button data-role="catalog">目录</button></div>');
    let clicked = 0;
    document.querySelector('button[data-role="catalog"]')!.addEventListener('click', () => {
      clicked += 1;
    });
    expect(plugin.openToc()).toBe('opened');
    expect(clicked).toBe(1);

    mount(
      '<div class="directory-wrapper" style="opacity:1"></div><div class="atreader-ireader-toolbar"><button data-role="catalog">目录</button></div>',
    );
    let secondClick = 0;
    document.querySelector('button[data-role="catalog"]')!.addEventListener('click', () => {
      secondClick += 1;
    });
    expect(plugin.openToc()).toBe('already-open');
    expect(secondClick).toBe(0);
  });

  it('得到：优先点击右侧工具栏的目录按钮', () => {
    mount(
      '<div class="iget-reader-toolbar"><div class="right-button-group"><button class="reader-tool-button right-button-group-first-button"><span>目录</span></button></div></div>',
    );
    const plugin = new DedaoPlugin();
    let clicked = 0;
    document.querySelector('.right-button-group-first-button')!.addEventListener('click', () => {
      clicked += 1;
    });
    expect(plugin.openToc()).toBe('opened');
    expect(clicked).toBe(1);
  });

  it('多看：点击控制栏的 j-toc 按钮，隐藏工具栏时先临时揭示再恢复', async () => {
    mount('<div class="j-md-ctrl"><ul class="btn"><li><span class="j-toc"></span></li></ul></div>');
    const style = document.createElement('style');
    style.id = 'plugin-duokan-toolbar';
    style.textContent = '.m-reader .rd_cntrl { display: none !important; }';
    document.head.append(style);

    const plugin = new DuokanPlugin();
    let disabledDuringClick = false;
    document.querySelector('.j-toc')!.addEventListener('click', () => {
      disabledDuringClick = style.disabled;
    });
    expect(plugin.openToc()).toBe('opened');
    expect(disabledDuringClick).toBe(true);
    await new Promise((resolve) => setTimeout(resolve, 350));
    expect(style.disabled).toBe(false);

    mount('<div>正文</div>');
    expect(plugin.openToc()).toBe('not-found');
  });

  it('zread：目录树常驻，视为已打开', () => {
    mount('<aside><a href="/a/b/c">章节</a></aside>');
    const plugin = new ZreadPlugin();
    expect(plugin.openToc()).toBe('already-open');
    expect(plugin.closeToc()).toBe(false);
  });
});
