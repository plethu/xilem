// Copyright 2022 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;

use accesskit::{Node, Role};
use include_doc_path::include_doc_path;
use tracing::{Span, trace_span};

use crate::core::keyboard::{Key, KeyState, NamedKey};
use crate::core::{
    AccessCtx, AccessEvent, AllowRawMut, ChildrenIds, DirectionUse, EventCtx, FocusDirection,
    LayoutCtx, MeasureCtx, NoAction, PaintCtx, PointerButtonEvent, PointerEvent, PointerUpdate,
    PropertiesMut, PropertiesRef, Property, QueryCtx, RegisterCtx, TextEvent, Update, UpdateCtx,
    UsesProperty, Widget, WidgetId, WidgetMut, scroll_step,
};
use crate::imaging::{Composite, GroupRef, Painter};
use crate::kurbo::{Axis, Point, Rect, Size, Stroke};
use crate::layout::{AsUnit, LenReq, Length};
use crate::properties::types::AnimatedF32;
use crate::properties::{BorderColor, Collapsible, Outline, ScrollThumbColor};
use crate::theme;

// TODO
// - Rename cursor to oval/rect/bar/grabber/grabbybar
// - Rename progress to something more descriptive
// - Document names
// - Document invariants

/// A scrollbar.
///
#[doc = concat!(
    "![Vertical scrollbar](",
    include_doc_path!("screenshots/scrollbar_default.png"),
    ")",
)]
/// This widget does not directly scroll any content. Instead, it exposes its position via
/// [`cursor_progress`](Self::cursor_progress) and sets `moved` to `true` whenever user input changes
/// that position. A parent scroll container (such as [`Portal`](crate::widgets::Portal)) is expected
/// to observe `moved` and update its viewport accordingly.
///
/// ## Keyboard and accessibility
///
/// Scrollbars are focusable and support basic keyboard navigation (arrow keys, PageUp/Down,
/// Home/End depending on axis), and expose scroll state in the accessibility tree.
pub struct ScrollBar {
    axis: Axis,
    pub(crate) cursor_progress: f64,
    pub(crate) moved: bool,
    pub(crate) portal_size: f64,
    pub(crate) content_size: f64,
    pub(crate) opacity: AnimatedF32,
    grab_anchor: Option<f64>,
}

// --- MARK: BUILDERS
impl ScrollBar {
    /// Creates a new scrollbar.
    ///
    /// - `portal_size`: Size of the scrolling container in the relevant axis.
    /// - `content_size`: Size of the child in the relevant axis. Usually exceeds `portal_size` in cases where the scrollbar is visible.
    pub fn new(axis: Axis, portal_size: f64, content_size: f64) -> Self {
        Self {
            axis,
            cursor_progress: 0.0,
            moved: false,
            portal_size,
            content_size,
            opacity: AnimatedF32::stable(1.),
            grab_anchor: None,
        }
    }
}

// --- MARK: METHODS
impl ScrollBar {
    /// Returns how far the scrollbar is from its initial point.
    ///
    /// Values range from 0.0 (beginning) to 1.0 (end).
    pub fn cursor_progress(&self) -> f64 {
        self.cursor_progress
    }

    /// Returns `(cursor_length, empty_space_length)`.
    ///
    /// `cursor_Length` is guaranteed to be at least `min_length`, or half of a bar that is
    /// too short for it, and the remainder of the layout length is `empty_space_length`.
    fn lengths(&self, layout_size: Size, min_length: f64) -> (f64, f64) {
        let size_ratio = if self.content_size != 0. {
            self.portal_size / self.content_size
        } else {
            1.
        };
        let size_ratio = size_ratio.clamp(0.0, 1.0);

        let length = layout_size.get_coord(self.axis);
        let cursor_length = (size_ratio * length).max(min_length.min(length / 2.));
        let empty_space_length = length - cursor_length;

        (cursor_length, empty_space_length)
    }

    fn cursor_rect(&self, layout_size: Size, min_length: f64) -> Rect {
        // TODO - handle invalid sizes
        let (cursor_length, empty_space_length) = self.lengths(layout_size, min_length);

        let cursor_pos_major = self.cursor_progress * empty_space_length;
        let cursor_pos = self.axis.pack_point(cursor_pos_major, 0.0);
        let cursor_size_minor = layout_size.get_coord(self.axis.cross());
        let cursor_size = self.axis.pack_size(cursor_length, cursor_size_minor);

        Rect::from_origin_size(cursor_pos, cursor_size)
    }

