// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Mounting a view without a window, for tests and offscreen rendering.
//!
//! [`ViewHarness`] builds an app's view from its state in Masonry's [`TestHarness`], delivers the
//! actions its widgets emit and the messages its tasks send, and rebuilds as an app would. Drive
//! it through [`harness`](ViewHarness::harness), find controls by the name assistive technology
//! hears, and render frames at any size and scale.

use std::collections::VecDeque;
use std::fmt::Debug;
use std::sync::{Arc, Mutex, PoisonError};

use masonry::core::{Widget, WidgetId, WidgetRef, WidgetTag};
use masonry::testing::{TestHarness, TestHarnessParams};
use masonry::theme::default_property_set;
use masonry::widgets::Passthrough;

use crate::core::{
    DynMessage, MessageCtx, MessageResult, ProxyError, RawProxy, SendMessage, View, ViewId,
    ViewPathTracker,
};
use crate::masonry_root::MasonryRootState;
use crate::{MasonryRoot, ViewCtx, WidgetView};

/// Messages a view's tasks and workers sent, waiting for [`ViewHarness::settle`].
type Outbox = Arc<Mutex<VecDeque<(Arc<[ViewId]>, SendMessage)>>>;

/// A proxy that keeps messages for the harness to deliver.
#[derive(Debug)]
struct QueueProxy(Outbox);

impl RawProxy for QueueProxy {
    fn send_message(&self, path: Arc<[ViewId]>, message: SendMessage) -> Result<(), ProxyError> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back((path, message));
        Ok(())
    }

    fn dyn_debug(&self) -> &dyn Debug {
        self
    }
}

/// An app's view mounted without a window.
///
/// `logic` builds the view from the state, as the function given to `Xilem::new_simple` does.
/// Widget actions and task messages change the state only when [`settle`](Self::settle) delivers
/// them, which then rebuilds the view, so a test sees each step's result.
///
/// # Example
///
/// ```
/// # use xilem_masonry as xilem;
/// use xilem::testing::ViewHarness;
/// use xilem::view::{button, label};
///
/// let mut mounted = ViewHarness::new(0_u32, |count: &mut u32| {
///     button(label(format!("Pressed {count} times")), |count: &mut u32| *count += 1)
/// });
/// let press = mounted.find_by_name("Pressed 0 times").expect("the button is mounted");
/// mounted.harness().accessibility_click_on(press);
/// mounted.settle();
/// assert_eq!(*mounted.state(), 1);
/// assert!(mounted.find_by_name("Pressed 1 times").is_some());
/// ```
pub struct ViewHarness<State: 'static, Logic> {
    state: State,
    logic: Logic,
    view: MasonryRoot<State>,
    view_state: MasonryRootState,
    ctx: ViewCtx,
    harness: TestHarness<Passthrough>,
    outbox: Outbox,
}

