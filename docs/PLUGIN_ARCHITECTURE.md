# 插件与站点运行时架构

本文描述 2026-08-01 之后的现行架构。源码是真相；本文重点说明稳定接口、所有权和维护边界。

## 设计目标

- `PluginRegistry` / `PluginLoader` 是唯一站点来源，不再并行维护另一套站点注册器。
- 所有 Manager 只通过 `SiteContext.currentRuntime` 使用当前站点。
- 微信读书和外部插件最终都表现为 `ReaderSiteRuntime`，但各自保留已有页面行为和样式所有权。
- 插件热重载必须先释放旧实例的事件、样式和模块资源，再注册新实例。
- 远程阅读页面只能取得与当前 URL 唯一匹配的插件代码，不能使用插件管理、文件、更新器等本机能力。

## 总体结构

```text
inject.ts
  └─ AppRuntime                     注入层唯一生命周期所有者
      ├─ SettingsStore              前端状态、合并视图、订阅、串行 patch
      ├─ PluginLoader
      │   ├─ PluginRegistry         唯一运行时注册表
      │   ├─ LocalSiteRuntime       内置本地阅读器
      │   └─ PluginSiteRuntime      包装外部 ReaderPlugin
      ├─ SiteContext                Managers 的唯一站点入口
      └─ Managers                   路由、菜单、样式、翻页、遥控、恢复

Rust
  ├─ SettingsRepository             设置锁、版本、原子持久化
  ├─ reading_progress.rs            独立 URL 滚动位置
  ├─ plugin_manager.rs              插件校验、安装、替换、卸载
  ├─ boot_snapshot.rs               __ATREADER_BOOT__ 首绘快照与会话内热刷新
  ├─ site_switch_mask.rs            内容层切站过场与缩放抵消
  ├─ commands.rs                    窗口受限 IPC
  └─ capability files               按窗口划分权限
```

初始化顺序由 `AppRuntime.initialize()` 固定：

1. 初始化 `SettingsStore`。
2. 注册内置本地阅读器。
3. 调用 `get_runtime_plugin` 加载当前域名唯一匹配的外部插件。
4. 激活当前运行时并由 Rust 应用站点缩放。
5. 创建 Managers。
6. 监听 `plugins-updated`，串行执行热重载。
7. `pagehide` 时逆序销毁 Managers、插件、SiteContext、SettingsStore 和可丢弃事件历史。

## ReaderSiteRuntime

接口位于 `src/scripts/core/reader_site_runtime.ts`，在 `ReaderPlugin` 基础上统一以下能力：

| 能力 | 说明 |
|---|---|
| `id` / `name` / `manifest` | 稳定站点身份与清单 |
| `matchesDomain()` | 当前域名匹配 |
| `isReaderPage()` / `isHomePage()` | 页面状态判断 |
| `nextPage()` / `prevPage()` | 翻页 |
| `isDoubleColumn()` / `isAtBottom()` | 布局与滚动边界 |
| `getWideModeCSS()` 等 | 样式能力 |
| `getChapterProgress()` / `getBookProgress()` | 可选进度能力 |
| `getProgressPanel()` / `getProgressHeader()` | 全书进度百分比徽章锚点（核心不再硬编码站点选择器） |
| `openToc()` / `closeToc()` | 阅读页目录开合控制（优先由插件自管，核心仅做通用文本兜底） |
| `onLoad()` / `onUnload()` | 生命周期 |
| `styleOwner` | `manager` 或 `plugin`，避免重复注入 |

**零站点 ID 硬编码原则**：核心运行时与 Rust 壳层不再按具体站点 ID 做分支判断——目录开合交由插件 `openToc()`/`closeToc()`（推荐通过 `plugins/shared/toc_controller.ts` 声明），进度标题行锚点读 `getProgressHeader()` 或 `manifest.site.progressHeaderSelector`，MPA 分栏首绘引导由 `manifest.site.readerBoot: true` 声明。

### 微信读书外部插件

`plugins/weread` 通过外部包装器接入，延迟创建 `WeReadAdapter`：只有域名匹配并加载微信读书运行时时才构造适配器，避免在其他网站启动微信读书的进度监听器。

