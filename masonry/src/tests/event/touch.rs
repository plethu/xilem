// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use crate::core::keyboard::{Key, NamedKey};
use crate::core::{
    CollectionWidget, CursorIcon, Handled, PointerButtonEvent, PointerEvent, PointerId,
    PointerInfo, PointerState, PointerType, PointerUpdate, TextEvent, Update, Widget, WidgetTag,
};
use crate::dpi::PhysicalPosition;
use crate::kurbo::Point;
use crate::layout::AsUnit;
use crate::subwindows::{SelectorMenu, Tooltip};
use crate::testing::{ModularWidget, Record, TestHarness, TestWidgetExt, assert_any, assert_none};
use crate::theme::test_property_set;
use crate::widgets::{Button, ButtonPress, Flex, SelectionChanged, Selector, Slider, SliderMoved};

use super::create_capture_target;

#[derive(Clone, Copy)]
struct TouchContact(PointerInfo);

impl TouchContact {
    fn new(id: u64) -> Self {
        Self(PointerInfo {
            pointer_id: PointerId::new(id),
            pointer_type: PointerType::Touch,
            persistent_device_id: None,
        })
    }

    fn at(self, pos: impl Into<Point>) -> PointerButtonEvent {
        let Point { x, y } = pos.into();
        let state = PointerState {
            position: PhysicalPosition { x, y },
            ..Default::default()
        };
        PointerButtonEvent {
            pointer: self.0,
            button: None,
            state,
        }
    }

    fn down(self, pos: impl Into<Point>) -> PointerEvent {
        PointerEvent::Down(self.at(pos))
    }

    fn up(self, pos: impl Into<Point>) -> PointerEvent {
        PointerEvent::Up(self.at(pos))
    }

    fn move_to(self, pos: impl Into<Point>) -> PointerEvent {
        PointerEvent::Move(PointerUpdate {
            pointer: self.0,
            current: self.at(pos).state,
            coalesced: vec![],
            predicted: vec![],
        })
    }
}

#[test]
fn button_click_uses_the_releasing_pointers_position() {
    let tag = WidgetTag::unique();
    let button = Button::with_text("Press").prepare().with_tag(tag);
    let mut harness = TestHarness::create_with_size(test_property_set(), button, (160, 80));
    let id = harness.get_widget(tag).id();
    let inside = harness.get_widget(tag).ctx().bounding_box().center();
    let outside = (480., 90.);
    let touch = TouchContact::new(7);
    let unrelated = TouchContact::new(8);

    harness.mouse_move(inside);
    harness.process_pointer_event(touch.down(inside));
    harness.process_pointer_event(unrelated.up(inside));
    assert_eq!(
        harness.pointer_capture_target_id_for(touch.0.pointer_id),
        Some(id)
    );
    assert_eq!(harness.pop_action::<ButtonPress>(), None);

    // The mouse remains hovered. The releasing finger has left without an intervening move.
    harness.process_pointer_event(touch.up(outside));
    assert!(harness.get_widget(tag).ctx().is_hovered());
    assert_eq!(harness.pop_action::<ButtonPress>(), None);

    harness.mouse_move(outside);
    harness.process_pointer_event(touch.down(inside));
    harness.process_pointer_event(touch.move_to(outside));
    // The lift position is back inside, again without an intervening move.
    harness.process_pointer_event(touch.up(inside));
    assert_eq!(
        harness.pop_action::<ButtonPress>(),
        Some((ButtonPress { button: None }, id))
    );
    assert!(!harness.get_widget(tag).ctx().is_hovered());
    assert!(!harness.get_widget(tag).ctx().is_active());
    assert_eq!(
        harness.render_root().pointer_position(touch.0.pointer_id),
        None
    );
    assert_eq!(
        harness
            .render_root()
            .pointer_hover_target(touch.0.pointer_id),
        None
    );
}

