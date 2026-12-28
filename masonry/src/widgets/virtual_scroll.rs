// Copyright 2025 the Xilem Authors and the Druid Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;
use std::collections::BTreeMap;
use std::ops::Range;

use understory_virtual_list::{SparsePrefixSumExtentModel, VirtualList};

/// Where [`VirtualScroll::scroll_into_view`] puts an item in the viewport.
pub use understory_virtual_list::ScrollAlign;

use crate::core::keyboard::{Key, KeyState, NamedKey};
use crate::core::{
    AccessCtx, AccessEvent, ChildrenIds, ComposeCtx, DirectionUse, EventCtx, FocusDirection,
    KeyboardEvent, LayoutCtx, MeasureCtx, NewWidget, PaintCtx, PointerEvent, PointerScrollEvent,
    PropertiesMut, PropertiesRef, Property, QueryCtx, RegisterCtx, TextEvent, Update, UpdateCtx,
    UsesProperty, Widget, WidgetMut, WidgetPod,
};
use crate::dpi::PhysicalPosition;
use crate::imaging::Painter;
use crate::kurbo::{Axis, Size};
use crate::layout::{LenDef, LenReq, Length, SizeDef};
use crate::properties::Outline;
use crate::util::debug_panic;
use crate::widgets::portal::MIN_HIDDEN;

/// The action type sent by the [`VirtualScroll`] widget when as of yet un-fetched children need to be fetched.
///
/// Before handling this action, you must call [`VirtualScroll::will_handle_action`] using it.
///
/// Currently, this does not have utilities to produce the ranges which should be added and removed.
/// The recommended approach is just to use the two loops, as the ranges are expected to be relatively small:
///
/// ```ignore
/// let action = action.downcast::<VirtualScrollAction>().unwrap();
/// let VirtualScrollAction::Fetch(action) = action else {
///     return;
/// };
/// // We tell the scroll area which action we're about to handle
/// VirtualScroll::will_handle_action(&mut scroll, &action);
/// for idx in action.old_active().clone() {
///     if !action.target().contains(&idx) {
///         VirtualScroll::remove_child(&mut scroll, idx);
///     }
/// }
/// for idx in action.target().clone() {
///     if !action.old_active().contains(&idx) {
///         let label = Label::new(format!("Child {idx}"));
///         VirtualScroll::add_child(
///             &mut scroll,
///             idx,
///             NewWidget::new(label).erased(),
///         );
///     }
/// }
/// ```
///
/// That is:
/// - Any items which were in `old_active` and aren't in `target` should
///   be removed from the `VirtualScroll` using [`remove_child`](VirtualScroll::remove_child).
/// - Any items which are in `target` and aren't in `old_active` should
///   be materialised and added to the `VirtualScroll` using [`add_child`](VirtualScroll::add_child).
#[derive(Debug)]
pub struct VirtualScrollFetchAction {
    /// The range of children ids which were "active" before this change.
    /// That is, the items which the driver wanted to have available, to properly load what it needs.
    /// Note that many of these items will likely still be active even after this event;
    /// only those which aren't also in `target` must be removed.
    old_active: Range<usize>,
    /// The range of items which are now active.
    ///
    /// Note that many of these items will have previously been active before this event (and so require no action);
    /// only those which aren't also in `target` must be removed.
    target: Range<usize>,
}

/// The action type sent by the [`VirtualScroll`] widget when the range of visible children changes as a result of scrolling.
#[derive(Debug)]
pub struct VirtualScrollScrollAction {
    range_in_viewport: Range<usize>,
}

/// The actual action type sent by the [`VirtualScroll`] widget.
///
/// It encapsulates fetching and scrolling actions, as a widget can have only one action type.
#[derive(Debug)]
pub enum VirtualScrollAction {
    /// `VirtualScroll` needs to fetch new children.
    Fetch(VirtualScrollFetchAction),
    /// `VirtualScroll` scrolled onto/out of some children.
    Scroll(VirtualScrollScrollAction),
}

/// Direction of scrolling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(missing_docs, reason = "self explanatory")]
pub enum ScrollDirection {
    TopToBottom,
    BottomToTop,
    LeftToRight,
    RightToLeft,
}

/// A virtual scrolling widget.
///
/// Virtual scrolling is a technique to improve performance when scrolling through long lists, by
/// only loading (and therefore laying out, drawing, processing for event handling), the items visible to the user.
///
/// Each child of the virtual scroll widget has an unsigned machine word sized id (i.e. a `usize`), and items are laid out
/// in order of these ids.
/// The widget keeps track of which of these ids are loaded, and requests that more are loaded.
/// The widget requires these ids to be dense (that is, if it has a child with ids 1 and 3, it must have a child
/// with id 2).
///
/// This widget works in close coordinate with the [driver](crate::doc::creating_app#the-driver) to
/// load the children; that is, the driver must provide the children when requested.
/// See [usage](#usage) for more details.
///
/// The Masonry example `virtual_fizzbuzz` shows how to use this widget.
/// It creates an infinitely explorable implementation of the game [Fizz buzz](https://en.wikipedia.org/wiki/Fizz_buzz).
///
/// # Usage
///
/// When you create the virtual scroll, you specify the initial "anchor"; that is an id for which the item will be on-screen.
/// If only a subset of ids are valid, then the valid range of ids widget *must* be set.
///
/// The widget will send a [`VirtualScrollFetchAction`] whenever the children it requires to be loaded (the active children) changes.
/// To handle this, the driver must [add](Self::add_child) widgets for the ids which are in `target` but not in
/// `old_active`, and [remove](Self::remove_child) those which are in `old_active` but not in `target`.
/// (`VirtualScroll` does not remove the children itself to enable cleanup by the driver before the
/// children get removed).
/// You also need to call [`VirtualScroll::will_handle_action`] with this action, which allows the
/// `VirtualScroll` controller to know which children it expects to be valid. This avoids issues caused by
/// things going out of sync.
/// The docs for [`VirtualScrollFetchAction`] include an example demonstrating this.
///
/// It is invalid to not provide all items requested.
/// For items which have not yet loaded, you should either:
/// 1) Provide a placeholder
/// 2) Restrict the valid range to exclude them
///
/// This widget avoids panicking and infinite loops in these cases, but this widget is not designed to
/// handle them, and so arbitrarily janky behaviour may occur.
///
/// As a special case, it is not possible to have an item with id [`i64::MAX`].
/// This is because of the internal use of exclusive ranges.
///
/// # Caveats
///
/// This widget has been developed as an minimum viable solution, and so there are a number of known issues with it.
/// These are discussed below.
///
/// ## Transforms
///
/// Widgets can be [transformed](WidgetMut::set_transform) arbitrarily from where their parent lays them out.
/// This interacts poorly with virtual scrolling, because an item which would be visible due to its
/// transform can be devirtualised, as its layout rectangle is far enough off-screen.
/// Currently, the virtual scrolling controller ignores this case.
/// The long term plan is for each child to be clipped to a reasonable range around itself.
/// The details of how large this clipping area will be have not been decided.
///
/// This will mean that once this is done, the behaviour with transformed widgets will be consistent but not
/// necessarily intuitive (that is, for a given row on screen, the displayed content will always be the same,
/// but some widgets with transforms might not be visible - in the worst case, completely hidden).
// TODO: Implement this.
///
/// ## Focus
///
/// Currently, this widget does not correctly handle focused child widgets.
/// This means that if (for example) the user is typing in a text box in a virtual scroll, and scrolls down,
/// continuing to type will stop working.
///
/// ## Accessibility
///
/// A proper virtual scrolling list needs accessibility support (such as for scrolling, but
/// also to ensure that focus does not get trapped, that the correct set of items are reported,
/// if/that there are more items following, etc.).
///
/// This widget currently exposes basic scrolling semantics (such as `scroll_y` and
/// `ScrollUp`/`ScrollDown` actions) and handles those actions. However, full accessibility
/// behavior for a virtualized list has not yet been designed, and will be a follow-up.
///
/// ## Scrollbars
///
/// There is not yet any integration with scrollbars for this widget.
/// This is planned; however there is no universally correct scrollbar implementation for virtual scrolling.
/// This widget will support user-provided scrollbar types, through some yet-to-be-determined mechanism.
/// There will also be provided implementations of reasonable scrollbar kinds.
///
/// ## Scroll Gestures
///
/// Like [`Portal`](crate::widgets::Portal), this widget does not handle scroll gestures (i.e. with
/// touch screens).
pub struct VirtualScroll {
    virtual_list: VirtualList<SparsePrefixSumExtentModel<f64>>,

    /// The range in the id space which is "active", i.e. which the virtual scrolling has decided
    /// are in the range of the viewport and should be shown on screen.
    /// Note that `items` is not necessarily dense in these; that is, if an
    /// item has not been provided by the application, we don't fall over.
    /// This is still an invalid state, but we handle it as well as we can.
    active_range: Range<usize>,

    /// Whether the most recent request we sent out was handled.
    /// If it hasn't been handled, we won't send a new one.
    action_handled: bool,

    /// We don't want to spam warnings about not being dense, but we want the user to be aware of it.
    warned_not_dense: bool,

    /// We don't want to spam warnings about missing an action, but we want the user to be aware of it.
    missed_actions_count: u32,

    items: BTreeMap<usize, WidgetPod<dyn Widget>>,

    anchor_index: usize,
    /// Where layout places the anchor item, less than a device pixel from the start.
    ///
    /// With this a new anchor doesn't change how the items are rounded to device pixels.
    anchor_position: f64,
    range_in_viewport: Range<usize>,

