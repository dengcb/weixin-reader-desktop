import { afterEach, describe, expect, it } from 'bun:test';
import { createTocController } from './toc_controller';

afterEach(() => {
  document.body.innerHTML = '';
  document.querySelectorAll('style[data-atreader-toc-reveal], style#plugin-demo-toolbar').forEach(
    el => el.remove(),
  );
});

describe('createTocController 声明式目录控制器', () => {
  it('click 模式：点击触发器，隐藏工具栏时先临时禁用样式再自动恢复', async () => {
    document.body.innerHTML = '<button class="toc-btn">目录</button>';
    const style = document.createElement('style');
    style.id = 'plugin-demo-toolbar';
    style.textContent = '.toc-btn { display: none !important; }';
    document.head.append(style);

    let disabledDuringClick = false;
    document.querySelector('.toc-btn')!.addEventListener('click', () => {
      disabledDuringClick = style.disabled;
    });

    const controller = createTocController({
      mode: 'click',
      siteId: 'demo',
      triggerSelectors: ['.toc-btn'],
      clickMode: 'native',
      revealHoldMs: 40,
    });

    expect(controller.open(document)).toBe('opened');
    expect(disabledDuringClick).toBe(true);
    await Bun.sleep(80);
    expect(style.disabled).toBe(false);
  });

  it('click 模式：支持自定义 isOpen 判定与 autoHiddenToolbar 临时揭示', async () => {
    let opened = false;
    document.body.innerHTML =
      '<div class="site-bar" style="display:none"><button class="site-toc">目录</button></div>';
    document.querySelector('.site-toc')!.addEventListener('click', () => {
      opened = !opened;
    });

    const controller = createTocController({
      mode: 'click',
      siteId: 'auto-bar',
      triggerSelectors: ['.site-toc'],
      isOpen: () => opened,
      toolbarStyleId: null,
      autoHiddenToolbar: {
        selector: '.site-bar',
        revealCss: '.site-bar { display: flex !important; }',
      },
      revealHoldMs: 40,
    });

    expect(controller.open(document)).toBe('opened');
    expect(opened).toBe(true);
    expect(document.querySelector('style[data-atreader-toc-reveal]')).toBeTruthy();
    // 已打开再调 open 返回 already-open，不把目录误关
    expect(controller.open(document)).toBe('already-open');
    expect(opened).toBe(true);
    // close 触发再次点击收起
    expect(controller.close(document)).toBe(true);
    expect(opened).toBe(false);
    await Bun.sleep(80);
    expect(document.querySelector('style[data-atreader-toc-reveal]')).toBeNull();
  });

  it('drawer-css 模式：注入强制显示样式，Escape 与 close() 均可清理', () => {
    document.body.innerHTML =
      '<div class="host"><div class="drawer"><a class="ch">第一章</a></div></div>';
    const controller = createTocController({
      mode: 'drawer-css',
      hostSelector: '.host',
      panelSelector: '.drawer',
      revealCss: '.drawer { display: block !important; }',
    });

    expect(controller.open(document)).toBe('opened');
    expect(controller.isOpen(document)).toBe(true);
    expect(document.querySelector('style[data-atreader-toc-reveal]')).toBeTruthy();

    // 重复打开返回 already-open
    expect(controller.open(document)).toBe('already-open');

    // Escape 自动收起
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    expect(controller.isOpen(document)).toBe(false);
    expect(document.querySelector('style[data-atreader-toc-reveal]')).toBeNull();

    // 重新打开后由 close() 显式收起
    expect(controller.open(document)).toBe('opened');
    expect(controller.close(document)).toBe(true);
    expect(controller.close(document)).toBe(false);
  });

  it('always-open 模式：滚动激活章至视口并返回 already-open', () => {
    document.body.innerHTML = '<nav><a class="active">当前章</a></nav>';
    let scrolled = false;
    const active = document.querySelector<HTMLElement>('nav a.active')!;
    active.scrollIntoView = () => {
      scrolled = true;
    };

    const controller = createTocController({
      mode: 'always-open',
      activeItemSelector: 'nav a.active',
    });
    expect(controller.open(document)).toBe('already-open');
    expect(scrolled).toBe(true);
    expect(controller.close(document)).toBe(false);
  });
});
