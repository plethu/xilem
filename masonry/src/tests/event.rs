// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::assert_matches;

use accesskit::{ActionRequest, TreeId};

use crate::core::keyboard::{Key, KeyState, NamedKey};
use crate::core::pointer::{PointerButton, PointerEvent, PointerInfo, PointerType};
use crate::core::{
    AccessEvent, KeyboardEvent, PointerButtonEvent, PointerId, PointerState, PointerUpdate,
    TextEvent, Update, Widget, WidgetId, WidgetTag,
};
use crate::dpi::PhysicalPosition;
use crate::kurbo::Point;
use crate::layout::AsUnit;
use crate::testing::{
    ModularWidget, Record, TestHarness, TestWidgetExt, assert_any, assert_debug_panics, assert_none,
};
use crate::theme::test_property_set;
use crate::widgets::{Button, ButtonPress, Flex, SizedBox, TextArea};

mod touch;

// POINTER EVENTS

fn create_capture_target() -> ModularWidget<()> {
    ModularWidget::new(())
        .pointer_event_fn(|_, ctx, _, event| {
            if matches!(event, PointerEvent::Down { .. }) {
                ctx.capture_pointer();
            }
        })
        .measure_fn(|_, _, _, _, _, _| 10.px())
}

#[test]
fn pointer_event() {
    let button_tag = WidgetTag::named("button");

    let button = Button::with_text("button")
        .record()
        .prepare()
        .with_tag(button_tag);

    let mut harness = TestHarness::create(test_property_set(), button);

    harness.flush_records_of(button_tag);
    harness.mouse_move_to(button_tag);

    let records = harness.take_records_of(button_tag);
    assert_any(records, |r| {
        matches!(r, Record::PointerEvent(PointerEvent::Move(_)))
    });
}

#[test]
fn pointer_event_bubbling() {
    let button_tag = WidgetTag::named("button");
    let parent_tag = WidgetTag::named("parent");
    let grandparent_tag = WidgetTag::named("grandparent");

    let button = Button::with_text("button")
        .record()
        .prepare()
        .with_tag(button_tag);
    let parent = ModularWidget::new_parent(button)
        .record()
        .prepare()
        .with_tag(parent_tag);
    let grandparent = ModularWidget::new_parent(parent)
        .record()
        .prepare()
        .with_tag(grandparent_tag);

    let mut harness = TestHarness::create(test_property_set(), grandparent);

    harness.flush_records_of(button_tag);
    harness.mouse_click_on(button_tag, None);

    fn is_pointer_down(record: Record) -> bool {
        matches!(record, Record::PointerEvent(PointerEvent::Down { .. }))
    }

    assert_any(harness.take_records_of(button_tag), is_pointer_down);
    assert_any(harness.take_records_of(parent_tag), is_pointer_down);
    assert_any(harness.take_records_of(grandparent_tag), is_pointer_down);
}

#[test]
fn add_child_on_pointer_event() {
    let parent_tag = WidgetTag::named("parent");

    let parent = ModularWidget::new_multi_parent(vec![SizedBox::empty().prepare()])
        .pointer_event_fn(|children, ctx, _, event| {
            if matches!(event, PointerEvent::Down { .. }) {
                children.push(SizedBox::empty().prepare().to_pod());
                ctx.children_changed();
            }
        });
    let parent = parent.prepare().with_tag(parent_tag);

    let mut harness = TestHarness::create(test_property_set(), parent);

    assert_eq!(harness.get_widget(parent_tag).children().len(), 1);
    harness.mouse_click_on(parent_tag, None);
    assert_eq!(harness.get_widget(parent_tag).children().len(), 2);
}

#[test]
fn pointer_capture_and_cancel() {
    let target_tag = WidgetTag::named("target");

    let target = create_capture_target();
    let target = target.prepare().with_tag(target_tag);

    let mut harness = TestHarness::create(test_property_set(), target);

    let target_id = harness.get_widget(target_tag).id();

    harness.mouse_move_to(target_tag);
    harness.mouse_button_press(None);
    assert_eq!(harness.pointer_capture_target_id(), Some(target_id));

    harness.process_pointer_event(PointerEvent::Cancel(PointerInfo {
        pointer_id: None,
        persistent_device_id: None,
        pointer_type: PointerType::default(),
    }));
    assert_eq!(harness.pointer_capture_target_id(), None);
}

#[test]
fn synthetic_cancel() {
    let target_tag = WidgetTag::named("target");

    let target = create_capture_target();
    let target = target.record().prepare().with_tag(target_tag);

    let mut harness = TestHarness::create(test_property_set(), target);

    let target_id = harness.get_widget(target_tag).id();

    harness.mouse_move_to(target_tag);
    harness.mouse_button_press(None);
    assert_eq!(harness.pointer_capture_target_id(), Some(target_id));

    // When we disable a widget with pointer capture, it gets a
    // synthetic PointerCancel event.
    harness.set_disabled(target_tag, true);

    let records = harness.take_records_of(target_tag);
    assert_any(records, |r| {
        matches!(r, Record::PointerEvent(PointerEvent::Cancel(_)))
    });
}

#[test]
fn pointer_capture_suppresses_neighbors() {
    let target_tag = WidgetTag::named("target");
    let other_tag = WidgetTag::named("other");

    let target = create_capture_target();
    let target = target.prepare().with_tag(target_tag);

    let other = Button::with_text("Hello");
    let other = other.record().prepare().with_tag(other_tag);

    let parent = Flex::column()
        .with_fixed(target)
        .with_fixed(other)
        .prepare();

    let mut harness = TestHarness::create(test_property_set(), parent);
    harness.flush_records_of(other_tag);

    let target_id = harness.get_widget(target_tag).id();

    harness.mouse_move_to(target_tag);
    harness.mouse_button_press(None);

    assert_eq!(harness.pointer_capture_target_id(), Some(target_id));

    // As long as 'target' is captured, 'other' doesn't get pointer events, even when the cursor is on it.
    harness.mouse_move_to(other_tag);
    assert_matches!(harness.take_records_of(other_tag)[..], []);

    // 'other' is not considered hovered either.
    assert!(!harness.get_widget(other_tag).ctx().is_hovered());

    // We end pointer capture.
    harness.mouse_button_release(None);
    assert_eq!(harness.pointer_capture_target_id(), None);

    // Once the capture is released, 'other' should immediately register as hovered.
    assert!(harness.get_widget(other_tag).ctx().is_hovered());
}