    start_at: f64,
    end_at: f64,
    direction: ScrollDirection,

    scrolling: bool,

    focusable: bool,
    /// The scroll offset at which the last item ends with the viewport, as of the last layout.
    max_scroll_offset: f64,
    /// How far past the viewport items stay loaded, before and after it, in viewport lengths.
    overscan: (f64, f64),
}

impl std::fmt::Debug for VirtualScroll {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VirtualScroll")
            .field("virtual_list", &self.virtual_list)
            .field("active_range", &self.active_range)
            .field("action_handled", &self.action_handled)
            .field("warned_not_dense", &self.warned_not_dense)
            .field("missed_actions_count", &self.missed_actions_count)
            .field("items", &self.items.keys().collect::<Vec<_>>())
            .field("anchor_index", &self.anchor_index)
            .field("anchor_position", &self.anchor_position)
            .field("range_in_viewport", &self.range_in_viewport)
            .field("start_at", &self.start_at)
            .field("end_at", &self.end_at)
            .field("direction", &self.direction)
            .field("scrolling", &self.scrolling)
            .field("focusable", &self.focusable)
            .field("max_scroll_offset", &self.max_scroll_offset)
            .field("overscan", &self.overscan)
            .finish()
    }
}

const DEFAULT_MEAN_ITEM_LENGTH: f64 = 180.;

/// After how many frames that were drawn without an answer a request counts as lost.
const MANY_MISSED: u32 = 11;

// --- MARK: BUILDERS
impl VirtualScroll {
    /// Creates a new virtual scrolling list.
    ///
    /// The item at `initial_anchor` will have its top aligned with the top of
    /// the scroll area to start with.
    ///
    /// Note that it is not possible to add children before the widget is "live".
    /// This is for simplicity, as the set of the children which should be loaded has
    /// not yet been determined.
    pub fn new(initial_anchor: usize, len: usize) -> Self {
        let mut virtual_list = VirtualList::new(
            SparsePrefixSumExtentModel::new(DEFAULT_MEAN_ITEM_LENGTH, len),
            0.,
            0.,
        );
        virtual_list.scroll_to_index(initial_anchor, ScrollAlign::Start);
        Self {
            virtual_list,
            // This range starts intentionally empty, as no items have been loaded.
            active_range: initial_anchor..initial_anchor,
            action_handled: true,
            warned_not_dense: false,
            missed_actions_count: 0,
            items: BTreeMap::default(),
            anchor_index: initial_anchor,
            anchor_position: 0.,
            range_in_viewport: initial_anchor..initial_anchor,
            start_at: 0.,
            end_at: 1.,
            direction: ScrollDirection::TopToBottom,
            scrolling: false,
            focusable: true,
            max_scroll_offset: 0.0,
            overscan: Self::DEFAULT_OVERSCAN,
        }
    }

    /// Sets the number of child ids which are valid.
    #[track_caller]
    pub fn with_len(mut self, len: usize) -> Self {
        self.virtual_list.set_len(len);
        self
    }

    /// Sets the points (as ratios of the main-axis length) where the first item starts and
    /// the last item ends in the viewport.
    pub fn with_start_end(mut self, start_at: f64, end_at: f64) -> Self {
        self.start_at = start_at;
        self.end_at = end_at;
        self
    }

    /// Sets the direction in which children are laid out.
    pub fn with_direction(mut self, direction: ScrollDirection) -> Self {
        self.direction = direction;
        self
    }

    /// Sets scrolling state.
    ///
    /// Adjusts pixel snapping for animations.
    pub fn with_scrolling(mut self, scrolling: bool) -> Self {
        self.scrolling = scrolling;
        self
    }

    /// Sets whether the list itself can take keyboard focus.
    ///
    /// The default is `true`. When `false`, Tab skips the list, and its keyboard scrolling only
    /// runs for key events that bubble up from a focused descendant and that the descendant
    /// left unhandled.
    pub fn with_focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Sets how far past the viewport items stay loaded, as multiples of the viewport's
    /// main-axis length: `before` it and `after` it.
    ///
    /// The default is one viewport before and two after. A short list of heavy items can lower
    /// both, down to `0.` for only the items in view; focusing an item still pans it into view.
    /// Negative values count as `0.`.
    pub fn with_overscan(mut self, before: f64, after: f64) -> Self {
        self.overscan = (before.max(0.), after.max(0.));
        self
    }
}

// --- MARK: METHODS
impl VirtualScroll {
    /// The default overscan: one viewport before the viewport and two after it.
    ///
    /// See [`VirtualScroll::with_overscan`].
    pub const DEFAULT_OVERSCAN: (f64, f64) = (1., 2.);

    /// The number of currently active children in this widget.
    ///
    /// This is intended for sanity-checking of higher-level processes (i.e. so that inconsistencies can be caught early).
    #[expect(
        clippy::len_without_is_empty,
        reason = "The only time the VirtualScroll unloads all children is when given an empty valid range."
    )]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Scroll by the specified amount of pixels.
    ///
    /// Returns `true` if the children needs to be laid out again as a result of the scroll.
    pub fn scroll_by(&mut self, delta: f64) -> bool {
        self.virtual_list
            .scroll_by(-self.direction.appropriate(delta));
        self.needs_layout()
    }

    /// Moves the content by the specified amount of pixels because of an event.
    ///
    /// The event is handled if the list moved. One already at its end passes it on, so that an
    /// enclosing scroll view scrolls instead.
    fn scroll_on_event(&mut self, ctx: &mut EventCtx<'_>, delta: f64) {
        let offset = self.virtual_list.scroll_offset();
        if self.scroll_by(delta) {
            ctx.request_layout();
        }
        if self.virtual_list.scroll_offset() != offset {
            ctx.request_compose();
            // The scroll position is part of this widget's accessibility node.
            ctx.request_accessibility_update();
            ctx.set_handled();
        }
    }

    /// Ensures that the correct follow-up passes are requested after the scroll position changes.
    ///
    /// `size` is the current viewport's size.
    fn needs_layout(&mut self) -> bool {
        self.virtual_list.clamp_scroll_to_content();

        let scroll_offset = self.virtual_list.scroll_offset();
        let offset_of_anchor = self.virtual_list.offset_of(self.anchor_index);
        scroll_offset < offset_of_anchor
            || scroll_offset >= offset_of_anchor + self.virtual_list.extent_of(self.anchor_index)
    }

    fn scroll_offset_from_anchor(&mut self) -> f64 {
        self.virtual_list.scroll_offset() - self.virtual_list.offset_of(self.anchor_index)
    }

    /// How far the items are moved from where layout puts them.
    fn translation_along_axis(&mut self, content_length: f64) -> f64 {
        let offset = self.scroll_offset_from_anchor() + self.anchor_position
            - self.start_at * content_length;
        if self.direction.is_reverse() {
            content_length + offset
        } else {
            -offset
        }
    }
}

// -- MARK: IMPL OTHERS
impl VirtualScrollFetchAction {
    /// The range of children ids which were "active" before this change.
    /// That is, the items which the driver wanted to have available, to properly load what it needs.
    /// Note that many of these items will likely still be active even after this event;
    /// only those which aren't also in `target` must be removed.
    pub fn old_active(&self) -> &Range<usize> {
        &self.old_active
    }

    /// The range of items which are now active.
    ///
    /// Note that many of these items will have previously been active before this event (and so require no action);
    /// only those which aren't also in `target` must be removed.
    pub fn target(&self) -> &Range<usize> {
        &self.target
    }
}

impl VirtualScrollScrollAction {
    /// Provides the IDs of the range of children in viewport.
    pub fn range_in_viewport(&self) -> &Range<usize> {
        &self.range_in_viewport
    }
}

impl ScrollDirection {
    fn axis(self) -> Axis {
        match self {
            Self::TopToBottom | Self::BottomToTop => Axis::Vertical,
            Self::LeftToRight | Self::RightToLeft => Axis::Horizontal,
        }
    }

    fn is_reverse(self) -> bool {
        matches!(self, Self::BottomToTop | Self::RightToLeft)
    }

    fn appropriate(self, delta: f64) -> f64 {
        if self.is_reverse() { -delta } else { delta }
    }
}

// --- MARK: WIDGETMUT
impl VirtualScroll {
    /// Indicates that `action` is about to be handled by the driver (which is calling this method).
    ///
    /// This is required because if multiple actions stack up, `VirtualScroll` would assume that they have all been handled.
    /// In particular, this method existing allows layout operations to happen after each individual action is handled, which
    /// achieves several things:
    /// - It improves robustness, by allowing layout methods to know exactly which indices are valid.
    /// - It makes writing drivers easier, as the safety rails in `VirtualScroll` can be more precise.
    // (It also simplifies writing tests)
    // TODO: This could instead take ownership of the action, and return some kind of `{to_remove, to_add}` iterator index pair.
    pub fn will_handle_action(this: &mut WidgetMut<'_, Self>, action: &VirtualScrollFetchAction) {
        if this.widget.active_range != action.old_active {
            debug_panic!(
                "Handling a VirtualScrollFetchAction with the wrong range; got {:?}, expected {:?} for widget {}.\n\
                Maybe this has been routed to the wrong `VirtualScroll`?",
                action.old_active,
                this.widget.active_range,
                this.ctx.widget_id(),
            );
        }
        this.widget.action_handled = true;
        if this.widget.missed_actions_count > 0 {
            // Avoid spamming the "handling single action delay" warning.
            this.widget.missed_actions_count = 1;
        }
        this.widget.active_range = action.target.clone();
        this.ctx.request_layout();
    }

