use crate::docs::{CompareMode, DocBody, Document, RichLine, format_hex_lines};
use crate::gfx::canvas::{self, RgbaImage};
use crate::parsers::json::{self, Json};
use crate::parsers::pnm;
use crate::parsers::syntax;
use crate::mux::{self, MuxKind};
use crate::sys::posix::{self, RawModeGuard};
use crate::sys::watch::FileWatcher;
use crate::term::input::{self, Key, MouseEvent, MouseKind, Rgb, TermCaps, TermEvent, Theme, VtParser};
use crate::term::kgp::{BELOW_BG_Z, DirectPlacement, KgpCache};
use crate::term::screen::{HitAction, Rect, Screen, Style, osc52_copy};
use crate::term::width::truncate_cols;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

pub enum AppEvent {
    Term(TermEvent),
    FileChanged(PathBuf),
    Rpc(Json, Sender<Json>),
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum InputPromptKind {
    Search,
    Callout { submit: bool },
    Jump,
}

struct InputPrompt {
    kind: InputPromptKind,
    text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Modal {
    None,
    Inspector,
    Help,
}

/// Port of OpenTUI's `MacOSScrollAccel` (`packages/core/src/lib/scroll-acceleration.ts`),
/// tuned for macOS trackpad & Ghostty/Rex multi-tick wheel bursts:
/// - `min_tick_interval_ms = 6.0`: ignores Ghostty's ~4ms multi-tick bursts for velocity ramping
/// - `streak_timeout_ms = 150.0`: pauses reset acceleration smoothly back to 1-line precision
/// - `history_size = 3`, `reference_interval_ms = 100.0`, `A = 0.8`, `tau = 3.0`, `max_mult = 6.0`
/// - Plus instant reset on direction reversal and a fractional remainder accumulator so
///   slow glides step 1 line cleanly while rapid flicks ramp organically up to 6 lines.
struct MacOSScrollAccel {
    last_tick: Option<Instant>,
    last_dir: i8,
    history_ms: [f64; 3],
    history_len: usize,
    frac_accum: f64,
    /// Dampens Ghostty's ~4ms multi-tick bursts (Ghostty sends 2-3 events per logical notch)
    burst_count: u8,
}

impl MacOSScrollAccel {
    const STREAK_TIMEOUT_MS: f64 = 150.0;
    const MIN_TICK_INTERVAL_MS: f64 = 6.0;
    const REFERENCE_INTERVAL_MS: f64 = 100.0;
    const ACCEL_A: f64 = 0.8;
    const ACCEL_TAU: f64 = 3.0;
    const MAX_MULTIPLIER: f64 = 6.0;

    fn new() -> Self {
        Self {
            last_tick: None,
            last_dir: 0,
            history_ms: [0.0; 3],
            history_len: 0,
            frac_accum: 0.0,
            burst_count: 0,
        }
    }

    fn reset(&mut self) {
        self.last_tick = None;
        self.last_dir = 0;
        self.history_len = 0;
        self.frac_accum = 0.0;
        self.burst_count = 0;
    }

    /// Returns whole lines to scroll for one wheel tick in `dir` (-1 or +1) at `now`.
    fn tick(&mut self, dir: i8, now: Instant) -> isize {
        if dir == 0 {
            return 0;
        }
        if self.last_dir != 0 && self.last_dir != dir {
            self.reset();
        }
        self.last_dir = dir;

        let dt_ms = self
            .last_tick
            .map(|prev| now.saturating_duration_since(prev).as_secs_f64() * 1000.0)
            .unwrap_or(f64::INFINITY);

        if !dt_ms.is_finite() || dt_ms > Self::STREAK_TIMEOUT_MS {
            self.last_tick = Some(now);
            self.history_len = 0;
            self.burst_count = 1;
            self.frac_accum = 0.0;
            return dir as isize;
        }

        // Ghostty/Rex emits 2-3 wheel packets ~2-5ms apart for a single trackpad notch.
        // Don't feed those into velocity history, and lightly dampen burst duplicates so
        // gentle trackpad movement glides 1 line at a time instead of teleporting 9 lines.
        if dt_ms < Self::MIN_TICK_INTERVAL_MS {
            self.burst_count = self.burst_count.saturating_add(1);
            let step = if self.burst_count <= 2 { 0.5 } else { 0.35 };
            self.frac_accum += step;
            let whole = self.frac_accum.floor() as isize;
            self.frac_accum -= whole as f64;
            return (dir as isize) * whole;
        }

        self.last_tick = Some(now);
        self.burst_count = 1;

        if self.history_len < 3 {
            self.history_ms[self.history_len] = dt_ms;
            self.history_len += 1;
        } else {
            self.history_ms[0] = self.history_ms[1];
            self.history_ms[1] = self.history_ms[2];
            self.history_ms[2] = dt_ms;
        }

        let sum: f64 = self.history_ms[..self.history_len].iter().sum();
        let avg_ms = (sum / self.history_len as f64).max(1.0);
        let velocity = Self::REFERENCE_INTERVAL_MS / avg_ms;
        let x = velocity / Self::ACCEL_TAU;
        let mult = (1.0 + Self::ACCEL_A * (x.exp() - 1.0)).clamp(1.0, Self::MAX_MULTIPLIER);

        self.frac_accum += mult;
        let whole = self.frac_accum.floor().max(1.0) as isize;
        self.frac_accum -= whole as f64;
        (dir as isize) * whole
    }
}

pub struct App {
    caps: TermCaps,
    screen: Screen,
    kgp: KgpCache,
    docs: Vec<Document>,
    active: usize,
    show_rail: bool,
    rail_focused: bool,
    rail_scroll: usize,
    last_rail_w: u16,
    modal: Modal,
    prompt: Option<InputPrompt>,
    toast: Option<(String, Instant)>,
    drag_last: Option<(u16, u16)>,
    last_canvas_rect: Rect,
    scroll_accel: MacOSScrollAccel,
    pdf_wheel_accum: i32,
    last_pdf_flip: Instant,
    last_scroll_at: Option<Instant>,
    default_origin: String,
    mux_kind: Option<MuxKind>,
    watcher: FileWatcher,
    quit: bool,
    /// Optional built-in 4-quadrant visual falsifier mode (for Step 6 live pixel QA)
    falsifier_mode: bool,
}

impl App {
    pub fn run(
        initial_docs: Vec<Document>,
        sock_path: Option<PathBuf>,
        default_origin: String,
        mux_kind: Option<MuxKind>,
        falsifier_mode: bool,
    ) -> Result<(), String> {
        let fd = 0i32;
        if !posix::is_tty(fd) {
            return Err("prev TUI requires a TTY (run inside a supported multiplexer or an interactive terminal)".into());
        }

        let _raw = RawModeGuard::enter(fd).map_err(|e| format!("raw mode failed: {e}"))?;
        posix::install_sigwinch();

        // Enter alt screen, hide cursor, enable SGR mouse (1000+1002+1006+1016),
        // Kitty keyboard (push 1), DEC 2048 in-band resize, DEC 2031 theme reports.
        let mut stdout = std::io::stdout();
        let _ = stdout.write_all(
            b"\x1b[?1049h\x1b[?25l\x1b[?1000h\x1b[?1002h\x1b[?1006h\x1b[?1016h\x1b[>1u\x1b[?2048h\x1b[?2031h\x1b[2J",
        );
        let _ = stdout.flush();

        let caps = input::probe_caps(fd);
        let ws = posix::winsize(fd).unwrap_or(posix::WinSize {
            rows: 40,
            cols: 120,
            xpixel: 1200,
            ypixel: 800,
        });
        let cols = ws.cols.max(20);
        let rows = ws.rows.max(8);

        let (tx, rx): (Sender<AppEvent>, Receiver<AppEvent>) = mpsc::channel();

        // 1. File watcher thread
        let tx_w = tx.clone();
        let watcher = FileWatcher::spawn(move |p| {
            let _ = tx_w.send(AppEvent::FileChanged(p));
        });
        for d in &initial_docs {
            if d.path.is_file() {
                watcher.watch(d.path.clone());
            }
        }

        // 2. Stdin VT reader thread
        let tx_in = tx.clone();
        let cw = caps.cell_w_px;
        let ch = caps.cell_h_px;
        thread::Builder::new()
            .name("prev-stdin".into())
            .spawn(move || {
                let mut parser = VtParser::new(cw, ch, true);
                let mut buf = [0u8; 4096];
                loop {
                    match posix::poll_fd(0, 40) {
                        Ok(true) => match posix::read_fd(0, &mut buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                for ev in parser.feed(&buf[..n]) {
                                    if tx_in.send(AppEvent::Term(ev)).is_err() {
                                        return;
                                    }
                                }
                            }
                            Err(_) => break,
                        },
                        Ok(false) => {
                            if let Some(ev) = parser.flush_pending_esc()
                                && tx_in.send(AppEvent::Term(ev)).is_err() {
                                    return;
                                }
                            if posix::take_sigwinch()
                                && let Ok(w) = posix::winsize(0) {
                                    let _ = tx_in.send(AppEvent::Term(TermEvent::Resize {
                                        cols: w.cols.max(1),
                                        rows: w.rows.max(1),
                                        xpx: w.xpixel,
                                        ypx: w.ypixel,
                                    }));
                                }
                        }
                        Err(_) => break,
                    }
                }
            })
            .ok();

        // 3. Optional Unix IPC listener thread (for agent `prev open ...` side-by-side RPCs)
        let sock_cleanup = sock_path.clone();
        if let Some(ref sp) = sock_path {
            let listener: UnixListener = mux::bind_socket(sp)?;
            let tx_ipc = tx.clone();
            thread::Builder::new()
                .name("prev-ipc".into())
                .spawn(move || {
                    for stream in listener.incoming().flatten() {
                        let tx_req = tx_ipc.clone();
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut reader = BufReader::new(stream.try_clone().unwrap_or_else(|_| {
                            panic!("clone unix stream")
                        }));
                        let mut line = String::new();
                        if reader.read_line(&mut line).is_ok()
                            && let Ok(req) = json::parse(line.trim()) {
                                let (rtx, rrx) = mpsc::channel();
                                if tx_req.send(AppEvent::Rpc(req, rtx)).is_ok()
                                    && let Ok(reply) = rrx.recv_timeout(Duration::from_secs(4)) {
                                        let mut s = stream;
                                        let _ = writeln!(s, "{}", reply.to_compact());
                                    }
                            }
                    }
                })
                .ok();
        }

        // Auto-open rail on wide panes when multiple docs or doc has outline/sheets
        let has_rail_content = initial_docs.len() > 1
            || initial_docs
                .first()
                .map(|d| !d.rail_items().is_empty())
                .unwrap_or(false);
        let show_rail = cols >= 115 && has_rail_content;

        let mut app = App {
            caps,
            screen: Screen::new(cols, rows),
            kgp: KgpCache::new(48 << 20), // 48 MiB explicit KGP LRU cap
            docs: initial_docs,
            active: 0,
            show_rail,
            rail_focused: false,
            rail_scroll: 0,
            last_rail_w: 0,
            modal: Modal::None,
            prompt: None,
            toast: None,
            drag_last: None,
            last_canvas_rect: Rect::new(0, 1, cols, rows.saturating_sub(2)),
            scroll_accel: MacOSScrollAccel::new(),
            pdf_wheel_accum: 0,
            last_pdf_flip: Instant::now() - Duration::from_secs(1),
            last_scroll_at: None,
            default_origin,
            mux_kind,
            watcher,
            quit: false,
            falsifier_mode,
        };

        // Ensure clean terminal & KGP restoration on exit
        let run_res = app.event_loop(rx);

        let mut cleanup = Vec::with_capacity(128);
        app.kgp.clear_all(&mut cleanup);
        cleanup.extend_from_slice(
            b"\x1b[<u\x1b[?2031l\x1b[?2048l\x1b[?1016l\x1b[?1006l\x1b[?1002l\x1b[?1000l\x1b[?25h\x1b[?1049l",
        );
        let _ = stdout.write_all(&cleanup);
        let _ = stdout.flush();

        if let Some(sp) = sock_cleanup {
            let _ = std::fs::remove_file(sp);
        }
        run_res
    }

