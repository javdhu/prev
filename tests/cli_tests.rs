use std::process::Command;

fn prev_bin() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_prev"));
    // Isolate from ambient multiplexer env vars so CLI tests are deterministic.
    for var in [
        "TMUX",
        "ZELLIJ",
        "ZELLIJ_SESSION_NAME",
        "KITTY_WINDOW_ID",
        "WEZTERM_PANE",
        "REX_BLOCK",
        "REX_SOCKET",
        "PREV_MUX",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

#[test]
fn cli_version_and_help_succeed() {
    let ver = prev_bin().arg("--version").output().expect("run prev --version");
    assert!(ver.status.success());
    let stdout = String::from_utf8_lossy(&ver.stdout);
    assert!(stdout.starts_with("prev "), "unexpected version output: {stdout}");

    let help = prev_bin().arg("--help").output().expect("run prev --help");
    assert!(help.status.success());
    let stderr = String::from_utf8_lossy(&help.stderr);
    assert!(stderr.contains("Usage:") && stderr.contains("--mux"), "unexpected help: {stderr}");
}

#[test]
fn cli_rejects_unknown_mux_and_missing_mux_subcommands() {
    let bad_mux = prev_bin()
        .args(["--mux", "not_a_real_mux", "status"])
        .output()
        .expect("run prev with bad mux");
    assert!(!bad_mux.status.success());

    let no_mux_status = prev_bin()
        .args(["--mux", "none", "status"])
        .output()
        .expect("run prev status outside mux");
    assert!(!no_mux_status.status.success());
    let err = String::from_utf8_lossy(&no_mux_status.stderr);
    assert!(err.contains("multiplexer"), "expected multiplexer error, got: {err}");

    let no_mux_close = prev_bin()
        .args(["--mux", "none", "close"])
        .output()
        .expect("run prev close outside mux");
    assert!(!no_mux_close.status.success());
}

#[test]
fn cli_missing_file_returns_nonzero() {
    let missing = "/nonexistent/prev_test_missing_file_999.txt";
    let out = prev_bin()
        .args(["--mux", "none", "--here", missing])
        .output()
        .expect("run prev on missing file");
    assert!(!out.status.success(), "expected non-zero exit for missing file");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("prev:") && stderr.contains(missing) && stderr.to_ascii_lowercase().contains("no such file"),
        "expected meaningful missing-file diagnostic on stderr, got: {stderr:?}"
    );
}