    fn progress_from_mouse_pos(
        &self,
        layout_size: Size,
        min_length: f64,
        anchor: f64,
        mouse_pos: Point,
    ) -> f64 {
        // TODO - handle invalid sizes
        let (cursor_length, empty_space_length) = self.lengths(layout_size, min_length);

        let new_cursor_pos_major = mouse_pos.get_coord(self.axis) - anchor * cursor_length;
        let new_cursor_progress = new_cursor_pos_major / empty_space_length;

        new_cursor_progress.clamp(0.0, 1.0)
    }

    fn scroll_range(&self) -> f64 {
        (self.content_size - self.portal_size).max(0.0)
    }

    fn set_cursor_progress(&mut self, new_progress: f64) -> bool {
        let new_progress = new_progress.clamp(0.0, 1.0);
        if (new_progress - self.cursor_progress).abs() > 1e-12 {
            self.cursor_progress = new_progress;
            self.moved = true;
            true
        } else {
            false
        }
    }

    /// Shows that the content has been scrolled by this many pixels.
    ///
    /// This isn't user input, so `moved` stays as it is.
    pub(crate) fn show_offset(&mut self, offset: f64) {
        let scroll_range = self.scroll_range();
        self.cursor_progress = if scroll_range > 1e-12 {
            (offset / scroll_range).clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    fn adjust_by_pixels(&mut self, delta_pixels: f64) -> bool {
        let scroll_range = self.scroll_range();
        if scroll_range <= 1e-12 {
            return false;
        }
        // Translate from a pixel delta in content space to a normalized cursor progress delta.
        self.set_cursor_progress(self.cursor_progress + delta_pixels / scroll_range)
    }
}

// --- MARK: WIDGETMUT
impl ScrollBar {
    /// Updates the sizes of the widgets being represented by the scrollbar.
    /// - `portal_size`: Size of the scrolling container in the relevant axis.
    /// - `content_size`: Size of the child in the relevant axis. Usually exceeds `portal_size` in cases where the scrollbar is visible.
    // TODO - Remove?
    pub fn set_sizes(this: &mut WidgetMut<'_, Self>, portal_size: f64, content_size: f64) {
        this.widget.portal_size = portal_size;
        this.widget.content_size = content_size;
        this.ctx.request_render();
    }

    /// Updates the size of the child widget being represented by the scrollbar.
    // TODO - Remove?
    pub fn set_content_size(this: &mut WidgetMut<'_, Self>, content_size: f64) {
        // TODO - cursor_progress
        this.widget.content_size = content_size;
        this.ctx.request_render();
    }
}

impl UsesProperty<Collapsible> for ScrollBar {}
impl UsesProperty<Outline> for ScrollBar {}
impl UsesProperty<ScrollThumbColor> for ScrollBar {}

// --- MARK: IMPL WIDGET
impl Widget for ScrollBar {
    type Action = NoAction;

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        match event {
            PointerEvent::Down(PointerButtonEvent { state, .. })
                if !ctx.has_pointer_capture() || ctx.is_pointer_capture_target() =>
            {
                ctx.capture_pointer();

                let size = ctx.content_box().size();
                let cursor_min_length = theme::SCROLLBAR_MIN_SIZE;
                let cursor_rect = self.cursor_rect(size, cursor_min_length);
                let mouse_pos = ctx.local_position(state.position);
                let mut changed = false;
                if cursor_rect.contains(mouse_pos) {
                    let (c0, c1) = cursor_rect.get_coords(self.axis);
                    let mouse_major = mouse_pos.get_coord(self.axis);
                    self.grab_anchor = Some((mouse_major - c0) / (c1 - c0));
                } else {
                    let progress =
                        self.progress_from_mouse_pos(size, cursor_min_length, 0.5, mouse_pos);
                    changed |= self.set_cursor_progress(progress);
                    self.grab_anchor = Some(0.5);
                };
                if changed {
                    ctx.request_render();
                }
            }
            PointerEvent::Move(PointerUpdate { current, .. }) => {
                if ctx.is_pointer_capture_target()
                    && let Some(grab_anchor) = self.grab_anchor
                {
                    let size = ctx.content_box().size();
                    let cursor_min_length = theme::SCROLLBAR_MIN_SIZE;
                    let progress = self.progress_from_mouse_pos(
                        size,
                        cursor_min_length,
                        grab_anchor,
                        ctx.local_position(current.position),
                    );
                    if self.set_cursor_progress(progress) {
                        ctx.request_render();
                    }
                }
            }
            PointerEvent::Up(..) | PointerEvent::Cancel(..) if ctx.is_pointer_capture_target() => {
                self.grab_anchor = None;
            }
            _ => {}
        }
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        let TextEvent::Keyboard(event) = event else {
            return;
        };
        if event.state != KeyState::Down {
            return;
        }
        let line = scroll_step(self.portal_size);
        let page = self.portal_size;

        let mut changed = false;
        match (&event.key, self.axis) {
            (Key::Named(NamedKey::ArrowUp), Axis::Vertical) => {
                changed |= self.adjust_by_pixels(-line);
            }
            (Key::Named(NamedKey::ArrowDown), Axis::Vertical) => {
                changed |= self.adjust_by_pixels(line);
            }
            (Key::Named(NamedKey::PageUp), Axis::Vertical) => {
                changed |= self.adjust_by_pixels(-page);
            }
            (Key::Named(NamedKey::PageDown), Axis::Vertical) => {
                changed |= self.adjust_by_pixels(page);
            }
            (Key::Named(NamedKey::Home), Axis::Vertical) => {
                changed |= self.set_cursor_progress(0.0);
            }
            (Key::Named(NamedKey::End), Axis::Vertical) => changed |= self.set_cursor_progress(1.0),
            (Key::Named(NamedKey::ArrowLeft), Axis::Horizontal) => {
                changed |= self.adjust_by_pixels(-line);
            }
            (Key::Named(NamedKey::ArrowRight), Axis::Horizontal) => {
                changed |= self.adjust_by_pixels(line);
            }
            (Key::Named(NamedKey::Home), Axis::Horizontal) => {
                changed |= self.set_cursor_progress(0.0);
            }
            (Key::Named(NamedKey::End), Axis::Horizontal) => {
                changed |= self.set_cursor_progress(1.0);
            }
            _ => {}
        }

        if changed {
            ctx.request_render();
        }
    }

    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        if !matches!(
            event.action,
            accesskit::Action::ScrollUp
                | accesskit::Action::ScrollDown
                | accesskit::Action::ScrollLeft
                | accesskit::Action::ScrollRight
        ) {
            return;
        }

        let action_matches_axis = matches!(
            (event.action, self.axis),
            (
                accesskit::Action::ScrollUp | accesskit::Action::ScrollDown,
                Axis::Vertical
            ) | (
                accesskit::Action::ScrollLeft | accesskit::Action::ScrollRight,
                Axis::Horizontal
            )
        );
        if !action_matches_axis {
            return;
        }
        let unit = if let Some(accesskit::ActionData::ScrollUnit(unit)) = &event.data {
            *unit
        } else {
            accesskit::ScrollUnit::Item
        };
        let line = scroll_step(self.portal_size);
        let page = self.portal_size;
        let amount = match unit {
            accesskit::ScrollUnit::Item => line,
            accesskit::ScrollUnit::Page => page,
        };
        let signed = match event.action {
            accesskit::Action::ScrollUp | accesskit::Action::ScrollLeft => -amount,
            accesskit::Action::ScrollDown | accesskit::Action::ScrollRight => amount,
            _ => 0.0,
        };

        if self.adjust_by_pixels(signed) {
            ctx.request_render();
        }
    }

