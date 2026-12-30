// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use core::any::TypeId;
use core::f64::consts::FRAC_PI_2;

use crate::accesskit;
use crate::core::keyboard::{Key, NamedKey};
use crate::core::{
    AccessCtx, AccessEvent, ChildrenIds, EventCtx, LayoutCtx, MeasureCtx, NoAction, PaintCtx,
    PointerEvent, PropertiesMut, PropertiesRef, RegisterCtx, TextEvent, Update, UpdateCtx, Widget,
    WidgetId, WidgetMut,
};
use crate::imaging::Painter;
use crate::kurbo::{Affine, Axis, BezPath, Join, Size, Stroke};
use crate::layout::{LenReq, Length};
use crate::palette::css::LIGHT_BLUE;
use crate::peniko::BrushRef;
use crate::properties::{AccessibleLabel, ContentColor};

// Default size is a square
const DEFAULT_LENGTH: Length = Length::const_px(8.);

/// A triangle button that points towards the right when undisclosed
/// and points towards the bottom when disclosed.
///
/// Its accessibility node reports the disclosed state as `expanded`.
#[derive(Default)]
pub struct DisclosureButton {
    is_disclosed: bool,
    labelled_by: Option<WidgetId>,
    /// Whether Enter or Space was pressed on this button and not yet released or cancelled.
    key_armed: bool,
}

// --- MARK: BUILDERS
impl DisclosureButton {
    /// Create a new [`DisclosureButton`] with
    /// an initial disclosed state.
    pub fn new(is_disclosed: bool) -> Self {
        Self {
            is_disclosed,
            labelled_by: None,
            key_armed: false,
        }
    }

    /// Reference another widget as this button's accessible label unless an explicit
    /// [`AccessibleLabel`] property is set.
    pub(super) fn with_labelled_by(mut self, label: WidgetId) -> Self {
        self.labelled_by = Some(label);
        self
    }

    /// Get the disclosed state of the button.
    #[inline]
    pub fn is_disclosed(&self) -> bool {
        self.is_disclosed
    }
}

// --- MARK: WIDGETMUT
impl DisclosureButton {
    /// Change the disclosed state of the button.
    pub fn set_disclosed(this: &mut WidgetMut<'_, Self>, is_disclosed: bool) {
        this.widget.is_disclosed = is_disclosed;

        this.ctx.request_layout();
    }

    #[inline]
    /// Switch the disclosed state of the button.
    /// True -> False | False -> True
    fn switch_disclosed_state(&mut self) {
        self.is_disclosed = !self.is_disclosed;
    }
}

