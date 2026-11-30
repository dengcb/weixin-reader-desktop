/**
 * 开发期外部插件一键编译热同步脚本。
 *
 * 复用 `src/scripts/build_plugin.ts` 的 `stagePluginFiles`（含源码契约校验、
 * manifest 图标剥离与 Safari 15.x WebKit 兼容守卫），将编译产物以同目录
 * 原子替换方式写入本地应用插件目录，省去「打包 .atrd → 双击确认安装」循环。
 *
 * 用法：
 *   bun run dev:plugin <pluginId>
 *   bun run dev:plugin --all
 *   bun run dev:plugin <pluginId> --target-dir /path/to/plugins
 */

import { existsSync, lstatSync, mkdirSync, renameSync, rmSync } from 'fs';
import { homedir } from 'os';
import { join, resolve } from 'path';
import {
  collectCompilablePlugins,
  EXTERNAL_PLUGINS_DIR,
  stagePluginFiles,
} from '../src/scripts/build_plugin';

const APP_IDENTIFIER = 'com.dengcb.reader';
const VALID_PLUGIN_ID = /^[a-z0-9][a-z0-9_-]{0,63}$/;

export interface SyncDevPluginResult {
  pluginId: string;
  name: string;
  version: string;
  targetDir: string;
}

/**
 * 解析各桌面平台下与 Tauri `app_config_dir()/plugins` 对齐的默认已安装插件根目录。
 */
export function resolveDefaultPluginsRoot(
  platform: NodeJS.Platform = process.platform,
  env: Record<string, string | undefined> = process.env,
  home: string = homedir(),
): string {
  if (platform === 'darwin') {
    return join(home, 'Library', 'Application Support', APP_IDENTIFIER, 'plugins');
  }
  if (platform === 'win32') {
    const appData = env.APPDATA || join(home, 'AppData', 'Roaming');
    return join(appData, APP_IDENTIFIER, 'plugins');
  }
  const configHome = env.XDG_CONFIG_HOME || join(home, '.config');
  return join(configHome, APP_IDENTIFIER, 'plugins');
}

function assertNotSymlink(targetPath: string, label: string): void {
  if (!existsSync(targetPath)) return;
  const stat = lstatSync(targetPath);
  if (stat.isSymbolicLink()) {
    throw new Error(`${label} 不允许为符号链接：${targetPath}`);
  }
  if (!stat.isDirectory()) {
    throw new Error(`${label} 必须是真实目录：${targetPath}`);
  }
}

/**
 * 编译并原子同步单个插件到指定已安装插件根目录。
 */
export async function syncDevPlugin(
  pluginId: string,
  pluginsRoot: string = resolveDefaultPluginsRoot(),
): Promise<SyncDevPluginResult> {
  if (!VALID_PLUGIN_ID.test(pluginId)) {
    throw new Error(`非法插件 ID：${pluginId}`);
  }
  const resolvedRoot = resolve(pluginsRoot);
  if (existsSync(resolvedRoot)) {
    assertNotSymlink(resolvedRoot, '插件根目录');
  } else {
    mkdirSync(resolvedRoot, { recursive: true });
  }

  const targetDir = join(resolvedRoot, pluginId);
  assertNotSymlink(targetDir, `插件目录 ${pluginId}`);

  const nonce = `${process.pid}-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
  const stagingDir = join(resolvedRoot, `.dev-sync-${pluginId}-${nonce}`);
  const backupDir = join(resolvedRoot, `.dev-backup-${pluginId}-${nonce}`);

  let movedExisting = false;
  try {
    const { manifest } = await stagePluginFiles(pluginId, stagingDir);

    if (existsSync(targetDir)) {
      renameSync(targetDir, backupDir);
      movedExisting = true;
    }
    renameSync(stagingDir, targetDir);
    if (movedExisting && existsSync(backupDir)) {
      rmSync(backupDir, { recursive: true, force: true });
    }
    return {
      pluginId,
      name: manifest.name,
      version: manifest.version,
      targetDir,
    };
  } catch (error) {
    if (existsSync(stagingDir)) {
      rmSync(stagingDir, { recursive: true, force: true });
    }
    if (movedExisting && !existsSync(targetDir) && existsSync(backupDir)) {
      try {
        renameSync(backupDir, targetDir);
      } catch {
        /* 保留备份目录避免静默吞错 */
      }
    }
    throw error;
  }
}

function parseCliArgs(argv: string[]): {
  all: boolean;
  pluginIds: string[];
  targetDir?: string;
} {
  let all = false;
  let targetDir: string | undefined;
  const pluginIds: string[] = [];

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--all') {
      all = true;
    } else if (arg === '--target-dir') {
      const value = argv[i + 1];
      if (!value) throw new Error('--target-dir 缺少目录参数');
      targetDir = value;
      i += 1;
    } else if (arg.startsWith('--target-dir=')) {
      targetDir = arg.slice('--target-dir='.length);
      if (!targetDir) throw new Error('--target-dir 缺少目录参数');
    } else if (arg.startsWith('-')) {
      throw new Error(`未知参数：${arg}`);
    } else {
      pluginIds.push(arg);
    }
  }
  return { all, pluginIds, targetDir };
}

async function main(): Promise<void> {
  const { all, pluginIds, targetDir } = parseCliArgs(process.argv.slice(2));
  const ids = all ? collectCompilablePlugins(EXTERNAL_PLUGINS_DIR) : pluginIds;
  if (ids.length === 0) {
    console.error('用法：bun run dev:plugin <pluginId> | --all [--target-dir <dir>]');
    process.exit(1);
  }
  const root = targetDir ?? resolveDefaultPluginsRoot();
  for (const id of ids) {
    const result = await syncDevPlugin(id, root);
    console.log(`✓ 已热同步 ${result.name} (${result.pluginId} v${result.version}) → ${result.targetDir}`);
  }
  console.log('\n提示：在运行中的艾特阅读里刷新页面或重新切入对应书城即可生效（无需手动安装 .atrd）。');
}

if (import.meta.main) {
  main().catch((error) => {
    console.error(`❌ ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  });
}
