# Linux 使用与验收

Linux 版本复用 Tauri 桌面应用与现有阅读插件，使用 WebKitGTK 4.1。此适配针对 issue #27；当前作为实验性平台提供构建和验收入口，尚需维护者确认后发布。

## 构建与安装

构建基线为 Ubuntu 24.04 x86_64；Ubuntu 20.04 不提供此版本所需的 WebKitGTK 4.1。AppImage 也有构建系统 glibc 基线，不能用于绕过旧发行版兼容性要求。

安装仓库要求的 Bun 和 Rust（版本见 `package.json` / `rust-toolchain.toml`），然后运行：

```sh
sudo apt-get update
sudo apt-get install build-essential curl pkg-config libwebkit2gtk-4.1-dev libxdo-dev libssl-dev librsvg2-dev patchelf xdg-utils
bun install --frozen-lockfile
bun run build:linux
```

Linux 使用合法的 ASCII 包名 `weixin-reader`，桌面入口和应用界面保留中文名称。桌面入口的 `%F` 参数负责把文件管理器选中的图书/插件传给单实例处理器。

`build:linux` 合并 GitHub 分发配置与 Linux 打包配置：预装微信读书，生成 `.deb` 和 `.AppImage`，无需维护者签名私钥即可构建。不会生成未经签名的自动更新产物。Linux CI 的 artifact 仅供验收，不会自动向 Releases 发布或修改更新清单。

安装 Debian 包：

```sh
sudo apt install ./src-tauri/target/release/bundle/deb/*.deb
```

AppImage 需先赋予执行权限。系统缺少 FUSE 时可使用 AppImage 自带的 `--appimage-extract-and-run`；不要用 root 启动阅读器，也不要关闭 WebKit 沙箱。

## 功能边界

- 在线书城、插件、本地电子书、宽屏、隐藏工具栏、自动翻页、进度保存复用现有实现。
- Linux 使用 WebKitGTK 原生 User-Agent，避免伪装 Chromium 后网站选择错误的浏览器能力。
- 沉浸模式提供顶边悬浮窗口按钮和拖拽区；恢复原生标题栏后移除悬浮控件。
- 首绘引导快照随设置和插件更新热替换，只删除本模块自己的脚本，保留 Tauri IPC 与其他初始化脚本。
- `.atrd`、EPUB、MOBI/AZW3 文件关联与单实例复用现有桌面处理逻辑。
- 普通蓝牙键盘/遥控器发出的方向键可用于前台翻页；Linux 暂无小米专用 HID、ATVV 麦克风和原生语音识别后端，设置页禁用语音开关，并保留标准遥控按键开关。
- Ctrl+反引号的后台唤出依赖 X11 全局快捷键；Wayland 下受桌面合成器限制，注册失败会记日志。可再次启动应用，由单实例回调唤出隐藏的原窗口，不承诺 Wayland 后台快捷键。
- Linux 签名自动更新尚未接入正式发布流程；使用安装包手动升级，保留用户数据。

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

`.github/workflows/linux.yml` 在 Ubuntu 24.04 执行原生测试并打包 `.deb` / AppImage，PR 不需要发布密钥。完整 Linux 打包与原生测试只在 pull request 和手动触发时运行；push 到 main 的轻量质量检查由 `.github/workflows/ci.yml` 承担。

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

构建与打包参考：[Tauri Linux 环境要求](https://v2.tauri.app/start/prerequisites/)、[AppImage 分发](https://v2.tauri.app/distribute/appimage/)、[Debian 分发](https://v2.tauri.app/distribute/debian/)。
