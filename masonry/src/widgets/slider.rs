// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;

use accesskit::{ActionData, Node, Orientation, Role};
use include_doc_path::include_doc_path;
use tracing::{Span, trace_span};

use crate::core::keyboard::{Key, NamedKey};
use crate::core::pointer::PointerButton;
use crate::core::{
    AccessCtx, AccessEvent, ArcStr, ChildrenIds, DirectionUse, EventCtx, FocusDirection, LayoutCtx,
    MeasureCtx, PaintCtx, PointerButtonEvent, PointerEvent, PointerUpdate, PrePaintProps,
    PropertiesMut, PropertiesRef, Property, QueryCtx, RegisterCtx, TextEvent, Update, UpdateCtx,
    UsesProperty, Widget, WidgetId, WidgetMut, paint_background, paint_box_shadow,
};
use crate::imaging::{Composite, GroupRef, Painter};
use crate::kurbo::{Axis, Circle, Rect, Size, Stroke};
use crate::layout::{LenReq, Length};
use crate::peniko;
use crate::properties::{ThumbColor, ThumbRadius, TrackColor, TrackThickness};
use crate::theme;

/// A widget that allows a user to select a value from a continuous range.
///
#[doc = concat!(
    "![Slider](",
    include_doc_path!("screenshots/slider_initial_state.png"),
    ")",
)]
pub struct Slider {
    // --- Logic ---
    min: f64,
    max: f64,
    value: f64,
    step: Option<f64>,
    accessible_value_text: Option<ArcStr>,
}

// --- MARK: BUILDERS
impl Slider {
    /// Creates a new `Slider`.
    pub fn new(min: f64, max: f64, value: f64) -> Self {
        Self {
            min,
            max,
            value: value.clamp(min, max),
            step: None,
            accessible_value_text: None,
        }
    }

    /// Sets the value as assistive technology says it, such as "2.5 seconds of 8", in place of
    /// the bare number. The numeric value, range and step are still reported.
    ///
    /// AccessKit gives the text to UI Automation, to macOS's accessibility API and, from
    /// AccessKit's #891, to AT-SPI as `Value.Text`, which Orca reads from Orca 46. Without text
    /// only the number is published, so choose a range whose numbers mean something on their own
    /// where that matters.
    ///
    /// The text isn't updated when the slider moves itself, by pointer, keys or an
    /// accessibility action: its owner sets it again from the new value.
    pub fn with_accessible_value_text(mut self, text: impl Into<ArcStr>) -> Self {
        self.accessible_value_text = Some(text.into());
        self
    }

    /// Configures the stepping interval of the slider.
    pub fn with_step(mut self, step: f64) -> Self {
        self.set_step_internal(Some(step));
        self
    }
}

// --- MARK: METHODS
impl Slider {
    fn set_step_internal(&mut self, step: Option<f64>) {
        self.step = step.filter(|s| *s > 0.0);
        let clamped_value = self.value.clamp(self.min, self.max);
        self.value = if let Some(s) = self.step {
            ((clamped_value / s).round() * s).clamp(self.min, self.max)
        } else {
            clamped_value
        };
    }

    /// How far an arrow key moves the slider.
    fn key_step(&self) -> f64 {
        self.step
            .unwrap_or((self.max - self.min) / 100.0)
            .max(f64::EPSILON)
    }

    /// The closest value to this one that the slider can have.
    fn closest_value(&self, value: f64) -> f64 {
        let clamped_value = value.clamp(self.min, self.max);
        if let Some(s) = self.step {
            ((clamped_value / s).round() * s).clamp(self.min, self.max)
        } else {
            clamped_value
        }
    }

    fn update_value_from_position(&mut self, x: f64, width: f64) -> bool {
        let progress = (x / width).clamp(0.0, 1.0);
        let new_value = self.min + progress * (self.max - self.min);
        let old_value = self.value;
        let final_value = if let Some(step) = self.step {
            ((new_value / step).round() * step).clamp(self.min, self.max)
        } else {
            new_value.clamp(self.min, self.max)
        };
        if (final_value - old_value).abs() > f64::EPSILON {
            self.value = final_value;
            true
        } else {
            false
        }
    }
}

