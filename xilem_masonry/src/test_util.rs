// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Helpers for testing views against Masonry's test harness.

use std::fmt::Debug;
use std::sync::Arc;

use masonry::core::WidgetId;
use masonry::testing::TestHarness;
use masonry::theme::default_property_set;
use masonry::widgets::Flex;

use crate::core::{ProxyError, RawProxy, SendMessage, View, ViewId};
use crate::{ViewCtx, WidgetView};

#[derive(Debug)]
struct NoProxy;

impl RawProxy for NoProxy {
    fn send_message(&self, _path: Arc<[ViewId]>, _message: SendMessage) -> Result<(), ProxyError> {
        Ok(())
    }

    fn dyn_debug(&self) -> &dyn Debug {
        self
    }
}

/// A view context whose proxy drops every message.
pub(crate) fn view_ctx() -> ViewCtx {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("build a test runtime");
    ViewCtx::new(Arc::new(NoProxy), Arc::new(runtime))
}

/// Mounts `view` and returns the harness and the id of its first child widget.
pub(crate) fn mount(view: impl WidgetView<(), Widget = Flex>) -> (TestHarness<Flex>, WidgetId) {
    let mut ctx = view_ctx();
    let (pod, _) = View::<(), (), _>::build(&view, &mut ctx, &mut ());
    let harness = TestHarness::create_with_size(default_property_set(), pod.new_widget, (300, 100));
    let id = harness.root_widget().children()[0].id();
    (harness, id)
}
