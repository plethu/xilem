// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;

use accesskit::{Node, Role, Toggled};
use include_doc_path::include_doc_path;
use tracing::{Span, trace, trace_span};

use crate::core::keyboard::Key;
use crate::core::{
    AccessCtx, AccessEvent, ChildrenIds, EventCtx, LayoutCtx, MeasureCtx, PaintCtx, PointerButton,
    PointerButtonEvent, PointerEvent, PropertiesMut, PropertiesRef, Property, RegisterCtx,
    TextEvent, Update, UpdateCtx, UsesProperty, Widget, WidgetId, WidgetMut,
};
use crate::imaging::Painter;
use crate::kurbo::{Axis, Circle, Join, Point, Rect, Size, Stroke};
use crate::layout::{LenReq, Length};
use crate::properties::{
    Background, BorderColor, BorderWidth, CornerRadius, Outline, ThumbColor, ThumbRadius,
    TrackLength, TrackThickness,
};

/// A switch switch that can be turned on or off.
///
#[doc = concat!(
    "![Switch in on state](",
    include_doc_path!("screenshots/switch_on_initial.png"),
    ")",
)]
///
/// This is a boolean control similar to a checkbox, but with a sliding switch appearance.
/// The switch displays a track with a circular thumb that sits on the left when off
/// and on the right when on.
///
/// Emits [`SwitchToggled`] when the user activates it.
/// Note that the on state does not automatically switch, and so one of
/// the responses to a `SwitchToggled` is to call [`Switch::set_on`]
/// on the originating widget.
///
/// This allows higher-level components to choose how the switch responds,
/// and ensure that its value is based on their correct source of truth.
///
/// # Classes
///
/// When toggled, this widget will have the `#toggled` [class].
///
/// [class]: masonry_core::doc::masonry_concepts#classes
pub struct Switch {
    on: bool,
    /// Whether this switch saw the press of the key now being released. A key pressed elsewhere,
    /// such as in a field that then moves the focus here, must not toggle it.
    key_armed: bool,
}

// --- MARK: BUILDERS
impl Switch {
    /// Creates a new `Switch` with the given initial state.
    pub fn new(on: bool) -> Self {
        Self {
            on,
            key_armed: false,
        }
    }

    /// Returns whether the switch is currently on.
    pub fn is_on(&self) -> bool {
        self.on
    }
}

// --- MARK: WIDGETMUT
impl Switch {
    /// Sets the switch state.
    pub fn set_on(this: &mut WidgetMut<'_, Self>, on: bool) {
        this.widget.on = on;
        if on {
            this.ctx.add_class("#toggled");
        } else {
            this.ctx.remove_class("#toggled");
        }
    }
}

// --- MARK: HELPERS
impl Switch {
    /// Calculates the track dimensions based on properties.
    ///
    /// Returns `(track_width, track_height)`.
    fn track_dimensions(
        track_length: TrackLength,
        track_thickness: TrackThickness,
        thumb_radius: ThumbRadius,
    ) -> (Length, Length) {
        let thumb_diameter = thumb_radius.0.saturating_add(thumb_radius.0);
        let track_height = track_thickness.0.max(thumb_diameter);
        let track_width = match track_length.0 {
            Some(length) => length.max(track_height),
            // A pill shape
            None => track_height.saturating_add(track_height),
        };

        (track_width, track_height)
    }
}

impl UsesProperty<Outline> for Switch {}
impl UsesProperty<ThumbRadius> for Switch {}
impl UsesProperty<ThumbColor> for Switch {}
impl UsesProperty<TrackLength> for Switch {}
impl UsesProperty<TrackThickness> for Switch {}

/// The action type emitted by [`Switch`] when it is activated.
///
/// The field is the target switch state (i.e. true is "this switch would like to become on").
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct SwitchToggled(pub bool);

