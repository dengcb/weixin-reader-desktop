<div align="center">

<img src="title.svg" width="480">

### 🚀 艾特阅读 · 基于 Tauri v2 + Rust 的高性能多站点桌面阅读客户端

**官方支持：微信读书 · 番茄小说 · 起点 · 七猫 · 掌阅 · 多看 · 本地电子书**

<p>
  <a href="https://github.com/dengcb/weixin-reader-desktop/releases"><img src="https://img.shields.io/badge/release-v2.3.2-orange?style=flat-square" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" alt="License"></a>
  <img src="https://img.shields.io/github/downloads/dengcb/weixin-reader-desktop/total?style=flat-square&color=green" alt="Downloads">
  <img src="https://img.shields.io/badge/Tauri-v2-24C8D5?style=flat-square&logo=tauri&logoColor=white" alt="Tauri">
  <img src="https://img.shields.io/badge/Platform-macOS-000000?style=flat-square&logo=apple&logoColor=white" alt="macOS">
  <img src="https://img.shields.io/badge/Windows-0078D4?style=flat-square" alt="Windows">
  <img src="https://img.shields.io/badge/Linux-FCC624?style=flat-square&logo=linux&logoColor=black" alt="Linux">
</p>

<p>
  <a href="https://reader.dengcb.com">官方主页</a> •
  <a href="#-选择理由">选择理由</a> •
  <a href="#-核心特性">核心特性</a> •
  <a href="#-快速开始">快速开始</a> •
  <a href="#-开发指南">开发指南</a> •
  <a href="#-技术架构">技术架构</a>
</p>

<img src="screen.jpg" width="960">

</div>

---

## 💡 选择理由

> 通过脚本注入方式增强官方 Web 端体验，完全兼容官方功能的同时提供更好的桌面体验

<table>
<colgroup>
<col style="width: 33%">
<col style="width: 33%">
<col style="width: 33%">
</colgroup>
<tr>
<td align="center">

### 📦 极致轻量

**安装包仅 ~5MB**<br>
内存占用低至 **100MB**<br>
相比 Electron 降低 **80%**
&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;

</td>
<td align="center">

### ⚡ 原生性能

基于 **Rust + Tauri v2** 构建<br>
启动速度快<br>
CPU 占用低
&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;

</td>
<td align="center">

### 🔒 安全可靠

完全开源<br>
无广告/无跟踪<br>
数据直连官方
&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;

</td>
</tr>
</table>

---

## ✨ 核心特性

### 🖥 桌面体验

```
✓ macOS 原生菜单栏            ✓ 窗口位置/大小记忆
✓ 完整键盘快捷键（可自定义）   ✓ 恢复最后阅读页面
✓ 多显示器支持                 ✓ 一键移动窗口
```

### 📖 阅读增强

<table>
<colgroup>
<col style="width: 50%">
<col style="width: 50%">
</colgroup>
<tr>
<td>

**🎨 界面优化**
- 🌓 深色模式 - 护眼舒适
- 📺 宽屏模式 - 沉浸阅读
- 🧹 隐藏边栏 - 纯净界面
- 🔍 缩放控制 - 自由调节
&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;

</td>
<td>

**⌨ 翻页控制**
- 🖱 触摸板双指滑动
- ⚡ 自动翻页（可调速）
- 👻 鼠标自动隐藏
- 🎯 精准进度显示
&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;

</td>
</tr>
</table>

### 🔌 插件化架构 <sup>v0.8.0 历史性更新</sup>

> 全新可插拔式插件系统，支持第三方适配器与自定义脚本

```
✓ 支持 .atrd 插件包安装/卸载     ✓ 微信读书支持安装、更新与卸载
✓ 标准化插件开发接口             ✓ 内置本地阅读(EPUB/TXT/MOBI/PDF)插件
✓ 插件级命名空间隔离             ✓ 配置命名空间与独立阅读位置
```

### 🛠 可视化插件编辑器 <sup>v0.9.0 新增</sup>

GitHub 版首次启动预装微信读书。商店版可前往「设置 → 内容与扩展 → 获取插件」，在艾特阅读官网下载后双击安装。微信读书独立插件适用于艾特阅读 2.2.5 及以上版本。