#[test]
fn simultaneous_slider_drags_follow_their_own_contacts() {
    let first = WidgetTag::unique();
    let second = WidgetTag::unique();
    let mut harness = TestHarness::create_with_size(
        test_property_set(),
        Flex::column()
            .with_fixed(Slider::new(0., 1., 0.).prepare().with_tag(first))
            .with_fixed(Slider::new(0., 1., 0.).prepare().with_tag(second))
            .prepare(),
        (240, 120),
    );
    let one = harness.get_widget(first);
    let two = harness.get_widget(second);
    let (first_id, second_id) = (one.id(), two.id());
    let first_bounds = one.ctx().bounding_box();
    let second_bounds = two.ctx().bounding_box();
    let a = TouchContact::new(11);
    let b = TouchContact::new(22);

    harness.process_pointer_event(a.down(first_bounds.center()));
    assert_eq!(harness.focused_widget_id(), Some(first_id));
    harness.process_pointer_event(b.down(second_bounds.center()));
    assert_eq!(harness.focused_widget_id(), Some(second_id));
    assert!(harness.get_widget(first).ctx().is_active());
    assert!(harness.get_widget(second).ctx().is_active());
    assert_eq!(harness.pop_action::<SliderMoved>().unwrap().1, first_id);
    assert_eq!(harness.pop_action::<SliderMoved>().unwrap().1, second_id);
    save_review_frame(&mut harness, "both-dragging.png");

    // An unrelated contact over an active slider must not drive it.
    harness.process_pointer_event(
        TouchContact::new(33).move_to((first_bounds.x0, first_bounds.center().y)),
    );
    assert_eq!(harness.pop_action::<SliderMoved>().map(|(_, id)| id), None);

    // Move each contact across the other slider while adjusting its original slider.
    harness.process_pointer_event(a.move_to((first_bounds.x1 + 10., second_bounds.center().y)));
    harness.process_pointer_event(b.move_to((second_bounds.x0 - 10., first_bounds.center().y)));
    let (moved, id) = harness.pop_action::<SliderMoved>().unwrap();
    assert_eq!(id, first_id);
    assert!((moved.value - 1.).abs() < f64::EPSILON);
    let (moved, id) = harness.pop_action::<SliderMoved>().unwrap();
    assert_eq!(id, second_id);
    assert!(moved.value.abs() < f64::EPSILON);

    harness.process_pointer_event(PointerEvent::Leave(a.0));
    assert_eq!(harness.pointer_capture_target_id_for(a.0.pointer_id), None);
    assert_eq!(harness.render_root().pointer_position(a.0.pointer_id), None);
    assert!(!harness.get_widget(first).ctx().is_active());
    save_review_frame(&mut harness, "first-left.png");
    assert_eq!(
        harness.pointer_capture_target_id_for(b.0.pointer_id),
        Some(second_id)
    );
    harness.process_pointer_event(b.move_to(second_bounds.center()));
    assert_eq!(harness.pop_action::<SliderMoved>().unwrap().1, second_id);
    harness.process_pointer_event(b.up(second_bounds.center()));
    assert!(!harness.get_widget(second).ctx().is_active());
    assert_eq!(harness.focused_widget_id(), Some(second_id));
    save_review_frame(&mut harness, "both-ended.png");
}

#[test]
fn pointer_cancellations_keep_other_captures_and_use_original_ids() {
    let tag = WidgetTag::unique();
    let parent_tag = WidgetTag::unique();
    let target = create_capture_target().record().prepare().with_tag(tag);
    let parent = ModularWidget::new_parent(target)
        .record()
        .prepare()
        .with_tag(parent_tag);
    let mut harness = TestHarness::create(test_property_set(), parent);
    let point = harness.get_widget(tag).ctx().bounding_box().center();
    let target_id = harness.get_widget(tag).id();

    let touch = TouchContact::new(5);
    let other = TouchContact::new(6);
    harness.mouse_move(point);
    harness.mouse_button_press(None);
    harness.process_pointer_event(touch.down(point));
    harness.process_pointer_event(other.down(point));
    harness.flush_records_of(tag);
    harness.flush_records_of(parent_tag);

    harness.process_pointer_event(PointerEvent::Cancel(touch.0));
    assert_eq!(
        harness.pointer_capture_target_id_for(touch.0.pointer_id),
        None
    );
    assert_eq!(
        harness.render_root().pointer_position(touch.0.pointer_id),
        None
    );
    assert_eq!(
        harness.pointer_capture_target_id_for(other.0.pointer_id),
        Some(target_id)
    );
    assert_eq!(
        harness.pointer_capture_target_id_for(Some(PointerId::PRIMARY)),
        Some(target_id)
    );
    assert!(harness.get_widget(tag).ctx().is_active());
    assert!(harness.get_widget(tag).ctx().is_hovered());
    assert_any(
        harness.take_records_of(tag),
        |r| matches!(r, Record::PointerEvent(PointerEvent::Cancel(info)) if info == touch.0),
    );
    assert_none(harness.take_records_of(parent_tag), |r| {
        matches!(
            r,
            Record::Update(Update::ChildActiveChanged(_) | Update::ChildHoveredChanged(_))
        )
    });

    harness.process_text_event(TextEvent::WindowFocusChange(false));
    assert_eq!(harness.pointer_capture_target_id(), None);
    assert!(!harness.get_widget(tag).ctx().is_active());
    assert!(!harness.get_widget(tag).ctx().is_hovered());
    let cancelled: Vec<_> = harness
        .take_records_of(tag)
        .into_iter()
        .filter_map(|r| match r {
            Record::PointerEvent(PointerEvent::Cancel(info)) => info.pointer_id,
            _ => None,
        })
        .collect();
    assert_eq!(
        cancelled,
        vec![PointerId::PRIMARY, other.0.pointer_id.unwrap()]
    );
    assert_eq!(
        harness
            .render_root()
            .pointer_position(Some(PointerId::PRIMARY)),
        None
    );
    assert_eq!(
        harness.render_root().pointer_position(other.0.pointer_id),
        None
    );
    let updates = harness.take_records_of(parent_tag);
    assert_any(updates.clone(), |r| {
        matches!(r, Record::Update(Update::ChildActiveChanged(false)))
    });
    assert_any(updates, |r| {
        matches!(r, Record::Update(Update::ChildHoveredChanged(false)))
    });
}

