//! The tray icon and its menu, Start with Windows, and the tray process's message loop.

use super::*;

/// Timer id for delayed capture on the tray window.
pub(super) const DELAY_TIMER: usize = 7;
/// Start with Windows: a value under the current user's Run key (no admin rights needed) that
/// launches this exe. It counts as on only when it points at this copy, so moving the portable
/// exe shows it off until it is turned on again from the new place.
pub(super) const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

pub(super) fn startup_command() -> Option<Vec<u16>> {
    let exe = std::env::current_exe().ok()?;
    Some(text16(&format!("\"{}\"", exe.display())))
}

pub(crate) fn starts_with_windows() -> bool {
    use windows_sys::Win32::System::Registry::*;
    let Some(expected) = startup_command() else {
        return false;
    };
    let mut value = vec![0u16; 2048];
    let mut size = (value.len() * 2) as u32;
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            w!("Enquadre"),
            RRF_RT_REG_SZ,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut size,
        )
    } == 0;
    found && value[..size as usize / 2] == expected[..]
}

/// Turns Start with Windows on or off (the welcome window's switch).
pub(crate) fn set_start_with_windows(on: bool) {
    if starts_with_windows() != on {
        toggle_startup();
    }
}

pub(super) fn toggle_startup() {
    use windows_sys::Win32::System::Registry::*;
    let result = unsafe {
        if starts_with_windows() {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, w!("Enquadre"))
        } else {
            match startup_command() {
                Some(command) => RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    RUN_KEY,
                    w!("Enquadre"),
                    REG_SZ,
                    command.as_ptr().cast(),
                    (command.len() * 2) as u32,
                ),
                None => 1,
            }
        }
    };
    if result != 0 {
        alert(null_mut(), "Could not change the Start with Windows setting.");
    }
}

/// Tray menu toggles. During a capture M and W change these through `Selector`.
pub(super) fn toggle_magnifier() {
    let on = !settings::load().magnifier;
    let _ = settings::update(|saved| saved.magnifier = on);
}

pub(super) fn toggle_snap() {
    let snap = !settings::load().snap;
    if let Err(error) = settings::update(|saved| saved.snap = snap) {
        alert(null_mut(), &format!("Could not save the setting. {error}"));
    }
}

pub(super) fn tray_icon(hwnd: HWND, message: u32) -> bool {
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: TRAY,
        hIcon: APP.with(|app| app.borrow().icon),
        ..Default::default()
    };
    let tip = text16("Enquadre");
    icon.szTip[..tip.len()].copy_from_slice(&tip);
    unsafe { Shell_NotifyIconW(message, &icon) != 0 }
}

/// Makes the tray menu dark like the editor. uxtheme's SetPreferredAppMode (ordinal 135) and
/// FlushMenuThemes (136) have no names in the SDK but are how Windows 10 1903+ and 11 apps get
/// dark popup menus; on older systems the lookups fail and menus stay light.
pub(super) fn dark_menus() {
    unsafe {
        let uxtheme = LoadLibraryW(w!("uxtheme.dll"));
        if uxtheme.is_null() {
            return;
        }
        if let Some(set_mode) = GetProcAddress(uxtheme, 135 as _) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            set_mode(2); // ForceDark
        }
        if let Some(flush) = GetProcAddress(uxtheme, 136 as _) {
            let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
            flush();
        }
    }
}

/// Upper bound on how long a saved-file balloon is treated as active if Explorer never delivers
/// `NIN_BALLOONTIMEOUT` (for example under Focus Assist).
const BALLOON_ACTIVE_WINDOW: std::time::Duration = std::time::Duration::from_secs(15);

/// Process-owned queue for update-check results; `UPDATE_CHECKED` only wakes the tray window so
/// external processes posting `WM_APP` messages can never pass arbitrary pointers to the tray.
static UPDATE_RESULTS: std::sync::Mutex<
    std::collections::VecDeque<(bool, Result<crate::update::CheckResult, String>)>,
