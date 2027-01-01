<div align="center">
  <a href="screen.jpg"><img src=".github/assets/atreader-hero.webp" width="1080" alt="艾特阅读 · 一个安静的桌面阅读窗口。点击查看微信读书深色模式的完整截图。"></a>
  <p>
    <a href="https://github.com/dengcb/weixin-reader-desktop/releases/latest"><img src="https://img.shields.io/badge/release-v2.4.0-23784d?style=flat-square&amp;label=%E4%B8%8B%E8%BD%BD" alt="下载最新版"></a>
    <a href="#下载安装"><img src="https://img.shields.io/badge/macOS-285945?style=flat-square&logo=apple&logoColor=white" alt="macOS"></a>
    <a href="#下载安装"><img src="https://img.shields.io/badge/Windows-285945?style=flat-square&amp;logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCI%2BPHBhdGggZmlsbD0id2hpdGUiIGQ9Ik0wIDBoMTF2MTFIMHpNMTMgMGgxMXYxMUgxM3pNMCAxM2gxMXYxMUgwek0xMyAxM2gxMXYxMUgxM3oiLz48L3N2Zz4%3D" alt="Windows"></a>
    <a href="#下载安装"><img src="https://img.shields.io/badge/Linux-285945?style=flat-square&logo=linux&logoColor=white" alt="Linux"></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/MIT-285945?style=flat-square" alt="MIT License"></a>
  </p>
  <p>
    <a href="https://reader.dengcb.com/">官网</a> ·
    <a href="#下载安装"><strong>下载安装</strong></a> ·
    <a href="https://reader.dengcb.com/#plugins">获取书城插件</a> ·
    <a href="#开发指南">开发指南</a> ·
    <a href="#技术架构">技术架构</a> ·
    <a href="#-赞赏支持">赞赏支持</a>
  </p>
</div>

**艾特阅读**把在线书城和本地书架放进同一个窗口。从微信读书切到番茄小说追几章，回来时依然能接着读。

切换书城时，按住 <kbd>⌘</kbd>（Windows 和 Linux 上按住 <kbd>Ctrl</kbd>），轻按 <kbd>L</kbd> 依次选书城，松手即可切换。

## 能读什么

| 微信读书 | 更多在线书城 | 本地电子书 |
| :--- | :--- | :--- |
| GitHub 版首次启动时已装好微信读书插件，登录后就能打开自己的书架。 | 番茄小说、起点中文、七猫小说、掌阅、多看、得到和 Zread，用哪家就装哪家。 | 把 TXT、EPUB、无 DRM 的 MOBI / AZW3 或文字版 PDF 拖进窗口，文件留在本机。 |

## 怎么读更舒服

| 专心看书 | 换个姿势翻页 | 自己调排版 |
| :--- | :--- | :--- |
| 切到深色模式，隐藏工具栏和光标。屏幕够宽时，还可以加宽阅读区域。 | 用方向键或触控板翻页，也可以设好自动翻页间隔，或拿起小米蓝牙遥控器。 | 本地图书可切换单栏和双栏，调整字体与行距。文字版 PDF 会提取正文重新排版。 |

<details>
<summary><strong>如何添加书城？</strong></summary>