    fn on_anim_frame(
        &mut self,
        ctx: &mut UpdateCtx<'_>,
        props: &mut PropertiesMut<'_>,
        interval: u64,
    ) {
        let cache = ctx.property_cache();
        let collapsible = props.get::<Collapsible>(cache).0;

        if !collapsible {
            self.opacity.move_to(1., 0.);
            ctx.request_paint_only();
            return;
        }

        let millis = (interval as f64 * 1e-6) as f32;
        let result = self.opacity.advance(millis);
        ctx.request_paint_only();

        if !result.is_completed() {
            ctx.request_anim_frame();
        }
    }

    fn register_children(&mut self, _ctx: &mut RegisterCtx<'_>) {}

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        match event {
            Update::HoveredChanged(_)
            | Update::FocusChanged(_)
            | Update::ActiveChanged(_)
            | Update::DisabledChanged(_) => ctx.request_paint_only(),
            _ => {}
        }
    }

    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        if Collapsible::matches(property_type)
            || ScrollThumbColor::matches(property_type)
            || Outline::matches(property_type)
            || BorderColor::matches(property_type)
        {
            ctx.request_paint_only();
        }
    }

    fn measure(
        &mut self,
        _ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        _cross_length: Option<Length>,
    ) -> Length {
        if axis == self.axis {
            // TODO: Consider .max(theme::SCROLLBAR_MIN_SIZE)
            match len_req {
                LenReq::MinContent | LenReq::MaxContent => self.portal_size.px(),
                LenReq::FitContent(space) => space,
            }
        } else {
            let scrollbar_width = theme::SCROLLBAR_WIDTH;
            let cursor_padding = theme::SCROLLBAR_PAD;

            (scrollbar_width + cursor_padding * 2.0).px()
        }
    }

    fn layout(&mut self, _ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, _size: Size) {}

    fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let cache = ctx.property_cache();
        let collapsible = props.get::<Collapsible>(cache).0;
        let colors = *props.get::<ScrollThumbColor>(cache);
        let outline = *props.get::<Outline>(cache);
        let border_color = *props.get::<BorderColor>(cache);

        // The keyboard moves a focused bar, so it neither collapses nor hides.
        let is_focused = ctx.is_focus_target();
        let opacity = if is_focused { 1. } else { self.opacity.value() };

        let border_box = ctx.border_box();
        if opacity != 1. {
            painter.push_fill_clip(border_box);
            painter.push_group(
                GroupRef::new()
                    .with_composite(Composite::new(crate::peniko::BlendMode::default(), opacity)),
            );
        }

        let radius = border_box.size().min_side() / 2.;
        outline.paint_inside(ctx, painter, border_box, radius, border_color);

        let radius = theme::SCROLLBAR_RADIUS;
        let edge_width = theme::SCROLLBAR_EDGE_WIDTH;
        let cursor_padding = theme::SCROLLBAR_PAD;
        let cursor_min_length = theme::SCROLLBAR_MIN_SIZE;
        let scrollbar_width = theme::SCROLLBAR_WIDTH;

        let size = ctx.content_box().size();
        let inset_start =
            if !collapsible || ctx.is_hovered() || is_focused || self.grab_anchor.is_some() {
                cursor_padding
            } else {
                cursor_padding + scrollbar_width / 2.
            };
        // The thumb and its edge, which is centered on its sides, stay clear of the outline,
        // by as many device pixels on each side.
        let line = match outline.inside_length(ctx, border_color) {
            0. => 0.,
            length => (length * ctx.scale_factor()).round() / ctx.scale_factor() + edge_width / 2.,
        };
        let cursor_rect = self.cursor_rect(size, cursor_min_length);
        // A wide outline would turn the thumb inside out. This leaves some of it.
        let room = |axis| (cursor_rect.size().get_coord(axis) / 2. - edge_width).max(0.);
        let line_along = line.min(room(self.axis));
        let line_across = line.min(room(self.axis.cross()));
        let (inset_x0, inset_y0) = self.axis.pack_xy(line_along, inset_start.max(line_across));
        let (inset_x1, inset_y1) = self
            .axis
            .pack_xy(line_along, cursor_padding.max(line_across));
        let cursor_rect = cursor_rect.inset((-inset_x0, -inset_y0, -inset_x1, -inset_y1));
        let (cursor_rect, edge_width) = ctx.snap_outline(cursor_rect, edge_width);
        let cursor_rect = cursor_rect.to_rounded_rect(radius);

        painter.fill(cursor_rect, colors.fill).draw();
        painter
            .stroke(cursor_rect, &Stroke::new(edge_width), colors.edge)
            .draw();

        if opacity != 1. {
            painter.pop_group();
            painter.pop_clip();
        }
    }

    fn accessibility_role(&self) -> Role {
        Role::ScrollBar
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.set_orientation(match self.axis {
            Axis::Horizontal => accesskit::Orientation::Horizontal,
            Axis::Vertical => accesskit::Orientation::Vertical,
        });

        let scroll_range = self.scroll_range();

        let value = (self.cursor_progress.clamp(0.0, 1.0)) * scroll_range;
        match self.axis {
            Axis::Horizontal => {
                node.set_scroll_x_min(0.0);
                node.set_scroll_x_max(scroll_range);
                node.set_scroll_x(value);
                if self.cursor_progress > 1e-12 {
                    node.add_action(accesskit::Action::ScrollLeft);
                }
                if self.cursor_progress + 1e-12 < 1.0 {
                    node.add_action(accesskit::Action::ScrollRight);
                }
            }
            Axis::Vertical => {
                node.set_scroll_y_min(0.0);
                node.set_scroll_y_max(scroll_range);
                node.set_scroll_y(value);
                if self.cursor_progress > 1e-12 {
                    node.add_action(accesskit::Action::ScrollUp);
                }
                if self.cursor_progress + 1e-12 < 1.0 {
                    node.add_action(accesskit::Action::ScrollDown);
                }
            }
        }
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("ScrollBar", id = id.trace())
    }

    fn accepts_focus(&self) -> bool {
        true
    }

    fn direction_use(&self, _ctx: &QueryCtx<'_>, direction: FocusDirection) -> DirectionUse {
        let at_end = if direction.is_forward() {
            self.cursor_progress >= 1.0
        } else {
            self.cursor_progress <= 0.0
        };
        if direction.axis() == self.axis && self.scroll_range() > 0.0 && !at_end {
            DirectionUse::Keep
        } else {
            DirectionUse::MoveFocus
        }
    }
}

