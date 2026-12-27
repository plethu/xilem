// Copyright 2020 the Xilem Authors and the Druid Authors
// SPDX-License-Identifier: Apache-2.0

use std::{any::TypeId, ops::Range};

use accesskit::{Node, Role};
use tracing::{Span, trace_span};

use crate::core::{
    AccessCtx, AccessEvent, AsDynWidget, ChildrenIds, ComposeCtx, DirectionUse, EventCtx,
    FocusDirection, FromDynWidget, LayoutCtx, MeasureCtx, NewWidget, NoAction, PaintCtx,
    PointerEvent, PointerScrollEvent, PropertiesMut, PropertiesRef, Property, QueryCtx,
    RegisterCtx, TextEvent, Update, UpdateCtx, UsesProperty, Widget, WidgetId, WidgetMut,
    WidgetPod, WidgetRef, find_widget_under_pointer,
};
use crate::dpi::{LogicalPosition, PhysicalPosition};
use crate::imaging::Painter;
use crate::kurbo::{Axis, BezPath, Cap, Point, Rect, Size, Stroke, Vec2};
use crate::layout::{AsUnit, LayoutSize, LenDef, LenReq, Length, SizeDef};
use crate::peniko::Color;
use crate::properties::{AutoHideScrollBar, Background, ContentColor, ScrollHint};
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
    /// Where the vertical axis comes to rest.
    snap: ScrollSnap,
    /// Where the content was asked to be, which isn't where it rests if it has snap areas.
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
    /// How much of the view the vertical scrollbar is over.
    scrollbar_vertical_width: f64,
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
            scrollbar_vertical_width: 0.,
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
    fn scroll_range(&self, portal_size: Size, content_size: Size) -> Size {
        let hidden = (content_size - portal_size).max(Size::ZERO);
        Size::new(hidden.width, self.snap.end().max(0.))
    }

    fn update_scrollbars_from_viewport(&mut self, ctx: &mut EventCtx<'_>) {
        for (scrollbar, offset) in self.scrollbars_mut() {
            let (scrollbar, mut scrollbar_ctx) = ctx.get_raw_mut(scrollbar);
            scrollbar.show_offset(offset);
            scrollbar_ctx.request_render();
        }
    }

    fn set_viewport_pos_event_ctx(
        &mut self,
        ctx: &mut EventCtx<'_>,
        portal_size: Size,
        content_size: Size,
        pos: Point,
    ) -> bool {
        let changed = self.set_viewport_pos_raw(portal_size, content_size, pos);
        if changed {
            ctx.request_compose();
            // The viewport position is part of this widget's accessibility node.
            ctx.request_accessibility_update();
            // For the hints.
            ctx.request_post_paint();
            self.update_scrollbars_from_viewport(ctx);
        }
        changed
    }

    fn pan_viewport_by_event_ctx(
        &mut self,
        ctx: &mut EventCtx<'_>,
        portal_size: Size,
        content_size: Size,
        mut delta: Vec2,
    ) -> bool {
        if self.constrain_horizontal {
            delta.x = 0.0;
        }
        if self.constrain_vertical {
            delta.y = 0.0;
        }
        if delta.x == 0.0 && delta.y == 0.0 {
            return false;
        }
        self.set_viewport_pos_event_ctx(ctx, portal_size, content_size, self.viewport_pos + delta)
    }

    fn sync_viewport_from_scrollbars(
        &mut self,
        ctx: &mut EventCtx<'_>,
        portal_size: Size,
        content_size: Size,
    ) -> bool {
        let mut changed = false;
        let scroll_range = self.scroll_range(portal_size, content_size);

        {
            let (scrollbar, _) = ctx.get_raw_mut(&mut self.scrollbar_horizontal);
            if scrollbar.moved {
                scrollbar.moved = false;
                let x = scrollbar.cursor_progress * scroll_range.width;
                changed |= self.set_viewport_pos_raw(
                    portal_size,
                    content_size,
                    Point::new(x, self.viewport_pos.y),
                );
            }
        }
        {
            let (scrollbar, _) = ctx.get_raw_mut(&mut self.scrollbar_vertical);
            if scrollbar.moved {
                scrollbar.moved = false;
                let y = scrollbar.cursor_progress * scroll_range.height;
                changed |= self.set_viewport_pos_raw(
                    portal_size,
                    content_size,
                    Point::new(self.viewport_pos.x, y),
                );
            }
        }

        if changed {
            ctx.request_compose();
            ctx.request_accessibility_update();
            // For the hints.
            ctx.request_post_paint();
            self.update_scrollbars_from_viewport(ctx);
        }

        changed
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
        Point::new(self.viewport_pos.x, self.snap.rest(self.viewport_pos.y))
    }

    // TODO - rename
    fn set_viewport_pos_raw(&mut self, portal_size: Size, content_size: Size, pos: Point) -> bool {
        let viewport_max_pos = self.scroll_range(portal_size, content_size);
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

    fn set_viewport_y_event_ctx(
        &mut self,
        ctx: &mut EventCtx<'_>,
        portal_size: Size,
        content_size: Size,
        y: f64,
    ) -> bool {
        if self.constrain_vertical {
            return false;
        }
        let pos = Point::new(self.viewport_pos.x, y);
        self.set_viewport_pos_event_ctx(ctx, portal_size, content_size, pos)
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
        let portal_size = this.widget.portal_size;
        let content_size = this.widget.content_size;

        let pos_changed = this
            .widget
            .set_viewport_pos_raw(portal_size, content_size, position);
        if pos_changed {
            for (scrollbar, offset) in this.widget.scrollbars_mut() {
                let mut scrollbar = this.ctx.get_mut(scrollbar);
                scrollbar.widget.show_offset(offset);
                scrollbar.ctx.request_render();
            }
            this.ctx.request_compose();
            this.ctx.request_accessibility_update();
            // For the hints.
            this.ctx.request_post_paint();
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

impl<W: Widget> UsesProperty<ContentColor> for Portal<W> {}
impl<W: Widget> UsesProperty<ScrollHint> for Portal<W> {}
impl<W: Widget> UsesProperty<AutoHideScrollBar> for Portal<W> {}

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
        let content_size = self.content_size;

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

                if self.pan_viewport_by_event_ctx(ctx, portal_size, content_size, delta) {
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
        if self.sync_viewport_from_scrollbars(ctx, portal_size, content_size) {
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
        let content_size = self.content_size;
        let target = ctx.target();
        let scrollbar_target = self.is_scrollbar(target);

        if let TextEvent::Keyboard(event) = event
            && event.state.is_down()
            // Avoid scrolling the portal when the focused widget is one of its scrollbars.
            // Scrollbars are focusable for keyboard users, and in that case they should own
            // the arrow/page/home/end keys.
            && !scrollbar_target
        {
            let line = 120.0;

            use crate::core::keyboard::{Key, NamedKey};
            let mut did_scroll = false;
            match &event.key {
                Key::Named(NamedKey::PageDown) => {
                    let y = self.snap.page_after(self.resting_viewport_pos().y);
                    did_scroll |= self.set_viewport_y_event_ctx(ctx, portal_size, content_size, y);
                }
                Key::Named(NamedKey::PageUp) => {
                    let y = self.snap.page_before(self.resting_viewport_pos().y);
                    did_scroll |= self.set_viewport_y_event_ctx(ctx, portal_size, content_size, y);
                }
                Key::Named(NamedKey::ArrowDown) => {
                    did_scroll |= self.pan_viewport_by_event_ctx(
                        ctx,
                        portal_size,
                        content_size,
                        Vec2::new(0.0, line),
                    );
                }
                Key::Named(NamedKey::ArrowUp) => {
                    did_scroll |= self.pan_viewport_by_event_ctx(
                        ctx,
                        portal_size,
                        content_size,
                        Vec2::new(0.0, -line),
                    );
                }
                Key::Named(NamedKey::ArrowRight) => {
                    did_scroll |= self.pan_viewport_by_event_ctx(
                        ctx,
                        portal_size,
                        content_size,
                        Vec2::new(line, 0.0),
                    );
                }
                Key::Named(NamedKey::ArrowLeft) => {
                    did_scroll |= self.pan_viewport_by_event_ctx(
                        ctx,
                        portal_size,
                        content_size,
                        Vec2::new(-line, 0.0),
                    );
                }
                Key::Named(NamedKey::Home) => {
                    did_scroll |= self.set_viewport_pos_event_ctx(
                        ctx,
                        portal_size,
                        content_size,
                        Point::new(0.0, 0.0),
                    );
                }
                Key::Named(NamedKey::End) => {
                    let scroll_range = self.scroll_range(portal_size, content_size);
                    did_scroll |= self.set_viewport_pos_event_ctx(
                        ctx,
                        portal_size,
                        content_size,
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
        if self.sync_viewport_from_scrollbars(ctx, portal_size, content_size) {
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
        let content_size = self.content_size;
        let target = ctx.target();
        let scrollbar_target = self.is_scrollbar(target);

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
            let line = 120.0;
            let is_page = unit == accesskit::ScrollUnit::Page;
            let amount_x = if is_page { portal_size.width } else { line };
            let resting_y = self.resting_viewport_pos().y;

            let delta = match event.action {
                accesskit::Action::ScrollUp if is_page => {
                    Vec2::new(0.0, self.snap.page_before(resting_y) - self.viewport_pos.y)
                }
                accesskit::Action::ScrollDown if is_page => {
                    Vec2::new(0.0, self.snap.page_after(resting_y) - self.viewport_pos.y)
                }
                accesskit::Action::ScrollUp => Vec2::new(0.0, -line),
                accesskit::Action::ScrollDown => Vec2::new(0.0, line),
                accesskit::Action::ScrollLeft => Vec2::new(-amount_x, 0.0),
                accesskit::Action::ScrollRight => Vec2::new(amount_x, 0.0),
                _ => Vec2::ZERO,
            };

            if self.pan_viewport_by_event_ctx(ctx, portal_size, content_size, delta) {
                ctx.set_handled();
            }
        }

        // Events bubble; if a scrollbar handled the accessibility action and updated its cursor
        // progress, we synchronize the portal viewport here.
        if self.sync_viewport_from_scrollbars(ctx, portal_size, content_size) {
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
            Update::RequestPanToChild(target) => {
                let portal_size = self.portal_size;
                let content_size = self.content_size;

                // Both on device pixels, so that no edge of the target is cut off.
                let mut position = self.viewport_pos_to_show(ctx.content_box().size(), *target);
                let end = self.scroll_range(portal_size, content_size).to_vec2();
                let pixel = 1. / ctx.scale_factor();
                if end.y - position.y < pixel {
                    position.y = end.y;
                }
                if end.x - position.x < pixel {
                    position.x = end.x;
                }
                self.set_viewport_pos_raw(portal_size, content_size, position);
                ctx.request_compose();
                ctx.request_accessibility_update();
                // For the hints.
                ctx.request_post_paint();

                for (scrollbar, offset) in self.scrollbars_mut() {
                    let (scrollbar, mut scrollbar_ctx) = ctx.get_raw_mut(scrollbar);
                    scrollbar.show_offset(offset);
                    scrollbar_ctx.request_render();
                }
            }
            _ => {}
        }
    }

    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        if AutoHideScrollBar::matches(property_type) {
            ctx.request_anim_frame();
        }
        ScrollHint::prop_changed(ctx, property_type);
        if self.snap.hint_length() > 0.
            && (ContentColor::matches(property_type) || Background::matches(property_type))
        {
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
        self.snap = if self.constrain_vertical {
            ScrollSnap::default()
        } else {
            let hint = props.get::<ScrollHint>(ctx.property_cache()).length.get();
            let areas = ctx.child_snap_areas(&self.child);
            ScrollSnap::new(areas, content_size.height, size.height, hint)
        };

        // TODO - document better
        // Recompute the portal offset for the new layout
        self.set_viewport_pos_raw(size, content_size, self.viewport_pos);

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
            scrollbar.content_size = size.height + self.snap.end();
            scrollbar.show_offset(self.viewport_pos.y);
            sb_ctx.request_render();
        }
        ctx.set_stashed(
            &mut self.scrollbar_vertical,
            !self.scrollbar_vertical_visible,
        );
        self.scrollbar_vertical_width = 0.;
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
            self.scrollbar_vertical_width = scrollbar_size.width;
        }
    }

    fn compose(&mut self, ctx: &mut ComposeCtx<'_>) {
        let position = self.resting_viewport_pos();
        ctx.set_child_scroll_translation(&mut self.child, -position.to_vec2());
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
        if hint_length <= 0. {
            return;
        }
        let view = ctx.content_box();
        let cache = ctx.property_cache();
        let background = props.get::<Background>(cache);
        let color = props.get::<ContentColor>(cache).color;
        let position = self.resting_viewport_pos().y;
        let shown = self.snap.shown(position);
        let [before, after] = self.snap.has_more(position);
        let ends = [
            (before, view.y0, 1., view.y0..view.y0 + shown.start),
            (after, view.y1, -1., view.y0 + shown.end..view.y1),
        ];
        for (_, edge, inward, hidden) in ends.into_iter().filter(|(has_more, ..)| *has_more) {
            let side = view.x1 - self.scrollbar_vertical_width;
            let hidden = Rect::new(view.x0, hidden.start, side, hidden.end);
            painter
                .fill(hidden, &background.get_peniko_brush_for_rect(view))
                .draw();
            paint_scroll_hint(painter, view.center().x, edge, inward * hint_length, color);
        }
    }

    /// Rows that are hidden by a hint can't be pressed.
    fn find_widget_under_pointer<'c>(
        &'c self,
        ctx: QueryCtx<'c>,
        pos: Point,
    ) -> Option<WidgetRef<'c, dyn Widget>> {
        let widget = find_widget_under_pointer(self.as_dyn(), ctx, pos)?;
        if self.snap.hint_length() > 0. && !self.is_scrollbar(widget.id()) {
            let y = ctx.to_local(pos).y;
            let shown = self.snap.shown(self.resting_viewport_pos().y);
            if y < shown.start || y >= shown.end {
                return Some(WidgetRef::new(self.as_dyn(), ctx));
            }
        }
        Some(widget)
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

        let portal_size = self.portal_size;
        let content_size = self.content_size;
        let scroll_range = self.scroll_range(portal_size, content_size);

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
            node.set_scroll_y(self.viewport_pos.y);
            if self.viewport_pos.y > 1e-12 {
                node.add_action(accesskit::Action::ScrollUp);
            }
            if self.viewport_pos.y + 1e-12 < scroll_range.height {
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
        let scroll_range = self.scroll_range(self.portal_size, self.content_size);
        let before = self.viewport_pos.get_coord(axis);
        let hidden = if direction.is_forward() {
            scroll_range.get_coord(axis) - before
        } else {
            before
        };
        if !constrained && hidden > MIN_HIDDEN {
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
    use crate::core::WidgetTag;
    use crate::core::keyboard::{Key, NamedKey};
    use crate::layout::AsUnit;
    use crate::palette;
    use crate::properties::{Dimensions, Gap};
    use crate::testing::{ModularWidget, TestHarness, TestHarnessParams, assert_render_snapshot};
    use crate::theme::test_property_set;
    use crate::widgets::{Button, Flex, SizedBox};

    fn button(
        text: &'static str,
        top_pad: f64,
        tag: Option<WidgetTag<Button>>,
    ) -> NewWidget<ModularWidget<WidgetPod<Button>>> {
        let btn = NewWidget::new(Button::with_text(text))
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

        let widget = Portal::new(NewWidget::new(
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
                .with_fixed_spacer(10.px()),
        ))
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
                .with_fixed(NewWidget::new(Button::with_text("Fully visible")).with_tag(button_tag))
                .with_fixed_spacer(500.px())
                .prepare(),
        )
        .prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 200));

        harness.scroll_into_view(button_tag);
        assert_render_snapshot!(harness, "portal_scrolled_button_into_view");
    }

    /// A list of buttons, each a snap area, in a portal that hints at more.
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
        harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::Focus,
            target_tree: accesskit::TreeId::ROOT,
            target_node: last_id.into(),
            data: None,
        });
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
                            let rect = ctx.window_transform().transform_rect_bbox(ctx.border_box());
                            (rect.y0 * scale).round()..(rect.y1 * scale).round()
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
        let portal = NewWidget::new(Portal::new(content)).with_tag(portal_tag);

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
        let portal = NewWidget::new(Portal::new(content)).with_tag(portal_tag);

        let mut harness = TestHarness::create_with_size(test_property_set(), portal, (100, 100));
        let _ = harness.render();

        harness.focus_on(portal_tag);

        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::PageDown)));
        let _ = harness.render();

        let node = harness.access_node(portal_tag).unwrap();
        assert!(node.data().scroll_y().unwrap_or(0.0) > 0.0);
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
