// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Window damage: which parts of the window changed between two painted frames.
//!
//! The paint pass records, for every widget, where its retained scenes land in the window. Each
//! frame it compares that record with the new one and damages:
//!
//! - the old and new rectangles of widgets that moved, resized, changed clip, or were stashed or
//!   unstashed;
//! - the rectangles of draws that changed between a repainted widget's old and new scenes;
//! - the old rectangles of removed widgets, reported as they are removed, and the new rectangles
//!   of added ones;
//! - the old and new subtree rectangles of widgets whose children were reordered.
//!
//! Rectangles are conservative bounds of what was drawn, and of ancestor clips, in window space.
//! Both are rounded outwards to device pixels before they are intersected: where a shape and a clip
//! end inside one pixel, the shape shows in it even if they don't overlap. They cover what widgets
//! actually paint, including paint outside their layout boxes, so widgets do not need accurate
//! paint insets for damage to be correct.
//!
//! Widgets in subwindows are tracked through their window transforms, which include where the
//! subwindow sits, so damage needs no knowledge of how a host composites the layers.

mod bounds;
mod culling;
mod scene_diff;

use kurbo::{Affine, Rect};

use crate::core::WidgetId;
use crate::dpi::PhysicalSize;
use crate::imaging::record::Scene;
use crate::layout::PixelGrid;

pub(crate) use bounds::{axis_aligned, raster_outset};
pub use culling::CullingSink;
pub(crate) use scene_diff::scene_bounds;

/// The region of the window that changed since the previous frame.
///
/// Returned with every [`VisualLayerPlan`](crate::app::VisualLayerPlan). A host that keeps the
/// previous frame's pixels only needs to replace this region. Rendering those pixels may require
/// [the whole scene](CullingSink::requires_unclipped_raster). Repaint everything after discarding
/// or failing to present a frame.
#[derive(Clone, Debug, PartialEq)]
pub enum Damage {
    /// The whole window must be repainted.
    ///
    /// Reported on the first frame, after resizes, scale factor and default property changes,
    /// when subwindows are reordered, while debug painting or the inspector overlay is active,
    /// and when the damaged region covers most of the window.
    Full,
    /// Only these window-space rectangles, in logical pixels, changed.
    ///
    /// The rectangles don't overlap. The list is empty when nothing visible changed.
    Region(Vec<Rect>),
}

impl Damage {
    /// Whether the whole window must be repainted.
    pub fn is_full(&self) -> bool {
        matches!(self, Self::Full)
    }

    /// Whether nothing visible changed.
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Region(rects) if rects.is_empty())
    }

    /// The damaged rectangles, or `None` for full damage.
    pub fn rects(&self) -> Option<&[Rect]> {
        match self {
            Self::Full => None,
            Self::Region(rects) => Some(rects),
        }
    }

    /// The smallest rectangle containing all damage, clipped to `window`.
    ///
    /// Returns `None` when nothing changed.
    pub fn bounds(&self, window: Rect) -> Option<Rect> {
        match self {
            Self::Full => Some(window),
            Self::Region(rects) => rects
                .iter()
                .filter_map(|rect| clip_to(*rect, window))
                .reduce(|a, b| a.union(b)),
        }
    }
}

/// Damage covering more than this fraction of the window is reported as [`Damage::Full`].
const FULL_DAMAGE_FRACTION: f64 = 0.6;

/// At most this many damage rectangles are reported; more are merged.
const MAX_DAMAGE_RECTS: usize = 16;

/// Intersects two rectangles, returning `None` if the result has no area.
pub(crate) fn clip_to(rect: Rect, clip: Rect) -> Option<Rect> {
    let rect = rect.intersect(clip);
    (rect.width() > 0.0 && rect.height() > 0.0).then_some(rect)
}

/// Returns the part of `rect` in `clip`, or else the edge or corner of `clip` that is next to it,
/// which has no area.
///
/// They can still share the device pixels which that edge is in.
pub(crate) fn clamp_to(rect: Rect, clip: Rect) -> Rect {
    Rect::new(
        rect.x0.max(clip.x0).min(clip.x1),
        rect.y0.max(clip.y0).min(clip.y1),
        rect.x1.min(clip.x1).max(clip.x0),
        rect.y1.min(clip.y1).max(clip.y0),
    )
}

