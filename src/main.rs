#![allow(dead_code)]

mod docs;
mod gfx;
mod mux;
mod parsers;
mod platform;
mod runtime;
mod sys;
mod term;
mod ui;

use docs::{CompareMode, Document};
use mux::{MuxContext, MuxKind, MuxPreference};
use parsers::json::Json;
use std::path::{Path, PathBuf};
use std::time::Duration;
use term::input::Theme;
use ui::{App, parse_path_with_lines};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn print_usage() {
    eprintln!(
        "prev {VERSION} — side-by-side terminal Preview for coding agents & humans\n\
         \n\
         Usage:\n\
         \x20 prev <path>[:L1[-L2]]               Show one file in this pane's Preview pane (replaces current view)\n\
         \x20 prev <a> <b> ...                    Show several files as a gallery in that pane\n\
         \x20 prev --add <path>                   Add a tab to the Preview pane instead of replacing\n\
         \x20 prev --new <path>                   Open another Preview pane (stacked below the first)\n\
         \x20 prev --float <path>                 Open in a floating popup / overlay (tmux, Zellij, Kitty, Rex)\n\
         \x20 prev --here <path>                  Run directly in the current terminal\n\
         \x20 prev --compare <a> <b> [--wipe|--diff|--2up]\n\
         \x20 prev --diff [git diff args...]      Preview git changes\n\
         \x20 prev --page N [--find STR] <pdf>    Open PDF at page / search query\n\
         \x20 prev --follow <file>                Live reload + follow end\n\
         \x20 prev status [--json]                Show what this pane's Preview pane(s) have open\n\
         \x20 prev close [--all]                  Close the newest Preview pane (--all: every one)\n\
         \n\
         Options:\n\
         \x20 --mux NAME      Pane backend: auto, tmux, zellij, kitty, wezterm, rex, none (or PREV_MUX)\n\
         \x20 --ratio N       Split width percentage (default: 45)\n\
         \x20 --focus         Move focus into Preview pane on open\n\
         \x20 --window        Share one Preview pane across the whole window / tab\n\
         \x20 --slot NAME     Use a named Preview pane instead of this pane's own\n\
         \x20 --json          Print machine-readable JSON output\n\
         \x20 -V, --version   Print version and exit\n\
         \x20 -h, --help      Print this help and exit\n\
         \x20 --test-falsifier  Run live 4-quadrant KGP crop + occlusion + U=1 visual test"
    );
}

fn main() {
    if let Err(err) = run_cli() {
        eprintln!("prev: {err}");
        std::process::exit(1);
    }
}

