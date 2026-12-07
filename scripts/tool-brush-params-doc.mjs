#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const [base, doc, token] = process.argv.slice(2);
if (!base || !doc || !token) {
  console.error("用法: node scripts/tool-brush-params-doc.mjs <base> <doc> <token>");
  process.exit(3);
}
try {
  execFileSync(process.execPath, [fileURLToPath(new URL("./brush-params-doc.mjs", import.meta.url)), "check", base, doc, token], { stdio: "inherit" });
} catch (error) {
  process.exit(typeof error.status === "number" ? error.status : 1);
}
