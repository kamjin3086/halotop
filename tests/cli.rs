use std::process::Command;

fn halotop() -> Command {
    Command::new(env!("CARGO_BIN_EXE_halotop"))
}

#[test]
fn version_reports_package_name_and_version() {
    let output = halotop()
        .arg("--version")
        .output()
        .expect("failed to run halotop --version");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        format!("{} {}\n", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"))
    );
    assert!(output.stderr.is_empty());
}

#[test]
fn help_describes_the_halotop_command() {
    let output = halotop()
        .arg("--help")
        .output()
        .expect("failed to run halotop --help");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.starts_with(&format!(
        "{} {}\n",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION")
    )));
    assert!(stdout.contains(&format!("Usage: {} [OPTIONS]", env!("CARGO_PKG_NAME"))));
    assert!(stdout.contains("--version"));
    assert!(stdout.contains("--print"));
    assert!(output.stderr.is_empty());
}

#[test]
fn unknown_options_fail_without_initializing_the_tui() {
    let output = halotop()
        .arg("--not-an-option")
        .output()
        .expect("failed to run halotop with an invalid option");

    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown option: --not-an-option"));
}

#[test]
fn print_emits_a_compact_snapshot() {
    let output = halotop()
        .arg("--print")
        .output()
        .expect("failed to run halotop --print");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.starts_with(&format!(
        "{} {}",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION")
    )));
    for needle in ["cpu:", "mem:", "swap:", "procs top"] {
        assert!(stdout.contains(needle), "missing {needle}: {stdout}");
    }
}