商店版默认打开本地书架。要读在线书城，从「设置 → 内容与扩展 → 获取插件」打开[插件下载页](https://reader.dengcb.com/#plugins)，双击下载的 `.atrd` 文件，确认安装。GitHub 版也可以用同样的方法添加其他书城。微信读书独立插件需要艾特阅读 2.2.5 或更高版本。

各书城支持的阅读功能有所不同。想自己适配站点，可以在「设置 → 内容与扩展 → 开发工具」中新建扩展，参考[插件开发指南](docs/PLUGIN_DEVELOPMENT.md)。

</details>

<details>
<summary><strong>小米蓝牙遥控器怎么用？</strong></summary>

配对后，按左右键翻页，上下键切章，确认键切换全屏。短按 TV 键切到下一个书城，长按呼出书城列表。完整键位图见「设置 → 蓝牙遥控」。

- **macOS**：在「系统设置 → 隐私与安全性」中允许「输入监控」。若要拦截系统音量键和电源键，还需允许「辅助功能」。小米蓝牙遥控器 2 / 2 Pro 支持按住语音键说「翻页」，首次使用需授权语音识别。语音在本机识别。
- **Windows**：二代遥控器（RC003）的音量键和返回键不可用，暂不支持通过遥控器麦克风翻页。
- **Linux**：可用系统识别为方向键的按键翻页，暂不支持小米专用按键和语音翻页。

</details>

## 下载安装

打开[最新发布页](https://github.com/dengcb/weixin-reader-desktop/releases/latest)，在 **Assets** 中按系统和芯片选择安装包。文件名中的 `x.x.x` 代表版本号。

| 系统 | 芯片 | 安装包 |
| :--- | :--- | :--- |
| macOS | Apple 芯片（M 系列） | `weixin-reader-x.x.x-macos-aarch64.dmg` |
| macOS | Intel | `weixin-reader-x.x.x-macos-x86_64.dmg` |
| Windows | Intel / AMD（x64） | `weixin-reader-x.x.x-windows-x86_64-setup.exe` |
| Windows | ARM64（如骁龙 X） | `weixin-reader-x.x.x-windows-aarch64-setup.exe` |
| Linux | x86_64 | `weixin-reader-x.x.x-linux-x86_64.deb` |
| Linux | ARM64 | `weixin-reader-x.x.x-linux-aarch64.deb` |

<details>
<summary><strong>不确定该下载哪一个？</strong></summary>

- **Mac**：打开苹果菜单 → 关于本机。看到「芯片」和 M 系列型号，选 `macos-aarch64`。看到 Intel 处理器，选 `macos-x86_64`。
- **Windows**：打开「设置 → 系统 → 系统信息」，查看「系统类型」中的处理器架构，按 x64 或 ARM64 选择。
- **Linux**：运行 `uname -m` 查看架构。Debian / Ubuntu 系使用 `.deb`，Arch 系使用同一版本附带的 `PKGBUILD` 和 `weixin-reader.install`，在两份文件所在目录执行 `makepkg -si`。Linux 需手动更新，详见 [Linux 安装与更新指南](docs/LINUX.md)。

</details>

## 开发指南

<details>
<summary><strong>从源码运行与测试</strong></summary>

先安装 [Rust](https://rustup.rs/) 和 [Bun](https://bun.sh/)，并准备好 [Tauri 对应平台的系统依赖](https://v2.tauri.app/start/prerequisites/)。Linux 依赖见下方「分平台构建」。

```bash
git clone https://github.com/dengcb/weixin-reader-desktop.git
cd weixin-reader-desktop
bun install --frozen-lockfile
bun run start
```

**前端构建与检查**

```bash
bun run build:inject   # 只构建注入脚本
bun run build          # 构建全部前端资源
bun run check:version
bun run typecheck
bun test --isolate
bun run check:ipc
bun run check:plugins
cargo test --manifest-path src-tauri/Cargo.toml
```

前端测试按文件隔离，避免全局状态互相影响。Windows 若遇到链接错误 `LNK1241`，可给 Rust 测试命令加 `--lib`，详见 [Windows 测试说明](test/README.md)。更多检查见[测试指南](docs/TESTING.md)。

</details>

<details>
<summary><strong>分平台构建 · macOS、Windows、Linux</strong></summary>

**macOS**

```bash
bun run debug        # 快速调试（ARM）
bun run debug:arm    # Apple Silicon
bun run debug:intel  # Intel
```

**Windows**

在对应架构的 Windows 环境构建 NSIS 安装包。以下示例面向 x64，ARM64 请将目标替换为 `aarch64-pc-windows-msvc`。

```bash
bun install --frozen-lockfile
# GitHub 版（首次启动预装微信读书）
bun run build:github --bundles nsis --target x86_64-pc-windows-msvc -- --locked
# 商店纯净版（默认打开本地书架）
bun run build:store --target x86_64-pc-windows-msvc -- --locked
```

**Linux**

正式版在 Ubuntu 24.04 上构建 x86_64 和 ARM64 两种 `.deb` 包。自行构建时，首次启动也会预装微信读书。

```bash
sudo apt-get update
sudo apt-get install build-essential curl pkg-config libwebkit2gtk-4.1-dev libxdo-dev libssl-dev librsvg2-dev patchelf xdg-utils
bun install --frozen-lockfile
bun run build:linux
```

安装包位于 `src-tauri/target/release/bundle/`。发布前需用真实账号验证登录与阅读。Linux 暂不保证小米遥控器专用 HID、语音识别或 Wayland 后台全局快捷键可用。

</details>

<details>
<summary><strong>维护者发布流程与更新镜像</strong></summary>

```bash
bun run release:all      # 正式构建 macOS ARM + Intel，生成发布元数据
bun run release:upload   # 创建 tag/draft、上传 macOS、触发 Windows x64 + ARM64 与 Linux x86_64 + ARM64 workflow
bun run release:status   # 查看 Windows workflow、资产、SHA-256 和 Authenticode
bun run release:publish  # 校验全部平台、生成 latest.json、输入完整 tag 后发布
bun run release:arm      # 单架构诊断构建，不能直接正式上传
bun run release:intel    # 单架构诊断构建，不能直接正式上传
bun run release:clear    # 清理本地发布文件
```

发布后，**Mirror release to R2** 工作流将文件镜像到 Cloudflare R2。应用读取 [更新清单](https://cdn.dengcb.net/reader/latest.json)，核对清单中的 GitHub Release 地址后从 `https://cdn.dengcb.net/reader/vX.Y.Z/` 下载安装包。旧版本仍可从 GitHub 下载。

如需补传，在 Actions 中选择 **Mirror release to R2**，从默认分支运行并填写已发布的标签。仓库密钥为 `R2_ACCESS_KEY_ID`、`R2_SECRET_ACCESS_KEY`，变量为 `R2_BUCKET`、`R2_ENDPOINT`。插件在线更新的索引与 `.atrd` 包由 **Mirror plugin updates to R2** 工作流在 `plugins/` 内容变更合入 main 时自动镜像到 `https://cdn.dengcb.net/reader/plugins/`（客户端插件更新源的第一顺位），也可在 Actions 中手动运行补传。

</details>

## 技术架构

<details>
<summary><strong>展开查看运行原理、源码目录与开发文档</strong></summary>

艾特阅读用 **Rust + Tauri 2** 管理桌面窗口，用 **TypeScript** 实现阅读交互。在线书城和本地书架共用一个主窗口，页面通过受权限控制的 IPC 调用桌面能力。

### 打开一本书时

- **在线阅读**：主窗口加载书城网页。[注入入口](src/scripts/inject.ts) 创建 `AppRuntime`，由站点插件识别阅读页、目录和翻页控件。各功能模块通过 `SiteContext` 获取当前站点的能力。
- **本地阅读**：Rust 打开文件，通过 `atreader://` 提供本地页面。[本地阅读器](src/local-reader/) 解析章节、排版和分页，EPUB 内容经过消毒后在沙箱中呈现。
- **切换书城**：原生菜单或遥控器唤起[书城列表](src-tauri/src/bookstore_switcher_window.rs)。选定书城后，主窗口切换页面，阅读位置按站点和网址分别保存。

### 从哪里开始读源码

| 想了解的功能 | 源码入口 | 相关文档 |
| :--- | :--- | :--- |
| 接入新书城 | [官方插件](plugins/) · [共享模块](plugins/shared/) · [插件模板](src/plugins/template/) | [插件开发指南](docs/PLUGIN_DEVELOPMENT.md) |
| 站点识别与插件生命周期 | [运行时](src/scripts/core/) · [插件管理](src-tauri/src/plugin_manager.rs) · [安装与校验](src-tauri/src/plugin_installer.rs) | [插件架构](docs/PLUGIN_ARCHITECTURE.md) |
| 宽屏、主题、翻页与菜单同步 | [功能模块](src/scripts/managers/) · [翻页控制](src/scripts/managers/turner/) | [事件与生命周期](docs/EVENT_BUS_REFACTOR.md) |
| 本地文件与阅读进度 | [文件导入](src-tauri/src/local_books.rs) · [封面](src-tauri/src/local_covers.rs) · [阅读位置](src-tauri/src/reading_progress.rs) | [WebKit 兼容性](docs/WEBKIT_COMPATIBILITY.md) |
| 窗口、原生菜单与权限 | [应用入口](src-tauri/src/lib.rs) · [菜单](src-tauri/src/menu.rs) · [IPC 命令](src-tauri/src/commands.rs) · [权限配置](src-tauri/capabilities/) | [Tauri 与 IPC](docs/TAURI_2_11_UPGRADE.md) |
| 遥控器与语音翻页 | [按键处理](src-tauri/src/remote_actions.rs) · [语音输入](src-tauri/src/remote_voice.rs) · [翻页识别](src-tauri/src/voice_turner.rs) | [蓝牙遥控器](docs/BLUETOOTH_REMOTE_EXPLORATION.md) |
| 测试、签名与更新 | [测试用例](test/) · [发布脚本](src/scripts/release.ts) · [更新检查](src-tauri/src/update.rs) | [测试指南](docs/TESTING.md) · [签名政策](docs/CODE_SIGNING_POLICY.md) |

### 状态与资源管理

`AppRuntime` 负责初始化、插件热重载和逆序销毁。`PluginRegistry` 与 `PluginLoader` 管理站点注册和加载。`EventBus` 分发状态变化，翻页这类一次性操作不会在重新订阅时重放。

前端的 `SettingsStore` 串行提交局部更新，冲突时重试。[Rust 设置模块](src-tauri/src/settings.rs) 负责加锁和原子写入。窗口位置、快捷键、文件关联和自动更新等系统能力由桌面端管理。

早期设计取舍见 [2026 年架构重构记录](docs/ARCHITECTURE_REFACTOR_2026.md)。

</details>

## 关于项目

艾特阅读是免费开源的第三方客户端，与各在线阅读平台的运营方无关联。在线内容直接从各书城官网加载，本地电子书只在本机读取。应用不收集个人隐私信息，不植入广告，不作商业用途。请遵守相关法律法规，支持正版。

- **开源许可** · [MIT License](LICENSE) © 2027
- **本地阅读** · EPUB 和 MOBI/AZW3 阅读使用 [foliate-js](https://github.com/johnfactotum/foliate-js) 核心模块，采用 MIT 许可。详见[第三方许可](THIRD-PARTY-NOTICES.md)。

## ☕ 赞赏支持

如果艾特阅读陪你读完了一本喜欢的书，欢迎给项目点一颗 Star，或用微信扫码赞赏。所有功能都可以免费使用。

<p align="center">
  <img src=".github/assets/sponsor.png" alt="微信赞赏码" width="180">
</p>

---

<div align="center">

**Built with ❤ using Rust & Tauri**

</div>