#[test]
fn try_capture_pointer_on_pointer_move() {
    let widget = ModularWidget::new(())
        .pointer_event_fn(|_, ctx, _, _event| {
            ctx.capture_pointer();
        })
        .prepare();

    let mut harness = TestHarness::create(test_property_set(), widget);

    assert_debug_panics!(
        harness.mouse_move((10.0, 10.0)),
        "event does not allow pointer capture"
    );
}

#[test]
fn try_capture_pointer_on_text_event() {
    let widget = ModularWidget::new(())
        .accepts_focus(true)
        .text_event_fn(|_, ctx, _, _event| {
            ctx.capture_pointer();
        })
        .prepare();

    let mut harness = TestHarness::create(test_property_set(), widget);
    harness.focus_on(harness.root_tag());

    assert_debug_panics!(
        harness.keyboard_type_chars("a"),
        "event does not allow pointer capture"
    );
}

#[test]
fn pointer_cancel_on_window_blur() {
    let target_tag = WidgetTag::named("target");

    let target = create_capture_target();
    let target = target.record().prepare().with_tag(target_tag);

    let mut harness = TestHarness::create(test_property_set(), target);

    let target_id = harness.get_widget(target_tag).id();

    harness.mouse_move_to(target_tag);
    harness.mouse_button_press(None);
    assert_eq!(harness.pointer_capture_target_id(), Some(target_id));
    harness.flush_records_of(target_tag);

    harness.process_text_event(TextEvent::WindowFocusChange(false));

    let records = harness.take_records_of(target_tag);
    assert_any(records, |r| {
        matches!(r, Record::PointerEvent(PointerEvent::Cancel(..)))
    });
}

#[test]
fn click_anchors_focus() {
    let child_3 = WidgetTag::named("child_3");
    let child_4 = WidgetTag::named("child_4");
    let other = WidgetTag::named("other");

    let parent = Flex::column()
        .with_fixed(
            SizedBox::empty()
                .size(5.px(), 5.px())
                .prepare()
                .with_tag(other),
        )
        .with_fixed(Button::with_text("").prepare())
        .with_fixed(Button::with_text("").prepare())
        .with_fixed(Button::with_text("Click me!").prepare().with_tag(child_3))
        .with_fixed(Button::with_text("").prepare().with_tag(child_4))
        .with_fixed(Button::with_text("").prepare())
        .prepare();

    let mut harness = TestHarness::create(test_property_set(), parent);

    let child_4_id = harness.get_widget(child_4).id();

    // Clicking a disabled button doesn't focus it.
    harness.set_disabled(child_3, true);
    harness.mouse_click_on(child_3, None);
    assert_eq!(harness.focused_widget_id(), None);

    // But the next tab event focuses its neighbor.
    harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Tab)));
    assert_eq!(harness.focused_widget_id(), Some(child_4_id));

    // TODO - Remove use of mouse_move_to_unchecked after
    // https://github.com/linebender/xilem/issues/1620
    // is resolved.

    // Clicking another non-focusable widget clears focus.
    harness.mouse_move_to_unchecked(other);
    harness.mouse_button_press(None);
    harness.mouse_button_release(None);
    assert_eq!(harness.focused_widget_id(), None);
}

#[track_caller]
fn make_pointer_info(pos: impl Into<Point>, id: u64) -> (PointerInfo, PointerState) {
    let pointer_id = PointerId::new(id).unwrap();
    let mut pointer_state = PointerState::default();

    let Point { x, y } = pos.into();
    let pos = PhysicalPosition { x, y };
    pointer_state.position = pos;

    let pointer_info = PointerInfo {
        pointer_id: Some(pointer_id),
        persistent_device_id: None,
        pointer_type: PointerType::Mouse,
    };

    (pointer_info, pointer_state)
}

#[track_caller]
fn pointer_move(pos: impl Into<Point>, id: u64) -> PointerEvent {
    let (pointer_info, pointer_state) = make_pointer_info(pos, id);
    PointerEvent::Move(PointerUpdate {
        pointer: pointer_info,
        current: pointer_state,
        coalesced: vec![],
        predicted: vec![],
    })
}

#[track_caller]
fn pointer_press(pos: impl Into<Point>, id: u64) -> PointerEvent {
    let (pointer_info, pointer_state) = make_pointer_info(pos, id);
    PointerEvent::Down(PointerButtonEvent {
        pointer: pointer_info,
        button: Some(PointerButton::Primary),
        state: pointer_state,
    })
}

#[track_caller]
fn pointer_release(pos: impl Into<Point>, id: u64) -> PointerEvent {
    let (pointer_info, pointer_state) = make_pointer_info(pos, id);
    PointerEvent::Up(PointerButtonEvent {
        pointer: pointer_info,
        button: Some(PointerButton::Primary),
        state: pointer_state,
    })
}

