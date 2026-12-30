// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Dropping draws that cannot touch a region before they reach a renderer.

use kurbo::{Affine, Rect, Shape as _};

use super::bounds::{
    GlyphRunShape, axis_aligned, blur_pad, glyph_run_bounds, is_source_over, raster_outset,
    stroke_pad,
};
use crate::imaging::record::{Command, Glyph, Scene};
use crate::imaging::{
    BlurredRoundedRect, ClipRef, Composite, ContextRef, FillRef, GeometryRef, GlyphRunRef,
    GroupRef, PaintSink, StrokeRef,
};

/// Forwards commands to another sink, skipping draws that cannot touch a region.
///
/// A host repainting only [damaged](crate::app::Damage) rectangles clips the frame to each
/// one; renderers still flatten and tile draws outside a clip before discarding them, so
/// replaying the frame through this sink first saves that work. The draws it keeps use the same
/// conservative bounds as damage tracking.
///
/// Draws inside groups whose result can spread beyond their content (filters, or blend modes
/// other than source-over) are always forwarded, as are draws with such blend modes. Clips,
/// groups and context annotations are always forwarded, so the command structure is unchanged.
///
/// Before clipping a recording, check [whether it needs an unclipped raster](Self::requires_unclipped_raster).
/// A streaming sink cannot look ahead to keep the source of a later backdrop filter.
pub struct CullingSink<'a> {
    inner: &'a mut dyn PaintSink,
    region: Rect,
    /// For each open group, whether it spreads.
    groups: Vec<bool>,
    spreading: usize,
    glyphs: Vec<Glyph>,
}

impl std::fmt::Debug for CullingSink<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CullingSink")
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

impl<'a> CullingSink<'a> {
    /// Forwards to `inner` the commands that can touch `region`, in the sink's coordinates.
    /// Use device coordinates for a one-device-pixel antialiasing margin.
    pub fn new(inner: &'a mut dyn PaintSink, region: Rect) -> Self {
        Self {
            inner,
            region,
            groups: Vec::new(),
            spreading: 0,
            glyphs: Vec::new(),
        }
    }

    /// Whether the host should replay the entire scene without an extra damage clip.
    ///
    /// A backdrop can read earlier draws outside the region. A render clip can also
    /// change how a backend composites filtered groups or replaces the destination.
    pub fn requires_unclipped_raster(scene: &Scene) -> bool {
        if scene.commands().len() == scene.draws().len() {
            return false;
        }
        scene.commands().iter().any(|command| {
            let Command::PushGroup(id) = *command else {
                return false;
            };
            let group = scene.group(id);
            !group.filters.is_empty()
                || !group.backdrop_filters.is_empty()
                || !is_source_over(group.composite)
        })
    }

    fn keep(
        &self,
        composite: Composite,
        transform: Affine,
        bounds: impl FnOnce() -> Option<Rect>,
    ) -> bool {
        if self.spreading > 0 || !is_source_over(composite) {
            return true;
        }
        bounds().is_none_or(|bounds| {
            let bounds = if axis_aligned(transform) {
                bounds
            } else {
                raster_outset(bounds, 1.)
            };
            !bounds.is_finite()
                || (bounds.x0 < self.region.x1
                    && bounds.x1 > self.region.x0
                    && bounds.y0 < self.region.y1
                    && bounds.y1 > self.region.y0)
        })
    }
}

fn geometry_bounds(geometry: &GeometryRef<'_>) -> Rect {
    match geometry {
        GeometryRef::Rect(rect) => *rect,
        GeometryRef::RoundedRect(rect) => rect.rect(),
        GeometryRef::Path(path) => path.bounding_box(),
        GeometryRef::OwnedPath(path) => path.bounding_box(),
    }
}

