import { describe, expect, it } from 'bun:test';

const root = new URL('../', import.meta.url);
const readText = (path: string) => Bun.file(new URL(path, root)).text();
const readJson = <T>(path: string) => Bun.file(new URL(path, root)).json() as Promise<T>;

describe('CI and release contracts', () => {
  it('pins Bun, Tauri CLI, Rust toolchain and release targets', async () => {
    const [pkg, toolchain] = await Promise.all([
      readJson<{
        packageManager: string;
        devDependencies: Record<string, string>;
        scripts: Record<string, string>;
      }>('package.json'),
      readText('rust-toolchain.toml'),
    ]);

    expect(pkg.packageManager).toBe('bun@1.3.14');
    expect(pkg.devDependencies['@tauri-apps/cli']).toBe('2.11.4');
    expect(pkg.scripts['check:version']).toContain('--check');
    expect(pkg.scripts['release:status']).toBeDefined();
    expect(toolchain).toContain('channel = "1.97.1"');
    expect(toolchain).toContain('aarch64-apple-darwin');
    expect(toolchain).toContain('x86_64-apple-darwin');
    expect(toolchain).toContain('x86_64-pc-windows-msvc');
  });

  it('keeps push CI E2E-free, package-free, and limited to quality checks', async () => {
    const ci = await readText('.github/workflows/ci.yml');

    expect(ci).toContain('pull_request:');
    expect(ci).toContain('push:');
    expect(ci).toContain('Frontend quality');
    expect(ci).toContain('Rust quality');
    expect(ci).toContain('actions/checkout@v6');
    expect(ci).not.toContain('actions/checkout@v4');
    expect(ci).toContain('bun install --frozen-lockfile');
    expect(ci).toContain('git diff --exit-code -- src/scripts/inject.js');
    expect(ci).toContain('--locked');
    expect(ci).not.toContain('tauri build');
    expect(ci).not.toContain('Platform build /');
    expect(ci).not.toContain('windows-2025');
    expect(ci).not.toContain('macos-15-intel');
    expect(ci).not.toContain('test:e2e');
    expect(ci).not.toContain('simulated-e2e');
    expect(ci).not.toContain('playwright');

    const rustJob = ci.slice(
      ci.indexOf('  rust-quality:'),
      ci.indexOf('  platform-macos-arm:'),
    );
    expect(rustJob).toContain('bun install --frozen-lockfile');
    expect(rustJob).toContain('bun run build');

  });

  it('keeps Linux packaging PR-only with current artifact action runtimes', async () => {
    const linux = await readText('.github/workflows/linux.yml');

    expect(linux).toContain('pull_request:');
    expect(linux).toContain('workflow_dispatch:');
    expect(linux).not.toContain('push:');
    expect(linux).toContain('actions/upload-artifact@v6');
    expect(linux).not.toContain('actions/upload-artifact@v4');
    expect(linux).toContain('bun run build:linux');
  });

  it('builds one signed-updater NSIS into an existing draft without publishing', async () => {
    const [workflow, staging] = await Promise.all([
      readText('.github/workflows/release.yml'),
      readText('scripts/stage-windows-release.ts'),
    ]);

    expect(workflow).toContain('workflow_dispatch:');
    expect(workflow).not.toContain('push:');
    expect(workflow).toContain('--bundles nsis');
    expect(workflow).toContain('actions/checkout@v6');
    expect(workflow).not.toContain('actions/checkout@v4');
    expect(workflow).not.toContain('--no-bundle');
    expect(workflow.match(/bun run tauri build/g)).toHaveLength(2);
    expect(workflow).toContain('x86_64-pc-windows-msvc');
    expect(workflow).toContain('aarch64-pc-windows-msvc');
    expect(workflow).toContain('windows-11-arm');
    expect(workflow).toContain('TAURI_SIGNING_PRIVATE_KEY');
    expect(workflow).toContain('environment: windows-release');
    expect(workflow).not.toContain('environment: certum-signing');
    expect(workflow).toContain('run-name: Windows Release ${{ inputs.tag }}');
    expect(workflow).not.toContain('signpath');
    expect(workflow).not.toContain('SIGNPATH_');
    expect(workflow).toContain('v0.1.13/ssign-windows-x86_64.zip');
    expect(workflow).toContain('0a24ab7c4f569c04f04434619606bcaee3aa48b4967828067bf9ff1fedaed69f');
    expect(workflow).toContain('vars.CERTUM_EMAIL');
    expect(workflow).toContain('secrets.CERTUM_OTP');
    expect(workflow).toContain('ATREADER_REQUIRE_WINDOWS_SIGN');
    expect(workflow).toContain('Artec Inc');
    expect(workflow).toContain('TimeStamperCertificate');
    expect(workflow).toContain('weixin-reader.exe');
    expect(workflow).toContain('7z');
    // 主程序必须在 NSIS 打包前签名：ssign 安装要早于 tauri build。
    expect(workflow.indexOf('Install pinned ssign (Certum cloud signing)')).toBeLessThan(
      workflow.indexOf('Build one native NSIS bundle'),
    );
    const armJob = workflow.slice(workflow.indexOf('  windows-nsis-arm64:'));
    expect(armJob.indexOf('Install pinned ssign (Certum cloud signing)')).toBeLessThan(
      armJob.indexOf('Build native ARM64 NSIS bundle'),
    );
    expect(workflow).not.toContain('Sign NSIS installer with Certum SimplySign');
    expect(workflow).toMatch(/validate-release:[\s\S]*?permissions:\s*contents: write/);
    expect(workflow).toContain('releases?per_page=100');
    expect(workflow).not.toContain('releases/tags/${RELEASE_TAG}');
    expect(workflow).toContain('gh release upload');
    expect(workflow).not.toContain('latest.json');
    // 签名后重写 SHA256SUMS：-NoNewline 必须跟在具名 -LiteralPath/-Value 后面。
    expect(workflow.match(/Set-Content -LiteralPath \$sumsPath -Value/g)).toHaveLength(2);
    expect(workflow).not.toContain('-NoNewline $sumsPath');
    expect(workflow).not.toContain('draft: false');
    expect(workflow).not.toContain('--bundles msi');
    expect(staging).toContain('30 * 1024 * 1024');
    expect(staging).toContain('x86_64');
    expect(staging).toContain('aarch64');
    expect(staging).toContain('STAGE_TARGET');
    expect(staging).toContain('sourceInstallerSignature');
  });

  it('publishes Linux deb for x86_64 and ARM64 into the draft without updater artifacts', async () => {
    const [workflow, staging, releaseScript] = await Promise.all([
      readText('.github/workflows/release.yml'),
      readText('scripts/stage-linux-release.ts'),
      readText('src/scripts/release.ts'),
    ]);

    const linuxX64Job = workflow.slice(
      workflow.indexOf('  linux-x86_64:'),
      workflow.indexOf('  linux-aarch64:'),
    );
    const linuxArm64Job = workflow.slice(workflow.indexOf('  linux-aarch64:'));
    for (const job of [linuxX64Job, linuxArm64Job]) {
      expect(job).toContain('needs: validate-release');
      expect(job).toContain('bun run build:linux');
      expect(job).toContain('bun scripts/stage-linux-release.ts');
      expect(job).toContain('gh release upload');
      expect(job).toContain('release/linux/*');
      expect(job).not.toContain('AppImage');
      expect(job).not.toContain('APPIMAGE_EXTRACT_AND_RUN');
      // Linux 无发布者签名与 updater 签名，也不挂 secrets environment。
      expect(job).not.toContain('TAURI_SIGNING_PRIVATE_KEY');
      expect(job).not.toContain('signpath');
      expect(job).not.toContain('environment:');
    }
    expect(linuxX64Job).toContain('ubuntu-24.04');
    expect(linuxX64Job).toContain('STAGE_PLATFORM: linux-x86_64');
    expect(linuxArm64Job).toContain('ubuntu-24.04-arm');
    expect(linuxArm64Job).toContain('STAGE_PLATFORM: linux-aarch64');
    expect(linuxArm64Job).toContain('STAGE_TARGET: aarch64-unknown-linux-gnu');
    expect(staging).toContain("endsWith('.deb')");
    expect(staging).not.toContain('AppImage');
    expect(staging).toContain('STAGE_PLATFORM');
    expect(staging).toContain('STAGE_TARGET');
    expect(staging).toContain('dpkg-deb');
    expect(staging).toContain('autoUpdate: false');
    expect(staging).toContain('120 * 1024 * 1024');
    // Linux 不跑后台 updater 循环（清单无 Linux 平台）。
    const updateRs = await readText('src-tauri/src/update.rs');
    expect(updateRs).toContain('#[cfg(target_os = "linux")]');
    expect(releaseScript).toContain("'linux-x86_64-release-info.json'");
    expect(releaseScript).toContain("'linux-aarch64-release-info.json'");
    expect(releaseScript).toContain('linuxX64.debAsset');
    expect(releaseScript).toContain('linuxArm64.debAsset');
    expect(releaseScript).not.toContain('appimageAsset');
    // Linux 手动升级：更新清单仍只含 mac/win 四平台。
    expect(releaseScript).toContain("'darwin-aarch64,darwin-x86_64,windows-aarch64,windows-x86_64'");
  });

  it('ships an Arch PKGBUILD that repackages the official deb without extra formats', async () => {
    const [pkgbuild, installScript, syncVersion, releaseScript, pkg] = await Promise.all([
      readText('packaging/arch/PKGBUILD'),
      readText('packaging/arch/weixin-reader.install'),
      readText('src/scripts/sync_version.ts'),
      readText('src/scripts/release.ts'),
      readJson<{ version: string }>('package.json'),
    ]);

    expect(pkgbuild).toContain('pkgname=weixin-reader');
    expect(pkgbuild).toContain(`pkgver=${pkg.version}`);
    expect(pkgbuild).toContain("arch=('x86_64' 'aarch64')");
    expect(pkgbuild).toContain("depends=('webkit2gtk-4.1' 'gtk3')");
    expect(pkgbuild).toContain('install=weixin-reader.install');
    expect(pkgbuild).toContain("options=('!strip' '!debug')");
    expect(pkgbuild).toContain('weixin-reader-${pkgver}-linux-x86_64.deb');
    expect(pkgbuild).toContain('weixin-reader-${pkgver}-linux-aarch64.deb');
    expect(pkgbuild).toContain('weixin-reader-${pkgver}-linux-x86_64-SHA256SUMS.txt');
    expect(pkgbuild).toContain('weixin-reader-${pkgver}-linux-aarch64-SHA256SUMS.txt');
    expect(pkgbuild).toContain('sha256sum -c');
    expect(pkgbuild).toContain('bsdtar -O -xf');
    expect(pkgbuild).toContain("'data.tar.*'");
    expect(pkgbuild).not.toContain('AppImage');
    expect(installScript).toContain('update-desktop-database');
    expect(installScript).toContain('update-mime-database');
    expect(installScript).toContain('gtk-update-icon-cache');
    // pkgver 随 package.json 同步，check:version 拦截漂移。
    expect(syncVersion).toContain("join(rootDir, 'packaging', 'arch', 'PKGBUILD')");
    expect(syncVersion).toContain('pkgver=');
    // 两个文件随 release 发布，Arch 用户按版本下载即可。
    expect(releaseScript).toContain("join(rootDir, 'packaging', 'arch', name)");
    expect(releaseScript).toContain("'PKGBUILD'");
    expect(releaseScript).toContain("'weixin-reader.install'");
  });

  it('uses the WebView2 download bootstrapper and defers latest.json to manual publish', async () => {
    const [config, releaseScript] = await Promise.all([
      readJson<{
        bundle: { windows: { webviewInstallMode: { type: string } } };
      }>('src-tauri/tauri.conf.json'),
      readText('src/scripts/release.ts'),
    ]);

    expect(config.bundle.windows.webviewInstallMode.type).toBe('downloadBootstrapper');
    const windowsSign = await readJson<{
      bundle: { windows: { signCommand?: { cmd: string; args: string[] } } };
    }>('src-tauri/tauri.conf.json');
    expect(windowsSign.bundle.windows.signCommand).toEqual({
      cmd: 'bun',
      args: ['../scripts/sign-windows-pe.ts', '%1'],
    });
    expect(releaseScript).toContain("case 'status':");
    expect(releaseScript).toContain("case 'publish':");
    expect(releaseScript).toContain("[process.execPath, ['run', 'build']]");
    expect(releaseScript).toContain("await deleteAssetIfPresent(release, 'latest.json')");
    expect(releaseScript).toContain("'windows-x86_64': await updaterPlatform(");
    expect(releaseScript).toContain('verifyUpdaterSignature(updater, rawSignature,');
    expect(releaseScript).toContain('/releases/download/${encodeURIComponent(release.tag_name)}');
    expect(releaseScript).not.toContain('url: updaterAsset.browser_download_url');
    const [mirrorScript, mirrorWorkflow] = await Promise.all([
      readText('scripts/mirror-release-r2.sh'),
      readText('.github/workflows/mirror-r2.yml'),
    ]);
    expect(mirrorScript).toContain('reader/$RELEASE_TAG/');
    expect(mirrorScript).toContain('reader/latest.json');
    expect(mirrorScript).toContain('[[ "$1" == "PKGBUILD" || "$1" == "weixin-reader.install" ]]');
    expect(mirrorScript).toContain('https://github.com/${GITHUB_REPOSITORY}/releases/download/');
    expect(mirrorWorkflow).toContain('secrets.R2_ACCESS_KEY_ID');
    expect(mirrorWorkflow).toContain('secrets.R2_SECRET_ACCESS_KEY');
    expect(mirrorWorkflow).toContain('vars.R2_ENDPOINT');
    expect(mirrorWorkflow).toContain('vars.R2_BUCKET');
    expect(releaseScript).toContain('const publishedRelease = await githubRequest<GitHubRelease>');
    expect(releaseScript).toContain("prompt.question(`输入完整 tag");
    expect(releaseScript).toContain("draft: false");
    expect(releaseScript).toContain("ref: 'main'");
    expect(releaseScript).toContain('inputs: { tag: metadata.tag }');
  });
});
