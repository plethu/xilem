// Copyright 2018 the Xilem Authors and the Druid Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;

use kurbo::{Affine, Insets, Point, Rect, Size, Vec2};
use tracing::Span;

use crate::app::PaintRecord;
use crate::core::{
    ClassSetDiff, ImePurpose, PropertyCache, PropertyStackId, SubwindowId, WidgetId, WidgetOptions,
};
use crate::layout::{MeasurementCache, PixelGrid};

// TODO - Reduce WidgetState size.
// See https://github.com/linebender/xilem/issues/706

/// Generic state for all widgets in the hierarchy.
///
/// This struct contains the metadata that passes need to know about widgets and that
/// widgets don't store themselves.
///
/// All context types include a reference to a `WidgetState`, so widgets can query
/// information about their own state and set invalidation flags.
/// Context types for render passes have a shared `&WidgetState`. Context types for
/// other passes have a `&mut WidgetState`.
///
/// In general, the only way to get a `&mut WidgetState` should be in a pass or as part of a
/// [`WidgetMut`]. Both should reborrow the parent widget state and call
/// [`WidgetState::merge_up`] at the end so that invalidations are always bubbled up.
///
/// # Naming scheme
///
/// Some fields follow a naming scheme:
/// - `request_xxx`: this specific widget has requested the xxx pass to run on it.
/// - `needs_xxx`: this widget or a descendant has requested the xxx pass to run on it.
/// - `is_xxx`: this widget is in the xxx state.
/// - `has_xxx`: this widget or a descendant is in the xxx state.
///
/// # Resetting flags
///
/// Generally, the `needs_foobar` and `request_foobar` flags will be reset to
/// false during the "foobar" pass after calling the "foobar" method.
///
/// In principle this shouldn't be a problem because most passes shouldn't be
/// able to request themselves. The exception is the anim pass: an anim frame can
/// (and usually will) request a new anim frame.
///
/// # Zombie flags
///
/// Masonry's passes should be designed to avoid what we'll call "zombie flags".
///
/// Zombie flags are when a pass "foobar" fails to clear `needs_foobar` flags of some
/// widgets by the time it's complete. Even if the pass works correctly, failing to
/// clear the flags means they'll be propagated up in [`WidgetState::merge_up`] by every
/// other pass, which means the widget tree will keep requesting the same passes over
/// and over. Zombie flags are terrible for performance and power-efficiency.
///
/// For example, in previous versions, stashing widgets could sometimes produce zombie
/// flags, because passes such as paint or layout would not run on stashed widgets, but
/// the `needs_paint` and `needs_layout` flags would still propagate up to the parent.
///
/// To avoid zombie flags, all passes should *always* recurse over all children and *never*
/// exit before recursing. The only short-circuit should be the `if !needs_foobar { return }`
/// block at the beginning of the pass. Flags can be used to skip work in the middle of the
/// pass function, but never to skip the `recurse_on_children` call.
///
/// (The exception is the layout pass, which can't recurse on stashed children.)
///
/// [`WidgetMut`]: crate::core::WidgetMut
#[derive(Clone, Debug)]
pub(crate) struct WidgetState {
    pub(crate) id: WidgetId,
    /// `None` if this widget isn't the root of a subwindow.
    pub(crate) subwindow_id: Option<SubwindowId>,

