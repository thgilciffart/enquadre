//! Shared GPUI shell, theme tokens, bundled icons, and multi-window widgets.
//!
//! Used by the editor, settings, welcome, and countdown windows so none of them depend on
//! `editor_ui` just for theme tokens or app bootstrap.

use crate::settings::{self, Settings};
use crate::shortcuts::{accelerator, hotkey_label, main_accelerator, main_label, same_accelerator, save_main_shortcut};
use gpui::prelude::*;
use gpui::{
    AnimationExt, App, AssetSource, BoxShadow, Context, FocusHandle, FontWeight, Hsla, KeyDownEvent, SharedString,
    Window, div, linear_color_stop, linear_gradient, point, px, rgb, rgba, svg,
};
use std::borrow::Cow;

// edit.here "Alloy" dark theme tokens.
pub(crate) const BG: u32 = 0x171719; // neutral-1: header and stage
pub(crate) const RAISED: u32 = 0x2a2a2e; // neutral-3: label pills, logo plate
pub(crate) const TRACK: u32 = 0x3b3b40; // neutral-4: slider track
pub(crate) const MUTED: u32 = 0x80808a; // neutral-6: disabled icons only (3.5:1, too faint for text)
pub(crate) const QUIET: u32 = 0x9696a0; // quiet labels: 4.6:1 on the panel
pub(crate) const SUBTLE: u32 = 0xababb4; // neutral-7: number badges, values
pub(crate) const TEXT: u32 = 0xfafafa; // neutral-10
// Burgundy accent (Enquadre's own; edit.here uses lavender). ACCENT is the light wine used
// for lines, rings and slider fills on the dark stage; the Save button uses the deeper
// BUTTON_* shades with light text. Values are OKLCH hue 4 at L 0.70 / 0.50 / 0.44 / 0.54.
pub(crate) const ACCENT: u32 = 0xe07a95;
pub(crate) const ACCENT_TEXT: u32 = 0x202023;
pub(crate) const BUTTON_TOP: u32 = 0xa43459;
pub(crate) const BUTTON_BOTTOM: u32 = 0x8d264a;
pub(crate) const BUTTON_HOVER: u32 = 0xb43e64;
pub(crate) const BUTTON_PRESSED: u32 = 0x7d2142;
pub(crate) const BURGUNDY: u32 = 0x721e3b;
pub(crate) const EDGE: u32 = 0x80808a33; // inset 1px edge on raised controls
pub(crate) const HOVER: u32 = 0x80808a26;
pub(crate) const PRESSED: u32 = 0x80808a40;
// Neutral, not the accent: it must read on the panel and on the burgundy Save button alike.
pub(crate) const FOCUS: u32 = 0xfafafa99;
pub(crate) const DOT: u32 = 0x55555d8c; // stage dot grid

pub(crate) const UI_FONT: &str = "Inter";
pub(crate) const MONO_FONT: &str = "Ioskeley Mono";

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

static ICON_BYTES: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();

/// Serves the bundled SVG icons to `svg().path(..)`.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, range)| {
                let bytes = ICON_BYTES.get_or_init(|| {
                    crate::fonts::inflate(include_bytes!(concat!(env!("OUT_DIR"), "/icons.deflate")))
                });
                Cow::Borrowed(&bytes[range.clone()])
            }))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS.iter().map(|(name, _)| (*name).into()).collect())
    }
}

#[test]
fn bundled_icons_match_source_files() {
    for (name, _) in ICONS {
        let source = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons").join(name))
            .expect("source icon exists");
        assert_eq!(Assets.load(name).unwrap().unwrap().as_ref(), source, "{name}");
    }
    assert!(Assets.load("missing.svg").unwrap().is_none());
}

/// Register the bundled fonts before the first window. Inflate them while the UI platform starts.
pub(crate) fn run(start: impl FnOnce(&mut App) + 'static) {
    let fonts = std::thread::spawn(|| {
        let _span = crate::debug::span("editor.fonts_inflate");
        crate::fonts::editor_faces()
    });
    gpui::Application::new().with_assets(Assets).run(move |cx| {
        crate::debug::mark("editor.gpui_ready");
        {
            let _span = crate::debug::span("editor.fonts_add");
            cx.text_system()
                .add_fonts(fonts.join().expect("bundled font loader panicked"))
                .expect("bundled fonts are valid");
            crate::render::set_text_system(cx.text_system().clone());
        }
        start(cx);
        // On macOS, GPUI quits through `NSApplication terminate:`, which exits without
        // returning from `Application::run`. Flush here so queued audio drains before exit.
        cx.on_app_quit(|_| {
            crate::sound::flush();
            async {}
        })
        .detach();
    });
}

/// Runs a child app until its last window closes.
pub(crate) fn run_windowed(start: impl FnOnce(&mut App) + 'static) {
    run(move |cx| {
        // Both Linux backends stop their event loop when the last window drops. Calling
        // quit here re-enters the X11 client during its WM_DELETE_WINDOW callback.
        #[cfg(not(target_os = "linux"))]
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        start(cx);
    });
}

