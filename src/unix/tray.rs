//! Tray icons, global hotkeys, start-at-login, macOS Dock policy, and OS display helpers.

use super::capture::{notify, reveal, start_capture};
use super::editor::{edit_clipboard, open_image, open_shortcut_editor};
use super::*;

pub(super) use backend::{refresh, run, window_child};

/// Registers `accelerator` as the capture shortcut, replacing the current one.
fn set_hotkey(accelerator: &str) -> Result<(), String> {
    register_main(&mut state().lock().unwrap(), accelerator)
}

fn register_main(state: &mut State, accelerator: &str) -> Result<(), String> {
    let hotkey: HotKey = accelerator.parse().map_err(|e| format!("{e}"))?;
    let manager = state.hotkeys.as_ref().ok_or("no global hotkeys in this session")?;
    if let Some(old) = state.hotkey.take() {
        let _ = manager.unregister(old);
    }
    manager.register(hotkey).map_err(|e| format!("{e}"))?;
    state.hotkey = Some(hotkey);
    Ok(())
}

pub fn hotkey_id() -> Option<u32> {
    state().lock().unwrap().hotkey.map(|h| h.id())
}

// ---- capture ------------------------------------------------------------------------------------

/// The pointer in screen coordinates (points on macOS, pixels on Linux).
pub(crate) fn cursor() -> (i32, i32) {
    platform::cursor().unwrap_or((0, 0))
}


// ---- start at login --------------------------------------------------------------------------------

/// The command that starts this copy: the AppImage when running from one, else this exe.
fn launch_path() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok())
}

fn login_item() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(if cfg!(target_os = "macos") {
        home.join("Library/LaunchAgents/dev.micr.enquadre.plist")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"))
            .join("autostart/enquadre.desktop")
    })
}

/// On when the login item exists and starts this copy (moving the app turns it off).
pub fn starts_at_login() -> bool {
    let (Some(item), Some(exe)) = (login_item(), launch_path()) else {
        return false;
    };
    #[cfg(target_os = "macos")]
    {
        Command::new("/usr/bin/plutil")
            .args(["-extract", "ProgramArguments.0", "raw", "-expect", "string", "-n", "-o", "-"])
            .arg(item)
            .output()
            .is_ok_and(|out| out.status.success() && out.stdout == exe.as_os_str().as_encoded_bytes())
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::fs::read_to_string(item).is_ok_and(|text| text.contains(&autostart_exec(&exe)))
    }
}

/// The autostart entry's Exec value. Inside a Flatpak the binary's path only exists in the
/// sandbox, so the entry starts the app through `flatpak run` instead.
#[cfg(not(target_os = "macos"))]
fn autostart_exec(exe: &std::path::Path) -> String {
    match std::env::var("FLATPAK_ID") {
        Ok(id) => format!("flatpak run {id}"),
        Err(_) => format!("\"{}\"", exe.to_string_lossy()),
    }
}

/// Turns Start at login on or off (the welcome window's switch).
pub(crate) fn set_start_at_login(on: bool) {
    if starts_at_login() != on {
        toggle_login();
    }
}

fn toggle_login() {
    let (Some(item), Some(exe)) = (login_item(), launch_path()) else {
        return;
    };
    if starts_at_login() {
        let _ = std::fs::remove_file(item);
        return;
    }
    let exe = exe.to_string_lossy();
    let text = if cfg!(target_os = "macos") {
        let exe = exe
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\r', "&#13;");
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>dev.micr.enquadre</string>
<key>ProgramArguments</key><array><string>{exe}</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
        )
    } else {
        #[cfg(not(target_os = "macos"))]
        let exe = autostart_exec(std::path::Path::new(&*exe));
        format!("[Desktop Entry]\nType=Application\nName=Enquadre\nExec={exe}\nX-GNOME-Autostart-enabled=true\n")
    };
    if let Some(dir) = item.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(item, text);
}

fn toggle_snap() {
    let _ = settings::update(|saved| saved.snap = !saved.snap);
}

// ---- tray ---------------------------------------------------------------------------------------------

/// The tray menu's entries, shared by both tray implementations.
#[derive(Clone, Copy)]
enum Item {
    Capture,
    Open,
    Paste,
    /// Capture after this many seconds.
    Delay(u8),
    Cursor,
    Snap,
    Magnifier,
    IconOnly,
    #[cfg(target_os = "macos")]
    DockIcon,
    Login,
    Settings,
    Update,
    /// Show last saved file.
    Reveal,
    Quit,
}

fn update_label(macos: bool) -> String {
    let guard = state().lock().unwrap();
    if guard.updating {
        return if macos { "Updating…".into() } else { "Updating...".into() };
    }
    match &guard.available_update {
        Some(release) if release.can_install() => format!("Update to v{}", release.version),
        Some(release) if macos => format!("Update Available (v{})…", release.version),
        Some(release) => format!("Update available (v{})...", release.version),
        None if macos => "Check for Updates".into(),
        None => "Check for updates".into(),
    }
}