#[test]
fn multi_pointers_hover() {
    let button_1_tag = WidgetTag::named("button_1");
    let button_2_tag = WidgetTag::named("button_2");
    let flex_tag = WidgetTag::named("flex");

    let button_1 = Button::with_text("Button 1")
        .record()
        .prepare()
        .with_tag(button_1_tag);
    let button_2 = Button::with_text("Button 2")
        .record()
        .prepare()
        .with_tag(button_2_tag);

    let flex = Flex::row()
        .with_fixed(button_1)
        .with_fixed(button_2)
        .record()
        .prepare()
        .with_tag(flex_tag);
    let mut harness = TestHarness::create(test_property_set(), flex);

    let button_1_rect = harness.get_widget(button_1_tag).ctx().bounding_box();
    let button_2_rect = harness.get_widget(button_2_tag).ctx().bounding_box();

    // Move pointer 11 over button_1,
    // Verify HoverChange(true), ChildHoveredChanged(true) in flex, and hovered state
    harness.process_pointer_event(pointer_move(button_1_rect.center(), 11));

    assert_any(harness.take_records_of(button_1_tag), |r| {
        matches!(r, Record::Update(Update::HoveredChanged(true)))
    });
    assert_any(harness.take_records_of(flex_tag), |r| {
        matches!(r, Record::Update(Update::ChildHoveredChanged(true)))
    });
    assert!(harness.get_widget(button_1_tag).ctx().is_hovered());
    assert!(harness.get_widget(flex_tag).ctx().has_hovered());

    // Move pointer 22 over button_1,
    // Verify no HoverChange(true), no ChildHoveredChanged(true) in flex
    harness.process_pointer_event(pointer_move(button_1_rect.center(), 22));

    assert_none(harness.take_records_of(button_1_tag), |r| {
        matches!(r, Record::Update(Update::HoveredChanged(_)))
    });
    assert_none(harness.take_records_of(flex_tag), |r| {
        matches!(r, Record::Update(Update::ChildHoveredChanged(_)))
    });

    // Move pointer 22 over button_2,
    // Verify HoverChange(true), and hovered state on button_2
    // Verify no HoverChange(false), no ChildHoveredChanged(false) in flex, and hovered state on button_1
    harness.process_pointer_event(pointer_move(button_2_rect.center(), 22));

    assert_any(harness.take_records_of(button_2_tag), |r| {
        matches!(r, Record::Update(Update::HoveredChanged(true)))
    });
    assert_none(harness.take_records_of(button_1_tag), |r| {
        matches!(r, Record::Update(Update::HoveredChanged(false)))
    });
    assert_none(harness.take_records_of(flex_tag), |r| {
        matches!(r, Record::Update(Update::ChildHoveredChanged(false)))
    });
    assert!(harness.get_widget(button_2_tag).ctx().is_hovered());
    assert!(harness.get_widget(button_1_tag).ctx().is_hovered());
    assert!(harness.get_widget(flex_tag).ctx().has_hovered());

    // Move pointer 11 outside window,
    // Verify HoverChange(true), and hovered state on button_2
    // no ChildHoveredChanged(false) in flex
    harness.process_pointer_event(pointer_move((10_000., 10_000.), 11));

    assert_any(harness.take_records_of(button_1_tag), |r| {
        matches!(r, Record::Update(Update::HoveredChanged(false)))
    });
    assert_none(harness.take_records_of(button_2_tag), |r| {
        matches!(r, Record::Update(Update::HoveredChanged(false)))
    });
    assert_none(harness.take_records_of(flex_tag), |r| {
        matches!(r, Record::Update(Update::ChildHoveredChanged(false)))
    });
    assert!(!harness.get_widget(button_1_tag).ctx().is_hovered());
    assert!(harness.get_widget(button_2_tag).ctx().is_hovered());
    assert!(harness.get_widget(flex_tag).ctx().has_hovered());
}

#[test]
fn multi_pointers_capture() {
    let button_1_tag = WidgetTag::named("button_1");
    let button_2_tag = WidgetTag::named("button_2");
    let flex_tag = WidgetTag::named("flex");

    let button_1 = Button::with_text("Button 1")
        .record()
        .prepare()
        .with_tag(button_1_tag);
    let button_2 = Button::with_text("Button 2")
        .record()
        .prepare()
        .with_tag(button_2_tag);

    let flex = Flex::row()
        .with_fixed(button_1)
        .with_fixed(button_2)
        .record()
        .prepare()
        .with_tag(flex_tag);
    let mut harness = TestHarness::create(test_property_set(), flex);

    let button_1_rect = harness.get_widget(button_1_tag).ctx().bounding_box();
    let button_2_rect = harness.get_widget(button_2_tag).ctx().bounding_box();
    let button_1_id = harness.get_widget(button_1_tag).id();
    let button_2_id = harness.get_widget(button_2_tag).id();

    fn assert_captured_by(harness: &TestHarness<impl Widget>, pointer_id: PointerId, id: WidgetId) {
        assert_eq!(
            harness.pointer_capture_target_id_for(Some(pointer_id)),
            Some(id)
        );
    }

    // Move mouse to button 1, mouse press
    // Check mouse is captured, button 1 is active
    harness.mouse_move_to(button_1_tag);
    harness.mouse_button_press(None);

    assert_captured_by(&harness, PointerId::PRIMARY, button_1_id);
    assert!(harness.get_widget(button_1_tag).ctx().is_active());

    // Move pointer 22 to button 2, pointer press
    // Check mouse is still captured, button 1 is active, button 2 is active
    harness.process_pointer_event(pointer_move(button_2_rect.center(), 22));
    harness.process_pointer_event(pointer_press(button_2_rect.center(), 22));

    assert_captured_by(&harness, PointerId::PRIMARY, button_1_id);
    assert!(harness.get_widget(button_1_tag).ctx().is_active());
    assert!(harness.get_widget(button_2_tag).ctx().is_active());
    assert_captured_by(&harness, PointerId::new(22).unwrap(), button_2_id);

    // Release pointer 22
    // Check mouse is still captured, button 1 is active, button 2 is not active, action was emitted
    harness.process_pointer_event(pointer_release(button_2_rect.center(), 22));

    assert_captured_by(&harness, PointerId::PRIMARY, button_1_id);
    assert!(harness.get_widget(button_1_tag).ctx().is_active());
    assert!(!harness.get_widget(button_2_tag).ctx().is_active());
    assert_matches!(harness.pop_action::<ButtonPress>(), Some((_, _)));

    // Move pointer 22 to button 1, pointer release
    // Check mouse is still captured, button 1 is active, no action was emitted
    harness.process_pointer_event(pointer_move(button_1_rect.center(), 22));
    harness.process_pointer_event(pointer_release(button_1_rect.center(), 22));

    assert!(harness.get_widget(button_1_tag).ctx().is_active());
    assert_matches!(harness.pop_action::<ButtonPress>(), None);

    assert_captured_by(&harness, PointerId::PRIMARY, button_1_id);

    // Press and release pointer 22 on button 1
    // Check mouse is no longer captured, button 1 is not active, action was emitted
    // Completing an activation releases all captures held by that button.
    harness.process_pointer_event(pointer_press(button_1_rect.center(), 22));
    assert_captured_by(&harness, PointerId::PRIMARY, button_1_id);
    assert_captured_by(&harness, PointerId::new(22).unwrap(), button_1_id);
    harness.process_pointer_event(pointer_release(button_1_rect.center(), 22));

    assert_eq!(
        harness.pointer_capture_target_id_for(Some(PointerId::PRIMARY)),
        None
    );
    assert_eq!(
        harness.pointer_capture_target_id_for(PointerId::new(22)),
        None
    );
    assert!(!harness.get_widget(button_1_tag).ctx().is_active());
    assert_matches!(harness.pop_action::<ButtonPress>(), Some((_, _)));
}

