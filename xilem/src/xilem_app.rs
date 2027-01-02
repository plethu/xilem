// Copyright 2024 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt::Debug;
use std::sync::Arc;

use imaging_vello::VelloRenderer;
use masonry::core::{ErasedAction, WidgetId};
use masonry::peniko::Color;
use masonry::theme::default_property_set;
use masonry_winit::{
    AppDriver, DriverCtx, EventLoopBuilder, MasonryAppParams, NewWindow, WakeUpEvent, WgpuContext,
    WindowId,
};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use winit::error::EventLoopError;
use winit::event_loop::{EventLoopClosed, EventLoopProxy};
use xilem_masonry::{GlobalMessage, MountedView};

use crate::core::{MessageResult, SendMessage, ViewId};
use crate::proxy::{BackgroundProxy, ProxyFn, WindowProxy};
use crate::window_view::WindowView;
use crate::{BackgroundCtx, ViewCtx, XilemAppParams};

/// The composition root of Xilem's Masonry backend.
///
/// Owns the root state, the root view (kind of), the window state, the event loop proxy,
/// the tokio runtime, etc.
pub struct XilemApp<State: 'static, Logic> {
    state: State,
    logic: Logic,
    windows: HashMap<WindowId, MountedView<WindowView<State>, State>>,
    wake_up_proxy: Arc<ProxyFn>,
    background_proxy: BackgroundProxy,
    snd_async_action: UnboundedSender<AsyncAction>,
    rcv_async_action: UnboundedReceiver<AsyncAction>,
    runtime: Arc<tokio::runtime::Runtime>,
    default_base_color: Color,
    // Optional callback invoked once on startup, after windows creation.
    start_callback: Option<Box<StartCallback>>,
    wgpu_ready_callback: Option<Box<WgpuReadyCallback>>,
    global_callback: Option<Box<GlobalCallback<State>>>,
    closed_window_events: VecDeque<GlobalMessage>,
}

/// The type used to send a message for async events.
#[derive(Debug)]
pub(crate) struct AsyncAction(
    pub(crate) WindowId,
    pub(crate) Arc<[ViewId]>,
    pub(crate) SendMessage,
);

enum WakeWork {
    Task(AsyncAction),
    Background,
}

