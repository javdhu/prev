# prev

**Give your coding agent a side-by-side Preview pane — and talk back to it.**

`prev` is a ~1 MB terminal Preview built in zero-crate Rust 2024 (with a native macOS Swift bridge for `ImageIO`, `PDFKit`, and `CoreText`). When a coding agent (Claude Code, Codex, OpenCode, Gemini CLI, etc.) runs `prev report.pdf` or `prev --compare before.png after.png`, `prev` opens or reuses a single Preview pane beside the agent without stealing focus. Press `c` inside the Preview pane to stage a quoted `[preview path:loc] note` directly back into the agent's prompt.

Works side-by-side in **tmux** and **Rex** (verified live), with experimental support for **Kitty**, **WezTerm**, and **Zellij** — or inline in any terminal (**Ghostty**, **iTerm2**, **Alacritty**, **SSH**).

![Side-by-side coding agent and prev SQLite pane in tmux](docs/screenshots/hero-tmux.png)

---

## Why `prev`?

Coding agents constantly produce artifacts you want to *see*, not read descriptions of: renders, screenshots, before/after diffs, PDFs, Mermaid diagrams, spreadsheets, SQLite tables, and code ranges.

- **One persistent pane per agent:** every `prev <path>` call replaces the current view in place over a local Unix IPC socket — no tab sprawl, no focus stealing, and sibling agents never step on each other's panes.
- **Two-way visual loop (`c` / `C`):** press `c` while looking at a PDF page, code range, SQLite table, or image compare to type a note; `prev` injects `[preview path:loc] your note` back into the originating agent pane (`c` stages it so you can edit; `C` submits).
- **One binary, zero Cargo crate dependencies:** `[dependencies]` is empty in `Cargo.toml`. Compiles in seconds to a ~1 MB native binary with Kitty Graphics Protocol (`U=1` virtual placeholders, pixel-cropped zoom/pan, 48 MiB LRU cache) and automatic Unicode half-block (`▀`) fallback when KGP isn't available.

---

## Screenshots

<table>
  <tr>
    <td width="50%">
      <strong>Before / After Image Wipe Compare</strong><br/>
      <code>prev --compare before.png after.png --wipe</code>
      <img src="docs/screenshots/image-compare.png" alt="Before and after image wipe comparison in Ghostty" />
    </td>
    <td width="50%">
      <strong>Native PDFKit + Search Bounding Boxes</strong><br/>
      <code>prev --find latency report.pdf</code>
      <img src="docs/screenshots/pdf-search.png" alt="PDF rendering with search hit bounding box highlights" />
    </td>
  </tr>
  <tr>
    <td width="50%">
      <strong>Markdown with Pure-Rust Mermaid Diagrams</strong><br/>
      <code>prev architecture.md</code>
      <img src="docs/screenshots/markdown-mermaid.png" alt="Markdown document with inline Mermaid sequence diagram" />
    </td>
    <td width="50%">
      <strong>WAL-Safe SQLite, CSV &amp; XLSX Tables</strong><br/>
      <code>prev metrics.db</code>
      <img src="docs/screenshots/sqlite-table.png" alt="SQLite database table viewer" />
    </td>
  </tr>
</table>

---

## Install

### Homebrew (macOS & Linux)

```sh
brew install javdhu/tap/prev
```

### Cargo (crates.io)

```sh
cargo install prev
```

### Prebuilt Binaries

