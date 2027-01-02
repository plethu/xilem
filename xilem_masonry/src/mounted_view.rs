// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::collections::VecDeque;

use masonry::core::{ErasedAction, WidgetId};

use crate::core::{DynMessage, MessageCtx, MessageResult, Mut, View, ViewId, ViewPathTracker};
use crate::{GlobalMessage, ViewCtx};

/// The retained view and routing state shared by the Masonry drivers.
#[doc(hidden)]
pub struct MountedView<V, State: 'static>
where
    V: View<State, (), ViewCtx>,
{
    view: V,
    view_state: V::ViewState,
    ctx: ViewCtx,
}

impl<V, State: 'static> MountedView<V, State>
where
    V: View<State, (), ViewCtx>,
{
    pub fn build(view: V, mut ctx: ViewCtx, state: &mut State) -> (Self, V::Element) {
        let (element, view_state) = view.build(&mut ctx, state);
        (
            Self {
                view,
                view_state,
                ctx,
            },
            element,
        )
    }

    pub fn view(&self) -> &V {
        &self.view
    }

    #[cfg(feature = "testing")]
    pub(crate) fn handles_actions(&self, widget: WidgetId) -> bool {
        self.ctx.get_id_path(widget).is_some()
    }

    pub fn rebuild(&mut self, next: V, element: Mut<'_, V::Element>, state: &mut State) {
        next.rebuild(
            &self.view,
            &mut self.view_state,
            &mut self.ctx,
            element,
            state,
        );
        self.view = next;
    }

    pub fn rebuild_current(&mut self, element: Mut<'_, V::Element>, state: &mut State) {
        self.view.rebuild(
            &self.view,
            &mut self.view_state,
            &mut self.ctx,
            element,
            state,
        );
    }

    pub fn teardown(&mut self, element: Mut<'_, V::Element>) {
        self.view
            .teardown(&mut self.view_state, &mut self.ctx, element);
    }

    /// Takes pending global events in the order this view produced them.
    pub fn take_events(&mut self) -> VecDeque<GlobalMessage> {
        self.ctx.take_events()
    }

    pub fn dispatch_action(
        &mut self,
        (action, widget): (ErasedAction, WidgetId),
        element: Mut<'_, V::Element>,
        state: &mut State,
    ) -> Option<MessageResult<()>> {
        let Some(path) = self.ctx.get_id_path(widget).cloned() else {
            tracing::debug!(
                ?widget,
                "Discarding action from a widget without a view route"
            );
            return None;
        };
        Some(self.dispatch_message(path, DynMessage(action), element, state))
    }

    pub fn dispatch_message(
        &mut self,
        path: Vec<ViewId>,
        message: DynMessage,
        element: Mut<'_, V::Element>,
        state: &mut State,
    ) -> MessageResult<()> {
        let mut message = MessageCtx::new(std::mem::take(self.ctx.environment()), path, message);
        let result = self
            .view
            .message(&mut self.view_state, &mut message, element, state);
        *self.ctx.environment() = message.finish().0;
        result
    }
}
