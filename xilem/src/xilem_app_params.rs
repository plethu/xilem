// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::collections::VecDeque;
use std::iter::Once;
use std::sync::Arc;

use masonry::core::DefaultProperties;
use masonry::peniko::{Blob, Color};
use masonry::theme::BACKGROUND_COLOR;
use masonry_winit::{DriverCtx, MasonryAppParams, WgpuContext, WindowId};
use tokio::runtime::Runtime as TokioRuntime;
use xilem_masonry::GlobalMessage;

use crate::window_options::WindowCallbacks;
use crate::xilem_app::{GlobalCallback, StartCallback, WgpuReadyCallback};
use crate::{BackgroundCtx, WidgetView, WindowOptions, WindowView};

/// Parameters for making a Xilem app.
#[must_use]
pub struct XilemAppParams<State, Logic> {
    pub(crate) state: State,
    pub(crate) logic: Logic,
    pub(crate) runtime: Arc<TokioRuntime>,
    pub(crate) default_properties: Option<DefaultProperties>,
    pub(crate) default_base_color: Color,
    pub(crate) masonry: MasonryAppParams,
    // Callback invoked once on startup, after windows creation.
    pub(crate) on_start: Option<Box<StartCallback>>,
    pub(crate) on_wgpu_ready: Option<Box<WgpuReadyCallback>>,
    pub(crate) global_callback: Option<Box<GlobalCallback<State>>>,
}

impl<State> XilemAppParams<State, Box<dyn FnMut(&mut State) -> Once<WindowView<State>>>> {
    /// Create an app params for a single-window app with fixed window attributes
    /// that exits once the window is closed.
    ///
    /// If you want to have multiple windows or change e.g. the window title depending
    /// on the state you should instead use [`Self::new_with`] (which this function wraps).
    pub fn new<View>(
        state: State,
        logic: impl FnMut(&mut State) -> View + 'static,
        window_options: WindowOptions<State>,
    ) -> Self
    where
        View: WidgetView<State>,
    {
        Self::new_with_runtime(
            state,
            logic,
            window_options,
            Arc::new(TokioRuntime::new().unwrap()),
        )
    }

    /// Same as [`Self::new`] but allows passing an existing tokio runtime.
    pub fn new_with_runtime<View>(
        state: State,
        mut logic: impl FnMut(&mut State) -> View + 'static,
        window_options: WindowOptions<State>,
        tokio_rt: Arc<TokioRuntime>,
    ) -> Self
    where
        View: WidgetView<State>,
    {
        let window_id = WindowId::next();
        let callbacks = Arc::new(window_options.callbacks);
        XilemAppParams::new_with(
            state,
            Box::new(move |state| {
                let callbacks = callbacks.clone();
                // TODO - This is ridiculously verbose.
                let on_close = move |state: &mut State| {
                    if let Some(on_close) = &callbacks.on_close {
                        on_close(state);
                    }
                };
                std::iter::once(
                    crate::window(window_id, String::new(), logic(state))
                        .with_options(|_| WindowOptions {
                            reactive: window_options.reactive.clone(),
                            initial: window_options.initial.clone(),
                            callbacks: WindowCallbacks {
                                on_close: Some(Box::new(on_close)),
                            },
                        })
                        .with_exit_on_close(true),
                )
            }),
            tokio_rt,
        )
    }
}

impl<State, Logic, WindowIter> XilemAppParams<State, Logic>
where
    State: 'static,
    Logic: FnMut(&mut State) -> WindowIter + 'static,
    WindowIter: Iterator<Item = WindowView<State>>,
{
    /// Initialize the params for your app with an app logic function that returns a window iterator.
    pub fn new_with_windows(state: State, logic: Logic) -> Self {
        Self::new_with(state, logic, Arc::new(TokioRuntime::new().unwrap()))
    }

    /// Initialize the params for your app with a custom runtime and an app logic function that returns a window iterator.
    pub fn new_with(state: State, logic: Logic, runtime: Arc<TokioRuntime>) -> Self {
        Self {
            state,
            logic,
            runtime,
            default_properties: None,
            default_base_color: BACKGROUND_COLOR,
            masonry: MasonryAppParams::default(),
            on_start: None,
            on_wgpu_ready: None,
            global_callback: None,
        }
    }

    /// Load a font when this `Xilem` is run.
    ///
    /// This is an interim API whilst font lifecycles are determined.
    pub fn with_font(mut self, data: impl Into<Blob<u8>>) -> Self {
        self.masonry.fonts.push(data.into());
        self
    }

    /// Sets default properties for the app's widget trees.
    ///
    /// To set the default font size, use
    /// [`masonry::theme::set_default_text_size`] on the properties before passing them here.
    pub fn with_default_properties(mut self, default_properties: DefaultProperties) -> Self {
        self.default_properties = Some(default_properties);
        self
    }

    /// Sets default base color of windows.
    pub fn with_default_base_color(mut self, default_base_color: Color) -> Self {
        self.default_base_color = default_base_color;
        self
    }

    /// Chooses the adapter power preference for Masonry.
    ///
    /// See [`MasonryAppParams::with_wgpu_power_preference`] for environment overrides.
    pub fn with_wgpu_power_preference(mut self, preference: wgpu::PowerPreference) -> Self {
        self.masonry = self.masonry.with_wgpu_power_preference(preference);
        self
    }

    /// Registers a callback for when Masonry creates its wgpu device.
    ///
    /// The [`WgpuContext`] gives the device and queue, and the
    /// [`ExternalImages`](masonry_winit::ExternalImages) that show the app's own
    /// textures through [`image_from_brush`](crate::views::image_from_brush).
    /// The callback runs only when Masonry presents through wgpu.
    pub fn with_on_wgpu_ready(mut self, callback: impl FnMut(&WgpuContext<'_>) + 'static) -> Self {
        self.on_wgpu_ready = Some(Box::new(callback));
        self
    }

    /// Registers a callback to be called once the application has started
    pub fn with_on_start(
        mut self,
        callback: impl FnOnce(Vec<WindowId>, &mut DriverCtx<'_>) + 'static,
    ) -> Self {
        self.on_start = Some(Box::new(callback));
        self
    }

    /// Registers a callback for requests from the app's windows.
    ///
    /// It runs after routed actions and task messages, and delivers events from
    /// window creation, rebuild, and close. An explicit background wake invokes
    /// it before rebuilding app logic, even if the queue is empty.
    ///
    /// If the callback changes state outside a background wake, call
    /// `ctx.proxy().wake()` after the change to schedule a rebuild. Wake only when
    /// state changes to avoid repeatedly scheduling callbacks on an empty queue.
    pub fn with_global_callback(
        mut self,
        callback: impl FnMut(&mut BackgroundCtx<'_>, VecDeque<GlobalMessage>, &mut State) + 'static,
    ) -> Self {
        self.global_callback = Some(Box::new(callback));
        self
    }
}
