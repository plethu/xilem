// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Mounting a view without a window, for tests and offscreen rendering.
//!
//! [`ViewHarness`] builds an app's view from its state in Masonry's [`TestHarness`], delivers the
//! actions its widgets emit and the messages its tasks send, and rebuilds as an app would. Drive
//! it through [`harness`](ViewHarness::harness), find nodes by the name assistive technology
//! hears with a [`Query`], and render frames at any size and scale.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Debug;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use accesskit_consumer::{FullNodeId, NodeRef};
use masonry::accesskit::{Role, TreeId, TreeUpdate};
use masonry::app::RenderRoot;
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

/// Messages a view's tasks and workers sent, waiting for [`ViewHarness::settle`], and the signal
/// that wakes a test waiting for the next.
#[derive(Debug)]
struct Outbox {
    /// `None` once the harness is gone, as an app's event loop ends.
    messages: Mutex<Option<VecDeque<(Arc<[ViewId]>, SendMessage)>>>,
    sent: Condvar,
}

impl Default for Outbox {
    fn default() -> Self {
        Self {
            messages: Mutex::new(Some(VecDeque::new())),
            sent: Condvar::new(),
        }
    }
}

/// What a [`settle`](ViewHarness::settle) did, for a test that bounds the work its input caused.
#[derive(Debug)]
pub struct Settled {
    /// How many actions and messages were delivered to the view, including any it found stale.
    pub delivered: usize,
    /// The accessibility update each of its redraws produced, in order, as
    /// [`TestHarness::redraw`] returns them. A round that delivered anything is followed by one
    /// more rebuild and redraw, which finds nothing new.
    pub tree_updates: Vec<TreeUpdate>,
}

/// A proxy that keeps messages for the harness to deliver.
#[derive(Debug)]
struct QueueProxy(Arc<Outbox>);

impl RawProxy for QueueProxy {
    fn send_message(&self, path: Arc<[ViewId]>, message: SendMessage) -> Result<(), ProxyError> {
        let mut messages = self
            .0
            .messages
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(messages) = messages.as_mut() else {
            return Err(ProxyError::DriverFinished);
        };
        messages.push_back((path, message));
        self.0.sent.notify_all();
        Ok(())
    }

    fn dyn_debug(&self) -> &dyn Debug {
        self
    }
}

/// The name assistive technology gives `node`: a label by its text, anything else by its label
/// or what labels it, as AccessKit's platform adapters name it.
fn accessible_name(node: &NodeRef<'_>) -> Option<String> {
    if node.label_comes_from_value() {
        node.value()
    } else {
        node.label()
    }
}

/// Which nodes of a mounted view's accessibility tree a [`ViewHarness`] lookup finds.
///
/// Each condition narrows the query, repeated ones included: a node must meet them all. A `&str`
/// or `String` converts to a query for that exact name, the most common lookup.
///
/// A lookup searches the view's own subwindow, the one an app's window shows it in, and finds only
/// nodes a widget built that assistive technology presents: not the runs of a text, nor a
/// subwindow a widget opens over the view, nor a generic container without focus, which platform
/// adapters skip, as they skip a text input's own node around the text area that carries its name.
///
/// # Example
///
/// ```
/// # use xilem_masonry as xilem;
/// use xilem::masonry::accesskit::Role;
/// use xilem::testing::{Query, ViewHarness};
/// use xilem::views::{button, flex_col, label};
///
/// fn starting_with(prefix: &str) -> Query<'_> {
///     Query::new().name_matching(move |name| name.starts_with(prefix))
/// }
///
/// let mut mounted = ViewHarness::new((), |_: &mut ()| {
///     flex_col((
///         button(label("Save draft"), |_: &mut ()| {}),
///         button(label("Save as…"), |_: &mut ()| {}),
///     ))
/// });
/// assert_eq!(mounted.all(Query::new().role(Role::Button)).len(), 2);
/// assert_eq!(mounted.all(starting_with("Save")).len(), 2);
/// let draft = mounted.get("Save draft");
/// mounted.harness_mut().accessibility_click_on(draft);
/// ```
#[derive(Default)]
pub struct Query<'a> {
    conditions: Vec<Condition<'a>>,
    scopes: Vec<WidgetTag<dyn Widget>>,
}