impl AllowRawMut for ScrollBar {}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::FocusDirection::{Down, Left, Right, Up};
    use crate::core::keyboard::{Key, NamedKey};
    use crate::core::pointer::PointerButton;
    use crate::core::{NewWidget, PropertyStack, TextEvent};
    use crate::palette::css::{BLACK, BLUE};
    use crate::properties::Dimensions;
    use crate::testing::{TestHarness, TestHarnessParams, assert_render_snapshot};
    use crate::tests::has_pixels;
    use crate::theme::test_property_set;

    #[test]
    fn a_scroll_bar_keeps_a_direction_until_it_cant_go_further() {
        let uses = |axis, content_length, progress| {
            let bar = ScrollBar::new(axis, 100.0, content_length).prepare();
            let mut harness = TestHarness::create_with_size(test_property_set(), bar, (100, 100));
            harness.edit_root_widget(|bar| bar.widget.cursor_progress = progress);
            let bar = harness.root_widget();
            [Up, Down, Left, Right].map(|direction| bar.direction_use(bar.ctx(), direction))
        };
        let (keep, leave) = (DirectionUse::Keep, DirectionUse::MoveFocus);
        // Up, down, left and right.
        assert_eq!(uses(Axis::Vertical, 300.0, 0.5), [keep, keep, leave, leave]);
        assert_eq!(
            uses(Axis::Vertical, 300.0, 0.0),
            [leave, keep, leave, leave]
        );
        assert_eq!(
            uses(Axis::Vertical, 300.0, 1.0),
            [keep, leave, leave, leave]
        );
        assert_eq!(
            uses(Axis::Horizontal, 300.0, 0.5),
            [leave, leave, keep, keep]
        );
        assert_eq!(uses(Axis::Vertical, 100.0, 0.5), [leave; 4]);
    }

    #[test]
    fn simple_scrollbar() {
        let widget = ScrollBar::new(Axis::Vertical, 200.0, 600.0)
            .prepare()
            .with_props(Dimensions::FIT);

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (50, 200));
        let scrollbar_tag = harness.root_tag();

        assert_render_snapshot!(harness, "scrollbar_default");

        assert!(harness.pop_action_erased().is_none());

        harness.mouse_click_on(scrollbar_tag, None);
        // TODO - Scroll action?
        assert!(harness.pop_action_erased().is_none());

        assert_render_snapshot!(harness, "scrollbar_middle");

        harness.mouse_button_press(None);
        harness.mouse_move(Point::new(30.0, 150.0));

        assert_render_snapshot!(harness, "scrollbar_down");

        harness.mouse_move(Point::new(30.0, 300.0));
        assert_render_snapshot!(harness, "scrollbar_bottom");
    }

    #[test]
    fn a_focused_scrollbar_has_an_outline() {
        for (axis, size, name) in [
            (Axis::Vertical, (12, 200), "scrollbar_focused"),
            (Axis::Horizontal, (200, 12), "scrollbar_horizontal_focused"),
        ] {
            let widget = NewWidget::new(ScrollBar::new(axis, 200., 600.))
                .with_props(Dimensions::FIT)
                .with_props(Collapsible(true));
            let mut harness = TestHarness::create_with_size(test_property_set(), widget, size);
            let _ = harness.redraw();

            harness.press_tab_key(false);
            assert_render_snapshot!(harness, name);
        }
    }

    /// Renders the bar, and checks that nothing of it was left as it was before.
    fn render_all(harness: &mut TestHarness<ScrollBar>) -> Vec<u8> {
        let shown = harness.render();
        harness.edit_root_widget(|mut bar| bar.ctx.request_render());
        assert!(shown == harness.render(), "not all was painted");
        shown.into_raw()
    }

    #[test]
    fn a_scrollbar_shows_its_state_in_a_look_without_a_border_color() {
        let mut default_properties = test_property_set();
        default_properties.insert_stack::<ScrollBar>(PropertyStack::new());
        let widget = NewWidget::new(ScrollBar::new(Axis::Vertical, 200., 600.))
            .with_props((Dimensions::fixed(12.px(), 100.px()), Collapsible(true)));
        let mut harness = TestHarness::create_with_size(default_properties, widget, (50, 200));
        let bar = harness.root_tag();
        let idle = render_all(&mut harness);

        harness.mouse_move_to(bar);
        assert!(render_all(&mut harness) != idle || !has_pixels());
        harness.mouse_move((49., 199.));
        assert!(render_all(&mut harness) == idle);

        harness.focus_on(bar);
        assert!(render_all(&mut harness) != idle || !has_pixels());
        harness.clear_focus();
        assert!(render_all(&mut harness) == idle);
    }

    #[test]
    fn a_hidden_scrollbar_shows_while_it_has_the_focus() {
        const BLUE_LINE: Outline = Outline::Line {
            width: Length::const_px(2.),
            radius: Length::const_px(4.),
            color: BLUE,
        };
        let widget = NewWidget::new(ScrollBar::new(Axis::Vertical, 200., 600.))
            .with_props((Dimensions::FIT, Outline::None));
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (12, 200));
        let bar = harness.root_tag();
        harness.edit_root_widget(|mut bar| {
            bar.widget.opacity = AnimatedF32::stable(0.);
            bar.ctx.request_render();
        });
        let hidden = render_all(&mut harness);
        assert!(hidden.chunks(4).all(|pixel| pixel == &hidden[..4]));

        harness.focus_on(bar);
        let without_line = render_all(&mut harness);
        assert!(without_line != hidden || !has_pixels());
        harness.edit_root_widget(|mut bar| {
            bar.insert_prop(BLUE_LINE);
        });
        assert!(render_all(&mut harness) != without_line || !has_pixels());

        // The line is set for every state.
        harness.clear_focus();
        assert!(render_all(&mut harness) == hidden);
    }

    const LINE_COLOR: [u8; 4] = [0, 0, 255, 255];
    const BLACK_PIXEL: [u8; 4] = [0, 0, 0, 255];

    /// The middle row and column of a focused bar that is shown whole, `line` wide in blue.
    fn focused_bar(size: (u32, u32), line: Length, scale: f64) -> [Vec<[u8; 4]>; 2] {
        let line = Outline::Line {
            width: line,
            radius: Length::ZERO,
            color: BLUE,
        };
        let widget = NewWidget::new(ScrollBar::new(Axis::Vertical, 200., 200.))
            .with_props((Dimensions::STRETCH, line));
        let params = TestHarnessParams::default()
            .with_size(size)
            .with_scale(scale)
            .with_background(BLACK);
        let mut harness = TestHarness::create_with(test_property_set(), widget, params);
        harness.focus_on(harness.root_tag());
        let image = harness.render();
        let row = (0..image.width()).map(|x| image.get_pixel(x, image.height() / 2).0);
        let column = (0..image.height()).map(|y| image.get_pixel(image.width() / 2, y).0);
        [row.collect(), column.collect()]
    }

    #[test]
    fn the_gap_between_thumb_and_line_is_even() {
        if !has_pixels() {
            return;
        }
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for pixels in focused_bar((12, 100), 2.px(), scale) {
                let gap = |pixels: &mut dyn Iterator<Item = &[u8; 4]>| {
                    pixels
                        .skip_while(|pixel| **pixel == LINE_COLOR)
                        .take_while(|pixel| **pixel == BLACK_PIXEL)
                        .count()
                };
                let (before, after) = (gap(&mut pixels.iter()), gap(&mut pixels.iter().rev()));
                assert_eq!(before, after, "at {scale}");
                assert!(before > 0, "at {scale}");
            }
        }
    }

    #[test]
    fn the_thumb_is_not_painted_over_a_wide_line() {
        if !has_pixels() {
            return;
        }
        for pixels in focused_bar((12, 12), 9.px(), 1.) {
            assert_eq!(pixels[..4], [LINE_COLOR; 4], "{pixels:?}");
            assert_eq!(pixels[8..], [LINE_COLOR; 4], "{pixels:?}");
        }
    }

    #[test]
    fn the_thumb_of_a_short_bar_can_be_dragged() {
        let widget = NewWidget::new(ScrollBar::new(Axis::Vertical, 30., 600.));
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (12, 30));
        let progress = |harness: &TestHarness<ScrollBar>| {
            harness.get_widget(harness.root_tag()).cursor_progress()
        };
        harness.mouse_move((6., 5.));
        harness.mouse_button_press(Some(PointerButton::Primary));
        assert_eq!(progress(&harness), 0., "it took hold of the thumb");
        harness.mouse_move((6., 12.5));
        assert_eq!(progress(&harness), 0.5);
        harness.mouse_move((6., 29.));
        assert_eq!(progress(&harness), 1.);
    }

    #[test]
    fn thumb_takes_its_colors_from_a_property() {
        let red = crate::peniko::Color::from_rgb8(0xc0, 0x10, 0x20);
        let widget = NewWidget::new(ScrollBar::new(Axis::Vertical, 200.0, 600.0))
            .with_props(ScrollThumbColor {
                fill: red,
                edge: red,
            })
            .with_props(Dimensions::FIT);

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (50, 200));
        let image = harness.render();
        if image.width() == 1 {
            // Rendering is skipped in this environment.
            return;
        }
        let thumb = image
            .pixels()
            .filter(|pixel| pixel.0[..3] == [0xc0, 0x10, 0x20])
            .count();
        // The thumb is a third of the 200px track and the bar's width, less its rounded corners.
        assert!(thumb > 400, "{thumb} thumb pixels");
    }

    #[test]
    fn collapsible_scrollbar() {
        let widget = ScrollBar::new(Axis::Vertical, 200.0, 600.0)
            .prepare()
            .with_props(Collapsible(true))
            .with_props(Dimensions::FIT);

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (20, 200));

        assert_render_snapshot!(harness, "scrollbar_collapsed");
    }

    #[test]
    fn horizontal_scrollbar() {
        let widget = ScrollBar::new(Axis::Horizontal, 200.0, 600.0)
            .prepare()
            .with_props(Dimensions::FIT);

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 50));
        let scrollbar_tag = harness.root_tag();

        assert_render_snapshot!(harness, "scrollbar_horizontal");

        assert!(harness.pop_action_erased().is_none());

        harness.mouse_click_on(scrollbar_tag, None);
        // TODO - Scroll action?
        assert!(harness.pop_action_erased().is_none());

        assert_render_snapshot!(harness, "scrollbar_horizontal_middle");
    }

    #[test]
    fn keyboard_scroll_updates_access_tree() {
        let widget = ScrollBar::new(Axis::Vertical, 200.0, 600.0)
            .prepare()
            .with_props(Dimensions::FIT);
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (50, 200));
        let _ = harness.render();

        let scrollbar_tag = harness.root_tag();
        harness.focus_on(scrollbar_tag);

        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown)));
        let _ = harness.render();

        let node = harness.access_node(scrollbar_tag).unwrap();
        assert!(node.data().scroll_y().unwrap_or(0.0) > 0.0);
    }

    #[test]
    fn an_arrow_and_a_request_scroll_a_low_view_by_less_than_itself() {
        let bar = ScrollBar::new(Axis::Vertical, 100.0, 600.0).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), bar, (50, 100));
        let tag = harness.root_tag();
        harness.focus_on(tag);
        let scrolled = |harness: &TestHarness<ScrollBar>| {
            harness.root_widget().inner().cursor_progress * (600.0 - 100.0)
        };

        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown)));
        assert_eq!(scrolled(&harness), 80.);

        let target = harness.root_widget().id();
        harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::ScrollDown,
            target_tree: accesskit::TreeId::ROOT,
            target_node: target.to_raw().into(),
            data: None,
        });
        assert_eq!(scrolled(&harness), 160.);
    }

    // TODO - Add "portal larger than content" test

    // TODO - Add WidgetMut tests
}
