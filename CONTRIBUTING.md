# Contributing to `prev`

Thanks for checking out `prev`!

## Design Principles

- **Zero external Cargo crates:** `[dependencies]` in `Cargo.toml` stays empty. System libraries already present on macOS/Linux (`libz`, `libsqlite3`, Apple frameworks on macOS) are fine.
- **Fast cold start, small binary:** keep release builds fast and the stripped binary lean.
- **Focus-safe side-by-side UX:** opening or updating a Preview pane should never steal focus from the agent pane unless `--focus` is passed.

## Local Development

```sh
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

On Linux, install `libsqlite3-dev` and `zlib1g-dev` to build, plus `ffmpeg` and `poppler-utils` for image/PDF testing.

## Areas Where PRs Help Most

- Live-testing and polishing **Kitty**, **WezTerm**, and **Zellij** pane orchestration across layouts
- Linux PDF/image edge cases and terminal graphics compatibility (Sixel or tmux DCS KGP passthrough)
- Additional Mermaid diagram syntax and SVG primitives

## License

By contributing, you agree that your contributions will be dual-licensed under MIT OR Apache-2.0.
