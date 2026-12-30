// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use crate::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use crate::{Pod, ViewCtx, WidgetView};

/// Disables `child` and everything inside it while `disabled` is true, without a widget of its own.
///
/// A disabled widget takes no pointer or keyboard input, leaves the focus chain and tells
/// assistive technology it is unavailable, and so do its descendants. Use it for the content
/// behind a modal surface, which keeps its layout but offers none of its controls. To also keep
/// that content from assistive technology, add
/// [`accessibility_hidden`](crate::accessibility::Accessibility::accessibility_hidden).
///
/// Controls with their own `disabled` builder, such as [`checkbox`](fn@crate::views::checkbox),
/// set the same state: use one or the other on a given view.
///
/// # Example
///
/// ```
/// # use xilem_masonry as xilem;
/// use xilem::views::{disabled, flex_col, label};
/// # use xilem::WidgetView;
///
/// # fn view(dialog_open: bool) -> impl WidgetView<()> {
/// disabled(dialog_open, flex_col((label("Scene one"), label("Scene two"))))
/// # }
/// ```
pub fn disabled<V>(disabled: bool, child: V) -> Disabled<V> {
    Disabled { disabled, child }
}

/// The [`View`] created by [`disabled`].
#[must_use = "View values do nothing unless provided to Xilem."]
pub struct Disabled<V> {
    disabled: bool,
    child: V,
}

impl<V> ViewMarker for Disabled<V> {}
impl<State, Action, V> View<State, Action, ViewCtx> for Disabled<V>
where
    State: 'static,
    Action: 'static,
    V: WidgetView<State, Action>,
{
    type Element = Pod<V::Widget>;
    type ViewState = V::ViewState;

    fn build(&self, ctx: &mut ViewCtx, app_state: &mut State) -> (Self::Element, Self::ViewState) {
        let (mut pod, child_state) = self.child.build(ctx, app_state);
        pod.new_widget.options.disabled = self.disabled;
        (pod, child_state)
    }

    fn rebuild(
        &self,
        prev: &Self,
        view_state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        app_state: &mut State,
    ) {
        self.child.rebuild(
            &prev.child,
            view_state,
            ctx,
            element.reborrow_mut(),
            app_state,
        );
        if self.disabled != prev.disabled {
            element.ctx.set_disabled(self.disabled);
        }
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

#[cfg(test)]
mod tests {
    use masonry::accesskit::{NodeId, Role, TreeId};
    use masonry::core::{NewWidget, WidgetId};
    use masonry::testing::TestHarness;
    use masonry::theme::default_property_set;
    use masonry::widgets::Flex;

    use super::disabled;
    use crate::accessibility::Accessibility as _;
    use crate::core::View;
    use crate::test_util::view_ctx;
    use crate::views::{flex_col, label};

    #[test]
    fn content_behind_a_modal_is_disabled_and_enabled_again() {
        let covered = |open: bool| {
            disabled(open, flex_col((label("Scene one"),)))
                .accessibility_role(Role::Group)
                .accessibility_hidden(open)
        };
        let mut ctx = view_ctx();
        let open = covered(true);
        let (pod, mut view_state) = View::<(), (), _>::build(&open, &mut ctx, &mut ());
        let id = pod.new_widget.id();
        let mut harness = TestHarness::create(
            default_property_set(),
            NewWidget::new(Flex::column().with_fixed(pod.new_widget)),
        );
        let _ = harness.render();
        assert!(harness.get_widget_with_id(id).ctx().is_disabled());
        let label_id = harness.get_widget_with_id(id).children()[0].id();
        assert!(harness.get_widget_with_id(label_id).ctx().is_disabled());
        assert!(
            is_hidden(&harness, id),
            "covered content is kept from assistive technology"
        );

        let closed = covered(false);
        harness.edit_widget_with_id(id, |mut element| {
            View::<(), (), _>::rebuild(
                &closed,
                &open,
                &mut view_state,
                &mut ctx,
                element.downcast::<Flex>(),
                &mut (),
            );
        });
        let _ = harness.render();
        assert!(!harness.get_widget_with_id(id).ctx().is_disabled());
        assert!(!harness.get_widget_with_id(label_id).ctx().is_disabled());
        assert!(!is_hidden(&harness, id));
    }

    fn is_hidden(harness: &TestHarness<Flex>, id: WidgetId) -> bool {
        harness
            .access_tree()
            .state()
            .node_by_tree_local_id(NodeId(id.to_raw()), TreeId::ROOT)
            .unwrap()
            .is_hidden()
    }
}
