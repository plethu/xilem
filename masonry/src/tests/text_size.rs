// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::mem::discriminant;
use std::num::NonZeroUsize;
use std::sync::Arc;

use crate::core::{DefaultProperties, StyleProperty, Widget, WidgetTag};
use crate::layout::AsUnit;
use crate::properties::types::CrossAxisAlignment;
use crate::properties::{Dimensions, LineBreaking, Padding, TextSize};
use crate::testing::{TestHarness, TestHarnessParams, assert_render_snapshot};
use crate::theme::{TEXT_SIZE_NORMAL, set_default_text_size, test_property_set};
use crate::widgets::{Button, Checkbox, Flex, Label, ProgressBar, Prose, TextArea, TextInput};

fn theme_with_text_size(size: f32) -> DefaultProperties {
    let mut theme = test_property_set();
    set_default_text_size(&mut theme, size);
    theme
}

#[test]
fn controls_follow_live_default_text_size() {
    let input_tag = WidgetTag::unique();
    let explicit_tag = WidgetTag::unique();
    let root = Flex::column()
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .with_fixed(Label::new("Game settings").prepare())
        .with_fixed(Button::with_text("Resume game").prepare())
        .with_fixed(Checkbox::new(true, "Show subtitles").prepare())
        .with_fixed(
            ProgressBar::new(Some(0.64))
                .prepare()
                .with_props(Dimensions::width(260.px())),
        )
        .with_fixed(
            TextInput::new("")
                .with_placeholder("Player name")
                .prepare()
                .with_tag(input_tag)
                .with_props(Dimensions::width(260.px())),
        )
        .with_fixed(
            TextInput::new("Player one")
                .prepare()
                .with_props(Dimensions::width(260.px())),
        )
        .with_fixed(
            TextInput::new("seven!!")
                .with_protected(true)
                .prepare()
                .with_props(Dimensions::width(260.px())),
        )
        .with_fixed(
            Prose::new("Changes apply to this player. You can adjust text size at any time.")
                .prepare()
                .with_props(Dimensions::width(300.px())),
        )
        .with_fixed(
            Label::new("Fixed-size caption")
                .with_style(StyleProperty::FontSize(TEXT_SIZE_NORMAL))
                .prepare()
                .with_tag(explicit_tag),
        )
        .prepare()
        .with_props(Padding::all(16.px()));

    let window_height = 536;
    let params = TestHarnessParams::default()
        .with_size((364, window_height))
        .with_max_screenshot_size(32 * TestHarnessParams::KIBIBYTE);
    let mut harness = TestHarness::create_with(test_property_set(), root, params);
    let control_heights = |harness: &TestHarness<Flex>| -> Vec<f64> {
        harness
            .root_widget()
            .children()
            .into_iter()
            .map(|child| child.ctx().border_box().height())
            .collect()
    };
    let check_placeholder = |harness: &TestHarness<Flex>| {
        let children = harness.get_widget(input_tag).children();
        assert_eq!(
            children[0].ctx().content_box().height(),
            children[1].ctx().content_box().height()
        );
    };
    let standard = control_heights(&harness);
    check_placeholder(&harness);
    assert_render_snapshot!(harness, "default_text_size_15");

    harness.set_default_properties(Arc::new(theme_with_text_size(28.0)));
    let _ = harness.redraw();
    let large = control_heights(&harness);
    for (index, (before, after)) in standard.iter().zip(&large).enumerate() {
        if index == standard.len() - 1 {
            assert_eq!(before, after, "fixed-size caption");
        } else {
            assert!(after > before, "control {index}: {before} -> {after}");
        }
    }
    check_placeholder(&harness);
    let caption = harness.get_widget(explicit_tag);
    let caption_bounds = caption
        .ctx()
        .window_transform()
        .transform_rect_bbox(caption.ctx().border_box());
    assert!(caption_bounds.y1 <= f64::from(window_height));
    assert_render_snapshot!(harness, "default_text_size_28");

    harness.edit_widget(explicit_tag, |mut label| {
        label.insert_prop(TextSize(20.0));
        let old = Label::remove_style(&mut label, discriminant(&StyleProperty::FontSize(0.0)));
        assert!(matches!(
            old,
            Some(StyleProperty::FontSize(TEXT_SIZE_NORMAL))
        ));
    });
    let _ = harness.redraw();
    let local = control_heights(&harness);
    assert!(local.last() > standard.last());
    assert!(local.last() < large.first());
    harness.edit_widget(explicit_tag, |mut label| {
        label.remove_prop::<TextSize>();
    });
    let _ = harness.redraw();
    assert_eq!(control_heights(&harness).last(), large.first());

    harness.set_default_properties(Arc::new(test_property_set()));
    let _ = harness.redraw();
    assert_eq!(control_heights(&harness), standard);
    check_placeholder(&harness);
}