    fn event_loop(&mut self, rx: Receiver<AppEvent>) -> Result<(), String> {
        self.render_frame();
        while !self.quit {
            match rx.recv_timeout(Duration::from_millis(120)) {
                Ok(ev) => {
                    let is_motion = matches!(
                        ev,
                        AppEvent::Term(TermEvent::Mouse(MouseEvent {
                            kind: MouseKind::WheelUp
                                | MouseKind::WheelDown
                                | MouseKind::WheelLeft
                                | MouseKind::WheelRight
                                | MouseKind::Drag(_),
                            ..
                        }))
                    );
                    self.handle_event(ev);
                    // Micro-coalesce ~8ms bursts (Ghostty sends multi-packet wheel ticks ~4ms apart)
                    // so rapid trackpad/drag input renders as a single crisp atomic DEC 2026 frame.
                    if is_motion {
                        let coalesce_deadline = Instant::now() + Duration::from_millis(8);
                        while !self.quit {
                            let rem = coalesce_deadline.saturating_duration_since(Instant::now());
                            if rem.is_zero() {
                                break;
                            }
                            match rx.recv_timeout(rem) {
                                Ok(more) => self.handle_event(more),
                                Err(_) => break,
                            }
                        }
                    } else {
                        while let Ok(more) = rx.try_recv() {
                            self.handle_event(more);
                            if self.quit {
                                break;
                            }
                        }
                    }
                    if !self.quit {
                        self.render_frame();
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let mut dirty = false;
                    if let Some((_, until)) = &self.toast
                        && Instant::now() >= *until {
                            self.toast = None;
                            dirty = true;
                        }
                    // Fade active scrollbar highlight cleanly back to whisper-dim after 700ms
                    if let Some(ts) = self.last_scroll_at
                        && Instant::now().saturating_duration_since(ts) >= Duration::from_millis(700) {
                            self.last_scroll_at = None;
                            dirty = true;
                        }
                    if dirty {
                        self.render_frame();
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(())
    }

    fn handle_event(&mut self, ev: AppEvent) {
        match ev {
            AppEvent::Term(TermEvent::Resize {
                cols,
                rows,
                xpx,
                ypx,
            }) => {
                if xpx > 0 && ypx > 0 && cols > 0 && rows > 0 {
                    self.caps.cell_w_px = (xpx / cols).max(4);
                    self.caps.cell_h_px = (ypx / rows).max(8);
                }
                if cols < 115 && self.show_rail {
                    self.show_rail = false;
                }
                self.screen.resize(cols, rows);
            }
            AppEvent::Term(TermEvent::ThemeChanged { dark }) => {
                if self.caps.has_osc_bg {
                    // Terminal reports explicit background via OSC 11 (e.g. Ghostty with a dark
                    // theme on macOS Light Mode): re-query OSC 10/11 instead of blindly flipping.
                    let mut out = std::io::stdout();
                    let _ = out.write_all(b"\x1b]10;?\x1b\\\x1b]11;?\x1b\\");
                    let _ = out.flush();
                } else if self.caps.theme.dark != dark {
                    self.caps.theme = if dark {
                        input::Theme::dark_default()
                    } else {
                        input::Theme::light_default()
                    };
                    self.screen.invalidate();
                }
            }
            AppEvent::Term(TermEvent::OscColor { is_bg, rgb }) => {
                let prev_dark = self.caps.theme.dark;
                let prev_bg = self.caps.theme.bg;
                let prev_fg = self.caps.theme.fg;
                if is_bg {
                    self.caps.has_osc_bg = true;
                    self.caps.theme.adapt_from_bg_fg(Some(rgb), None);
                } else {
                    self.caps.theme.adapt_from_bg_fg(None, Some(rgb));
                }
                if self.caps.theme.dark != prev_dark
                    || self.caps.theme.bg != prev_bg
                    || self.caps.theme.fg != prev_fg
                {
                    self.screen.invalidate();
                }
            }
            AppEvent::Term(TermEvent::Key(k)) => self.handle_key(k),
            AppEvent::Term(TermEvent::Mouse(m)) => self.handle_mouse(m),
            AppEvent::FileChanged(p) => {
                let mut reloaded = None;
                for d in &mut self.docs {
                    if d.path == p {
                        d.reload(&self.caps.theme);
                        reloaded = Some(d.title.clone());
                    }
                }
                if let Some(title) = reloaded {
                    self.set_toast(format!("Reloaded {title}"));
                }
            }
            AppEvent::Rpc(req, reply_tx) => {
                let resp = self.handle_rpc(req);
                let _ = reply_tx.send(resp);
            }
            AppEvent::Tick => {}
        }
    }

    fn handle_rpc(&mut self, req: Json) -> Json {
        let cmd = req.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
        match cmd {
            "ping" => {
                let pane = mux::current_pane_id(self.mux_kind);
                Json::obj(vec![
                    ("ok", Json::Bool(true)),
                    ("pane", Json::Str(pane.clone())),
                    ("block", Json::Str(pane)),
                    ("count", Json::Num(self.docs.len() as f64)),
                ])
            }
            "close" => {
                if req.get("all").and_then(|v| v.as_bool()).unwrap_or(false) || self.docs.len() <= 1 {
                    self.quit = true;
                } else {
                    self.close_active_doc();
                }
                Json::obj(vec![("ok", Json::Bool(true))])
            }
            "status" => {
                let docs_arr: Vec<Json> = self
                    .docs
                    .iter()
                    .enumerate()
                    .map(|(i, d)| {
                        Json::obj(vec![
                            ("index", Json::Num(i as f64)),
                            ("title", Json::Str(d.title.clone())),
                            ("path", Json::Str(d.path.display().to_string())),
                            ("kind", Json::Str(d.kind.label().into())),
                            ("position", Json::Str(d.position_badge())),
                            ("active", Json::Bool(i == self.active)),
                        ])
                    })
                    .collect();
                let pane = mux::current_pane_id(self.mux_kind);
                Json::obj(vec![
                    ("ok", Json::Bool(true)),
                    ("pane", Json::Str(pane.clone())),
                    ("block", Json::Str(pane)),
                    ("count", Json::Num(self.docs.len() as f64)),
                    ("active", Json::Num(self.active as f64)),
                    ("docs", Json::Arr(docs_arr)),
                ])
            }
            "open" => {
                let origin = req
                    .get("origin")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&self.default_origin)
                    .to_string();
                let paths: Vec<String> = req
                    .get("paths")
                    .and_then(|v| v.as_arr())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(String::from))
                            .collect()
                    })
                    .unwrap_or_default();
                let page = req.get("page").and_then(|v| v.as_u64()).map(|n| n as usize);
                let find = req.get("find").and_then(|v| v.as_str()).map(String::from);
                let follow = req.get("follow").and_then(|v| v.as_bool()).unwrap_or(false);
                // "replace" (default): this pane shows exactly the requested file(s).
                // "add": append them as tabs next to whatever is already open.
                let replace = req.get("mode").and_then(|v| v.as_str()) != Some("add");

                if replace {
                    let mut next: Vec<Document> = Vec::new();
                    let mut last_err = String::new();
                    for raw in &paths {
                        let (p, jump) = parse_path_with_lines(raw);
                        let abs = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
                        if next.iter().any(|d| d.path == abs) {
                            continue;
                        }
                        // Keep an already-open document (scroll, zoom, page) when it is re-requested.
                        let doc = if let Some(pos) = self.docs.iter().position(|d| d.path == abs) {
                            let mut d = self.docs.remove(pos);
                            d.reload(&self.caps.theme);
                            if let Some((s, e)) = jump {
                                d.scroll_y = s.saturating_sub(4);
                                if let DocBody::Text { highlight_range, .. } = &mut d.body {
                                    *highlight_range =
                                        Some((s.saturating_sub(1), e.unwrap_or(s).saturating_sub(1)));
                                }
                            }
                            Ok(d)
                        } else {
                            Document::open(&p, origin.clone(), jump, &self.caps.theme)
                        };
                        match doc {
                            Ok(mut d) => {
                                if !origin.is_empty() {
                                    d.origin_block = origin.clone();
                                }
                                d.follow = follow;
                                if follow {
                                    d.jump_to_end();
                                }
                                next.push(d);
                            }
                            Err(e) => last_err = e,
                        }
                    }
                    if next.is_empty() {
                        return Json::obj(vec![("ok", Json::Bool(false)), ("error", Json::Str(last_err))]);
                    }
                    for old in self.docs.drain(..) {
                        self.watcher.unwatch(&old.path);
                    }
                    for d in &next {
                        if d.path.is_file() {
                            self.watcher.watch(d.path.clone());
                        }
                    }
                    let opened = next.len();
                    self.docs = next;
                    self.active = 0;
                    self.rail_scroll = 0;
                    self.toast = None;
                    self.apply_open_extras(page, find);
                    self.show_rail = self.screen.cols >= 115
                        && (self.docs.len() > 1
                            || self.docs.first().map(|d| !d.rail_items().is_empty()).unwrap_or(false));
                    self.modal = Modal::None;
                    self.screen.invalidate();
                    return Json::obj(vec![
                        ("ok", Json::Bool(true)),
                        ("opened", Json::Num(opened as f64)),
                        ("active", Json::Num(0.0)),
                    ]);
                }

                let mut opened = 0usize;
                let mut last_err = String::new();
                for raw in paths {
                    let (p, jump) = parse_path_with_lines(&raw);
                    // Reuse existing tab if same canonical path is already open!
                    let abs = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
                    if let Some(pos) = self.docs.iter().position(|d| d.path == abs) {
                        self.active = pos;
                        self.docs[pos].reload(&self.caps.theme);
                        if !origin.is_empty() {
                            self.docs[pos].origin_block = origin.clone();
                        }
                        if let Some((s, e)) = jump {
                            self.docs[pos].scroll_y = s.saturating_sub(4);
                            if let DocBody::Text { highlight_range, .. } = &mut self.docs[pos].body {
                                *highlight_range = Some((s.saturating_sub(1), e.unwrap_or(s).saturating_sub(1)));
                            }
                        }
                        opened += 1;
                    } else {
                        match Document::open(&p, origin.clone(), jump, &self.caps.theme) {
                            Ok(mut doc) => {
                                if doc.path.is_file() {
                                    self.watcher.watch(doc.path.clone());
                                }
                                doc.follow = follow;
                                if follow {
                                    doc.jump_to_end();
                                }
                                self.docs.push(doc);
                                self.active = self.docs.len() - 1;
                                opened += 1;
                            }
                            Err(e) => last_err = e,
                        }
                    }
                }
                if opened > 0 {
                    self.toast = None;
                }
                self.apply_open_extras(page, find);
                if self.docs.len() > 1 && self.screen.cols >= 115 {
                    self.show_rail = true;
                }
                self.modal = Modal::None;
                self.screen.invalidate();
                if opened > 0 {
                    Json::obj(vec![
                        ("ok", Json::Bool(true)),
                        ("opened", Json::Num(opened as f64)),
                        ("active", Json::Num(self.active as f64)),
                    ])
                } else {
                    Json::obj(vec![
                        ("ok", Json::Bool(false)),
                        ("error", Json::Str(last_err)),
                    ])
                }
            }
            "compare" => {
                let a = req.get("a").and_then(|v| v.as_str()).unwrap_or("");
                let b = req.get("b").and_then(|v| v.as_str()).unwrap_or("");
                let mode = match req.get("mode").and_then(|v| v.as_str()).unwrap_or("wipe") {
                    "diff" => CompareMode::PixelDiff,
                    "2up" => CompareMode::SideBySide,
                    _ => CompareMode::Wipe,
                };
                let origin = req
                    .get("origin")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&self.default_origin)
                    .to_string();
                let add = req.get("open_mode").and_then(|v| v.as_str()) == Some("add");
                match Document::open_compare(Path::new(a), Path::new(b), mode, origin, &self.caps.theme) {
                    Ok(doc) => {
                        self.place_single(doc, add);
                        Json::obj(vec![("ok", Json::Bool(true))])
                    }
                    Err(e) => Json::obj(vec![("ok", Json::Bool(false)), ("error", Json::Str(e))]),
                }
            }
            "diff" => {
                let cwd = req
                    .get("cwd")
                    .and_then(|v| v.as_str())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
                let args: Vec<String> = req
                    .get("args")
                    .and_then(|v| v.as_arr())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                let origin = req
                    .get("origin")
                    .and_then(|v| v.as_str())
                    .unwrap_or(&self.default_origin)
                    .to_string();
                let add = req.get("open_mode").and_then(|v| v.as_str()) == Some("add");
                match Document::open_git_diff(&cwd, &args, origin) {
                    Ok(doc) => {
                        self.place_single(doc, add);
                        Json::obj(vec![("ok", Json::Bool(true))])
                    }
                    Err(e) => Json::obj(vec![("ok", Json::Bool(false)), ("error", Json::Str(e))]),
                }
            }
            _ => Json::obj(vec![
                ("ok", Json::Bool(false)),
                ("error", Json::Str(format!("unknown rpc cmd: {cmd}"))),
            ]),
        }
    }

