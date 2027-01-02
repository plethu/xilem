// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;
use std::sync::Arc;

use accesskit::{Node, Role};
use tracing::{Span, trace_span};

use crate::core::SubwindowPlacement;
use crate::core::{
    AccessCtx, AccessEvent, ChildrenIds, EventCtx, LayoutCtx, MeasureCtx, NewWidget, NoAction,
    PaintCtx, PointerEvent, PropertiesMut, PropertiesRef, RegisterCtx, Subwindow, TextEvent,
    Update, UpdateCtx, Widget, WidgetId, WidgetMut, WidgetPod,
};
use crate::imaging::Painter;
use crate::kurbo::{Axis, Size};
use crate::layout::{LayoutSize, LenReq, Length, SizeDef};
use crate::properties::LineBreaking;
use crate::widgets::Label;

/// A [`Subwindow`] representing a simple tooltip showing some content until the mouse moves.
pub struct Tooltip {
    child: WidgetPod<dyn Widget>,
    placement: SubwindowPlacement,
}

// --- MARK: BUILDERS
impl Tooltip {
    /// Creates a new `Tooltip`.
    pub fn new(child: NewWidget<impl Widget + ?Sized>) -> Self {
        Self {
            child: child.with_class("#tooltip").erased().to_pod(),
            placement: SubwindowPlacement::Fixed,
        }
    }

    pub(crate) fn above_or_below(mut self, creator_size: Size) -> Self {
        self.placement = SubwindowPlacement::AboveOrBelow(creator_size);
        self
    }

    /// Creates a new tooltip with a label widget.
    ///
    /// # Examples
    ///
    /// ```
    /// use masonry::subwindows::Tooltip;
    ///
    /// let tooltip = Tooltip::with_text("Read me!");
    /// ```
    pub fn with_text(text: impl Into<Arc<str>>) -> Self {
        Self::new(
            Label::new(text)
                .fit_height()
                .prepare()
                .with_props(LineBreaking::WordWrap),
        )
    }
}

// --- MARK: WIDGETMUT
impl Tooltip {
    /// Replace the child widget with a new one.
    pub fn set_child(this: &mut WidgetMut<'_, Self>, child: NewWidget<impl Widget + ?Sized>) {
        this.ctx.remove_child(std::mem::replace(
            &mut this.widget.child,
            child.erased().to_pod(),
        ));
    }

    /// Get a mutable reference to the child.
    pub fn child_mut<'t>(this: &'t mut WidgetMut<'_, Self>) -> WidgetMut<'t, dyn Widget> {
        this.ctx.get_mut(&mut this.widget.child)
    }
}

// --- MARK: IMPL WIDGET
impl Widget for Tooltip {
    type Action = NoAction;

    fn on_pointer_event(
        &mut self,
        _ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        _event: &PointerEvent,
    ) {
    }

    fn on_text_event(
        &mut self,
        _ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        _event: &TextEvent,
    ) {
    }

    fn on_access_event(
        &mut self,
        _ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        _event: &AccessEvent,
    ) {
    }

    fn update(
        &mut self,
        _ctx: &mut UpdateCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        _event: &Update,
    ) {
    }

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.child);
    }

    fn property_changed(&mut self, _ctx: &mut UpdateCtx<'_>, _property_type: TypeId) {}

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross_length: Option<Length>,
    ) -> Length {
        let auto_length = len_req.into();
        let context_size = LayoutSize::maybe(axis.cross(), cross_length);

        ctx.compute_length(
            &mut self.child,
            auto_length,
            context_size,
            axis,
            cross_length,
        )
    }

    fn measure_baselines(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        size: Size,
    ) -> Option<(f64, f64)> {
        let child_size = ctx.compute_size(&mut self.child, SizeDef::fit(size), size.into());
        let child_size = match self.placement {
            SubwindowPlacement::AboveOrBelow(_) => child_size.min(size),
            SubwindowPlacement::Fixed => child_size,
        };
        let child_origin = ((size - child_size).to_vec2() * 0.5).to_point();
        Some(ctx.derived_baselines(&mut self.child, child_size, child_origin))
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, size: Size) {
        let child_size = ctx.compute_size(&mut self.child, SizeDef::fit(size), size.into());
        let child_size = match self.placement {
            SubwindowPlacement::AboveOrBelow(_) => child_size.min(size),
            SubwindowPlacement::Fixed => child_size,
        };
        ctx.run_layout(&mut self.child, child_size);
        if matches!(self.placement, SubwindowPlacement::AboveOrBelow(_)) {
            ctx.set_clip_path(size.to_rect());
        }

        let child_origin = ((size - child_size).to_vec2() * 0.5).to_point();
        ctx.place_child(&mut self.child, child_origin);

        ctx.derive_baselines(&self.child);
    }

    fn paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        _painter: &mut Painter<'_>,
    ) {
    }

    fn accessibility_role(&self) -> Role {
        Role::Tooltip
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        _node: &mut Node,
    ) {
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[self.child.id()])
    }

    fn as_subwindow(&mut self) -> Option<&mut dyn Subwindow> {
        Some(self)
    }

    fn accepts_pointer_interaction(&self) -> bool {
        false
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("Tooltip", id = id.trace())
    }
}