impl<State, Logic, V> ViewHarness<State, Logic>
where
    State: 'static,
    Logic: FnMut(&mut State) -> V,
    V: WidgetView<State>,
{
    /// Mounts the view `logic` builds from `state`, at the harness's default window size.
    pub fn new(state: State, logic: Logic) -> Self {
        Self::with_params(state, logic, TestHarnessParams::default())
    }

    /// Mounts the view `logic` builds from `state`, in a window with the given size, scale and
    /// background.
    pub fn with_params(mut state: State, mut logic: Logic, params: TestHarnessParams) -> Self {
        let outbox = Outbox::default();
        // Tasks and workers run on their own thread, as in an app, and send their messages to
        // the outbox for `settle` to deliver.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a one-worker runtime builds");
        let mut ctx = ViewCtx::new(Arc::new(QueueProxy(outbox.clone())), Arc::new(runtime));
        let view = MasonryRoot::new(logic(&mut state));
        let (root, view_state) = view.build(&mut ctx, &mut state);
        let harness = TestHarness::create_with(default_property_set(), root.0.new_widget, params);
        Self {
            state,
            logic,
            view,
            view_state,
            ctx,
            harness,
            outbox,
        }
    }

    /// The app state.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Changes the app state from outside the view, as a loaded file or a timer would, and
    /// rebuilds the view.
    pub fn edit_state(&mut self, edit: impl FnOnce(&mut State)) {
        edit(&mut self.state);
        self.run_logic();
    }

    /// The Masonry harness the view is mounted in, to send input, inspect widgets and render.
    ///
    /// Input changes nothing until [`settle`](Self::settle) delivers the actions it causes.
    pub fn harness(&mut self) -> &mut TestHarness<Passthrough> {
        &mut self.harness
    }

    /// Delivers every pending widget action and task message, rebuilding after each, until none
    /// remain.
    ///
    /// Tasks and workers run on another thread, so only the messages they have already sent are
    /// delivered.
    pub fn settle(&mut self) {
        loop {
            if let Some((action, widget)) = self.harness.pop_action_erased() {
                let Some(path) = self.ctx.get_id_path(widget).cloned() else {
                    tracing::error!("an action came from a widget no view built");
                    continue;
                };
                self.deliver(path, DynMessage(action));
            } else if let Some((path, message)) = self.next_message() {
                self.deliver(Vec::from(&*path), message.into());
            } else {
                return;
            }
        }
    }

    /// The control assistive technology names `name`, if one is shown.
    ///
    /// Content hidden from assistive technology is not searched. With several matches, the
    /// first in reading order is found.
    pub fn find_by_name(&mut self, name: &str) -> Option<WidgetTag<dyn Widget>> {
        let _ = self.harness.render();
        let root = self.harness.access_tree().state().root();
        let mut pending = vec![root];
        let mut found = None;
        while let Some(node) = pending.pop() {
            if node.is_hidden() {
                continue;
            }
            // Named as AccessKit's platform adapters name it: a label by its text,
            // anything else by its label or what labels it.
            let node_name = if node.label_comes_from_value() {
                node.value()
            } else {
                node.label()
            };
            if node_name.as_deref() == Some(name) {
                let id: u128 = node.id().into();
                // The local half of a node id is the id of the widget that built it.
                found = Some((id >> 64) as u64);
                break;
            }
            let mut children: Vec<_> = node.children().collect();
            children.reverse();
            pending.extend(children);
        }
        let id = find_widget(self.harness.root_widget().as_dyn(), found?)?;
        Some(self.harness.make_dyn_tag_for_widget(id))
    }

    fn next_message(&self) -> Option<(Arc<[ViewId]>, SendMessage)> {
        self.outbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_front()
    }

    fn deliver(&mut self, path: Vec<ViewId>, message: DynMessage) {
        let mut message_ctx =
            MessageCtx::new(std::mem::take(self.ctx.environment()), path, message);
        let result = self.view.message(
            &mut self.view_state,
            &mut message_ctx,
            self.harness.render_root(),
            &mut self.state,
        );
        let (environment, _, _) = message_ctx.finish();
        *self.ctx.environment() = environment;
        match result {
            MessageResult::Action(()) => self.run_logic(),
            MessageResult::RequestRebuild => {
                self.view.rebuild(
                    &self.view,
                    &mut self.view_state,
                    &mut self.ctx,
                    self.harness.render_root(),
                    &mut self.state,
                );
            }
            MessageResult::Nop | MessageResult::Stale => {}
        }
    }

    fn run_logic(&mut self) {
        let next = MasonryRoot::new((self.logic)(&mut self.state));
        next.rebuild(
            &self.view,
            &mut self.view_state,
            &mut self.ctx,
            self.harness.render_root(),
            &mut self.state,
        );
        self.view = next;
    }
}

/// The widget under `widget` whose raw id is `raw`.
fn find_widget(widget: WidgetRef<'_, dyn Widget>, raw: u64) -> Option<WidgetId> {
    if widget.id().to_raw() == raw {
        return Some(widget.id());
    }
    widget
        .children()
        .into_iter()
        .find_map(|child| find_widget(child, raw))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::ViewHarness;
    use crate::accessibility::Accessibility as _;
    use crate::core::fork;
    use crate::view::{flex_col, label, task};

    #[test]
    fn content_hidden_from_assistive_technology_is_not_found() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| {
            flex_col((
                label("Shown"),
                label("Decoration").accessibility_hidden(true),
            ))
        });
        assert!(mounted.find_by_name("Shown").is_some());
        assert!(mounted.find_by_name("Decoration").is_none());
    }

    #[test]
    fn a_task_message_reaches_the_state_when_settled() {
        let mut mounted = ViewHarness::new(0_u32, |count: &mut u32| {
            fork(
                label(format!("Loaded {count}")),
                task(
                    |proxy, _: &mut u32| async move {
                        drop(proxy.message(7_u32));
                    },
                    |count: &mut u32, loaded: u32| *count = loaded,
                ),
            )
        });
        // The task runs on the harness's runtime thread, so wait for its message to be sent.
        let deadline = Instant::now() + Duration::from_secs(5);
        while *mounted.state() != 7 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            mounted.settle();
        }
        assert_eq!(*mounted.state(), 7);
        assert!(mounted.find_by_name("Loaded 7").is_some());
    }
}
