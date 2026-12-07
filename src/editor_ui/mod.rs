//! GPUI editor window.
//!
//! The layout, tools and styling follow edit.here's image editor (MIT, Copyright (c) 2026
//! OpenCore, https://github.com/opencoredev/edit.here): a slim header, a dark dotted stage, a
//! floating tool dock with numbered icons, a settings tray for the active tool or selection, and
//! a zoom pill. Colors, sizes and radii were measured from the running web app. Icons are
//! Hugeicons (MIT), fonts are Inter and Ioskeley Mono (OFL); their licenses live next to the
//! files in `assets/`.
//!
//! The view is platform neutral. The Windows shell opens it from the tray app; on Linux
//! `preview` opens it on a PNG so the interface can be rendered and checked without Windows.

mod actions;
mod canvas;
mod chrome;
mod panels;

use crate::edit::{Background, Editor, Kind, Pt, Rect, RedactStyle, Shape, pt};
use crate::render::{self, Format, PRESETS};
use crate::settings::OcrEngine;
use crate::ui::{ACCENT, BG, DOT, TEXT, UI_FONT};
use actions::Action;
use canvas::rgb_to_hsv;
use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, AnyElement, App, Bounds, BoxShadow, ElementInputHandler, EntityInputHandler, FocusHandle,
    FontWeight, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    RenderImage, ScrollWheelEvent, SharedString, TitlebarOptions, UTF16Selection, Window, WindowBounds,
    WindowControlArea, WindowOptions, canvas, div, fill, linear_color_stop, linear_gradient, point, px, rgb, rgba,
    size,
};
use image::RgbaImage;
use std::{
    cell::Cell,
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

const HEADER: f32 = 52.;
const OCR_PANEL_WIDTH: f32 = 330.;
const OCR_PANEL_MARGIN: f32 = 8.;
/// Space between the header and the image, reserved for the dock and the tool tray so the image
/// does not move when the tray changes.
const STAGE_TOP: f32 = 116.;
const STAGE_PAD: f32 = 32.;
const MIN_WIDTH: f32 = 880.;
const MIN_HEIGHT: f32 = 520.;
/// Smallest size the editor opens at (it can still be resized down to the minimum).
const OPEN_WIDTH: f32 = 1080.;
const OPEN_HEIGHT: f32 = 700.;
/// Hit tolerance and handle size, in view pixels.
const GRAB: f32 = 6.;
const HANDLE: f32 = 9.;

/// Stroke palette in toolbar order (edit.here's swatches). Red first: the default color.
pub const COLORS: [u32; 8] = [
    0xff3b30, 0xff9500, 0xffcc00, 0x34c759, 0x0a84ff, 0xaf52de, 0xffffff, 0x1c1c1e,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Step,
    Select,
    Pen,
    Highlight,
    Arrow,
    Rectangle,
    Text,
    Redact,
    Crop,
    Frame,
    Spotlight,
    ColorPicker,
}

/// (tool, icon, label, number key, letter key). Keys follow edit.here; Spotlight, Step and
/// Color picker are Enquadre's.
const TOOLS: [(Tool, &str, &str, &str, &str); 12] = [
    (Tool::Select, "select.svg", "Select and move", "1", "V"),
    (Tool::Pen, "pen.svg", "Pen", "2", "P"),
    (Tool::Highlight, "highlight.svg", "Highlight", "3", "H"),
    (Tool::Arrow, "arrow.svg", "Arrow", "4", "A"),
    (Tool::Rectangle, "rectangle.svg", "Rectangle", "5", "U"),
    (Tool::Text, "text.svg", "Text", "6", "X"),
    (Tool::Redact, "redact.svg", "Redact", "7", "R"),
    (Tool::Crop, "crop.svg", "Crop", "8", "C"),
    (Tool::Frame, "frame.svg", "Frame and background", "9", "B"),
    (Tool::Spotlight, "spotlight.svg", "Spotlight", "", "S"),
    (Tool::Step, "step.svg", "Numbered step", "", "N"),
    (Tool::ColorPicker, "eyedropper.svg", "Color picker", "", "I"),
];

const ASPECTS: [(&str, Option<f32>); 5] = [
    ("Free", None),
    ("1:1", Some(1.)),
    ("4:3", Some(4. / 3.)),
    ("16:9", Some(16. / 9.)),
    ("9:16", Some(9. / 16.)),
];

const REDACT_STYLES: [(RedactStyle, &str, &str); 3] = [
    (RedactStyle::Pixelate, "pixels.svg", "Pixels"),
    (RedactStyle::Blur, "blur.svg", "Blur"),
    (RedactStyle::Black, "black.svg", "Black"),
];

/// Typed focus/element-ID slots for every interactive control in the editor, in tab order.
/// Offsets are derived from the table lengths so simultaneous mounts (e.g. dock Step + Rotate,
/// or Format menu + Redact/Crop tray) can never alias a FocusHandle or GPUI element ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Control {
    Tool(usize),
    Rotate,
    Flip,
    Reset,
    Undo,
    Redo,
    Copy,
    Save,
    Format,
    Keys,
    ZoomOut,
    Fit,
    ZoomIn,
    Slider(usize),
    Segment(usize),
    FormatOption(usize),
    TrayAction(usize),
    Swatch(usize),
    QualityDown,
    QualityUp,
    CopyText,
    FitAll,
    Repository,
    SaveAs,
    PickerCopy,
    PickerSample,
}

impl Control {
    const TOOLS_COUNT: usize = TOOLS.len();
    const SLIDERS_COUNT: usize = 2;
    const SEGMENTS_COUNT: usize = ASPECTS.len();
    const FORMAT_OPTIONS_COUNT: usize = Format::ALL.len();
    const TRAY_ACTIONS_COUNT: usize = 6;
    const SWATCHES_COUNT: usize = PRESETS.len() + 2;

    const ROTATE: usize = Self::TOOLS_COUNT;
    const FLIP: usize = Self::ROTATE + 1;
    const RESET: usize = Self::FLIP + 1;
    const UNDO: usize = Self::RESET + 1;
    const REDO: usize = Self::UNDO + 1;
    const COPY: usize = Self::REDO + 1;
    const SAVE: usize = Self::COPY + 1;
    const FORMAT: usize = Self::SAVE + 1;
    const KEYS: usize = Self::FORMAT + 1;
    const ZOOM_OUT: usize = Self::KEYS + 1;
    const FIT: usize = Self::ZOOM_OUT + 1;
    const ZOOM_IN: usize = Self::FIT + 1;
    const SLIDER0: usize = Self::ZOOM_IN + 1;
    const SEGMENT0: usize = Self::SLIDER0 + Self::SLIDERS_COUNT;
    const FORMAT_OPT0: usize = Self::SEGMENT0 + Self::SEGMENTS_COUNT;
    const TRAY_ACTION0: usize = Self::FORMAT_OPT0 + Self::FORMAT_OPTIONS_COUNT;
    const SWATCH0: usize = Self::TRAY_ACTION0 + Self::TRAY_ACTIONS_COUNT;
    const QUALITY_DOWN: usize = Self::SWATCH0 + Self::SWATCHES_COUNT;
    const QUALITY_UP: usize = Self::QUALITY_DOWN + 1;
    const COPY_TEXT: usize = Self::QUALITY_UP + 1;
    const FIT_ALL: usize = Self::COPY_TEXT + 1;
    const REPOSITORY: usize = Self::FIT_ALL + 1;
    const SAVE_AS: usize = Self::REPOSITORY + 1;
    const PICKER_COPY: usize = Self::SAVE_AS + 1;
    const PICKER_SAMPLE: usize = Self::PICKER_COPY + 1;
    pub(super) const COUNT: usize = Self::PICKER_SAMPLE + 1;

