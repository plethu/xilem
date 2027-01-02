// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Exercises a host-owned render root and the public view driver.
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::pending;
use std::num::NonZeroUsize;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use masonry::accesskit::{Action, ActionRequest, TreeId};
use masonry::app::{RenderRoot, RenderRootOptions, RenderRootSignal, WindowSizePolicy};
use masonry::core::keyboard::{Key, KeyState, NamedKey};
use masonry::core::{
    ErasedAction, Handled, Ime, KeyboardEvent, NewWidget, TextEvent, Widget, WidgetId, WidgetRef,
};
use masonry::peniko::Blob;
use masonry::testing::ROBOTO;
use masonry::theme::default_property_set;
use masonry::widgets::{Label, Passthrough, TextArea, TextInput};
use tokio::runtime::{Builder, Runtime};
use tokio::sync::oneshot;
use xilem_masonry::core::views::fork;
use xilem_masonry::core::{MessageProxy, ProxyError};
use xilem_masonry::views::{button, flex_col, label, request, task, text_input, virtual_scroll};
use xilem_masonry::{DriveResult, GlobalMessage, Symbol, ViewDriver, WidgetView};

type ActionQueue = RefCell<VecDeque<(ErasedAction, WidgetId)>>;

#[derive(Default)]
struct Signals {
    actions: ActionQueue,
    unhandled_keys: Cell<usize>,
}

fn runtime() -> Arc<Runtime> {
    Arc::new(Builder::new_current_thread().enable_time().build().unwrap())
}

fn render_root(widget: NewWidget<Passthrough>) -> (RenderRoot, Rc<Signals>) {
    let signals = Rc::new(Signals::default());
    let sink = signals.clone();
    let root = RenderRoot::new(
        widget,
        move |signal| match signal {
            RenderRootSignal::Action(action, id) => {
                sink.actions.borrow_mut().push_back((action, id));
            }
            RenderRootSignal::UnhandledTextEvent(TextEvent::Keyboard(_)) => {
                sink.unhandled_keys.set(sink.unhandled_keys.get() + 1);
            }
            _ => {}
        },
        RenderRootOptions {
            default_properties: default_property_set().into(),
            size_policy: WindowSizePolicy::User,
            size: (280, 200).into(),
            scale_factor: 1.0,
            use_system_fonts: false,
            window_title: String::new(),
            test_font: Some(Blob::from(ROBOTO.to_vec())),
        },
    );
    (root, signals)
}

fn settle<State: 'static, V: WidgetView<State>>(
    driver: &mut ViewDriver<State, impl FnMut(&mut State) -> V>,
    root: &mut RenderRoot,
    signals: &Signals,
    limit: usize,
) -> DriveResult {
    driver.settle(
        root,
        || signals.actions.borrow_mut().pop_front(),
        NonZeroUsize::new(limit).unwrap(),
    )
}

fn content(root: &RenderRoot) -> WidgetRef<'_, dyn Widget> {
    root.get_subwindow_root(0).children()[0]
}

fn click(root: &mut RenderRoot, id: WidgetId) {
    root.handle_access_event(ActionRequest {
        action: Action::Click,
        target_tree: TreeId::ROOT,
        target_node: id.into(),
        data: None,
    });
}

fn commit_text(root: &mut RenderRoot, text: &str) {
    root.handle_text_event(TextEvent::Ime(Ime::Commit(text.into())));
}

const DATA_REQUEST: Symbol<u8> = Symbol::new("host-data-request");

#[derive(Debug, PartialEq, Eq)]
enum RequestEvent {
    New(u8),
    Canceled(u8),
}

fn request_events(events: VecDeque<GlobalMessage>) -> Vec<RequestEvent> {
    events
        .into_iter()
        .map(|event| match event {
            GlobalMessage::NewRequest(mut key) => {
                RequestEvent::New(DATA_REQUEST.try_take(&mut key).unwrap())
            }
            GlobalMessage::RequestCanceled(mut key) => {
                RequestEvent::Canceled(DATA_REQUEST.try_take(&mut key).unwrap())
            }
            event => panic!("unexpected global event {event:?}"),
        })
        .collect()
}

#[test]
fn request_events_are_available_after_mount_settle_and_teardown() {
    let (mut driver, widget) = ViewDriver::mount(
        1_u8,
        |key| {
            fork(
                button(label("Next"), |key: &mut u8| *key += 1),
                request(DATA_REQUEST, *key),
            )
        },
        runtime(),
        || {},
    );
    assert_eq!(request_events(driver.take_events()), [RequestEvent::New(1)]);
    assert!(driver.take_events().is_empty());

    let (mut root, signals) = render_root(widget);
    let id = content(&root).id();
    click(&mut root, id);
    assert_eq!(settle(&mut driver, &mut root, &signals, 8).delivered, 1);
    assert_eq!(
        request_events(driver.take_events()),
        [RequestEvent::Canceled(1), RequestEvent::New(2)],
    );
    assert_eq!(
        request_events(driver.teardown_with_events(&mut root)),
        [RequestEvent::Canceled(2)],
    );
}