fn activate(item: Item) {
    match item {
        Item::Capture => start_capture(settings::Trigger::Main, None),
        Item::Reveal => match settings::load().last_save.filter(|path| path.exists()) {
            Some(path) => reveal(&path),
            None => notify("Nothing saved yet."),
        },
        Item::Open => open_image(),
        Item::Paste => edit_clipboard(),
        Item::Delay(seconds) => start_capture(settings::Trigger::Main, Some(seconds)),
        Item::Cursor => {
            let _ = settings::update(|saved| saved.cursor = !saved.cursor);
        }
        Item::Snap => toggle_snap(),
        Item::Magnifier => {
            let _ = settings::update(|saved| saved.magnifier = !saved.magnifier);
        }
        Item::IconOnly => {
            let _ = settings::update(|saved| saved.icon_only = !saved.icon_only);
        }
        #[cfg(target_os = "macos")]
        Item::DockIcon => {
            let _ = settings::update(|saved| saved.dock_icon = !saved.dock_icon);
            notify_dock_icon_changed();
        }
        Item::Login => toggle_login(),
        // The tray refreshes its checkmarks when the window closes (see `listen`).
        Item::Settings => open_shortcut_editor("--settings"),
        Item::Update => {
            let (existing, updating) = {
                let guard = state().lock().unwrap();
                (guard.available_update.clone(), guard.updating)
            };
            if updating {
                // Already installing on a worker thread.
            } else if let Some(release) = existing {
                if release.can_install() {
                    begin_update(release, None);
                } else {
                    crate::update::open_release_page(&release.url);
                }
            } else {
                let mut guard = state().lock().unwrap();
                if !guard.checking_updates {
                    guard.checking_updates = true;
                    drop(guard);
                    std::thread::spawn(|| {
                        let outcome = crate::update::check_latest();
                        {
                            let mut guard = state().lock().unwrap();
                            guard.checking_updates = false;
                            if let Ok(crate::update::CheckResult::UpdateAvailable(ref release)) = outcome {
                                guard.available_update = Some(release.clone());
                            }
                        }
                        match outcome {
                            Ok(crate::update::CheckResult::UpdateAvailable(release)) => {
                                refresh();
                                if release.can_install() {
                                    notify(&format!(
                                        "Enquadre v{} is available. Choose Update to v{} from the menu.",
                                        release.version, release.version
                                    ));
                                } else {
                                    notify(&format!(
                                        "Enquadre v{} is available. Choose Update available in the tray menu to download.",
                                        release.version
                                    ));
                                }
                            }
                            Ok(crate::update::CheckResult::UpToDate) => {
                                notify(&format!("Enquadre {} is up to date.", env!("CARGO_PKG_VERSION")));
                            }
                            Err(error) => notify(&format!("Could not check for updates: {error}")),
                        }
                    });
                }
            }
        }
        Item::Quit => {
            if state().lock().unwrap().updating {
                notify("Enquadre is finishing an update.");
                return;
            }
            crate::debug::shutdown();
            std::process::exit(0);
        }
    }
    refresh();
}

fn on_hotkey(event: global_hotkey::GlobalHotKeyEvent) {
    if event.state != global_hotkey::HotKeyState::Pressed {
        return;
    }
    let ids = {
        let state = state().lock().unwrap();
        [state.hotkey, state.copy_hotkey, state.save_hotkey].map(|h| h.map(|h| h.id()))
    };
    let trigger = match ids.iter().position(|id| *id == Some(event.id)) {
        Some(0) => settings::Trigger::Main,
        Some(1) => settings::Trigger::Copy,
        Some(2) => settings::Trigger::Save,
        _ => return,
    };
    #[cfg(target_os = "macos")]
    if crate::tracing() {
        unsafe extern "C" {
            fn mach_absolute_time() -> u64;
        }
        eprintln!("hotkey-ticks {}", unsafe { mach_absolute_time() });
    }
    crate::trace("hotkey-received");
    start_capture(trigger, None);
}