// TEXT EVENTS

#[test]
fn text_event() {
    let target_tag = WidgetTag::named("target");

    let target = TextArea::new_editable("")
        .record()
        .prepare()
        .with_tag(target_tag);

    let mut harness = TestHarness::create(test_property_set(), target);
    harness.flush_records_of(target_tag);

    // The widget isn't focused, it doesn't get text events.
    harness.keyboard_type_chars("A");
    assert_matches!(harness.take_records_of(target_tag)[..], []);

    // We focus on the widget, now it gets text events.
    harness.focus_on(target_tag);
    harness.keyboard_type_chars("A");
    let records = harness.take_records_of(target_tag);
    assert_any(records, |r| matches!(r, Record::TextEvent(_)));
}

#[test]
fn text_event_bubbling() {
    let target_tag = WidgetTag::named("target");
    let parent_tag = WidgetTag::named("parent");
    let grandparent_tag = WidgetTag::named("grandparent");

    let target = ModularWidget::new(())
        .accepts_focus(true)
        .record()
        .prepare()
        .with_tag(target_tag);
    let parent = ModularWidget::new_parent(target)
        .record()
        .prepare()
        .with_tag(parent_tag);
    let grandparent = ModularWidget::new_parent(parent)
        .record()
        .prepare()
        .with_tag(grandparent_tag);

    let mut harness = TestHarness::create(test_property_set(), grandparent);

    harness.focus_on(target_tag);
    harness.process_text_event(TextEvent::key_down(Key::Character("A".into())));

    fn is_keyboard_event(record: Record) -> bool {
        matches!(record, Record::TextEvent(TextEvent::Keyboard(_)))
    }

    assert_any(harness.take_records_of(target_tag), is_keyboard_event);
    assert_any(harness.take_records_of(parent_tag), is_keyboard_event);
    assert_any(harness.take_records_of(grandparent_tag), is_keyboard_event);
}

#[test]
fn root_text_event() {
    let target_tag = WidgetTag::named("target");
    let other_tag = WidgetTag::named("other");

    let target = TextArea::new_editable("")
        .record()
        .prepare()
        .with_tag(target_tag);
    let other = TextArea::new_editable("").prepare().with_tag(other_tag);
    let parent = Flex::row().with_fixed(target).with_fixed(other).prepare();

    let mut harness = TestHarness::create(test_property_set(), parent);

    harness.focus_on(target_tag);
    harness.clear_focus();
    harness.flush_records_of(target_tag);

    // If no widget is set as focus, events are sent to a global queue instead
    harness.keyboard_type_chars("A");
    assert_matches!(harness.take_records_of(target_tag)[..], []);

    assert_matches!(harness.pop_root_text_event(), Some(TextEvent::Ime(_)));
}

#[test]
fn a_targeted_key_bubbles_without_taking_focus() {
    let target_tag = WidgetTag::named("target");
    let parent_tag = WidgetTag::named("parent");
    let other_tag = WidgetTag::named("other");

    let target = ModularWidget::new(())
        .accepts_focus(true)
        .text_event_fn(|_, ctx, _, event| {
            if matches!(event, TextEvent::Keyboard(key) if key.key == Key::Named(NamedKey::Home)) {
                ctx.set_handled();
            }
        })
        .record()
        .prepare()
        .with_tag(target_tag);
    let parent = ModularWidget::new_parent(target)
        .record()
        .prepare()
        .with_tag(parent_tag);
    let other = Button::with_text("other")
        .record()
        .prepare()
        .with_tag(other_tag);
    let root = Flex::row().with_fixed(parent).with_fixed(other).prepare();
    let mut harness = TestHarness::create(test_property_set(), root);
    let target = harness.get_widget(target_tag).id();
    let other = harness.get_widget(other_tag).id();
    let key = |key| KeyboardEvent {
        key: Key::Named(key),
        state: KeyState::Down,
        ..KeyboardEvent::default()
    };
    let escape = |record| matches!(record, Record::TextEvent(TextEvent::Keyboard(event)) if event.key == Key::Named(NamedKey::Escape));

    let handled = harness
        .render_root()
        .handle_keyboard_event_with_target(key(NamedKey::Escape), target);
    assert!(!handled.is_handled());
    assert_eq!(harness.focused_widget_id(), None);
    assert_any(harness.take_records_of(target_tag), escape);
    assert_any(harness.take_records_of(parent_tag), escape);
    assert_none(harness.take_records_of(other_tag), escape);
    harness.redraw();
    assert_matches!(harness.pop_root_text_event(), Some(TextEvent::Keyboard(event)) if event.key == Key::Named(NamedKey::Escape));
    assert!(harness.pop_root_text_event().is_none());

    let handled = harness
        .render_root()
        .handle_keyboard_event_with_target(key(NamedKey::Home), target);
    assert!(handled.is_handled());
    harness.redraw();
    assert!(harness.pop_root_text_event().is_none());
    assert_none(harness.take_records_of(parent_tag), |record| {
        matches!(record, Record::TextEvent(TextEvent::Keyboard(_)))
    });

    harness.process_text_event(TextEvent::Keyboard(key(NamedKey::Escape)));
    assert_none(harness.take_records_of(target_tag), escape);
    assert_none(harness.take_records_of(parent_tag), escape);

    harness.focus_on(other_tag);
    harness
        .render_root()
        .handle_keyboard_event_with_target(key(NamedKey::Escape), target);
    assert_eq!(harness.focused_widget_id(), Some(other));
    assert_any(harness.take_records_of(other_tag), escape);
    assert_none(harness.take_records_of(target_tag), escape);

    harness.clear_focus();
    harness.set_disabled(target_tag, true);
    harness
        .render_root()
        .handle_keyboard_event_with_target(key(NamedKey::Escape), target);
    assert_none(harness.take_records_of(target_tag), escape);
    assert_none(harness.take_records_of(parent_tag), escape);

    let handled = harness
        .render_root()
        .handle_keyboard_event_with_target(key(NamedKey::Tab), target);
    assert!(handled.is_handled());
    assert_eq!(harness.focused_widget_id(), Some(other));
}

