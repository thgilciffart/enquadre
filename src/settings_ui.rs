//! The settings window (`Enquadre --settings`), a small GPUI process the tray starts, like the
//! editor. Every change is written to the settings file at once, so there is no Save button and
//! nothing to lose; the tray and the next capture read the file when they need a value.
//!
//! The tray releases every shortcut while this window is open, so any of them can be pressed
//! here, and registers the saved ones when it closes. Start at login stays in the tray menu: it
//! talks to the platform (the Run key, LaunchAgents) rather than to the settings file.

use crate::ui::{
    ACCENT, BG, CaptureShortcut, EDGE, FOCUS, HOVER, MONO_FONT, PRESSED, QUIET, RAISED, SUBTLE, TEXT, UI_FONT,
    icon_svg, switch,
};
use crate::settings::{self, OcrEngine, Quick, Settings, Trigger};
use crate::shortcuts::{accelerator, hotkey_label, quick_accelerator, shortcut_conflict};
use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardEntry, Context, Entity, FocusHandle, FontWeight, KeyDownEvent, SharedString,
    Window, div, px, rgb, rgba, size,
};

/// Two columns side by side: the shortcut and capture screen on the left, saving, after-capture
/// and updates on the right. A column is 420 px so the command field inside it stays 400 px (see
/// `render`).
const COLUMN: f32 = 420.;
const GUTTER: f32 = 24.;
const PAD: f32 = 14.;
const WIDTH: f32 = 2. * COLUMN + GUTTER + 2. * PAD;
// Fits both columns, including two Own quick-shortcut fields on the left and Capture sounds,
// Notifications (or Dock icon on macOS), and the PaddleOCR status row on the right.
const HEIGHT: f32 = 660.;

enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(crate::update::Release),
    Installing(crate::update::Release),
    Error {
        message: String,
        release_url: Option<String>,
    },
}

enum PaddleStatus {
    Idle,
    Downloading,
    Installed,
    Error(String),
}

fn system_ocr_label() -> &'static str {
    match std::env::consts::OS {
        "windows" => "Windows native",
        "macos" => "macOS native",
        _ => "Tesseract",
    }
}

pub type SettingsEdit = fn(&mut Settings);

struct SettingsView {
    saved: Settings,
    capture_shortcut: Entity<CaptureShortcut>,
    /// The after-capture command being typed; written to the file on every change.
    command: String,
    command_focus: FocusHandle,
    command_problem: Option<&'static str>,
    /// The quick-copy and quick-save shortcut fields: focused while they wait for keys, and why
    /// the last keys pressed can't be a shortcut.
    copy_keys: FocusHandle,
    save_keys: FocusHandle,
    keys_problem: Option<String>,
    recording_own: Option<Trigger>,
    /// The switch changed last and a count of changes, so only that switch animates.
    flipped: Option<(&'static str, usize)>,
    flips: usize,
    install: crate::update::InstallMethod,
    update_status: UpdateStatus,
    paddle_status: PaddleStatus,
}

impl SettingsView {
    /// Changes the saved settings and keeps the view's copy in step.
    fn change(&mut self, edit: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        let changed = settings::update(|saved| {
            let before_dock = saved.dock_icon;
            let before_sound = saved.sound;
            edit(saved);
            (saved.dock_icon != before_dock, !before_sound && saved.sound)
        });
        self.saved = settings::load();
        if let Ok((dock_changed, sound_enabled)) = changed {
            if sound_enabled {
                crate::sound::play_now(crate::sound::Cue::Done);
            }
            #[cfg(target_os = "macos")]
            if dock_changed {
                crate::unix::notify_dock_icon_changed();
            }
            #[cfg(not(target_os = "macos"))]
            let _ = dock_changed;
        }
        cx.notify();
    }

    fn set_command(&mut self, command: String, cx: &mut Context<Self>) {
        self.command = command;
        let after = Some(self.command.trim().to_owned()).filter(|c| !c.is_empty());
        self.change(|saved| saved.after = after, cx);
    }