> = std::sync::Mutex::new(std::collections::VecDeque::new());

static UPDATE_INSTALLS: std::sync::Mutex<
    std::collections::VecDeque<(
        crate::update::Release,
        Option<String>,
        Result<crate::update::InstalledUpdate, String>,
    )>,
> = std::sync::Mutex::new(std::collections::VecDeque::new());

fn file_balloon_active() -> bool {
    APP.with(|app| {
        let app = app.borrow();
        matches!(app.notified, Some(NotificationTarget::File(_)))
            && app.balloon_shown_at.is_some_and(|shown| shown.elapsed() < BALLOON_ACTIVE_WINDOW)
    })
}

/// A short, silent notification from the tray icon, skipped when tray notifications are off.
/// Realtime: Windows drops it rather than queueing it in the notification center when it can't
/// show it right away.
pub(super) fn notify(message: &str) {
    if !settings::load().notifications {
        return;
    }
    if show_notification(message) {
        APP.with(|app| {
            let mut app = app.borrow_mut();
            app.notified = None;
            app.balloon_shown_at = Some(std::time::Instant::now());
        });
    }
}

/// A notification about the saved file `path`; clicking it shows the file in Explorer. Skipped
/// when tray notifications are off.
pub(super) fn notify_saved(message: &str, path: &std::path::Path) {
    if !settings::load().notifications {
        return;
    }
    if show_notification(message) {
        APP.with(|app| {
            let mut app = app.borrow_mut();
            app.notified = Some(NotificationTarget::File(path.to_owned()));
            app.balloon_shown_at = Some(std::time::Instant::now());
        });
    }
}

/// A tray notification for an error or shortcut conflict; always shown even when tray
/// notifications are off, so failures are never lost silently.
pub(super) fn notify_error(message: &str) {
    if show_notification(message) {
        APP.with(|app| {
            let mut app = app.borrow_mut();
            app.notified = None;
            app.balloon_shown_at = Some(std::time::Instant::now());
        });
    }
}

/// A notification about an available update; clicking it either starts the in-place update or
/// opens the release page. If a saved-file balloon is currently displayed, defers showing the
/// update balloon until that balloon finishes so clicking the visible saved-file balloon never
/// triggers an update by mistake.
pub(super) fn notify_update(message: &str, target: NotificationTarget) {
    if file_balloon_active() {
        APP.with(|app| {
            app.borrow_mut().pending_update_balloon = Some((message.to_owned(), target));
        });
        return;
    }
    if show_notification(message) {
        APP.with(|app| {
            let mut app = app.borrow_mut();
            app.notified = Some(target);
            app.balloon_shown_at = Some(std::time::Instant::now());
        });
    }
}

pub(super) fn flush_pending_update_balloon() {
    let pending = APP.with(|app| app.borrow_mut().pending_update_balloon.take());
    if let Some((message, target)) = pending {
        notify_update(&message, target);
    }
}

pub(super) fn start_update_install(release: crate::update::Release, reply_id: Option<String>) -> bool {
    let tray = APP.with(|app| {
        let mut app = app.borrow_mut();
        if app.updating {
            None
        } else {
            app.updating = true;
            Some(app.tray as usize)
        }
    });
    let Some(tray_addr) = tray else { return false };
    if show_notification(&format!("Updating to Enquadre v{}...", release.version)) {
        APP.with(|app| {
            let mut app = app.borrow_mut();
            app.notified = None;
            app.balloon_shown_at = Some(std::time::Instant::now());
        });
    }
    let worker = std::thread::spawn(move || {
        let outcome = crate::update::install_update(&release);
        let posted = if let Ok(mut queue) = UPDATE_INSTALLS.lock() {
            queue.push_back((release, reply_id.clone(), outcome));
            if unsafe { PostMessageW(tray_addr as HWND, UPDATE_INSTALLED, 0, 0) } == 0 {
                queue.pop_back();
                false
            } else {
                true
            }
        } else {
            false
        };
        if !posted && let Some(id) = reply_id.as_deref() {
            crate::update::write_win_update_reply(
                id,
                Err("The Enquadre tray closed before finishing the update."),
            );
        }
    });
    let previous = APP.with(|app| app.borrow_mut().update_worker.replace(worker));
    if let Some(previous) = previous {
        let _ = previous.join();
    }
    true
}