#[test]
fn invalid_capture_targets_cancel_only_their_own_contacts() {
    let invalid = WidgetTag::unique();
    let valid = WidgetTag::unique();
    let parent_tag = WidgetTag::unique();
    let root = Flex::column()
        .with_fixed(
            ModularWidget::new_parent(create_capture_target().record().prepare().with_tag(invalid))
                .prepare()
                .with_tag(parent_tag),
        )
        .with_fixed(create_capture_target().record().prepare().with_tag(valid))
        .prepare();
    let mut harness = TestHarness::create(test_property_set(), root);
    let point = harness.get_widget(invalid).ctx().bounding_box().center();
    let other_point = harness.get_widget(valid).ctx().bounding_box().center();
    let valid_id = harness.get_widget(valid).id();
    let a = TouchContact::new(5);
    let b = TouchContact::new(6);
    harness.process_pointer_event(b.down(other_point));

    for disable in [true, false] {
        harness.process_pointer_event(a.down(point));
        harness.flush_records_of(invalid);
        if disable {
            harness.set_disabled(invalid, true);
        } else {
            harness.edit_widget(parent_tag, |mut parent| {
                parent.ctx.set_stashed(&mut parent.widget.state, true);
            });
        }
        assert_eq!(harness.pointer_capture_target_id_for(a.0.pointer_id), None);
        assert_eq!(harness.render_root().pointer_position(a.0.pointer_id), None);
        assert_eq!(
            harness.pointer_capture_target_id_for(b.0.pointer_id),
            Some(valid_id)
        );
        assert_any(
            harness.take_records_of(invalid),
            |r| matches!(r, Record::PointerEvent(PointerEvent::Cancel(info)) if info == a.0),
        );
        if disable {
            harness.set_disabled(invalid, false);
        } else {
            harness.edit_widget(parent_tag, |mut parent| {
                parent.ctx.set_stashed(&mut parent.widget.state, false);
            });
        }
    }

    harness.process_pointer_event(a.down(point));
    assert!(
        harness
            .pointer_capture_target_id_for(a.0.pointer_id)
            .is_some()
    );
    harness.flush_records_of(valid);
    harness.edit_root_widget(|mut flex| Flex::remove(&mut flex, 0));
    assert_eq!(harness.pointer_capture_target_id_for(a.0.pointer_id), None);
    assert_eq!(harness.render_root().pointer_position(a.0.pointer_id), None);
    assert_eq!(
        harness.pointer_capture_target_id_for(b.0.pointer_id),
        Some(valid_id)
    );
    assert_none(harness.take_records_of(valid), |r| {
        matches!(r, Record::PointerEvent(PointerEvent::Cancel(_)))
    });
}