// --- MARK: WIDGETMUT
impl Slider {
    /// Sets the current value of the slider.
    pub fn set_value(this: &mut WidgetMut<'_, Self>, value: f64) {
        let clamped_value = value.clamp(this.widget.min, this.widget.max);
        let new_value = if let Some(step) = this.widget.step {
            ((clamped_value / step).round() * step).clamp(this.widget.min, this.widget.max)
        } else {
            clamped_value
        };
        if (new_value - this.widget.value).abs() > f64::EPSILON {
            this.widget.value = new_value;
            this.ctx.request_render();
        }
    }

    /// Sets or removes the stepping interval of the slider.
    pub fn set_step(this: &mut WidgetMut<'_, Self>, step: Option<f64>) {
        let filtered_step = step.filter(|s| *s > 0.0);
        if this.widget.step != filtered_step {
            this.widget.set_step_internal(filtered_step);
            this.ctx.request_render();
        }
    }

    /// Sets or removes the value as assistive technology says it.
    ///
    /// See [`Slider::with_accessible_value_text`] for more details.
    pub fn set_accessible_value_text(
        this: &mut WidgetMut<'_, Self>,
        text: Option<impl Into<ArcStr>>,
    ) {
        this.widget.accessible_value_text = text.map(Into::into);
        this.ctx.request_accessibility_update();
    }

    /// Sets the range (min and max) of the slider.
    pub fn set_range(this: &mut WidgetMut<'_, Self>, min: f64, max: f64) {
        if this.widget.min != min || this.widget.max != max {
            this.widget.min = min;
            this.widget.max = max;
            Self::set_value(this, this.widget.value);
        }
    }
}

impl UsesProperty<TrackThickness> for Slider {}
impl UsesProperty<TrackColor> for Slider {}
impl UsesProperty<ThumbColor> for Slider {}
impl UsesProperty<ThumbRadius> for Slider {}

/// A slider was moved.
#[derive(PartialEq, Debug)]
pub struct SliderMoved {
    /// The new value of the slider.
    pub value: f64,
}

// --- MARK: IMPL WIDGET
impl Widget for Slider {
    type Action = SliderMoved;

    fn accepts_focus(&self) -> bool {
        true
    }

    fn direction_use(&self, _ctx: &QueryCtx<'_>, direction: FocusDirection) -> DirectionUse {
        if direction.axis() == Axis::Vertical {
            return DirectionUse::MoveFocus;
        }
        let change = if direction.is_forward() {
            self.key_step()
        } else {
            -self.key_step()
        };
        let moved = self.closest_value(self.value + change) - self.value;
        if moved.abs() > f64::EPSILON {
            DirectionUse::Keep
        } else {
            DirectionUse::MoveFocus
        }
    }

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        if ctx.is_disabled() {
            return;
        }
        match event {
            PointerEvent::Down(PointerButtonEvent {
                button: Some(PointerButton::Primary) | None,
                state,
                ..
            }) => {
                ctx.request_focus();
                ctx.capture_pointer();
                let local_pos = ctx.local_position(state.position);
                let width = ctx.content_box().size().width;
                if self.update_value_from_position(local_pos.x, width) {
                    ctx.submit_action::<Self::Action>(SliderMoved { value: self.value });
                }
            }
            PointerEvent::Move(PointerUpdate { current, .. }) if ctx.is_active() => {
                let local_pos = ctx.local_position(current.position);
                let width = ctx.content_box().size().width;
                if self.update_value_from_position(local_pos.x, width) {
                    ctx.submit_action::<Self::Action>(SliderMoved { value: self.value });
                }
                ctx.request_render();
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
        if ctx.is_disabled() || !ctx.is_focus_target() {
            return;
        }

        if let TextEvent::Keyboard(key_event) = event {
            if key_event.state.is_up() {
                return;
            }

            let mut new_value = self.value;
            let step = self.key_step();
            let big_step = step * 10.0;

            match &key_event.key {
                Key::Named(NamedKey::ArrowLeft) | Key::Named(NamedKey::ArrowDown) => {
                    new_value -= if key_event.modifiers.shift() {
                        big_step
                    } else {
                        step
                    }
                }
                Key::Named(NamedKey::ArrowRight) | Key::Named(NamedKey::ArrowUp) => {
                    new_value += if key_event.modifiers.shift() {
                        big_step
                    } else {
                        step
                    }
                }
                Key::Named(NamedKey::Home) => new_value = self.min,
                Key::Named(NamedKey::End) => new_value = self.max,
                _ => return,
            }
            // Even at the end of the range, or a scroll view around it would scroll there.
            ctx.set_handled();

            if new_value != self.value {
                let final_value = self.closest_value(new_value);
                if (final_value - self.value).abs() > f64::EPSILON {
                    self.value = final_value;
                    ctx.request_render();
                    ctx.submit_action::<Self::Action>(SliderMoved { value: self.value });
                }
            }
        }
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        match event {
            Update::FocusChanged(_) | Update::HoveredChanged(_) | Update::ActiveChanged(_) => {
                ctx.request_render();
            }
            _ => {}
        }
    }

    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        if ctx.is_disabled() {
            return;
        }

        let step = self.key_step();
        let mut new_value = self.value;

        match event.action {
            accesskit::Action::Increment => {
                new_value += step;
            }
            accesskit::Action::Decrement => {
                new_value -= step;
            }
            accesskit::Action::SetValue => match &event.data {
                Some(ActionData::NumericValue(value)) => new_value = *value,
                Some(ActionData::Value(value)) => {
                    if let Ok(value) = value.parse() {
                        new_value = value;
                    }
                }
                _ => {}
            },
            _ => return,
        }

        if (new_value - self.value).abs() > f64::EPSILON {
            self.value = self.closest_value(new_value);
            ctx.request_render();
            ctx.submit_action::<Self::Action>(SliderMoved { value: self.value });
        }
    }