    // --- LAYOUT ---
    /// Where the parent placed the widget's layout border-box,
    /// in the parent's border-box coordinate space.
    pub(crate) layout_origin: Point,
    /// Where the parent's layout border-box begins in the window.
    ///
    /// This adds up the `layout_origin` of all ancestors. It leaves out what was rounded,
    /// so that it can be rounded once, and transforms and scrolling, which come after that.
    /// Compose keeps it up to date.
    pub(crate) parent_layout_position: Point,
    /// The origin (top-left) of the widget's aligned border-box
    /// in the parent's border-box coordinate space.
    ///
    /// Together with `end_point`, these constitute the widget's aligned border-box.
    pub(crate) origin: Point,
    /// The bottom right of the widget's aligned border-box
    /// in the parent's border-box coordinate space.
    ///
    /// Computed from the widget's `layout_origin` and `layout_border_box_size`, with some
    /// pixel snapping.
    pub(crate) end_point: Point,
    /// The widget's layout border-box size.
    ///
    /// This is the chosen border-box size with min/max constraints applied.
    ///
    /// It is used to:
    /// * Determine layout cache validity.
    /// * Derive the widget's layout content-box size that will be given to `Widget::layout`.
    /// * Compute `end_point` when the widget is aligned to device pixels.
    pub(crate) layout_border_box_size: Size,
    /// The insets for converting between content-box and border-box rects.
    ///
    /// Add these insets to the content-box to get the border-box,
    /// and subtract these insets from the border-box to get the content-box.
    ///
    /// These insets are derived from the widget's border and padding properties.
    pub(crate) border_box_insets: Insets,
    /// The insets for converting between border-box and paint-box rects.
    ///
    /// Add these insets to the border-box to get the paint-box,
    /// and subtract these insets from the paint-box to get the border-box.
    ///
    /// In general, these will be zero; the exception is for things like
    /// drop shadows or overflowing text.
    pub(crate) paint_box_insets: Insets,
    /// An axis aligned bounding rect (AABB in 2D),
    /// containing itself and all its descendents in the window's coordinate space.
    ///
    /// This is the union of clipped effective paint-box rects, i.e. the union of
    /// globally transformed aligned border-box rects with paint insets applied.
    pub(crate) bounding_box: Rect,

    /// The offset of the first baseline relative to the top of the widget's layout border-box.
    ///
    /// In general, this will be `f64::NAN`; the bottom of the widget will be considered
    /// the baseline. Widgets that contain text or controls that expect to be
    /// laid out alongside text can set this as appropriate.
    pub(crate) first_baseline: f64,
    /// The offset of the last baseline relative to the top of the widget's layout border-box.
    ///
    /// In general, this will be `f64::NAN`; the bottom of the widget will be considered
    /// the baseline. Widgets that contain text or controls that expect to be
    /// laid out alongside text can set this as appropriate.
    pub(crate) last_baseline: f64,

    // TODO - Use general Shape
    // Currently Kurbo doesn't really provide a type that lets us
    // efficiently hold an arbitrary shape.
    /// The widget's clip path in the widget's border-box coordinate space.
    ///
    /// This clips the painting of `Widget::paint` and all the painting of children.
    /// It does not clip this widget's `Widget::pre_paint` nor `Widget::post_paint`.
    pub(crate) clip_path: Option<Rect>,
    /// The clip path that `Widget::layout` asked for, which `clip_path` is aligned from.
    pub(crate) layout_clip_path: Option<Rect>,

    /// Local transform used during the mapping of this widget's border-box coordinate space
    /// to the parent's border-box coordinate space.
    ///
    /// This transform is applied before `scroll_translation` and `origin`.
    pub(crate) transform: Affine,
    /// Global transform mapping this widget's border-box coordinate space
    /// to the window's coordinate space.
    ///
    /// Computed from all `transform`, `scroll_translation`, and `origin` values
    /// from this widget all the way up to the window.
    ///
    /// Multiply by this to convert from this widget's border-box coordinate space to the window's,
    /// or use the inverse of this transform to go from window's space to this widget's border-box.
    pub(crate) window_transform: Affine,
    /// Translation applied by scrolling, applied after applying `transform` to this widget.
    pub(crate) scroll_translation: Vec2,
    /// Whether this widget is a [snap area](crate::doc::masonry_concepts#scroll-snapping).
    pub(crate) is_snap_area: bool,
    /// Whether this widget or one of its descendants is a snap area, or has been one.
    pub(crate) holds_snap_area: bool,
    /// How much a scrolling widget can cover of its view, at each end of an axis.
    pub(crate) scroll_padding: Size,
    /// How much of its view the scroll bars of a scrolling widget take, along each axis.
    pub(crate) scroll_bar_space: Size,
    /// The effective compose transform has changed because `transform`, `scroll_translation`, or
    /// `origin` has changed.
    pub(crate) transform_changed: bool,

    // --- INTERACTIONS ---
    /// The `TypeId` of the widget's `Widget::Action` type.
    pub(crate) action_type: TypeId,

