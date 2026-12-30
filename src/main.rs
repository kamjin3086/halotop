use std::io;
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

mod app;
mod config;
mod cpu;
mod disk;
mod gauge;
mod history;
mod kill;
mod memory;
mod proc_groups;
mod proc_view;
mod processes;
mod snapshot;
mod theme;
mod ui;

use app::{App, PickerKind};

type Tui = Terminal<CrosstermBackend<io::Stdout>>;

const TICK: Duration = Duration::from_secs(1);
const BACKEND_NO_DROP_ENV: &str = "AGT_NO_DROP";

struct SampleClock {
    last_sample: Instant,
}

impl SampleClock {
    fn new(now: Instant) -> Self {
        Self { last_sample: now }
    }

    fn poll_timeout(&self, now: Instant) -> Duration {
        TICK.saturating_sub(now.saturating_duration_since(self.last_sample))
    }

    fn take_due_sample(&mut self, now: Instant) -> Option<Duration> {
        let elapsed = now.saturating_duration_since(self.last_sample);
        if elapsed < TICK {
            return None;
        }

        self.last_sample = now;
        Some(elapsed)
    }
}

fn main() {
    if let Err(error) = try_main() {
        eprintln!("{}: {error}", env!("CARGO_PKG_NAME"));
        std::process::exit(exit_code(&error));
    }
}

/// 0 success, 2 missing AMD hardware, 3 bad usage, 1 anything else.
fn exit_code(error: &io::Error) -> i32 {
    match error.kind() {
        io::ErrorKind::InvalidInput => 3,
        io::ErrorKind::Unsupported => 2,
        _ => 1,
    }
}

fn try_main() -> io::Result<()> {
    if handle_cli()? {
        return Ok(());
    }

    configure_backend();
    let mut app = App::init();
    let mut session = TerminalSession::start()?;
    let run_result = run(session.terminal_mut(), &mut app);
    let restore_result = session.restore();

    match run_result {
        Err(error) => Err(error),
        Ok(()) => restore_result,
    }
}

fn configure_backend() {
    if should_set_no_drop(std::env::var_os(BACKEND_NO_DROP_ENV).as_deref()) {
        // SAFETY: This runs on the initial thread before libamdgpu_top creates
        // its worker threads. No other thread can concurrently access the
        // process environment at this point.
        unsafe { std::env::set_var(BACKEND_NO_DROP_ENV, "1") };
    }
}

fn should_set_no_drop(current: Option<&std::ffi::OsStr>) -> bool {
    current.is_none()
}

/// Command-line entry points: the TUI is the default; `--print` emits a
/// one-shot plain-text snapshot for scripts and AI agents.
#[derive(Debug, PartialEq, Eq)]
enum Mode {
    Tui,
    Print { detail: bool, json: bool },
    Help,
    Version,
    Update,
}

fn parse_mode(args: &[std::ffi::OsString]) -> Result<Mode, String> {
    let text = |arg: &std::ffi::OsString| arg.to_str().map(str::to_owned);
    let flags: Vec<String> = args
        .iter()
        .map(|arg| {
            text(arg).ok_or_else(|| format!("non-UTF-8 argument: {}", arg.to_string_lossy()))
        })
        .collect::<Result<_, String>>()?;
    match flags.as_slice() {
        [] => Ok(Mode::Tui),
        [one] if one == "-h" || one == "--help" => Ok(Mode::Help),
        [one] if one == "-v" || one == "-V" || one == "--version" => Ok(Mode::Version),
        [one] if one == "update" => Ok(Mode::Update),
        [first, rest @ ..] if first == "--print" => {
            let mut detail = false;
            let mut json = false;
            for flag in rest {
                match flag.as_str() {
                    "--detail" => {
                        if detail {
                            return Err("duplicate option: --detail".to_string());
                        }
                        detail = true;
                    }
                    "--json" => {
                        if json {
                            return Err("duplicate option: --json".to_string());
                        }
                        json = true;
                    }
                    other => return Err(format!("unknown option: {other}")),
                }
            }
            Ok(Mode::Print { detail, json })
        }
        [one] => Err(format!("unknown option: {one}")),
        _ => Err(format!(
            "too many options; usage: {} [--print [--detail] [--json]]",
            env!("CARGO_PKG_NAME")
        )),
    }
}

