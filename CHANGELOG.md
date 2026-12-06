# Changelog

All notable changes to `prev` are documented in this file.

## [0.1.0] - 2026-12-06

### Added
- Side-by-side persistent Preview pane orchestration with pluggable multiplexer backends:
  - **tmux** (`split-window`, `display-popup` for `--float`, `send-keys -l` for `c` callouts)
  - **Rex** (`rex split`, `session.new_layer`, `rex send`, optional `rex/prev.lua` helper)
  - **Kitty** (`kitten @ launch`, overlay `--float`, `kitten @ send-text` when remote control is enabled)
  - **WezTerm** (`wezterm cli split-pane`, `wezterm cli send-text`)
  - **Zellij** (`zellij run`, `--floating`, OSC 52 clipboard fallback for callouts)
- `--mux <auto|tmux|zellij|kitty|wezterm|rex|none>` flag and `PREV_MUX` env override, plus `-V`/`--version`.
- Universal zero-Cargo-crate terminal previewer (~1 MB binary):
  - Native macOS Swift bridge for `ImageIO`, `PDFKit` (pages, outline, search bounding boxes), and `CoreText`
  - Linux fallback for images (`ffmpeg`) and PDFs (`poppler-utils`) plus embedded bitmap font
  - Kitty Graphics Protocol (`U=1` virtual placeholders, pixel-cropped zoom/pan, 48 MiB LRU) + Unicode half-block (`▀`) fallback
  - Before/after image comparison (`--compare` with `--wipe`, `--2up`, `--diff`)
  - Markdown with built-in pure-Rust Mermaid diagrams (flowchart, sequence, pie) and inline images
  - Built-in pure-Rust SVG rasterizer
  - WAL-safe read-only SQLite viewer with live `SELECT` queries, CSV/TSV (`mmap`), XLSX, DOCX, JSON/JSONL, YAML, TOML, XML/plist, NumPy `.npy`/`.npz`, `.eml`, ZIP/TAR, git diffs (`--diff`), line ranges (`file:L1-L2`), hex viewer
- Two-way callout loop (`c` stages `[preview path:loc] note` into the originating agent pane; `C` submits).
- Standard Agent Skill (`skills/prev/SKILL.md`) and Claude Code plugin manifest (`.claude-plugin/`).

### Fixed
- DEC 2031 (`CSI ? 997;2 n`) OS appearance notifications no longer clobber dark terminal themes on macOS Light Mode; `prev` re-queries OSC 10/11 background/foreground luminance instead.
- External open (`o`) falls back cleanly to `open` (macOS) and `xdg-open` (Linux) outside Rex.