- 页面判断、翻页、双栏检测和进度仍委托给现有适配器。
- 样式仍由 `StyleManager` 调用适配器的样式方法，`styleOwner = "manager"`。
- `onUnload()` 销毁适配器并释放进度跟踪器。
- 不在壳层复制微信读书进度算法。

### 外部插件包装器

`PluginSiteRuntime` 将已有 `ReaderPlugin` 包装为统一接口：

- 生命周期继续调用插件的 `onLoad` / `onUnload`。
- 样式取自插件的 `getStyles()`，`styleOwner = "plugin"`。
- 缺失的可选能力返回安全默认值。
- Fanqie 等外部插件实现不需要为统一架构重写。

## Registry、Loader 与 SiteContext

### PluginRegistry

注册表只保存 `ReaderSiteRuntime`：

- 按稳定插件 ID 注册，拒绝重复 ID。
- 根据当前域名选择唯一活动运行时。
- 保存 `unloaded`、`loading`、`loaded`、`error` 状态。
- 清空或注销已加载运行时时先调用 `onUnload()`。

### PluginLoader

加载器负责创建 API、运行插件生命周期和热重载：

- `onLoad()` 失败时尝试 `onUnload()` 并清理已经登记的资源。
- 卸载时无论插件回调是否抛错，都会清理插件 API 和注册状态。
- 外部代码用 Blob URL 动态 `import()`；无论成功失败都会立即 `URL.revokeObjectURL()`。
- 热重载顺序为：卸载旧实例 → 清理资源 → 清空注册表 → 创建新实例 → 加载当前域名匹配实例。
- `AppRuntime` 用串行队列和 generation 防止并发重载或销毁后复活。

### SiteContext

`SiteContext` 是所有 Manager 的站点门面：

- `currentRuntime` 只读自 `PluginRegistry`。
- 双栏状态使用单个可断开、可重新绑定的 `MutationObserver`。
- `startObserving()` 幂等；`stopObserving()` 后可以再次启动。
- 初始就是阅读页时，IPC 的历史路由会立即启动观察和相关 Manager 状态。

禁止新增 Manager 直接导入具体站点适配器或自行查找插件。

## 插件包与清单

`.atrd` 是 ZIP 容器。运行时安装包的最小结构：

```text
plugin.atrd
├─ manifest.json
└─ plugin.js            自包含 ESM，default export 插件类
```

样式或其他资源可随包携带，但运行时必须能找到常规文件 `manifest.json` 和 `plugin.js`。

常用清单示例：

```json
{
  "id": "example-reader",
  "name": "示例书店",
  "version": "1.0.0",
  "description": "示例插件",
  "author": "开发者",
  "homepage": "https://example.com/plugin",
  "sourceType": "web",
  "renderMode": "webview",
  "site": {
    "domain": ["example.com"],
    "homeUrl": "https://example.com/",
    "readerPattern": "/reader/"
  },
  "capabilities": {
    "wideMode": true,
    "hideToolbar": true,
    "hideNavbar": false,
    "autoFlip": true,
    "doubleColumn": true
  },
  "builtin": false
}
```

稳定约束：

- `id` 只能由小写 ASCII 字母、数字、`-`、`_` 组成，最长 64 字节。
- Web 插件必须提供合法的 `site.domain`、HTTP(S) `homeUrl` 和非空 `readerPattern`。
- `siteId` 永远等于 manifest 的 `id`，不能使用菜单顺序或临时编号。
- `local` 和本地协议域名由壳保留。微信读书以 `weread.atrd` 安装，与其他在线来源共用域名冲突检查。
- 不同插件不得声明相同或父子重叠的域名；同一 manifest 内也不得重复声明重叠域名。
- 外部插件必须 `export default` 一个实现 `ReaderPlugin` 的类。

完整接口类型见 `src/scripts/core/plugin_types.ts`，模板见 `src/plugins/template/`，Fanqie 示例见 `plugins/fanqie/`。面向社区的开发步骤、能力自声明、样式组织和验收清单见 [`PLUGIN_DEVELOPMENT.md`](./PLUGIN_DEVELOPMENT.md)。

## 安装、编辑和卸载

### 安装安全边界

Rust 在临时目录完成全部校验后才替换已安装版本：