/// A horizontal hairline for menus.
pub(crate) fn divider_h() -> impl IntoElement {
    div().w_full().h(px(1.)).my(px(4.)).bg(rgba(EDGE))
}

pub(crate) fn icon_svg(path: &'static str, size: f32, color: u32) -> gpui::Svg {
    svg().path(path).flex_none().size(px(size)).text_color(rgb(color))
}

/// Shortcut labels as this platform writes them: the editor accepts Cmd for Ctrl on macOS, so
/// its labels say ⌘ (and ⇧ for Shift) there.
pub(crate) fn platform_keys(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        keys.replace("Ctrl+Shift+", "⇧⌘").replace("Ctrl+", "⌘")
    } else {
        keys.to_owned()
    }
}

pub(crate) fn quiet(text: &'static str) -> impl IntoElement {
    div().flex_none().text_color(rgb(QUIET)).child(text)
}

pub(crate) fn divider() -> impl IntoElement {
    div().flex_none().w(px(1.)).h(px(20.)).mx(px(2.)).bg(rgba(EDGE))
}

pub(crate) fn control_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: Hsla::black().opacity(0.25),
        offset: point(px(0.), px(1.)),
        blur_radius: px(3.),
        spread_radius: px(0.),
    }]
}

/// edit.here's raised button surface: a soft top-lit gradient over the stage color plus a
/// 1px edge. GPUI has no inset shadows, so the edge is a border.
pub(crate) fn raised<E: Styled>(element: E) -> E {
    element
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgb(0x2c2c2f), 0.),
            linear_color_stop(rgb(0x19191b), 1.),
        ))
        .border_color(rgba(EDGE))
        .shadow(control_shadow())
}

/// Enquadre's burgundy primary button fill, hover, and pressed states.
pub(crate) fn primary_fill<E: Styled + InteractiveElement + gpui::StatefulInteractiveElement>(element: E) -> E {
    element
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgb(BUTTON_TOP), 0.),
            linear_color_stop(rgb(BUTTON_BOTTOM), 1.),
        ))
        .hover(|s| s.bg(rgb(BUTTON_HOVER)))
        .active(|s| s.bg(rgb(BUTTON_PRESSED)))
}

/// The floating panel used by the dock, trays, menus and the zoom pill.
pub(crate) fn panel() -> gpui::Div {
    div()
        .flex()
        .items_center()
        .rounded(px(12.))
        .border_1()
        .border_color(rgba(EDGE))
        .bg(linear_gradient(
            180.,
            linear_color_stop(rgb(0x2e2e31), 0.),
            linear_color_stop(rgb(0x1f1f22), 1.),
        ))
        .shadow(vec![
            BoxShadow {
                color: Hsla::black().opacity(0.18),
                offset: point(px(0.), px(3.)),
                blur_radius: px(9.),
                spread_radius: px(0.),
            },
            BoxShadow {
                color: Hsla::black().opacity(0.28),
                offset: point(px(0.), px(12.)),
                blur_radius: px(36.),
                spread_radius: px(0.),
            },
        ])
        .occlude()
}

/// Light tooltip with key hints, as in edit.here.
pub(crate) struct Tip {
    pub(crate) label: SharedString,
    pub(crate) keys: Option<SharedString>,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(8.))
            .bg(rgb(TEXT))
            .shadow(control_shadow())
            .font_family(UI_FONT)
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(BG))
            .child(self.label.clone())
            .when_some(self.keys.clone(), |tip, keys| {
                tip.child(
                    div()
                        .px(px(4.))
                        .rounded(px(4.))
                        .bg(rgb(BG))
                        .text_color(rgb(TEXT))
                        .font_family(MONO_FONT)
                        .text_size(px(11.))
                        .child(platform_keys(&keys)),
                )
            })
    }
}

// ---- capture shortcut ---------------------------------------------------------------------------

/// The capture-shortcut field the settings and welcome windows share: the saved shortcut as key
/// caps. Clicking them records, and the first full combination pressed is checked and saved at
/// once, like the quick-shortcut fields; Enter or a click elsewhere stops recording, Escape
/// cancels it. Both windows run while the tray has released its keys, so the current shortcut
/// can be pressed too, and the tray registers the saved one when the window closes.
pub struct CaptureShortcut {
    keys: FocusHandle,
    problem: Option<String>,
}

impl CaptureShortcut {
    pub fn new(cx: &mut Context<Self>) -> Self {
        CaptureShortcut { keys: cx.focus_handle(), problem: None }
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        cx.stop_propagation();
        match stroke.key.as_str() {
            // Nothing waits to be saved: a combination is saved as soon as it is pressed.
            "escape" | "enter" if !stroke.modifiers.modified() => {
                self.problem = None;
                window.blur();
            }
            "shift" | "control" | "alt" | "platform" | "function" => return,
            _ => self.save(accelerator(event), window),
        }
        cx.notify();
    }

    fn save(&mut self, keys: Result<String, String>, window: &mut Window) {
        match keys.and_then(|keys| save_main_shortcut(&keys)) {
            Ok(()) => {
                self.problem = None;
                window.blur();
            }
            Err(problem) => self.problem = Some(problem),
        }
    }
}

