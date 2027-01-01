import { expect, test } from 'bun:test';
import { chmodSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';

const script = join(import.meta.dir, '../scripts/sign-windows-pe.ts');

function fakeSsign(dir: string, logic: string): string {
  mkdirSync(dir, { recursive: true });
  const bin = join(dir, process.platform === 'win32' ? 'ssign.cmd' : 'ssign');
  if (process.platform === 'win32') {
    writeFileSync(bin, `@echo off\r\n${logic}\r\n`);
  } else {
    writeFileSync(bin, `#!/usr/bin/env bash\n${logic}\n`);
    chmodSync(bin, 0o755);
  }
  return `${dir}${delimiter}${process.env.PATH ?? ''}`;
}

function run(
  pathEnv: string,
  args: string[],
  extraEnv: Record<string, string>,
) {
  const env: Record<string, string | undefined> = { ...process.env, PATH: pathEnv };
  delete env.CERTUM_OTP;
  delete env.CERTUM_EMAIL;
  delete env.ATREADER_REQUIRE_WINDOWS_SIGN;
  return Bun.spawnSync([process.execPath, script, ...args], { env: { ...env, ...extraEnv } });
}

test('fails closed when no target PE path is passed', () => {
  const result = run(process.env.PATH ?? '', [], {});
  expect(result.exitCode).toBe(1);
  expect(result.stderr.toString()).toContain('missing PE file path');
});

test('skips signing without Certum credentials on local builds', () => {
  const dir = join(tmpdir(), `sign-windows-pe-skip-${Date.now()}`);
  const target = join(dir, 'weixin-reader.exe');
  const path = fakeSsign(
    dir,
    process.platform === 'win32' ? `type nul > "${join(dir, 'called')}"` : `touch '${join(dir, 'called')}'`,
  );
  try {
    writeFileSync(target, 'unsigned-pe');
    const result = run(path, [target], {});
    expect(result.exitCode).toBe(0);
    expect(result.stdout.toString()).toContain('unsigned');
    expect(existsSync(join(dir, 'called'))).toBe(false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('fails closed on official release when Certum credentials are missing', () => {
  const dir = join(tmpdir(), `sign-windows-pe-require-${Date.now()}`);
  const target = join(dir, 'weixin-reader.exe');
  const path = fakeSsign(
    dir,
    process.platform === 'win32' ? `type nul > "${join(dir, 'called')}"` : `touch '${join(dir, 'called')}'`,
  );
  try {
    writeFileSync(target, 'unsigned-pe');
    const result = run(path, [target], { ATREADER_REQUIRE_WINDOWS_SIGN: '1' });
    expect(result.exitCode).toBe(1);
    expect(result.stderr.toString()).toContain('CERTUM_EMAIL');
    expect(existsSync(join(dir, 'called'))).toBe(false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('signs through ssign with the account email and the exact target path', () => {
  const dir = join(tmpdir(), `sign-windows-pe-call-${Date.now()}`);
  const target = join(dir, 'weixin-reader.exe');
  const argsFile = join(dir, 'args');
  const path = fakeSsign(
    dir,
    process.platform === 'win32'
      ? `echo %1 %2 %3 > "${argsFile}"`
      : `printf '%s\\n' "$@" > '${argsFile}'`,
  );
  try {
    writeFileSync(target, 'unsigned-pe');
    const result = run(path, [target], {
      CERTUM_EMAIL: 'dancebell@gmail.com',
      CERTUM_OTP: 'otpauth://totp/x?secret=stub',
    });
    expect(result.exitCode).toBe(0);
    if (process.platform === 'win32') {
      expect(readFileSync(argsFile, 'utf8')).toContain('--email dancebell@gmail.com');
      expect(readFileSync(argsFile, 'utf8')).toContain(target);
    } else {
      expect(readFileSync(argsFile, 'utf8').trim().split('\n')).toEqual([
        '--email',
        'dancebell@gmail.com',
        target,
      ]);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
