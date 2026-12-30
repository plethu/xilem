// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use crate::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use crate::{Pod, ViewCtx, WidgetView};

/// Marks `child` as a snap area, without a widget of its own.
///
/// A [`portal`](crate::views::portal()) around it then comes to rest where `child` starts rather than
/// partway through it. Mark each row of a list, and a group of rows to have its start shown along
/// with them.
///
/// # Example
///
/// ```
/// # use xilem_masonry as xilem;
/// use xilem::views::{flex_col, label, portal, snap_area};
/// use xilem::WidgetView;
/// use masonry::layout::AsUnit;
/// use masonry::properties::ScrollHint;
///
/// # fn view() -> impl WidgetView<()> {
/// portal(flex_col(
///     (0..100)
///         .map(|row| snap_area(label(format!("Row {row}"))))
///         .collect::<Vec<_>>(),
/// ))
/// .prop(ScrollHint { length: 16.px() })
/// # }
/// ```
pub fn snap_area<V>(child: V) -> SnapArea<V> {
    SnapArea { child }
}

/// The [`View`] created by [`snap_area`].
#[must_use = "View values do nothing unless provided to Xilem."]
pub struct SnapArea<V> {
    child: V,
}

impl<V> ViewMarker for SnapArea<V> {}
impl<State, Action, V> View<State, Action, ViewCtx> for SnapArea<V>
where
    State: 'static,
    Action: 'static,
    V: WidgetView<State, Action>,
{
    type Element = Pod<V::Widget>;
    type ViewState = V::ViewState;

    fn build(&self, ctx: &mut ViewCtx, app_state: &mut State) -> (Self::Element, Self::ViewState) {
        let (mut pod, child_state) = self.child.build(ctx, app_state);
        pod.new_widget = pod.new_widget.with_snap_area(true);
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