- 包文件、解压后总大小上限均为 20 MiB。
- 最多 128 个条目，单文件最多 4 MiB，manifest 最多 256 KiB。
- 路径最多四层，拒绝绝对路径、`..`、路径穿越、非法文件名和 ZIP 符号链接。
- 插件根目录和已安装目录必须是真实目录，规范化后仍位于应用插件根目录内。
- 暂存版本校验失败不会覆盖旧版本；替换失败时恢复旧目录。
- 相同外部插件 ID 必须由用户明确确认后才会整体替换；插件设置和阅读进度继续按 ID 保留。
- `.atrd` 已注册为桌面文件类型，并显示艾特阅读图标。双击后只打开安装确认窗口，展示网站图标、身份、域名与来源文件；不会静默安装。
- 安装确认时会再次核对清单以及当前 ID/域名冲突。

### 编辑与导出

- `save_plugin` 只能写入插件根目录下已安装插件的固定 ID 目录，manifest ID 不允许变化。
- 编辑器文件名必须是可移植的扁平文件名；CSS 写入插件的 `styles/` 子目录。
- `export_plugin` 由 Rust 打开原生保存对话框并直接写入，前端不能指定任意目录。
- 编辑器窗口只拥有加载、保存、导出和从编辑器安装插件的命令。
- 编辑器保存后的安装包 manifest 是运行时能力开关的权威来源；加载外部插件时会覆盖代码内的默认 manifest，使插件内部与宿主读取同一份能力配置。
- 插件管理页只负责安装、启停、编辑和卸载，不再展示与站点菜单重复的配置表单；需要暴露给用户的站内快捷操作应由插件注入匹配站点的原生界面。

### 卸载保留规则

卸载只删除插件代码目录，不删除：

- `settings.json` 中的 `sites[pluginId]`。
- `pluginConfigs[pluginId]`。
- `reading-progress/<pluginId>/`。

因此用同一 ID 重装插件后，配置和阅读位置可以自动接回。

## 运行时插件读取

远程主窗口不再枚举所有插件并逐个读取代码。`get_runtime_plugin()` 会：

1. 确认调用窗口是 `main`，且当前 URL 为 HTTP(S)。
2. 读取已安装并启用的插件。
3. 使用 DNS label 边界匹配当前 host。
4. 只返回唯一匹配插件的 manifest、代码和 `styles/` CSS；多个匹配视为错误。

宿主不主动从网络下载插件代码。返回的代码通过 Blob 动态导入并立即撤销 Blob URL。

第三方插件仍属于用户信任的网页插件：可以访问匹配页面的 DOM 和网络；Capability 只阻止它借宿主 IPC 操作插件管理、任意文件、更新器或创建窗口。

## Plugin API 与资源所有权

`createPluginAPI()` 为每个插件创建命名空间：

- `style`：style ID 自动带 `plugin-<id>-` 前缀，并登记清理。
- `events`：事件自动带 `plugin:<id>:` 前缀，订阅和 once 均登记清理。
- `settings`：读取 `sites[id]` 与 `pluginConfigs[id]` 的合并视图。
- `storage`：当前使用带插件前缀的 `localStorage`。
- `style.getFile()` / `style.listFiles()`：只读访问当前插件包 `styles/` 下的 CSS；插件仍须显式决定何时注入。
- `toast`：壳级短暂提示（`api.toast.show()`），宿主统一渲染。
- `log`、`content`、`menu`：提供统一外观；menu 的动态注册仍是预留能力。

设置字段归属：

| 字段 | 写入位置 |
|---|---|
| `zoom`、`readerWide`、`wideWidthPercent`、`hideToolbar`、`hideNavbar` | `sites[pluginId]` |
| 插件自定义字段 | `pluginConfigs[pluginId]` |

插件应主动在 `onUnload()` 清理自行创建、未通过 Plugin API 登记的资源。宿主会兜底清理通过 API 注入的样式、订阅和可丢弃历史。

## 设置与阅读位置

设置文档固定为 schema v2：

```json
{
  "schemaVersion": 2,
  "_version": 0,
  "global": {},
  "sites": {},
  "pluginConfigs": {}
}
```