pub(super) unsafe fn handle_update_copydata(lp: LPARAM) -> LRESULT {
    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;

    if lp == 0 {
        return 0;
    }
    let cds = unsafe { &*(lp as *const COPYDATASTRUCT) };
    if cds.dwData != crate::update::UPDATE_COPYDATA_TAG
        || cds.lpData.is_null()
        || cds.cbData == 0
        || cds.cbData as usize > crate::update::MAX_IPC_BYTES
    {
        return 0;
    }
    let bytes = unsafe { std::slice::from_raw_parts(cds.lpData.cast::<u8>(), cds.cbData as usize) };
    let Some((reply_id, release)) = crate::update::parse_win_update_request(bytes) else {
        return 0;
    };
    if start_update_install(release, Some(reply_id)) {
        crate::update::COPYDATA_ACCEPTED as LRESULT
    } else {
        crate::update::COPYDATA_BUSY as LRESULT
    }
}

fn finish_update_outcome(
    installed: crate::update::InstalledUpdate,
    reply_id: Option<&str>,
) -> Result<(), String> {
    let tray = APP.with(|app| app.borrow().tray);
    if tray.is_null() {
        return Err("Tray window is no longer available.".to_owned());
    }
    // Remove the tray icon before spawning Setup.exe or the relaunched process so no stale icon
    // remains in the notification area.
    tray_icon(tray, NIM_DELETE);
    if let Err(err) = crate::update::spawn_after_exit(&installed.outcome, std::process::id()) {
        tray_icon(tray, NIM_ADD);
        return Err(err);
    }
    APP.with(|app| app.borrow_mut().completed_update = Some(installed));
    if let Some(id) = reply_id {
        crate::update::write_win_update_reply(id, Ok(()));
    }
    unsafe { DestroyWindow(tray) };
    Ok(())
}

pub(super) fn drain_update_installs() {
    loop {
        let next = UPDATE_INSTALLS.lock().ok().and_then(|mut queue| queue.pop_front());
        let Some((release, reply_id, outcome)) = next else {
            break;
        };
        match outcome.and_then(|installed| finish_update_outcome(installed, reply_id.as_deref())) {
            Ok(()) => return,
            Err(error) => {
                APP.with(|app| app.borrow_mut().updating = false);
                if let Some(id) = reply_id.as_deref() {
                    crate::update::write_win_update_reply(id, Err(&error));
                }
                notify_update(
                    &format!("Could not update Enquadre: {error} Click to open the release page."),
                    NotificationTarget::Url(release.url),
                );
            }
        }
    }
}

pub(super) fn post_update_result(
    tray: HWND,
    manual: bool,
    outcome: Result<crate::update::CheckResult, String>,
) {
    if tray.is_null() {
        return;
    }
    if let Ok(mut queue) = UPDATE_RESULTS.lock() {
        queue.push_back((manual, outcome));
        if unsafe { PostMessageW(tray, UPDATE_CHECKED, 0, 0) } == 0 {
            queue.pop_back();
        }
    }
}

pub(super) fn drain_update_results() {
    loop {
        let next = UPDATE_RESULTS.lock().ok().and_then(|mut queue| queue.pop_front());
        let Some((manual, outcome)) = next else {
            break;
        };
        handle_update_result(manual, outcome);
    }
}

