//! Windows shell: the tray process (tray icon, hotkeys, capture screen) and the editor processes
//! it starts. This file holds the shared state, window plumbing and output (copy, save,
//! after-capture); each part lives in its own submodule.

mod editor;
mod overlay;
mod shortcut;
mod tray;

pub(crate) use shortcut::{DEFAULT_KEY, forward_print_screen, shortcut_name};
pub(crate) use tray::{set_start_with_windows, starts_with_windows};

use editor::*;
use overlay::*;
use shortcut::*;
use tray::*;

use crate::{chrome::{self, Action}, protocol::Rect, selector::{Key, Mods, Response, Selector}, editor_ui, pixels, protocol::Handoff, render::Format, settings};
use image::RgbaImage;
use std::{
    cell::RefCell,
    mem::size_of,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{
            DataExchange::IsClipboardFormatAvailable,
            LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW},
        },
        UI::{
            Controls::Dialogs::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*,
            WindowsAndMessaging::*,
        },
    },
    w,
};

/// A physical screen position in the capture overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Point(i32, i32);

const TRAY: u32 = WM_APP + 1;
const NOTIFY: u32 = WM_APP + 2;
const CLASS: PCWSTR = w!("Enquadre.Window");
use windows_sys::core::PCWSTR;
const OVERLAY: usize = 1;
const COUNTDOWN: usize = 4;
/// A settings or welcome process exited; the saved shortcuts may have changed.
const SETTINGS_CLOSED: u32 = WM_APP + 3;
/// An update check finished on a worker thread.
const UPDATE_CHECKED: u32 = WM_APP + 4;
/// An in-app update install finished on a worker thread.
const UPDATE_INSTALLED: u32 = WM_APP + 5;
thread_local! { static APP: RefCell<App> = RefCell::new(App::default()); }

#[derive(Clone)]
enum NotificationTarget {
    File(PathBuf),
    Url(String),
    Update(crate::update::Release),
}

#[derive(Default)]
struct App {
    tray: HWND,
    icon: HICON,
    taskbar_created: u32,
    window: HWND,
    previous: HWND,
    overlay: Option<Overlay>,
    /// Editor process only: the window to give focus back to when the editor closes.
    editor_previous: Option<HWND>,
    editor_commands: Option<async_channel::Sender<EditorCommand>>,
    /// Tray process only: the editor launch result, waiting for a selection or cancellation.
    editor: Option<std::thread::JoinHandle<Option<std::process::Child>>>,
    /// The last selection used, with the desktop it was on, for R on the next capture.
    last_region: Option<(RECT, RECT)>,
    shortcut: Option<(u32, u32)>,
    shortcut_windows: usize,
    /// A capture waiting out the delay: whether it copies on release, the seconds left and
    /// the countdown window by the pointer.
    countdown: Option<(settings::QuickActions, u8, HWND)>,
    /// What clicking the currently visible tray notification opens.
    notified: Option<NotificationTarget>,
    /// When the currently visible tray balloon was shown; cleared on hide, timeout, or click.
    balloon_shown_at: Option<std::time::Instant>,
    /// Deferred update balloon waiting for an active saved-file balloon to finish.
    pending_update_balloon: Option<(String, NotificationTarget)>,
    /// Newer release found by the background or manual update check.
    available_update: Option<crate::update::Release>,
    /// True while a manual update check is in flight.
    checking_updates: bool,
    /// True while an in-place update is downloading or installing.
    updating: bool,
    /// Keeps the cross-process update lock held after spawning the updated build until exit.
    completed_update: Option<crate::update::InstalledUpdate>,
    /// Active background update worker, joined before tray exit so file swaps never truncate.
    update_worker: Option<std::thread::JoinHandle<()>>,
}

fn text16(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn rect(x: i32, y: i32, width: i32, height: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    }
}

fn contains(r: RECT, Point(x, y): Point) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

fn mouse(lparam: LPARAM) -> Point {
    Point(lparam as i16 as i32, (lparam >> 16) as i16 as i32)
}