// --- MARK: IMPL WIDGET
impl Widget for Switch {
    type Action = SwitchToggled;

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        match event {
            PointerEvent::Down(PointerButtonEvent {
                button: None | Some(PointerButton::Primary),
                ..
            }) => {
                ctx.request_focus();
                ctx.capture_pointer();
                trace!("Switch {:?} pressed", ctx.widget_id());
            }
            PointerEvent::Up(PointerButtonEvent {
                button: None | Some(PointerButton::Primary),
                ..
            }) if ctx.is_pointer_capture_target() && ctx.is_hovered() => {
                ctx.submit_action::<Self::Action>(SwitchToggled(!self.on));
                trace!("Switch {:?} released", ctx.widget_id());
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
            // Space toggles the switch (per ARIA guidelines, Enter should submit forms)
            TextEvent::Keyboard(event) if matches!(&event.key, Key::Character(c) if c == " ") => {
                if event.state.is_down() {
                    self.key_armed = true;
                    ctx.set_active(true);
                    ctx.set_handled();
                } else if std::mem::take(&mut self.key_armed) {
                    ctx.set_active(false);
                    ctx.submit_action::<Self::Action>(SwitchToggled(!self.on));
                    ctx.set_handled();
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

    fn accepts_focus(&self) -> bool {
        true
    }

    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        match event.action {
            accesskit::Action::Click => {
                ctx.submit_action::<Self::Action>(SwitchToggled(!self.on));
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        match event {
            Update::WidgetAdded if self.on => {
                ctx.add_class("#toggled");
            }
            Update::FocusChanged(focused) => {
                if !focused && std::mem::take(&mut self.key_armed) {
                    ctx.set_active(false);
                }
                ctx.request_paint_only();
            }
            Update::DisabledChanged(disabled) => {
                if *disabled && std::mem::take(&mut self.key_armed) {
                    ctx.set_active(false);
                }
                ctx.request_paint_only();
            }
            Update::StashedChanged(true) => {
                if std::mem::take(&mut self.key_armed) {
                    ctx.set_active(false);
                }
            }
            Update::HoveredChanged(_) | Update::ActiveChanged(_) => {
                ctx.request_paint_only();
            }

            _ => {}
        }
    }

    fn register_children(&mut self, _ctx: &mut RegisterCtx<'_>) {}

    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        ThumbRadius::prop_changed(ctx, property_type);
        ThumbColor::prop_changed(ctx, property_type);
        TrackLength::prop_changed(ctx, property_type);
        TrackThickness::prop_changed(ctx, property_type);
        if Outline::matches(property_type)
            || Background::matches(property_type)
            || BorderColor::matches(property_type)
        {
            ctx.request_paint_only();
        }
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        props: &PropertiesRef<'_>,
        axis: Axis,
        _len_req: LenReq,
        _cross_length: Option<Length>,
    ) -> Length {
        let cache = ctx.property_cache();
        let (track_width, track_height) = Self::track_dimensions(
            *props.get::<TrackLength>(cache),
            *props.get::<TrackThickness>(cache),
            *props.get::<ThumbRadius>(cache),
        );

        match axis {
            Axis::Horizontal => track_width,
            Axis::Vertical => track_height,
        }
    }

    fn layout(&mut self, _ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, _size: Size) {}

    fn pre_paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        _painter: &mut Painter<'_>,
    ) {
        // TODO: Make Switch painting work with generic shadow/background/border
    }

    fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let size = ctx.border_box().size();

        let border_box_translation = ctx.border_box_translation();
        let scale_factor = ctx.scale_factor();
        let cache = ctx.property_cache();
        let thumb_radius = *props.get::<ThumbRadius>(cache);
        let (track_width, track_height) = Self::track_dimensions(
            *props.get::<TrackLength>(cache),
            *props.get::<TrackThickness>(cache),
            thumb_radius,
        );
        let track_width = track_width.get();
        let track_height = track_height.get();
        let border_width = props
            .get::<BorderWidth>(cache)
            .snapped(scale_factor)
            .width
            .get();
        let corner_radius = props.get::<CornerRadius>(cache).radius.get();
        let thumb_color = props.get::<ThumbColor>(cache).0;

        // Center the track within the available space
        let track_x = (size.width - track_width) / 2.0;
        let track_y = (size.height - track_height) / 2.0;
        let track_rect = Rect::new(
            track_x,
            track_y,
            track_x + track_width,
            track_y + track_height,
        ) - border_box_translation;
        let (track_rect, _) = ctx.snap_outline(track_rect, border_width);

        let cache = ctx.property_cache();
        let track_bg = props.get::<Background>(cache);

        // Paint track background
        let track_corner_radius = corner_radius.min(track_height / 2.0);
        let track_rounded = track_rect.to_rounded_rect(track_corner_radius);
        let brush = track_bg.get_peniko_brush_for_rect(track_rect);
        painter.fill(track_rounded, &brush).draw();

        let border_color = props.get::<BorderColor>(cache);
        let outline = *props.get::<Outline>(cache);

        // Paint track border
        if border_width > 0.0 {
            // An outline in the same color would look like a second border.
            let brush = if outline.takes_border_color(ctx) {
                brush
            } else {
                border_color.color.into()
            };
            // Use miter joins so a zero-radius track keeps square corners.
            let stroke = Stroke::new(border_width).with_join(Join::Miter);
            painter.stroke(track_rounded, &stroke, &brush).draw();
        }

        let (track_edge, radius) = (
            track_rect.inflate(border_width / 2., border_width / 2.),
            track_corner_radius + border_width / 2.,
        );
        outline.paint(ctx, painter, track_edge, radius, *border_color);

        // Calculate thumb position (centered vertically, left/right based on state)
        let thumb_y = track_rect.center().y;
        // As far from the end of the track as from its sides, whatever their sizes.
        let thumb_x = if self.on {
            // Thumb on the right
            track_rect.x1 - track_rect.height() / 2.0
        } else {
            // Thumb on the left
            track_rect.x0 + track_rect.height() / 2.0
        };

        // Paint thumb
        let thumb_circle = Circle::new(Point::new(thumb_x, thumb_y), thumb_radius.0.get());
        painter.fill(thumb_circle, thumb_color).draw();
    }

    fn accessibility_role(&self) -> Role {
        Role::Switch
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.add_action(accesskit::Action::Click);
        if self.on {
            node.set_toggled(Toggled::True);
        } else {
            node.set_toggled(Toggled::False);
        }
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("Switch", id = id.trace())
    }

    fn get_debug_text(&self) -> Option<String> {
        if self.on {
            Some("[ON]".to_string())
        } else {
            Some("[OFF]".to_string())
        }
    }
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::WidgetTag;
    use crate::layout::AsUnit;
    use crate::palette::css::GOLD;
    use crate::properties::types::{CrossAxisAlignment, MainAxisAlignment};
    use crate::testing::{TestHarness, assert_render_snapshot};
    use crate::tests::has_pixels;
    use crate::theme::test_property_set;
    use crate::widgets::Flex;

    // --- MARK: NON-RENDERING BEHAVIOR TESTS

    #[test]
    fn click_emits_action_and_focuses() {
        let widget = Switch::new(false).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (60, 40));
        let switch_id = harness.root_id();
        let switch_tag = harness.root_tag();

        // Initially not focused, and no actions
        assert!(harness.focused_widget().is_none());
        // Initially no actions
        assert!(harness.pop_action_erased().is_none());

        // Click on switch (off -> wants to be on)
        harness.mouse_click_on(switch_tag, None);
        assert_eq!(harness.focused_widget().map(|w| w.id()), Some(switch_id));
        assert_eq!(
            harness.pop_action::<SwitchToggled>(),
            Some((SwitchToggled(true), switch_id))
        );

        // Update state to on
        harness.edit_root_widget(|mut switch| Switch::set_on(&mut switch, true));

        // Click again (on -> wants to be off)
        harness.mouse_click_on(switch_tag, None);
        assert_eq!(
            harness.pop_action::<SwitchToggled>(),
            Some((SwitchToggled(false), switch_id))
        );
    }

    #[test]
    fn space_emits_action_when_focused() {
        let widget = Switch::new(false).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (60, 40));
        let switch_id = harness.root_id();

        // Focus via tab
        harness.clear_focus();
        harness.press_tab_key(false);
        assert_eq!(harness.focused_widget().map(|w| w.id()), Some(switch_id));

        // Space key should switch (off -> wants on)
        let pressed = harness.process_text_event(TextEvent::key_down(Key::Character(" ".into())));
        let released = harness.process_text_event(TextEvent::key_up(Key::Character(" ".into())));
        assert!(pressed.is_handled() && released.is_handled());
        assert_eq!(
            harness.pop_action::<SwitchToggled>(),
            Some((SwitchToggled(true), switch_id))
        );

        // Update state
        harness.edit_root_widget(|mut switch| Switch::set_on(&mut switch, true));

        // Space again (on -> wants off)
        harness.process_text_event(TextEvent::key_down(Key::Character(" ".into())));
        harness.process_text_event(TextEvent::key_up(Key::Character(" ".into())));
        assert_eq!(
            harness.pop_action::<SwitchToggled>(),
            Some((SwitchToggled(false), switch_id))
        );
    }

    #[test]
    fn a_press_that_began_elsewhere_is_ignored() {
        let switch = Switch::new(false).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), switch, (60, 40));
        let switch_tag = harness.root_tag();
        let space = || Key::Character(" ".into());

