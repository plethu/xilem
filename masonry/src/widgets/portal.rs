// Copyright 2020 the Xilem Authors and the Druid Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;
use std::ops::Range;

use accesskit::{Node, Role};
use tracing::{Span, trace_span};

use crate::core::{
    AccessCtx, AccessEvent, ChildrenIds, ComposeCtx, DirectionUse, EventCtx, FocusDirection,
    FromDynWidget, LayoutCtx, MeasureCtx, NewWidget, NoAction, PaintCtx, PointerEvent,
    PointerScrollEvent, PropertiesMut, PropertiesRef, Property, QueryCtx, RegisterCtx, TextEvent,
    Update, UpdateCtx, UsesProperty, Widget, WidgetId, WidgetMut, WidgetPod, scroll_step,
};
use crate::dpi::{LogicalPosition, PhysicalPosition};
use crate::imaging::Painter;
use crate::kurbo::{Axis, BezPath, Cap, Point, Rect, Size, Stroke, Vec2};
use crate::layout::{AsUnit, LayoutSize, LenDef, LenReq, Length, SizeDef};
use crate::peniko::Color;
use crate::properties::{AutoHideScrollBar, ContentColor, Outline, ScrollHint};
use crate::widgets::ScrollBar;
use crate::widgets::scroll_snap::ScrollSnap;

// TODO: make this configurable or move to theme
const SCROLLBAR_ANIM_OVER_MILLIS: f32 = 300.;

/// Content that sticks out by less than this, in logical pixels, isn't worth scrolling to.
pub(crate) const MIN_HIDDEN: f64 = 0.5;

// TODO - refactor - see https://github.com/linebender/xilem/issues/366
// TODO - rename "Portal" to "ScrollPortal"?
// TODO - Document which cases need request_layout, request_compose and request_render
// Conceptually, a Portal is a widget giving a restricted view of a child widget
// Imagine a very large widget, and a rect that represents the part of the widget we see

/// A scrolling container with scrollbars and a child widget.
///
/// ## Keyboard and accessibility
///
/// - Exposes an accessibility node with [`accesskit::Role::ScrollView`], including `scroll_x/y`
///   and their ranges.
/// - Handles `accesskit` scroll actions (`ScrollUp`/`ScrollDown`/`ScrollLeft`/`ScrollRight`) by
///   scrolling the viewport.
/// - When this widget or one of its descendants is focused, it handles basic keyboard scrolling
///   (arrow keys, PageUp/Down, Home/End) *if the event wasn't already handled by a child*.
/// - [`focusable`](Self::focusable) removes the portal itself from the focus chain, leaving
///   keyboard scrolling to focused descendants.
///
/// ## Snap areas and hints
///
/// If the content has [snap areas], such as the rows of a list, then vertical scrolling comes to
/// rest where one starts. With a [`ScrollHint`], an arrow shows at each end that has more to scroll
/// to, and rows that don't show whole are hidden.
///
/// [snap areas]: masonry_core::doc::masonry_concepts#scroll-snapping
///
/// ## Nesting
///
/// When nested inside another scrolling container, child scroll widgets should call
/// [`EventCtx::set_handled`](crate::core::EventCtx::set_handled) after scrolling to prevent
/// accidental double-scrolling due to event bubbling.
pub struct Portal<W: Widget + ?Sized> {
    child: WidgetPod<W>,
    /// The size given to `layout`, as `content_box` may be rounded to whole pixels.
    portal_size: Size,
    content_size: Size,
    snap: ScrollSnap,
    // TODO - differentiate between the "explicit" viewport pos determined
    // by user input, and the computed viewport pos that may change based
    // on re-layouts
    // TODO - rename
    viewport_pos: Point,
    // TODO - test how it looks like
    constrain_horizontal: bool,
    constrain_vertical: bool,
    must_fill: bool,
    fit_content: bool,
    scrollbar_horizontal: WidgetPod<ScrollBar>,
    scrollbar_horizontal_visible: bool,
    scrollbar_vertical: WidgetPod<ScrollBar>,
    scrollbar_vertical_visible: bool,
    nanos_since_last_pointer_move: Option<u64>,
    focusable: bool,
}

// --- MARK: BUILDERS
impl<W: Widget + ?Sized> Portal<W> {
    /// Creates a scrolling container the given child widget.
    pub fn new(child: NewWidget<W>) -> Self {
        Self {
            child: child.to_pod(),
            portal_size: Size::ZERO,
            content_size: Size::ZERO,
            snap: ScrollSnap::default(),
            viewport_pos: Point::ORIGIN,
            constrain_horizontal: false,
            constrain_vertical: false,
            must_fill: false,
            fit_content: false,
            // TODO - remove (TODO: why?)
            scrollbar_horizontal: WidgetPod::new(ScrollBar::new(Axis::Horizontal, 0.0, 0.0)),
            scrollbar_horizontal_visible: false,
            scrollbar_vertical: WidgetPod::new(ScrollBar::new(Axis::Vertical, 0.0, 0.0)),
            scrollbar_vertical_visible: false,
            nanos_since_last_pointer_move: None,
            focusable: true,
        }
    }

    /// Builder-style method for constraining the child vertically.
    ///
    /// The default is `false`.
    ///
    /// This setting affects how a [`Portal`] lays out its child.
    ///
    /// - When it is `false` (the default), the child does not receive any upper
    ///   bound on its height. The child can be as tall as it wants,
    ///   and the viewport gets moved around to see all of it.
    /// - When it is `true`, the [`Portal`]'s height will be passed down as an upper bound
    ///   on the height of the child. There will be no vertical scrollbar and
    ///   the mouse wheel can't be used to vertically scroll either.
    pub fn constrain_vertical(mut self, constrain: bool) -> Self {
        self.constrain_vertical = constrain;
        self
    }

    /// Builder-style method for constraining the child horizontally.
    ///
    /// The default is `false`.
    ///
    /// This setting affects how a [`Portal`] lays out its child.
    ///
    /// - When it is `false` (the default), the child does not receive any upper
    ///   bound on its width. The child can be as wide as it wants,
    ///   and the viewport gets moved around to see all of it.
    /// - When it is `true`, the [`Portal`]'s width will be passed down as an upper bound
    ///   on the width of the child. There will be no horizontal scrollbar and
    ///   the mouse wheel can't be used to horizontally scroll either.
    pub fn constrain_horizontal(mut self, constrain: bool) -> Self {
        self.constrain_horizontal = constrain;
        self
    }

    /// Builder-style method to set whether the child must fill the view.
    ///
    /// If `true`, the child size is guaranteed to be at least the size of the portal.
    pub fn content_must_fill(mut self, must_fill: bool) -> Self {
        self.must_fill = must_fill;
        self
    }

    /// Builder-style method to size the content to the view: exactly along a constrained axis,
    /// and along one that isn't, as a fit-content length, which the content may grow past only
    /// as far as its minimum. A [`Flex`](crate::widgets::Flex) takes that length as a floor.
    ///
    /// By default an unconstrained axis gives the content its natural (max-content) length.
    /// Fitted, a column whose flexible children have a fixed basis fills a tall view, its
    /// children sharing the space, and in a short view takes the sum of its minimums and
    /// scrolls: a flexible child that scrolls on its own keeps its basis rather than growing
    /// to its whole content.
    pub fn content_fits(mut self, fit: bool) -> Self {
        self.fit_content = fit;
        self
    }

    /// Builder-style method to set whether the portal itself can take keyboard focus.
    ///
    /// The default is `true`. A portal constrained on both axes never takes focus.
    ///
    /// When `false`, Tab skips the portal and its keyboard scrolling only runs for key events
    /// that bubble up from a focused descendant and that the descendant left unhandled.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }
}

pub(crate) fn compute_pan_range(mut viewport: Range<f64>, target: Range<f64>) -> Range<f64> {
    // if either range contains the other, the viewport doesn't move
    if target.start <= viewport.start && viewport.end <= target.end {
        return viewport;
    }
    if viewport.start <= target.start && target.end <= viewport.end {
        return viewport;
    }

    // we compute the length that we need to "fit" in our viewport
    let target_width = f64::min(viewport.end - viewport.start, target.end - target.start);
    let viewport_width = viewport.end - viewport.start;

    // Because of the early returns, there are only two cases to consider: we need
    // to move the viewport "left" or "right"
    if viewport.start >= target.start {
        viewport.start = target.end - target_width;
        viewport.end = viewport.start + viewport_width;
    } else {
        viewport.end = target.start + target_width;
        viewport.start = viewport.end - viewport_width;
    }

    viewport
}

/// Paints an arrow that points at `edge`, in a hint of `length` from there into the view.
///
/// `length` is negative at the end of the view.
fn paint_scroll_hint(painter: &mut Painter<'_>, center: f64, edge: f64, length: f64, color: Color) {
    // Leaves the same space at the tip and at the open end.
    let tip = edge + length * 0.25;
    let open_end = edge + length * 0.7;
    let half_width = length.abs() / 2.;
    let mut arrow = BezPath::new();
    arrow.move_to((center - half_width, open_end));
    arrow.line_to((center, tip));
    arrow.line_to((center + half_width, open_end));
    let stroke = Stroke::new(length.abs() / 6.).with_caps(Cap::Round);
    painter.stroke(arrow, &stroke, color).draw();
}

// --- MARK: METHODS
impl<W: Widget + ?Sized> Portal<W> {
    /// The scroll bars, each with how far the viewport is along its axis.
    fn scrollbars_mut(&mut self) -> [(&mut WidgetPod<ScrollBar>, f64); 2] {
        [
            (&mut self.scrollbar_horizontal, self.viewport_pos.x),
            (&mut self.scrollbar_vertical, self.viewport_pos.y),
        ]
    }

    fn is_scrollbar(&self, id: WidgetId) -> bool {
        id == self.scrollbar_horizontal.id() || id == self.scrollbar_vertical.id()
    }

    /// Returns the last position of the viewport.
    fn scroll_range(&self) -> Size {
        let range = (self.content_size - self.portal_size).max(Size::ZERO);
        Size::new(
            range.width,
            if self.snap.is_free() {
                range.height
            } else {
                self.snap.end()
            },
        )
    }

    fn update_scrollbars_from_viewport(&mut self, ctx: &mut EventCtx<'_>) {
        for (scrollbar, offset) in self.scrollbars_mut() {
            let (scrollbar, mut scrollbar_ctx) = ctx.get_raw_mut(scrollbar);
            scrollbar.show_offset(offset);
            scrollbar_ctx.request_render();
        }
    }