fn cursor_client(hwnd: HWND) -> Point {
    let mut p = POINT::default();
    unsafe {
        GetCursorPos(&mut p);
        ScreenToClient(hwnd, &mut p);
    }
    Point(p.x, p.y)
}

fn dip(hwnd: HWND, px: i32) -> i32 {
    ((unsafe { GetDpiForWindow(hwnd) }.max(96) as i32) * px + 48) / 96
}

fn alert(owner: HWND, message: &str) {
    unsafe {
        MessageBoxW(
            owner,
            text16(message).as_ptr(),
            w!("Enquadre"),
            MB_OK | MB_ICONWARNING,
        );
    }
}

unsafe fn window(kind: usize, title: PCWSTR, style: u32, ex: u32, bounds: RECT) -> HWND {
    unsafe {
        CreateWindowExW(
            ex,
            CLASS,
            title,
            style,
            bounds.left,
            bounds.top,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            kind as *const _,
        )
    }
}

fn show(hwnd: HWND, previous: HWND) {
    if hwnd.is_null() {
        return;
    }
    APP.with(|app| {
        let mut app = app.borrow_mut();
        app.window = hwnd;
        app.previous = previous;
    });
    unsafe {
        // Re-assert topmost Z-order so the capture screen covers any open editor window.
        SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        activate(hwnd);
    }
}

unsafe fn activate(hwnd: HWND) {
    unsafe {
        if SetForegroundWindow(hwnd) == 0 {
            let foreground = GetWindowThreadProcessId(GetForegroundWindow(), null_mut());
            let owner = GetWindowThreadProcessId(hwnd, null_mut());
            let current = windows_sys::Win32::System::Threading::GetCurrentThreadId();
            let attached = foreground != 0
                && current != foreground
                && owner == current
                && windows_sys::Win32::System::Threading::AttachThreadInput(current, foreground, 1)
                    != 0;
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
            if attached {
                windows_sys::Win32::System::Threading::AttachThreadInput(current, foreground, 0);
            }
        }
    }
}

fn close(hwnd: HWND, restore: bool) -> HWND {
    let previous = APP.with(|app| {
        let mut app = app.borrow_mut();
        let previous = std::mem::replace(&mut app.previous, null_mut());
        app.window = null_mut();
        app.overlay = None;
        // A capture that ends without Edit leaves the prestarted editor unused.
        app.editor = None;
        previous
    });
    unsafe {
        if restore && IsWindow(previous) != 0 {
            SetForegroundWindow(previous);
        }
        DestroyWindow(hwnd);
        if restore && IsWindow(previous) != 0 && GetForegroundWindow() != previous {
            SetForegroundWindow(previous);
        }
    }
    previous
}

fn idle() -> bool {
    APP.with(|app| {
        let app = app.borrow();
        app.window.is_null()
    })
}

fn monitor_info(anchor: POINT) -> Option<MONITORINFO> {
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let found = unsafe {
        GetMonitorInfoW(
            MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        )
    };
    (found != 0).then_some(monitor)
}

fn monitor_work_area(anchor: POINT) -> Option<RECT> {
    monitor_info(anchor).map(|info| info.rcWork)
}

/// Logical to physical pixels on the monitor at `p`.
fn dip_at(p: POINT, px: i32) -> i32 {
    let mut dpi = (96u32, 96u32);
    unsafe {
        let monitor = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi.0, &mut dpi.1);
    }
    (dpi.0.max(96) as i32 * px + 48) / 96
}

fn centered(anchor: POINT, width: i32, height: i32) -> RECT {
    let r = monitor_work_area(anchor).unwrap_or_else(|| rect(anchor.x, anchor.y, width, height));
    let width = width.min((r.right - r.left) * 9 / 10);
    let height = height.min((r.bottom - r.top) * 9 / 10);
    rect(
        (r.left + r.right - width) / 2,
        (r.top + r.bottom - height) / 2,
        width,
        height,
    )
}