enum Condition<'a> {
    Name(String),
    NameMatching(Box<dyn Fn(&str) -> bool + 'a>),
    Value(String),
    ValueMatching(Box<dyn Fn(&str) -> bool + 'a>),
    Role(Role),
    Matching(Box<dyn Fn(&NodeRef<'_>) -> bool + 'a>),
}

impl<'a> Query<'a> {
    /// A query every shown node meets.
    pub fn new() -> Self {
        Self::default()
    }

    /// Only nodes named exactly `name`.
    ///
    /// Text that names another node, as a caption names its button, has no name of its own: find
    /// it by [`value`](Self::value).
    pub fn name(self, name: impl Into<String>) -> Self {
        self.and(Condition::Name(name.into()))
    }

    /// Only nodes whose name `matches` accepts, such as a prefix or a part of it.
    pub fn name_matching(self, matches: impl Fn(&str) -> bool + 'a) -> Self {
        self.and(Condition::NameMatching(Box::new(matches)))
    }

    /// Only nodes whose value is exactly `value`: the text a label shows, or what a field holds.
    pub fn value(self, value: impl Into<String>) -> Self {
        self.and(Condition::Value(value.into()))
    }

    /// Only nodes whose value `matches` accepts.
    pub fn value_matching(self, matches: impl Fn(&str) -> bool + 'a) -> Self {
        self.and(Condition::ValueMatching(Box::new(matches)))
    }

    /// Only nodes with `role`.
    pub fn role(self, role: Role) -> Self {
        self.and(Condition::Role(role))
    }

    /// Only nodes `matches` accepts, for any other state, such as being selected.
    pub fn matching(self, matches: impl Fn(&NodeRef<'_>) -> bool + 'a) -> Self {
        self.and(Condition::Matching(Box::new(matches)))
    }

    /// Only nodes inside `scope`, not `scope` itself, such as the controls of one dialog.
    ///
    /// A scope found by a query needs a role, as a dialog has: a plain container, even a named
    /// one, is never found.
    pub fn within(mut self, scope: WidgetTag<dyn Widget>) -> Self {
        self.scopes.push(scope);
        self
    }

    fn and(mut self, condition: Condition<'a>) -> Self {
        self.conditions.push(condition);
        self
    }

    /// Whether the query asks for a name.
    fn names(&self) -> bool {
        self.conditions
            .iter()
            .any(|condition| matches!(condition, Condition::Name(_) | Condition::NameMatching(_)))
    }

    /// Whether `node` meets every condition. `names_another` says whether its text names another
    /// node, so that it has no name of its own.
    fn matches(&self, node: &NodeRef<'_>, names_another: bool) -> bool {
        let text = |text: Option<String>, matches: &dyn Fn(&str) -> bool| {
            text.is_some_and(|text| matches(&text))
        };
        let name = || (!names_another).then(|| accessible_name(node)).flatten();
        self.conditions.iter().all(|condition| match condition {
            Condition::Name(expected) => text(name(), &|name| name == expected),
            Condition::NameMatching(matches) => text(name(), matches),
            Condition::Value(expected) => text(held_text(node), &|value| value == expected),
            Condition::ValueMatching(matches) => text(held_text(node), matches),
            Condition::Role(role) => node.role() == *role,
            Condition::Matching(matches) => matches(node),
        })
    }
}

/// The text `node` shows or holds: a label's text, or a field's contents, multiline ones included.
fn held_text(node: &NodeRef<'_>) -> Option<String> {
    node.value().or_else(|| {
        node.supports_text_ranges()
            .then(|| node.document_range().text())
    })
}

impl From<&str> for Query<'_> {
    fn from(name: &str) -> Self {
        Self::new().name(name)
    }
}

impl From<String> for Query<'_> {
    fn from(name: String) -> Self {
        Self::new().name(name)
    }
}

impl Debug for Query<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = f.debug_tuple("Query");
        for condition in &self.conditions {
            match condition {
                Condition::Name(name) => debug.field(&format_args!("name {name:?}")),
                Condition::NameMatching(_) => debug.field(&format_args!("name matching")),
                Condition::Value(value) => debug.field(&format_args!("value {value:?}")),
                Condition::ValueMatching(_) => debug.field(&format_args!("value matching")),
                Condition::Role(role) => debug.field(&format_args!("role {role:?}")),
                Condition::Matching(_) => debug.field(&format_args!("matching")),
            };
        }
        for scope in &self.scopes {
            debug.field(&format_args!("within {scope:?}"));
        }
        debug.finish()
    }
}

/// An app's view mounted without a window.
///
/// `logic` builds the view from the state, as the function given to `Xilem::new_simple` does.
/// Nothing changes between calls to [`settle`](Self::settle): it rebuilds the view from the
/// state, including any change made through [`state_mut`](Self::state_mut), and delivers the
/// actions input caused and the messages tasks sent, so a test sees each step's result.
///
/// # Example
///
/// ```
/// # use xilem_masonry as xilem;
/// use xilem::testing::ViewHarness;
/// use xilem::views::{button, label};
///
/// let mut mounted = ViewHarness::new(0_u32, |count: &mut u32| {
///     button(label(format!("Pressed {count} times")), |count: &mut u32| *count += 1)
/// });
/// let press = mounted.get("Pressed 0 times");
/// mounted.harness_mut().accessibility_click_on(press);
/// mounted.settle();
/// assert_eq!(*mounted.state(), 1);
/// assert!(mounted.try_get("Pressed 1 times").is_some());
/// ```
///
/// Dropping the harness ends it as an app's event loop ends: messages not yet delivered are
/// dropped, and tasks that send later get [`ProxyError::DriverFinished`].
pub struct ViewHarness<State: 'static, Logic> {
    state: State,
    logic: Logic,
    view: MasonryRoot<State>,
    view_state: MasonryRootState,
    ctx: ViewCtx,
    harness: TestHarness<Passthrough>,
    outbox: Arc<Outbox>,
}

