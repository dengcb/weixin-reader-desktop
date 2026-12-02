import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { basename, join } from 'node:path';

const rootDir = process.cwd();
const packageJson = JSON.parse(readFileSync(join(rootDir, 'package.json'), 'utf8')) as {
  version: string;
};
const version = packageJson.version;
const tag = process.env.RELEASE_TAG ?? `v${version}`;
const commit = process.env.RELEASE_COMMIT || process.env.GITHUB_SHA || '';

const platformLabel = process.env.STAGE_PLATFORM ?? 'linux-x86_64';
const targetTriple = process.env.STAGE_TARGET ?? 'x86_64-unknown-linux-gnu';
const bundleDir = join(rootDir, 'src-tauri', 'target', 'release', 'bundle', 'deb');
const outputDir = join(rootDir, 'release', 'linux');
const maxBytes = 120 * 1024 * 1024;

function fail(message: string): never {
  console.error(`Linux 发布产物校验失败：${message}`);
  process.exit(1);
}

function sha256(path: string): string {
  return createHash('sha256').update(readFileSync(path)).digest('hex');
}

function assertSize(path: string): number {
  const size = statSync(path).size;
  console.log(`${basename(path)}: ${(size / 1024 / 1024).toFixed(2)} MiB`);
  if (size > maxBytes) {
    fail(`${basename(path)} 超过 120 MiB 上限`);
  }
  return size;
}

if (!existsSync(bundleDir)) {
  fail(`未找到 deb 目录：${bundleDir}`);
}

const files = readdirSync(bundleDir).sort();
const packages = files.filter((file) => file.endsWith('.deb'));
if (packages.length !== 1) {
  fail(`期望恰好一个 .deb，实际找到 ${packages.length} 个`);
}
// Linux 不接签名自动更新：任何 updater 签名产物都不允许进入发布资产。
const signatures = files.filter((file) => file.endsWith('.sig'));
if (signatures.length > 0) {
  fail(`Linux 不应生成 updater 签名：${signatures.join(', ')}`);
}

rmSync(outputDir, { recursive: true, force: true });
mkdirSync(outputDir, { recursive: true });

const debName = `weixin-reader-${version}-${platformLabel}.deb`;
const debPath = join(outputDir, debName);
copyFileSync(join(bundleDir, packages[0]), debPath);

// 架构必须与 STAGE_PLATFORM 一致，防止 arm job 误产 amd64 包被标成 aarch64 发布。
const expectedArch = platformLabel.endsWith('aarch64') ? 'arm64' : 'amd64';
const archProbe = spawnSync('dpkg-deb', ['-f', debPath, 'Architecture'], { encoding: 'utf8' });
if (archProbe.status === 0) {
  const actualArch = archProbe.stdout.trim();
  if (actualArch !== expectedArch) {
    fail(`deb 架构 ${actualArch} 与 ${platformLabel}（期望 ${expectedArch}）不符`);
  }
} else {
  console.log('dpkg-deb 不可用，跳过架构校验（CI/容器内会执行）');
}

const debSize = assertSize(debPath);
const debSha256 = sha256(debPath);
const checksumName = `weixin-reader-${version}-${platformLabel}-SHA256SUMS.txt`;
writeFileSync(join(outputDir, checksumName), `${debSha256}  ${debName}\n`);

const info = {
  version,
  tag,
  commit,
  target: targetTriple,
  platform: platformLabel,
  autoUpdate: false,
  debAsset: debName,
  checksumAsset: checksumName,
  debSize,
  debSha256,
};
writeFileSync(join(outputDir, `${platformLabel}-release-info.json`), `${JSON.stringify(info, null, 2)}\n`);

console.log(`SHA-256: ${debSha256}`);
console.log(`已整理 ${platformLabel} 发布产物：${outputDir}`);