fn handle_update_result(
    manual: bool,
    outcome: Result<crate::update::CheckResult, String>,
) {
    if manual {
        APP.with(|app| app.borrow_mut().checking_updates = false);
    }
    match outcome {
        Ok(crate::update::CheckResult::UpdateAvailable(release)) => {
            APP.with(|app| app.borrow_mut().available_update = Some(release.clone()));
            if release.can_install() {
                notify_update(
                    &format!("Enquadre v{} is available. Click to update.", release.version),
                    NotificationTarget::Update(release),
                );
            } else {
                notify_update(
                    &format!("Enquadre v{} is available. Click to open the download page.", release.version),
                    NotificationTarget::Url(release.url),
                );
            }
        }
        Ok(crate::update::CheckResult::UpToDate) if manual => {
            if show_notification(&format!("Enquadre {} is up to date.", env!("CARGO_PKG_VERSION"))) {
                APP.with(|app| {
                    let mut app = app.borrow_mut();
                    app.notified = None;
                    app.balloon_shown_at = Some(std::time::Instant::now());
                });
            }
        }
        Err(error) if manual => {
            notify_error(&format!("Could not check for updates: {error}"));
        }
        _ => {}
    }
}

fn show_notification(message: &str) -> bool {
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: APP.with(|app| app.borrow().tray),
        uID: 1,
        uFlags: NIF_INFO | NIF_REALTIME,
        dwInfoFlags: NIIF_NONE | NIIF_NOSOUND,
        ..Default::default()
    };
    let text = text16(message);
    let len = text.len().min(icon.szInfo.len());
    icon.szInfo[..len].copy_from_slice(&text[..len]);
    let title = text16("Enquadre");
    icon.szInfoTitle[..title.len()].copy_from_slice(&title);
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &icon) != 0 }
}