    pub(super) fn index(self) -> usize {
        let slot = match self {
            Self::Tool(i) => {
                debug_assert!(i < Self::TOOLS_COUNT);
                i
            }
            Self::Rotate => Self::ROTATE,
            Self::Flip => Self::FLIP,
            Self::Reset => Self::RESET,
            Self::Undo => Self::UNDO,
            Self::Redo => Self::REDO,
            Self::Copy => Self::COPY,
            Self::Save => Self::SAVE,
            Self::Format => Self::FORMAT,
            Self::Keys => Self::KEYS,
            Self::ZoomOut => Self::ZOOM_OUT,
            Self::Fit => Self::FIT,
            Self::ZoomIn => Self::ZOOM_IN,
            Self::Slider(i) => {
                debug_assert!(i < Self::SLIDERS_COUNT);
                Self::SLIDER0 + i
            }
            Self::Segment(i) => {
                debug_assert!(i < Self::SEGMENTS_COUNT);
                Self::SEGMENT0 + i
            }
            Self::FormatOption(i) => {
                debug_assert!(i < Self::FORMAT_OPTIONS_COUNT);
                Self::FORMAT_OPT0 + i
            }
            Self::TrayAction(i) => {
                debug_assert!(i < Self::TRAY_ACTIONS_COUNT);
                Self::TRAY_ACTION0 + i
            }
            Self::Swatch(i) => {
                debug_assert!(i < Self::SWATCHES_COUNT);
                Self::SWATCH0 + i
            }
            Self::QualityDown => Self::QUALITY_DOWN,
            Self::QualityUp => Self::QUALITY_UP,
            Self::CopyText => Self::COPY_TEXT,
            Self::FitAll => Self::FIT_ALL,
            Self::Repository => Self::REPOSITORY,
            Self::SaveAs => Self::SAVE_AS,
            Self::PickerCopy => Self::PICKER_COPY,
            Self::PickerSample => Self::PICKER_SAMPLE,
        };
        debug_assert!(slot < Self::COUNT);
        slot
    }
}

/// Draggable widgets whose painted bounds map pointer positions to values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Probe {
    Size,
    Strength,
    Padding,
    Radius,
    Hue,
    Shade,
}
const PROBES: usize = 6;

/// The project's home, opened by the header's GitHub button and the star reminder.
const REPOSITORY_URL: &str = "https://github.com/Microck/enquadre";

/// Copies and saves (across sessions) before the one-time star reminder may show.
const STAR_AFTER: u32 = 5;
/// How long the editor must sit without input before the reminder shows.
const STAR_IDLE: Duration = Duration::from_secs(10);

/// How long until the one-time GitHub star reminder may show: `None` when it never will (fewer
/// than `STAR_AFTER` copies and saves, or already answered), zero when it is due. It waits for
/// `STAR_IDLE` after the last input, so it never interrupts a task.
fn star_wait(exports: u32, answered: bool, last_input: Instant, now: Instant) -> Option<Duration> {
    (exports >= STAR_AFTER && !answered)
        .then(|| STAR_IDLE.saturating_sub(now.saturating_duration_since(last_input)))
}

/// The star reminder's state in this editor. `exports` and `answered` mirror the settings file,
/// where every editor process shares them.
struct Star {
    exports: u32,
    answered: bool,
    showing: bool,
    /// The last pointer press, drag, key or button use.
    last_input: Instant,
    /// A timer is waiting to show the reminder (`arm_star`).
    armed: bool,
}

/// Logical window size that shows `image` at 1:1 with the editor chrome, before clamping to the
/// work area.
pub fn preferred_size((width, height): (u32, u32), scale: f32) -> (f32, f32) {
    // Open with room around the capture for the dock, tray and drawing past its edges; small
    // captures get a comfortable window instead of the resize minimum. The work area clamps it.
    const ROOM: f32 = 160.;
    (
        (width as f32 / scale + 2. * STAGE_PAD + ROOM).clamp(OPEN_WIDTH, 1600.),
        (height as f32 / scale + HEADER + STAGE_TOP + STAGE_PAD + ROOM / 2.)
            .clamp(OPEN_HEIGHT, 1040.),
    )
}

/// Window options shared by every platform: no native caption, since the header doubles as the
/// title bar (drag area plus window controls on Windows).
pub fn window_options(bounds: Bounds<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        #[cfg(target_os = "linux")]
        app_id: Some("dev.micr.enquadre.editor".into()),
        window_min_size: Some(size(px(MIN_WIDTH), px(MIN_HEIGHT))),
        titlebar: Some(TitlebarOptions {
            title: Some("Enquadre".into()),
            appears_transparent: true,
            // Centers macOS's traffic lights in the 52 px header.
            traffic_light_position: Some(point(px(20.), px(19.))),
        }),
        is_minimizable: !cfg!(target_os = "macos") || crate::settings::load().dock_icon,
        ..Default::default()
    }
}

/// What an editor export action should do with the composed image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Copy,
    /// Save in `format`; when `ask` is true, open a file dialog, otherwise write straight to
    /// the configured save folder.
    Save { format: Format, ask: bool },
}

/// Receives the composed image and requested output action. Returns success.
pub type OutputHandler = Rc<dyn Fn(RgbaImage, Output, &mut Window, &mut App) -> bool>;

/// What the editor needs from its platform shell.
pub struct Hooks {
    /// Copy or save the composed image; returns success.
    pub output: OutputHandler,
    /// The clipboard's image, for Ctrl+V.
    pub paste: Rc<dyn Fn(&mut App) -> Option<RgbaImage>>,
    /// Puts recognized text on the clipboard; returns success.
    pub copy_text: Rc<dyn Fn(String, &mut App) -> bool>,
    /// Stores the editor's preferences (an opaque line from `Prefs`), so the next editor opens
    /// with the same tool, colors and sizes.
    pub store_prefs: Rc<dyn Fn(String)>,
    /// Preferences stored by an earlier editor.
    pub prefs: Option<String>,
}

struct OcrPrompt {
    choice: OcrEngine,
    installed: bool,
    error: Option<String>,
}

/// Active text-annotation edit state. Byte ranges are UTF-8 offsets into that shape's text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct TextEdit {
    pub(super) index: usize,
    /// Caret (empty range) or active IME conversion clause range.
    pub(super) selected: Range<usize>,
    /// Uncommitted IME preedit (composition) range, or `None` when not composing.
    pub(super) marked: Option<Range<usize>>,
}