// --- MARK: IMPL SUBWINDOW
impl Subwindow for Tooltip {
    fn placement(&self) -> SubwindowPlacement {
        self.placement
    }

    fn capture_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        let remove_tooltip = ctx.is_cursor_pointer()
            && matches!(
                event,
                PointerEvent::Down(_)
                    | PointerEvent::Up(_)
                    | PointerEvent::Move(_)
                    | PointerEvent::Leave(_)
                    | PointerEvent::Cancel(_)
            );

        if remove_tooltip {
            ctx.remove_subwindow(ctx.subwindow_id().unwrap());
        }
    }
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use super::*;
    use accesskit::{NodeId, TreeId};

    use crate::core::{WidgetTag, WindowEvent};
    use crate::dpi::PhysicalSize;
    use crate::kurbo::Rect;
    use crate::layout::{AsUnit, UnitPoint};
    use crate::properties::Dimensions;
    use crate::testing::{TestHarness, assert_render_snapshot};
    use crate::theme::test_property_set;
    use crate::widgets::{Align, Button, Flex};

    #[test]
    fn tooltip_at_center_and_edges() {
        for (alignment, tooltip_on_right, snapshot) in [
            (UnitPoint::CENTER, false, "tooltip_center"),
            (UnitPoint::TOP_RIGHT, true, "tooltip_top_right"),
            (UnitPoint::BOTTOM_LEFT, false, "tooltip_bottom_left"),
            (UnitPoint::BOTTOM_RIGHT, true, "tooltip_bottom_right"),
        ] {
            let hover_tag = WidgetTag::unique();
            let other_tag = WidgetTag::unique();
            let hover = Button::with_text("Hover")
                .with_tooltip("Mouse help")
                .prepare()
                .with_tag(hover_tag);
            let other = Button::with_text("Touch here")
                .prepare()
                .with_tag(other_tag);
            let [first, second] = if tooltip_on_right {
                [other, hover]
            } else {
                [hover, other]
            };
            let row = Flex::row()
                .with_fixed(first)
                .with_fixed(second)
                .prepare()
                .with_props(Dimensions::MAX);
            let root = Align::new(alignment, row).prepare();
            let mut harness = TestHarness::create_with_size(test_property_set(), root, (320, 160));

            let creator = harness.get_widget(hover_tag).ctx().bounding_box();
            let other = harness.get_widget(other_tag).ctx().bounding_box();
            harness.mouse_move(creator.center());
            harness.mouse_move(creator.center() + (1., 1.));
            harness.animate_ms(650);
            let popup = harness
                .render_root()
                .get_subwindow_root(1)
                .ctx()
                .bounding_box();

            assert_eq!(popup.intersect(Rect::new(0., 0., 320., 160.)), popup);
            assert!(popup.intersect(other).is_zero_area());
            if alignment == UnitPoint::TOP_RIGHT {
                assert!(popup.y0 > creator.y1);
            } else {
                assert!(popup.y1 < creator.y0);
            }
            assert_render_snapshot!(harness, snapshot);
        }
    }

    #[test]
    fn tooltip_wraps_above_a_tall_button_in_a_narrow_window() {
        let tag = WidgetTag::unique();
        let button = Button::with_text("Hover")
            .with_tooltip("A longer tooltip wraps to fit this narrow window")
            .prepare()
            .with_props(Dimensions::height(52.px()))
            .with_tag(tag);
        let root = Align::new(UnitPoint::BOTTOM_RIGHT, button).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (130, 160));
        let creator = harness.get_widget(tag).ctx().bounding_box();
        harness.mouse_move(creator.center());
        harness.mouse_move((creator.x1 - 2., creator.y1 - 2.));
        harness.animate_ms(650);
        let popup = harness.render_root().get_subwindow_root(1);
        let bounds = popup.ctx().bounding_box();

        assert_eq!(bounds.intersect(Rect::new(0., 0., 130., 160.)), bounds);
        assert!(bounds.y1 < creator.y0);
        assert!(popup.children()[0].ctx().border_box().height() > 30.);
    }

    #[test]
    fn resize_dismisses_the_tooltip_before_its_creator_moves_under_it() {
        let tag = WidgetTag::unique();
        let button = Button::with_text("Hover")
            .with_tooltip("Mouse help")
            .prepare()
            .with_tag(tag);
        let root = Align::new(UnitPoint::BOTTOM_RIGHT, button).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (320, 160));
        let old_creator = harness.get_widget(tag).ctx().bounding_box();
        harness.mouse_move(old_creator.center());
        harness.mouse_move(old_creator.center() + (1., 1.));
        harness.animate_ms(650);
        let popup = harness.render_root().get_subwindow_root(1);
        let old_popup = popup.ctx().bounding_box();
        let popup_id = popup.id();

        harness.process_window_event(WindowEvent::Resize(PhysicalSize::new(320, 135)));
        let creator = harness.get_widget(tag).ctx().bounding_box();
        assert!(creator.y0 < old_creator.y0);
        assert!(!creator.intersect(old_popup).is_zero_area());
        assert!(harness.try_get_widget_with_id(popup_id).is_none());
        assert_render_snapshot!(harness, "tooltip_resize_dismissed");

        harness.mouse_move(creator.center());
        harness.mouse_move(creator.center() + (1., 1.));
        harness.animate_ms(650);
        let popup = harness
            .render_root()
            .get_subwindow_root(1)
            .ctx()
            .bounding_box();
        assert!(popup.y1 < creator.y0);
        assert_render_snapshot!(harness, "tooltip_resize_reopened");
    }

    #[test]
    fn long_tooltip_fits_a_short_window_and_keeps_its_accessible_text() {
        const HELP: &str = "Changes are saved automatically to this device. Open Settings to choose             where backups are stored and how long previous versions are kept.";
        let tag = WidgetTag::unique();
        let button = Button::with_text("Hover")
            .with_tooltip(HELP)
            .prepare()
            .with_tag(tag);
        let root = Align::new(UnitPoint::BOTTOM_RIGHT, button).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (190, 90));
        let creator = harness.get_widget(tag).ctx().bounding_box();
        harness.mouse_move(creator.center());
        harness.mouse_move(creator.center() + (1., 1.));
        harness.animate_ms(650);

        let popup = harness.render_root().get_subwindow_root(1);
        let bounds = popup.ctx().bounding_box();
        let label = popup.children()[0].downcast::<Label>().unwrap();
        let label_id = label.id();
        assert_eq!(bounds.intersect(Rect::new(0., 0., 190., 90.)), bounds);
        assert!(bounds.y1 < creator.y0);
        assert!(
            label.displayed_text().ends_with('…'),
            "{}",
            label.displayed_text()
        );
        assert!(label.displayed_text().len() < HELP.len());

        harness.redraw();
        let label = harness
            .access_tree()
            .state()
            .node_by_tree_local_id(NodeId::from(label_id), TreeId::ROOT)
            .unwrap();
        let accessible_text: String = label
            .children()
            .filter(|child| child.role() == Role::TextRun)
            .filter_map(|run| run.data().value().map(str::to_owned))
            .collect();
        assert_eq!(accessible_text, HELP);
        assert_render_snapshot!(harness, "tooltip_overflow_short_window");
    }
}
