// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Conservative bounds of what a draw can change, shared by the scene diff and culling.
//!
//! Each bound must contain every pixel the draw can touch. Overestimating costs repainting;
//! underestimating leaves stale pixels.

use kurbo::{Affine, Join, Rect, Stroke, Vec2};
use peniko::{Compose, FontData};
use skrifa::instance::{LocationRef, Size};
use skrifa::metrics::{BoundingBox, GlyphMetrics};
use skrifa::raw::TableProvider as _;
use skrifa::{FontRef, GlyphId, MetadataProvider as _};

use crate::imaging::record::Glyph;
use crate::imaging::{Composite, GlyphStyle};

/// Bounds used for content whose extent cannot be determined, such as filtered groups.
///
/// It is finite so that it survives affine transforms, and is always clipped to the window.
pub(super) const UNBOUNDED: Rect = Rect::new(-1.0e9, -1.0e9, 1.0e9, 1.0e9);

/// How far a stroke can extend beyond its path.
pub(super) fn stroke_pad(stroke: &Stroke) -> f64 {
    let join = if stroke.join == Join::Miter {
        stroke.miter_limit.max(1.0)
    } else {
        1.0
    };
    // Square caps reach half the width diagonally; hairlines still cover a pixel.
    (stroke.width.abs() * 0.5 * join.max(std::f64::consts::SQRT_2)).max(1.0)
}

/// How far a gaussian blur with this standard deviation reaches beyond its shape.
pub(super) fn blur_pad(std_dev: f64) -> f64 {
    // The kernel is negligible beyond three standard deviations.
    3.0 * std_dev.abs() + 1.0
}

/// Whether a draw or group only affects the pixels it covers.
pub(super) fn is_source_over(composite: Composite) -> bool {
    composite.blend.compose == Compose::SrcOver
}

/// What a glyph run's bounds depend on, apart from its glyphs.
pub(super) struct GlyphRunShape<'a> {
    pub(super) font: &'a FontData,
    pub(super) transform: Affine,
    pub(super) glyph_transform: Option<Affine>,
    pub(super) font_size: f32,
    pub(super) font_embolden: Vec2,
    pub(super) style: GlyphStyle<&'a Stroke>,
}

/// Conservative bounds of a glyph run, `None` if it has no glyphs.
pub(super) fn glyph_run_bounds(
    run: &GlyphRunShape<'_>,
    glyphs: impl IntoIterator<Item = Glyph>,
) -> Option<Rect> {
    let boxes = GlyphBoxes::new(run.font, run.font_size);
    let embolden = run.font_embolden.x.abs().max(run.font_embolden.y.abs());
    let stroke = match run.style {
        GlyphStyle::Fill => 0.0,
        GlyphStyle::Stroke(stroke) => stroke_pad(stroke),
    };
    let pad = embolden + stroke;
    let local = glyphs
        .into_iter()
        .map(|glyph| {
            let mut glyph_box = boxes.get(glyph.id);
            if let Some(transform) = run.glyph_transform {
                glyph_box = transform.transform_rect_bbox(glyph_box);
            }
            glyph_box + Vec2::new(glyph.x.into(), glyph.y.into())
        })
        .reduce(|a, b| a.union(b))?;
    Some(run.transform.transform_rect_bbox(local.inflate(pad, pad)))
}

/// Conservative boxes around the origins of a font's glyphs.
struct GlyphBoxes<'a> {
    /// Fits every glyph, unless there are `metrics`.
    any: Rect,
    /// Of a font that has larger glyphs, if they are quick to look up.
    metrics: Option<GlyphMetrics<'a>>,
}

impl<'a> GlyphBoxes<'a> {
    /// Without a look at its glyphs, a font is assumed to have none that reach further than two
    /// ems above their origins, one below, one to the left and three to the right, unless it
    /// says that they do. Bitmaps aren't in what it says.
    fn new(font: &'a FontData, font_size: f32) -> Self {
        let em = f64::from(font_size).abs().max(1.0);
        let any = Rect::new(-em, -2.0 * em, 3.0 * em, em);
        let assumed = Self { any, metrics: None };
        let Ok(font) = FontRef::from_index(font.data.as_ref(), font.index) else {
            return assumed;
        };
        let size = Size::new(font_size);
        let Some(all) = font.metrics(size, LocationRef::default()).bounds else {
            return assumed;
        };
        let larger = any.union(glyph_rect(all));
        if larger == any {
            return assumed;
        }
        // One glyph can be many times as wide as the others. Only this kind of outline has its
        // bounds beside it, and variations change those.
        if font.glyf().is_ok() && font.gvar().is_err() {
            let metrics = Some(font.glyph_metrics(size, LocationRef::default()));
            return Self { any, metrics };
        }
        Self {
            any: larger,
            ..assumed
        }
    }

    fn get(&self, glyph: u32) -> Rect {
        let metrics = self.metrics.as_ref();
        let own = metrics.and_then(|metrics| metrics.bounds(GlyphId::new(glyph)));
        own.map_or(self.any, |own| self.any.union(glyph_rect(own)))
    }
}

/// The rectangle of a font's bounds, whose y-axis points up, and a pixel around it for hinting.
fn glyph_rect(bounds: BoundingBox) -> Rect {
    Rect::new(
        bounds.x_min.into(),
        (-bounds.y_max).into(),
        bounds.x_max.into(),
        (-bounds.y_min).into(),
    )
    .inflate(1.0, 1.0)
}