impl TextEdit {
    pub(super) fn at_end(index: usize, text: &str) -> Self {
        let end = text.len();
        Self {
            index,
            selected: end..end,
            marked: None,
        }
    }

    pub(super) fn replace_text(
        &mut self,
        text: &mut String,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| range_from_utf16(text, r))
            .or_else(|| self.marked.as_ref().map(|r| clamp_range(text, r.clone())))
            .unwrap_or_else(|| clamp_range(text, self.selected.clone()));
        text.replace_range(range.clone(), new_text);
        let cursor = range.start + new_text.len();
        self.selected = cursor..cursor;
        self.marked = None;
    }

    pub(super) fn replace_and_mark_text(
        &mut self,
        text: &mut String,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_utf16: Option<Range<usize>>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| range_from_utf16(text, r))
            .or_else(|| self.marked.as_ref().map(|r| clamp_range(text, r.clone())))
            .unwrap_or_else(|| clamp_range(text, self.selected.clone()));
        text.replace_range(range.clone(), new_text);
        let marked_end = range.start + new_text.len();
        // Keep marked None when empty so platform IME layers do not stay stuck in composing mode.
        self.marked = (!new_text.is_empty()).then_some(range.start..marked_end);
        self.selected = match new_selected_utf16 {
            Some(rel_utf16) => {
                let rel = range_from_utf16(new_text, &rel_utf16);
                (range.start + rel.start)..(range.start + rel.end)
            }
            None => marked_end..marked_end,
        };
    }

    pub(super) fn unmark(&mut self) -> bool {
        let Some(marked) = self.marked.take() else {
            return false;
        };
        // Collapse any active conversion-clause selection to the end of the committed text.
        self.selected = marked.end..marked.end;
        true
    }

    pub(super) fn backspace(&mut self, text: &mut String) -> bool {
        let sel = clamp_range(text, self.selected.clone());
        let del = if sel.start < sel.end {
            sel
        } else if sel.start > 0 {
            prev_char_boundary(text, sel.start)..sel.start
        } else {
            return false;
        };
        text.replace_range(del.clone(), "");
        self.selected = del.start..del.start;
        self.marked = None;
        true
    }

    pub(super) fn delete_forward(&mut self, text: &mut String) -> bool {
        let sel = clamp_range(text, self.selected.clone());
        let del = if sel.start < sel.end {
            sel
        } else if sel.end < text.len() {
            sel.end..next_char_boundary(text, sel.end)
        } else {
            return false;
        };
        text.replace_range(del.clone(), "");
        self.selected = del.start..del.start;
        self.marked = None;
        true
    }

    pub(super) fn move_left(&mut self, text: &str) -> bool {
        let sel = clamp_range(text, self.selected.clone());
        let target = if sel.start < sel.end {
            sel.start
        } else {
            prev_char_boundary(text, sel.start)
        };
        let next = target..target;
        let changed = self.selected != next;
        self.selected = next;
        changed
    }

    pub(super) fn move_right(&mut self, text: &str) -> bool {
        let sel = clamp_range(text, self.selected.clone());
        let target = if sel.start < sel.end {
            sel.end
        } else {
            next_char_boundary(text, sel.end)
        };
        let next = target..target;
        let changed = self.selected != next;
        self.selected = next;
        changed
    }

    pub(super) fn move_line_start(&mut self, text: &str) -> bool {
        let sel = clamp_range(text, self.selected.clone());
        let start = text[..sel.start].rfind('\n').map_or(0, |i| i + 1);
        let next = start..start;
        let changed = self.selected != next;
        self.selected = next;
        changed
    }

    pub(super) fn move_line_end(&mut self, text: &str) -> bool {
        let sel = clamp_range(text, self.selected.clone());
        let end = text[sel.end..].find('\n').map_or(text.len(), |i| sel.end + i);
        let next = end..end;
        let changed = self.selected != next;
        self.selected = next;
        changed
    }

    pub(super) fn text_for_range(&self, text: &str, range_utf16: Range<usize>) -> (String, Range<usize>) {
        let range = range_from_utf16(text, &range_utf16);
        let adjusted = range_to_utf16(text, &range);
        (text[range].to_owned(), adjusted)
    }

    pub(super) fn selected_utf16(&self, text: &str) -> Range<usize> {
        let range = clamp_range(text, self.selected.clone());
        range_to_utf16(text, &range)
    }

    pub(super) fn marked_utf16(&self, text: &str) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|r| range_to_utf16(text, &clamp_range(text, r.clone())))
    }
}

fn clamp_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn clamp_range(text: &str, range: Range<usize>) -> Range<usize> {
    let start = clamp_boundary(text, range.start);
    let end = clamp_boundary(text, range.end);
    start.min(end)..start.max(end)
}

fn prev_char_boundary(text: &str, offset: usize) -> usize {
    let offset = clamp_boundary(text, offset);
    text[..offset]
        .char_indices()
        .next_back()
        .map_or(0, |(i, _)| i)
}

fn next_char_boundary(text: &str, offset: usize) -> usize {
    let offset = clamp_boundary(text, offset);
    text[offset..]
        .chars()
        .next()
        .map_or(offset, |ch| offset + ch.len_utf8())
}

fn offset_from_utf16(text: &str, offset: usize) -> usize {
    let mut utf8 = 0;
    let mut utf16 = 0;
    for ch in text.chars() {
        if utf16 + ch.len_utf16() > offset {
            break;
        }
        utf16 += ch.len_utf16();
        utf8 += ch.len_utf8();
    }
    utf8
}

fn offset_to_utf16(text: &str, offset: usize) -> usize {
    let offset = clamp_boundary(text, offset);
    text[..offset].encode_utf16().count()
}

fn range_from_utf16(text: &str, range: &Range<usize>) -> Range<usize> {
    let start = offset_from_utf16(text, range.start);
    let end = offset_from_utf16(text, range.end);
    start.min(end)..start.max(end)
}

fn range_to_utf16(text: &str, range: &Range<usize>) -> Range<usize> {
    offset_to_utf16(text, range.start)..offset_to_utf16(text, range.end)
}

/// Pointer gesture in progress. Points are in oriented image space.
#[derive(Clone, Copy, Debug)]
enum Drag {
    None,
    /// Drawing a new shape (the last one in the document).
    Create(Pt),
    Move(usize, Pt),
    Handle(usize, usize, Pt),
    /// Crop: the fixed corner while resizing or drawing.
    CropCorner(Pt),
    /// Crop: moving, with the pointer's offset from the crop origin.
    CropMove(Pt),
    Slider(Probe),
    /// Color picker: scrubbing across pixels before releasing to commit.
    Sample,
}