    /// Add the child widget for the given index.
    ///
    /// This should be done only in the handling of a [`VirtualScrollAction`].
    /// This must be called after [`VirtualScroll::will_handle_action`].
    #[track_caller]
    pub fn add_child(this: &mut WidgetMut<'_, Self>, idx: usize, child: NewWidget<dyn Widget>) {
        // TODO: Maybe just warn?
        debug_assert!(
            this.widget.action_handled,
            "You must call `will_handle_action` before `add_child`."
        );
        debug_assert!(
            this.widget.active_range.contains(&idx),
            "`add_child` should only be called with an index requested by the controller."
        );
        this.ctx.children_changed();
        if this.widget.items.insert(idx, child.to_pod()).is_some() {
            tracing::warn!("Tried to add child {idx} twice to VirtualScroll");
        };
    }

    /// Removes the child widget with id `idx`.
    ///
    /// This will log an error if there was no child at the given index.
    /// This should only happen if the driver does not meet the usage contract.
    ///
    /// This should be done only in the handling of a [`VirtualScrollAction`].
    /// This must be called after [`VirtualScroll::will_handle_action`].
    ///
    /// Note that if you are changing the valid range, you should *not* remove any active children
    /// outside of that range; instead the controller will send an action removing those children.
    #[track_caller]
    pub fn remove_child(this: &mut WidgetMut<'_, Self>, idx: usize) {
        // TODO: Maybe just warn?
        debug_assert!(
            this.widget.action_handled,
            "You must call `will_handle_action` before `remove_child`."
        );
        debug_assert!(
            !this.widget.active_range.contains(&idx),
            "`remove_child` should only be called with an index which is not active."
        );
        let child = this.widget.items.remove(&idx);
        if let Some(child) = child {
            this.ctx.remove_child(child);
        } else if !this.widget.warned_not_dense {
            // If we have already warned because there's a density problem, don't duplicate it with this error.
            tracing::error!(
                "Tried to remove child ({idx}) which has already been removed or was never added."
            );
        }
    }

    /// Returns mutable reference to the child widget at `idx`.
    ///
    /// # Panics
    ///
    /// If the widget at `idx` is not in the scroll area.
    #[track_caller]
    pub fn child_mut<'t>(
        this: &'t mut WidgetMut<'_, Self>,
        idx: usize,
    ) -> WidgetMut<'t, dyn Widget> {
        let Some(child) = this.widget.items.get_mut(&idx) else {
            panic!(
                "`VirtualScroll::child_mut` called with non-present index {idx}.\nActive range is {:?}.",
                this.widget.active_range
            )
        };

        this.ctx.get_mut(child)
    }

    /// Sets the valid number of items.
    ///
    /// That is, the children which the virtual scrolling area will request within.
    /// Runtime equivalent of [`with_len`](Self::with_len).
    pub fn set_len(this: &mut WidgetMut<'_, Self>, len: usize) {
        this.widget.virtual_list.set_len(len);
        this.ctx.request_layout();
    }

    /// Sets the point (as ratio of the main-axis length) where the first item starts in the viewport.
    pub fn set_start(this: &mut WidgetMut<'_, Self>, start_at: f64) {
        this.widget.start_at = start_at;
        this.ctx.request_layout();
    }

    /// Sets the point (as ratio of the main-axis length) where the last item ends in the viewport.
    pub fn set_end(this: &mut WidgetMut<'_, Self>, end_at: f64) {
        this.widget.end_at = end_at;
        this.ctx.request_layout();
    }

    /// Sets the direction in which children are laid out.
    pub fn set_direction(this: &mut WidgetMut<'_, Self>, direction: ScrollDirection) {
        this.widget.direction = direction;
        this.ctx.request_layout();
    }

    /// Sets scrolling state.
    ///
    /// Adjusts pixel snapping for animations.
    pub fn set_scrolling(this: &mut WidgetMut<'_, Self>, scrolling: bool) {
        this.widget.scrolling = scrolling;
        this.ctx.request_render();
    }

    /// Sets whether the list itself can take keyboard focus.
    ///
    /// See [`VirtualScroll::with_focusable`] for more details.
    /// If the list holds focus when this turns it off, it keeps focus until focus moves.
    pub fn set_focusable(this: &mut WidgetMut<'_, Self>, focusable: bool) {
        if this.widget.focusable != focusable {
            this.widget.focusable = focusable;
            this.ctx.accepts_focus_changed();
        }
    }

    /// Sets how far past the viewport items stay loaded.
    ///
    /// See [`VirtualScroll::with_overscan`] for more details.
    pub fn set_overscan(this: &mut WidgetMut<'_, Self>, before: f64, after: f64) {
        this.widget.overscan = (before.max(0.), after.max(0.));
        this.ctx.request_layout();
    }

    /// Scrolls the item at `idx` into view, placed as `align` says, as far as the list's ends
    /// allow.
    ///
    /// With [`ScrollAlign::Nearest`] the list moves just far enough to show the whole item, and
    /// not at all when it is already in view, so a list can follow a selection without jumping
    /// on every change. With [`ScrollAlign::Center`] part of an item shows past either edge
    /// whenever more items lie beyond it. Unlike [`scroll_to`](Self::scroll_to), this doesn't
    /// move the anchor the list was built with.
    pub fn scroll_into_view(this: &mut WidgetMut<'_, Self>, idx: usize, align: ScrollAlign) {
        this.widget.virtual_list.scroll_to_index(idx, align);
        this.ctx.request_layout();
    }

    /// Forcefully aligns the top of the item at `idx` with the top of the
    /// virtual scroll area.
    ///
    /// That is, scroll to the item at `idx`, losing any scroll progress by the user.
    ///
    /// This method is mostly useful for tests, but can be used outside of tests
    /// (for example, in certain scrollbar schemes).
    pub fn scroll_to(this: &mut WidgetMut<'_, Self>, idx: usize) {
        this.widget.anchor_index = idx;
        this.widget
            .virtual_list
            .scroll_to_index(idx, ScrollAlign::Start);
        this.ctx.request_layout();
    }
}

impl UsesProperty<Outline> for VirtualScroll {}

// --- MARK: IMPL WIDGET
impl Widget for VirtualScroll {
    type Action = VirtualScrollAction;

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        if let PointerEvent::Scroll(PointerScrollEvent { delta, .. }) = event {
            let content_box = ctx.content_box();
            let scale_factor = ctx.scale_factor();
            let line_px = PhysicalPosition {
                x: 120.0 * scale_factor,
                y: 120.0 * scale_factor,
            };
            let page_px = PhysicalPosition {
                x: content_box.width() * scale_factor,
                y: content_box.height() * scale_factor,
            };

            let delta_px = delta
                .to_pixel_delta(line_px, page_px)
                .to_logical::<f64>(scale_factor);
            let delta = -match (self.direction.axis(), delta_px.x == 0., delta_px.y == 0.) {
                (Axis::Horizontal, false, _) | (Axis::Vertical, _, true) => delta_px.x,
                (Axis::Horizontal, true, _) | (Axis::Vertical, _, false) => delta_px.y,
            };

            self.scroll_on_event(ctx, -delta);
        }
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        // We use an unreasonably large delta (logical pixels) here to allow testing that the case
        // where the scrolling "jumps" the area is handled correctly.
        // In future, this manual testing would be achieved through use of a scrollbar.
        const DELTA_PAGE: f64 = 2000.;
        const DELTA_LINE: f64 = 20.;

