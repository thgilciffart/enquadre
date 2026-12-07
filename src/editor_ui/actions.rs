//! Editor action dispatch, keyboard shortcuts, export, and OCR execution.

use super::*;
use crate::settings::OcrEngine;

#[derive(Clone, Copy, Debug)]
pub(super) enum Action {
    Tool(Tool),
    Paste,
    /// Recognize the text in the image (OCR) and copy it.
    CopyText,
    ReadText(OcrEngine),
    Undo,
    Redo,
    Copy,
    Save,
    SaveAs,
    FormatMenu,
    SetFormat(Format),
    /// Steps JPEG quality by this many points (saved for every editor).
    Quality(i8),
    Shortcuts,
    /// Opens the project's GitHub page in the browser.
    Repository,
    /// The star reminder's Star on GitHub: opens the project page and answers the reminder.
    StarGitHub,
    /// The star reminder's No thanks or close: answers it without opening anything.
    StarDismiss,
    Zoom(i32),
    Fit,
    Actual,
    Rotate,
    Flip,
    Reset,
    Color(u32),
    Picker,
    /// Copies `#RRGGBB` for the given color to the clipboard.
    CopyColor(u32),
    /// Enters one-shot image sampling from the custom color picker and returns to the active tool.
    SampleColor,
    Style(RedactStyle),
    Aspect(usize),
    CropDone,
    Background(Background),
    FrameOn,
    Shadow,
    Forward,
    Backward,
    Duplicate,
    Delete,
    Adjust(Probe, i32),
}