#[test]
fn a_targeted_key_stays_inside_the_active_scope() {
    let outside = WidgetTag::named("outside");
    let inside = WidgetTag::named("inside");
    let root = Flex::column()
        .with_fixed(SizedBox::empty().record().prepare().with_tag(outside))
        .with_fixed(
            SizedBox::empty()
                .record()
                .prepare()
                .with_tag(inside)
                .with_focus_scope(true),
        )
        .prepare();
    let mut harness = TestHarness::create(test_property_set(), root);
    let key = KeyboardEvent {
        key: Key::Named(NamedKey::Home),
        state: KeyState::Down,
        ..KeyboardEvent::default()
    };
    for tag in [outside, inside] {
        let id = harness.get_widget(tag).id();
        let handled = harness
            .render_root()
            .handle_keyboard_event_with_target(key.clone(), id);
        assert!(!handled.is_handled());
        assert_eq!(harness.focused_widget_id(), None);
    }
    let is_key = |record| matches!(record, Record::TextEvent(TextEvent::Keyboard(_)));
    assert_none(harness.take_records_of(outside), is_key);
    assert_any(harness.take_records_of(inside), is_key);
}

#[test]
fn tab_focus() {
    let child_1 = WidgetTag::named("child_1");
    let child_2 = WidgetTag::named("child_2");
    let child_3 = WidgetTag::named("child_3");
    let child_4 = WidgetTag::named("child_4");
    let child_5 = WidgetTag::named("child_5");

    let parent = Flex::column()
        .with_fixed(Button::with_text("").prepare().with_tag(child_1))
        .with_fixed(Button::with_text("").prepare().with_tag(child_2))
        .with_fixed(Button::with_text("").prepare().with_tag(child_3))
        .with_fixed(Button::with_text("").prepare().with_tag(child_4))
        .with_fixed(Button::with_text("").prepare().with_tag(child_5))
        .prepare();

    let mut harness = TestHarness::create(test_property_set(), parent);

    let child_1_id = harness.get_widget(child_1).id();
    let child_3_id = harness.get_widget(child_3).id();
    let child_5_id = harness.get_widget(child_5).id();

    assert_eq!(harness.focused_widget_id(), None);

    // Tab moves focus to the next focusable widget in the tree.
    harness.focus_on(child_2);
    harness.press_tab_key(false);
    assert_eq!(harness.focused_widget_id(), Some(child_3_id));

    // Shift+Tab moves focus to the previous focusable widget in the tree.
    harness.focus_on(child_4);
    harness.press_tab_key(true);
    assert_eq!(harness.focused_widget_id(), Some(child_3_id));

    // When nothing is focused, Tab focuses the first focusable widget in the tree.
    harness.clear_focus();
    harness.press_tab_key(false);
    assert_eq!(harness.focused_widget_id(), Some(child_1_id));

    // When nothing is focused, Shift+Tab focuses the last focusable widget in the tree.
    harness.clear_focus();
    harness.press_tab_key(true);
    assert_eq!(harness.focused_widget_id(), Some(child_5_id));
}

// ACCESS EVENTS

#[test]
fn access_event_bubbling() {
    let target_tag = WidgetTag::named("target");
    let parent_tag = WidgetTag::named("parent");
    let grandparent_tag = WidgetTag::named("grandparent");

    let target = ModularWidget::new(())
        .record()
        .prepare()
        .with_tag(target_tag);
    let parent = ModularWidget::new_parent(target)
        .record()
        .prepare()
        .with_tag(parent_tag);
    let grandparent = ModularWidget::new_parent(parent)
        .record()
        .prepare()
        .with_tag(grandparent_tag);

    let mut harness = TestHarness::create(test_property_set(), grandparent);
    let target_id = harness.get_widget(target_tag).id();

    // Send random event
    harness.process_access_event(ActionRequest {
        action: accesskit::Action::Click,
        target_tree: TreeId::ROOT,
        target_node: target_id.into(),
        data: None,
    });

    fn is_access_click(record: Record) -> bool {
        matches!(
            record,
            Record::AccessEvent(AccessEvent {
                action: accesskit::Action::Click,
                data: None
            })
        )
    }

    assert_any(harness.take_records_of(target_tag), is_access_click);
    assert_any(harness.take_records_of(parent_tag), is_access_click);
    assert_any(harness.take_records_of(grandparent_tag), is_access_click);
}

#[test]
fn accessibility_focus() {
    let child_2 = WidgetTag::named("child_2");
    let child_3 = WidgetTag::named("child_3");

    let parent = Flex::column()
        .with_fixed(Button::with_text("").prepare())
        .with_fixed(Button::with_text("").prepare().with_tag(child_2))
        .with_fixed(Button::with_text("").prepare().with_tag(child_3))
        .with_fixed(Button::with_text("").prepare())
        .prepare();

    let mut harness = TestHarness::create(test_property_set(), parent);
    let child_2_id = harness.get_widget(child_2).id();
    let child_3_id = harness.get_widget(child_3).id();

    // Send focus event
    harness.process_access_event(ActionRequest {
        action: accesskit::Action::Focus,
        target_tree: TreeId::ROOT,
        target_node: child_3_id.into(),
        data: None,
    });
    assert_eq!(harness.focused_widget_id(), Some(child_3_id));

    // Send blur event with incorrect id
    harness.process_access_event(ActionRequest {
        action: accesskit::Action::Blur,
        target_tree: TreeId::ROOT,
        target_node: child_2_id.into(),
        data: None,
    });
    assert_eq!(harness.focused_widget_id(), Some(child_3_id));

    // Send blur event with correct id
    harness.process_access_event(ActionRequest {
        action: accesskit::Action::Blur,
        target_tree: TreeId::ROOT,
        target_node: child_3_id.into(),
        data: None,
    });
    assert_eq!(harness.focused_widget_id(), None);
}

#[test]
fn downcast_untyped_action() {
    let target_tag = WidgetTag::named("arbitrary_submitter");

    #[derive(Debug)]
    struct ArbitraryAction;

    let arbitrary_submitter = ModularWidget::new(()).pointer_event_fn(|_, ctx, _, _| {
        ctx.submit_untyped_action(Box::new(ArbitraryAction));
    });

    let widget = arbitrary_submitter.prepare().with_tag(target_tag);

    let mut harness = TestHarness::create(test_property_set(), widget);

    harness.mouse_move_to(target_tag);

    assert_matches!(
        harness.pop_action::<ArbitraryAction>(),
        Some((ArbitraryAction, _))
    );
}

