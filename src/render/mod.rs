//! Pixel compositing shared by the editor preview, Copy and Save, so all three agree.
//!
//! Drawing follows edit.here's renderer (MIT, Copyright (c) 2026 OpenCore): arrow head
//! proportions, text at Inter SemiBold with 1.25 line height, redaction cell sizes scaled to the
//! image, and the mesh-gradient frame presets with ambient plus contact shadow.

mod export;
mod frame;

pub use export::{Format, save, save_new, save_png, write_png};
pub use frame::{PRESETS, rgb};

use crate::edit::{Document, Kind, Layer, Layout, Orient, Pt, Rect, RedactStyle, Shape, pt};
use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use image::{Rgba, RgbaImage, imageops};
use std::{
    borrow::Cow,
    cell::RefCell,
    ops::Range,
    sync::{Arc, LazyLock, OnceLock},
};

static TEXT_FONT: LazyLock<FontRef<'static>> = LazyLock::new(|| {
    FontRef::try_from_slice(crate::fonts::semibold())
        .expect("bundled font parses")
});

/// Shared GPUI text system registered by editor processes so non-Latin glyphs (such as Japanese
/// kana and kanji) resolve through the OS font fallback without bundling heavy CJK fonts.
static TEXT_SYSTEM: OnceLock<Arc<gpui::TextSystem>> = OnceLock::new();
static TEXT_FONT_ID: OnceLock<gpui::FontId> = OnceLock::new();

pub(crate) fn set_text_system(system: Arc<gpui::TextSystem>) {
    let _ = TEXT_SYSTEM.set(system);
}

fn fallback_text_system() -> Option<(&'static gpui::TextSystem, gpui::FontId)> {
    let system = TEXT_SYSTEM.get()?;
    let font_id = *TEXT_FONT_ID.get_or_init(|| {
        let mut font = gpui::font(crate::ui::UI_FONT);
        font.weight = gpui::FontWeight::SEMIBOLD;
        system.resolve_font(&font)
    });
    Some((system.as_ref(), font_id))
}

/// Whether the bundled Inter SemiBold face contains a glyph for every character in `line`.
/// Keeping pure-Latin lines on `ab_glyph` avoids querying OS system fonts until needed.
fn bundled_covers(line: &str) -> bool {
    line.chars().all(|ch| TEXT_FONT.glyph_id(ch).0 != 0)
}

pub const LINE_HEIGHT: f32 = 1.25;
/// Highlight box opacity (the ShareX default, 25%).
const HIGHLIGHT_ALPHA: f32 = 63. / 255.;
/// How much Spotlight darkens outside its box (the ShareX default, 30%).
const SPOTLIGHT_DIM: f32 = 77. / 255.;

/// Composes the document. `framed` adds the frame (background, padding, corners, shadow).
pub fn compose(
    source: RgbaImage,
    doc: &Document,
    orient: Orient,
    layout: Layout,
    framed: bool,
) -> RgbaImage {
    let span = crate::debug::slow_span("render.compose", crate::debug::SLOW_FRAME_US);
    let mut image = oriented(Cow::Owned(source), doc.turns, doc.flip);
    for shape in &doc.shapes {
        draw(&mut image, &shape.map(|p| orient.fwd(p)), doc.turns, doc.flip);
    }
    let (x0, y0, x1, y1) = layout.visible.pixels(image.width(), image.height());
    let cropped = if (x0, y0, x1, y1) == (0, 0, image.width(), image.height()) {
        image
    } else {
        imageops::crop_imm(&image, x0, y0, (x1 - x0).max(1), (y1 - y0).max(1)).to_image()
    };
    let out = if framed {
        frame::frame(&cropped, doc, layout.padding as u32)
    } else {
        cropped
    };
    span.finish_with(|| {
        format!(
            "{}x{} shapes={} framed={framed}",
            out.width(),
            out.height(),
            doc.shapes.len()
        )
    });
    out
}

/// The source flipped then turned, matching [`Orient::fwd`].
fn oriented(mut source: Cow<'_, RgbaImage>, turns: u8, flip: bool) -> RgbaImage {
    if flip {
        imageops::flip_horizontal_in_place(source.to_mut());
    }
    match turns % 4 {
        1 => imageops::rotate90(source.as_ref()),
        2 => {
            imageops::rotate180_in_place(source.to_mut());
            source.into_owned()
        }
        3 => imageops::rotate270(source.as_ref()),
        _ => source.into_owned(),
    }
}

/// Undoes [`oriented`]: the image that becomes `image` once flipped then turned.
pub fn unoriented(image: &RgbaImage, turns: u8, flip: bool) -> RgbaImage {
    let turned = match turns % 4 {
        1 => imageops::rotate270(image),
        2 => imageops::rotate180(image),
        3 => imageops::rotate90(image),
        _ => image.clone(),
    };
    if flip { imageops::flip_horizontal(&turned) } else { turned }
}