fn handle_cli() -> io::Result<bool> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mode = parse_mode(&args)
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
    match mode {
        Mode::Tui => Ok(false),
        Mode::Help => {
            println!(
                "{} {}\n\nUsage: {} [OPTIONS]\n\nOptions:\n  -h, --help          Print help\n  -v, -V, --version   Print version\n      update            Check GitHub for a newer release and print the upgrade command\n      --print            Print a one-shot plain-text snapshot and exit\n      --print --detail   Include PSS, unit and command line per process\n      --print --json     Emit the snapshot as JSON (schema_version pinned)",
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION"),
                env!("CARGO_PKG_NAME")
            );
            Ok(true)
        }
        Mode::Version => {
            println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
            Ok(true)
        }
        Mode::Update => {
            run_update()?;
            Ok(true)
        }
        Mode::Print { detail, json } => {
            print_snapshot(detail, json)?;
            Ok(true)
        }
    }
}

/// Sample twice so CPU percent and swap rates have a baseline, then print.
fn print_snapshot(detail: bool, json: bool) -> io::Result<()> {
    if !amdgpu_present() {
        return Err(no_amdgpu_error());
    }
    configure_backend();
    let mut app = App::init();
    app.sample(Duration::from_secs(1));
    std::thread::sleep(Duration::from_millis(1000));
    app.sample(Duration::from_millis(1000));
    print!(
        "{}",
        if json {
            snapshot::render_json(&app, detail)?
        } else {
            snapshot::render(&app, detail)
        }
    );
    Ok(())
}

/// Repository whose releases `halotop update` checks; the fork publishes here.
const UPDATE_REPO: &str = "kamjin3086/halotop";

fn parse_release_tag(body: &str) -> io::Result<String> {
    let value: serde_json::Value = serde_json::from_str(body).map_err(io::Error::other)?;
    value
        .get("tag_name")
        .and_then(|tag| tag.as_str())
        .map(|tag| tag.trim_start_matches('v').to_string())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "release JSON has no tag_name"))
}

/// Latest release tag without the `v` prefix. Uses curl rather than a TLS
/// dependency: the install one-liners already require curl on every target.
fn fetch_latest_release_tag() -> io::Result<String> {
    let url = format!("https://api.github.com/repos/{UPDATE_REPO}/releases/latest");
    let output = std::process::Command::new("curl")
        .args(["-fsSL", "--max-time", "20", &url])
        .output()
        .map_err(|error| io::Error::other(format!("update check needs curl: {error}")))?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "GitHub API request failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    parse_release_tag(&String::from_utf8_lossy(&output.stdout))
}