    /// Tracks whether widget gets pointer events.
    /// Should be immutable after `WidgetAdded` event.
    pub(crate) accepts_pointer_interaction: bool,
    /// Tracks whether widget gets tooltip events.
    /// Should be immutable after `WidgetAdded` event.
    pub(crate) accepts_tooltips: bool,
    /// Tracks whether children of this widget get pointer events.
    /// Should be immutable after `WidgetAdded` event.
    pub(crate) propagates_pointer_interaction: bool,
    /// Tracks whether widget gets text focus.
    /// Set on the `WidgetAdded` event and re-read when the widget reports a change.
    pub(crate) accepts_focus: bool,
    /// Specifies that the widget or one of its child elements receives
    /// focus as soon as it is displayed (added or un-stashed).
    /// Unlike `accepts_focus`, this is mutable after creation (e.g. via
    /// [`MutateCtx::set_auto_focus`](crate::core::MutateCtx::set_auto_focus)).
    pub(crate) auto_focus: bool,
    /// Whether this widget is a [focus scope](crate::doc::masonry_concepts#focus-scopes).
    pub(crate) is_focus_scope: bool,
    /// The widget called `accepts_focus_changed`, so `accepts_focus` must be re-read.
    pub(crate) accepts_focus_changed: bool,

    /// Tracks whether widget is eligible for IME events.
    /// Should be immutable after `WidgetAdded` event.
    pub(crate) accepts_text_input: bool,
    /// The IME purpose reported to the platform while this widget has IME active.
    pub(crate) ime_purpose: ImePurpose,
    /// The widget called `ime_purpose_changed`, so `ime_purpose` must be re-read.
    pub(crate) ime_purpose_changed: bool,
    /// The area of the widget that is being edited by an IME,
    /// in the widget's border-box coordinate space.
    pub(crate) ime_area: Option<Rect>,

    // --- PASSES ---
    /// `WidgetAdded` hasn't been sent to this widget yet.
    pub(crate) is_new: bool,
    /// This widget was just added to the tree or un-stashed.
    /// Transient flag used by i.e. the focusable pass to fire `auto_focus`
    pub(crate) just_appeared: bool,

    /// A flag used to track and debug missing calls to `place_child`.
    pub(crate) is_expecting_place_child_call: bool,

    /// This widget explicitly requested layout
    pub(crate) request_layout: bool,
    /// This widget or a descendant explicitly requested layout
    needs_layout: bool,
    /// Cached measurement results.
    pub(crate) measurement_cache: MeasurementCache,

    /// The `compose` method must be called on this widget
    pub(crate) request_compose: bool,
    /// The `compose` pass must run on this widget.
    pub(crate) needs_compose: bool,

    /// The `pre_paint` method must be called on this widget
    pub(crate) request_pre_paint: bool,
    /// The `paint` method must be called on this widget
    pub(crate) request_paint: bool,
    /// The `post_paint` method must be called on this widget
    pub(crate) request_post_paint: bool,
    /// A painting method must be called on this widget or a descendant
    pub(crate) needs_paint: bool,
    /// Where this widget painted in the previous frame, for damage tracking.
    pub(crate) paint_record: Option<PaintRecord>,

    /// The `accessibility` method must be called on this widget
    pub(crate) request_accessibility: bool,
    /// The `accessibility` method must be called on this widget or a descendant
    pub(crate) needs_accessibility: bool,

    /// An animation must run on this widget
    pub(crate) request_anim: bool,
    /// An animation must run on this widget or a descendant
    pub(crate) needs_anim: bool,

    /// This widget or a descendant changed its `is_explicitly_disabled` value
    pub(crate) needs_update_disabled: bool,
    /// This widget or a descendant changed its `is_explicitly_stashed` value
    pub(crate) needs_update_stashed: bool,

    /// This widget or a descendant has `accepts_focus == true`
    pub(crate) descendant_is_focusable: bool,
    /// A focusable widget was added, removed, stashed, disabled, etc.
    pub(crate) needs_update_focusable: bool,

    /// This widget has pending property changes.
    pub(crate) request_update_props: bool,
    /// This widget or a descendant has pending property changes.
    pub(crate) needs_update_props: bool,

    pub(crate) children_changed: bool,

