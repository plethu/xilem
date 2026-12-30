// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Conservative bounds of what a draw can change, shared by the scene diff and culling.
//!
//! Each bound must contain every pixel the draw can touch. Overestimating costs repainting;
//! underestimating leaves stale pixels.

use kurbo::{Affine, Join, Rect, Stroke, Vec2};
use peniko::{Compose, FontData};
use skrifa::instance::{LocationRef, NormalizedCoord, Size};
use skrifa::outline::{DrawSettings, OutlineGlyphCollection};
use skrifa::raw::TableProvider as _;
use skrifa::raw::model::pen::ControlBoundsPen;
use skrifa::raw::tables::glyf::Glyf;
use skrifa::raw::tables::loca::Loca;
use skrifa::{FontRef, GlyphId, MetadataProvider as _};

use crate::imaging::record::Glyph;
use crate::imaging::{Composite, GlyphStyle};

/// Bounds used for content whose extent cannot be determined, such as filtered groups.
///
/// It is finite so that it survives affine transforms, and is always clipped to the window.
pub(super) const UNBOUNDED: Rect = Rect::new(-1.0e9, -1.0e9, 1.0e9, 1.0e9);

/// Whether the transform preserves the axes without exchanging them.
pub(crate) fn axis_aligned(transform: Affine) -> bool {
    let [_, yx, xy, ..] = transform.as_coeffs();
    yx == 0. && xy == 0.
}

/// Vello's antialiasing can reach one pixel past the geometric bounds of a turned edge.
pub(crate) fn raster_outset(rect: Rect, scale_factor: f64) -> Rect {
    let pixel = scale_factor.recip();
    rect.inflate(pixel, pixel)
}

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
    pub(super) normalized_coords: &'a [i16],
    pub(super) style: GlyphStyle<&'a Stroke>,
}

/// Conservative bounds of a glyph run, `None` if it has no glyphs.
pub(super) fn glyph_run_bounds(
    run: &GlyphRunShape<'_>,
    glyphs: impl IntoIterator<Item = Glyph>,
) -> Option<Rect> {
    let boxes = GlyphBoxes::new(run.font, run.font_size, run.normalized_coords);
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
    /// Fits every glyph whose own bounds aren't looked up.
    any: Rect,
    /// Where to look them up, in a font that has glyphs larger than most.
    own: Option<OwnBounds<'a>>,
}

/// Where the bounds of each glyph of a font are found.
enum OwnBounds<'a> {
    /// Beside its outline, for the font's default variation.
    Stored {
        loca: Loca<'a>,
        glyf: Glyf<'a>,
        /// The size of one of the font's units.
        scale: f64,
    },
    /// From the outline itself, for any other variation.
    Outline {
        outlines: OutlineGlyphCollection<'a>,
        size: Size,
        variation: Vec<NormalizedCoord>,
    },
}

impl<'a> GlyphBoxes<'a> {
    /// Without a look at its glyphs, a font is assumed to have none that reach further than two
    /// ems above their origins, one below, one to the left and three to the right, unless it
    /// says that they do. Bitmaps aren't in what it says.
    fn new(font: &'a FontData, font_size: f32, variation: &[i16]) -> Self {
        let em = f64::from(font_size).abs().max(1.0);
        let any = Rect::new(-em, -2.0 * em, 3.0 * em, em);
        let assumed = Self { any, own: None };
        let Ok(font) = FontRef::from_index(font.data.as_ref(), font.index) else {
            return assumed;
        };
        let Ok(head) = font.head() else {
            return assumed;
        };
        // This is for each run, so it doesn't take the font's other metrics.
        let scale = f64::from(font_size) / f64::from(head.units_per_em().max(1));
        let all = [head.x_min(), head.y_min(), head.x_max(), head.y_max()];
        let larger = any.union(stored_rect(all, scale));
        if larger == any {
            return assumed;
        }
        // One glyph can be many times as wide as the others.
        let own = if variation.iter().any(|coord| *coord != 0) {
            OwnBounds::Outline {
                outlines: font.outline_glyphs(),
                size: Size::new(font_size),
                variation: variation
                    .iter()
                    .map(|coord| NormalizedCoord::from_bits(*coord))
                    .collect(),
            }
        } else if let (Ok(loca), Ok(glyf)) = (font.loca(None), font.glyf()) {
            OwnBounds::Stored { loca, glyf, scale }
        } else {
            // PostScript outlines have no bounds beside them.
            return Self {
                any: larger,
                ..assumed
            };
        };
        Self {
            any,
            own: Some(own),
        }
    }

    fn get(&self, glyph: u32) -> Rect {
        let own = self.own.as_ref();
        let own = own.and_then(|own| own.get(GlyphId::new(glyph)));
        own.map_or(self.any, |own| self.any.union(own))
    }
}

impl OwnBounds<'_> {
    /// `None` if the glyph has no outline.
    fn get(&self, glyph: GlyphId) -> Option<Rect> {
        match self {
            Self::Stored { loca, glyf, scale } => {
                let glyph = loca.get_glyf(glyph, glyf).ok()??;
                let bounds = [glyph.x_min(), glyph.y_min(), glyph.x_max(), glyph.y_max()];
                Some(stored_rect(bounds, *scale))
            }
            Self::Outline {
                outlines,
                size,
                variation,
            } => {
                let mut pen = ControlBoundsPen::new();
                let settings = DrawSettings::unhinted(*size, LocationRef::new(variation));
                outlines.get(glyph)?.draw(settings, &mut pen).ok()?;
                let bounds = pen.bounding_box()?;
                let bounds = [bounds.x_min, bounds.y_min, bounds.x_max, bounds.y_max];
                Some(glyph_rect(bounds.map(f64::from)))
            }
        }
    }
}

/// The rectangle of bounds in a font's units, of this size each.
fn stored_rect(bounds: [i16; 4], scale: f64) -> Rect {
    glyph_rect(bounds.map(|along| f64::from(along) * scale))
}

/// The rectangle of a glyph's bounds, whose y-axis points up, and a pixel around it for hinting.
fn glyph_rect([left, bottom, right, top]: [f64; 4]) -> Rect {
    Rect::new(left, -top, right, -bottom)
        .abs()
        .inflate(1.0, 1.0)
}
