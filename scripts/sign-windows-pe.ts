// Tauri bundle.windows.signCommand 钩子：打包时由 Tauri 调用。
// 参数为待签名 PE 路径（主程序 weixin-reader.exe、NSIS 插件/卸载器与最终安装器）。
// 正式发布腿设置 ATREADER_REQUIRE_WINDOWS_SIGN=1，凭据缺失直接失败；
// 本地/商店构建没有 Certum 凭据时跳过，保持测试产物无签名。
//
// CERTUM_OTP 必须是完整 otpauth:// URI：Certum 用 SHA-256 计码，裸 base32
// secret 会让 ssign 按默认 SHA-1 算码而登录失败。
import { basename } from 'node:path';

const file = process.argv[2];
if (!file) {
  console.error('sign-windows-pe: missing PE file path');
  process.exit(1);
}

const email = process.env.CERTUM_EMAIL?.trim() ?? '';
const otp = process.env.CERTUM_OTP?.trim() ?? '';
const requireSign = process.env.ATREADER_REQUIRE_WINDOWS_SIGN === '1';

if (!email || !otp) {
  if (requireSign) {
    console.error('sign-windows-pe: CERTUM_EMAIL and CERTUM_OTP must be configured for official Windows signing');
    process.exit(1);
  }
  console.log(`sign-windows-pe: Certum credentials not configured; leaving ${basename(file)} unsigned`);
  process.exit(0);
}

const result = Bun.spawnSync(['ssign', '--email', email, file], {
  env: process.env,
  stdin: 'inherit',
  stdout: 'inherit',
  stderr: 'inherit',
});
if (result.exitCode !== 0) {
  if (!result.exitCode && result.signalCode) {
    console.error(`sign-windows-pe: ssign terminated by signal ${result.signalCode}`);
  }
  process.exit(result.exitCode ?? 1);
}
