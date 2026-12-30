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

/// `--print` probes the AMD GPU stack and the binary exits with an error on
/// hosts without amdgpu by design, so the snapshot test only runs where a GPU
/// exists; CI runners and other driver-less machines skip it.
fn amdgpu_present() -> bool {
    let Ok(cards) = std::fs::read_dir("/sys/class/drm") else {
        return false;
    };
    cards
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("device/vendor")).ok())
        .any(|vendor| vendor.trim() == "0x1002")
}

#[test]
fn unknown_options_exit_with_the_usage_code() {
    let output = halotop()
        .arg("--bogus")
        .output()
        .expect("failed to run halotop --bogus");
    assert_eq!(output.status.code(), Some(3));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unknown option"));
    assert!(
        stderr.contains("-h"),
        "usage errors must point at -h for the command list"
    );
}

#[test]
fn missing_amd_gpu_exits_with_the_hardware_code() {
    if amdgpu_present() {
        eprintln!("skipping: AMD GPU present, the hardware-missing path is unreachable here");
        return;
    }
    let output = halotop()
        .arg("--print")
        .output()
        .expect("failed to run halotop --print");
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no AMD GPU"));
}

#[test]
fn readme_changelog_and_skill_track_the_cargo_version() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let cargo = std::fs::read_to_string(manifest.join("Cargo.toml")).expect("Cargo.toml");
    let version = cargo
        .lines()
        .find(|line| line.starts_with("version = "))
        .and_then(|line| line.split('"').nth(1))
        .expect("version line")
        .to_string();
    let readme = std::fs::read_to_string(manifest.join("README.md")).expect("README.md");
    let skill =
        std::fs::read_to_string(manifest.join("skills/halotop/SKILL.md")).expect("SKILL.md");
    let changelog = std::fs::read_to_string(manifest.join("CHANGELOG.md")).expect("CHANGELOG.md");
    assert!(
        readme.contains(&format!("releases/download/v{version}/halotop")),
        "README install one-liner must point at v{version}"
    );
    assert!(
        skill.contains(&format!("releases/download/v{version}/halotop")),
        "skill install URL must point at v{version}"
    );
    assert!(
        changelog.contains(&format!("## [{version}]")),
        "CHANGELOG must carry a [{version}] section"
    );
}

#[test]
fn print_json_is_machine_readable_and_schema_pinned() {
    if !amdgpu_present() {
        eprintln!("skipping: no AMD GPU (vendor 0x1002) on this host");
        return;
    }
    let output = halotop()
        .arg("--print")
        .arg("--json")
        .output()
        .expect("failed to run halotop --print --json");
    assert!(output.status.success());
    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("stdout must be pure JSON");
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["tool"], env!("CARGO_PKG_NAME"));
    assert!(value["mem"]["used_bytes"].is_u64(), "bytes stay integers");
    assert!(value["cpu"]["load1"].is_number());
    assert!(value["procs_top"].is_number());
    let procs = value["processes"].as_array().expect("processes array");
    assert!(!procs.is_empty());
    for proc in procs {
        assert!(proc["pid"].is_number());
        assert!(proc["rss_bytes"].is_u64(), "byte fields stay integers");
        assert!(
            proc.get("detail").is_none(),
            "detail only appears with --detail"
        );
    }
}

#[test]
fn print_emits_a_compact_snapshot() {
    if !amdgpu_present() {
        eprintln!("skipping: no AMD GPU (vendor 0x1002) on this host");
        return;
    }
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
