// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use accesskit::{Node, Role};
use tracing::{Span, trace_span};

use crate::core::keyboard::{Key, NamedKey};
use crate::core::{
    AccessCtx, AccessEvent, ChildrenIds, EventCtx, LayoutCtx, MeasureCtx, NewWidget, PaintCtx,
    PointerEvent, PropertiesMut, PropertiesRef, RegisterCtx, SubwindowType, TextEvent, Update,
    UpdateCtx, Widget, WidgetId, WidgetMut, WidgetPod,
};
use crate::imaging::Painter;
use crate::kurbo::{Axis, Size, Vec2};
use crate::layout::{AsUnit, LayoutSize, LenReq, Length, SizeDef};
use crate::properties::AccessibleLabel;
use crate::subwindows::SelectorMenu;
use crate::theme;
use crate::util::debug_panic;
use crate::widgets::{Label, SelectorItem};

/// A selector which displays a list of options when you click it.
///
/// This is called a "combo box" in some frameworks.
pub struct Selector {
    pub(crate) options: Vec<String>,
    pub(crate) selected_option: usize,
    pub(crate) child: WidgetPod<Label>,
    /// Widget ID of the currently attached [`SelectorMenu`], if open.
    pub(crate) open_menu_id: Option<WidgetId>,
    /// Whether Enter or Space was pressed on this selector and not yet released or cancelled.
    key_armed: bool,
}

// --- MARK: BUILDERS
impl Selector {
    /// Creates a new selector with a list of options.
    ///
    /// # Panics
    ///
    /// Panics when debug assertions are on if `options` is empty.
    pub fn new(mut options: Vec<String>) -> Self {
        if options.is_empty() {
            debug_panic!("cannot create selector with no option");
            options = vec![String::new()];
        }

        Self {
            options,
            selected_option: 0,
            child: WidgetPod::new(Label::new("")),
            open_menu_id: None,
            key_armed: false,
        }
    }

    /// Builder method to pre-set the widget's initial option.
    pub fn with_selected_option(mut self, mut selected_option: usize) -> Self {
        if selected_option >= self.options.len() {
            debug_panic!("invalid selector option index");
            selected_option = 0;
        }
        self.selected_option = selected_option;
        self
    }
}

// --- MARK: WIDGETMUT
impl Selector {
    /// Replaces the list of options with a new one.
    ///
    /// Selects the first option.
    ///
    /// # Panics
    ///
    /// Panics when debug assertions are on if `options` is empty.
    pub fn set_options(this: &mut WidgetMut<'_, Self>, mut options: Vec<String>) {
        if options.is_empty() {
            debug_panic!("cannot create selector with no option");
            options = vec![String::new()];
        }
        if let Some(menu) = this.ctx.get_attached_subwindow::<SelectorMenu>() {
            this.ctx.remove_subwindow(menu);
            this.widget.open_menu_id = None;
        }
        this.widget.options = options;
        Self::select_option(this, 0);
    }

    /// Selects the given option.
    ///
    /// # Panics
    ///
    /// Panics when debug assertions are on if `selected_option` is out of bounds.
    pub fn select_option(this: &mut WidgetMut<'_, Self>, mut selected_option: usize) {
        if selected_option >= this.widget.options.len() {
            debug_panic!("cannot select option {selected_option}: index out of bounds");
            selected_option = 0;
        }

        this.widget.selected_option = selected_option;

        let option = this.widget.options[selected_option].clone();
        Label::set_text(&mut Self::child_mut(this), option);
        this.ctx.request_accessibility_update();
    }

    /// Returns a mutable reference to the child label.
    pub fn child_mut<'t>(this: &'t mut WidgetMut<'_, Self>) -> WidgetMut<'t, Label> {
        this.ctx.get_mut(&mut this.widget.child)
    }
}

/// A [`Selector`]'s option was picked.
#[derive(PartialEq, Debug)]
pub struct SelectionChanged {
    /// The content of the picked selection.
    pub selected_content: String,
    /// The index of the picked selection.
    pub index: usize,
}

// --- MARK: HELPERS

impl Selector {
    fn open_selector_subwindow(&mut self, ctx: &mut EventCtx<'_>) {
        if ctx.get_attached_subwindow::<SelectorMenu>().is_some() {
            return;
        }

        ctx.release_all_pointers();
        let subwindow_type = SubwindowType::Selector {
            options: self.options.clone(),
            selected_option: self.selected_option,
        };

        let mut menu = SelectorMenu::new(ctx.widget_id());
        for (i, option) in self.options.iter().enumerate() {
            let selected = i == self.selected_option;
            let mut item =
                NewWidget::new(SelectorItem::new(option.clone()).with_selected(selected))
                    .with_props(AccessibleLabel::new(option.as_str()));
            if selected {
                item = item.with_auto_focus(true);
            }
            menu = menu.with(item);
        }

        let subwindow_widget = NewWidget::new(menu);
        self.open_menu_id = Some(subwindow_widget.id());

        // TODO: We should ideally create a subwindow with the same transform as this widget.
        let border_box = ctx.border_box();
        ctx.create_attached_subwindow(
            subwindow_type,
            subwindow_widget,
            ctx.to_window(border_box.origin()) + Vec2::new(0., border_box.size().height),
        );
        ctx.request_accessibility_update();
    }