/// Restores the main shortcut and reloads the quick shortcuts after settings changes.
pub(super) fn register_shortcuts(state: &mut State, saved: settings::Settings) {
    if !state.tray || state.hotkeys.is_none() {
        return;
    }
    if state.hotkey.is_none() {
        let main = saved.hotkey.clone().unwrap_or_else(|| DEFAULT_HOTKEY.to_owned());
        if register_main(state, &main).is_err() {
            // The default stands in until Settings gets a shortcut that works. Startup opens
            // Settings when the saved one is taken, so closing it without a fix ends up here too.
            let label = crate::shortcuts::hotkey_label;
            let message = if main != DEFAULT_HOTKEY && register_main(state, DEFAULT_HOTKEY).is_ok() {
                format!("The capture shortcut {} is taken, so {} captures for now. Choose another in Settings.", label(&main), label(DEFAULT_HOTKEY))
            } else {
                format!("The capture shortcut {} is taken now. Choose another in Settings.", label(&main))
            };
            notify(&message);
        }
    }
    let Some(manager) = state.hotkeys.as_ref() else { return };
    for (slot, trigger, quick) in [
        (&mut state.copy_hotkey, settings::Trigger::Copy, saved.quick_copy),
        (&mut state.save_hotkey, settings::Trigger::Save, saved.quick_save),
    ] {
        if let Some(old) = slot.take() {
            let _ = manager.unregister(old);
        }
        if quick != settings::Quick::Own {
            continue;
        }
        let Some(keys) = crate::shortcuts::quick_accelerator(&saved, trigger) else { continue };
        match keys.parse::<HotKey>().map_err(|e| e.to_string()).and_then(|h| manager.register(h).map(|()| h).map_err(|e| e.to_string())) {
            Ok(hotkey) => *slot = Some(hotkey),
            Err(error) => eprintln!("The quick shortcut {keys} is unavailable: {error}"),
        }
    }
}

/// Releases shortcuts until every shortcut editor has closed.
pub(super) fn suspend_shortcuts() {
    let mut state = state().lock().unwrap();
    let state = &mut *state;
    state.shortcut_editors += 1;
    let Some(manager) = state.hotkeys.as_ref() else { return };
    for hotkey in [state.hotkey.take(), state.copy_hotkey.take(), state.save_hotkey.take()].into_iter().flatten() {
        let _ = manager.unregister(hotkey);
    }
}

/// One tray per user: a second copy would fight the first over the shortcut. The lock is held
/// for the life of the process.
fn single_instance() -> Option<std::fs::File> {
    let path = settings::file().with_file_name("tray.lock");
    let _ = std::fs::create_dir_all(path.parent()?);
    let file = std::fs::File::create(path).ok()?;
    if file.try_lock().is_ok() {
        return Some(file);
    }
    // After an in-place update relaunch, give the exiting tray a brief window to release its lock.
    if crate::update::waited_for_relaunch() {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
            if file.try_lock().is_ok() {
                return Some(file);
            }
        }
    }
    None
}

fn begin_update(
    release: crate::update::Release,
    request: Option<crate::update::TrayUpdateRequest>,
) {
    {
        let mut guard = state().lock().unwrap();
        if guard.updating {
            drop(guard);
            if let Some(req) = request {
                req.reply(Err("An update is already in progress."));
            }
            return;
        }
        guard.updating = true;
    }
    refresh();
    notify(&format!("Updating to Enquadre v{}...", release.version));
    std::thread::spawn(move || match crate::update::install_update(&release) {
        Ok(installed) => match crate::update::spawn_after_exit(&installed.outcome, std::process::id()) {
            Ok(()) => {
                crate::update::remove_tray_socket();
                if let Some(req) = request {
                    req.reply(Ok(()));
                }
                // Keep the exclusive update lock held until the OS reaps this process.
                std::mem::forget(installed);
                crate::debug::shutdown();
                std::process::exit(0);
            }
            Err(error) => {
                state().lock().unwrap().updating = false;
                refresh();
                notify(&format!("Update failed: {error}"));
                if let Some(req) = request {
                    req.reply(Err(&error));
                }
            }
        },
        Err(error) => {
            state().lock().unwrap().updating = false;
            refresh();
            notify(&format!("Update failed: {error}"));
            if let Some(req) = request {
                req.reply(Err(&error));
            }
        }
    });
}

fn start_tray() -> Option<std::fs::File> {
    let Some(lock) = single_instance() else {
        crate::debug::mark("tray.already_running");
        return None;
    };
    crate::update::cleanup_after_update();
    crate::update::start_tray_ipc(|req| {
        let release = req.release.clone();
        begin_update(release, Some(req));
    });
    {
        let mut state = state().lock().unwrap();
        state.tray = true;
        state.hotkeys = GlobalHotKeyManager::new().ok();
    }
    let saved = settings::load().hotkey.unwrap_or_else(|| DEFAULT_HOTKEY.to_owned());
    // Wayland has no global shortcuts, so there nothing can be taken.
    let global = state().lock().unwrap().hotkeys.is_some();
    // A taken saved shortcut opens Settings even though the default can stand in for it:
    // `register_shortcuts` registers the default (and says so) now, and again when Settings
    // closes without a fix.
    let taken = global && set_hotkey(&saved).is_err();
    register_shortcuts(&mut state().lock().unwrap(), settings::load());
    // First launch: the welcome window sets the shortcut; its exit (`listen`) registers it.
    if !settings::load().onboarded {
        open_shortcut_editor("--welcome");
    } else if taken {
        open_shortcut_editor("--settings");
    }
    crate::update::spawn_background_check(|release| {
        state().lock().unwrap().available_update = Some(release.clone());
        refresh();
        if release.can_install() {
            notify(&format!(
                "Enquadre v{} is available. Choose Update to v{} from the menu.",
                release.version, release.version
            ));
        } else {
            notify(&format!(
                "Enquadre v{} is available. Choose Update available in the tray menu to download.",
                release.version
            ));
        }
    });
    Some(lock)
}

