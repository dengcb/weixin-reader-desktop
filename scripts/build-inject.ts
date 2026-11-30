import { spawnSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { writeIfChanged } from './write-if-changed';
import { assertWebkitCompatible } from './webkit-guard';

const rootDir = process.cwd();
const generatedPath = join(rootDir, 'src', 'scripts', 'inject.js');
const tempDir = mkdtempSync(join(tmpdir(), 'weixin-reader-inject-'));
const tempPath = join(tempDir, 'inject.js');

try {
  const build = spawnSync(
    process.execPath,
    [
      'build',
      'src/scripts/inject.ts',
      `--outfile=${tempPath}`,
      '--target=browser',
      // 初始化脚本以经典脚本执行，不加 IIFE 时所有顶层声明都会泄漏成页面全局，
      // 与站点脚本撞名（七猫登录的数美滑块因此无法创建图片，显示「加载失败」）。
      '--format=iife',
      '--minify-whitespace',
    ],
    { cwd: rootDir, stdio: 'inherit' },
  );
  if (build.status !== 0) {
    process.exit(build.status ?? 1);
  }

  assertWebkitCompatible('inject.js', readFileSync(tempPath, 'utf8'));

  const status = spawnSync('git', ['status', '--porcelain', '--', 'src/scripts/inject.js'], {
    cwd: rootDir,
    encoding: 'utf8',
  });
  if (status.status !== 0) {
    throw new Error(status.stderr || '无法读取 inject.js 的 Git 状态');
  }

  const trackedDirty = status.stdout.trim().length > 0;
  if (trackedDirty) {
    // 守卫只在目标文件真实存在时才进行字节比对：文件被删除（git 状态为
    // 「 D」）时直接放行重建，避免 readFileSync ENOENT 把中断误报成守卫失败
    if (!existsSync(generatedPath)) {
      copyFileSync(tempPath, generatedPath);
      console.log('inject.js 已从 inject.ts 重新生成（原文件缺失）。');
    } else {
      const current = readFileSync(generatedPath);
      const generated = readFileSync(tempPath);
      if (!current.equals(generated)) {
        throw new Error(
          'src/scripts/inject.js 已有未提交修改，且与 inject.ts 的生成结果不一致；未覆盖该文件。',
        );
      }
      console.log('inject.js 已修改但与生成结果一致，保留现有文件。');
    }
  } else {
    writeIfChanged(tempPath, generatedPath, 'inject.js');
  }
} finally {
  rmSync(tempDir, { recursive: true, force: true });
}