/// Returns the device pixels that both rectangles touch, in window space, or `None` if there are
/// none.
fn shared_pixels(a: Rect, b: Rect, scale_factor: f64) -> Option<Rect> {
    let grid = PixelGrid::new(scale_factor);
    let shared = clip_to(grid.pixels_around(a), grid.pixels_around(b))?;
    Some(shared.scale_from_origin(scale_factor.recip()))
}

fn union(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.union(b)),
        (a, None) => a,
        (None, b) => b,
    }
}

// --- MARK: TRACKER

/// The paint slots of a widget, in the order of `scene_cache` entries.
pub(crate) const SLOTS: usize = 3;
/// Index of the slot clipped by the widget's own clip path.
const PAINT_SLOT: usize = 1;

/// What the paint pass recorded about a widget in the previous frame.
///
/// Stored in the widget's state, so a removed widget takes its record with it; removal reports
/// the record's rectangle through [`DamageTracker::removed`].
#[derive(Clone, Debug)]
pub(crate) struct PaintRecord {
    /// Content-box to window transform.
    transform: Affine,
    /// Window-space bounds of ancestor clips; clips pre-paint and post-paint.
    outer_clip: Rect,
    /// The widget's own clip [clamped](clamp_to) to `outer_clip`; clips paint and children.
    inner_clip: Rect,
    /// The widget clip before projection into the window.
    local_clip: Option<Rect>,
    /// Whether the widget's scenes were painted (it was not stashed).
    painted: bool,
    /// Content-box bounds of each slot's scene, `None` when empty.
    bounds: [Option<Effect>; SLOTS],
    /// Window-space rectangle covered by this widget's own content.
    rect: Option<Rect>,
    /// Only widgets with backdrop filters need a second set of bounds.
    backdrop: Option<Box<BackdropBounds>>,
    /// Window-space rectangle covered by this widget and its descendants.
    subtree: Option<Rect>,
    /// Hash of the child id sequence, `None` until the children are first recorded.
    children_hash: Option<u64>,
    /// Child ids in paint order.
    children: Vec<WidgetId>,
}

#[derive(Clone, Debug, Default)]
struct BackdropBounds {
    slots: [Option<Effect>; SLOTS],
    window: Option<Rect>,
}

impl PaintRecord {
    fn slot_bounds(&self, slot: usize) -> SlotBounds {
        SlotBounds {
            output: self.bounds[slot],
            backdrop: self.backdrop.as_ref().and_then(|bounds| bounds.slots[slot]),
        }
    }
}

/// The paint pass's view of a widget in the current frame.
pub(crate) struct PaintGeometry {
    /// Content-box to window transform.
    pub(crate) transform: Affine,
    /// Window-space ancestor clip bounds.
    pub(crate) outer_clip: Rect,
    /// The widget's own clip bounds [clamped](clamp_to) to `outer_clip`.
    pub(crate) inner_clip: Rect,
    /// The widget clip in content-box space.
    pub(crate) local_clip: Option<Rect>,
    /// Whether the widget's scenes are painted.
    pub(crate) painted: bool,
}

impl PaintGeometry {
    fn slot_clip(&self, slot: usize) -> Rect {
        if slot == PAINT_SLOT {
            self.inner_clip
        } else {
            self.outer_clip
        }
    }

    /// The device pixels that content-box `local` bounds painted in `slot` touch, in window space.
    fn window_rect(
        &self,
        slot: usize,
        local: Option<Effect>,
        scale_factor: f64,
        window: Rect,
    ) -> Option<Rect> {
        let Effect::Bounded { rect, rotated } = local? else {
            return Some(window);
        };
        let rect = self.transform.transform_rect_bbox(rect);
        let rect = if rotated || !axis_aligned(self.transform) {
            raster_outset(rect, scale_factor)
        } else {
            rect
        };
        shared_pixels(rect, self.slot_clip(slot), scale_factor)
    }

    /// Whether the widget is where it was, within the same clips.
    fn is_as_recorded(&self, record: &PaintRecord) -> bool {
        record.transform == self.transform
            && record.outer_clip == self.outer_clip
            && record.inner_clip == self.inner_clip
            && record.local_clip == self.local_clip
            && record.painted == self.painted
    }
}

