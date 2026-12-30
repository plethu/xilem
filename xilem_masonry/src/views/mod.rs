// Copyright 2024 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Views for the widgets which are built-in to Masonry. These are the primitives your Xilem app's view tree will generally be constructed from.

mod badge;
mod badged;
mod button;
mod canvas;
mod checkbox;
mod collapse_panel;
mod disabled;
mod divider;
mod flex;
mod focus;
mod focus_scope;
mod grid;
mod image;
mod indexed_stack;
mod keyed_flex;
mod label;
mod passthrough;
mod portal;
mod progress_bar;
mod prop;
mod prose;
mod radio_button;
mod radio_group;
mod resize_observer;
mod row_or_column;
mod sized_box;
mod slider;
mod spinner;
mod split;
mod svg;
mod switch;
mod task;
mod text_input;
mod transform;
mod virtual_scroll;
mod worker;
mod zstack;

pub use self::badge::*;
pub use self::badged::*;
pub use self::button::*;
pub use self::canvas::*;
pub use self::checkbox::*;
pub use self::collapse_panel::*;
pub use self::disabled::*;
pub use self::divider::*;
pub use self::flex::*;
pub use self::focus::*;
pub use self::focus_scope::*;
pub use self::grid::*;
pub use self::image::*;
pub use self::indexed_stack::*;
pub use self::keyed_flex::*;
pub use self::label::*;
pub use self::passthrough::*;
pub use self::portal::*;
pub use self::progress_bar::*;
pub use self::prop::*;
pub use self::prose::*;
pub use self::radio_button::*;
pub use self::radio_group::*;
pub use self::resize_observer::*;
pub use self::row_or_column::*;
pub use self::sized_box::*;
pub use self::slider::*;
pub use self::spinner::*;
pub use self::split::*;
pub use self::svg::*;
pub use self::switch::*;
pub use self::task::*;
pub use self::text_input::*;
pub use self::transform::*;
pub use self::virtual_scroll::*;
pub use self::worker::*;
pub use self::zstack::*;

#[cfg(test)]
mod tests {
    use masonry::testing::TestHarness;
    use masonry::theme::{default_property_set, set_default_text_size};
    use masonry::widgets::Flex;

    use super::{checkbox, flex_col, label, prose};
    use crate::core::View;
    use crate::test_util::view_ctx;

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