pub(crate) type WgpuReadyCallback = dyn FnMut(&WgpuContext<'_>);

pub(crate) type StartCallback = dyn FnOnce(Vec<WindowId>, &mut DriverCtx<'_>);

pub(crate) type GlobalCallback<State> =
    dyn FnMut(&mut BackgroundCtx<'_>, VecDeque<GlobalMessage>, &mut State);

impl<State, Logic, WindowIter> XilemApp<State, Logic>
where
    State: 'static,
    Logic: FnMut(&mut State) -> WindowIter + 'static,
    WindowIter: Iterator<Item = WindowView<State>>,
{
    /// Run app in the given event loop.
    pub fn run(
        mut params: XilemAppParams<State, Logic>,
        mut event_loop: EventLoopBuilder,
    ) -> Result<(), EventLoopError> {
        let event_loop = event_loop.build()?;
        let proxy = event_loop.create_proxy();
        let default_properties = params
            .default_properties
            .take()
            .unwrap_or_else(default_property_set);
        let (driver, windows, params) = Self::prepare(params, proxy);

        masonry_winit::run_with::<VelloRenderer, _>(
            params,
            event_loop,
            windows,
            driver,
            default_properties,
        )
    }

    /// Builds the [`XilemApp`] state, the initial windows, and [`MasonryAppParams`].
    ///
    /// The given event proxy sends stateless events to the winit event loop
    /// when a background thread requires a logic update.
    pub fn prepare<WinitEvent: From<WakeUpEvent> + Send + Sync>(
        params: XilemAppParams<State, Logic>,
        proxy: EventLoopProxy<WinitEvent>,
    ) -> (Self, Vec<NewWindow>, MasonryAppParams) {
        let wake_up_proxy = Arc::new(move || {
            proxy
                .send_event(WakeUpEvent.into())
                .map_err(|_| EventLoopClosed(WakeUpEvent))
        });
        Self::prepare_with_waker(params, wake_up_proxy)
    }

    fn prepare_with_waker(
        params: XilemAppParams<State, Logic>,
        wake_up_proxy: Arc<ProxyFn>,
    ) -> (Self, Vec<NewWindow>, MasonryAppParams) {
        let (snd_async_action, rcv_async_action) = tokio::sync::mpsc::unbounded_channel();
        let mut driver = Self {
            state: params.state,
            logic: params.logic,
            windows: HashMap::new(),
            background_proxy: BackgroundProxy::new(wake_up_proxy.clone()),
            wake_up_proxy,
            snd_async_action,
            rcv_async_action,
            runtime: params.runtime,
            default_base_color: params.default_base_color,
            start_callback: params.on_start,
            wgpu_ready_callback: params.on_wgpu_ready,
            global_callback: params.global_callback,
            closed_window_events: VecDeque::new(),
        };
        let windows = (driver.logic)(&mut driver.state)
            .filter_map(|view| {
                if driver.windows.contains_key(&view.id) {
                    warn_duplicate_window(view.id);
                    return None;
                }
                Some(driver.build_window(view))
            })
            .collect();
        (driver, windows, params.masonry)
    }
}

impl<State, Logic, WindowIter> XilemApp<State, Logic>
where
    State: 'static,
    Logic: FnMut(&mut State) -> WindowIter,
    WindowIter: Iterator<Item = WindowView<State>>,
{
    fn build_window(&mut self, mut window_view: WindowView<State>) -> NewWindow {
        window_view
            .base_color
            .get_or_insert(self.default_base_color);

        let proxy = WindowProxy {
            id: window_view.id,
            sender: self.snd_async_action.clone(),
            waker: self.wake_up_proxy.clone(),
        };
        let id = window_view.id;
        let ctx = ViewCtx::new(Arc::new(proxy), self.runtime.clone());
        let (window, new_window) = MountedView::build(window_view, ctx, &mut self.state);
        self.windows.insert(id, window);
        new_window.0
    }

    pub(crate) fn create_window(
        &mut self,
        driver_ctx: &mut DriverCtx<'_>,
        view: WindowView<State>,
    ) {
        driver_ctx.create_window(self.build_window(view));
    }

    fn close_window(&mut self, window_id: WindowId, ctx: &mut DriverCtx<'_>) {
        let mut window = self.windows.remove(&window_id).unwrap();
        window.teardown(ctx.window(window_id));
        self.closed_window_events.append(&mut window.take_events());
        ctx.close_window(window_id);
    }

    fn run_logic(&mut self, driver_ctx: &mut DriverCtx<'_>) {
        let mut returned_ids = HashSet::new();
        for next_view in (self.logic)(&mut self.state) {
            if !returned_ids.insert(next_view.id) {
                warn_duplicate_window(next_view.id);
                continue;
            }

            match self.windows.get_mut(&next_view.id) {
                Some(window) => {
                    let id = next_view.id;
                    window.rebuild(next_view, driver_ctx.window(id), &mut self.state);
                }
                None => self.create_window(driver_ctx, next_view),
            }
        }

        let to_be_closed: Vec<_> = self
            .windows
            .keys()
            .copied()
            .filter(|id| !returned_ids.contains(id))
            .collect();
        for window_id in to_be_closed {
            self.close_window(window_id, driver_ctx);
        }
    }
}

impl<State, Logic, WindowIter> XilemApp<State, Logic>
where
    State: 'static,
    Logic: FnMut(&mut State) -> WindowIter,
    WindowIter: Iterator<Item = WindowView<State>>,
{
    fn handle_message_result(
        &mut self,
        window_id: WindowId,
        masonry_ctx: &mut DriverCtx<'_>,
        message_result: MessageResult<()>,
    ) {
        match message_result {
            // The semantics here haven't exactly been worked out.
            // This version of the implementation is based on the assumptions that:
            // 1) `MessageResult::Action` means that the app's state has changed (and so the logic needs to be reran)
            // 2) `MessageResult::RequestRebuild` requires that the app state is *not* rebuilt; this allows
            //     avoiding infinite loops.
            MessageResult::Action(()) => {
                self.run_logic(masonry_ctx);
            }
            MessageResult::RequestRebuild => {
                self.windows
                    .get_mut(&window_id)
                    .unwrap()
                    .rebuild_current(masonry_ctx.window(window_id), &mut self.state);
            }
            MessageResult::Nop => {}
            MessageResult::Stale => {
                tracing::info!("Discarding message");
            }
        };
    }

    fn take_events(&mut self) -> VecDeque<GlobalMessage> {
        let mut queue = std::mem::take(&mut self.closed_window_events);
        for window in self.windows.values_mut() {
            queue.append(&mut window.take_events());
        }
        queue
    }

    fn process_global_queue(&mut self, before_rebuild: bool) {
        let queue = self.take_events();
        self.deliver_events(queue, before_rebuild);
    }

    fn deliver_pending_events(&mut self) {
        let queue = self.take_events();
        if !queue.is_empty() {
            self.deliver_events(queue, false);
        }
    }

    fn deliver_events(&mut self, queue: VecDeque<GlobalMessage>, before_rebuild: bool) {
        if let Some(global_callback) = &mut self.global_callback {
            let mut ctx = BackgroundCtx::new(&self.background_proxy, before_rebuild);
            global_callback(&mut ctx, queue, &mut self.state);
        }
    }

    fn process_wake(&mut self, mut dispatch: impl FnMut(&mut Self, WakeWork)) {
        // A wake requested by a callback during this pass is work for the next pass.
        let background = self.background_proxy.take_pending_wake();
        while let Ok(action) = self.rcv_async_action.try_recv() {
            dispatch(self, WakeWork::Task(action));
        }
        if background {
            dispatch(self, WakeWork::Background);
        }
    }

    fn route_task(&mut self, action: AsyncAction, ctx: &mut DriverCtx<'_>) {
        let AsyncAction(window_id, id_path, message) = action;
        let Some(window) = self.windows.get_mut(&window_id) else {
            tracing::warn!(
                window_id = window_id.trace(),
                "called on_async_action for unknown window"
            );
            return;
        };

        let result = window.dispatch_message(
            id_path.to_vec(),
            message.into(),
            ctx.window(window_id),
            &mut self.state,
        );
        self.handle_message_result(window_id, ctx, result);
        self.process_global_queue(false);
    }
}

impl<State, Logic, WindowIter> AppDriver for XilemApp<State, Logic>
where
    State: 'static,
    Logic: FnMut(&mut State) -> WindowIter,
    WindowIter: Iterator<Item = WindowView<State>>,
{
    fn on_action(
        &mut self,
        window_id: WindowId,
        masonry_ctx: &mut DriverCtx<'_>,
        widget_id: WidgetId,
        action: ErasedAction,
    ) {
        let Some(window) = self.windows.get_mut(&window_id) else {
            tracing::warn!(
                window_id = window_id.trace(),
                "called on_action for unknown window"
            );
            return;
        };

        if let Some(result) = window.dispatch_action(
            (action, widget_id),
            masonry_ctx.window(window_id),
            &mut self.state,
        ) {
            self.handle_message_result(window_id, masonry_ctx, result);
            self.process_global_queue(false);
        }
    }

    fn on_wake_up(&mut self, masonry_ctx: &mut DriverCtx<'_>) {
        self.process_wake(|app, work| match work {
            WakeWork::Task(action) => app.route_task(action, masonry_ctx),
            WakeWork::Background => {
                app.process_global_queue(true);
                app.run_logic(masonry_ctx);
                app.deliver_pending_events();
            }
        });
    }

    fn on_wgpu_ready(&mut self, wgpu: &WgpuContext<'_>) {
        if let Some(callback) = &mut self.wgpu_ready_callback {
            callback(wgpu);
        }
    }

    fn on_first_windows_created(&mut self, window_ids: Vec<WindowId>, ctx: &mut DriverCtx<'_>) {
        // Calls callback functions after windows creation.
        if let Some(cb) = self.start_callback.take() {
            cb(window_ids, ctx);
        }
        self.deliver_pending_events();
    }

    fn on_close_window_requested(&mut self, window_id: WindowId, ctx: &mut DriverCtx<'_>) {
        let Some(window) = self.windows.get(&window_id) else {
            return;
        };
        let view = window.view();
        let should_exit = view.exit_on_close;
        view.on_close(&mut self.state);
        if should_exit {
            ctx.exit();
        } else {
            self.run_logic(ctx);
            self.deliver_pending_events();
        }
    }

    fn on_exit(&mut self, ctx: &mut DriverCtx<'_>) {
        for (id, mut window) in self.windows.drain() {
            if let Some(native) = ctx.try_window(id) {
                window.teardown(native);
                self.closed_window_events.append(&mut window.take_events());
                ctx.close_window(id);
            }
        }
        self.deliver_pending_events();
    }
}

fn warn_duplicate_window(id: WindowId) {
    tracing::error!(
        window_id = id.trace(),
        "logic function returned two windows with the same id, ignoring the duplicate"
    );
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use masonry_winit::WindowId;

    use super::{WakeWork, XilemApp};
    use crate::XilemAppParams;
    use crate::core::{RawProxy, SendMessage};
    use crate::proxy::WindowProxy;

    #[test]
    fn a_fixed_burst_of_task_and_image_wakes_adds_no_background_rebuilds() {
        const BURST: usize = 128;
        let winit_wakes = Arc::new(AtomicUsize::new(0));
        let wake_count = winit_wakes.clone();
        let params = XilemAppParams::new_with_windows(0, |_| std::iter::empty())
            .with_global_callback(|ctx, events, count| {
                assert!(events.is_empty());
                if ctx.is_background_wake() {
                    *count += 1;
                } else {
                    // A synchronous state change needs to request its own rebuild.
                    *count += 10;
                    ctx.proxy().wake().unwrap();
                }
            });
        let (mut app, _, _) = XilemApp::prepare_with_waker(
            params,
            Arc::new(move || {
                wake_count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }),
        );
        let window = WindowProxy {
            id: WindowId::next(),
            sender: app.snd_async_action.clone(),
            waker: app.wake_up_proxy.clone(),
        };
        for i in 0..BURST {
            window
                .send_message(Arc::from([]), SendMessage::new(i))
                .unwrap();
        }
        assert_eq!(winit_wakes.load(Ordering::Relaxed), BURST);

        let mut tasks = Vec::new();
        for _ in 0..BURST * 2 {
            app.process_wake(|_, work| match work {
                WakeWork::Task(action) => tasks.push(*action.2.downcast::<usize>().unwrap()),
                WakeWork::Background => panic!("ordinary wakes scheduled a background rebuild"),
            });
        }
        assert!(tasks.into_iter().eq(0..BURST));

        app.process_global_queue(false);
        assert_eq!(winit_wakes.load(Ordering::Relaxed), BURST + 1);
        let mut background_rebuilds = 0;
        app.process_wake(|app, work| {
            assert!(matches!(work, WakeWork::Background));
            app.process_global_queue(true);
            background_rebuilds += 1;
        });
        assert_eq!(background_rebuilds, 1);
        assert_eq!(app.state, 11);

        for _ in 0..BURST {
            app.background_proxy.wake().unwrap();
        }
        for _ in 0..=BURST {
            app.process_wake(|app, work| {
                assert!(matches!(work, WakeWork::Background));
                app.process_global_queue(true);
                background_rebuilds += 1;
            });
        }
        assert_eq!(background_rebuilds, 2);
        assert_eq!(app.state, 12);
    }

    #[test]
    fn a_change_during_wake_processing_schedules_the_next_pass() {
        let params = XilemAppParams::new_with_windows((), |_| std::iter::empty());
        let (mut app, _, _) = XilemApp::prepare_with_waker(params, Arc::new(|| Ok(())));
        app.snd_async_action
            .send(super::AsyncAction(
                WindowId::next(),
                Arc::from([]),
                SendMessage::new(()),
            ))
            .unwrap();

        app.process_wake(|app, work| {
            assert!(matches!(work, WakeWork::Task(_)));
            app.background_proxy.wake().unwrap();
        });
        let mut background_rebuilds = 0;
        app.process_wake(|_, work| {
            assert!(matches!(work, WakeWork::Background));
            background_rebuilds += 1;
        });
        app.process_wake(|_, _| panic!("the wake was already processed"));
        assert_eq!(background_rebuilds, 1);
    }
}