fn capture_label() -> String {
    let accelerator = settings::load().hotkey.unwrap_or_else(|| DEFAULT_HOTKEY.to_owned());
    match hotkey_id() {
        Some(_) => format!("Capture ({})", crate::shortcuts::hotkey_label(&accelerator)),
        // On Wayland the desktop binds the key (to `Enquadre --capture`), not Enquadre.
        None => "Capture".to_owned(),
    }
}

/// The tray icon pixels: the Crop mark, square, `px` wide.
fn icon_pixels(px: u32, color_light: bool) -> crate::chrome::Sprite {
    crate::chrome::logo_colored(px, if color_light { "#e07a95" } else { "#000000" })
}

#[cfg(target_os = "linux")]
mod backend {
    //! Linux tray: a StatusNotifierItem through `ksni`, with no GTK.
    use super::*;
    use ksni::blocking::TrayMethods;

    struct Tray;

    static HANDLE: OnceLock<ksni::blocking::Handle<Tray>> = OnceLock::new();

    impl ksni::Tray for Tray {
        fn id(&self) -> String {
            "enquadre".into()
        }
        fn title(&self) -> String {
            "Enquadre".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            [22, 32, 48]
                .into_iter()
                .map(|px| {
                    let sprite = icon_pixels(px, true);
                    // ARGB32 in network byte order; the sprite is premultiplied RGBA.
                    let data = sprite
                        .rgba
                        .chunks_exact(4)
                        .flat_map(|p| {
                            let a = u32::from(p[3]);
                            let un = |c: u8| if a == 0 { 0 } else { (u32::from(c) * 255 / a).min(255) as u8 };
                            [p[3], un(p[0]), un(p[1]), un(p[2])]
                        })
                        .collect();
                    ksni::Icon { width: px as i32, height: px as i32, data }
                })
                .collect()
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            std::thread::spawn(|| activate(Item::Capture));
        }
        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;
            let saved = settings::load();
            let item = |label: String, which: Item| -> ksni::MenuItem<Self> {
                StandardItem {
                    label,
                    activate: Box::new(move |_: &mut Self| {
                        std::thread::spawn(move || activate(which));
                    }),
                    ..Default::default()
                }
                .into()
            };
            let check = |label: &str, checked: bool, which: Item| -> ksni::MenuItem<Self> {
                CheckmarkItem {
                    label: label.into(),
                    checked,
                    activate: Box::new(move |_: &mut Self| {
                        std::thread::spawn(move || activate(which));
                    }),
                    ..Default::default()
                }
                .into()
            };
            let mut entries = vec![
                item(capture_label(), Item::Capture),
                SubMenu {
                    label: "Delayed capture".into(),
                    submenu: [3, 5, 10]
                        .into_iter()
                        .map(|s| item(format!("In {s} seconds"), Item::Delay(s)))
                        .collect(),
                    ..Default::default()
                }
                .into(),
                item("Open image...".into(), Item::Open),
                item("Show last saved file".into(), Item::Reveal),
                item("Edit clipboard image".into(), Item::Paste),
                MenuItem::Separator,
                check("Snap to windows", saved.snap, Item::Snap),
                check("Magnifier", saved.magnifier, Item::Magnifier),
                check("Icon-only buttons", saved.icon_only, Item::IconOnly),
                check("Include cursor", saved.cursor, Item::Cursor),
                check("Start at login", starts_at_login(), Item::Login),
                item("Settings...".into(), Item::Settings),
            ];
            if !crate::update::install_method().is_managed() {
                entries.push(item(update_label(false), Item::Update));
            }
            entries.push(MenuItem::Separator);
            entries.push(item("Quit".into(), Item::Quit));
            entries
        }
    }

    /// Only the macOS tray has a Dock icon to hand over; see the macOS `window_child`.
    pub fn window_child(_open: bool) {}

    pub fn refresh() {
        if let Some(handle) = HANDLE.get() {
            handle.update(|_| {});
        }
    }

    pub fn run() {
        let Some(_lock) = start_tray() else {
            return;
        };
        match Tray.spawn() {
            Ok(handle) => {
                let _ = HANDLE.set(handle);
            }
            Err(error) => eprintln!("No system tray ({error}); use the shortcut to capture."),
        }
        let receiver = global_hotkey::GlobalHotKeyEvent::receiver();
        while let Ok(event) = receiver.recv() {
            on_hotkey(event);
        }
    }
}

