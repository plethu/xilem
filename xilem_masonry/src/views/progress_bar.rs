// Copyright 2024 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use masonry::core::ArcStr;
use masonry::widgets;

use crate::core::{MessageCtx, MessageResult, Mut, View, ViewMarker};
use crate::{Pod, ViewCtx, WidgetView};

/// A view which displays a progress bar.
///
/// This can be for showing progress of a task or a download.
pub fn progress_bar(progress: Option<f64>) -> ProgressBar {
    WidgetView::<()>::check_impl_widget_view(ProgressBar {
        progress,
        label_shown: true,
        accessible_value_text: None,
    })
}

/// The [`View`] created by [`progress_bar`].
#[must_use = "View values do nothing unless provided to Xilem."]
pub struct ProgressBar {
    progress: Option<f64>,
    label_shown: bool,
    accessible_value_text: Option<ArcStr>,
}

impl ProgressBar {
    /// Sets whether the percentage is written on the bar, as it is by default.
    ///
    /// Without it, the bar can be thinner than a line of text.
    pub fn label_shown(mut self, shown: bool) -> Self {
        self.label_shown = shown;
        self
    }

    /// Sets the progress as assistive technology says it, such as "3 of 12 chapters", in place
    /// of the bare number.
    ///
    /// It has to change with the progress, as the bar doesn't work it out.
    pub fn accessible_value_text(mut self, text: impl Into<ArcStr>) -> Self {
        self.accessible_value_text = Some(text.into());
        self
    }
}

impl ViewMarker for ProgressBar {}
impl<State: 'static, Action> View<State, Action, ViewCtx> for ProgressBar {
    type Element = Pod<widgets::ProgressBar>;
    type ViewState = ();

    fn build(&self, ctx: &mut ViewCtx, _: &mut State) -> (Self::Element, Self::ViewState) {
        let mut bar = widgets::ProgressBar::new(self.progress).with_label_shown(self.label_shown);
        if let Some(text) = &self.accessible_value_text {
            bar = bar.with_accessible_value_text(text.clone());
        }
        (ctx.with_action_widget(|ctx| ctx.create_pod(bar)), ())
    }

    fn rebuild(
        &self,
        prev: &Self,
        (): &mut Self::ViewState,
        _ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        _: &mut State,
    ) {
        if prev.progress != self.progress {
            widgets::ProgressBar::set_progress(&mut element, self.progress);
        }
        if prev.label_shown != self.label_shown {
            widgets::ProgressBar::set_label_shown(&mut element, self.label_shown);
        }
        if prev.accessible_value_text != self.accessible_value_text {
            widgets::ProgressBar::set_accessible_value_text(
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
        _element: Mut<'_, Self::Element>,
        _app_state: &mut State,
    ) -> MessageResult<Action> {
        tracing::error!(
            ?message,
            "Message arrived in ProgressBar::message, but ProgressBar doesn't consume any messages, this is a bug"
        );
        MessageResult::Stale
    }
}