- `SettingsStore` 只维护前端状态、当前站点合并视图和订阅。
- 所有前端写入串行发送 `patch_settings(expectedVersion, patch)`。
- 后端冲突时返回最新文档；前端刷新后只重试原 patch 一次。
- Rust `SettingsRepository` 对读写使用同一把锁，临时文件写入、flush、sync 后原子替换。
- 旧 schema、损坏 JSON 或结构不完整会直接覆盖为默认设置；不创建备份，插件目录保留且默认启用。

URL 滚动位置不存进 settings：

```text
{APP_CONFIG_DIR}/reading-progress/<siteId>/<sha256(url)>.json
```

每个文件只保存当前 URL 的一个数值，写入同样使用临时文件和原子替换。每站点最多 10,000 条；更新已有条目不受上限影响。命令只允许主窗口在当前站点域名范围内调用。

## 多站点菜单与启动恢复

- 「书店」菜单仅在存在外部 Web 插件时显示。
- 菜单 ID 为 `switch_site_<siteId>`，当前站点使用单选对勾。
- 安装、卸载或编辑器安装后重建菜单并发布 `plugins-updated`。
- `global.rememberSite` 决定启动站点；`global.lastPage` 决定恢复阅读页还是站点首页，两个开关互不依赖。
- 离开阅读页时清除对应 `lastReaderUrl`；卸载插件不清配置或阅读位置。

### 首绘引导快照与会话内热刷新

整页改造型站点（隐藏导航/工具栏）与 MPA 整页切章分栏站点（`manifest.site.readerBoot: true` 且启用 `doubleColumn`）通过 Rust 壳生成的 `window.__ATREADER_BOOT__` 快照在 `documentStart` 提前套用目标形态，消除插件 IPC 加载前的首帧闪烁；插件加载完成后由 `settleBootStyles()` 移除引导样式并接管。

- **独立脚本与哈希去重**：`src-tauri/src/boot_snapshot.rs` 将首绘快照拆分为独立初始化脚本（前缀标记 `/*__ATREADER_BOOT_SCRIPT__*/`），在 `settings.rs`（`patch_settings`、`update_setting`、`set_content_source_enabled`）及 `plugins-updated` 事件触发时调用 `refresh_main_boot_snapshot()`；快照内容哈希未变时直接短路，写入 `lastReaderUrl` 等无关字段零开销。
- **macOS 热替换**：通过 `WKUserContentController` 保留原有 `userScripts` 顺序，原地替换带标记的 `WKUserScript`，不触碰 Tauri 内部脚本与 `inject.js`。
- **Windows 热替换**：主窗口构建时先注入不可变 `launchedAt` 桩与 `inject.js`，完整快照经 `WebView2` `AddScriptToExecuteOnDocumentCreated` 注册，热刷新时按代数序号移除旧脚本并注册新脚本；前端 `src/scripts/core/boot_styles.ts` 挂载 `window.__ATREADER_REAPPLY_BOOT__` 供同阶段晚到的快照脚本清理旧样式并即时重算，`settleBootStyles()` 时摘除钩子。

## Capability 边界

| Capability | 窗口 | 能力 |
|---|---|---|
| `main-runtime` | 远程主窗口 | 阅读运行时、设置 patch、当前 URL 阅读位置、当前 URL 插件代码 |
| `local-reader` | 主窗口 `atreader://` 页 | 本地图书读取与进度、菜单同步等受信本地命令 |
| `settings` | 本地设置窗口 | 设置、插件管理、更新器、创建编辑器/法律窗口 |
| `plugin-editor` | 本地编辑器 | 已安装插件编辑、导出、安装 |
| `plugin-installer` | 安装确认窗 | `.atrd` 确认安装 |
| `legal-documents` | 隐私、条款与许可 | 仅 `core:default` |
| `bookstore-switcher` | 书城浮层（应用自有窗口） | 读书城列表、提交切站、隐藏自身 |

远程 `main` 不拥有 FS、Shell、Updater、Dialog、Opener、任意窗口创建或插件管理命令。

## 窗口级 UI：页面零触碰

沉浸标题栏与书城切换浮层是**窗口级**能力，一律由壳层独占，站点页面与本地页面都碰不到。

