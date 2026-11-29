import { copyFileSync, existsSync, readFileSync } from 'node:fs';

/**
 * 内容相同则不写盘：保住 mtime。
 * tauri dev 的 watcher 盯着 src/scripts，产物每次被重写（哪怕字节相同）都会
 * 触发 beforeDevCommand 重跑 → 再重写 → 循环，应用约每分钟重载一次，
 * 阅读页反复恢复位置，观感即「无输入自动翻页」。
 */
export const writeIfChanged = (
  tempPath: string,
  generatedPath: string,
  label: string,
): void => {
  const generated = readFileSync(tempPath);
  if (existsSync(generatedPath) && readFileSync(generatedPath).equals(generated)) {
    console.log(`${label} 与生成结果一致，保留现有文件。`);
    return;
  }
  copyFileSync(tempPath, generatedPath);
  console.log(`${label} 已生成。`);
};