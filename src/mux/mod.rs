use crate::parsers::json::{self, Json};
use crate::sys::posix;
use crate::term::kgp::fnv1a_64;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MuxKind {
    Rex,
    Tmux,
    Zellij,
    Kitty,
    WezTerm,
}

impl MuxKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MuxKind::Rex => "rex",
            MuxKind::Tmux => "tmux",
            MuxKind::Zellij => "zellij",
            MuxKind::Kitty => "kitty",
            MuxKind::WezTerm => "wezterm",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            MuxKind::Rex => "Rex",
            MuxKind::Tmux => "tmux",
            MuxKind::Zellij => "Zellij",
            MuxKind::Kitty => "Kitty",
            MuxKind::WezTerm => "WezTerm",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "rex" => Some(MuxKind::Rex),
            "tmux" => Some(MuxKind::Tmux),
            "zellij" => Some(MuxKind::Zellij),
            "kitty" => Some(MuxKind::Kitty),
            "wezterm" => Some(MuxKind::WezTerm),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MuxPreference {
    #[default]
    Auto,
    None,
    Force(MuxKind),
}

impl MuxPreference {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Ok(MuxPreference::Auto),
            "none" | "off" | "inline" => Ok(MuxPreference::None),
            other => MuxKind::parse(other)
                .map(MuxPreference::Force)
                .ok_or_else(|| {
                    format!(
                        "unknown --mux value '{other}' (expected: auto, rex, tmux, zellij, kitty, wezterm, none)"
                    )
                }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MuxContext {
    pub kind: MuxKind,
    pub pane_id: String,
    pub window_id: String,
    pub session_id: String,
    pub listen_on: String,
}

/// Detect the active terminal multiplexer context according to user preference.
pub fn detect_context(pref: MuxPreference) -> Option<MuxContext> {
    match pref {
        MuxPreference::None => None,
        MuxPreference::Force(MuxKind::Rex) => detect_rex(),
        MuxPreference::Force(MuxKind::Tmux) => detect_tmux(),
        MuxPreference::Force(MuxKind::Zellij) => detect_zellij(),
        MuxPreference::Force(MuxKind::Kitty) => detect_kitty(true),
        MuxPreference::Force(MuxKind::WezTerm) => detect_wezterm(),
        MuxPreference::Auto => detect_rex()
            .or_else(detect_tmux)
            .or_else(detect_zellij)
            .or_else(|| detect_kitty(false))
            .or_else(detect_wezterm),
    }
}

/// Infer the active multiplexer kind from environment variables alone (fast, no subprocesses).
pub fn infer_kind_from_env() -> Option<MuxKind> {
    if non_empty_env("REX_BLOCK").is_some() {
        Some(MuxKind::Rex)
    } else if non_empty_env("TMUX").is_some() && non_empty_env("TMUX_PANE").is_some() {
        Some(MuxKind::Tmux)
    } else if non_empty_env("ZELLIJ").is_some() || non_empty_env("ZELLIJ_SESSION_NAME").is_some() {
        Some(MuxKind::Zellij)
    } else if non_empty_env("KITTY_WINDOW_ID").is_some() {
        Some(MuxKind::Kitty)
    } else if non_empty_env("WEZTERM_PANE").is_some() {
        Some(MuxKind::WezTerm)
    } else {
        None
    }
}

/// Current pane ID of the running viewer process (reported in `ping`/`status` RPCs so `--new`
/// can stack another pane directly below the existing Preview pane).
pub fn current_pane_id(kind: Option<MuxKind>) -> String {
    match kind.or_else(infer_kind_from_env) {
        Some(MuxKind::Rex) => non_empty_env("REX_BLOCK").unwrap_or_default(),
        Some(MuxKind::Tmux) => non_empty_env("TMUX_PANE").unwrap_or_default(),
        Some(MuxKind::Zellij) => non_empty_env("ZELLIJ_PANE_ID").unwrap_or_default(),
        Some(MuxKind::Kitty) => non_empty_env("KITTY_WINDOW_ID").unwrap_or_default(),
        Some(MuxKind::WezTerm) => non_empty_env("WEZTERM_PANE").unwrap_or_default(),
        None => String::new(),
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.is_empty())
}

fn detect_rex() -> Option<MuxContext> {
    let block_id = non_empty_env("REX_BLOCK")?;
    let inspect = Command::new("rex")
        .args(["block", "inspect", &block_id, "--json"])
        .output()
        .ok()?;
    if !inspect.status.success() {
        return None;
    }
    let j = json::parse(&String::from_utf8_lossy(&inspect.stdout)).ok()?;
    let window_id = j
        .get("block")
        .and_then(|b| b.get("window_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let who = Command::new("rex")
        .args(["whoami", "--json"])
        .output()
        .ok()
        .and_then(|o| {
            if o.status.success() {
                json::parse(&String::from_utf8_lossy(&o.stdout)).ok()
            } else {
                None
            }
        });
    let session_id = who
        .as_ref()
        .and_then(|w| w.get("session_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    if window_id.is_empty() && session_id.is_empty() {
        return None;
    }
    Some(MuxContext {
        kind: MuxKind::Rex,
        pane_id: block_id,
        window_id,
        session_id,
        listen_on: String::new(),
    })
}

fn detect_tmux() -> Option<MuxContext> {
    let _tmux = non_empty_env("TMUX")?;
    let pane_id = non_empty_env("TMUX_PANE")?;
    let out = Command::new("tmux")
        .args([
            "display-message",
            "-p",
            "-t",
            &pane_id,
            "#{window_id}\t#{session_id}",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout);
    let trimmed = line.trim();
    let (window_id, session_id) = trimmed
        .split_once('\t')
        .map(|(w, s)| (w.to_string(), s.to_string()))
        .unwrap_or_else(|| (trimmed.to_string(), String::new()));
    Some(MuxContext {
        kind: MuxKind::Tmux,
        pane_id,
        window_id,
        session_id,
        listen_on: String::new(),
    })
}

fn detect_zellij() -> Option<MuxContext> {
    let session_id = non_empty_env("ZELLIJ_SESSION_NAME")
        .or_else(|| non_empty_env("ZELLIJ"))?;
    // Verify zellij CLI is present on PATH
    let ok = Command::new("zellij")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        return None;
    }
    let pane_id = non_empty_env("ZELLIJ_PANE_ID")
        .unwrap_or_else(|| format!("zellij:{session_id}"));
    Some(MuxContext {
        kind: MuxKind::Zellij,
        pane_id,
        window_id: session_id.clone(),
        session_id,
        listen_on: String::new(),
    })
}

fn kitty_rc_program() -> Option<&'static str> {
    ["kitten", "kitty"].into_iter().find(|&bin| Command::new(bin)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())).map(|v| v as _)
}

fn kitty_rc_command(bin: &str, listen_on: &str) -> Command {
    let mut cmd = Command::new(bin);
    cmd.arg("@");
    if !listen_on.is_empty() {
        cmd.args(["--to", listen_on]);
    }
    cmd
}

fn detect_kitty(forced: bool) -> Option<MuxContext> {
    let pane_id = non_empty_env("KITTY_WINDOW_ID")?;
    let listen_on = non_empty_env("KITTY_LISTEN_ON").unwrap_or_default();
    let bin = kitty_rc_program()?;

    if !forced {
        // Probe remote control so Kitty users without `allow_remote_control` gracefully
        // fall back to inline `--here` instead of failing on spawn.
        let probe = kitty_rc_command(bin, &listen_on)
            .arg("ls")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !probe {
            return None;
        }
    }

    Some(MuxContext {
        kind: MuxKind::Kitty,
        pane_id: pane_id.clone(),
        window_id: non_empty_env("KITTY_PID").unwrap_or_else(|| format!("kitty:{pane_id}")),
        session_id: non_empty_env("KITTY_PID").unwrap_or_default(),
        listen_on,
    })
}

fn detect_wezterm() -> Option<MuxContext> {
    let pane_id = non_empty_env("WEZTERM_PANE")?;
    let list = Command::new("wezterm")
        .args(["cli", "list", "--format", "json"])
        .output()
        .ok()?;
    if !list.status.success() {
        return None;
    }
    let mut window_id = String::new();
    let mut session_id = String::new();
    if let Ok(arr) = json::parse(&String::from_utf8_lossy(&list.stdout))
        && let Some(items) = arr.as_arr()
    {
        for item in items {
            let pid = item
                .get("pane_id")
                .and_then(|v| v.as_u64())
                .map(|n| n.to_string())
                .unwrap_or_default();
            if pid == pane_id {
                if let Some(tab) = item.get("tab_id").and_then(|v| v.as_u64()) {
                    window_id = format!("tab:{tab}");
                }
                if let Some(win) = item.get("window_id").and_then(|v| v.as_u64()) {
                    session_id = format!("win:{win}");
                }
                break;
            }
        }
    }
    if window_id.is_empty() {
        window_id = format!("wezterm:{pane_id}");
    }
    Some(MuxContext {
        kind: MuxKind::WezTerm,
        pane_id,
        window_id,
        session_id,
        listen_on: String::new(),
    })
}

/// Always <= 36 bytes (`/tmp/prev-<uid>/<12hex>.sock`), safely under macOS's 104-byte sun_path cap.
pub fn socket_path(scope_key: &str) -> PathBuf {
    let uid = posix::current_uid();
    let hash = fnv1a_64(scope_key.as_bytes());
    let hex = format!("{:012x}", hash & 0xFFFF_FFFF_FFFF);
    PathBuf::from(format!("/tmp/prev-{uid}/{hex}.sock"))
}

pub fn bind_socket(path: &Path) -> Result<UnixListener, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        let _ = posix::set_mode(parent, 0o700);
    }
    if path.exists() {
        // Check if already alive
        if UnixStream::connect(path).is_ok() {
            return Err("viewer socket already active".into());
        }
        let _ = std::fs::remove_file(path);
    }
    let listener =
        UnixListener::bind(path).map_err(|e| format!("bind {}: {e}", path.display()))?;
    let _ = posix::set_mode(path, 0o600);
    Ok(listener)
}

pub fn send_rpc(sock: &Path, req: &Json) -> Result<Json, String> {
    let mut stream =
        UnixStream::connect(sock).map_err(|e| format!("connect {}: {e}", sock.display()))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let line = format!("{}\n", req.to_compact());
    stream
        .write_all(line.as_bytes())
        .map_err(|e| format!("write rpc: {e}"))?;
    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    reader
        .read_line(&mut reply)
        .map_err(|e| format!("read rpc: {e}"))?;
    json::parse(reply.trim())
}

fn serve_args(exe: &str, sock: &Path, origin: &str, kind: MuxKind) -> Vec<String> {
    vec![
        exe.to_string(),
        "--serve".into(),
        "--sock".into(),
        sock.to_string_lossy().into_owned(),
        "--origin".into(),
        origin.to_string(),
        "--mux".into(),
        kind.as_str().into(),
    ]
}

/// Spawn a new Preview split or floating pane anchored to `anchor` in direction `split`
/// (`right` or `below`), hosting `prev --serve`.
pub fn spawn_viewer_pane_at(
    ctx: &MuxContext,
    sock: &Path,
    float_mode: bool,
    ratio: u8,
    focus: bool,
    anchor: &str,
    split: &str,
) -> Result<String, String> {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "prev".to_string());
    let ratio = ratio.clamp(15, 85);
    let argv = serve_args(&exe, sock, &ctx.pane_id, ctx.kind);

