# Code signing policy

Windows 安装包使用 Certum 云端代码签名证书（SimplySign），发布者 `CN=Artec Inc.`，并带 RFC3161 时间戳。

## 项目与角色

- 项目：艾特阅读（`dengcb/weixin-reader-desktop`）
- 许可证：[MIT](../LICENSE)
- Committer、Reviewer：Deng Changbin（[@dengcb](https://github.com/dengcb)）
- Approver：Deng Changbin（[@dengcb](https://github.com/dengcb)）
- 所有可写入仓库、审核变更和批准签名的账号都必须在 GitHub 启用多因素认证。
- Reviewer 审核外部贡献；Approver 逐次确认正式发布标签对应的 Windows 签名构建。

## 隐私与网络访问

本程序不会把任何信息传输到其他联网系统，除非用户或安装、运行本程序的人明确请求。用户登录或阅读在线书城时，应用会按其操作直接访问对应已启用插件声明的官方站点（如微信读书 `weread.qq.com` 及其他用户自行安装的插件站点），相关服务适用对应服务商的隐私条款；本地电子书阅读仅读取本机文件。项目隐私政策随应用发布，源文件为 [`src/windows/privacy.html`](../src/windows/privacy.html)。

## 构建来源与签名

- 只签署本仓库正式版本标签对应、由受保护 GitHub Actions 工作流从该标签源码构建的 Windows NSIS 产物。
- 标签版本、`package.json`、Tauri 配置、Cargo 根包版本和发布元数据必须一致。
- 不签署本地构建、分支构建、PR 构建、第三方二进制或来源不可验证的产物。
- Certum 在 Tauri 打包过程中签署主程序 `weixin-reader.exe` 和最终 NSIS 安装包；Authenticode 完成之后，才使用项目长期不变的 Tauri updater 私钥生成 `.sig`。任何会改变安装包字节的操作都必须发生在 updater 签名之前。
- Tauri updater 签名用于更新完整性与连续性验证；它不代表 Windows Authenticode 发布者身份。
- 正式 Release 同时发布 SHA-256。任何来源、审核、签名或哈希校验不满足政策的产物都不得发布。

## Certum GitHub Actions 集成

### 仓库内文件

- `.github/workflows/release.yml` — 两个 Windows job（x64 + ARM64）在 `tauri build` 之前安装钉版 `ssign`。Tauri 通过 `bundle.windows.signCommand` 调用 [`scripts/sign-windows-pe.ts`](../scripts/sign-windows-pe.ts)，在打包阶段签署主程序和 NSIS 安装包，再复核签名状态。
- [`scripts/sign-windows-pe.ts`](../scripts/sign-windows-pe.ts) — 正式发布腿要求 Certum 凭据；本地或商店构建没有凭据时跳过签名。

正式 Windows 构建由 `bun run release:upload` 触发：工作流从 `main` 读取，产物仍按已创建的版本 tag 检出。

### GitHub Environment：`windows-release`

| 类型 | Name | 用途 |
|------|------|------|
| Variable | `CERTUM_EMAIL` | Certum SimplySign 账户邮箱 |
| Secret | `CERTUM_OTP` | SimplySign 注册二维码里的完整 `otpauth://` URI；Certum 用 SHA-256 算 TOTP，只放裸 base32 会按 SHA-1 登录失败 |
| Secret | `TAURI_SIGNING_PRIVATE_KEY` | Tauri updater 私钥 |
| Secret | `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 上述私钥口令 |

`CERTUM_OTP` 视同签名口令：只放密码管理器和 GitHub secret，不进日志、聊天或仓库。

### 签名流程

每个 Windows job 在 `tauri build` 之前安装签名工具，打包完成后再复核：

1. 下载钉版 `ssign` v0.1.13，并核对压缩包 SHA-256。
2. `tauri build` 通过 `signCommand` 调用 `ssign --email "$CERTUM_EMAIL"`，用 SimplySign 云端证书签署主程序 `weixin-reader.exe` 和 NSIS 安装包。正式发布设置 `ATREADER_REQUIRE_WINDOWS_SIGN=1`，凭据缺失则直接失败，不再回退到未签名产物。
3. 用 7-Zip 解开安装包，复核安装包本身和内嵌的 `weixin-reader.exe`：状态为 `Valid`、发布者为 `Artec Inc.`、且带时间戳。Tauri 打包后会把 `target` 下的主程序恢复成未签名原件，所以不能拿那个路径当交付物。
4. 按最终安装包字节重算 SHA-256，并重新生成 Tauri updater `.sig`。

`ssign` 升级必须同时改版本号和摘要。ARM64 runner 没有单独的 Windows ARM 包，沿用同一份 x86_64 `ssign`。