#[test]
fn widgets_report_handled_keys() {
    use crate::core::keyboard::{Code, KeyState, KeyboardEvent};
    use crate::core::{Handled, NewWidget};
    use crate::kurbo::Axis;
    use crate::widgets::{
        Checkbox, CollapsePanel, DisclosureButton, Label, Portal, RadioButton, RadioGroup,
        Selector, Slider, Split, StepInput, Switch, VirtualScroll,
    };

    let space = Key::Character(" ".into());
    let enter = Key::Named(NamedKey::Enter);
    let unrelated = Key::Character("q".into());

    // Helper for controls that arm on key down and activate on armed key up.
    let check_press_control = |widget: NewWidget<dyn Widget>,
                               tag_id_fn: fn(&TestHarness<RadioGroup>) -> WidgetId,
                               accepted: &[Key],
                               rejected: &[Key]| {
        let root = RadioGroup::new(widget).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (240, 120));
        let target_id = tag_id_fn(&harness);
        assert!(harness.render_root().focus_on(Some(target_id)));

        for key in accepted {
            // Unarmed key-up does nothing and is not handled.
            assert_eq!(
                harness.process_text_event(TextEvent::key_up(key.clone())),
                Handled::No,
                "unarmed key up for {key:?}"
            );
            assert!(harness.pop_root_text_event().is_some());

            // Key down arms and is handled.
            assert_eq!(
                harness.process_text_event(TextEvent::key_down(key.clone())),
                Handled::Yes,
                "key down for {key:?}"
            );
            assert!(harness.pop_root_text_event().is_none());

            // Armed key up activates and is handled.
            assert_eq!(
                harness.process_text_event(TextEvent::key_up(key.clone())),
                Handled::Yes,
                "armed key up for {key:?}"
            );
            assert!(harness.pop_root_text_event().is_none());

            // Second key up is unarmed and not handled.
            assert_eq!(
                harness.process_text_event(TextEvent::key_up(key.clone())),
                Handled::No,
                "second key up for {key:?}"
            );
            assert!(harness.pop_root_text_event().is_some());
        }

        for key in rejected {
            assert_eq!(
                harness.process_text_event(TextEvent::key_down(key.clone())),
                Handled::No,
                "rejected key down for {key:?}"
            );
            assert!(harness.pop_root_text_event().is_some());
        }
    };

    let first_child_id = |h: &TestHarness<RadioGroup>| h.root_widget().children()[0].id();

    // Button: Enter and Space.
    check_press_control(
        Button::with_text("Go").prepare().erased(),
        first_child_id,
        &[enter.clone(), space.clone()],
        &[unrelated.clone(), Key::Named(NamedKey::Escape)],
    );

    // Checkbox: Space only.
    check_press_control(
        Checkbox::new(false, "Check").prepare().erased(),
        first_child_id,
        std::slice::from_ref(&space),
        &[enter.clone(), unrelated.clone()],
    );

    // Switch: Space only.
    check_press_control(
        Switch::new(false).prepare().erased(),
        first_child_id,
        std::slice::from_ref(&space),
        &[enter.clone(), unrelated.clone()],
    );

    // RadioButton: Space only.
    check_press_control(
        RadioButton::new(false, "Choice").prepare().erased(),
        first_child_id,
        std::slice::from_ref(&space),
        &[enter.clone(), unrelated.clone()],
    );

    // DisclosureButton: Enter and Space.
    check_press_control(
        DisclosureButton::new(false).prepare().erased(),
        first_child_id,
        &[enter.clone(), space.clone()],
        std::slice::from_ref(&unrelated),
    );

    // Selector: Enter and Space.
    check_press_control(
        Selector::new(vec!["A".into(), "B".into()])
            .prepare()
            .erased(),
        first_child_id,
        &[enter.clone(), space.clone()],
        std::slice::from_ref(&unrelated),
    );

    // CollapsePanel's DisclosureButton still toggles the panel when marking Space/Enter handled.
    {
        let panel = CollapsePanel::new(true, "Header", Label::new("Body").prepare()).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), panel, (200, 120));
        let disclosure_id = harness.root_widget().children()[0].id();
        assert!(harness.render_root().focus_on(Some(disclosure_id)));
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(enter.clone())),
            Handled::Yes
        );
        assert_eq!(
            harness.process_text_event(TextEvent::key_up(enter.clone())),
            Handled::Yes
        );
        let disclosure = harness
            .get_widget_with_id(disclosure_id)
            .downcast::<DisclosureButton>()
            .unwrap();
        assert!(disclosure.inner().is_disclosed());
    }

    // Slider: ArrowLeft/Right/Up/Down, Home, End.
    {
        let slider = Slider::new(0.0, 10.0, 5.0).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), slider, (200, 40));
        harness.focus_on(harness.root_tag());
        for key in [
            NamedKey::ArrowLeft,
            NamedKey::ArrowRight,
            NamedKey::ArrowUp,
            NamedKey::ArrowDown,
            NamedKey::Home,
            NamedKey::End,
        ] {
            assert_eq!(
                harness.process_text_event(TextEvent::key_down(Key::Named(key))),
                Handled::Yes,
                "Slider down {key:?}"
            );
            assert_eq!(
                harness.process_text_event(TextEvent::key_up(Key::Named(key))),
                Handled::No,
                "Slider up {key:?}"
            );
        }
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(unrelated.clone())),
            Handled::No
        );
    }

    // StepInput: ArrowLeft/Right/Up/Down, Home, End, NumpadAdd, NumpadSubtract.
    {
        let step = StepInput::new(5, 1, 0, 10).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), step, (120, 40));
        harness.focus_on(harness.root_tag());
        for key in [
            NamedKey::ArrowLeft,
            NamedKey::ArrowRight,
            NamedKey::ArrowUp,
            NamedKey::ArrowDown,
            NamedKey::Home,
            NamedKey::End,
        ] {
            assert_eq!(
                harness.process_text_event(TextEvent::key_down(Key::Named(key))),
                Handled::Yes,
                "StepInput down {key:?}"
            );
        }
        for code in [Code::NumpadAdd, Code::NumpadSubtract] {
            let ev = TextEvent::Keyboard(KeyboardEvent {
                state: KeyState::Down,
                code,
                ..Default::default()
            });
            assert_eq!(
                harness.process_text_event(ev),
                Handled::Yes,
                "StepInput {code:?}"
            );
        }
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(unrelated.clone())),
            Handled::No
        );
    }

    // Split: axis arrows + Home + End; cross-axis arrows unhandled.
    {
        let split = Split::new(SizedBox::empty().prepare(), SizedBox::empty().prepare())
            .split_axis(Axis::Horizontal)
            .prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), split, (200, 100));
        harness.focus_on(harness.root_tag());
        for key in [
            NamedKey::ArrowLeft,
            NamedKey::ArrowRight,
            NamedKey::Home,
            NamedKey::End,
        ] {
            assert_eq!(
                harness.process_text_event(TextEvent::key_down(Key::Named(key))),
                Handled::Yes,
                "Horizontal Split {key:?}"
            );
        }
        for key in [NamedKey::ArrowUp, NamedKey::ArrowDown] {
            assert_eq!(
                harness.process_text_event(TextEvent::key_down(Key::Named(key))),
                Handled::No,
                "Horizontal Split cross-axis {key:?}"
            );
        }
    }

    // Portal (content focus and ScrollBar focus): scrolls and reports Handled::Yes.
    {
        let inner_btn_tag = WidgetTag::unique();
        let tall = Flex::column()
            .with_fixed(Button::with_text("Top").prepare().with_tag(inner_btn_tag))
            .with_fixed(SizedBox::empty().height(500.px()).width(400.px()).prepare())
            .prepare();
        let portal = Portal::new(tall).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), portal, (120, 120));
        harness.focus_on(inner_btn_tag);

        for key in [
            NamedKey::ArrowDown,
            NamedKey::PageDown,
            NamedKey::ArrowRight,
            NamedKey::End,
            NamedKey::ArrowUp,
            NamedKey::PageUp,
            NamedKey::ArrowLeft,
            NamedKey::Home,
        ] {
            assert_eq!(
                harness.process_text_event(TextEvent::key_down(Key::Named(key))),
                Handled::Yes,
                "Portal content focus {key:?}"
            );
        }
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(unrelated.clone())),
            Handled::No
        );

        // Focusing the vertical scrollbar inside Portal still bubbles to Portal and marks handled.
        let v_scrollbar_id = harness.root_widget().children()[1].id();
        assert!(harness.render_root().focus_on(Some(v_scrollbar_id)));
        for key in [
            NamedKey::ArrowDown,
            NamedKey::PageDown,
            NamedKey::End,
            NamedKey::ArrowUp,
            NamedKey::PageUp,
            NamedKey::Home,
        ] {
            assert_eq!(
                harness.process_text_event(TextEvent::key_down(Key::Named(key))),
                Handled::Yes,
                "Portal scrollbar focus {key:?}"
            );
        }
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(unrelated.clone())),
            Handled::No
        );
    }

    // VirtualScroll: axis arrows + PageUp/PageDown when scrolling; cross-axis unhandled.
    {
        use crate::widgets::VirtualScrollAction;

        let list = VirtualScroll::new(0, 200);
        let mut harness =
            TestHarness::create_with_size(test_property_set(), list.prepare(), (120, 100));
        let drive_list = |harness: &mut TestHarness<VirtualScroll>| {
            while let Some((action, _)) = harness.pop_action::<VirtualScrollAction>() {
                let VirtualScrollAction::Fetch(action) = action else {
                    continue;
                };
                harness.edit_root_widget(|mut scroll| {
                    VirtualScroll::will_handle_action(&mut scroll, &action);
                    for idx in action.old_active().clone() {
                        if !action.target().contains(&idx) {
                            VirtualScroll::remove_child(&mut scroll, idx);
                        }
                    }
                    for idx in action.target().clone() {
                        if !action.old_active().contains(&idx) {
                            VirtualScroll::add_child(
                                &mut scroll,
                                idx,
                                SizedBox::empty().height(30.px()).prepare().erased(),
                            );
                        }
                    }
                });
            }
        };
        let _ = harness.render();
        drive_list(&mut harness);
        let _ = harness.render();
        drive_list(&mut harness);
        harness.focus_on(harness.root_tag());

        for key in [
            NamedKey::ArrowDown,
            NamedKey::PageDown,
            NamedKey::ArrowUp,
            NamedKey::PageUp,
        ] {
            assert_eq!(
                harness.process_text_event(TextEvent::key_down(Key::Named(key))),
                Handled::Yes,
                "VirtualScroll {key:?}"
            );
            drive_list(&mut harness);
        }
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowLeft))),
            Handled::No
        );
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(unrelated)),
            Handled::No
        );
    }
}