fn run_cli() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        print_usage();
        return Ok(());
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("prev {VERSION}");
        return Ok(());
    }

    let mut serve = false;
    let mut sock_arg: Option<PathBuf> = None;
    let mut origin_arg = String::new();
    let mut mux_pref = std::env::var("PREV_MUX")
        .ok()
        .map(|v| MuxPreference::parse(&v))
        .transpose()?
        .unwrap_or(MuxPreference::Auto);
    let mut here = false;
    let mut float_mode = false;
    let mut focus = false;
    let mut follow = false;
    let mut json_out = false;
    let mut falsifier = false;
    let mut ratio: u8 = 45;
    let mut slot_override: Option<String> = None;
    let mut page: Option<usize> = None;
    let mut find: Option<String> = None;
    let mut compare_mode: Option<CompareMode> = None;
    let mut diff_mode = false;
    let mut add_mode = false;
    let mut new_pane = false;
    let mut window_scope = false;
    let mut positional: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "--serve" => serve = true,
            "--here" => here = true,
            "--float" => float_mode = true,
            "--focus" => focus = true,
            "--follow" | "-f" => follow = true,
            "--json" => json_out = true,
            "--add" | "--tab" => add_mode = true,
            "--new" => new_pane = true,
            "--gallery" => {}
            "--window" => window_scope = true,
            "--test-falsifier" => {
                falsifier = true;
                here = true;
            }
            "--compare" | "--wipe" => compare_mode = Some(CompareMode::Wipe),
            "--diff" => {
                if compare_mode.is_some() {
                    compare_mode = Some(CompareMode::PixelDiff);
                } else {
                    diff_mode = true;
                }
            }
            "--2up" => compare_mode = Some(CompareMode::SideBySide),
            "--sock" => {
                i += 1;
                sock_arg = args.get(i).map(PathBuf::from);
            }
            "--origin" => {
                i += 1;
                origin_arg = args.get(i).cloned().unwrap_or_default();
            }
            "--mux" => {
                i += 1;
                let val = args.get(i).ok_or("--mux requires a backend name")?;
                mux_pref = MuxPreference::parse(val)?;
            }
            "--ratio" => {
                i += 1;
                ratio = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(45);
            }
            "--slot" => {
                i += 1;
                slot_override = args.get(i).cloned();
            }
            "--page" => {
                i += 1;
                page = args.get(i).and_then(|s| s.parse().ok());
            }
            "--find" => {
                i += 1;
                find = args.get(i).cloned();
            }
            "--" => {
                positional.extend(args[i + 1..].iter().cloned());
                break;
            }
            other => positional.push(other.to_string()),
        }
        i += 1;
    }

    let serve_mux = match mux_pref {
        MuxPreference::Force(k) => Some(k),
        MuxPreference::Auto => mux::infer_kind_from_env(),
        MuxPreference::None => None,
    };

    // 1. Daemon serve mode (spawned inside a multiplexer split or floating pane)
    if serve {
        return App::run(Vec::new(), sock_arg, origin_arg, serve_mux, false);
    }

    // 2. Built-in live visual falsifier
    if falsifier {
        return App::run(Vec::new(), None, String::new(), None, true);
    }

    // 3. Subcommands: status / close
    if let Some(first) = positional.first().map(String::as_str)
        && (first == "status" || first == "close")
    {
        let ctx = mux::detect_context(mux_pref).ok_or(
            "not inside a supported terminal multiplexer (tmux, Zellij, Kitty with remote control, WezTerm, or Rex)",
        )?;
        let scope = pane_scope(&ctx, slot_override, window_scope);
        let live = live_slots(&scope);
        if first == "status" {
            let status_req = Json::obj(vec![("cmd", Json::Str("status".into()))]);
            let mut panes = Vec::new();
            for (n, sock) in &live {
                let resp = mux::send_rpc(sock, &status_req)?;
                panes.push((*n, resp));
            }
            if panes.len() == 1 {
                println!("{}", panes.remove(0).1.to_compact());
            } else {
                let arr = panes
                    .into_iter()
                    .map(|(n, r)| Json::obj(vec![("pane", Json::Num(n as f64)), ("status", r)]))
                    .collect();
                println!(
                    "{}",
                    Json::obj(vec![("ok", Json::Bool(true)), ("panes", Json::Arr(arr))])
                        .to_compact()
                );
            }
            return Ok(());
        }
        let all = positional.iter().any(|p| p == "--all");
        let targets: Vec<(usize, PathBuf)> = if all {
            live
        } else {
            live.into_iter().last().into_iter().collect()
        };
        if targets.is_empty() {
            return Err("no Preview pane is open for this pane".into());
        }
        let req = Json::obj(vec![
            ("cmd", Json::Str("close".into())),
            ("all", Json::Bool(true)),
        ]);
        for (_, sock) in targets {
            let resp = mux::send_rpc(&sock, &req)?;
            if json_out {
                println!("{}", resp.to_compact());
            }
        }
        return Ok(());
    }

    // 4. Inside a multiplexer (unless --here or --mux none): drive side-by-side Preview pane over IPC
    if !here
        && let Some(ctx) = mux::detect_context(mux_pref)
    {
        let scope = pane_scope(&ctx, slot_override, window_scope);
        let live = if new_pane {
            live_slots(&scope)
        } else {
            Vec::new()
        };
        let (sock, anchor, split) = if new_pane && !live.is_empty() {
            let n = (1..=MAX_EXTRA_PANES)
                .find(|n| !live.iter().any(|(m, _)| m == n))
                .ok_or("too many Preview panes open; close one with `prev close`")?;
            let newest = &live.last().expect("non-empty").1;
            let anchor = mux::send_rpc(newest, &Json::obj(vec![("cmd", Json::Str("ping".into()))]))
                .ok()
                .and_then(|r| {
                    r.get("pane")
                        .or_else(|| r.get("block"))
                        .and_then(|v| v.as_str())
                        .map(String::from)
                })
                .filter(|b| !b.is_empty());
            match anchor {
                Some(b) => (slot_socket(&scope, n), b, "below"),
                None => (slot_socket(&scope, n), ctx.pane_id.clone(), "right"),
            }
        } else {
            (slot_socket(&scope, 0), ctx.pane_id.clone(), "right")
        };

        if mux::send_rpc(&sock, &Json::obj(vec![("cmd", Json::Str("ping".into()))])).is_err() {
            let pane_ratio = if split == "below" { 50 } else { ratio };
            let _spawned = mux::spawn_viewer_pane_at(
                &ctx, &sock, float_mode, pane_ratio, focus, &anchor, split,
            )?;
            if !mux::wait_for_socket(&sock, Duration::from_secs(3)) {
                return Err(format!(
                    "timed out waiting for Preview pane socket {}",
                    sock.display()
                ));
            }
        }
        let open_mode = if add_mode { "add" } else { "replace" };

        let req = if let Some(cm) = compare_mode {
            if positional.len() < 2 {
                return Err("--compare requires two file paths".into());
            }
            let mode_s = match cm {
                CompareMode::PixelDiff => "diff",
                CompareMode::SideBySide => "2up",
                _ => "wipe",
            };
            Json::obj(vec![
                ("cmd", Json::Str("compare".into())),
                ("a", Json::Str(abs_str(&positional[0]))),
                ("b", Json::Str(abs_str(&positional[1]))),
                ("mode", Json::Str(mode_s.into())),
                ("open_mode", Json::Str(open_mode.into())),
                ("origin", Json::Str(ctx.pane_id.clone())),
            ])
        } else if diff_mode {
            let cwd = std::env::current_dir()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| ".".into());
            Json::obj(vec![
                ("cmd", Json::Str("diff".into())),
                ("cwd", Json::Str(cwd)),
                (
                    "args",
                    Json::Arr(positional.iter().cloned().map(Json::Str).collect()),
                ),
                ("open_mode", Json::Str(open_mode.into())),
                ("origin", Json::Str(ctx.pane_id.clone())),
            ])
        } else {
            let abs_paths: Vec<Json> = positional
                .iter()
                .map(|raw| Json::Str(abs_path_with_lines(raw)))
                .collect();
            let mut pairs = vec![
                ("cmd", Json::Str("open".into())),
                ("paths", Json::Arr(abs_paths)),
                ("mode", Json::Str(open_mode.into())),
                ("origin", Json::Str(ctx.pane_id.clone())),
                ("follow", Json::Bool(follow)),
            ];
            if let Some(p) = page {
                pairs.push(("page", Json::Num(p as f64)));
            }
            if let Some(q) = find {
                pairs.push(("find", Json::Str(q)));
            }
            Json::obj(pairs)
        };

        let resp = mux::send_rpc(&sock, &req)?;
        if json_out {
            println!("{}", resp.to_compact());
        } else if resp.get("ok").and_then(|v| v.as_bool()) != Some(true) {
            let msg = resp
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown error");
            return Err(msg.to_string());
        }
        return Ok(());
    }

    // 5. Direct / inline TUI mode (--here, --mux none, or outside a supported multiplexer)
    let theme = Theme::dark_default();
    let mut docs = Vec::new();
    if let Some(cm) = compare_mode {
        if positional.len() < 2 {
            return Err("--compare requires two file paths".into());
        }
        docs.push(Document::open_compare(
            Path::new(&positional[0]),
            Path::new(&positional[1]),
            cm,
            String::new(),
            &theme,
        )?);
    } else if diff_mode {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        docs.push(Document::open_git_diff(&cwd, &positional, String::new())?);
    } else {
        for raw in &positional {
            let (p, jump) = parse_path_with_lines(raw);
            let mut d = Document::open(&p, String::new(), jump, &theme)?;
            d.follow = follow;
            if let Some(pg) = page
                && let docs::DocBody::Pdf {
                    page_idx,
                    info,
                    rendered_page,
                    ..
                } = &mut d.body
            {
                *page_idx = pg.saturating_sub(1).min(info.page_count.saturating_sub(1));
                *rendered_page = None;
            }
            if let Some(ref q) = find {
                let _ = d.apply_search(q);
            }
            if follow {
                d.jump_to_end();
            }
            docs.push(d);
        }
    }
    App::run(docs, None, String::new(), None, false)
}

