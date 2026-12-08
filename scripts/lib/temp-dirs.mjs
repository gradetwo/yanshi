import { rmSync } from "node:fs";

const __tempPaths = [];

export function trackTemp(path) {
  __tempPaths.push(path);
  return path;
}

export function cleanupTempDirs() {
  for (let attempt = 0; attempt < 3; attempt += 1) {
    let left = 0;
    for (const path of __tempPaths) {
      try {
        rmSync(path, { recursive: true, force: true });
      } catch {
        left += 1;
      }
    }
    if (left === 0) return;
    try {
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 200);
    } catch {
    }
  }
}

export function trackedTempCount() {
  return __tempPaths.length;
}

if (!globalThis.__yanshiTempHooksInstalled) {
  globalThis.__yanshiTempHooksInstalled = true;
  process.on("exit", cleanupTempDirs);
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
    process.on(signal, () => {
      cleanupTempDirs();
      process.exit(1);
    });
  }
}