#[cfg(target_os = "macos")]
const DOCK_ICON_NOTIFICATION: &str = "dev.micr.enquadre.dock-icon";

/// Applies the macOS Dock visibility policy on the main thread: Regular shows the Dock icon,
/// Accessory hides it while still allowing windows to activate and receive keyboard input.
#[cfg(target_os = "macos")]
pub(crate) fn apply_mac_activation_policy(show_dock: bool) {
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        let policy = if show_dock {
            NSApplicationActivationPolicy::Regular
        } else {
            NSApplicationActivationPolicy::Accessory
        };
        if app.activationPolicy() != policy {
            app.setActivationPolicy(policy);
        }
    }
}

/// Broadcasts a `dock-icon` preference change across Enquadre processes on macOS so the tray
/// and any open child windows (editor, settings, welcome, save) update immediately.
#[cfg(target_os = "macos")]
pub(crate) fn notify_dock_icon_changed() {
    use objc2_core_foundation::{CFNotificationCenter, CFString};
    let Some(center) = CFNotificationCenter::darwin_notify_center() else {
        return;
    };
    let name = CFString::from_static_str(DOCK_ICON_NOTIFICATION);
    unsafe {
        center.post_notification(Some(&name), std::ptr::null(), None, true);
    }
}

/// Registers a one-time Darwin notification observer on macOS that invokes `on_change` on the
/// main queue whenever any Enquadre process toggles `dock-icon`.
#[cfg(target_os = "macos")]
pub(crate) fn observe_dock_icon_changes(on_change: fn()) {
    use objc2_core_foundation::{
        CFDictionary, CFNotificationCenter, CFNotificationName, CFNotificationSuspensionBehavior,
        CFString,
    };
    use std::ffi::c_void;
    use std::sync::Once;

    static CALLBACK: OnceLock<fn()> = OnceLock::new();
    static REGISTERED: Once = Once::new();
    let _ = CALLBACK.set(on_change);
    REGISTERED.call_once(|| {
        unsafe extern "C-unwind" fn handle(
            _center: *mut CFNotificationCenter,
            _observer: *mut c_void,
            _name: *const CFNotificationName,
            _object: *const c_void,
            _user_info: *const CFDictionary,
        ) {
            if let Some(&callback) = CALLBACK.get() {
                dispatch2::DispatchQueue::main().exec_async(callback);
            }
        }
        let Some(center) = CFNotificationCenter::darwin_notify_center() else {
            return;
        };
        let name = CFString::from_static_str(DOCK_ICON_NOTIFICATION);
        unsafe {
            center.add_observer(
                &CALLBACK as *const _ as *const c_void,
                Some(handle),
                Some(&name),
                std::ptr::null(),
                CFNotificationSuspensionBehavior::DeliverImmediately,
            );
        }
    });
}

/// Syncs a live macOS child window process's Dock icon and window minimizability with the
/// saved `dock_icon` setting. Disabling minimization (and restoring any minimized window)
/// prevents windows from being stranded when no Dock icon exists to restore them.
#[cfg(target_os = "macos")]
pub(crate) fn sync_mac_child_dock_policy() {
    use objc2_app_kit::{NSApplication, NSWindowStyleMask};
    let show = settings::load().dock_icon;
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let was_active = app.isActive();
    let windows = app.windows();
    for i in 0..windows.count() {
        let window = windows.objectAtIndex(i);
        let mask = window.styleMask();
        let updated = if show {
            if mask.0 & NSWindowStyleMask::Titled.0 != 0 {
                NSWindowStyleMask(mask.0 | NSWindowStyleMask::Miniaturizable.0)
            } else {
                mask
            }
        } else {
            if window.isMiniaturized() {
                window.deminiaturize(None);
            }
            NSWindowStyleMask(mask.0 & !NSWindowStyleMask::Miniaturizable.0)
        };
        if updated != mask {
            window.setStyleMask(updated);
        }
    }
    apply_mac_activation_policy(show);
    if was_active {
        app.activateIgnoringOtherApps(true);
    }
}

