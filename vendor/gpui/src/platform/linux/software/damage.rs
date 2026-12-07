use crate::{
    Bounds, MonochromeSprite, Path, PolychromeSprite, Quad, ScaledPixels, Scene, Shadow, Underline,
    point, size,
};

type Rect = Bounds<ScaledPixels>;

#[derive(Default)]
pub(super) struct PreviousScene {
    quads: Vec<Quad>,
    shadows: Vec<Shadow>,
    paths: Vec<Path<ScaledPixels>>,
    underlines: Vec<Underline>,
    monochrome: Vec<MonochromeSprite>,
    polychrome: Vec<PolychromeSprite>,
}

impl PreviousScene {
    /// Bounds the old and new pixels of changed primitives. Repaint all primitives inside
    /// that rectangle, so changes to overlapping translucent elements get composited in order.
    pub(super) fn update(&mut self, scene: &Scene) -> Option<Rect> {
        let mut dirty = None;
        compare(&mut dirty, &mut self.quads, &scene.quads, |p| {
            p.bounds.intersect(&p.content_mask.bounds)
        });
        compare(&mut dirty, &mut self.shadows, &scene.shadows, |p| {
            p.bounds
                .dilate(ScaledPixels(3.0 * p.blur_radius.0.max(0.0)))
                .intersect(&p.content_mask.bounds)
        });
        compare(&mut dirty, &mut self.paths, &scene.paths, |p| {
            p.bounds.intersect(&p.content_mask.bounds)
        });
        compare(&mut dirty, &mut self.underlines, &scene.underlines, |p| {
            p.bounds.intersect(&p.content_mask.bounds)
        });
        compare(
            &mut dirty,
            &mut self.polychrome,
            &scene.polychrome_sprites,
            |p| p.bounds.intersect(&p.content_mask.bounds),
        );
        compare(
            &mut dirty,
            &mut self.monochrome,
            &scene.monochrome_sprites,
            transformed,
        );
        dirty
    }
}

fn compare<T: Clone + PartialEq>(
    dirty: &mut Option<Rect>,
    old: &mut Vec<T>,
    new: &[T],
    bounds: impl Fn(&T) -> Rect,
) {
    let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let tail = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    if prefix == old.len() && prefix == new.len() {
        return;
    }
    for primitive in old[prefix..old.len() - tail]
        .iter()
        .chain(&new[prefix..new.len() - tail])
    {
        let bounds = bounds(primitive);
        if !bounds.is_empty() {
            *dirty = Some(dirty.map_or(bounds, |previous| previous.union(&bounds)));
        }
    }
    old.clear();
    old.extend_from_slice(new);
}

fn transformed(sprite: &MonochromeSprite) -> Rect {
    monochrome_bounds(sprite).intersect(&sprite.content_mask.bounds)
}

pub(super) fn monochrome_bounds(sprite: &MonochromeSprite) -> Rect {
    let bounds = sprite.bounds;
    let left = bounds.origin.x.0;
    let top = bounds.origin.y.0;
    let right = left + bounds.size.width.0;
    let bottom = top + bounds.size.height.0;
    let [[a, b], [c, d]] = sprite.transformation.rotation_scale;
    let [dx, dy] = sprite.transformation.translation;
    let mut edges = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for x in [left, right] {
        for y in [top, bottom] {
            let (tx, ty) = (a * x + b * y + dx, c * x + d * y + dy);
            edges = [
                edges[0].min(tx),
                edges[1].min(ty),
                edges[2].max(tx),
                edges[3].max(ty),
            ];
        }
    }
    Bounds::new(
        point(ScaledPixels(edges[0]), ScaledPixels(edges[1])),
        size(
            ScaledPixels(edges[2] - edges[0]),
            ScaledPixels(edges[3] - edges[1]),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32) -> Rect {
        Bounds::new(
            point(ScaledPixels(x), ScaledPixels(0.0)),
            size(ScaledPixels(10.0), ScaledPixels(10.0)),
        )
    }

    #[test]
    fn removed_hover_quad_damages_only_its_pixels() {
        let rects = [rect(0.0), rect(20.0), rect(40.0)];
        let mut old = rects.to_vec();
        let mut dirty = None;
        let new = [rects[0], rects[2]];
        compare(&mut dirty, &mut old, &new, |bounds| *bounds);
        assert_eq!(dirty, Some(rects[1]));
        assert_eq!(old, new);
    }
}
