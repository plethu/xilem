// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! A window's pixels kept between frames and re-rasterised where Masonry reports damage.

use imaging::record::{Scene, ValidateError, replay_transformed};
use imaging::render::{
    ImageBufferFormat, ImageBufferTarget, ImageRenderer, ImageRendererError, RenderSource,
};
use imaging::{PaintSink, Painter};
use masonry_core::app::{CullingSink, Damage};
use masonry_core::kurbo::{Affine, Rect};

/// Physical pixels added around each damaged rectangle, covering antialiasing.
const DAMAGE_MARGIN: u32 = 2;
/// Damaged rectangles rendered separately per frame; more are merged.
const MAX_REGIONS: usize = 4;
/// Region alignment: Vello CPU's wide tile is 256 × 4 pixels. Images and gradients are sampled
/// incrementally along each tile's spans, so a clip edge inside a wide tile shifts their samples
/// by rounding error, which flips nearest-neighbour image samples at fractional scale factors.
const REGION_ALIGN: (u32, u32) = (256, 4);

/// A rectangle of whole physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PixelRect {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl PixelRect {
    const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub(crate) const fn right(self) -> u32 {
        self.x + self.width
    }

    pub(crate) const fn bottom(self) -> u32 {
        self.y + self.height
    }

    const fn area(self) -> u64 {
        self.width as u64 * self.height as u64
    }

    fn union(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }

    fn overlaps(self, other: Self) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    fn to_rect(self) -> Rect {
        Rect::new(
            f64::from(self.x),
            f64::from(self.y),
            f64::from(self.right()),
            f64::from(self.bottom()),
        )
    }
}

/// Converts logical damage rectangles to the physical pixel rectangles to re-rasterise.
///
/// Each rectangle is scaled, grown by `DAMAGE_MARGIN`, snapped outwards to `REGION_ALIGN`
/// (except at the frame's right and bottom edges) and clamped to the frame. Overlapping
/// rectangles are merged, as are the cheapest pairs until at most `MAX_REGIONS` remain.
fn damage_to_regions(
    damage: &[Rect],
    scale_factor: f64,
    (width, height): (u32, u32),
) -> Vec<PixelRect> {
    let bounds = Rect::new(0.0, 0.0, f64::from(width), f64::from(height));
    let margin = f64::from(DAMAGE_MARGIN);
    let (align_x, align_y) = REGION_ALIGN;
    let mut regions: Vec<PixelRect> = Vec::with_capacity(damage.len());
    for rect in damage {
        let scaled = Affine::scale(scale_factor)
            .transform_rect_bbox(*rect)
            .inflate(margin, margin);
        // A non-finite rectangle damages the whole frame.
        let scaled = if scaled.is_finite() { scaled } else { bounds };
        let clamped = scaled.intersect(bounds).expand();
        if !(clamped.width() > 0.0 && clamped.height() > 0.0) {
            continue;
        }
        // Clamped to the frame, whose size fits in u32.
        let to_u32 = |v: f64| v as u32;
        let x0 = to_u32(clamped.x0) / align_x * align_x;
        let y0 = to_u32(clamped.y0) / align_y * align_y;
        let x1 = to_u32(clamped.x1).next_multiple_of(align_x).min(width);
        let y1 = to_u32(clamped.y1).next_multiple_of(align_y).min(height);
        regions.push(PixelRect::new(x0, y0, x1 - x0, y1 - y0));
    }
    merge_regions(&mut regions);
    regions
}

/// Merges overlapping regions, then the pairs whose union wastes least, until at most
/// `MAX_REGIONS` remain.
fn merge_regions(regions: &mut Vec<PixelRect>) {
    loop {
        // Overlapping pairs always merge; otherwise the pair whose union adds least area.
        let mut best: Option<(usize, usize, bool, u64)> = None;
        for i in 0..regions.len() {
            for j in i + 1..regions.len() {
                let (a, b) = (regions[i], regions[j]);
                let overlaps = a.overlaps(b);
                let waste = a.union(b).area().saturating_sub(a.area() + b.area());
                let better = best.is_none_or(|(_, _, best_overlaps, best_waste)| {
                    (overlaps, std::cmp::Reverse(waste))
                        > (best_overlaps, std::cmp::Reverse(best_waste))
                });
                if better {
                    best = Some((i, j, overlaps, waste));
                }
            }
        }
        match best {
            Some((i, j, overlaps, waste))
                if overlaps || waste == 0 || regions.len() > MAX_REGIONS =>
            {
                let merged = regions[i].union(regions[j]);
                regions.swap_remove(j);
                regions[i] = merged;
            }
            _ => return,
        }
    }
}