#[cfg(target_os = "macos")]
mod backend {
    //! macOS tray: a menu bar item through `tray-icon`, plus an opt-in Dock icon (hidden by
    //! default) whose click captures and whose right-click menu mirrors the tray menu.
    //! Menu and hotkey handlers run on the main thread, so the menu items (which AppKit only
    //! allows there) live in a thread-local.
    use super::*;
    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::{NSApplication, NSApplicationDelegate, NSMenu};
    use std::cell::{Cell, RefCell};
    use tray_icon::{
        TrayIconBuilder,
        menu::{CheckMenuItem, ContextMenu, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    };

    struct Items {
        capture: MenuItem,
        snap: CheckMenuItem,
        magnifier: CheckMenuItem,
        icon_only: CheckMenuItem,
        cursor: CheckMenuItem,
        dock_icon: CheckMenuItem,
        login: CheckMenuItem,
        update: Option<MenuItem>,
        ids: Vec<(tray_icon::menu::MenuId, Item)>,
    }

    /// Set once this process is the tray, which owns the opt-in Dock icon.
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    thread_local! {
        static ITEMS: RefCell<Option<Items>> = const { RefCell::new(None) };
        static ICON: RefCell<Option<tray_icon::TrayIcon>> = const { RefCell::new(None) };
        /// The Dock icon's menu: the tray menu's items without Quit, which the Dock adds itself.
        static DOCK_MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
        /// Number of open child processes that own an interactive window (editor, settings, welcome, save).
        static OPEN: Cell<usize> = const { Cell::new(0) };
    }

    fn sync_dock_policy() {
        let show = settings::load().dock_icon && OPEN.with(Cell::get) == 0;
        apply_mac_activation_policy(show);
    }

    define_class!(
        /// The application delegate, for the Dock icon's click and menu.
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "EnquadreAppDelegate"]
        struct AppDelegate;

        unsafe impl NSObjectProtocol for AppDelegate {}

        unsafe impl NSApplicationDelegate for AppDelegate {
            /// A click on the Dock icon while running starts a capture, like a left click on
            /// the Windows tray icon.
            #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
            fn should_handle_reopen(&self, _app: &NSApplication, _visible: bool) -> bool {
                activate(Item::Capture);
                false
            }

            #[unsafe(method_id(applicationDockMenu:))]
            fn dock_menu(&self, _app: &NSApplication) -> Option<Retained<NSMenu>> {
                DOCK_MENU.with_borrow(|menu| {
                    let menu = menu.as_ref()?;
                    // SAFETY: muda's NSMenu lives as long as `menu`, which the thread-local keeps.
                    unsafe { Retained::retain(menu.ns_menu() as *mut NSMenu) }
                })
            }
        }
    );

    /// When the opt-in Dock icon is enabled, child processes with a window (editor, settings,
    /// welcome, save) show their own Dock icon. While any is open the tray hides its own, so the
    /// Dock shows one Enquadre icon at a time. When `dock_icon` is off (the default), both the
    /// tray and its window children stay Accessory with no Dock icon.
    pub fn window_child(open: bool) {
        if !RUNNING.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        // Counted and applied together on the main queue, so changes from different listener
        // threads take effect in the order they are counted.
        dispatch2::DispatchQueue::main().exec_async(move || {
            let before = OPEN.with(Cell::get);
            OPEN.with(|count| count.set(if open { before + 1 } else { before.saturating_sub(1) }));
            sync_dock_policy();
        });
    }

    /// Menu state can only change on the main thread; reports arrive on reader threads, which
    /// hop over through GCD.
    pub fn refresh() {
        if MainThreadMarker::new().is_none() {
            dispatch2::DispatchQueue::main().exec_async(refresh);
            return;
        }
        let saved = settings::load();
        ITEMS.with_borrow(|items| {
            if let Some(items) = items {
                items.capture.set_text(capture_label());
                items.snap.set_checked(saved.snap);
                items.magnifier.set_checked(saved.magnifier);
                items.icon_only.set_checked(saved.icon_only);
                items.cursor.set_checked(saved.cursor);
                items.dock_icon.set_checked(saved.dock_icon);
                items.login.set_checked(starts_at_login());
                if let Some(update) = &items.update {
                    update.set_text(update_label(true));
                }
            }
        });
        sync_dock_policy();
    }