/// Draws one shape given in oriented space. `turns` and `flip` are the document's orientation,
/// which image layers apply to their pixels.
pub fn draw(image: &mut RgbaImage, shape: &Shape, turns: u8, flip: bool) {
    let color = shape.color;
    match &shape.kind {
        Kind::Pen(points) => {
            let mut mask = Mask::around(image, shape.bounds());
            let radius = shape.size / 2.;
            if points.len() == 1 {
                mask.capsule(points[0], points[0], radius);
            }
            for pair in points.windows(2) {
                mask.capsule(pair[0], pair[1], radius);
            }
            mask.paint(image, color, 1.);
        }
        Kind::Arrow(from, to) => {
            let mut mask = Mask::around(image, shape.bounds());
            arrow(&mut mask, *from, *to, shape.size);
            mask.paint(image, color, 1.);
        }
        Kind::Rectangle(r) => {
            let mut mask = Mask::around(image, shape.bounds());
            let half = shape.size / 2.;
            mask.fill(|p| {
                let outer = Rect {
                    x: r.x - half,
                    y: r.y - half,
                    w: r.w + shape.size,
                    h: r.h + shape.size,
                };
                let inner = Rect {
                    x: r.x + half,
                    y: r.y + half,
                    w: r.w - shape.size,
                    h: r.h - shape.size,
                };
                outer.contains(p, 0.) && !(inner.w > 0. && inner.h > 0. && inner.contains(p, 0.))
            });
            mask.paint(image, color, 1.);
        }
        Kind::Highlight(r) => {
            let ink = Rgba([color[0], color[1], color[2], 255]);
            let (x0, y0, x1, y1) = r.pixels(image.width(), image.height());
            for y in y0..y1 {
                for x in x0..x1 {
                    over(image.get_pixel_mut(x, y), ink, HIGHLIGHT_ALPHA);
                }
            }
        }
        Kind::Spotlight(r) => {
            let (x0, y0, x1, y1) = r.pixels(image.width(), image.height());
            if x0 < x1 && y0 < y1 {
                for (x, y, pixel) in image.enumerate_pixels_mut() {
                    if x < x0 || x >= x1 || y < y0 || y >= y1 {
                        blend(pixel, [0; 3], SPOTLIGHT_DIM);
                    }
                }
            }
        }
        Kind::Redact(r, style, strength) => redact(image, *r, *style, *strength),
        Kind::Text(at, text) => {
            let font_size = shape.font_size();
            let bounds = shape.bounds();
            // Extra mask margin keeps tall CJK/fallback glyphs from clipping at large sizes.
            let pad = (font_size * 0.25).ceil();
            let mask_bounds = Rect {
                x: bounds.x - pad,
                y: bounds.y - pad,
                w: bounds.w + 2. * pad,
                h: bounds.h + 2. * pad,
            };
            let mut mask = Mask::around(image, mask_bounds);
            let color_glyphs = text_mask(&mut mask, *at, text, font_size);
            mask.paint(image, color, 1.);
            for (x0, y0, w, h, bgra) in color_glyphs {
                for gy in 0..h {
                    let py = y0 + gy as i32;
                    if py < 0 || py >= image.height() as i32 {
                        continue;
                    }
                    for gx in 0..w {
                        let px = x0 + gx as i32;
                        if px < 0 || px >= image.width() as i32 {
                            continue;
                        }
                        let off = (gy * w + gx) * 4;
                        let a = bgra[off + 3];
                        if a > 0 {
                            let src = Rgba([bgra[off + 2], bgra[off + 1], bgra[off], a]);
                            over(image.get_pixel_mut(px as u32, py as u32), src, 1.);
                        }
                    }
                }
            }
        }
        Kind::Step(at, number) => {
            let radius = shape.step_radius();
            let mut disc = Mask::around(image, shape.bounds());
            disc.capsule(*at, *at, radius);
            disc.paint(image, color, 1.);
            // The number in white or near-black, whichever reads on the disc.
            let label = number.to_string();
            let font = radius * 1.15;
            let (w, h) = text_size(&label, font);
            let mut digits = Mask::around(image, shape.bounds());
            text_mask(&mut digits, pt(at.x - w / 2., at.y - h / 2.), &label, font);
            let ink = if crate::chrome::marker_on(color) == [0, 0, 0] { [28, 28, 30] } else { [255; 3] };
            digits.paint(image, ink, 1.);
        }
        Kind::Image(r, layer) => {
            let (w, h) = (r.w.round().max(1.) as u32, r.h.round().max(1.) as u32);
            let (x, y) = (r.x.round() as i64, r.y.round() as i64);
            with_layer(layer, (w, h), turns, flip, |pixels| imageops::overlay(image, pixels, x, y));
        }
    }
}

thread_local! {
    /// Image layers scaled and oriented for their boxes, most recently used first. Dragging
    /// anything repaints the image on every move, and rescaling a large picture each time
    /// would make that slow; only resizing a layer needs a new copy.
    static LAYERS: RefCell<Vec<(LayerKey, RgbaImage)>> = const { RefCell::new(Vec::new()) };
}

/// A layer (compared by its shared pixels, which the key keeps alive so the pointer can't be
/// reused), its box size, and the document's orientation.
type LayerKey = (Layer, (u32, u32), u8, bool);
const CACHED_LAYERS: usize = 4;