/// Extra stacked panes allowed per scope (`prev --new`), on top of the primary one.
const MAX_EXTRA_PANES: usize = 3;

/// Which Preview pane family a call talks to. By default every pane (each agent) gets
/// its own Preview pane beside it; `--window` shares one per window; `--slot` names one.
fn pane_scope(ctx: &MuxContext, slot_override: Option<String>, window_scope: bool) -> String {
    let prefix = ctx.kind.as_str();
    if let Some(s) = slot_override {
        return format!("{prefix}:slot:{s}");
    }
    if window_scope {
        let target = if !ctx.window_id.is_empty() {
            &ctx.window_id
        } else {
            &ctx.session_id
        };
        return format!("{prefix}:win:{target}");
    }
    if ctx.kind == MuxKind::Rex {
        ctx.pane_id.clone()
    } else {
        format!("{prefix}:{}", ctx.pane_id)
    }
}

/// Socket for pane `n` of a scope: 0 is the primary pane, 1.. are `--new` panes.
fn slot_socket(scope: &str, n: usize) -> PathBuf {
    if n == 0 {
        mux::socket_path(scope)
    } else {
        mux::socket_path(&format!("{scope}#{n}"))
    }
}

/// Live Preview panes of a scope, primary first.
fn live_slots(scope: &str) -> Vec<(usize, PathBuf)> {
    let ping = Json::obj(vec![("cmd", Json::Str("ping".into()))]);
    (0..=MAX_EXTRA_PANES)
        .map(|n| (n, slot_socket(scope, n)))
        .filter(|(_, s)| s.exists() && mux::send_rpc(s, &ping).is_ok())
        .collect()
}

fn abs_str(raw: &str) -> String {
    let p = Path::new(raw);
    if p.is_absolute() {
        raw.to_string()
    } else {
        std::env::current_dir()
            .map(|d| d.join(p).display().to_string())
            .unwrap_or_else(|_| raw.to_string())
    }
}

fn abs_path_with_lines(raw: &str) -> String {
    let (p, jump) = parse_path_with_lines(raw);
    let abs = abs_str(&p.display().to_string());
    match jump {
        Some((s, Some(e))) => format!("{abs}:L{s}-L{e}"),
        Some((s, None)) => format!("{abs}:L{s}"),
        None => abs,
    }
}
