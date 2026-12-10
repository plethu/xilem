// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::assert_matches;

use accesskit_consumer::FullNodeId;
use masonry_testing::{ModularWidget, Record, TestHarness, TestWidgetExt, assert_any, assert_none};

use crate::core::{NewWidget, Widget, WidgetTag};
use crate::theme::test_property_set;
use crate::widgets::SizedBox;

#[test]
fn request_accessibility() {
    let target_tag = WidgetTag::named("target");
    let parent_tag = WidgetTag::named("parent");
    let child = NewWidget::new(SizedBox::empty().record()).with_tag(target_tag);
    let parent = NewWidget::new(ModularWidget::new_parent(child).record()).with_tag(parent_tag);
    let grandparent = NewWidget::new(ModularWidget::new_parent(parent));

    let mut harness = TestHarness::create(test_property_set(), grandparent);
    harness.flush_records_of(target_tag);
    harness.flush_records_of(parent_tag);

    harness.edit_widget(target_tag, |mut widget| {
        widget.ctx.request_accessibility_update();
    });
    let _ = harness.render();

    // Check that `Widget::accessibility()` is called for the child (which did request it)
    // but not the parent (which did not).
    let records = harness.take_records_of(target_tag);
    assert_any(records, |r| matches!(r, Record::Accessibility));

    let records = harness.take_records_of(parent_tag);
    assert_none(records, |r| matches!(r, Record::Accessibility));

    // Check that `Widget::accessibility()` is not called: neither node has requested
    // an accessibility update.
    let _ = harness.render();
    assert_matches!(harness.take_records_of(target_tag)[..], []);
    assert_matches!(harness.take_records_of(parent_tag)[..], []);
}

#[test]
fn access_node_children() {
    let parent_tag = WidgetTag::named("parent");

    let child_1 = NewWidget::new(SizedBox::empty());
    let child_2 = NewWidget::new(SizedBox::empty());
    let child_3 = NewWidget::new(SizedBox::empty());

    let parent = NewWidget::new(ModularWidget::new_multi_parent(vec![
        child_1, child_2, child_3,
    ]))
    .with_tag(parent_tag);
    let grandparent = NewWidget::new(ModularWidget::new_parent(parent));

    let mut harness = TestHarness::create(test_property_set(), grandparent);
    let _ = harness.render();

    let parent_ref = harness.get_widget(parent_tag);
    let [id_1, id_2, id_3] = parent_ref.inner().children_ids()[..] else {
        unreachable!()
    };

    let parent_node = harness.access_node(parent_tag).unwrap();
    assert_eq!(
        Vec::<u64>::from_iter(parent_node.child_ids().map(node_local_id_to_u64)),
        vec![id_1.to_raw(), id_2.to_raw(), id_3.to_raw()]
    );

    // We stash a child
    harness.edit_widget(parent_tag, |mut parent| {
        parent.ctx.set_stashed(&mut parent.widget.state[1], true);
        parent.ctx.request_accessibility_update();
    });
    let _ = harness.render();

    // Stash child is not included
    let parent_node = harness.access_node(parent_tag).unwrap();
    assert_eq!(
        Vec::<u64>::from_iter(parent_node.child_ids().map(node_local_id_to_u64)),
        vec![id_1.to_raw(), id_3.to_raw()]
    );
}

fn node_local_id_to_u64(node_id: FullNodeId) -> u64 {
    let node_id: u128 = node_id.into();
    (node_id >> 64) as u64
}

