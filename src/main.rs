#![cfg_attr(windows, windows_subsystem = "windows")]

mod after;
#[cfg_attr(not(windows), allow(dead_code))]
mod chrome;
mod debug;
mod edit;
mod fonts;
mod editor_ui;
#[cfg(target_os = "macos")]
mod mac_overlay;
// Windows uses only the editor handoff; the capture-screen messages are for macOS and Linux.
mod ocr;
mod paddle;
#[cfg_attr(windows, allow(dead_code))]
mod protocol;
mod render;
mod selector;
#[cfg_attr(not(windows), allow(dead_code))]
mod settings;
mod settings_ui;
mod shortcuts;
mod sound;
mod ui;
mod update;
mod welcome;
#[cfg(windows)]
mod pixels;
#[cfg(target_os = "linux")]
#[path = "x11-overlay.rs"]
mod x11_overlay;
#[cfg(not(windows))]
mod countdown;
#[cfg(not(windows))]
mod unix;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(windows)]
mod win;

// ENQUADRE_TRACE=1 writes milestones to stderr. Wall time puts both processes on one timeline.
fn tracing() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("ENQUADRE_TRACE").as_deref() == Some("1".as_ref()))
}

fn trace(stage: &'static str) {
    if tracing() {
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        eprintln!("enquadre {} {} {stage}", time.as_micros(), std::process::id());
    }
    debug::mark(stage);
}

/// The command to bind in the desktop's shortcut settings, pointing at this installation.
#[cfg(target_os = "linux")]
fn desktop_capture_command(trigger: settings::Trigger) -> Option<String> {
    // Inside a Flatpak the binary's path only exists in the sandbox.
    if let Some(id) = std::env::var_os("FLATPAK_ID") {
        return Some(capture_command(&format!("flatpak run {}", id.to_str()?), trigger));
    }
    let exe = std::env::var_os("APPIMAGE")
        .or_else(|| std::env::current_exe().ok().map(|path| path.into_os_string()))?;
    Some(capture_command(&shell_quote(exe.to_str()?), trigger))
}