    fn close_selector_subwindow(&mut self, ctx: &mut EventCtx<'_>) -> bool {
        let Some(menu) = ctx.get_attached_subwindow::<SelectorMenu>() else {
            return false;
        };
        ctx.remove_subwindow(menu);
        self.open_menu_id = None;
        ctx.request_accessibility_update();
        true
    }

    fn toggle_selector_subwindow(&mut self, ctx: &mut EventCtx<'_>) {
        if !self.close_selector_subwindow(ctx) {
            self.open_selector_subwindow(ctx);
        }
    }
}

// --- MARK: IMPL WIDGET
impl Widget for Selector {
    type Action = SelectionChanged;

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        match event {
            PointerEvent::Down(..)
                if self.open_menu_id.is_none()
                    && ctx.get_attached_subwindow::<SelectorMenu>().is_none() =>
            {
                ctx.capture_pointer();
            }
            PointerEvent::Up(..) if ctx.is_pointer_capture_target() && ctx.is_pointer_hovered() => {
                self.open_selector_subwindow(ctx);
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
                    self.toggle_selector_subwindow(ctx);
                    ctx.set_handled();
                }
            }
            TextEvent::Keyboard(event)
                if event.state.is_down()
                    && matches!(
                        event.key,
                        Key::Named(NamedKey::ArrowDown | NamedKey::ArrowUp)
                    ) =>
            {
                if std::mem::take(&mut self.key_armed) {
                    ctx.set_active(false);
                }
                self.open_selector_subwindow(ctx);
                ctx.set_handled();
            }
            TextEvent::WindowFocusChange(false) if std::mem::take(&mut self.key_armed) => {
                ctx.set_active(false);
            }
            // TODO - Handle text selection
            // (e.g. if options are A, B and C, typing "C" should set selected_option to 2)
            // https://devblogs.microsoft.com/oldnewthing/20240408-00/?p=109627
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
                if self.close_selector_subwindow(ctx) {
                    ctx.request_focus();
                } else {
                    self.open_selector_subwindow(ctx);
                }
                ctx.set_handled();
            }
            accesskit::Action::SetValue => {
                if let Some(accesskit::ActionData::Value(value)) = &event.data
                    && let Some(index) = self.options.iter().position(|option| option == &**value)
                {
                    if self.close_selector_subwindow(ctx) {
                        ctx.request_focus();
                    }
                    let selected_content = self.options[index].clone();
                    ctx.submit_action::<SelectionChanged>(SelectionChanged {
                        selected_content,
                        index,
                    });
                    ctx.mutate_self_later(move |mut selector| {
                        let mut selector = selector.downcast::<Self>();
                        Self::select_option(&mut selector, index);
                    });
                    ctx.set_handled();
                }
            }
            _ => {}
        }
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        match event {
            Update::WidgetAdded => {
                let option = self.options[self.selected_option].clone();
                ctx.mutate_self_later(move |mut selector| {
                    let mut selector = selector.downcast::<Self>();
                    let mut label = Self::child_mut(&mut selector);
                    Label::set_text(&mut label, option);
                });
            }
            Update::FocusChanged(focused) => {
                if !focused && std::mem::take(&mut self.key_armed) {
                    ctx.set_active(false);
                }
                ctx.request_pre_paint();
                ctx.request_paint_only();
            }
            Update::DisabledChanged(disabled) => {
                if *disabled {
                    if std::mem::take(&mut self.key_armed) {
                        ctx.set_active(false);
                    }
                    if let Some(menu) = ctx.get_attached_subwindow::<SelectorMenu>() {
                        ctx.remove_subwindow(menu);
                        self.open_menu_id = None;
                        ctx.request_accessibility_update();
                    }
                }
                ctx.request_pre_paint();
                ctx.request_paint_only();
            }
            Update::StashedChanged(true) => {
                if std::mem::take(&mut self.key_armed) {
                    ctx.set_active(false);
                }
                if let Some(menu) = ctx.get_attached_subwindow::<SelectorMenu>() {
                    ctx.remove_subwindow(menu);
                    self.open_menu_id = None;
                    ctx.request_accessibility_update();
                }
            }
            Update::HoveredChanged(_) | Update::ActiveChanged(_) => {
                ctx.request_pre_paint();
                ctx.request_paint_only();
            }
            _ => {}
        }
    }

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        ctx.register_child(&mut self.child);
    }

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
        // We also set a minimum width.
        match axis {
            Axis::Horizontal => length.max(theme::SELECTOR_MIN_WIDTH.px()),
            Axis::Vertical => length.max(theme::BORDERED_WIDGET_HEIGHT.px()),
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
        Role::ComboBox
    }

    fn accessibility(
        &mut self,
        ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        let is_open = ctx.get_attached_subwindow::<SelectorMenu>().is_some();
        node.add_action(accesskit::Action::Click);
        node.add_action(accesskit::Action::SetValue);
        node.set_has_popup(accesskit::HasPopup::Listbox);
        node.set_expanded(is_open);
        if is_open && let Some(menu_id) = self.open_menu_id {
            node.set_controls(vec![menu_id.into()]);
        }
        node.set_value(self.options[self.selected_option].as_str());
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::from_slice(&[self.child.id()])
    }

    fn accepts_focus(&self) -> bool {
        // Selectors can be tab-focused...
        true
    }

    fn accepts_text_input(&self) -> bool {
        // But they still aren't text areas.
        false
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("Selector", id = id.trace())
    }
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use accesskit::{Action, ActionData, ActionRequest, HasPopup, NodeId, Role, TreeId};

    use super::*;
    use crate::app::FocusOutcome;
    use crate::core::{FocusDirection, Handled, PointerButton, WidgetTag};
    use crate::testing::TestHarness;
    use crate::theme::test_property_set;
    use crate::widgets::{Button, ButtonPress, Flex};

    fn options() -> Vec<String> {
        vec!["Alpha".into(), "Beta".into(), "Gamma".into()]
    }

    fn open_menu_ids<W: Widget>(harness: &mut TestHarness<W>) -> (WidgetId, Vec<WidgetId>) {
        let menu = harness.render_root().get_subwindow_root(1);
        let item_ids = menu
            .children()
            .into_iter()
            .map(|child| child.id())
            .collect();
        (menu.id(), item_ids)
    }

    fn selector_label<W: Widget>(harness: &mut TestHarness<W>, tag: WidgetTag<Selector>) -> String {
        harness.edit_widget(tag, |mut selector| {
            let label = Selector::child_mut(&mut selector);
            label.widget.text().to_string()
        })
    }

    fn selector_is_open<W: Widget>(harness: &TestHarness<W>, tag: WidgetTag<Selector>) -> bool {
        harness
            .get_widget(tag)
            .ctx()
            .get_attached_subwindow::<SelectorMenu>()
            .is_some()
    }

    fn press_and_release<W: Widget>(harness: &mut TestHarness<W>, key: Key) {
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(key.clone())),
            Handled::Yes
        );
        assert_eq!(
            harness.process_text_event(TextEvent::key_up(key)),
            Handled::Yes
        );
    }

    #[test]
    fn with_selected_option() {
        let options = vec!["Blue and black".into(), "White and gold".into()];
        let selector = Selector::new(options).with_selected_option(1);
        let mut harness = TestHarness::create_with_size(
            test_property_set(),
            selector.prepare(),
            (200_u32, 60_u32),
        );

        harness.edit_root_widget(|mut selector| {
            let label = Selector::child_mut(&mut selector);
            assert_eq!(&**label.widget.text(), "White and gold");
        });
    }

    #[test]
    fn open_with_space_enter_and_arrows_without_double_toggle() {
        let space = Key::Character(" ".into());
        let enter = Key::Named(NamedKey::Enter);

        // Space and Enter require press+release and focus the selected item without double-toggling.
        for key in [space, enter] {
            let selector_tag = WidgetTag::unique();
            let selector = Selector::new(options())
                .with_selected_option(1)
                .prepare()
                .with_tag(selector_tag);
            let mut harness =
                TestHarness::create_with_size(test_property_set(), selector, (240, 200));
            let selector_id = harness.get_widget(selector_tag).id();
            harness.focus_on(selector_tag);

            // Stray key-up does nothing.
            assert_eq!(
                harness.process_text_event(TextEvent::key_up(key.clone())),
                Handled::No
            );
            assert!(!selector_is_open(&harness, selector_tag));

            // Key-down arms without opening yet.
            assert_eq!(
                harness.process_text_event(TextEvent::key_down(key.clone())),
                Handled::Yes
            );
            assert!(!selector_is_open(&harness, selector_tag));
            assert!(harness.get_widget(selector_tag).ctx().is_active());

            // Armed key-up opens menu and moves focus to the currently selected item (index 1).
            assert_eq!(
                harness.process_text_event(TextEvent::key_up(key.clone())),
                Handled::Yes
            );
            assert!(selector_is_open(&harness, selector_tag));
            assert!(!harness.get_widget(selector_tag).ctx().is_active());

            let (menu_id, item_ids) = open_menu_ids(&mut harness);
            assert!(harness.try_get_widget_with_id(menu_id).is_some());
            assert_eq!(harness.focused_widget_id(), Some(item_ids[1]));

            // Another key-up must not activate the newly focused item or close the menu.
            assert_eq!(
                harness.process_text_event(TextEvent::key_up(key)),
                Handled::No
            );
            assert!(selector_is_open(&harness, selector_tag));
            assert_eq!(harness.focused_widget_id(), Some(item_ids[1]));
            assert_eq!(harness.pop_action::<SelectionChanged>(), None);
            assert_eq!(selector_id, harness.get_widget(selector_tag).id());
        }

        // ArrowDown and ArrowUp open on key-down and focus the currently selected item.
        for key in [
            Key::Named(NamedKey::ArrowDown),
            Key::Named(NamedKey::ArrowUp),
        ] {
            let selector_tag = WidgetTag::unique();
            let selector = Selector::new(options())
                .with_selected_option(2)
                .prepare()
                .with_tag(selector_tag);
            let mut harness =
                TestHarness::create_with_size(test_property_set(), selector, (240, 200));
            harness.focus_on(selector_tag);

            assert_eq!(
                harness.process_text_event(TextEvent::key_down(key.clone())),
                Handled::Yes
            );
            assert!(selector_is_open(&harness, selector_tag));
            let (_, item_ids) = open_menu_ids(&mut harness);
            assert_eq!(harness.focused_widget_id(), Some(item_ids[2]));

            // Releasing the opening arrow key does not move focus or close the menu.
            assert_eq!(
                harness.process_text_event(TextEvent::key_up(key)),
                Handled::No
            );
            assert!(selector_is_open(&harness, selector_tag));
            assert_eq!(harness.focused_widget_id(), Some(item_ids[2]));
        }
    }

    #[test]
    fn menu_keyboard_navigation_and_clamping() {
        let selector_tag = WidgetTag::unique();
        let selector = Selector::new(options()).prepare().with_tag(selector_tag);
        let mut harness = TestHarness::create_with_size(test_property_set(), selector, (240, 200));
        harness.focus_on(selector_tag);

        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown))),
            Handled::Yes
        );
        let (_, item_ids) = open_menu_ids(&mut harness);
        assert_eq!(harness.focused_widget_id(), Some(item_ids[0]));

        // ArrowDown steps forward and clamps at the last item while staying handled.
        for expected in [item_ids[1], item_ids[2], item_ids[2]] {
            assert_eq!(
                harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown))),
                Handled::Yes
            );
            assert_eq!(harness.focused_widget_id(), Some(expected));
        }

        // ArrowUp steps backward and clamps at the first item while staying handled.
        for expected in [item_ids[1], item_ids[0], item_ids[0]] {
            assert_eq!(
                harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowUp))),
                Handled::Yes
            );
            assert_eq!(harness.focused_widget_id(), Some(expected));
        }

        // End and Home jump to the last and first items.
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::End))),
            Handled::Yes
        );
        assert_eq!(harness.focused_widget_id(), Some(item_ids[2]));

        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Home))),
            Handled::Yes
        );
        assert_eq!(harness.focused_widget_id(), Some(item_ids[0]));

        // Unrelated keys remain unhandled.
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Character("z".into()))),
            Handled::No
        );
    }

    #[test]
    fn select_option_with_enter_and_space() {
        let selector_tag = WidgetTag::unique();
        let selector = Selector::new(options()).prepare().with_tag(selector_tag);
        let mut harness = TestHarness::create_with_size(test_property_set(), selector, (240, 200));
        let selector_id = harness.get_widget(selector_tag).id();
        harness.focus_on(selector_tag);

        // Open, navigate to Beta (index 1), confirm with Enter.
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown))),
            Handled::Yes
        );
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown))),
            Handled::Yes
        );
        let (menu_id, item_ids) = open_menu_ids(&mut harness);
        assert_eq!(harness.focused_widget_id(), Some(item_ids[1]));

        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Enter))),
            Handled::Yes
        );
        assert!(harness.get_widget_with_id(item_ids[1]).ctx().is_active());
        assert_eq!(
            harness.process_text_event(TextEvent::key_up(Key::Named(NamedKey::Enter))),
            Handled::Yes
        );

        assert_eq!(
            harness.pop_action::<SelectionChanged>(),
            Some((
                SelectionChanged {
                    selected_content: "Beta".into(),
                    index: 1,
                },
                selector_id,
            ))
        );
        assert_eq!(selector_label(&mut harness, selector_tag), "Beta");
        assert!(!selector_is_open(&harness, selector_tag));
        assert!(harness.try_get_widget_with_id(menu_id).is_none());
        assert_eq!(harness.focused_widget_id(), Some(selector_id));

        // Stray Enter key-up on Selector must not reopen the menu.
        assert_eq!(
            harness.process_text_event(TextEvent::key_up(Key::Named(NamedKey::Enter))),
            Handled::No
        );
        assert!(!selector_is_open(&harness, selector_tag));

        // Reopen, hold Enter on Beta, move to Gamma with ArrowDown, then release Enter:
        // moving focus disarms the held key so Gamma is not accidentally confirmed.
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown))),
            Handled::Yes
        );
        let (_, item_ids) = open_menu_ids(&mut harness);
        assert_eq!(harness.focused_widget_id(), Some(item_ids[1]));
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Enter))),
            Handled::Yes
        );
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown))),
            Handled::Yes
        );
        assert_eq!(harness.focused_widget_id(), Some(item_ids[2]));
        assert_eq!(
            harness.process_text_event(TextEvent::key_up(Key::Named(NamedKey::Enter))),
            Handled::No
        );
        assert!(selector_is_open(&harness, selector_tag));
        assert_eq!(harness.pop_action::<SelectionChanged>(), None);

        // Confirm Gamma with Space.
        press_and_release(&mut harness, Key::Character(" ".into()));
        assert_eq!(
            harness.pop_action::<SelectionChanged>(),
            Some((
                SelectionChanged {
                    selected_content: "Gamma".into(),
                    index: 2,
                },
                selector_id,
            ))
        );
        assert_eq!(selector_label(&mut harness, selector_tag), "Gamma");
        assert!(!selector_is_open(&harness, selector_tag));
        assert_eq!(harness.focused_widget_id(), Some(selector_id));

        // Stray Space key-up on Selector must not reopen the menu.
        assert_eq!(
            harness.process_text_event(TextEvent::key_up(Key::Character(" ".into()))),
            Handled::No
        );
        assert!(!selector_is_open(&harness, selector_tag));
    }

    #[test]
    fn escape_cancels_and_restores_focus() {
        let selector_tag = WidgetTag::unique();
        let selector = Selector::new(options()).prepare().with_tag(selector_tag);
        let mut harness = TestHarness::create_with_size(test_property_set(), selector, (240, 200));
        let selector_id = harness.get_widget(selector_tag).id();
        harness.focus_on(selector_tag);

        press_and_release(&mut harness, Key::Named(NamedKey::Enter));
        let (menu_id, _) = open_menu_ids(&mut harness);
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::End))),
            Handled::Yes
        );

        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Escape))),
            Handled::Yes
        );
        assert!(!selector_is_open(&harness, selector_tag));
        assert!(harness.try_get_widget_with_id(menu_id).is_none());
        assert_eq!(harness.focused_widget_id(), Some(selector_id));
        assert_eq!(harness.pop_action::<SelectionChanged>(), None);
        assert_eq!(selector_label(&mut harness, selector_tag), "Alpha");
    }

    #[test]
    fn focus_leaving_closes_menu() {
        let before_tag = WidgetTag::unique();
        let selector_tag = WidgetTag::unique();
        let after_tag = WidgetTag::unique();
        let root = Flex::column()
            .with_fixed(Button::with_text("Before").prepare().with_tag(before_tag))
            .with_fixed(Selector::new(options()).prepare().with_tag(selector_tag))
            .with_fixed(Button::with_text("After").prepare().with_tag(after_tag))
            .prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (240, 240));
        let before_id = harness.get_widget(before_tag).id();
        let selector_id = harness.get_widget(selector_tag).id();
        let after_id = harness.get_widget(after_tag).id();

        // Tab closes menu and moves focus to After without selecting.
        harness.focus_on(selector_tag);
        press_and_release(&mut harness, Key::Named(NamedKey::Enter));
        let (menu_id, _) = open_menu_ids(&mut harness);
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown)));
        harness.press_tab_key(false);
        assert!(!selector_is_open(&harness, selector_tag));
        assert!(harness.try_get_widget_with_id(menu_id).is_none());
        assert_eq!(harness.focused_widget_id(), Some(after_id));
        assert_eq!(harness.pop_action::<SelectionChanged>(), None);
        assert_eq!(selector_label(&mut harness, selector_tag), "Alpha");

        // Shift+Tab closes menu and moves focus to Before.
        harness.focus_on(selector_tag);
        press_and_release(&mut harness, Key::Named(NamedKey::Enter));
        let (menu_id, _) = open_menu_ids(&mut harness);
        harness.press_tab_key(true);
        assert!(!selector_is_open(&harness, selector_tag));
        assert!(harness.try_get_widget_with_id(menu_id).is_none());
        assert_eq!(harness.focused_widget_id(), Some(before_id));

        // Programmatic focus on another widget closes menu without stealing focus back.
        harness.focus_on(selector_tag);
        press_and_release(&mut harness, Key::Named(NamedKey::Enter));
        let (menu_id, _) = open_menu_ids(&mut harness);
        harness.focus_on(before_tag);
        assert!(!selector_is_open(&harness, selector_tag));
        assert!(harness.try_get_widget_with_id(menu_id).is_none());
        assert_eq!(harness.focused_widget_id(), Some(before_id));

        // Clearing focus closes menu.
        harness.focus_on(selector_tag);
        press_and_release(&mut harness, Key::Named(NamedKey::Enter));
        let (menu_id, _) = open_menu_ids(&mut harness);
        harness.clear_focus();
        assert!(!selector_is_open(&harness, selector_tag));
        assert!(harness.try_get_widget_with_id(menu_id).is_none());
        assert_eq!(harness.focused_widget_id(), None);

        // Window blur closes an armed menu even when it also cancels a pointer.
        harness.focus_on(selector_tag);
        press_and_release(&mut harness, Key::Named(NamedKey::Enter));
        let (menu_id, item_ids) = open_menu_ids(&mut harness);
        let pos = harness
            .get_widget_with_id(item_ids[0])
            .ctx()
            .bounding_box()
            .center();
        harness.mouse_move(pos);
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Enter)));
        harness.process_text_event(TextEvent::WindowFocusChange(false));
        assert!(!selector_is_open(&harness, selector_tag));
        assert!(harness.try_get_widget_with_id(menu_id).is_none());
        assert_eq!(harness.focused_widget_id(), Some(selector_id));
        harness.process_text_event(TextEvent::WindowFocusChange(true));
        assert_eq!(
            harness.process_text_event(TextEvent::key_up(Key::Named(NamedKey::Enter))),
            Handled::No
        );
        assert_eq!(harness.pop_action::<SelectionChanged>(), None);
    }

    #[test]
    fn tab_in_single_selector_and_focus_scope() {
        // Standalone Selector: Tab closes menu and returns focus to the only focusable widget.
        let selector_tag = WidgetTag::unique();
        let mut harness = TestHarness::create_with_size(
            test_property_set(),
            Selector::new(options()).prepare().with_tag(selector_tag),
            (240, 200),
        );
        let selector_id = harness.get_widget(selector_tag).id();
        harness.focus_on(selector_tag);
        press_and_release(&mut harness, Key::Named(NamedKey::Enter));
        let (menu_id, _) = open_menu_ids(&mut harness);
        harness.press_tab_key(false);
        assert!(!selector_is_open(&harness, selector_tag));
        assert!(harness.try_get_widget_with_id(menu_id).is_none());
        assert_eq!(harness.focused_widget_id(), Some(selector_id));

        // Selector inside a focus scope: Tab wraps within the scope and does not bounce into
        // the closing menu.
        let outside_tag = WidgetTag::unique();
        let dlg_before_tag = WidgetTag::unique();
        let dlg_selector_tag = WidgetTag::unique();
        let dialog = Flex::column()
            .with_fixed(
                Button::with_text("Dialog Before")
                    .prepare()
                    .with_tag(dlg_before_tag),
            )
            .with_fixed(
                Selector::new(options())
                    .prepare()
                    .with_tag(dlg_selector_tag),
            )
            .prepare()
            .with_focus_scope(true);
        let root = Flex::column()
            .with_fixed(Button::with_text("Outside").prepare().with_tag(outside_tag))
            .with_fixed(dialog)
            .prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (240, 240));
        let dlg_before_id = harness.get_widget(dlg_before_tag).id();
        harness.focus_on(dlg_selector_tag);
        press_and_release(&mut harness, Key::Named(NamedKey::Enter));
        harness.press_tab_key(false);
        assert!(!selector_is_open(&harness, dlg_selector_tag));
        assert_eq!(harness.focused_widget_id(), Some(dlg_before_id));
    }

    #[test]
    fn closed_selector_does_not_trap_focus_toward() {
        let above_tag = WidgetTag::unique();
        let selector_tag = WidgetTag::unique();
        let below_tag = WidgetTag::unique();
        let root = Flex::column()
            .with_fixed(Button::with_text("Above").prepare().with_tag(above_tag))
            .with_fixed(Selector::new(options()).prepare().with_tag(selector_tag))
            .with_fixed(Button::with_text("Below").prepare().with_tag(below_tag))
            .prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (240, 240));
        let above_id = harness.get_widget(above_tag).id();
        let below_id = harness.get_widget(below_tag).id();

        // Closed Selector lets spatial focus move past it.
        harness.focus_on(selector_tag);
        assert_eq!(
            harness.focus_toward(FocusDirection::Down),
            FocusOutcome::Moved(below_id)
        );
        assert!(!selector_is_open(&harness, selector_tag));

        harness.focus_on(selector_tag);
        assert_eq!(
            harness.focus_toward(FocusDirection::Up),
            FocusOutcome::Moved(above_id)
        );
        assert!(!selector_is_open(&harness, selector_tag));

        // Open SelectorMenu keeps spatial focus within the menu subwindow.
        harness.focus_on(selector_tag);
        press_and_release(&mut harness, Key::Named(NamedKey::Enter));
        let (_, item_ids) = open_menu_ids(&mut harness);
        assert_eq!(harness.focused_widget_id(), Some(item_ids[0]));
        assert_eq!(
            harness.focus_toward(FocusDirection::Down),
            FocusOutcome::Moved(item_ids[1])
        );
        assert!(selector_is_open(&harness, selector_tag));
    }

    #[test]
    fn accessibility_combobox_listbox_and_actions() {
        let selector_tag = WidgetTag::unique();
        let selector = Selector::new(options()).prepare().with_tag(selector_tag);
        let mut harness = TestHarness::create_with_size(test_property_set(), selector, (240, 200));
        let selector_id = harness.get_widget(selector_tag).id();
        let _ = harness.render();

        // Closed ComboBox metadata.
        {
            let node = harness.access_node(selector_tag).unwrap();
            assert_eq!(node.role(), Role::ComboBox);
            assert_eq!(node.data().is_expanded(), Some(false));
            assert_eq!(node.data().has_popup(), Some(HasPopup::Listbox));
            assert!(node.data().controls().is_empty());
            assert_eq!(node.data().value(), Some("Alpha"));
            assert!(node.data().supports_action(Action::Click));
            assert!(node.data().supports_action(Action::SetValue));
        }

        // Open via AccessKit Click on Selector.
        harness.process_access_event(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: selector_id.into(),
            data: None,
        });
        assert!(selector_is_open(&harness, selector_tag));
        let (menu_id, item_ids) = open_menu_ids(&mut harness);
        assert_eq!(harness.focused_widget_id(), Some(item_ids[0]));
        let _ = harness.render();

        // Open ComboBox, ListBox, and ListBoxOption metadata.
        {
            let selector_node = harness.access_node(selector_tag).unwrap();
            assert_eq!(selector_node.data().is_expanded(), Some(true));
            assert_eq!(selector_node.data().controls(), &[NodeId::from(menu_id)]);

            let state = harness.access_tree().state();
            let menu_node = state
                .node_by_tree_local_id(menu_id.into(), TreeId::ROOT)
                .unwrap();
            assert_eq!(menu_node.role(), Role::ListBox);
            assert_eq!(menu_node.data().size_of_set(), Some(3));

            let labels = options();
            for (i, item_id) in item_ids.iter().copied().enumerate() {
                let item_node = state
                    .node_by_tree_local_id(item_id.into(), TreeId::ROOT)
                    .unwrap();
                assert_eq!(item_node.role(), Role::ListBoxOption);
                assert_eq!(item_node.label().as_deref(), Some(labels[i].as_str()));
                assert_eq!(item_node.data().is_selected(), Some(i == 0));
                assert!(item_node.data().supports_action(Action::Click));
                assert!(item_node.data().supports_action(Action::Focus));
            }
        }

        // Choose Gamma (index 2) via AccessKit Click on its SelectorItem.
        harness.process_access_event(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: item_ids[2].into(),
            data: None,
        });
        assert_eq!(
            harness.pop_action::<SelectionChanged>(),
            Some((
                SelectionChanged {
                    selected_content: "Gamma".into(),
                    index: 2,
                },
                selector_id,
            ))
        );
        assert!(!selector_is_open(&harness, selector_tag));
        assert_eq!(harness.focused_widget_id(), Some(selector_id));
        let _ = harness.render();
        {
            let node = harness.access_node(selector_tag).unwrap();
            assert_eq!(node.data().is_expanded(), Some(false));
            assert!(node.data().controls().is_empty());
            assert_eq!(node.data().value(), Some("Gamma"));
        }

        // SetValue directly on closed Selector selects Beta.
        harness.process_access_event(ActionRequest {
            action: Action::SetValue,
            target_tree: TreeId::ROOT,
            target_node: selector_id.into(),
            data: Some(ActionData::Value("Beta".into())),
        });
        assert_eq!(
            harness.pop_action::<SelectionChanged>(),
            Some((
                SelectionChanged {
                    selected_content: "Beta".into(),
                    index: 1,
                },
                selector_id,
            ))
        );
        assert_eq!(selector_label(&mut harness, selector_tag), "Beta");
        let _ = harness.render();
        assert_eq!(
            harness.access_node(selector_tag).unwrap().data().value(),
            Some("Beta")
        );

        // Open and collapse via AccessKit Click on Selector restores focus to Selector.
        harness.process_access_event(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: selector_id.into(),
            data: None,
        });
        assert!(selector_is_open(&harness, selector_tag));
        harness.process_access_event(ActionRequest {
            action: Action::Click,
            target_tree: TreeId::ROOT,
            target_node: selector_id.into(),
            data: None,
        });
        assert!(!selector_is_open(&harness, selector_tag));
        assert_eq!(harness.focused_widget_id(), Some(selector_id));
    }

    #[test]
    fn pointer_open_select_and_toggle() {
        let selector_tag = WidgetTag::unique();
        let root = Selector::new(options()).prepare().with_tag(selector_tag);
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (240, 240));
        let selector_id = harness.get_widget(selector_tag).id();

        // Click Selector to open menu, then click Beta to select it.
        harness.mouse_click_on(selector_tag, Some(PointerButton::Primary));
        assert!(selector_is_open(&harness, selector_tag));
        let (_, item_ids) = open_menu_ids(&mut harness);
        let beta_center = {
            let item = harness.get_widget_with_id(item_ids[1]);
            item.ctx().window_transform() * item.ctx().border_box().center()
        };
        harness.mouse_move(beta_center);
        harness.mouse_button_press(Some(PointerButton::Primary));
        harness.mouse_button_release(Some(PointerButton::Primary));

        assert_eq!(
            harness.pop_action::<SelectionChanged>(),
            Some((
                SelectionChanged {
                    selected_content: "Beta".into(),
                    index: 1,
                },
                selector_id,
            ))
        );
        assert_eq!(selector_label(&mut harness, selector_tag), "Beta");
        assert!(!selector_is_open(&harness, selector_tag));
        assert_eq!(harness.focused_widget_id(), Some(selector_id));

        // Clicking Selector while open closes it instead of reopening.
        harness.mouse_click_on(selector_tag, Some(PointerButton::Primary));
        assert!(selector_is_open(&harness, selector_tag));
        harness.mouse_click_on(selector_tag, Some(PointerButton::Primary));
        assert!(!selector_is_open(&harness, selector_tag));
    }

    #[test]
    fn pointer_outside_click_transfers_focus() {
        let selector_tag = WidgetTag::unique();
        let other_tag = WidgetTag::unique();
        let root = Flex::row()
            .with_fixed(Selector::new(options()).prepare().with_tag(selector_tag))
            .with_fixed(Button::with_text("Other").prepare().with_tag(other_tag))
            .prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (320, 200));
        let other_id = harness.get_widget(other_tag).id();

        harness.mouse_click_on(selector_tag, Some(PointerButton::Primary));
        assert!(selector_is_open(&harness, selector_tag));

        harness.mouse_click_on(other_tag, Some(PointerButton::Primary));
        assert!(!selector_is_open(&harness, selector_tag));
        assert_eq!(harness.focused_widget_id(), Some(other_id));
        assert_eq!(
            harness.pop_action::<ButtonPress>(),
            Some((
                ButtonPress {
                    button: Some(PointerButton::Primary),
                },
                other_id,
            ))
        );
        assert_eq!(harness.pop_action::<SelectionChanged>(), None);
    }

    #[test]
    fn disable_and_set_options_close_open_menu() {
        let selector_tag = WidgetTag::unique();
        let selector = Selector::new(options()).prepare().with_tag(selector_tag);
        let mut harness = TestHarness::create_with_size(test_property_set(), selector, (240, 200));
        harness.focus_on(selector_tag);

        press_and_release(&mut harness, Key::Named(NamedKey::Enter));
        assert!(selector_is_open(&harness, selector_tag));
        let (menu_id, _) = open_menu_ids(&mut harness);
        harness.set_disabled(selector_tag, true);
        assert!(!selector_is_open(&harness, selector_tag));
        assert!(harness.try_get_widget_with_id(menu_id).is_none());

        harness.set_disabled(selector_tag, false);
        harness.focus_on(selector_tag);
        press_and_release(&mut harness, Key::Named(NamedKey::Enter));
        assert!(selector_is_open(&harness, selector_tag));
        let (menu_id, _) = open_menu_ids(&mut harness);
        harness.edit_widget(selector_tag, |mut selector| {
            Selector::set_options(&mut selector, vec!["One".into(), "Two".into()]);
        });
        assert!(!selector_is_open(&harness, selector_tag));
        assert!(harness.try_get_widget_with_id(menu_id).is_none());
        assert_eq!(selector_label(&mut harness, selector_tag), "One");
    }
}