/// The composed window scene, optionally limited to one region.
struct FrameSource<'a> {
    scene: &'a Scene,
    region: Option<PixelRect>,
}

impl RenderSource for FrameSource<'_> {
    fn validate(&self) -> Result<(), ValidateError> {
        self.scene.validate()
    }

    fn paint_into(&mut self, sink: &mut dyn PaintSink) {
        let Some(region) = self.region else {
            replay_transformed(self.scene, sink, Affine::IDENTITY);
            return;
        };
        let rect = region.to_rect();
        let mut painter = Painter::new(sink);
        painter.push_fill_clip(rect);
        {
            // Draws outside the region would still be flattened and tiled before the clip
            // discards them, so they are skipped here.
            let mut culled = CullingSink::new(painter.sink_mut(), rect.inflate(1.0, 1.0));
            replay_transformed(self.scene, &mut culled, Affine::IDENTITY);
        }
        painter.pop_clip();
    }
}

/// Packs an opaque RGBA8 pixel as `0x00RRGGBB`, the format `softbuffer` presents.
fn pack_xrgb([r, g, b, _]: [u8; 4]) -> u32 {
    (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
}

/// A window's pixels as `0x00RRGGBB`, kept between frames and updated where they changed.
///
/// Pixels outside the damage keep their previous values, so every change since the previous
/// render must be reported; [`invalidate`](Self::invalidate) makes the next render full.
#[derive(Debug, Default)]
pub(crate) struct Framebuffer {
    pixels: Vec<u32>,
    /// Full-frame RGBA8 output of the renderer, reused across renders.
    scratch: Vec<u8>,
    size: (u32, u32),
    valid: bool,
}

impl Framebuffer {
    /// Renders the next render in full.
    pub(crate) fn invalidate(&mut self) {
        self.valid = false;
    }

    /// The pixels, row-major and tightly packed.
    pub(crate) fn pixels(&self) -> &[u32] {
        &self.pixels
    }

    /// Renders the composed window `scene`, in physical pixels, where `damage` says it changed.
    ///
    /// The whole frame is rendered when it has a new size, after an error or
    /// [`invalidate`](Self::invalidate), and when the damage covers most of it, since a region
    /// costs about as much scene work as a full frame. Returns the regions that were updated, or
    /// `None` when the whole frame was.
    pub(crate) fn render(
        &mut self,
        renderer: &mut dyn ImageRenderer,
        scene: &Scene,
        size: (u32, u32),
        scale_factor: f64,
        damage: &Damage,
    ) -> Result<Option<Vec<PixelRect>>, ImageRendererError> {
        let (width, height) = size;
        let regions = match damage.rects() {
            Some(damage) if self.valid && self.size == size => {
                Some(damage_to_regions(damage, scale_factor, size))
            }
            _ => None,
        };
        let frame_area = u64::from(width) * u64::from(height);
        let regions = regions.filter(|regions| {
            regions.iter().map(|region| region.area()).sum::<u64>() * 4 <= frame_area * 3
        });
        // An early return leaves the framebuffer partly stale.
        self.valid = false;
        self.size = size;
        let pixel_count = width as usize * height as usize;
        self.pixels.resize(pixel_count, 0);
        self.scratch.resize(pixel_count * 4, 0);

        match &regions {
            None => {
                self.rasterise(renderer, scene, None)?;
                for (pixel, rgba) in self.pixels.iter_mut().zip(self.scratch.as_chunks::<4>().0) {
                    *pixel = pack_xrgb(*rgba);
                }
            }
            Some(regions) => {
                // A render clip can cut off filter inputs or change how the backend composites
                // a group. Keep the original scene and render it once, then copy just the damage.
                let unclipped =
                    !regions.is_empty() && CullingSink::requires_unclipped_raster(scene);
                if unclipped {
                    self.rasterise(renderer, scene, None)?;
                }
                for region in regions {
                    if !unclipped {
                        self.rasterise(renderer, scene, Some(*region))?;
                    }
                    for row in region.y..region.bottom() {
                        let start = row as usize * width as usize + region.x as usize;
                        let end = start + region.width as usize;
                        let rgba = &self.scratch[start * 4..end * 4];
                        for (pixel, rgba) in self.pixels[start..end]
                            .iter_mut()
                            .zip(rgba.as_chunks::<4>().0)
                        {
                            *pixel = pack_xrgb(*rgba);
                        }
                    }
                }
            }
        }
        self.valid = true;
        Ok(regions)
    }

    /// Renders the whole frame into `scratch`, with only `region` holding content if given.
    fn rasterise(
        &mut self,
        renderer: &mut dyn ImageRenderer,
        scene: &Scene,
        region: Option<PixelRect>,
    ) -> Result<(), ImageRendererError> {
        let (width, height) = self.size;
        renderer.render_source_into(
            &mut FrameSource { scene, region },
            ImageBufferTarget {
                data: &mut self.scratch,
                width,
                height,
                bytes_per_row: width as usize * 4,
                format: ImageBufferFormat::Rgba8Unorm,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use imaging::record::Scene;
    use imaging::render::{
        ImageBufferFormat, ImageBufferTarget, ImageRenderer, ImageRendererError, RenderSource,
    };
    use imaging::{Composite, Filter, GroupRef, Painter};
    use masonry_core::app::Damage;
    use masonry_core::kurbo::Rect;
    use masonry_core::peniko::{Color, Compose};

    use super::{Framebuffer, PixelRect, damage_to_regions};

    #[test]
    fn regions_are_scaled_aligned_and_clamped() {
        let regions = damage_to_regions(&[Rect::new(10., 10., 20., 12.)], 2.0, (600, 400));
        assert_eq!(regions, [PixelRect::new(0, 16, 256, 12)]);
        // At the frame's edge the region stops at the frame.
        let regions = damage_to_regions(&[Rect::new(290., 195., 300., 200.)], 2.0, (600, 400));
        assert_eq!(regions, [PixelRect::new(512, 388, 88, 12)]);
    }

    #[test]
    fn overlapping_and_excess_regions_merge() {
        let damage: Vec<Rect> = (0..8)
            .map(|i| {
                let y = f64::from(i) * 50.;
                Rect::new(0., y, 10., y + 5.)
            })
            .collect();
        let regions = damage_to_regions(&damage, 1.0, (300, 400));
        assert!(regions.len() <= super::MAX_REGIONS, "{regions:?}");
        for (i, a) in regions.iter().enumerate() {
            for b in &regions[i + 1..] {
                assert!(!a.overlaps(*b), "{a:?} overlaps {b:?}");
            }
        }
    }

    #[derive(Default)]
    struct RecordingRenderer {
        replays: Vec<Scene>,
        channel: u8,
    }

    impl ImageRenderer for RecordingRenderer {
        fn supported_image_formats(&self) -> Vec<ImageBufferFormat> {
            vec![ImageBufferFormat::Rgba8Unorm]
        }

        fn render_source_into(
            &mut self,
            source: &mut dyn RenderSource,
            target: ImageBufferTarget<'_>,
        ) -> Result<(), ImageRendererError> {
            let mut scene = Scene::new();
            source.paint_into(&mut scene);
            self.replays.push(scene);
            target.data.fill(self.channel);
            Ok(())
        }
    }

    #[test]
    fn filtered_regions_share_one_unclipped_raster_and_idle_frames_skip_it() {
        let filters = [Filter::blur(8.)];
        for group in [
            GroupRef::new().with_filters(&filters),
            GroupRef::new().with_backdrop_filters(&filters),
            GroupRef::new().with_composite(Composite::new(Compose::Copy.into(), 1.)),
        ] {
            let mut scene = Scene::new();
            let mut painter = Painter::new(&mut scene);
            painter.fill_rect(Rect::new(280., 30., 310., 50.), Color::BLACK);
            painter.with_group(group, |_| {});
            check_unclipped_raster(&scene);
        }
    }

    fn check_unclipped_raster(scene: &Scene) {
        let mut renderer = RecordingRenderer::default();
        let mut framebuffer = Framebuffer::default();
        let size = (600, 80);
        framebuffer
            .render(&mut renderer, scene, size, 1., &Damage::Full)
            .unwrap();
        renderer.channel = 0xff;
        renderer.replays.clear();

        let damage = Damage::Region(vec![
            Rect::new(30., 10., 35., 15.),
            Rect::new(550., 60., 555., 65.),
        ]);
        let updated = framebuffer
            .render(&mut renderer, scene, size, 1., &damage)
            .unwrap();
        assert_eq!(updated.unwrap().len(), 2);
        assert_eq!(renderer.replays.as_slice(), std::slice::from_ref(scene));
        assert_eq!(framebuffer.pixels()[12 * 600 + 32], 0x00ff_ffff);
        assert_eq!(framebuffer.pixels()[62 * 600 + 552], 0x00ff_ffff);
        assert_eq!(framebuffer.pixels()[40 * 600 + 300], 0);

        renderer.replays.clear();
        let updated = framebuffer
            .render(&mut renderer, scene, size, 1., &Damage::Region(Vec::new()))
            .unwrap();
        assert_eq!(updated.as_deref(), Some(&[][..]));
        assert!(renderer.replays.is_empty());
    }
}