    fn handle_key(&mut self, key: Key) {
        // Active text prompt grabs keys first
        if let Some(mut pr) = self.prompt.take() {
            match key {
                Key::Esc => {
                    return;
                }
                Key::Enter => {
                    self.submit_prompt(pr);
                    return;
                }
                Key::Backspace => {
                    pr.text.pop();
                    self.prompt = Some(pr);
                    return;
                }
                Key::Char(ch) => {
                    pr.text.push(ch);
                    self.prompt = Some(pr);
                    return;
                }
                _ => {
                    self.prompt = Some(pr);
                    return;
                }
            }
        }

        // Modal dismissal
        if self.modal != Modal::None {
            match key {
                Key::Esc | Key::Char('q') | Key::Char('i') | Key::Char('?') => {
                    self.modal = Modal::None;
                    self.screen.invalidate();
                    return;
                }
                _ => return,
            }
        }

        match key {
            Key::Char('q') | Key::Ctrl('c') => self.quit = true,
            Key::Esc => {
                if let Some(doc) = self.docs.get_mut(self.active)
                    && doc.select_anchor.is_some() {
                        doc.select_anchor = None;
                        return;
                    }
                self.quit = true;
            }
            Key::Char('i') => {
                self.modal = Modal::Inspector;
                self.screen.invalidate();
            }
            Key::Char('?') => {
                self.modal = Modal::Help;
                self.screen.invalidate();
            }
            Key::Char('s') => {
                self.show_rail = !self.show_rail;
                if !self.show_rail {
                    self.rail_focused = false;
                }
                self.screen.invalidate();
            }
            Key::Tab => {
                if self.show_rail {
                    self.rail_focused = !self.rail_focused;
                } else if self.docs.len() > 1 {
                    self.active = (self.active + 1) % self.docs.len();
                    self.screen.invalidate();
                }
            }
            Key::BackTab => {
                if self.docs.len() > 1 {
                    self.active = (self.active + self.docs.len() - 1) % self.docs.len();
                    self.screen.invalidate();
                }
            }
            Key::Char('x') => self.close_active_doc(),
            Key::Char('/') => {
                self.prompt = Some(InputPrompt {
                    kind: InputPromptKind::Search,
                    text: String::new(),
                });
            }
            Key::Char(':') => {
                self.prompt = Some(InputPrompt {
                    kind: InputPromptKind::Jump,
                    text: String::new(),
                });
            }
            Key::Char('n') => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    d.next_search_match(true);
                }
            }
            Key::Char('N') => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    d.next_search_match(false);
                }
            }
            Key::Char('y') => self.yank_selection(),
            Key::Char('c') => {
                self.prompt = Some(InputPrompt {
                    kind: InputPromptKind::Callout { submit: false },
                    text: String::new(),
                });
            }
            Key::Char('C') => {
                self.prompt = Some(InputPrompt {
                    kind: InputPromptKind::Callout { submit: true },
                    text: String::new(),
                });
            }
            Key::Char('o') => self.open_external_escape_hatch(),
            Key::Char(d @ '1'..='9') => {
                let idx = (d as usize) - ('1' as usize);
                if self.docs.len() > 1 && idx < self.docs.len() {
                    self.select_doc(idx);
                } else if d == '1' {
                    self.set_zoom_actual();
                } else if d == '2' {
                    self.cycle_compare_mode();
                }
            }
            Key::Char('+') | Key::Char('=') => self.adjust_zoom(1.25),
            Key::Char('-') => self.adjust_zoom(0.8),
            Key::Char('0') => self.reset_zoom_fit(),
            Key::Char('z') => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    if (d.zoom - 1.0).abs() < 0.05 {
                        d.zoom = 2.0;
                    } else {
                        d.zoom = 1.0;
                        d.pan_x = 0.5;
                        d.pan_y = 0.5;
                    }
                }
            }
            Key::Char('r') => self.rotate_or_raw_toggle(),
            Key::Char('m') => self.toggle_colormap(),
            Key::Char('w') => self.cycle_compare_mode(),
            Key::Char('v') => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    if d.select_anchor.is_some() {
                        d.select_anchor = None;
                    } else {
                        d.select_anchor = Some(d.scroll_y);
                        d.select_cursor = d.scroll_y;
                    }
                }
            }
            Key::Char('j') | Key::Down => self.step_vertical(1),
            Key::Char('k') | Key::Up => self.step_vertical(-1),
            Key::Char('d') | Key::Ctrl('d') => self.step_half_page(1),
            Key::Char('u') | Key::Ctrl('u') => self.step_half_page(-1),
            Key::PageDown | Key::Char(' ') => self.step_page(1),
            Key::PageUp | Key::Char('b') => self.step_page(-1),
            Key::Char('{') => self.step_doc(-1),
            Key::Char('}') => self.step_doc(1),
            Key::Char('g') | Key::Home => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    d.follow = false;
                    d.scroll_y = 0;
                    if let DocBody::Pdf { page_idx, rendered_page, .. } = &mut d.body {
                        *page_idx = 0;
                        *rendered_page = None;
                    }
                    if let DocBody::Tree { cursor, .. } = &mut d.body {
                        *cursor = 0;
                    }
                }
            }
            Key::Char('G') | Key::End => {
                let vh = self.last_canvas_rect.h as usize;
                if let Some(d) = self.docs.get_mut(self.active) {
                    d.follow = !d.follow;
                    d.jump_to_end();
                    d.clamp_scroll(vh);
                    let status = if d.follow { "Follow on" } else { "Follow off" };
                    self.set_toast(status.into());
                }
            }
            Key::Char('[') => self.step_item(-1),
            Key::Char(']') => self.step_item(1),
            Key::Char('h') | Key::Left => self.step_horizontal(-1),
            Key::Char('l') | Key::Right => self.step_horizontal(1),
            Key::Enter => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    d.toggle_tree_node();
                }
            }
            Key::Ctrl('r') => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    d.reload(&self.caps.theme);
                    self.set_toast("Reloaded".into());
                }
                self.screen.invalidate();
            }
            _ => {}
        }
    }

    fn handle_mouse(&mut self, m: MouseEvent) {
        let now = Instant::now();
        match m.kind {
            MouseKind::WheelUp | MouseKind::WheelDown => {
                let dir: i8 = if m.kind == MouseKind::WheelDown { 1 } else { -1 };
                if m.ctrl || m.alt {
                    self.adjust_zoom(if dir < 0 { 1.08 } else { 0.925 });
                    return;
                }
                // Wheel directly over the left sidebar rail scrolls the rail independently
                if self.show_rail && self.last_rail_w > 0 && m.col < self.last_rail_w {
                    let max_r = self
                        .docs
                        .get(self.active)
                        .map(|d| d.rail_items().len().saturating_sub(1))
                        .unwrap_or(0);
                    self.rail_scroll =
                        (self.rail_scroll as isize + dir as isize).clamp(0, max_r as isize) as usize;
                    return;
                }
                self.handle_canvas_wheel_vertical(dir, now);
            }
            MouseKind::WheelLeft => self.handle_canvas_wheel_horizontal(-1),
            MouseKind::WheelRight => self.handle_canvas_wheel_horizontal(1),
            MouseKind::Down(0) => {
                self.drag_last = Some((m.col, m.row));
                if self.modal != Modal::None {
                    self.modal = Modal::None;
                    self.screen.invalidate();
                    return;
                }
                if let Some(action) = self.screen.hit_test(m.col, m.row) {
                    match action {
                        HitAction::PrevItem => self.step_item(-1),
                        HitAction::NextItem => self.step_item(1),
                        HitAction::ZoomOut => self.adjust_zoom(0.8),
                        HitAction::ZoomIn => self.adjust_zoom(1.25),
                        HitAction::ZoomFit => self.reset_zoom_fit(),
                        HitAction::ToggleRail => {
                            self.show_rail = !self.show_rail;
                            self.screen.invalidate();
                        }
                        HitAction::ToggleInspector => {
                            self.modal = if self.modal == Modal::Inspector {
                                Modal::None
                            } else {
                                Modal::Inspector
                            };
                            self.screen.invalidate();
                        }
                        HitAction::ToggleCompare => self.cycle_compare_mode(),
                        HitAction::Close => self.quit = true,
                        HitAction::SelectDoc(idx) => {
                            if idx < self.docs.len() {
                                self.select_doc(idx);
                            }
                        }
                        HitAction::SelectRail(idx) => {
                            if let Some(d) = self.docs.get_mut(self.active) {
                                d.select_rail(idx);
                            }
                        }
                        HitAction::CanvasTap => {
                            // Rex iOS tap-only parity (stolen from rexshow!):
                            // Tap visual canvas in fit mode -> zoom 2x at tap point;
                            // tap while zoomed -> recenter pan at tap point;
                            // in Wipe compare -> jump wipe divider to tap X!
                            let r = self.last_canvas_rect;
                            if r.w > 0 && r.h > 0 {
                                let fx = ((m.col.saturating_sub(r.x)) as f32 + 0.5) / r.w as f32;
                                let fy = ((m.row.saturating_sub(r.y)) as f32 + 0.5) / r.h as f32;
                                if let Some(d) = self.docs.get_mut(self.active) {
                                    match &mut d.body {
                                        DocBody::Image {
                                            compare_mode: CompareMode::Wipe,
                                            wipe_pct,
                                            ..
                                        } => {
                                            *wipe_pct = fx.clamp(0.05, 0.95);
                                        }
                                        DocBody::Image { .. } | DocBody::Pdf { .. } | DocBody::Video { .. } => {
                                            if (d.zoom - 1.0).abs() < 0.05 {
                                                d.zoom = 2.0;
                                                d.pan_x = fx.clamp(0.0, 1.0);
                                                d.pan_y = fy.clamp(0.0, 1.0);
                                            } else {
                                                d.pan_x = (d.pan_x + (fx - 0.5) / d.zoom).clamp(0.0, 1.0);
                                                d.pan_y = (d.pan_y + (fy - 0.5) / d.zoom).clamp(0.0, 1.0);
                                            }
                                        }
                                        DocBody::Tree { cursor, flat, .. }
                                            if m.row >= r.y + 2 => {
                                                let row_idx = d.scroll_y + (m.row - (r.y + 2)) as usize;
                                                if row_idx < flat.len() {
                                                    *cursor = row_idx;
                                                    d.toggle_tree_node();
                                                }
                                            }
                                        _ => {}
                                    }
                                }
                            }
                        }
                    }
                }
            }
            MouseKind::Drag(0) => {
                if let Some((lx, ly)) = self.drag_last {
                    let dx = m.col as i32 - lx as i32;
                    let dy = m.row as i32 - ly as i32;
                    self.drag_last = Some((m.col, m.row));
                    let r = self.last_canvas_rect;
                    if let Some(d) = self.docs.get_mut(self.active) {
                        if let DocBody::Image {
                            compare_mode: CompareMode::Wipe,
                            wipe_pct,
                            ..
                        } = &mut d.body
                        {
                            if r.w > 0 {
                                *wipe_pct = ((m.col.saturating_sub(r.x)) as f32 / r.w as f32)
                                    .clamp(0.05, 0.95);
                            }
                        } else if d.zoom > 1.01 && r.w > 0 && r.h > 0 {
                            d.pan_x = (d.pan_x - dx as f32 / (r.w as f32 * d.zoom)).clamp(0.0, 1.0);
                            d.pan_y = (d.pan_y - dy as f32 / (r.h as f32 * d.zoom)).clamp(0.0, 1.0);
                        }
                    }
                }
            }
            MouseKind::Up(_) => {
                self.drag_last = None;
            }
            _ => {}
        }
    }

    fn submit_prompt(&mut self, pr: InputPrompt) {
        let txt = pr.text.trim().to_string();
        if txt.is_empty() {
            return;
        }
        match pr.kind {
            InputPromptKind::Search => {
                if let Some(d) = self.docs.get_mut(self.active) {
                    let msg = d.apply_search(&txt);
                    if !msg.is_empty() {
                        self.set_toast(msg);
                    }
                }
            }
            InputPromptKind::Jump => {
                if let Ok(n) = txt.parse::<usize>()
                    && let Some(d) = self.docs.get_mut(self.active) {
                        match &mut d.body {
                            DocBody::Pdf { info, page_idx, rendered_page, .. } => {
                                *page_idx = n.saturating_sub(1).min(info.page_count.saturating_sub(1));
                                *rendered_page = None;
                            }
                            _ => d.scroll_y = n.saturating_sub(1),
                        }
                    }
            }
            InputPromptKind::Callout { submit } => {
                if let Some(d) = self.docs.get(self.active) {
                    let (loc, _) = d.selection_ref();
                    let payload = format!("[preview {loc}] {txt}");
                    let origin = if d.origin_block.is_empty() {
                        self.default_origin.clone()
                    } else {
                        d.origin_block.clone()
                    };
                    match mux::send_callout(self.mux_kind, &origin, &payload, submit) {
                        Ok(()) => self.set_toast(if submit {
                            format!("Submitted note for {loc}")
                        } else {
                            format!("Staged note in agent prompt ({loc})")
                        }),
                        Err(e) => {
                            let mut out = Vec::new();
                            osc52_copy(&mut out, &payload);
                            let _ = std::io::stdout().write_all(&out);
                            self.set_toast(format!("Copied note ({e})"));
                        }
                    }
                }
            }
        }
    }

    fn yank_selection(&mut self) {
        let Some(d) = self.docs.get(self.active) else { return };
        let (loc, snippet) = d.selection_ref();
        let text = if snippet.is_empty() {
            loc.clone()
        } else {
            format!("{loc}\n{snippet}")
        };
        let mut out = Vec::new();
        osc52_copy(&mut out, &text);
        let _ = std::io::stdout().write_all(&out);
        let _ = std::io::stdout().flush();
        self.set_toast(format!("Copied {loc}"));
    }

    fn open_external_escape_hatch(&mut self) {
        let Some(d) = self.docs.get(self.active) else { return };
        let path = d.path.clone();
        if self.mux_kind == Some(MuxKind::Rex) {
            if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
                && Command::new("rexweb")
                    .args(["open", "--focus=true"])
                    .arg(format!("file://{}", path.display()))
                    .status()
                    .is_ok_and(|s| s.success())
            {
                self.set_toast("Opened in RexWeb".into());
                return;
            }
            if Command::new("rex")
                .arg("open")
                .arg(&path)
                .status()
                .is_ok_and(|s| s.success())
            {
                self.set_toast(format!("Opened {} via rex open", d.title));
                return;
            }
        }
        #[cfg(target_os = "macos")]
        let opener = "open";
        #[cfg(not(target_os = "macos"))]
        let opener = "xdg-open";

        match Command::new(opener).arg(&path).status() {
            Ok(s) if s.success() => self.set_toast(format!("Opened {}", d.title)),
            Ok(_) => self.set_toast(format!("Failed to open {} with {opener}", d.title)),
            Err(e) => self.set_toast(format!("{opener} unavailable: {e}")),
        }
    }

    /// Apply `--page` / `--find` from an open request to the active document.
    fn apply_open_extras(&mut self, page: Option<usize>, find: Option<String>) {
        let mut toast = None;
        if let Some(doc) = self.docs.get_mut(self.active) {
            if let Some(p) = page
                && let DocBody::Pdf { page_idx, info, rendered_page, .. } = &mut doc.body {
                    *page_idx = p.saturating_sub(1).min(info.page_count.saturating_sub(1));
                    *rendered_page = None;
                }
            if let Some(q) = find {
                toast = Some(doc.apply_search(&q));
            }
        }
        if let Some(msg) = toast {
            self.set_toast(msg);
        }
    }

    /// Put a compare/diff document in the pane: alone by default, or as an extra tab with `add`.
    fn place_single(&mut self, doc: Document, add: bool) {
        if add {
            self.docs.push(doc);
            self.active = self.docs.len() - 1;
        } else {
            for old in self.docs.drain(..) {
                self.watcher.unwatch(&old.path);
            }
            self.docs.push(doc);
            self.active = 0;
            self.rail_scroll = 0;
            self.show_rail = self.screen.cols >= 115
                && self.docs.first().map(|d| !d.rail_items().is_empty()).unwrap_or(false);
        }
        self.toast = None;
        self.modal = Modal::None;
        self.screen.invalidate();
    }

    fn close_active_doc(&mut self) {
        if self.docs.len() <= 1 {
            self.quit = true;
            return;
        }
        let removed = self.docs.remove(self.active);
        self.watcher.unwatch(&removed.path);
        if self.active >= self.docs.len() {
            self.active = self.docs.len() - 1;
        }
        self.screen.invalidate();
    }

    fn adjust_zoom(&mut self, factor: f32) {
        if let Some(d) = self.docs.get_mut(self.active) {
            d.zoom = (d.zoom * factor).clamp(0.5, 8.0);
            if d.zoom <= 1.01 {
                d.pan_x = 0.5;
                d.pan_y = 0.5;
            }
            if let DocBody::Pdf { rendered_page, .. } = &mut d.body {
                *rendered_page = None;
            }
        }
    }

    fn reset_zoom_fit(&mut self) {
        if let Some(d) = self.docs.get_mut(self.active) {
            d.zoom = 1.0;
            d.pan_x = 0.5;
            d.pan_y = 0.5;
            if let DocBody::Pdf { rendered_page, .. } = &mut d.body {
                *rendered_page = None;
            }
        }
    }

    fn set_zoom_actual(&mut self) {
        if let Some(d) = self.docs.get_mut(self.active) {
            d.zoom = 2.0;
        }
    }

    fn rotate_or_raw_toggle(&mut self) {
        let mut toast = None;
        if let Some(d) = self.docs.get_mut(self.active) {
            match &mut d.body {
                DocBody::Image {
                    img,
                    raw_png,
                    content_key,
                    rotation,
                    ..
                } => {
                    *img = img.rotate_90_cw();
                    *raw_png = None;
                    *rotation = (*rotation + 1) % 4;
                    *content_key ^= (*rotation as u64 + 1).wrapping_mul(0x9E37_79B9);
                    toast = Some(format!("Rotated {}°", *rotation as u16 * 90));
                }
                DocBody::Tree { show_raw, .. } => {
                    *show_raw = !*show_raw;
                    d.scroll_y = 0;
                }
                _ => {}
            }
        }
        if let Some(msg) = toast {
            self.set_toast(msg);
        }
    }

    fn toggle_colormap(&mut self) {
        let mut toast = None;
        if let Some(d) = self.docs.get_mut(self.active)
            && let DocBody::Image {
                img,
                orig_rgba,
                viridis_on,
                content_key,
                ..
            } = &mut d.body
                && let Some(orig) = orig_rgba.as_ref() {
                    *viridis_on = !*viridis_on;
                    let px = if *viridis_on {
                        pnm::apply_viridis(orig)
                    } else {
                        orig.clone()
                    };
                    img.pixels = px;
                    *content_key ^= 0x5649_5249;
                    toast = Some(if *viridis_on {
                        "Colormap: Viridis".into()
                    } else {
                        "Colormap: Grayscale".into()
                    });
                }
        if let Some(msg) = toast {
            self.set_toast(msg);
        }
    }

    fn cycle_compare_mode(&mut self) {
        // If active doc is an Image without a compare partner, auto-pair with another open Image tab!
        let mut pair_candidate: Option<(PathBuf, RgbaImage, u64)> = None;
        if let Some(DocBody::Image { compare_img: None, .. }) =
            self.docs.get(self.active).map(|d| &d.body)
        {
            for (i, other) in self.docs.iter().enumerate() {
                if i != self.active
                    && let DocBody::Image { img, content_key, .. } = &other.body {
                        pair_candidate = Some((other.path.clone(), img.clone(), *content_key));
                        break;
                    }
            }
        }
        let mut toast = None;
        let wide = self.screen.cols >= 115;
        if let Some(d) = self.docs.get_mut(self.active)
            && let DocBody::Image {
                compare_path,
                compare_img,
                compare_key,
                compare_mode,
                ..
            } = &mut d.body
            {
                if compare_img.is_none()
                    && let Some((p, im, k)) = pair_candidate {
                        *compare_path = Some(p);
                        *compare_img = Some(im);
                        *compare_key = k;
                    }
                if compare_img.is_some() {
                    *compare_mode = match *compare_mode {
                        CompareMode::Off => CompareMode::Wipe,
                        CompareMode::Wipe => {
                            if wide {
                                CompareMode::SideBySide
                            } else {
                                CompareMode::PixelDiff
                            }
                        }
                        CompareMode::SideBySide => CompareMode::PixelDiff,
                        CompareMode::PixelDiff => CompareMode::Off,
                    };
                    toast = Some(format!("Compare: {:?}", *compare_mode));
                } else {
                    toast = Some("Open 2 images or use --compare a b".into());
                }
            }
        if let Some(msg) = toast {
            self.set_toast(msg);
        }
    }

    fn handle_canvas_wheel_vertical(&mut self, dir: i8, now: Instant) {
        self.last_scroll_at = Some(now);
        let Some(d) = self.docs.get_mut(self.active) else { return };
        d.follow = false;

        match &mut d.body {
            DocBody::Image { .. } | DocBody::Video { .. } => {
                if d.zoom > 1.01 {
                    let step = self.scroll_accel.tick(dir, now) as f32;
                    d.pan_y = (d.pan_y + step * 0.035 / d.zoom).clamp(0.0, 1.0);
                }
                // At fit zoom on an image, don't accidentally yank the user to another tab on a trackpad brush
            }
            DocBody::Pdf {
                info,
                page_idx,
                rendered_page,
                ..
            } => {
                if d.zoom > 1.01 {
                    let step = self.scroll_accel.tick(dir, now) as f32;
                    d.pan_y = (d.pan_y + step * 0.04 / d.zoom).clamp(0.0, 1.0);
                } else {
                    // Debounced discrete page turn: Ghostty sends multi-tick bursts (~4ms apart),
                    // so accumulate ticks + require a 180ms cooldown so one flick turns one page cleanly.
                    if (self.pdf_wheel_accum > 0 && dir < 0) || (self.pdf_wheel_accum < 0 && dir > 0) {
                        self.pdf_wheel_accum = 0;
                    }
                    self.pdf_wheel_accum += dir as i32;
                    if self.pdf_wheel_accum.abs() >= 4
                        && now.saturating_duration_since(self.last_pdf_flip) >= Duration::from_millis(180)
                    {
                        let step = self.pdf_wheel_accum.signum() as isize;
                        self.pdf_wheel_accum = 0;
                        let np = (*page_idx as isize + step)
                            .clamp(0, info.page_count.saturating_sub(1) as isize)
                            as usize;
                        if np != *page_idx {
                            *page_idx = np;
                            *rendered_page = None;
                            self.last_pdf_flip = now;
                        }
                    }
                }
            }
            DocBody::Tree { flat, cursor, .. } => {
                let delta = self.scroll_accel.tick(dir, now);
                if delta == 0 {
                    return;
                }
                let vh = self.last_canvas_rect.h.saturating_sub(2).max(1) as usize;
                let max_s = flat.len().saturating_sub(vh);
                d.scroll_y = (d.scroll_y as isize + delta).clamp(0, max_s as isize) as usize;
                // Keep cursor smoothly inside viewport while wheel-scrolling
                if *cursor < d.scroll_y {
                    *cursor = d.scroll_y;
                } else if *cursor >= d.scroll_y + vh {
                    *cursor = (d.scroll_y + vh).saturating_sub(1).min(flat.len().saturating_sub(1));
                }
            }
            _ => {
                let delta = self.scroll_accel.tick(dir, now);
                if delta == 0 {
                    return;
                }
                let max_s = d.max_scroll(self.last_canvas_rect.h as usize);
                d.scroll_y = (d.scroll_y as isize + delta).clamp(0, max_s as isize) as usize;
                if d.select_anchor.is_some() {
                    d.select_cursor = d.scroll_y;
                }
            }
        }
    }

    fn handle_canvas_wheel_horizontal(&mut self, dir: isize) {
        let Some(d) = self.docs.get_mut(self.active) else { return };
        match &mut d.body {
            DocBody::Image {
                compare_mode: CompareMode::Wipe,
                wipe_pct,
                ..
            } => {
                *wipe_pct = (*wipe_pct + dir as f32 * 0.025).clamp(0.05, 0.95);
            }
            DocBody::Image { .. } | DocBody::Pdf { .. } | DocBody::Video { .. } => {
                if d.zoom > 1.01 {
                    d.pan_x = (d.pan_x + dir as f32 * 0.045 / d.zoom).clamp(0.0, 1.0);
                }
            }
            DocBody::Grid { col_offset, sheets, sheet_idx, .. } => {
                let max_c = sheets
                    .get(*sheet_idx)
                    .map(|s| s.headers.len().saturating_sub(1))
                    .unwrap_or(0);
                *col_offset = (*col_offset as isize + dir).clamp(0, max_c as isize) as usize;
            }
            _ => {
                d.scroll_x = (d.scroll_x as isize + dir * 3).max(0) as usize;
            }
        }
    }

    fn step_vertical(&mut self, delta: isize) {
        self.last_scroll_at = Some(Instant::now());
        if self.rail_focused {
            let max_i = self
                .docs
                .get(self.active)
                .map(|d| d.rail_items().len().saturating_sub(1))
                .unwrap_or(0);
            let cur = self
                .docs
                .get(self.active)
                .and_then(|d| d.rail_items().iter().position(|r| r.active))
                .unwrap_or(0);
            let next = (cur as isize + delta).clamp(0, max_i as isize) as usize;
            if let Some(d) = self.docs.get_mut(self.active) {
                d.select_rail(next);
            }
            return;
        }

        let canvas_h = self.last_canvas_rect.h as usize;
        let Some(d) = self.docs.get_mut(self.active) else { return };
        d.follow = false;
        match &mut d.body {
            DocBody::Image { .. } | DocBody::Video { .. } => {
                if d.zoom > 1.01 {
                    d.pan_y = (d.pan_y + delta as f32 * 0.05 / d.zoom).clamp(0.0, 1.0);
                } else {
                    self.step_item(delta.signum());
                }
            }
            DocBody::Pdf {
                info,
                page_idx,
                rendered_page,
                ..
            } => {
                if d.zoom > 1.01 {
                    d.pan_y = (d.pan_y + delta as f32 * 0.06 / d.zoom).clamp(0.0, 1.0);
                } else {
                    let np = (*page_idx as isize + delta.signum())
                        .clamp(0, info.page_count.saturating_sub(1) as isize)
                        as usize;
                    if np != *page_idx {
                        *page_idx = np;
                        *rendered_page = None;
                    }
                }
            }
            DocBody::Tree { flat, cursor, .. } => {
                let max = flat.len().saturating_sub(1) as isize;
                *cursor = (*cursor as isize + delta).clamp(0, max) as usize;
                let vh = canvas_h.saturating_sub(2).max(1);
                if *cursor < d.scroll_y {
                    d.scroll_y = *cursor;
                } else if *cursor >= d.scroll_y + vh {
                    d.scroll_y = cursor.saturating_sub(vh - 1);
                }
                d.clamp_scroll(canvas_h);
            }
            _ => {
                let max_s = d.max_scroll(canvas_h);
                d.scroll_y = (d.scroll_y as isize + delta).clamp(0, max_s as isize) as usize;
                if d.select_anchor.is_some() {
                    d.select_cursor = d.scroll_y;
                }
            }
        }
    }

    fn step_half_page(&mut self, dir: isize) {
        let half = (self.last_canvas_rect.h / 2).max(1) as isize;
        let Some(d) = self.docs.get(self.active) else { return };
        match &d.body {
            DocBody::Pdf { .. } | DocBody::Image { .. } | DocBody::Video { .. } => {
                self.step_page(dir);
            }
            _ => self.step_vertical(dir * half),
        }
    }

    fn step_page(&mut self, dir: isize) {
        let vh = (self.last_canvas_rect.h.saturating_sub(2)).max(1) as isize;
        let Some(d) = self.docs.get_mut(self.active) else { return };
        match &mut d.body {
            DocBody::Pdf {
                info,
                page_idx,
                rendered_page,
                ..
            } => {
                let np = (*page_idx as isize + dir)
                    .clamp(0, info.page_count.saturating_sub(1) as isize) as usize;
                if np != *page_idx {
                    *page_idx = np;
                    *rendered_page = None;
                }
            }
            DocBody::Image { .. } | DocBody::Video { .. } => self.step_item(dir),
            _ => self.step_vertical(dir * vh),
        }
    }

    fn select_doc(&mut self, idx: usize) {
        if idx < self.docs.len() {
            self.active = idx;
            self.toast = None;
            self.scroll_accel.reset();
            self.pdf_wheel_accum = 0;
            self.screen.invalidate();
        }
    }

    fn step_doc(&mut self, dir: isize) {
        if self.docs.len() > 1 {
            let n = self.docs.len() as isize;
            let next = ((self.active as isize + dir).rem_euclid(n)) as usize;
            self.select_doc(next);
        }
    }

    fn step_horizontal(&mut self, dir: isize) {
        let Some(d) = self.docs.get_mut(self.active) else { return };
        match &mut d.body {
            DocBody::Image {
                compare_mode: CompareMode::Wipe,
                wipe_pct,
                ..
            } => {
                *wipe_pct = (*wipe_pct + dir as f32 * 0.04).clamp(0.05, 0.95);
            }
            DocBody::Image { .. } | DocBody::Pdf { .. } | DocBody::Video { .. } => {
                if d.zoom > 1.01 {
                    d.pan_x = (d.pan_x + dir as f32 * 0.07 / d.zoom).clamp(0.0, 1.0);
                } else {
                    self.step_item(dir);
                }
            }
            DocBody::Grid { col_offset, sheets, sheet_idx, .. } => {
                let max_c = sheets
                    .get(*sheet_idx)
                    .map(|s| s.headers.len().saturating_sub(1))
                    .unwrap_or(0);
                *col_offset = (*col_offset as isize + dir).clamp(0, max_c as isize) as usize;
            }
            DocBody::Tree { .. } => {
                d.toggle_tree_node();
            }
            _ => {
                d.scroll_x = (d.scroll_x as isize + dir * 4).max(0) as usize;
            }
        }
    }

    fn step_item(&mut self, dir: isize) {
        let Some(d) = self.docs.get_mut(self.active) else { return };
        match &mut d.body {
            DocBody::Pdf {
                info,
                page_idx,
                rendered_page,
                ..
            } => {
                let np = (*page_idx as isize + dir)
                    .clamp(0, info.page_count.saturating_sub(1) as isize) as usize;
                if np != *page_idx {
                    *page_idx = np;
                    *rendered_page = None;
                    return;
                }
            }
            DocBody::Video {
                timestamps,
                frame_idx,
                frame_img,
                show_contact,
                ..
            } => {
                let next = (*frame_idx as isize + dir)
                    .clamp(0, timestamps.len().saturating_sub(1) as isize) as usize;
                if *show_contact || next != *frame_idx {
                    *show_contact = false;
                    *frame_idx = next;
                    *frame_img = None;
                    return;
                }
            }
            DocBody::Grid {
                sheets, sheet_idx, ..
            } if sheets.len() > 1 => {
                let next = (*sheet_idx as isize + dir)
                    .clamp(0, sheets.len().saturating_sub(1) as isize) as usize;
                if next != *sheet_idx {
                    *sheet_idx = next;
                    d.scroll_y = 0;
                    return;
                }
            }
            DocBody::Image {
                npz_arrays,
                npz_idx,
                ..
            } if npz_arrays.len() > 1 => {
                let next = (*npz_idx as isize + dir)
                    .clamp(0, npz_arrays.len().saturating_sub(1) as isize) as usize;
                if next != *npz_idx {
                    d.select_rail(next);
                    return;
                }
            }
            _ => {}
        }
        if self.docs.len() > 1 {
            self.step_doc(dir);
        }
    }

    fn set_toast(&mut self, msg: String) {
        self.toast = Some((msg, Instant::now() + Duration::from_secs(3)));
    }

    fn render_frame(&mut self) {
        let cols = self.screen.cols;
        let rows = self.screen.rows;
        let theme = self.caps.theme.clone();

        // Canvas cells MUST use Color::Default background so belowBackground KGP images shine through!
        self.screen.clear(Style::plain());

        let mut kgp_out = Vec::with_capacity(2048);
        let mut desired_direct: Vec<DirectPlacement> = Vec::new();

        // 1. Minimal Preview Top Bar (Row 0 — explicit surface bg + tappable buttons for iOS!)
        self.draw_top_bar(&theme);

        // 2. Compute rail vs canvas rects
        let body_y = 1u16;
        let body_h = rows.saturating_sub(2);
        let rail_w = if self.show_rail && cols >= 60 {
            (cols / 4).clamp(22, 30)
        } else {
            0
        };
        self.last_rail_w = rail_w;
        let canvas_rect = Rect::new(rail_w, body_y, cols.saturating_sub(rail_w), body_h);
        self.last_canvas_rect = canvas_rect;

        if rail_w > 0 {
            self.draw_rail(Rect::new(0, body_y, rail_w, body_h), &theme);
        }

        // Register canvas tap target before modals
        self.screen.add_hit(canvas_rect, HitAction::CanvasTap);

        // 3. Render active document (or built-in 4-quadrant visual falsifier!)
        if self.falsifier_mode {
            self.draw_falsifier(canvas_rect, &theme, &mut kgp_out, &mut desired_direct);
        } else if self.docs.is_empty() {
            let msg = "Preview ready — run `prev <file>` from an agent pane";
            let mx = canvas_rect.x + canvas_rect.w.saturating_sub(msg.len() as u16) / 2;
            let my = canvas_rect.y + canvas_rect.h / 2;
            self.screen
                .put_str(mx, my, canvas_rect.w, msg, Style::plain().fg(theme.muted));
        } else {
            self.draw_active_doc(canvas_rect, &theme, &mut kgp_out, &mut desired_direct);
            self.draw_scrollbar(canvas_rect, &theme);
        }

        // 4. Bottom Status / Search / Callout Bar (Last Row)
        self.draw_bottom_bar(&theme);

        // 5. Floating Modal (explicit opaque surface bg cleanly occludes z=-2_000_000_000 images!)
        match self.modal {
            Modal::Inspector => self.draw_inspector_modal(&theme),
            Modal::Help => self.draw_help_modal(&theme),
            Modal::None => {}
        }

        // 6. Atomic DEC 2026 frame commit: KGP uploads + placements + cell diffs + deferred deletes
        let mut frame = Vec::with_capacity(8192);
        frame.extend_from_slice(b"\x1b[?2026h");
        frame.extend_from_slice(&kgp_out);
        if self.caps.kitty_graphics {
            self.kgp.sync_direct_placements(&mut frame, &desired_direct);
        }
        self.screen.flush_diff(&mut frame);
        self.kgp.flush_deferred_deletes(&mut frame);
        frame.extend_from_slice(b"\x1b[?2026l");

        let mut stdout = std::io::stdout();
        let _ = stdout.write_all(&frame);
        let _ = stdout.flush();
    }

    fn draw_top_bar(&mut self, theme: &Theme) {
        let cols = self.screen.cols;
        let bar_st = Style::plain().fg(theme.fg).bg(theme.surface);
        let icon_st = Style::plain().fg(theme.muted).bg(theme.surface);
        let active_icon_st = Style::plain().fg(theme.accent).bg(theme.surface).bold();
        let mut_st = Style::plain().fg(theme.muted).bg(theme.surface);
        self.screen.fill_rect(Rect::new(0, 0, cols, 1), ' ', bar_st);

        let mut x = 1u16;
        let has_nav = self.docs.len() > 1
            || self.docs.get(self.active).is_some_and(|d| {
                matches!(
                    d.body,
                    DocBody::Pdf { ref info, .. } if info.page_count > 1
                ) || matches!(
                    d.body,
                    DocBody::Grid { ref sheets, .. } if sheets.len() > 1
                )
            });
        // Flat, borderless tappable chevrons (works cleanly on Mac + Rex iOS without blocky chrome)
        if has_nav {
            self.screen.put_str(x, 0, 3, " ‹ ", icon_st);
            self.screen.add_hit(Rect::new(x, 0, 3, 1), HitAction::PrevItem);
            x += 3;
            self.screen.put_str(x, 0, 3, " › ", icon_st);
            self.screen.add_hit(Rect::new(x, 0, 3, 1), HitAction::NextItem);
            x += 4;
        } else {
            x += 1;
        }

        // Right-side quiet flat controls (compute budget first)
        let is_visual = self.docs.get(self.active).is_some_and(|d| {
            matches!(d.body, DocBody::Image { .. } | DocBody::Pdf { .. } | DocBody::Video { .. })
        });
        let right_w: u16 = if is_visual { 23 } else { 11 };
        let title_budget = cols.saturating_sub(x + right_w + 2);

        if let Some(d) = self.docs.get(self.active) {
            let title_shown = truncate_cols(&d.title, (title_budget as usize).min(46));
            let tw = self.screen.put_str(x, 0, title_budget, &title_shown, bar_st.bold());
            let mut cx = x + tw;
            let rem = cols.saturating_sub(right_w + 2).saturating_sub(cx);
            if rem > 4 {
                let meta = if self.docs.len() > 1 {
                    format!("  ·  {}/{}", self.active + 1, self.docs.len())
                } else {
                    format!("  ·  {}", d.position_badge())
                };
                let m_shown = truncate_cols(&meta, rem as usize);
                let mw = self.screen.put_str(cx, 0, rem, &m_shown, mut_st);
                cx += mw;
            }
            if d.follow && cx + 8 < cols.saturating_sub(right_w) {
                self.screen.put_str(
                    cx + 2,
                    0,
                    8,
                    "● live",
                    Style::plain().fg(theme.green).bg(theme.surface),
                );
            }
        } else if self.falsifier_mode {
            self.screen
                .put_str(x, 0, title_budget, "KGP Falsifier", bar_st.bold());
        } else {
            self.screen.put_str(x, 0, title_budget, "Preview", mut_st);
        }

        // Right-side quiet controls (generous 3-col tap targets, zero background boxes)
        let mut rx = cols.saturating_sub(right_w);
        if is_visual && rx > x {
            let zoom_pct = self
                .docs
                .get(self.active)
                .map(|d| format!("{:>3.0}%", d.zoom * 100.0))
                .unwrap_or_else(|| "100%".into());
            self.screen.put_str(rx, 0, 3, " − ", icon_st);
            self.screen.add_hit(Rect::new(rx, 0, 3, 1), HitAction::ZoomOut);
            rx += 3;
            self.screen.put_str(rx, 0, 5, &format!(" {zoom_pct}"), mut_st);
            self.screen.add_hit(Rect::new(rx, 0, 5, 1), HitAction::ZoomFit);
            rx += 5;
            self.screen.put_str(rx, 0, 3, " + ", icon_st);
            self.screen.add_hit(Rect::new(rx, 0, 3, 1), HitAction::ZoomIn);
            rx += 4;
        }
        if rx + 10 <= cols {
            let rail_st = if self.show_rail { active_icon_st } else { icon_st };
            self.screen.put_str(rx, 0, 3, " ◧ ", rail_st);
            self.screen.add_hit(Rect::new(rx, 0, 3, 1), HitAction::ToggleRail);
            rx += 3;
            let info_st = if self.modal == Modal::Inspector {
                active_icon_st
            } else {
                icon_st
            };
            self.screen.put_str(rx, 0, 3, " ⓘ ", info_st);
            self.screen.add_hit(Rect::new(rx, 0, 3, 1), HitAction::ToggleInspector);
            rx += 3;
            self.screen.put_str(rx, 0, 3, " × ", icon_st);
            self.screen.add_hit(Rect::new(rx, 0, 3, 1), HitAction::Close);
        }
    }

    fn draw_rail(&mut self, r: Rect, theme: &Theme) {
        let bg = Style::plain().fg(theme.fg).bg(theme.surface);
        let muted_bg = Style::plain().fg(theme.muted).bg(theme.surface);
        let div_st = Style::plain().fg(theme.border).bg(theme.surface);
        self.screen.fill_rect(r, ' ', bg);
        for y in r.y..(r.y + r.h) {
            self.screen.put_str(r.x + r.w - 1, y, 1, "│", div_st);
        }

        let inner_w = r.w.saturating_sub(4);
        let mut y = r.y + 1;

        // Open documents switcher (when > 1 open docs)
        if self.docs.len() > 1 && y < r.y + r.h {
            self.screen.put_str(r.x + 2, y, inner_w, "Files", muted_bg.dim());
            y += 1;
            for (i, d) in self.docs.iter().enumerate() {
                if y >= r.y + r.h {
                    break;
                }
                let is_active = i == self.active;
                let row_bg = if is_active { theme.accent_bg } else { theme.surface };
                let row_st = if is_active {
                    Style::plain().fg(theme.fg).bg(row_bg).bold()
                } else {
                    Style::plain().fg(theme.muted).bg(row_bg)
                };
                self.screen.fill_rect(Rect::new(r.x, y, r.w - 1, 1), ' ', row_st);
                if is_active {
                    self.screen.put_str(
                        r.x,
                        y,
                        1,
                        "▎",
                        Style::plain().fg(theme.accent).bg(row_bg),
                    );
                }
                let idx_str = format!("{}", i + 1);
                self.screen.put_str(
                    r.x + 2,
                    y,
                    2,
                    &idx_str,
                    Style::plain().fg(if is_active { theme.accent } else { theme.border }).bg(row_bg),
                );
                let label = truncate_cols(&d.title, inner_w.saturating_sub(2) as usize);
                self.screen.put_str(r.x + 4, y, inner_w.saturating_sub(2), &label, row_st);
                self.screen
                    .add_hit(Rect::new(r.x, y, r.w - 1, 1), HitAction::SelectDoc(i));
                y += 1;
            }
            if y + 1 < r.y + r.h {
                y += 1;
            }
        }

        // Active document's adaptive Preview rail (Outline / Pages / Tables / Sheets / Frames)
        if let Some(doc) = self.docs.get(self.active) {
            let items = doc.rail_items();
            if !items.is_empty() && y < r.y + r.h {
                let hdr = match &doc.body {
                    DocBody::Pdf { use_outline_rail, info, .. } => {
                        if *use_outline_rail && !info.outline.is_empty() {
                            "Outline"
                        } else {
                            "Pages"
                        }
                    }
                    DocBody::Markdown { .. } => "Outline",
                    DocBody::Grid { sqlite_path: Some(_), .. } => "Tables",
                    DocBody::Grid { .. } => "Sheets",
                    DocBody::Text { .. } => "Files",
                    DocBody::Video { .. } => "Frames",
                    DocBody::Archive { .. } => "Contents",
                    _ => "Items",
                };
                self.screen.put_str(r.x + 2, y, inner_w, hdr, muted_bg.dim());
                y += 1;

                let avail = (r.y + r.h).saturating_sub(y) as usize;
                let active_pos = items.iter().position(|it| it.active).unwrap_or(0);
                if active_pos < self.rail_scroll {
                    self.rail_scroll = active_pos;
                } else if avail > 0 && active_pos >= self.rail_scroll + avail {
                    self.rail_scroll = active_pos + 1 - avail;
                }

                for (i, it) in items.iter().enumerate().skip(self.rail_scroll).take(avail) {
                    let row_bg = if it.active { theme.accent_bg } else { theme.surface };
                    let st = if it.active {
                        Style::plain().fg(theme.fg).bg(row_bg).bold()
                    } else {
                        Style::plain().fg(theme.muted).bg(row_bg)
                    };
                    self.screen.fill_rect(Rect::new(r.x, y, r.w - 1, 1), ' ', st);
                    if it.active {
                        self.screen.put_str(
                            r.x,
                            y,
                            1,
                            "▎",
                            Style::plain().fg(theme.accent).bg(row_bg),
                        );
                    }
                    let ind = "  ".repeat(it.depth.min(3));
                    let det_w = if it.detail.is_empty() { 0 } else { it.detail.len() + 2 };
                    let lbl_w = (inner_w as usize).saturating_sub(det_w);
                    let lbl = truncate_cols(&format!("{ind}{}", it.label), lbl_w);
                    self.screen.put_str(r.x + 2, y, lbl_w as u16, &lbl, st);
                    if !it.detail.is_empty() && inner_w as usize > it.detail.len() {
                        let dx = r.x + r.w - 2 - it.detail.len() as u16;
                        self.screen.put_str(
                            dx,
                            y,
                            it.detail.len() as u16,
                            &it.detail,
                            Style::plain().fg(theme.muted).bg(row_bg).dim(),
                        );
                    }
                    self.screen
                        .add_hit(Rect::new(r.x, y, r.w - 1, 1), HitAction::SelectRail(i));
                    y += 1;
                }
            }
        }
    }

    /// Ultra-minimal 1-column vertical scrollbar on the far right edge:
    /// hidden completely when content fits; brightens gently during active scrolling.
    fn draw_scrollbar(&mut self, r: Rect, theme: &Theme) {
        if r.w < 12 || r.h < 4 {
            return;
        }
        let Some((scroll_y, vh, total)) = self
            .docs
            .get(self.active)
            .and_then(|d| d.scroll_fraction(r.h as usize))
        else {
            return;
        };
        let track_h = r.h as usize;
        let thumb_h = ((vh * track_h) / total.max(1)).clamp(2, track_h.saturating_sub(1).max(1));
        let max_s = total.saturating_sub(vh).max(1);
        let max_top = track_h.saturating_sub(thumb_h);
        let top = (scroll_y * max_top + max_s / 2) / max_s;
        let active = self
            .last_scroll_at
            .is_some_and(|t| t.elapsed() < Duration::from_millis(700));
        let col = if active { theme.muted } else { theme.border };
        let st = Style::plain().fg(col);
        let sx = r.x + r.w - 1;
        for dy in 0..thumb_h {
            let y = r.y + (top + dy) as u16;
            if y < r.y + r.h {
                self.screen.put_str(sx, y, 1, "▕", st);
            }
        }
    }

    fn draw_active_doc(
        &mut self,
        r: Rect,
        theme: &Theme,
        kgp_out: &mut Vec<u8>,
        desired_direct: &mut Vec<DirectPlacement>,
    ) {
        let cell_w = self.caps.cell_w_px.max(1);
        let cell_h = self.caps.cell_h_px.max(1);
        let has_kgp = self.caps.kitty_graphics;

        // Pre-pass: ensure lazy renders (PDF page, Markdown layout, Video frame) are ready
        if let Some(doc) = self.docs.get_mut(self.active) {
            match &doc.body {
                DocBody::Pdf { .. } => {
                    let target_w = (r.w as u32) * (cell_w as u32);
                    let target_h = (r.h as u32) * (cell_h as u32);
                    doc.ensure_pdf_page_rendered(target_w, target_h);
                }
                DocBody::Markdown { .. } => {
                    doc.ensure_markdown_layout(r.w, cell_w, cell_h, theme, has_kgp);
                }
                DocBody::Video { .. } => {
                    doc.ensure_video_frame();
                }
                DocBody::Image {
                    compare_mode: CompareMode::PixelDiff,
                    compare_img: Some(_),
                    diff_cache: None,
                    ..
                } => {
                    if let DocBody::Image {
                        img,
                        compare_img: Some(b),
                        diff_cache,
                        content_key,
                        compare_key,
                        ..
                    } = &mut doc.body
                    {
                        let (dimg, pct, maxd) = canvas::pixel_diff(img, b);
                        let dk = *content_key ^ *compare_key ^ 0xD1FF;
                        *diff_cache = Some((dimg, dk, pct, maxd));
                    }
                }
                _ => {}
            }
            doc.clamp_scroll(r.h as usize);
        }

        let Some(doc) = self.docs.get(self.active) else { return };
        let caps = &self.caps;
        let screen = &mut self.screen;
        let kgp = &mut self.kgp;
        match &doc.body {
            DocBody::Image {
                img,
                raw_png,
                content_key,
                compare_img,
                compare_key,
                compare_mode,
                wipe_pct,
                diff_cache,
                ..
            } => {
                match compare_mode {
                    CompareMode::SideBySide if compare_img.is_some() && r.w >= 20 => {
                        let half = r.w / 2;
                        let left_r = Rect::new(r.x, r.y, half.saturating_sub(1), r.h);
                        let right_r = Rect::new(r.x + half, r.y, r.w.saturating_sub(half), r.h);
                        place_visual(caps, screen, kgp, left_r, img, raw_png.as_deref(), *content_key, 1, doc.zoom, doc.pan_x, doc.pan_y, kgp_out, desired_direct);
                        if let Some(b) = compare_img {
                            place_visual(caps, screen, kgp, right_r, b, None, *compare_key, 2, doc.zoom, doc.pan_x, doc.pan_y, kgp_out, desired_direct);
                        }
                        for y in r.y..(r.y + r.h) {
                            screen.put_str(r.x + half - 1, y, 1, "│", Style::plain().fg(theme.accent));
                        }
                    }
                    CompareMode::Wipe if compare_img.is_some() && r.w >= 10 => {
                        if let Some(b) = compare_img {
                            place_wipe_compare(
                                caps, screen, kgp, r, img, *content_key, b, *compare_key, *wipe_pct, theme, kgp_out, desired_direct,
                            );
                        }
                    }
                    CompareMode::PixelDiff if diff_cache.is_some() => {
                        if let Some((dimg, dk, _, _)) = diff_cache {
                            place_visual(caps, screen, kgp, r, dimg, None, *dk, 1, doc.zoom, doc.pan_x, doc.pan_y, kgp_out, desired_direct);
                        }
                    }
                    _ => {
                        place_visual(caps, screen, kgp, r, img, raw_png.as_deref(), *content_key, 1, doc.zoom, doc.pan_x, doc.pan_y, kgp_out, desired_direct);
                    }
                }
            }
            DocBody::Pdf { rendered_page, .. } => {
                if let Some((_, _, _, img, key)) = rendered_page {
                    place_visual(caps, screen, kgp, r, img, None, *key, 1, doc.zoom, doc.pan_x, doc.pan_y, kgp_out, desired_direct);
                } else {
                    screen.put_str(
                        r.x + 2,
                        r.y + 1,
                        r.w.saturating_sub(4),
                        "Rendering PDF page…",
                        Style::plain().fg(theme.muted),
                    );
                }
            }
            DocBody::Video {
                frame_img,
                contact_sheet,
                show_contact,
                ..
            } => {
                let target = if *show_contact { contact_sheet } else { frame_img };
                if let Some((img, key)) = target {
                    place_visual(caps, screen, kgp, r, img, None, *key, 1, doc.zoom, doc.pan_x, doc.pan_y, kgp_out, desired_direct);
                } else {
                    screen.put_str(
                        r.x + 2,
                        r.y + 1,
                        r.w.saturating_sub(4),
                        "No video frames decoded (check ffmpeg)",
                        Style::plain().fg(theme.muted),
                    );
                }
            }
            DocBody::Markdown { lines, images, .. } => {
                // Centered editorial measure (max 78 cols, generous quiet side margins on wide panes)
                let col_w = r.w.saturating_sub(6).clamp(24, 78);
                let left_x = r.x + ((r.w.saturating_sub(col_w)) / 2).max(3);
                let right_end = (left_x + col_w).min(r.x + r.w.saturating_sub(1));
                let max_s = lines.len().saturating_sub(r.h as usize);
                let start = doc.scroll_y.min(max_s);
                for (vy, rl) in lines.iter().skip(start).take(r.h as usize).enumerate() {
                    let y = r.y + vy as u16;
                    match rl {
                        RichLine::Text { spans, changed } => {
                            if *changed {
                                self.screen.put_str(
                                    left_x.saturating_sub(2),
                                    y,
                                    1,
                                    "▎",
                                    Style::plain().fg(theme.yellow),
                                );
                            }
                            let mut cx = left_x;
                            for sp in spans {
                                if cx >= right_end {
                                    break;
                                }
                                let used = self.screen.put_str(cx, y, right_end - cx, &sp.text, sp.style);
                                cx += used;
                            }
                        }
                        RichLine::ImageRow {
                            key,
                            image_idx,
                            img_row,
                            cols,
                            total_rows,
                            changed,
                        } => {
                            if *changed {
                                self.screen.put_str(
                                    left_x.saturating_sub(2),
                                    y,
                                    1,
                                    "▎",
                                    Style::plain().fg(theme.yellow),
                                );
                            }
                            if has_kgp
                                && let Some(mc) = images.get(*image_idx) {
                                    let id = self.kgp.ensure_rgba_virtual(
                                        kgp_out,
                                        *key,
                                        &mc.img.pixels,
                                        mc.img.width,
                                        mc.img.height,
                                        *cols,
                                        *total_rows,
                                    );
                                    let w = (*cols).min(right_end.saturating_sub(left_x));
                                    self.screen.put_kgp_placeholder_row(left_x, y, w, id, *img_row);
                                }
                        }
                    }
                }
            }
            DocBody::Text {
                lang,
                lines,
                highlight_range,
                search_matches,
                ..
            } => {
                let gutter_w = ((lines.len().max(1)).to_string().len() as u16 + 2).max(5);
                let code_x = r.x + gutter_w + 2;
                let code_w = r.w.saturating_sub(gutter_w + 3);
                let max_s = lines.len().saturating_sub(r.h as usize);
                let start = doc.scroll_y.min(max_s);
                let sel_range = doc.select_anchor.map(|a| (a.min(doc.select_cursor), a.max(doc.select_cursor)));

                for (vy, line) in lines.iter().skip(start).take(r.h as usize).enumerate() {
                    let ln = start + vy;
                    let y = r.y + vy as u16;
                    let in_hl = highlight_range.is_some_and(|(a, b)| ln >= a && ln <= b);
                    let in_sel = sel_range.is_some_and(|(a, b)| ln >= a && ln <= b);
                    let is_match = search_matches.binary_search(&ln).is_ok();

                    let row_bg = if in_sel || in_hl {
                        Some(theme.accent_bg)
                    } else if is_match {
                        Some(if theme.dark { Rgb::new(56, 48, 22) } else { Rgb::new(252, 240, 180) })
                    } else {
                        None
                    };
                    if let Some(bg) = row_bg {
                        self.screen.fill_rect(Rect::new(r.x, y, r.w.saturating_sub(1), 1), ' ', Style::plain().bg(bg));
                    }
                    let mut g_st = if in_sel || in_hl {
                        Style::plain().fg(theme.accent)
                    } else {
                        Style::plain().fg(theme.muted).dim()
                    };
                    if let Some(bg) = row_bg {
                        g_st = g_st.bg(bg);
                    }
                    let num = format!("{:>width$} ", ln + 1, width = (gutter_w - 1) as usize);
                    self.screen.put_str(r.x, y, gutter_w, &num, g_st);
                    let mut sep_st = Style::plain().fg(theme.border);
                    if let Some(bg) = row_bg {
                        sep_st = sep_st.bg(bg);
                    }
                    self.screen.put_str(r.x + gutter_w, y, 1, "│", sep_st);

                    let visible_line = skip_chars(line, doc.scroll_x);
                    let spans = syntax::highlight_line(visible_line, lang, theme);
                    let mut cx = code_x;
                    let end = code_x + code_w;
                    for sp in spans {
                        if cx >= end {
                            break;
                        }
                        let mut st = sp.style;
                        if let Some(bg) = row_bg {
                            st = st.bg(bg);
                        }
                        cx += self.screen.put_str(cx, y, end - cx, &sp.text, st);
                    }
                }
            }
            DocBody::Tree {
                raw_text,
                show_raw,
                flat,
                cursor,
                ..
            } => {
                if *show_raw {
                    let raw_lines: Vec<&str> = raw_text.lines().collect();
                    let start = doc.scroll_y.min(raw_lines.len().saturating_sub(r.h as usize));
                    for (vy, l) in raw_lines.iter().skip(start).take(r.h as usize).enumerate() {
                        self.screen.put_str(r.x + 2, r.y + vy as u16, r.w.saturating_sub(4), l, Style::plain().fg(theme.fg));
                    }
                } else {
                    // Quiet top breadcrumb + thin hairline
                    if let Some(cur) = flat.get(*cursor) {
                        self.screen.put_str(
                            r.x + 2,
                            r.y,
                            r.w.saturating_sub(4),
                            &cur.path,
                            Style::plain().fg(theme.muted).dim(),
                        );
                    }
                    if r.h >= 2 {
                        self.screen.put_str(
                            r.x + 2,
                            r.y + 1,
                            r.w.saturating_sub(4),
                            &"─".repeat(r.w.saturating_sub(4) as usize),
                            Style::plain().fg(theme.border),
                        );
                    }
                    let vh = r.h.saturating_sub(2) as usize;
                    let start = doc.scroll_y.min(flat.len().saturating_sub(vh));
                    for (vy, row) in flat.iter().skip(start).take(vh).enumerate() {
                        let idx = start + vy;
                        let y = r.y + 2 + vy as u16;
                        let is_cur = idx == *cursor;
                        let bg = if is_cur { Some(theme.accent_bg) } else { None };
                        if let Some(b) = bg {
                            self.screen.fill_rect(Rect::new(r.x, y, r.w.saturating_sub(1), 1), ' ', Style::plain().bg(b));
                        }
                        let ind = "  ".repeat(row.depth.min(12));
                        let arrow = if row.expandable {
                            if row.is_collapsed { "▸ " } else { "▾ " }
                        } else {
                            "  "
                        };
                        let mut cx = r.x + 2;
                        let mut key_st = Style::plain().fg(theme.accent);
                        let mut val_st = match row.val_kind {
                            "str" => Style::plain().fg(theme.green),
                            "num" => Style::plain().fg(theme.yellow),
                            "bool" | "null" => Style::plain().fg(theme.magenta),
                            _ => Style::plain().fg(theme.muted),
                        };
                        if let Some(b) = bg {
                            key_st = key_st.bg(b);
                            val_st = val_st.bg(b);
                        }
                        cx += self.screen.put_str(cx, y, r.w.saturating_sub(cx - r.x + 1), &format!("{ind}{arrow}{}: ", row.key), key_st);
                        if cx < r.x + r.w.saturating_sub(1) {
                            self.screen.put_str(cx, y, (r.x + r.w.saturating_sub(1)) - cx, &row.preview, val_st);
                        }
                    }
                }
            }
            DocBody::Grid {
                sheets,
                sheet_idx,
                col_offset,
                ..
            } => {
                if let Some(sh) = sheets.get(*sheet_idx) {
                    let ncols = sh.headers.len().max(1);
                    let visible_cols = (*col_offset..ncols).collect::<Vec<_>>();
                    let mut widths = Vec::new();
                    for &c in &visible_cols {
                        let hw = sh.headers.get(c).map(|s| s.chars().count()).unwrap_or(4);
                        let rw = sh
                            .rows
                            .iter()
                            .take(64)
                            .filter_map(|row| row.get(c))
                            .map(|s| s.chars().count())
                            .max()
                            .unwrap_or(0);
                        widths.push(hw.max(rw).clamp(4, 28) as u16);
                    }
                    // Quiet booktabs header + hairline rule (no loud slab or zebra striping)
                    let hdr_st = Style::plain().fg(theme.muted).bold();
                    let mut cx = r.x + 2;
                    let right_lim = r.x + r.w.saturating_sub(2);
                    for (&c, &w) in visible_cols.iter().zip(&widths) {
                        if cx >= right_lim {
                            break;
                        }
                        let txt = truncate_cols(sh.headers.get(c).map(String::as_str).unwrap_or(""), w as usize);
                        self.screen.put_str(cx, r.y, (right_lim - cx).min(w), &txt, hdr_st);
                        cx += w + 3;
                    }
                    if r.h >= 2 {
                        let rule_w = (cx.saturating_sub(r.x + 2)).min(r.w.saturating_sub(4));
                        self.screen.put_str(
                            r.x + 2,
                            r.y + 1,
                            rule_w,
                            &"─".repeat(rule_w as usize),
                            Style::plain().fg(theme.border),
                        );
                    }
                    // Spacious data rows
                    let vh = r.h.saturating_sub(2) as usize;
                    let start = doc.scroll_y.min(sh.rows.len().saturating_sub(vh));
                    for (vy, row) in sh.rows.iter().skip(start).take(vh).enumerate() {
                        let y = r.y + 2 + vy as u16;
                        let st = Style::plain().fg(theme.fg);
                        let mut cx = r.x + 2;
                        for (&c, &w) in visible_cols.iter().zip(&widths) {
                            if cx >= right_lim {
                                break;
                            }
                            let txt = truncate_cols(row.get(c).map(String::as_str).unwrap_or(""), w as usize);
                            self.screen.put_str(cx, y, (right_lim - cx).min(w), &txt, st);
                            cx += w + 3;
                        }
                    }
                }
            }
            DocBody::Archive { preview_lines, .. } => {
                let start = doc.scroll_y.min(preview_lines.len());
                for (vy, line) in preview_lines.iter().skip(start).take(r.h as usize).enumerate() {
                    self.screen.put_str(
                        r.x + 1,
                        r.y + vy as u16,
                        r.w.saturating_sub(2),
                        line,
                        Style::plain().fg(theme.fg),
                    );
                }
            }
            DocBody::Hex { bytes, .. } => {
                let hex_lines = format_hex_lines(bytes);
                let start = doc.scroll_y.min(hex_lines.len());
                for (vy, line) in hex_lines.iter().skip(start).take(r.h as usize).enumerate() {
                    self.screen.put_str(
                        r.x + 1,
                        r.y + vy as u16,
                        r.w.saturating_sub(2),
                        line,
                        Style::plain().fg(theme.cyan),
                    );
                }
            }
        }
    }

    fn draw_falsifier(
        &mut self,
        r: Rect,
        theme: &Theme,
        kgp_out: &mut Vec<u8>,
        desired_direct: &mut Vec<DirectPlacement>,
    ) {
        let size = 256u32;
        let half = size / 2;
        let mut px = vec![0u8; (size * size * 4) as usize];
        for y in 0..size {
            for x in 0..size {
                let off = ((y * size + x) * 4) as usize;
                let c = if y < half && x < half {
                    [235, 55, 55, 255] // TL red
                } else if y < half {
                    [55, 210, 75, 255] // TR green
                } else if x < half {
                    [55, 115, 240, 255] // BL blue
                } else {
                    [245, 205, 45, 255] // BR yellow
                };
                px[off..off + 4].copy_from_slice(&c);
            }
        }
        let img = RgbaImage::from_raw(size, size, px);
        let id_direct = self
            .kgp
            .ensure_rgba_direct(kgp_out, 0xFA15_0001, &img.pixels, size, size);

        // 1. Direct crop of TOP-LEFT RED QUADRANT ONLY (x=0,y=0,w=128,h=128) at z=-2_000_000_000
        let crop_w = (r.w / 3).clamp(10, 28);
        let crop_h = (r.h / 2).clamp(6, 14);
        self.screen.put_str(
            r.x + 2,
            r.y + 1,
            crop_w + 8,
            "1. CROP TL (MUST BE SOLID RED ONLY):",
            Style::plain().fg(theme.fg).bold(),
        );
        desired_direct.push(DirectPlacement {
            image_id: id_direct,
            placement_id: 1,
            row: r.y + 3,
            col: r.x + 2,
            cols: crop_w,
            rows: crop_h,
            src_x: 0,
            src_y: 0,
            src_w: half,
            src_h: half,
            z: BELOW_BG_Z,
        });

        // 2. Opaque modal box drawn directly over the bottom-right of the red crop (tests z=-2B occlusion!)
        let mbox = Rect::new(r.x + 6, r.y + 5, 22.min(r.w.saturating_sub(8)), 5);
        self.screen.draw_box(
            mbox,
            "OCCLUDE TEST",
            Style::plain().fg(theme.accent).bg(theme.surface),
            Style::plain().fg(theme.fg).bg(theme.surface),
        );
        self.screen.put_str(
            mbox.x + 2,
            mbox.y + 2,
            mbox.w.saturating_sub(4),
            "Solid BG hides red",
            Style::plain().fg(theme.yellow).bg(theme.surface).bold(),
        );

        // 3. Virtual U=1 4-quadrant placeholder on the right
        let ux = r.x + crop_w + 8;
        if ux + 16 < r.x + r.w {
            let uw = 18u16.min(r.x + r.w - ux - 2);
            let uh = 9u16.min(r.h.saturating_sub(5));
            self.screen.put_str(
                ux,
                r.y + 1,
                uw + 12,
                "2. VIRTUAL U=1 (4 QUADS):",
                Style::plain().fg(theme.fg).bold(),
            );
            let id_v = self.kgp.ensure_rgba_virtual(
                kgp_out,
                0xFA15_0002,
                &img.pixels,
                size,
                size,
                uw,
                uh,
            );
            for row in 0..uh {
                self.screen
                    .put_kgp_placeholder_row(ux, r.y + 3 + row, uw, id_v, row);
            }
        }
    }

    fn draw_bottom_bar(&mut self, theme: &Theme) {
        let cols = self.screen.cols;
        let y = self.screen.rows.saturating_sub(1);

        if let Some(ref pr) = self.prompt {
            let prompt_bg = Style::plain().fg(theme.fg).bg(theme.surface);
            self.screen.fill_rect(Rect::new(0, y, cols, 1), ' ', prompt_bg);
            let label = match pr.kind {
                InputPromptKind::Search => " / ",
                InputPromptKind::Jump => " : ",
                InputPromptKind::Callout { submit: false } => " note ",
                InputPromptKind::Callout { submit: true } => " note! ",
            };
            let w = self.screen.put_str(
                0,
                y,
                cols,
                label,
                Style::plain().fg(theme.accent).bg(theme.surface).bold(),
            );
            self.screen.put_str(
                w,
                y,
                cols.saturating_sub(w),
                &format!("{}▏", pr.text),
                prompt_bg,
            );
            return;
        }

        // Borderless, ultra-quiet footer directly on default terminal background
        let quiet = Style::plain().fg(theme.muted).dim();
        if let Some((ref msg, _)) = self.toast {
            self.screen.put_str(
                2,
                y,
                cols.saturating_sub(4),
                msg,
                Style::plain().fg(theme.green),
            );
            return;
        }

        let (left_status, right_hints) = if let Some(d) = self.docs.get(self.active) {
            let pct_suffix = d
                .scroll_fraction(self.last_canvas_rect.h as usize)
                .map(|(sy, vh, total)| {
                    let max_s = total.saturating_sub(vh).max(1);
                    format!(" · {}%", (sy * 100) / max_s)
                })
                .unwrap_or_default();
            let left = format!("{} · {}{pct_suffix}", d.kind.label(), d.position_badge());
            let right = match &d.body {
                DocBody::Image { compare_img: Some(_), .. } => "w mode  +/- zoom  i info  ?",
                DocBody::Image { .. } => "+/- zoom  r rotate  i info  ?",
                DocBody::Pdf { .. } => "/ find  n/N hit  i info  ?",
                DocBody::Grid { sqlite_path: Some(_), .. } => "/ SELECT  s tables  i info  ?",
                DocBody::Tree { .. } => "Enter fold  r raw  / find  ?",
                _ => "s rail  / find  i info  ?",
            };
            (left, right)
        } else {
            ("Preview".to_string(), "? help")
        };

        let rw = right_hints.chars().count() as u16;
        let left_budget = cols.saturating_sub(rw + 6);
        self.screen.put_str(
            2,
            y,
            left_budget,
            &truncate_cols(&left_status, left_budget as usize),
            quiet,
        );
        if cols > rw + 4 {
            self.screen.put_str(cols - rw - 2, y, rw, right_hints, quiet);
        }
    }

    fn draw_inspector_modal(&mut self, theme: &Theme) {
        let w = (self.screen.cols * 3 / 5).clamp(38, 66).min(self.screen.cols.saturating_sub(4));
        let rows_meta: Vec<(String, String)> = self
            .docs
            .get(self.active)
            .map(|d| d.meta.clone())
            .unwrap_or_default();
        let h = (rows_meta.len() as u16 + 6).clamp(9, self.screen.rows.saturating_sub(4));
        let x = (self.screen.cols.saturating_sub(w)) / 2;
        let y = (self.screen.rows.saturating_sub(h)) / 2;
        let box_r = Rect::new(x, y, w, h);

        let fill = Style::plain().fg(theme.fg).bg(theme.surface);
        let border = Style::plain().fg(theme.border).bg(theme.surface);
        self.screen.draw_box(box_r, "Inspector", border, fill);

        let inner_w = w.saturating_sub(6);
        for (idx, (k, v)) in rows_meta.iter().take(h.saturating_sub(5) as usize).enumerate() {
            let ly = y + 2 + idx as u16;
            let kw = 14u16.min(inner_w / 2);
            self.screen.put_str(
                x + 3,
                ly,
                kw,
                &truncate_cols(k, kw as usize),
                Style::plain().fg(theme.muted).bg(theme.surface),
            );
            let vw = inner_w.saturating_sub(kw + 2);
            self.screen.put_str(
                x + 3 + kw + 2,
                ly,
                vw,
                &truncate_cols(v, vw as usize),
                fill,
            );
        }
        let footer = format!(
            "KGP {} · {:.1} MB · {}×{}px",
            if self.caps.kitty_graphics { "on" } else { "fallback" },
            self.kgp.used_bytes() as f64 / (1024.0 * 1024.0),
            self.caps.cell_w_px,
            self.caps.cell_h_px
        );
        self.screen.put_str(
            x + 3,
            y + h - 2,
            inner_w,
            &truncate_cols(&footer, inner_w as usize),
            Style::plain().fg(theme.muted).bg(theme.surface).dim(),
        );
    }

    fn draw_help_modal(&mut self, theme: &Theme) {
        let pairs = [
            ("j / k / Wheel", "Scroll (accelerated) or pan when zoomed"),
            ("d / u  Space / b", "Half-page / full-page scroll"),
            ("[ / ]  { / }", "Prev/next page or sheet · prev/next tab"),
            ("+ / - / 0 / z", "Zoom in/out · Fit · toggle 2×"),
            ("w / r / m", "Cycle compare · rotate 90° / raw · colormap"),
            ("s / Tab / 1–9", "Toggle sidebar · focus · switch tab"),
            ("/  n / N  :", "Search (or SQLite SELECT) · jump line/page"),
            ("i / v / y", "Inspector · select lines · copy ref (OSC 52)"),
            ("c / C", "Stage / submit callout note to agent pane"),
            ("g / G / Ctrl-R", "Top · follow tail · reload"),
            ("o / x / q", "Open externally · close tab · quit"),
        ];
        let w = 66u16.min(self.screen.cols.saturating_sub(4));
        let h = (pairs.len() as u16 + 4).min(self.screen.rows.saturating_sub(2));
        let x = (self.screen.cols.saturating_sub(w)) / 2;
        let y = (self.screen.rows.saturating_sub(h)) / 2;
        let fill = Style::plain().fg(theme.fg).bg(theme.surface);
        let border = Style::plain().fg(theme.border).bg(theme.surface);
        self.screen.draw_box(Rect::new(x, y, w, h), "Shortcuts", border, fill);
        let kw = 19u16;
        let vw = w.saturating_sub(kw + 6);
        for (i, (k, desc)) in pairs.iter().take(h.saturating_sub(3) as usize).enumerate() {
            let ly = y + 2 + i as u16;
            self.screen.put_str(x + 3, ly, kw, k, Style::plain().fg(theme.accent).bg(theme.surface));
            self.screen.put_str(x + 3 + kw + 1, ly, vw, &truncate_cols(desc, vw as usize), fill);
        }
    }
}

