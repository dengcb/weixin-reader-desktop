import { afterEach, describe, expect, it } from 'bun:test';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'fs';
import { tmpdir } from 'os';
import { join } from 'path';
import {
  collectCompilablePlugins,
  compilePluginEntry,
  EXTERNAL_PLUGINS_DIR,
  validateCompiledPluginCapabilities,
  validatePluginSource,
  type BuildPluginManifest,
} from '../src/scripts/build_plugin';
import { resolveDefaultPluginsRoot, syncDevPlugin } from '../scripts/dev-plugin';

const tempDirs: string[] = [];
const makeTempDir = (prefix: string): string => {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
};

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop()!;
    rmSync(dir, { recursive: true, force: true });
  }
});

describe('build_plugin 静态契约校验与图标剥离', () => {
  const baseManifest = (): BuildPluginManifest => ({
    id: 'demo',
    name: '示例书城',
    version: '1.0.0',
    sourceType: 'web',
    capabilities: { hideToolbar: true },
  });

  it('拒绝外部插件在源码 manifest.json 中声明 builtin: true', () => {
    const dir = makeTempDir('atrd-validate-');
    writeFileSync(join(dir, 'index.ts'), 'export default class Demo {}');
    mkdirSync(join(dir, 'styles'));
    writeFileSync(join(dir, 'styles', 'toolbar.css'), '/* @capability hideToolbar */\n.bar{display:none}');

    expect(() =>
      validatePluginSource(dir, { ...baseManifest(), builtin: true }, { isExternal: true }),
    ).toThrow(/builtin/);
    expect(() =>
      validatePluginSource(dir, { ...baseManifest(), builtin: true }, { isExternal: false }),
    ).not.toThrow();
  });

  it('要求独立样式文件非空且含 @capability 或 @foundation', () => {
    const dir = makeTempDir('atrd-validate-css-');
    writeFileSync(join(dir, 'index.ts'), 'export default class Demo {}');
    mkdirSync(join(dir, 'styles'));
    writeFileSync(join(dir, 'styles', 'toolbar.css'), '.bar { display: none; }');

    expect(() =>
      validatePluginSource(dir, baseManifest(), { isExternal: true }),
    ).toThrow(/@capability|@foundation/);
  });

  it('禁止 theme-night.css 裸写顶层 html/body 选择器污染门户页', () => {
    const dir = makeTempDir('atrd-validate-night-');
    writeFileSync(join(dir, 'index.ts'), 'export default class Demo {}');
    mkdirSync(join(dir, 'styles'));
    writeFileSync(join(dir, 'styles', 'toolbar.css'), '/* @capability hideToolbar */\n.bar{display:none}');
    writeFileSync(
      join(dir, 'styles', 'theme-night.css'),
      '/* @foundation */\n@media (prefers-color-scheme: dark) {\n  body { background: #000; }\n}\n',
    );

    expect(() =>
      validatePluginSource(dir, baseManifest(), { isExternal: true }),
    ).toThrow(/theme-night\.css/);

    // 锚定根类时放行
    writeFileSync(
      join(dir, 'styles', 'theme-night.css'),
      '/* @foundation */\n@media (prefers-color-scheme: dark) {\n  html.atreader-demo-reader body { background: #000; }\n}\n',
    );
    expect(() =>
      validatePluginSource(dir, baseManifest(), { isExternal: true }),
    ).not.toThrow();
  });

  it('声明 hideToolbar / hideNavbar 且非 manager 自管样式时必须提供对应 CSS 文件', () => {
    const dir = makeTempDir('atrd-validate-missing-css-');
    writeFileSync(join(dir, 'index.ts'), 'export default class Demo {}');
    mkdirSync(join(dir, 'styles'));

    expect(() =>
      validatePluginSource(dir, baseManifest(), { isExternal: true }),
    ).toThrow(/toolbar\.css/);

    // manager 自管样式豁免
    writeFileSync(join(dir, 'index.ts'), "export default class Demo { readonly styleOwner = 'manager'; }");
    expect(() =>
      validatePluginSource(dir, baseManifest(), { isExternal: true }),
    ).not.toThrow();
  });

  it('compilePluginEntry 自动剥离 manifest.json 中的 Base64 icon 与 monochromeIcon', async () => {
    const compiled = await compilePluginEntry('duokan', 'plugins/duokan/index.ts');
    expect(compiled).toContain('duokan');
    expect(compiled).not.toContain('data:image/png;base64,');
    expect(compiled).not.toContain('monochromeIcon');
  });

  it('validateCompiledPluginCapabilities 拒绝缺失默认导出或缺失能力自声明的编译产物', () => {
    const dir = makeTempDir('atrd-validate-caps-');
    const manifest: BuildPluginManifest = {
      ...baseManifest(),
      capabilities: { hideToolbar: true, progressTracker: true },
    };

    expect(() =>
      validateCompiledPluginCapabilities(dir, manifest, 'class Demo {}'),
    ).toThrow(/默认导出/);

    expect(() =>
      validateCompiledPluginCapabilities(
        dir,
        manifest,
        '/*! @capability hideToolbar */\nexport default class Demo {}',
      ),
    ).toThrow(/progressTracker/);

    expect(() =>
      validateCompiledPluginCapabilities(
        dir,
        manifest,
        '/*! @capability hideToolbar */\n/*! @capability progressTracker */\nexport default class Demo {}',
      ),
    ).not.toThrow();
  });

  it('全部 8 个官方外部插件均通过与插件编辑器同口径的编译能力自声明校验', async () => {
    const ids = collectCompilablePlugins(EXTERNAL_PLUGINS_DIR);
    expect(ids).toEqual(['dedao', 'duokan', 'fanqie', 'ireader', 'qidian', 'qimao', 'weread', 'zread']);
    for (const id of ids) {
      const pluginDir = join(EXTERNAL_PLUGINS_DIR, id);
      const manifest = JSON.parse(readFileSync(join(pluginDir, 'manifest.json'), 'utf8')) as BuildPluginManifest;
      const compiled = await compilePluginEntry(id, join(pluginDir, 'index.ts'));
      expect(() => validateCompiledPluginCapabilities(pluginDir, manifest, compiled)).not.toThrow();
    }
  });
});