    pub fn run() {
        // Before `start_tray`, which may already open the welcome window.
        RUNNING.store(true, std::sync::atomic::Ordering::SeqCst);
        let Some(_lock) = start_tray() else {
            return;
        };
        let mtm = MainThreadMarker::new().expect("the tray runs on the main thread");
        let app = NSApplication::sharedApplication(mtm);
        // Any window child opened by `start_tray` has already queued its `OPEN` increment on the
        // main queue, which runs once the run loop starts, right after this.
        sync_dock_policy();
        observe_dock_icon_changes(refresh);
        // NSApplication holds its delegate weakly; this one lives as long as the process.
        let delegate: Retained<AppDelegate> = unsafe { msg_send![AppDelegate::alloc(mtm), init] };
        app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        std::mem::forget(delegate);

        let menu = Menu::new();
        let capture = MenuItem::new(capture_label(), true, None);
        let open = MenuItem::new("Open Image…", true, None);
        let reveal = MenuItem::new("Show Last Saved File in Finder", true, None);
        let paste = MenuItem::new("Edit Clipboard Image", true, None);
        let delays: Vec<MenuItem> = [3, 5, 10]
            .into_iter()
            .map(|s| MenuItem::new(format!("In {s} Seconds"), true, None))
            .collect();
        let delayed = tray_icon::menu::Submenu::with_items(
            "Delayed Capture",
            true,
            &delays.iter().map(|i| i as &dyn tray_icon::menu::IsMenuItem).collect::<Vec<_>>(),
        )
        .expect("submenu");
        let saved = settings::load();
        let cursor = CheckMenuItem::new("Include Cursor", true, saved.cursor, None);
        let snap = CheckMenuItem::new("Snap to windows", true, saved.snap, None);
        let magnifier = CheckMenuItem::new("Magnifier", true, saved.magnifier, None);
        let icon_only = CheckMenuItem::new("Icon-Only Buttons", true, saved.icon_only, None);
        let dock_icon = CheckMenuItem::new("Show Dock icon", true, saved.dock_icon, None);
        let login = CheckMenuItem::new("Start at Login", true, starts_at_login(), None);
        let settings_file = MenuItem::new("Settings…", true, None);
        let update = (!crate::update::install_method().is_managed())
            .then(|| MenuItem::new(update_label(true), true, None));
        let quit = MenuItem::new("Quit Enquadre", true, None);
        let append_shared = |target: &Menu| {
            let _ = target.append_items(&[
                &capture,
                &delayed,
                &open,
                &reveal,
                &paste,
                &PredefinedMenuItem::separator(),
                &snap,
                &magnifier,
                &icon_only,
                &cursor,
                &dock_icon,
                &login,
                &settings_file,
            ]);
            if let Some(ref update_item) = update {
                let _ = target.append_items(&[update_item as &dyn tray_icon::menu::IsMenuItem]);
            }
        };
        append_shared(&menu);
        let _ = menu.append_items(&[&PredefinedMenuItem::separator(), &quit]);
        // The same items in the Dock menu (muda keeps one NSMenuItem per menu, all reporting
        // the same id), without the separator and Quit at the end.
        let dock = Menu::new();
        append_shared(&dock);
        DOCK_MENU.set(Some(dock));
        let mut ids = vec![
            (capture.id().clone(), Item::Capture),
            (open.id().clone(), Item::Open),
            (reveal.id().clone(), Item::Reveal),
            (paste.id().clone(), Item::Paste),
            (snap.id().clone(), Item::Snap),
            (cursor.id().clone(), Item::Cursor),
            (delays[0].id().clone(), Item::Delay(3)),
            (delays[1].id().clone(), Item::Delay(5)),
            (delays[2].id().clone(), Item::Delay(10)),
            (magnifier.id().clone(), Item::Magnifier),
            (icon_only.id().clone(), Item::IconOnly),
            (dock_icon.id().clone(), Item::DockIcon),
            (login.id().clone(), Item::Login),
            (settings_file.id().clone(), Item::Settings),
            (quit.id().clone(), Item::Quit),
        ];
        if let Some(ref update_item) = update {
            ids.push((update_item.id().clone(), Item::Update));
        }
        ITEMS.set(Some(Items { capture, snap, magnifier, icon_only, cursor, dock_icon, login, update, ids }));

        // A template image: macOS tints it to match the menu bar.
        let sprite = icon_pixels(44, false);
        let icon = tray_icon::Icon::from_rgba(sprite.rgba, sprite.width, sprite.height).ok();
        let tray = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("Enquadre");
        let tray = match icon {
            Some(icon) => tray.with_icon_templated(icon),
            None => tray,
        };
        ICON.set(tray.build().ok());

        MenuEvent::set_event_handler(Some(std::sync::Arc::new(|event: MenuEvent| {
            let which = ITEMS.with_borrow(|items| {
                items
                    .as_ref()
                    .and_then(|items| items.ids.iter().find(|(id, _)| *id == event.id).map(|(_, w)| *w))
            });
            if let Some(which) = which {
                activate(which);
            }
        })));
        global_hotkey::GlobalHotKeyEvent::set_event_handler(Some(on_hotkey));
        crate::mac_overlay::prewarm(mtm);
        app.run();
    }
}

#[cfg(target_os = "linux")]
pub(super) mod platform {
    /// The pointer on X11; Wayland doesn't share it, so captures there use the first monitor.
    pub fn cursor() -> Option<(i32, i32)> {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::ConnectionExt;
        let (conn, screen) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots.get(screen)?.root;
        let reply = conn.query_pointer(root).ok()?.reply().ok()?;
        Some((reply.root_x.into(), reply.root_y.into()))
    }

}

#[cfg(target_os = "macos")]
pub(super) mod platform {
    use objc2_app_kit::{NSEvent, NSScreen};
    use objc2::MainThreadMarker;