/// Component-wise semver comparison; non-numeric suffixes (old `-halotop.N`
/// tags) contribute their leading digits only, so old tags never outrank 0.3.x.
fn release_is_newer(latest: &str, current: &str) -> bool {
    let key = |version: &str| -> Vec<u64> {
        version
            .split('.')
            .map(|part| {
                part.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    };
    let (new, old) = (key(latest), key(current));
    for index in 0..new.len().max(old.len()) {
        let new_part = new.get(index).copied().unwrap_or(0);
        let old_part = old.get(index).copied().unwrap_or(0);
        if new_part != old_part {
            return new_part > old_part;
        }
    }
    false
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', r"'\''"))
}

/// True when the current user cannot write the installed binary, so the
/// printed command needs sudo to replace it.
fn needs_sudo(exe: &std::path::Path) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    if unsafe { libc::geteuid() } == 0 {
        return false;
    }
    let Ok(metadata) = std::fs::metadata(exe) else {
        return false;
    };
    metadata.uid() != unsafe { libc::geteuid() } || metadata.permissions().mode() & 0o200 == 0
}

/// Downloads to a temp file and installs by rename: writing in place would
/// hit ETXTBSY on the running binary, rename over a running inode is safe.
fn update_command(exe: &std::path::Path, url: &str, sudo: bool) -> String {
    let temporary = "/tmp/halotop-update";
    let install = if sudo { "sudo install" } else { "install" };
    format!(
        "curl -fsSL --max-time 60 -o {} {} && {} -m 755 {} {} && rm -f {}",
        shell_quote(temporary),
        shell_quote(url),
        install,
        shell_quote(temporary),
        shell_quote(&exe.display().to_string()),
        shell_quote(temporary)
    )
}

fn run_update() -> io::Result<()> {
    let current = env!("CARGO_PKG_VERSION");
    let latest = fetch_latest_release_tag()?;
    if !release_is_newer(&latest, current) {
        println!(
            "{} {} is the latest release.",
            env!("CARGO_PKG_NAME"),
            current
        );
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(io::Error::other)?;
    let url = format!("https://github.com/{UPDATE_REPO}/releases/download/v{latest}/halotop");
    println!("A new halotop release is available: {latest} (you have {current}).");
    println!();
    println!("Upgrade with:");
    println!("  {}", update_command(&exe, &url, needs_sudo(&exe)));
    println!();
    println!(
        "The command downloads to a temp file and installs by rename, so it is safe \n\
         to run while halotop is running."
    );
    Ok(())
}

/// True when at least one AMD GPU is bound to the amdgpu driver.
fn amdgpu_present() -> bool {
    std::fs::read_dir("/sys/class/drm")
        .map(|entries| {
            entries.flatten().any(|entry| {
                std::fs::read_to_string(entry.path().join("device/vendor"))
                    .map(|vendor| vendor.trim() == "0x1002")
                    .unwrap_or(false)
            })
        })
        .unwrap_or(false)
}

fn no_amdgpu_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "no AMD GPU (amdgpu) detected; halotop needs the amdgpu kernel driver",
    )
}

struct TerminalSession {
    terminal: Tui,
    active: bool,
}

impl TerminalSession {
    fn start() -> io::Result<Self> {
        enable_raw_mode()?;

        let mut stdout = io::stdout();
        if let Err(error) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(error);
        }

        let terminal = match Terminal::new(CrosstermBackend::new(stdout)) {
            Ok(terminal) => terminal,
            Err(error) => {
                let _ = execute!(io::stdout(), LeaveAlternateScreen);
                let _ = disable_raw_mode();
                return Err(error);
            }
        };

        Ok(Self {
            terminal,
            active: true,
        })
    }

    fn terminal_mut(&mut self) -> &mut Tui {
        &mut self.terminal
    }

    fn restore(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }

        let raw_result = disable_raw_mode();
        let screen_result = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let cursor_result = self.terminal.show_cursor();
        self.active = false;

        raw_result.and(screen_result).and(cursor_result)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

fn is_quit_key(key: &KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('q') | KeyCode::Esc)
        || (key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL))
}

fn is_device_refresh_key(key: &KeyEvent) -> bool {
    key.code == KeyCode::Char('r') && key.modifiers == KeyModifiers::NONE
}

