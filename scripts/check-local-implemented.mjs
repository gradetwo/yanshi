#!/usr/bin/env node
// Verify that api-local.js's declared LOCAL_IMPLEMENTED matches the actual local route
// branches and that every /api/tools/<name> case maps to a registered tool.

import fs from "node:fs";
import path from "node:path";

const filePath = path.resolve("crates/yanshi-http/assets/api-local.js");
const src = fs.readFileSync(filePath, "utf8");

const declMatch = src.match(/const\s+LOCAL_IMPLEMENTED\s*=\s*(\d+)\s*;/);
if (!declMatch) {
  console.error("✗ Missing LOCAL_IMPLEMENTED constant in api-local.js");
  process.exit(1);
}
const declared = Number(declMatch[1]);

const registryPath = path.resolve("crates/yanshi-server/src/tools_registry.rs");
const regSrc = fs.readFileSync(registryPath, "utf8");
const allTools = new Set();
for (const m of regSrc.matchAll(/tool!\(\s*"([a-z0-9_]+)"/g)) {
  allTools.add(m[1]);
}
for (const m of regSrc.matchAll(/ToolSpec\s*\{\s*name:\s*"([a-z0-9_]+)"/g)) {
  allTools.add(m[1]);
}

const actualRoutes = (src.match(/(?:url\.pathname|path)\s*===\s*"/g) || []).length;
const implemented = new Set();
const orphans = [];
for (const m of src.matchAll(/path\s*===\s*"\/api\/tools\/([a-z0-9_]+)"/g)) {
  if (allTools.has(m[1])) {
    implemented.add(m[1]);
  } else {
    orphans.push(m[1]);
  }
}

console.log(
  `  api-local.js LOCAL_IMPLEMENTED=${declared} | actual routes=${actualRoutes} | matched tool cases=${implemented.size} | registry total=${allTools.size}`
);
if (implemented.size === 0) {
  console.error("✗ Found 0 matched tool cases in api-local.js");
  process.exit(1);
}
if (declared !== actualRoutes) {
  console.error(
    `✗ LOCAL_IMPLEMENTED (${declared}) does not match actual route branches (${actualRoutes})`
  );
  process.exit(1);
}
if (orphans.length > 0) {
  console.error(`✗ Orphan /api/tools/* cases not in registry: ${orphans.join(", ")}`);
  process.exit(1);
}
console.log("  ✓ api-local.js local tool manifest check passed");
