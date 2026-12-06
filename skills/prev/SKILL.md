---
name: prev
description: Show the user a file in a side-by-side terminal Preview pane without being asked whenever seeing it beats reading about it. Covers images, renders, screenshots, PDFs, Markdown with Mermaid, CSV, XLSX or SQLite tables, JSON, code ranges, git diffs, and before/after image compares. Works in tmux, Kitty, WezTerm, Zellij, and Rex.
---

# prev: show it beside the conversation

`prev <path>` opens a side-by-side Preview pane to the right of your pane, or reuses the one you already opened. It shows **one thing at a time**: each call replaces what the pane showed. Focus stays in your pane.

Works automatically inside **tmux**, **Kitty** (with `allow_remote_control`), **WezTerm**, **Zellij**, and **Rex**.

## Open it proactively when

- You wrote or changed an image, chart, render, screenshot, PDF, SVG, or video frame. Show it right after making it.
- You're discussing a specific part of a file. Show the range: `prev src/app.rs:120-160`.
- A result is tabular or a document: CSV, XLSX, SQLite, JSON, or a Markdown report/plan (with Mermaid diagrams).
- You're about to ask "does this look right?" Show it first, then ask.
- You changed code and want review or sign-off. Show the diff: `prev --diff` or `prev --diff -- path`.
- You're comparing two visual states: `prev --compare before.png after.png`.

Do not open:
- Trivial files or files you only read for yourself.
- Anything inside a loop: call `prev` once per artifact the user should see, not once per iteration.
- Outside a supported multiplexer (no `TMUX`, `KITTY_WINDOW_ID`, `WEZTERM_PANE`, `ZELLIJ`, or `REX_BLOCK`), `prev` runs inline in the current terminal and takes over the TTY — do not invoke it inline from a non-interactive agent shell.

## Commands

```sh
prev path/to/file                      # show it (replaces the pane's current view)
prev src/main.rs:40-95                 # code with the range highlighted
prev report.pdf --page 4 --find "SLA"  # PDF at a page, with search hits
prev --compare before.png after.png    # wipe / 2-up / pixel diff
prev --diff                            # working-tree git diff
prev a.png b.png c.png                 # several at once as a small gallery (rare)
prev --new other.pdf                   # a second pane stacked below, only when both must stay visible
prev --add more.csv                    # add a tab instead of replacing (rare)
prev status --json                     # what your Preview pane(s) show
prev close                             # close your newest Preview pane; --all closes every one
```

## Notes

- One Preview pane per agent pane by default, so other agents' panes are untouched. Use `--window` to share one pane per window/tab.
- Prefer replacing over stacking. Use `--new` only when the user needs two things visible at once; `--compare` usually fits better.
- Run `prev close` when you move on to an unrelated topic and the old view would mislead.
- The user can press `c` in the Preview pane to send a quoted `[preview path:loc] note` right back into your prompt (`C` submits immediately).