pub fn parse_path_with_lines(raw: &str) -> (PathBuf, Option<(usize, Option<usize>)>) {
    // Only split `:L1[-L2]` if the full raw string does not already exist on disk
    if Path::new(raw).exists() {
        return (PathBuf::from(raw), None);
    }
    if let Some((prefix, tail)) = raw.rsplit_once(':') {
        let clean = tail.trim_start_matches('L');
        if let Some((a, b)) = clean.split_once('-') {
            if let (Ok(s), Ok(e)) = (
                a.trim_start_matches('L').parse::<usize>(),
                b.trim_start_matches('L').parse::<usize>(),
            ) {
                return (PathBuf::from(prefix), Some((s, Some(e))));
            }
        } else if let Ok(s) = clean.parse::<usize>() {
            return (PathBuf::from(prefix), Some((s, None)));
        }
    }
    (PathBuf::from(raw), None)
}

fn skip_chars(s: &str, n: usize) -> &str {
    if n == 0 {
        return s;
    }
    match s.char_indices().nth(n) {
        Some((byte_idx, _)) => &s[byte_idx..],
        None => "",
    }
}

#[allow(clippy::too_many_arguments)]
fn place_visual(
    caps: &TermCaps,
    screen: &mut Screen,
    kgp: &mut KgpCache,
    r: Rect,
    img: &RgbaImage,
    raw_png: Option<&[u8]>,
    content_key: u64,
    placement_id: u32,
    zoom: f32,
    pan_x: f32,
    pan_y: f32,
    kgp_out: &mut Vec<u8>,
    desired_direct: &mut Vec<DirectPlacement>,
) {
    if r.w == 0 || r.h == 0 || img.width == 0 || img.height == 0 {
        return;
    }
    if !caps.kitty_graphics {
        screen.put_halfblock_image(r, &img.pixels, img.width, img.height);
        return;
    }

    let cw = caps.cell_w_px.max(1) as f32;
    let ch = caps.cell_h_px.max(1) as f32;
    // macOS Preview-style breathing margin at fit zoom; edge-to-edge when zoomed in
    let (pad_x, pad_y) = if zoom <= 1.01 {
        (if r.w >= 28 { 2u16 } else { 0 }, if r.h >= 12 { 1u16 } else { 0 })
    } else {
        (0, 0)
    };
    let inner_w = r.w.saturating_sub(pad_x * 2).max(1);
    let inner_h = r.h.saturating_sub(pad_y * 2).max(1);
    let avail_px_w = (inner_w as f32) * cw;
    let avail_px_h = (inner_h as f32) * ch;

    let img_aspect = img.width as f32 / img.height as f32;
    let vp_aspect = avail_px_w / avail_px_h;
    let (draw_px_w, draw_px_h) = if zoom > 1.01 {
        (avail_px_w, avail_px_h)
    } else if img_aspect > vp_aspect {
        (avail_px_w, avail_px_w / img_aspect)
    } else {
        (avail_px_h * img_aspect, avail_px_h)
    };
    let draw_cols = ((draw_px_w / cw).round() as u16).clamp(1, inner_w);
    let draw_rows = ((draw_px_h / ch).round() as u16).clamp(1, inner_h);
    let off_col = r.x + (r.w.saturating_sub(draw_cols)) / 2;
    let off_row = r.y + (r.h.saturating_sub(draw_rows)) / 2;

    let (src_x, src_y, src_w, src_h) = if zoom <= 1.01 {
        (0, 0, img.width, img.height)
    } else {
        let sw = ((img.width as f32 / zoom).round() as u32).clamp(1, img.width);
        let sh = ((img.height as f32 / zoom).round() as u32).clamp(1, img.height);
        let max_x = img.width.saturating_sub(sw);
        let max_y = img.height.saturating_sub(sh);
        let sx = ((pan_x * img.width as f32) - (sw as f32 * 0.5))
            .round()
            .clamp(0.0, max_x as f32) as u32;
        let sy = ((pan_y * img.height as f32) - (sh as f32 * 0.5))
            .round()
            .clamp(0.0, max_y as f32) as u32;
        (sx, sy, sw, sh)
    };

    let image_id = if let Some(png) = raw_png {
        kgp.ensure_png_direct(kgp_out, content_key, png, img.width, img.height)
    } else {
        kgp.ensure_rgba_direct(kgp_out, content_key, &img.pixels, img.width, img.height)
    };

    desired_direct.push(DirectPlacement {
        image_id,
        placement_id,
        row: off_row,
        col: off_col,
        cols: draw_cols,
        rows: draw_rows,
        src_x,
        src_y,
        src_w,
        src_h,
        z: BELOW_BG_Z,
    });
}