/// Return true only for a request to quit. Modal input never falls through to actions.
fn handle_key(app: &mut App, key: KeyEvent) -> io::Result<bool> {
    if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
        // Quitting persists state; an open picker's preview was never committed.
        if app.picker.is_some() {
            app.picker_cancel();
        }
        return Ok(true);
    }
    if app.picker.is_some() {
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => app.picker_move(1),
            KeyCode::Up | KeyCode::Char('k') => app.picker_move(-1),
            KeyCode::Enter => app.picker_confirm()?,
            KeyCode::Esc | KeyCode::Char('q') => app.picker_cancel(),
            _ => {}
        }
    } else if app.kill_prompt.is_some() {
        match key.code {
            KeyCode::Enter | KeyCode::Char('y' | 'Y') => app.confirm_kill(),
            KeyCode::Esc | KeyCode::Char('n' | 'N' | 'q') => app.cancel_kill(),
            _ => {}
        }
    } else if app.help {
        if matches!(
            key.code,
            KeyCode::Esc | KeyCode::Char('?' | 'q') | KeyCode::Enter
        ) {
            app.help = false;
        }
    } else if app.view.editing {
        match key.code {
            KeyCode::Enter => app.view.editing = false,
            KeyCode::Esc => {
                app.view.editing = false;
                app.view.query.clear();
            }
            KeyCode::Backspace => {
                app.view.query.pop();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.view.query.clear()
            }
            KeyCode::Char(ch) if !ch.is_control() && app.view.query.len() < 256 => {
                app.view.query.push(ch)
            }
            _ => return Ok(false),
        }
        app.update_query();
    } else if is_quit_key(&key) {
        return Ok(key.code != KeyCode::Esc || !app.dismiss_top_layer());
    } else if is_device_refresh_key(&key) {
        if !app.paused {
            app.refresh_devices();
        }
    } else {
        match key.code {
            KeyCode::Tab => app.next_section(),
            KeyCode::BackTab => app.prev_section(),
            KeyCode::Enter if app.section == app::Section::Processes && app.view.grouped => {
                if !app.toggle_group() {
                    app.toggle_proc_detail();
                }
            }
            KeyCode::Char(' ') | KeyCode::Enter => app.toggle_collapse()?,
            KeyCode::Char('/') => {
                app.view.editing = true;
                app.update_query();
            }
            KeyCode::Char('?') => app.help = true,
            KeyCode::Char('p') => app.paused = !app.paused,
            KeyCode::Char('f') => app.toggle_follow(),
            KeyCode::Char('G') => app.toggle_groups(),
            KeyCode::Char('e') => app.view.engines = !app.view.engines,
            KeyCode::Char('m') => app.set_proc_sort(processes::SortKey::Mem),
            KeyCode::Char('c') => app.set_proc_sort(processes::SortKey::Cpu),
            KeyCode::Char('g') => app.set_proc_sort(processes::SortKey::Gtt),
            KeyCode::Char('s') => app.cycle_skin(true)?,
            KeyCode::Char('S') => app.open_picker(PickerKind::Skin),
            KeyCode::Char('t') => app.cycle_theme(true)?,
            KeyCode::Char('T') => app.open_picker(PickerKind::Theme),
            KeyCode::Char('b') => app.cycle_block(true)?,
            KeyCode::Char('B') => app.cycle_block(false)?,
            // Sorting is always reachable: the PROCESSES table is the
            // only sortable view, so there is nothing to disambiguate.
            KeyCode::Right | KeyCode::Char('l') => app.proc_sort_right(),
            KeyCode::Left | KeyCode::Char('h') => app.proc_sort_left(),
            KeyCode::Char('a') => app.toggle_proc_filter(),
            // Detail pane for the selected process.
            KeyCode::Char('d') => app.toggle_proc_detail(),
            // Graceful stop: opens a confirmation dialog first.
            KeyCode::Char('x') => app.request_kill(),
            // Row scrolling. Works without focusing the panel first so
            // the list is usable straight after launch.
            KeyCode::Char('j') | KeyCode::Down => app.proc_scroll(1),
            KeyCode::Char('k') | KeyCode::Up => app.proc_scroll(-1),
            KeyCode::PageDown => app.proc_scroll(10),
            KeyCode::PageUp => app.proc_scroll(-10),
            KeyCode::Home => app.proc_select_edge(false),
            KeyCode::End => app.proc_select_edge(true),
            _ => {}
        }
    }
    Ok(false)
}

