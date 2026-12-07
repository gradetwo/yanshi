import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";

const local = join("node_modules", ".bin", process.platform === "win32" ? "wrangler.cmd" : "wrangler");
const cmd = existsSync(local) ? local : "wrangler";
const r = spawnSync(cmd, process.argv.slice(2), { stdio: "inherit" });
process.exit(r.status ?? 1);