/// Asks where to save, suggesting a timestamped name in the last folder used. Returns the saved
/// path.
fn save(hwnd: HWND, image: &RgbaImage, format: Format) -> Option<PathBuf> {
    let mut path = vec![0u16; 32768];
    let mut now = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut now) };
    // Sortable and unique to the second; dots, not colons, which file names can't hold.
    let filename = text16(&format!(
        "Enquadre {:04}-{:02}-{:02} {:02}.{:02}.{:02}.{}",
        now.wYear,
        now.wMonth,
        now.wDay,
        now.wHour,
        now.wMinute,
        now.wSecond,
        format.extension()
    ));
    let folder = settings::load().configured_folder().map(|folder| text16(&folder.to_string_lossy()));
    path[..filename.len()].copy_from_slice(&filename);
    let filter = text16(&format!(
        "{} image\0*.{}\0",
        format.label(),
        format.extension()
    ));
    let extension = text16(format.extension());
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: hwnd,
        lpstrFilter: filter.as_ptr(),
        lpstrDefExt: extension.as_ptr(),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        lpstrInitialDir: folder.as_ref().map_or(null(), |folder| folder.as_ptr()),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        return None;
    }
    let end = path.iter().position(|&ch| ch == 0).unwrap_or(path.len());
    let path = PathBuf::from(std::ffi::OsString::from_wide(&path[..end]));
    if let Err(error) = crate::render::save(image, &path, format, settings::load().quality) {
        alert(hwnd, &format!("Could not save the {}. {error}", format.label()));
        return None;
    }
    settings::saved(&path);
    Some(path)
}

/// Saves `image` as a timestamped file in the configured save folder without a dialog,
/// returning the saved path or an error message naming the destination folder.
fn save_to_folder_result(image: &RgbaImage, format: Format) -> Result<PathBuf, String> {
    let mut now = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut now) };
    let saved = settings::load();
    let folder = saved.save_folder();
    let stem = format!(
        "Enquadre {:04}-{:02}-{:02} {:02}.{:02}.{:02}",
        now.wYear, now.wMonth, now.wDay, now.wHour, now.wMinute, now.wSecond
    );
    let path = crate::render::save_new(image, &folder, &stem, format, saved.quality)
        .map_err(|error| {
            format!(
                "Could not save to {}. {error}. Choose a writable Save folder in Settings.",
                folder.display()
            )
        })?;
    settings::saved(&path);
    Ok(path)
}

/// Saves `image` to the configured save folder without a dialog, alerting `hwnd` on failure.
fn save_to_folder(hwnd: HWND, image: &RgbaImage, format: Format) -> Option<PathBuf> {
    match save_to_folder_result(image, format) {
        Ok(path) => Some(path),
        Err(message) => {
            alert(hwnd, &message);
            None
        }
    }
}

/// Saves `image` as a timestamped PNG in the save folder, without a dialog (quick save).
fn quick_save(hwnd: HWND, image: &RgbaImage) -> Option<PathBuf> {
    save_to_folder(hwnd, image, Format::Png)
}

/// Opens Explorer on the folder of `path` with the file selected.
fn reveal(path: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    // raw_arg: Explorer parses /select, itself and wants the path quoted after the comma.
    let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
}

/// Runs the after-capture command, if one is set, on a worker. A link it prints replaces the
/// clipboard; the tray (when this is the tray process) says what happened.
/// Commands still running; an editor process waits for them before it exits, so closing the
/// editor right after Copy doesn't kill an upload halfway.
static AFTER: std::sync::Mutex<Vec<std::thread::JoinHandle<()>>> = std::sync::Mutex::new(Vec::new());

