// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Conservative bounds of what a draw can change, shared by the scene diff and culling.
//!
//! Each bound must contain every pixel the draw can touch. Overestimating costs repainting;
//! underestimating leaves stale pixels.

use kurbo::{Affine, Join, Rect, Stroke, Vec2};
use peniko::Compose;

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
    pub(super) transform: Affine,
    pub(super) glyph_transform: Option<Affine>,
    pub(super) font_size: f32,
    pub(super) font_embolden: Vec2,
    pub(super) style: GlyphStyle<&'a Stroke>,
}

/// Conservative bounds of a glyph run, `None` if it has no glyphs.
///
/// Glyph outlines are not available here, so each glyph is assumed to fit in a box reaching two
/// ems above its origin, one below, one to the left and three to the right, which covers wide
/// ligatures and stacked diacritics in common fonts.
pub(super) fn glyph_run_bounds(
    run: &GlyphRunShape<'_>,
    glyphs: impl IntoIterator<Item = Glyph>,
) -> Option<Rect> {
    let origins = glyphs
        .into_iter()
        .map(|glyph| {
            let origin = (f64::from(glyph.x), f64::from(glyph.y));
            Rect::from_points(origin, origin)
        })
        .reduce(|a, b| a.union(b))?;
    let em = f64::from(run.font_size).abs().max(1.0);
    let mut glyph_box = Rect::new(-em, -2.0 * em, 3.0 * em, em);
    if let Some(transform) = run.glyph_transform {
        glyph_box = transform.transform_rect_bbox(glyph_box);
    }
    let embolden = run.font_embolden.x.abs().max(run.font_embolden.y.abs());
    let stroke = match run.style {
        GlyphStyle::Fill => 0.0,
        GlyphStyle::Stroke(stroke) => stroke_pad(stroke),
    };
    let pad = embolden + stroke;
    let local = Rect::new(
        origins.x0 + glyph_box.x0 - pad,
        origins.y0 + glyph_box.y0 - pad,
        origins.x1 + glyph_box.x1 + pad,
        origins.y1 + glyph_box.y1 + pad,
    );
    Some(run.transform.transform_rect_bbox(local))
}