impl<State: 'static, Logic> Drop for ViewHarness<State, Logic> {
    fn drop(&mut self) {
        // As an app's event loop ends, undelivered messages go and later ones are refused. A task
        // waiting on a reply that one of them carries then stops waiting, rather than keeping the
        // runtime, which waits for its blocking tasks, from shutting down.
        // Dropped once the lock is released, since their destructors may send.
        let undelivered = self
            .outbox
            .messages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(undelivered);
    }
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
        let outbox = Arc::<Outbox>::default();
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

    /// The app state, to change from outside the view as a loaded file or a timer would.
    ///
    /// The view reflects the change at the next [`settle`](Self::settle).
    pub fn state_mut(&mut self) -> &mut State {
        &mut self.state
    }

    /// The Masonry harness the view is mounted in, to inspect widgets and render.
    pub fn harness(&self) -> &TestHarness<Passthrough> {
        &self.harness
    }

    /// The Masonry harness the view is mounted in, to send input.
    ///
    /// Input changes nothing until [`settle`](Self::settle) delivers the actions it causes.
    pub fn harness_mut(&mut self) -> &mut TestHarness<Passthrough> {
        &mut self.harness
    }

    /// Delivers the actions input caused and the messages tasks sent, rebuilds the view from the
    /// state, and redraws, repeating until a redraw raises nothing new, as a virtual list does when
    /// it asks for the items it has scrolled to.
    ///
    /// Actions reach their views before the rebuild, as in an app, so a controlled field's edit
    /// isn't overwritten by the state it hasn't reached yet. Tasks and workers run on another
    /// thread, so only the messages they have already sent are delivered.
    ///
    /// What it delivered and what its redraws exposed come back as a [`Settled`].
    ///
    /// # Panics
    ///
    /// If the view hasn't settled after 64 rounds, each raising more actions or messages.
    #[track_caller]
    pub fn settle(&mut self) -> Settled {
        self.settle_rounds(None)
    }

    /// Settles as [`settle`](Self::settle) does, running `upkeep` on the render root as a host
    /// that wraps Masonry's event loop runs its own upkeep around the events it forwards, such as
    /// keeping focus inside a dialog.
    ///
    /// The upkeep runs before the first delivery, where it sees what input did before the actions
    /// it raised arrive, and again after each rebuild is redrawn, so at least once. What it changes
    /// is laid out and what it raises delivered in the same settle, as a host flushes Masonry's
    /// signals after its upkeep.
    ///
    /// # Panics
    ///
    /// If the view hasn't settled after 64 rounds, each raising more actions or messages, which
    /// the upkeep may be what raises.
    #[track_caller]
    pub fn settle_with(&mut self, mut upkeep: impl FnMut(&mut RenderRoot)) -> Settled {
        self.settle_rounds(Some(&mut upkeep))
    }

    #[track_caller]
    fn settle_rounds(&mut self, mut upkeep: Option<&mut dyn FnMut(&mut RenderRoot)>) -> Settled {
        let mut settled = Settled {
            delivered: 0,
            tree_updates: Vec::new(),
        };
        let mut keep_up = |harness: &mut TestHarness<Passthrough>, settled: &mut Settled| {
            if let Some(upkeep) = upkeep.as_mut() {
                upkeep(harness.render_root());
                settled.tree_updates.push(harness.redraw().1);
            }
        };
        keep_up(&mut self.harness, &mut settled);
        // What was delivered before this round's rebuild, which a round that raises nothing new
        // follows with one more.
        let mut before_rebuild = self.deliver_pending();
        settled.delivered += before_rebuild;
        for _ in 0..64 {
            self.run_logic();
            settled.tree_updates.push(self.harness.redraw().1);
            keep_up(&mut self.harness, &mut settled);
            let raised = self.deliver_pending();
            settled.delivered += raised;
            if before_rebuild == 0 && raised == 0 {
                return settled;
            }
            before_rebuild = raised;
        }
        panic!("the view did not settle: each round raised more actions or messages");
    }

    /// Waits up to `timeout` for a task or worker to send a message, as an app's event loop
    /// sleeps until one wakes it, and returns whether one is waiting for
    /// [`settle`](Self::settle) to deliver.
    pub fn wait_for_message(&self, timeout: Duration) -> bool {
        let messages = self
            .outbox
            .messages
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (messages, _) = self
            .outbox
            .sent
            .wait_timeout_while(messages, timeout, |messages| {
                messages.as_ref().is_some_and(VecDeque::is_empty)
            })
            .unwrap_or_else(PoisonError::into_inner);
        messages
            .as_ref()
            .is_some_and(|messages| !messages.is_empty())
    }

    /// The widget the view built: the root of what `logic` returns, inside the root the harness
    /// mounts it under, as an app's window does.
    pub fn root_widget(&self) -> WidgetRef<'_, dyn Widget> {
        self.harness.root_widget().as_dyn().children()[0]
    }

    /// Whether a view handles the actions `widget` sends, as it does for every control the app
    /// responds to.
    pub fn handles_actions(&self, widget: WidgetId) -> bool {
        self.ctx.get_id_path(widget).is_some()
    }

    /// The one shown node `query` matches.
    ///
    /// # Panics
    ///
    /// If no shown node matches, or more than one does.
    #[track_caller]
    pub fn get<'q>(&mut self, query: impl Into<Query<'q>>) -> WidgetTag<dyn Widget> {
        let query = query.into();
        match self.find(&query) {
            Some(found) => found,
            None if query.names() => panic!(
                "no shown node matches {query:?}; text that names another node, such as a \
                 button's caption, has no name of its own: find it by value"
            ),
            None => panic!("no shown node matches {query:?}"),
        }
    }

    /// The one shown node `query` matches, if any.
    ///
    /// # Panics
    ///
    /// If more than one shown node matches: a test that means one of several says which.
    #[track_caller]
    pub fn try_get<'q>(&mut self, query: impl Into<Query<'q>>) -> Option<WidgetTag<dyn Widget>> {
        self.find(&query.into())
    }

    /// Every shown node `query` matches, in reading order.
    pub fn all<'q>(&mut self, query: impl Into<Query<'q>>) -> Vec<WidgetTag<dyn Widget>> {
        let widgets = self.find_all(&query.into());
        widgets
            .into_iter()
            .map(|widget| self.harness.make_dyn_tag_for_widget(widget))
            .collect()
    }

    #[track_caller]
    fn find(&mut self, query: &Query<'_>) -> Option<WidgetTag<dyn Widget>> {
        let found = self.find_all(query);
        if let [_, _, ..] = found.as_slice() {
            let described: Vec<_> = found
                .iter()
                .map(|widget| describe(&self.harness, *widget))
                .collect();
            panic!(
                "{} shown nodes match {query:?}: {}",
                found.len(),
                described.join(", ")
            );
        }
        let widget = found.first()?;
        Some(self.harness.make_dyn_tag_for_widget(*widget))
    }

    /// The widgets that built the shown nodes `query` matches, in reading order.
    fn find_all(&mut self, query: &Query<'_>) -> Vec<WidgetId> {
        let _ = self.harness.redraw();
        let mut scopes = Vec::with_capacity(query.scopes.len());
        for scope in &query.scopes {
            let Some(scope) = self.harness.render_root().get_widget_with_tag(*scope) else {
                return Vec::new();
            };
            scopes.push(scope.id());
        }
        let tree = self.harness.access_tree().state();
        let node_of = |widget: WidgetId| tree.node_by_tree_local_id(widget.into(), TreeId::ROOT);
        let root = self.root_widget();
        let Some(root_node) = node_of(root.id()) else {
            return Vec::new();
        };
        // Each scope as the shown nodes inside it; a node must be inside every one.
        let mut inside: Option<HashSet<FullNodeId>> = None;
        for scope in scopes {
            let Some(scope) = node_of(scope) else {
                return Vec::new();
            };
            let nodes: HashSet<_> = scope
                .children()
                .flat_map(shown_nodes)
                .map(|node| node.id())
                .collect();
            inside = Some(match inside {
                Some(outer) => outer.intersection(&nodes).copied().collect(),
                None => nodes,
            });
        }
        // A node's id within its tree is the id of the widget that built it. Nodes no widget
        // built, such as the runs of a text, aren't found, nor generic containers, which
        // AccessKit's platform adapters present only while they have focus. The harness's window
        // counts as focused, as an app's is while it is used.
        let mut widgets = HashMap::new();
        collect_widgets(root, &mut widgets);
        let shown = shown_nodes(root_node);
        // Text that names another node, as a button's caption does, is part of that node's name
        // rather than a name of its own, as assistive technology presents it, whatever the scope.
        let names_another: HashSet<_> = shown
            .iter()
            .flat_map(|node| node.labelled_by().map(|label| label.id()))
            .collect();
        shown
            .iter()
            .filter(|node| {
                inside
                    .as_ref()
                    .is_none_or(|inside| inside.contains(&node.id()))
            })
            .filter(|node| node.role() != Role::GenericContainer || node.is_focused_in_tree())
            .filter_map(|node| Some((node, *widgets.get(&node.locate().0.0)?)))
            .filter(|(node, _)| query.matches(node, names_another.contains(&node.id())))
            .map(|(_, widget)| widget)
            .collect()
    }

    /// Delivers every queued widget action and task message; how many there were.
    fn deliver_pending(&mut self) -> usize {
        let mut delivered = 0;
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
                return delivered;
            }
            delivered += 1;
        }
    }

    fn next_message(&self) -> Option<(Arc<[ViewId]>, SendMessage)> {
        self.outbox
            .messages
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()?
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

#[cfg(test)]
thread_local! {
    static NODES_WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The nodes under and including `root` that assistive technology is shown, in reading order.
fn shown_nodes(root: NodeRef<'_>) -> Vec<NodeRef<'_>> {
    let mut shown = Vec::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        #[cfg(test)]
        NODES_WALKED.set(NODES_WALKED.get() + 1);
        // A hidden node's subtree is pruned here, so its own flag is enough.
        if node.data().is_hidden() {
            continue;
        }
        pending.extend(node.children().rev());
        shown.push(node);
    }
    shown
}

/// Every widget under and including `widget`, by its raw id.
fn collect_widgets(widget: WidgetRef<'_, dyn Widget>, found: &mut HashMap<u64, WidgetId>) {
    found.insert(widget.id().to_raw(), widget.id());
    for child in widget.children() {
        collect_widgets(child, found);
    }
}

/// A widget as a failed lookup lists it: its node's role and name.
fn describe(harness: &TestHarness<Passthrough>, widget: WidgetId) -> String {
    let tree = harness.access_tree().state();
    match tree.node_by_tree_local_id(widget.into(), TreeId::ROOT) {
        Some(node) => match accessible_name(&node) {
            Some(name) => format!("{:?} {name:?}", node.role()),
            None => format!("{:?}", node.role()),
        },
        None => format!("{widget}"),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::Arc;
    use std::sync::mpsc::{self, RecvTimeoutError};
    use std::time::Duration;

    use super::{NODES_WALKED, Query, QueueProxy, ViewHarness};
    use crate::accessibility::Accessibility as _;
    use crate::core::views::fork;
    use crate::core::{
        MessageCtx, MessageResult, Mut, ProxyError, RawProxy, SendMessage, View, ViewMarker,
    };
    use crate::{Pod, ViewCtx};
    use masonry::accesskit::{Action, ActionRequest, Role, TreeId};
    use masonry::core::ChildrenIds;
    use masonry::testing::ModularWidget;
    use masonry::widgets::{self, InsertNewline};

    use crate::views::{button, flex_col, label, task, text_input, virtual_scroll};

    #[test]
    fn a_settle_reports_what_its_input_caused() {
        let mut mounted = ViewHarness::new(0_u32, |count: &mut u32| {
            flex_col((
                label(format!("Pressed {count}")),
                button(label("Press"), |count: &mut u32| *count += 1),
            ))
        });
        let idle = mounted.settle();
        assert_eq!(idle.delivered, 0);
        assert_eq!(idle.tree_updates.len(), 1);
        // Only the window, which every redraw sends, is in the update.
        assert!(
            idle.tree_updates
                .iter()
                .flat_map(|update| &update.nodes)
                .all(|(_, node)| node.role() == Role::Window),
            "{:?}",
            idle.tree_updates
        );
        let press = mounted.get("Press");
        mounted.harness_mut().accessibility_click_on(press);
        let pressed = mounted.settle();
        assert_eq!(pressed.delivered, 1);
        // The press's rebuild, then the closing round that finds nothing new.
        assert_eq!(pressed.tree_updates.len(), 2);
        assert!(
            pressed
                .tree_updates
                .iter()
                .flat_map(|update| &update.nodes)
                .any(|(_, node)| node.value() == Some("Pressed 1")),
            "{:?}",
            pressed.tree_updates
        );
    }

    #[test]
    fn a_press_on_a_button_an_earlier_press_removed_is_not_delivered() {
        let mut mounted = ViewHarness::new(true, |shown: &mut bool| {
            flex_col((
                button(label("Remove"), |shown: &mut bool| *shown = false),
                shown.then(|| button(label("Restore"), |shown: &mut bool| *shown = true)),
            ))
        });
        for name in ["Remove", "Restore"] {
            let button = mounted.get(name);
            mounted.harness_mut().accessibility_click_on(button);
        }
        let settled = mounted.settle();
        assert!(!*mounted.state(), "the removed button's press is dropped");
        assert_eq!(settled.delivered, 1);
    }

    #[test]
    fn content_hidden_from_assistive_technology_is_not_found() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| {
            flex_col((
                label("Shown"),
                label("Decoration").accessibility_hidden(true),
            ))
        });
        assert!(mounted.try_get("Shown").is_some());
        assert!(mounted.try_get("Decoration").is_none());
    }

    #[test]
    fn a_caption_is_part_of_its_button_not_a_second_match() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| button(label("Save"), |_: &mut ()| {}));
        let button = mounted.root_widget().id();
        let save = mounted.get("Save");
        assert_eq!(mounted.harness().get_widget(save).id(), button);
    }

    #[test]
    fn a_caption_is_shown_text_when_its_button_has_its_own_name() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| {
            button(label("×"), |_: &mut ()| {}).accessible_label("Close")
        });
        let button = mounted.root_widget().id();
        let close = mounted.get("Close");
        assert_eq!(mounted.harness().get_widget(close).id(), button);
        let cross = mounted.get(Query::new().value("×"));
        assert_ne!(mounted.harness().get_widget(cross).id(), button);
    }

    #[test]
    #[should_panic(expected = "find it by value")]
    fn looking_for_a_caption_by_name_points_to_its_value() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| {
            button(label("×"), |_: &mut ()| {}).accessible_label("Close")
        });
        mounted.get("×");
    }

    #[test]
    fn a_caption_is_part_of_its_button_whatever_the_scope() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| button(label("Save"), |_: &mut ()| {}));
        let button = mounted.get("Save");
        assert!(
            mounted
                .all(Query::new().name("Save").within(button))
                .is_empty()
        );
        assert_eq!(
            mounted.all(Query::new().value("Save").within(button)).len(),
            1
        );
    }

    #[test]
    fn a_button_named_as_its_caption_reads_is_one_match() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| {
            button(label("Save"), |_: &mut ()| {}).accessible_label("Save")
        });
        let button = mounted.root_widget().id();
        let save = mounted.get("Save");
        assert_eq!(mounted.harness().get_widget(save).id(), button);
    }

    #[test]
    fn a_multiline_field_is_found_by_what_it_holds() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| {
            text_input("First line".into(), |_: &mut (), _| {})
                .insert_newline(InsertNewline::OnEnter)
        });
        let field = mounted.get(Query::new().value_matching(|text| text.starts_with("First")));
        assert_eq!(
            mounted.harness().access_node(field).map(|node| node.role()),
            Some(Role::MultilineTextInput)
        );
    }

    #[test]
    fn a_virtual_list_opened_later_shows_the_items_its_layout_asks_for() {
        let mut mounted = ViewHarness::new(false, |open: &mut bool| {
            let list = virtual_scroll(3, |_: &mut bool, index| label(format!("Item {index}")));
            flex_col((*open).then_some(list))
        });
        *mounted.state_mut() = true;
        mounted.settle();
        let items = Query::new().value_matching(|text| text.starts_with("Item"));
        assert_eq!(mounted.all(items).len(), 3);
    }

    #[test]
    fn a_scope_that_is_gone_contains_nothing() {
        let mut mounted = ViewHarness::new(true, |open: &mut bool| {
            flex_col((
                open.then(|| {
                    flex_col((button(label("Close"), |_: &mut bool| {}),))
                        .accessibility_role(Role::Dialog)
                        .accessible_label("Settings")
                }),
                label("Page"),
            ))
        });
        let dialog = mounted.get("Settings");
        *mounted.state_mut() = false;
        mounted.settle();
        assert!(
            mounted
                .try_get(Query::new().name("Close").within(dialog))
                .is_none()
        );
    }

    #[test]
    fn only_nodes_a_widget_built_are_found() {
        let offered = Cell::new(Vec::new());
        let mut mounted = ViewHarness::new((), |_: &mut ()| {
            flex_col((
                label("Shown"),
                text_input("Typed".into(), |_: &mut (), _| {}),
            ))
        });
        let everything = Query::new().matching(|node| {
            let mut roles = offered.take();
            roles.push(node.role());
            offered.set(roles);
            true
        });
        let found = mounted.all(everything);
        let offered = offered.take();
        assert_eq!(offered, [Role::Label, Role::TextInput]);
        assert_eq!(found.len(), offered.len());
    }

    #[test]
    fn a_named_field_is_one_match_as_assistive_technology_hears_it() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| {
            text_input("".into(), |_: &mut (), _| {}).accessible_label("Scene name")
        });
        let field = mounted.get("Scene name");
        let node = mounted.harness().access_node(field).unwrap();
        assert_eq!(
            node.role(),
            Role::TextInput,
            "the text area, not the input around it"
        );
    }

    #[test]
    fn a_plain_container_is_found_only_while_it_has_focus() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| {
            flex_col((label("Shown"),)).accessible_label("Toolbar")
        });
        assert!(mounted.try_get("Toolbar").is_none());
        let container = mounted.root_widget().id();
        let container = mounted.harness_mut().make_dyn_tag_for_widget(container);
        mounted.harness_mut().focus_on(container);
        mounted.settle();
        assert!(
            mounted.try_get("Toolbar").is_some(),
            "as a screen reader announces it"
        );
    }

    #[test]
    fn the_view_s_own_widget_is_searched_not_the_root_around_it() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| label("Shown"));
        let found = mounted.all(Query::new());
        assert_eq!(found.len(), 1);
        assert_eq!(
            mounted.harness().get_widget(found[0]).id(),
            mounted.root_widget().id()
        );
    }

    #[test]
    fn each_condition_narrows_the_query() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| {
            flex_col((
                button(label("Save draft"), |_: &mut ()| {}),
                button(label("Save as…"), |_: &mut ()| {}),
            ))
        });
        let saves = |mounted: &mut ViewHarness<_, _>, query| mounted.all(query).len();
        assert_eq!(
            saves(
                &mut mounted,
                Query::new().name("Save draft").name("Save as…")
            ),
            0
        );
        let prefix = "Save";
        let draft = Query::new()
            .name_matching(|name| name.starts_with(prefix))
            .name_matching(|name| name.ends_with("draft"));
        assert_eq!(saves(&mut mounted, draft), 1);
        assert!(mounted.try_get(String::from("Save as…")).is_some());
    }

    #[test]
    fn a_field_is_found_by_what_it_holds() {
        let mut mounted = ViewHarness::new(String::from("Draft"), |text: &mut String| {
            flex_col((
                label("Title"),
                text_input(text.clone(), |text: &mut String, typed| *text = typed),
            ))
        });
        let field = mounted.get(Query::new().value("Draft"));
        assert_eq!(
            mounted.harness().access_node(field).map(|node| node.role()),
            Some(Role::TextInput)
        );
        assert!(mounted.try_get(Query::new().value("Title")).is_some());
    }

    /// A view of a widget that counts how often it is asked for its children, which any walk of
    /// the widgets does when it comes by.
    struct Milestone;

    thread_local! {
        static MILESTONE_PASSED: Cell<usize> = const { Cell::new(0) };
    }

    impl ViewMarker for Milestone {}
    impl<State: 'static> View<State, (), ViewCtx> for Milestone {
        type Element = Pod<ModularWidget<()>>;
        type ViewState = ();

        fn build(&self, ctx: &mut ViewCtx, _: &mut State) -> (Self::Element, ()) {
            let widget = ModularWidget::new(()).children_fn(|()| {
                MILESTONE_PASSED.set(MILESTONE_PASSED.get() + 1);
                ChildrenIds::new()
            });
            (ctx.create_pod(widget), ())
        }

        fn rebuild(
            &self,
            _: &Self,
            (): &mut (),
            _: &mut ViewCtx,
            _: Mut<'_, Self::Element>,
            _: &mut State,
        ) {
        }

        fn teardown(&self, (): &mut (), _: &mut ViewCtx, _: Mut<'_, Self::Element>) {}

        fn message(
            &self,
            (): &mut (),
            _: &mut MessageCtx,
            _: Mut<'_, Self::Element>,
            _: &mut State,
        ) -> MessageResult<()> {
            MessageResult::Stale
        }
    }

    #[test]
    fn finding_every_match_costs_in_proportion_to_the_tree() {
        // Lookups once walked the widget tree for each match. The milestone comes first, so that
        // a walk that stops at its match passes it too.
        let buttons = 100;
        let mut mounted = ViewHarness::new((), move |_: &mut ()| {
            let buttons: Vec<_> = (0..buttons)
                .map(|n| button(label(format!("Item {n}")), |_: &mut ()| {}))
                .collect();
            flex_col((Milestone, buttons))
        });
        let mut walked = |query, matches| {
            MILESTONE_PASSED.set(0);
            NODES_WALKED.set(0);
            assert_eq!(mounted.all(query).len(), matches);
            (MILESTONE_PASSED.get(), NODES_WALKED.get())
        };
        let (widget_walks, nodes) = walked(Query::new().role(Role::Slider), 0);
        assert!(widget_walks > 0, "a lookup passes the milestone");
        assert!(nodes >= buttons, "a lookup visits every node");
        assert_eq!(
            walked(Query::new().role(Role::Button), buttons),
            (widget_walks, nodes)
        );
    }

    #[test]
    #[should_panic(
        expected = r#"2 shown nodes match Query(name "Same"): Label "Same", Label "Same""#
    )]
    fn a_name_two_nodes_share_is_ambiguous() {
        let mut mounted =
            ViewHarness::new((), |_: &mut ()| flex_col((label("Same"), label("Same"))));
        mounted.try_get("Same");
    }

    #[test]
    fn a_query_within_a_dialog_finds_only_its_controls() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| {
            flex_col((
                button(label("Close"), |_: &mut ()| {}),
                flex_col((button(label("Close"), |_: &mut ()| {}),))
                    .accessibility_role(Role::Dialog)
                    .accessible_label("Settings"),
            ))
        });
        let dialog = mounted.get(Query::new().name("Settings").role(Role::Dialog));
        let inside = mounted.get(Query::new().name("Close").within(dialog));
        let ids: Vec<_> = mounted
            .all("Close")
            .into_iter()
            .map(|close| mounted.harness().get_widget(close).id())
            .collect();
        assert_eq!(ids.len(), 2);
        assert_eq!(
            mounted.harness().get_widget(inside).id(),
            ids[1],
            "the dialog's own Close, second in reading order"
        );
        assert!(
            mounted
                .all(Query::new().name("Settings").within(dialog))
                .is_empty()
        );
    }

    #[test]
    fn a_change_to_the_state_shows_once_settled() {
        let mut mounted = ViewHarness::new(String::from("Draft"), |title: &mut String| {
            label(title.clone())
        });
        "Final".clone_into(mounted.state_mut());
        assert!(
            mounted.try_get("Final").is_none(),
            "nothing changes before settling"
        );
        mounted.settle();
        assert!(mounted.try_get("Final").is_some());
    }

    #[test]
    fn a_button_handles_actions_and_its_caption_does_not() {
        let mut mounted = ViewHarness::new((), |_: &mut ()| button(label("Save"), |_: &mut ()| {}));
        let button = mounted.root_widget().id();
        assert!(
            mounted
                .root_widget()
                .downcast::<widgets::Button>()
                .is_some()
        );
        let caption = mounted.harness().get_widget_with_id(button).children()[0].id();
        assert!(mounted.handles_actions(button));
        assert!(!mounted.handles_actions(caption));
        assert!(mounted.try_get("Save").is_some());
    }

    #[test]
    fn typing_in_a_controlled_field_reaches_the_state() {
        let mut mounted = ViewHarness::new(String::new(), |text: &mut String| {
            text_input(text.clone(), |text: &mut String, typed| *text = typed)
        });
        let field = mounted
            .root_widget()
            .downcast::<widgets::TextInput>()
            .unwrap();
        let area = field.inner().area_pod().id();
        let area = mounted.harness_mut().make_dyn_tag_for_widget(area);
        mounted.harness_mut().focus_on(area);
        mounted.harness_mut().keyboard_type_chars("Draft");
        mounted.settle();
        assert_eq!(mounted.state(), "Draft");
    }

    #[test]
    fn what_a_host_s_upkeep_raises_is_delivered_in_the_same_settle() {
        let mut mounted = ViewHarness::new(0_u32, |count: &mut u32| {
            button(label(format!("Pressed {count}")), |count: &mut u32| {
                *count += 1;
            })
        });
        let pressed = mounted.root_widget().id();
        let mut rounds = 0;
        let settled = mounted.settle_with(|root| {
            rounds += 1;
            // A host's upkeep acts on the tree directly, as Writer's asks to scroll a control
            // into view; this one after the first rebuild, so a later round delivers what it raises.
            if rounds == 2 {
                root.handle_access_event(ActionRequest {
                    action: Action::Click,
                    target_tree: TreeId::ROOT,
                    target_node: pressed.into(),
                    data: None,
                });
            }
        });
        assert_eq!(*mounted.state(), 1);
        assert!(mounted.try_get("Pressed 1").is_some());
        assert!(
            rounds >= 3,
            "the upkeep runs again after the press's rebuild"
        );
        assert_eq!(settled.delivered, 1);
        // Every upkeep's redraw is reported, besides each round's own.
        assert_eq!(settled.tree_updates.len(), rounds + (rounds - 1));
    }

    #[test]
    fn a_host_s_upkeep_sees_what_input_did_before_its_actions_arrive() {
        let mut mounted = ViewHarness::new(0_u32, |count: &mut u32| {
            button(label(format!("Pressed {count}")), |count: &mut u32| {
                *count += 1;
            })
        });
        let press = mounted.get("Pressed 0");
        mounted.harness_mut().accessibility_click_on(press);
        let mut seen = Vec::new();
        mounted.settle_with(|root| {
            let shown = root.get_widget_with_tag(press).unwrap();
            let caption = shown.children()[0].downcast::<widgets::Label>().unwrap();
            seen.push(caption.inner().text().to_string());
        });
        assert_eq!(seen.first().map(String::as_str), Some("Pressed 0"));
        assert_eq!(seen.last().map(String::as_str), Some("Pressed 1"));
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
        assert!(mounted.wait_for_message(Duration::from_secs(5)));
        assert_eq!(mounted.settle().delivered, 1);
        assert_eq!(*mounted.state(), 7);
        assert!(mounted.try_get("Loaded 7").is_some());
        // Its one message delivered, nothing more comes.
        assert!(!mounted.wait_for_message(Duration::from_millis(50)));
    }

    #[test]
    fn a_proxy_send_after_drop_returns_driver_finished() {
        let mounted = ViewHarness::new((), |_: &mut ()| label("Waiting"));
        let proxy = QueueProxy(mounted.outbox.clone());
        drop(mounted);

        let (reply, replied) = mpsc::channel::<()>();
        let result = proxy.send_message(Arc::new([]), SendMessage::new(reply));
        assert!(matches!(result, Err(ProxyError::DriverFinished)));
        assert_eq!(replied.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn dropping_the_harness_releases_a_task_waiting_on_a_reply_it_sent() {
        type Released = mpsc::Sender<bool>;
        let (released, outcome) = mpsc::channel();
        let mounted = ViewHarness::new(released, |_: &mut Released| {
            fork(
                label("Waiting"),
                task(
                    |proxy, released: &mut Released| {
                        let released = released.clone();
                        async move {
                            // A worker hands its result over with a way to reply, then waits for the
                            // reply on a blocking thread.
                            let (reply, replied) = mpsc::sync_channel::<()>(1);
                            let waiting = tokio::task::spawn_blocking(move || {
                                drop(proxy.message(reply));
                                let reply = replied.recv_timeout(Duration::from_secs(10));
                                released
                                    .send(reply == Err(RecvTimeoutError::Disconnected))
                                    .expect("the test waits for the outcome");
                            });
                            drop(waiting.await);
                        }
                    },
                    |_: &mut Released, _: mpsc::SyncSender<()>| {},
                ),
            )
        });
        assert!(mounted.wait_for_message(Duration::from_secs(5)));
        drop(mounted);
        assert_eq!(outcome.try_recv(), Ok(true));
    }
}
