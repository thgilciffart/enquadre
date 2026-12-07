//! What the capture screen does with the pointer and keyboard, shared by the native capture screens. Each of
//! those only draws `Selector`'s state and translates its own input events into calls here, so
//! a behavior change (a new key, a fix to dragging) is made once.
//!
//! Coordinates are pixels of the captured image, origin top-left. The platform hit-tests the
//! action bar itself (its geometry depends on how it draws it) and passes the button index.

use crate::chrome::{Action, cycle_focus};
use crate::protocol::Rect;
use crate::settings;

/// Keys the capture screen reacts to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Escape,
    Enter,
    Copy,
    Space,
    Tab,
    Left,
    Right,
    Up,
    Down,
    /// M: magnifier on or off.
    Magnifier,
    /// W: snapping on or off.
    Snap,
    /// R: the last region again.
    Repeat,
    /// C: copy the hovered pixel's hex color and close.
    PickColor,
}

/// Maps an X11/Wayland keysym to a capture-screen `Key`. `ctrl_only` is true when Control is
/// held without Shift, Alt, or Super (for Ctrl+C copy); `plain` is true when none of Control,
/// Alt, or Super are held (for bare C color pick).
#[cfg(target_os = "linux")]
pub fn from_keysym(sym: xkeysym::Keysym, ctrl_only: bool, plain: bool) -> Option<Key> {
    use xkeysym::Keysym;
    Some(match sym {
        Keysym::Escape => Key::Escape,
        Keysym::Return | Keysym::KP_Enter => Key::Enter,
        Keysym::c | Keysym::C if ctrl_only => Key::Copy,
        Keysym::c | Keysym::C if plain => Key::PickColor,
        Keysym::space => Key::Space,
        Keysym::Tab | Keysym::ISO_Left_Tab => Key::Tab,
        Keysym::Left => Key::Left,
        Keysym::Up => Key::Up,
        Keysym::Right => Key::Right,
        Keysym::Down => Key::Down,
        Keysym::w | Keysym::W => Key::Snap,
        Keysym::m | Keysym::M => Key::Magnifier,
        Keysym::r | Keysym::R => Key::Repeat,
        _ => return None,
    })
}

/// Modifier keys held with a `Key`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mods {
    /// Tab: backwards. Arrows: resize from the bottom-right corner instead of moving.
    pub shift: bool,
    /// Arrows: 10 px steps.
    pub ctrl: bool,
}

/// What the platform should do after an event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Response {
    /// Nothing visible changed.
    Ignored,
    /// Only the pointer moved: the magnifier needs redrawing, nothing else.
    Cursor,
    /// The selection, highlight or bar changed: redraw.
    Redraw,
    /// A button was chosen: act on `rect()` and close.
    Done(Action),
    /// A selection was made under quick copy or quick save: run those on `rect()` and close.
    Quick,
    /// C while hovering: copy the hex color at this image pixel and close.
    PickColor((i32, i32)),
    /// Escape or right-click: close without a capture.
    Cancel,
}

pub struct Selector {
    size: (i32, i32),
    /// Windows and monitors a click selects, front to back.
    targets: Vec<Rect>,
    /// Wayland offers the whole output even when window snapping is off.
    click_output: bool,
    /// The region R brings back, when it fits this screen.
    last: Option<Rect>,
    /// How far (image pixels) a press may move and still count as a click.
    slop: i32,
    pub snap: bool,
    pub loupe: bool,
    /// Quick copy or save: finishing a selection (a drag, a click on a window, R) runs them right
    /// away instead of showing the action bar. Set by the platform from how the capture started.
    pub instant: bool,
    start: (i32, i32),
    end: (i32, i32),
    press: (i32, i32),
    pub dragging: bool,
    pub selected: bool,
    /// The snap target under the pointer, while snapping and before a selection exists.
    pub hover: Option<Rect>,
    /// Last pointer position, for the magnifier.
    pub cursor: (i32, i32),
    /// While Space is held during a drag: the pointer position it was last applied at, so
    /// moves shift the whole selection instead of its corner.
    space: Option<(i32, i32)>,
    /// Rebase resizing to the translated corner when Space is released.
    resize_offset: (i32, i32),
    /// The action button under the pointer, and the one with keyboard focus.
    pub hot: Option<usize>,
    pub focus: Option<usize>,
    /// The button a press started on; it runs only if the release is on it too.
    pub pressed: Option<usize>,
    /// Right button held down while open; releasing it cancels the capture.
    pub right_pressed: bool,
}

