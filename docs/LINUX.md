# Linux 使用与验收

Linux 版本复用 Tauri 桌面应用与现有阅读插件，使用 WebKitGTK 4.1。此适配针对 issue #27；x86_64 与 ARM64 的 `.deb`（Debian/Ubuntu 系）随正式 release 由 GitHub Actions 构建并发布（见「发布」），仅提供 deb，Arch 系用仓库内 `packaging/arch/PKGBUILD` 重打包同一份 deb（见「Arch 安装」）；Wayland 后台快捷键仍不在承诺范围。

## 构建与安装

构建基线为 Ubuntu 24.04（x86_64 / ARM64 原生构建，不做交叉编译）；Ubuntu 20.04 不提供此版本所需的 WebKitGTK 4.1，更老的发行版不兼容。

安装仓库要求的 Bun 和 Rust（版本见 `package.json` / `rust-toolchain.toml`），然后运行：

```sh
sudo apt-get update
sudo apt-get install build-essential curl pkg-config libwebkit2gtk-4.1-dev libxdo-dev libssl-dev librsvg2-dev patchelf xdg-utils
bun install --frozen-lockfile
bun run build:linux
```

Linux 使用合法的 ASCII 包名 `weixin-reader`，桌面入口和应用界面保留中文名称。桌面入口的 `%F` 参数负责把文件管理器选中的图书/插件传给单实例处理器。

`build:linux` 合并 GitHub 分发配置与 Linux 打包配置：预装微信读书，生成 `.deb`，无需维护者签名私钥即可构建；仅打 deb，不生成 AppImage/RPM/Flatpak，也不生成未经签名的自动更新产物。PR/手动触发的 Linux CI artifact 仅供验收；正式 release 的 Linux 资产由 `.github/workflows/release.yml` 的 `linux-x86_64` job 构建并上传到 draft，不修改更新清单。

安装 Debian 包：

```sh
sudo apt install ./src-tauri/target/release/bundle/deb/*.deb
```

不要用 root 启动阅读器，也不要关闭 WebKit 沙箱。

## Arch 安装（PKGBUILD）

`packaging/arch/PKGBUILD` 不从源码构建，而是下载并重打包官方 release 的同名 `.deb`，因此双架构产物与 Debian 系完全一致。这两个文件随每个 release 一起发布，按版本下载即可，无需克隆仓库：

```sh
mkdir weixin-reader && cd weixin-reader
base=https://github.com/dengcb/weixin-reader-desktop/releases/download/v<版本>
curl -LO "$base/PKGBUILD"
curl -LO "$base/weixin-reader.install"
makepkg -si
```

也可以克隆仓库对应 tag 后在 `packaging/arch/` 里执行 `makepkg -si`。请用已发布版本的 tag：main 上的 `pkgver` 可能超前于最新 release，此时下载会 404。

- `prepare()` 用随 release 发布的 `weixin-reader-<version>-linux-<arch>-SHA256SUMS.txt` 核对 deb 哈希，`sha256sums_*` 保持 `SKIP`；提交 AUR 时需把两处 `SKIP` 换成实际哈希。
- 依赖映射为 Arch 包 `webkit2gtk-4.1` 与 `gtk3`；`optdepends` 提供 `xdg-utils`（默认浏览器打开外链）、`desktop-file-utils` 与 `shared-mime-info`（刷新桌面数据库与 `.atrd` 关联）。
- `weixin-reader.install` 在安装、升级、卸载后刷新桌面数据库、MIME 数据库与图标缓存。
- `pkgver` 由 `bun run sync-version` 随 `package.json` 同步，`bun run check:version` 会拦截漂移；`release:upload` 会上传这两个文件，`release:publish` 校验它们存在。
- 升级方式与 deb 一致：重新下载新版本的 `PKGBUILD` 后 `makepkg -si`，应用内「检查更新」只提示手动下载。

## 功能边界

- 在线书城、插件、本地电子书、宽屏、隐藏工具栏、自动翻页、进度保存复用现有实现。
- Linux 使用 WebKitGTK 原生 User-Agent，避免伪装 Chromium 后网站选择错误的浏览器能力。
- 沉浸模式提供顶边悬浮窗口按钮和拖拽区；恢复原生标题栏后移除悬浮控件。
- 首绘引导快照随设置和插件更新热替换，只删除本模块自己的脚本，保留 Tauri IPC 与其他初始化脚本。
- `.atrd`、EPUB、MOBI/AZW3 文件关联与单实例复用现有桌面处理逻辑。
- 普通蓝牙键盘/遥控器发出的方向键可用于前台翻页；Linux 暂无小米专用 HID、ATVV 麦克风和原生语音识别后端，设置页禁用语音开关，并保留标准遥控按键开关。
- Ctrl+反引号依赖窗口焦点（菜单快捷键）或 X11 全局热键：Wayland 下能隐藏，但隐藏后收不到按键，Ctrl+反引号无法唤回（issue #34 实测，Ubuntu 26.04）；唤回方式是点桌面图标或再次启动应用，由单实例回调把主窗口唤回前台。不承诺 Wayland 后台快捷键，全局热键注册失败会记日志。
- Linux 不接自动更新（`createUpdaterArtifacts: false`，`latest.json` 不含 Linux 平台，后台 updater 循环不启动，「自动获取更新」开关禁用）；从 Releases 下载新 `.deb` 手动升级（Arch 重新 `makepkg -si`），保留用户数据。应用内「检查更新」会提示手动下载，并打开 Releases 最新版本页。