/// Raster output before the widget transform and clip are applied.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Effect {
    Bounded {
        rect: Rect,
        rotated: bool,
    },
    /// The backend can write beyond the scene and widget clips.
    Unbounded,
}

impl Effect {
    fn union(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(Self::Unbounded), _) | (_, Some(Self::Unbounded)) => Some(Self::Unbounded),
            (
                Some(Self::Bounded {
                    rect: a,
                    rotated: ar,
                }),
                Some(Self::Bounded {
                    rect: b,
                    rotated: br,
                }),
            ) => Some(Self::Bounded {
                rect: a.union(b),
                rotated: ar || br,
            }),
            (a, None) | (None, a) => a,
        }
    }
}

/// Output of one scene slot.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SlotBounds {
    output: Option<Effect>,
    backdrop: Option<Effect>,
}

/// How a repainted slot's scene changed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SlotChange {
    bounds: SlotBounds,
    changed: Option<Effect>,
}

/// Damage bookkeeping carried between paint passes.
#[derive(Default)]
pub(crate) struct DamageTracker {
    /// Spare scene that receives a slot's previous contents while it repaints.
    scratch: Scene,
    window: Rect,
    full: bool,
    rects: Vec<Rect>,
    backdrops: Vec<Rect>,
    /// Rectangles of widgets removed since the previous frame.
    removed: Vec<Rect>,
    /// Size and scale factor of the previous frame, `None` before the first frame.
    last_frame: Option<(PhysicalSize<u32>, f64)>,
    last_subwindows: Vec<WidgetId>,
    /// Whether the previous frame was forced to full damage by overlays outside widget scenes.
    last_always_full: bool,
    /// Set when something outside the widget tree changes every widget's appearance.
    force_full: bool,
}

impl std::fmt::Debug for DamageTracker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DamageTracker")
            .field("full", &self.full)
            .field("rects", &self.rects)
            .finish_non_exhaustive()
    }
}

impl DamageTracker {
    /// Reports full damage on the next frame, for changes outside the widget tree that can
    /// change any widget's appearance.
    pub(crate) fn invalidate(&mut self) {
        self.force_full = true;
    }

    /// Starts a frame for a window of the given physical size, scale factor and logical bounds.
    ///
    /// `subwindows` lists the subwindow roots in painter order; reordering them changes what
    /// covers what, so it damages everything. `always_full` forces full damage for this frame
    /// and the next, for overlays that are painted outside widget scenes and must be erased once
    /// they are gone.
    pub(crate) fn begin_frame(
        &mut self,
        size: PhysicalSize<u32>,
        scale_factor: f64,
        window: Rect,
        subwindows: &[WidgetId],
        always_full: bool,
    ) {
        self.window = window;
        self.rects.clear();
        self.backdrops.clear();
        let overlays_were_active = std::mem::replace(&mut self.last_always_full, always_full);
        self.full = std::mem::take(&mut self.force_full)
            || always_full
            || overlays_were_active
            || self.last_frame != Some((size, scale_factor))
            || reordered(&self.last_subwindows, subwindows);
        self.last_frame = Some((size, scale_factor));
        self.last_subwindows.clear();
        self.last_subwindows.extend_from_slice(subwindows);
        for rect in std::mem::take(&mut self.removed) {
            self.add(Some(rect));
        }
    }

    /// Damages the rectangle of a widget removed from the tree.
    pub(crate) fn removed(&mut self, record: Option<&PaintRecord>) {
        if let Some(rect) = record.and_then(|record| record.rect) {
            self.removed.push(rect);
        }
    }

    /// Damages a window-space rectangle.
    fn add(&mut self, rect: Option<Rect>) {
        if self.full {
            return;
        }
        if let Some(rect) = rect.and_then(|rect| clip_to(rect, self.window)) {
            push_rect(&mut self.rects, rect, MAX_DAMAGE_RECTS);
        }
    }

    /// Repaints one scene slot with `paint`, comparing its old and new contents.
    pub(crate) fn repaint_slot(
        &mut self,
        scene: &mut Scene,
        paint: impl FnOnce(&mut Scene),
    ) -> SlotChange {
        // The previous contents move to the scratch scene for comparison; the slot keeps the
        // scratch scene's allocations.
        std::mem::swap(scene, &mut self.scratch);
        scene.clear();
        paint(scene);
        scene_diff::slot_change(&self.scratch, scene)
    }

