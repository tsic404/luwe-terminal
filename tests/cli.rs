use std::process::{Command, Stdio};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_luwe-terminal")
}

#[test]
fn version_and_help_exercise_the_entry_point() {
    let version = Command::new(binary())
        .arg("--version")
        .output()
        .expect("run --version");
    assert!(version.status.success());
    assert!(String::from_utf8_lossy(&version.stdout).contains("luwe-terminal"));

    let help = Command::new(binary())
        .arg("--help")
        .output()
        .expect("run --help");
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(text.contains("headless"));
    assert!(text.contains("GTK 4"));
}

#[test]
fn headless_runs_a_command_in_a_pty_and_returns_its_exit_code() {
    let output = Command::new(binary())
        .args([
            "headless",
            "--",
            "/bin/sh",
            "-c",
            "printf headless-ok; exit 7",
        ])
        .stdin(Stdio::null())
        .output()
        .expect("run headless");
    assert_eq!(output.status.code(), Some(7));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("headless-ok"), "stdout was: {stdout:?}");
}