    fn set_viewport_pos_event_ctx(&mut self, ctx: &mut EventCtx<'_>, pos: Point) -> bool {
        let before = self.resting_viewport_pos();
        if !self.set_viewport_pos_raw(pos) {
            return false;
        }
        if self.resting_viewport_pos() != before {
            ctx.request_compose();
            // The resting viewport position is part of this widget's accessibility node.
            ctx.request_accessibility_update();
            if self.snap.hint_length() > 0. {
                ctx.request_post_paint();
            }
        }
        self.update_scrollbars_from_viewport(ctx);
        true
    }

    fn pan_viewport_by_event_ctx(&mut self, ctx: &mut EventCtx<'_>, mut delta: Vec2) -> bool {
        if self.constrain_horizontal {
            delta.x = 0.0;
        }
        if self.constrain_vertical {
            delta.y = 0.0;
        }
        if delta.x == 0.0 && delta.y == 0.0 {
            return false;
        }
        self.set_viewport_pos_event_ctx(ctx, self.viewport_pos + delta)
    }

    fn sync_viewport_from_scrollbars(&mut self, ctx: &mut EventCtx<'_>) -> bool {
        let mut changed = false;
        let scroll_range = self.scroll_range();

        {
            let (scrollbar, _) = ctx.get_raw_mut(&mut self.scrollbar_horizontal);
            if scrollbar.moved {
                scrollbar.moved = false;
                let x = scrollbar.cursor_progress * scroll_range.width;
                changed |= self.set_viewport_pos_raw(Point::new(x, self.viewport_pos.y));
            }
        }
        {
            let (scrollbar, _) = ctx.get_raw_mut(&mut self.scrollbar_vertical);
            if scrollbar.moved {
                scrollbar.moved = false;
                let y = scrollbar.cursor_progress * scroll_range.height;
                changed |= self.set_viewport_pos_raw(Point::new(self.viewport_pos.x, y));
            }
        }

        if changed {
            ctx.request_compose();
            ctx.request_accessibility_update();
            if self.snap.hint_length() > 0. {
                ctx.request_post_paint();
            }
            self.update_scrollbars_from_viewport(ctx);
        }

        changed
    }

    fn scroll_vertical(&mut self, ctx: &mut EventCtx<'_>, delta: f64, page: bool) -> bool {
        if self.constrain_vertical {
            return false;
        }
        if self.snap.is_free() {
            return self.pan_viewport_by_event_ctx(ctx, Vec2::new(0., delta));
        }
        let current = self.resting_viewport_pos().y;
        let next = if !page {
            self.snap.step(current, delta)
        } else if delta > 0. {
            self.snap.page_after(current)
        } else {
            self.snap.page_before(current)
        };
        if next == current {
            return false;
        }
        self.set_viewport_pos_event_ctx(ctx, Point::new(self.viewport_pos.x, next))
    }

    /// Returns the scrolling "position" of the container.
    ///
    /// If the content has [snap areas], then this is where it was asked to scroll to, and
    /// [`resting_viewport_pos`](Self::resting_viewport_pos) is where it is.
    ///
    /// [snap areas]: masonry_core::doc::masonry_concepts#scroll-snapping
    pub fn get_viewport_pos(&self) -> Point {
        self.viewport_pos
    }

    /// Returns the scrolling "position" that the content is shown at.
    pub fn resting_viewport_pos(&self) -> Point {
        if self.snap.is_free() {
            self.viewport_pos
        } else {
            Point::new(self.viewport_pos.x, self.snap.rest(self.viewport_pos.y))
        }
    }

    // TODO - rename
    fn set_viewport_pos_raw(&mut self, pos: Point) -> bool {
        let viewport_max_pos = self.scroll_range();
        let pos = Point::new(
            pos.x.clamp(0.0, viewport_max_pos.width),
            pos.y.clamp(0.0, viewport_max_pos.height),
        );

        if (pos - self.viewport_pos).hypot2() > 1e-12 {
            self.viewport_pos = pos;
            true
        } else {
            false
        }
    }

    /// Returns the position that shows `target`, which is in the child's border-box space.
    fn viewport_pos_to_show(&self, portal_size: Size, target: Rect) -> Point {
        let viewport = Rect::from_origin_size(self.viewport_pos, portal_size);

        let x = compute_pan_range(
            viewport.min_x()..viewport.max_x(),
            target.min_x()..target.max_x(),
        )
        .start;
        let y = if self.snap.is_free() {
            compute_pan_range(
                viewport.min_y()..viewport.max_y(),
                target.min_y()..target.max_y(),
            )
            .start
        } else {
            self.snap.to_show(
                self.resting_viewport_pos().y,
                target.min_y()..target.max_y(),
            )
        };
        Point::new(x, y)
    }
}

// --- MARK: WIDGETMUT
impl<W: Widget + FromDynWidget + ?Sized> Portal<W> {
    /// Replaces the child widget with a new one.
    pub fn set_child(this: &mut WidgetMut<'_, Self>, child: NewWidget<W>) {
        this.ctx
            .remove_child(std::mem::replace(&mut this.widget.child, child.to_pod()));
    }

    /// Returns mutable reference to the child widget.
    pub fn child_mut<'t>(this: &'t mut WidgetMut<'_, Self>) -> WidgetMut<'t, W> {
        this.ctx.get_mut(&mut this.widget.child)
    }

    /// Returns mutable reference to the horizontal scrollbar.
    pub fn horizontal_scrollbar_mut<'t>(
        this: &'t mut WidgetMut<'_, Self>,
    ) -> WidgetMut<'t, ScrollBar> {
        this.ctx.get_mut(&mut this.widget.scrollbar_horizontal)
    }

    /// Returns mutable reference to the vertical scrollbar.
    pub fn vertical_scrollbar_mut<'t>(
        this: &'t mut WidgetMut<'_, Self>,
    ) -> WidgetMut<'t, ScrollBar> {
        this.ctx.get_mut(&mut this.widget.scrollbar_vertical)
    }

    /// Sets whether to constrain the child horizontally.
    ///
    /// See [`Portal::constrain_horizontal`] for more details.
    pub fn set_constrain_horizontal(this: &mut WidgetMut<'_, Self>, constrain: bool) {
        this.widget.constrain_horizontal = constrain;
        this.ctx.accepts_focus_changed();
        this.ctx.request_layout();
    }

    /// Sets whether to constrain the child vertically.
    ///
    /// See [`Portal::constrain_vertical`] for more details.
    pub fn set_constrain_vertical(this: &mut WidgetMut<'_, Self>, constrain: bool) {
        this.widget.constrain_vertical = constrain;
        this.ctx.accepts_focus_changed();
        this.ctx.request_layout();
    }

    /// Sets whether the content is sized to the view.
    ///
    /// See [`Portal::content_fits`] for more details.
    pub fn set_content_fits(this: &mut WidgetMut<'_, Self>, fit: bool) {
        this.widget.fit_content = fit;
        this.ctx.request_layout();
    }

    /// Sets whether the child's size must be greater than or equal the size of
    /// the `Portal`.
    ///
    /// See [`content_must_fill`] for more details.
    ///
    /// [`content_must_fill`]: Portal::content_must_fill
    pub fn set_content_must_fill(this: &mut WidgetMut<'_, Self>, must_fill: bool) {
        this.widget.must_fill = must_fill;
        this.ctx.request_layout();
    }

    /// Sets whether the portal itself can take keyboard focus.
    ///
    /// See [`Portal::focusable`] for more details.
    /// If the portal holds focus when this turns it off, it keeps focus until focus moves.
    pub fn set_focusable(this: &mut WidgetMut<'_, Self>, focusable: bool) {
        if this.widget.focusable != focusable {
            this.widget.focusable = focusable;
            this.ctx.accepts_focus_changed();
        }
    }

    /// Sets the scrolling "position" of the container.
    ///
    /// A position of zero means no scrolling at all.
    pub fn set_viewport_pos(this: &mut WidgetMut<'_, Self>, position: Point) -> bool {
        let pos_changed = this.widget.set_viewport_pos_raw(position);
        if pos_changed {
            for (scrollbar, offset) in this.widget.scrollbars_mut() {
                let mut scrollbar = this.ctx.get_mut(scrollbar);
                scrollbar.widget.show_offset(offset);
                scrollbar.ctx.request_render();
            }
            this.ctx.request_compose();
            this.ctx.request_accessibility_update();
            if this.widget.snap.hint_length() > 0. {
                this.ctx.request_post_paint();
            }
        }
        pos_changed
    }

    /// Translates the scrolling "position" of the container.
    pub fn pan_viewport_by(this: &mut WidgetMut<'_, Self>, translation: Vec2) -> bool {
        Self::set_viewport_pos(this, this.widget.viewport_pos + translation)
    }

    /// Changes the scrolling "position" of the container so that `target` is scrolled into view.
    ///
    /// `target` is in the child's border-box coordinate space, meaning a target
    /// of `(0, 0, 10, 10)` will scroll an item at the top-left of the child into view.
    pub fn pan_viewport_to(this: &mut WidgetMut<'_, Self>, target: Rect) -> bool {
        let portal_size = this.widget.portal_size;
        let position = this.widget.viewport_pos_to_show(portal_size, target);
        Self::set_viewport_pos(this, position)
    }
}

impl<W: Widget> UsesProperty<AutoHideScrollBar> for Portal<W> {}
impl<W: Widget + FromDynWidget + ?Sized> UsesProperty<ContentColor> for Portal<W> {}
impl<W: Widget + FromDynWidget + ?Sized> UsesProperty<ScrollHint> for Portal<W> {}
impl<W: Widget + FromDynWidget + ?Sized> UsesProperty<Outline> for Portal<W> {}

// --- MARK: IMPL WIDGET
impl<W: Widget + FromDynWidget + ?Sized> Widget for Portal<W> {
    type Action = NoAction;

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        let cache = ctx.property_cache();
        let auto_hide_scroll_bar = props.get::<AutoHideScrollBar>(cache).0;

        let portal_size = self.portal_size;