## 自动检查

```sh
bun run typecheck
bun test --isolate
bun run check:ipc
bun run check:plugins
bun run build
# 无显示环境需安装 xvfb、xauth、dbus-x11
# 有桌面会话可直接运行 cargo test
dbus-run-session -- xvfb-run -a cargo test --manifest-path src-tauri/Cargo.toml --locked
```

`.github/workflows/linux.yml` 在 Ubuntu 24.04 执行原生测试并打包 `.deb`，PR 不需要发布密钥。完整 Linux 打包与原生测试只在 pull request 和手动触发时运行；push 到 main 的轻量质量检查由 `.github/workflows/ci.yml` 承担。

## 发布

正式 release 的 Linux 资产走 `.github/workflows/release.yml` 的 `linux-x86_64` 与 `linux-aarch64` 两个 job，与 Windows job 同构且都是最小构建（无测试、无签名）：校验 tag 与 `release-metadata.json` → `bun run build:linux` → `scripts/stage-linux-release.ts`（`STAGE_PLATFORM` / `STAGE_TARGET` 区分架构）整理命名/尺寸/SHA-256 → 只上传到既有 draft。两个 job 都不需要任何签名密钥，也不挂 secrets environment；ARM64 使用 GitHub 原生 `ubuntu-24.04-arm` runner。该链路已用本地 Docker（linux/aarch64 原生容器）复刻验证：arm64 deb 构建、SHA-256 校验、dpkg 安装与原生 E2E 全部通过。

- 资产命名：`weixin-reader-<version>-linux-x86_64.deb`、`weixin-reader-<version>-linux-aarch64.deb`、对应 `-SHA256SUMS.txt` 与 `linux-x86_64` / `linux-aarch64` 的 `-release-info.json`。
- 仅提供 deb（覆盖 Debian/Ubuntu 主流），Arch 走仓库内 PKGBUILD 重打包同一份 deb；不打包 AppImage/RPM/Flatpak，避免多打包链维护。
- staging 脚本拒绝任何 `.sig` updater 签名产物进入 Linux 资产（Linux 不接自动更新）。
- `bun run release:upload` 触发的 workflow 同时包含 Windows 与 Linux job；`release:status` 展示 Linux 资产哈希；`release:publish` 校验 Linux 元数据与资产齐备后才发布，但 `latest.json` 仍只含 macOS/Windows 四平台。
- Linux 用户手动下载新安装包升级；发布说明会自动附带 Linux 下载与手动升级提示。

## 发布前人工验收

以下项目需要真实桌面、账号或硬件确认，不能由 DOM 模拟测试代替。请分别记录发行版、桌面、X11/Wayland、WebKitGTK 版本、包格式和结果：

- [ ] 安装、启动、窗口图标、中文显示、退出、重启后尺寸与设置恢复。
- [ ] 微信读书扫码登录、重启后登录态、书架与阅读进度同步。
- [ ] 键盘翻页、宽屏、工具栏、阅读导航栏、自动翻页及离开阅读页后停止。
- [ ] 沉浸模式顶边按钮、拖动、最大化/还原、F11 进入与退出全屏。
- [ ] Ctrl+反引号隐藏/唤出；快捷键冲突后仍可启动；Wayland 记录受限行为。
- [ ] TXT、EPUB、MOBI/AZW3、带文字层 PDF 导入、翻页、关闭后恢复位置。
- [ ] `.atrd` 安装、启停、热更新、设置改动后的下一次导航无过期首绘样式。
- [ ] 外部链接交给默认浏览器、文件关联冷启动/已启动两条路径。
- [ ] HiDPI、双屏、深浅主题与长时间阅读。

执行结果另见 PR 中的验证记录；未勾选项不视为已验收。

## 原生 WebKitGTK 冒烟测试

此测试实际启动编译后的 Tauri 应用，使用隔离的用户数据目录导入一份临时 TXT，检查正文渲染、真实 IPC、沉浸控件的创建与清理，以及特权动作拒绝。无需微信账号，不改变已有阅读数据。

```sh
sudo apt-get install webkit2gtk-driver xvfb xauth dbus-x11 fonts-noto-cjk
cargo install tauri-driver --version 2.2.0 --locked
dbus-run-session -- xvfb-run -a python3 e2e/tests/test_linux_native.py src-tauri/target/release/weixin-reader
```

测试结束输出截图与日志所在的临时目录。可用 `--driver /path/to/tauri-driver` 指定驱动，`--port` 指定一对相邻端口。CI 也执行此测试。

当前验证：Ubuntu 24.04 x86_64 容器、WebKitGTK 2.52.6，671 个 Bun 测试、162 个 Rust 测试及上述原生冒烟测试通过。旧版宿主 Docker 的 seccomp 不允许新 glibc 的 `close_range` 时，原生自动化需单独处理容器运行环境；这不属于应用的启动参数，不应关闭 WebKit 沙箱。

尚未验证：真实微信扫码登录/账号进度同步、长时间在线阅读、实体蓝牙遥控器、真实 Wayland 桌面、多显示器、安装包签名升级，以及 macOS/Windows 真机回归。它们不能由模拟测试或一次原生启动替代。

构建与打包参考：[Tauri Linux 环境要求](https://v2.tauri.app/start/prerequisites/)、[Debian 分发](https://v2.tauri.app/distribute/debian/)。