    // --- STATUS ---
    /// This widget has been disabled.
    pub(crate) is_explicitly_disabled: bool,
    /// This widget or an ancestor has been disabled.
    pub(crate) is_disabled: bool,

    /// This widget has been stashed.
    pub(crate) is_explicitly_stashed: bool,
    /// This widget or an ancestor has been stashed.
    pub(crate) is_stashed: bool,

    /// In the hovered path, starting from window and ending at the hovered widget.
    /// Descendants of the hovered widget are not in the hovered path.
    pub(crate) has_hovered: bool,
    /// This specific widget is hovered.
    pub(crate) is_hovered: bool,

    /// In the active path, starting from window and ending at the active widget.
    /// Descendants of the active widget are not in the active path.
    pub(crate) has_active: bool,
    /// This specific widget is active.
    pub(crate) is_active: bool,

    /// In the focused path, starting from window and ending at the focused widget.
    /// Descendants of the focused widget are not in the focused path.
    pub(crate) has_focus_target: bool,

    // --- PROPERTIES ---
    /// The `PropertyStack` assigned to this widget, if any.
    pub(crate) property_stack_id: Option<PropertyStackId>,
    /// Pending class changes to apply during `run_update_props_pass`.
    pub(crate) class_diff: ClassSetDiff,
    /// Cached property stack resolutions for this widget.
    pub(crate) property_cache: PropertyCache,

    // --- DEBUG INFO ---
    /// The typename of the associated widget.
    ///
    /// Used in some guard rails to provide richer error messages when a parent forgets
    /// to iterate over some children.
    pub(crate) trace_span: Span,
    // TODO - Encapsulate this in WidgetStateDebugInfo struct.
    #[cfg(debug_assertions)]
    pub(crate) widget_name: &'static str,
    #[cfg(debug_assertions)]
    pub(crate) action_type_name: &'static str,
    /// Whether layout has warned that this widget sets baselines it doesn't measure.
    #[cfg(debug_assertions)]
    pub(crate) warned_unmeasured_baselines: bool,
}

impl WidgetState {
    pub(crate) fn new(
        id: WidgetId,
        subwindow_id: Option<SubwindowId>,
        widget_name: &'static str,
        options: WidgetOptions,
        action_type: TypeId,
        property_stack_id: Option<PropertyStackId>,
        #[cfg(debug_assertions)] action_type_name: &'static str,
    ) -> Self {
        Self {
            id,
            subwindow_id,

            origin: Point::ORIGIN,
            layout_origin: Point::ORIGIN,
            parent_layout_position: Point::ORIGIN,
            end_point: Point::ORIGIN,
            layout_border_box_size: Size::ZERO,
            border_box_insets: Insets::ZERO,
            paint_box_insets: Insets::ZERO,
            paint_record: None,
            bounding_box: Rect::ZERO,
            first_baseline: f64::NAN,
            last_baseline: f64::NAN,
            layout_clip_path: Option::default(),
            clip_path: Option::default(),
            transform: options.transform,
            window_transform: Affine::IDENTITY,
            scroll_translation: Vec2::ZERO,
            transform_changed: false,

            action_type,
            accepts_pointer_interaction: true,
            accepts_tooltips: false,
            propagates_pointer_interaction: true,
            accepts_focus: false,
            auto_focus: options.auto_focus,
            is_focus_scope: options.focus_scope,
            is_snap_area: options.snap_area,
            holds_snap_area: options.snap_area,
            scroll_padding: Size::ZERO,
            scroll_bar_space: Size::ZERO,
            accepts_focus_changed: false,
            accepts_text_input: false,
            ime_purpose: ImePurpose::Normal,
            ime_purpose_changed: false,
            ime_area: None,

            is_new: true,
            just_appeared: true,
            is_expecting_place_child_call: false,
            request_layout: true,
            needs_layout: true,
            measurement_cache: MeasurementCache::new(),
            request_compose: true,
            needs_compose: true,
            request_pre_paint: true,
            request_paint: true,
            request_post_paint: true,
            needs_paint: true,
            request_accessibility: true,
            needs_accessibility: true,
            request_anim: true,
            needs_anim: true,
            needs_update_disabled: true,
            needs_update_stashed: true,
            descendant_is_focusable: false,
            needs_update_focusable: true,
            request_update_props: false,
            needs_update_props: false,
            children_changed: true,

            is_explicitly_disabled: options.disabled,
            is_disabled: false,
            is_explicitly_stashed: false,
            is_stashed: false,
            has_hovered: false,
            is_hovered: false,
            has_active: false,
            is_active: false,
            has_focus_target: false,

            property_stack_id,
            class_diff: ClassSetDiff::default(),
            property_cache: PropertyCache::default(),

            trace_span: Span::none(),
            #[cfg(debug_assertions)]
            widget_name,
            #[cfg(debug_assertions)]
            action_type_name,
            #[cfg(debug_assertions)]
            warned_unmeasured_baselines: false,
        }
    }

