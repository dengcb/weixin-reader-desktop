# Rust 测试说明

Rust 测试以源码内单元测试为主，另保留 `src-tauri/tests/plugin_test.rs` 集成测试。

## 运行

从仓库根目录执行：

```bash
cargo test --manifest-path src-tauri/Cargo.toml --locked
cargo test --manifest-path src-tauri/Cargo.toml --test plugin_test
cargo test --manifest-path src-tauri/Cargo.toml -- --nocapture
```

> Windows dev profile 全目标存在已知 `LNK1241` 冲突，请使用 `cargo test --manifest-path src-tauri/Cargo.toml --lib`（详见 `test/README.md`）。

当前结果（2026-11-30）：**162 个单元测试、6 个集成测试通过**；1 个真实 macOS 显示会话测试 `ignored`。

## 覆盖

- `settings.rs`：schema v2、并发版本 patch、原子写入、失败恢复与来源启停。
- `reading_progress.rs`：按 URL 独立存储、siteId、数量上限、原子失败和真实 Tauri 窗口/域名 scope。
- `plugin_manager.rs` / `plugin_installer.rs` / `plugin_updates.rs`：路径、ZIP、symlink、异常包限制、替换回滚、卸载保留进度与插件版本更新比较。
- `commands.rs`：DNS label、编辑器写入防护、运行时域名/窗口边界、manifest 驱动的 `readerBoot` 快照、沉浸标题栏判定与真实 Tauri IPC metadata 分发。
- `boot_snapshot.rs`：`__ATREADER_BOOT__` 标记脚本构建、`launchedAt` 稳定保留与内容哈希去重。
- `site_switch_mask.rs` / `bookstore_switcher_window.rs`：切站过场缩放抵消公式、独立浮层窗口创建、TV 长短按分流。
- `local_books.rs` / `local_covers.rs`：本地 TXT/EPUB/MOBI/PDF 解析、沙箱条目校验、进度防回退与封面嗅探。
- `remote_hid.rs` / `remote_hid_windows.rs` / `voice_turner.rs` / `atvv_core.rs`：蓝牙遥控 HID/Raw Input 映射、语音翻页冷却与 N-best 救援、ATVV 帧解码。
- `lib.rs` / `sites.rs` / `menu.rs` / `menu_model.rs` / `font_cache.rs`：启动目标恢复、站点排序/首页解析、菜单状态模型、缩放邻级与字体磁盘缓存白名单。
- `update.rs` / `monitor.rs`：自动更新定时策略与多显示器纯坐标计算（真机显示器名称单独作为 `ignored` 测试）。
- `plugin_test.rs`：插件 manifest、站点配置和基础结构反序列化。

新的测试应尽量放在被测模块内，直接验证生产私有函数和持久化边界。

## 真机测试

```bash
cargo test --manifest-path src-tauri/Cargo.toml \
  monitor::tests::test_get_macos_display_names_not_empty \
  -- --ignored --nocapture
```

无头 CI 不应运行该测试。普通单元测试不能证明实际显示器、窗口、远程 ACL、更新安装或原生菜单行为。

完整门禁见 [测试与验收指南](../../docs/TESTING.md)。