#[test]
fn touch_keeps_the_mouse_cursor_and_tooltip_dwell() {
    let mouse_target = WidgetTag::unique();
    let touch_target = WidgetTag::unique();
    let root = Flex::row()
        .with_fixed(
            ModularWidget::new(())
                .measure_fn(|_, _, _, _, _, _| 20.px())
                .cursor_icon(Some(CursorIcon::Text))
                .accepts_tooltips(true)
                .record()
                .prepare()
                .with_tag(mouse_target),
        )
        .with_fixed(
            ModularWidget::new(())
                .measure_fn(|_, _, _, _, _, _| 20.px())
                .cursor_icon(Some(CursorIcon::Pointer))
                .accepts_tooltips(true)
                .record()
                .prepare()
                .with_tag(touch_target),
        )
        .prepare();
    let mut harness = TestHarness::create(test_property_set(), root);
    let mouse_pos = harness
        .get_widget(mouse_target)
        .ctx()
        .bounding_box()
        .center();
    let touch_pos = harness
        .get_widget(touch_target)
        .ctx()
        .bounding_box()
        .center();
    let touch = TouchContact::new(12);

    harness.mouse_move(mouse_pos);
    harness.animate_ms(400);
    harness.process_pointer_event(touch.down(touch_pos));
    harness.process_pointer_event(touch.move_to(touch_pos));
    assert_eq!(harness.cursor_icon(), Some(CursorIcon::Text));
    harness.animate_ms(200);
    assert_any(
        harness.take_records_of(mouse_target),
        |r| matches!(r, Record::Update(Update::TooltipRequested(pos)) if Point::new(pos.x, pos.y) == mouse_pos),
    );
    harness.process_pointer_event(touch.up(touch_pos));
    harness.animate_ms(600);
    assert_none(harness.take_records_of(touch_target), |r| {
        matches!(r, Record::Update(Update::TooltipRequested(_)))
    });
    assert_eq!(harness.cursor_icon(), Some(CursorIcon::Text));
}

#[test]
fn selector_opens_once_for_two_captured_contacts() {
    let tag = WidgetTag::unique();
    let selector = Selector::new(vec!["Alpha".into(), "Beta".into()])
        .prepare()
        .with_tag(tag);
    let root = Flex::row().with_fixed(selector).prepare();
    let mut harness = TestHarness::create_with_size(test_property_set(), root, (240, 200));
    let selector_id = harness.get_widget(tag).id();
    let pos = harness.get_widget(tag).ctx().bounding_box().center();
    let first = TouchContact::new(7);
    let second = TouchContact::new(8);
    for touch in [first, second] {
        harness.process_pointer_event(touch.down(pos));
        assert_eq!(
            harness.pointer_capture_target_id_for(touch.0.pointer_id),
            Some(selector_id)
        );
    }

    harness.process_pointer_event(first.up(pos));
    let menu_id = harness.render_root().get_subwindow_root(1).id();
    assert_eq!(
        harness.pointer_capture_target_id_for(second.0.pointer_id),
        None
    );
    harness.process_pointer_event(second.up(pos));
    assert!(harness.try_get_widget_with_id(menu_id).is_some());
    assert_eq!(harness.pop_action::<SelectionChanged>(), None);

    harness.process_pointer_event(second.down(pos));
    assert!(harness.try_get_widget_with_id(menu_id).is_none());
    harness.process_pointer_event(second.up(pos));
    assert!(
        harness
            .get_widget(tag)
            .ctx()
            .get_attached_subwindow::<SelectorMenu>()
            .is_none()
    );
    assert_eq!(harness.pop_action::<SelectionChanged>(), None);
}

#[test]
fn touch_does_not_disarm_the_focused_selector_item() {
    let touch = TouchContact::new(7);
    for press_item in [false, true] {
        let tag = WidgetTag::unique();
        let selector = Selector::new(vec!["Alpha".into(), "Beta".into()])
            .prepare()
            .with_tag(tag);
        let mut harness = TestHarness::create_with_size(test_property_set(), selector, (240, 200));
        let selector_id = harness.get_widget(tag).id();
        harness.focus_on(tag);
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown)));
        harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::End)));
        let item_id = harness.focused_widget_id().unwrap();
        let enter = Key::Named(NamedKey::Enter);
        assert_eq!(
            harness.process_text_event(TextEvent::key_down(enter.clone())),
            Handled::Yes
        );

        if press_item {
            let pos = harness
                .get_widget_with_id(item_id)
                .ctx()
                .bounding_box()
                .center();
            harness.process_pointer_event(touch.down(pos));
            assert_eq!(
                harness.pointer_capture_target_id_for(touch.0.pointer_id),
                Some(item_id)
            );
        } else {
            let pos = harness.get_widget(tag).ctx().bounding_box().center();
            harness.process_pointer_event(touch.move_to(pos));
            harness.process_pointer_event(PointerEvent::Cancel(touch.0));
        }
        assert_eq!(harness.focused_widget_id(), Some(item_id));
        assert_eq!(harness.pop_action::<SelectionChanged>(), None);
        assert_eq!(
            harness.process_text_event(TextEvent::key_up(enter)),
            Handled::Yes
        );
        assert_eq!(
            harness.pop_action::<SelectionChanged>(),
            Some((
                SelectionChanged {
                    selected_content: "Beta".into(),
                    index: 1
                },
                selector_id
            ))
        );
        assert_eq!(harness.focused_widget_id(), Some(selector_id));
    }
}