fn run(terminal: &mut Tui, app: &mut App) -> io::Result<()> {
    let mut sample_clock = SampleClock::new(Instant::now());
    app.sample(TICK);
    terminal.draw(|frame| ui::draw(frame, app))?;

    loop {
        let timeout = if app.paused {
            TICK
        } else {
            sample_clock.poll_timeout(Instant::now())
        };
        if event::poll(timeout)?
            && let Event::Key(key) = event::read()?
            && key.kind == KeyEventKind::Press
            && handle_key(app, key)?
        {
            app.save_state()?;
            return Ok(());
        }
        if !app.paused
            && let Some(elapsed) = sample_clock.take_due_sample(Instant::now())
        {
            app.sample(elapsed);
        }
        terminal.draw(|frame| ui::draw(frame, app))?;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    use super::{
        Mode, SampleClock, TICK, is_device_refresh_key, is_quit_key, parse_mode, should_set_no_drop,
    };

    #[test]
    fn ctrl_c_cancels_an_open_picker_instead_of_persisting_the_preview() {
        let mut app = crate::app::App::init_without_hardware();
        let origin = app.theme_name.clone();
        app.open_picker(crate::app::PickerKind::Theme);
        app.picker_move(1);
        assert_ne!(app.theme_name, origin, "preview must apply while moving");
        let quit = super::handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        )
        .expect("key handled");
        assert!(quit, "Ctrl+C still quits");
        assert_eq!(
            app.theme_name, origin,
            "Ctrl+C must not persist an uncommitted preview"
        );
    }

    #[test]
    fn parse_mode_accepts_a_lone_update_and_rejects_combinations() {
        let os = |args: &[&str]| -> Vec<std::ffi::OsString> {
            args.iter()
                .map(|arg| std::ffi::OsString::from(*arg))
                .collect()
        };
        assert_eq!(super::parse_mode(&os(&["update"])), Ok(Mode::Update));
        assert!(super::parse_mode(&os(&["update", "--json"])).is_err());
        assert!(super::parse_mode(&os(&["update", "extra"])).is_err());
    }

    #[test]
    fn release_comparison_orders_versions_component_wise() {
        assert!(super::release_is_newer("0.4.0", "0.3.0"));
        assert!(super::release_is_newer("0.3.1", "0.3.0"));
        assert!(super::release_is_newer("0.10.0", "0.3.0"));
        assert!(super::release_is_newer("1.0.0", "0.3.0"));
        assert!(!super::release_is_newer("0.3.0", "0.3.0"));
        assert!(!super::release_is_newer("0.3.0", "0.3.1"));
        assert!(!super::release_is_newer("0.2.6-halotop.5", "0.3.0"));
    }

    #[test]
    fn release_tag_parsing_strips_the_v_prefix_and_rejects_garbage() {
        assert_eq!(
            super::parse_release_tag(r#"{"tag_name":"v0.4.0"}"#).expect("tag"),
            "0.4.0"
        );
        assert!(super::parse_release_tag("{}").is_err());
        assert!(super::parse_release_tag("not json").is_err());
    }

    #[test]
    fn update_command_installs_by_rename_with_sudo_only_when_needed() {
        let exe = std::path::Path::new("/usr/local/bin/halotop");
        let url = "https://example.com/halotop";
        let plain = super::update_command(exe, url, false);
        assert!(
            plain.starts_with("curl -fsSL --max-time 60 -o '/tmp/halotop-update' "),
            "{plain}"
        );
        assert!(
            plain.contains("&& install -m 755 '/tmp/halotop-update' '/usr/local/bin/halotop'"),
            "{plain}"
        );
        assert!(plain.contains("&& rm -f '/tmp/halotop-update'"), "{plain}");
        assert!(!plain.contains("sudo"), "{plain}");
        let sudo = super::update_command(exe, url, true);
        assert!(sudo.contains("&& sudo install -m 755"), "{sudo}");
        let spaced = super::update_command(std::path::Path::new("/opt/my bin/halotop"), url, false);
        assert!(spaced.contains("'/opt/my bin/halotop'"), "{spaced}");
    }

    #[test]
    fn needs_sudo_tracks_write_access_to_the_installed_binary() {
        let dir = std::env::temp_dir().join(format!(
            "halotop-sudo-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let exe = dir.join("halotop");
        std::fs::write(&exe, b"").expect("write exe");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("chmod 755");
        assert!(
            !super::needs_sudo(&exe),
            "an owner-writable binary needs no sudo"
        );
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o555)).expect("chmod 555");
        assert!(super::needs_sudo(&exe), "a read-only binary needs sudo");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn backend_keeps_device_handles_unless_the_user_overrides_it() {
        assert!(should_set_no_drop(None));
        assert!(!should_set_no_drop(Some("0".as_ref())));
        assert!(!should_set_no_drop(Some("1".as_ref())));
    }

    #[test]
    fn json_flag_combines_with_print_and_detail() {
        let os = |args: &[&str]| -> Vec<std::ffi::OsString> {
            args.iter().map(std::ffi::OsString::from).collect()
        };
        assert_eq!(
            parse_mode(&os(&["--print", "--json"])),
            Ok(Mode::Print {
                detail: false,
                json: true
            })
        );
        assert_eq!(
            parse_mode(&os(&["--print", "--detail", "--json"])),
            Ok(Mode::Print {
                detail: true,
                json: true
            })
        );
        assert_eq!(
            parse_mode(&os(&["--print", "--json", "--detail"])),
            Ok(Mode::Print {
                detail: true,
                json: true
            })
        );
        assert!(parse_mode(&os(&["--json"])).is_err());
        assert!(parse_mode(&os(&["--print", "--json", "--json"])).is_err());
        assert!(parse_mode(&os(&["--print", "--nope"])).is_err());
    }

    #[test]
    fn cli_modes_cover_tui_print_and_help() {
        let os = |args: &[&str]| -> Vec<std::ffi::OsString> {
            args.iter().copied().map(std::ffi::OsString::from).collect()
        };
        assert_eq!(parse_mode(&os(&[])), Ok(Mode::Tui));
        assert_eq!(
            parse_mode(&os(&["--print"])),
            Ok(Mode::Print {
                detail: false,
                json: false
            })
        );
        assert_eq!(
            parse_mode(&os(&["--print", "--detail"])),
            Ok(Mode::Print {
                detail: true,
                json: false
            })
        );
        assert_eq!(parse_mode(&os(&["-h"])), Ok(Mode::Help));
        assert_eq!(parse_mode(&os(&["-v"])), Ok(Mode::Version));
        assert_eq!(parse_mode(&os(&["-V"])), Ok(Mode::Version));
        assert_eq!(parse_mode(&os(&["--version"])), Ok(Mode::Version));
        assert!(parse_mode(&os(&["--detail"])).is_err());
        assert!(parse_mode(&os(&["--print", "x"])).is_err());
        assert!(parse_mode(&os(&["a", "b", "c"])).is_err());
    }

    #[test]
    fn ctrl_c_is_a_quit_key() {
        let key = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);

        assert!(is_quit_key(&key));
        assert!(!is_quit_key(&KeyEvent::new(
            KeyCode::Char('c'),
            KeyModifiers::NONE
        )));
    }

    #[test]
    fn plain_r_is_the_hidden_device_refresh_key() {
        assert!(is_device_refresh_key(&KeyEvent::new(
            KeyCode::Char('r'),
            KeyModifiers::NONE
        )));
        assert!(!is_device_refresh_key(&KeyEvent::new(
            KeyCode::Char('R'),
            KeyModifiers::SHIFT
        )));
        assert!(!is_device_refresh_key(&KeyEvent::new(
            KeyCode::Char('r'),
            KeyModifiers::CONTROL
        )));
    }

    #[test]
    fn sample_clock_waits_for_the_tick_interval() {
        let start = Instant::now();
        let clock = SampleClock::new(start);

        assert_eq!(clock.poll_timeout(start), TICK);
        assert_eq!(
            clock.poll_timeout(start + Duration::from_millis(250)),
            Duration::from_millis(750)
        );
        assert_eq!(clock.poll_timeout(start + TICK), Duration::ZERO);
    }

    #[test]
    fn sample_clock_reports_real_elapsed_time_and_resets() {
        let start = Instant::now();
        let mut clock = SampleClock::new(start);

        assert_eq!(
            clock.take_due_sample(start + Duration::from_millis(999)),
            None
        );
        assert_eq!(
            clock.take_due_sample(start + Duration::from_millis(1_250)),
            Some(Duration::from_millis(1_250))
        );
        assert_eq!(clock.take_due_sample(start + Duration::from_secs(2)), None);
    }
}