fn after_capture(image: RgbaImage, saved: Option<PathBuf>) {
    let Some(command) = crate::after::command() else {
        return;
    };
    let tray = APP.with(|app| app.borrow().tray) as usize;
    let worker = std::thread::spawn(move || {
        let outcome = match &saved {
            Some(path) => crate::after::run(&command, path),
            None => crate::after::run_on_image(&command, &image),
        };
        let (message, is_error) = match outcome {
            Ok(Some(link)) if pixels::copy_text_from_worker(&link) => (format!("Copied link {link}"), false),
            Ok(Some(_)) => {
                let message = "Could not copy the after-capture link.";
                if tray == 0 {
                    alert(null_mut(), message);
                    return;
                }
                (message.to_owned(), true)
            }
            Ok(None) => return,
            Err(error) => (crate::after::failure_message(&error), true),
        };
        if tray != 0 {
            let message = Box::into_raw(Box::new(message));
            unsafe {
                if PostMessageW(tray as HWND, NOTIFY, usize::from(is_error), message as isize) == 0 {
                    drop(Box::from_raw(message));
                }
            }
        }
    });
    AFTER.lock().unwrap().push(worker);
}

fn copy(hwnd: HWND, image: &RgbaImage) -> bool {
    let span = crate::debug::span("win.clipboard_copy");
    let ok = pixels::copy(hwnd, image);
    span.finish_with(|| format!("{}x{} ok={ok}", image.width(), image.height()));
    if ok {
        return true;
    }
    alert(
        hwnd,
        "Could not copy the image. Close any app using the clipboard and try again.",
    );
    false
}

fn color([r, g, b]: [u8; 3]) -> u32 {
    u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16
}

fn fill(dc: HDC, r: RECT, rgb: [u8; 3]) {
    unsafe {
        let brush = CreateSolidBrush(color(rgb));
        FillRect(dc, &r, brush);
        DeleteObject(brush);
    }
}

fn repaint(hwnd: HWND) {
    unsafe {
        InvalidateRect(hwnd, null(), 0);
    }
}

fn keydown(hwnd: HWND, kind: usize, key: u32) {
    if kind == OVERLAY {
        overlay_key(hwnd, key);
    }
}