> 内置插件开发工具，无需外部 IDE 即可创建和编辑插件

<table>
<colgroup>
<col style="width: 50%">
<col style="width: 50%">
</colgroup>
<tr>
<td>

**📝 表单式配置**
- 基本信息（ID、名称、版本、描述）
- 站点配置（域名、URL 模式）
- 功能能力（宽屏、深色、翻页等）
&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;

</td>
<td>

**💻 代码编辑**
- TypeScript 语法高亮
- 多文件标签页切换
- 实时预览插件信息
&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;

</td>
</tr>
</table>

```
路径: 设置 → 内容与扩展 → 开发工具 → 新建扩展
```

### 🏪 多站点书店切换 <sup>v1.0.0 新增</sup>

> 以插件为数据源的多站点阅读器，一个壳切换多个书城

```
✓ 外部插件运行时加载               ✓「书店」菜单站内切换 + 当前站对勾
✓ 每个书店独立记住阅读进度          ✓ 卸载重装进度自动接回
✓ macOS 拦第三方追踪域名           ✓ 8 个官方在线书城插件按需安装与更新
```

### 📚 本地电子书阅读 <sup>v1.6.0 新增</sup>

> 内置「本地书屋」：TXT / EPUB / MOBI(AZW3) / PDF(文字版) 开箱即读，文件不出本机

```
✓ TXT 中文章节智能切分             ✓ EPUB 多级目录折叠导航
✓ MOBI/AZW3（无 DRM）直读        ✓ PDF 文字版提取重排
✓ 共用分页内核与沙箱消毒
✓ 双栏/单列切换与排版自定义        ✓ 阅读进度与章节位置记忆
✓ 深浅主题自由切换                 ✓ 沙箱渲染，禁用书籍内脚本
✓ 拖拽 TXT/EPUB/MOBI/PDF 直接打开  ✓ EPUB/MOBI 注册系统文件关联，双击即读
```

### 🎮 小米蓝牙遥控器 <sup>v2.0.0 新增</sup>

> 完整支持小米蓝牙遥控器全部按键，躺着也能畅快阅读

```
✓ 音量 + / − 上一页 / 下一页          ✓ 返回键切换阅读区域宽窄
✓ TV 键短按切书城 / 长按呼出切换浮层  ✓ 电源键一键摸鱼（隐藏窗口）
✓ 方向环翻页、上下切章，OK 切全屏     ✓ 菜单键短按显隐工具栏 / 长按打开目录
```

- macOS 首次使用需在「系统设置 → 隐私与安全性 → 输入监控」中允许艾特阅读；若想让遥控器音量键只翻页、不调整系统音量，还需允许「辅助功能」；键位图示见「设置 → 蓝牙遥控」
- 方向、确认、主页、菜单按键在各平台均可用；TV 键 Windows 同样支持；音量、返回、电源目前仅 macOS（Windows 键码在 kbdhid 翻译层被丢弃）；遥控器语音翻页当前仅 macOS 实现；Windows 可经 WinRT GATT 接入（代码骨架已备，等待有真机的开发者 PR 完成接线与验收）
- 按住语音键对遥控器说话即可语音翻页（macOS，仅支持二代（小米蓝牙遥控器 2 / 2 Pro）；不依赖「语音翻页」开关；首次使用会请求语音识别权限，仅按键时收音，本机识别不上传）；短按语音键可快速切换「语音翻页」开关
- 一代小米蓝牙语音遥控器在 Mac 配对下不暴露麦克风通道，语音翻页不可用

### 🔄 智能更新

- ✅ 启动后自动检测更新
- 📥 一键下载安装
- 🔔 新版本通知

---

## 🚀 快速开始

### 📥 下载安装

