import { describe, expect, it } from 'bun:test';

const root = new URL('../', import.meta.url);
const readText = (path: string) => Bun.file(new URL(path, root)).text();
const readJson = <T>(path: string) => Bun.file(new URL(path, root)).json() as Promise<T>;

type PermissionEntry = string | {
  identifier: string;
  allow?: Array<Record<string, unknown>>;
};

type Capability = {
  identifier: string;
  windows: string[];
  remote?: { urls?: string[] };
  permissions: PermissionEntry[];
};

const permissionIdentifier = (permission: PermissionEntry): string =>
  typeof permission === 'string' ? permission : permission.identifier;

describe('Tauri application contracts', () => {
  it('keeps updater artifacts, the signed CDN endpoint and the runtime updater plugin wired', async () => {
    const [config, github, source] = await Promise.all([
      readJson<{
        plugins: { updater: { endpoints: string[]; pubkey: string } };
        bundle: { createUpdaterArtifacts: boolean; resources: Record<string, string> };
      }>('src-tauri/tauri.conf.json'),
      readJson<{
        plugins: { distribution: { channel: string } };
        bundle: { createUpdaterArtifacts: boolean; resources: Record<string, string> };
      }>('src-tauri/tauri.github.conf.json'),
      readText('src-tauri/src/lib.rs'),
    ]);

    expect(config.bundle.createUpdaterArtifacts).toBe(false);
    expect(Object.keys(config.bundle.resources)).not.toContain('../plugins/weread.atrd');
    expect(github.plugins.distribution.channel).toBe('github');
    expect(github.bundle.createUpdaterArtifacts).toBe(true);
    expect(github.bundle.resources['../plugins/weread.atrd']).toBe('preinstalled/reader.atrd');
    expect(config.plugins.updater.pubkey.length).toBeGreaterThan(40);
    expect(config.plugins.updater.endpoints).toEqual([
      'https://cdn.dengcb.net/reader/latest.json',
    ]);
    expect(source).toContain('.plugin(tauri_plugin_updater::Builder::default().build())');
    expect(source).toContain('update::init(app.handle())');
  });

  it('registers global window-state persistence and the bounded log rotation policy', async () => {
    const source = await readText('src-tauri/src/lib.rs');

    expect(source).toContain('tauri_plugin_window_state::Builder::default()');
    // 设置窗口尺寸由 menu.rs 的 inner_size 唯一决定；应用自有的浮层/过场窗口
    // 几何每次按主窗算出——都排除在持久化之外
    expect(source).toContain('"settings",');
    expect(source).toContain('"startup",');
    expect(source).toContain('bookstore_switcher_window::LABEL,');
    expect(source).not.toContain('tauri_plugin_window_state::StateFlags::VISIBLE');
    expect(source).toContain('.max_file_size(2 * 1024 * 1024)');
    expect(source).toContain('RotationStrategy::KeepSome(2)');
  });

  it('registers .atrd as an owned plugin package type', async () => {
    const [config, infoPlist, lib, installer, settings] = await Promise.all([
      readJson<{
        bundle: {
          fileAssociations: Array<{ ext: string[]; rank: string; mimeType: string }>;
          macOS: { infoPlist: string };
        };
      }>('src-tauri/tauri.conf.json'),
      readText('src-tauri/Info.plist'),
      readText('src-tauri/src/lib.rs'),
      readText('src/windows/plugin-installer.html'),
      readText('src/windows/settings.html'),
    ]);

    expect(config.bundle.fileAssociations).toEqual([
      expect.objectContaining({
        ext: ['atrd'],
        rank: 'Owner',
        mimeType: 'application/x-atreader-plugin',
      }),
      expect.objectContaining({
        ext: ['epub'],
        rank: 'Alternate',
        mimeType: 'application/epub+zip',
      }),
      expect.objectContaining({
        ext: ['mobi', 'azw3'],
        rank: 'Alternate',
        mimeType: 'application/x-mobipocket-ebook',
      }),
    ]);
    expect(config.bundle.macOS.infoPlist).toBe('Info.plist');
    expect(infoPlist).toContain('<key>UTTypeIconFile</key>');
    expect(infoPlist).toContain('<string>icon.icns</string>');
    expect(lib).toContain('tauri_plugin_single_instance::init');
    expect(lib).toContain('tauri::RunEvent::Opened { urls }');
    expect(lib).toContain('plugin_installer::focus_pending_plugin_install(app.handle())?');
    expect(installer).toContain('确认安装插件');
    expect(installer).not.toContain('SHA-256');
    expect(installer).not.toContain('插件包未提供独立发布者签名');
    expect(installer).toContain('await closeWindow(false)');
    expect(installer).toContain('plugin-install-preview-updated');
    const installerScript = installer.match(/<script>([\s\S]*?)<\/script>/)?.[1];
    expect(installerScript).toBeDefined();
    expect(() => new Function(installerScript!)).not.toThrow();
    expect(settings).toContain("prepare_plugin_install");
    expect(settings).not.toContain("invoke('install_plugin', { path: file })");
    const installerCapability = await readJson<Capability>('src-tauri/capabilities/plugin-installer.json');
    expect(installerCapability.permissions).toContain('core:window:allow-close');
  });

  it('declares Simplified Chinese as the only macOS application localization', async () => {
    const [config, infoPlist, localizedInfoPlist] = await Promise.all([
      readJson<{ bundle: { resources: Record<string, string> } }>('src-tauri/tauri.conf.json'),
      readText('src-tauri/Info.plist'),
      readText('src-tauri/infoplist/zh-Hans.lproj/InfoPlist.strings'),
    ]);

    expect(infoPlist).toContain('<key>CFBundleDevelopmentRegion</key>');
    expect(infoPlist).toContain('<string>zh-Hans</string>');
    expect(infoPlist).toContain('<key>CFBundleLocalizations</key>');
    expect(config.bundle.resources['infoplist/zh-Hans.lproj/InfoPlist.strings'])
      .toBe('zh-Hans.lproj/InfoPlist.strings');
    expect(localizedInfoPlist).toContain('CFBundleDisplayName = "艾特阅读";');
  });

  it('defines no eager windows and never recreates obsolete about or update labels', async () => {
    const [config, lib, menu] = await Promise.all([
      readJson<{ app: { windows: unknown[] } }>('src-tauri/tauri.conf.json'),
      readText('src-tauri/src/lib.rs'),
      readText('src-tauri/src/menu.rs'),
    ]);

    expect(config.app.windows).toEqual([]);
    const builders = `${lib}\n${menu}`.matchAll(/WebviewWindowBuilder::new\([^,]+,\s*"([^"]+)"/g);
    expect([...builders].map(match => match[1])).toEqual(['startup', 'main', 'settings']);
    expect(lib).toContain('.visible(false)');
    expect(lib).toContain('reveal_main_window_once');
  });

  it('keeps a branded static startup page in front while the hidden main window settles', async () => {
    const [startup, localReaderPage, packageJson, logo] = await Promise.all([
      readText('index.html'),
      readText('src/windows/local-reader.html'),
      readJson<{ scripts: { build: string } }>('package.json'),
      readText('atrd-logo.svg'),
    ]);

    expect(startup).toContain("url('/atrd-logo.svg')");
    expect(startup).toContain('正在准备阅读空间');
    expect(startup).not.toContain('TARGET_URL');
    expect(startup).not.toContain('window.location.href');
    expect(localReaderPage).toContain('class="loading-logo"');
    expect(packageJson.scripts.build).toContain('atrd-logo.svg dist/');
    expect(logo.match(/<path /g)?.length).toBeGreaterThan(1);
  });

  it('keeps a static local default page for when every online plugin is disabled', async () => {
    const [shelf, library, lib, inject, buildScript] = await Promise.all([
      readText('src/windows/local-shelf.html'),
      readText('src/windows/library.html'),
      readText('src-tauri/src/lib.rs'),
      readText('src/scripts/inject.ts'),
      readText('src-tauri/build.rs'),
    ]);

    // 无可用在线来源时落本地书架；旧 /library 仍由本地协议供应并迁到书架。
    expect(shelf).toContain('brand-name');
    expect(shelf).toContain('艾特阅读');
    expect(shelf).toContain("invoke('has_online_sources')");
    expect(shelf).toContain("open_plugin_catalog");
    expect(library).toContain('<h1>艾特阅读</h1>');
    expect(library).toContain('当前没有已启用的在线插件');
    expect(lib).toContain('WebviewUrl::CustomProtocol(local_shelf_page_url())');
    expect(lib).toContain('register_uri_scheme_protocol(LIBRARY_SCHEME');
    expect(lib).toContain('LOCAL_SHELF_PAGE_HTML.to_vec()');
    expect(lib).toContain('apply_plugin_update_navigation');
    expect(lib).toContain('should_evacuate_remote_host');
    expect(inject).toContain("['http:', 'https:'].includes(window.location.protocol)");
    expect(buildScript).toContain('cargo:rerun-if-changed=../src/windows/local-shelf.html');
    expect(buildScript).toContain('cargo:rerun-if-changed=../atrd-logo.svg');
  });

  it('manages installed sources through the package installer and preserves per-source toggles', async () => {
    const settings = await readText('src/windows/settings.html');

    expect(settings).not.toContain('const builtinPlugins');
    expect(settings).toContain("invoke('prepare_plugin_install'");
    expect(settings).toContain('enabled: isEnabled(plugin, ids)');
    expect(settings).toContain("invoke('uninstall_plugin'");
    expect(settings).toContain('togglePlugin');
    expect(settings).toContain("invoke('set_content_source_enabled'");
    expect(settings).not.toContain('patchSettings({global:{enabledPlugins:next}})');
  });

  it('scopes each capability to its intended window and remote pages only to main', async () => {
    const paths = [
      'src-tauri/capabilities/main-runtime.json',
      'src-tauri/capabilities/local-reader.json',
      'src-tauri/capabilities/settings.json',
      'src-tauri/capabilities/plugin-editor.json',
      'src-tauri/capabilities/plugin-installer.json',
      'src-tauri/capabilities/legal-documents.json',
    ];
    const capabilities = await Promise.all(paths.map(path => readJson<Capability>(path)));
    const scopes = Object.fromEntries(capabilities.map(item => [item.identifier, item.windows]));

    expect(scopes).toEqual({
      'main-runtime': ['main'],
      'local-reader': ['main'],
      settings: ['settings'],
      'plugin-editor': ['plugin-editor'],
      'plugin-installer': ['plugin-installer'],
      'legal-documents': ['privacy', 'terms', 'licenses'],
    });
    expect(capabilities[0].remote?.urls).toEqual(['https://*', 'http://*']);
    expect(capabilities.slice(1).every(item => item.remote === undefined)).toBe(true);
  });

  it('keeps local TXT and EPUB as a secondary bookstore compatibility feature', async () => {
    const [config, menu, settings, localPage, localCapability, notices, license] = await Promise.all([
      readJson<{
        bundle: {
          fileAssociations: Array<{ ext: string[] }>;
          resources: Record<string, string>;
        };
      }>('src-tauri/tauri.conf.json'),
      readText('src-tauri/src/menu.rs'),
      readText('src/windows/settings.html'),
      readText('src/windows/local-reader.html'),
      readJson<Capability>('src-tauri/capabilities/local-reader.json'),
      readText('THIRD-PARTY-NOTICES.md'),
      readText('third-party/foliate-js/LICENSE'),
    ]);

    expect(config.bundle.fileAssociations.flatMap(item => item.ext)).toEqual(['atrd', 'epub', 'mobi', 'azw3']);
    expect(menu).toContain('menu_id::RECENT');
    expect(menu).toContain('"打开本地图书…"');
    expect(menu).toContain('open_local_book_');
    expect(settings).toContain('本地阅读数据');
    expect(settings).toContain('清除本地阅读记录');
    // 书架与历史分离契约：清除历史保留书架/封面/缓存，仅动进度与打开痕迹
    expect(settings).toContain('书架图书、封面与图书缓存全部保留');
    expect(settings).toContain('原始 TXT/EPUB/MOBI 文件不受影响');
    expect(settings).toContain('id="clearLocalHistoryBtn"');
    expect(localPage.match(/class="tool-button"/g)).toHaveLength(4);
    expect(localPage).toContain('id="pageProgress"');
    expect(localCapability.remote).toBeUndefined();
    expect(localCapability.permissions).toContain('allow-get-local-book');
    // 书城切换浮层在本地阅读页与远程页共用同一命令
    expect(localCapability.permissions).toContain('allow-get-bookstore-list');
    expect(localCapability.permissions).not.toContain('dialog:default');
    expect(config.bundle.resources['../third-party/foliate-js/LICENSE']).toBe(
      'licenses/foliate-js/LICENSE',
    );
    expect(notices).toContain('78914aef4466eb960965702401634c2cb348e9b1');
    expect(license).toContain('Copyright (c) 2022 John Factotum');

    const settingsScripts = [...settings.matchAll(/<script>([\s\S]*?)<\/script>/g)].map(m => m[1]);
    expect(settingsScripts.length).toBeGreaterThanOrEqual(2);
    for (const script of settingsScripts) {
      expect(() => new Function(script)).not.toThrow();
    }
    // 全部设置页共用唯一集中状态提示胶囊，禁止各子页各自放置分散的 save-status / pluginUpdateStatus
    expect(settings.match(/id="saveStatus"/g)).toHaveLength(1);
    expect(settings).not.toContain('class="save-status"');
    expect(settings).not.toContain('id="pluginUpdateStatus"');
  });

  it('keeps immersive title bar and the bookstore switcher out of page control', async () => {
    const [commands, lib, menu, mainCapability, switcherCapability, overlay] = await Promise.all([
      readText('src-tauri/src/commands.rs'),
      readText('src-tauri/src/lib.rs'),
      readText('src-tauri/src/menu.rs'),
      readJson<{ permissions: string[] }>('src-tauri/capabilities/main-runtime.json'),
      readJson<{ windows: string[] }>('src-tauri/capabilities/bookstore-switcher.json'),
      readText('src/scripts/local_page_overlay.ts'),
    ]);

    // 沉浸标题栏：不再是 IPC 命令，页面既无权限也无调用点；壳层唯一裁决。
    expect(commands).toContain('pub fn set_immersive_title_bar');
    expect(commands).not.toContain('#[tauri::command]\npub fn set_immersive_title_bar');
    expect(lib).not.toContain('commands::set_immersive_title_bar,');
    expect(mainCapability.permissions.join(' ')).not.toContain('set-immersive-title-bar');
    expect(commands).toContain('pub fn sync_immersive_title_bar');

    // 书城浮层：原生 ⌘/Ctrl+L 唤起应用自有窗口，页面不再渲染/控制它。
    expect(menu).toContain('shortcut_catalog::accelerator_for(&document, "show_bookstore_switcher")');
    expect(menu).toContain('"show_bookstore_switcher"');
    expect(switcherCapability.windows).toEqual(['bookstore-switcher']);
    expect(overlay).not.toContain('BookstoreSwitcherController');

    // 页面连「请求唤起」都做不到：无权限、无调用；TV 长按判定在壳层。
    const [manager, switcherWindow, hid] = await Promise.all([
      readText('src/scripts/managers/bookstore_switcher_manager.ts'),
      readText('src-tauri/src/bookstore_switcher_window.rs'),
      readText('src-tauri/src/remote_hid.rs'),
    ]);
    expect(mainCapability.permissions.join(' ')).not.toContain('show-bookstore-switcher');
    expect(overlay).not.toContain('show_bookstore_switcher');
    expect(manager).not.toContain('show_bookstore_switcher');
    expect(switcherWindow).toContain('pub fn handle_tv_phase');
    expect(hid).toContain('bookstore_switcher_window::handle_tv_phase');
    // 浮层显隐只由壳层/浮层自身决定：页面切站不得顺带收起它。
    expect(commands).toContain('if from_switcher {\n            crate::bookstore_switcher_window::hide');

    // ⌘/Ctrl+L 语义：显示意图在页面就绪后补发；可见时再按 ⌘L 前进一格
    // （菜单项永不禁用，页面任何隐藏路径都不会卡住快捷键）。
    expect(switcherWindow).toContain('PENDING_SHOW');
    expect(switcherWindow).toContain('bookstore-switcher:show');
    expect(switcherWindow).toContain('bookstore-switcher:advance');
    expect(switcherWindow).toContain('bookstore-switcher:commit');
    expect(switcherWindow).not.toContain('set_menu_enabled_by_id');
    expect(switcherWindow).toContain('"token": switcher_token(');
    const switcherPage = await readText('src/windows/bookstore-switcher.html');
    expect(switcherPage).toContain('cycleToken');
    expect(switcherPage).toContain('--current-ring');
    expect(switcherPage).toContain('.item.current .icon-wrap img');
    expect(switcherPage).toContain("listen?.('bookstore-switcher:commit'");

    // 切站过场：壳层 eval 注入**内容层**——原生标题栏/红绿灯/窗口圆角天然画在
    // 它上面（独立窗口永远压在 chrome 之上，会盖出方角矩形并挡住系统按钮）。
    // 时机与显隐全归壳层，页面没有唤起/收起它的命令。
    const mask = await readText('src-tauri/src/site_switch_mask.rs');
    expect(mask).toContain('window.__ATREADER_VEIL__.show(');
    expect(mask).toContain('win.eval(HIDE_JS)');
    expect(mask).toContain('pub fn compensate_veil_zoom');
    expect(lib).toContain('site_switch_mask::compensate_veil_zoom(window.app_handle())');
    // 导航前 disarm 旧页：受限书页会在 unload/失焦时自我跳转取消我们的导航。
    expect(mask).toContain('DISARM_JS');
    expect(mask).toContain('stopImmediatePropagation');
    expect(mask).toContain('REARM_JS');
    // 重发不得在 didCommitNavigation 回调里同步发起（WebKit 会吞掉）。
    expect(menu).toContain('app.run_on_main_thread(move || {');
    // 劫持页一提交就重铺过场 + disarm：用户全程只见过场，不见空白页。
    expect(mask).toContain('pub fn reassert');
    expect(menu).toContain('crate::site_switch_mask::reassert(app)');
    expect(mask).not.toContain('WebviewWindowBuilder');
    expect(menu).toContain('crate::site_switch_mask::show(app, veil_scale)');
    // 预铺层按 WebView 当前实际缩放抵消，且在改写 lastSiteId 之前定格。
    expect(menu.indexOf('scale_for_current_webview()'))
      .toBeLessThan(menu.indexOf('"global.lastSiteId", serde_json::json!(site_id)'));
    // 严禁在跨站导航发起前提前切换目标站缩放：旧页面与预铺过场在等待响应期间
    // 必须保持原缩放，避免出现 target_zoom / old_zoom 闪缩（如 175%→100% 缩成 57%）或闪大。
    const switchToSite = menu.slice(
      menu.indexOf('pub fn switch_to_site'),
      menu.indexOf('pub(crate) fn local_paper_color_for_url'),
    );
    expect(switchToSite).not.toContain('apply_site_zoom');
    // 目标站缩放推迟到 PageLoadEvent::Started（文档 commit），且必须在
    // compensate_veil_zoom 之前调用，确保同一主线程队列中先 SetZoom、后揭示过场。
    const pageStartedBlock = lib.slice(
      lib.indexOf('if payload.event() == PageLoadEvent::Started'),
      lib.indexOf('if payload.event() != PageLoadEvent::Finished'),
    );
    expect(pageStartedBlock).toContain('commands::apply_site_zoom_for_site(');
    expect(pageStartedBlock.indexOf('commands::apply_site_zoom_for_site('))
      .toBeLessThan(pageStartedBlock.indexOf('site_switch_mask::compensate_veil_zoom('));
    // reassert 与 compensate_veil_zoom 统一基于 WebView 当前实际缩放，不读设置猜站点。
    expect(mask).toContain('commands::current_main_zoom()');
    expect(mask).not.toContain('read_settings');
    expect(menu).toContain('crate::commands::set_main_zoom(app,');
    expect(menu).toContain('crate::site_switch_mask::sync_active_veil_zoom(app)');
    expect(lib).toContain('site_switch_mask::hide(window.app_handle())');
    const injectEntry = await readText('src/scripts/inject.ts');
    expect(injectEntry).toContain('__ATREADER_VEIL__');
    expect(injectEntry).toContain('persistent: true');
    // 挂点必须在协议守卫之前：本地页切到在线站同样要即时预铺。
    expect(injectEntry.indexOf('__ATREADER_VEIL__'))
      .toBeLessThan(injectEntry.indexOf('async function main'));
    // 过场内容不受站点缩放影响（pageZoom 反向抵消），恒按 100% 呈现。
    const veil = await readText('src/scripts/core/site_switch_loading.ts');
    expect(veil).toContain('content.style.zoom');
    expect(veil).toContain('dismissPersistentSiteSwitchLoading');
    // 切本地不铺过场：本地页面加载极快，过场只会一闪而过。
    const switchToLocal = menu.slice(
      menu.indexOf('pub fn switch_to_local'),
      menu.indexOf('// Re-export monitor'),
    );
    expect(switchToLocal).not.toContain('site_switch_mask::show');
    expect(overlay).not.toContain('showSiteSwitchLoading');
    const managerText = await readText('src/scripts/managers/bookstore_switcher_manager.ts');
    expect(managerText).not.toContain('showSiteSwitchLoading');
    // 本地阅读器加载层默认隐藏 + 宽限浮现：快开不闪，慢开/失败仍有反馈。
    const bootstrap = await readText('src/local-reader/bootstrap.ts');
    expect(bootstrap).toContain('LOADING_REVEAL_GRACE_MS');
    expect(bootstrap).toContain('__ATREADER_LOADING_REVEAL__');
    const readerPage = await readText('src/windows/local-reader.html');
    expect(readerPage).toContain('class="loading-layer hidden"');
    // 本地页分层渐现：背景立即铺满、内容淡入，消除跨书城切换晃眼。
    const readerCss = await readText('src/windows/local-reader.css');
    expect(readerCss).toContain('@keyframes atreader-local-enter');
    // 正文舞台就绪后才淡入：iframe 首帧白底不得落在渐现 ramp 里（深色纯黑首帧）。
    expect(readerCss).toContain('.reader-stage { opacity: 0; }');
    expect(readerCss).toContain('.reader-stage.is-ready { opacity: 1; animation: atreader-local-enter');
    // fill 必须 backwards：both/forwards 永久占用 opacity，会覆盖 toolbar/navbar
    // 隐藏态的 opacity:0（⌘O / 遥控菜单键先消失再出现）。
    expect(readerCss).toContain('body.bars-ready:not(.toolbar-hidden) .local-toolbar {');
    expect(readerCss).toContain('body.bars-ready:not(.navbar-hidden) .local-navbar {');
    expect(readerPage).toContain("classList.add('toolbar-hidden')");
    expect(readerCss).toContain('body.toolbar-hidden .local-toolbar {');
    const shelfPage = await readText('src/windows/local-shelf.html');
    expect(shelfPage).toContain('@keyframes atreader-shelf-enter');
    expect(shelfPage).toContain('.shelf { animation: atreader-shelf-enter');
    // 主题首帧同步：内联脚本首绘前定主题/纸色，导航前窗底先换目标纸色，
    // 否则渐现会把「先浅后深」的主题切换闪暴露出来。
    expect(readerPage).toContain('atreaderLook');
    expect(readerPage).toContain('document.body.dataset.theme = theme');
    // 本地页首绘前拦截 contextmenu：幻影右键漏过壳层抑制也不弹默认菜单。
    expect(readerPage).toContain("document.addEventListener('contextmenu'");
    const suppressor = await readText('src-tauri/src/media_key_suppressor.rs');
    expect(suppressor).toContain('pub fn set_menu_key');
    expect(suppressor).toContain('RIGHT_MOUSE_DOWN');
    expect(hid).toContain('set_menu_key(phase == "press")');
    // 首帧主题唯一可靠同步通道是 URL look 参数（localStorage/name 跨域不可靠，实测）。
    expect(readerPage).toContain("new URLSearchParams(location.search).get('look')");
    expect(menu).toContain('pub(crate) fn with_local_look');
    expect(menu).toContain('let nav_url = with_local_look(&url, theme, &paper, tb, nb);');
    // 解析间隙首绘保护：data-theme 落定前 themed 表面透明，露预置窗底。
    expect(readerCss).toContain('body:not([data-theme])');
    const readerSource = await readText('src/local-reader/index.ts');
    expect(readerSource).toContain('atreaderLook');
    expect(readerSource).toContain("element('readerStage').classList.add('is-ready')");
    expect(readerSource).toContain("classList.add('bars-ready')");
    expect(lib).toContain('local_paper_color_for_url(');
    expect(menu).toContain('prime_local_look(app, &url)');
    expect(menu).toContain('set_background_color(Some(tauri::window::Color::from((26, 26, 26))))');
    const localBooks = await readText('src-tauri/src/local_books.rs');
    expect(localBooks).toContain('local_paper_color_for_url(app, &url)');
    expect(localBooks).toContain('with_local_look(&url, theme, &paper, tb, nb)');
    // 光标隐藏走「多文档 CSS + OS 层」双层协同：
    // - macOS 用 setHiddenUntilMouseMoves（严禁引用计数 NSCursor hide/unhide）；
    // - 本地阅读器显式登记封闭 Shadow DOM 章节 iframe，多文档同步 cursor:none
    //   直接触发 WKWebView 透明光标刷新（避免纯 OS 层在静态页不即时隐藏）；
    // - 壳层在失焦/导航起始/退出时兜底恢复。
    expect(commands).toContain('pub fn set_cursor_hidden');
    expect(commands).toContain('setHiddenUntilMouseMoves');
    expect(commands).not.toContain('msg_send![class!(NSCursor), hide]');
    expect(commands).toContain('pub fn restore_cursor_on_app');
    expect(lib).toContain('commands::set_cursor_hidden,');
    expect(lib).toContain('commands::restore_cursor()');
    expect(lib).toContain('commands::restore_cursor_on_app(');
    expect(mainCapability.permissions).toContain('allow-set-cursor-hidden');
    expect(readerSource).toContain('registerSameOriginPointerDocument(doc)');
    const cursorHider = await readText('src/scripts/managers/turner/cursor_hider.ts');
    expect(cursorHider).toContain("invoke('set_cursor_hidden'");
    expect(cursorHider).toContain('attachEventToSameOriginIframes');
    expect(cursorHider).toContain('observeSameOriginPointerDocuments');
    expect(cursorHider).toContain('wxrd-hide-cursor');
    expect(cursorHider).toContain('wxrd-cursor-veil');

    // 过场失败收口：macOS 导航失败不发 Finished，靠 loading KVO 落定（无计时器）。
    expect(mask).toContain('pub fn install_load_settled_hook');
    expect(mask).toContain('addObserver: observer');
    expect(lib).toContain('site_switch_mask::install_load_settled_hook(app.handle())');
    // 观察者必须在 WKWebView 释放前摘除，否则退出时抛「仍有 KVO 观察者」异常。
    expect(mask).toContain('pub fn remove_load_settled_hook');
    expect(mask).toContain('removeObserver: observer');
    expect(lib).toContain('site_switch_mask::remove_load_settled_hook()');

    // 应用自有浮层窗口不得进 window-state 持久化：几何每次由代码算出。
    const denylist = lib.slice(lib.indexOf('.with_denylist('), lib.indexOf('.build(),', lib.indexOf('.with_denylist(')));
    expect(denylist).toContain('bookstore_switcher_window::LABEL');

    // 浮层收起只有一套权威：失焦走 dismiss（不抢焦点），提交走 hide（交还主窗）。
    expect(lib).toContain('bookstore_switcher_window::dismiss(app_handle)');
    expect(switcherWindow).toContain('pub fn dismiss');

    // 松修饰键才提交：方向键/回车的 keyup 不得再切一次站。
    expect(switcherPage).toContain("event.key !== 'Meta' && event.key !== 'Control'");

    // Windows 碰顶控件的初始态握手：只读查询壳层权威态，页面不自行判定。
    expect(commands).toContain('pub fn get_immersive_title_bar');
    expect(lib).toContain('commands::get_immersive_title_bar,');
    expect(mainCapability.permissions).toContain('allow-get-immersive-title-bar');
    const titleBar = await readText('src/scripts/managers/title_bar_manager.ts');
    expect(titleBar).toContain("invoke<boolean>('get_immersive_title_bar')");
    expect(titleBar).not.toContain('computeImmersiveHidden');
  });

  it('keeps menu actions stable, nested and bounded across native and web runtimes', async () => {
    const [menu, model, commands, inject, localReader, voiceTurner] = await Promise.all([
      readText('src-tauri/src/menu.rs'),
      readText('src-tauri/src/menu_model.rs'),
      readText('src-tauri/src/commands.rs'),
      readText('src/scripts/inject.ts'),
      readText('src/local-reader/index.ts'),
      readText('src-tauri/src/voice_turner.rs'),
    ]);

    for (const id of ['menu_file', 'menu_reading', 'menu_go', 'menu_view', 'menu_window', 'menu_help']) {
      expect(model).toContain(`"${id}"`);
    }
    expect(menu).toContain('fn build_app_menu');
    expect(menu).toContain('build_recent_books_menu(handle, &settings_data)');
    expect(menu).toContain('disable_reader_items(&top_items)');
    expect(menu).toContain('is_reader_action_enabled(id)');
    expect(menu).toContain('reader_action_supported(app, &url, id)');
    expect(menu).toContain('.min_inner_size(760.0, 560.0)');
    expect(commands).toContain('for_each_menu_item');
    expect(commands).toContain('is_simulated_action');
    expect(commands).toContain('window.label() != "main" && !from_switcher');
    expect(commands).toContain('!from_switcher && !crate::menu_model::is_main_window_focused()');
    const simulatedActions = model.match(/SIMULATED_ACTION_IDS:[\s\S]*?= &\[([\s\S]*?)\];/)?.[1];
    expect(simulatedActions).toBeDefined();
    expect(simulatedActions).not.toContain('"install_update_now"');
    expect(simulatedActions).toContain('"show_memory"');
    expect(model).not.toContain('"hide_cursor"');
    expect(menu).not.toContain('hide_cursor');
    expect(menu).toContain('Some("CmdOrCtrl+Shift+O")');
    expect(menu).toContain('shortcut_catalog::accelerator_for(&document, "hide_toolbar")');
    expect(menu).toContain('shortcut_catalog::accelerator_for(&document, "hide_navbar")');
    expect(menu).toContain('shortcut_catalog::accelerator_for(&document, "show_memory")');
    expect(inject).toContain('buildCodeActionMap(');
    expect(inject).toContain('customCodeMap[e.code]');
    expect(inject).toContain("? 'open_local_book'");
    expect(localReader).toContain('{ includeNavbar: false }');
    expect(localReader).toContain('customCodeMap[event.code]');
    expect(localReader).toContain("? 'open_local_book'");
    expect(localReader).not.toContain("p: 'hide_navbar'");
    // 语音翻页：触发复用菜单动作链路，强制设备端识别，不模拟键盘输入。
    expect(voiceTurner).toContain('handle_menu_action(&page_app, "reader_next_page")');
    expect(voiceTurner).toContain('setRequiresOnDeviceRecognition(true)');
    expect(voiceTurner).toContain('sync_from_settings');
  });

  it('uses monotonic settings snapshots, atomic source intent and claimable hot deep-links', async () => {
    const [settingsPage, settingsCapability, menu, settings] = await Promise.all([
      readText('src/windows/settings.html'),
      readJson<Capability>('src-tauri/capabilities/settings.json'),
      readText('src-tauri/src/menu.rs'),
      readText('src-tauri/src/settings.rs'),
    ]);

    expect(settingsPage).toContain('next._version >= documentState._version');
    expect(settingsPage).toContain('data-global="voicePageTurn"');
    expect(settingsPage).toContain('data-global="voicePageTurnPhrase"');
    // 双平台可用：不得残留一期仅 macOS 的禁用提示。
    expect(settingsPage).not.toContain('仅支持 macOS');
    expect(settingsPage).toContain("invoke('set_content_source_enabled'");
    expect(settingsPage).toContain("invoke('claim_settings_target')");
    expect(settingsPage).toContain("listen('plugins-updated',()=>refreshPluginsFromRepository())");
    expect(settingsPage.match(/class="nav-icon"/g)).toHaveLength(6);
    expect(settingsPage).toContain('class="search-icon"');
    expect(settingsPage).toContain("mask:url('atrd-logo.svg')");
    expect(settingsPage).not.toContain("background:url('icon.png')");
    expect(settingsPage).not.toContain('OUT OF OR IN CONNECTION WITH THE SOFTWARE');
    expect(settingsPage).not.toContain('class="license-copy"');
    expect(menu).toContain('PENDING_SETTINGS_TARGET');
    expect(menu).toContain('pending.take()');
    expect(settings).toContain('set_enabled_source_path');
    expect(settingsCapability.permissions).toContain('allow-set-content-source-enabled');
    expect(settingsCapability.permissions).toContain('allow-claim-settings-target');
    expect(settingsCapability.permissions).toContain('allow-get-shortcut-catalog');
    // 自定义快捷键 UI：说明合并下移、标题行两按钮、7 项可自定义、页内捕获浮层。
    expect(settingsPage).toContain('id="shortcutEditToggle"');
    expect(settingsPage).toContain('id="shortcutResetAll"');
    expect(settingsPage).toContain('id="shortcutOverlay"');
    // Linux 不接自动更新：检查更新改为提示手动下载并打开官网下载页（不再指 GitHub Releases）。
    expect(settingsPage).toContain("const DOWNLOAD_PAGE='https://reader.dengcb.com/'");
    expect(settingsPage).toContain('手动更新');
    expect(settingsPage).toContain('Linux 为手动更新，此项不生效。');
    expect(settingsPage.match(/data-shortcut-id="/g)).toHaveLength(7);
    expect(settingsPage).toContain('macOS 使用 Command，Windows/Linux 使用 Ctrl；正文单键由当前阅读来源决定。菜单中的动作会根据当前页面能力启用');
    expect(settingsPage).not.toContain('class="group-intro" data-search="快捷键参考');
    // 空闲禁用的快捷键按钮不得沿用忙态 wait 转圈光标。
    expect(settingsPage).toContain('#shortcutResetAll:disabled, #shortcutResetOne:disabled, #shortcutSave:disabled { cursor:default; }');
  });

  it('keeps the shortcut catalog as the single key source with write-time validation', async () => {
    const [catalog, settings, runtime, menu] = await Promise.all([
      readText('src-tauri/src/shortcut_catalog.rs'),
      readText('src-tauri/src/settings.rs'),
      readText('src-tauri/src/shortcut_runtime.rs'),
      readText('src-tauri/src/menu.rs'),
    ]);
    expect(catalog).toContain('default_token: "Backquote"');
    expect(catalog).toContain('pub fn validate_shortcut_keys');
    expect(catalog).toContain('pub fn catalog_payload');
    expect(settings).toContain('validate_shortcut_keys(&prospective)');
    expect(settings).toContain('"shortcutKeys": {}');
    expect(settings).toContain('shortcut_runtime::sync');
    expect(runtime).toContain('rebuild_full_menu');
    expect(runtime).toContain('unregister(previous_shortcut)');
    expect(menu).toContain('let document = settings::read_settings(handle)');
  });

  it('keeps dangerous native capabilities out of the remote reading window', async () => {
    const capability = await readJson<Capability>('src-tauri/capabilities/main-runtime.json');
    const commandPermissions = capability.permissions
      .map(permissionIdentifier)
      .filter(item => item.startsWith('allow-'));

    expect(commandPermissions).toEqual([
      'allow-log-to-file',
      'allow-update-menu-state',
      'allow-set-menu-item-enabled',
      'allow-set-active-bookstore',
      'allow-set-title',
      'allow-toggle-stealth',
      'allow-quit-app',
      'allow-toggle-menu-bar',
      'allow-reveal-menu-bar-transient',
      'allow-simulate-menu-click',
      'allow-switch-bookstore-by-index',
      'allow-get-bookstore-list',
      'allow-apply-site-zoom',
      'allow-get-immersive-title-bar',
      'allow-ensure-font-cache',
      'allow-get-app-name',
      'allow-get-settings',
      'allow-get-shortcut-catalog',
      'allow-patch-settings',
      'allow-get-reading-position',
      'allow-save-reading-position',
      'allow-get-runtime-plugin',
      'allow-is-main-fullscreen',
      'allow-set-cursor-hidden',
    ]);
    expect(capability.permissions.map(permissionIdentifier).some(item =>
      /(?:fs|shell|updater|dialog|opener|create|install|uninstall|export)/i.test(item)
    )).toBe(false);
    // core: 权限白名单：不允许 allow- 前缀过滤之外的 core 能力静默进入远程窗口
    // （core:default 的 window 部分仅只读查询；新增 core 权限须显式扩展此列表）
    const corePermissions = capability.permissions
      .map(permissionIdentifier)
      .filter(item => item.startsWith('core:'));
    expect(corePermissions).toEqual([
      'core:default',
      'core:event:default',
      'core:window:allow-set-theme',
    ]);
    expect(capability.permissions.find(item =>
      permissionIdentifier(item) === 'core:window:allow-set-theme'
    )).toEqual({
      identifier: 'core:window:allow-set-theme',
      allow: [{ label: 'main' }],
    });
  });

  it('pins the fullscreen-changed event name on both the Rust and TS sides', async () => {
    // 事件名是两端裸字符串，typo 会让 hover 唤出整体静默——两端集合必须相等
    const rustSources = (await Promise.all([
      readText('src-tauri/src/lib.rs'),
      readText('src-tauri/src/menu.rs'),
    ])).join('\n');
    const rustEmits = new Set([
      ...rustSources.matchAll(/emit\("([a-z-]+)"/g),
    ].map((m) => m[1]));
    const injectSource = await readText('src/scripts/inject.ts');
    const tsListens = new Set([
      ...injectSource.matchAll(/listen\('([a-z-]+)'/g),
    ].map((m) => m[1]));
    expect(rustEmits.has('fullscreen-changed')).toBe(true);
    expect(tsListens.has('fullscreen-changed')).toBe(true);
  });

  it('keeps plugin architecture free of site-ID hardcodes, manifest duplication and stale boot snapshots', async () => {
    const [
      readerToc,
      readingPercent,
      commands,
      lib,
      settings,
      bootSnapshot,
      buildPlugin,
      ci,
      pluginIndexes,
    ] = await Promise.all([
      readText('src/scripts/core/reader_toc.ts'),
      readText('src/scripts/managers/reading_percent_manager.ts'),
      readText('src-tauri/src/commands.rs'),
      readText('src-tauri/src/lib.rs'),
      readText('src-tauri/src/settings.rs'),
      readText('src-tauri/src/boot_snapshot.rs'),
      readText('src/scripts/build_plugin.ts'),
      readText('.github/workflows/ci.yml'),
      Promise.all(
        ['dedao', 'duokan', 'fanqie', 'ireader', 'qidian', 'qimao', 'weread', 'zread'].map(
          async id => [id, await readText(`plugins/${id}/index.ts`)] as const,
        ),
      ),
    ]);

    // 1. 核心层与 Rust 壳不再硬编码外部站点 ID 分发
    expect(readerToc).not.toContain('HIDE_TOOLBAR_STYLE_ID');
    expect(readerToc).not.toContain('NATIVE_CLICK_SITES');
    expect(readerToc).not.toContain('PANEL_HINT');
    expect(readerToc).not.toContain('openQimaoDrawer');
    expect(readingPercent).not.toContain('PLUGIN_HEADER_SELECTORS');
    expect(readingPercent).toContain('getProgressHeader');
    expect(readingPercent).toContain('progressHeaderSelector');
    expect(commands).not.toContain('READER_BOOT_PLUGINS');
    expect(commands).toContain('site.reader_boot');

    // 2. 所有官方外部插件均以 manifest.json 为唯一真相源，无重复 *_RUNTIME_MANIFEST
    for (const [id, source] of pluginIndexes) {
      expect(source).toContain("import manifest from './manifest.json'");
      expect(source).not.toMatch(/_RUNTIME_MANIFEST\b/);
      expect(id.length).toBeGreaterThan(0);
    }

    // 3. 插件构建接入共享 WebKit 守卫、图标剥离，且 CI 强制运行 check:plugins
    expect(buildPlugin).toContain('assertWebkitCompatible');
    expect(buildPlugin).toContain('createStripManifestIconsPlugin');
    expect(ci).toContain('bun run check:plugins');

    // 4. 会话内 __ATREADER_BOOT__ 热刷新接入设置提交与 plugins-updated
    expect(bootSnapshot).toContain('BOOT_SCRIPT_MARKER');
    expect(bootSnapshot).toContain('pub fn refresh_main_boot_snapshot');
    expect(lib).toContain('boot_snapshot::refresh_main_boot_snapshot');
    expect(settings).toContain('crate::boot_snapshot::refresh_main_boot_snapshot');
  });

  it('brings the hidden main window back when the app is launched again', async () => {
    const [lib, commands] = await Promise.all([
      readText('src-tauri/src/lib.rs'),
      readText('src-tauri/src/commands.rs'),
    ]);

    // 再次启动（图标/终端/文件关联）与 macOS Dock 重开都必须唤回主窗口：
    // 摸鱼 hide() 后窗口收不到键盘事件，Wayland 下全局热键又常注册失败（issue #34）。
    expect(commands).toContain('pub fn restore_main_window');
    expect(commands).toContain('STEALTH_ACTIVE.swap(false');
    expect(commands).toContain('win.unminimize()');
    expect(commands).toContain('win.show()');
    expect(commands).toContain('win.set_focus()');
    expect(commands).toContain('win.set_skip_taskbar(false)');
    expect(lib).toContain('commands::restore_main_window(app);');
    expect(lib).toContain('tauri::RunEvent::Reopen');
  });
});