pub struct EditorView {
    model: Editor,
    /// What the header calls the image: "Capture", "Clipboard image" or a file name.
    name: SharedString,
    hooks: Hooks,
    /// The last preferences line handed to `store_prefs`, to skip unchanged writes.
    stored_prefs: String,
    frame: Option<Arc<RenderImage>>,
    /// Output size of `frame`, which differs from the source after crops, turns and frames.
    frame_size: (u32, u32),
    focus: FocusHandle,
    controls: [FocusHandle; Control::COUNT],
    tool: Tool,
    /// Stroke color and size for new drawings.
    color: u32,
    highlight: u32,
    size: f32,
    redact: RedactStyle,
    strength: f32,
    aspect: usize,
    format: Format,
    selected: Option<usize>,
    /// Text shape receiving keyboard and IME input; its edit is one undo step.
    typing: Option<TextEdit>,
    drag: Drag,
    /// Logical pixels per output pixel. `None` fits the image to the stage.
    zoom: Option<f32>,
    pan: Point<Pixels>,
    probes: Rc<[Cell<Bounds<Pixels>>; PROBES]>,
    /// Distance from the window's right edge to the OCR button's left edge, so the OCR popup
    /// stays aligned under the button even during a live window resize.
    ocr_button_inset: Rc<Cell<Option<f32>>>,
    picker: Option<(f32, f32, f32)>,
    /// Editable hex field inside the custom color picker.
    hex_focus: FocusHandle,
    hex_input: String,
    hex_select_all: bool,
    /// When sampling was launched from the custom color picker, return to this tool on pick/Esc.
    sampling_return: Option<Tool>,
    /// Live pointer position, output pixel coordinate, and RGB color under the Color picker tool.
    hover_sample: Option<(Point<Pixels>, (u32, u32), u32)>,
    /// Last color picked with the Color picker tool, shown in its tray.
    picked_color: Option<u32>,
    format_menu: bool,
    shortcuts: bool,
    ocr_prompt: Option<OcrPrompt>,
    ocr_status: Option<&'static str>,
    /// Copy shows a short confirmation ("Copied", "Copied text", "Copied #RRGGBB") briefly; the
    /// counter ignores timers from earlier copies.
    copied: Option<(usize, SharedString)>,
    copies: usize,
    /// Pending OCR may write only if no newer clipboard request occurred.
    copy_request: usize,
    star: Star,
    render_stats: crate::debug::FrameStats,
    frame_stats: crate::debug::FrameStats,
}