    pub fn notify(message: &str) {
        use block2::RcBlock;
        use objc2::runtime::Bool;
        use objc2_foundation::{NSBundle, NSError, NSString, NSUUID, ns_string};
        use objc2_user_notifications::{
            UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest, UNUserNotificationCenter,
        };

        // UserNotifications requires an app bundle. A standalone executable reports to stderr.
        if NSBundle::mainBundle().bundleIdentifier().is_none() {
            return;
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(ns_string!("Enquadre"));
        content.setBody(&NSString::from_str(message));
        let id = NSUUID::UUID().UUIDString();
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let (sent, delivered) = std::sync::mpsc::channel();
        // Provisional delivery goes to Notification Center quietly until the user chooses banners.
        center.requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Provisional,
            &RcBlock::new(move |granted: Bool, _: *mut NSError| {
                if !granted.as_bool() {
                    let _ = sent.send(());
                    return;
                }
                let sent = sent.clone();
                UNUserNotificationCenter::currentNotificationCenter().addNotificationRequest_withCompletionHandler(
                    &request,
                    Some(&RcBlock::new(move |_: *mut NSError| { let _ = sent.send(()); })),
                );
            }),
        );
        // A standalone capture exits when its worker returns. Give the notification daemon a
        // chance to accept the request before that happens, without blocking AppKit's main loop.
        if MainThreadMarker::new().is_none() {
            let _ = delivered.recv_timeout(std::time::Duration::from_secs(2));
        }
    }

    /// Visible windows of other processes, front to back, as (x, y, width, height) in points
    /// with a top-left origin. One window-list call: `xcap`'s windows look the whole list up
    /// again for every property, which took about 100 ms per capture.
    pub fn windows() -> Vec<(i32, i32, i32, i32)> {
        use objc2::runtime::AnyObject;
        use objc2_core_graphics::{CGWindowListCopyWindowInfo, CGWindowListOption};
        use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, ns_string};
        let options = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
        let Some(list) = CGWindowListCopyWindowInfo(options, 0) else {
            return Vec::new();
        };
        // CFArray and CFDictionary are toll-free bridged to their Foundation counterparts.
        let list: &NSArray<NSDictionary<NSString, AnyObject>> =
            unsafe { &*(objc2_core_foundation::CFRetained::as_ptr(&list).as_ptr() as *const _) };
        let number = |d: &NSDictionary<NSString, AnyObject>, key: &NSString| {
            d.objectForKey(key).and_then(|v| v.downcast::<NSNumber>().ok()).map(|n| n.doubleValue())
        };
        let own = f64::from(std::process::id());
        list.iter()
            .filter_map(|w| {
                // Windows hidden from capture (sharing state 0) and the menu bar's status
                // indicator are not what the pointer is over.
                if number(&w, ns_string!("kCGWindowOwnerPID"))? == own
                    || number(&w, ns_string!("kCGWindowSharingState"))? == 0.
                    || number(&w, ns_string!("kCGWindowAlpha")).unwrap_or(1.) == 0.
                {
                    return None;
                }
                let name = w.objectForKey(ns_string!("kCGWindowName")).and_then(|v| v.downcast::<NSString>().ok());
                if name.is_some_and(|n| n.to_string() == "StatusIndicator") {
                    return None;
                }
                let bounds = w.objectForKey(ns_string!("kCGWindowBounds"))?.downcast::<NSDictionary>().ok()?;
                let bounds: &NSDictionary<NSString, AnyObject> = unsafe { &*(&*bounds as *const NSDictionary as *const _) };
                Some((
                    number(bounds, ns_string!("X"))? as i32,
                    number(bounds, ns_string!("Y"))? as i32,
                    number(bounds, ns_string!("Width"))? as i32,
                    number(bounds, ns_string!("Height"))? as i32,
                ))
            })
            .collect()
    }

    /// Native screen origins are global; GPUI's Mac display bounds are screen-local.
    pub fn screen_geometry(anchor: (i32, i32)) -> Option<(gpui::Bounds<gpui::Pixels>, f32)> {
        use gpui::{Bounds, point, px, size};
        let screens = NSScreen::screens(MainThreadMarker::new()?);
        let height = screens.firstObject()?.frame().size.height;
        let bounds = |screen: &NSScreen| {
            let frame = screen.frame();
            Bounds::new(
                point(px(frame.origin.x as f32), px((height - frame.origin.y - frame.size.height) as f32)),
                size(px(frame.size.width as f32), px(frame.size.height as f32)),
            )
        };
        let geometry = |screen: &NSScreen| (bounds(screen), screen.backingScaleFactor() as f32);
        screens.iter().map(|s| geometry(&s))
            .find(|(b, _)| b.contains(&point(px(anchor.0 as f32), px(anchor.1 as f32))))
            .or_else(|| screens.firstObject().map(|s| geometry(&s)))
    }

    /// The pointer in points with a top-left origin, matching `xcap`'s monitor coordinates
    /// (AppKit measures from the bottom-left of the primary screen).
    pub fn cursor() -> Option<(i32, i32)> {
        let location = NSEvent::mouseLocation();
        let mtm = MainThreadMarker::new()?;
        let height = NSScreen::screens(mtm).firstObject()?.frame().size.height;
        Some((location.x as i32, (height - location.y) as i32))
    }
}