        match *event {
            PointerEvent::Scroll(PointerScrollEvent { delta, .. }) => {
                let scale_factor = ctx.scale_factor();
                let line_px = PhysicalPosition {
                    x: 120.0 * scale_factor,
                    y: 120.0 * scale_factor,
                };
                let page_px = PhysicalPosition {
                    x: portal_size.width * scale_factor,
                    y: portal_size.height * scale_factor,
                };
                let delta_px = delta.to_pixel_delta(line_px, page_px);
                let LogicalPosition { x, y } = delta_px.to_logical::<f64>(scale_factor);
                let mut delta = -Vec2 { x, y };

                // Ignore scroll deltas in directions that are constrained
                if self.constrain_horizontal {
                    delta.x = 0.;
                }
                if self.constrain_vertical {
                    delta.y = 0.;
                }

                if self.pan_viewport_by_event_ctx(ctx, delta) {
                    ctx.set_handled();
                };
            }
            PointerEvent::Move(_) if auto_hide_scroll_bar => {
                let f = |mut bar: WidgetMut<'_, ScrollBar>| {
                    if bar.widget.opacity.value() == 0. {
                        bar.widget.opacity.move_to(1., SCROLLBAR_ANIM_OVER_MILLIS);
                        bar.ctx.request_anim_frame();
                    }
                };
                ctx.mutate_child_later(&mut self.scrollbar_horizontal, f);
                ctx.mutate_child_later(&mut self.scrollbar_vertical, f);

                self.nanos_since_last_pointer_move = Some(0);
                ctx.request_anim_frame();
            }
            _ => (),
        }

        // This section works because events are propagated up. So if the scrollbar got
        // pointer events, then its event method has already been called by the time this runs.
        if self.sync_viewport_from_scrollbars(ctx) {
            ctx.set_handled();
        }
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        let portal_size = self.portal_size;
        let scrollbar_target = self.is_scrollbar(ctx.target());

        if let TextEvent::Keyboard(event) = event
            && event.state.is_down()
            // Avoid scrolling the portal when the focused widget is one of its scrollbars.
            // Scrollbars are focusable for keyboard users, and in that case they should own
            // the arrow/page/home/end keys.
            && !scrollbar_target
        {
            let line_x = scroll_step(portal_size.width);
            let line_y = scroll_step(portal_size.height);
            let page_y = portal_size.height;

            use crate::core::keyboard::{Key, NamedKey};
            let mut did_scroll = false;
            match &event.key {
                Key::Named(NamedKey::PageDown) => {
                    did_scroll |= self.scroll_vertical(ctx, page_y, true);
                }
                Key::Named(NamedKey::PageUp) => {
                    did_scroll |= self.scroll_vertical(ctx, -page_y, true);
                }
                Key::Named(NamedKey::ArrowDown) => {
                    did_scroll |= self.scroll_vertical(ctx, line_y, false);
                }
                Key::Named(NamedKey::ArrowUp) => {
                    did_scroll |= self.scroll_vertical(ctx, -line_y, false);
                }
                Key::Named(NamedKey::ArrowRight) => {
                    did_scroll |= self.pan_viewport_by_event_ctx(ctx, Vec2::new(line_x, 0.0));
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    did_scroll |= self.pan_viewport_by_event_ctx(ctx, Vec2::new(-line_x, 0.0));
                }
                Key::Named(NamedKey::Home) => {
                    did_scroll |= self.set_viewport_pos_event_ctx(ctx, Point::new(0.0, 0.0));
                }
                Key::Named(NamedKey::End) => {
                    let scroll_range = self.scroll_range();
                    did_scroll |= self.set_viewport_pos_event_ctx(
                        ctx,
                        Point::new(scroll_range.width, scroll_range.height),
                    );
                }
                _ => {}
            }
            if did_scroll {
                ctx.set_handled();
            }
        }

        // Events bubble; if a scrollbar handled the keypress and updated its cursor progress,
        // we synchronize the portal viewport here.
        if self.sync_viewport_from_scrollbars(ctx) {
            ctx.set_handled();
        }
    }

    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        let portal_size = self.portal_size;
        let scrollbar_target = self.is_scrollbar(ctx.target());

        if !scrollbar_target
            && matches!(
                event.action,
                accesskit::Action::ScrollUp
                    | accesskit::Action::ScrollDown
                    | accesskit::Action::ScrollLeft
                    | accesskit::Action::ScrollRight
            )
        {
            let unit = if let Some(accesskit::ActionData::ScrollUnit(unit)) = &event.data {
                *unit
            } else {
                accesskit::ScrollUnit::Item
            };
            let view_length = match event.action {
                accesskit::Action::ScrollLeft | accesskit::Action::ScrollRight => portal_size.width,
                _ => portal_size.height,
            };
            let amount = match unit {
                accesskit::ScrollUnit::Item => scroll_step(view_length),
                accesskit::ScrollUnit::Page => view_length,
            };

            let page = unit == accesskit::ScrollUnit::Page;
            let did_scroll = match event.action {
                accesskit::Action::ScrollUp => self.scroll_vertical(ctx, -amount, page),
                accesskit::Action::ScrollDown => self.scroll_vertical(ctx, amount, page),
                accesskit::Action::ScrollLeft => {
                    self.pan_viewport_by_event_ctx(ctx, Vec2::new(-amount, 0.))
                }
                accesskit::Action::ScrollRight => {
                    self.pan_viewport_by_event_ctx(ctx, Vec2::new(amount, 0.))
                }
                _ => false,
            };
            if did_scroll {
                ctx.set_handled();
            }
        }

        // Events bubble; if a scrollbar handled the accessibility action and updated its cursor
        // progress, we synchronize the portal viewport here.
        if self.sync_viewport_from_scrollbars(ctx) {
            ctx.set_handled();
        }
    }

    fn on_anim_frame(
        &mut self,
        ctx: &mut UpdateCtx<'_>,
        props: &mut PropertiesMut<'_>,
        interval: u64,
    ) {
        let cache = ctx.property_cache();
        let auto_hide_scroll_bar = props.get::<AutoHideScrollBar>(cache).0;

        match self.nanos_since_last_pointer_move.take() {
            None => {
                let rest_opacity = if auto_hide_scroll_bar { 0. } else { 1. };
                let f = move |bar: WidgetMut<'_, ScrollBar>| {
                    bar.widget.opacity.move_to(rest_opacity, 0.);
                };
                ctx.mutate_child_later(&mut self.scrollbar_horizontal, f);
                ctx.mutate_child_later(&mut self.scrollbar_vertical, f);
            }
            Some(mut since_last_move) if auto_hide_scroll_bar => {
                since_last_move += interval;

                // TODO: make this configurable or move to theme
                const VISIBILITY_TIMEOUT: u64 = 400_000_000;
                if since_last_move >= VISIBILITY_TIMEOUT {
                    let f = |mut bar: WidgetMut<'_, ScrollBar>| {
                        bar.widget.opacity.move_to(0., SCROLLBAR_ANIM_OVER_MILLIS);
                        bar.ctx.request_anim_frame();
                    };
                    ctx.mutate_child_later(&mut self.scrollbar_horizontal, f);
                    ctx.mutate_child_later(&mut self.scrollbar_vertical, f);
                } else {
                    self.nanos_since_last_pointer_move = Some(since_last_move);
                    ctx.request_anim_frame();
                }
            }
            Some(since_last_move) => self.nanos_since_last_pointer_move = Some(since_last_move),
        }
    }

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.child);
        ctx.register_child(&mut self.scrollbar_horizontal);
        ctx.register_child(&mut self.scrollbar_vertical);
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        match event {
            // The scroll bars are always in view.
            Update::RequestPanToChild { child, rect } if *child == self.child.id() => {
                // Both on device pixels, so that no edge of the target is cut off.
                let mut position = self.viewport_pos_to_show(ctx.content_box().size(), *rect);
                let end = self.scroll_range().to_vec2();
                let pixel = 1. / ctx.scale_factor();
                if self.snap.is_free() && end.y - position.y < pixel {
                    position.y = end.y;
                }
                if end.x - position.x < pixel {
                    position.x = end.x;
                }
                self.set_viewport_pos_raw(position);
                ctx.request_compose();
                ctx.request_accessibility_update();
                if self.snap.hint_length() > 0. {
                    ctx.request_post_paint();
                }

                for (scrollbar, offset) in self.scrollbars_mut() {
                    let (scrollbar, mut scrollbar_ctx) = ctx.get_raw_mut(scrollbar);
                    scrollbar.show_offset(offset);
                    scrollbar_ctx.request_render();
                }
            }
            Update::FocusChanged(_) => ctx.request_post_paint(),
            _ => {}
        }
    }

    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        if AutoHideScrollBar::matches(property_type) {
            ctx.request_anim_frame();
        }
        ScrollHint::prop_changed(ctx, property_type);
        if Outline::matches(property_type) || ContentColor::matches(property_type) {
            ctx.request_post_paint();
        }
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross_length: Option<Length>,
    ) -> Length {
        match len_req {
            LenReq::MinContent => Length::ZERO,
            LenReq::MaxContent => {
                let context_size = LayoutSize::maybe(axis.cross(), cross_length);
                let auto_length = len_req.into();

                let cross = axis.cross();
                let cross_space = cross_length.filter(|_| match cross {
                    Axis::Horizontal => self.constrain_horizontal,
                    Axis::Vertical => self.constrain_vertical,
                });

                ctx.compute_length(
                    &mut self.child,
                    auto_length,
                    context_size,
                    axis,
                    cross_space,
                )
            }
            LenReq::FitContent(space) => space,
        }
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, props: &PropertiesRef<'_>, size: Size) {
        // Fitted, a constrained axis is exactly the view's, as a window's root is, and an
        // unconstrained one at least the view's, up to the content's minimum.
        let fitted = |constrained: bool, length: f64| match (constrained, self.fit_content) {
            (true, true) => LenDef::Fixed(length.px()),
            (true, false) | (false, true) => LenDef::FitContent(length.px()),
            (false, false) => LenDef::MaxContent,
        };
        let auto_size = SizeDef::new(
            fitted(self.constrain_horizontal, size.width),
            fitted(self.constrain_vertical, size.height),
        );
        let content_size = {
            let child_size = ctx.compute_size(&mut self.child, auto_size, size.into());
            if self.must_fill {
                child_size.max(size)
            } else {
                child_size
            }
        };
        ctx.run_layout(&mut self.child, content_size);
        self.portal_size = size;
        self.content_size = content_size;
        self.snap = if self.constrain_vertical || content_size.height <= size.height {
            ScrollSnap::default()
        } else {
            let hint = props.get::<ScrollHint>(ctx.property_cache()).length.get();
            let areas = ctx.child_snap_areas(&self.child);
            ScrollSnap::new(areas, content_size.height, size.height, hint)
        };
        let vertical_range = self.scroll_range().height;

        // TODO - document better
        // Recompute the portal offset for the new layout
        self.set_viewport_pos_raw(self.viewport_pos);

        ctx.set_clip_path(size.to_rect());

        ctx.place_child(&mut self.child, Point::ZERO);

        self.scrollbar_horizontal_visible =
            !self.constrain_horizontal && size.width < content_size.width;
        self.scrollbar_vertical_visible =
            !self.constrain_vertical && size.height < content_size.height;

        {
            let (scrollbar, mut sb_ctx) = ctx.get_raw_mut(&mut self.scrollbar_horizontal);
            scrollbar.portal_size = size.width;
            scrollbar.content_size = content_size.width;
            scrollbar.show_offset(self.viewport_pos.x);
            sb_ctx.request_render();
        }
        ctx.set_stashed(
            &mut self.scrollbar_horizontal,
            !self.scrollbar_horizontal_visible,
        );
        if self.scrollbar_horizontal_visible {
            let scrollbar_size = ctx.compute_size(
                &mut self.scrollbar_horizontal,
                SizeDef::fit(size),
                size.into(),
            );
            ctx.run_layout(&mut self.scrollbar_horizontal, scrollbar_size);
            ctx.place_child(
                &mut self.scrollbar_horizontal,
                Point::new(0.0, size.height - scrollbar_size.height),
            );
        }

        {
            let (scrollbar, mut sb_ctx) = ctx.get_raw_mut(&mut self.scrollbar_vertical);
            scrollbar.portal_size = size.height;
            scrollbar.content_size = if self.snap.is_free() {
                content_size.height
            } else {
                size.height + vertical_range
            };
            scrollbar.show_offset(self.viewport_pos.y);
            sb_ctx.request_render();
        }
        ctx.set_stashed(
            &mut self.scrollbar_vertical,
            !self.scrollbar_vertical_visible,
        );
        if self.scrollbar_vertical_visible {
            let scrollbar_size = ctx.compute_size(
                &mut self.scrollbar_vertical,
                SizeDef::fit(size),
                size.into(),
            );
            ctx.run_layout(&mut self.scrollbar_vertical, scrollbar_size);
            ctx.place_child(
                &mut self.scrollbar_vertical,
                Point::new(size.width - scrollbar_size.width, 0.0),
            );
        }
    }

    fn compose(&mut self, ctx: &mut ComposeCtx<'_>) {
        let position = self.resting_viewport_pos();
        if self.snap.hint_length() > 0. {
            let translation =
                ctx.snap_scroll_translation(-position.to_vec2(), None, Some(&self.child));
            ctx.set_animated_child_scroll_translation(&mut self.child, translation);
            let view = ctx.content_box();
            let shown = self.snap.shown(position.y);
            let [before, after] = self.snap.has_more(position.y);
            let offset = position.y + translation.y;
            let top = if before {
                view.y0 + shown.start + offset
            } else {
                view.y0
            };
            let bottom = if after {
                view.y0 + shown.end + offset
            } else {
                view.y1
            };
            let clip = Rect::new(view.x0, top, view.x1, bottom);
            ctx.set_child_view_clip(&mut self.child, Some(clip.intersect(view)));
        } else {
            ctx.set_child_view_clip(&mut self.child, None);
            ctx.set_child_scroll_translation(&mut self.child, -position.to_vec2());
        }
    }

    fn paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        _painter: &mut Painter<'_>,
    ) {
    }

    fn post_paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let hint_length = self.snap.hint_length();
        if hint_length > 0. {
            let view = ctx.content_box();
            let color = props
                .get_configured::<ContentColor>(ctx.property_cache())
                .map_or(crate::theme::TEXT_COLOR, |color| color.color);
            let [before, after] = self.snap.has_more(self.resting_viewport_pos().y);
            if before {
                paint_scroll_hint(painter, view.center().x, view.y0, hint_length, color);
            }
            if after {
                paint_scroll_hint(painter, view.center().x, view.y1, -hint_length, color);
            }
        }
        let outline = *props.get::<Outline>(ctx.property_cache());
        outline.paint_in_area(ctx, painter);
    }

    fn accessibility_role(&self) -> Role {
        Role::ScrollView
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.set_clips_children();

        let scroll_range = self.scroll_range();

        let can_scroll_x = !self.constrain_horizontal && scroll_range.width > 1e-12;
        let can_scroll_y = !self.constrain_vertical && scroll_range.height > 1e-12;

        if can_scroll_x {
            node.set_scroll_x_min(0.0);
            node.set_scroll_x_max(scroll_range.width);
            node.set_scroll_x(self.viewport_pos.x);
            if self.viewport_pos.x > 1e-12 {
                node.add_action(accesskit::Action::ScrollLeft);
            }
            if self.viewport_pos.x + 1e-12 < scroll_range.width {
                node.add_action(accesskit::Action::ScrollRight);
            }
        }

        if can_scroll_y {
            node.set_scroll_y_min(0.0);
            node.set_scroll_y_max(scroll_range.height);
            let y = self.resting_viewport_pos().y;
            node.set_scroll_y(y);
            if y > 1e-12 {
                node.add_action(accesskit::Action::ScrollUp);
            }
            if y + 1e-12 < scroll_range.height {
                node.add_action(accesskit::Action::ScrollDown);
            }
        }

        if can_scroll_y && !can_scroll_x {
            node.set_orientation(accesskit::Orientation::Vertical);
        } else if can_scroll_x && !can_scroll_y {
            node.set_orientation(accesskit::Orientation::Horizontal);
        }

        node.add_child_action(accesskit::Action::ScrollIntoView);
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[
            self.child.id(),
            self.scrollbar_vertical.id(),
            self.scrollbar_horizontal.id(),
        ])
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("Portal", id = id.trace())
    }

    fn accepts_focus(&self) -> bool {
        self.focusable && !(self.constrain_horizontal && self.constrain_vertical)
    }

    fn direction_use(&self, _ctx: &QueryCtx<'_>, direction: FocusDirection) -> DirectionUse {
        let axis = direction.axis();
        let constrained = match axis {
            Axis::Horizontal => self.constrain_horizontal,
            Axis::Vertical => self.constrain_vertical,
        };
        let scroll_range = self.scroll_range();
        let before = self.resting_viewport_pos().get_coord(axis);
        let hidden = if direction.is_forward() {
            scroll_range.get_coord(axis) - before
        } else {
            before
        };
        let min_hidden = if axis == Axis::Vertical && !self.snap.is_free() {
            1e-9
        } else {
            MIN_HIDDEN
        };
        if !constrained && hidden > min_hidden {
            DirectionUse::Scroll
        } else {
            DirectionUse::MoveFocus
        }
    }
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::keyboard::{Key, NamedKey};
    use crate::core::{CollectionWidget, WidgetTag};
    use crate::layout::AsUnit;
    use crate::palette;
    use crate::properties::{Background, BorderWidth, Dimensions, Gap, Padding};
    use crate::testing::{ModularWidget, TestHarness, TestHarnessParams, assert_render_snapshot};
    use crate::theme::test_property_set;
    use crate::widgets::{Button, Flex, SizedBox};

    fn button(
        text: &'static str,
        top_pad: f64,
        tag: Option<WidgetTag<Button>>,
    ) -> NewWidget<ModularWidget<WidgetPod<Button>>> {
        let btn = Button::with_text(text)
            .prepare()
            .with_tag(tag.unwrap_or_else(WidgetTag::unique))
            .with_props(Dimensions::fixed(70.px(), 40.px()));

        ModularWidget::new_parent(btn)
            .measure_fn(move |child, ctx, _props, axis, len_req, cross_length| {
                let auto_length = len_req.into();
                let context_size = LayoutSize::maybe(axis.cross(), cross_length);

                let other = match axis {
                    Axis::Horizontal => Length::ZERO,
                    Axis::Vertical => top_pad.px(),
                };

                ctx.compute_length(child, auto_length, context_size, axis, cross_length)
                    .saturating_add(other)
            })
            .layout_fn(move |child, ctx, _props, size| {
                let child_size = ctx.compute_size(child, SizeDef::fit(size), size.into());
                ctx.run_layout(child, child_size);
                // We don't place it at (0,0) to test that stacked-origin translation works.
                // Because if we were at (0,0) it would be effectively the same as no parent.
                ctx.place_child(child, Point::new(0., top_pad));
            })
            .prepare()
    }

    #[test]
    fn button_list() {
        let button_3 = WidgetTag::named("button-3");
        let button_13 = WidgetTag::named("button-13");

        let widget = Portal::new(
            Flex::column()
                .with_fixed(button("Item 1", 0., None))
                .with_fixed(button("Item 2", 20., None))
                .with_fixed(button("Item 3", 20., Some(button_3)))
                .with_fixed(button("Item 4", 20., None))
                .with_fixed(button("Item 5", 20., None))
                .with_fixed(button("Item 6", 20., None))
                .with_fixed(button("Item 7", 20., None))
                .with_fixed(button("Item 8", 20., None))
                .with_fixed(button("Item 9", 20., None))
                .with_fixed(button("Item 10", 20., None))
                .with_fixed(button("Item 11", 20., None))
                .with_fixed(button("Item 12", 20., None))
                .with_fixed(button("Item 13", 20., Some(button_13)))
                .with_fixed(button("Item 14", 20., None))
                .with_fixed_spacer(10.px())
                .prepare(),
        )
        .prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (400, 400));

        harness.edit_root_widget(|mut portal| {
            Portal::set_viewport_pos(&mut portal, Point::new(0.0, 130.0))
        });
        assert_render_snapshot!(harness, "portal_button_list_scrolled");

        harness.scroll_into_view(button_3);
        assert_render_snapshot!(harness, "portal_button_list_scroll_to_item_3");

        harness.scroll_into_view(button_13);
        assert_render_snapshot!(harness, "portal_button_list_scroll_to_item_13");
    }

    #[test]
    fn scroll_into_view() {
        let button_tag = WidgetTag::named("hidden-button");

        let widget = Portal::new(
            Flex::column()
                .with_fixed_spacer(500.px())
                .with_fixed(
                    Button::with_text("Fully visible")
                        .prepare()
                        .with_tag(button_tag),
                )
                .with_fixed_spacer(500.px())
                .prepare(),
        )
        .prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 200));

        harness.scroll_into_view(button_tag);
        assert_render_snapshot!(harness, "portal_scrolled_button_into_view");
    }

    fn rows_with_hints() -> (
        TestHarness<Portal<Flex>>,
        WidgetTag<Portal<Flex>>,
        Vec<WidgetTag<Button>>,
    ) {
        let portal = WidgetTag::unique();
        let tags: Vec<_> = (0..12).map(|_| WidgetTag::unique()).collect();
        let mut rows = Flex::column();
        for (index, tag) in tags.iter().enumerate() {
            let row = Button::with_text(format!("Row {index}"))
                .prepare()
                .with_tag(*tag)
                .with_props(Dimensions::fixed(140.px(), 32.px()))
                .with_snap_area(true);
            rows = rows.with_fixed(row);
        }
        let widget = Portal::new(rows.prepare())
            .prepare()
            .with_tag(portal)
            .with_props((
                ScrollHint { length: 18.px() },
                ContentColor::new(palette::css::WHITE),
                Background::Color(palette::css::MIDNIGHT_BLUE),
            ));
        let harness = TestHarness::create_with_size(test_property_set(), widget, (200, 180));
        (harness, portal, tags)
    }

    #[test]
    fn rows_that_do_not_show_whole_are_hidden_behind_a_hint() {
        let (mut harness, portal, _) = rows_with_hints();
        assert_render_snapshot!(harness, "portal_hint_at_start");

        harness.edit_widget(portal, |mut portal| {
            Portal::set_viewport_pos(&mut portal, Point::new(0., 107.))
        });
        assert_render_snapshot!(harness, "portal_hint_in_middle");

        harness.edit_widget(portal, |mut portal| {
            Portal::set_viewport_pos(&mut portal, Point::new(0., 1e6))
        });
        assert_render_snapshot!(harness, "portal_hint_at_end");
    }

    #[test]
    fn accesskit_reports_the_resting_offset_while_the_wheel_accumulates() {
        let (mut harness, portal, _) = rows_with_hints();
        harness.mouse_move((60., 60.));
        for _ in 0..8 {
            harness.mouse_wheel(Vec2::new(0., -7.));
            let _ = harness.redraw();
            let rest = harness.get_widget(portal).resting_viewport_pos().y;
            let node = harness.access_node(portal).unwrap();
            assert_eq!(node.data().scroll_y(), Some(rest));
            assert_eq!(
                node.data().supports_action(accesskit::Action::ScrollUp),
                rest > 0.
            );
        }
    }

    #[test]
    fn a_hidden_row_cannot_be_pressed() {
        let (mut harness, portal, tags) = rows_with_hints();
        let row_under_pointer = |harness: &TestHarness<_>| {
            tags.iter()
                .position(|tag| harness.get_widget(*tag).ctx().is_hovered())
        };
        let mut hidden = 0;
        for y in 0..180 {
            harness.mouse_move((60., f64::from(y)));
            let Some(index) = row_under_pointer(&harness) else {
                continue;
            };
            let row = harness.get_widget(tags[index]);
            let row = row.ctx().bounding_box();
            assert!(row.y0 >= 0. && row.y1 <= 180. - 18., "{index} at {y}");
        }
        for tag in &tags {
            let row = harness.get_widget(*tag);
            let row = row.ctx().bounding_box();
            if row.y0 < 180. && row.y1 > 180. - 18. {
                harness.mouse_move((60., row.y0 + 1.));
                assert!(harness.get_widget(portal).ctx().is_hovered());
                hidden += 1;
            }
        }
        assert_eq!(hidden, 1, "a row is partly in the view");
    }

    #[test]
    fn a_hidden_row_does_not_cover_host_content() {
        let (mut harness, portal, tags) = rows_with_hints();
        harness.edit_widget(portal, |mut widget| {
            widget.remove_prop::<Background>();
            Portal::set_focusable(&mut widget, false);
        });
        let visible = harness.get_widget(tags[3]).ctx().bounding_box().center();
        let hidden = harness.get_widget(tags[4]).ctx().bounding_box().origin();
        let hidden = hidden + Vec2::new(20., 1.);
        assert!(hidden.y < 180.);
        assert!(harness.render_root().covers(visible));
        assert!(!harness.render_root().covers(hidden));
    }

    #[test]
    fn tabbing_through_rows_shows_each_whole() {
        let (mut harness, _, tags) = rows_with_hints();
        harness.focus_on(tags[0]);
        for tag in &tags[1..] {
            harness.press_tab_key(false);
            let row = harness.get_widget(*tag);
            assert!(row.ctx().is_focus_target());
            let row = row.ctx().bounding_box();
            assert!(row.y0 >= 0. && row.y1 <= 180., "{row:?}");
        }
    }

    #[test]
    fn a_wheel_that_moves_a_little_at_a_time_gets_to_the_next_row() {
        let (mut harness, portal, _) = rows_with_hints();
        harness.mouse_move((60., 60.));
        let mut rests = Vec::new();
        for _ in 0..8 {
            harness.mouse_wheel(Vec2::new(0., -7.));
            let portal = harness.get_widget(portal);
            rests.push(portal.resting_viewport_pos().y);
        }
        assert_eq!(rests.first(), Some(&0.));
        assert!(*rests.last().unwrap() > 0.);
        rests.dedup();
        assert!(rests.len() <= 3, "{rests:?}");
    }

    fn assert_row_visible(harness: &TestHarness<impl Widget>, tag: WidgetTag<Button>) {
        let row = harness.get_widget(tag);
        let ctx = row.ctx();
        let top = ctx.to_window(ctx.border_box().origin());
        let bottom = ctx.to_window(Point::new(ctx.border_box().x1, ctx.border_box().y1));
        let pixel = 1. / ctx.scale_factor();
        // The root's real hit test checks both the outer and the hint clip.
        let x = f64::midpoint(top.x, bottom.x);
        let id = row.id();
        for y in [top.y + 0.5 * pixel, bottom.y - 0.5 * pixel] {
            let hit = harness
                .get_widget_with_id(harness.root_widget().id())
                .find_widget_under_pointer(Point::new(x, y));
            assert!(
                hit.is_some_and(|hit| hit.id() == id),
                "{tag} at scale {}: {top:?}..{bottom:?} at {y}",
                ctx.scale_factor()
            );
        }
    }

    #[test]
    fn fractional_snap_rows_show_both_edges_on_focus_and_access_scroll() {
        for scale in [0.75, 1.07, 1.25, 1.5, 1.75, 2.] {
            let tags: Vec<_> = (0..10).map(|_| WidgetTag::unique()).collect();
            let mut rows = Flex::column();
            for (index, tag) in tags.iter().enumerate() {
                rows = rows.with_fixed(
                    Button::with_text(format!("Choice {}", index + 1))
                        .prepare()
                        .with_tag(*tag)
                        .with_props(Dimensions::fixed(140.px(), 31.7.px()))
                        .with_snap_area(true),
                );
            }
            let portal = Portal::new(rows.prepare().with_props(Gap::new(4.3.px())))
                .focusable(false)
                .prepare()
                .with_props((Padding::all(4.6.px()), ScrollHint { length: 15.2.px() }));
            let root = Flex::column()
                .with_fixed_spacer(3.3.px())
                .with(portal, 1.)
                .prepare();
            let params = TestHarnessParams::default()
                .with_size((190, 153))
                .with_scale(scale);
            let mut harness = TestHarness::create_with(test_property_set(), root, params);
            // AccessKit can reach the last row, then any earlier row.
            for &tag in tags.iter().rev() {
                harness.scroll_into_view(tag);
                assert_row_visible(&harness, tag);
            }
            harness.focus_on(tags[0]);
            for &tag in &tags[1..] {
                harness.press_tab_key(false);
                assert!(harness.get_widget(tag).ctx().is_focus_target());
                assert_row_visible(&harness, tag);
            }
            if scale == 1.25 {
                harness.press_tab_key(true);
                assert_render_snapshot!(harness, "portal_hint_fractional_focus");
            }
        }
    }

    #[test]
    fn directional_focus_and_keyboard_can_reach_both_ends_of_a_snapping_portal() {
        let (mut harness, portal, tags) = rows_with_hints();
        harness.focus_on(tags[0]);
        for &tag in &tags[1..] {
            let id = harness.get_widget(tag).id();
            assert_eq!(
                harness.render_root().focus_toward(FocusDirection::Down),
                crate::app::FocusOutcome::Moved(id),
            );
            assert_row_visible(&harness, tag);
        }
        harness.focus_on(portal);
        for (key, row) in [(NamedKey::Home, tags[0]), (NamedKey::End, tags[11])] {
            assert!(
                harness
                    .process_text_event(TextEvent::key_down(Key::Named(key)))
                    .is_handled()
            );
            assert_row_visible(&harness, row);
        }
    }

    #[test]
    fn directional_focus_reveals_a_focused_row_hidden_by_a_hint() {
        let (mut harness, portal, tags) = rows_with_hints();
        harness.focus_on(tags[4]);
        let portal_id = harness.get_widget(portal).id();
        assert_eq!(
            harness.render_root().focus_toward(FocusDirection::Down),
            crate::app::FocusOutcome::Scrolled(portal_id),
        );
        assert!(harness.get_widget(tags[4]).ctx().is_focus_target());
        assert_row_visible(&harness, tags[4]);
    }

    #[test]
    fn a_snap_thumb_reaches_the_end_and_keeps_its_position_after_layout() {
        let (mut harness, portal, tags) = rows_with_hints();
        let bar = harness.get_widget(portal).scrollbar_vertical.id();
        let bounds = harness.get_widget_with_id(bar).ctx().bounding_box();
        let x = bounds.center().x;
        harness.mouse_move(Point::new(x, bounds.y0 + 10.));
        harness.mouse_button_press(Some(crate::core::PointerButton::Primary));
        harness.mouse_move(Point::new(x, bounds.y1 - 1.));
        harness.mouse_button_release(Some(crate::core::PointerButton::Primary));
        let end = harness.get_widget(portal).resting_viewport_pos();
        assert!(end.y > 0.);
        assert_row_visible(&harness, tags[11]);
        harness.edit_widget(portal, |mut portal| portal.ctx.request_layout());
        assert_eq!(harness.get_widget(portal).resting_viewport_pos(), end);
        assert_row_visible(&harness, tags[11]);
    }

    #[test]
    fn child_snap_area_query_skips_unmarked_branches() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let marked_visits = Arc::new(AtomicUsize::new(0));
        let unmarked_visits = Arc::new(AtomicUsize::new(0));
        let leaf = |visits: Arc<AtomicUsize>| {
            ModularWidget::new(())
                .children_fn(move |()| {
                    visits.fetch_add(1, Ordering::Relaxed);
                    ChildrenIds::new()
                })
                .prepare()
                .with_props(Dimensions::fixed(16.px(), 24.px()))
        };
        let unmarked = ModularWidget::new_multi_parent(
            (0..4096)
                .map(|_| leaf(Arc::clone(&unmarked_visits)))
                .collect(),
        );
        let marked =
            ModularWidget::new_parent(leaf(Arc::clone(&marked_visits)).with_snap_area(true))
                .prepare()
                .with_snap_area(true)
                .with_props(Dimensions::fixed(20.px(), 28.px()));
        let subtree =
            ModularWidget::new_multi_parent(vec![unmarked.prepare().erased(), marked.erased()])
                .prepare();
        let root = ModularWidget::new_parent(subtree)
            .layout_fn(move |child, ctx, _, size| {
                ctx.run_layout(child, size);
                ctx.place_child(child, Point::ORIGIN);

                let marked_before = marked_visits.load(Ordering::Relaxed);
                let unmarked_before = unmarked_visits.load(Ordering::Relaxed);
                for _ in 0..32 {
                    let areas = ctx.child_snap_areas(child);
                    assert_eq!(areas.len(), 1);
                    assert_eq!(areas[0].rect, Rect::new(0., 0., 16., 24.));
                    assert_eq!(areas[0].group, Some(Rect::new(0., 0., 20., 28.)));
                }
                let marked = marked_visits.load(Ordering::Relaxed) - marked_before;
                let unmarked = unmarked_visits.load(Ordering::Relaxed) - unmarked_before;
                tracing::info!("32 snap queries visited {marked} marked and {unmarked} unmarked leaf child lists");
                assert!(marked <= 32);
                assert_eq!(unmarked, 0);
            })
            .prepare();
        let _ = TestHarness::create_with_size(test_property_set(), root, (100, 100));
    }

    #[test]
    fn autohidden_scrollbar() {
        let widget = Portal::new(Flex::column().with_fixed_spacer(1000.px()).prepare())
            .prepare()
            .with_props(AutoHideScrollBar(true));

        let mut default_props = test_property_set();
        default_props.insert::<ScrollBar, _>(crate::properties::Collapsible(true));

        let mut harness = TestHarness::create_with_size(default_props, widget, (200, 200));

        assert_render_snapshot!(harness, "portal_scrollbar_autohidden");

        harness.mouse_move((150., 50.));
        harness.animate_ms(300);
        assert_render_snapshot!(harness, "portal_scrollbar_shown_on_mouse_jiggle");
    }

    #[test]
    fn tabbing_to_a_control_below_the_fold_scrolls_it_into_view() {
        let last = WidgetTag::named("last");
        let mut column = Flex::column();
        for index in 0..8 {
            let tag = if index == 7 { Some(last) } else { None };
            column = column.with_fixed(button("go", 0.0, tag));
        }
        let portal = Portal::new(column.prepare())
            .constrain_horizontal(true)
            .prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), portal, (100, 100));
        let _ = harness.render();
        let last_id = harness.get_widget(last).id();
        for _ in 0..12 {
            harness.press_tab_key(false);
            if harness.focused_widget_id() == Some(last_id) {
                break;
            }
        }
        assert_eq!(harness.focused_widget_id(), Some(last_id));
        let _ = harness.render();
        let bounds = harness.access_node(last).unwrap().bounding_box().unwrap();
        assert!(bounds.y0 >= 0.0 && bounds.y1 <= 100.0, "{bounds:?}");
    }

    /// Eight buttons, 40 tall and 10 apart, in a portal `height` tall.
    fn column_of_buttons(
        height: u32,
        tags: &[(usize, WidgetTag<Button>)],
    ) -> (TestHarness<Portal<Flex>>, WidgetTag<Portal<Flex>>) {
        let portal_tag = WidgetTag::named("portal");
        let mut column = Flex::column();
        for index in 0..8 {
            let tag = tags
                .iter()
                .find(|(at, _)| *at == index)
                .map(|(_, tag)| *tag);
            column = column.with_fixed(button("go", 0.0, tag));
        }
        let portal = NewWidget::new(Portal::new(column.prepare()).constrain_horizontal(true))
            .with_tag(portal_tag);
        let harness = TestHarness::create_with_size(test_property_set(), portal, (100, height));
        (harness, portal_tag)
    }

    #[test]
    fn a_control_that_takes_the_focus_shows_with_room_around_it() {
        // The buttons lie over 0..40, 50..90, 100..140 and so on.
        // In the lower view there is less space than that.
        for (height, room) in [(60, 8.), (44, 2.)] {
            let control = WidgetTag::unique();
            let (mut harness, portal) = column_of_buttons(height, &[(4, control)]);
            let view_top =
                |harness: &TestHarness<_>| harness.get_widget(portal).inner().get_viewport_pos().y;
            let control = harness.get_widget(control).id();
            while harness.focused_widget_id() != Some(control) {
                harness.press_tab_key(false);
            }
            assert_eq!(view_top(&harness) + f64::from(height), 240. + room);

            harness.press_tab_key(false);
            harness.press_tab_key(true);
            assert_eq!(view_top(&harness), 200. - room);
        }
    }

    fn focus_with_access_action(harness: &mut TestHarness<impl Widget>, target: WidgetId) {
        harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::Focus,
            target_tree: accesskit::TreeId::ROOT,
            target_node: target.to_raw().into(),
            data: None,
        });
    }

    /// Where the widget is drawn in the window, from its top to its bottom.
    fn drawn_at(ctx: &QueryCtx<'_>) -> Range<f64> {
        let rect = ctx.window_transform().transform_rect_bbox(ctx.border_box());
        rect.y0..rect.y1
    }

    /// Where the inside of the widget is in the window, from its top to its bottom.
    fn content_drawn_at(ctx: &QueryCtx<'_>) -> Range<f64> {
        let rect = ctx
            .window_transform()
            .transform_rect_bbox(ctx.content_box());
        rect.y0..rect.y1
    }

    /// A view of 100 by `height` that scrolls over `inner`, which is 130.3 from the top.
    fn show_in_outer_view(
        inner: NewWidget<Portal<Flex>>,
        height: u32,
        scale: f64,
    ) -> TestHarness<Portal<Flex>> {
        let content = Flex::column()
            .with_fixed(block(130.3))
            .with_fixed(inner)
            .with_fixed(block(170.));
        let outer = Portal::new(content.prepare()).constrain_horizontal(true);
        let params = TestHarnessParams::default()
            .with_size((100, height))
            .with_scale(scale);
        TestHarness::create_with(test_property_set(), outer.prepare(), params)
    }

    #[test]
    fn a_control_in_a_scrolled_view_shows_in_the_view_around_it() {
        const CONTROLS: usize = 14;
        const ROOM: f64 = 8.;
        const PIXEL: f64 = 1.;
        // The outer view shows less than the inner one, about as much, and more than it.
        for (outer_height, inner_height) in [(100, 160.), (130, 120.), (200, 90.)] {
            for scale in [1., 1.25, 1.5] {
                let controls = (0..CONTROLS)
                    .map(|_| WidgetTag::unique())
                    .collect::<Vec<_>>();
                let list = controls.iter().fold(Flex::column(), |list, tag| {
                    list.with_fixed(button("go", 0., Some(*tag)))
                });
                let inner = Portal::new(list.prepare())
                    .constrain_horizontal(true)
                    .prepare()
                    .with_props(Dimensions::fixed(80.px(), inner_height.px()));
                let mut harness = show_in_outer_view(inner, outer_height, scale);
                let outer_height = f64::from(outer_height);

                let down = 0..CONTROLS;
                let up = (0..CONTROLS).rev();
                for control in down.chain(up) {
                    let id = harness.get_widget(controls[control]).id();
                    focus_with_access_action(&mut harness, id);
                    let shown = drawn_at(harness.get_widget_with_id(id).ctx());
                    let before = shown.start - ROOM + PIXEL;
                    let after = outer_height - shown.end - ROOM + PIXEL;
                    assert!(
                        before >= 0. && after >= 0.,
                        "{shown:?} in a view of {outer_height}, at scale {scale}"
                    );
                    if outer_height < inner_height && (3..CONTROLS - 3).contains(&control) {
                        // It scrolls no further than that.
                        assert!(
                            before.min(after) <= 2. * PIXEL,
                            "{shown:?}, at scale {scale}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_scroll_bar_that_gets_the_focus_scrolls_the_view_around_it_only() {
        const START: Point = Point::new(0., 60.);
        let list = Flex::column().with_fixed(block(400.));
        let inner = WidgetTag::unique();
        let portal = Portal::new(list.prepare())
            .prepare()
            .with_tag(inner)
            .with_props(Dimensions::fixed(80.px(), 90.px()));
        let mut harness = show_in_outer_view(portal, 100, 1.);
        harness.edit_widget(inner, |mut portal| {
            Portal::set_viewport_pos(&mut portal, START);
        });

        let bar = harness.get_widget(inner).inner().scrollbar_vertical.id();
        focus_with_access_action(&mut harness, bar);
        assert!(harness.get_widget_with_id(bar).ctx().is_focus_target());
        assert_eq!(harness.get_widget(inner).get_viewport_pos(), START);
        let bar = drawn_at(harness.get_widget_with_id(bar).ctx());
        assert!(bar.start >= 0. && bar.end <= 100., "{bar:?}");
    }

    #[test]
    fn a_control_longer_than_its_view_shows_in_the_view_around_it() {
        const INNER_HEIGHT: f64 = 90.;
        let (control, inner_tag) = (WidgetTag::unique(), WidgetTag::unique());
        let tall = NewWidget::new(Button::with_text("go"))
            .with_tag(control)
            .with_props(Dimensions::fixed(70.px(), 400.px()));
        let inner = Portal::new(Flex::column().with_fixed(tall).prepare())
            .constrain_horizontal(true)
            .prepare()
            .with_tag(inner_tag)
            .with_props(Dimensions::fixed(80.px(), INNER_HEIGHT.px()));
        let mut harness = show_in_outer_view(inner, 100, 1.);

        for start in [0., 1000.] {
            harness.edit_root_widget(|mut outer| {
                Portal::set_viewport_pos(&mut outer, Point::new(0., start));
            });
            harness.scroll_into_view(control);
            let inner = drawn_at(harness.get_widget(inner_tag).ctx());
            assert!(inner.start >= 0. && inner.end <= 100., "{inner:?}");
        }
    }

    #[test]
    fn pressing_a_control_at_the_fold_takes_focus_without_scrolling() {
        // Button 2 lies over 100..140, half below the fold of a 120 view.
        let pressed = WidgetTag::named("pressed");
        let (mut harness, portal) = column_of_buttons(120, &[(2, pressed)]);
        let _ = harness.render();
        harness.mouse_move((35.0, 110.0));
        harness.mouse_button_press(None);
        let pressed_id = harness.get_widget(pressed).id();
        assert_eq!(harness.focused_widget_id(), Some(pressed_id));
        // The content stays under the held button.
        assert_eq!(
            harness.get_widget(portal).inner().get_viewport_pos(),
            Point::ZERO
        );
    }

    #[test]
    fn focus_from_assistive_technology_brings_a_control_into_view() {
        let last = WidgetTag::named("last");
        let (mut harness, portal) = column_of_buttons(100, &[(7, last)]);
        let _ = harness.render();
        let last_id = harness.get_widget(last).id();
        focus_with_access_action(&mut harness, last_id);
        assert_eq!(harness.focused_widget_id(), Some(last_id));
        assert!(harness.get_widget(portal).inner().get_viewport_pos().y > 0.0);
    }

    #[test]
    fn tabbing_to_a_scroll_view_keeps_where_it_was_scrolled() {
        let inner_tag = WidgetTag::named("inner");
        let tall = SizedBox::empty().size(100.px(), 400.px()).prepare();
        let inner = NewWidget::new(Portal::new(tall)).with_tag(inner_tag);
        let column = Flex::column()
            .with_fixed(button("go", 0.0, None))
            .with_fixed(inner.with_props(Dimensions::fixed(100.px(), 100.px())))
            .prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), column, (100, 300));
        harness.edit_widget(inner_tag, |mut portal| {
            Portal::set_viewport_pos(&mut portal, Point::new(0.0, 250.0))
        });
        let inner_id = harness.get_widget(inner_tag).id();
        for _ in 0..4 {
            harness.press_tab_key(false);
            if harness.focused_widget_id() == Some(inner_id) {
                break;
            }
        }
        assert_eq!(harness.focused_widget_id(), Some(inner_id));
        assert_eq!(
            harness.get_widget(inner_tag).inner().get_viewport_pos(),
            Point::new(0.0, 250.0)
        );
    }

    #[test]
    fn an_axis_that_cannot_scroll_has_no_progress() {
        let content = SizedBox::empty().size(100.px(), 300.px()).prepare();
        let mut harness = TestHarness::create_with_size(
            test_property_set(),
            Portal::new(content).prepare(),
            (100, 100),
        );
        harness.edit_root_widget(|mut portal| {
            assert!(Portal::set_viewport_pos(&mut portal, Point::new(0., 50.)));
            let across = Portal::horizontal_scrollbar_mut(&mut portal);
            assert_eq!(across.widget.cursor_progress(), 0.);
            drop(across);
            let along = Portal::vertical_scrollbar_mut(&mut portal);
            assert_eq!(along.widget.cursor_progress(), 0.25);
        });
    }

    #[test]
    fn scrolling_to_a_child_keeps_the_other_scroll_bar_finite() {
        let target = WidgetTag::unique();
        let column = Flex::column()
            .with_fixed(SizedBox::empty().size(100.px(), 280.px()).prepare())
            .with_fixed(
                SizedBox::empty()
                    .size(100.px(), 20.px())
                    .prepare()
                    .with_tag(target),
            )
            .prepare()
            .with_props(Gap::ZERO);
        let mut harness = TestHarness::create_with_size(
            test_property_set(),
            Portal::new(column).prepare(),
            (100, 100),
        );
        harness.scroll_into_view(target);
        harness.edit_root_widget(|mut portal| {
            let across = Portal::horizontal_scrollbar_mut(&mut portal);
            assert_eq!(across.widget.cursor_progress(), 0.);
            drop(across);
            let along = Portal::vertical_scrollbar_mut(&mut portal);
            assert_eq!(along.widget.cursor_progress(), 1.);
        });
    }

    /// A view of 60 by `height`, `top` below a pixel, on a column with these children.
    fn show_off_the_pixels(
        children: impl IntoIterator<Item = NewWidget<SizedBox>>,
        top: f64,
        height: f64,
        scale: f64,
    ) -> (TestHarness<impl Widget>, WidgetTag<Portal<Flex>>) {
        let portal_tag = WidgetTag::unique();
        let column = children.into_iter().fold(Flex::column(), Flex::with_fixed);
        let content = column.prepare().with_props(Gap::ZERO);
        let portal = Portal::new(content).prepare().with_tag(portal_tag);
        let root = ModularWidget::new_parent(portal).layout_fn(move |child, ctx, _, _| {
            ctx.run_layout(child, Size::new(60., height));
            ctx.place_child(child, Point::new(0., top));
        });
        let params = TestHarnessParams::default()
            .with_size((120, 120))
            .with_scale(scale);
        let mut harness = TestHarness::create_with(test_property_set(), root.prepare(), params);
        let _ = harness.redraw();
        (harness, portal_tag)
    }

    fn block(height: f64) -> NewWidget<SizedBox> {
        SizedBox::empty().size(40.px(), height.px()).prepare()
    }

    #[test]
    fn a_widget_can_be_removed_right_after_it_asked_to_be_scrolled_to() {
        let leaving = WidgetTag::unique();
        let asks = ModularWidget::new(()).access_event_fn(|_, ctx, _, _| {
            ctx.request_scroll_to_this();
        });
        let rows = Flex::column().with_fixed(asks.prepare().with_tag(leaving));
        let rows = rows.prepare();
        let rows_id = rows.id();
        let removes = ModularWidget::new_parent(rows).access_event_fn(move |_, ctx, _, _| {
            ctx.mutate_later(rows_id, |mut rows| {
                Flex::remove(&mut rows.downcast(), 0);
            });
        });
        let view = Portal::new(removes.prepare()).prepare();
        let mut harness = TestHarness::create(test_property_set(), view);
        let target = harness.get_widget(leaving).id();
        harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: target.to_raw().into(),
            data: None,
        });
        assert!(harness.try_get_widget_with_id(target).is_none());
    }

    #[test]
    fn padding_that_ends_within_a_pixel_cuts_off_nothing() {
        for scale in [1., 1.25, 1.5] {
            let tags = [(); 6].map(|_| WidgetTag::unique());
            let rows = tags.iter().fold(Flex::column(), |rows, tag| {
                let button = Button::with_text("go").prepare().with_tag(*tag);
                rows.with_fixed(button.with_props(Dimensions::fixed(60.px(), 30.px())))
            });
            let inner = Portal::new(rows.prepare()).constrain_horizontal(true);
            let inner_tag = WidgetTag::unique();
            let inner = inner.prepare().with_tag(inner_tag).with_props((
                Dimensions::fixed(90.px(), 80.4.px()),
                Padding::all(7.3.px()),
                BorderWidth::all(2.px()),
            ));
            let mut harness = show_in_outer_view(inner, 60, scale);
            harness.edit_root_widget(|mut outer| {
                outer.insert_prop(Padding::all(3.7.px()));
            });
            let outer_tag = harness.root_tag();

            // The first and the last can't be scrolled any further from the padding.
            let between = &tags[1..tags.len() - 1];
            for tag in between.iter().chain(between.iter().rev()) {
                harness.scroll_into_view(*tag);
                let row = drawn_at(harness.get_widget(*tag).ctx());
                for view in [
                    content_drawn_at(harness.get_widget(inner_tag).ctx()),
                    content_drawn_at(harness.get_widget(outer_tag).ctx()),
                ] {
                    assert!(
                        view.start < row.start + 1e-6 && row.end - 1e-6 < view.end,
                        "{row:?} in {view:?} at {scale}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_thumb_is_where_a_new_layout_would_put_it() {
        let (first, last) = (WidgetTag::unique(), WidgetTag::unique());
        let rows = [
            block(20.).with_tag(first),
            block(260.),
            block(20.).with_tag(last),
        ];
        let (mut harness, portal_tag) = show_off_the_pixels(rows, 0., 60.6, 1.);

        for (scroll_by, expected) in [
            ("position", Some(1.)),
            ("child", Some(0.)),
            ("child at the end", Some(1.)),
            ("wheel, back", None),
            ("wheel, to the end", Some(1.)),
            ("thumb, to the start", Some(0.)),
            ("thumb", None),
            ("thumb, to the end", Some(1.)),
        ] {
            match scroll_by {
                "position" => {
                    harness.edit_widget(portal_tag, |mut portal| {
                        Portal::set_viewport_pos(&mut portal, Point::new(0., f64::INFINITY))
                    });
                }
                "child" => harness.scroll_into_view(first),
                "child at the end" => harness.scroll_into_view(last),
                "wheel, back" => {
                    harness.mouse_move((10., 20.));
                    harness.mouse_wheel(Vec2::new(0., 31.7));
                }
                "wheel, to the end" => harness.mouse_wheel(Vec2::new(0., -1000.)),
                _ => {
                    let (from, to) = match scroll_by {
                        "thumb, to the start" => (55., 0.),
                        "thumb" => (5., 20.),
                        _ => (25., 119.),
                    };
                    harness.mouse_move((57., from));
                    harness.mouse_button_press(None);
                    harness.mouse_move((57., to));
                    harness.mouse_button_release(None);
                }
            }
            let mut progress = || {
                harness.edit_widget(portal_tag, |mut portal| {
                    portal.ctx.request_layout();
                    let scrollbar = Portal::vertical_scrollbar_mut(&mut portal);
                    scrollbar.widget.cursor_progress()
                })
            };
            let scrolled = progress();
            assert_eq!(scrolled, progress(), "{scroll_by}");
            match expected {
                Some(expected) => assert_eq!(scrolled, expected, "{scroll_by}"),
                None => assert!(scrolled > 0. && scrolled < 1., "{scroll_by}"),
            }
        }
    }

    #[test]
    fn a_child_scrolled_into_view_is_not_cut_off() {
        for scale in [1., 1.25, 1.5, 2.] {
            for top in [0., 0.3, 0.5, 2.7] {
                for height in [40., 40.4, 40.6, 41.5] {
                    let child = WidgetTag::unique();
                    let rows = [block(130.3), block(17.).with_tag(child), block(150.)];
                    let (mut harness, portal) = show_off_the_pixels(rows, top, height, scale);
                    for start in [0., 1000.] {
                        harness.edit_widget(portal, |mut portal| {
                            Portal::set_viewport_pos(&mut portal, Point::new(0., start))
                        });
                        harness.scroll_into_view(child);
                        let shown = |ctx: &QueryCtx<'_>| {
                            let drawn = drawn_at(ctx);
                            (drawn.start * scale).round()..(drawn.end * scale).round()
                        };
                        let view = shown(harness.get_widget(portal).ctx());
                        let child = shown(harness.get_widget(child).ctx());
                        assert!(
                            view.start <= child.start && child.end <= view.end,
                            "{child:?} in {view:?}, at scale {scale}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_child_shows_in_a_view_that_its_content_is_too_long_for() {
        let last = WidgetTag::unique();
        let column = Flex::column()
            .with_fixed(block(100.))
            .with_fixed(block(20.).with_tag(last))
            .prepare()
            .with_props(Gap::ZERO);
        let portal = Portal::new(column)
            .constrain_horizontal(true)
            .constrain_vertical(true)
            .prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), portal, (60, 50));
        harness.scroll_into_view(last);
        assert_eq!(harness.root_widget().get_viewport_pos().y, 70.);
    }

    #[test]
    fn fitted_content_takes_exactly_the_width_of_a_constrained_view() {
        // Wider than its view: fitted along the constrained axis, it is
        // given the view's width, not its own.
        let column_tag = WidgetTag::named("column");
        let wide = SizedBox::empty().size(300.px(), 50.px()).prepare();
        let column = NewWidget::new(Flex::column().with_fixed(wide)).with_tag(column_tag);
        let portal = Portal::new(column)
            .constrain_horizontal(true)
            .content_fits(true)
            .prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), portal, (100, 100));
        let _ = harness.render();
        let column_bounds = harness.access_node(column_tag).unwrap().bounding_box();
        assert_eq!(column_bounds.map(|bounds| bounds.width()), Some(100.0));
    }

    #[test]
    fn fitted_content_fills_a_tall_view_and_keeps_its_basis_in_a_short_one() {
        use crate::widgets::{FlexBasis, FlexParams};
        // The theme puts 10 between flex children, so the fitted list gets 300 - 100 - 10.
        for (fits, height, expected) in [(true, 300, 190.0), (true, 120, 50.0), (false, 300, 400.0)]
        {
            let list_tag = WidgetTag::named("list");
            let fixed = SizedBox::empty().size(100.px(), 100.px()).prepare();
            let tall = SizedBox::empty().size(100.px(), 400.px()).prepare();
            let list = NewWidget::new(Portal::new(tall)).with_tag(list_tag);
            let column = Flex::column()
                .with_fixed(fixed)
                .with(list, FlexParams::new(1.0, FlexBasis::Length(50.px()), None))
                .prepare();
            let portal = Portal::new(column)
                .constrain_horizontal(true)
                .content_fits(fits)
                .prepare();
            let mut harness =
                TestHarness::create_with_size(test_property_set(), portal, (100, height));
            let _ = harness.render();
            let bounds = harness
                .access_node(list_tag)
                .unwrap()
                .bounding_box()
                .unwrap();
            assert_eq!(bounds.height(), expected, "fits {fits}, view {height}");
        }
    }

    #[test]
    fn portal_accessibility_node_exposes_scroll() {
        let portal_tag = WidgetTag::named("portal");
        let content = SizedBox::empty().size(300.px(), 300.px()).prepare();
        let portal = Portal::new(content).prepare().with_tag(portal_tag);

        let mut harness = TestHarness::create_with_size(test_property_set(), portal, (100, 100));
        let _ = harness.render();

        let node = harness.access_node(portal_tag).unwrap();

        assert_eq!(node.data().role(), Role::ScrollView);
        assert!(node.data().supports_action(accesskit::Action::ScrollDown));
        assert!(!node.data().supports_action(accesskit::Action::ScrollUp));
        assert!(
            node.data()
                .child_supports_action(accesskit::Action::ScrollIntoView)
        );
        assert_eq!(node.data().scroll_y_min(), Some(0.0));
        assert!(node.data().scroll_y_max().is_some());
        assert_eq!(node.data().scroll_y(), Some(0.0));

        harness.edit_widget(portal_tag, |mut portal| {
            Portal::pan_viewport_by(&mut portal, Vec2::new(0., 99999.));
        });
        harness.render();

        let node = harness.access_node(portal_tag).unwrap();
        assert!(!node.data().supports_action(accesskit::Action::ScrollDown));
        assert!(node.data().supports_action(accesskit::Action::ScrollUp));
    }

    #[test]
    fn portal_keyboard_scroll_updates_access_tree() {
        let portal_tag = WidgetTag::named("portal");
        let content = SizedBox::empty().size(300.px(), 300.px()).prepare();
        let portal = Portal::new(content).prepare().with_tag(portal_tag);

        let mut harness = TestHarness::create_with_size(test_property_set(), portal, (100, 100));
        let _ = harness.render();

        harness.focus_on(portal_tag);

        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::PageDown)));
        let _ = harness.render();

        let node = harness.access_node(portal_tag).unwrap();
        assert!(node.data().scroll_y().unwrap_or(0.0) > 0.0);
    }

    #[test]
    fn an_arrow_and_a_request_scroll_a_low_view_by_less_than_itself() {
        let tag = WidgetTag::unique();
        let content = SizedBox::empty().size(600.px(), 600.px()).prepare();
        let portal = Portal::new(content).prepare().with_tag(tag);
        let mut harness = TestHarness::create_with_size(test_property_set(), portal, (90, 100));
        harness.focus_on(tag);
        let position = |harness: &TestHarness<_>| harness.get_widget(tag).inner().viewport_pos;

        for key in [NamedKey::ArrowDown, NamedKey::ArrowRight] {
            harness.process_text_event(TextEvent::key_down(Key::Named(key)));
        }
        assert_eq!(position(&harness), Point::new(70., 80.));

        let target = harness.get_widget(tag).id();
        for action in [
            accesskit::Action::ScrollDown,
            accesskit::Action::ScrollRight,
        ] {
            harness.process_access_event(accesskit::ActionRequest {
                action,
                target_tree: accesskit::TreeId::ROOT,
                target_node: target.to_raw().into(),
                data: None,
            });
        }
        assert_eq!(position(&harness), Point::new(140., 160.));
    }

    #[test]
    fn unfocusable_portal_scrolls_from_focused_descendant() {
        let portal_tag = WidgetTag::named("portal");
        let button_tag = WidgetTag::named("button");
        let content = Flex::column()
            .with_fixed(NewWidget::new(Button::with_text("Inside")).with_tag(button_tag))
            .with_fixed_spacer(500.px())
            .prepare();
        let portal = NewWidget::new(Portal::new(content).focusable(false)).with_tag(portal_tag);

        let mut harness = TestHarness::create_with_size(test_property_set(), portal, (100, 100));
        let _ = harness.render();

        let portal_id = harness.get_widget(portal_tag).id();
        let button_id = harness.get_widget(button_tag).id();
        let node = harness.access_node(portal_tag).unwrap();
        assert!(!node.data().supports_action(accesskit::Action::Focus));

        // Tab skips the portal and lands on its first focusable descendant.
        harness.press_tab_key(false);
        assert_eq!(harness.focused_widget_id(), Some(button_id));

        // Keys the button leaves unhandled bubble up and scroll the portal.
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::PageDown)));
        let _ = harness.render();
        let node = harness.access_node(portal_tag).unwrap();
        assert!(node.data().scroll_y().unwrap_or(0.0) > 0.0);

        // Turning focus back on puts the portal before the button in the focus chain.
        harness.edit_widget(portal_tag, |mut portal| {
            Portal::set_focusable(&mut portal, true);
        });
        let _ = harness.render();
        let node = harness.access_node(portal_tag).unwrap();
        assert!(node.data().supports_action(accesskit::Action::Focus));

        harness.focus_on(button_tag);
        harness.press_tab_key(true);
        assert_eq!(harness.focused_widget_id(), Some(portal_id));
    }

    // Helper function for panning tests
    fn make_range(repr: &str) -> Range<f64> {
        let repr = &repr[repr.find('_').unwrap()..];

        let start = repr.find('x').unwrap();
        let end = repr[start..].find('_').unwrap() + start;

        assert!(repr[end..].chars().all(|c| c == '_'));

        (start as f64)..(end as f64)
    }

    #[test]
    fn test_pan_to_same() {
        let initial_range = make_range("_______xxxx_____");
        let target_range = make_range(" _______xxxx_____");
        let result_range = make_range(" _______xxxx_____");

        assert_eq!(compute_pan_range(initial_range, target_range), result_range);
    }

    #[test]
    fn test_pan_to_smaller() {
        let initial_range = make_range("_____xxxxxxxx___");
        let target_range = make_range(" _______xxxx_____");
        let result_range = make_range(" _____xxxxxxxx___");

        assert_eq!(compute_pan_range(initial_range, target_range), result_range);
    }

    #[test]
    fn test_pan_to_larger() {
        let initial_range = make_range("_______xxxx_____");
        let target_range = make_range(" _____xxxxxxxx___");
        let result_range = make_range(" _______xxxx_____");

        assert_eq!(compute_pan_range(initial_range, target_range), result_range);
    }

    #[test]
    fn test_pan_to_left() {
        let initial_range = make_range("_______xxxx_____");
        let target_range = make_range(" ____xx__________");
        let result_range = make_range(" ____xxxx________");

        assert_eq!(compute_pan_range(initial_range, target_range), result_range);
    }

    #[test]
    fn test_pan_to_left_intersects() {
        let initial_range = make_range("_______xxxxx____");
        let target_range = make_range(" ____xxxx________");
        let result_range = make_range(" ____xxxxx_______");

        assert_eq!(compute_pan_range(initial_range, target_range), result_range);
    }

    #[test]
    fn test_pan_to_left_larger() {
        let initial_range = make_range("__________xx____");
        let target_range = make_range(" ____xxxx________");
        let result_range = make_range(" ______xx________");

        assert_eq!(compute_pan_range(initial_range, target_range), result_range);
    }

    #[test]
    fn test_pan_to_left_larger_intersects() {
        let initial_range = make_range("_______xx_______");
        let target_range = make_range(" ____xxxx________");
        let result_range = make_range(" ______xx________");

        assert_eq!(compute_pan_range(initial_range, target_range), result_range);
    }

    #[test]
    fn test_pan_to_right() {
        let initial_range = make_range("_____xxxx_______");
        let target_range = make_range(" __________xx____");
        let result_range = make_range(" ________xxxx____");

        assert_eq!(compute_pan_range(initial_range, target_range), result_range);
    }

    #[test]
    fn test_pan_to_right_intersects() {
        let initial_range = make_range("____xxxxx_______");
        let target_range = make_range(" ________xxxx____");
        let result_range = make_range(" _______xxxxx____");

        assert_eq!(compute_pan_range(initial_range, target_range), result_range);
    }

    #[test]
    fn test_pan_to_right_larger() {
        let initial_range = make_range("____xx__________");
        let target_range = make_range(" ________xxxx____");
        let result_range = make_range(" ________xx______");

        assert_eq!(compute_pan_range(initial_range, target_range), result_range);
    }

    #[test]
    fn test_pan_to_right_larger_intersects() {
        let initial_range = make_range("_______xx_______");
        let target_range = make_range(" ________xxxx____");
        let result_range = make_range(" ________xx______");

        assert_eq!(compute_pan_range(initial_range, target_range), result_range);
    }
}
