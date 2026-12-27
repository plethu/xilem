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
/// The arrow is painted in the [`ContentColor`](crate::properties::ContentColor), on the portal's
/// [`Background`](crate::properties::Background). That should be opaque, as it also hides the
/// [snap areas](masonry_core::doc::masonry_concepts#scroll-snapping) that don't show whole.
///
/// The arrows give way when a widget that is scrolled into view doesn't fit between them, and in a
/// view that is shorter than four of them.
///
/// With a length of zero there is no arrow, and nothing is hidden.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollHint {
    /// The length along the scrolling axis.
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