- **沉浸标题栏**：`commands::set_immersive_title_bar` 是内部函数，**不注册为 IPC 命令**（无 permission、不在任何 capability）。有效态只由 `commands::immersive_hidden_for_url` 按「URL 命中阅读站（`sites::reader_site_id_for_url`）+ 该站 `hideNavbar` + 全局 `immersiveTitleBar`」算出，触发点只有两处：`on_page_load(Started)`（首绘前设定，消除切站闪标题栏）与设置写入后的 `sync_immersive_title_bar`；同值幂等短路，高频设置写入不会反复重设装饰/刷日志。前端 `TitleBarManager` 只订阅 `immersive-title-bar-changed` 做 Windows 碰顶控件，并在初始化时用**只读命令** `get_immersive_title_bar` 向壳层问一次当前态（广播早于页面监听注册，只订阅会漏首帧），不得反向设置、不得自行判定。
- **书城浮层**：`bookstore_switcher_window` 管理一个**独立 WebviewWindow**（label `bookstore-switcher`，加载应用自有 `bookstore-switcher.html`）。⌘/Ctrl+L 是**原生菜单快捷键**（`show_bookstore_switcher` 菜单项），站点丢焦点也能唤起；遥控 TV **长按判定在 Rust**（`handle_tv_phase`），只有短按事件才转给页面切下一站。窗口**按需创建**（`ensure_window`）：冷启动后第一次长按 TV 也能弹出来。收起只有一套权威：提交走 `hide`（交还主窗焦点），失焦/取消走 `dismiss`（不抢焦点，避免打断设置窗）；`switch_bookstore_by_index` 只在**浮层自身提交**（`from_switcher`）时收起它。浮层内**只有松开修饰键自身才提交**，方向键/Tab 浏览与回车提交后的 keyup 不得再切一次站。macOS 上壳层显式 `makeKeyAndOrderFront` + 设 WKWebView 第一响应者，保证无边框浮层能拿到键盘。
- **切站过场**：`site_switch_mask` 在 `win.navigate()` **前**由壳层 `eval` 调页面挂点 `__ATREADER_VEIL__.show()` 铺遮罩（inject.ts 在协议守卫前挂载，本地页同样可用），时机与显隐全归壳层，页面没有唤起/收起它的命令。遮罩活在**内容层**而非独立窗口——原生标题栏、红绿灯与窗口圆角天然画在它上面（独立窗口永远压在 chrome 之上，会盖出方角矩形并挡住系统按钮）。收口只有事件路径：导航成功则旧上下文连同遮罩销毁、新文档 documentStart 的就绪层接力到首绘；导航失败由 `install_load_settled_hook`（`WKWebView.loading` KVO，macOS 上 wry 失败不发 Finished）调 hide 撤掉，**无计时器兜底**。预铺层带 `persistent` 标记，`dismissPersistentSiteSwitchLoading` 只撤它、不误撤新文档就绪层。过场内容反向抵消倍率统一以壳层记录的主 WebView 当前实际缩放（`commands::current_main_zoom()`）为唯一真相源，恒满足 `actual_zoom × veil_scale ≡ 1.0`；目标站点缩放延后至 `PageLoadEvent::Started` 紧接 `compensate_veil_zoom` 之前切换，消除跨缩放比切站瞬间缩小的闪烁。切本地不铺（本地加载极快）；本地阅读器自己的加载层默认隐藏、超过宽限才浮现，快开不闪。
- **切站权威不被旧页劫持**：受限书页（多看）会自我跳转取消壳层刚发起的导航。提交前与浮层唤起时（主窗失焦前）壳层 eval `DISARM_JS`：捕获拦 pagehide/beforeunload/unload/visibilitychange/blur/freeze/popstate/hashchange、清已武装定时器并禁再武装、停 rAF、废 history 导航与 window.open；原函数存 `__ATREADER_ORIG__`，露出旧页时 `REARM_JS` 原样恢复。**注入不能 100% 干掉劫持**：实测残留向量是「已在途的权限查询请求回调」触发的跳转（延迟约 15s、落地恒为当前 URL），在途 XHR 的 onload 不受 JS 废函数影响。因此保证层是权威重断：`on_main_page_started` 发现落地非目标站时 `reassert`（按劫持页归属站缩放重铺过场 + disarm 它）再 `run_on_main_thread` 排队重发——在 didCommitNavigation 回调里同步 loadRequest 会被 WebKit 吞掉。实测劫持 1~2 次、1~2 秒内落地目标站，用户全程只见过场、不会停死。
- **几何不持久化**：`bookstore-switcher` 在 `tauri_plugin_window_state` 的 denylist 里（同 `settings`/`startup`）——它的尺寸位置每次由代码算出，回放旧记录会在换显示器/缩放比时覆盖代码几何。