#[allow(clippy::too_many_arguments)]
fn place_wipe_compare(
    caps: &TermCaps,
    screen: &mut Screen,
    kgp: &mut KgpCache,
    r: Rect,
    a: &RgbaImage,
    key_a: u64,
    b: &RgbaImage,
    key_b: u64,
    wipe_pct: f32,
    theme: &Theme,
    kgp_out: &mut Vec<u8>,
    desired_direct: &mut Vec<DirectPlacement>,
) {
    if !caps.kitty_graphics {
        screen.put_halfblock_image(r, &a.pixels, a.width, a.height);
        return;
    }
    let cw = caps.cell_w_px.max(1) as f32;
    let ch = caps.cell_h_px.max(1) as f32;
    let pad_x = if r.w >= 28 { 2u16 } else { 0 };
    let pad_y = if r.h >= 12 { 1u16 } else { 0 };
    let inner_w = r.w.saturating_sub(pad_x * 2).max(2);
    let inner_h = r.h.saturating_sub(pad_y * 2).max(1);
    let avail_px_w = (inner_w as f32) * cw;
    let avail_px_h = (inner_h as f32) * ch;
    let aspect = a.width as f32 / a.height.max(1) as f32;
    let (dw, dh) = if aspect > avail_px_w / avail_px_h {
        (avail_px_w, avail_px_w / aspect)
    } else {
        (avail_px_h * aspect, avail_px_h)
    };
    let total_cols = ((dw / cw).round() as u16).clamp(2, inner_w);
    let total_rows = ((dh / ch).round() as u16).clamp(1, inner_h);
    let ox = r.x + (r.w - total_cols) / 2;
    let oy = r.y + (r.h - total_rows) / 2;

    let split_cols = ((total_cols as f32 * wipe_pct).round() as u16).clamp(1, total_cols - 1);
    let right_cols = total_cols - split_cols;
    let frac = split_cols as f32 / total_cols as f32;

    let id_a = kgp.ensure_rgba_direct(kgp_out, key_a, &a.pixels, a.width, a.height);
    let id_b = kgp.ensure_rgba_direct(kgp_out, key_b, &b.pixels, b.width, b.height);

    let aw = ((a.width as f32 * frac).round() as u32).clamp(1, a.width);
    let bx = ((b.width as f32 * frac).round() as u32).min(b.width.saturating_sub(1));
    let bw = b.width.saturating_sub(bx).max(1);

    desired_direct.push(DirectPlacement {
        image_id: id_a,
        placement_id: 1,
        row: oy,
        col: ox,
        cols: split_cols,
        rows: total_rows,
        src_x: 0,
        src_y: 0,
        src_w: aw,
        src_h: a.height,
        z: BELOW_BG_Z,
    });
    desired_direct.push(DirectPlacement {
        image_id: id_b,
        placement_id: 2,
        row: oy,
        col: ox + split_cols,
        cols: right_cols,
        rows: total_rows,
        src_x: bx,
        src_y: 0,
        src_w: bw,
        src_h: b.height,
        z: BELOW_BG_Z,
    });

    for y in oy..(oy + total_rows) {
        let glyph = if y == oy + total_rows / 2 { "◆" } else { "│" };
        screen.put_str(ox + split_cols, y, 1, glyph, Style::plain().fg(theme.accent));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_scroll_accel_precision_burst_guard_and_ramp() {
        let mut acc = MacOSScrollAccel::new();
        let t0 = Instant::now();

        // 1. First tick is always exact 1-line precision
        assert_eq!(acc.tick(1, t0), 1);

        // 2. Ghostty sub-6ms multi-tick burst (~3ms apart) is dampened (never 9 lines!)
        let b1 = acc.tick(1, t0 + Duration::from_millis(3));
        let b2 = acc.tick(1, t0 + Duration::from_millis(5));
        assert!(b1 + b2 <= 1, "Ghostty 4ms burst should dampen, got {}", b1 + b2);

        // 3. Sustained fast streak (~18ms apart) accelerates smoothly up toward cap (<= 6)
        let mut t = t0 + Duration::from_millis(30);
        let mut max_step = 0isize;
        for _ in 0..8 {
            t += Duration::from_millis(18);
            let s = acc.tick(1, t);
            max_step = max_step.max(s);
            assert!((1..=6).contains(&s), "step out of tuned bounds: {s}");
        }
        assert!(max_step >= 3, "rapid streak should accelerate, max={max_step}");

        // 4. Instant reset on direction flip
        let rev = acc.tick(-1, t + Duration::from_millis(12));
        assert_eq!(rev, -1);

        // 5. Pause > 150ms resets back to 1-line precision
        let after_pause = acc.tick(-1, t + Duration::from_millis(240));
        assert_eq!(after_pause, -1);
    }
}
