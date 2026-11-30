/**
 * 插件编译与静态体检脚本
 *
 * 将外部/内置插件编译为可分发的 `.atrd` 包（同时自动刷新 `plugins/index.json`），
 * 并提供 `--check` 零副作用体检模式与可复用编译接口（供 `scripts/dev-plugin.ts` 复用）。
 *
 * 用法:
 *   bun src/scripts/build_plugin.ts [pluginId]
 *   bun src/scripts/build_plugin.ts --all
 *   bun src/scripts/build_plugin.ts --check
 */

import { existsSync, mkdirSync, readdirSync, rmSync, cpSync, readFileSync, writeFileSync } from 'fs';
import { join } from 'path';
import { $, type BunPlugin } from 'bun';
import { assertWebkitCompatible } from '../../scripts/webkit-guard';

export const BUILTIN_PLUGINS_DIR = 'src/plugins/builtin';
export const EXTERNAL_PLUGINS_DIR = 'plugins';
// 内置插件输出到 release/（被 git 忽略，不会被 `rm -rf dist` 清掉）
const BUILTIN_OUTPUT_DIR = 'release/plugins';

/** 与插件编辑器（src/windows/editor.html）完全对齐的六项自声明能力键。 */
export const EDITOR_CAPABILITY_KEYS = [
  'doubleColumn',
  'wideMode',
  'hideToolbar',
  'hideNavbar',
  'chapterNav',
  'progressTracker',
] as const;

export interface BuildPluginManifest {
  id: string;
  name: string;
  version: string;
  builtin?: boolean;
  capabilities?: Record<string, unknown>;
  site?: Record<string, unknown>;
  [key: string]: unknown;
}

/**
 * 解析插件源码目录：优先从外部插件目录 `plugins/` 查找，回退到内置插件目录。
 */
export function resolvePluginDir(pluginId: string): string | null {
  const externalDir = join(EXTERNAL_PLUGINS_DIR, pluginId);
  if (existsSync(join(externalDir, 'manifest.json'))) {
    return externalDir;
  }
  const builtinDir = join(BUILTIN_PLUGINS_DIR, pluginId);
  if (existsSync(join(builtinDir, 'manifest.json'))) {
    return builtinDir;
  }
  return null;
}

/**
 * 微信读书曾作为内置来源存在，外部包使用版本化清单名避免与旧版内置副本冲突。
 */
export function packageManifestName(pluginId: string): string {
  return pluginId === 'weread' ? 'manifest.v2.json' : 'manifest.json';
}

/** 收集目录下「同时含 manifest.json 与 index.ts」的可编译插件 ID 列表（升序）。 */
export function collectCompilablePlugins(dir: string): string[] {
  if (!existsSync(dir)) return [];
  return readdirSync(dir, { withFileTypes: true })
    .filter(entry => entry.isDirectory())
    .map(entry => entry.name)
    .filter(name =>
      existsSync(join(dir, name, 'manifest.json'))
      && existsSync(join(dir, name, 'index.ts'))
    )
    .sort();
}

/**
 * Bun 编译插件：拦截 `manifest.json` 导入并剥离大段 Base64 图标字段，
 * 让各插件以 `manifest.json` 为唯一真相源，同时保持编译后 `plugin.js`
 * 在应用内插件编辑器中顶部清爽无超长数据行。
 */
export function createStripManifestIconsPlugin(): BunPlugin {
  return {
    name: 'strip-manifest-icons',
    setup(build) {
      build.onLoad({ filter: /[/\\]manifest\.json$/ }, ({ path }) => {
        const raw = JSON.parse(readFileSync(path, 'utf8')) as Record<string, unknown>;
        delete raw.icon;
        if (raw.capabilities && typeof raw.capabilities === 'object') {
          const caps = { ...(raw.capabilities as Record<string, unknown>) };
          delete caps.monochromeIcon;
          raw.capabilities = caps;
        }
        return {
          contents: JSON.stringify(raw, null, 2),
          loader: 'json',
        };
      });
    },
  };
}

