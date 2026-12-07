//! macOS and Linux shell. Same shape as Windows (`win.rs`): a light tray process with the
//! hotkey that owns no GPUI, and GPUI processes started on demand.
//!
//! - Tray: `tray-icon` on macOS (menu bar), `ksni` on Linux (StatusNotifierItem over D-Bus,
//!   which avoids GTK). Hotkey: `global-hotkey` (Carbon on macOS, X11 grabs on Linux; Wayland
//!   has no global hotkeys, so there the tray menu or a desktop shortcut running
//!   `Enquadre --capture` starts a capture). X11 captures with x11rb and macOS with CoreGraphics.
//!   Clipboard: `arboard`, held by the tray, because on Linux copied data lives only as long
//!   as the process that copied it.
//! - The tray draws the native capture screen on X11 and macOS.
//! - `--editor` / `<image>` / `--open`: the editor on a handoff, a file, or a file chosen in a
//!   dialog. `--settings` / `--welcome`: the settings and first-launch windows, which save
//!   shortcuts to the settings file; the tray releases its shortcuts while they are open.
//! Children report copies, regions and saves on a dedicated report pipe (`protocol::Report`)
//! when a tray or standalone `--capture` coordinator started them (`ENQUADRE_REPORT_FD`);
//! stdout stays untouched so library output cannot corrupt reports, and a standalone editor uses
//! GPUI's clipboard directly.

