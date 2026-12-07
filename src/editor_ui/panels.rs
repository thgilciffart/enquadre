//! Floating editor panels: color picker, zoom pill, star card, OCR popup, and shortcuts sheet.

use super::actions::{Action, parse_hex};
use super::canvas::{hsv_to_rgb, ocr_panel_left};
use super::*;
use crate::ui::{
    ACCENT, EDGE, FOCUS, HOVER, MONO_FONT, MUTED, PRESSED, QUIET, RAISED, SUBTLE, TEXT, icon_svg, panel, platform_keys,
    primary_fill,
};

impl EditorView {
    pub(super) fn picker_panel(&self, (h, s, v): (f32, f32, f32), window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let probes = self.probes.clone();
        let probes2 = self.probes.clone();
        let hue = hsv_to_rgb((h, 1., 1.));
        let color = hsv_to_rgb((h, s, v));
        let mut hue_bar = div().relative().flex().w(px(200.)).h(px(12.)).rounded(px(6.)).overflow_hidden();
        for i in 0..6 {
            hue_bar = hue_bar.child(div().flex_1().h_full().bg(linear_gradient(
                90.,
                linear_color_stop(rgb(hsv_to_rgb((i as f32 / 6., 1., 1.))), 0.),
                linear_color_stop(rgb(hsv_to_rgb(((i + 1) as f32 / 6., 1., 1.))), 1.),
            )));
        }
        let hue_bar = div()
            .id("hue")
            .relative()
            .cursor_pointer()
            .child(hue_bar)
            .child(canvas(move |b, _, _| probes[Probe::Hue as usize].set(b), |_, _, _, _| {}).absolute().size_full())
            .child(div().absolute().top(px(-2.)).left(px(200. * h - 4.)).w(px(8.)).h(px(16.)).rounded(px(3.)).border_2().border_color(rgb(TEXT)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| {
                this.focus.focus(window);
                this.slide(Probe::Hue, e.position, true);
                cx.stop_propagation();
                this.changed(window, cx);
            }));
        let shade = div()
            .id("shade")
            .relative()
            .w(px(200.))
            .h(px(120.))
            .rounded(px(6.))
            .cursor_crosshair()
            .bg(linear_gradient(90., linear_color_stop(rgb(0xffffff), 0.), linear_color_stop(rgb(hue), 1.)))
            .child(
                div().absolute().size_full().rounded(px(6.)).bg(linear_gradient(
                    180.,
                    linear_color_stop(gpui::transparent_black(), 0.),
                    linear_color_stop(gpui::black(), 1.),
                )),
            )
            .child(canvas(move |b, _, _| probes2[Probe::Shade as usize].set(b), |_, _, _, _| {}).absolute().size_full())
            .child(
                div()
                    .absolute()
                    .left(px(200. * s - 6.))
                    .top(px(120. * (1. - v) - 6.))
                    .size(px(12.))
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(TEXT))
                    .bg(rgb(color)),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| {
                this.focus.focus(window);
                this.slide(Probe::Shade, e.position, true);
                cx.stop_propagation();
                this.changed(window, cx);
            }));
        let focused = self.hex_focus.is_focused(window);
        let hex_text = if focused {
            self.hex_input.clone()
        } else {
            crate::chrome::format_hex(render::rgb(color))
        };
        let invalid = focused && !self.hex_input.is_empty() && parse_hex(&self.hex_input).is_none();
        let hex_border = if invalid {
            rgb(0xff8a8a).into()
        } else if focused {
            rgba(FOCUS)
        } else {
            rgba(EDGE)
        };
        let hex_field = div()
            .id("picker-hex")
            .track_focus(&self.hex_focus)
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .h(px(28.))
            .px(px(8.))
            .rounded(px(6.))
            .bg(rgb(RAISED))
            .border_1()
            .border_color(hex_border)
            .font_family(MONO_FONT)
            .text_size(px(12.))
            .text_color(rgb(if focused { TEXT } else { SUBTLE }))
            .cursor_text()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                cx.stop_propagation();
                let was_focused = this.hex_focus.is_focused(window);
                if !was_focused {
                    this.commit_composition(window);
                    this.hex_input = crate::chrome::format_hex(render::rgb(this.current_color()));
                    this.hex_select_all = true;
                    this.hex_focus.focus(window);
                } else {
                    this.hex_select_all = false;
                }
                cx.notify();
            }))
            .on_key_down(cx.listener(Self::hex_key))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .when(focused && self.hex_select_all && !hex_text.is_empty(), |s| {
                                s.px(px(2.)).rounded(px(3.)).bg(rgba(0xe07a9540))
                            })
                            .child(hex_text),
                    )
                    .when(focused && !self.hex_select_all, |s| {
                        s.child(div().w(px(1.5)).h(px(13.)).ml(px(1.)).bg(rgb(TEXT)))
                    }),
            );
        panel()
            .id("picker")
            .flex_col()
            .items_start()
            .gap(px(10.))
            .p(px(10.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(shade)
            .child(hue_bar)
            .child(
                div()
                    .w(px(200.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .size(px(20.))
                            .flex_none()
                            .rounded(px(5.))
                            .bg(rgb(color))
                            .border_1()
                            .border_color(rgba(0xfafafa26)),
                    )
                    .child(hex_field)
                    .child(
                        self.icon_button(
                            Control::PickerCopy,
                            "copy.svg",
                            Action::CopyColor(color),
                            ("Copy hex", None),
                            true,
                            cx,
                        )
                        .size(px(28.)),
                    )
                    .child(
                        self.icon_button(
                            Control::PickerSample,
                            "eyedropper.svg",
                            Action::SampleColor,
                            ("Pick from image", Some("I")),
                            true,
                            cx,
                        )
                        .size(px(28.)),
                    ),
            )
    }

    pub(super) fn zoom_pill(&self, zoom: f32, scale: f32, cx: &Context<Self>) -> impl IntoElement {
        let fitted = self.zoom.is_none();
        panel()
            .id("zoom")
            .p(px(4.))
            .gap(px(2.))
            .child(self.icon_button(Control::ZoomOut, "minus.svg", Action::Zoom(-1), ("Zoom out", Some("-")), true, cx))
            .child(
                self.control(Control::Fit, Action::Actual, Some(("Zoom to 100%".into(), Some("Ctrl+1".into()))), cx)
                    .h(px(32.))
                    .w(px(48.))
                    .hover(|s| s.bg(rgba(HOVER)))
                    .font_family(MONO_FONT)
                    .text_size(px(12.))
                    .child(format!("{}%", (zoom * scale * 100.).round())),
            )
            .child(self.icon_button(Control::ZoomIn, "plus.svg", Action::Zoom(1), ("Zoom in", Some("=")), true, cx))
            .child(
                self.control(Control::FitAll, Action::Fit, Some(("Fit to window".into(), Some("Z".into()))), cx)
                    .h(px(32.))
                    .px(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if fitted { MUTED } else { TEXT }))
                    .hover(|s| s.bg(rgba(HOVER)))
                    .child("Fit"),
            )
    }

    /// The one-time GitHub star reminder. Its buttons are plain click targets, not focusable
    /// controls, so it never takes keyboard focus. It fades and rises in once.
    pub(super) fn star_card(&self, cx: &Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, action: Action| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| this.apply(action, window, cx)))
        };
        let text = |size: f32| div().text_size(px(size)).line_height(px(size * 1.45));
        let actions = div()
            .w_full()
            .mt(px(6.))
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(
                button("star-no", Action::StarDismiss)
                    .h(px(30.))
                    .px(px(12.))
                    .text_size(px(13.))
                    .text_color(rgb(SUBTLE))
                    .hover(|s| s.bg(rgba(HOVER)).text_color(rgb(TEXT)))
                    .active(|s| s.bg(rgba(PRESSED)))
                    .child("No thanks"),
            )
            .child(
                // The Save button's burgundy style.
                primary_fill(button("star-yes", Action::StarGitHub))
                    .h(px(30.))
                    .px(px(12.))
                    .border_1()
                    .border_color(rgba(EDGE))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(TEXT))
                    .child("Star on GitHub"),
            );
        panel()
            .id("star")
            .relative()
            .w(px(320.))
            .flex_col()
            .items_start()
            .gap(px(6.))
            .p(px(16.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon_svg("star.svg", 16., ACCENT))
                    .child(text(14.).font_weight(FontWeight::SEMIBOLD).child("Enjoying enquadre?")),
            )
            .child(text(13.).text_color(rgb(SUBTLE)).child(
                "If it saves you time, a star on GitHub helps other people find it. This is the only time enquadre will ask.",
            ))
            .child(actions)
            .child(
                button("star-close", Action::StarDismiss)
                    .absolute()
                    .top(px(10.))
                    .right(px(10.))
                    .size(px(24.))
                    .rounded(px(6.))
                    .hover(|s| s.bg(rgba(HOVER)))
                    .child(icon_svg("close.svg", 12., SUBTLE)),
            )
            .with_animation(
                "star-in",
                Animation::new(Duration::from_millis(200)).with_easing(gpui::ease_out_quint()),
                |card, t| card.opacity(t).top(px(8. * (1. - t))),
            )
    }

    pub(super) fn ocr_panel(&self, prompt: &OcrPrompt, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let system = match std::env::consts::OS {
            "windows" => "Use Windows text recognition",
            "macos" => "Use macOS text recognition",
            _ => "Use Tesseract",
        };
        let mut menu = panel()
            .id("ocr-menu")
            .flex_col().items_start().w(px(OCR_PANEL_WIDTH)).gap(px(6.)).p(px(12.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(div().font_weight(FontWeight::SEMIBOLD).child("Copy text from this capture"));
        if let Some(error) = &prompt.error {
            menu = menu.child(div().text_size(px(12.)).child(error.clone()));
        }
        let paddle = crate::paddle::package().unwrap().label(prompt.installed);
        for (id, engine, title, hint) in [
            ("ocr-system", OcrEngine::System, system.to_owned(), "Copy text now without a download."),
            ("ocr-paddle", OcrEngine::Paddle, paddle, "For more accurate text recognition across languages. Works offline after download."),
        ] {
            menu = menu.child(
                div().id(id).flex().flex_col().w_full().rounded(px(8.)).p(px(8.))
                    .when(prompt.choice == engine, |s| s.bg(rgba(HOVER)))
                    .cursor_pointer().hover(|s| s.bg(rgba(HOVER)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.apply(Action::ReadText(engine), window, cx);
                    }))
                    .child(title)
                    .child(div().text_size(px(12.)).text_color(rgb(SUBTLE)).child(hint)),
            );
        }
        let menu = menu.child(div().text_size(px(12.)).text_color(rgb(SUBTLE)).child("Change this later in Settings."));
        let left = ocr_panel_left(
            f32::from(window.viewport_size().width),
            self.ocr_button_inset.get(),
            OCR_PANEL_WIDTH,
        );
        div().id("ocr-backdrop").absolute().size_full().occlude()
            .on_click(cx.listener(|this, _, _, cx| {
                this.ocr_prompt = None;
                cx.notify();
            }))
            .child(div().absolute().top(px(HEADER - 6.)).left(px(left)).child(menu))
    }

    pub(super) fn shortcuts_panel(&self, cx: &Context<Self>) -> impl IntoElement {
        let rows: &[(&str, &[(&str, &str)])] = &[
            ("Tools", &[
                ("Select and move", "1 · V"), ("Pen", "2 · P"), ("Highlight", "3 · H"),
                ("Arrow", "4 · A"), ("Rectangle", "5 · U"), ("Text", "6 · X"),
                ("Redact", "7 · R"), ("Crop", "8 · C"), ("Frame", "9 · B"), ("Spotlight", "S"), ("Numbered step", "N"),
                ("Color picker", "I"),
            ]),
            ("Edit", &[
                ("Undo / redo", "Ctrl+Z · Ctrl+Y"), ("Copy image", "Ctrl+C"), ("Copy text (OCR)", "Ctrl+Shift+C"), ("Save / Save as", "Ctrl+S · Ctrl+Shift+S"),
                ("Paste an image as a layer", "Ctrl+V"),
                ("Delete selection", "Del"), ("Duplicate", "Ctrl+D"), ("Forward / backward", "Ctrl+] · Ctrl+["),
                ("Nudge (Shift: 10 px)", "Arrows"), ("Rotate / flip / reset", "] · F · 0"),
                ("Finish crop or text", "Enter · Esc"),
            ]),
            ("View", &[("Zoom in / out", "= · -"), ("Fit / 100%", "Z · Ctrl+1"), ("Pan when zoomed", "Wheel")]),
        ];
        let mut columns = div().flex().gap(px(28.));
        for (title, keys) in rows {
            let mut column = div().flex().flex_col().gap(px(6.)).w(px(250.)).child(
                div().text_size(px(12.)).text_color(rgb(QUIET)).font_weight(FontWeight::SEMIBOLD).mb(px(4.)).child(*title),
            );
            for (label, key) in *keys {
                column = column.child(
                    div()
                        .flex()
                        .justify_between()
                        .gap(px(12.))
                        .text_size(px(13.))
                        .child(*label)
                        .child(div().font_family(MONO_FONT).text_size(px(11.)).text_color(rgb(SUBTLE)).child(platform_keys(key))),
                );
            }
            columns = columns.child(column);
        }
        div()
            .id("shortcuts-scrim")
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x0000008c))
            .occlude()
            .on_click(cx.listener(|this, _, window, cx| this.apply(Action::Shortcuts, window, cx)))
            .child(
                panel()
                    .id("shortcuts")
                    .flex_col()
                    .items_start()
                    .gap(px(16.))
                    .p(px(20.))
                    .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Keyboard shortcuts"))
                    .child(columns),
            )
    }
}
