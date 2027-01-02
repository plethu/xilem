// Copyright 2018 the Xilem Authors and the Druid Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;
use std::sync::Arc;

use accesskit::{Node, Role, Toggled};
use include_doc_path::include_doc_path;
use tracing::{Span, trace, trace_span};

use crate::core::keyboard::{Key, NamedKey};
use crate::core::pointer::PointerButton;
use crate::core::{
    AccessCtx, AccessEvent, ArcStr, ChildrenIds, EventCtx, LayoutCtx, MeasureCtx, NewWidget,
    PaintCtx, PointerButtonEvent, PointerEvent, PropertiesMut, PropertiesRef, RegisterCtx,
    SubwindowType, TextEvent, Update, UpdateCtx, Widget, WidgetId, WidgetMut, WidgetPod,
};
use crate::imaging::Painter;
use crate::kurbo::{Axis, Size};
use crate::layout::{LayoutSize, LenReq, Length, SizeDef};
use crate::subwindows::Tooltip;
use crate::theme;
use crate::widgets::Label;

/// A button with a child widget.
///
/// Emits [`ButtonPress`] when pressed.
///
#[doc = concat!(
    "![Button with text label](",
    include_doc_path!("screenshots/button_hello.png"),
    ")",
)]
pub struct Button {
    child: WidgetPod<dyn Widget>,
    tooltip_text: Option<ArcStr>,
    access_state: ButtonAccessState,
    focusable: bool,
    /// Whether this button saw the press of the key now being released. A key pressed elsewhere
    /// (Enter in a field that then opens a dialog focused on this button) must not activate it.
    key_armed: bool,
}

/// Accessibility states a [`Button`] reports on its node.
///
/// A `None` field leaves that state off the node, so assistive technology doesn't announce it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ButtonAccessState {
    /// Whether the content this button controls is expanded (`true`) or collapsed (`false`).
    ///
    /// Use this for disclosure buttons instead of putting arrows in the button's name.
    pub expanded: Option<bool>,
    /// Whether this button is the selected item, for example in a picker, list or tab row.
    pub selected: Option<bool>,
    /// Whether this toggle button is pressed.
    ///
    /// Any value makes platforms expose the button as a toggle button.
    pub toggled: Option<Toggled>,
}

// --- MARK: BUILDERS
impl Button {
    /// Creates a new button with a child widget.
    ///
    /// The child widget probably shouldn't be interactive,
    /// to avoid behaviour which might be confusing to the user.
    ///
    /// # Examples
    ///
    /// ```
    /// use masonry::widgets::{Button, Label};
    /// use masonry::core::Widget;
    ///
    /// let button = Button::new(Label::new("Increment").prepare());
    /// ```
    pub fn new(child: NewWidget<impl Widget + ?Sized>) -> Self {
        Self {
            child: child.erased().to_pod(),
            tooltip_text: None,
            access_state: ButtonAccessState::default(),
            focusable: true,
            key_armed: false,
        }
    }

    /// Creates a new button with a label widget.
    ///
    /// # Examples
    ///
    /// ```
    /// use masonry::widgets::Button;
    /// use masonry::core::Widget;
    ///
    /// let button = Button::with_text("Increment");
    /// ```
    pub fn with_text(text: impl Into<Arc<str>>) -> Self {
        Self::new(Label::new(text).prepare())
    }

    /// The text that will be displayed when this button is hovered for long enough.
    ///
    /// See also [`set_tooltip`](Self::set_tooltip).
    pub fn with_tooltip(mut self, text: impl Into<Arc<str>>) -> Self {
        self.tooltip_text = Some(text.into());
        self
    }

    /// Builder-style method to set the expanded, selected and toggled states
    /// this button reports to assistive technology.
    ///
    /// The default reports none of them.
    pub fn with_access_state(mut self, access_state: ButtonAccessState) -> Self {
        self.access_state = access_state;
        self
    }

    /// Returns the expanded, selected and toggled states this button reports.
    pub fn access_state(&self) -> ButtonAccessState {
        self.access_state
    }

    /// Builder-style method to set whether Tab and Shift+Tab can focus this button.
    ///
    /// The default is `true`. A button that isn't focusable behaves like an HTML element with
    /// `tabindex="-1"`: Tab skips it, but pointer presses, [`EventCtx::request_focus`],
    /// [`EventCtx::set_focus`] and the AccessKit `Focus` action can still focus it, and it
    /// still activates from pointer clicks, keys while focused and the AccessKit `Click` action.
    /// This supports roving focus, where only the selected tab of a tab list is a Tab stop.
    pub fn with_focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }
}