pub(super) fn tray_menu(hwnd: HWND) {
    const CAPTURE: usize = 1;
    const OPEN: usize = 2;
    const PASTE: usize = 3;
    const SNAP: usize = 4;
    const QUIT: usize = 6;
    const STARTUP: usize = 7;
    const MAGNIFIER: usize = 8;
    const ICON_ONLY: usize = 12;
    const CURSOR: usize = 9;
    const SETTINGS: usize = 11;
    const REVEAL: usize = 13;
    const UPDATE: usize = 14;
    const DELAY: usize = 20; // 20 + seconds
    let previous = unsafe { GetForegroundWindow() };
    let (shortcut, snap, available_update, updating) = APP.with(|app| {
        let app = app.borrow();
        (
            app.shortcut.map(shortcut_name),
            settings::load().snap,
            app.available_update.clone(),
            app.updating,
        )
    });
    // The shortcut sits right-aligned after the tab, where menus show accelerators.
    let capture_label = shortcut.map_or("Capture".to_owned(), |s| format!("Capture\t{s}"));
    let check = |on: bool| if on { MF_CHECKED } else { MF_UNCHECKED };
    // CF_DIB = 8: any bitmap on the clipboard, which Windows converts on request.
    let has_image = unsafe { IsClipboardFormatAvailable(8) } != 0;
    unsafe {
        let popup = CreatePopupMenu();
        AppendMenuW(popup, MF_STRING, CAPTURE, text16(&capture_label).as_ptr());
        // Delayed capture: time to open a menu or hover something before the screen is taken.
        let delays = CreatePopupMenu();
        for seconds in [3, 5, 10] {
            AppendMenuW(delays, MF_STRING, DELAY + seconds, text16(&format!("In {seconds} seconds")).as_ptr());
        }
        AppendMenuW(popup, MF_POPUP, delays as usize, w!("Delayed capture"));
        AppendMenuW(popup, MF_STRING, OPEN, w!("Open image..."));
        let last_save = settings::load().last_save.filter(|path| path.exists());
        AppendMenuW(
            popup,
            MF_STRING | if last_save.is_some() { MF_ENABLED } else { MF_GRAYED },
            REVEAL,
            w!("Show last saved file"),
        );
        AppendMenuW(
            popup,
            MF_STRING | if has_image { MF_ENABLED } else { MF_GRAYED },
            PASTE,
            w!("Edit clipboard image"),
        );
        AppendMenuW(popup, MF_SEPARATOR, 0, null());
        AppendMenuW(popup, MF_STRING | check(snap), SNAP, w!("Snap to windows"));
        AppendMenuW(
            popup,
            MF_STRING | check(settings::load().magnifier),
            MAGNIFIER,
            w!("Magnifier"),
        );
        AppendMenuW(
            popup,
            MF_STRING | check(settings::load().cursor),
            CURSOR,
            w!("Include cursor"),
        );
        AppendMenuW(
            popup,
            MF_STRING | check(settings::load().icon_only),
            ICON_ONLY,
            w!("Icon-only buttons"),
        );
        AppendMenuW(popup, MF_STRING | check(starts_with_windows()), STARTUP, w!("Start with Windows"));
        AppendMenuW(popup, MF_STRING, SETTINGS, w!("Settings..."));
        if !crate::update::install_method().is_managed() {
            let (label, flags) = if updating {
                ("Updating...".to_owned(), MF_STRING | MF_GRAYED)
            } else {
                match &available_update {
                    Some(release) if release.can_install() => {
                        (format!("Update to v{}", release.version), MF_STRING)
                    }
                    Some(release) => (format!("Update available (v{})...", release.version), MF_STRING),
                    None => ("Check for updates".to_owned(), MF_STRING),
                }
            };
            AppendMenuW(popup, flags, UPDATE, text16(&label).as_ptr());
        }
        AppendMenuW(popup, MF_SEPARATOR, 0, null());
        let quit_flags = if updating { MF_STRING | MF_GRAYED } else { MF_STRING };
        AppendMenuW(popup, quit_flags, QUIT, w!("Quit"));
        // Bold marks what a left click on the icon does.
        SetMenuDefaultItem(popup, CAPTURE as u32, 0);
        let mut point = POINT::default();
        GetCursorPos(&mut point);
        SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            popup,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            point.x,
            point.y,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(popup);
        PostMessageW(hwnd, WM_NULL, 0, 0);
        if IsWindow(previous) != 0 {
            SetForegroundWindow(previous);
        }
        match choice as usize {
            CAPTURE => start_capture(settings::Trigger::Main),
            REVEAL => {
                if let Some(path) = last_save {
                    reveal(&path);
                }
            }
            OPEN => {
                if let Some(path) = open_dialog(hwnd)
                    && spawn_editor(path.as_os_str()).is_none()
                {
                    alert(null_mut(), "Could not open the editor.");
                }
            }
            PASTE => match pixels::paste(hwnd) {
                Some(image) => {
                    let mut anchor = POINT::default();
                    GetCursorPos(&mut anchor);
                    if !send_to_editor(image, crate::protocol::CLIPBOARD, anchor, previous) {
                        alert(null_mut(), "Could not open the editor.");
                    }
                }
                None => alert(null_mut(), "The clipboard has no image."),
            },
            SNAP => toggle_snap(),
            SETTINGS => open_shortcut_window("--settings"),
            UPDATE => {
                if updating {
                    // Already installing on a worker thread.
                } else if let Some(release) = available_update {
                    if release.can_install() {
                        let _ = start_update_install(release, None);
                    } else {
                        crate::update::open_release_page(&release.url);
                    }
                } else {
                    let start = APP.with(|app| {
                        let mut app = app.borrow_mut();
                        if app.checking_updates {
                            None
                        } else {
                            app.checking_updates = true;
                            Some(app.tray as usize)
                        }
                    });
                    if let Some(tray_addr) = start {
                        std::thread::spawn(move || {
                            post_update_result(tray_addr as HWND, true, crate::update::check_latest());
                        });
                    }
                }
            }
            STARTUP => toggle_startup(),
            MAGNIFIER => toggle_magnifier(),
            ICON_ONLY => {
                let _ = settings::update(|saved| saved.icon_only = !saved.icon_only);
            }
            CURSOR => {
                let _ = settings::update(|saved| saved.cursor = !saved.cursor);
            }
            n if (DELAY + 3..=DELAY + 10).contains(&n) => {
                begin_countdown(settings::load().quick_actions(settings::Trigger::Main), (n - DELAY) as u8);
            }
            QUIT => {
                if !APP.with(|app| app.borrow().updating) {
                    DestroyWindow(hwnd);
                }
            }
            _ => {}
        }
    }
}