Download the latest release tarball for macOS (`arm64` / `x86_64`) or Linux (`x86_64` / `arm64`) from [GitHub Releases](https://github.com/javdhu/prev/releases).

### Build from Source

Requires Rust 1.88+ (edition 2024). On macOS, Xcode Command Line Tools (`swiftc`) is used automatically by `build.rs`. On Linux, install system `libsqlite3-dev` and `zlib1g-dev`.

```sh
git clone https://github.com/javdhu/prev.git
cd prev
cargo build --release
cp target/release/prev ~/.local/bin/prev
```

---

## Teach Your Coding Agent to Use `prev`

`prev` ships an [Agent Skill](skills/prev/SKILL.md) that tells your coding agent *when* to open visuals automatically (after generating images/charts/PDFs, before asking "does this look right?", when pointing at line ranges or diffs) and *when not to* (no spam in loops).

### Agent Skills CLI (Claude Code, Codex, Cursor, Gemini CLI, OpenCode)

```sh
npx skills add javdhu/prev
```

### Claude Code Plugin Marketplace

```text
/plugin marketplace add javdhu/prev
/plugin install prev@prev
```

### Manual Copy

```sh
mkdir -p ~/.claude/skills/prev
cp skills/prev/SKILL.md ~/.claude/skills/prev/SKILL.md
```

---

## Usage

```sh
prev path/to/file                      # show in side-by-side Preview pane (replaces current view)
prev src/main.rs:40-95                 # code with line range highlighted
prev report.pdf --page 4 --find "SLA"  # PDF at page 4 with search bounding boxes
prev --compare before.png after.png    # interactive wipe / 2-up / pixel diff
prev --diff                            # working-tree git diff
prev --diff -- src/ui/                 # scoped git diff
prev a.png b.png c.png                 # gallery view
prev --add more.csv                    # add a tab instead of replacing
prev --new other.pdf                   # open a second Preview pane stacked below the first
prev --float diagram.svg               # floating Quick Look overlay / popup
prev --follow app.log                  # live reload + follow end
prev --here file.png                   # run inline in the current terminal
prev status --json                     # inspect open Preview pane(s)
prev close                             # close newest Preview pane (--all closes every one)
```

### Options

| Flag | Description |
| --- | --- |
| `--mux <name>` | Override pane backend: `auto`, `tmux`, `zellij`, `kitty`, `wezterm`, `rex`, `none` (or `PREV_MUX`) |
| `--ratio <N>` | Split width percentage (`15`–`85`, default `45`) |
| `--focus` | Move focus into the Preview pane on open |
| `--window` | Share one Preview pane across the whole window / tab |
| `--slot <name>` | Target a named Preview pane slot |
| `--json` | Machine-readable JSON output |
| `-V`, `--version` | Print version |

---

## Terminal & Multiplexer Support

| Backend | Detection | Side-by-Side Split | `--float` | `c` Callout to Agent | Status |
| --- | --- | --- | --- | --- | --- |
| **tmux** | `TMUX` + `TMUX_PANE` | `split-window -h/-v -d` | `display-popup` | `send-keys -l` | Verified live |
| **Rex** | `REX_BLOCK` | `rex split` | `session.new_layer` | `rex send` | Verified live |
| **Kitty** | `KITTY_WINDOW_ID` + remote control | `kitten @ launch --keep-focus` | `--type=overlay` | `kitten @ send-text` | Experimental¹ |
| **WezTerm** | `WEZTERM_PANE` | `wezterm cli split-pane` | inline fallback | `wezterm cli send-text` | Experimental |
| **Zellij** | `ZELLIJ` / `ZELLIJ_SESSION_NAME` | `zellij run -d right` | `--floating` | OSC 52 clipboard² | Experimental |
| **Any terminal** | fallback / `--here` | inline TUI | — | OSC 52 clipboard | Verified live |

1. **Kitty:** requires `allow_remote_control yes` in `kitty.conf` for side-by-side pane spawning. If remote control is disabled, `prev` probes `ls` and falls back to inline `--here` mode. Kitty, WezTerm, and Zellij backends are compiled and unit-tested but not yet live-tested across layouts — issue reports and PRs welcome.
2. **Zellij:** Zellij's CLI doesn't currently support targeting an arbitrary pane ID for `write-chars`, so `c` copies the formatted `[preview path:loc] note` to your clipboard via OSC 52.
3. **Graphics inside tmux:** `prev` uses Kitty Graphics Protocol directly in Ghostty, Kitty, WezTerm, and Rex, and automatically falls back to Unicode half-blocks (`▀`) when KGP isn't advertised (including default tmux).

---

## Platform Notes & Dependencies

`prev` has **zero external Cargo crate dependencies** (`[dependencies]` in `Cargo.toml` is empty) and links only standard system libraries (`libz`, `libsqlite3`).

- **macOS (primary):** Links Apple's system frameworks (`ImageIO`, `PDFKit`, `CoreText`, `CoreGraphics`, `AppKit`) via a 480-line Swift bridge compiled by `build.rs`. Images (including HEIC, EXR, PSD, animated GIF/WebP), PDFs with search bounding boxes, and Retina text rendering in Mermaid/SVG diagrams work out of the box with nothing extra installed.
- **Linux (beta):** Pure-Rust viewers (Markdown, Mermaid/SVG with embedded bitmap font, syntax-highlighted code, diffs, JSON/YAML/TOML, CSV/TSV, XLSX, DOCX, SQLite, archives, hex, PNM) work with no extra tools. For raster images and PDFs on Linux, install runtime tools:
  - `ffmpeg` — image decoding
  - `poppler-utils` (`pdfinfo`, `pdftoppm`, `pdftotext`) — PDF rendering and text search

---

## Supported Formats

| Category | Formats & Capabilities |
| --- | --- |
| **Images** | PNG, JPEG, GIF (animated), WebP, HEIC, AVIF, TIFF, EXR, PSD, BMP, PNM/PGM/PPM (with Viridis colormap); zoom, pan, rotate, pixel inspector, EXIF metadata |
| **Image Compare** | Interactive wipe slider (`--wipe`), 2-up side-by-side (`--2up`), amplified pixel diff (`--diff`) |
| **PDF** | Page rendering, outline/TOC sidebar, full-text search with bounding-box highlights, page text copy |
| **Markdown** | Styled headings, tables, syntax-highlighted fenced blocks, inline images, built-in pure-Rust **Mermaid** diagrams (flowchart, sequence, pie) |
| **Vector** | Built-in pure-Rust **SVG** rasterizer |
| **Data & Tables** | CSV/TSV (`mmap` for large files), Excel `.xlsx`/`.xlsm` (multi-sheet), **SQLite** (WAL-safe read-only + live `SELECT` queries), JSON/JSONL tree, YAML, TOML, XML/plist, NumPy `.npy`/`.npz` |
| **Code & Diffs** | Lexical syntax highlighting for 20+ languages, `:L1-L2` line range highlights, working-tree `git diff` (`--diff`), live reload & `--follow` |
| **Documents & Archives** | Word `.docx`, `.eml` email, ZIP/TAR archive browser, directory browser, binary hex viewer, video/audio metadata & frames |

---

## Keyboard Shortcuts

| Key | Action |
| --- | --- |
| `j` / `k` / Scroll | Scroll (or pan when zoomed) |
| `d` / `u` · `Space` / `b` | Half-page / full-page scroll |
| `[` / `]` · `{` / `}` | Prev/next page or sheet · prev/next tab |
| `+` / `-` / `0` / `z` | Zoom in/out · fit · toggle 2× |
| `w` / `r` / `m` | Cycle compare mode · rotate 90° / raw · colormap |
| `s` / `Tab` / `1`–`9` | Toggle sidebar · focus sidebar · switch tab |
| `/` · `n` / `N` · `:` | Search (or SQLite `SELECT`) · next/prev hit · jump to line/page |
| `i` / `v` / `y` | Inspector · select line range · copy reference (OSC 52) |
| `c` / `C` | Stage / submit `[preview path:loc]` callout note to agent pane |
| `g` / `G` / `Ctrl-R` | Top · follow tail · reload |
| `o` / `x` / `q` / `?` | Open externally · close tab · quit · shortcuts |

---

## Architecture

- **Zero Cargo crates:** all terminal I/O (`termios`, `ioctl`, `poll`, `mmap`), VT/Kitty keyboard/SGR pixel-mouse parsing, Kitty Graphics Protocol (`U=1` + direct crop + 48 MiB LRU), JSON/YAML/TOML/CSV/ZIP/XLSX/DOCX/Markdown/PNM parsers, SVG & Mermaid layout/rasterizers, lexical syntax highlighter, LIFO worker pool, and Unix socket JSON-RPC live in ~14k lines of self-contained Rust 2024.
- **Terminal-first theme adaptation:** queries OSC 10/11 background/foreground luminance directly and handles DEC 2031 notifications without clobbering dark terminal themes on light OS appearances.
- **WAL-safe SQLite:** reads live WAL databases safely without mutating files or breaking readers.

---

## License

Dual-licensed under either [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