impl EditorView {
    pub(super) fn apply(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.input();
        if !matches!(action, Action::FormatMenu | Action::SetFormat(_) | Action::Quality(_)) {
            self.format_menu = false;
        }
        match action {
            Action::Tool(tool) => return self.set_tool(tool, window, cx),
            // An image on the clipboard becomes a layer; anything else does nothing.
            Action::Paste => {
                if let Some(image) = (self.hooks.paste)(cx) {
                    let center = self.visible_center(window);
                    self.add_layer(image, center, window, cx);
                }
                return;
            }
            Action::Copy | Action::Save | Action::SaveAs => {
                if matches!(action, Action::Copy) {
                    self.copy_request += 1;
                    self.copied = None;
                }
                self.format_menu = false;
                self.finish_text(window);
                let render_span = crate::debug::span("editor.export_render");
                let image = self.model.render(false);
                render_span.finish_with(|| {
                    format!(
                        "{}x{} shapes={}",
                        image.width(),
                        image.height(),
                        self.model.doc().shapes.len()
                    )
                });
                let output = match action {
                    Action::Copy => Output::Copy,
                    Action::Save => Output::Save {
                        format: self.format,
                        ask: crate::settings::load().ask_save,
                    },
                    Action::SaveAs => Output::Save {
                        format: self.format,
                        ask: true,
                    },
                    _ => unreachable!(),
                };
                if (self.hooks.output)(image, output, window, cx) {
                    match output {
                        Output::Copy => self.confirm("Copied", cx),
                        Output::Save { ask: false, .. } => self.confirm("Saved", cx),
                        Output::Save { ask: true, .. } => {}
                    }
                    self.exported(cx);
                }
            }
            Action::CopyText => {
                if self.ocr_status.is_some() { return; }
                self.finish_text(window);
                let Some(package) = crate::paddle::package() else {
                    return self.apply(Action::ReadText(OcrEngine::System), window, cx);
                };
                if let Some(engine) = crate::settings::load().ocr_engine {
                    return self.apply(Action::ReadText(engine), window, cx);
                }
                self.format_menu = false;
                self.ocr_prompt = Some(OcrPrompt { choice: OcrEngine::System, installed: package.installed(), error: None });
                self.focus.focus(window);
            }
            Action::ReadText(engine) => {
                if self.ocr_status.is_some() { return; }
                let prompt = self.ocr_prompt.take();
                if prompt.is_some() {
                    let _ = crate::settings::update(|s| s.ocr_engine = Some(engine));
                }
                let download = engine == OcrEngine::Paddle
                    && crate::paddle::package().is_some_and(|package| !package.installed());
                self.ocr_status = Some(if download { "Downloading PaddleOCR…" } else { "Reading text…" });
                self.copy_request += 1;
                let request = self.copy_request;
                let image = self.model.render(false);
                let copy_text = self.hooks.copy_text.clone();
                cx.spawn_in(window, async move |this, cx| {
                    let text = cx.background_executor().spawn(async move {
                        match engine {
                            OcrEngine::System => crate::ocr::recognize(&image),
                            OcrEngine::Paddle => crate::paddle::package().ok_or("Unsupported device")?.recognize(&image, download),
                        }
                    }).await;
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.ocr_status = None;
                        cx.notify();
                        if this.copy_request != request { return; }
                        let text = match text {
                            Ok(text) => text,
                            Err(error) => {
                                if let Some(package) = crate::paddle::package() {
                                    let fallback = match engine {
                                        OcrEngine::System => OcrEngine::Paddle,
                                        OcrEngine::Paddle => OcrEngine::System,
                                    };
                                    this.ocr_prompt = Some(OcrPrompt { choice: fallback, installed: package.installed(), error: Some(error) });
                                    this.focus.focus(window);
                                } else {
                                    this.confirm("No text recognition", cx);
                                }
                                return;
                            }
                        };
                        let label = if text.is_empty() { "No text found" }
                            else if copy_text(text, cx) { "Copied text" } else { "Could not copy text" };
                        this.confirm(label, cx);
                    });
                }).detach();
            }
            Action::FormatMenu => {
                if !self.format_menu {
                    self.commit_composition(window);
                }
                self.format_menu = !self.format_menu;
            }
            Action::SetFormat(format) => {
                self.format = format;
                self.format_menu = false;
                // The menu item disappears with the menu; keep shortcuts working.
                self.focus.focus(window);
            }
            Action::Shortcuts => {
                if !self.shortcuts {
                    self.commit_composition(window);
                }
                self.shortcuts = !self.shortcuts;
            }
            Action::Repository => cx.open_url(REPOSITORY_URL),
            Action::StarGitHub => {
                cx.open_url(REPOSITORY_URL);
                self.answer_star();
            }
            Action::StarDismiss => self.answer_star(),
            Action::Quality(step) => {
                let _ = crate::settings::update(|saved| {
                    saved.quality = (i16::from(saved.quality) + i16::from(step)).clamp(10, 100) as u8;
                });
            }
            Action::Undo | Action::Redo => {
                self.drag = Drag::None;
                if matches!(action, Action::Undo) {
                    self.finish_text(window);
                    self.model.undo();
                } else {
                    if self.typing.take().is_some() {
                        window.reset_ime();
                    }
                    self.model.redo();
                }
                self.selected = None;
            }
            Action::Zoom(direction) => {
                let (_, current) = self.layout(window.viewport_size(), window.scale_factor());
                let factor = if direction > 0 { 1.25 } else { 0.8 };
                self.zoom = Some((current * factor).clamp(0.05, 16.));
            }
            Action::Fit => {
                self.zoom = None;
                self.pan = Point::default();
            }
            Action::Actual => self.zoom = Some(1. / window.scale_factor()),
            Action::Rotate | Action::Flip | Action::Reset => {
                self.finish_text(window);
                let oriented = self.model.orient().size();
                let doc = self.model.edit();
                match action {
                    Action::Rotate => doc.rotate(oriented),
                    Action::Flip => doc.flip(oriented),
                    _ => {
                        doc.turns = 0;
                        doc.flip = false;
                        doc.crop = None;
                    }
                }
                self.model.commit();
            }
            Action::Color(color) => {
                self.picker = None;
                self.pick(color, true);
            }
            Action::Picker => {
                if self.picker.is_some() {
                    self.picker = None;
                    self.hex_select_all = false;
                    self.focus.focus(window);
                } else {
                    self.commit_composition(window);
                    let color = self.current_color();
                    self.picker = Some(rgb_to_hsv(color));
                    self.hex_input = crate::chrome::format_hex(render::rgb(color));
                    self.hex_select_all = false;
                }
            }
            Action::CopyColor(color) => {
                self.copy_hex(color, cx);
                self.refocus_typing(window);
                return;
            }
            Action::SampleColor => {
                self.commit_composition(window);
                self.picker = None;
                self.hex_select_all = false;
                self.sampling_return = Some(self.tool);
                self.hover_sample = None;
                self.tool = Tool::ColorPicker;
                self.focus.focus(window);
                cx.notify();
                return;
            }
            Action::Style(style) => {
                self.redact = style;
                self.restyle(|shape| {
                    if let Kind::Redact(_, s, _) = &mut shape.kind {
                        *s = style;
                    }
                });
            }
            Action::Aspect(index) => {
                self.aspect = index;
                self.apply_aspect();
            }
            Action::CropDone => return self.set_tool(Tool::Select, window, cx),
            Action::Background(background) => {
                self.model.edit().frame.background = background;
                self.model.commit();
            }
            Action::FrameOn => {
                let frame = &mut self.model.edit().frame;
                frame.enabled = !frame.enabled;
                self.model.commit();
            }
            Action::Shadow => {
                let frame = &mut self.model.edit().frame;
                frame.shadow = !frame.shadow;
                self.model.commit();
            }
            Action::Forward | Action::Backward => {
                self.finish_text(window);
                if let Some(index) = self.selected {
                    let len = self.model.doc().shapes.len();
                    let target = if matches!(action, Action::Forward) {
                        (index + 1).min(len - 1)
                    } else {
                        index.saturating_sub(1)
                    };
                    self.model.edit().shapes.swap(index, target);
                    self.model.commit();
                    self.selected = Some(target);
                }
            }
            Action::Duplicate => {
                self.finish_text(window);
                if let Some(index) = self.selected {
                    let offset = pt(10., 10.);
                    let copy = self.model.oriented(index).map(|p| p + offset);
                    let orient = self.model.orient();
                    self.model.edit().shapes.push(copy.map(|p| orient.inv(p)));
                    self.model.commit();
                    self.selected = Some(self.model.doc().shapes.len() - 1);
                }
            }
            Action::Delete => {
                if let Some(index) = self.selected.take() {
                    if self.typing.take().is_some() {
                        window.reset_ime();
                    }
                    self.drag = Drag::None;
                    self.model.edit().shapes.remove(index);
                    self.model.commit();
                }
            }
            Action::Adjust(probe, delta) => {
                let (t, _) = self.probe_value(probe);
                let step = match probe {
                    Probe::Size => 1. / 23.,
                    Probe::Strength => 0.05,
                    Probe::Padding => 4. / self.max_padding(),
                    _ => 2. / 120.,
                };
                self.set_probe(probe, t + step * delta as f32);
                if self.typing.is_none() {
                    self.model.commit();
                }
            }
        }
        self.refocus_typing(window);
        self.store_prefs();
        self.changed(window, cx);
    }

    fn refocus_typing(&self, window: &mut Window) {
        if self.typing.is_some()
            && !self.format_menu
            && !self.shortcuts
            && self.ocr_prompt.is_none()
            && self.sampling_return.is_none()
            && !self.hex_focus.is_focused(window)
        {
            self.focus.focus(window);
            window.invalidate_character_coordinates();
        }
    }

    pub(super) fn current_color(&self) -> u32 {
        if self.tool == Tool::Frame {
            return match self.model.doc().frame.background {
                Background::Solid([r, g, b]) => u32::from_be_bytes([0, r, g, b]),
                _ => 0x6366f1,
            };
        }
        match self.selected_shape() {
            Some(shape) => u32::from_be_bytes([0, shape.color[0], shape.color[1], shape.color[2]]),
            None if self.tool == Tool::Highlight => self.highlight,
            None => self.color,
        }
    }

    pub(super) fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.input();
        let stroke = &event.keystroke;
        let key = stroke.key.as_str();
        let (ctrl, shift) = (stroke.modifiers.control || stroke.modifiers.platform, stroke.modifiers.shift);

        if let Some(prompt) = &mut self.ocr_prompt {
            let choice = prompt.choice;
            match key {
                "escape" => self.ocr_prompt = None,
                "enter" | "space" => self.apply(Action::ReadText(choice), window, cx),
                "tab" | "up" | "down" => prompt.choice = match choice {
                    OcrEngine::System => OcrEngine::Paddle, OcrEngine::Paddle => OcrEngine::System,
                },
                _ => {}
            }
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if self.sampling_return.is_some() {
            if key == "escape" {
                self.tool = self.sampling_return.take().unwrap();
                self.hover_sample = None;
                self.drag = Drag::None;
                cx.stop_propagation();
                return self.changed(window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if let Some(edit) = &self.typing {
            // While an IME composition is active, let the platform input method own every key
            // (Space converts candidates, Enter commits, Backspace edits preedit, Escape cancels).
            if edit.marked.is_some() {
                return;
            }
            let changed = match key {
                "escape" => {
                    self.finish_text(window);
                    true
                }
                "enter" if ctrl => {
                    self.finish_text(window);
                    true
                }
                "enter" if !stroke.modifiers.alt => self.edit_active_text(|edit, text| {
                    edit.replace_text(text, None, "\n");
                    true
                }),
                "backspace" if !ctrl && !stroke.modifiers.alt => {
                    self.edit_active_text(TextEdit::backspace)
                }
                "delete" if !ctrl && !stroke.modifiers.alt => {
                    self.edit_active_text(TextEdit::delete_forward)
                }
                "left" if !ctrl && !stroke.modifiers.alt => {
                    if self.move_active_caret(TextEdit::move_left) {
                        window.invalidate_character_coordinates();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "right" if !ctrl && !stroke.modifiers.alt => {
                    if self.move_active_caret(TextEdit::move_right) {
                        window.invalidate_character_coordinates();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "home" if !ctrl && !stroke.modifiers.alt => {
                    if self.move_active_caret(TextEdit::move_line_start) {
                        window.invalidate_character_coordinates();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "end" if !ctrl && !stroke.modifiers.alt => {
                    if self.move_active_caret(TextEdit::move_line_end) {
                        window.invalidate_character_coordinates();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "v" if ctrl && !stroke.modifiers.alt => {
                    if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) {
                        let normalized = pasted.replace("\r\n", "\n").replace('\r', "\n");
                        if !normalized.is_empty() {
                            self.edit_active_text(|edit, text| {
                                edit.replace_text(text, None, &normalized);
                                true
                            });
                            cx.stop_propagation();
                            window.invalidate_character_coordinates();
                            return self.changed(window, cx);
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                // Let printable keys, Space, and IME toggle shortcuts propagate so GPUI routes
                // them through the platform text input / IME pipeline to EntityInputHandler.
                _ => return,
            };
            cx.stop_propagation();
            if changed {
                if self.typing.is_some() {
                    window.invalidate_character_coordinates();
                }
                self.changed(window, cx);
            }
            return;
        }

        if key == "escape" {
            if self.shortcuts || self.picker.is_some() || self.format_menu {
                self.shortcuts = false;
                self.picker = None;
                self.hex_select_all = false;
                self.format_menu = false;
            } else if !matches!(self.drag, Drag::None) {
                self.drag = Drag::None;
                self.model.cancel();
            } else if self.selected.is_some() {
                self.selected = None;
            } else {
                self.close(window);
                return;
            }
            return self.changed(window, cx);
        }
        if key == "tab" {
            if shift {
                window.focus_prev();
            } else {
                window.focus_next();
            }
            return;
        }
        let nudge = |dx: f32, dy: f32| {
            let step = if shift { 10. } else { 1. };
            Some(pt(dx * step, dy * step))
        };
        let delta = match key {
            "left" => nudge(-1., 0.),
            "right" => nudge(1., 0.),
            "up" => nudge(0., -1.),
            "down" => nudge(0., 1.),
            _ => None,
        };
        if let (Some(delta), Some(index)) = (delta, self.selected) {
            let shape = self.model.oriented(index).map(|p| p + delta);
            self.model.set_oriented(index, &shape);
            self.model.commit();
            return self.changed(window, cx);
        }
        let action = if ctrl {
            match key {
                "c" if shift => Some(Action::CopyText),
                "c" => Some(Action::Copy),
                "v" => Some(Action::Paste),
                "s" if shift => Some(Action::SaveAs),
                "s" | "e" => Some(Action::Save),
                "z" if shift => Some(Action::Redo),
                "z" => Some(Action::Undo),
                "y" => Some(Action::Redo),
                "d" => Some(Action::Duplicate),
                "]" => Some(Action::Forward),
                "[" => Some(Action::Backward),
                "0" => Some(Action::Fit),
                "1" => Some(Action::Actual),
                "=" | "+" => Some(Action::Zoom(1)),
                "-" => Some(Action::Zoom(-1)),
                _ => None,
            }
        } else if stroke.modifiers.alt {
            None
        } else {
            match key {
                "delete" | "backspace" => Some(Action::Delete),
                "enter" if self.tool == Tool::Crop => Some(Action::CropDone),
                "r" if shift => Some(Action::Rotate),
                "]" => Some(Action::Rotate),
                "f" => Some(Action::Flip),
                "0" => Some(Action::Reset),
                "=" | "+" => Some(Action::Zoom(1)),
                "-" => Some(Action::Zoom(-1)),
                "z" => Some(Action::Fit),
                "/" | "?" if shift || key == "?" => Some(Action::Shortcuts),
                _ => TOOLS
                    .iter()
                    .find(|(_, _, _, number, letter)| {
                        key == *number || key.eq_ignore_ascii_case(letter)
                    })
                    .map(|t| Action::Tool(t.0)),
            }
        };
        if let Some(action) = action {
            self.apply(action, window, cx);
            cx.stop_propagation();
        }
    }

    /// Copies `#RRGGBB` for `color` and advances `copy_request` so any in-flight OCR completion
    /// cannot overwrite the newer clipboard value.
    pub(super) fn copy_hex(&mut self, color: u32, cx: &mut Context<Self>) {
        self.copy_request += 1;
        let hex = crate::chrome::format_hex(render::rgb(color));
        let label: SharedString = if (self.hooks.copy_text)(hex.clone(), cx) {
            format!("Copied {hex}").into()
        } else {
            "Could not copy color. Try again.".into()
        };
        self.confirm(label, cx);
    }

    /// Applies a validated hex color from the custom color picker input.
    pub(super) fn apply_hex_color(&mut self, color: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = Some(rgb_to_hsv(color));
        self.pick(color, true);
        self.store_prefs();
        self.changed(window, cx);
    }

    /// Keyboard handling for the editable `#RRGGBB` input inside the custom color picker.
    pub(super) fn hex_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.input();
        let stroke = &event.keystroke;
        let key = stroke.key.as_str();
        let ctrl = stroke.modifiers.control || stroke.modifiers.platform;
        cx.stop_propagation();
        match key {
            "escape" => {
                self.picker = None;
                self.hex_select_all = false;
                self.focus.focus(window);
                cx.notify();
            }
            "enter" => {
                if let Some(color) = parse_hex(&self.hex_input) {
                    self.hex_input = crate::chrome::format_hex(render::rgb(color));
                    self.hex_select_all = false;
                    self.focus.focus(window);
                    self.apply_hex_color(color, window, cx);
                } else {
                    self.hex_input = crate::chrome::format_hex(render::rgb(self.current_color()));
                    self.hex_select_all = false;
                    self.focus.focus(window);
                    cx.notify();
                }
            }
            "tab" => {
                if parse_hex(&self.hex_input).is_none() {
                    self.hex_input = crate::chrome::format_hex(render::rgb(self.current_color()));
                }
                self.hex_select_all = false;
                if stroke.modifiers.shift {
                    window.focus_prev();
                } else {
                    window.focus_next();
                }
                cx.notify();
            }
            "a" if ctrl => {
                self.hex_select_all = true;
                cx.notify();
            }
            "c" if ctrl => {
                let color = parse_hex(&self.hex_input).unwrap_or_else(|| self.current_color());
                self.apply(Action::CopyColor(color), window, cx);
            }
            "v" if ctrl => {
                let pasted = cx.read_from_clipboard().and_then(|item| {
                    item.entries().iter().find_map(|entry| match entry {
                        gpui::ClipboardEntry::String(text) => Some(text.text().to_owned()),
                        _ => None,
                    })
                });
                let Some(pasted) = pasted else { return };
                if let Some(color) = parse_hex(&pasted) {
                    self.hex_input = crate::chrome::format_hex(render::rgb(color));
                    self.hex_select_all = false;
                    self.apply_hex_color(color, window, cx);
                } else {
                    let cleaned = sanitize_hex_fragment(&pasted);
                    if !cleaned.is_empty() {
                        if self.hex_select_all {
                            self.hex_input.clear();
                            self.hex_select_all = false;
                        }
                        append_hex_chars(&mut self.hex_input, &cleaned);
                        if let Some(color) = parse_hex_6(&self.hex_input) {
                            self.apply_hex_color(color, window, cx);
                        } else {
                            cx.notify();
                        }
                    }
                }
            }
            "backspace" => {
                if self.hex_select_all || ctrl || stroke.modifiers.alt {
                    self.hex_input.clear();
                    self.hex_select_all = false;
                } else {
                    self.hex_input.pop();
                }
                cx.notify();
            }
            "left" | "right" => {
                self.hex_select_all = false;
                cx.notify();
            }
            _ if !ctrl && !stroke.modifiers.alt => {
                let Some(typed) = &stroke.key_char else { return };
                let cleaned = sanitize_hex_fragment(typed);
                if cleaned.is_empty() {
                    return;
                }
                if self.hex_select_all {
                    self.hex_input.clear();
                    self.hex_select_all = false;
                }
                append_hex_chars(&mut self.hex_input, &cleaned);
                if let Some(color) = parse_hex_6(&self.hex_input) {
                    self.apply_hex_color(color, window, cx);
                } else {
                    cx.notify();
                }
            }
            _ => {}
        }
    }
}

/// Keeps only `#` and ASCII hex digits (uppercased) from typed or pasted text.
fn sanitize_hex_fragment(text: &str) -> String {
    text.chars()
        .filter(|c| *c == '#' || c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Appends hex characters to `buf`, allowing at most one leading `#` and 6 hex digits.
fn append_hex_chars(buf: &mut String, chars: &str) {
    for ch in chars.chars() {
        if ch == '#' {
            if buf.is_empty() {
                buf.push('#');
            }
        } else {
            let digits = buf.chars().filter(|c| c.is_ascii_hexdigit()).count();
            if digits < 6 {
                buf.push(ch);
            }
        }
    }
}

/// Parses a 6-digit hex string (with optional leading `#`). Used for live typing so typing a
/// 6-digit value does not prematurely commit after 3 digits.
pub(super) fn parse_hex_6(input: &str) -> Option<u32> {
    let hex = input.trim().strip_prefix('#').unwrap_or(input.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// Parses a 3-digit (`#RGB`) or 6-digit (`#RRGGBB`) hex color, with or without leading `#`.
pub(super) fn parse_hex(input: &str) -> Option<u32> {
    let hex = input.trim().strip_prefix('#').unwrap_or(input.trim());
    if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut expanded = String::with_capacity(6);
        for b in hex.bytes() {
            expanded.push(b as char);
            expanded.push(b as char);
        }
        return u32::from_str_radix(&expanded, 16).ok();
    }
    parse_hex_6(input)
}
