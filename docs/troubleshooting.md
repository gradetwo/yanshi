# Operations, MCP Setup & Troubleshooting Guide / 运维、MCP 配置与排障指南

## 1. MCP Client Configuration Templates / 主流 MCP 客户端配置模板

> **Important:** A `--root` directory allows **one** writer process at a time (`.yanshi-write.lock`).
> If you want to watch an AI agent paint live in the browser while `yanshi-mcp` writes to `--root ~/paint`, start `yanshi-serve` in read-only watch mode:
> ```bash
> yanshi-serve --root ~/paint --read-only --watch --bind 127.0.0.1:8080
> ```

### Claude Desktop (`claude_desktop_config.json`)
```json
{
  "mcpServers": {
    "yanshi": {
      "command": "yanshi-mcp",
      "args": ["--root", "/Users/you/paint", "--doc", "mydoc"]
    }
  }
}
```

### Cursor (`.cursor/mcp.json`)
```json
{
  "mcpServers": {
    "yanshi": {
      "command": "yanshi-mcp",
      "args": ["--root", "${workspaceFolder}/.yanshi", "--doc", "canvas"]
    }
  }
}
```

### Codex CLI (`~/.codex/config.toml`)
```toml
[mcp_servers.yanshi]
command = "yanshi-mcp"
args = ["--root", "/Users/you/paint", "--doc", "mydoc"]
```

### Gemini CLI (`~/.gemini/settings.json`)
```json
{
  "mcpServers": {
    "yanshi": {
      "command": "yanshi-mcp",
      "args": ["--root", "/Users/you/paint", "--doc", "mydoc"]
    }
  }
}
```

---

## 2. Remote Deployment & Authentication / 远程部署与鉴权

- By default, `yanshi-serve` binds to `127.0.0.1:8080` (loopback).
- When binding to a non-loopback address (e.g., `--bind 0.0.0.0:8080`) or serving behind a reverse proxy with a non-local `Origin`, **you must set `YANSHI_API_KEY`**:
  ```bash
  export YANSHI_API_KEY="$(openssl rand -hex 32)"
  yanshi-serve --bind 0.0.0.0:8080 --root /var/lib/yanshi
  ```
- Pass the key via the `X-Yanshi-Key` HTTP header (never in query parameters, which leak into access logs and browser history).
- Token lifecycle tools (Owner role only):
  - `list_tokens` — list issued tokens (`token_id`, `actor`, `role`, `issued_at`, `expires_at`; never returns plaintext secrets).
  - `issue_token` — issue a scoped `owner` / `editor` / `viewer` token.
  - `revoke_token` — revoke immediately by plaintext `token` or by `token_id` (full SHA-256 digest or unique ≥8-char prefix from `list_tokens`).
  - Set `YANSHI_TOKEN_TTL_SECS=86400` to enforce automatic expiration on newly issued tokens.

---

## 3. Environment Variables & Memory Tuning / 环境变量与内存调优

| Variable | Default | Description |
|---|---|---|
| `YANSHI_API_KEY` | unset | Required when binding to non-loopback or accepting foreign `Origin` headers. |
| `YANSHI_EXPORT_DIR` | `<root>/exports` (with `--root`) or `./exports` | Sandbox directory allowed for `export_png`, `export_svg`, `export_timelapse`, `preview_canvas`, and `replay_jsonl` progress files. |
| `YANSHI_ASSETS_DIR` | auto-detected | Override path to `assets/` containing `brushes/`, `textures/`, `mediums/`. |
| `YANSHI_TOKEN_TTL_SECS` | unset (no expiry) | Default TTL in seconds for newly issued capability tokens. |
| `YANSHI_FSYNC` | `0` | Set to `1` / `true` to fsync after every atom append. |
| `YANSHI_BELOW_SIG_GROUPS` | `2` | Max cached below-layer composite groups (each 4K group ≈ 256 MiB). |
| `YANSHI_MAX_UPLOAD_BYTES` | `268435456` (256 MiB) | Max local/URL import & package size (HTTP request body limit is 32 MiB; both are reported in `/health`). |
| `YANSHI_WS_IDLE_TIMEOUT_SECS` | `300` | WebSocket idle read timeout in seconds (server sends Ping heartbeats every 30s). |
| `YANSHI_BATCH_RSS_LIMIT_MB` | `4096` | RSS watermark in MiB where long `batch` calls pause gracefully. |
| `YANSHI_GPU` / `--gpu` | `auto` | GPU compositing mode (`auto`, `on`, `off`). |

---

## 4. Common Troubleshooting / 常见故障排查

### `.yanshi-write.lock` conflict ("根目录已被进程 X 占用")
- **Cause:** Another writer (`yanshi-mcp` or `yanshi-serve`) is actively holding the `--root` lock.
- **Fix:**
  1. If you want `yanshi-serve` to observe a directory written by `yanshi-mcp`, start `yanshi-serve` with `--read-only --watch`.
  2. If the previous process crashed abnormally, Yanshi automatically detects dead PIDs across Linux, macOS, and Windows and recovers the stale lock. If a PID was reused by another unrelated process, stop any old Yanshi process and remove `<root>/.yanshi-write.lock`.

### `export_timelapse` fails with missing `ffmpeg` or blocks MCP
- Install `ffmpeg` with `libx264` support:
  - macOS: `brew install ffmpeg`
  - Ubuntu/Debian: `sudo apt install ffmpeg`
  - Windows: `winget install Gyan.FFmpeg`
- For large documents over single-threaded stdio MCP, pass `"async": true` to `export_timelapse` so it runs in a background thread and returns `job_id` immediately; poll with `get_job` and cancel with `cancel_job`.

### Missing system fonts for `draw_text`
- Call `list_fonts` first to inspect installed font families on the host.
- On minimal Linux containers, install Noto / DejaVu / CJK fonts and rebuild the font cache:
  ```bash
  sudo apt install fonts-noto-core fonts-noto-cjk fonts-dejavu-core && fc-cache -fv
  ```

### Corrupted `atoms.jsonl` line
- A truncated final line (e.g., from power loss) is automatically tolerated on load.
- If a middle line is corrupted, Yanshi reports the exact line number. Back up `<root>/docs/<doc_id>/atoms.jsonl`, inspect/remove the damaged line, and reopen the document.