    /// Records a painted widget and damages whatever changed since its previous record.
    ///
    /// `changes` holds the slots that repainted this frame; `cached` provides scenes for slots
    /// whose bounds are not yet known. Returns the rectangle of the widget's own content and
    /// whether its own clip changed for its descendants.
    pub(crate) fn update_widget(
        &mut self,
        record: &mut Option<Box<PaintRecord>>,
        geometry: &PaintGeometry,
        changes: [Option<SlotChange>; SLOTS],
        cached: impl Fn(usize) -> SlotBounds,
    ) -> (Option<Rect>, bool) {
        let previous = record.as_deref();
        let in_place = previous.filter(|previous| geometry.is_as_recorded(previous));
        if let Some(previous) = in_place
            && changes.iter().all(Option::is_none)
        {
            self.add_backdrop(previous.backdrop.as_ref().and_then(|bounds| bounds.window));
            return (previous.rect, false);
        }

        let scale_factor = self.last_frame.map_or(1., |(_, scale_factor)| scale_factor);
        let clip_changed = previous.is_some_and(|previous| {
            // A tighter descendant clip can keep its bounds even when the two
            // clips share a different fraction of an edge pixel.
            previous.local_clip != geometry.local_clip
                || (geometry.local_clip.is_some() && previous.transform != geometry.transform)
        });
        let window = self.window;
        let window_rect = |slot, effect| geometry.window_rect(slot, effect, scale_factor, window);
        let mut bounds = [SlotBounds::default(); SLOTS];
        for (slot, bound) in bounds.iter_mut().enumerate() {
            *bound = match (changes[slot], previous) {
                (Some(change), _) => change.bounds,
                (None, Some(previous)) => previous.slot_bounds(slot),
                (None, None) => cached(slot),
            };
        }

        let mut rect = None;
        let mut backdrop = None;
        if geometry.painted {
            for (slot, bounds) in bounds.iter().enumerate() {
                rect = union(rect, window_rect(slot, bounds.output));
                backdrop = union(backdrop, window_rect(slot, bounds.backdrop));
            }
        }
        self.add_backdrop(backdrop);
        if in_place.is_none() {
            self.add(previous.and_then(|previous| previous.rect));
            self.add(rect);
        } else if geometry.painted {
            for (slot, change) in changes.iter().enumerate() {
                if let Some(change) = change
                    && change.changed.is_some()
                {
                    self.add(window_rect(slot, change.changed));
                    // An isolated clip can hide a changed draw in the result while a nested
                    // backdrop still reads it from the parent group's intermediate image.
                    self.add(window_rect(slot, change.bounds.backdrop));
                }
            }
        }

        let record = record.get_or_insert_with(|| {
            Box::new(PaintRecord {
                transform: geometry.transform,
                outer_clip: geometry.outer_clip,
                inner_clip: geometry.inner_clip,
                painted: false,
                local_clip: geometry.local_clip,
                bounds: [None; SLOTS],
                rect: None,
                backdrop: None,
                subtree: None,
                children_hash: None,
                children: Vec::new(),
            })
        });
        record.transform = geometry.transform;
        record.outer_clip = geometry.outer_clip;
        record.inner_clip = geometry.inner_clip;
        record.local_clip = geometry.local_clip;
        record.painted = geometry.painted;
        record.bounds = bounds.map(|slot| slot.output);
        record.rect = rect;
        if bounds.iter().any(|slot| slot.backdrop.is_some()) {
            let saved = record.backdrop.get_or_insert_default();
            saved.slots = bounds.map(|slot| slot.backdrop);
            saved.window = backdrop;
        } else {
            record.backdrop = None;
        }
        (rect, clip_changed)
    }

    fn add_backdrop(&mut self, backdrop: Option<Rect>) {
        if let Some(rect) = backdrop
            && !self.full
        {
            push_rect(&mut self.backdrops, rect, MAX_DAMAGE_RECTS);
        }
    }