impl Selector {
    /// A capture screen of `size` pixels. Snapping and the magnifier start from the saved
    /// settings, and M and W save their changes back.
    pub fn new(size: (i32, i32), targets: Vec<Rect>, last: Option<Rect>, slop: i32) -> Self {
        let saved = settings::load();
        Self::with(size, targets, last, slop, saved.snap, saved.magnifier)
    }

    fn with(size: (i32, i32), targets: Vec<Rect>, last: Option<Rect>, slop: i32, snap: bool, loupe: bool) -> Self {
        Self {
            size,
            targets,
            click_output: false,
            last,
            slop,
            snap,
            loupe,
            instant: false,
            start: (0, 0),
            end: (0, 0),
            press: (0, 0),
            dragging: false,
            selected: false,
            hover: None,
            cursor: (-1000, -1000),
            space: None,
            resize_offset: (0, 0),
            hot: None,
            focus: None,
            pressed: None,
            right_pressed: false,
        }
    }

    #[cfg(target_os = "linux")]
    pub fn bounds(&self) -> Rect {
        [0, 0, self.size.0, self.size.1]
    }

    /// Moves to another Wayland output, dropping the selection but keeping the toggles and
    /// pointer. Its output target stays clickable without window snapping.
    #[cfg(target_os = "linux")]
    pub fn retarget(&mut self, size: (i32, i32), targets: Vec<Rect>, last: Option<Rect>, slop: i32) {
        let (cursor, instant, right_pressed) = (self.cursor, self.instant, self.right_pressed);
        *self = Self::with(size, targets, last, slop, self.snap, self.loupe);
        (self.cursor, self.instant, self.right_pressed) = (cursor, instant, right_pressed);
        self.click_output = true;
    }

    /// The selection (or the drag in progress), normalized.
    pub fn rect(&self) -> Rect {
        [
            self.start.0.min(self.end.0),
            self.start.1.min(self.end.1),
            self.start.0.max(self.end.0),
            self.start.1.max(self.end.1),
        ]
    }

    /// The rectangle to highlight: the selection or drag, else the hovered snap target.
    pub fn live(&self) -> Option<Rect> {
        if self.dragging || self.selected { Some(self.rect()) } else { self.hover }
    }

    fn select(&mut self, r: Rect) {
        self.start = (r[0], r[1]);
        self.end = (r[2], r[3]);
        self.dragging = false;
        self.hover = None;
        self.selected = r[2] > r[0] && r[3] > r[1];
    }

    fn clamp(&self, (x, y): (i32, i32)) -> (i32, i32) {
        (x.clamp(0, self.size.0), y.clamp(0, self.size.1))
    }

    fn target_at(&self, (x, y): (i32, i32)) -> Option<Rect> {
        self.targets.iter().copied().find(|r| x >= r[0] && x < r[2] && y >= r[1] && y < r[3])
    }

    fn resize_to(&mut self, p: (i32, i32)) {
        self.end = self.clamp((p.0 + self.resize_offset.0, p.1 + self.resize_offset.1));
    }

    /// Left button down at `p`; `button` is the action button under it, if the bar shows.
    pub fn pointer_down(&mut self, p: (i32, i32), button: Option<usize>) -> Response {
        if self.right_pressed {
            return Response::Ignored;
        }
        if self.selected {
            if button.is_some() {
                self.pressed = button;
                self.focus = button;
                return Response::Redraw;
            }
            self.selected = false;
            self.hot = None;
        }
        let p = self.clamp(p);
        (self.start, self.end, self.cursor, self.press) = (p, p, p, p);
        self.resize_offset = (0, 0);
        self.dragging = true;
        self.focus = None;
        Response::Redraw
    }