/**
 * 校验外部/内置插件的源码静态契约：
 * 1. manifest 基本字段与外部插件禁止声明 `builtin: true`；
 * 2. styles/*.css 非空且带 `@capability` 或 `@foundation` 声明；
 * 3. `styles/theme-night.css` 禁止裸写顶层 `html {` / `body {`，防首绘引导污染门户页；
 * 4. 声明 `hideToolbar` / `hideNavbar` 且非 manager 自管样式时，对应 CSS 文件必须存在。
 */
export function validatePluginSource(
  pluginDir: string,
  manifest: BuildPluginManifest,
  options: { isExternal: boolean },
): void {
  const label = `插件 ${manifest.id || pluginDir}`;
  if (!manifest.id || typeof manifest.id !== 'string') {
    throw new Error(`${label}：manifest.json 缺少合法 id`);
  }
  if (!manifest.version || typeof manifest.version !== 'string') {
    throw new Error(`${label}：manifest.json 缺少合法 version`);
  }
  if (options.isExternal && manifest.builtin === true) {
    throw new Error(`${label}：外部插件源码 manifest.json 不得声明 "builtin": true`);
  }

  const indexPath = join(pluginDir, 'index.ts');
  const indexSource = existsSync(indexPath) ? readFileSync(indexPath, 'utf8') : '';
  const usesManagerStyles = /\bstyleOwner\s*=\s*['"]manager['"]/.test(indexSource);

  const stylesDir = join(pluginDir, 'styles');
  const styleFiles = existsSync(stylesDir)
    ? readdirSync(stylesDir).filter(name => name.endsWith('.css')).sort()
    : [];

  for (const name of styleFiles) {
    const css = readFileSync(join(stylesDir, name), 'utf8');
    if (!css.trim()) {
      throw new Error(`${label}：styles/${name} 内容为空`);
    }
    if (!/@(?:capability|foundation)\b/.test(css)) {
      throw new Error(`${label}：styles/${name} 缺少 @capability 或 @foundation 声明`);
    }
    if (name === 'theme-night.css' && /^\s*(?:html|body)\s*\{/m.test(css)) {
      throw new Error(
        `${label}：styles/theme-night.css 不得直接写顶层裸 html/body 规则，必须限定到阅读页选择器以防首绘引导误伤书城首页`,
      );
    }
  }

  const caps = (manifest.capabilities ?? {}) as Record<string, unknown>;
  if (!usesManagerStyles) {
    if (caps.hideToolbar === true && !styleFiles.includes('toolbar.css')) {
      throw new Error(`${label}：声明了 hideToolbar 能力但缺少 styles/toolbar.css`);
    }
    if (caps.hideNavbar === true && !styleFiles.includes('navbar.css')) {
      throw new Error(`${label}：声明了 hideNavbar 能力但缺少 styles/navbar.css`);
    }
  }
}

/**
 * 编译插件入口为浏览器 ESM 源码并立即执行 WebKit 兼容守卫。
 * 保留可读格式（不压缩），以便应用内插件编辑器直接展示与审查。
 */
export async function compilePluginEntry(pluginId: string, indexPath: string): Promise<string> {
  const result = await Bun.build({
    entrypoints: [indexPath],
    target: 'browser',
    format: 'esm',
    minify: false,
    plugins: [createStripManifestIconsPlugin()],
  });
  if (!result.success || result.outputs.length === 0) {
    const details = result.logs.map(log => log.message).join('\n');
    throw new Error(`编译 ${indexPath} 失败:\n${details}`);
  }
  const code = await result.outputs[0].text();
  // 确认图标剥离生效：不得将超长 PNG data URI 打进 plugin.js
  if (code.includes('data:image/png;base64,')) {
    throw new Error(`${pluginId}/plugin.js 意外内联了 PNG 图标 Base64，请检查 manifest 导入`);
  }
  assertWebkitCompatible(`${pluginId}/plugin.js`, code, { allowModuleSyntax: true });
  return code;
}

/**
 * 校验编译产物与插件编辑器（editor.html `validateCode`）完全同口径的规则：
 * 1. `plugin.js` 非空且保留默认导出；
 * 2. 清单中启用的每一项编辑器能力（`EDITOR_CAPABILITY_KEYS`）在编译后的
 *    `plugin.js` 或 `styles/*.css` 中均有 `@capability <key>` 自声明
 *   （源码中必须使用 `/*! @capability ... *\/` 合法注释，避免被打包器剥离）。
 */
export function validateCompiledPluginCapabilities(
  pluginDir: string,
  manifest: BuildPluginManifest,
  compiledCode: string,
): void {
  const label = `插件 ${manifest.id || pluginDir}`;
  if (!compiledCode.trim()) {
    throw new Error(`${label}：编译后的 plugin.js 内容为空`);
  }
  const hasDefaultExport = /\bexport\s+default\b/.test(compiledCode)
    || /\bexport\s*\{[\s\S]*?\bas\s+default\b[\s\S]*?\}/.test(compiledCode);
  if (!hasDefaultExport) {
    throw new Error(`${label}：编译后的 plugin.js 缺少默认导出`);
  }

  const contents = [compiledCode];
  const stylesDir = join(pluginDir, 'styles');
  if (existsSync(stylesDir)) {
    for (const name of readdirSync(stylesDir).filter(file => file.endsWith('.css')).sort()) {
      contents.push(readFileSync(join(stylesDir, name), 'utf8'));
    }
  }

  const allowed = new Set<string>(EDITOR_CAPABILITY_KEYS);
  const markers = new Set<string>();
  const markerPattern = /@capability\s+([A-Za-z][A-Za-z0-9]*)\b/g;
  for (const content of contents) {
    for (const match of content.matchAll(markerPattern)) {
      if (allowed.has(match[1])) markers.add(match[1]);
    }
  }

  const caps = (manifest.capabilities ?? {}) as Record<string, unknown>;
  const missing = EDITOR_CAPABILITY_KEYS.filter(key => caps[key] === true && !markers.has(key));
  if (missing.length > 0) {
    throw new Error(
      `${label}：编译产物缺少能力自声明（${missing.join(', ')}），请在实现处使用 /*! @capability <key> ... */ 注释以通过插件编辑器校验`,
    );
  }
}

/**
 * 将编译产物（plugin.js、manifest、styles/）写入指定暂存目录。
 * 供正式 `.atrd` 打包与开发期 `dev:plugin` 原子快刷共用。
 */
export async function stagePluginFiles(
  pluginId: string,
  targetDir: string,
): Promise<{ manifest: BuildPluginManifest; isExternal: boolean; pluginDir: string }> {
  const pluginDir = resolvePluginDir(pluginId);
  if (!pluginDir) {
    throw new Error(
      `未在 '${EXTERNAL_PLUGINS_DIR}/${pluginId}' 或 '${BUILTIN_PLUGINS_DIR}/${pluginId}' 中找到插件`,
    );
  }
  const isExternal = pluginDir.startsWith(EXTERNAL_PLUGINS_DIR);
  const manifestPath = join(pluginDir, 'manifest.json');
  const indexPath = join(pluginDir, 'index.ts');
  const stylesDir = join(pluginDir, 'styles');

  if (!existsSync(indexPath)) {
    throw new Error(`插件入口不存在: ${indexPath}`);
  }

  const manifest = JSON.parse(readFileSync(manifestPath, 'utf8')) as BuildPluginManifest;
  validatePluginSource(pluginDir, manifest, { isExternal });

  const code = await compilePluginEntry(pluginId, indexPath);
  if (isExternal) {
    validateCompiledPluginCapabilities(pluginDir, manifest, code);
  }
  const packagedManifest: BuildPluginManifest = {
    ...manifest,
    builtin: false,
  };

  mkdirSync(targetDir, { recursive: true });
  writeFileSync(join(targetDir, 'plugin.js'), code, 'utf8');
  writeFileSync(
    join(targetDir, packageManifestName(pluginId)),
    JSON.stringify(packagedManifest, null, 2),
    'utf8',
  );

  if (existsSync(stylesDir)) {
    const cssFiles = readdirSync(stylesDir).filter(name => name.endsWith('.css'));
    if (cssFiles.length > 0) {
      cpSync(stylesDir, join(targetDir, 'styles'), { recursive: true });
    }
  }

  return { manifest, isExternal, pluginDir };
}

/**
 * 生成 `plugins/index.json`：外部插件版本索引，应用内「检查更新」的唯一数据源。
 * 版本取自 `.atrd` 内的 manifest（构建产物），不读源码 manifest，
 * 保证索引与可下载产物严格一致。
 */
export async function updatePluginIndex(): Promise<void> {
  const entries: Record<string, { version: string; atrd: string }> = {};
  for (const file of readdirSync(EXTERNAL_PLUGINS_DIR)) {
    if (!file.endsWith('.atrd')) continue;
    const id = file.slice(0, -'.atrd'.length);
    let version: string | null = null;
    try {
      const manifestText = await $`unzip -p ${join(EXTERNAL_PLUGINS_DIR, file)} ${packageManifestName(id)}`.text();
      version = (JSON.parse(manifestText) as { version?: string }).version ?? null;
    } catch {
      version = null;
    }
    if (typeof version !== 'string' || !version) {
      console.warn(`  ⚠ 跳过 ${file}：无法读取包内 manifest 版本`);
      continue;
    }
    entries[id] = { version, atrd: `/plugins/${file}` };
  }
  const sorted = Object.fromEntries(
    Object.keys(entries).sort().map(key => [key, entries[key]]),
  );
  writeFileSync(
    join(EXTERNAL_PLUGINS_DIR, 'index.json'),
    JSON.stringify(sorted, null, 2) + '\n',
  );
  console.log(`  ✓ 已生成 plugins/index.json（${Object.keys(sorted).length} 个插件）`);
}

export async function buildPlugin(pluginId: string): Promise<void> {
  console.log(`\n📦 Building plugin: ${pluginId}\n`);

  const pluginDir = resolvePluginDir(pluginId);
  if (!pluginDir) {
    console.error(`❌ Plugin not found in '${EXTERNAL_PLUGINS_DIR}/${pluginId}' or '${BUILTIN_PLUGINS_DIR}/${pluginId}'`);
    process.exit(1);
  }
  const isExternal = pluginDir.startsWith(EXTERNAL_PLUGINS_DIR);
  const outputDir = isExternal ? EXTERNAL_PLUGINS_DIR : BUILTIN_OUTPUT_DIR;
  const tempDir = join(outputDir, `_temp_${pluginId}`);
  const outputFile = join(outputDir, `${pluginId}.atrd`);

  if (existsSync(tempDir)) rmSync(tempDir, { recursive: true, force: true });
  if (existsSync(outputFile)) rmSync(outputFile, { force: true });

  try {
    const { manifest } = await stagePluginFiles(pluginId, tempDir);
    console.log(`  Plugin: ${manifest.name} v${manifest.version}`);
    console.log(`  ✓ Compiled & verified WebKit compatibility (icons stripped)`);

    const cwd = process.cwd();
    process.chdir(tempDir);
    try {
      await $`zip -r ../${pluginId}.atrd .`;
    } finally {
      process.chdir(cwd);
    }
    console.log(`  ✓ Created ${pluginId}.atrd`);
  } finally {
    if (existsSync(tempDir)) rmSync(tempDir, { recursive: true, force: true });
  }

  console.log(`\n✅ Successfully built: ${outputFile}`);
  console.log(`   Size: ${(Bun.file(outputFile).size / 1024).toFixed(1)} KB`);
  if (isExternal) {
    console.log(`   📤 此文件会随 plugins 目录上传 GitHub，用户可直接下载安装\n`);
    await updatePluginIndex();
  } else {
    console.log(`   📁 此文件在 release/ 目录（被 git 忽略），需手动分发\n`);
  }
}

/**
 * 零副作用体检模式（供 `bun run check:plugins` 与 CI 使用）：
 * 校验全部外部插件源码契约、内存编译 + WebKit 兼容守卫，
 * 以及 `.atrd` 包内产物、源码 manifest 与 `plugins/index.json` 的三方一致性。
 */
export async function checkAllPlugins(): Promise<void> {
  const externalIds = collectCompilablePlugins(EXTERNAL_PLUGINS_DIR);
  if (externalIds.length === 0) {
    throw new Error(`在 ${EXTERNAL_PLUGINS_DIR}/ 下未找到任何可编译外部插件`);
  }
  const indexPath = join(EXTERNAL_PLUGINS_DIR, 'index.json');
  const indexMap = existsSync(indexPath)
    ? (JSON.parse(readFileSync(indexPath, 'utf8')) as Record<string, { version: string; atrd: string }>)
    : {};

  for (const pluginId of externalIds) {
    const pluginDir = join(EXTERNAL_PLUGINS_DIR, pluginId);
    const manifest = JSON.parse(
      readFileSync(join(pluginDir, 'manifest.json'), 'utf8'),
    ) as BuildPluginManifest;
    validatePluginSource(pluginDir, manifest, { isExternal: true });
    const compiledCode = await compilePluginEntry(pluginId, join(pluginDir, 'index.ts'));
    validateCompiledPluginCapabilities(pluginDir, manifest, compiledCode);

    const atrdPath = join(EXTERNAL_PLUGINS_DIR, `${pluginId}.atrd`);
    if (!existsSync(atrdPath)) {
      throw new Error(`插件 ${pluginId} 缺少构建包 ${atrdPath}，请运行 bun run build:plugin ${pluginId}`);
    }
    const packagedManifestRaw = await $`unzip -p ${atrdPath} ${packageManifestName(pluginId)}`.text();
    const packagedManifest = JSON.parse(packagedManifestRaw) as BuildPluginManifest;
    if (packagedManifest.version !== manifest.version) {
      throw new Error(
        `插件 ${pluginId} 的 .atrd 版本（${packagedManifest.version}）与源码 manifest（${manifest.version}）不一致，请重新运行 bun run build:plugin ${pluginId}`,
      );
    }
    const packagedCode = await $`unzip -p ${atrdPath} plugin.js`.text();
    if (packagedCode !== compiledCode) {
      throw new Error(
        `插件 ${pluginId} 的 .atrd 内 plugin.js 与当前源码编译结果不一致，请重新运行 bun run build:plugin ${pluginId}`,
      );
    }
    const indexEntry = indexMap[pluginId];
    if (!indexEntry || indexEntry.version !== manifest.version) {
      throw new Error(
        `plugins/index.json 中 ${pluginId} 版本（${indexEntry?.version ?? '缺失'}）与源码（${manifest.version}）不一致`,
      );
    }
  }
  console.log(`✓ 插件体检全部通过（${externalIds.length} 个官方外部插件：源码契约 + WebKit 守卫 + .atrd/index 一致性）`);
}

async function main(): Promise<void> {
  const args = process.argv.slice(2);

  if (args.length === 0) {
    await buildPlugin('fanqie');
  } else if (args[0] === '--check') {
    await checkAllPlugins();
  } else if (args[0] === '--all') {
    const plugins = Array.from(new Set([
      ...collectCompilablePlugins(EXTERNAL_PLUGINS_DIR),
      ...collectCompilablePlugins(BUILTIN_PLUGINS_DIR),
    ]));
    for (const pluginId of plugins) {
      await buildPlugin(pluginId);
    }
  } else {
    await buildPlugin(args[0]);
  }
}

if (import.meta.main) {
  main().catch((error) => {
    console.error(`❌ ${error instanceof Error ? error.message : String(error)}`);
    process.exit(1);
  });
}