pub(super) fn init_tray() -> bool {
    unsafe {
        let instance = GetModuleHandleW(null());
        // Resource 2 contains the tray mark at Windows' small-icon sizes.
        let size = GetSystemMetrics(SM_CXSMICON).max(16);
        let icon = LoadImageW(instance, 2 as PCWSTR, IMAGE_ICON, size, size, LR_DEFAULTCOLOR) as HICON;
        APP.with(|app| app.borrow_mut().icon = icon);
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hInstance: instance,
            hIcon: icon,
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            alert(null_mut(), "Could not register the Enquadre window.");
            return false;
        }
        let tray = window(
            0,
            w!("Enquadre"),
            WS_POPUP,
            WS_EX_TOOLWINDOW,
            rect(0, 0, 0, 0),
        );
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        APP.with(|app| {
            let mut app = app.borrow_mut();
            app.tray = tray;
            app.taskbar_created = taskbar_created;
        });
        if tray.is_null() || !tray_icon(tray, NIM_ADD) {
            alert(null_mut(), "Could not add Enquadre to the tray.");
            return false;
        }
        dark_menus();
        let saved = settings::load();
        let key = saved.shortcut.unwrap_or(DEFAULT_KEY);
        if !saved.onboarded {
            // First launch: the welcome window sets the shortcut (and registers it on close).
            register(key);
            open_shortcut_window("--welcome");
        } else if !register(key) {
            alert(
                null_mut(),
                &format!("{} is taken by Windows or another app. Choose another in Settings.", shortcut_name(key)),
            );
            open_shortcut_window("--settings");
        }
        let tray_addr = tray as usize;
        crate::update::spawn_background_check(move |release| {
            post_update_result(
                tray_addr as HWND,
                false,
                Ok(crate::update::CheckResult::UpdateAvailable(release)),
            );
        });
        true
    }
}

/// The tray process: hotkey, capture screen and tray menu on a plain Win32 message loop.
pub(super) fn run_tray() {
    // One tray per user session: a second copy would fight the first over the hotkey. The named
    // mutex lives as long as this process.
    let _instance = unsafe {
        let mutex = windows_sys::Win32::System::Threading::CreateMutexW(
            null(),
            0,
            w!("Local\\Enquadre.Tray"),
        );
        if GetLastError() == ERROR_ALREADY_EXISTS {
            crate::debug::mark("tray.already_running");
            return;
        }
        mutex
    };
    crate::update::cleanup_after_update();
    let ok = {
        let _span = crate::debug::span("win.init_tray");
        init_tray()
    };
    if !ok {
        return;
    }
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Wait for any active update worker so quitting cannot interrupt a portable swap mid-rename.
        let worker = APP.with(|app| app.borrow_mut().update_worker.take());
        if let Some(worker) = worker {
            let _ = worker.join();
        }
        let icon = APP.with(|app| app.borrow().icon);
        if !icon.is_null() {
            DestroyIcon(icon);
        }
    }
}

/// Opens a window process that can change shortcuts (`--settings`, `--welcome`). Every shortcut
/// is released while it is open, so any of them can be pressed there to choose it;
/// SETTINGS_CLOSED takes them back, with the new choices, when the last such window closes.
pub(super) fn open_shortcut_window(arg: &str) {
    begin_shortcut_edit();
    match spawn_editor(arg.as_ref()) {
        Some(mut child) => {
            let tray = APP.with(|app| app.borrow().tray) as usize;
            std::thread::spawn(move || {
                let _ = child.wait();
                unsafe { PostMessageW(tray as HWND, SETTINGS_CLOSED, 0, 0) };
            });
        }
        None => {
            end_shortcut_edit();
            alert(null_mut(), "Could not open the window.");
        }
    }
}