    /// Records a widget's subtree rectangle and child order after its children painted.
    ///
    /// `children` is only called when the child sequence hash changed.
    pub(crate) fn update_subtree(
        &mut self,
        record: &mut Option<Box<PaintRecord>>,
        subtree: Option<Rect>,
        clip_changed: bool,
        children_hash: u64,
        children: impl FnOnce() -> Vec<WidgetId>,
    ) {
        let Some(record) = record else {
            debug_panic!("update_subtree called before update_widget");
            return;
        };
        let old_subtree = std::mem::replace(&mut record.subtree, subtree);
        if clip_changed {
            self.add(old_subtree);
            self.add(subtree);
        }
        if record.children_hash == Some(children_hash) {
            return;
        }
        let new_children = children();
        let was_reordered = reordered(&record.children, &new_children);
        record.children_hash = Some(children_hash);
        record.children = new_children;
        if was_reordered {
            self.add(old_subtree);
            self.add(subtree);
        }
    }

    /// Ends the frame and returns its damage.
    pub(crate) fn finish_frame(&mut self) -> Damage {
        if self.full {
            return Damage::Full;
        }
        // Backdrops may sample outside their output clip. Slot diffs do not retain draw
        // order, so any damage can feed any backdrop, including in another layer.
        if !self.rects.is_empty() {
            for rect in &self.backdrops {
                if let Some(rect) = clip_to(*rect, self.window) {
                    push_rect(&mut self.rects, rect, MAX_DAMAGE_RECTS);
                }
            }
        }
        let rects = std::mem::take(&mut self.rects);
        let damaged: f64 = rects.iter().map(Rect::area).sum();
        if damaged > self.window.area() * FULL_DAMAGE_FRACTION {
            return Damage::Full;
        }
        Damage::Region(rects)
    }
}

/// Folds a child id into the hash of a widget's child sequence.
pub(crate) fn hash_child(hash: u64, child: WidgetId) -> u64 {
    (hash.rotate_left(5) ^ child.to_raw()).wrapping_mul(0x517c_c1b7_2722_0a95)
}

/// Whether the ids present in both sequences appear in a different relative order.
fn reordered(old: &[WidgetId], new: &[WidgetId]) -> bool {
    if old == new {
        return false;
    }
    let common_old = old.iter().filter(|id| new.contains(id));
    let common_new = new.iter().filter(|id| old.contains(id));
    !common_old.eq(common_new)
}

/// Adds a rectangle to a list of non-overlapping rectangles.
///
/// Rectangles it overlaps are absorbed into it. When the list is full, it is merged with the
/// rectangle whose union with it grows least. Each call is linear in `max`.
fn push_rect(rects: &mut Vec<Rect>, mut rect: Rect, max: usize) {
    loop {
        while let Some(i) = rects
            .iter()
            .position(|other| clip_to(*other, rect).is_some())
        {
            rect = rect.union(rects.swap_remove(i));
        }
        if rects.len() < max {
            rects.push(rect);
            return;
        }
        let growth = |other: &Rect| other.union(rect).area() - other.area();
        let Some(i) =
            (0..rects.len()).min_by(|&a, &b| growth(&rects[a]).total_cmp(&growth(&rects[b])))
        else {
            rects.push(rect);
            return;
        };
        // The union can overlap others, so absorb again.
        rect = rect.union(rects.swap_remove(i));
    }
}

#[cfg(test)]
mod tests {
    use kurbo::Rect;

    use super::{
        Damage, DamageTracker, Effect, PaintGeometry, SLOTS, SlotBounds, clamp_to, push_rect,
        shared_pixels,
    };
    use crate::dpi::PhysicalSize;
    use crate::kurbo::Affine;