#[test]
fn accessibility_properties_override_the_widget_node() {
    use accesskit::{Invalid, Role};

    use crate::properties::{
        AccessibleDescription, AccessibleInvalid, AccessibleLabel, AccessibleRole,
    };
    use crate::widgets::{Button, Label};

    let button_tag = WidgetTag::named("button");
    let button = NewWidget::new(Button::new(Label::new("▸").prepare()))
        .with_tag(button_tag)
        .with_props((
            AccessibleRole::new(Role::Tab),
            AccessibleLabel::new("Scene one"),
        ));
    let mut harness = TestHarness::create(test_property_set(), button);
    let _ = harness.render();

    let node = harness.access_node(button_tag).unwrap();
    assert_eq!(node.role(), Role::Tab);
    assert_eq!(node.label().as_deref(), Some("Scene one"));
    assert_eq!(node.description(), None);
    assert_eq!(node.data().invalid(), None);

    // Changing a property rebuilds the node without the widget asking.
    harness.edit_widget(button_tag, |mut button| {
        button.insert_prop(AccessibleDescription::new("Opens the scene"));
        button.insert_prop(AccessibleInvalid::new(true));
    });
    let _ = harness.render();
    let node = harness.access_node(button_tag).unwrap();
    assert_eq!(node.description().as_deref(), Some("Opens the scene"));
    assert_eq!(node.data().invalid(), Some(Invalid::True));

    // Removing them restores the widget's own role and name.
    harness.edit_widget(button_tag, |mut button| {
        button.remove_prop::<AccessibleRole>();
        button.remove_prop::<AccessibleLabel>();
    });
    let _ = harness.render();
    let node = harness.access_node(button_tag).unwrap();
    assert_eq!(node.role(), Role::Button);
    assert_ne!(node.label().as_deref(), Some("Scene one"));
}

#[test]
fn a_container_can_be_a_heading_a_live_region_or_a_modal_dialog() {
    use accesskit::{Live, Role};

    use crate::properties::{
        AccessibleHidden, AccessibleLabel, AccessibleLevel, AccessibleLive, AccessibleModal,
        AccessibleRole,
    };
    use crate::widgets::{Flex, Label};

    let heading = WidgetTag::named("heading");
    let status = WidgetTag::named("status");
    let face = WidgetTag::named("face");
    let dialog = Flex::column()
        .with_fixed(
            Label::new("Act one")
                .prepare()
                .with_tag(heading)
                .with_props((AccessibleRole::new(Role::Heading), AccessibleLevel::new(1))),
        )
        .with_fixed(Label::new("Saved").prepare().with_tag(status).with_props((
            AccessibleRole::new(Role::Status),
            AccessibleLive::new(Live::Polite),
        )))
        .with_fixed(
            Flex::row()
                .with_fixed(Label::new("★").prepare())
                .prepare()
                .with_tag(face)
                .with_props(AccessibleHidden::new(true)),
        )
        .prepare()
        .with_props((
            AccessibleRole::new(Role::Dialog),
            AccessibleLabel::new("Rename scene"),
            AccessibleModal::new(true),
        ));
    let mut harness = TestHarness::create(test_property_set(), dialog);
    let _ = harness.render();

    let root = harness.access_node(harness.root_tag()).unwrap();
    assert_eq!(root.role(), Role::Dialog);
    assert!(root.is_modal());
    let heading_node = harness.access_node(heading).unwrap();
    assert_eq!(heading_node.role(), Role::Heading);
    assert_eq!(heading_node.data().level(), Some(1));
    assert_eq!(harness.access_node(status).unwrap().live(), Live::Polite);
    assert!(harness.access_node(face).unwrap().is_hidden());
    // A hidden widget's descendants are out of what assistive technology sees, too.
    let seen: Vec<_> = root
        .filtered_children(accesskit_consumer::common_filter)
        .collect();
    assert_eq!(
        seen.len(),
        2,
        "the heading and the status line, not the face"
    );

    harness.edit_widget(heading, |mut heading| {
        heading.remove_prop::<AccessibleLevel>();
    });
    harness.edit_widget(face, |mut face| {
        face.remove_prop::<AccessibleHidden>();
    });
    let _ = harness.render();
    assert_eq!(harness.access_node(heading).unwrap().data().level(), None);
    assert!(!harness.access_node(face).unwrap().is_hidden());
}