fn held(key: u16) -> bool {
    unsafe { GetKeyState(key as i32) < 0 }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let create = &*(lp as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let kind = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as usize;
        if kind == 0 {
            if APP.with(|app| {
                let app = app.borrow();
                hwnd == app.tray && msg == app.taskbar_created && msg != 0
            }) {
                tray_icon(hwnd, NIM_ADD);
                return 0;
            }
            match msg {
                WM_HOTKEY => {
                    if APP.with(|app| app.borrow().shortcut_windows == 0) {
                        crate::trace("hotkey-received");
                        start_capture(trigger_of(wp as i32));
                    }
                    return 0;
                }
                SETTINGS_CLOSED => {
                    end_shortcut_edit();
                    return 0;
                }
                // A notification from a worker thread (after-capture), as a boxed string;
                // wp != 0 marks an error that shows even when tray notifications are off.
                NOTIFY => {
                    let message = Box::from_raw(lp as *mut String);
                    if wp != 0 {
                        notify_error(&message);
                    } else {
                        notify(&message);
                    }
                    return 0;
                }
                UPDATE_CHECKED => {
                    drain_update_results();
                    return 0;
                }
                UPDATE_INSTALLED => {
                    drain_update_installs();
                    return 0;
                }
                WM_COPYDATA => {
                    return handle_update_copydata(lp);
                }
                WM_TIMER if wp == DELAY_TIMER => {
                    countdown_tick(hwnd);
                    return 0;
                }
                WM_TIMER if wp == CAPTURE_TIMER => {
                    KillTimer(hwnd, CAPTURE_TIMER);
                    let pending = APP.with(|app| {
                        app.borrow_mut().countdown.take_if(|(_, left, _)| *left == 0)
                    });
                    if let Some((quick, ..)) = pending {
                        capture(quick);
                    }
                    return 0;
                }
                TRAY => {
                    match lp as u32 {
                        WM_LBUTTONUP => start_capture(settings::Trigger::Main),
                        // NIN_BALLOONSHOW: the balloon is now visible on screen.
                        0x402 => {
                            APP.with(|app| app.borrow_mut().balloon_shown_at = Some(std::time::Instant::now()));
                        }
                        // NIN_BALLOONHIDE / NIN_BALLOONTIMEOUT: the balloon closed without a click.
                        0x403 | 0x404 => {
                            APP.with(|app| {
                                let mut app = app.borrow_mut();
                                app.notified = None;
                                app.balloon_shown_at = None;
                            });
                            flush_pending_update_balloon();
                        }
                        // NIN_BALLOONUSERCLICK: the notification was clicked.
                        0x405 => {
                            let target = APP.with(|app| {
                                let mut app = app.borrow_mut();
                                app.balloon_shown_at = None;
                                app.notified.take()
                            });
                            if let Some(target) = target {
                                match target {
                                    NotificationTarget::File(path) => reveal(&path),
                                    NotificationTarget::Url(url) => crate::update::open_release_page(&url),
                                    NotificationTarget::Update(release) => {
                                        let _ = start_update_install(release, None);
                                    }
                                }
                            }
                            flush_pending_update_balloon();
                        }
                        WM_RBUTTONUP | WM_CONTEXTMENU => tray_menu(hwnd),
                        _ => {}
                    };
                    return 0;
                }
                WM_DESTROY => {
                    UnregisterHotKey(hwnd, MAIN_HOTKEY);
                    tray_icon(hwnd, NIM_DELETE);
                    PostQuitMessage(0);
                    return 0;
                }
                _ => {}
            }
        } else {
            match msg {
                WM_ERASEBKGND => return 1,
                WM_SETFOCUS | WM_KILLFOCUS | WM_SIZE => repaint(hwnd),
                WM_DISPLAYCHANGE if kind == OVERLAY => {
                    close(hwnd, true);
                    return 0;
                }
                WM_PAINT => {
                    paint(hwnd, kind);
                    return 0;
                }
                WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MOUSEMOVE => {
                    pointer(hwnd, msg, mouse(lp));
                    return 0;
                }
                WM_KEYUP if kind == OVERLAY && wp == VK_SPACE as usize => {
                    APP.with(|app| {
                        if let Some(overlay) = app.borrow_mut().overlay.as_mut() {
                            overlay.sel.space_up();
                        }
                    });
                    return 0;
                }
                WM_CAPTURECHANGED => {
                    APP.with(|app| {
                        if let Some(overlay) = app.borrow_mut().overlay.as_mut() {
                            overlay.sel.lost_capture();
                        }
                    });
                    repaint(hwnd);
                    return 0;
                }
                WM_KEYDOWN | WM_SYSKEYDOWN if wp != VK_F4 as usize || msg == WM_KEYDOWN => {
                    keydown(hwnd, kind, wp as u32);
                    return 0;
                }
                WM_SETCURSOR if kind == OVERLAY && lp as u16 as u32 == HTCLIENT => {
                    let on_actions = APP.with(|app| {
                        app.borrow()
                            .overlay
                            .as_ref()
                            .is_some_and(|o| o.sel.selected && contains(o.actions, cursor_client(hwnd)))
                    });
                    SetCursor(LoadCursorW(
                        null_mut(),
                        if on_actions { IDC_ARROW } else { IDC_CROSS },
                    ));
                    return 1;
                }
                WM_CLOSE => {
                    close(hwnd, true);
                    return 0;
                }
                WM_DESTROY if kind == OVERLAY => {
                    APP.with(|app| {
                        let mut app = app.borrow_mut();
                        if app.window == hwnd {
                            app.window = null_mut();
                            app.overlay = None;
                            app.editor = None;
                        }
                    });
                    return 0;
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

fn paint(hwnd: HWND, kind: usize) {
    let timer = crate::debug::start_frame();
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut first = false;
        let direct = kind == OVERLAY && APP.with(|app| {
            let app = app.borrow();
            let Some(o) = &app.overlay else { return false };
            first = o.first_paint.replace(false);
            // DWM still cloaks the first paint. It can go straight into the window surface
            // without allocating another desktop-sized bitmap to hide intermediate drawing.
            if !first && (o.sel.live().is_some() || (o.sel.loupe && o.sel.cursor.0 >= 0)) {
                return false;
            }
            draw_scene(dc, o);
            true
        });
        if !direct {
            paint_buffered(kind, dc, ps.rcPaint);
        }
        EndPaint(hwnd, &ps);
        if kind == OVERLAY && crate::debug::enabled() {
            let area = ps.rcPaint;
            APP.with(|app| {
                if let Some(overlay) = app.borrow_mut().overlay.as_mut() {
                    overlay.paint_stats.record_with(timer, || {
                        format!(
                            "{} {}x{} first={first}",
                            if direct { "direct" } else { "buffered" },
                            area.right - area.left,
                            area.bottom - area.top
                        )
                    });
                }
            });
        }
        if first && (crate::tracing() || crate::debug::enabled()) {
            GdiFlush();
            crate::trace("first-paint-done");
        }
    }
}

fn draw_scene(dc: HDC, overlay: &Overlay) {
    paint_overlay(dc, overlay);
    if !overlay.sel.selected && overlay.sel.loupe {
        paint_loupe(dc, overlay);
    }
}

fn paint_buffered(kind: usize, dc: HDC, area: RECT) {
    unsafe {
        // Paint only the invalid area through a buffer of its size: the magnifier invalidates a
        // small rect per mouse move, and a full-desktop buffer per move would be wasted work.
        // The viewport origin keeps drawing code in window coordinates.
        let (width, height) = ((area.right - area.left).max(1), (area.bottom - area.top).max(1));
        let buffer = CreateCompatibleDC(dc);
        let bitmap = CreateCompatibleBitmap(dc, width, height);
        let previous = SelectObject(buffer, bitmap);
        SetViewportOrgEx(buffer, -area.left, -area.top, null_mut());
        IntersectClipRect(buffer, area.left, area.top, area.right, area.bottom);
        APP.with(|app| {
            if kind == OVERLAY
                && let Some(o) = &app.borrow().overlay
            {
                draw_scene(buffer, o);
            }
        });
        BitBlt(dc, area.left, area.top, width, height, buffer, area.left, area.top, SRCCOPY);
        SelectObject(buffer, previous);
        DeleteObject(bitmap);
        DeleteDC(buffer);
    }
}

fn open_dialog(owner: HWND) -> Option<PathBuf> {
    let mut path = vec![0u16; 32768];
    let filter = text16("Images\0*.png;*.jpg;*.jpeg;*.webp;*.bmp\0");
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        return None;
    }
    let end = path.iter().position(|&ch| ch == 0).unwrap_or(path.len());
    Some(PathBuf::from(std::ffi::OsString::from_wide(&path[..end])))
}

/// How this process was started; see `main`.
pub enum Launch {
    Tray,
    Stdin,
    File(PathBuf),
}

pub fn run(launch: Launch) {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    match launch {
        Launch::Tray => run_tray(),
        Launch::Stdin => {
            // Read on a plain thread from the start, so the tray's write never waits on GPUI
            // initializing.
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
            run_editor(receiver);
        }
        Launch::File(path) => {
            let image = match image::open(&path) {
                Ok(image) => image.into_rgba8(),
                Err(error) => {
                    alert(null_mut(), &format!("Could not open {}. {error}", path.display()));
                    return;
                }
            };
            let mut anchor = POINT::default();
            unsafe { GetCursorPos(&mut anchor) };
            let (sender, receiver) = async_channel::bounded(1);
            let _ = sender.try_send(Handoff {
                image,
                name: crate::protocol::file_name(&path),
                anchor: (anchor.x, anchor.y),
                previous: 0,
            });
            run_editor(receiver);
        }
    }
}