#[test]
fn text_area_handled_keys_and_ime() {
    use crate::core::keyboard::{KeyState, KeyboardEvent, Modifiers};
    use crate::core::{Handled, Ime};
    use crate::widgets::TextInput;

    let area_tag = WidgetTag::unique();
    let button_tag = WidgetTag::unique();
    let root = Flex::column()
        .with_fixed(TextArea::new_editable("hello").prepare().with_tag(area_tag))
        .with_fixed(Button::with_text("Next").prepare().with_tag(button_tag))
        .prepare();
    let mut harness = TestHarness::create_with_size(test_property_set(), root, (200, 120));
    harness.focus_on(area_tag);

    // Typing, editing, navigation, Escape, and ClipboardPaste are handled.
    for event in [
        TextEvent::key_down(Key::Character("x".into())),
        TextEvent::key_down(Key::Character(" ".into())),
        TextEvent::key_down(Key::Named(NamedKey::ArrowLeft)),
        TextEvent::key_down(Key::Named(NamedKey::ArrowRight)),
        TextEvent::key_down(Key::Named(NamedKey::Home)),
        TextEvent::key_down(Key::Named(NamedKey::End)),
        TextEvent::key_down(Key::Named(NamedKey::Backspace)),
        TextEvent::key_down(Key::Named(NamedKey::Delete)),
        TextEvent::key_down(Key::Named(NamedKey::Enter)),
        TextEvent::key_down(Key::Named(NamedKey::Escape)),
        TextEvent::ClipboardPaste("pasted".into()),
    ] {
        assert_eq!(
            harness.process_text_event(event.clone()),
            Handled::Yes,
            "expected TextArea to handle {event:?}"
        );
        assert!(harness.pop_root_text_event().is_none());
    }

    // Dead, Process, and other IME composition keys are claimed without editing text.
    let text_before_ime_keys = harness.get_widget(area_tag).inner().text().to_string();
    for key in [
        NamedKey::Dead,
        NamedKey::Process,
        NamedKey::Compose,
        NamedKey::Convert,
        NamedKey::NonConvert,
        NamedKey::KanaMode,
        NamedKey::HangulMode,
        NamedKey::ModeChange,
    ] {
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(Key::Named(key))),
            Handled::Yes,
            "expected TextArea to claim IME/composition key {key:?}"
        );
        assert!(harness.pop_root_text_event().is_none());
    }
    assert_eq!(
        harness.get_widget(area_tag).inner().text().to_string(),
        text_before_ime_keys
    );

    // While composing (active IME preedit), keyboard events are claimed so they don't trigger host shortcuts.
    assert_eq!(
        harness.process_text_event(TextEvent::Ime(Ime::Preedit("ni".into(), Some((2, 2))))),
        Handled::Yes
    );
    for event in [
        TextEvent::key_down(Key::Character("h".into())),
        TextEvent::key_up(Key::Character("h".into())),
        TextEvent::key_down(Key::Named(NamedKey::ArrowDown)),
        TextEvent::key_down(Key::Named(NamedKey::Enter)),
        TextEvent::key_down(Key::Named(NamedKey::Escape)),
        TextEvent::key_down(Key::Named(NamedKey::Tab)),
        TextEvent::key_down(Key::Named(NamedKey::F5)),
    ] {
        assert_eq!(
            harness.process_text_event(event.clone()),
            Handled::Yes,
            "expected composing TextArea to claim {event:?}"
        );
        assert!(harness.pop_root_text_event().is_none());
    }
    // Tab during composition must not have moved focus away from the TextArea.
    assert_eq!(
        harness.focused_widget_id(),
        Some(harness.get_widget(area_tag).id())
    );

    // Commit ends composition; unhandled keys again return Handled::No.
    assert_eq!(
        harness.process_text_event(TextEvent::Ime(Ime::Commit("你".into()))),
        Handled::Yes
    );
    assert_eq!(
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::F5))),
        Handled::No
    );
    assert!(harness.pop_root_text_event().is_some());

    let action_mod = if cfg!(target_os = "macos") {
        Modifiers::META
    } else {
        Modifiers::CONTROL
    };
    let unhandled_chord = TextEvent::Keyboard(KeyboardEvent {
        state: KeyState::Down,
        key: Key::Character("k".into()),
        modifiers: action_mod,
        ..Default::default()
    });
    assert_eq!(harness.process_text_event(unhandled_chord), Handled::No);
    assert!(harness.pop_root_text_event().is_some());

    // Tab is intentionally left unhandled by TextArea so focus moves to the next widget.
    assert_eq!(
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::Tab))),
        Handled::Yes
    );
    assert_eq!(
        harness.focused_widget_id(),
        Some(harness.get_widget(button_tag).id())
    );

    // WindowFocusChange still bubbles through TextArea to its parent TextInput.
    use crate::properties::SelectionColor;
    use crate::theme::DISABLED_TEXT_COLOR;
    let input_tag = WidgetTag::unique();
    let input = TextInput::new("").prepare().with_tag(input_tag);
    let mut input_harness = TestHarness::create_with_size(test_property_set(), input, (200, 40));
    let inner_area_id = input_harness.get_widget(input_tag).children()[0].id();
    assert!(input_harness.render_root().focus_on(Some(inner_area_id)));
    assert_eq!(
        input_harness.process_text_event(TextEvent::WindowFocusChange(false)),
        Handled::No
    );
    assert_eq!(
        *input_harness
            .get_widget(input_tag)
            .get_prop::<SelectionColor>(),
        SelectionColor {
            color: DISABLED_TEXT_COLOR,
        }
    );
}