// --- MARK: IMPL WIDGET
impl Widget for DisclosureButton {
    type Action = NoAction;

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        match event {
            PointerEvent::Down { .. } if !ctx.is_disabled() => {
                ctx.capture_pointer();
                // Checked state impacts appearance and accessibility node
                ctx.request_render();
            }
            PointerEvent::Up { .. }
                if ctx.is_pointer_capture_target() && ctx.is_hovered() && !ctx.is_disabled() =>
            {
                self.switch_disclosed_state();
                ctx.request_layout();

                // TODO: Submit actions?
            }
            _ => (),
        }
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        match event {
            TextEvent::Keyboard(event)
                if matches!(&event.key, Key::Character(c) if c == " ")
                    || event.key == Key::Named(NamedKey::Enter) =>
            {
                if event.state.is_down() {
                    self.key_armed = true;
                    ctx.set_active(true);
                    ctx.set_handled();
                } else if std::mem::take(&mut self.key_armed) {
                    ctx.set_active(false);
                    self.switch_disclosed_state();
                    ctx.request_layout();
                    ctx.set_handled();

                    // TODO: Submit actions?
                }
            }
            TextEvent::WindowFocusChange(false) => {
                if std::mem::take(&mut self.key_armed) {
                    ctx.set_active(false);
                }
            }
            _ => (),
        }
    }

    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        if ctx.target() != ctx.widget_id() {
            return;
        }

        if event.action == accesskit::Action::Click {
            self.switch_disclosed_state();
            ctx.request_layout();
            // TODO: Submit actions?
        }
    }

    fn register_children(&mut self, _ctx: &mut RegisterCtx<'_>) {}

    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        ContentColor::prop_changed(ctx, property_type);
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        match event {
            Update::FocusChanged(focused) => {
                if !focused && std::mem::take(&mut self.key_armed) {
                    ctx.set_active(false);
                }
                ctx.request_render();
            }
            Update::HoveredChanged(_) | Update::ActiveChanged(_) => {
                ctx.request_render();
            }
            Update::DisabledChanged(true) | Update::StashedChanged(true) => {
                if std::mem::take(&mut self.key_armed) {
                    ctx.set_active(false);
                }
            }
            _ => {}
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
        let length = DEFAULT_LENGTH;

        match len_req {
            LenReq::MinContent | LenReq::MaxContent => length,
            LenReq::FitContent(space) => length.min(space),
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
        let button_color = props.get::<ContentColor>(cache);

        let content_box = ctx.content_box();
        let size = content_box.size();
        let half_size = size * 0.5;

        let mut arrow = BezPath::new();
        arrow.move_to((0.0, -half_size.height));
        arrow.line_to((half_size.width, 0.0));
        arrow.line_to((0.0, half_size.height));

        let mut affine = Affine::translate(content_box.center().to_vec2());

        // Rotate if it's disclosed
        if self.is_disclosed() {
            affine = affine.pre_rotate(FRAC_PI_2);
        }

        painter
            .stroke(
                arrow,
                &Stroke::new(2.0).with_join(Join::Miter),
                button_color.color,
            )
            .transform(affine)
            .draw();

        if ctx.is_focus_target() {
            // TODO: Perhaps change the color of the arrow instead?
            let (rect, width) = ctx.snap_outline(ctx.border_box(), 1.0);
            painter
                .stroke(
                    rect.to_rounded_rect(2.0),
                    &Stroke::new(width),
                    BrushRef::Solid(LIGHT_BLUE),
                )
                .draw();
        }
    }

    fn accessibility_role(&self) -> accesskit::Role {
        accesskit::Role::DisclosureTriangle
    }

    fn accessibility(
        &mut self,
        ctx: &mut AccessCtx<'_>,
        props: &PropertiesRef<'_>,
        node: &mut accesskit::Node,
    ) {
        node.add_action(accesskit::Action::Click);
        node.set_expanded(self.is_disclosed);
        if let Some(labelled_by) = self.labelled_by
            && props
                .get::<AccessibleLabel>(ctx.property_cache())
                .label
                .is_none()
        {
            node.push_labelled_by(labelled_by.into());
        }
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }

    fn accepts_focus(&self) -> bool {
        true
    }
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::NewWidget;
    use crate::testing::TestHarness;
    use crate::theme::test_property_set;

    #[test]
    fn reports_expanded_state() {
        let widget = NewWidget::new(DisclosureButton::new(false));
        let mut harness = TestHarness::create(test_property_set(), widget);
        let tag = harness.root_tag();
        let _ = harness.render();

        let node = harness.access_node(tag).unwrap();
        assert_eq!(node.data().is_expanded(), Some(false));
        assert!(node.data().supports_action(accesskit::Action::Click));

        harness.accessibility_click_on(tag);
        let _ = harness.render();
        let node = harness.access_node(tag).unwrap();
        assert_eq!(node.data().is_expanded(), Some(true));

        harness.edit_root_widget(|mut button| {
            DisclosureButton::set_disclosed(&mut button, false);
        });
        let _ = harness.render();
        let node = harness.access_node(tag).unwrap();
        assert_eq!(node.data().is_expanded(), Some(false));
    }
}