    #[test]
    fn idle_widgets_reuse_bounds_without_allocating_backdrop_history() {
        let size = PhysicalSize::new(800, 600);
        let window = Rect::new(0., 0., 800., 600.);
        let geometry = PaintGeometry {
            transform: Affine::IDENTITY,
            outer_clip: window,
            inner_clip: window,
            local_clip: None,
            painted: true,
        };
        let mut tracker = DamageTracker::default();
        let mut records = vec![None; 4_000];
        let rect = Rect::new(10., 12., 90., 32.);
        tracker.begin_frame(size, 1., window, &[], false);
        for record in &mut records {
            tracker.update_widget(record, &geometry, [None; SLOTS], |_| SlotBounds {
                output: Some(Effect::Bounded {
                    rect,
                    rotated: false,
                }),
                backdrop: None,
            });
        }
        assert!(tracker.finish_frame().is_full());

        tracker.begin_frame(size, 1., window, &[], false);
        for record in &mut records {
            let (output, changed) = tracker.update_widget(record, &geometry, [None; SLOTS], |_| {
                panic!("an idle widget revisited its scene")
            });
            assert_eq!(output, Some(rect));
            assert!(!changed);
            let saved = record.as_deref().unwrap();
            assert!(saved.backdrop.is_none());
            assert!(size_of_val(saved) <= 408);
        }
        assert!(tracker.finish_frame().is_empty());
    }

    #[test]
    fn rects_merge_when_overlapping_or_too_many() {
        let mut rects = Vec::new();
        push_rect(&mut rects, Rect::new(0., 0., 10., 10.), 3);
        push_rect(&mut rects, Rect::new(5., 5., 15., 15.), 3);
        assert_eq!(rects, [Rect::new(0., 0., 15., 15.)]);
        for x in [100., 200., 300.] {
            push_rect(&mut rects, Rect::new(x, 0., x + 10., 10.), 3);
        }
        assert_eq!(rects.len(), 3);
        let total = rects.iter().fold(Rect::ZERO, |a, b| a.union(*b));
        assert_eq!(total, Rect::new(0., 0., 310., 15.));
    }

    #[test]
    fn a_pixel_is_shared_by_what_ends_inside_it() {
        let left = Rect::new(0., 0., 26.5, 10.);
        let from = |x| Rect::new(x, 0., 60., 10.);
        // At 150%, 26.5 is in the middle of the pixel from 39 to 40.
        let pixel = Rect::new(26., 0., 40. / 1.5, 10.);
        for x in [26.4, 26.5, 26.6] {
            let shared = shared_pixels(left, from(x), 1.5).unwrap();
            assert!((shared.x0 - pixel.x0).abs() < 1e-9, "{shared:?}");
            assert!((shared.x1 - pixel.x1).abs() < 1e-9, "{shared:?}");
        }
        assert_eq!(shared_pixels(left, from(27.), 1.5), None);
        let line = |x| Rect::new(x, 0., x, 10.);
        assert_eq!(
            shared_pixels(line(0.5), left, 1.),
            Some(Rect::new(0., 0., 1., 10.))
        );
        assert_eq!(shared_pixels(line(1.), left, 1.), None);
        // The end of the 43rd pixel at 107%, a bit further by how it is computed.
        let edge = 43. / 1.07 + 1e-12;
        assert_eq!(
            shared_pixels(from(edge), Rect::new(0., 0., edge, 10.), 1.07),
            None
        );
        // They meet between two pixels.
        assert_eq!(
            shared_pixels(from(30.), Rect::new(0., 0., 30., 10.), 1.5),
            None
        );
    }

    #[test]
    fn what_doesnt_meet_a_clip_is_kept_as_its_nearest_edge() {
        let clip = Rect::new(10., 10., 20., 20.);
        let square = |x, y| Rect::new(x, y, x + 5., y + 5.);
        let clamped = |x, y| clamp_to(square(x, y), clip);
        assert_eq!(clamped(18., 12.), Rect::new(18., 12., 20., 17.));
        assert_eq!(clamped(0., 12.), Rect::new(10., 12., 10., 17.));
        assert_eq!(clamped(500., 12.), Rect::new(20., 12., 20., 17.));
        assert_eq!(clamped(12., 0.), Rect::new(12., 10., 17., 10.));
        assert_eq!(clamped(500., 500.), Rect::new(20., 20., 20., 20.));
    }

    #[test]
    fn damage_bounds_clip_to_the_window() {
        let window = Rect::new(0., 0., 100., 100.);
        assert_eq!(Damage::Full.bounds(window), Some(window));
        assert_eq!(Damage::Region(vec![]).bounds(window), None);
        let damage = Damage::Region(vec![
            Rect::new(90., 90., 120., 120.),
            Rect::new(0., 0., 5., 5.),
        ]);
        assert_eq!(damage.bounds(window), Some(window));
        assert!(Damage::Region(vec![]).is_empty());
    }
}