#[test]
fn unused_tab_returns_unhandled() {
    use crate::core::Handled;
    use crate::core::keyboard::{KeyState, KeyboardEvent, Modifiers};
    use crate::widgets::Label;

    let tab_down = || TextEvent::key_down(Key::Named(NamedKey::Tab));
    let shift_tab_down = || {
        TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(NamedKey::Tab),
            modifiers: Modifiers::SHIFT,
            ..Default::default()
        })
    };

    // 1. No focusable widgets in the tree: Tab and Shift+Tab are unhandled and emit UnhandledTextEvent.
    let mut harness = TestHarness::create(test_property_set(), Label::new("Static").prepare());
    assert_eq!(harness.process_text_event(tab_down()), Handled::No);
    assert_eq!(harness.focused_widget_id(), None);
    assert_matches!(harness.pop_root_text_event(), Some(TextEvent::Keyboard(_)));

    assert_eq!(harness.process_text_event(shift_tab_down()), Handled::No);
    assert_eq!(harness.focused_widget_id(), None);
    assert_matches!(harness.pop_root_text_event(), Some(TextEvent::Keyboard(_)));

    // 2. All focusable widgets disabled: Tab and Shift+Tab are unhandled.
    let btn_tag = WidgetTag::unique();
    let mut harness = TestHarness::create(
        test_property_set(),
        Button::with_text("Disabled").prepare().with_tag(btn_tag),
    );
    harness.edit_widget(btn_tag, |mut btn| btn.ctx.set_disabled(true));
    assert_eq!(harness.process_text_event(tab_down()), Handled::No);
    assert_eq!(harness.focused_widget_id(), None);
    assert_matches!(harness.pop_root_text_event(), Some(TextEvent::Keyboard(_)));

    // Re-enabling makes Tab handled and moves focus onto the button.
    harness.edit_widget(btn_tag, |mut btn| btn.ctx.set_disabled(false));
    assert_eq!(harness.process_text_event(tab_down()), Handled::Yes);
    assert_eq!(
        harness.focused_widget_id(),
        Some(harness.get_widget(btn_tag).id())
    );
    assert!(harness.pop_root_text_event().is_none());

    // 3. Empty active focus scope: Tab cannot reach widgets outside the scope, so it is unhandled.
    let root = Flex::column()
        .with_fixed(Button::with_text("Outside").prepare())
        .with_fixed(SizedBox::empty().prepare().with_focus_scope(true))
        .prepare();
    let mut harness = TestHarness::create(test_property_set(), root);
    assert_eq!(harness.process_text_event(tab_down()), Handled::No);
    assert_eq!(harness.focused_widget_id(), None);
    assert_matches!(harness.pop_root_text_event(), Some(TextEvent::Keyboard(_)));
}