    match ctx.kind {
        MuxKind::Rex => spawn_rex(ctx, &argv, float_mode, ratio, focus, anchor, split),
        MuxKind::Tmux => spawn_tmux(&argv, float_mode, ratio, focus, anchor, split),
        MuxKind::Zellij => spawn_zellij(&argv, float_mode, focus, split),
        MuxKind::Kitty => spawn_kitty(ctx, &argv, float_mode, focus, split),
        MuxKind::WezTerm => spawn_wezterm(ctx, &argv, ratio, focus, anchor, split),
    }
}

fn spawn_rex(
    ctx: &MuxContext,
    argv: &[String],
    float_mode: bool,
    ratio: u8,
    focus: bool,
    anchor: &str,
    split: &str,
) -> Result<String, String> {
    if float_mode {
        if ctx.session_id.is_empty() {
            return Err("missing Rex session_id for --float".into());
        }
        let cmd_arr = Json::Arr(argv.iter().cloned().map(Json::Str).collect());
        let mut payload_pairs = vec![
            ("session_id", Json::Str(ctx.session_id.clone())),
            (
                "bounds",
                Json::Arr(vec![
                    Json::Num(0.08),
                    Json::Num(0.06),
                    Json::Num(0.84),
                    Json::Num(0.88),
                ]),
            ),
            ("focus", Json::Bool(true)),
            (
                "layout",
                Json::obj(vec![(
                    "block",
                    Json::obj(vec![
                        ("flavor", Json::Str("com.superlogical.terminal.shell".into())),
                        ("label", Json::Str("Preview".into())),
                        ("options", Json::obj(vec![("command", cmd_arr)])),
                    ]),
                )]),
            ),
        ];
        if !ctx.window_id.is_empty() {
            payload_pairs.push(("window_id", Json::Str(ctx.window_id.clone())));
        }
        let args_json = Json::obj(payload_pairs).to_compact();
        let out = Command::new("rex")
            .args([
                "api",
                "call",
                "-s",
                &ctx.session_id,
                "session.new_layer",
                &args_json,
            ])
            .output()
            .map_err(|e| format!("rex api call new_layer failed: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "rex new_layer failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let ratio_s = ratio.to_string();
        let focus_flag = if focus { "--focus=true" } else { "--focus=false" };
        let split_flag = format!("--split={split}");
        let mut cmd = Command::new("rex");
        cmd.args([
            "split",
            "-b",
            anchor,
            &split_flag,
            "--ratio",
            &ratio_s,
            "--label",
            "Preview",
            focus_flag,
            "--json",
            "--",
        ]);
        cmd.args(argv);
        let out = cmd
            .output()
            .map_err(|e| format!("rex split failed: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "rex split failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }
}

fn spawn_tmux(
    argv: &[String],
    float_mode: bool,
    ratio: u8,
    focus: bool,
    anchor: &str,
    split: &str,
) -> Result<String, String> {
    if float_mode {
        // `tmux display-popup` blocks until the popup exits, so spawn it detached and let
        // `wait_for_socket` synchronize on the viewer binding its IPC socket.
        let mut cmd = Command::new("tmux");
        cmd.args([
            "display-popup",
            "-t",
            anchor,
            "-T",
            " Preview ",
            "-w",
            "84%",
            "-h",
            "88%",
            "-E",
        ]);
        cmd.args(argv);
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        cmd.spawn()
            .map_err(|e| format!("tmux display-popup failed: {e}"))?;
        return Ok("tmux-popup".into());
    }

    let dir_flag = if split == "below" { "-v" } else { "-h" };
    let size_arg = format!("{ratio}%");
    let mut cmd = Command::new("tmux");
    cmd.args(["split-window", dir_flag, "-t", anchor, "-l", &size_arg]);
    if !focus {
        cmd.arg("-d");
    }
    cmd.args(["-P", "-F", "#{pane_id}"]);
    cmd.args(argv);

    let out = cmd
        .output()
        .map_err(|e| format!("tmux split-window failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "tmux split-window failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let new_pane = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !new_pane.is_empty() {
        let _ = Command::new("tmux")
            .args(["select-pane", "-t", &new_pane, "-T", "Preview"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(new_pane)
}

fn spawn_zellij(
    argv: &[String],
    float_mode: bool,
    focus: bool,
    split: &str,
) -> Result<String, String> {
    let mut cmd = Command::new("zellij");
    cmd.args(["run", "--close-on-exit", "--name", "Preview"]);
    if float_mode {
        cmd.arg("--floating");
    } else {
        let dir = if split == "below" { "down" } else { "right" };
        cmd.args(["--direction", dir]);
    }
    cmd.arg("--");
    cmd.args(argv);

    let out = cmd
        .output()
        .map_err(|e| format!("zellij run failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "zellij run failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    if !focus && !float_mode {
        let back = if split == "below" { "up" } else { "left" };
        let _ = Command::new("zellij")
            .args(["action", "move-focus", back])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn spawn_kitty(
    ctx: &MuxContext,
    argv: &[String],
    float_mode: bool,
    focus: bool,
    split: &str,
) -> Result<String, String> {
    let bin = kitty_rc_program().ok_or("kitty / kitten CLI not found on PATH")?;
    let run_launch = |location: Option<&str>| -> Result<std::process::Output, String> {
        let mut cmd = kitty_rc_command(bin, &ctx.listen_on);
        cmd.arg("launch");
        if float_mode {
            cmd.args(["--type=overlay", "--title=Preview", "--cwd=current"]);
        } else {
            cmd.args(["--type=window", "--title=Preview", "--cwd=current"]);
            if let Some(loc) = location {
                cmd.arg(format!("--location={loc}"));
            }
            if !focus {
                cmd.arg("--keep-focus");
            }
        }
        cmd.arg("--");
        cmd.args(argv);
        cmd.output()
            .map_err(|e| format!("{bin} @ launch failed: {e}"))
    };

    let preferred_loc = if float_mode {
        None
    } else if split == "below" {
        Some("hsplit")
    } else {
        Some("vsplit")
    };

    let out = run_launch(preferred_loc)?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim().to_string());
    }

    // Kitty's `vsplit`/`hsplit` requires the `splits` layout; retry with `neighbor` for any layout.
    if !float_mode {
        let retry = run_launch(Some("neighbor"))?;
        if retry.status.success() {
            return Ok(String::from_utf8_lossy(&retry.stdout).trim().to_string());
        }
        let stderr = String::from_utf8_lossy(&retry.stderr).trim().to_string();
        if stderr.to_ascii_lowercase().contains("remote control") {
            return Err(
                "Kitty remote control is disabled (add `allow_remote_control yes` to kitty.conf, or pass --here)".into(),
            );
        }
        return Err(format!("kitty launch failed: {stderr}"));
    }

    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(format!("kitty launch failed: {stderr}"))
}

fn spawn_wezterm(
    ctx: &MuxContext,
    argv: &[String],
    ratio: u8,
    focus: bool,
    anchor: &str,
    split: &str,
) -> Result<String, String> {
    let dir_flag = if split == "below" {
        "--bottom"
    } else {
        "--right"
    };
    let ratio_s = ratio.to_string();
    let mut cmd = Command::new("wezterm");
    cmd.args([
        "cli",
        "split-pane",
        "--pane-id",
        anchor,
        dir_flag,
        "--percent",
        &ratio_s,
        "--",
    ]);
    cmd.args(argv);

    let out = cmd
        .output()
        .map_err(|e| format!("wezterm cli split-pane failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "wezterm cli split-pane failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let new_pane = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !focus && !ctx.pane_id.is_empty() {
        let _ = Command::new("wezterm")
            .args(["cli", "activate-pane", "--pane-id", &ctx.pane_id])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(new_pane)
}

pub fn wait_for_socket(sock: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if UnixStream::connect(sock).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    false
}

/// Send a callout note back to the originating agent pane. By default does NOT press Enter
/// so the user can review or append before submitting; `submit = true` presses Enter.
pub fn send_callout(
    kind: Option<MuxKind>,
    origin_pane: &str,
    text: &str,
    submit: bool,
) -> Result<(), String> {
    if origin_pane.is_empty() {
        return Err("no originating pane recorded".into());
    }
    let resolved = kind.or_else(infer_kind_from_env);
    match resolved {
        Some(MuxKind::Rex) => {
            let out = Command::new("rex")
                .args(["send", "-b", origin_pane, text])
                .output()
                .map_err(|e| format!("rex send failed: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            if submit {
                let _ = Command::new("rex")
                    .args(["send-key", "-b", origin_pane, "enter"])
                    .status();
            }
            Ok(())
        }
        Some(MuxKind::Tmux) => {
            let out = Command::new("tmux")
                .args(["send-keys", "-t", origin_pane, "-l", "--", text])
                .output()
                .map_err(|e| format!("tmux send-keys failed: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            if submit {
                let _ = Command::new("tmux")
                    .args(["send-keys", "-t", origin_pane, "Enter"])
                    .status();
            }
            Ok(())
        }
        Some(MuxKind::Kitty) => {
            let bin = kitty_rc_program().ok_or("kitty / kitten CLI not found")?;
            let listen_on = non_empty_env("KITTY_LISTEN_ON").unwrap_or_default();
            let payload = if submit {
                format!("{text}\r")
            } else {
                text.to_string()
            };
            let out = kitty_rc_command(bin, &listen_on)
                .args([
                    "send-text",
                    "--match",
                    &format!("id:{origin_pane}"),
                    "--",
                    &payload,
                ])
                .output()
                .map_err(|e| format!("{bin} @ send-text failed: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            Ok(())
        }
        Some(MuxKind::WezTerm) => {
            let payload = if submit {
                format!("{text}\r")
            } else {
                text.to_string()
            };
            let out = Command::new("wezterm")
                .args([
                    "cli",
                    "send-text",
                    "--pane-id",
                    origin_pane,
                    "--no-paste",
                    "--",
                    &payload,
                ])
                .output()
                .map_err(|e| format!("wezterm cli send-text failed: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            Ok(())
        }
        Some(MuxKind::Zellij) => {
            Err("Zellij does not support targeted pane send-keys; paste from clipboard".into())
        }
        None => Err("no multiplexer active; paste from clipboard".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_path_is_well_under_macos_104_byte_cap() {
        let p = socket_path("window:01a24316-ba7b-7bf2-af23-625e381981e6");
        let s = p.to_string_lossy();
        assert!(s.len() < 48, "socket path too long ({}): {s}", s.len());
        assert!(s.starts_with("/tmp/prev-"));
        assert!(s.ends_with(".sock"));
    }

    #[test]
    fn mux_preference_parses_all_backends() {
        assert_eq!(MuxPreference::parse("auto").unwrap(), MuxPreference::Auto);
        assert_eq!(MuxPreference::parse("none").unwrap(), MuxPreference::None);
        assert_eq!(
            MuxPreference::parse("tmux").unwrap(),
            MuxPreference::Force(MuxKind::Tmux)
        );
        assert_eq!(
            MuxPreference::parse("zellij").unwrap(),
            MuxPreference::Force(MuxKind::Zellij)
        );
        assert_eq!(
            MuxPreference::parse("kitty").unwrap(),
            MuxPreference::Force(MuxKind::Kitty)
        );
        assert_eq!(
            MuxPreference::parse("wezterm").unwrap(),
            MuxPreference::Force(MuxKind::WezTerm)
        );
        assert_eq!(
            MuxPreference::parse("rex").unwrap(),
            MuxPreference::Force(MuxKind::Rex)
        );
        assert!(MuxPreference::parse("screen").is_err());
    }

    #[test]
    fn serve_args_carry_mux_and_origin() {
        let args = serve_args(
            "/usr/local/bin/prev",
            Path::new("/tmp/prev-501/abc.sock"),
            "%12",
            MuxKind::Tmux,
        );
        assert_eq!(
            args,
            vec![
                "/usr/local/bin/prev",
                "--serve",
                "--sock",
                "/tmp/prev-501/abc.sock",
                "--origin",
                "%12",
                "--mux",
                "tmux",
            ]
        );
    }

    #[test]
    fn unix_socket_rpc_roundtrip() {
        let p = socket_path(&format!("unit-test-{}", std::process::id()));
        let listener = bind_socket(&p).unwrap();
        let p2 = p.clone();
        let h = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let req = json::parse(line.trim()).unwrap();
            assert_eq!(req.get("cmd").and_then(|v| v.as_str()), Some("ping"));
            stream.write_all(b"{\"ok\":true}\n").unwrap();
        });
        let resp = send_rpc(&p2, &Json::obj(vec![("cmd", Json::Str("ping".into()))])).unwrap();
        assert_eq!(resp.get("ok").and_then(|v| v.as_bool()), Some(true));
        h.join().unwrap();
        let _ = std::fs::remove_file(&p);
    }
}