前往 [**Releases 页面**](https://github.com/dengcb/weixin-reader-desktop/releases/latest) 下载最新版本：

<table>
<tr>
<th width="40%">平台 / 芯片</th>
<th width="60%">下载文件</th>
</tr>
<tr>
<td>🍎 macOS Apple Silicon (M1/M2/M3/M4)</td>
<td><code>weixin-reader-x.x.x-macos-aarch64.dmg</code></td>
</tr>
<tr>
<td>💻 macOS Intel</td>
<td><code>weixin-reader-x.x.x-macos-x86_64.dmg</code></td>
</tr>
<tr>
<td>🪟 Windows x64 (Intel/AMD)</td>
<td><code>weixin-reader-x.x.x-windows-x86_64-setup.exe</code></td>
</tr>
<tr>
<td>🪟 Windows ARM64 (Snapdragon X)</td>
<td><code>weixin-reader-x.x.x-windows-aarch64-setup.exe</code></td>
</tr>
<tr>
<td>🐧 Linux x86_64 (Ubuntu 24.04+)</td>
<td><code>weixin-reader-x.x.x-linux-x86_64.deb</code></td>
</tr>
<tr>
<td>🐧 Linux ARM64</td>
<td><code>weixin-reader-x.x.x-linux-aarch64.deb</code></td>
</tr>
</table>

### 🐧 Linux

正式 release 通过 GitHub Actions 在 Ubuntu 24.04 原生构建 `.deb`（Debian/Ubuntu 系，x86_64 与 ARM64 双架构）并随 draft 发布（无自动更新：应用内「检查更新」会提示手动下载并打开 Releases 最新页）。仅提供 deb，不打包 AppImage/RPM/Flatpak；Arch 系下载每个 release 附带的 `PKGBUILD` 与 `weixin-reader.install` 后执行 `makepkg -si`（重打包同一份官方 deb，已按官方 SHA256SUMS 校验，步骤见 [Linux 使用与验收指南](docs/LINUX.md)）。自行构建时首次启动与 GitHub 桌面版一样预装微信读书：

```bash
sudo apt-get update
sudo apt-get install build-essential curl pkg-config libwebkit2gtk-4.1-dev libxdo-dev libssl-dev librsvg2-dev patchelf xdg-utils
bun install --frozen-lockfile
bun run build:linux
```

产物在 `src-tauri/target/release/bundle/`。PR/手动触发的 Linux CI 会运行原生测试并提供安装包供验收；正式 release 的 Linux 资产由 release workflow 的 `linux-x86_64` / `linux-aarch64` job 发布。发布前需完成真实账号登录和阅读验收；目前不承诺语音识别、小米遥控器专用 HID 或 Wayland 后台全局快捷键。

### 🪟 Windows 构建

正式版本通过 GitHub Actions 原生 runner 构建 x64 和 ARM64 两个 NSIS 安装包。需要自行打包的 Windows 开发者，在对应架构的 Windows 环境运行：

```bash
bun install --frozen-lockfile
# GitHub 版（首次启动预装微信读书）
bun run build:github --bundles nsis --target x86_64-pc-windows-msvc -- --locked
# 商店纯净版（默认打开本地书架）
bun run build:store --target x86_64-pc-windows-msvc -- --locked
```

构建 Windows ARM64 包时，将目标改为 `aarch64-pc-windows-msvc`。

---

## 🛠 开发指南

### 📋 环境准备

需要 [Rust](https://rustup.rs/) 和 [Bun](https://bun.sh/)：

```bash
git clone https://github.com/dengcb/weixin-reader-desktop.git
cd weixin-reader-desktop
bun install
```

### ⚡ 开发命令

```bash
# 🚀 启动开发模式（热重载 + 自动同步版本）
bun start

# 🔨 构建注入脚本
bun run build:inject

# 📦 完整构建
bun run build
```

### 🐛 调试构建

```bash
bun run debug        # 快速调试（ARM）
bun run debug:arm    # Apple Silicon
bun run debug:intel  # Intel
```

### 📤 发布打包

```bash
bun run release:all      # 正式构建 macOS ARM + Intel，生成发布元数据
bun run release:upload   # 创建 tag/draft、上传 macOS、触发 Windows x64 + ARM64 与 Linux x86_64 + ARM64 workflow
bun run release:status   # 查看 Windows workflow、资产、SHA-256 和 Authenticode
bun run release:publish  # 校验全部平台、生成 latest.json、输入完整 tag 后发布

正式版发布后，**Mirror release to R2** 把已发布文件镜像到 Cloudflare R2。应用从 `https://cdn.dengcb.net/reader/latest.json` 读清单，再从 `https://cdn.dengcb.net/reader/vX.Y.Z/` 下载安装包。清单里的平台地址仍写 GitHub Release，旧版本继续从 GitHub 下载；当前版本核对这条地址后才改走 CDN。补传或重试：Actions → Mirror release to R2，在默认分支填入已发布 tag。仓库 secrets 用 `R2_ACCESS_KEY_ID`、`R2_SECRET_ACCESS_KEY`，变量用 `R2_BUCKET`、`R2_ENDPOINT`。

bun run release:arm      # 单架构诊断构建，不能直接正式上传
bun run release:intel    # 单架构诊断构建，不能直接正式上传
bun run release:clear    # 清理本地发布文件
```

### ✅ 测试

```bash
bun test --isolate                            # TypeScript 前端（--isolate 必带，防跨文件状态泄漏）
cargo test --manifest-path src-tauri/Cargo.toml  # Rust 后端（Windows：加 --lib，dev 全目标有已知 LNK1241，见 test/README.md）
```

CI 在每次 push 时自动执行完整的质量门禁（版本检查 + typecheck + test + IPC 检查 + 插件静态体检 + build + inject.js 一致性校验 + Rust 测试）。

---

## 🏗 技术架构

### 📚 技术栈

<table>
<colgroup>
<col style="width: 15%">
<col style="width: 25%">
<col style="width: 60%">
</colgroup>
<tr>
<th>层级</th>
<th>技术</th>
<th>说明</th>
</tr>
<tr>
<td><b>前端</b></td>
<td>TypeScript + Bun</td>
<td>注入脚本开发、打包与 DOM 测试&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;</td>
</tr>
<tr>
<td><b>后端</b></td>
<td>Rust + Tauri v2</td>
<td>原生桌面能力与系统集成&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;</td>
</tr>
<tr>
<td><b>构建</b></td>
<td>Bun</td>
<td>极速包管理与脚本执行&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;</td>
</tr>
<tr>
<td><b>测试</b></td>
<td>Cargo + Bun Test</td>
<td>Rust、Bun DOM 与 Playwright 三层回归&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;</td>
</tr>
</table>

### 🎯 核心架构：脚本注入模式

```
┌──────────────────────────────────────────────────────────┐
│                      Tauri 应用                           │
├──────────────────────────────────────────────────────────┤
│                                                          │
│  ┌─────────────┐        IPC         ┌─────────────────┐  │
│  │             │◄──────────────────►│                 │  │
│  │  Rust 后端   │                    │  WebView 前端   │  │
│  │             │                    │                 │  │
│  │  • 原生菜单  │                    │  • inject.js    │  │
│  │  • 设置仓储  │                    │  • AppRuntime   │  │
│  │  • 多显示器  │                    │  • 状态同步      │  │
│  │  • 自动更新  │                    │                 │  │
│  │             │                    │                 │ │
│  └─────────────┘                    └────────┬────────┘ │
│                                              │          │
└──────────────────────────────────────────────│──────────┘
                                               │
                              ┌────────────────▼──────────────┐
                              │ 当前匹配的阅读网站（WeRead / 插件）│
                              └───────────────────────────────┘
```

### 🧩 前端运行时

`inject.ts` 只负责防重复注入并创建 `AppRuntime`。`AppRuntime` 是注入层唯一生命周期所有者，依次初始化设置、注册/加载插件、应用站点缩放、创建 Managers、监听插件热重载；页面销毁时按逆序释放资源。

站点能力统一为 `ReaderSiteRuntime`：微信读书与其他在线来源通过外部插件包装器接入。`PluginRegistry` / `PluginLoader` 是唯一站点来源，所有 Manager 只能经 `SiteContext` 获取当前运行时。

位于 `src/scripts/managers/` 目录：

<table>
<tr>
<th width="25%">管理器</th>
<th>核心职责</th>
</tr>
<tr>
<td><code>IPCManager</code></td>
<td>🎯 发布初始及后续路由、章节和标题状态</td>
</tr>
<tr>
<td><code>AppManager</code></td>
<td>🚀 恢复当前 URL 滚动位置，处理离开阅读页时的状态收口</td>
</tr>
<tr>
<td><code>MenuManager</code></td>
<td>📋 菜单状态同步，处理菜单动作</td>
</tr>
<tr>
<td><code>StyleManager</code></td>
<td>🎨 宽屏模式，隐藏工具栏，样式注入</td>
</tr>
<tr>
<td><code>ThemeManager</code></td>
<td>🌓 非原生暗色站点的深色模式兜底（声明 <code>nativeTheme</code> 的站点交由站点自管）</td>
</tr>
<tr>
<td><code>TurnerManager</code></td>
<td>📖 翻页控制器（含子模块：自动翻页、滑动翻页、鼠标隐藏、底部进度条）</td>
</tr>
<tr>
<td><code>RemoteManager</code></td>
<td>🎮 遥控器与键盘输入，统一发布翻页方向事件</td>
</tr>
<tr>
<td><code>LinkManager</code></td>
<td>🔗 链接收敛，外部链接统一处理（单窗口全局策略）</td>
</tr>
<tr>
<td><code>BookstoreSwitcherManager</code></td>
<td>🏪 书城短按切换（TV 短按切下一站；长按与 ⌘L 由壳层唤起独立浮层窗口）</td>
</tr>
<tr>
<td><code>TitleBarManager</code></td>
<td>🪟 响应壳层沉浸标题栏状态广播，控制 Windows 碰顶唤醒控件</td>
</tr>
<tr>
<td><code>ReadingPercentManager</code></td>
<td>📊 阅读页全书大概进度百分比徽章（锚点由插件运行时或 manifest 声明）</td>
</tr>
</table>

核心层还包括：

- `AppRuntime`：初始化、热重载和逆序销毁。
- `PluginRegistry` / `PluginLoader`：唯一站点注册与生命周期入口。
- `SiteContext`：当前 `ReaderSiteRuntime` 与可重启的双栏观察器。
- `SettingsStore`：前端合并视图、串行 patch、订阅与冲突重试；不直接读写文件。
- `EventBus` / `BaseManager`：有限状态历史和资源自动清理；瞬时翻页事件不保留历史。

### 🦀 Rust 后端

位于 `src-tauri/src/` 目录：

<table>
<tr>
<th width="25%">模块</th>
<th>核心职责</th>
</tr>
<tr>
<td><code>lib.rs</code></td>
<td>🎯 应用入口，插件初始化，脚本注入</td>
</tr>
<tr>
<td><code>commands.rs</code></td>
<td>🔌 IPC 命令定义（前后端通信接口）</td>
</tr>
<tr>
<td><code>menu.rs</code></td>
<td>📋 原生菜单构建，事件处理，多站点「书店」切换</td>
</tr>
<tr>
<td><code>sites.rs</code></td>
<td>🏪 站点首页 URL 解析（内置 + 外部插件）</td>
</tr>
<tr>
<td><code>tracker_blocker.rs</code></td>
<td>🚫 macOS 原生拦截第三方追踪域名（不拦网站自有代码）</td>
</tr>
<tr>
<td><code>remote_hid.rs</code> / <code>remote_hid_windows.rs</code></td>
<td>🎮 小米遥控器 HID 识别层（macOS IOHIDManager / Windows Raw Input）</td>
</tr>
<tr>
<td><code>remote_voice.rs</code> / <code>voice_turner.rs</code></td>
<td>🎤 ATVV 蓝牙语音流与语音翻页（当前 macOS；Windows 走 WinRT GATT，代码骨架已备，等待真机 PR）</td>
</tr>
<tr>
<td><code>media_key_suppressor.rs</code></td>
<td>🔇 遥控器音量键按住期间吞掉系统音量变化（macOS）</td>
</tr>
<tr>
<td><code>monitor.rs</code></td>
<td>🖥 多显示器支持，事件驱动检测</td>
</tr>
<tr>
<td><code>plugin_manager.rs</code> / <code>plugin_installer.rs</code></td>
<td>🔌 插件校验、确认安装、更新、卸载与运行时代码读取</td>
</tr>
<tr>
<td><code>local_books.rs</code> / <code>local_covers.rs</code></td>
<td>📚 本地电子书导入、TXT/EPUB/MOBI/PDF 读取与封面管理</td>
</tr>
<tr>
<td><code>boot_snapshot.rs</code> / <code>site_switch_mask.rs</code></td>
<td>⚡ 首绘引导快照会话内热刷新与内容层切站过场缩放抵消</td>
</tr>
<tr>
<td><code>bookstore_switcher_window.rs</code></td>
<td>🪟 应用自有书城切换独立浮层窗口与遥控 TV 长按判定</td>
</tr>
<tr>
<td><code>settings.rs</code></td>
<td>💾 schema v2 设置仓储、版本 patch、统一锁与原子替换</td>
</tr>
<tr>
<td><code>reading_progress.rs</code></td>
<td>📍 按站点/URL 独立保存滚动位置，每站点最多 10,000 条</td>
</tr>
<tr>
<td><code>update.rs</code></td>
<td>🔄 自动更新检查与安装</td>
</tr>
</table>

### 🔌 Tauri 插件

```
tauri-plugin-opener        → 外部链接处理
tauri-plugin-dialog        → 插件选择、导出与原生确认对话框
tauri-plugin-window-state  → 各窗口位置与尺寸持久化
tauri-plugin-log           → 2 MiB 单文件、最多 3 份日志
tauri-plugin-updater       → 从 cdn.dengcb.net 检查并下载已签名更新，重启安装
tauri-plugin-global-shortcut → 摸鱼键全局热键（窗口隐藏后仍可响应）
tauri-plugin-single-instance → 单实例与 .atrd 文件关联分发（Windows/Linux）
```

---

## 📖 文档

- 🔌 [第三方插件开发指南](docs/PLUGIN_DEVELOPMENT.md) - Manifest、自声明规范、代码与样式组织、构建测试和社区验收
- 🏗 [插件与站点架构](docs/PLUGIN_ARCHITECTURE.md) - `ReaderSiteRuntime`、插件运行时与开发约束
- 🔁 [事件与生命周期](docs/EVENT_BUS_REFACTOR.md) - EventBus、BaseManager 与资源清理规范
- 🔐 [Tauri 2.11 与 IPC](docs/TAURI_2_11_UPGRADE.md) - Capability 拆分和命令一致性规则
- 🧭 [WebKit 兼容红线](docs/WEBKIT_COMPATIBILITY.md) - Safari 15.x 基线与共享构建守卫
- 🧪 [测试指南](docs/TESTING.md) - 当前测试结构与必要质量门禁
- ✍️ [软件签名](docs/CODE_SIGNING_POLICY.md) - Windows 签名角色、来源与发布约束
- 📘 [2026 架构重构记录](docs/ARCHITECTURE_REFACTOR_2026.md) - 本次重构的动机、改动和兼容边界

---

## ⚠ 免责声明

> 本项目仅为个人学习和使用的第三方客户端，与各在线阅读平台的运营方均无任何关联

<table>
<colgroup>
<col style="width: 33%">
<col style="width: 33%">
<col style="width: 33%">
</colgroup>
<tr>
<td align="center">

### ✅ 承诺

无隐私收集<br>
无广告植入<br>
无商业用途<br>
&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;

</td>
<td align="center">

### 🗄 数据来源

网页内容由各官方书城站点直接加载<br>
**本地电子书仅读取本机文件**
&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;

</td>
<td align="center">

### 🙏 声明

仅供学习交流<br>
请支持正版<br>
遵守相关法律法规<br>
&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;&emsp;

</td>
</tr>
</table>

---

## 🙏 致谢

Windows 代码签名由 [SignPath Foundation](https://signpath.org/) 免费提供 —— 感谢他们为开源项目消除 SmartScreen "未知发布者" 警告。

本地 EPUB 与 MOBI/AZW3 阅读使用 [foliate-js](https://github.com/johnfactotum/foliate-js) 核心模块，采用 MIT License。第三方许可见 [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md)。

---

## 📄 开源协议

[MIT License](LICENSE) © 2026

---

## ☕ 赞赏支持

本项目完全开源免费，打赏纯属自愿，不影响任何功能的使用。若它确实帮到了你，一杯咖啡的心意就足够了。

<div align="center">
  <img src=".github/assets/sponsor.png" alt="微信赞赏码" width="200">
  <br>
  <sub>微信扫码赞赏</sub>
</div>

---

<div align="center">

**Built with ❤ using Rust & Tauri**

<sub>如果这个项目对你有帮助，请给个 ⭐ Star 支持一下！</sub>

</div>