    fn register_children(&mut self, _ctx: &mut RegisterCtx<'_>) {}

    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        TrackThickness::prop_changed(ctx, property_type);
        ThumbColor::prop_changed(ctx, property_type);
        ThumbRadius::prop_changed(ctx, property_type);
        if TrackColor::matches(property_type) {
            ctx.request_paint_only();
        }
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        _cross_length: Option<Length>,
    ) -> Length {
        match axis {
            Axis::Horizontal => match len_req {
                // TODO: Move this 100. to theme?
                LenReq::MinContent | LenReq::MaxContent => Length::const_px(100.),
                LenReq::FitContent(space) => space,
            },
            Axis::Vertical => {
                let cache = ctx.property_cache();
                let thumb_radius = props.get::<ThumbRadius>(cache);
                let track_thickness = props.get::<TrackThickness>(cache);

                let thumb_length = thumb_radius.0.saturating_add(thumb_radius.0);
                let track_length = track_thickness.0;
                let padding_length = theme::WIDGET_CONTROL_COMPONENT_PADDING;

                thumb_length
                    .max(track_length)
                    .saturating_add(padding_length)
            }
        }
    }

    fn layout(&mut self, _ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, _size: Size) {}

    fn pre_paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let bbox = ctx.border_box();
        let p = PrePaintProps::fetch(ctx, props);

        paint_box_shadow(painter, bbox, p.box_shadow, p.corner_radius);
        paint_background(
            painter,
            bbox,
            p.background,
            &p.border_width,
            p.corner_radius,
        );