#[test]
fn font_size_mutations_only_return_explicit_styles() {
    use crate::parley::StyleProperty::FontSize;

    let key = discriminant(&StyleProperty::FontSize(0.0));
    let (label, old) = Label::new("Label").try_with_style(FontSize(TEXT_SIZE_NORMAL));
    assert!(old.is_none());
    let mut harness = TestHarness::create(theme_with_text_size(28.0), label.prepare());
    harness.edit_root_widget(|mut label| {
        let previous = Label::insert_style(&mut label, FontSize(20.0));
        assert!(matches!(previous, Some(FontSize(TEXT_SIZE_NORMAL))));
        assert!(matches!(
            Label::remove_style(&mut label, key),
            Some(FontSize(20.0))
        ));
        assert!(Label::remove_style(&mut label, key).is_none());
    });

    let (area, old) = TextArea::new_editable("Field").try_with_style(FontSize(TEXT_SIZE_NORMAL));
    assert!(old.is_none());
    let mut harness = TestHarness::create(theme_with_text_size(28.0), area.prepare());
    harness.edit_root_widget(|mut area| {
        let previous = TextArea::insert_style(&mut area, FontSize(20.0));
        assert!(matches!(previous, Some(FontSize(TEXT_SIZE_NORMAL))));
        assert!(matches!(
            TextArea::remove_style(&mut area, key),
            Some(FontSize(20.0))
        ));
        assert!(TextArea::remove_style(&mut area, key).is_none());
    });
    harness.edit_root_widget(|mut area| {
        assert!(TextArea::insert_style(&mut area, FontSize(28.0)).is_none());
    });
}

#[test]
fn resizing_a_line_capped_label_recomputes_the_ellipsis() {
    let label = Label::new("Return to the game settings menu")
        .with_max_lines(NonZeroUsize::new(1))
        .prepare()
        .with_props(LineBreaking::WordWrap);
    let mut harness = TestHarness::create_with_size(test_property_set(), label, (156, 72));
    let standard = harness.root_widget().displayed_text().to_owned();
    assert!(standard.ends_with('…'));

    harness.set_default_properties(Arc::new(theme_with_text_size(30.0)));
    let _ = harness.redraw();
    let label = harness.root_widget();
    let large = label.displayed_text();
    assert!(large.ends_with('…'));
    assert!(
        large.len() < standard.len(),
        "{large:?} should show less than {standard:?}"
    );

    harness.set_default_properties(Arc::new(test_property_set()));
    let _ = harness.redraw();
    assert_eq!(harness.root_widget().displayed_text(), standard);
}

#[test]
fn resizing_editable_text_keeps_caret_selection_and_focus() {
    for protected in [false, true] {
        let tag = WidgetTag::unique();
        let area = TextArea::new_editable("Player")
            .with_protected(protected)
            .prepare()
            .with_tag(tag);
        let mut harness = TestHarness::create(
            theme_with_text_size(18.0),
            Flex::column().with_fixed(area).prepare(),
        );
        harness.focus_on(tag);
        let ime_height = |harness: &TestHarness<Flex>| harness.ime_rect().1.height;
        let height =
            |harness: &TestHarness<Flex>| harness.get_widget(tag).ctx().content_box().height();

        for (theme_size, anchor, focus) in [(34.0, 3, 3), (24.0, 1, 5)] {
            harness.edit_widget(tag, |mut area| {
                TextArea::select_byte_range(&mut area, anchor, focus);
            });
            let _ = harness.redraw();
            let previous_height = height(&harness);
            let previous_ime_height = ime_height(&harness);

            harness.set_default_properties(Arc::new(theme_with_text_size(theme_size)));
            let _ = harness.redraw();

            assert_eq!(
                harness.focused_widget_id(),
                Some(harness.get_widget(tag).id())
            );
            assert_ne!(height(&harness), previous_height);
            assert_ne!(ime_height(&harness), previous_ime_height);
            let node = harness.access_node(tag).unwrap();
            let selection = node.data().text_selection().unwrap();
            assert_eq!(selection.anchor.character_index, anchor);
            assert_eq!(selection.focus.character_index, focus);
        }

        let themed_height = height(&harness);
        harness.edit_widget(tag, |mut area| {
            TextArea::insert_style(&mut area, StyleProperty::FontSize(TEXT_SIZE_NORMAL));
        });
        let _ = harness.redraw();
        assert!(height(&harness) < themed_height);
        harness.edit_widget(tag, |mut area| {
            TextArea::retain_styles(&mut area, |style| {
                !matches!(style, StyleProperty::FontSize(_))
            });
        });
        let _ = harness.redraw();
        assert_eq!(height(&harness), themed_height);
    }
}
