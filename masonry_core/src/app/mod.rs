// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Types needed for running a Masonry app.

mod damage;
mod focus_toward;
mod render_root;
mod subwindow_stack;
mod tracing_backend;
mod visual_layers;

pub use damage::{CullingSink, Damage};
pub(crate) use focus_toward::first_stop;
pub use focus_toward::{FocusOutcome, FocusStep};
pub use render_root::{
    ClipboardRequest, RenderRoot, RenderRootOptions, RenderRootSignal, WindowSizePolicy,
};
pub use tracing_backend::{
    TracingSubscriberHasBeenSetError, default_tracing_subscriber, try_init_test_tracing,
    try_init_tracing,
};
pub use visual_layers::{VisualLayer, VisualLayerKind, VisualLayerPlan};

pub(crate) use damage::{
    DamageTracker, PaintGeometry, PaintRecord, SLOTS, SlotChange, axis_aligned, clamp_to,
    hash_child, raster_outset, scene_bounds,
};
pub(crate) use render_root::{ChildAccessNode, MutateCallback, RenderRootState};