    /// A minimal one-line text field: typing appends, Backspace deletes the last character
    /// (Ctrl or Alt: the whole field), Ctrl/Cmd+V pastes. No caret movement or IME; a shell
    /// command doesn't need them, and GPUI has no stock text input to build on.
    fn command_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let command_key = stroke.modifiers.control || stroke.modifiers.platform;
        let mut command = self.command.clone();
        match stroke.key.as_str() {
            "backspace" if command_key || stroke.modifiers.alt => command.clear(),
            "backspace" => {
                command.pop();
            }
            "v" if command_key => {
                let pasted = cx.read_from_clipboard().and_then(|item| {
                    item.entries().iter().find_map(|entry| match entry {
                        ClipboardEntry::String(text) => Some(text.text().to_owned()),
                        _ => None,
                    })
                });
                let Some(pasted) = pasted else { return };
                if pasted.contains(['\n', '\r']) {
                    cx.stop_propagation();
                    self.command_problem = Some("Paste a single-line command. The current command was not changed.");
                    cx.notify();
                    return;
                }
                command.push_str(&pasted);
            }
            "enter" | "escape" | "tab" => return window.blur(),
            _ if !command_key => match &stroke.key_char {
                Some(text) => command.push_str(text),
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
        self.command_problem = None;
        self.set_command(command, cx);
    }

    /// Keys pressed while a quick shortcut field (`trigger`) waits: the first full combination
    /// becomes the shortcut; Escape gives up. The tray takes its shortcuts back, registering the
    /// new ones, when this window closes.
    fn shortcut_key(&mut self, trigger: Trigger, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        cx.stop_propagation();
        match stroke.key.as_str() {
            "escape" if !stroke.modifiers.modified() => {
                self.keys_problem = None;
                self.recording_own = None;
                window.blur();
            }
            "shift" | "control" | "alt" | "platform" | "function" => return,
            _ => match accelerator(event).and_then(|keys| self.set_own(trigger, Some(keys))) {
                Ok(()) => {
                    self.keys_problem = None;
                    self.recording_own = None;
                    window.blur();
                }
                Err(problem) => self.keys_problem = Some(problem),
            },
        }
        cx.notify();
    }

    /// Puts `trigger` on its own shortcut, `keys` if given, else the one it has or derives.
    /// The check against the other shortcuts runs inside the write, on the file as it is then:
    /// another Settings window may have changed them since this one read it.
    fn set_own(&mut self, trigger: Trigger, keys: Option<String>) -> Result<(), String> {
        let saved = settings::update(|s| {
            let mut candidate = s.clone();
            let (own, quick) = match trigger {
                Trigger::Save => (&mut candidate.save_shortcut, &mut candidate.quick_save),
                _ => (&mut candidate.copy_shortcut, &mut candidate.quick_copy),
            };
            if keys.is_some() {
                *own = keys;
            }
            *quick = Quick::Own;
            let problem = match quick_accelerator(&candidate, trigger) {
                Some(keys) => shortcut_conflict(&candidate, trigger, &keys),
                None => Some("Record a shortcut to turn on Own shortcut."),
            };
            match problem {
                Some(problem) => Err(problem.to_owned()),
                None => {
                    *s = candidate;
                    Ok(())
                }
            }
        });
        self.saved = settings::load();
        saved.map_err(|error| format!("Could not save the shortcut: {error}"))?
    }

    /// A quick action's rows: where it lives, and its own shortcut when it has one.
    fn quick_rows(&self, trigger: Trigger, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (label, keys_label, quick, focus, ids) = match trigger {
            Trigger::Save => ("Quick save", "Quick-save shortcut", self.saved.quick_save, &self.save_keys, ["save-off", "save-main", "save-own", "save-keys"]),
            _ => ("Quick copy", "Quick-copy shortcut", self.saved.quick_copy, &self.copy_keys, ["copy-off", "copy-main", "copy-own", "copy-keys"]),
        };
        let set: fn(&mut Settings, Quick) = match trigger {
            Trigger::Save => |s, v| s.quick_save = v,
            _ => |s, v| s.quick_copy = v,
        };
        #[cfg(target_os = "linux")]
        if crate::wayland::is_session() {
            return div()
                .child(Self::row(label).child(self.segments(
                    if quick == Quick::Own { Quick::Off } else { quick },
                    [(ids[0], "Off", Quick::Off), (ids[1], "Main shortcut", Quick::Main)],
                    move |this, value, _, cx| this.change(|s| set(s, value), cx),
                    cx,
                )))
                .child(Self::command_hint(trigger, ids[3]));
        }
        let waiting = focus.is_focused(window);
        let keys: SharedString = if waiting {
            "Press keys…".into()
        } else {
            quick_accelerator(&self.saved, trigger).map_or_else(|| "Not set".into(), |keys| hotkey_label(&keys).into())
        };
        let focus = focus.clone();
        div()
            .flex()
            .flex_col()
            .child(Self::row(label).child(self.segments(
                quick,
                [(ids[0], "Off", Quick::Off), (ids[1], "Main shortcut", Quick::Main), (ids[2], "Own shortcut", Quick::Own)],
                move |this, value, window, cx| {
                    this.recording_own = None;
                    this.keys_problem = None;
                    window.blur();
                    if value == Quick::Own {
                        // Without usable keys, record some: the field shows why and waits.
                        if let Err(problem) = this.set_own(trigger, None) {
                            this.keys_problem = Some(problem);
                            this.recording_own = Some(trigger);
                            let focus = if trigger == Trigger::Save { &this.save_keys } else { &this.copy_keys };
                            focus.focus(window);
                        }
                        cx.notify();
                        return;
                    }
                    this.change(|s| set(s, value), cx);
                },
                cx,
            )))
            .when(quick == Quick::Own || self.recording_own == Some(trigger), |rows| {
                rows.child(
                    Self::row(keys_label).child(
                        div()
                            .id(ids[3])
                            .track_focus(&focus)
                            .flex()
                            .items_center()
                            .h(px(28.))
                            .px(px(10.))
                            .rounded(px(7.))
                            .bg(rgb(if waiting { 0x3a1a26 } else { RAISED }))
                            .border_1()
                            .border_color(if waiting { rgb(ACCENT) } else { rgba(EDGE) })
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(13.))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.keys_problem = None;
                                if this.recording_own != Some(trigger) {
                                    this.recording_own = None;
                                }
                                focus.focus(window);
                                cx.notify();
                            }))
                            .on_key_down(cx.listener(move |this, event, window, cx| this.shortcut_key(trigger, event, window, cx)))
                            .child(keys),
                    ),
                )
            })
    }

    /// The capture shortcut: the field the welcome window uses too, or on Wayland, where apps
    /// get no global shortcuts, the command to bind in the desktop's settings.
    fn capture_row(&self) -> gpui::AnyElement {
        #[cfg(target_os = "linux")]
        if crate::wayland::is_session() {
            return div()
                .child(Self::row("Capture shortcut"))
                .child(Self::command_hint(Trigger::Main, "capture-command"))
                .into_any_element();
        }
        div().px(px(10.)).child(self.capture_shortcut.clone()).into_any_element()
    }

    /// Wayland: binding this installation's command for `trigger` in the desktop's settings
    /// stands in for a global shortcut. A hint, and a button that copies the command.
    #[cfg(target_os = "linux")]
    fn command_hint(trigger: Trigger, id: &'static str) -> gpui::Div {
        let flags = match trigger {
            Trigger::Main => "--capture",
            Trigger::Copy => "--capture --copy",
            Trigger::Save => "--capture --save",
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .px(px(10.))
            .child(div().text_size(px(12.)).text_color(rgb(QUIET)).child(format!("Bind {flags} in your desktop settings.")))
            .when_some(crate::desktop_capture_command(trigger), |row, command| {
                row.child(Self::small_button(id).text_size(px(12.)).child("Copy command").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(command.clone()));
                }))
            })
    }

    /// Choices in one pill, the chosen one raised.
    fn segments<T: Copy + PartialEq + 'static, const N: usize>(
        &self,
        current: T,
        choices: [(&'static str, &'static str, T); N],
        set: impl Fn(&mut Self, T, &mut Window, &mut Context<Self>) + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut pill = div().flex().p(px(2.)).gap(px(2.)).rounded(px(8.)).bg(rgb(RAISED));
        for (id, label, value) in choices {
            let on = value == current;
            pill = pill.child(
                div()
                    .id(id)
                    .flex()
                    .items_center()
                    .h(px(26.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .text_color(rgb(if on { TEXT } else { SUBTLE }))
                    .when(on, |s| s.bg(rgb(0x3b3b40)))
                    .when(!on, |s| s.hover(|s| s.bg(rgba(HOVER))))
                    .on_click(cx.listener(move |this, _, window, cx| set(this, value, window, cx)))
                    .child(label),
            );
        }
        pill
    }

    fn toggle(
        &self,
        id: &'static str,
        label: &'static str,
        on: bool,
        flip: fn(&mut Settings),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // A switch: the whole row is the hit area, not just the 32 px track.
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_between()
            .h(px(36.))
            .px(px(10.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(rgba(HOVER)))
            .active(|s| s.bg(rgba(PRESSED)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.flips += 1;
                this.flipped = Some((id, this.flips));
                this.change(flip, cx)
            }))
            .child(label)
            .child(switch(id, on, self.flipped.filter(|(which, _)| *which == id).map(|(_, n)| n)))
    }

    fn row(label: &'static str) -> gpui::Div {
        div().flex().items_center().justify_between().h(px(36.)).px(px(10.)).child(label)
    }

    fn small_button(id: &'static str) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .h(px(28.))
            .min_w(px(28.))
            .px(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(rgba(HOVER)))
            .active(|s| s.bg(rgba(PRESSED)))
    }

    fn section(title: &'static str) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(div().px(px(10.)).pb(px(4.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(QUIET)).child(title))
    }

    fn select_ocr(&mut self, engine: OcrEngine, cx: &mut Context<Self>) {
        if !matches!(self.paddle_status, PaddleStatus::Downloading) {
            self.paddle_status = PaddleStatus::Idle;
        }
        self.change(|s| s.ocr_engine = Some(engine), cx);
    }

    fn run_background<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
        apply: impl FnOnce(&mut Self, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let (sender, receiver) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = sender.send_blocking(work());
        });
        cx.spawn(async move |this, cx| {
            if let Ok(result) = receiver.recv().await {
                let _ = this.update(cx, |this, cx| {
                    apply(this, result);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn download_paddle(&mut self, cx: &mut Context<Self>) {
        if matches!(self.paddle_status, PaddleStatus::Downloading) {
            return;
        }
        let Some(package) = crate::paddle::package() else {
            return;
        };
        self.paddle_status = PaddleStatus::Downloading;
        cx.notify();
        self.run_background(
            move || package.install(),
            |this, result| {
                this.paddle_status = match result {
                    Ok(()) => PaddleStatus::Installed,
                    Err(error) => PaddleStatus::Error(error),
                };
            },
            cx,
        );
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await
                && let Some(folder) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| this.change(|saved| saved.folder = Some(folder), cx));
            }
        })
        .detach();
    }

    fn check_updates(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update_status, UpdateStatus::Checking | UpdateStatus::Installing(_)) {
            return;
        }
        self.update_status = UpdateStatus::Checking;
        cx.notify();
        self.run_background(
            crate::update::check_latest,
            |this, result| {
                this.saved = settings::load();
                this.update_status = match result {
                    Ok(crate::update::CheckResult::UpToDate) => UpdateStatus::UpToDate,
                    Ok(crate::update::CheckResult::UpdateAvailable(release)) => UpdateStatus::Available(release),
                    Err(message) => UpdateStatus::Error { message, release_url: None },
                };
            },
            cx,
        );
    }

    fn install_update(&mut self, release: crate::update::Release, cx: &mut Context<Self>) {
        if matches!(self.update_status, UpdateStatus::Installing(_)) {
            return;
        }
        let fallback_url = release.url.clone();
        self.update_status = UpdateStatus::Installing(release.clone());
        cx.notify();
        self.run_background(
            move || match crate::update::request_tray_update(&release) {
                crate::update::TrayDispatch::Completed => Ok(()),
                crate::update::TrayDispatch::Error(message) => Err(message),
                crate::update::TrayDispatch::NoTray => {
                    let _guard = StandaloneUpdateGuard::enter();
                    let installed = crate::update::install_update(&release)?;
                    crate::update::spawn_after_exit(&installed.outcome, std::process::id())?;
                    // Keep the exclusive update lock held until the OS reaps this process.
                    std::mem::forget(installed);
                    crate::debug::shutdown();
                    std::process::exit(0);
                }
            },
            move |this, result| match result {
                Ok(()) => {
                    crate::debug::shutdown();
                    std::process::exit(0);
                }
                Err(message) => {
                    this.update_status = UpdateStatus::Error {
                        message,
                        release_url: Some(fallback_url),
                    };
                }
            },
            cx,
        );
    }

    fn stepper(
        &self,
        label: &'static str,
        ids: (&'static str, &'static str),
        value: String,
        can_step: (bool, bool),
        step: (SettingsEdit, SettingsEdit),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Self::row(label).child(
            div()
                .flex()
                .items_center()
                .child(
                    Self::small_button(ids.0)
                        .child(icon_svg("minus.svg", 14., if can_step.0 { TEXT } else { QUIET }))
                        .on_click(cx.listener(move |this, _, _, cx| this.change(step.0, cx))),
                )
                .child(div().w(px(36.)).text_center().font_family(MONO_FONT).child(value))
                .child(
                    Self::small_button(ids.1)
                        .child(icon_svg("plus.svg", 14., if can_step.1 { TEXT } else { QUIET }))
                        .on_click(cx.listener(move |this, _, _, cx| this.change(step.1, cx))),
                ),
        )
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.saved;
        let quality = s.quality;
        // Without a chosen folder, direct saves go to Pictures on every platform; Windows lets
        // its dialog pick its own starting folder when Ask where to save is on.
        let folder: SharedString = s.folder.as_ref().map_or_else(
            || if cfg!(windows) && s.ask_save { "Windows default".into() } else { "Pictures".into() },
            |f| f.display().to_string().into(),
        );
        let typing = self.command_focus.is_focused(window);

        let delay = s.delay;
        let shortcuts = Self::section("Shortcut")
            .child(self.capture_row())
            .child(self.stepper(
                "Delay before capture",
                ("delay-down", "delay-up"),
                format!("{delay} s"),
                (delay > 0, delay < 10),
                (|s| s.delay = s.delay.saturating_sub(1), |s| s.delay = (s.delay + 1).min(10)),
                cx,
            ))
            .child(self.quick_rows(Trigger::Copy, window, cx))
            .child(self.quick_rows(Trigger::Save, window, cx))
            .child(
                div().px(px(10.)).text_size(px(12.)).text_color(rgb(if self.keys_problem.is_some() { 0xff8a8a } else { QUIET })).child(
                    self.keys_problem.clone().unwrap_or_else(|| {
                        let main = match (s.quick_copy == Quick::Main, s.quick_save == Quick::Main) {
                            (true, true) => "copies and saves the selection as soon as you let go",
                            (true, false) => "copies the selection as soon as you let go",
                            (false, true) => "saves the selection to the save folder as soon as you let go",
                            (false, false) => "shows Copy, Save and Edit under the selection",
                        };
                        format!("The main shortcut {main}.")
                    }),
                ),
            );

        let capture = Self::section("Capture screen")
            .child(self.toggle("snap", "Snap to windows", s.snap, |s| s.snap = !s.snap, cx))
            .child(self.toggle("magnifier", "Magnifier", s.magnifier, |s| s.magnifier = !s.magnifier, cx))
            .child(self.toggle("cursor", "Include cursor", s.cursor, |s| s.cursor = !s.cursor, cx))
            .child(self.toggle("icon-only", "Icon-only buttons", s.icon_only, |s| s.icon_only = !s.icon_only, cx));

        let saving = Self::section("Saving")
            .child(self.toggle("ask-save", "Ask where to save", s.ask_save, |s| s.ask_save = !s.ask_save, cx))
            .child(
                Self::row("Save folder").gap(px(12.)).child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .min_w_0()
                        .child(div().min_w_0().truncate().text_color(rgb(SUBTLE)).text_size(px(13.)).child(folder))
                        .child(
                            Self::small_button("folder")
                                .flex_none()
                                .font_weight(FontWeight::MEDIUM)
                                .child("Change")
                                .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx))),
                        ),
                ),
            )
            .child(self.stepper(
                "JPEG quality",
                ("quality-down", "quality-up"),
                quality.to_string(),
                (quality > 10, quality < 100),
                (|s| s.quality = s.quality.saturating_sub(5).max(10), |s| s.quality = (s.quality + 5).min(100)),
                cx,
            ));

        let notifications = s.notifications;
        let after = Self::section("After capture")
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .px(px(10.))
                    .pb(px(4.))
                    .child(
                        div()
                            .id("command")
                            .track_focus(&self.command_focus)
                            .flex()
                            .items_center()
                            .h(px(36.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .bg(rgb(RAISED))
                            .border_1()
                            .border_color(if typing { rgba(FOCUS) } else { rgba(EDGE) })
                            .cursor_text()
                            .overflow_hidden()
                            .font_family(MONO_FONT)
                            .text_size(px(12.))
                            .whitespace_nowrap()
                            .on_click(cx.listener(|this, _, window, _| this.command_focus.focus(window)))
                            .on_key_down(cx.listener(Self::command_key))
                            .child(if self.command.is_empty() && !typing {
                                div().text_color(rgb(QUIET)).child("curl -s -F file=@{file} https://…")
                            } else {
                                // The auto margin keeps short commands on the left. When the text
                                // overflows, end alignment keeps the typing end in view.
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .justify_end()
                                    .child(
                                        div()
                                            .mr_auto()
                                            .flex()
                                            .flex_shrink_0()
                                            .items_center()
                                            .child(self.command.clone())
                                            .when(typing, |s| s.child(div().w(px(1.5)).h(px(16.)).ml(px(1.)).bg(rgb(TEXT)))),
                                    )
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(if self.command_problem.is_some() { 0xff8a8a } else { QUIET }))
                            .child(self.command_problem.unwrap_or("Runs after every copy or save. {file} is the image; a link it prints is copied.")),
                    ),
            )
            .child(self.toggle(
                "sound",
                "Capture sounds",
                s.sound,
                |s| s.sound = !s.sound,
                cx,
            ))
            .when(cfg!(any(windows, target_os = "linux")), |section| {
                section.child(self.toggle(
                    "notifications",
                    if cfg!(windows) { "Tray notifications" } else { "Notifications" },
                    notifications,
                    |s| s.notifications = !s.notifications,
                    cx,
                ))
            });

        let updates = if self.install.is_managed() {
            let manager = self.install.manager_name().unwrap_or("your package manager");
            let mut section = Self::section("Updates").child(
                div()
                    .px(px(10.))
                    .text_size(px(12.))
                    .text_color(rgb(SUBTLE))
                    .child(format!("Updates are managed by {manager}.")),
            );
            if let Some(command) = self.install.upgrade_command() {
                section = section.child(
                    div()
                        .mx(px(10.))
                        .mt(px(4.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .bg(rgb(RAISED))
                        .border_1()
                        .border_color(rgba(EDGE))
                        .font_family(MONO_FONT)
                        .text_size(px(12.))
                        .text_color(rgb(TEXT))
                        .child(command),
                );
            }
            section
        } else {
            enum UpdateAction {
                Check { busy: bool },
                Install(crate::update::Release),
                Installing,
                OpenUrl { label: &'static str, url: String },
            }

            let transport_ok = crate::update::transport_available();
            let (status_text, status_color, action_kind): (SharedString, u32, UpdateAction) =
                match &self.update_status {
                    UpdateStatus::Idle if !transport_ok => (
                        "Install curl to check for updates.".into(),
                        0xff8a8a,
                        UpdateAction::Check { busy: false },
                    ),
                    UpdateStatus::Idle if s.check_updates => (
                        "Checks for updates once a day.".into(),
                        QUIET,
                        UpdateAction::Check { busy: false },
                    ),
                    UpdateStatus::Idle => (
                        "Automatic checks are off.".into(),
                        QUIET,
                        UpdateAction::Check { busy: false },
                    ),
                    UpdateStatus::Checking => (
                        "Checking for updates...".into(),
                        SUBTLE,
                        UpdateAction::Check { busy: true },
                    ),
                    UpdateStatus::UpToDate => (
                        concat!("Up to date (", env!("CARGO_PKG_VERSION"), ").").into(),
                        SUBTLE,
                        UpdateAction::Check { busy: false },
                    ),
                    UpdateStatus::Available(release) if release.can_install() => (
                        format!("Version {} is available.", release.version).into(),
                        TEXT,
                        UpdateAction::Install(release.clone()),
                    ),
                    UpdateStatus::Available(release) => (
                        format!("Version {} is available.", release.version).into(),
                        TEXT,
                        UpdateAction::OpenUrl {
                            label: "Download",
                            url: release.url.clone(),
                        },
                    ),
                    UpdateStatus::Installing(release) => (
                        format!("Updating to {}...", release.version).into(),
                        SUBTLE,
                        UpdateAction::Installing,
                    ),
                    UpdateStatus::Error { message, release_url: Some(url) } => (
                        message.clone().into(),
                        0xff8a8a,
                        UpdateAction::OpenUrl {
                            label: "Open release page",
                            url: url.clone(),
                        },
                    ),
                    UpdateStatus::Error { message, release_url: None } => (
                        message.clone().into(),
                        0xff8a8a,
                        UpdateAction::Check { busy: false },
                    ),
                };
            let action = match action_kind {
                UpdateAction::Install(release) => Self::small_button("install-update")
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .child("Update now")
                    .on_click(cx.listener(move |this, _, _, cx| this.install_update(release.clone(), cx))),
                UpdateAction::Installing => Self::small_button("installing-update")
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(QUIET))
                    .child("Updating..."),
                UpdateAction::OpenUrl { label, url } => Self::small_button("download-update")
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .child(label)
                    .on_click(move |_, _, cx| cx.open_url(&url)),
                UpdateAction::Check { busy } => Self::small_button("check-updates-now")
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if busy { QUIET } else { TEXT }))
                    .child("Check now")
                    .on_click(cx.listener(|this, _, _, cx| this.check_updates(cx))),
            };
            Self::section("Updates")
                .child(self.toggle(
                    "check-updates",
                    "Check for updates",
                    s.check_updates,
                    |s| s.check_updates = !s.check_updates,
                    cx,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .px(px(10.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(status_color))
                                .child(status_text),
                        )
                        .child(action),
                )
        };

        let column = || div().w(px(COLUMN)).flex_none().flex().flex_col().gap(px(16.));
        let right = column()
            .child(saving)
            .child(after)
            .when(cfg!(target_os = "macos"), |view| {
                view.child(self.toggle(
                    "dock-icon",
                    "Show Dock icon",
                    s.dock_icon,
                    |s| s.dock_icon = !s.dock_icon,
                    cx,
                ))
            })
            .when_some(crate::paddle::package(), |view, package| {
                let installed = package.installed();
                let mut ocr = div().flex().flex_col().gap(px(4.)).child(
                    Self::row("Text recognition").child(self.segments(
                        s.ocr_engine,
                        [
                            ("ocr-system", system_ocr_label(), Some(OcrEngine::System)),
                            ("ocr-paddle", "PaddleOCR", Some(OcrEngine::Paddle)),
                        ],
                        |this, engine, _, cx| {
                            if let Some(engine) = engine {
                                this.select_ocr(engine, cx);
                            }
                        },
                        cx,
                    )),
                );
                if s.ocr_engine == Some(OcrEngine::Paddle) {
                    let status: Option<(SharedString, u32, Option<&'static str>)> = match &self.paddle_status {
                        PaddleStatus::Downloading => Some(("Downloading PaddleOCR...".into(), SUBTLE, None)),
                        PaddleStatus::Installed => Some(("PaddleOCR is ready.".into(), SUBTLE, None)),
                        PaddleStatus::Error(error) if !installed => {
                            Some((error.clone().into(), 0xff8a8a, Some("Retry")))
                        }
                        _ if !installed => Some((
                            format!("Downloads {:.1} MB on first use.", package.download_size_mb()).into(),
                            QUIET,
                            Some("Download"),
                        )),
                        _ => None,
                    };
                    if let Some((text, color, action)) = status {
                        ocr = ocr.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.))
                                .px(px(10.))
                                .child(div().min_w_0().flex_1().text_size(px(12.)).text_color(rgb(color)).child(text))
                                .when_some(action, |row, label| {
                                    row.child(
                                        Self::small_button("download-paddle")
                                            .flex_none()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(label)
                                            .on_click(cx.listener(|this, _, _, cx| this.download_paddle(cx))),
                                    )
                                }),
                        );
                    }
                }
                view.child(ocr)
            })
            .child(updates);

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(PAD))
            .pt(px(18.))
            .bg(rgb(BG))
            .font_family(UI_FONT)
            .text_size(px(14.))
            .text_color(rgb(TEXT))
            .child(div().flex().gap(px(GUTTER)).child(column().child(shortcuts).child(capture)).child(right))
            .child(div().flex_1())
            .child(
                // The version, so bug reports can say which build they came from.
                div().flex().items_center().justify_between().child(
                    div().text_size(px(12.)).text_color(rgb(SUBTLE)).child(concat!("Enquadre ", env!("CARGO_PKG_VERSION"))),
                ).child(
                    Self::small_button("file")
                        .text_size(px(12.))
                        .text_color(rgb(SUBTLE))
                        .child("Open settings file")
                        .on_click(|_, _, _| settings::open_in_editor()),
                ),
            )
    }
}