        // To get to this state, you currently need to press "tab" to focus this widget in the
        // example.
        let TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(key),
            ..
        }) = event
        else {
            return;
        };

        // The page keys follow the order of the items, and the arrows point where the view moves to.
        // Either way, the content moves by `delta`, against the scroll.
        let page = self.direction.appropriate(DELTA_PAGE);
        let delta = match (key, self.direction.axis()) {
            (NamedKey::PageDown, _) => -page,
            (NamedKey::PageUp, _) => page,
            (NamedKey::ArrowDown, Axis::Vertical) | (NamedKey::ArrowRight, Axis::Horizontal) => {
                -DELTA_LINE
            }
            (NamedKey::ArrowUp, Axis::Vertical) | (NamedKey::ArrowLeft, Axis::Horizontal) => {
                DELTA_LINE
            }
            _ => return,
        };
        self.scroll_on_event(ctx, delta);
    }

    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        let backscroll = match (event.action, self.direction.axis()) {
            (accesskit::Action::ScrollLeft, Axis::Horizontal)
            | (accesskit::Action::ScrollUp, Axis::Vertical) => true,
            (accesskit::Action::ScrollRight, Axis::Horizontal)
            | (accesskit::Action::ScrollDown, Axis::Vertical) => false,
            _ => return,
        };

        let delta = match event.data {
            Some(accesskit::ActionData::ScrollUnit(accesskit::ScrollUnit::Page)) => {
                ctx.content_box().size().get_coord(self.direction.axis())
            }
            _ => self.virtual_list.extent_of(self.anchor_index),
        };

        self.scroll_on_event(ctx, if backscroll { delta } else { -delta });
    }

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        for child in self.items.values_mut() {
            ctx.register_child(child);
        }
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        if let Update::FocusChanged(_) = event {
            ctx.request_post_paint();
        }
        if let Update::RequestPanToChild { rect: target, .. } = event {
            let view_length = ctx.content_box().size().get_coord(self.direction.axis());
            let target = target.get_coords(self.direction.axis());
            let start = -self.translation_along_axis(view_length);
            let new_start =
                super::compute_pan_range(start..start + view_length, target.0..target.1).start;
            self.virtual_list
                .scroll_by(self.direction.appropriate(new_start - start));
            if self.needs_layout() {
                ctx.request_layout();
            }
            ctx.request_compose();
            ctx.request_accessibility_update();
        }
    }

    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        if Outline::matches(property_type) {
            ctx.request_post_paint();
        }
    }

    fn measure(
        &mut self,
        _ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        _axis: Axis,
        len_req: LenReq,
        _cross_length: Option<Length>,
    ) -> Length {
        // Our preferred size is a const square in logical pixels.
        //
        // It is not clear that a data-derived result would be better.
        // We definitely can't load all the children to calculate our unclipped size.
        //
        // If we would base it on the currently loaded items, then the preferred size
        // would fluctuate all over the place. The UI experience would be miserable,
        // with our viewport size frequently changing as the user is scrolling.
        //
        // Perhaps it would be worth it to always keep some first N items in memory and
        // derive our preferred size always from those. That way it would be much more stable.
        // We could also detect if we have a defined size via props and then unload those items.
        // Still, we would run into complexities with ensuring they are loaded in time for measure.
        //
        // So, for now, we just use a simple O(1) default.
        const DEFAULT_LENGTH: Length = Length::const_px(100.);

        match len_req {
            LenReq::MinContent | LenReq::MaxContent => DEFAULT_LENGTH,
            LenReq::FitContent(space) => space,
        }
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, size: Size) {
        ctx.set_clip_path(size.to_rect());

        let offset_of_anchor_re_viewport = self.scroll_offset_from_anchor();

        let mut total_children_length = 0.;
        let mut total_children_count = 0_usize;

        // Calculate the sizes of all children
        self.virtual_list.model_mut().clear();
        for (idx, child) in &mut self.items {
            // A child left outside the loaded range while the driver had not yet removed it was
            // stashed below; it is measured again here and stashed again if still outside.
            ctx.set_stashed(child, false);
            let auto_size = SizeDef::fit(size).with(self.direction.axis(), LenDef::MaxContent);
            let child_size = ctx.compute_size(child, auto_size, size.into());
            ctx.run_layout(child, child_size);
            let child_length = child_size.get_coord(self.direction.axis());
            self.virtual_list.model_mut().set_extent(*idx, child_length);
            total_children_length += child_length;
            total_children_count += 1;
        }

        if total_children_length != 0. && total_children_count != 0 {
            self.virtual_list
                .model_mut()
                .set_default_extent(total_children_length / total_children_count as f64);
        }

        let main_axis_length = size.get_coord(self.direction.axis());
        let start_at = self.start_at * main_axis_length;
        let end_at = self.end_at * main_axis_length;
        self.virtual_list.set_viewport_extent(end_at - start_at);
        // The overscan also covers the parts of the widget outside the list's own viewport.
        let (before, after) = self.overscan;
        self.virtual_list.set_overscan(
            main_axis_length * before + start_at,
            main_axis_length * (after + 1.) - end_at,
        );

        let offset_of_anchor = self.virtual_list.offset_of(self.anchor_index);
        self.virtual_list
            .set_scroll_offset(offset_of_anchor_re_viewport + offset_of_anchor);
        self.virtual_list.clamp_scroll_to_content();
        self.max_scroll_offset = (self.virtual_list.viewport_strip().content_extent
            - self.virtual_list.viewport_extent())
        .max(0.0);

        // The length of an item that isn't loaded is a guess, so the others would move once it is.
        let mut in_viewport = self.virtual_list.viewport_range();
        let first = in_viewport.start;
        self.anchor_index = in_viewport
            .find(|idx| self.items.contains_key(idx))
            .unwrap_or(first);
        let to_new_anchor = self.virtual_list.offset_of(self.anchor_index) - offset_of_anchor;
        let pixels = (self.anchor_position + to_new_anchor) * ctx.scale_factor();
        self.anchor_position = (pixels - pixels.round()) / ctx.scale_factor();

        // We only send an updated request if the driver has actioned the previous request, or seems
        // to have lost it.
        if (self.action_handled || self.missed_actions_count >= MANY_MISSED)
            && self.active_range != self.virtual_list.materialized_range()
        {
            ctx.submit_action::<VirtualScrollAction>(VirtualScrollAction::Fetch(
                VirtualScrollFetchAction {
                    old_active: self.active_range.clone(),
                    target: self.virtual_list.materialized_range(),
                },
            ));
            self.action_handled = false;
        }

        // place children
        let offset_of_anchor = self.virtual_list.offset_of(self.anchor_index);
        for (idx, child) in &mut self.items {
            if self.virtual_list.materialized_range().contains(idx) {
                let pos =
                    self.virtual_list.offset_of(*idx) - offset_of_anchor + self.anchor_position;
                let placed_pos = if self.direction.is_reverse() {
                    -pos - self.virtual_list.extent_of(*idx)
                } else {
                    pos
                };
                ctx.place_child(child, self.direction.axis().pack_point(placed_pos, 0.));
            } else {
                ctx.set_stashed(child, true);
            }
        }
    }

    fn compose(&mut self, ctx: &mut ComposeCtx<'_>) {
        let content_length = ctx.content_box().size().get_coord(self.direction.axis());
        let offset = self.translation_along_axis(content_length);
        let mut translation = self.direction.axis().pack_vec2(offset, 0.);
        if !self.scrolling {
            let mut ends = [Some(0), self.virtual_list.len().checked_sub(1)];
            if self.direction.is_reverse() {
                ends.reverse();
            }
            let [first, last] = ends.map(|idx| {
                idx.filter(|idx| self.active_range.contains(idx))
                    .and_then(|idx| self.items.get(&idx))
            });
            // Rounded once for all of them, so that neighbors stay together.
            translation = ctx.snap_scroll_translation(translation, first, last);
        }
        for idx in self.active_range.clone() {
            if let Some(child) = self.items.get_mut(&idx) {
                ctx.set_animated_child_scroll_translation(child, translation);
            }
        }

        let range_in_viewport = self.virtual_list.viewport_range();
        if std::mem::replace(&mut self.range_in_viewport, range_in_viewport.clone())
            != range_in_viewport
        {
            ctx.submit_action::<VirtualScrollAction>(VirtualScrollAction::Scroll(
                VirtualScrollScrollAction { range_in_viewport },
            ));
        }
    }

    fn paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        _painter: &mut Painter<'_>,
    ) {
        // We run these checks in `paint` as they are outside of the pass-based fixedpoint loop
        if !self.action_handled {
            if self.missed_actions_count == 0 {
                tracing::warn!(
                    "VirtualScroll got to painting without its action (i.e. it's request for items to be loaded) being handled.\n\
                    This means that there was a delay in handling its action for some reason.\n\
                    Maybe your driver only handles one action at a time?"
                );
            }
            self.missed_actions_count = self.missed_actions_count.saturating_add(1);
            if self.missed_actions_count == MANY_MISSED {
                tracing::error!(
                    "VirtualScroll's action is being missed repeatedly, and is sent again.\n\
                    Note that to handle an action, you must call `VirtualScroll::will_handle_action` with the action."
                );
            }
        }
    }

    fn post_paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let outline = *props.get::<Outline>(ctx.property_cache());
        outline.paint_in_area(ctx, painter);
    }

    fn accessibility_role(&self) -> accesskit::Role {
        accesskit::Role::ScrollView
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut accesskit::Node,
    ) {
        node.set_clips_children();
        node.set_orientation(match self.direction.axis() {
            Axis::Horizontal => accesskit::Orientation::Horizontal,
            Axis::Vertical => accesskit::Orientation::Vertical,
        });
        // Even when we support infinite scroll in both directions, we need
        // to set the scroll position somehow, so the platform adapter can know when
        // scrolling happened and fire the appropriate platform event;
        // this is particularly important on Android. Here, we assume that
        // in practice, the anchor index is in range for an f64.
        // TBD: Is there a better way to do this?
        if self.anchor_index != 0 && self.anchor_index != usize::MAX {
            let pos = (self.anchor_index as f64) * self.virtual_list.model().default_extent()
                + self.scroll_offset_from_anchor();
            match self.direction.axis() {
                Axis::Horizontal => node.set_scroll_x(pos),
                Axis::Vertical => node.set_scroll_y(pos),
            }
        }
        // not at top
        if self.anchor_index != 0 || self.scroll_offset_from_anchor() > 0. {
            node.add_action(match self.direction {
                ScrollDirection::TopToBottom => accesskit::Action::ScrollUp,
                ScrollDirection::BottomToTop => accesskit::Action::ScrollDown,
                ScrollDirection::LeftToRight => accesskit::Action::ScrollLeft,
                ScrollDirection::RightToLeft => accesskit::Action::ScrollRight,
            });
        }
        let viewport = self.virtual_list.viewport_strip();
        let at_end = viewport.end == self.virtual_list.len()
            && viewport.content_extent
                - viewport.after_extent
                - self.virtual_list.scroll_offset()
                - self.virtual_list.viewport_extent()
                != 0.;
        if !at_end {
            node.add_action(match self.direction {
                ScrollDirection::TopToBottom => accesskit::Action::ScrollDown,
                ScrollDirection::BottomToTop => accesskit::Action::ScrollUp,
                ScrollDirection::LeftToRight => accesskit::Action::ScrollRight,
                ScrollDirection::RightToLeft => accesskit::Action::ScrollLeft,
            });
        }
        node.add_child_action(accesskit::Action::ScrollIntoView);
    }

    fn children_ids(&self) -> ChildrenIds {
        self.items.values().map(|pod| pod.id()).collect()
    }

    fn accepts_text_input(&self) -> bool {
        false
    }

    fn accepts_focus(&self) -> bool {
        // Our focus behaviour is not carefully designed.
        // There are a few things to consider:
        // - We want this widget to accept e.g. pagedown events, even when there is no focusable child
        // - We want the keyboard focus to be able to "escape" the virtual list, rather than be trapped.
        // See also the caveat in the main docs for this widget.
        // It defaults to true to allow PageDown events to be handled; a list whose descendants
        // take focus can opt out, since their unhandled key events still bubble here.
        self.focusable
    }

    fn direction_use(&self, _ctx: &QueryCtx<'_>, direction: FocusDirection) -> DirectionUse {
        let offset = self.virtual_list.scroll_offset();
        let last = self.virtual_list.len().saturating_sub(1);
        let (hidden, end) = if direction.is_forward() != self.direction.is_reverse() {
            (self.max_scroll_offset - offset, last)
        } else {
            (offset, 0)
        };
        if direction.axis() != self.direction.axis() {
            DirectionUse::MoveFocus
        } else if hidden > MIN_HIDDEN {
            DirectionUse::Scroll
        } else if !self.action_handled && !self.items.contains_key(&end) {
            DirectionUse::AwaitMore
        } else {
            DirectionUse::MoveFocus
        }
    }

    // TODO: Optimise using binary search?
    // fn find_widget_under_pointer(..);

    fn get_debug_text(&self) -> Option<String> {
        Some(format!("{self:#?}"))
    }
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use crate::core::{Handled, NewWidget, Widget, WidgetId, WidgetMut, WidgetTag};
    use crate::kurbo::Vec2;
    use crate::layout::AsUnit;
    use crate::parley::StyleProperty;
    use crate::properties::Dimensions;
    use crate::testing::{TestHarness, TestHarnessParams, assert_render_snapshot};
    use crate::theme::test_property_set;
    use crate::widgets::{Button, Flex, Label, Portal, SizedBox};

    use super::*;

    #[test]
    fn sensible_driver() {
        let widget = VirtualScroll::new(0, usize::MAX).prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (100, 200));
        let virtual_scroll_tag = harness.root_tag();
        let virtual_scroll_id = harness.root_id();
        fn driver(action: VirtualScrollFetchAction, mut scroll: WidgetMut<'_, VirtualScroll>) {
            VirtualScroll::will_handle_action(&mut scroll, &action);
            for idx in action.old_active.clone() {
                if !action.target.contains(&idx) {
                    VirtualScroll::remove_child(&mut scroll, idx);
                }
            }
            for idx in action.target {
                if !action.old_active.contains(&idx) {
                    VirtualScroll::add_child(
                        &mut scroll,
                        idx,
                        NewWidget::new(
                            Label::new(format!("{idx}")).with_style(StyleProperty::FontSize(30.)),
                        )
                        .erased(),
                    );
                }
            }
        }

        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        assert_render_snapshot!(harness, "virtual_scroll_basic");
        harness.edit_root_widget(|mut scroll| {
            VirtualScroll::scroll_to(&mut scroll, 100);
        });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        assert_render_snapshot!(harness, "virtual_scroll_moved");
        harness.mouse_move_to(virtual_scroll_tag);
        harness.mouse_wheel(Vec2 { x: 0., y: 25. });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        assert_render_snapshot!(harness, "virtual_scroll_scrolled");
    }

    #[test]
    fn a_request_that_is_not_answered_is_sent_again() {
        let list = VirtualScroll::new(0, 100).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), list, (100, 200));
        let mut requests = |frames| {
            for _ in 0..frames {
                harness.edit_root_widget(|mut list| list.ctx.request_render());
                let _ = harness.redraw();
            }
            harness.edit_root_widget(|mut list| list.ctx.request_layout());
            let actions = std::iter::from_fn(|| harness.pop_action::<VirtualScrollAction>());
            let is_request =
                |action: &VirtualScrollAction| matches!(action, VirtualScrollAction::Fetch(_));
            actions.filter(|(action, _)| is_request(action)).count()
        };
        assert_eq!([requests(1), requests(1)], [1, 0]);
        assert_eq!(requests(MANY_MISSED), 1);
    }

    #[test]
    fn unfocusable_list_is_named_and_scrolls_from_focused_descendant() {
        use crate::core::{TextEvent, WidgetTag};
        use crate::properties::AccessibleLabel;
        use crate::widgets::Button;

        let scroll_tag = WidgetTag::named("results");
        let widget = NewWidget::new(VirtualScroll::new(0, 50).with_focusable(false))
            .with_tag(scroll_tag)
            .with_props(AccessibleLabel::new("Results"));

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (100, 200));
        let virtual_scroll_id = harness.root_id();
        let virtual_scroll_tag = harness.root_tag();
        fn driver(action: VirtualScrollFetchAction, mut scroll: WidgetMut<'_, VirtualScroll>) {
            VirtualScroll::will_handle_action(&mut scroll, &action);
            for idx in action.old_active.clone() {
                if !action.target.contains(&idx) {
                    VirtualScroll::remove_child(&mut scroll, idx);
                }
            }
            for idx in action.target {
                if !action.old_active.contains(&idx) {
                    VirtualScroll::add_child(
                        &mut scroll,
                        idx,
                        NewWidget::new(Button::with_text(format!("{idx}"))).erased(),
                    );
                }
            }
        }
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        let _ = harness.render();

        let node = harness.access_node(virtual_scroll_tag).unwrap();
        assert_eq!(node.data().label(), Some("Results"));
        assert!(!node.data().supports_action(accesskit::Action::Focus));
        assert!(!node.data().supports_action(accesskit::Action::ScrollUp));

        // Tab skips the list and lands on its first item.
        harness.press_tab_key(false);
        let focused = harness.focused_widget_id();
        assert!(focused.is_some());
        assert_ne!(focused, Some(virtual_scroll_id));

        // Keys the item leaves unhandled bubble up and scroll the list.
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::PageDown)));
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        let _ = harness.render();
        let node = harness.access_node(virtual_scroll_tag).unwrap();
        assert!(node.data().supports_action(accesskit::Action::ScrollUp));

        harness.edit_widget(scroll_tag, |mut scroll| {
            VirtualScroll::set_focusable(&mut scroll, true);
            scroll.remove_prop::<AccessibleLabel>();
        });
        let _ = harness.render();
        let node = harness.access_node(virtual_scroll_tag).unwrap();
        assert!(node.data().supports_action(accesskit::Action::Focus));
        assert_eq!(node.data().label(), None);
    }

    #[test]
    fn overscan_bounds_the_loaded_items_and_items_scroll_just_into_view() {
        use crate::layout::AsUnit;
        use crate::widgets::SizedBox;

        fn driver(action: VirtualScrollFetchAction, mut scroll: WidgetMut<'_, VirtualScroll>) {
            VirtualScroll::will_handle_action(&mut scroll, &action);
            for idx in action.old_active.clone() {
                if !action.target.contains(&idx) {
                    VirtualScroll::remove_child(&mut scroll, idx);
                }
            }
            for idx in action.target {
                if !action.old_active.contains(&idx) {
                    VirtualScroll::add_child(
                        &mut scroll,
                        idx,
                        NewWidget::new(SizedBox::empty().height(20.px())).erased(),
                    );
                }
            }
        }
        // Ten 20px items fill the 200px viewport.
        let loaded = |scroll: VirtualScroll, anchor: usize| {
            let mut harness =
                TestHarness::create_with_size(test_property_set(), scroll.prepare(), (100, 200));
            let virtual_scroll_id = harness.root_id();
            drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
            harness.edit_root_widget(|mut scroll| VirtualScroll::scroll_to(&mut scroll, anchor));
            drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
            let scroll = harness.root_widget();
            (scroll.active_range.clone(), scroll.len())
        };

        // By default one viewport stays loaded before and two after.
        let (range, len) = loaded(VirtualScroll::new(0, 100), 40);
        assert_eq!((range, len), (30..70, 40));
        // Only the items in view.
        let (range, len) = loaded(VirtualScroll::new(0, 100).with_overscan(0., 0.), 40);
        assert_eq!((range, len), (40..50, 10));
        // One item either side.
        let (range, len) = loaded(VirtualScroll::new(0, 100).with_overscan(0.1, 0.1), 40);
        assert_eq!((range, len), (39..51, 12));
        // Negative overscan counts as none.
        let (range, _) = loaded(VirtualScroll::new(0, 100).with_overscan(-1., -1.), 40);
        assert_eq!(range, 40..50);

        // Bringing an item into view scrolls only as far as it needs.
        let mut harness = TestHarness::create_with_size(
            test_property_set(),
            VirtualScroll::new(40, 100).with_overscan(0., 0.).prepare(),
            (100, 200),
        );
        let virtual_scroll_id = harness.root_id();
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        harness.edit_root_widget(|mut scroll| {
            VirtualScroll::scroll_into_view(&mut scroll, 45, ScrollAlign::Nearest);
        });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        assert_eq!(harness.root_widget().active_range, 40..50);
        harness.edit_root_widget(|mut scroll| {
            VirtualScroll::scroll_into_view(&mut scroll, 52, ScrollAlign::Nearest);
        });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        assert_eq!(harness.root_widget().active_range, 43..53);
        harness.edit_root_widget(|mut scroll| {
            VirtualScroll::scroll_into_view(&mut scroll, 10, ScrollAlign::Nearest);
        });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        assert_eq!(harness.root_widget().active_range, 10..20);
        // Bringing an item to the middle leaves part of an item past either edge.
        harness.edit_root_widget(|mut scroll| {
            VirtualScroll::scroll_into_view(&mut scroll, 45, ScrollAlign::Center);
        });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        assert_eq!(harness.root_widget().active_range, 40..51);

        // A relayout before the driver catches up measures the children it stashed again.
        let mut harness = TestHarness::create_with_size(
            test_property_set(),
            VirtualScroll::new(0, 100).with_overscan(0., 0.).prepare(),
            (100, 200),
        );
        let virtual_scroll_id = harness.root_id();
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        harness.edit_root_widget(|mut scroll| {
            VirtualScroll::scroll_into_view(&mut scroll, 60, ScrollAlign::Nearest);
        });
        let _ = harness.render();
        harness.edit_root_widget(|mut scroll| VirtualScroll::set_overscan(&mut scroll, 0.1, 0.1));
        let _ = harness.render();
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        assert_eq!(harness.root_widget().active_range, 50..62);

        // Changing it at runtime reloads.
        let mut harness = TestHarness::create_with_size(
            test_property_set(),
            VirtualScroll::new(40, 100).prepare(),
            (100, 200),
        );
        let virtual_scroll_id = harness.root_id();
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        harness.edit_root_widget(|mut scroll| VirtualScroll::set_overscan(&mut scroll, 0., 0.));
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        assert_eq!(harness.root_widget().len(), 10);
    }

    #[test]
    fn wheel_is_kept_while_the_list_moves_and_passed_on_at_its_ends() {
        use crate::core::{PointerEvent, PointerScrollEvent, PointerState, ScrollDelta};
        use crate::dpi::PhysicalPosition;
        use crate::testing::PRIMARY_MOUSE;

        let mut harness = TestHarness::create_with_size(
            test_property_set(),
            VirtualScroll::new(0, 20).prepare(),
            (100, 200),
        );
        let virtual_scroll_id = harness.root_id();
        drive_to_fixpoint(&mut harness, virtual_scroll_id, load_squares);
        harness.mouse_move_to(harness.root_tag());
        let wheel = |harness: &mut TestHarness<VirtualScroll>, y: f64| {
            let handled = harness.process_pointer_event(PointerEvent::Scroll(PointerScrollEvent {
                pointer: PRIMARY_MOUSE,
                delta: ScrollDelta::PixelDelta(PhysicalPosition { x: 0., y }),
                state: PointerState::default(),
            }));
            drive_to_fixpoint(harness, virtual_scroll_id, load_squares);
            handled
        };
        // At the start, scrolling back has nowhere to go.
        assert_eq!(wheel(&mut harness, 30.), Handled::No);
        assert_eq!(wheel(&mut harness, -30.), Handled::Yes);
        // Past the end, scrolling on has nowhere to go.
        assert_eq!(wheel(&mut harness, -1000.), Handled::Yes);
        assert_eq!(wheel(&mut harness, -30.), Handled::No);
        assert_eq!(wheel(&mut harness, 30.), Handled::Yes);
    }

    const ROWS: usize = 12;
    const DIRECTIONS: [ScrollDirection; 2] =
        [ScrollDirection::TopToBottom, ScrollDirection::BottomToTop];

    /// A list of buttons of unlike heights, all of them loaded once it is driven.
    fn list_of_buttons(direction: ScrollDirection) -> VirtualScroll {
        VirtualScroll::new(0, ROWS)
            .with_direction(direction)
            .with_overscan(20., 20.)
    }

    fn row_height(idx: usize) -> f64 {
        [20., 27.3, 34.][idx % 3]
    }

    /// Loads what `make_row` returns for each row that `list` asks for, and removes the others.
    fn drive_list(
        harness: &mut TestHarness<impl Widget>,
        list: WidgetTag<VirtualScroll>,
        make_row: impl Fn(usize) -> NewWidget<dyn Widget>,
    ) {
        while let Some((action, _)) = harness.pop_action::<VirtualScrollAction>() {
            let VirtualScrollAction::Fetch(action) = action else {
                continue;
            };
            harness.edit_widget(list, |mut scroll| {
                VirtualScroll::will_handle_action(&mut scroll, &action);
                for idx in action.old_active.clone() {
                    if !action.target.contains(&idx) {
                        VirtualScroll::remove_child(&mut scroll, idx);
                    }
                }
                for idx in action.target {
                    if !action.old_active.contains(&idx) {
                        VirtualScroll::add_child(&mut scroll, idx, make_row(idx));
                    }
                }
            });
        }
    }

    /// Focuses each of the controls, down, up and in leaps, and checks that it shows with room
    /// around it in a window of this height.
    fn focus_each(
        harness: &mut TestHarness<impl Widget>,
        controls: &[WidgetTag<Button>],
        height: u32,
    ) {
        const ROOM: f64 = 8.;
        // The window and each edge are rounded to device pixels.
        const ROUNDING: f64 = 1.5;
        let height = f64::from(height);
        let count = controls.len();
        let down = 0..count;
        let up = (0..count).rev();
        let leaps = (0..count).map(|index| index * 5 % count);
        for index in down.chain(up).chain(leaps) {
            let id = harness.get_widget(controls[index]).id();
            harness.process_access_event(accesskit::ActionRequest {
                action: accesskit::Action::Focus,
                target_tree: accesskit::TreeId::ROOT,
                target_node: id.to_raw().into(),
                data: None,
            });
            let Range { start: y0, end: y1 } = drawn_at(harness, id);
            // At either end of the content there is less room.
            let row = index / (count / ROWS);
            let room = if row == 0 || row == ROWS - 1 {
                0.
            } else {
                ROOM
            };
            assert!(
                y0 >= room - ROUNDING && y1 <= height - room + ROUNDING,
                "{index} from {y0} to {y1} in {height}"
            );
        }
    }

    #[test]
    fn a_focused_row_shows_whole_wherever_the_list_is() {
        const HEIGHT: u32 = 95;
        for direction in DIRECTIONS {
            for scale in [1., 1.25, 1.5] {
                let list = WidgetTag::unique();
                let buttons = [(); ROWS].map(|_| WidgetTag::unique());
                let make_row = |idx: usize| {
                    let size = Dimensions::fixed(60.px(), row_height(idx).px());
                    let button = Button::with_text("go").prepare().with_tag(buttons[idx]);
                    button.with_props(size).erased()
                };
                let widget = list_of_buttons(direction).prepare().with_tag(list);
                let params = TestHarnessParams::default()
                    .with_size((100, HEIGHT))
                    .with_scale(scale);
                let mut harness = TestHarness::create_with(test_property_set(), widget, params);
                drive_list(&mut harness, list, make_row);
                focus_each(&mut harness, &buttons, HEIGHT);
            }
        }
    }

    /// Where the widget is drawn in the window, from its top to its bottom.
    fn drawn_at(harness: &TestHarness<impl Widget>, id: WidgetId) -> Range<f64> {
        let widget = harness.get_widget_with_id(id);
        let ctx = widget.ctx();
        let rect = ctx.window_transform().transform_rect_bbox(ctx.border_box());
        rect.y0..rect.y1
    }

    #[test]
    fn rows_that_load_before_a_focused_one_dont_move_it_out_of_sight() {
        const HEIGHT: u32 = 130;
        const START: usize = 30;
        for direction in DIRECTIONS {
            let list = WidgetTag::unique();
            let loaded = RefCell::new(BTreeMap::new());
            let make_row = |idx: usize| {
                let size = Dimensions::fixed(60.px(), [36., 41.3, 47., 61.][idx % 4].px());
                let button = Button::with_text("go").prepare().with_props(size);
                loaded.borrow_mut().insert(idx, button.id());
                button.erased()
            };
            // Little more than what shows is loaded.
            let widget = VirtualScroll::new(START, 2 * START)
                .with_direction(direction)
                .with_overscan(0.2, 0.2);
            let widget = widget.prepare().with_tag(list);
            let mut harness =
                TestHarness::create_with_size(test_property_set(), widget, (100, HEIGHT));
            drive_list(&mut harness, list, make_row);
            for _ in 0..START {
                let (idx, first) = loaded
                    .borrow()
                    .first_key_value()
                    .map(|(i, id)| (*i, *id))
                    .unwrap();
                harness.process_access_event(accesskit::ActionRequest {
                    action: accesskit::Action::Focus,
                    target_tree: accesskit::TreeId::ROOT,
                    target_node: first.to_raw().into(),
                    data: None,
                });
                drive_list(&mut harness, list, make_row);
                let drawn = drawn_at(&harness, first);
                assert!(
                    drawn.start >= -1. && drawn.end <= f64::from(HEIGHT) + 1.,
                    "{idx} at {drawn:?}"
                );
            }
            // Each of them had the one before it loaded.
            assert_eq!(loaded.borrow().first_key_value().unwrap().0, &0);
        }
    }

    #[test]
    fn a_row_is_scrolled_to_by_whole_pixels() {
        const HEIGHT: u32 = 95;
        for direction in DIRECTIONS {
            for scale in [1., 1.25, 1.5] {
                let list = WidgetTag::unique();
                let buttons = [(); ROWS].map(|_| WidgetTag::unique());
                let make_row = |idx: usize| {
                    let size = Dimensions::fixed(60.px(), row_height(idx).px());
                    let button = Button::with_text("go").prepare().with_tag(buttons[idx]);
                    button.with_props(size).erased()
                };
                let widget = list_of_buttons(direction).prepare().with_tag(list);
                let params = TestHarnessParams::default()
                    .with_size((100, HEIGHT))
                    .with_scale(scale);
                let mut harness = TestHarness::create_with(test_property_set(), widget, params);
                drive_list(&mut harness, list, make_row);
                for scroll_by in [0.3, 0.6, 7.4, 31.7, 58.2] {
                    for tag in buttons {
                        harness.mouse_move((10., 10.));
                        harness.mouse_wheel(Vec2::new(0., scroll_by));
                        harness.scroll_into_view(tag);
                        let drawn = drawn_at(&harness, harness.get_widget(tag).id());
                        let view = drawn_at(&harness, harness.get_widget(list).id());
                        assert!(
                            drawn.start > view.start - 1e-6 && drawn.end < view.end + 1e-6,
                            "{drawn:?} in {view:?} at {scale}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_list_scrolled_to_an_end_shows_its_edge_at_the_edge_of_the_view() {
        for direction in [
            ScrollDirection::TopToBottom,
            ScrollDirection::BottomToTop,
            ScrollDirection::LeftToRight,
            ScrollDirection::RightToLeft,
        ] {
            let axis = direction.axis();
            let size: Size = axis.pack_size(131., 90.);
            for scale in [1., 1.25, 1.5] {
                let list = WidgetTag::unique();
                let loaded = RefCell::new(BTreeMap::new());
                let make_row = |idx: usize| {
                    let (width, height) = axis.pack_xy([36., 41.5, 47., 61.][idx % 4], 60.);
                    let row = SizedBox::empty().size(width.px(), height.px()).prepare();
                    loaded.borrow_mut().insert(idx, row.id());
                    row.erased()
                };
                // Little more than what shows is loaded.
                let widget = VirtualScroll::new(ROWS, 2 * ROWS)
                    .with_direction(direction)
                    .with_overscan(0.2, 0.2);
                let params = TestHarnessParams::default()
                    .with_size((size.width as u32, size.height as u32))
                    .with_scale(scale);
                let widget = widget.prepare().with_tag(list);
                let mut harness = TestHarness::create_with(test_property_set(), widget, params);
                drive_list(&mut harness, list, make_row);

                let (mut first, mut last) = (0, 2 * ROWS - 1);
                if direction.is_reverse() {
                    std::mem::swap(&mut first, &mut last);
                }
                let edges = |harness: &TestHarness<_>, id: WidgetId| {
                    let widget = harness.get_widget_with_id(id);
                    let ctx = widget.ctx();
                    let rect = ctx.window_transform().transform_rect_bbox(ctx.border_box());
                    rect.get_coords(axis)
                };
                for step in 0..10 {
                    // To one end and then to the other, past rows of which only the mean length
                    // is known.
                    for toward in [1., -1.] {
                        for delta in [37.3 * f64::from(step)].into_iter().chain([200.; 2 * ROWS]) {
                            harness.mouse_move((10., 10.));
                            harness.mouse_wheel(axis.pack_vec2(toward * delta, 0.));
                            drive_list(&mut harness, list, make_row);
                        }
                        let view = edges(&harness, harness.get_widget(list).id());
                        let gap = if toward > 0. {
                            edges(&harness, loaded.borrow()[&first]).0 - view.0
                        } else {
                            edges(&harness, loaded.borrow()[&last]).1 - view.1
                        };
                        assert!(
                            gap.abs() < 1e-6,
                            "{gap} at {scale}, {direction:?}, step {step}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_list_begins_where_it_is_told_to() {
        const HEIGHT: u32 = 100;
        for (direction, expected) in [
            (ScrollDirection::TopToBottom, 20.0..40.),
            (ScrollDirection::BottomToTop, 60.0..80.),
        ] {
            let list = WidgetTag::unique();
            let first = WidgetTag::unique();
            let make_row = |idx: usize| {
                let row = SizedBox::empty().size(60.px(), 20.px()).prepare();
                let row = if idx == 0 { row.with_tag(first) } else { row };
                row.erased()
            };
            let widget = list_of_buttons(direction).with_start_end(0.2, 0.9);
            let widget = widget.prepare().with_tag(list);
            let mut harness =
                TestHarness::create_with_size(test_property_set(), widget, (100, HEIGHT));
            drive_list(&mut harness, list, make_row);
            let first = harness.get_widget(first).id();
            assert_eq!(drawn_at(&harness, first), expected);

            // It is in sight already, so this moves nothing.
            harness.process_access_event(accesskit::ActionRequest {
                action: accesskit::Action::ScrollIntoView,
                target_tree: accesskit::TreeId::ROOT,
                target_node: first.to_raw().into(),
                data: None,
            });
            assert_eq!(drawn_at(&harness, first), expected);
        }
    }

    #[test]
    fn a_focused_row_shows_in_the_view_around_the_list() {
        for (list_height, height) in [(95., 70), (95., 100), (80., 160)] {
            for direction in DIRECTIONS {
                for scale in [1., 1.25, 1.5] {
                    let list = WidgetTag::unique();
                    let buttons = [(); ROWS].map(|_| WidgetTag::unique());
                    let make_row = |idx: usize| {
                        let size = Dimensions::fixed(60.px(), row_height(idx).px());
                        let button = Button::with_text("go").prepare().with_tag(buttons[idx]);
                        button.with_props(size).erased()
                    };
                    let block = |height: f64| SizedBox::empty().height(height.px()).prepare();
                    let content = Flex::column()
                        .with_fixed(block(130.3))
                        .with_fixed(
                            list_of_buttons(direction)
                                .prepare()
                                .with_tag(list)
                                .with_props(Dimensions::fixed(80.px(), list_height.px())),
                        )
                        .with_fixed(block(170.));
                    let widget = Portal::new(content.prepare()).prepare();
                    let params = TestHarnessParams::default()
                        .with_size((100, height))
                        .with_scale(scale);
                    let mut harness = TestHarness::create_with(test_property_set(), widget, params);
                    drive_list(&mut harness, list, make_row);
                    focus_each(&mut harness, &buttons, height);
                }
            }
        }
    }

    #[test]
    fn a_focused_control_in_a_view_in_a_row_shows() {
        const HEIGHT: u32 = 120;
        const IN_ROW: usize = 3;
        for direction in DIRECTIONS {
            for scale in [1., 1.25, 1.5] {
                let list = WidgetTag::unique();
                let buttons = [(); IN_ROW * ROWS].map(|_| WidgetTag::unique());
                let make_row = |idx: usize| {
                    let mut content = Flex::column();
                    for tag in &buttons[idx * IN_ROW..][..IN_ROW] {
                        let size = Dimensions::fixed(60.px(), row_height(idx).px());
                        let button = Button::with_text("go").prepare().with_tag(*tag);
                        content = content.with_fixed(button.with_props(size));
                    }
                    let size = Dimensions::fixed(80.px(), (row_height(idx) + 25.).px());
                    let row = Portal::new(content.prepare()).prepare();
                    row.with_props(size).erased()
                };
                let widget = list_of_buttons(direction).prepare().with_tag(list);
                let params = TestHarnessParams::default()
                    .with_size((100, HEIGHT))
                    .with_scale(scale);
                let mut harness = TestHarness::create_with(test_property_set(), widget, params);
                drive_list(&mut harness, list, make_row);
                focus_each(&mut harness, &buttons, HEIGHT);
            }
        }
    }

    /// Handles a fetch action by loading squares with 20 pixel long sides.
    fn load_squares(action: VirtualScrollFetchAction, mut scroll: WidgetMut<'_, VirtualScroll>) {
        VirtualScroll::will_handle_action(&mut scroll, &action);
        for idx in action.old_active.clone() {
            if !action.target.contains(&idx) {
                VirtualScroll::remove_child(&mut scroll, idx);
            }
        }
        for idx in action.target {
            if !action.old_active.contains(&idx) {
                let item = SizedBox::empty().size(20.px(), 20.px()).prepare();
                VirtualScroll::add_child(&mut scroll, idx, item.erased());
            }
        }
    }

    #[test]
    fn arrow_keys_and_scroll_actions_move_along_the_list_until_its_end() {
        use accesskit::{Action, ActionRequest, TreeId};

        fn scroll_offset(harness: &TestHarness<VirtualScroll>) -> f64 {
            harness.root_widget().inner().virtual_list.scroll_offset()
        }

        const VERTICAL: [(NamedKey, Action); 2] = [
            (NamedKey::ArrowDown, Action::ScrollDown),
            (NamedKey::ArrowUp, Action::ScrollUp),
        ];
        const HORIZONTAL: [(NamedKey, Action); 2] = [
            (NamedKey::ArrowRight, Action::ScrollRight),
            (NamedKey::ArrowLeft, Action::ScrollLeft),
        ];
        let [down, up] = VERTICAL;
        let [right, left] = HORIZONTAL;
        for (direction, on, back, other_axis) in [
            (ScrollDirection::TopToBottom, down, up, HORIZONTAL),
            (ScrollDirection::BottomToTop, up, down, HORIZONTAL),
            (ScrollDirection::LeftToRight, right, left, VERTICAL),
            (ScrollDirection::RightToLeft, left, right, VERTICAL),
        ] {
            let list = VirtualScroll::new(0, 20).with_direction(direction);
            let mut harness =
                TestHarness::create_with_size(test_property_set(), list.prepare(), (200, 200));
            let list_id = harness.root_id();
            drive_to_fixpoint(&mut harness, list_id, load_squares);
            harness.focus_on(harness.root_tag());

            let press = |harness: &mut TestHarness<VirtualScroll>, key| {
                let handled = harness.process_text_event(TextEvent::key_down(Key::Named(key)));
                drive_to_fixpoint(harness, list_id, load_squares);
                handled
            };
            let request = |harness: &mut TestHarness<VirtualScroll>, action| {
                harness.process_access_event(ActionRequest {
                    action,
                    target_tree: TreeId::ROOT,
                    target_node: list_id.into(),
                    data: None,
                });
                drive_to_fixpoint(harness, list_id, load_squares);
            };

            assert_eq!(press(&mut harness, back.0), Handled::No, "{direction:?}");
            assert_eq!(press(&mut harness, on.0), Handled::Yes, "{direction:?}");
            assert_eq!(scroll_offset(&harness), 20., "{direction:?}");
            request(&mut harness, on.1);
            assert_eq!(scroll_offset(&harness), 40., "{direction:?}");
            for (key, action) in other_axis {
                assert_eq!(press(&mut harness, key), Handled::No, "{direction:?}");
                request(&mut harness, action);
                assert_eq!(scroll_offset(&harness), 40., "{direction:?}, {action:?}");
            }
            request(&mut harness, back.1);
            assert_eq!(press(&mut harness, back.0), Handled::Yes, "{direction:?}");
            assert_eq!(scroll_offset(&harness), 0., "{direction:?}");

            assert_eq!(
                press(&mut harness, NamedKey::PageDown),
                Handled::Yes,
                "{direction:?}"
            );
            assert_eq!(scroll_offset(&harness), 200., "{direction:?}");
            assert_eq!(press(&mut harness, on.0), Handled::No, "{direction:?}");
        }
    }

    #[test]
    /// We shouldn't panic or loop if there are small gaps in the items provided by the driver.
    /// Again, this isn't valid code for a user to write, but we should just warn and deal with it
    fn small_gaps() {
        let widget = VirtualScroll::new(0, usize::MAX).prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (100, 200));
        let virtual_scroll_tag = harness.root_tag();
        let virtual_scroll_id = harness.root_id();
        fn driver(action: VirtualScrollFetchAction, mut scroll: WidgetMut<'_, VirtualScroll>) {
            VirtualScroll::will_handle_action(&mut scroll, &action);
            for idx in action.old_active.clone() {
                if !action.target.contains(&idx) {
                    VirtualScroll::remove_child(&mut scroll, idx);
                }
            }
            for idx in action.target {
                if !action.old_active.contains(&idx) && idx % 2 == 0 {
                    VirtualScroll::add_child(
                        &mut scroll,
                        idx,
                        NewWidget::new(
                            Label::new(format!("{idx}")).with_style(StyleProperty::FontSize(30.)),
                        )
                        .erased(),
                    );
                }
            }
        }

        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        harness.edit_root_widget(|mut scroll| {
            VirtualScroll::scroll_to(&mut scroll, 100);
        });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        harness.mouse_move_to(virtual_scroll_tag);
        harness.mouse_wheel(Vec2 { x: 0., y: 200. });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
    }

    #[test]
    /// We shouldn't panic or loop if there are big gaps in the items provided by the driver.
    /// Note that we don't test rendering in this case, because this is a driver which breaks our contract.
    fn big_gaps() {
        let widget = VirtualScroll::new(0, usize::MAX).prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (100, 200));
        let virtual_scroll_tag = harness.root_tag();
        let virtual_scroll_id = harness.root_id();
        fn driver(action: VirtualScrollFetchAction, mut scroll: WidgetMut<'_, VirtualScroll>) {
            VirtualScroll::will_handle_action(&mut scroll, &action);
            for idx in action.old_active.clone() {
                if !action.target.contains(&idx) {
                    VirtualScroll::remove_child(&mut scroll, idx);
                }
            }
            for idx in action.target {
                if !action.old_active.contains(&idx) && idx % 100 == 1 {
                    VirtualScroll::add_child(
                        &mut scroll,
                        idx,
                        NewWidget::new(
                            Label::new(format!("{idx}")).with_style(StyleProperty::FontSize(30.)),
                        )
                        .erased(),
                    );
                }
            }
        }

        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        harness.edit_root_widget(|mut scroll| {
            VirtualScroll::scroll_to(&mut scroll, 200);
        });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        harness.mouse_move_to(virtual_scroll_tag);
        harness.mouse_wheel(Vec2 { x: 0., y: 200. });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
    }

    #[test]
    /// We shouldn't panic or loop if the driver is very poorly written (doesn't set `valid_range` correctly)
    /// Note that we don't test rendering in this case, because this is a driver which breaks our contract.
    fn degenerate_driver() {
        let widget = VirtualScroll::new(0, usize::MAX).prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (100, 200));
        let virtual_scroll_tag = harness.root_tag();
        let virtual_scroll_id = harness.root_id();
        fn driver(action: VirtualScrollFetchAction, mut scroll: WidgetMut<'_, VirtualScroll>) {
            VirtualScroll::will_handle_action(&mut scroll, &action);
            for idx in action.old_active.clone() {
                if !action.target.contains(&idx) {
                    VirtualScroll::remove_child(&mut scroll, idx);
                }
            }
            for idx in action.target {
                if !action.old_active.contains(&idx) && idx < 5 {
                    VirtualScroll::add_child(
                        &mut scroll,
                        idx,
                        NewWidget::new(
                            Label::new(format!("{idx}")).with_style(StyleProperty::FontSize(30.)),
                        )
                        .erased(),
                    );
                }
            }
        }

        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        harness.edit_root_widget(|mut scroll| {
            VirtualScroll::scroll_to(&mut scroll, 200);
        });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        harness.mouse_move_to(virtual_scroll_tag);
        harness.mouse_wheel(Vec2 { x: 0., y: 200. });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
    }

    #[test]
    /// If there's a maximum to the valid range, we should behave in a sensible way.
    fn limited_down() {
        const MAX: usize = 10;
        let widget = VirtualScroll::new(100, MAX).prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (100, 200));
        let virtual_scroll_tag = harness.root_tag();
        let virtual_scroll_id = harness.root_id();
        fn driver(action: VirtualScrollFetchAction, mut scroll: WidgetMut<'_, VirtualScroll>) {
            VirtualScroll::will_handle_action(&mut scroll, &action);
            for idx in action.old_active.clone() {
                if !action.target.contains(&idx) {
                    VirtualScroll::remove_child(&mut scroll, idx);
                }
            }
            for idx in action.target {
                if !action.old_active.contains(&idx) {
                    assert!(
                        idx < MAX,
                        "Virtual Scroll controller should never request an invalid id. Requested {idx}"
                    );
                    VirtualScroll::add_child(
                        &mut scroll,
                        idx,
                        NewWidget::new(
                            Label::new(idx.to_string()).with_style(StyleProperty::FontSize(30.)),
                        )
                        .erased(),
                    );
                }
            }
        }

        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        // We are scrolled down as far as possible. This is hard to write a convincing code test for,
        // so validate it with code.
        assert_render_snapshot!(harness, "virtual_scroll_limited_up_bottom");
        let (original_range, original_scroll) = {
            let widget = harness.root_widget();
            tracing::debug!(widget = ?(&*widget));
            assert_eq!(
                widget.range_in_viewport.end, MAX,
                "Virtual Scroll controller should fix the last item to the end of the viewport"
            );
            (
                widget.active_range.clone(),
                widget.virtual_list.scroll_offset(),
            )
        };

        harness.mouse_move_to(virtual_scroll_tag);
        harness.mouse_wheel(Vec2 { x: 0., y: 40. });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);
        {
            let widget = harness.root_widget();
            tracing::debug!(widget = ?(&*widget));
            assert_ne!(widget.range_in_viewport.end, MAX);
            assert_eq!(widget.active_range, original_range);
        }
        harness.mouse_wheel(Vec2 { x: 0., y: -45. });
        drive_to_fixpoint(&mut harness, virtual_scroll_id, driver);

        assert_render_snapshot!(harness, "virtual_scroll_limited_up_bottom");
        {
            let widget = harness.root_widget();
            assert_eq!(widget.range_in_viewport.end, MAX);
            assert_eq!(
                widget.virtual_list.scroll_offset(),
                original_scroll,
                "Should be scrolled as far as possible (which is the same as we originally were)"
            );
        }
    }

    fn drive_to_fixpoint(
        harness: &mut TestHarness<VirtualScroll>,
        virtual_scroll_id: WidgetId,
        mut f: impl FnMut(VirtualScrollFetchAction, WidgetMut<'_, VirtualScroll>),
    ) {
        let mut iteration = 0;
        let mut old_active = None;
        loop {
            iteration += 1;
            if iteration > 1000 {
                panic!("Took too long to reach fixpoint");
            }
            let Some((action, id)) = harness.pop_action::<VirtualScrollAction>() else {
                break;
            };
            let VirtualScrollAction::Fetch(action) = action else {
                continue;
            };
            assert_eq!(
                id, virtual_scroll_id,
                "Only widget in tree should give action"
            );
            if let Some(old_active) = old_active.take() {
                assert_eq!(action.old_active, old_active);
            }
            old_active = Some(action.target.clone());
            assert_ne!(
                action.target, action.old_active,
                "Shouldn't have sent an update if the target hasn't changed"
            );

            harness.edit_root_widget(|scroll| {
                f(action, scroll);
            });
        }
    }
}