// --- MARK: WIDGETMUT
impl Button {
    /// Replaces the child widget with a new one.
    pub fn set_child(this: &mut WidgetMut<'_, Self>, child: NewWidget<impl Widget + ?Sized>) {
        this.ctx.remove_child(std::mem::replace(
            &mut this.widget.child,
            child.erased().to_pod(),
        ));
    }

    /// Returns a mutable reference to the child.
    pub fn child_mut<'t>(this: &'t mut WidgetMut<'_, Self>) -> WidgetMut<'t, dyn Widget> {
        this.ctx.get_mut(&mut this.widget.child)
    }

    /// The text that will be displayed when this button is hovered for long enough.
    ///
    /// The runtime equivalent of [`with_tooltip`](Self::with_tooltip).
    pub fn set_tooltip(this: &mut WidgetMut<'_, Self>, text: Option<impl Into<Arc<str>>>) {
        // This doesn't require dirtying flags.
        this.widget.tooltip_text = text.map(Into::into);
    }

    /// Sets the expanded, selected and toggled states this button reports.
    ///
    /// See [`Button::with_access_state`] for more details.
    pub fn set_access_state(this: &mut WidgetMut<'_, Self>, access_state: ButtonAccessState) {
        if this.widget.access_state != access_state {
            this.widget.access_state = access_state;
            this.ctx.request_accessibility_update();
        }
    }

    /// Sets whether Tab and Shift+Tab can focus this button.
    ///
    /// See [`Button::with_focusable`] for more details. A focused button keeps focus when
    /// this turns off, so a roving-focus tab list can make the newly focused tab focusable
    /// and the previous one unfocusable in any order.
    pub fn set_focusable(this: &mut WidgetMut<'_, Self>, focusable: bool) {
        if this.widget.focusable != focusable {
            this.widget.focusable = focusable;
            this.ctx.accepts_focus_changed();
        }
    }
}

/// A button was pressed.
#[derive(PartialEq, Debug)]
pub struct ButtonPress {
    /// The pointer button that has been pressed.
    ///
    /// Can be `None` when using for example the keyboard or a touch screen.
    pub button: Option<PointerButton>,
}