use crate::{
    editor_ui,
    protocol::{Handoff, Rect, Report},
    render::{self, Format},
    settings,
};
use global_hotkey::{GlobalHotKeyManager, hotkey::HotKey};
use gpui::{AppContext, Bounds, point, px, size};
use image::RgbaImage;
use std::{
    collections::HashMap,
    ffi::c_int,
    fs::{File, OpenOptions, TryLockError},
    io::PipeReader,
    os::fd::{AsRawFd, FromRawFd, RawFd},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

mod capture;
mod clipboard;
mod editor;
mod tray;
#[cfg(test)]
mod capture_tests;

pub(crate) use capture::{direct_save, notify, notify_done, quick_finish};
#[cfg(target_os = "linux")]
pub(crate) use capture::selection_finished;
pub(crate) use clipboard::{Clip, copy_and_hold, copy_color};
pub(crate) use tray::{cursor, set_start_at_login, starts_at_login};
#[cfg(target_os = "macos")]
pub(crate) use tray::{
    apply_mac_activation_policy, notify_dock_icon_changed, observe_dock_icon_changes, sync_mac_child_dock_policy,
};

use capture::{after_capture, wait_delay};
#[cfg(target_os = "linux")]
use clipboard::{hold_clipboard, run_hold_clipboard};
use clipboard::{apply_clip, on_copy};
use editor::{run_editor, run_save, shortcut_editor_closed};

pub enum Launch {
    Tray,
    /// `--capture`, or with `--copy` / `--save` for the quick shortcuts (Wayland binds these in
    /// the desktop's keyboard settings).
    Capture(settings::Trigger),
    Save,
    Editor,
    Open,
    File(PathBuf),
    #[cfg(target_os = "linux")]
    HoldClipboard,
}

/// Cinnamon reserves Super shortcuts. Ctrl+Shift+F9 avoids its desklets binding.
pub const DEFAULT_HOTKEY: &str = if cfg!(target_os = "macos") {
    "super+shift+Digit1"
} else {
    "control+shift+F9"
};

pub fn run(launch: Launch) {
    init_report_writer();
    match launch {
        Launch::Tray => tray::run(),
        // For desktops without global hotkeys (Wayland): bind a shortcut to `Enquadre
        // --capture`. This process owns the clipboard like the tray would, so it waits for the
        // capture screen and then for the copy to be replaced before exiting.
        #[cfg(target_os = "linux")]
        Launch::Capture(trigger) if crate::wayland::is_session() => {
            // When started by the tray, the tray already holds the capture lock.
            let _guard = if reports_to_tray() {
                None
            } else {
                let Some(guard) = begin_capture() else {
                    return;
                };
                Some(guard)
            };
            let saved = settings::load();
            let delay = std::env::var("ENQUADRE_CAPTURE_DELAY").ok().and_then(|delay| delay.parse().ok());
            wait_delay(delay.unwrap_or(saved.delay));
            if let Err(error) = crate::wayland::run(saved.quick_actions(trigger)) {
                eprintln!("Capture failed: {error}");
            }
        }
        #[cfg(target_os = "linux")]
        Launch::Capture(trigger) => {
            let Some(guard) = begin_capture() else {
                return;
            };
            wait_delay(settings::load().delay);
            capture::capture(trigger, guard);
            hold_clipboard();
        }
        // The capture screen needs an AppKit run loop; it quits once the capture is handled.
        #[cfg(target_os = "macos")]
        Launch::Capture(trigger) => {
            use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
            let Some(guard) = begin_capture() else {
                return;
            };
            wait_delay(settings::load().delay);
            let mtm = objc2::MainThreadMarker::new().expect("--capture runs on the main thread");
            let app = NSApplication::sharedApplication(mtm);
            app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            let position = cursor();
            std::thread::spawn(move || {
                capture::capture_native(trigger, position, guard, || {
                    crate::sound::flush();
                    crate::debug::shutdown();
                    if let Some(mtm) = objc2::MainThreadMarker::new() {
                        NSApplication::sharedApplication(mtm).terminate(None);
                    }
                })
            });
            app.run();
        }
        Launch::Save => run_save(),
        Launch::Editor => {
            let (sender, receiver) = async_channel::bounded(1);
            std::thread::spawn(move || {
                let span = crate::debug::span("editor.handoff_read");
                if let Some(handoff) = Handoff::read(&mut std::io::stdin().lock()) {
                    let (w, h) = handoff.image.dimensions();
                    span.finish_with(|| format!("{w}x{h}"));
                    let _ = sender.send_blocking(handoff);
                } else {
                    span.finish_with(|| "empty".into());
                }
            });
            run_editor(receiver, false);
        }
        Launch::Open => run_editor(async_channel::bounded(1).1, true),
        Launch::File(path) => match image::open(&path) {
            Ok(image) => {
                let (sender, receiver) = async_channel::bounded(1);
                let _ = sender.try_send(Handoff {
                    image: image.into_rgba8(),
                    name: crate::protocol::file_name(&path),
                    anchor: cursor(),
                    previous: 0,
                });
                run_editor(receiver, false);
            }
            Err(error) => eprintln!("Could not open {}: {error}", path.display()),
        },
        #[cfg(target_os = "linux")]
        Launch::HoldClipboard => run_hold_clipboard(),
    }
}

// ---- shared state -------------------------------------------------------------------------------

struct State {
    /// `None` where global hotkeys don't exist (Wayland).
    hotkeys: Option<GlobalHotKeyManager>,
    hotkey: Option<HotKey>,
    /// The quick-copy and quick-save shortcuts, when they have keys of their own.
    copy_hotkey: Option<HotKey>,
    save_hotkey: Option<HotKey>,
    /// Children that edit shortcut settings. Only the last exit restores registration.
    shortcut_editors: usize,
    /// This process is the tray, which owns the global shortcuts. A standalone `--capture`
    /// listens to its children too, but must not register shortcuts.
    tray: bool,
    clipboard: Option<arboard::Clipboard>,
    /// The last thing this process copied, for `hold_clipboard`.
    held: Option<Clip>,
    /// Reserved throughout the delay, screenshot, and selection.
    capturing: CaptureSlot,
    /// Last region per monitor (by name), for R.
    last: HashMap<String, Rect>,
    /// Newer release found by the background or manual update check.
    available_update: Option<crate::update::Release>,
    /// True while a manual update check is in flight.
    checking_updates: bool,
    /// True while an in-place update is downloading or installing.
    updating: bool,
}

/// Dedicated report pipe fd inherited by children that report back to a coordinator.
const REPORT_FD_ENV: &str = "ENQUADRE_REPORT_FD";
const F_GETFD: c_int = 1;
const F_SETFD: c_int = 2;
const FD_CLOEXEC: c_int = 1;

unsafe extern "C" {
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
}

fn set_cloexec(fd: RawFd) -> std::io::Result<()> {
    if unsafe { fcntl(fd, F_SETFD, FD_CLOEXEC) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

fn clear_cloexec(fd: RawFd) -> std::io::Result<()> {
    if unsafe { fcntl(fd, F_SETFD, 0) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Passes `fd` across `exec` for one child process; the parent keeps `FD_CLOEXEC` set.
unsafe fn inherit_report_fd(command: &mut Command, fd: RawFd) {
    command.env(REPORT_FD_ENV, fd.to_string());
    unsafe {
        command.pre_exec(move || clear_cloexec(fd));
    }
}

static REPORT_WRITER: OnceLock<Mutex<File>> = OnceLock::new();

/// Adopts the inherited report pipe at startup and marks it `FD_CLOEXEC` so helper commands
/// (`notify-send`, `date`, after-capture shells) never inherit or corrupt it.
fn init_report_writer() {
    let Some(raw) = std::env::var_os(REPORT_FD_ENV) else {
        return;
    };
    // Called once at the single-threaded entry of `unix::run`.
    unsafe { std::env::remove_var(REPORT_FD_ENV) };
    let Ok(fd) = raw.to_string_lossy().parse::<RawFd>() else {
        return;
    };
    if fd < 3 || unsafe { fcntl(fd, F_GETFD) } == -1 {
        return;
    }
    if set_cloexec(fd).is_ok() {
        let _ = REPORT_WRITER.set(Mutex::new(unsafe { File::from_raw_fd(fd) }));
    }
}

// macOS captures stay in the tray process, so only Wayland's `--capture` child moves the slot
// to `Selecting` and finishes it from another process.
#[cfg_attr(target_os = "macos", allow(dead_code))]
enum Capture {
    Starting { lock: Option<CaptureLock> },
    Selecting { id: u32, _lock: Option<CaptureLock> },
}

struct CaptureLock(File);

impl Drop for CaptureLock {
    fn drop(&mut self) {
        // A concurrently forked child can retain this open file description until exec.
        let _ = self.0.unlock();
    }
}

enum LockOutcome {
    Acquired(CaptureLock),
    Busy,
    Unavailable,
}

fn try_lock_capture(path: &Path) -> LockOutcome {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(file) = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path) else {
        return LockOutcome::Unavailable;
    };
    match file.try_lock() {
        Ok(()) => LockOutcome::Acquired(CaptureLock(file)),
        Err(TryLockError::WouldBlock) => LockOutcome::Busy,
        Err(TryLockError::Error(_)) => LockOutcome::Unavailable,
    }
}

/// Guards the capture phase (delay, screenshot, selection) both in-process and across processes
/// via `capture.lock`. Released as soon as the capture screen closes so open editors never block
/// the next capture.
#[derive(Default)]
struct CaptureSlot {
    phase: Option<Capture>,
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
impl CaptureSlot {
    fn begin(&mut self, lock_path: Option<&Path>) -> bool {
        if self.phase.is_some() {
            return false;
        }
        let lock = match lock_path.map(try_lock_capture) {
            Some(LockOutcome::Acquired(lock)) => Some(lock),
            Some(LockOutcome::Busy) => return false,
            Some(LockOutcome::Unavailable) | None => None,
        };
        self.phase = Some(Capture::Starting { lock });
        true
    }

    fn attach(&mut self, id: u32) {
        let lock = match self.phase.take() {
            Some(Capture::Starting { lock }) => lock,
            other => {
                self.phase = other;
                return;
            }
        };
        self.phase = Some(Capture::Selecting { id, _lock: lock });
    }

    fn abort_starting(&mut self) {
        if matches!(self.phase, Some(Capture::Starting { .. })) {
            self.phase = None;
        }
    }

    fn finish_selection(&mut self, id: u32) -> bool {
        if matches!(self.phase, Some(Capture::Selecting { id: active, .. }) if active == id) {
            self.phase = None;
            true
        } else {
            false
        }
    }

    fn finish_standalone(&mut self) -> bool {
        if matches!(self.phase, Some(Capture::Starting { .. })) {
            self.phase = None;
            true
        } else {
            false
        }
    }
}

/// Releases `Capture::Starting` (and its `capture.lock`) if startup exits early or panics before
/// `track_capture` attaches a child.
struct StartingGuard {
    armed: bool,
}

impl StartingGuard {
    /// Only Wayland's `--capture` child hands the slot to `track_capture`.
    #[cfg(target_os = "linux")]
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for StartingGuard {
    fn drop(&mut self) {
        if self.armed {
            state().lock().unwrap().capturing.abort_starting();
        }
    }
}

fn capture_lock_path() -> PathBuf {
    settings::file().with_file_name("capture.lock")
}

fn begin_capture_at(lock_path: Option<&Path>) -> Option<StartingGuard> {
    // Release the state lock before constructing `StartingGuard` (and never construct a guard on
    // failure, because its `Drop` locks `state()` again).
    let acquired = state().lock().unwrap().capturing.begin(lock_path);
    acquired.then(|| StartingGuard { armed: true })
}

fn begin_capture() -> Option<StartingGuard> {
    let path = capture_lock_path();
    begin_capture_at(Some(&path))
}

static STATE: OnceLock<Mutex<State>> = OnceLock::new();

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| {
        Mutex::new(State {
            hotkeys: None,
            hotkey: None,
            copy_hotkey: None,
            save_hotkey: None,
            shortcut_editors: 0,
            tray: false,
            clipboard: arboard::Clipboard::new().ok(),
            held: None,
            capturing: CaptureSlot::default(),
            last: HashMap::new(),
            available_update: None,
            checking_updates: false,
            updating: false,
        })
    })
}

/// Whether this process was started by a tray or `--capture` coordinator that reads its reports.
pub(crate) fn reports_to_tray() -> bool {
    REPORT_WRITER.get().is_some()
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn report(message: Report) {
    let _ = send_report(message);
}

/// Plays the shutter cue, routing through the tray when this process reports to it so one
/// sound worker orders the shutter and any following copy or save cue.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn play_shutter() {
    if !reports_to_tray() || send_report(Report::Shutter).is_err() {
        crate::sound::play(crate::sound::Cue::Shutter);
    }
}

/// Reports a saved file to the tray (which plays Done and runs any after-capture command),
/// falling back to local playback when running standalone or if the report pipe is closed.
pub(super) fn report_saved(path: &Path) {
    if !reports_to_tray() || send_report(Report::Saved(path.to_string_lossy().into_owned())).is_err() {
        crate::sound::play(crate::sound::Cue::Done);
    }
}

fn send_report(message: Report) -> std::io::Result<()> {
    let Some(writer) = REPORT_WRITER.get() else {
        return Err(std::io::Error::new(std::io::ErrorKind::NotConnected, "no report pipe"));
    };
    message.write(&mut *writer.lock().unwrap())
}


/// Starts `Enquadre <args>` with stdin piped and a dedicated report pipe to this process.
fn spawn(args: &[&str]) -> Option<(Child, PipeReader)> {
    spawn_with_delay(args, None)
}

fn spawn_with_delay(args: &[&str], delay: Option<u8>) -> Option<(Child, PipeReader)> {
    let exe = std::env::current_exe().ok()?;
    let (reader, writer) = std::io::pipe()
        .map_err(|error| eprintln!("Could not open report pipe for {}: {error}", args.join(" ")))
        .ok()?;
    let report_fd = writer.as_raw_fd();
    let mut command = Command::new(exe);
    command.args(args).stdin(Stdio::piped());
    unsafe { inherit_report_fd(&mut command, report_fd) };
    if let Some(delay) = delay {
        command.env("ENQUADRE_CAPTURE_DELAY", delay.to_string());
    } else {
        command.env_remove("ENQUADRE_CAPTURE_DELAY");
    }
    let child = command
        .spawn()
        .map_err(|error| eprintln!("Could not start {}: {error}", args.join(" ")))
        .ok()?;
    // Closing the parent's copy of the write end lets `reader` hit EOF once children exit.
    drop(writer);
    Some((child, reader))
}

/// Starts `Enquadre <args>` without a report pipe (countdown, settings, welcome).
fn spawn_plain(args: &[&str]) -> Option<Child> {
    let exe = std::env::current_exe().ok()?;
    Command::new(exe)
        .args(args)
        .env_remove(REPORT_FD_ENV)
        .env_remove("ENQUADRE_CAPTURE_DELAY")
        .spawn()
        .map_err(|error| eprintln!("Could not start {}: {error}", args.join(" ")))
        .ok()
}

/// Reads a child's reports until it exits: copies go to the clipboard and regions are remembered
/// for `monitor`. When the child `edits_shortcuts`, its exit registers the saved shortcuts.
fn listen(
    mut child: Child,
    reports: Option<PipeReader>,
    monitor: Option<String>,
    edits_shortcuts: bool,
) -> std::thread::JoinHandle<()> {
    let id = child.id();
    tray::window_child(true);
    // Its own thread, so the tray takes its Dock icon back the moment the child exits, even
    // while a report below (an after-capture command) is still running.
    let exited = std::thread::spawn(move || {
        let _ = child.wait();
        tray::window_child(false);
    });
    std::thread::spawn(move || {
        if let Some(mut reports) = reports {
            while let Some(message) = Report::read(&mut reports) {
                match message {
                    Report::SelectionFinished => release_capture(id),
                    Report::Shutter => crate::sound::play(crate::sound::Cue::Shutter),
                    Report::Copy(image) => {
                        on_copy(Clip::Image(image), false);
                    }
                    Report::QuickCopy(image) => {
                        on_copy(Clip::Image(image), true);
                    }
                    // `Report::Text` is only sent for editor OCR copies; after-capture links call
                    // `apply_clip` directly so they never trigger a second completion cue.
                    Report::Text(text) => {
                        if apply_clip(Clip::Text(text)) {
                            crate::sound::play(crate::sound::Cue::Done);
                        }
                    }
                    Report::Saved(path) => {
                        crate::sound::play(crate::sound::Cue::Done);
                        after_capture(
                            |command| crate::after::run(command, Path::new(&path)),
                            |link| {
                                apply_clip(Clip::Text(link.to_owned()));
                            },
                        );
                    }
                    Report::Region(rect) => {
                        if let Some(name) = &monitor {
                            state().lock().unwrap().last.insert(name.clone(), rect);
                        }
                    }
                }
            }
        }
        let _ = exited.join();
        release_capture(id);
        if edits_shortcuts {
            shortcut_editor_closed();
        }
        // A child may have changed settings the menu shows, or the quick-copy shortcut (the
        // settings window does).
        tray::refresh();
    })
}

fn release_capture(id: u32) {
    state().lock().unwrap().capturing.finish_selection(id);
}


/// A child waiting for its image. Closing an unused input ends the child, and the
/// waiter reaps it without blocking the capture thread or AppKit.
pub(crate) struct PreparedChild {
    process: Option<(Child, Option<PipeReader>)>,
}

impl PreparedChild {
    pub(crate) fn start(arg: &str) -> Option<Self> {
        let process = if STATE.get().is_some_and(|state| state.lock().unwrap().tray) {
            let (child, reports) = spawn(&[arg])?;
            (child, Some(reports))
        } else {
            let mut command = Command::new(std::env::current_exe().ok()?);
            command.arg(arg).stdin(Stdio::piped());
            // A standalone capture forwards its coordinator's report pipe.
            let spawned = if let Some(writer) = REPORT_WRITER.get() {
                let guard = writer.lock().unwrap();
                unsafe { inherit_report_fd(&mut command, guard.as_raw_fd()) };
                command.spawn()
            } else {
                command.env_remove(REPORT_FD_ENV).spawn()
            };
            let child = spawned.map_err(|error| eprintln!("Could not start {arg}: {error}")).ok()?;
            (child, None)
        };
        crate::trace("child-prepared");
        Some(Self { process: Some(process) })
    }

    pub(crate) fn send(mut self, image: RgbaImage, anchor: (i32, i32)) {
        let (mut child, reports) = self.process.take().unwrap();
        let (w, h) = image.dimensions();
        let handoff = Handoff { image, name: crate::protocol::CAPTURE.to_owned(), anchor, previous: 0 };
        let span = crate::debug::span("unix.handoff_write");
        let mut ok = false;
        if let Some(mut stdin) = child.stdin.take() {
            match handoff.write(&mut stdin) {
                Ok(()) => ok = true,
                Err(error) => eprintln!("Could not send the capture to its window: {error}"),
            }
        }
        span.finish_with(|| format!("{w}x{h} ok={ok}"));
        crate::trace("handoff-sent");
        if reports.is_some() {
            listen(child, reports, None, false);
        } else {
            std::thread::spawn(move || { let _ = child.wait(); });
        }
    }
}

impl Drop for PreparedChild {
    fn drop(&mut self) {
        if let Some((mut child, reports)) = self.process.take() {
            drop(child.stdin.take());
            drop(reports);
            std::thread::spawn(move || { let _ = child.wait(); });
        }
    }
}

/// Starts a save dialog or editor and sends it the capture.
pub(crate) fn hand_to(arg: &str, image: RgbaImage, anchor: (i32, i32)) {
    if let Some(child) = PreparedChild::start(arg) {
        child.send(image, anchor);
    }
}


// ---- GPUI processes ---------------------------------------------------------------------------------

/// Tracks standalone editor clipboard writes and off-UI-thread after-capture workers so a slow
/// command cannot overwrite a newer copy or OCR result, and app quit waits for in-flight workers
/// instead of killing an upload or leaking its temporary PNG.
struct StandaloneAfter {
    generation: AtomicU64,
    workers: Mutex<Vec<StandaloneAfterWorker>>,
}

struct StandaloneAfterWorker {
    generation: u64,
    handle: std::thread::JoinHandle<()>,
    /// Printed link awaiting clipboard delivery by either the live task or quit hook.
    pending_link: Arc<Mutex<Option<String>>>,
}

impl StandaloneAfter {
    const fn new() -> Self {
        Self { generation: AtomicU64::new(0), workers: Mutex::new(Vec::new()) }
    }

    fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::Relaxed) == generation
    }

    /// Runs `run` with `command` on a worker thread. Any printed link is stored in the returned
    /// slot and signaled on `done_rx`; failures go to `on_error` on the worker thread.
    fn spawn(
        &self,
        command: String,
        generation: Option<u64>,
        run: impl FnOnce(&str) -> Result<Option<String>, String> + Send + 'static,
        on_error: impl FnOnce(String) + Send + 'static,
    ) -> (u64, Arc<Mutex<Option<String>>>, async_channel::Receiver<()>) {
        let generation = generation.unwrap_or_else(|| self.next_generation());
        let pending_link: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let worker_link = Arc::clone(&pending_link);
        let (done_tx, done_rx) = async_channel::bounded::<()>(1);
        let handle = std::thread::spawn(move || match run(&command) {
            Ok(Some(link)) => {
                *worker_link.lock().unwrap() = Some(link);
                let _ = done_tx.try_send(());
            }
            Ok(None) => {}
            Err(error) => on_error(error),
        });
        let mut workers = self.workers.lock().unwrap();
        workers.retain(|worker| !worker.handle.is_finished());
        workers.push(StandaloneAfterWorker {
            generation,
            handle,
            pending_link: Arc::clone(&pending_link),
        });
        (generation, pending_link, done_rx)
    }

    /// Claims the link from `pending_link` only if `generation` is still the latest clipboard write.
    fn take_if_current(&self, generation: u64, pending_link: &Mutex<Option<String>>) -> Option<String> {
        let link = pending_link.lock().unwrap().take()?;
        self.is_current(generation).then_some(link)
    }

    /// Joins all tracked workers and returns the newest undelivered link if still current.
    fn finish_all(&self) -> Option<String> {
        let workers = std::mem::take(&mut *self.workers.lock().unwrap());
        let mut latest: Option<(u64, String)> = None;
        for worker in workers {
            let _ = worker.handle.join();
            if let Some(link) = worker.pending_link.lock().unwrap().take()
                && latest.as_ref().is_none_or(|(latest_gen, _)| worker.generation > *latest_gen)
            {
                latest = Some((worker.generation, link));
            }
        }
        latest.and_then(|(generation, link)| self.is_current(generation).then_some(link))
    }
}

static STANDALONE_AFTER: StandaloneAfter = StandaloneAfter::new();

