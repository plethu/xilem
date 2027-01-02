// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::collections::VecDeque;
use std::fmt::{self, Debug};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, PoisonError};
#[cfg(feature = "testing")]
use std::{sync::Condvar, time::Duration};

use masonry::app::RenderRoot;
use masonry::core::{ErasedAction, NewWidget, WidgetId};
use masonry::widgets::Passthrough;

use crate::core::{MessageResult, ProxyError, RawProxy, SendMessage, ViewId};
use crate::{GlobalMessage, MasonryRoot, MountedView, ViewCtx, WidgetView};

/// Work done by a call to [`ViewDriver::settle`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DriveResult {
    /// The number of widget actions and task messages taken from the queues.
    pub processed: usize,
    /// The number routed to the view, including messages the view found stale.
    pub delivered: usize,
    /// The work limit was reached. Call settle again to check for remaining work.
    pub limit_reached: bool,
}

/// Drives a Xilem view tree in a host-owned Masonry [`RenderRoot`].
///
/// Queue the root's action signals in order and feed them to [`Self::settle`]. A task's
/// proxy queues its messages and wakes the host. The host handles all other signals,
/// input dispatch, focus, timers, and redraw.
///
/// Use the same render root for the lifetime of the driver. Call [`Self::teardown`] before
/// discarding that root to run the view's teardown hooks. Hosts that process requests
/// can use [`Self::take_events`] and [`Self::teardown_with_events`].
///
/// ```
/// use std::{cell::RefCell, collections::VecDeque, num::NonZeroUsize, rc::Rc, sync::Arc};
/// use xilem_masonry::ViewDriver;
/// use xilem_masonry::masonry::app::{
///     RenderRoot, RenderRootOptions, RenderRootSignal, WindowSizePolicy,
/// };
/// use xilem_masonry::masonry::theme::default_property_set;
/// use xilem_masonry::views::label;
///
/// let runtime = Arc::new(tokio::runtime::Runtime::new()?);
/// let (mut driver, widget) = ViewDriver::mount(
///     String::from("Ready"),
///     |status: &mut String| label(status.clone()),
///     runtime,
///     || {}, // This host polls every frame.
/// );
/// let actions = Rc::new(RefCell::new(VecDeque::new()));
/// let sink = actions.clone();
/// let mut root = RenderRoot::new(
///     widget,
///     move |signal| {
///         if let RenderRootSignal::Action(action, id) = signal {
///             sink.borrow_mut().push_back((action, id));
///         }
///         // Handle other signals according to the host's platform and redraw policy.
///     },
///     RenderRootOptions {
///         default_properties: default_property_set().into(),
///         use_system_fonts: true,
///         size_policy: WindowSizePolicy::User,
///         size: (320, 200).into(),
///         scale_factor: 1.0,
///         window_title: "Embedded UI".into(),
///         test_font: None,
///     },
/// );
///
/// // After dispatching the frame's input to the root:
/// let work = driver.settle(
///     &mut root,
///     || actions.borrow_mut().pop_front(),
///     NonZeroUsize::new(64).unwrap(),
/// );
/// if !work.limit_reached {
///     *driver.state_mut() = "Updated by the host".into();
///     driver.rebuild(&mut root);
/// }
/// let (layers, access_update) = root.redraw();
/// // Give the layers and access update to the host's presenter and accessibility adapter.
/// # drop((layers, access_update));
/// driver.teardown(&mut root);
/// # Ok::<(), std::io::Error>(())
/// ```
pub struct ViewDriver<State: 'static, Logic> {
    inbox: Inbox,
    mounted: MountedView<MasonryRoot<State>, State>,
    state: State,
    logic: Logic,
}

