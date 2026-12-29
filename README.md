<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/svg/logo-horizontal-dark.svg">
    <img src="assets/brand/svg/logo-horizontal.svg" alt="Yanshi" width="320">
  </picture>
</p>

# Yanshi 偃师

[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](https://github.com/the-shop/mitnc/blob/main/LICENSE)

[中文](README.zh-CN.md) | **English**

**Yanshi is an AI-native headless painting engine: every edit is an atom appended to a log, and the picture is the fold of that log.**

**▶ Try it live — [yanshi-online.wangda.today](https://yanshi-online.wangda.today)** — the same Rust kernel
running as WebAssembly in your browser. No install, nothing to set up.

<table>
<tr><td><a href="web/showcase/painting-summer-girl.mp4"><img src="web/showcase/painting-summer-girl.webp" alt="Anime girl in a summer dress — painting in progress" width="100%"></a></td><td><a href="web/showcase/painting-white-dress.mp4"><img src="web/showcase/painting-white-dress.webp" alt="Classical oil painting, woman in a white dress — painting in progress" width="100%"></a></td><td><a href="web/showcase/painting-teal-portrait.mp4"><img src="web/showcase/painting-teal-portrait.webp" alt="Realistic portrait on teal — painting in progress" width="100%"></a></td></tr>
</table>

<p align="center"><em>Painted stroke by stroke by an AI agent driving this engine's own MCP tools. Click for the full video.</em></p>

- **One kernel, two hosts.** The same Rust kernel runs natively on the server and as WebAssembly in the browser,
  so local rendering and server rendering are one implementation, not two approximations.
- **A package is self-contained.** A `.yanshi` package carries the atom log and every blob it references, and
  importing it elsewhere reproduces the picture.

An MCP server and a web viewer sit on top of that engine, so an agent and a person work on the same document — a canvas where people and AI create together.

## Gallery

Paintings made **by an AI agent driving this app's own MCP tools** (no UI scripting, no manual
retouching). The references — public-domain Degas paintings at the Met and the NGA — were used to
study style only: **no reference bitmap was imported**, so every pixel is a brush or medium stroke
recorded as ordinary atoms.


<a href="web/showcase/degas-backstage-oil.png"><img src="web/showcase/degas-backstage-oil.png" alt="Backstage" width="260"></a> <a href="web/showcase/degas-four-dancers-oil.png"><img src="web/showcase/degas-four-dancers-oil.png" alt="Four dancers" width="260"></a> <a href="web/showcase/ballet-reference-study-4k.png"><img src="web/showcase/ballet-reference-study-4k.png" alt="Ballet reference study (4K)" width="260"></a>


These paintings were produced by an outside agent driving the same MCP tools; the per-painting numbers (canvas size, layer/anchor counts) come from its own package.
Its reports also list what it did **not** verify (it did not run this repo's own criteria), so treat
the pictures as a showcase rather than as acceptance evidence.

How these were painted — and how to paint so that a picture does not read as **filling in a
colouring book** (large brush first, one stroke = one mass, `smudge`/`classic-knife` to blend the
seams, thin `glaze` vs thick `impasto`) — is written up in
[`skills/yanshi-painting/`](skills/yanshi-painting/SKILL.md).

## Install

Prebuilt binaries, **no Rust toolchain needed** — Linux x86_64 (static), Intel macOS, Apple Silicon.

```bash
curl -fsSL https://raw.githubusercontent.com/gradetwo/yanshi/main/scripts/install.sh | sh
```

That resolves the release asset for your platform, **verifies its SHA256** against the published
`SHA256SUMS`, unpacks it to `~/.local/share/yanshi/<version>`, and puts `yanshi-serve` and `yanshi-mcp`
into `~/.local/bin` as thin wrappers.

**Trust boundary:** the checksum file ships in the same release as the tarball, so this check catches
truncated downloads and mirror mix-ups — it does **not** protect against a compromised upstream release.
Downloads are HTTPS-only (curl `--proto`/`--proto-redir`, wget `--https-only`).

The tarball is **self-contained**: brushes, brush previews, mediums, palettes, material assets, brand assets and
the WASM kernel all ship inside it, and the binaries locate them through the package layout
(`bin/…` next to `share/yanshi/…`), so nothing depends on where you unpack it.

```bash
# Single-writer mode (pick one writer per --root):
yanshi-serve --root ~/paint --doc mydoc --bind 127.0.0.1:8080               # open http://127.0.0.1:8080/
yanshi-mcp   --root ~/paint --doc mydoc                                     # stdio MCP server for AI clients

# Parallel live-watch mode (yanshi-mcp writes, yanshi-serve watches read-only):
yanshi-serve --root ~/paint --doc mydoc --read-only --watch --bind 127.0.0.1:8080

# Inspect the tool surface:
yanshi-mcp   --list-tools --profiles core
```

Windows PowerShell one-liner (x86_64-pc-windows-msvc):

```powershell
irm https://raw.githubusercontent.com/gradetwo/yanshi/main/scripts/install.ps1 | iex
```

See [Operations, MCP Client Configs & Troubleshooting](docs/troubleshooting.md) for Claude Desktop, Cursor, Codex CLI, and Gemini CLI config templates, remote `YANSHI_API_KEY` setup, and common troubleshooting.

Knobs: `YANSHI_VERSION=v0.2.1` (default `latest`), `YANSHI_PREFIX`, `YANSHI_BIN_DIR`, and
`YANSHI_DRY_RUN=1` to print the plan without touching the disk.

**Prebuilt packages cover:** Linux x86_64 (`x86_64-unknown-linux-gnu-static`), Linux arm64
(`aarch64-unknown-linux-gnu`), macOS Intel & Apple Silicon, and Windows x86_64
(`x86_64-pc-windows-msvc`, via the PowerShell one-liner above or the `.msi`/`.tar.gz` assets on the
[releases page](https://github.com/gradetwo/yanshi/releases)). On other platforms, build from source
(`cargo build --release -p yanshi-http -p yanshi-mcp`, or `make release`).

## Quick start

**Requirements**

- **Rust** — the stable toolchain pinned by [`rust-toolchain.toml`](rust-toolchain.toml), including the
  `rustfmt` and `clippy` components.
- **`make`** and a POSIX shell — every entry point below is a Make target that calls `scripts/`.
- Optional, to get **client-side rendering** (the browser kernel):
  `rustup target add wasm32-unknown-unknown` and `wasm-bindgen-cli` **0.2.129**
  (`cargo install wasm-bindgen-cli --version 0.2.129 --locked`). Its version must match the
  `wasm-bindgen` crate, or the generated glue will not load the `.wasm`.
  **Without both, the server still starts** and the viewer renders on the server side.
- Optional, only to run the criteria: **Node** and **chromium**
  (the runner skips browser criteria when chromium is absent).

**Build and run**

```bash
git clone https://github.com/gradetwo/yanshi.git && cd yanshi
make dev        # build the WASM kernel if the toolchain is present, build the server, start it
                # ⇒ open http://127.0.0.1:8110/  (the page obtains its capability token)

# Note: if you downloaded a zip archive instead of git clone, run `chmod +x scripts/*.sh` before invoking scripts directly (`make` targets invoke `bash` explicitly).
```

Data lives in `~/.local/share/yanshi/workspace` by default. To change the port or the data root, set
`PORT` / `ROOT` — **both** forms work: GNU make puts command-line variables into the environment of
its recipes (verified against `printenv PORT`), and `scripts/dev.sh` reads them from there:

```bash
PORT=9000 make dev
make dev PORT=9000               # same thing — the variable DOES reach the recipe
ROOT=/tmp/yanshi PORT=9000 make dev
make serve PORT=9000             # `make serve` additionally threads an explicit --port
```

Then:

```bash
make check      # fmt + clippy + tests — the three gates to run before pushing
make test       # workspace tests (the fast set); make test-heavy runs the long #[ignore]d jobs
make serve      # rebuild -p yanshi-http and serve (run this before verifying tools with curl)
make release    # build the release package
make help       # every target
```

## Credits


The project is MITNC-1.0 (see `LICENSE`), with two notable exceptions and additions.

`assets/brushes` holds 200 brushes from **mypaint-brushes 2.0.2**, which is **CC0 1.0**; the upstream `COPYING` is kept
there as `LICENSE-CC0.txt`.

Paper and canvas grain assets are being sourced from CC0 providers rather than from MyPaint's own assets, whose
GPL-2.0-or-later licence would have put a second licence in the tree; the earlier copy was removed for that reason,
so everything shipped today is MITNC-1.0 or CC0.

`assets/palettes` holds **Open Colors** (15 families, 132 colours), which is MIT, and is the palette set the
project owner chose to replace MyPaint's own. sK1's public domain palettes are still to be located, since they are
not in the repository that was checked.

Brush engine came from **Hokusai** (Apache-2.0 or MIT) as described above.

The leash ink-physics work (root–tip leash stamps, teardrop footprint, continuous feibai,
dual-layer fixation, stroke recording/replay probes) was inspired by **翰墨 Hanmo** by
**CatsJuice** (<https://github.com/CatsJuice/hanmo>), with thanks. That repository carries
no LICENSE, so no code was copied: the mechanisms were studied and reimplemented
independently in this codebase.
- **Rust libraries**: `serde` and `serde_json` (MIT / Apache-2.0), `sha2` (MIT / Apache-2.0), `thiserror` (MIT / Apache-2.0), `proptest` (MIT / Apache-2.0), and `libm` (MIT) — the last one so that the server and the browser share one implementation of the maths and stay bit-identical.
- **People**: a place is kept here for the contributors and reviewers to be listed. Volunteer to be named.

## Where the name comes from

Yanshi is the artificer in the *Liezi*, "Questions of Tang", who builds a mechanical performer. The passage:

> 周穆王西巡狩，越昆侖，不至弇山。反還，未及中國，道有獻工人名偃師，穆王薦之，問曰：「若有何能？」偃師曰：「臣唯命所試。然臣已有所造，願王先觀之。」穆王曰：「日以俱來，吾與若俱觀之。」翌日，偃師謁見王。王薦之曰：「若與偕來者何人？」對曰：「臣之所造能倡者。」穆王驚視之，趨步俯仰，信人也。巧夫，顉其頤，則歌合律；捧其手，則舞應節。千變萬化，惟意所適。王以為實人也，與盛姬內御並觀之。技將終，倡者瞬其目而招王之左右侍妾。王大怒，立欲誅偃師。偃師大懾，立剖散倡者以示王，皆傅會革木膠漆白黑丹青之所為。王諦料之，內則肝膽心肺脾腎腸胃，外則筋骨支節皮毛齒髮，皆假物也，而無不畢具者。合會復如初見。王試廢其心，則口不能言；廢其肝，則目不能視；廢其腎，則足不能步。穆王始悅而歎曰：「人之巧乃可與造化者同功乎！」詔貳車載之以歸。夫班輸之雲梯，墨翟之飛鳶，自謂能之極也。弟子東門賈、禽滑釐聞偃師之巧以告二子，二子終身不敢語藝，而時執規矩。

> (After [Chinese Text Project, *Liezi*, "Tang Wen"](https://ctext.org/liezi/tang-wen/zhs); transcribed here in simplified characters.)

What is worth borrowing from the story is not the cleverness but that **the construction and the behaviour are separable**. Opened up, the singing, dancing figure is leather, wood, glue, lacquer and pigment. Take away its heart, liver or kidney and it cannot speak, see or walk; **put it back together and it is as it was**.

That is the part this project matches:

- **The log is the construction.** Every edit is an atom appended to the log, and the picture is the result of folding it.
- **Taken apart and reassembled, the result is the same.** A `.yanshi` package carries the atom log and every blob it references, and importing it into another workspace is byte for byte identical.
- **One kernel produces the behaviour.** The native build for the server and the WebAssembly build for the browser are the same implementation, not two approximations of each other.

The passage ends with the king marvelling that a person's craft could rival nature. **We do not claim that.** This project writes down how the tool is built, and it writes down what it cannot do as well as what it can.

## Logo

The mark is a **slingshot**: a forked frame, two rubber bands and a red pellet. It takes its inspiration from a line in the film *Who Cares* (《谁说我不在乎》):

> 抽出裤衩里的猴皮筋，做成弹弓打你们家玻璃。

> (Take the rubber band out of your underpants and make a slingshot to break your window.) [Clip](https://www.bilibili.com/video/BV1Rw411c7Bx/) on bilibili; the film's rights belong to its rights holders.

What it borrows is the gesture in a joke, **making something usable out of whatever is at hand**, which is the same attitude the project takes: write the construction down, use what works, and say so when it does not.

## What's new in v0.3.2

- Fixed: rotating a non-square canvas 90°→270° lost content (creator round-9 HIGH 1).
- Fixed: fill alpha:1 sentinel pierced by opacity (creator round-9 HIGH 2).
- Fixed: mask wrong-field robustness defect.
- CI/release runners migrated from macos-14 to macos-15.
- Y26 integration branch fully merged (including the follow-up merge 1ffc5772 that closed 9 commits).

See [docs/releases/v0.3.2.md](docs/releases/v0.3.2.md) for the release note.

## Documentation

- [Design document](docs/design/yanshi-v1.0-draft4.md) — the specification.
- [Tool examples](docs/design/tool-examples.md) — a copyable call for every tool.
- [Implementation notes](docs/design/implementation-notes.md) — module map, decisions where the
  specification is silent, measured performance data, known deviations.
- [docs/tools.md](docs/tools.md) — tools, adjustments, filters, retouch, masks, collaboration.
- [scripts/README.md](scripts/README.md) — acceptance scripts, including the browser UI check
  that asserts a stroke stays on the canvas after a commit.
- Repository layout: `crates/yanshi-core` (atoms, log, fold, CAS), `-render` (compute kernel),
  `-server` (document service, tool layer), `-http` (transport, viewer, `yanshi-serve`),
  `-mcp`, `-wasm` (browser kernel); `scripts/`, `deploy/`, `docs/design/`.
- [SECURITY.md](SECURITY.md) — threat model and reporting.

Detailed operational documentation — release packaging, viewer controls, brushes, material assets, palettes, compatibility and the rest — lives in [docs/guide.md](docs/guide.md).

## License

MITNC-1.0. See [LICENSE](LICENSE).