/// Runs `paint` with `layer` scaled to `size` (oriented pixels) and oriented like the document.
fn with_layer(layer: &Layer, size: (u32, u32), turns: u8, flip: bool, paint: impl FnOnce(&RgbaImage)) {
    let key = (layer.clone(), size, turns, flip);
    LAYERS.with_borrow_mut(|cache| {
        match cache.iter().position(|(cached, _)| *cached == key) {
            Some(i) => cache[..=i].rotate_right(1),
            None => {
                // Scale in source orientation (the box's axes swap on odd turns), then orient.
                let (w, h) = if turns % 2 == 1 { (size.1, size.0) } else { size };
                let source = &*layer.0;
                let scaled = if source.dimensions() == (w, h) {
                    oriented(Cow::Borrowed(source), turns, flip)
                } else {
                    oriented(Cow::Owned(resize_layer(source, w, h)), turns, flip)
                };
                cache.insert(0, (key, scaled));
                cache.truncate(CACHED_LAYERS);
            }
        }
        paint(&cache[0].1);
    });
}

/// `source` (straight RGBA) scaled to `w` x `h`, straight again for `overlay`. The filter mixes
/// neighbouring pixels, which `image` expects in premultiplied form: in straight RGBA the colour
/// of a transparent pixel (often black) would bleed into the visible pixels beside it and darken
/// the picture's edges. Weighting each colour by its alpha first keeps that colour out.
fn resize_layer(source: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let mut premultiplied = source.clone();
    for pixel in premultiplied.pixels_mut() {
        let a = u32::from(pixel[3]);
        for c in &mut pixel.0[..3] {
            *c = ((u32::from(*c) * a + 127) / 255) as u8;
        }
    }
    let mut scaled = imageops::resize(&premultiplied, w, h, imageops::FilterType::Triangle);
    for pixel in scaled.pixels_mut() {
        let a = u32::from(pixel[3]);
        if a > 0 {
            for c in &mut pixel.0[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    scaled
}

/// Arrow head (length, half width) for a stroke width, as in edit.here.
pub fn arrow_head(width: f32) -> (f32, f32) {
    let length = (width * 4.).max(10.);
    (length, length * 0.6)
}

fn arrow(mask: &mut Mask, from: Pt, to: Pt, width: f32) {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let length = dx.hypot(dy);
    if length == 0. {
        return;
    }
    let (head, half) = arrow_head(width);
    let head_length = head.min(length * 0.6);
    let half = half * head_length / head;
    let (cos, sin) = (dx / length, dy / length);
    // The shaft stops inside the head so its round cap doesn't poke through the tip.
    let shaft_end = pt(to.x - cos * head_length * 0.8, to.y - sin * head_length * 0.8);
    mask.capsule(from, shaft_end, width / 2.);
    let base = pt(to.x - cos * head_length, to.y - sin * head_length);
    let corners = [
        to,
        pt(base.x - sin * half, base.y + cos * half),
        pt(base.x + sin * half, base.y - cos * half),
    ];
    mask.fill(|p| in_triangle(p, corners));
    // Rounded tips: edit.here strokes the head at a third of the width.
    let edge = (width / 6.).max(0.5);
    for i in 0..3 {
        mask.capsule(corners[i], corners[(i + 1) % 3], edge);
    }
}

fn in_triangle(p: Pt, [a, b, c]: [Pt; 3]) -> bool {
    let side = |u: Pt, v: Pt| (v.x - u.x) * (p.y - u.y) - (v.y - u.y) * (p.x - u.x);
    let (d1, d2, d3) = (side(a, b), side(b, c), side(c, a));
    !((d1 < 0. || d2 < 0. || d3 < 0.) && (d1 > 0. || d2 > 0. || d3 > 0.))
}

fn clamp_char_boundary(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn line_width_ab(font: &ab_glyph::PxScaleFont<&FontRef<'_>>, line: &str) -> f32 {
    let mut width = 0.;
    let mut previous = None;
    for ch in line.chars() {
        let id = font.glyph_id(ch);
        if let Some(previous) = previous {
            width += font.kern(previous, id);
        }
        width += font.h_advance(id);
        previous = Some(id);
    }
    width
}

fn line_x_for_offset_ab(
    font: &ab_glyph::PxScaleFont<&FontRef<'_>>,
    line: &str,
    offset: usize,
) -> f32 {
    let mut x = 0.;
    let mut previous = None;
    for (idx, ch) in line.char_indices() {
        let id = font.glyph_id(ch);
        if let Some(previous) = previous {
            x += font.kern(previous, id);
        }
        if idx >= offset {
            return x;
        }
        x += font.h_advance(id);
        previous = Some(id);
    }
    x
}

fn line_closest_offset_ab(
    font: &ab_glyph::PxScaleFont<&FontRef<'_>>,
    line: &str,
    target_x: f32,
) -> usize {
    let mut x = 0.;
    let mut previous = None;
    for (idx, ch) in line.char_indices() {
        let id = font.glyph_id(ch);
        if let Some(previous) = previous {
            x += font.kern(previous, id);
        }
        let adv = font.h_advance(id);
        if target_x < x + adv / 2. {
            return idx;
        }
        x += adv;
        previous = Some(id);
    }
    line.len()
}

fn line_width(font: &ab_glyph::PxScaleFont<&FontRef<'_>>, line: &str, font_size: f32) -> f32 {
    if !bundled_covers(line)
        && let Some((system, font_id)) = fallback_text_system()
    {
        return f32::from(system.layout_line(line, gpui::px(font_size), font_id).width);
    }
    line_width_ab(font, line)
}

fn line_x_for_offset(
    font: &ab_glyph::PxScaleFont<&FontRef<'_>>,
    line: &str,
    offset: usize,
    font_size: f32,
) -> f32 {
    let offset = clamp_char_boundary(line, offset);
    if !bundled_covers(line)
        && let Some((system, font_id)) = fallback_text_system()
    {
        let layout = system.layout_line(line, gpui::px(font_size), font_id);
        return f32::from(layout.x_for_index(offset));
    }
    line_x_for_offset_ab(font, line, offset)
}

fn line_closest_offset(
    font: &ab_glyph::PxScaleFont<&FontRef<'_>>,
    line: &str,
    target_x: f32,
    font_size: f32,
) -> usize {
    if !bundled_covers(line)
        && let Some((system, font_id)) = fallback_text_system()
    {
        let layout = system.layout_line(line, gpui::px(font_size), font_id);
        return layout.closest_index_for_x(gpui::px(target_x.max(0.)));
    }
    line_closest_offset_ab(font, line, target_x)
}

/// Width and height of a text block at `font_size`.
pub fn text_size(text: &str, font_size: f32) -> (f32, f32) {
    let font = TEXT_FONT.as_scaled(PxScale::from(font_size));
    let width = text
        .split('\n')
        .map(|line| line_width(&font, line, font_size))
        .fold(0., f32::max);
    let lines = text.split('\n').count() as f32;
    (width, lines * font_size * LINE_HEIGHT)
}

/// `(x, y)` of the top of the line at UTF-8 `byte_offset` inside `text`, relative to the text
/// shape's origin.
pub fn text_offset(text: &str, byte_offset: usize, font_size: f32) -> (f32, f32) {
    let font = TEXT_FONT.as_scaled(PxScale::from(font_size));
    let target = clamp_char_boundary(text, byte_offset);
    let mut line_start = 0;
    for (row, line) in text.split('\n').enumerate() {
        let line_end = line_start + line.len();
        if target <= line_end {
            let x = line_x_for_offset(&font, line, target - line_start, font_size);
            return (x, row as f32 * font_size * LINE_HEIGHT);
        }
        line_start = line_end + 1;
    }
    (0., 0.)
}

/// Line-aligned rectangles covering UTF-8 `range` inside `text`, relative to the text shape's
/// origin. An empty range returns one zero-width rectangle at the caret position.
pub fn text_range_rects(text: &str, range: Range<usize>, font_size: f32) -> Vec<Rect> {
    let line_height = font_size * LINE_HEIGHT;
    let start = clamp_char_boundary(text, range.start);
    let end = clamp_char_boundary(text, range.end).max(start);
    if start == end {
        let (x, y) = text_offset(text, start, font_size);
        return vec![Rect { x, y, w: 0., h: line_height }];
    }
    let font = TEXT_FONT.as_scaled(PxScale::from(font_size));
    let mut rects = Vec::new();
    let mut line_start = 0;
    for (row, line) in text.split('\n').enumerate() {
        let line_end = line_start + line.len();
        if end > line_start && start <= line_end {
            let seg_start = start.saturating_sub(line_start);
            let seg_end = end.min(line_end) - line_start;
            if seg_end > seg_start {
                let x0 = line_x_for_offset(&font, line, seg_start, font_size);
                let x1 = line_x_for_offset(&font, line, seg_end, font_size);
                rects.push(Rect {
                    x: x0,
                    y: row as f32 * line_height,
                    w: (x1 - x0).max(0.),
                    h: line_height,
                });
            }
        }
        line_start = line_end + 1;
    }
    if rects.is_empty() {
        let (x, y) = text_offset(text, start, font_size);
        rects.push(Rect { x, y, w: 0., h: line_height });
    }
    rects
}

/// Closest UTF-8 byte offset inside `text` for point `(x, y)` relative to the text shape's origin.
pub fn text_index_at(text: &str, x: f32, y: f32, font_size: f32) -> usize {
    let font = TEXT_FONT.as_scaled(PxScale::from(font_size));
    let line_height = font_size * LINE_HEIGHT;
    let line_count = text.split('\n').count();
    let target_row = (y / line_height).floor().clamp(0., (line_count - 1) as f32) as usize;
    let mut line_start = 0;
    for (row, line) in text.split('\n').enumerate() {
        if row == target_row {
            return line_start + line_closest_offset(&font, line, x, font_size);
        }
        line_start += line.len() + 1;
    }
    text.len()
}

type ColorGlyph = (i32, i32, usize, usize, Vec<u8>);

fn text_mask(mask: &mut Mask, at: Pt, text: &str, font_size: f32) -> Vec<ColorGlyph> {
    let font = TEXT_FONT.as_scaled(PxScale::from(font_size));
    let line_height = font_size * LINE_HEIGHT;
    // CSS line boxes center the font's ascent+descent in the line height.
    let ab_leading = (line_height - (font.ascent() - font.descent())) / 2.;
    let mut color_glyphs = Vec::new();
    for (row, line) in text.split('\n').enumerate() {
        let line_top = at.y + row as f32 * line_height;
        if !bundled_covers(line)
            && let Some((system, font_id)) = fallback_text_system()
        {
            let layout = system.layout_line(line, gpui::px(font_size), font_id);
            let leading = (line_height - f32::from(layout.ascent) - f32::from(layout.descent)) / 2.;
            let baseline = line_top + leading + f32::from(layout.ascent);
            for run in &layout.runs {
                for glyph in &run.glyphs {
                    let Ok((bounds, size, bytes)) = system.rasterize_glyph_bitmap(
                        run.font_id,
                        glyph.id,
                        gpui::px(font_size),
                        glyph.is_emoji,
                    ) else {
                        continue;
                    };
                    let (w, h) = (size.width.0.max(0) as usize, size.height.0.max(0) as usize);
                    if w == 0 || h == 0 {
                        continue;
                    }
                    let x0 = (at.x + f32::from(glyph.position.x)).floor() as i32 + bounds.origin.x.0;
                    let y0 = (baseline + f32::from(glyph.position.y)).floor() as i32 + bounds.origin.y.0;
                    if bytes.len() == w * h {
                        for gy in 0..h {
                            for gx in 0..w {
                                let coverage = bytes[gy * w + gx] as f32 / 255.;
                                if coverage > 0. {
                                    mask.add(x0 + gx as i32, y0 + gy as i32, coverage);
                                }
                            }
                        }
                    } else if bytes.len() == w * h * 4 {
                        color_glyphs.push((x0, y0, w, h, bytes));
                    }
                }
            }
            continue;
        }
        let baseline = line_top + ab_leading + font.ascent();
        let mut x = at.x;
        let mut previous = None;
        for ch in line.chars() {
            let id = font.glyph_id(ch);
            if let Some(previous) = previous {
                x += font.kern(previous, id);
            }
            let glyph = id.with_scale_and_position(font_size, ab_glyph::point(x, baseline));
            x += font.h_advance(id);
            previous = Some(id);
            if let Some(outline) = TEXT_FONT.outline_glyph(glyph) {
                let bounds = outline.px_bounds();
                outline.draw(|gx, gy, coverage| {
                    mask.add(
                        bounds.min.x as i32 + gx as i32,
                        bounds.min.y as i32 + gy as i32,
                        coverage,
                    );
                });
            }
        }
    }
    color_glyphs
}

/// Redaction cell size, scaled to the image so preview and export match (edit.here's formula).
pub fn redaction_cell(strength: f32, long_edge: f32) -> u32 {
    (long_edge * (0.008 + 0.03 * strength.clamp(0., 1.)))
        .round()
        .max(2.) as u32
}

fn redact(image: &mut RgbaImage, r: Rect, style: RedactStyle, strength: f32) {
    let (x0, y0, x1, y1) = r.pixels(image.width(), image.height());
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let cell = redaction_cell(strength, image.width().max(image.height()) as f32);
    match style {
        RedactStyle::Black => {
            for y in y0..y1 {
                for x in x0..x1 {
                    *image.get_pixel_mut(x, y) = Rgba([0, 0, 0, 255]);
                }
            }
        }
        RedactStyle::Pixelate => {
            // One averaged color per cell, so the detail is gone for good.
            for cy in (y0..y1).step_by(cell as usize) {
                for cx in (x0..x1).step_by(cell as usize) {
                    let (ex, ey) = ((cx + cell).min(x1), (cy + cell).min(y1));
                    let mut sum = [0u64; 4];
                    for y in cy..ey {
                        for x in cx..ex {
                            for (s, v) in sum.iter_mut().zip(image.get_pixel(x, y).0) {
                                *s += u64::from(v);
                            }
                        }
                    }
                    let count = u64::from((ex - cx) * (ey - cy));
                    let average = Rgba(sum.map(|s| (s / count) as u8));
                    for y in cy..ey {
                        for x in cx..ex {
                            *image.get_pixel_mut(x, y) = average;
                        }
                    }
                }
            }
        }
        RedactStyle::Blur => {
            // Downsample to one sample per cell, scale back up and soften: like edit.here, the
            // downsample discards detail before the blur makes it look smooth.
            let (w, h) = (x1 - x0, y1 - y0);
            let region = imageops::crop_imm(image, x0, y0, w, h).to_image();
            let small = imageops::resize(
                &region,
                w.div_ceil(cell),
                h.div_ceil(cell),
                imageops::FilterType::Triangle,
            );
            let large = imageops::resize(&small, w, h, imageops::FilterType::Triangle);
            let soft = imageops::fast_blur(&large, (cell as f32 / 2.).max(1.));
            imageops::replace(image, &soft, x0.into(), y0.into());
        }
    }
}

/// Coverage of a rounded rect at a pixel center, antialiased over one pixel at the corners.
fn rounded_coverage(r: Rect, radius: f32, x: f32, y: f32) -> f32 {
    if !r.contains(pt(x, y), 0.) {
        return 0.;
    }
    if radius == 0. {
        return 1.;
    }
    let cx = x.clamp(r.x + radius, r.right() - radius);
    let cy = y.clamp(r.y + radius, r.bottom() - radius);
    let distance = (x - cx).hypot(y - cy);
    (radius - distance + 0.5).clamp(0., 1.)
}

/// Source-over with straight alpha; `coverage` scales the source alpha.
fn over(dst: &mut Rgba<u8>, src: Rgba<u8>, coverage: f32) {
    let sa = src.0[3] as f32 / 255. * coverage;
    let da = dst.0[3] as f32 / 255.;
    let out_a = sa + da * (1. - sa);
    if out_a <= 0. {
        *dst = Rgba([0; 4]);
        return;
    }
    for i in 0..3 {
        let s = src.0[i] as f32;
        let d = dst.0[i] as f32;
        dst.0[i] = ((s * sa + d * da * (1. - sa)) / out_a).round() as u8;
    }
    dst.0[3] = (out_a * 255.).round() as u8;
}

/// Mixes `color` into an opaque-looking pixel, keeping its alpha.
fn blend(pixel: &mut Rgba<u8>, color: [u8; 3], alpha: f32) {
    for (channel, overlay) in pixel.0[..3].iter_mut().zip(color) {
        *channel = (*channel as f32 * (1. - alpha) + overlay as f32 * alpha).round() as u8;
    }
}

/// Antialiased coverage over a pixel box. Strokes add with `max`, so overlapping segments of
/// one shape never double their edges, and the shape blends once.
struct Mask {
    x0: i32,
    y0: i32,
    width: i32,
    height: i32,
    data: Vec<f32>,
}

impl Mask {
    fn around(image: &RgbaImage, bounds: Rect) -> Mask {
        let x0 = (bounds.x.floor() as i32 - 2).clamp(0, image.width() as i32);
        let y0 = (bounds.y.floor() as i32 - 2).clamp(0, image.height() as i32);
        let x1 = (bounds.right().ceil() as i32 + 2).clamp(0, image.width() as i32);
        let y1 = (bounds.bottom().ceil() as i32 + 2).clamp(0, image.height() as i32);
        let (width, height) = (x1 - x0, y1 - y0);
        Mask {
            x0,
            y0,
            width,
            height,
            data: vec![0.; (width.max(0) * height.max(0)) as usize],
        }
    }

    fn add(&mut self, x: i32, y: i32, coverage: f32) {
        let (lx, ly) = (x - self.x0, y - self.y0);
        if lx >= 0 && ly >= 0 && lx < self.width && ly < self.height {
            let cell = &mut self.data[(ly * self.width + lx) as usize];
            *cell = cell.max(coverage.min(1.));
        }
    }

    /// A round-capped segment of radius `r`.
    fn capsule(&mut self, a: Pt, b: Pt, r: f32) {
        let pad = r.ceil() as i32 + 1;
        let (xa, xb) = (a.x.min(b.x).floor() as i32 - pad, a.x.max(b.x).ceil() as i32 + pad);
        let (ya, yb) = (a.y.min(b.y).floor() as i32 - pad, a.y.max(b.y).ceil() as i32 + pad);
        for y in ya.max(self.y0)..yb.min(self.y0 + self.height) {
            for x in xa.max(self.x0)..xb.min(self.x0 + self.width) {
                let d = crate::edit::distance(pt(x as f32 + 0.5, y as f32 + 0.5), a, b);
                let coverage = (r + 0.5 - d).clamp(0., 1.);
                if coverage > 0. {
                    self.add(x, y, coverage);
                }
            }
        }
    }

    /// Fills where `inside` holds, sampling 4x4 points per pixel for smooth edges.
    fn fill(&mut self, inside: impl Fn(Pt) -> bool) {
        for ly in 0..self.height {
            for lx in 0..self.width {
                let (x, y) = ((self.x0 + lx) as f32, (self.y0 + ly) as f32);
                let mut hits = 0;
                for sy in 0..4 {
                    for sx in 0..4 {
                        let p = pt(x + (sx as f32 + 0.5) / 4., y + (sy as f32 + 0.5) / 4.);
                        hits += usize::from(inside(p));
                    }
                }
                if hits > 0 {
                    self.add(self.x0 + lx, self.y0 + ly, hits as f32 / 16.);
                }
            }
        }
    }

    fn paint(&self, image: &mut RgbaImage, color: [u8; 3], opacity: f32) {
        let ink = Rgba([color[0], color[1], color[2], 255]);
        for ly in 0..self.height {
            for lx in 0..self.width {
                let coverage = self.data[(ly * self.width + lx) as usize];
                if coverage > 0. {
                    let pixel = image.get_pixel_mut((self.x0 + lx) as u32, (self.y0 + ly) as u32);
                    over(pixel, ink, coverage * opacity);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::Background;
    use crate::edit::{Editor, Frame};

    fn solid(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba([200, 200, 200, 255]))
    }

    #[test]
    fn crop_and_rotation_set_output_size() {
        let mut editor = Editor::new(solid(40, 20));
        editor.edit().rotate((40., 20.));
        editor.commit();
        assert_eq!(editor.render(false).dimensions(), (20, 40));
        editor.edit().crop = Some(Rect { x: 2., y: 3., w: 10., h: 5. });
        editor.commit();
        assert_eq!(editor.render(false).dimensions(), (10, 5));
        assert_eq!(editor.render(true).dimensions(), (20, 40));
    }

    #[test]
    fn crop_at_bottom_right_keeps_the_last_pixel() {
        let mut source = solid(40, 20);
        source.put_pixel(39, 19, Rgba([12, 34, 56, 255]));
        let mut editor = Editor::new(source);
        editor.set_crop(Rect::spanning(pt(40., 20.), pt(40., 20.)));
        editor.commit();
        let out = editor.render(false);
        assert_eq!(out.dimensions(), (1, 1));
        assert_eq!(*out.get_pixel(0, 0), Rgba([12, 34, 56, 255]));
    }

    #[test]
    fn frame_adds_padding_and_keeps_transparent_corners() {
        let mut editor = Editor::new(solid(100, 60));
        editor.edit().frame = Frame {
            enabled: true,
            background: Background::None,
            padding: 10.,
            radius: 8.,
            shadow: false,
        };
        editor.commit();
        let out = editor.render(false);
        assert_eq!(out.dimensions(), (120, 80));
        assert_eq!(out.get_pixel(0, 0).0[3], 0);
        assert_eq!(out.get_pixel(10, 10).0[3], 0, "rounded corner is clear");
        assert_eq!(*out.get_pixel(60, 40), Rgba([200, 200, 200, 255]));
    }

    #[test]
    fn square_frame_keeps_the_source_opaque() {
        let mut editor = Editor::new(solid(10, 6));
        editor.edit().frame = Frame {
            enabled: true,
            background: Background::None,
            padding: 2.,
            radius: 0.,
            shadow: false,
        };
        let out = editor.render(false);
        assert_eq!(*out.get_pixel(1, 2), Rgba([0; 4]));
        assert_eq!(*out.get_pixel(2, 2), Rgba([200, 200, 200, 255]));
        assert_eq!(*out.get_pixel(6, 4), Rgba([200, 200, 200, 255]));
    }

    #[test]
    fn ink_and_highlight_draw_on_transparency() {
        let mut image = RgbaImage::new(20, 20);
        let color = [230, 40, 20];
        draw(
            &mut image,
            &Shape { kind: Kind::Pen(vec![pt(4.5, 4.5)]), color, size: 4. },
            0,
            false,
        );
        draw(
            &mut image,
            &Shape {
                kind: Kind::Highlight(Rect::spanning(pt(10., 10.), pt(15., 15.))),
                color,
                size: 4.,
            },
            0,
            false,
        );
        assert_eq!(*image.get_pixel(4, 4), Rgba([230, 40, 20, 255]));
        assert_eq!(*image.get_pixel(6, 4), Rgba([230, 40, 20, 128]));
        assert_eq!(*image.get_pixel(12, 12), Rgba([230, 40, 20, 63]));
        assert_eq!(*image.get_pixel(0, 0), Rgba([0; 4]));
    }

    #[test]
    fn black_redaction_covers_its_box_only() {
        let mut image = solid(20, 20);
        draw(
            &mut image,
            &Shape {
                kind: Kind::Redact(Rect { x: 5., y: 5., w: 5., h: 5. }, RedactStyle::Black, 0.5),
                color: [0; 3],
                size: 4.,
            },
            0,
            false,
        );
        assert_eq!(*image.get_pixel(7, 7), Rgba([0, 0, 0, 255]));
        assert_eq!(*image.get_pixel(4, 7), Rgba([200, 200, 200, 255]));
    }

    #[test]
    fn text_has_ink_and_size() {
        let (w, h) = text_size("Hi\nthere", 20.);
        assert!(w > 30. && (h - 50.).abs() < 0.01);
        let mut image = solid(120, 80);
        draw(
            &mut image,
            &Shape {
                kind: Kind::Text(pt(4., 4.), "Hi".into()),
                color: [255, 0, 0],
                size: 4.,
            },
            0,
            false,
        );
        assert!(image.pixels().any(|p| p.0[0] == 255 && p.0[1] < 50));
    }

    #[test]
    fn unoriented_undoes_every_orientation() {
        let mut image = RgbaImage::new(3, 2);
        for (i, pixel) in image.pixels_mut().enumerate() {
            *pixel = Rgba([i as u8, 0, 0, 255]);
        }
        for turns in 0..4 {
            for flip in [false, true] {
                assert_eq!(oriented(Cow::Owned(unoriented(&image, turns, flip)), turns, flip), image, "turns {turns} flip {flip}");
            }
        }
    }

    #[test]
    fn scaled_layers_keep_their_edge_colour() {
        // Opaque red beside transparent black: scaling blends the two into half-transparent
        // edge pixels, which must stay red rather than darken towards the black.
        let mut layer = RgbaImage::new(2, 1);
        layer.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        let scaled = resize_layer(&layer, 8, 4);
        let edges: Vec<_> = scaled.pixels().filter(|p| p[3] > 0 && p[3] < 255).collect();
        assert!(!edges.is_empty(), "the edge blends: {scaled:?}");
        for pixel in edges {
            assert_eq!(pixel.0[..3], [255, 0, 0], "edge pixel {pixel:?}");
        }
    }

    #[test]
    fn skipping_the_covered_backdrop_changes_nothing() {
        let mut editor = Editor::new(solid(300, 200));
        editor.edit().frame = Frame {
            enabled: true,
            background: Background::Preset(2),
            padding: 128.,
            radius: 24.,
            shadow: true,
        };
        editor.commit();
        let framed = editor.render(false);
        let doc = editor.doc();
        let full = frame::backdrop(556, 456, 128, 24., doc.frame, None);
        assert_eq!(framed, frame::paste(&full, &solid(300, 200), 128, 24.));
    }

    #[test]
    fn save_new_creates_missing_folder_and_avoids_overwriting_across_formats() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("enquadre-savenew-{}-{nonce}", std::process::id()));
        let folder = root.join("nested").join("Enquadre");
        let first = RgbaImage::from_pixel(2, 2, Rgba([10, 20, 30, 255]));
        let second = RgbaImage::from_pixel(2, 2, Rgba([40, 50, 60, 255]));

        for format in Format::ALL {
            let p1 = save_new(&first, &folder, "shot", format, 92).unwrap();
            let p2 = save_new(&second, &folder, "shot", format, 92).unwrap();
            assert_eq!(p1, folder.join(format!("shot.{}", format.extension())));
            assert_eq!(p2, folder.join(format!("shot (2).{}", format.extension())));
            let loaded1 = image::open(&p1).unwrap().to_rgba8();
            let loaded2 = image::open(&p2).unwrap().to_rgba8();
            assert_eq!(loaded1.dimensions(), (2, 2));
            assert_eq!(loaded2.dimensions(), (2, 2));
            if format != Format::Jpeg {
                assert_eq!(loaded1, first);
                assert_eq!(loaded2, second);
            }
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn bundled_covers_distinguishes_latin_and_cjk() {
        assert!(bundled_covers("Hello, world! 123"));
        assert!(!bundled_covers("日本語"));
        assert!(!bundled_covers("Hello 日本語"));
        assert!(!bundled_covers("ひらがな"));
        assert!(!bundled_covers("カタカナ"));
    }

    #[test]
    fn text_geometry_handles_multiline_offsets_and_ranges() {
        let text = "Hello\nWorld";
        let font_size = 24.;
        let (x0, y0) = text_offset(text, 0, font_size);
        let (x1, y1) = text_offset(text, 5, font_size);
        let (x2, y2) = text_offset(text, 6, font_size);
        assert_eq!((x0, y0), (0., 0.));
        assert!(x1 > 0. && y1 == 0.);
        assert_eq!(x2, 0.);
        assert!((y2 - font_size * LINE_HEIGHT).abs() < 0.01);

        let empty = text_range_rects(text, 2..2, font_size);
        assert_eq!(empty.len(), 1);
        assert_eq!(empty[0].w, 0.);

        let span = text_range_rects(text, 2..9, font_size);
        assert_eq!(span.len(), 2);
        assert!(span[0].w > 0. && span[1].w > 0.);

        assert_eq!(text_index_at(text, 0., 0., font_size), 0);
        assert_eq!(text_index_at(text, 1000., 0., font_size), 5);
        assert_eq!(text_index_at(text, 0., font_size * LINE_HEIGHT + 1., font_size), 6);
        assert_eq!(text_index_at(text, 1000., font_size * LINE_HEIGHT + 1., font_size), text.len());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn cjk_text_shapes_and_renders_via_os_fallback() {
        gpui::Application::headless().run(|cx| {
            set_text_system(cx.text_system().clone());

            let text = "Hello 日本語\nテスト";
            let font_size = 32.;
            let (w, h) = text_size(text, font_size);
            assert!(w > 0. && h > font_size * LINE_HEIGHT);

            let (x_before, y0) = text_offset(text, "Hello ".len(), font_size);
            let (x_after, y1) = text_offset(text, "Hello 日本".len(), font_size);
            assert_eq!(y0, 0.);
            assert_eq!(y1, 0.);
            assert!(x_after > x_before, "expected CJK advance ({x_after} > {x_before})");

            let rects = text_range_rects(text, "Hello ".len()..text.len(), font_size);
            assert_eq!(rects.len(), 2);
            assert!(rects[0].w > 0. && rects[1].w > 0.);

            // Clicking in the left half of the final CJK glyph must place the caret before it.
            let pair = "日本";
            let (first_end, _) = text_offset(pair, "日".len(), font_size);
            let (full_width, _) = text_size(pair, font_size);
            let last_glyph_w = full_width - first_end;
            assert!(last_glyph_w > 0.);
            assert_eq!(
                text_index_at(pair, first_end + last_glyph_w * 0.25, 0., font_size),
                "日".len()
            );
            assert_eq!(
                text_index_at(pair, first_end + last_glyph_w * 0.75, 0., font_size),
                pair.len()
            );

            let mut image = RgbaImage::from_pixel(320, 120, Rgba([255, 255, 255, 255]));
            let shape = Shape {
                kind: Kind::Text(pt(16., 16.), "日本語テスト".into()),
                color: [220, 30, 30],
                size: 8.,
            };
            draw(&mut image, &shape, 0, false);

            let has_cjk_glyph = fallback_text_system().is_some_and(|(sys, fid)| {
                let layout = sys.layout_line("日本語", gpui::px(font_size), fid);
                layout.runs.iter().any(|run| {
                    run.glyphs.iter().any(|g| {
                        sys.rasterize_glyph_bitmap(
                            run.font_id,
                            g.id,
                            gpui::px(font_size),
                            g.is_emoji,
                        )
                        .is_ok()
                    })
                })
            });
            if has_cjk_glyph {
                let inked = image
                    .pixels()
                    .filter(|p| p.0[0] != 255 || p.0[1] != 255 || p.0[2] != 255)
                    .count();
                assert!(inked > 50, "expected Japanese glyphs to rasterize ink pixels, got {inked}");
            }

            // Linux's calloop event loop starts after on_finish_launching, so schedule quit on
            // the foreground executor so it fires on the first loop tick.
            cx.spawn(async |cx| {
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }
}