impl EditorView {
    pub fn new(image: RgbaImage, name: SharedString, hooks: Hooks, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let span = crate::debug::span("editor.view_new");
        #[cfg(target_os = "linux")]
        if crate::debug::enabled() && let Some(gpu) = window.gpu_specs() {
            crate::debug::span("editor.renderer").finish_with(|| {
                format!("software={} device={} driver={}", gpu.is_software_emulated, gpu.device_name, gpu.driver_name)
            });
        }
        let (img_w, img_h) = image.dimensions();
        let focus = cx.focus_handle();
        focus.focus(window);
        let prefs = hooks.prefs.clone().unwrap_or_default();
        let saved = crate::settings::load();
        // Closing the window from its frame while the star reminder shows answers it, like No
        // thanks. Escape and the header's close button go through `close` instead.
        let this = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            let _ = this.update(cx, |this, _| {
                if this.star.showing {
                    this.answer_star();
                }
            });
            true
        });
        let mut view = Self {
            model: Editor::new(image),
            name,
            hooks,
            stored_prefs: prefs.clone(),
            frame: None,
            frame_size: (1, 1),
            focus,
            controls: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            tool: Tool::Arrow,
            color: COLORS[0],
            highlight: COLORS[2],
            // The ShareX profile's 4 px strokes.
            size: 4.,
            redact: RedactStyle::Pixelate,
            strength: 0.5,
            aspect: 0,
            format: Format::Png,
            selected: None,
            typing: None,
            drag: Drag::None,
            zoom: None,
            pan: Point::default(),
            probes: Rc::new(std::array::from_fn(|_| Cell::default())),
            ocr_button_inset: Rc::new(Cell::new(None)),
            picker: None,
            hex_focus: cx.focus_handle(),
            hex_input: String::new(),
            hex_select_all: false,
            sampling_return: None,
            hover_sample: None,
            picked_color: None,
            format_menu: false,
            shortcuts: false,
            ocr_prompt: None,
            ocr_status: None,
            copied: None,
            copies: 0,
            copy_request: 0,
            star: Star {
                exports: saved.exports,
                answered: saved.star_answered,
                showing: false,
                last_input: Instant::now(),
                armed: false,
            },
            render_stats: crate::debug::FrameStats::new("editor.gpui_render"),
            frame_stats: crate::debug::FrameStats::new("editor.image_frame"),
        };
        view.load_prefs(&prefs);
        view.arm_star(cx);
        span.finish_with(|| format!("{img_w}x{img_h}"));
        view
    }

    // ---- star reminder -------------------------------------------------------------------------

    /// Notes user input, which postpones the star reminder by `STAR_IDLE`.
    fn input(&mut self) {
        self.star.last_input = Instant::now();
    }

    /// Starts waiting for the star reminder if it may show and no wait is running. The wait
    /// sleeps until the editor has been idle for `STAR_IDLE` (sleeping again after any input,
    /// or while a text or drag is unfinished), then shows the card.
    fn arm_star(&mut self, cx: &mut Context<Self>) {
        let star = &self.star;
        if star.armed || star.showing || star_wait(star.exports, star.answered, star.last_input, Instant::now()).is_none() {
            return;
        }
        self.star.armed = true;
        cx.spawn(async move |this, cx| {
            loop {
                let wait = this.update(cx, |this, cx| {
                    let star = &this.star;
                    let busy = this.typing.is_some() || !matches!(this.drag, Drag::None);
                    match star_wait(star.exports, star.answered, star.last_input, Instant::now()) {
                        Some(wait) if wait.is_zero() && busy => Some(STAR_IDLE),
                        Some(wait) if !wait.is_zero() => Some(wait),
                        due => {
                            this.star.armed = false;
                            this.star.showing = due.is_some();
                            cx.notify();
                            None
                        }
                    }
                });
                match wait {
                    Ok(Some(wait)) => cx.background_executor().timer(wait).await,
                    _ => break,
                }
            }
        })
        .detach();
    }

    /// Counts a successful copy or save toward the star reminder. The count lives in the
    /// settings so every editor, now and later, adds to the same total.
    fn exported(&mut self, cx: &mut Context<Self>) {
        if self.star.answered {
            return;
        }
        let star = &mut self.star;
        let _ = crate::settings::update(|saved| {
            saved.exports = saved.exports.saturating_add(1);
            star.exports = saved.exports;
            // Another editor may have answered meanwhile.
            star.answered = saved.star_answered;
        });
        self.arm_star(cx);
    }

    /// Records the reminder as answered (starred, declined, or closed while showing), so it
    /// never shows again in any editor.
    fn answer_star(&mut self) {
        self.star.showing = false;
        self.star.answered = true;
        let _ = crate::settings::update(|saved| saved.star_answered = true);
    }

    /// Closes the editor window, answering the star reminder if it shows.
    fn close(&mut self, window: &mut Window) {
        if self.star.showing {
            self.answer_star();
        }
        window.remove_window();
    }

    /// Shows `label` in the Copy button or header notice for a moment.
    fn confirm(&mut self, label: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.copies += 1;
        let copy = self.copies;
        self.copied = Some((copy, label.into()));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1600)).await;
            let _ = this.update(cx, |this, cx| {
                if this.copied.as_ref().map(|(n, _)| *n) == Some(copy) {
                    this.copied = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---- preferences ---------------------------------------------------------------------------

    /// Preferences as `key=value` pairs: the tool, stroke and highlight colors, size, redaction
    /// style and strength, and export format.
    fn prefs_line(&self) -> String {
        let tool = TOOLS.iter().position(|t| t.0 == self.tool).unwrap_or(3);
        let redact = REDACT_STYLES.iter().position(|r| r.0 == self.redact).unwrap_or(0);
        let format = Format::ALL.iter().position(|&f| f == self.format).unwrap_or(0);
        format!(
            "tool={tool} color={:06x} highlight={:06x} size={} redact={redact} strength={} format={format}",
            self.color, self.highlight, self.size, self.strength
        )
    }

    /// Applies a line from `prefs_line`; unknown or invalid pairs keep their defaults. Crop and
    /// Frame aren't restored: an editor should open ready to mark up, not mid-crop.
    fn load_prefs(&mut self, line: &str) {
        for (key, value) in line.split_whitespace().filter_map(|pair| pair.split_once('=')) {
            let index = value.parse::<usize>().ok();
            match key {
                "tool" => {
                    if let Some(&(tool, ..)) = index.and_then(|i| TOOLS.get(i))
                        && !matches!(tool, Tool::Crop | Tool::Frame | Tool::ColorPicker)
                    {
                        self.tool = tool;
                    }
                }
                "color" => self.color = u32::from_str_radix(value, 16).unwrap_or(self.color),
                "highlight" => {
                    self.highlight = u32::from_str_radix(value, 16).unwrap_or(self.highlight)
                }
                "size" => self.size = value.parse::<f32>().unwrap_or(self.size).clamp(1., 24.),
                "redact" => {
                    if let Some(&(style, ..)) = index.and_then(|i| REDACT_STYLES.get(i)) {
                        self.redact = style;
                    }
                }
                "strength" => {
                    self.strength = value.parse::<f32>().unwrap_or(self.strength).clamp(0., 1.)
                }
                "format" => {
                    if let Some(&format) = index.and_then(|i| Format::ALL.get(i)) {
                        self.format = format;
                    }
                }
                _ => {}
            }
        }
    }

    /// Stores the preferences when they changed. Called after discrete changes (a tool, a color,
    /// a slider released), not on every slider move.
    fn store_prefs(&mut self) {
        let line = self.prefs_line();
        if line != self.stored_prefs {
            (self.hooks.store_prefs)(line.clone());
            self.stored_prefs = line;
        }
    }

    /// Adds a pasted or dropped picture as an image layer around `center` (oriented space),
    /// selected and ready to move with the Select tool.
    fn add_layer(&mut self, pixels: RgbaImage, center: Pt, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_text(window);
        self.drag = Drag::None;
        self.selected = Some(self.model.add_layer(pixels, center));
        self.set_tool(Tool::Select, window, cx);
    }

    /// The center of the part of the image the stage shows, in oriented space: where a pasted
    /// picture goes, so it lands in view even when zoomed in.
    fn visible_center(&self, window: &Window) -> Pt {
        let viewport = window.viewport_size();
        let (bounds, _) = self.layout(viewport, window.scale_factor());
        let stage = Bounds::from_corners(point(px(0.), px(HEADER)), point(viewport.width, viewport.height));
        self.to_work(bounds, stage.intersect(&bounds).center())
    }

    // ---- document helpers ------------------------------------------------------------------

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(frame) = self.frame.take() {
            let _ = window.drop_image(frame);
        }
        cx.notify();
    }

    fn image_frame(&mut self) -> Arc<RenderImage> {
        if self.frame.is_none() {
            let timer = crate::debug::start_frame();
            let crop = self.tool == Tool::Crop;
            let frame = self.model.display(crop);
            let size = frame.size(0);
            self.frame_size = (size.width.0 as u32, size.height.0 as u32);
            let (w, h) = self.frame_size;
            let shapes = self.model.doc().shapes.len();
            let framed = self.model.doc().frame.enabled;
            self.frame_stats.record_with(timer, || {
                format!("{w}x{h} shapes={shapes} framed={framed} crop={crop}")
            });
            self.frame = Some(frame);
        }
        self.frame.clone().expect("frame was just rendered")
    }

    /// Starts editing text shape `index` with the caret at the end of its content.
    /// A same-shape re-entry is a no-op so double-clicking does not discard active composition.
    pub(super) fn begin_typing(&mut self, index: usize, window: &Window) {
        if self.typing_index() == Some(index) {
            return;
        }
        self.finish_text(window);
        let len = match self.model.doc().shapes.get(index).map(|s| &s.kind) {
            Some(Kind::Text(_, text)) => text.len(),
            _ => return,
        };
        self.typing = Some(TextEdit {
            index,
            selected: len..len,
            marked: None,
        });
        self.model.edit();
    }

    /// Commits any in-progress IME composition into the current text shape and discards the
    /// native OS preedit state before suspending or moving focus away from the text handler.
    pub(super) fn commit_composition(&mut self, window: &Window) {
        if let Some(edit) = &mut self.typing {
            edit.unmark();
            window.reset_ime();
        }
    }

    pub(super) fn typing_index(&self) -> Option<usize> {
        self.typing.as_ref().map(|edit| edit.index)
    }

    pub(super) fn active_text(&self) -> Option<(&TextEdit, &str)> {
        let edit = self.typing.as_ref()?;
        match self.model.doc().shapes.get(edit.index).map(|s| &s.kind) {
            Some(Kind::Text(_, text)) => Some((edit, text.as_str())),
            _ => None,
        }
    }

    pub(super) fn edit_active_text(&mut self, f: impl FnOnce(&mut TextEdit, &mut String) -> bool) -> bool {
        let Some(edit) = &mut self.typing else {
            return false;
        };
        let index = edit.index;
        if index >= self.model.doc().shapes.len() {
            return false;
        }
        if let Kind::Text(_, text) = &mut self.model.edit().shapes[index].kind {
            f(edit, text)
        } else {
            false
        }
    }

    pub(super) fn move_active_caret(&mut self, f: impl FnOnce(&mut TextEdit, &str) -> bool) -> bool {
        let Some(edit) = &mut self.typing else {
            return false;
        };
        let Some(Kind::Text(_, text)) = self.model.doc().shapes.get(edit.index).map(|s| &s.kind) else {
            return false;
        };
        f(edit, text)
    }

    /// Finishes typing: ends native OS IME composition, drops empty text, and commits one undo step.
    fn finish_text(&mut self, window: &Window) {
        if let Some(edit) = self.typing.take() {
            window.reset_ime();
            if self.model.doc().shapes.get(edit.index).is_some_and(|s| !s.is_visible()) {
                self.model.edit().shapes.remove(edit.index);
                self.selected = None;
            }
            self.model.commit();
        }
    }

    fn selected_shape(&self) -> Option<&Shape> {
        self.selected.and_then(|i| self.model.doc().shapes.get(i))
    }

    /// Applies `f` to the selected shape as one undo step.
    fn restyle(&mut self, f: impl FnOnce(&mut Shape)) {
        if let Some(index) = self.selected
            && index < self.model.doc().shapes.len()
        {
            f(&mut self.model.edit().shapes[index]);
            if self.typing.is_none() {
                self.model.commit();
            }
        }
    }

    fn new_shape(&self, start: Pt) -> Shape {
        let rect = Rect::spanning(start, start);
        let (kind, color) = match self.tool {
            Tool::Pen => (Kind::Pen(vec![start]), self.color),
            Tool::Arrow => (Kind::Arrow(start, start), self.color),
            Tool::Rectangle => (Kind::Rectangle(rect), self.color),
            Tool::Highlight => (Kind::Highlight(rect), self.highlight),
            Tool::Redact => (Kind::Redact(rect, self.redact, self.strength), 0),
            Tool::Text => (Kind::Text(start, String::new()), self.color),
            // Numbers continue from the highest marker, so deleting one never renumbers others.
            Tool::Step => {
                let next = self
                    .model
                    .doc()
                    .shapes
                    .iter()
                    .filter_map(|s| match s.kind {
                        Kind::Step(_, n) => Some(n),
                        _ => None,
                    })
                    .max()
                    .unwrap_or(0)
                    + 1;
                (Kind::Step(start, next), self.color)
            }
            _ => (Kind::Spotlight(rect), 0),
        };
        Shape {
            kind,
            color: render::rgb(color),
            size: self.size,
        }
    }

    fn set_tool(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_text(window);
        if tool == Tool::Frame && !self.model.doc().frame.enabled {
            // The first visit turns the frame on, since that is what the tool is for.
            self.model.edit().frame.enabled = true;
            self.model.commit();
        }
        if matches!(tool, Tool::Crop | Tool::Frame | Tool::ColorPicker) {
            self.selected = None;
        }
        self.sampling_return = None;
        self.hover_sample = None;
        self.picker = None;
        self.tool = tool;
        self.store_prefs();
        self.changed(window, cx);
    }

    // ---- geometry --------------------------------------------------------------------------

}

impl Render for EditorView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let render_timer = crate::debug::start_frame();
        // Menus and the picker remove their focused controls when they close; keep keyboard
        // shortcuts working by returning focus to the editor when nothing in it has focus.
        if !self.focus.contains_focused(window, cx) {
            self.focus.focus(window);
        }
        let frame = self.image_frame();
        let viewport = window.viewport_size();
        let scale = window.scale_factor();
        let (bounds, zoom) = self.layout(viewport, scale);

        // 24px dot grid centered on the stage, like edit.here's radial-gradient background.
        // The dots never overlap. One layer gives the whole grid one draw-order entry.
        let dots = canvas(
            |_, _, _| {},
            |stage: Bounds<Pixels>, _, window, _| window.paint_layer(stage.dilate(px(1.)), |window| {
                let step = 24.;
                let center = stage.center();
                let left = f32::from(stage.origin.x);
                let top = f32::from(stage.origin.y);
                let x0 = f32::from(center.x) - ((f32::from(center.x) - left) / step).floor() * step;
                let y0 = f32::from(center.y) - ((f32::from(center.y) - top) / step).floor() * step;
                let (right, bottom) = (left + f32::from(stage.size.width), top + f32::from(stage.size.height));
                let mut y = y0;
                while y < bottom {
                    let mut x = x0;
                    while x < right {
                        window.paint_quad(
                            fill(Bounds::new(point(px(x - 1.), px(y - 1.)), size(px(2.), px(2.))), rgba(DOT))
                                .corner_radii(px(1.)),
                        );
                        x += step;
                    }
                    y += step;
                }
            }),
        )
        .absolute()
        .top(px(HEADER))
        .left_0()
        .w_full()
        .bottom_0();

        let ime_active = self.typing.is_some()
            && !self.shortcuts
            && self.ocr_prompt.is_none()
            && !self.format_menu
            && self.sampling_return.is_none()
            && !self.hex_focus.is_focused(window);
        let focus = self.focus.clone();
        let entity = cx.entity();
        let cursor_cross = !matches!(self.tool, Tool::Select | Tool::Frame);
        let picture = div()
            .absolute()
            .left(bounds.origin.x)
            .top(bounds.origin.y)
            .w(bounds.size.width)
            .h(bounds.size.height)
            .when(!self.model.doc().frame.enabled || self.tool == Tool::Crop, |s| {
                s.shadow(vec![BoxShadow {
                    color: Hsla::black().opacity(0.35),
                    offset: point(px(0.), px(8.)),
                    blur_radius: px(28.),
                    spread_radius: px(0.),
                }])
            })
            .child(canvas(|_, _, _| {}, move |bounds, _, window, cx| {
                if ime_active {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                }
                if let Err(error) = window.paint_image(bounds, Default::default(), frame, 0, false) {
                    eprintln!("Could not paint the editor image: {error}");
                }
            }).size_full())
            // A faint edge keeps dark screenshots from melting into the dark stage.
            .child(div().absolute().inset_0().border_1().border_color(rgba(0xffffff1a)));

        let centered = |top: f32| div().absolute().top(px(top)).left_0().w_full().flex().justify_center();
        let overlays = self.overlays(bounds);
        let loupe = self.loupe_overlay(viewport);

        let view = div()
            .id("editor")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(BG))
            .font_family(UI_FONT)
            .text_color(rgb(TEXT))
            .text_size(px(14.))
            .when(cursor_cross, |s| s.cursor_crosshair())
            .on_key_down(cx.listener(Self::key))
            // Dropping an image file adds it as a layer at the drop point, like Ctrl+V.
            .on_drop(cx.listener(move |this, paths: &gpui::ExternalPaths, window, cx| {
                if let Some(image) = paths.paths().iter().find_map(|path| image::open(path).ok()) {
                    this.input();
                    let at = this.to_work(bounds, window.mouse_position());
                    this.add_layer(image.into_rgba8(), at, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if f32::from(event.position.y) > HEADER {
                        this.press(event, bounds, window, cx);
                    }
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    this.drag_to(event.position, bounds, window, cx);
                } else if !matches!(this.drag, Drag::None) {
                    this.release(window, cx);
                } else if this.tool == Tool::ColorPicker {
                    this.hover_color(event.position, bounds, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, window, cx| this.release(window, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, window, cx| this.release(window, cx)))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                let delta = event.delta.pixel_delta(px(20.));
                if event.modifiers.control {
                    let direction = if delta.y > px(0.) { 1 } else { -1 };
                    this.apply(Action::Zoom(direction), window, cx);
                } else if this.zoom.is_some() {
                    this.pan += delta;
                    if this.typing.is_some() {
                        window.invalidate_character_coordinates();
                    }
                    cx.notify();
                }
            }))
            .child(dots)
            .child(picture)
            .children(overlays)
            .children(loupe)
            .child(self.header(cx))
            .child(centered(HEADER + 4.).child(self.dock(cx)))
            .child(centered(HEADER + 52.).child(self.tray(cx)))
            .when_some(self.picker, |s, hsv| s.child(centered(HEADER + 96.).child(self.picker_panel(hsv, window, cx))))
            .when(self.format_menu, |s| {
                s.child(div().absolute().top(px(HEADER - 6.)).right(px(150.)).child(self.format_menu(cx)))
            })
            .child(div().absolute().right(px(12.)).bottom(px(12.)).child(self.zoom_pill(zoom, scale, cx)))
            .when(self.star.showing, |s| s.child(div().absolute().left(px(12.)).bottom(px(12.)).child(self.star_card(cx))))
            .when_some(self.ocr_prompt.as_ref(), |s, prompt| s.child(self.ocr_panel(prompt, window, cx)))
            .when(self.shortcuts, |s| s.child(self.shortcuts_panel(cx)));
        let shapes = self.model.doc().shapes.len();
        self.render_stats.record_with(render_timer, || {
            format!("{}x{} shapes={shapes}", self.frame_size.0, self.frame_size.1)
        });
        view
    }
}