impl Render for CaptureShortcut {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = self.keys.is_focused(window);
        let saved = settings::load();
        let main = main_accelerator(&saved);
        let keys: Vec<SharedString> = if waiting {
            vec!["Press keys…".into()]
        } else {
            main_label(&saved).split('+').map(|k| SharedString::from(k.to_owned())).collect()
        };
        let mut caps = div()
            .id("capture-keys")
            .track_focus(&self.keys)
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .rounded(px(8.))
            .on_click(cx.listener(|this, _, window, cx| {
                this.problem = None;
                this.keys.focus(window);
                cx.notify();
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                if this.keys.is_focused(window) {
                    this.problem = None;
                    window.blur();
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(Self::key));
        for (i, key) in keys.into_iter().enumerate() {
            if i > 0 {
                caps = caps.child(div().text_size(px(12.)).text_color(rgb(QUIET)).child("+"));
            }
            caps = caps.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(30.))
                    .min_w(px(32.))
                    .px(px(10.))
                    .justify_center()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(if waiting { rgb(ACCENT) } else { rgba(EDGE) })
                    .bg(rgb(if waiting { 0x3a1a26 } else { RAISED }))
                    .font_weight(FontWeight::MEDIUM)
                    .text_size(px(13.))
                    .child(key),
            );
        }
        // The way back to the default, offered once the shortcut is another. It sits on the
        // line below, with any problem, because the welcome window has no room beside the caps.
        let reset = main_accelerator(&Settings::default())
            .filter(|default| !waiting && !main.as_deref().is_some_and(|main| same_accelerator(main, default)));
        div()
            .flex()
            .flex_col()
            .child(div().flex().items_center().justify_between().min_h(px(40.)).child("Capture shortcut").child(caps))
            .when(self.problem.is_some() || reset.is_some(), |column| {
                column.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .pb(px(4.))
                        .text_size(px(12.))
                        .child(div().text_color(rgb(0xff8a8a)).children(self.problem.clone()))
                        .children(reset.map(|default| {
                            div()
                                .id("capture-reset")
                                .flex_none()
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(6.))
                                .text_color(rgb(SUBTLE))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(HOVER)))
                                .active(|s| s.bg(rgba(PRESSED)))
                                .child(format!("Reset to {}", hotkey_label(&default)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.save(Ok(default.clone()), window);
                                    cx.notify();
                                }))
                        })),
                )
            })
    }
}

// ---- switch -------------------------------------------------------------------------------------

/// The app's motion curve: a quick ease-out that overshoots a little and settles, the CSS
/// `cubic-bezier(0.175, 0.885, 0.32, 1.1)`. Solves the curve's x for `x` with Newton steps.
fn ease(x: f32) -> f32 {
    let (x1, y1, x2, y2) = (0.175, 0.885, 0.32, 1.1);
    let curve = |a: f32, b: f32, t: f32| 3. * a * (1. - t) * (1. - t) * t + 3. * b * (1. - t) * t * t + t * t * t;
    let mut t = x;
    for _ in 0..8 {
        let slope = 3. * x1 * (1. - t) * (1. - t) + 6. * (x2 - x1) * (1. - t) * t + 3. * (1. - x2) * t * t;
        if slope.abs() < 1e-6 {
            break;
        }
        t = (t - (curve(x1, x2, t) - x) / slope).clamp(0., 1.);
    }
    curve(y1, y2, t)
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0., 1.);
    let channel = |shift: u32| {
        let (a, b) = ((a >> shift & 0xff) as f32, (b >> shift & 0xff) as f32);
        ((a + (b - a) * t).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// A switch track at `t` (0 off, 1 on; a little past either end while it overshoots).
fn track(t: f32) -> gpui::Div {
    div()
        .relative()
        .flex_none()
        .w(px(32.))
        .h(px(18.))
        .rounded_full()
        .bg(rgb(mix(0x3b3b40, ACCENT, t)))
        .child(
            div()
                .absolute()
                .top(px(2.))
                .left(px(2. + 14. * t))
                .size(px(14.))
                .rounded_full()
                .bg(rgb(mix(SUBTLE, 0x202023, t))),
        )
}

/// A switch, showing `on`. `flip` is set when this switch has just been changed (a number that
/// is new for each change): the knob then slides over in 150 ms instead of jumping. Switches
/// drawn for the first time, or redrawn for other reasons, just show their state.
pub(crate) fn switch(id: &'static str, on: bool, flip: Option<usize>) -> gpui::AnyElement {
    let to = if on { 1. } else { 0. };
    match flip {
        Some(n) => track(1. - to)
            .with_animation(
                gpui::ElementId::NamedInteger(id.into(), n as u64),
                // The curve is applied here, not with `with_easing`: it overshoots past 1, and
                // gpui asserts (in debug builds) that an eased value stays within 0..=1.
                gpui::Animation::new(std::time::Duration::from_millis(150)),
                move |_, t| track((1. - to) + (2. * to - 1.) * ease(t)),
            )
            .into_any_element(),
        None => track(to).into_any_element(),
    }
}