    /// Updates state to incorporate state changes from a child.
    ///
    /// This method is idempotent and can be called multiple times.
    //
    // TODO: though this method takes child state mutably, child state currently isn't actually
    // mutated anymore. This method may start doing so again in the future, so keep taking &mut for
    // now.
    pub(crate) fn merge_up(&mut self, child_state: &mut Self) {
        if child_state.needs_layout {
            self.measurement_cache.clear();
        }
        self.needs_layout |= child_state.needs_layout;
        self.needs_compose |= child_state.needs_compose;
        self.needs_paint |= child_state.needs_paint;
        self.needs_anim |= child_state.needs_anim;
        self.needs_accessibility |= child_state.needs_accessibility;
        self.needs_update_disabled |= child_state.needs_update_disabled;
        self.children_changed |= child_state.children_changed;
        self.needs_update_focusable |= child_state.needs_update_focusable;
        self.needs_update_stashed |= child_state.needs_update_stashed;
        self.needs_update_props |= child_state.needs_update_props;
        self.holds_snap_area |= child_state.holds_snap_area;
    }

    // TODO: Add WidgetState::add_diff method that merges a ClassSetDiff into the WidgetState's class_diff.

    /// Returns `true` if this widget or a descendant explicitly requested layout.
    pub(crate) fn needs_layout(&self) -> bool {
        self.needs_layout
    }

    /// Sets the flag for whether this widget or a descendant explicitly requested layout.
    ///
    /// If set to `true` this also clears the measurement cache.
    pub(crate) fn set_needs_layout(&mut self, needs_layout: bool) {
        if needs_layout {
            self.measurement_cache.clear();
        }
        self.needs_layout = needs_layout;
    }

    /// Returns the widget's aligned content-box in the widget's border-box coordinate space.
    pub(crate) fn content_box(&self) -> Rect {
        let border_box = self.border_box();
        let x0 = border_box.x0 + self.border_box_insets.x0;
        let y0 = border_box.y0 + self.border_box_insets.y0;
        let x1 = (border_box.x1 - self.border_box_insets.x1).max(x0);
        let y1 = (border_box.y1 - self.border_box_insets.y1).max(y0);
        Rect::new(x0, y0, x1, y1)
    }

    /// Returns the widget's aligned border-box in the widget's border-box coordinate space.
    pub(crate) fn border_box(&self) -> Rect {
        (self.end_point - self.origin).to_size().to_rect()
    }

    /// Returns the widget's aligned paint-box in the widget's border-box coordinate space.
    pub(crate) fn paint_box(&self) -> Rect {
        self.border_box() + self.paint_box_insets
    }

    /// Returns the [`Vec2`] for translating between this widget's
    /// content-box and border-box coordinate spaces.
    ///
    /// Add this [`Vec2`] to translate from content-box to border-box,
    /// and subtract this [`Vec2`] to translate from border-box to content-box.
    pub(crate) fn border_box_translation(&self) -> Vec2 {
        Vec2::new(self.border_box_insets.x0, self.border_box_insets.y0)
    }

    /// Returns where this widget's layout border-box begins in the window,
    /// before any transforms and scrolling.
    pub(crate) fn layout_position(&self) -> Point {
        self.parent_layout_position + self.layout_origin.to_vec2()
    }