impl<State, Logic, V> ViewDriver<State, Logic>
where
    State: 'static,
    Logic: FnMut(&mut State) -> V,
    V: WidgetView<State>,
{
    /// Builds the view and returns the widget with which to create the render root.
    ///
    /// `wake` runs after a task's message is queued, possibly on a worker thread. It should
    /// schedule a call to [`Self::settle`] on the host loop and return promptly. It can be a
    /// no-op if the host polls every frame. A wake already in flight can finish after
    /// teardown, so the callback should tolerate a closed event loop.
    pub fn mount(
        mut state: State,
        mut logic: Logic,
        runtime: Arc<tokio::runtime::Runtime>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> (Self, NewWidget<Passthrough>) {
        let inbox = Inbox(Arc::new(QueueProxy {
            queue: Mutex::new(Some(Queue {
                messages: VecDeque::new(),
                wake: Arc::new(wake),
            })),
            #[cfg(feature = "testing")]
            sent: Condvar::new(),
        }));
        let ctx = ViewCtx::new(inbox.0.clone(), runtime);
        let view = MasonryRoot::new(logic(&mut state));
        let (mounted, root) = MountedView::build(view, ctx, &mut state);
        (
            Self {
                inbox,
                mounted,
                state,
                logic,
            },
            root.0.new_widget,
        )
    }

    /// The app state.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// The app state, for updates initiated by the host.
    ///
    /// Call [`Self::rebuild`] to reflect the changes in the widget tree.
    pub fn state_mut(&mut self) -> &mut State {
        &mut self.state
    }

    /// Rebuilds the view from the app state.
    ///
    /// Settle pending input before applying a host state update and rebuilding.
    pub fn rebuild(&mut self, root: &mut RenderRoot) {
        let next = MasonryRoot::new((self.logic)(&mut self.state));
        self.mounted.rebuild(next, root, &mut self.state);
    }

    /// Delivers pending actions and task messages, up to `limit` items.
    ///
    /// `next_action` pops the oldest action, including actions raised while handling
    /// earlier items. Queued actions take priority over async messages. Each item takes
    /// effect before the next is routed, so a press can remove a later action's target.
    ///
    /// The host can redraw after settling and call this again if redraw emits more actions.
    /// A quiet queue only describes work available now. Future task messages wake the host.
    pub fn settle(
        &mut self,
        root: &mut RenderRoot,
        next_action: impl FnMut() -> Option<(ErasedAction, WidgetId)>,
        limit: NonZeroUsize,
    ) -> DriveResult {
        self.settle_pending(
            &mut (root, next_action),
            |source| (source.1)(),
            |source| source.0,
            limit.get(),
        )
    }

    /// Runs the view's teardown hooks and closes its message queue.
    ///
    /// The host should discard the render root after this call. Pending messages are
    /// dropped and subsequent proxy sends return [`ProxyError::DriverFinished`].
    /// Dropping the driver also closes the queue. To collect pending global events,
    /// including teardown cancellations, use [`Self::teardown_with_events`].
    pub fn teardown(mut self, root: &mut RenderRoot) {
        self.teardown_view(root);
    }

    pub(crate) fn settle_pending<T>(
        &mut self,
        source: &mut T,
        mut next_action: impl FnMut(&mut T) -> Option<(ErasedAction, WidgetId)>,
        render_root: impl Fn(&mut T) -> &mut RenderRoot,
        limit: usize,
    ) -> DriveResult {
        let mut work = DriveResult::default();
        while work.processed < limit {
            let (result, root) = if let Some(action) = next_action(source) {
                let root = render_root(source);
                (
                    self.mounted.dispatch_action(action, root, &mut self.state),
                    root,
                )
            } else if let Some((path, message)) = self.inbox.0.pop() {
                let root = render_root(source);
                (
                    Some(self.mounted.dispatch_message(
                        path.to_vec(),
                        message.into(),
                        root,
                        &mut self.state,
                    )),
                    root,
                )
            } else {
                return work;
            };
            work.processed += 1;
            if let Some(result) = result {
                work.delivered += 1;
                match result {
                    MessageResult::Action(()) => self.rebuild(root),
                    MessageResult::RequestRebuild => {
                        self.mounted.rebuild_current(root, &mut self.state);
                    }
                    MessageResult::Nop | MessageResult::Stale => {}
                }
            }
        }
        work.limit_reached = true;
        work
    }

    #[cfg(feature = "testing")]
    pub(crate) fn handles_actions(&self, widget: WidgetId) -> bool {
        self.mounted.handles_actions(widget)
    }

    #[cfg(feature = "testing")]
    pub(crate) fn wait_for_message(&self, timeout: Duration) -> bool {
        let queue = self
            .inbox
            .0
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (queue, _) = self
            .inbox
            .0
            .sent
            .wait_timeout_while(queue, timeout, |queue| {
                queue.as_ref().is_some_and(|q| q.messages.is_empty())
            })
            .unwrap_or_else(PoisonError::into_inner);
        queue.as_ref().is_some_and(|q| !q.messages.is_empty())
    }
}

impl<State: 'static, Logic> ViewDriver<State, Logic> {
    /// Takes the view's pending global events in order, including requests from mount.
    ///
    /// Call after mounting, rebuilding, or settling to handle requests and cancellations.
    pub fn take_events(&mut self) -> VecDeque<GlobalMessage> {
        self.mounted.take_events()
    }

    /// Tears down the view like [`Self::teardown`] and returns the pending events,
    /// including request cancellations from teardown.
    pub fn teardown_with_events(mut self, root: &mut RenderRoot) -> VecDeque<GlobalMessage> {
        self.teardown_view(root);
        self.take_events()
    }

    pub(crate) fn teardown_view(&mut self, root: &mut RenderRoot) {
        self.inbox.close();
        self.mounted.teardown(root);
    }
}

type QueuedMessage = (Arc<[ViewId]>, SendMessage);

struct Inbox(Arc<QueueProxy>);

impl Inbox {
    fn close(&self) {
        // Drop the wake callback and payloads outside the lock. Destructors may send.
        let closed = self
            .0
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(closed);
    }
}

impl Drop for Inbox {
    fn drop(&mut self) {
        self.close();
    }
}

struct Queue {
    messages: VecDeque<QueuedMessage>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

struct QueueProxy {
    queue: Mutex<Option<Queue>>,
    #[cfg(feature = "testing")]
    sent: Condvar,
}

impl QueueProxy {
    fn pop(&self) -> Option<QueuedMessage> {
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()?
            .messages
            .pop_front()
    }
}

impl RawProxy for QueueProxy {
    fn send_message(&self, path: Arc<[ViewId]>, message: SendMessage) -> Result<(), ProxyError> {
        let wake = {
            let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(queue) = queue.as_mut() else {
                return Err(ProxyError::DriverFinished);
            };
            queue.messages.push_back((path, message));
            queue.wake.clone()
        };
        #[cfg(feature = "testing")]
        self.sent.notify_one();
        wake();
        Ok(())
    }

    fn dyn_debug(&self) -> &dyn Debug {
        self
    }
}

impl Debug for QueueProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueueProxy").finish_non_exhaustive()
    }
}