#[test]
fn duplicate_requests_cancel_only_when_the_last_view_is_removed() {
    let (mut driver, widget) = ViewDriver::mount(
        2_usize,
        |count| {
            fork(
                label("Data"),
                (0..*count)
                    .map(|_| request(DATA_REQUEST, 7))
                    .collect::<Vec<_>>(),
            )
        },
        runtime(),
        || {},
    );
    let (mut root, _) = render_root(widget);
    assert_eq!(request_events(driver.take_events()), [RequestEvent::New(7)]);

    *driver.state_mut() = 1;
    driver.rebuild(&mut root);
    assert!(driver.take_events().is_empty());

    *driver.state_mut() = 0;
    driver.rebuild(&mut root);
    assert_eq!(
        request_events(driver.take_events()),
        [RequestEvent::Canceled(7)],
    );

    *driver.state_mut() = 2;
    driver.rebuild(&mut root);
    assert_eq!(
        request_events(driver.teardown_with_events(&mut root)),
        [RequestEvent::New(7), RequestEvent::Canceled(7)],
    );
}

#[test]
fn batched_edits_keep_the_caret_and_arrive_in_order() {
    struct State {
        text: String,
        seen: Vec<String>,
        presses: usize,
    }
    let (mut driver, widget) = ViewDriver::mount(
        State {
            text: "ab".into(),
            seen: Vec::new(),
            presses: 0,
        },
        |state: &mut State| {
            flex_col((
                button(label("Change"), |state: &mut State| state.presses += 1),
                text_input(state.text.clone(), |state: &mut State, text| {
                    state.seen.push(text.clone());
                    state.text = text;
                }),
            ))
        },
        runtime(),
        || {},
    );
    let (mut root, signals) = render_root(widget);
    let children = content(&root).children();
    let press = children[0].id();
    let area = children[1]
        .downcast::<TextInput>()
        .unwrap()
        .inner()
        .area_pod()
        .id();
    drop(children);
    root.handle_text_event(TextEvent::WindowFocusChange(true));
    assert!(root.focus_on(Some(area)));
    root.handle_text_event(TextEvent::Keyboard(KeyboardEvent {
        key: Key::Named(NamedKey::ArrowRight),
        state: KeyState::Down,
        ..KeyboardEvent::default()
    }));

    click(&mut root, press);
    commit_text(&mut root, "X");
    commit_text(&mut root, "Y");
    let field_text = |root: &RenderRoot| {
        root.get_widget(area)
            .unwrap()
            .downcast::<TextArea<true>>()
            .unwrap()
            .inner()
            .text()
            .to_string()
    };
    let first = settle(&mut driver, &mut root, &signals, 2);
    assert!(first.limit_reached);
    assert_eq!(first.delivered, 2);
    assert_eq!(driver.state().text, "aXb");
    assert_eq!(field_text(&root), "aXYb");
    let work = settle(&mut driver, &mut root, &signals, 10);
    assert_eq!(work.delivered, 1);
    assert_eq!(driver.state().presses, 1);
    assert_eq!(driver.state().seen, ["aXb", "aXYb"]);

    commit_text(&mut root, "Z");
    settle(&mut driver, &mut root, &signals, 10);
    assert_eq!(driver.state().text, "aXYZb");
    assert_eq!(root.focused_widget(), Some(area));

    assert!(root.focus_on(None));
    driver.state_mut().text = "host update".into();
    driver.rebuild(&mut root);
    assert_eq!(field_text(&root), "host update");
    let left = KeyboardEvent {
        key: Key::Named(NamedKey::ArrowLeft),
        state: KeyState::Down,
        ..KeyboardEvent::default()
    };
    assert_eq!(
        root.handle_text_event(TextEvent::Keyboard(left.clone())),
        Handled::No
    );
    assert_eq!(signals.unhandled_keys.get(), 1);
    assert_eq!(
        root.handle_keyboard_event_with_target(left, area),
        Handled::Yes
    );
    assert_eq!(root.focused_widget(), None);
    assert_eq!(settle(&mut driver, &mut root, &signals, 10).processed, 0);
}