    /// Aligns the border-box and the clip path to device pixels.
    ///
    /// Each edge is rounded in the window's coordinate space, from where layout puts it.
    /// Rounding it relative to the parent's aligned edge would add up in deeper widgets,
    /// and edges that belong together would end up on different pixels.
    pub(crate) fn align(&mut self, grid: PixelGrid) {
        let parent_position = self.parent_layout_position;
        let position = self.layout_position();
        let end_position = position + self.layout_border_box_size.to_vec2();

        let old_size = self.border_box().size();
        let origin = grid.between(parent_position, position).to_point();
        self.end_point = grid.between(parent_position, end_position).to_point();
        if origin != self.origin {
            self.origin = origin;
            self.transform_changed = true;
            self.needs_compose = true;
        }

        let clip_path = self.layout_clip_path.map(|path| {
            let corner = |corner: Point| {
                let corner = position + corner.to_vec2();
                grid.between(position, corner).to_point()
            };
            Rect::from_points(corner(path.origin()), corner(Point::new(path.x1, path.y1)))
        });

        if self.border_box().size() != old_size || clip_path != self.clip_path {
            self.clip_path = clip_path;
            self.request_pre_paint = true;
            self.request_paint = true;
            self.request_post_paint = true;
            self.needs_paint = true;
            self.request_accessibility = true;
            self.needs_accessibility = true;
        }
    }

    /// Returns this widget's total local transform needed for composing.
    ///
    /// This maps from this widget's border-box coordinate space into its
    /// parent's border-box coordinate space. It includes the widget's local
    /// transform, scroll translation, and origin.
    pub(crate) fn compose_local_transform(&self) -> Affine {
        // The translation needs to be applied after the local transform so scrolling
        // and layout origin are in the transformed coordinate space, similar to CSS.
        let local_translation = self.scroll_translation + self.origin.to_vec2();
        self.transform.then_translate(local_translation)
    }

    /// Returns the first baseline relative to the top of the widget's layout border-box.
    pub(crate) fn layout_first_baseline(&self) -> f64 {
        if self.first_baseline.is_nan() {
            self.layout_border_box_size.height
        } else {
            self.first_baseline
        }
    }

    /// Returns the last baseline relative to the top of the widget's layout border-box.
    pub(crate) fn layout_last_baseline(&self) -> f64 {
        if self.last_baseline.is_nan() {
            self.layout_border_box_size.height
        } else {
            self.last_baseline
        }
    }

    /// Returns the first baseline relative to the top of the widget's aligned border-box.
    pub(crate) fn aligned_first_baseline(&self) -> f64 {
        if self.first_baseline.is_nan() {
            self.end_point.y - self.origin.y
        } else {
            self.first_baseline
        }
    }

    /// Returns the last baseline relative to the top of the widget's aligned border-box.
    pub(crate) fn aligned_last_baseline(&self) -> f64 {
        if self.last_baseline.is_nan() {
            self.end_point.y - self.origin.y
        } else {
            self.last_baseline
        }
    }

    /// Returns the area being edited by an IME, in the window's coordinate space.
    ///
    /// If no explicit `ime_area` has been defined this will return the effective border-box area.
    pub(crate) fn get_ime_area(&self) -> Rect {
        // Note: this returns sensible values for a widget that is translated and/or rescaled.
        // Other transformations like rotation may produce weird IME areas.
        self.window_transform
            .transform_rect_bbox(self.ime_area.unwrap_or(self.border_box()))
    }

    /// Returns the result of intersecting the widget's clip path (if any) with the given rect.
    ///
    /// Both the argument and the result are in window coordinates.
    ///
    /// Returns `None` if the given rect is clipped out.
    pub(crate) fn clip_child(&self, child_rect: Rect) -> Option<Rect> {
        if let Some(clip_path) = self.clip_path {
            let clip_path_global = self.window_transform.transform_rect_bbox(clip_path);
            if clip_path_global.overlaps(child_rect) {
                Some(clip_path_global.intersect(child_rect))
            } else {
                None
            }
        } else {
            Some(child_rect)
        }
    }

    pub(crate) fn needs_rewrite_passes(&self) -> bool {
        self.needs_layout
            || self.needs_compose
            || self.needs_update_disabled
            || self.needs_update_stashed
            || self.needs_update_focusable
            || self.children_changed
            || self.needs_update_props
    }
}
