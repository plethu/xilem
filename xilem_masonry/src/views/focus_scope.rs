// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use crate::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use crate::{Pod, ViewCtx, WidgetView};

/// Keeps the keyboard within `child` while it shows, without a widget of its own.
///
/// The first widget in it that accepts focus is focused as it appears, unless one in it asked for
/// focus itself, for example with [`focus_on_appear`](crate::style::Style::focus_on_appear). The Tab
/// key doesn't leave it, and focus returns to what had it before once `child` is gone.
///
/// If the view in it changes its type, as between the pages of a dialog, the scope stays open and the
/// new view isn't focused. Give each page a widget with `focus_on_appear`.
///
/// Use it for a dialog, and [`disabled`](crate::views::disabled()) for what the dialog covers.
///
/// # Example
///
/// ```
/// # use xilem_masonry as xilem;
/// use xilem::views::{disabled, flex_col, focus_scope, label, text_button, zstack};
/// # use xilem::WidgetView;
///
/// # fn view(asking: &mut bool) -> impl WidgetView<bool> + use<> {
/// zstack((
///     disabled(*asking, text_button("Leave", |asking: &mut bool| *asking = true)),
///     asking.then(|| {
///         focus_scope(flex_col((
///             label("Leave without saving?"),
///             text_button("Stay", |asking: &mut bool| *asking = false),
///         )))
///     }),
/// ))
/// # }
/// ```
pub fn focus_scope<V>(child: V) -> FocusScope<V> {
    FocusScope { child }
}

/// The [`View`] created by [`focus_scope`].
#[must_use = "View values do nothing unless provided to Xilem."]
pub struct FocusScope<V> {
    child: V,
}

impl<V> ViewMarker for FocusScope<V> {}
impl<State, Action, V> View<State, Action, ViewCtx> for FocusScope<V>
where
    State: 'static,
    Action: 'static,
    V: WidgetView<State, Action>,
{
    type Element = Pod<V::Widget>;
    type ViewState = V::ViewState;

    fn build(&self, ctx: &mut ViewCtx, app_state: &mut State) -> (Self::Element, Self::ViewState) {
        let (mut pod, child_state) = self.child.build(ctx, app_state);
        pod.new_widget.options.focus_scope = true;
        (pod, child_state)
    }

    fn rebuild(
        &self,
        prev: &Self,
        view_state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        element: Mut<'_, Self::Element>,
        app_state: &mut State,
    ) {
        self.child
            .rebuild(&prev.child, view_state, ctx, element, app_state);
    }

    fn teardown(
        &self,
        view_state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        element: Mut<'_, Self::Element>,
    ) {
        self.child.teardown(view_state, ctx, element);
    }

    fn message(
        &self,
        view_state: &mut Self::ViewState,
        message: &mut MessageCtx,
        element: Mut<'_, Self::Element>,
        app_state: &mut State,
    ) -> MessageResult<Action> {
        self.child.message(view_state, message, element, app_state)
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::focus_scope;
    use crate::testing::ViewHarness;
    use crate::views::{disabled, flex_col, text_button};

    #[test]
    fn a_form_that_is_disabled_while_it_saves_gets_the_focus_back() {
        let mut mounted = ViewHarness::new(false, |saving: &mut bool| {
            disabled(
                *saving,
                focus_scope(flex_col((text_button("Save", |saving: &mut bool| {
                    *saving = true;
                }),))),
            )
        });
        mounted.settle();
        let save = mounted.get("Save");
        let save_id = mounted.harness().get_widget(save).id();
        assert_eq!(mounted.harness().focused_widget_id(), Some(save_id));

        mounted.harness_mut().accessibility_click_on(save);
        mounted.settle();
        assert_eq!(mounted.harness().focused_widget_id(), None);

        *mounted.state_mut() = false;
        mounted.settle();
        assert_eq!(mounted.harness().focused_widget_id(), Some(save_id));
    }
}