        if ctx.is_focus_target() || ctx.is_hovered() {
            // TODO: Replace this custom implementation with the general paint_border()

            let (focus_rect, focus_width) = ctx.snap_outline(bbox.inset(2.), 2.);

            let focus_color = p.border_color.color;
            let focus_radius = 4.;

            let focus_path = focus_rect.to_rounded_rect(focus_radius);
            let focus_stroke = Stroke::new(focus_width).with_miter_limit(10.);

            painter
                .stroke(focus_path, &focus_stroke, focus_color)
                .draw();
        }
    }

    fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        // Get parameters and resolve colors

        let cache = ctx.property_cache();
        let track_color = props.get::<TrackColor>(cache);
        let thumb_color = props.get::<ThumbColor>(cache).0;
        let track_thickness = props.get::<TrackThickness>(cache).0.get();
        let thumb_radius = props.get::<ThumbRadius>(cache).0.get();
        let thumb_border_width = if ctx.is_active() {
            2.5
        } else if ctx.is_hovered() {
            1.5
        } else {
            2.
        };

        // Calculate geometry based on state
        let size = ctx.content_box().size();
        let track_y = (size.height - track_thickness) / 2.0;
        let border_box = ctx.border_box();

        // TODO: replace with proper disabled colors
        // Push semitransparent layer if disabled
        if ctx.is_disabled() {
            const DISABLED_ALPHA: f32 = 0.4;
            // Paint through a semitransparent isolated group when disabled.
            painter.push_fill_clip(border_box);
            painter.push_group(
                GroupRef::new()
                    .with_composite(Composite::new(peniko::BlendMode::default(), DISABLED_ALPHA)),
            );
        }

        let progress = (self.value - self.min) / (self.max - self.min).max(0.);
        let track_rect = ctx.snap_rect(Rect::new(
            0.,
            track_y,
            size.width,
            track_y + track_thickness,
        ));
        let track_center = track_rect.center().y;
        let track_rect = track_rect.to_rounded_rect(track_thickness / 2.);
        let track_active_frac =
            progress * (1. - thumb_radius * 2. / size.width) + thumb_radius / size.width;

        // Paint with a gradient so we get a straight line slice of the rounded rect.
        let gradient = peniko::Gradient::new_linear((0., 0.), (size.width, 0.)).with_stops([
            (0., track_color.active),
            (track_active_frac as f32, track_color.active),
            (track_active_frac as f32, track_color.inactive),
            (1., track_color.inactive),
        ]);
        painter.fill(track_rect, &gradient).draw();

        // Paint thumb
        let thumb_x = thumb_radius + progress * (size.width - thumb_radius * 2.).max(0.);
        let thumb_circle = Circle::new(
            (thumb_x, track_center),
            thumb_radius - thumb_border_width / 2.,
        );

        painter.fill(thumb_circle, thumb_color).draw();
        painter
            .stroke(
                thumb_circle,
                &Stroke::new(thumb_border_width),
                track_color.active,
            )
            .draw();

        // Pop the semitransparent layer
        if ctx.is_disabled() {
            painter.pop_group();
            painter.pop_clip();
        }
    }

    fn accessibility_role(&self) -> Role {
        Role::Slider
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.set_orientation(Orientation::Horizontal);
        // A value's string is what assistive technology says for it, so it
        // is set only from text meant to be spoken; the number is set below.
        if let Some(text) = &self.accessible_value_text {
            node.set_value(&**text);
        }
        node.set_numeric_value(self.value);
        node.set_min_numeric_value(self.min);
        node.set_max_numeric_value(self.max);
        if let Some(step) = self.step {
            node.set_numeric_value_step(step);
        }
        node.add_action(accesskit::Action::SetValue);
        node.add_action(accesskit::Action::Increment);
        node.add_action(accesskit::Action::Decrement);
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("Slider", id = id.trace())
    }
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::FocusDirection::{Down, Left, Right, Up};
    use crate::core::{Handled, TextEvent};
    use crate::kurbo::Point;
    use crate::testing::{TestHarness, assert_render_snapshot};
    use crate::theme::test_property_set;

    #[test]
    fn slider_initial_state() {
        let widget = Slider::new(0.0, 100.0, 25.0).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 32));

        assert_render_snapshot!(harness, "slider_initial_state");
    }

    #[test]
    fn slider_drag_interaction() {
        let widget = Slider::new(0.0, 100.0, 25.0).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 32));
        let slider_id = harness.root_id();

        assert_render_snapshot!(harness, "slider_drag_initial_at_25");

        // 1. Move the mouse to the thumb position (25%) BEFORE clicking.
        harness.mouse_move(Point::new(50.0, 16.0));

        // 2. Press the mouse button.
        // This should not emit an action because the value does not change.
        harness.mouse_button_press(None);
        assert!(harness.pop_action::<SliderMoved>().is_none());

        // 3. Move to the new position (75%).
        harness.mouse_move(Point::new(150.0, 16.0));

        assert_eq!(
            harness.pop_action::<SliderMoved>(),
            Some((SliderMoved { value: 75.0 }, slider_id))
        );
        assert_render_snapshot!(harness, "slider_drag_to_75");

        // Release the mouse
        harness.mouse_button_release(None);
        assert_render_snapshot!(harness, "slider_drag_released_at_75");
    }

    #[test]
    fn slider_keyboard_interaction() {
        let widget = Slider::new(0.0, 100.0, 50.0).with_step(10.0).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 32));
        let slider_id = harness.root_id();
        let slider_tag = harness.root_tag();

        harness.focus_on(slider_tag);
        assert_render_snapshot!(harness, "slider_keyboard_focused");

        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowRight)));
        harness.process_text_event(TextEvent::key_up(Key::Named(NamedKey::ArrowRight)));

        assert_eq!(
            harness.pop_action::<SliderMoved>(),
            Some((SliderMoved { value: 60.0 }, slider_id))
        );
        assert_render_snapshot!(harness, "slider_keyboard_moved");
    }

    #[test]
    fn a_slider_keeps_a_direction_until_it_cant_go_further() {
        let uses = |slider: Slider| {
            let harness =
                TestHarness::create_with_size(test_property_set(), slider.prepare(), (100, 30));
            let slider = harness.root_widget();
            [Up, Down, Left, Right].map(|direction| slider.direction_use(slider.ctx(), direction))
        };
        let (keep, leave) = (DirectionUse::Keep, DirectionUse::MoveFocus);
        // Up, down, left and right.
        assert_eq!(uses(Slider::new(0., 1., 0.5)), [leave, leave, keep, keep]);
        assert_eq!(uses(Slider::new(0., 1., 0.)), [leave, leave, leave, keep]);
        assert_eq!(uses(Slider::new(0., 1., 1.)), [leave, leave, keep, leave]);
        assert_eq!(uses(Slider::new(1., 1., 1.)), [leave; 4]);
        // The next step would be past the end.
        let slider = Slider::new(0., 10., 9.).with_step(3.);
        assert_eq!(uses(slider), [leave, leave, keep, leave]);
    }

    #[test]
    fn keys_that_work_a_slider_are_handled() {
        let widget = Slider::new(0.0, 1.0, 1.0).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 32));
        harness.focus_on(harness.root_tag());

        // The slider is already at its end, and still keeps the key from its ancestors.
        for key in [NamedKey::ArrowRight, NamedKey::ArrowDown, NamedKey::End] {
            let event = TextEvent::key_down(Key::Named(key));
            assert_eq!(harness.process_text_event(event), Handled::Yes, "{key:?}");
        }
        let event = TextEvent::key_down(Key::Named(NamedKey::Escape));
        assert_eq!(harness.process_text_event(event), Handled::No);
    }

    #[test]
    fn slider_accessible_value_text() {
        let widget = Slider::new(0.0, 8.0, 2.5)
            .with_accessible_value_text("2.5 s of 8 s")
            .prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 32));
        let slider_tag = harness.root_tag();
        let _ = harness.render();

        let node = harness.access_node(slider_tag).unwrap();
        assert_eq!(node.role(), Role::Slider);
        assert_eq!(node.value().as_deref(), Some("2.5 s of 8 s"));
        assert_eq!(node.numeric_value(), Some(2.5));

        harness.edit_root_widget(|mut slider| {
            Slider::set_accessible_value_text(&mut slider, None::<ArcStr>);
        });
        let _ = harness.render();
        // Without text, only the number: its digits aren't meant to be spoken.
        let node = harness.access_node(slider_tag).unwrap();
        assert_eq!(node.value(), None);
        assert_eq!(node.numeric_value(), Some(2.5));

        harness.edit_root_widget(|mut slider| {
            Slider::set_accessible_value_text(&mut slider, Some("2.5 seconds of 8"));
        });
        let _ = harness.render();
        let node = harness.access_node(slider_tag).unwrap();
        assert_eq!(node.value().as_deref(), Some("2.5 seconds of 8"));
    }

    #[test]
    fn slider_disabled_state() {
        let mut widget = Slider::new(0.0, 100.0, 50.0).prepare();
        widget.options.disabled = true;
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 32));

        assert_render_snapshot!(harness, "slider_disabled");
        assert!(harness.pop_action::<SliderMoved>().is_none());
    }
}