impl PaintSink for CullingSink<'_> {
    fn push_context(&mut self, context: ContextRef<'_>) {
        self.inner.push_context(context);
    }

    fn pop_context(&mut self) {
        self.inner.pop_context();
    }

    fn push_clip(&mut self, clip: ClipRef<'_>) {
        self.inner.push_clip(clip);
    }

    fn pop_clip(&mut self) {
        self.inner.pop_clip();
    }

    fn push_group(&mut self, group: GroupRef<'_>) {
        let spreads = !group.filters.is_empty()
            || !group.backdrop_filters.is_empty()
            || !is_source_over(group.composite);
        self.groups.push(spreads);
        self.spreading += usize::from(spreads);
        self.inner.push_group(group);
    }

    fn pop_group(&mut self) {
        if self.groups.pop() == Some(true) {
            self.spreading -= 1;
        }
        self.inner.pop_group();
    }

    fn fill(&mut self, draw: FillRef<'_>) {
        if self.keep(draw.composite, draw.transform, || {
            Some(
                draw.transform
                    .transform_rect_bbox(geometry_bounds(&draw.shape)),
            )
        }) {
            self.inner.fill(draw);
        }
    }

    fn stroke(&mut self, draw: StrokeRef<'_>) {
        if self.keep(draw.composite, draw.transform, || {
            let pad = stroke_pad(draw.stroke);
            Some(
                draw.transform
                    .transform_rect_bbox(geometry_bounds(&draw.shape).inflate(pad, pad)),
            )
        }) {
            self.inner.stroke(draw);
        }
    }

    fn glyph_run(&mut self, draw: GlyphRunRef<'_>, glyphs: &mut dyn Iterator<Item = Glyph>) {
        // The glyphs are needed both for the bounds and for forwarding.
        let mut buffer = std::mem::take(&mut self.glyphs);
        buffer.clear();
        buffer.extend(glyphs);
        let shape = GlyphRunShape {
            font: draw.font,
            transform: draw.transform,
            glyph_transform: draw.glyph_transform,
            font_size: draw.font_size,
            font_embolden: draw.font_embolden,
            normalized_coords: draw.normalized_coords,
            style: draw.style,
        };
        if self.keep(draw.composite, draw.transform, || {
            glyph_run_bounds(&shape, buffer.iter().copied())
        }) {
            self.inner.glyph_run(draw, &mut buffer.iter().copied());
        }
        self.glyphs = buffer;
    }

    fn blurred_rounded_rect(&mut self, draw: BlurredRoundedRect) {
        if self.keep(draw.composite, draw.transform, || {
            let pad = blur_pad(draw.std_dev);
            Some(
                draw.transform
                    .transform_rect_bbox(draw.rect.inflate(pad, pad)),
            )
        }) {
            self.inner.blurred_rounded_rect(draw);
        }
    }
}

#[cfg(test)]
mod tests {
    use kurbo::{Affine, Rect};
    use peniko::Color;

    use super::CullingSink;
    use crate::imaging::record::{Scene, replay};
    use crate::imaging::{ClipRef, Filter, GroupRef, Painter};

    #[test]
    fn only_draws_touching_the_region_are_kept() {
        let mut culled = Scene::new();
        {
            let mut sink = CullingSink::new(&mut culled, Rect::new(0., 0., 50., 50.));
            let mut painter = Painter::new(&mut sink);
            painter.push_fill_clip(Rect::new(0., 0., 200., 200.));
            painter.fill_rect(Rect::new(10., 10., 20., 20.), Color::BLACK);
            painter.fill_rect(Rect::new(100., 100., 120., 120.), Color::BLACK);
            painter.pop_clip();
        }

        let mut expected = Scene::new();
        {
            let mut painter = Painter::new(&mut expected);
            painter.push_fill_clip(Rect::new(0., 0., 200., 200.));
            painter.fill_rect(Rect::new(10., 10., 20., 20.), Color::BLACK);
            painter.pop_clip();
        }
        assert_eq!(culled, expected);
    }

    #[test]
    fn backdrop_can_read_a_draw_outside_the_region() {
        let mut scene = Scene::new();
        let mut painter = Painter::new(&mut scene);
        let panel = Rect::new(10., 10., 50., 50.);
        painter.fill_rect(Rect::new(50., 20., 60., 40.), Color::BLACK);
        painter.with_group(
            GroupRef::new()
                .with_clip(ClipRef::fill(panel))
                .with_backdrop_filters(&[Filter::blur(8.)]),
            |_| {},
        );
        assert!(CullingSink::requires_unclipped_raster(&scene));
    }

    #[test]
    fn culling_keeps_the_raster_margin_of_a_turned_draw() {
        let mut scene = Scene::new();
        let mut painter = Painter::new(&mut scene);
        painter
            .fill(Rect::new(0., 0., 5., 4.), Color::BLACK)
            .transform(Affine::new([1., 1., -1., 1., 4., 0.]))
            .draw();
        let mut culled = Scene::new();
        let margin = Rect::new(9., 3., 10., 5.);
        assert!(!CullingSink::requires_unclipped_raster(&scene));
        replay(&scene, &mut CullingSink::new(&mut culled, margin));
        assert_eq!(culled, scene);
        let beyond = Rect::new(10., 3., 11., 5.);
        let mut culled = Scene::new();
        replay(&scene, &mut CullingSink::new(&mut culled, beyond));
        assert!(culled.draws().is_empty());
    }
}
