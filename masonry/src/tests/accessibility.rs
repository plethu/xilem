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

    let label = Label::new("Act one");
    assert_eq!(label.default_accessibility_label(Role::Label), None);
    assert_eq!(
        label.default_accessibility_label(Role::Heading),
        Some("Act one")
    );
    let hidden = label.accessibility_hidden(true);
    assert_eq!(hidden.default_accessibility_label(Role::Heading), None);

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
    assert_eq!(heading_node.label().as_deref(), Some("Act one"));
    assert_eq!(
        heading_node
            .filtered_children(accesskit_consumer::common_filter)
            .count(),
        0,
        "text runs under a heading should not appear as separate accessible children"
    );
    let status_node = harness.access_node(status).unwrap();
    assert_eq!(status_node.role(), Role::Status);
    assert_eq!(status_node.live(), Live::Polite);
    assert_eq!(status_node.label().as_deref(), Some("Saved"));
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

    // Updating the status label's text updates its resolved accessible name, and an explicit
    // `AccessibleLabel` still takes precedence over the label's text.
    harness.edit_widget(status, |mut status| {
        Label::set_text(&mut status, "Exported");
    });
    let _ = harness.render();
    assert_eq!(
        harness.access_node(status).unwrap().label().as_deref(),
        Some("Exported")
    );

    harness.edit_widget(status, |mut status| {
        Label::set_text(&mut status, "");
    });
    let _ = harness.render();
    assert_eq!(harness.access_node(status).unwrap().label(), None);

    harness.edit_widget(heading, |mut heading| {
        heading.insert_prop(AccessibleLabel::new("Act one: Opening"));
    });
    let _ = harness.render();
    assert_eq!(
        harness.access_node(heading).unwrap().label().as_deref(),
        Some("Act one: Opening")
    );

    // Removing the role override returns the label to `Role::Label` without an explicit node label.
    harness.edit_widget(heading, |mut heading| {
        heading.remove_prop::<AccessibleLabel>();
        heading.remove_prop::<AccessibleRole>();
        heading.remove_prop::<AccessibleLevel>();
    });
    harness.edit_widget(face, |mut face| {
        face.remove_prop::<AccessibleHidden>();
    });
    let _ = harness.render();
    let heading_node = harness.access_node(heading).unwrap();
    assert_eq!(heading_node.role(), Role::Label);
    assert_eq!(heading_node.data().level(), None);
    assert_eq!(heading_node.data().label(), None);
    assert_eq!(heading_node.value().as_deref(), Some("Act one"));
    assert!(!harness.access_node(face).unwrap().is_hidden());
}

#[test]
fn a_capped_label_keeps_its_full_text_under_a_role_override() {
    use std::num::NonZeroUsize;

    use accesskit::Role;

    use crate::properties::{AccessibleRole, LineBreaking};
    use crate::widgets::Label;

    const FULL: &str = "The lamplighter walked the length of the harbour wall twice each evening.";
    let label = Label::new(FULL)
        .with_max_lines(NonZeroUsize::new(1))
        .prepare()
        .with_props((LineBreaking::WordWrap, AccessibleRole::new(Role::Heading)));

    let mut harness = TestHarness::create_with_size(test_property_set(), label, (140, 80));
    let _ = harness.render();

    let shown = harness.root_widget().displayed_text().to_owned();
    assert!(
        shown.ends_with('…'),
        "expected truncated label, got {shown}"
    );
    assert_ne!(shown, FULL);

    let node = harness.access_node(harness.root_tag()).unwrap();
    assert_eq!(node.role(), Role::Heading);
    assert_eq!(
        node.label().as_deref(),
        Some(FULL),
        "role-overridden capped label should still expose its full untruncated text"
    );
}

#[test]
fn a_widget_label_takes_precedence_over_its_fallback() {
    let widget = ModularWidget::new(String::from("fallback"))
        .role_fn(|_| accesskit::Role::Heading)
        .default_label_fn(|text, _| Some(text.as_str()))
        .access_fn(|_, _, _, node| node.set_label("widget"))
        .record();
    let mut harness = TestHarness::create(test_property_set(), NewWidget::new(widget));
    let _ = harness.render();
    let root = harness.access_node(harness.root_tag()).unwrap();
    assert_eq!(root.label().as_deref(), Some("widget"));
}

#[test]
fn a_label_reference_takes_precedence_over_a_fallback() {
    let words = crate::widgets::Label::new("referenced").prepare();
    let widget = ModularWidget::new_parent(words)
        .role_fn(|_| accesskit::Role::Heading)
        .default_label_fn(|_, _| Some("fallback"))
        .access_fn(|child, _, _, node| node.push_labelled_by(child.id().into()));
    let mut harness = TestHarness::create(test_property_set(), NewWidget::new(widget));
    let _ = harness.render();
    let root = harness.access_node(harness.root_tag()).unwrap();
    assert_eq!(root.label().as_deref(), Some("referenced"));
}
