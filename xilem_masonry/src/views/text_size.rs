// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Restore the theme size when a view drops its explicit text size.

use std::mem::discriminant;

use masonry::core::{StyleProperty, WidgetMut};
use masonry::widgets::{Label, TextArea};

pub(super) fn update_label(label: &mut WidgetMut<'_, Label>, size: Option<f32>) {
    if let Some(size) = size {
        Label::insert_style(label, StyleProperty::FontSize(size));
    } else {
        Label::remove_style(label, discriminant(&StyleProperty::FontSize(0.0)));
    }
}

pub(super) fn update_area<const EDITABLE: bool>(
    area: &mut WidgetMut<'_, TextArea<EDITABLE>>,
    size: Option<f32>,
) {
    if let Some(size) = size {
        TextArea::insert_style(area, StyleProperty::FontSize(size));
    } else {
        TextArea::remove_style(area, discriminant(&StyleProperty::FontSize(0.0)));
    }
}

#[cfg(test)]
mod tests {
    use masonry::testing::TestHarness;
    use masonry::theme::{default_property_set, set_default_text_size};
    use masonry::widgets::Flex;

    use crate::core::View;
    use crate::test_util::view_ctx;
    use crate::views::{checkbox, flex_col, label, prose};

    #[test]
    fn text_views_restore_theme_size_when_rebuilt_without_an_override() {
        let view = |explicit| {
            let heading = label("Heading");
            let choice = checkbox("Show subtitles", true, |_: &mut (), _| {});
            let paragraph = prose("Changes apply to this player.");
            let (heading, choice, paragraph) = if explicit {
                (
                    heading.text_size(15.0),
                    choice.text_size(15.0),
                    paragraph.text_size(15.0),
                )
            } else {
                (heading, choice, paragraph)
            };
            flex_col((heading, choice, paragraph))
        };

        let mut ctx = view_ctx();
        let first = view(true);
        let (pod, mut view_state) = View::<(), (), _>::build(&first, &mut ctx, &mut ());
        let mut theme = default_property_set();
        set_default_text_size(&mut theme, 30.0);
        let mut harness = TestHarness::create_with_size(theme, pod.new_widget, (440, 180));
        let heights = |harness: &TestHarness<Flex>| -> Vec<f64> {
            harness
                .root_widget()
                .children()
                .into_iter()
                .map(|child| child.ctx().border_box().height())
                .collect()
        };
        let explicit = heights(&harness);
        let second = view(false);
        harness.edit_root_widget(|root| {
            View::<(), (), _>::rebuild(&second, &first, &mut view_state, &mut ctx, root, &mut ());
        });
        let themed = heights(&harness);
        assert_eq!(themed.len(), 3);
        for (index, (before, after)) in explicit.iter().zip(&themed).enumerate() {
            assert!(after > before, "view {index}: {before} -> {after}");
        }
    }
}
