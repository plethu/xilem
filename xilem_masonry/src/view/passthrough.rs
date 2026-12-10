// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use masonry::properties::Dimensions;
use masonry::widgets;

use crate::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use crate::{Pod, ViewCtx, WidgetView};

/// Hosts `child` in a box with no layout, drawing or semantics of its own.
///
/// The box measures as its child does, passing on whatever its parent asks, so a child that
/// stretches in a flex row still stretches. Use it to give a region properties without changing
/// the child, such as making a pane a named group with
/// [`Accessibility`](crate::accessibility::Accessibility) while the pane keeps its own role:
///
/// ```
/// # use xilem_masonry as xilem;
/// use xilem::accessibility::Accessibility as _;
/// use xilem::masonry::accesskit::Role;
/// use xilem::view::{label, passthrough, portal};
/// # use xilem::WidgetView;
///
/// # fn view() -> impl WidgetView<()> {
/// passthrough(portal(label("Notes")))
///     .accessibility_role(Role::Group)
///     .accessible_label("Notes pane")
/// # }
/// ```
pub fn passthrough<V>(child: V) -> Passthrough<V> {
    Passthrough { child }
}

/// The [`View`] created by [`passthrough`].
#[must_use = "View values do nothing unless provided to Xilem."]
pub struct Passthrough<V> {
    child: V,
}

impl<V> ViewMarker for Passthrough<V> {}
impl<State, Action, V> View<State, Action, ViewCtx> for Passthrough<V>
where
    State: 'static,
    Action: 'static,
    V: WidgetView<State, Action>,
{
    type Element = Pod<widgets::Passthrough>;
    type ViewState = V::ViewState;

    fn build(&self, ctx: &mut ViewCtx, app_state: &mut State) -> (Self::Element, Self::ViewState) {
        let (child, child_state) = self.child.build(ctx, app_state);
        // Max preferred size passes the question of size on to the child.
        let pod = Pod::new_with_props(widgets::Passthrough::new(child.new_widget), Dimensions::MAX);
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
        let mut child = widgets::Passthrough::child_mut(&mut element);
        self.child
            .rebuild(&prev.child, view_state, ctx, child.downcast(), app_state);
    }

    fn teardown(
        &self,
        view_state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
    ) {
        let mut child = widgets::Passthrough::child_mut(&mut element);
        self.child.teardown(view_state, ctx, child.downcast());
    }

    fn message(
        &self,
        view_state: &mut Self::ViewState,
        message: &mut MessageCtx,
        mut element: Mut<'_, Self::Element>,
        app_state: &mut State,
    ) -> MessageResult<Action> {
        let mut child = widgets::Passthrough::child_mut(&mut element);
        self.child
            .message(view_state, message, child.downcast(), app_state)
    }
}

#[cfg(test)]
mod tests {
    use masonry::accesskit::{NodeId, Role, TreeId};
    use masonry::core::WidgetId;
    use masonry::testing::TestHarness;
    use masonry::theme::default_property_set;
    use masonry::widgets::Flex;

    use super::passthrough;
    use crate::WidgetView;
    use crate::accessibility::Accessibility as _;
    use crate::core::View;
    use crate::test_util::view_ctx;
    use crate::view::{FlexExt as _, flex_row, label, portal};

    /// Mounts `view` and returns the harness and the id of its first child widget.
    fn mount(view: impl WidgetView<(), Widget = Flex>) -> (TestHarness<Flex>, WidgetId) {
        let mut ctx = view_ctx();
        let (pod, _) = View::<(), (), _>::build(&view, &mut ctx, &mut ());
        let harness =
            TestHarness::create_with_size(default_property_set(), pod.new_widget, (300, 100));
        let id = harness.root_widget().children()[0].id();
        (harness, id)
    }

    #[test]
    fn a_wrapped_child_lays_out_as_it_would_unwrapped() {
        let (bare, bare_id) = mount(flex_row((portal(label("Notes")).flex(1.),)));
        let (wrapped, wrapper_id) =
            mount(flex_row((passthrough(portal(label("Notes"))).flex(1.),)));
        let wrapped_child = wrapped.get_widget_with_id(wrapper_id).children()[0].id();
        let size = |harness: &TestHarness<Flex>, id| {
            harness.get_widget_with_id(id).ctx().border_box().size()
        };
        assert_eq!(size(&wrapped, wrapped_child), size(&bare, bare_id));
        assert_eq!(size(&wrapped, wrapper_id), size(&bare, bare_id));
    }

    #[test]
    fn the_box_takes_properties_and_its_child_keeps_its_role() {
        let (harness, wrapper) = mount(flex_row((passthrough(portal(label("Notes")))
            .accessibility_role(Role::Group)
            .accessible_label("Notes pane"),)));
        let child = harness.get_widget_with_id(wrapper).children()[0].id();
        let node = |id: WidgetId| {
            harness
                .access_tree()
                .state()
                .node_by_tree_local_id(NodeId(id.to_raw()), TreeId::ROOT)
                .unwrap()
        };
        assert_eq!(node(wrapper).role(), Role::Group);
        assert_eq!(node(wrapper).label().as_deref(), Some("Notes pane"));
        assert_eq!(node(child).role(), Role::ScrollView);
    }
}