    /// The pointer moved to `p`; `button` as for `pointer_down`.
    pub fn pointer_move(&mut self, p: (i32, i32), button: Option<usize>) -> Response {
        if self.right_pressed {
            return Response::Ignored;
        }
        if self.selected {
            if self.pressed.is_none() && self.hot != button {
                self.hot = button;
                return Response::Redraw;
            }
            return Response::Ignored;
        }
        let p = self.clamp(p);
        let before = self.cursor;
        self.cursor = p;
        if self.dragging {
            match self.space {
                Some(anchor) => {
                    // Move the whole selection, but keep it on the screen.
                    let r = self.rect();
                    let dx = (p.0 - anchor.0).clamp(-r[0], self.size.0 - r[2]);
                    let dy = (p.1 - anchor.1).clamp(-r[1], self.size.1 - r[3]);
                    self.start = (self.start.0 + dx, self.start.1 + dy);
                    self.end = (self.end.0 + dx, self.end.1 + dy);
                    self.space = Some(p);
                }
                None => self.resize_to(p),
            }
            return Response::Redraw;
        }
        let hover = if self.snap { self.target_at(p) } else { None };
        if hover != self.hover {
            self.hover = hover;
            Response::Redraw
        } else if before != p {
            Response::Cursor
        } else {
            Response::Ignored
        }
    }

    /// Left button up at `p`; `button` as for `pointer_down`.
    pub fn pointer_up(&mut self, p: (i32, i32), button: Option<usize>) -> Response {
        if let Some(pressed) = self.pressed.take() {
            return if button == Some(pressed) { Response::Done(Action::ALL[pressed]) } else { Response::Redraw };
        }
        if !self.dragging {
            return Response::Ignored;
        }
        let p = self.clamp(p);
        if self.space.take().is_none() {
            self.resize_to(p);
        }
        let moved = (self.press.0 - p.0).abs().max((self.press.1 - p.1).abs());
        let region = self.rect();
        let extent = (region[2] - region[0]).max(region[3] - region[1]);
        // Resolve a click from where it started, even if there was no hover event.
        let target = if moved.max(extent) <= self.slop {
            if self.snap {
                self.target_at(self.press)
            } else if self.click_output {
                Some([0, 0, self.size.0, self.size.1])
            } else {
                None
            }
        } else {
            None
        };
        self.select(target.unwrap_or(region));
        self.selected_response()
    }

    /// Right button down: arms cancel on release and aborts any drag or button press in progress
    /// so releasing the left button first cannot finish a selection or run an action.
    pub fn right_down(&mut self) -> Response {
        self.right_pressed = true;
        if self.dragging || self.pressed.is_some() {
            self.dragging = false;
            self.space = None;
            self.pressed = None;
            self.hover = None;
            return Response::Redraw;
        }
        Response::Ignored
    }

    /// Right button up: cancels the capture if the press started on the capture screen.
    /// Closing on release rather than press keeps the button-up from reaching the window behind
    /// the overlay and opening a stray context menu.
    pub fn right_up(&mut self) -> Response {
        if std::mem::take(&mut self.right_pressed) {
            Response::Cancel
        } else {
            Response::Ignored
        }
    }

    /// What finishing a selection does: the quick actions when they are on, else show the bar.
    fn selected_response(&self) -> Response {
        if self.instant && self.selected { Response::Quick } else { Response::Redraw }
    }

    pub fn key(&mut self, key: Key, mods: Mods) -> Response {
        if self.right_pressed && key != Key::Escape {
            return Response::Ignored;
        }
        let step = if mods.ctrl { 10 } else { 1 };
        match key {
            Key::Escape => return Response::Cancel,
            Key::Magnifier => {
                self.loupe = !self.loupe;
                let on = self.loupe;
                let _ = settings::update(|saved| saved.magnifier = on);
            }
            Key::Snap => {
                self.snap = !self.snap;
                let snap = self.snap;
                let _ = settings::update(|saved| saved.snap = snap);
                if !self.dragging && !self.selected {
                    self.hover = if self.snap { self.target_at(self.cursor) } else { None };
                }
            }
            Key::Repeat if !self.selected && !self.dragging => match self.last {
                Some(last @ [x0, y0, x1, y1])
                    if x0 >= 0 && y0 >= 0 && x0 < x1 && y0 < y1
                        && x1 <= self.size.0 && y1 <= self.size.1 =>
                {
                    self.select(last);
                    return self.selected_response();
                }
                _ => return Response::Ignored,
            },
            Key::PickColor
                if !self.selected
                    && !self.dragging
                    && self.cursor.0 >= 0
                    && self.cursor.1 >= 0
                    && self.cursor.0 < self.size.0
                    && self.cursor.1 < self.size.1 =>
            {
                return Response::PickColor(self.cursor);
            }
            Key::Space if self.dragging => {
                self.space.get_or_insert(self.cursor);
                return Response::Ignored;
            }
            Key::Copy if self.selected => return Response::Done(Action::Copy),
            Key::Enter if self.selected => return Response::Done(Action::ALL[self.focus.unwrap_or(0)]),
            Key::Space if self.selected => match self.focus {
                Some(focus) => return Response::Done(Action::ALL[focus]),
                None => return Response::Ignored,
            },
            Key::Tab if self.selected => {
                self.focus = Some(cycle_focus(self.focus, Action::ALL.len(), mods.shift));
            }
            Key::Left | Key::Right | Key::Up | Key::Down if self.selected => {
                let (dx, dy) = match key {
                    Key::Left => (-step, 0),
                    Key::Right => (step, 0),
                    Key::Up => (0, -step),
                    _ => (0, step),
                };
                let r = self.rect();
                let (w, h) = self.size;
                let moved = if mods.shift {
                    [r[0], r[1], (r[2] + dx).clamp(r[0] + 1, w), (r[3] + dy).clamp(r[1] + 1, h)]
                } else {
                    let x = (r[0] + dx).clamp(0, w - (r[2] - r[0]));
                    let y = (r[1] + dy).clamp(0, h - (r[3] - r[1]));
                    [x, y, x + r[2] - r[0], y + r[3] - r[1]]
                };
                let focus = self.focus;
                self.select(moved);
                self.focus = focus;
            }
            _ => return Response::Ignored,
        }
        Response::Redraw
    }