describe('dev-plugin 热同步脚本', () => {
  it('按操作系统解析与 Tauri app_config_dir 对齐的插件根目录', () => {
    expect(resolveDefaultPluginsRoot('darwin', {}, '/Users/tester')).toBe(
      '/Users/tester/Library/Application Support/com.dengcb.reader/plugins',
    );
    expect(resolveDefaultPluginsRoot('win32', { APPDATA: 'C:\\Users\\t\\AppData\\Roaming' }, 'C:\\Users\\t')).toContain(
      'com.dengcb.reader',
    );
    expect(resolveDefaultPluginsRoot('linux', { XDG_CONFIG_HOME: '/tmp/xdg' }, '/home/t')).toBe(
      '/tmp/xdg/com.dengcb.reader/plugins',
    );
  });

  it('原子同步插件到目标目录并拒绝符号链接目标', async () => {
    const root = makeTempDir('atrd-dev-sync-');
    const result = await syncDevPlugin('zread', root);

    expect(result.pluginId).toBe('zread');
    expect(existsSync(join(result.targetDir, 'manifest.json'))).toBe(true);
    expect(existsSync(join(result.targetDir, 'plugin.js'))).toBe(true);
    expect(existsSync(join(result.targetDir, 'styles', 'navbar.css'))).toBe(true);
    // 已安装 manifest.json 保留完整 icon，编译后 plugin.js 已剥离 icon
    expect(readFileSync(join(result.targetDir, 'manifest.json'), 'utf8')).toContain('data:image/png;base64,');
    expect(readFileSync(join(result.targetDir, 'plugin.js'), 'utf8')).not.toContain('data:image/png;base64,');

    // 二次覆盖同步正常替换且不遗留临时目录
    await syncDevPlugin('zread', root);
    expect(existsSync(join(result.targetDir, 'plugin.js'))).toBe(true);

    // 符号链接目标必须被拒绝
    const linkTarget = makeTempDir('atrd-symlink-target-');
    const symPluginDir = join(root, 'dedao');
    symlinkSync(linkTarget, symPluginDir);
    await expect(syncDevPlugin('dedao', root)).rejects.toThrow(/符号链接/);
  });
});