#[test]
fn a_batch_drops_presses_from_removed_views_and_bounds_work() {
    let logic_runs = Cell::new(0);
    let (mut driver, widget) = ViewDriver::mount(
        true,
        |visible: &mut bool| {
            logic_runs.set(logic_runs.get() + 1);
            flex_col((
                button(label("Remove"), |visible: &mut bool| *visible = false),
                visible.then(|| button(label("Restore"), |visible: &mut bool| *visible = true)),
            ))
        },
        runtime(),
        || {},
    );
    let (mut root, signals) = render_root(widget);
    let children = content(&root).children();
    let remove = children[0].id();
    let restore = children[1].id();
    drop(children);
    click(&mut root, remove);
    for _ in 0..128 {
        click(&mut root, restore);
    }

    let first = settle(&mut driver, &mut root, &signals, 16);
    assert_eq!(
        first,
        DriveResult {
            processed: 16,
            delivered: 1,
            limit_reached: true
        }
    );
    assert_eq!(signals.actions.borrow().len(), 113);
    let rest = settle(&mut driver, &mut root, &signals, 128);
    assert_eq!(
        rest,
        DriveResult {
            processed: 113,
            delivered: 0,
            limit_reached: false
        }
    );
    assert_eq!(
        logic_runs.get(),
        2,
        "one mount and one state-driven rebuild"
    );
    assert!(!*driver.state());
    assert!(!root.has_widget(restore));
}

#[test]
fn a_virtual_list_settles_follow_up_actions_without_rerunning_logic() {
    let logic_runs = Cell::new(0);
    let (mut driver, widget) = ViewDriver::mount(
        false,
        |shown: &mut bool| {
            logic_runs.set(logic_runs.get() + 1);
            flex_col((
                button(label("Open"), |shown: &mut bool| *shown = true),
                shown.then(|| virtual_scroll(3, |_: &mut bool, row| label(format!("Row {row}")))),
            ))
        },
        runtime(),
        || {},
    );
    let (mut root, signals) = render_root(widget);
    let open = content(&root).children()[0].id();
    click(&mut root, open);
    let work = settle(&mut driver, &mut root, &signals, 10);
    assert!((2..=5).contains(&work.delivered), "{work:?}");
    assert!(!work.limit_reached);
    assert_eq!(logic_runs.get(), 2);
    let list = content(&root).children()[1];
    let rows: Vec<_> = list
        .children()
        .into_iter()
        .filter_map(|row| row.downcast::<Label>())
        .map(|row| row.inner().text().to_string())
        .collect();
    assert_eq!(rows, ["Row 0", "Row 1", "Row 2"]);
}

#[test]
fn async_delivery_wakes_the_host_and_teardown_closes_the_proxy() {
    type Reply = mpsc::Sender<()>;
    struct State {
        proxy: Option<MessageProxy<Reply>>,
        task_lifetime: Option<oneshot::Sender<()>>,
        delivered: usize,
    }
    let (wake, wakes) = mpsc::channel();
    let (task_lifetime, task_ended) = oneshot::channel();
    let runtime = runtime();
    let (mut driver, widget) = ViewDriver::mount(
        State {
            proxy: None,
            task_lifetime: Some(task_lifetime),
            delivered: 0,
        },
        |_: &mut State| {
            fork(
                label("Async host"),
                task(
                    |proxy, state: &mut State| {
                        state.proxy = Some(proxy);
                        let lifetime = state.task_lifetime.take();
                        async move {
                            let _lifetime = lifetime;
                            pending::<()>().await;
                        }
                    },
                    |state: &mut State, reply: Reply| {
                        state.delivered += 1;
                        reply.send(()).unwrap();
                    },
                ),
            )
        },
        runtime.clone(),
        move || {
            wake.send(()).unwrap();
        },
    );
    let (mut root, signals) = render_root(widget);
    let proxy = driver.state().proxy.clone().unwrap();
    let (reply, replied) = mpsc::channel();
    std::thread::scope(|scope| {
        scope
            .spawn(|| proxy.message(reply))
            .join()
            .unwrap()
            .unwrap();
    });
    assert_eq!(wakes.try_recv(), Ok(()));
    assert_eq!(settle(&mut driver, &mut root, &signals, 10).delivered, 1);
    assert_eq!(driver.state().delivered, 1);
    assert_eq!(replied.try_recv(), Ok(()));

    let (reply, replied) = mpsc::channel();
    proxy.message(reply).unwrap();
    assert_eq!(wakes.try_recv(), Ok(()));
    driver.teardown(&mut root);
    assert_eq!(replied.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    let (reply, replied) = mpsc::channel();
    assert!(matches!(
        proxy.message(reply),
        Err(ProxyError::DriverFinished)
    ));
    assert_eq!(replied.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    assert_eq!(wakes.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    runtime.block_on(async {
        assert!(
            tokio::time::timeout(Duration::from_secs(5), task_ended)
                .await
                .unwrap()
                .is_err()
        );
    });
}