    /// The platform took the pointer away mid-press (Windows `WM_CAPTURECHANGED`): drop the
    /// drag or button press without acting on it.
    #[cfg(windows)]
    pub fn lost_capture(&mut self) {
        self.dragging = false;
        self.space = None;
        self.pressed = None;
        self.right_pressed = false;
    }

    /// Space released: dragging goes back to moving the corner.
    pub fn space_up(&mut self) {
        if let Some((x, y)) = self.space.take() {
            self.resize_offset = (self.end.0 - x, self.end.1 - y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selector() -> Selector {
        Selector::with((100, 80), vec![[10, 10, 50, 40], [0, 0, 100, 80]], Some([1, 2, 3, 4]), 3, true, true)
    }

    #[test]
    fn drag_selects_and_click_takes_the_snapped_window() {
        let mut s = selector();
        s.pointer_move((20, 20), None);
        assert_eq!(s.hover, Some([10, 10, 50, 40]));
        s.pointer_down((20, 20), None);
        s.pointer_move((22, 21), None);
        s.pointer_up((22, 21), None);
        assert!(s.selected);
        assert_eq!(s.rect(), [10, 10, 50, 40]);

        let mut s = selector();
        s.pointer_move((60, 60), None);
        s.pointer_down((60, 60), None);
        s.pointer_move((90, 70), None);
        s.pointer_up((95, 75), None);
        assert_eq!(s.rect(), [60, 60, 95, 75]);
    }

    #[test]
    fn clicks_snap_without_a_hover_event() {
        let mut s = selector();
        s.pointer_down((20, 20), None);
        s.pointer_up((20, 20), None);
        assert_eq!(s.live(), Some([10, 10, 50, 40]));

        s.pointer_down((70, 60), None);
        s.pointer_up((70, 60), None);
        assert_eq!(s.live(), Some([0, 0, 100, 80]));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_click_replaces_the_selection_on_a_wayland_output() {
        let mut s = selector();
        s.pointer_down((10, 10), None);
        s.pointer_up((30, 30), None);
        s.retarget((120, 90), vec![[0, 0, 120, 90]], None, 3);
        s.pointer_down((20, 20), None);
        s.pointer_up((20, 20), None);
        assert_eq!(s.live(), Some([0, 0, 120, 90]));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn wayland_click_selects_the_output_with_snapping_off() {
        let mut s = selector();
        s.snap = false;
        s.instant = true;
        s.retarget((120, 90), vec![[10, 10, 50, 50], [0, 0, 120, 90]], None, 3);
        s.pointer_down((20, 20), None);
        assert_eq!(s.pointer_up((20, 20), None), Response::Quick);
        assert_eq!(s.rect(), [0, 0, 120, 90]);
    }

    #[test]
    fn buttons_run_on_release_over_the_same_button() {
        let mut s = selector();
        s.key(Key::Repeat, Mods::default());
        assert_eq!(s.rect(), [1, 2, 3, 4]);
        assert_eq!(s.pointer_down((0, 0), Some(1)), Response::Redraw);
        assert_eq!(s.pointer_up((0, 0), Some(2)), Response::Redraw);
        s.pointer_down((0, 0), Some(1));
        assert_eq!(s.pointer_up((0, 0), Some(1)), Response::Done(Action::Save));
        assert_eq!(s.key(Key::Enter, Mods::default()), Response::Done(Action::Save));
        assert_eq!(s.key(Key::Copy, Mods::default()), Response::Done(Action::Copy));
        assert_eq!(selector().key(Key::Copy, Mods::default()), Response::Ignored);
    }

    #[test]
    fn quick_actions_run_when_the_selection_is_made() {
        let mut s = selector();
        s.instant = true;
        s.pointer_down((10, 10), None);
        assert_eq!(s.pointer_up((30, 20), None), Response::Quick);
        let mut s = selector();
        s.instant = true;
        assert_eq!(s.key(Key::Repeat, Mods::default()), Response::Quick);
        // A bare click on nothing selects nothing, so there is nothing to copy yet.
        let mut s = selector();
        (s.instant, s.snap) = (true, false);
        s.pointer_down((10, 10), None);
        assert_eq!(s.pointer_up((10, 10), None), Response::Redraw);
    }

    #[test]
    fn keys_nudge_resize_and_cycle_focus() {
        let mut s = selector();
        s.pointer_down((10, 10), None);
        s.pointer_up((30, 20), None);
        s.key(Key::Right, Mods { ctrl: true, ..Mods::default() });
        assert_eq!(s.rect(), [20, 10, 40, 20]);
        s.key(Key::Down, Mods { shift: true, ..Mods::default() });
        assert_eq!(s.rect(), [20, 10, 40, 21]);
        s.key(Key::Tab, Mods { shift: true, ..Mods::default() });
        assert_eq!(s.key(Key::Space, Mods::default()), Response::Done(Action::Edit));
    }

    #[test]
    fn space_moves_the_drag_without_leaving_the_screen() {
        let mut s = selector();
        s.pointer_down((10, 10), None);
        s.pointer_move((30, 30), None);
        s.key(Key::Space, Mods::default());
        s.pointer_move((200, 30), None);
        assert_eq!(s.rect(), [80, 10, 100, 30]);
        s.space_up();
        s.pointer_up((90, 35), None);
        assert_eq!(s.rect(), [80, 10, 90, 35]);
    }

    #[test]
    fn releasing_space_preserves_a_reverse_drag_at_the_edge() {
        for (release, expected) in [
            ((100, 20), [60, 20, 100, 40]),
            ((95, 20), [55, 20, 100, 40]),
        ] {
            let mut s = selector();
            s.snap = false;
            s.pointer_down((70, 40), None);
            s.pointer_move((30, 20), None);
            s.key(Key::Space, Mods::default());
            s.pointer_move((100, 20), None);
            s.space_up();
            s.pointer_up(release, None);
            assert_eq!(s.live(), Some(expected));
        }
    }

    #[test]
    fn repeat_rejects_invalid_regions_before_quick_actions() {
        for last in [[10, 10, 110, 40], [110, 10, 120, 40], [10, 10, 10, 40]] {
            let mut s = Selector::with((100, 80), Vec::new(), Some(last), 3, true, true);
            s.instant = true;
            assert_eq!(s.key(Key::Repeat, Mods::default()), Response::Ignored);
            assert_eq!(s.key(Key::Right, Mods::default()), Response::Ignored);
            assert_eq!(s.live(), None);
        }
    }

    #[test]
    fn right_click_cancels_on_release_when_idle_or_selected() {
        // A stray release without a matching press on the capture screen does not cancel.
        let mut s = selector();
        assert_eq!(s.right_up(), Response::Ignored);

        // Idle hover: press arms cancel without redrawing, release cancels.
        s.pointer_move((20, 20), None);
        assert_eq!(s.right_down(), Response::Ignored);
        assert_eq!(s.pointer_move((30, 30), None), Response::Ignored);
        assert_eq!(s.pointer_down((30, 30), None), Response::Ignored);
        assert_eq!(s.right_up(), Response::Cancel);
        assert!(!s.right_pressed);

        // Active selection: press arms cancel, non-Escape keys are ignored, release cancels.
        let mut s = selector();
        s.pointer_down((10, 10), None);
        s.pointer_up((30, 20), None);
        assert!(s.selected);
        assert_eq!(s.right_down(), Response::Ignored);
        assert_eq!(s.key(Key::Enter, Mods::default()), Response::Ignored);
        assert_eq!(s.key(Key::Copy, Mods::default()), Response::Ignored);
        assert_eq!(s.right_up(), Response::Cancel);

        // Escape still cancels immediately while right button is held.
        let mut s = selector();
        assert_eq!(s.right_down(), Response::Ignored);
        assert_eq!(s.key(Key::Escape, Mods::default()), Response::Cancel);
    }

    #[test]
    fn right_click_aborts_in_progress_drag_and_action_press() {
        // Mid-drag with quick actions on: right-down drops the drag so left-up cannot quick-capture.
        let mut s = selector();
        s.instant = true;
        s.pointer_move((20, 20), None);
        s.pointer_down((20, 20), None);
        s.pointer_move((60, 50), None);
        assert!(s.dragging);
        assert_eq!(s.right_down(), Response::Redraw);
        assert!(!s.dragging);
        assert_eq!(s.live(), None);
        assert_eq!(s.pointer_up((60, 50), None), Response::Ignored);
        assert!(!s.selected);
        assert_eq!(s.right_up(), Response::Cancel);

        // Pressing an action bar button: right-down clears the button press so left-up cannot act.
        let mut s = selector();
        s.key(Key::Repeat, Mods::default());
        assert_eq!(s.pointer_down((0, 0), Some(0)), Response::Redraw);
        assert_eq!(s.pressed, Some(0));
        assert_eq!(s.right_down(), Response::Redraw);
        assert_eq!(s.pressed, None);
        assert_eq!(s.pointer_up((0, 0), Some(0)), Response::Ignored);
        assert_eq!(s.right_up(), Response::Cancel);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn retarget_preserves_right_press_across_outputs() {
        let mut s = selector();
        assert_eq!(s.right_down(), Response::Ignored);
        s.retarget((120, 90), vec![[0, 0, 120, 90]], None, 3);
        assert!(s.right_pressed);
        assert_eq!(s.right_up(), Response::Cancel);
    }
    #[cfg(windows)]
    #[test]
    fn lost_capture_clears_right_press() {
        let mut s = selector();
        assert_eq!(s.right_down(), Response::Ignored);
        s.lost_capture();
        assert!(!s.right_pressed);
        assert_eq!(s.right_up(), Response::Ignored);
    }

    #[test]
    fn pick_color_samples_hovered_pixel_only_before_selection() {
        let mut s = selector();
        // Before any pointer move, cursor is off-screen so C is ignored.
        assert_eq!(s.key(Key::PickColor, Mods::default()), Response::Ignored);
        s.pointer_move((25, 30), None);
        assert_eq!(s.key(Key::PickColor, Mods::default()), Response::PickColor((25, 30)));
        // While dragging or once selected, C does not interrupt the selection.
        s.pointer_down((10, 10), None);
        assert_eq!(s.key(Key::PickColor, Mods::default()), Response::Ignored);
        s.pointer_up((40, 30), None);
        assert!(s.selected);
        assert_eq!(s.key(Key::PickColor, Mods::default()), Response::Ignored);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn maps_linux_keysyms_consistently() {
        use xkeysym::Keysym;
        assert_eq!(from_keysym(Keysym::Escape, false, true), Some(Key::Escape));
        assert_eq!(from_keysym(Keysym::KP_Enter, false, true), Some(Key::Enter));
        assert_eq!(from_keysym(Keysym::ISO_Left_Tab, false, true), Some(Key::Tab));
        assert_eq!(from_keysym(Keysym::c, true, false), Some(Key::Copy));
        assert_eq!(from_keysym(Keysym::c, false, true), Some(Key::PickColor));
        assert_eq!(from_keysym(Keysym::C, false, true), Some(Key::PickColor));
        assert_eq!(from_keysym(Keysym::C, false, false), None);
        assert_eq!(from_keysym(Keysym::W, false, true), Some(Key::Snap));
        assert_eq!(from_keysym(Keysym::m, false, true), Some(Key::Magnifier));
        assert_eq!(from_keysym(Keysym::r, false, true), Some(Key::Repeat));
        assert_eq!(from_keysym(Keysym::a, false, true), None);
    }
}