回归防线：`test/tauri_contract.test.ts` 的 *out of page control* 用例（命令/权限/调用点/快捷键/守卫/denylist/失败收口/初始握手）、`test/bookstore_switcher_page.test.ts`（浮层方向键浏览不切站、回车只提交一次、Esc 取消、松修饰键提交、TV 事件、当前站绿框）、Rust 侧 `bookstore_switcher_window` 与 `commands` 单测（菜单动作创建独立窗口、冷启动长按自建窗口、TV 长短按、浮层读列表与提交、沉浸判据）。

## 开发与验收

```bash
bun run build:plugin <pluginId>
bun run build:plugin:all
bun run check:plugins
bun run dev:plugin <pluginId>   # 开发期一键编译并原子热同步到本机插件目录（支持 --all）
bun run typecheck
bun test --isolate
bun run check:ipc
bun run build
```

外部插件源码优先放在 `plugins/<id>/`，`.atrd` 构建产物直接输出到 `plugins/` 根目录（`plugins/<id>.atrd`，随仓库分发；`release/`、`dist/` 均被 gitignore，产物不落子目录）。内置插件构建产物位于 `release/plugins/`。`plugins/shared/` 提供跨插件公共基座与组件：`web_plugin_base.ts`（`BaseWebPlugin`）、`toc_controller.ts`（声明式目录控制器 `createTocController`）、`column_paginator.ts`（双栏分页器）与 `reader_entry_watchdog.ts`（阅读入口看门狗）。

所有官方外部插件以 `manifest.json` 为唯一清单真相源（`import manifest from './manifest.json'`）。`src/scripts/build_plugin.ts` 在编译期自动剥离内联进 `plugin.js` 的 Base64 图标字段（安装包内 `manifest.json` 仍保留完整图标），同时执行源码契约检查与共享 WebKit 兼容守卫（`scripts/webkit-guard.ts`）；`bun run check:plugins` 已接入 CI 门禁，确保源码契约、WebKit 基线以及 `.atrd` / `plugins/index.json` 三方一致。

构建产物 `plugin.js` 保留可读格式，便于在应用内「代码编辑」中直接维护；编辑器按已安装包的真实代码文件和 CSS 文件动态生成标签，避免保存不会生效的影子文件。

### 插件能力自声明规范

编辑器只验证开发者是否按规范声明实现位置，不判断目标网站上的功能是否真实可用。实际效果由用户使用、社区反馈和后续迭代验证。

- Manifest 中以布尔值声明支持的能力。
- 代码或 CSS 中用 `@capability <能力键>` 标出实现位置，例如 `@capability doubleColumn`。
- 为保证 Bun 编译后的 `plugin.js` 保留代码标记，代码使用 `/*! ... */` 注释；CSS 使用普通块注释即可。
- 不属于功能开关的基础 CSS 使用 `@foundation`。
- 入口代码必须非空并提供默认导出；CSS 可选，但存在的 CSS 必须非空并带 `@capability` 或 `@foundation`。
- Manifest 中开启的六项编辑器能力，必须至少在代码或样式中出现一次同名标记；该检查仅代表开发者自声明完整，不代表功能验收通过。

六项能力键固定为：`doubleColumn`、`wideMode`、`hideToolbar`、`hideNavbar`、`chapterNav`、`progressTracker`。官方番茄插件和新建插件模板均遵守此规范。

微信读书进度算法、适配器、WeRead CSS、Fanqie 页面行为和插件模板允许正常维护，通过针对性测试和必要的真站验收保护行为边界。

## 相关文档

- [事件与生命周期](./EVENT_BUS_REFACTOR.md)
- [Tauri 2.11 与 IPC](./TAURI_2_11_UPGRADE.md)
- [测试指南](./TESTING.md)
- [2026 架构重构记录](./ARCHITECTURE_REFACTOR_2026.md)
