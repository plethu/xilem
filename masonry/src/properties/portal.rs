// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;

use crate::core::{Property, UpdateCtx};
use crate::layout::Length;

/// Declares if the scroll bar collapses when not being hovered.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct AutoHideScrollBar(pub bool);

impl Property for AutoHideScrollBar {
    fn static_default() -> &'static Self {
        static DEFAULT: AutoHideScrollBar = AutoHideScrollBar(false);
        &DEFAULT
    }
}

/// How much of a [`Portal`](crate::widgets::Portal) an arrow takes at its top or its bottom, while
/// there is more to scroll to that way.
///
/// The arrow uses [`ContentColor`](crate::properties::ContentColor) when configured, and
/// the [default text color](crate::theme::TEXT_COLOR) otherwise.
/// The portal clips [snap areas](masonry_core::doc::masonry_concepts#scroll-snapping) that
/// cannot show whole at the current stop. Taller areas can scroll through the space between hints.
///
/// With a length of zero there is no arrow, and nothing is hidden.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollHint {
    /// The length along the scrolling axis, capped at a quarter of the viewport height.
    pub length: Length,
}

impl Property for ScrollHint {
    fn static_default() -> &'static Self {
        static DEFAULT: ScrollHint = ScrollHint {
            length: Length::ZERO,
        };
        &DEFAULT
    }
}

impl Default for ScrollHint {
    fn default() -> Self {
        *Self::static_default()
    }
}

impl ScrollHint {
    /// Helper function to be called in [`Widget::property_changed`](crate::core::Widget::property_changed).
    pub fn prop_changed(ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        if property_type == TypeId::of::<Self>() {
            ctx.request_layout();
        }
    }
}