// --- MARK: IMPL WIDGET
impl Widget for Button {
    type Action = ButtonPress;

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        match event {
            PointerEvent::Down(..) => {
                ctx.request_focus();
                ctx.capture_pointer();
                // Changes in pointer capture impact appearance, but not accessibility node
                ctx.request_paint_only();
                trace!("Button {:?} pressed", ctx.widget_id());
            }
            PointerEvent::Up(PointerButtonEvent { button, .. }) => {
                if ctx.is_pointer_capture_target() && ctx.is_pointer_hovered() {
                    ctx.release_all_pointers();
                    ctx.submit_action::<Self::Action>(ButtonPress { button: *button });
                    trace!("Button {:?} released", ctx.widget_id());
                }
                // Changes in pointer capture impact appearance, but not accessibility node
                ctx.request_paint_only();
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
                    ctx.submit_action::<Self::Action>(ButtonPress { button: None });
                    ctx.set_handled();
                }
            }
            TextEvent::WindowFocusChange(false) if std::mem::take(&mut self.key_armed) => {
                ctx.set_active(false);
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
        match event.action {
            accesskit::Action::Click => {
                ctx.submit_action::<Self::Action>(ButtonPress { button: None });
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        match event {
            Update::TooltipRequested(_) => {
                let Some(text) = &self.tooltip_text else {
                    return;
                };
                let creator = ctx.window_transform().transform_rect_bbox(ctx.border_box());
                let tooltip_widget = Tooltip::with_text(text.clone())
                    .above_or_below(creator.size())
                    .prepare();
                ctx.create_attached_subwindow(
                    SubwindowType::Tooltip(text.to_string()),
                    tooltip_widget,
                    creator.origin(),
                );
            }
            Update::FocusChanged(false)
            | Update::DisabledChanged(true)
            | Update::StashedChanged(true)
                if std::mem::take(&mut self.key_armed) =>
            {
                ctx.set_active(false);
            }
            Update::ActiveChanged(_) => {
                ctx.request_pre_paint();
                ctx.request_paint_only();
            }
            _ => {}
        }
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

        let child_length = ctx.compute_length(
            &mut self.child,
            auto_length,
            context_size,
            axis,
            cross_length,
        );

        let length = child_length;

        // TODO - Add MinimumSize property.
        // HACK: to make sure we look okay at default sizes when beside a text input,
        // we make sure we will have at least the same height as the default text input.
        match axis {
            Axis::Horizontal => length,
            Axis::Vertical => length.max(theme::BASIC_WIDGET_HEIGHT),
        }
    }

    fn measure_baselines(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        size: Size,
    ) -> Option<(f64, f64)> {
        let child_size = ctx.compute_size(&mut self.child, SizeDef::fit(size), size.into());
        let child_origin = ((size - child_size).to_vec2() * 0.5).to_point();
        Some(ctx.derived_baselines(&mut self.child, child_size, child_origin))
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, size: Size) {
        let child_size = ctx.compute_size(&mut self.child, SizeDef::fit(size), size.into());
        ctx.run_layout(&mut self.child, child_size);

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
        Role::Button
    }

    fn accessibility(
        &mut self,
        ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.add_action(accesskit::Action::Click);
        // Masonry only advertises `Focus` for widgets in the Tab order, but a button that
        // isn't a Tab stop still takes focus, like `tabindex="-1"`.
        if !self.focusable && !ctx.is_disabled() {
            node.add_action(accesskit::Action::Focus);
        }
        let ButtonAccessState {
            expanded,
            selected,
            toggled,
        } = self.access_state;
        if let Some(expanded) = expanded {
            node.set_expanded(expanded);
        }
        if let Some(selected) = selected {
            node.set_selected(selected);
        }
        if let Some(toggled) = toggled {
            node.set_toggled(toggled);
        }
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[self.child.id()])
    }

    fn propagates_pointer_interaction(&self) -> bool {
        false
    }

    fn accepts_tooltips(&self) -> bool {
        true
    }

    fn accepts_focus(&self) -> bool {
        // Buttons can be tab-focused, unless they opted out.
        self.focusable
    }

    fn accepts_text_input(&self) -> bool {
        // But they still aren't text areas.
        false
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("Button", id = id.trace())
    }
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use std::assert_matches;

    use super::*;
    use crate::core::{CollectionWidget, PointerButton, PropertySet, StyleProperty, WidgetTag};
    use crate::layout::AsUnit;
    use crate::properties::{
        BorderColor, BorderWidth, BoxShadow, ContentColor, CornerRadius, Gap, Padding,
    };
    use crate::testing::{
        TestHarness, TestHarnessParams, TestWidgetExt, assert_failing_render_snapshot,
        assert_render_snapshot,
    };
    use crate::theme::{ACCENT_COLOR, test_property_set};
    use crate::widgets::{Flex, Grid, GridParams, Label, SizedBox};

    #[test]
    fn simple_button() {
        let widget = Button::with_text("Hello").prepare();

        let params =
            TestHarnessParams::size_and_padding((100, 40), TestHarnessParams::ROOT_PADDING);
        let mut harness = TestHarness::create_with(test_property_set(), widget, params);
        let button_tag = harness.root_tag();
        let button_id = harness.root_id();

        assert_render_snapshot!(harness, "button_hello");

        assert!(harness.pop_action_erased().is_none());

        harness.mouse_click_on(button_tag, Some(PointerButton::Primary));
        assert_eq!(
            harness.pop_action::<ButtonPress>(),
            Some((
                ButtonPress {
                    button: Some(PointerButton::Primary)
                },
                button_id
            ))
        );

        // Check that Tab focuses on the widget
        harness.clear_focus();
        harness.press_tab_key(false);
        assert_eq!(harness.focused_widget().map(|w| w.id()), Some(button_id));

        harness.process_text_event(TextEvent::key_down(Key::Character(" ".into())));
        harness.process_text_event(TextEvent::key_up(Key::Character(" ".into())));
        assert_eq!(
            harness.pop_action(),
            Some((ButtonPress { button: None }, button_id))
        );
    }

    #[test]
    fn a_key_released_without_its_press_does_not_activate() {
        let widget = NewWidget::new(Button::with_text("Rename"));
        let mut harness = TestHarness::create(test_property_set(), widget);
        let button_tag = harness.root_tag();
        let button_id = harness.root_id();
        harness.focus_on(button_tag);

        // Enter pressed in a field that then focused this button: only its release arrives.
        harness.process_text_event(TextEvent::key_up(Key::Named(NamedKey::Enter)));
        assert_eq!(harness.pop_action::<ButtonPress>(), None);

        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Enter)));
        harness.process_text_event(TextEvent::key_up(Key::Named(NamedKey::Enter)));
        assert_eq!(
            harness.pop_action(),
            Some((ButtonPress { button: None }, button_id))
        );

        // Focus leaving between press and release disarms it.
        harness.process_text_event(TextEvent::key_down(Key::Character(" ".into())));
        harness.clear_focus();
        harness.focus_on(button_tag);
        harness.process_text_event(TextEvent::key_up(Key::Character(" ".into())));
        assert_eq!(harness.pop_action::<ButtonPress>(), None);
    }

    #[test]
    fn mouse_down_requests_focus() {
        let widget = Button::with_text("Hello").prepare();
        let mut harness = TestHarness::create(test_property_set(), widget);
        let button_tag = harness.root_tag();
        let button_id = harness.root_id();

        harness.clear_focus();
        harness.mouse_move_to(button_tag);
        harness.mouse_button_press(None);

        assert_eq!(harness.focused_widget_id(), Some(button_id));
    }

    #[test]
    fn access_state() {
        let widget = NewWidget::new(Button::with_text("Pin reference"));
        let mut harness = TestHarness::create(test_property_set(), widget);
        let button_tag = harness.root_tag();
        let _ = harness.render();

        let node = harness.access_node(button_tag).unwrap();
        assert_eq!(node.data().is_expanded(), None);
        assert_eq!(node.data().is_selected(), None);
        assert_eq!(node.data().toggled(), None);

        harness.edit_root_widget(|mut button| {
            Button::set_access_state(
                &mut button,
                ButtonAccessState {
                    expanded: Some(false),
                    selected: Some(true),
                    toggled: Some(Toggled::True),
                },
            );
        });
        let _ = harness.render();

        let node = harness.access_node(button_tag).unwrap();
        assert_eq!(node.data().is_expanded(), Some(false));
        assert_eq!(node.data().is_selected(), Some(true));
        assert_eq!(node.data().toggled(), Some(Toggled::True));

        harness.edit_root_widget(|mut button| {
            Button::set_access_state(&mut button, ButtonAccessState::default());
        });
        let _ = harness.render();

        let node = harness.access_node(button_tag).unwrap();
        assert_eq!(node.data().is_expanded(), None);
        assert_eq!(node.data().is_selected(), None);
        assert_eq!(node.data().toggled(), None);
    }

    #[test]
    fn access_state_on_mount() {
        let state = ButtonAccessState {
            expanded: Some(true),
            ..ButtonAccessState::default()
        };
        let widget = NewWidget::new(Button::with_text("Details").with_access_state(state));
        let mut harness = TestHarness::create(test_property_set(), widget);
        let button_tag = harness.root_tag();
        let _ = harness.render();

        let node = harness.access_node(button_tag).unwrap();
        assert_eq!(node.data().is_expanded(), Some(true));
        assert_eq!(node.data().is_selected(), None);
    }

    #[test]
    fn a_tab_reports_its_selected_state() {
        use crate::properties::{AccessibleLabel, AccessibleRole};

        let state = ButtonAccessState {
            selected: Some(true),
            ..ButtonAccessState::default()
        };
        let widget = NewWidget::new(Button::with_text("Outline").with_access_state(state))
            .with_props(AccessibleRole::new(Role::Tab));
        let mut harness = TestHarness::create(test_property_set(), widget);
        let button_tag = harness.root_tag();
        let _ = harness.render();

        let node = harness.access_node(button_tag).unwrap();
        assert_eq!(node.role(), Role::Tab);
        assert_eq!(node.data().is_selected(), Some(true));
        // AccessKit names buttons, but not tabs, from their descendant labels.
        assert_eq!(node.label(), None);

        harness.edit_root_widget(|mut button| {
            button.insert_prop(AccessibleLabel::new("Outline"));
            Button::set_access_state(&mut button, ButtonAccessState::default());
        });
        let _ = harness.render();
        let node = harness.access_node(button_tag).unwrap();
        assert_eq!(node.label().as_deref(), Some("Outline"));
        assert_eq!(node.data().is_selected(), None);
    }

    #[test]
    fn unfocusable_buttons_support_roving_focus() {
        let tags = [
            WidgetTag::named("first"),
            WidgetTag::named("selected"),
            WidgetTag::named("third"),
        ];
        let after_tag = WidgetTag::named("after");
        let tab = |text: &str, tag, focusable| {
            NewWidget::new(Button::with_text(text).with_focusable(focusable)).with_tag(tag)
        };
        let widget = Flex::row()
            .with_fixed(tab("First", tags[0], false))
            .with_fixed(tab("Selected", tags[1], true))
            .with_fixed(tab("Third", tags[2], false))
            .with_fixed(NewWidget::new(Button::with_text("After")).with_tag(after_tag))
            .prepare();
        let mut harness = TestHarness::create(test_property_set(), widget);
        let [first, selected, third] = tags.map(|tag| harness.get_widget(tag).id());
        let after = harness.get_widget(after_tag).id();
        let _ = harness.render();

        // Only the focusable tab is a Tab stop, but every tab advertises `Focus`.
        harness.press_tab_key(false);
        assert_eq!(harness.focused_widget_id(), Some(selected));
        harness.press_tab_key(false);
        assert_eq!(harness.focused_widget_id(), Some(after));
        for tag in tags {
            let node = harness.access_node(tag).unwrap();
            assert!(node.data().supports_action(accesskit::Action::Focus));
        }

        // Programmatic and AccessKit focus reach a tab that isn't a Tab stop.
        harness.focus_on(tags[0]);
        assert_eq!(harness.focused_widget_id(), Some(first));
        harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::Focus,
            target_tree: accesskit::TreeId::ROOT,
            target_node: third.to_raw().into(),
            data: None,
        });
        assert_eq!(harness.focused_widget_id(), Some(third));

        // Keys, pointer clicks and AccessKit clicks still activate it.
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Enter)));
        harness.process_text_event(TextEvent::key_up(Key::Named(NamedKey::Enter)));
        assert_eq!(
            harness.pop_action(),
            Some((ButtonPress { button: None }, third))
        );
        harness.mouse_click_on(tags[0], Some(PointerButton::Primary));
        assert_eq!(
            harness.pop_action(),
            Some((
                ButtonPress {
                    button: Some(PointerButton::Primary)
                },
                first
            ))
        );
        assert_eq!(harness.focused_widget_id(), Some(first));
        // `accessibility_click_on` doesn't flush actions, so send the request directly.
        harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: third.to_raw().into(),
            data: None,
        });
        assert_eq!(
            harness.pop_action(),
            Some((ButtonPress { button: None }, third))
        );

        // Rove: make the new tab a Tab stop, focus it, then drop the old one.
        harness.edit_widget(tags[2], |mut button| {
            Button::set_focusable(&mut button, true);
        });
        harness.focus_on(tags[2]);
        harness.edit_widget(tags[1], |mut button| {
            Button::set_focusable(&mut button, false);
        });
        assert_eq!(harness.focused_widget_id(), Some(third));

        harness.focus_on(after_tag);
        harness.press_tab_key(true);
        assert_eq!(harness.focused_widget_id(), Some(third));
        // The other tabs are skipped, so Shift+Tab wraps around to the last Tab stop.
        harness.press_tab_key(true);
        assert_eq!(harness.focused_widget_id(), Some(after));
        assert_ne!(harness.focused_widget_id(), Some(selected));
    }

    #[test]
    fn edit_button() {
        let image_1 = {
            let label = Label::new("The quick brown fox jumps over the lazy dog")
                .with_style(StyleProperty::FontSize(20.0));
            let label = label
                .prepare()
                .with_props(PropertySet::new().with(ContentColor::new(ACCENT_COLOR)));

            let button = Button::new(label).prepare();

            let mut harness = TestHarness::create_with_size(test_property_set(), button, (50, 50));

            harness.render()
        };

        let image_2 = {
            let button = Button::with_text("Hello world").prepare();

            let mut harness = TestHarness::create_with_size(test_property_set(), button, (50, 50));

            harness.edit_root_widget(|mut button| {
                let mut label = Button::child_mut(&mut button);
                let mut label = label.downcast();

                Label::set_text(&mut label, "The quick brown fox jumps over the lazy dog");

                label.insert_prop(ContentColor::new(ACCENT_COLOR));
                Label::insert_style(&mut label, StyleProperty::FontSize(20.0));
            });

            harness.render()
        };

        // We don't use assert_eq because we don't want rich assert
        assert!(image_1 == image_2);
    }

    #[test]
    fn set_properties() {
        let red = crate::palette::css::RED;
        let button = Button::with_text("Some random text").prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), button, (200, 80));

        harness.edit_root_widget(|mut button| {
            button.insert_prop(BorderColor { color: red });
            button.insert_prop(BorderWidth { width: 5.px() });
            button.insert_prop(CornerRadius { radius: 20.px() });
            button.insert_prop(Padding::from_vh(3.px(), 8.px()));

            let mut label = Button::child_mut(&mut button);
            label.insert_prop(ContentColor::new(red));
        });

        assert_render_snapshot!(harness, "button_set_properties");
    }

    #[test]
    fn with_shadows() {
        use crate::palette::css::ORANGE;

        let grid = Grid::with_dimensions(2, 2)
            .with(Button::with_text("A").prepare(), GridParams::pos(0, 0))
            .with(Button::with_text("B").prepare(), GridParams::pos(1, 0))
            .with(Button::with_text("C").prepare(), GridParams::pos(0, 1))
            .with(Button::with_text("D").prepare(), GridParams::pos(1, 1));
        let root_widget = grid.prepare().with_props(
            PropertySet::new()
                .with(Padding::all(20.px()))
                .with(Gap::new(40.px())),
        );

        let test_params = TestHarnessParams::default().with_size((300, 300));
        let mut harness = TestHarness::create_with(test_property_set(), root_widget, test_params);

        harness.edit_root_widget(|mut grid| {
            {
                let mut button = Grid::get_mut(&mut grid, 0);
                let mut button = button.downcast::<Button>();
                button.insert_prop(BoxShadow::new(ORANGE, (10., 10.)));
            }

            {
                let mut button = Grid::get_mut(&mut grid, 1);
                let mut button = button.downcast::<Button>();
                button.insert_prop(BoxShadow::new(ORANGE, (-10., 10.)).blur(5.px()));
            }

            {
                let mut button = Grid::get_mut(&mut grid, 2);
                let mut button = button.downcast::<Button>();
                button.insert_prop(BoxShadow::new(ORANGE, (-10., -10.)).blur(0.px()));
            }

            {
                let mut button = Grid::get_mut(&mut grid, 3);
                let mut button = button.downcast::<Button>();
                button.insert_prop(BoxShadow::new(ORANGE, (0., 0.)).blur(5.px()));
            }
        });

        assert_render_snapshot!(harness, "button_shadows");

        // Check that slightly changing the blur radius makes the screenshot test fail.
        harness.edit_root_widget(|mut grid| {
            // Copy-pasted from second case above.
            {
                let mut button = Grid::get_mut(&mut grid, 1);
                let mut button = button.downcast::<Button>();
                button.insert_prop(BoxShadow::new(ORANGE, (-10., 10.)).blur(2.5.px()));
            }
        });
        assert_failing_render_snapshot!(harness, "button_shadows");
    }

    /// We document that several other non-interactive widgets in Masonry can be correctly used as children in buttons.
    ///
    /// We validate that each of these actually are correctly supported.
    fn validate_noninteractive_child<W: Widget>(child: NewWidget<W>) {
        let child_tag = WidgetTag::unique();
        let child = child.with_tag(child_tag);

        let mut button = Button::new(child).prepare();
        button.properties.insert(Padding::all(10.px()));
        let mut harness = TestHarness::create(test_property_set(), button);
        let button_tag = harness.root_tag();
        let button_id = harness.root_id();

        harness.mouse_move_to_unchecked(child_tag);
        let button = harness.get_widget(button_tag);
        assert!(
            button.ctx().is_hovered(),
            "The child shouldn't prevent hover."
        );
        harness.mouse_button_press(None);
        let button = harness.get_widget(button_tag);
        assert!(
            button.ctx().is_pointer_capture_target(),
            "A non-interactive child shouldn't prevent pointer capture."
        );
        harness.mouse_button_release(None);
        let (_, event_id) = harness
            .pop_action::<<Button as Widget>::Action>()
            .expect("There should be an action.");
        assert_eq!(
            event_id, button_id,
            "The event should come from the button."
        );
    }

    #[test]
    fn label_child() {
        let child = Label::new("Some text").prepare();
        validate_noninteractive_child(child);
    }

    #[test]
    fn sized_box_child() {
        let child = SizedBox::empty().width(50.px()).height(50.px()).prepare();
        validate_noninteractive_child(child);
    }

    #[test]
    fn flex_child() {
        let child = Flex::row()
            .with_fixed(Label::new("Some text").prepare())
            .prepare();
        validate_noninteractive_child(child);
    }
    // We could imagine more involved tests, e.g. a button with an icon
    // or a with a keyboard shortcut indicator.

    #[test]
    fn textless_button() {
        let button_tag = WidgetTag::unique();
        let button = Button::with_text("").prepare().with_tag(button_tag);
        let parent = Flex::row().with(button, 0.).prepare();

        let params =
            TestHarnessParams::size_and_padding((100, 40), TestHarnessParams::ROOT_PADDING);
        let mut harness = TestHarness::create_with(test_property_set(), parent, params);

        assert_render_snapshot!(harness, "button_no_text");

        harness.mouse_click_on(button_tag, Some(PointerButton::Primary));
        assert_matches!(
            harness.pop_action::<ButtonPress>(),
            Some((ButtonPress { .. }, ..))
        );
    }

    #[test]
    fn keyboard_hold_activates_and_repaints() {
        use crate::properties::Background;
        use crate::testing::Record;
        use crate::theme::{ZYNC_700, ZYNC_800};

        for key in [Key::Named(NamedKey::Enter), Key::Character(" ".into())] {
            let button_tag = WidgetTag::unique();
            let parent_tag = WidgetTag::unique();
            let button = Button::with_text("Press").prepare().with_tag(button_tag);
            let root = Flex::row()
                .with_fixed(button)
                .prepare()
                .with_tag(parent_tag);

            let mut harness = TestHarness::create_with_size(test_property_set(), root, (160, 80));
            let button_id = harness.get_widget(button_tag).id();

            harness.focus_on(button_tag);
            let idle_image = harness.render();

            assert!(!harness.get_widget(button_tag).ctx().is_active());
            assert_eq!(
                *harness.get_widget(button_tag).get_prop::<Background>(),
                Background::Color(ZYNC_800),
            );

            // Pressing the key marks the button active, resolves active Background, and repaints.
            harness.process_text_event(TextEvent::key_down(key.clone()));
            assert!(harness.get_widget(button_tag).ctx().is_active());
            assert!(harness.get_widget(button_tag).ctx().has_active());
            assert!(harness.get_widget(parent_tag).ctx().has_active());
            assert_eq!(
                *harness.get_widget(button_tag).get_prop::<Background>(),
                Background::Color(ZYNC_700),
            );
            let pressed_image = harness.render();
            if crate::tests::has_pixels() {
                assert_ne!(idle_image, pressed_image);
            }

            // Moving the pointer elsewhere while holding the key must not clear active state.
            harness.mouse_move((140.0, 60.0));
            assert!(harness.get_widget(button_tag).ctx().is_active());
            assert_eq!(
                *harness.get_widget(button_tag).get_prop::<Background>(),
                Background::Color(ZYNC_700),
            );

            // Hovering the button and sending a stray PointerEvent::Up without pointer capture
            // must not trigger a pointer ButtonPress or clear keyboard active state.
            harness.mouse_move_to(button_tag);
            harness.mouse_button_release(Some(PointerButton::Primary));
            assert_eq!(harness.pop_action::<ButtonPress>(), None);
            assert!(harness.get_widget(button_tag).ctx().is_active());

            // Releasing the key fires the action, clears active state, and repaints.
            harness.process_text_event(TextEvent::key_up(key.clone()));
            assert_eq!(
                harness.pop_action::<ButtonPress>(),
                Some((ButtonPress { button: None }, button_id))
            );
            assert!(!harness.get_widget(button_tag).ctx().is_active());
            assert!(!harness.get_widget(parent_tag).ctx().has_active());
            assert_eq!(
                *harness.get_widget(button_tag).get_prop::<Background>(),
                Background::Color(ZYNC_800),
            );
            let released_image = harness.render();
            if crate::tests::has_pixels() {
                assert_ne!(pressed_image, released_image);
            }

            // Also verify via Recorder that PrePaint is scheduled on arm and release.
            let rec_tag = WidgetTag::unique();
            let rec = Button::with_text("Press")
                .record()
                .prepare()
                .with_tag(rec_tag);
            let mut rec_harness =
                TestHarness::create_with_size(test_property_set(), rec, (160, 80));
            rec_harness.focus_on(rec_tag);
            let _ = rec_harness.render();
            rec_harness.flush_records_of(rec_tag);

            rec_harness.process_text_event(TextEvent::key_down(key.clone()));
            let _ = rec_harness.render();
            assert!(
                rec_harness
                    .take_records_of(rec_tag)
                    .iter()
                    .any(|r| matches!(r, Record::PrePaint)),
                "expected PrePaint when arming with {key:?}"
            );

            rec_harness.process_text_event(TextEvent::key_up(key.clone()));
            let _ = rec_harness.render();
            assert!(
                rec_harness
                    .take_records_of(rec_tag)
                    .iter()
                    .any(|r| matches!(r, Record::PrePaint)),
                "expected PrePaint when releasing {key:?}"
            );
        }
    }

    #[test]
    fn keyboard_active_clears_on_focus_loss_disable_and_window_blur() {
        use crate::peniko::Color;
        use crate::properties::Background;
        use crate::testing::Record;
        use crate::theme::{ZYNC_700, ZYNC_800};

        let button_tag = WidgetTag::unique();
        let button = Button::with_text("Press").prepare().with_tag(button_tag);
        let mut harness = TestHarness::create_with_size(test_property_set(), button, (120, 60));

        // 1. Focus loss clears active state and resolves idle Background.
        harness.focus_on(button_tag);
        let _ = harness.render();
        harness.process_text_event(TextEvent::key_down(Key::Character(" ".into())));
        assert!(harness.get_widget(button_tag).ctx().is_active());
        assert_eq!(
            *harness.get_widget(button_tag).get_prop::<Background>(),
            Background::Color(ZYNC_700),
        );
        let pressed_image = harness.render();

        harness.clear_focus();
        assert!(!harness.get_widget(button_tag).ctx().is_active());
        assert_eq!(
            *harness.get_widget(button_tag).get_prop::<Background>(),
            Background::Color(ZYNC_800),
        );
        let unfocused_image = harness.render();
        if crate::tests::has_pixels() {
            assert_ne!(pressed_image, unfocused_image);
        }

        // 2. Window blur clears active state and disarms release.
        harness.focus_on(button_tag);
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Enter)));
        assert!(harness.get_widget(button_tag).ctx().is_active());
        let _ = harness.render();

        harness.process_text_event(TextEvent::WindowFocusChange(false));
        assert!(!harness.get_widget(button_tag).ctx().is_active());
        assert_eq!(
            *harness.get_widget(button_tag).get_prop::<Background>(),
            Background::Color(ZYNC_800),
        );
        // Key release after window blur does not activate.
        harness.process_text_event(TextEvent::WindowFocusChange(true));
        harness.process_text_event(TextEvent::key_up(Key::Named(NamedKey::Enter)));
        assert_eq!(harness.pop_action::<ButtonPress>(), None);

        // 3. Disabling clears active state and resolves disabled Background.
        harness.process_text_event(TextEvent::key_down(Key::Character(" ".into())));
        assert!(harness.get_widget(button_tag).ctx().is_active());
        assert_eq!(
            *harness.get_widget(button_tag).get_prop::<Background>(),
            Background::Color(ZYNC_700),
        );
        let _ = harness.render();

        harness.edit_widget(button_tag, |mut button| {
            button.ctx.set_disabled(true);
        });
        assert!(!harness.get_widget(button_tag).ctx().is_active());
        assert_eq!(
            *harness.get_widget(button_tag).get_prop::<Background>(),
            Background::Color(Color::BLACK),
        );

        // Verify PrePaint invalidation on focus loss, window blur, and disable via Recorder.
        let rec_tag = WidgetTag::unique();
        let rec = Button::with_text("Press")
            .record()
            .prepare()
            .with_tag(rec_tag);
        let mut rec_harness = TestHarness::create_with_size(test_property_set(), rec, (120, 60));

        rec_harness.focus_on(rec_tag);
        rec_harness.process_text_event(TextEvent::key_down(Key::Character(" ".into())));
        let _ = rec_harness.render();
        rec_harness.flush_records_of(rec_tag);
        rec_harness.clear_focus();
        let _ = rec_harness.render();
        assert!(
            rec_harness
                .take_records_of(rec_tag)
                .iter()
                .any(|r| matches!(r, Record::PrePaint)),
            "expected PrePaint after focus loss"
        );

        rec_harness.focus_on(rec_tag);
        rec_harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Enter)));
        let _ = rec_harness.render();
        rec_harness.flush_records_of(rec_tag);
        rec_harness.process_text_event(TextEvent::WindowFocusChange(false));
        let _ = rec_harness.render();
        assert!(
            rec_harness
                .take_records_of(rec_tag)
                .iter()
                .any(|r| matches!(r, Record::PrePaint)),
            "expected PrePaint after window blur"
        );

        rec_harness.process_text_event(TextEvent::WindowFocusChange(true));
        rec_harness.process_text_event(TextEvent::key_down(Key::Character(" ".into())));
        let _ = rec_harness.render();
        rec_harness.flush_records_of(rec_tag);
        rec_harness.edit_widget(rec_tag, |mut button| {
            button.ctx.set_disabled(true);
        });
        let _ = rec_harness.render();
        assert!(
            rec_harness
                .take_records_of(rec_tag)
                .iter()
                .any(|r| matches!(r, Record::PrePaint)),
            "expected PrePaint after disabling"
        );
    }

    // TODO - Test tooltip
}