impl EntityInputHandler for EditorView {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let (edit, text) = self.active_text()?;
        let (slice, adjusted) = edit.text_for_range(text, range_utf16);
        *adjusted_range = Some(adjusted);
        Some(slice)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (edit, text) = self.active_text()?;
        Some(UTF16Selection {
            range: edit.selected_utf16(text),
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let (edit, text) = self.active_text()?;
        edit.marked_utf16(text)
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.typing.as_mut().is_some_and(TextEdit::unmark) {
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input();
        if self.edit_active_text(|edit, buf| {
            edit.replace_text(buf, range_utf16, text);
            true
        }) {
            window.invalidate_character_coordinates();
            self.changed(window, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input();
        if self.edit_active_text(|edit, buf| {
            edit.replace_and_mark_text(buf, range_utf16, new_text, new_selected_range);
            true
        }) {
            window.invalidate_character_coordinates();
            self.changed(window, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let index = self.typing_index()?;
        if index >= self.model.doc().shapes.len() {
            return None;
        }
        let shape = self.model.oriented(index);
        let Kind::Text(at, text) = &shape.kind else {
            return None;
        };
        let range = range_from_utf16(text, &range_utf16);
        let rect = render::text_range_rects(text, range, shape.font_size())
            .into_iter()
            .next()?;
        let a = self.to_view(element_bounds, pt(at.x + rect.x, at.y + rect.y));
        let b = self.to_view(element_bounds, pt(at.x + rect.right(), at.y + rect.bottom()));
        Some(Bounds::from_corners(a, b))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let index = self.typing_index()?;
        if index >= self.model.doc().shapes.len() {
            return None;
        }
        let shape = self.model.oriented(index);
        let Kind::Text(at, text) = &shape.kind else {
            return None;
        };
        let (bounds, _) = self.layout(window.viewport_size(), window.scale_factor());
        let p = self.to_work(bounds, point);
        let byte_index = render::text_index_at(text, p.x - at.x, p.y - at.y, shape.font_size());
        Some(offset_to_utf16(text, byte_index))
    }
}

/// Linux development preview: opens the editor on `image`. Copy and Save write the composed
/// image next to `output` (Save uses the chosen format's extension) and print what happened, so
/// scripted checks can verify the result.
#[cfg(not(windows))]
pub fn preview(image: RgbaImage, name: String, output: std::path::PathBuf) {
    crate::ui::run_windowed(move |cx| {
        let (w, h) = preferred_size(image.dimensions(), 1.);
        let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
        let on_output: OutputHandler = Rc::new(move |image, out, _, _| {
            let format = match out {
                Output::Copy => Format::Png,
                Output::Save { format, .. } => format,
            };
            let path = output.with_extension(format.extension());
            let saved = render::save(&image, &path, format, crate::settings::load().quality).is_ok();
            println!(
                "{} {} {}x{}",
                if matches!(out, Output::Save { .. }) { "save" } else { "copy" },
                path.display(),
                image.width(),
                image.height()
            );
            saved
        });
        let hooks = Hooks {
            output: on_output,
            paste: Rc::new(|_| None),
            copy_text: Rc::new(|text, _| {
                println!("text {}", text.replace('\n', " | "));
                true
            }),
            store_prefs: Rc::new(|line| println!("prefs {line}")),
            prefs: std::env::var("ENQUADRE_PREFS").ok(),
        };
        cx.open_window(window_options(bounds), |window, cx| {
            cx.new(|cx| EditorView::new(image, name.into(), hooks, window, cx))
        })
        .expect("editor window opens");
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn star_reminder_waits_for_five_exports_and_ten_idle_seconds() {
        let start = Instant::now();
        let later = |secs: u64| start + Duration::from_secs(secs);
        // Too few copies and saves: never, however idle.
        assert_eq!(star_wait(4, false, start, later(60)), None);
        // Enough: it waits out the rest of the idle time after the last input.
        assert_eq!(star_wait(5, false, start, later(3)), Some(Duration::from_secs(7)));
        assert_eq!(star_wait(5, false, start, later(10)), Some(Duration::ZERO));
        assert_eq!(star_wait(12, false, start, later(90)), Some(Duration::ZERO));
        // Answered once: never again.
        assert_eq!(star_wait(50, true, start, later(60)), None);
    }

    #[test]
    fn ocr_panel_aligns_under_button_and_clamps_to_viewport() {
        // Aligned directly under the OCR button when there is room to the right.
        assert_eq!(canvas::ocr_panel_left(1600., Some(502.), 330.), 1098.);
        // Tracks the button horizontally as the window resizes because right_inset is fixed.
        assert_eq!(canvas::ocr_panel_left(1000., Some(502.), 330.), 498.);
        // Clamps inside the right margin when the button is too close to the right edge.
        assert_eq!(canvas::ocr_panel_left(600., Some(200.), 330.), 262.);
        // Clamps inside the left margin on very narrow viewports.
        assert_eq!(canvas::ocr_panel_left(360., Some(358.), 330.), 8.);
    }

    #[test]
    fn control_slots_are_unique_and_in_bounds() {
        let mut seen = std::collections::HashSet::new();
        let mut all = vec![
            Control::Rotate,
            Control::Flip,
            Control::Reset,
            Control::Undo,
            Control::Redo,
            Control::Copy,
            Control::Save,
            Control::Format,
            Control::Keys,
            Control::ZoomOut,
            Control::Fit,
            Control::ZoomIn,
            Control::QualityDown,
            Control::QualityUp,
            Control::CopyText,
            Control::FitAll,
            Control::Repository,
            Control::SaveAs,
            Control::PickerCopy,
            Control::PickerSample,
        ];
        all.extend((0..TOOLS.len()).map(Control::Tool));
        all.extend((0..2).map(Control::Slider));
        all.extend((0..ASPECTS.len()).map(Control::Segment));
        all.extend((0..Format::ALL.len()).map(Control::FormatOption));
        all.extend((0..6).map(Control::TrayAction));
        all.extend((0..PRESETS.len() + 2).map(Control::Swatch));

        for control in all {
            let slot = control.index();
            assert!(slot < Control::COUNT, "{control:?} slot {slot} >= {}", Control::COUNT);
            assert!(seen.insert(slot), "{control:?} collided on slot {slot}");
        }
        assert_eq!(seen.len(), Control::COUNT);
    }

    #[test]
    fn hex_parser_handles_three_and_six_digit_inputs() {
        assert_eq!(actions::parse_hex("#ff3b30"), Some(0xff3b30));
        assert_eq!(actions::parse_hex("0A84FF"), Some(0x0a84ff));
        assert_eq!(actions::parse_hex("  #1c1c1e "), Some(0x1c1c1e));
        assert_eq!(actions::parse_hex("#f0a"), Some(0xff00aa));
        assert_eq!(actions::parse_hex("0cf"), Some(0x00ccff));
        assert_eq!(actions::parse_hex(""), None);
        assert_eq!(actions::parse_hex("#12345"), None);
        assert_eq!(actions::parse_hex("#1234567"), None);
        assert_eq!(actions::parse_hex("#zzzzzz"), None);
        // Live 6-digit parser must not fire on 3-digit prefixes while typing a full hex code.
        assert_eq!(actions::parse_hex_6("#f0a"), None);
        assert_eq!(actions::parse_hex_6("#f0a1b2"), Some(0xf0a1b2));
    }

    #[test]
    fn pixel_rgb_reads_bgra_blends_alpha_and_rejects_out_of_bounds() {
        // 2x1 straight BGRA: opaque crimson (#e07a95 -> BGRA [0x95, 0x7a, 0xe0, 0xff]),
        // and fully transparent pixel (should blend to editor BG 0x171719).
        let bytes = [0x95, 0x7a, 0xe0, 0xff, 0x00, 0xff, 0x00, 0x00];
        assert_eq!(canvas::pixel_rgb(&bytes, 2, 1, 0, 0), Some([0xe0, 0x7a, 0x95]));
        assert_eq!(canvas::pixel_rgb(&bytes, 2, 1, 1, 0), Some([0x17, 0x17, 0x19]));
        assert_eq!(canvas::pixel_rgb(&bytes, 2, 1, -1, 0), None);
        assert_eq!(canvas::pixel_rgb(&bytes, 2, 1, 2, 0), None);
        assert_eq!(canvas::pixel_rgb(&bytes, 2, 1, 0, 1), None);
    }

    #[test]
    fn utf16_offset_conversion_handles_cjk_and_surrogate_pairs() {
        let text = "a日😀b";
        let expected = [(0, 0), (1, 1), (4, 2), (8, 4), (9, 5)];
        for (utf8, utf16) in expected {
            assert_eq!(offset_to_utf16(text, utf8), utf16);
            assert_eq!(offset_from_utf16(text, utf16), utf8);
        }
        // Mid-surrogate offset inside 😀 snaps to the char start rather than panicking.
        assert_eq!(offset_from_utf16(text, 3), 4);
        assert_eq!(offset_from_utf16(text, 99), text.len());
    }

    #[test]
    fn text_edit_japanese_ime_composition_and_clause_conversion() {
        let mut text = String::new();
        let mut edit = TextEdit::at_end(0, &text);

        edit.replace_and_mark_text(&mut text, None, "にほんご", None);
        assert_eq!(text, "にほんご");
        assert_eq!(edit.marked, Some(0..12));
        assert_eq!(edit.selected, 12..12);

        // Active conversion clause selects the first 3 UTF-16 code units ("日本語").
        edit.replace_and_mark_text(&mut text, None, "日本語テスト", Some(0..3));
        assert_eq!(text, "日本語テスト");
        assert_eq!(edit.marked, Some(0..18));
        assert_eq!(edit.selected, 0..9);
        assert_eq!(edit.marked_utf16(&text), Some(0..6));
        assert_eq!(edit.selected_utf16(&text), 0..3);

        // Partial clause commit followed immediately by remaining preedit.
        edit.replace_text(&mut text, None, "日本語");
        assert_eq!(text, "日本語");
        assert_eq!(edit.marked, None);
        assert_eq!(edit.selected, 9..9);

        edit.replace_and_mark_text(&mut text, None, "てすと", None);
        assert_eq!(text, "日本語てすと");
        assert_eq!(edit.marked, Some(9..18));

        edit.replace_text(&mut text, None, "テスト");
        assert_eq!(text, "日本語テスト");
        assert_eq!(edit.marked, None);
        assert_eq!(edit.selected, 18..18);
    }

    #[test]
    fn text_edit_composition_cancel_and_unmark() {
        let mut text = String::from("hello ");
        let mut edit = TextEdit::at_end(0, &text);

        edit.replace_and_mark_text(&mut text, None, "かんじ", None);
        assert_eq!(text, "hello かんじ");
        assert_eq!(edit.marked, Some(6..15));

        edit.replace_and_mark_text(&mut text, None, "", None);
        assert_eq!(text, "hello ");
        assert_eq!(edit.marked, None);
        assert_eq!(edit.selected, 6..6);

        edit.replace_and_mark_text(&mut text, None, "日本語テスト", Some(0..3));
        assert_eq!(edit.selected, 6..15);
        assert!(edit.unmark());
        assert_eq!(text, "hello 日本語テスト");
        assert_eq!(edit.marked, None);
        assert_eq!(edit.selected, text.len()..text.len());

        // Subsequent typing appends after the committed composition instead of replacing the clause.
        edit.replace_text(&mut text, None, "!");
        assert_eq!(text, "hello 日本語テスト!");
    }

    #[test]
    fn text_edit_caret_movement_and_deletion_with_multibyte_text() {
        let mut text = String::from("あ😀\nい");
        let mut edit = TextEdit::at_end(0, &text);

        assert!(edit.move_line_start(&text));
        assert_eq!(edit.selected, 8..8);
        assert!(edit.move_left(&text));
        assert_eq!(edit.selected, 7..7);
        assert!(edit.move_left(&text));
        assert_eq!(edit.selected, 3..3);

        // Insert kanji between あ and 😀.
        edit.replace_text(&mut text, None, "漢");
        assert_eq!(text, "あ漢😀\nい");
        assert_eq!(edit.selected, 6..6);

        // Delete forward removes 😀 cleanly.
        assert!(edit.delete_forward(&mut text));
        assert_eq!(text, "あ漢\nい");

        // Backspace removes 漢 cleanly.
        assert!(edit.backspace(&mut text));
        assert_eq!(text, "あ\nい");
        assert_eq!(edit.selected, 3..3);

        assert!(edit.move_right(&text));
        assert!(edit.move_line_end(&text));
        assert_eq!(edit.selected, text.len()..text.len());
    }
}