#[test]
fn touching_another_selector_item_disarms_enter() {
    let tag = WidgetTag::unique();
    let selector = Selector::new(vec!["Alpha".into(), "Beta".into()])
        .prepare()
        .with_tag(tag);
    let mut harness = TestHarness::create_with_size(test_property_set(), selector, (240, 200));
    let selector_id = harness.get_widget(tag).id();
    harness.focus_on(tag);
    harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::ArrowDown)));
    harness.process_text_event(TextEvent::key_down(Key::Named(NamedKey::End)));
    let (alpha, beta, beta_id) = {
        let menu = harness.render_root().get_subwindow_root(1);
        let items = menu.children();
        (
            items[0].ctx().bounding_box().center(),
            items[1].ctx().bounding_box().center(),
            items[1].id(),
        )
    };
    assert_eq!(harness.focused_widget_id(), Some(beta_id));

    let enter = Key::Named(NamedKey::Enter);
    harness.process_text_event(TextEvent::key_down(enter.clone()));
    let first = TouchContact::new(7);
    let second = TouchContact::new(8);
    harness.process_pointer_event(first.down(beta));
    harness.process_pointer_event(second.down(alpha));
    assert!(harness.render_root().focus_on(Some(beta_id)));
    harness.process_text_event(TextEvent::key_up(enter));
    assert_eq!(harness.pop_action::<SelectionChanged>(), None);

    harness.process_pointer_event(second.up(alpha));
    assert_eq!(
        harness.pop_action::<SelectionChanged>(),
        Some((
            SelectionChanged {
                selected_content: "Alpha".into(),
                index: 0,
            },
            selector_id
        ))
    );
    harness.process_pointer_event(first.up(beta));
    assert_eq!(harness.pop_action::<SelectionChanged>(), None);
}

#[test]
fn shown_mouse_tooltip_survives_touch_and_dismisses_on_blur() {
    let tag = WidgetTag::unique();
    let button = Button::with_text("Hover")
        .with_tooltip("Mouse help")
        .prepare()
        .with_tag(tag);
    let root = Flex::row()
        .with_fixed(button)
        .with_fixed(Button::with_text("Touch here").prepare())
        .prepare();
    let mut harness = TestHarness::create_with_size(test_property_set(), root, (320, 160));
    let pos = harness.get_widget(tag).ctx().bounding_box().center();
    let touch_pos = harness.root_widget().children()[1]
        .ctx()
        .bounding_box()
        .center();
    let touch = TouchContact::new(7);

    harness.mouse_move(pos);
    harness.animate_ms(600);
    let tooltip_id = harness.render_root().get_subwindow_root(1).id();
    for event in [
        touch.down(touch_pos),
        touch.move_to(pos),
        touch.up(touch_pos),
        touch.down(touch_pos),
        PointerEvent::Cancel(touch.0),
    ] {
        harness.process_pointer_event(event);
        assert_eq!(harness.render_root().get_subwindow_root(1).id(), tooltip_id);
    }

    harness.process_pointer_event(touch.down(touch_pos));
    harness.process_text_event(TextEvent::WindowFocusChange(false));
    assert!(harness.try_get_widget_with_id(tooltip_id).is_none());
    assert!(
        harness
            .get_widget(tag)
            .ctx()
            .get_attached_subwindow::<Tooltip>()
            .is_none()
    );

    harness.process_text_event(TextEvent::WindowFocusChange(true));
    harness.mouse_move(pos);
    harness.animate_ms(400);
    harness.process_text_event(TextEvent::WindowFocusChange(false));
    harness.animate_ms(600);
    assert!(
        harness
            .get_widget(tag)
            .ctx()
            .get_attached_subwindow::<Tooltip>()
            .is_none()
    );
}

fn save_review_frame(harness: &mut TestHarness<impl Widget>, name: &str) {
    if let Some(path) = std::env::var_os("POINTER_REVIEW_DIR") {
        harness
            .render()
            .save(std::path::Path::new(&path).join(name))
            .unwrap();
    }
}
