// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::marker::PhantomData;

use masonry::core::ArcStr;
use masonry::widgets::{self, SliderMoved};

use crate::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use crate::{Pod, ViewCtx, WidgetView};

/// A view that displays a [`Slider`] widget.
pub struct Slider<State, Action, F> {
    min: f64,
    max: f64,
    value: f64,
    on_change: F,
    step: Option<f64>,
    disabled: bool,
    accessible_label: Option<ArcStr>,
    accessible_value_text: Option<ArcStr>,
    phantom: PhantomData<fn(State) -> Action>,
}

/// Creates a slider widget for selecting a value from a range.
pub fn slider<State: 'static, Action, F: Fn(&mut State, f64) -> Action + Send + Sync + 'static>(
    min: f64,
    max: f64,
    value: f64,
    on_change: F,
) -> Slider<State, Action, F>
where
    Slider<State, Action, F>: WidgetView<State, Action>,
{
    Slider {
        min,
        max,
        value,
        on_change,
        step: None,
        disabled: false,
        accessible_label: None,
        accessible_value_text: None,
        phantom: PhantomData,
    }
}

impl<State, Action, F> Slider<State, Action, F> {
    /// Sets the stepping interval of the slider.
    pub fn step(mut self, step: f64) -> Self {
        if step > 0.0 {
            self.step = Some(step);
        }
        self
    }
    /// Sets whether the slider is disabled.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Sets the name assistive technology announces for the slider, such as what it chooses.
    pub fn accessible_label(mut self, label: impl Into<ArcStr>) -> Self {
        self.accessible_label = Some(label.into());
        self
    }

    /// Sets the value as assistive technology says it, such as "2.5 seconds of 8", in place of
    /// the bare number. See [`widgets::Slider::with_accessible_value_text`] for the platforms
    /// that speak it.
    pub fn accessible_value_text(mut self, text: impl Into<ArcStr>) -> Self {
        self.accessible_value_text = Some(text.into());
        self
    }
}

impl<State, Action, F> ViewMarker for Slider<State, Action, F> {}
impl<F, State, Action> View<State, Action, ViewCtx> for Slider<State, Action, F>
where
    State: 'static,
    Action: 'static,
    F: Fn(&mut State, f64) -> Action + Send + Sync + 'static,
{
    type Element = Pod<widgets::Slider>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _: &mut State) -> (Self::Element, Self::ViewState) {
        (
            ctx.with_action_widget(|ctx| {
                let mut widget = widgets::Slider::new(self.min, self.max, self.value);
                if let Some(step) = self.step {
                    widget = widget.with_step(step);
                }
                if let Some(label) = &self.accessible_label {
                    widget = widget.with_accessible_label(label.clone());
                }
                if let Some(text) = &self.accessible_value_text {
                    widget = widget.with_accessible_value_text(text.clone());
                }
                let mut pod = ctx.create_pod(widget);
                pod.new_widget.options.disabled = self.disabled;
                pod
            }),
            (),
        )
    }

    fn rebuild(
        &self,
        prev: &Self,
        (): &mut Self::ViewState,
        _: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        _: &mut State,
    ) {
        if prev.disabled != self.disabled {
            element.ctx.set_disabled(self.disabled);
        }
        if prev.value != self.value {
            widgets::Slider::set_value(&mut element, self.value);
        }
        if prev.min != self.min || prev.max != self.max {
            widgets::Slider::set_range(&mut element, self.min, self.max);
        }
        if prev.step != self.step {
            widgets::Slider::set_step(&mut element, self.step);
        }
        if prev.accessible_label != self.accessible_label {
            widgets::Slider::set_accessible_label(&mut element, self.accessible_label.clone());
        }
        if prev.accessible_value_text != self.accessible_value_text {
            widgets::Slider::set_accessible_value_text(
                &mut element,
                self.accessible_value_text.clone(),
            );
        }
    }

    fn teardown(
        &self,
        (): &mut Self::ViewState,
        ctx: &mut ViewCtx,
        element: Mut<'_, Self::Element>,
    ) {
        ctx.teardown_action_source(element);
    }

    fn message(
        &self,
        (): &mut Self::ViewState,
        message: &mut MessageCtx,
        _: Mut<'_, Self::Element>,
        app_state: &mut State,
    ) -> MessageResult<Action> {
        if message.take_first().is_some() {
            tracing::warn!("Got unexpected id path in Slider::message");
            return MessageResult::Stale;
        }
        match message.take_message::<SliderMoved>() {
            Some(value) => MessageResult::Action((self.on_change)(app_state, value.value)),
            None => {
                tracing::error!(
                    "Wrong message type in Slider::message: {message:?}, expected {}",
                    std::any::type_name::<SliderMoved>(),
                );
                MessageResult::Stale
            }
        }
    }
}