        harness.focus_on(switch_tag);
        let released = harness.process_text_event(TextEvent::key_up(space()));
        assert!(!released.is_handled());
        assert!(harness.pop_action_erased().is_none());

        // The press doesn't last while the focus is elsewhere.
        harness.process_text_event(TextEvent::key_down(space()));
        harness.clear_focus();
        harness.focus_on(switch_tag);
        harness.process_text_event(TextEvent::key_up(space()));
        assert!(harness.pop_action_erased().is_none());
    }

    #[test]
    fn only_the_primary_button_toggles() {
        let switch = Switch::new(false).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), switch, (60, 40));
        let switch_tag = harness.root_tag();

        harness.mouse_click_on(switch_tag, Some(PointerButton::Secondary));
        assert!(harness.pop_action_erased().is_none());
        assert!(harness.focused_widget().is_none());

        // Nor does another one that is let go of meanwhile.
        harness.mouse_button_press(Some(PointerButton::Primary));
        harness.mouse_button_press(Some(PointerButton::Secondary));
        harness.mouse_button_release(Some(PointerButton::Secondary));
        assert!(harness.pop_action_erased().is_none());
        harness.mouse_button_release(Some(PointerButton::Primary));

        harness.mouse_click_on(switch_tag, Some(PointerButton::Primary));
        assert!(harness.pop_action::<SwitchToggled>().is_some());
    }

    #[test]
    fn the_track_is_as_long_as_it_is_set_to_and_never_shorter_than_thick() {
        let switch_tag = WidgetTag::unique();
        let switch = Switch::new(false).prepare().with_tag(switch_tag);
        let root = Flex::column().with_fixed(switch).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (100, 60));
        let track_length = |harness: &TestHarness<Flex>| {
            harness.get_widget(switch_tag).ctx().content_box().width()
        };
        assert_eq!(track_length(&harness), 40.);
        for (length, expected) in [(46., 46.), (12., 20.)] {
            harness.edit_widget(switch_tag, |mut switch| {
                switch.insert_prop(TrackLength(Some(length.px())));
            });
            assert_eq!(track_length(&harness), expected);
        }
    }

    #[test]
    fn measure_dimensions() {
        // Test that the switch measures to expected dimensions based on theme properties.
        // Theme defaults: ThumbRadius(8px), TrackThickness(20px), BorderWidth(1px)
        // Expected: track_height = max(20, 8*2) = 20, track_width = 20*2 = 40
        // With borders: width = 42, height = 22
        let switch = Switch::new(false).prepare();
        let switch_id = switch.id();

        // Wrap in Flex with Start alignment so it doesn't stretch the switch
        let flex = Flex::row()
            .with_fixed(switch)
            .main_axis_alignment(MainAxisAlignment::Start)
            .cross_axis_alignment(CrossAxisAlignment::Start);

        // Give it much more space than needed
        let harness =
            TestHarness::create_with_size(test_property_set(), flex.prepare(), (200, 100));

        let size = harness
            .get_widget_with_id(switch_id)
            .ctx()
            .border_box()
            .size();

        // Switch should maintain its intrinsic size, not fill available space
        assert_eq!(
            size.width, 42.0,
            "Switch width should be 2*track_height + 2*border"
        );
        assert_eq!(
            size.height, 22.0,
            "Switch height should be track_height + 2*border"
        );
    }

    // --- MARK: SNAPSHOT TESTS

    #[test]
    fn simple_switch() {
        let widget = Switch::new(false).prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (60, 40));
        let switch_id = harness.root_id();
        let switch_tag = harness.root_tag();

        assert_render_snapshot!(harness, "switch_off");

        assert!(harness.pop_action_erased().is_none());

        // Hover without clicking to show hovered state (no focus)
        harness.mouse_move_to(switch_tag);
        assert_render_snapshot!(harness, "switch_off_hovered");

        // Now click to switch
        harness.mouse_click_on(switch_tag, None);
        assert_eq!(
            harness.pop_action::<SwitchToggled>(),
            Some((SwitchToggled(true), switch_id))
        );

        harness.edit_root_widget(|mut switch| Switch::set_on(&mut switch, true));

        // After clicking, the switch is both focused and hovered
        assert_render_snapshot!(harness, "switch_on_focused_hovered");
    }

    #[test]
    fn focus_visual() {
        let widget = Switch::new(false).prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (60, 40));
        let switch_tag = harness.root_tag();
        let switch_id = harness.root_id();

        // Focus directly (not via click) to get focused-but-not-hovered state
        harness.focus_on(switch_tag);
        assert_eq!(harness.focused_widget().map(|w| w.id()), Some(switch_id));

        assert_render_snapshot!(harness, "switch_focused");
    }

    #[test]
    fn on_state() {
        let widget = Switch::new(true).prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (60, 40));

        assert_render_snapshot!(harness, "switch_on_initial");
    }

    #[test]
    fn disabled() {
        let switch = |on| {
            let mut switch = Switch::new(on).prepare();
            switch.options.disabled = true;
            switch
        };
        let column = Flex::column()
            .with_fixed(switch(false))
            .with_fixed(switch(true));
        let mut harness =
            TestHarness::create_with_size(test_property_set(), column.prepare(), (60, 70));

        assert_render_snapshot!(harness, "switch_disabled");
    }

    #[test]
    fn styled_track_and_thumb() {
        let switch = |on| {
            let mut switch = Switch::new(on).prepare().with_props((
                TrackThickness(26.px()),
                TrackLength(Some(46.px())),
                ThumbRadius(8.px()),
                ThumbColor(GOLD),
                BorderWidth::all(2.px()),
            ));
            // A color that is set stays as it is, whatever state the switch is in.
            switch.options.disabled = on;
            switch
        };
        let column = Flex::column()
            .with_fixed(switch(false))
            .with_fixed(switch(true));
        let mut harness =
            TestHarness::create_with_size(test_property_set(), column.prepare(), (70, 80));

        assert_render_snapshot!(harness, "switch_styled");
    }

    #[test]
    fn a_color_that_is_set_is_painted() {
        let tag = WidgetTag::unique();
        let root = Switch::new(true).prepare().with_tag(tag);
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (60, 40));
        let mut previous = harness.render();

        let changes: [fn(&mut WidgetMut<'_, Switch>); 2] = [
            |switch| {
                switch.insert_prop(Background::Color(GOLD));
            },
            |switch| {
                switch.insert_prop(BorderColor::new(GOLD));
            },
        ];
        for change in changes {
            harness.edit_widget(tag, |mut switch| change(&mut switch));
            let shown = harness.render();
            assert!(shown != previous || !has_pixels());
            previous = shown;
        }
    }
}