static STANDALONE_UPDATE: std::sync::OnceLock<(std::sync::Mutex<bool>, std::sync::Condvar)> =
    std::sync::OnceLock::new();

fn standalone_update_state() -> &'static (std::sync::Mutex<bool>, std::sync::Condvar) {
    STANDALONE_UPDATE.get_or_init(|| (std::sync::Mutex::new(false), std::sync::Condvar::new()))
}

fn standalone_update_in_progress() -> bool {
    *standalone_update_state().0.lock().unwrap()
}

struct StandaloneUpdateGuard;

impl StandaloneUpdateGuard {
    fn enter() -> Self {
        *standalone_update_state().0.lock().unwrap() = true;
        Self
    }
}

impl Drop for StandaloneUpdateGuard {
    fn drop(&mut self) {
        let (lock, cv) = standalone_update_state();
        *lock.lock().unwrap() = false;
        cv.notify_all();
    }
}

fn wait_for_standalone_update() {
    let (lock, cv) = standalone_update_state();
    let mut active = lock.lock().unwrap();
    while *active {
        active = cv.wait(active).unwrap();
    }
}

/// Runs the settings window until it is closed.
pub fn run() {
    crate::ui::run_windowed(|cx: &mut App| {
        cx.on_app_quit(|_| {
            wait_for_standalone_update();
            async {}
        })
        .detach();
        #[cfg(target_os = "macos")]
        {
            crate::unix::apply_mac_activation_policy(settings::load().dock_icon);
            crate::unix::observe_dock_icon_changes(crate::unix::sync_mac_child_dock_policy);
        }
        let bounds = Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx);
        let options = gpui::WindowOptions {
            window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions { title: Some("Enquadre settings".into()), ..Default::default() }),
            is_resizable: false,
            is_minimizable: !cfg!(target_os = "macos") || settings::load().dock_icon,
            ..Default::default()
        };
        let _ = cx.open_window(options, |window, cx| {
            // Keep a standalone (no-tray) Settings process alive while replacing files on disk so
            // closing the window cannot interrupt a binary swap or skip rollback.
            window.on_window_should_close(cx, |_, _| !standalone_update_in_progress());
            #[cfg(windows)]
            crate::win::forward_print_screen(window, cx);
            cx.new(|cx| {
                let saved = settings::load();
                // The capture shortcut saves itself; reload after each change so the quick
                // shortcuts are checked against, and derived from, the new one.
                let capture_shortcut = cx.new(CaptureShortcut::new);
                cx.observe(&capture_shortcut, |this: &mut SettingsView, _, cx| {
                    this.saved = settings::load();
                    cx.notify();
                })
                .detach();
                SettingsView {
                    command: saved.after.clone().unwrap_or_default(),
                    saved,
                    capture_shortcut,
                    command_focus: cx.focus_handle(),
                    command_problem: None,
                    copy_keys: cx.focus_handle(),
                    save_keys: cx.focus_handle(),
                    keys_problem: None,
                    recording_own: None,
                    flipped: None,
                    flips: 0,
                    install: crate::update::install_method(),
                    update_status: UpdateStatus::Idle,
                    paddle_status: PaddleStatus::Idle,
                }
            })
        });
        cx.activate(true);
    });
    wait_for_standalone_update();
}