/// `path` as one shell word.
#[cfg(target_os = "linux")]
fn shell_quote(path: &str) -> String {
    if path.bytes().all(|c| c.is_ascii_alphanumeric() || b"/._-".contains(&c)) {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

/// `launcher` (a shell command that starts Enquadre) with the capture arguments for `trigger`.
#[cfg(target_os = "linux")]
fn capture_command(launcher: &str, trigger: settings::Trigger) -> String {
    let action = match trigger {
        settings::Trigger::Main => "",
        settings::Trigger::Copy => " --copy",
        settings::Trigger::Save => " --save",
    };
    format!("{launcher} --capture{action}")
}

#[cfg(all(test, target_os = "linux"))]
#[test]
fn desktop_command_quotes_portable_installations() {
    use settings::Trigger;
    assert_eq!(capture_command(&shell_quote("/opt/Enquadre"), Trigger::Main), "/opt/Enquadre --capture");
    assert_eq!(
        capture_command(&shell_quote("/home/me/My App's $name.AppImage"), Trigger::Copy),
        "'/home/me/My App'\\''s $name.AppImage' --capture --copy"
    );
    assert_eq!(
        capture_command("flatpak run dev.micr.enquadre", Trigger::Save),
        "flatpak run dev.micr.enquadre --capture --save"
    );
}

#[test]
fn extracts_wait_pid_flag_before_double_dash() {
    let args = |items: &[&str]| items.iter().map(std::ffi::OsString::from).collect::<Vec<_>>();
    assert_eq!(
        extract_wait_pid(args(&["--wait-pid", "1234", "--settings"])),
        (Some(1234), args(&["--settings"]))
    );
    assert_eq!(
        extract_wait_pid(args(&["--wait-pid=5678"])),
        (Some(5678), args(&[]))
    );
    assert_eq!(
        extract_wait_pid(args(&["--", "--wait-pid", "999"])),
        (None, args(&["--", "--wait-pid", "999"]))
    );
}

/// One executable, three roles:
/// - `Enquadre.exe`: the tray app (hotkey, capture screen, Copy/Save). Plain Win32, no GPUI, so
///   it idles at a few MB.
/// - `Enquadre.exe --editor`: an editor process that reads one image from stdin. The tray starts
///   it when a capture begins so the editor is ready by the time Edit is clicked.
/// - `Enquadre.exe <image>`: just the editor on that file.
/// - `Enquadre.exe --settings`: the settings window (`settings_ui`), started from the tray.
/// Editor processes exit when their window closes.
/// Extracts `--wait-pid <pid>` (used when relaunching after an in-place update) before `--`.
fn extract_wait_pid(args: Vec<std::ffi::OsString>) -> (Option<u32>, Vec<std::ffi::OsString>) {
    let mut wait_pid = None;
    let mut rest = Vec::with_capacity(args.len());
    let mut iter = args.into_iter();
    let mut literal = false;
    while let Some(arg) = iter.next() {
        if !literal && arg == "--" {
            literal = true;
            rest.push(arg);
            continue;
        }
        if !literal {
            if arg == "--wait-pid" {
                if let Some(pid) = iter.next().and_then(|v| v.to_str()?.parse::<u32>().ok()) {
                    wait_pid = Some(pid);
                }
                continue;
            }
            if let Some(pid) = arg
                .to_str()
                .and_then(|s| s.strip_prefix("--wait-pid="))
                .and_then(|s| s.parse::<u32>().ok())
            {
                wait_pid = Some(pid);
                continue;
            }
        }
        rest.push(arg);
    }
    (wait_pid, rest)
}

#[cfg(windows)]
fn main() {
    let (cli_debug, args) = debug::extract_flag(std::env::args_os().skip(1));
    let (wait_pid, args) = extract_wait_pid(args);
    if let Some(pid) = wait_pid {
        update::wait_for_pid(pid);
    }
    let mut args = args.into_iter();
    let (role, launch) = match args.next() {
        None => ("tray", Some(win::Launch::Tray)),
        Some(arg) if arg == "--" => match args.next() {
            Some(path) => ("file", Some(win::Launch::File(path.into()))),
            None => ("tray", Some(win::Launch::Tray)),
        },
        Some(arg) if arg == "--editor" => ("editor", Some(win::Launch::Stdin)),
        Some(arg) if arg == "--settings" => ("settings", None),
        Some(arg) if arg == "--welcome" => ("welcome", None),
        Some(path) => ("file", Some(win::Launch::File(path.into()))),
    };
    let _debug = debug::init(cli_debug, role);
    match launch {
        Some(launch) => win::run(launch),
        None if role == "settings" => settings_ui::run(),
        None => welcome::run(),
    }
    sound::flush();
}

/// macOS and Linux: the same roles as Windows plus the capture screen as its own GPUI process
/// (see `unix`). `--preview <in.png> [out.png]` opens the editor with Copy and Save writing to
/// a file, for rendering the interface in scripted checks.
#[cfg(not(windows))]
fn main() {
    let (cli_debug, args) = debug::extract_flag(std::env::args_os().skip(1));
    let (wait_pid, args) = extract_wait_pid(args);
    if let Some(pid) = wait_pid {
        update::wait_for_pid(pid);
    }
    let mut args = args.into_iter();
    enum Action {
        Unix(unix::Launch),
        Countdown(u8),
        Settings,
        Welcome,
        Preview(std::ffi::OsString, std::ffi::OsString),
    }
    let (role, action) = match args.next() {
        None => ("tray", Action::Unix(unix::Launch::Tray)),
        Some(arg) => match arg.to_str() {
            Some("--") => match args.next() {
                Some(path) => ("file", Action::Unix(unix::Launch::File(path.into()))),
                None => ("tray", Action::Unix(unix::Launch::Tray)),
            },
            Some("--version") => return println!("Enquadre {}", env!("CARGO_PKG_VERSION")),
            Some("--capture") => (
                "capture",
                Action::Unix(unix::Launch::Capture(match args.next().as_ref().and_then(|a| a.to_str()) {
                    Some("--copy") => settings::Trigger::Copy,
                    Some("--save") => settings::Trigger::Save,
                    _ => settings::Trigger::Main,
                })),
            ),
            Some("--countdown") => {
                let seconds = args.next().and_then(|s| s.to_str()?.parse().ok()).unwrap_or(3);
                ("countdown", Action::Countdown(seconds))
            }
            Some("--save") => ("save", Action::Unix(unix::Launch::Save)),
            Some("--editor") => ("editor", Action::Unix(unix::Launch::Editor)),
            Some("--open") => ("open", Action::Unix(unix::Launch::Open)),
            #[cfg(target_os = "linux")]
            Some("--hold-clipboard") => ("hold-clipboard", Action::Unix(unix::Launch::HoldClipboard)),
            Some("--settings") => ("settings", Action::Settings),
            Some("--welcome") => ("welcome", Action::Welcome),
            Some("--preview") => {
                let input = args.next().expect("usage: Enquadre --preview <input.png> [output.png]");
                let output = args.next().unwrap_or_else(|| "enquadre-out.png".into());
                ("preview", Action::Preview(input, output))
            }
            _ => ("file", Action::Unix(unix::Launch::File(arg.into()))),
        },
    };
    let _debug = debug::init(cli_debug, role);
    match action {
        Action::Unix(launch) => unix::run(launch),
        Action::Countdown(seconds) => countdown::run_countdown(seconds),
        Action::Settings => settings_ui::run(),
        Action::Welcome => welcome::run(),
        Action::Preview(input, output) => {
            let image = image::open(&input).expect("readable image").into_rgba8();
            editor_ui::preview(image, protocol::file_name(std::path::Path::new(&input)), output.into());
        }
    }
    sound::flush();
}
