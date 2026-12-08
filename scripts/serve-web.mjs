
import { createServer } from "node:http";
import { readFileSync, existsSync, statSync } from "node:fs";
import { basename, extname, join, normalize, resolve } from "node:path";

const port = Number(process.argv[2] || 8899);
const root = resolve(process.argv[3] || "web");

const TYPES = {
  ".js": "text/javascript",
  ".mjs": "text/javascript",
  ".css": "text/css",
  ".html": "text/html; charset=utf-8",
  ".json": "application/json",
  ".wasm": "application/wasm",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".webp": "image/webp",
  ".svg": "image/svg+xml",
  ".ico": "image/x-icon",
  ".woff2": "font/woff2",
  ".myb": "application/octet-stream",
};

const server = createServer((request, response) => {
  let pathname = "/";
  try {
    pathname = decodeURIComponent(String(request.url || "/").split("?")[0]);
  } catch {
    response.writeHead(400).end("bad path");
    return;
  }
  if (pathname.endsWith("/")) pathname += "index.html";
  if (pathname === "/health") {
    response.writeHead(200, { "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store" });
    response.end(JSON.stringify({ ok: true, server: false, wasm: true,
      backend: "cpu", render_backend: "cpu",
      gpu_mode: "off", gpu_adapter_note: "static_deployment_has_no_server",
      max_channel_delta: null,
      max_channel_delta_note: "静态部署没有服务端 ⇒ 未做 GPU／CPU 比对（§6.3）" }));
    return;
  }
  const FAVICON = {
    "/favicon.svg": "brand/svg/icon-light.svg",
    "/favicon.png": "brand/png/favicon-32.png",
    "/favicon.ico": "brand/png/favicon.ico",
  };
  if (FAVICON[pathname]) pathname = "/" + FAVICON[pathname];
  const file = resolve(join(root, normalize(pathname)));
  if (!file.startsWith(root) || !existsSync(file) || !statSync(file).isFile()) {
    response.writeHead(404, { "content-type": "text/plain; charset=utf-8" });
    response.end("not found");
    return;
  }
  response.writeHead(200, {
    "content-type": TYPES[extname(file)] || "application/octet-stream",
    "cache-control": "no-store",
  });
    const body = readFileSync(file);
    if (basename(file) === "service-worker.js") {
      let stamp = "0";
      try { stamp = String(Math.floor(statSync(join(root, "viewer-app.js")).mtimeMs)); } catch { /* 用默认 */ }
      response.end(Buffer.from(body.toString("utf8").replaceAll("__BUILD_ID__", stamp), "utf8"));
      return;
    }
    response.end(body);
});

server.listen(port, "127.0.0.1", () => {
  console.log(`  web 服务：http://127.0.0.1:${port}（**根目录 ${root} ✓）`);
});
