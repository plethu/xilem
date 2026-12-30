// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use masonry_testing::{TestHarness, assert_debug_panics};

use crate::core::{CollectionWidget, Widget, WidgetTag};
use crate::theme::test_property_set;
use crate::widgets::{Flex, SizedBox};

#[test]
fn duplicate_widget_tag() {
    let tag = WidgetTag::named("hello");

    let target = SizedBox::empty().prepare().with_tag(tag);
    let parent = Flex::row().with_fixed(target).prepare();

    let mut harness = TestHarness::create(test_property_set(), parent);

    assert_debug_panics!(
        harness.edit_root_widget(|mut flex| {
            let new_child = SizedBox::empty().prepare().with_tag(tag);
            Flex::add_fixed(&mut flex, new_child);
        }),
        "already exists in the widget tree"
    );
}

#[test]
fn removed_widget_tag_can_be_reused() {
    let tag = WidgetTag::named("reusable");

    let first = SizedBox::empty().prepare().with_tag(tag);
    let first_id = first.id();
    let parent = Flex::row().with_fixed(first).prepare();

    let mut harness = TestHarness::create(test_property_set(), parent);
    assert_eq!(
        harness
            .render_root()
            .get_widget_with_tag(tag)
            .map(|w| w.id()),
        Some(first_id)
    );

    harness.edit_root_widget(|mut flex| {
        Flex::remove(&mut flex, 0);
    });
    assert!(harness.render_root().get_widget_with_tag(tag).is_none());

    let second = SizedBox::empty().prepare().with_tag(tag);
    let second_id = second.id();
    assert_ne!(first_id, second_id);
    harness.edit_root_widget(|mut flex| {
        Flex::add_fixed(&mut flex, second);
    });
    assert_eq!(
        harness
            .render_root()
            .get_widget_with_tag(tag)
            .map(|w| w.id()),
        Some(second_id)
    );

    // Replacing a tagged widget within a single edit pass also works cleanly.
    let third = SizedBox::empty().prepare().with_tag(tag);
    let third_id = third.id();
    harness.edit_root_widget(|mut flex| {
        Flex::remove(&mut flex, 0);
        Flex::add_fixed(&mut flex, third);
    });
    assert_eq!(
        harness
            .render_root()
            .get_widget_with_tag(tag)
            .map(|w| w.id()),
        Some(third_id)
    );
}

#[test]
fn removed_parent_unregisters_descendant_tags() {
    let parent_tag = WidgetTag::named("parent");
    let child_tag = WidgetTag::named("child");

    let child = SizedBox::empty().prepare().with_tag(child_tag);
    let nested = Flex::column()
        .with_fixed(child)
        .prepare()
        .with_tag(parent_tag);
    let root = Flex::row().with_fixed(nested).prepare();

    let mut harness = TestHarness::create(test_property_set(), root);
    assert!(
        harness
            .render_root()
            .get_widget_with_tag(parent_tag)
            .is_some()
    );
    assert!(
        harness
            .render_root()
            .get_widget_with_tag(child_tag)
            .is_some()
    );

    harness.edit_root_widget(|mut flex| {
        Flex::remove(&mut flex, 0);
    });
    assert!(
        harness
            .render_root()
            .get_widget_with_tag(parent_tag)
            .is_none()
    );
    assert!(
        harness
            .render_root()
            .get_widget_with_tag(child_tag)
            .is_none()
    );

    let new_child = SizedBox::empty().prepare().with_tag(child_tag);
    let new_child_id = new_child.id();
    let new_nested = Flex::column()
        .with_fixed(new_child)
        .prepare()
        .with_tag(parent_tag);
    let new_nested_id = new_nested.id();
    harness.edit_root_widget(|mut flex| {
        Flex::add_fixed(&mut flex, new_nested);
    });
    assert_eq!(
        harness
            .render_root()
            .get_widget_with_tag(parent_tag)
            .map(|w| w.id()),
        Some(new_nested_id)
    );
    assert_eq!(
        harness
            .render_root()
            .get_widget_with_tag(child_tag)
            .map(|w| w.id()),
        Some(new_child_id)
    );
}

#[test]
fn multiple_tags_on_same_widget_are_all_unregistered() {
    let initial_tag = WidgetTag::named("initial");

    let target = SizedBox::empty().prepare().with_tag(initial_tag);
    let target_id = target.id();
    let root = Flex::row().with_fixed(target).prepare();

    let mut harness = TestHarness::create(test_property_set(), root);
    let extra_typed_tag = harness.make_tag_for_widget::<SizedBox>(target_id);
    let extra_dyn_tag = harness.make_dyn_tag_for_widget(target_id);

    assert_eq!(
        harness
            .render_root()
            .get_widget_with_tag(initial_tag)
            .map(|w| w.id()),
        Some(target_id)
    );
    assert_eq!(
        harness
            .render_root()
            .get_widget_with_tag(extra_typed_tag)
            .map(|w| w.id()),
        Some(target_id)
    );
    assert_eq!(
        harness
            .render_root()
            .get_widget_with_tag(extra_dyn_tag)
            .map(|w| w.id()),
        Some(target_id)
    );

    harness.edit_root_widget(|mut flex| {
        Flex::remove(&mut flex, 0);
    });

    assert!(
        harness
            .render_root()
            .get_widget_with_tag(initial_tag)
            .is_none()
    );
    assert!(
        harness
            .render_root()
            .get_widget_with_tag(extra_typed_tag)
            .is_none()
    );
    assert!(
        harness
            .render_root()
            .get_widget_with_tag(extra_dyn_tag)
            .is_none()
    );

    let replacement = SizedBox::empty().prepare().with_tag(initial_tag);
    let replacement_id = replacement.id();
    harness.edit_root_widget(|mut flex| {
        Flex::add_fixed(&mut flex, replacement);
    });
    assert_eq!(
        harness
            .render_root()
            .get_widget_with_tag(initial_tag)
            .map(|w| w.id()),
        Some(replacement_id)
    );
}

#[test]
#[should_panic(expected = "Could not find widget with tag '#removed' in widget tree.")]
fn edit_widget_with_tag_after_removal_panics_with_missing_tag() {
    let tag = WidgetTag::named("removed");
    let target = SizedBox::empty().prepare().with_tag(tag);
    let root = Flex::row().with_fixed(target).prepare();

    let mut harness = TestHarness::create(test_property_set(), root);
    harness.edit_root_widget(|mut flex| {
        Flex::remove(&mut flex, 0);
    });

    harness.edit_widget(tag, |_| {});
}
