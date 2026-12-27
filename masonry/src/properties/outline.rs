// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;

use crate::core::{PaintCtx, Property, UpdateCtx};
use crate::imaging::Painter;
use crate::kurbo::{Join, Rect, Stroke};
use crate::layout::Length;
use crate::peniko::Color;
use crate::properties::BorderColor;

/// The line drawn around a control and its label, such as a
/// [`Checkbox`](crate::widgets::Checkbox)'s.
///
/// It takes no space in layout, so leave room for its width and 1 more on each side. What lies beside
/// the control can cover it, and a parent that clips its content cuts it off.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Outline {
    /// A line in the [`BorderColor`], only while the control is hovered or focused.
    #[default]
    Auto,

    /// No line.
    None,

    /// This line, in every state that it is set for.
    Line {
        /// The width of the line. There is none if this is zero.
        width: Length,

        /// The radius of the line's corners.
        radius: Length,

        /// The color of the line.
        color: Color,
    },
}

/// The corner radius of what a control and its label take up together.
pub(crate) const LABELLED_RADIUS: f64 = 2.;

/// The space between a control and its outline.
const GAP: f64 = 1.;

const AUTO_WIDTH: Length = Length::const_px(2.);

impl Property for Outline {
    fn static_default() -> &'static Self {
        &Self::Auto
    }
}

impl Outline {
    /// Helper function to be called in [`Widget::property_changed`](crate::core::Widget::property_changed).
    pub fn prop_changed(ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        if property_type == TypeId::of::<Self>() {
            // The widgets that have an outline paint it under their content.
            ctx.request_pre_paint();
        }
    }

    /// Paints the line around the outside of a rect with this corner radius.
    pub(crate) fn paint(
        self,
        ctx: &PaintCtx<'_>,
        painter: &mut Painter<'_>,
        rect: Rect,
        corner_radius: f64,
        border_color: BorderColor,
    ) {
        let (width, radius, color) = match self {
            Self::Auto if ctx.is_focus_target() || ctx.is_hovered() => {
                (AUTO_WIDTH, None, border_color.color)
            }
            Self::Line {
                width,
                radius,
                color,
            } if width.get() > 0. => (width, Some(radius.get()), color),
            Self::Auto | Self::None | Self::Line { .. } => return,
        };
        let width = width.get();
        // Strokes are centered on their path.
        let distance = GAP + width / 2.;
        let radius = radius.unwrap_or(corner_radius + distance);
        let (path, width) = ctx.snap_outline(rect.inflate(distance, distance), width);
        // Miter joins, as a line without a radius has square corners.
        let stroke = Stroke::new(width).with_join(Join::Miter);
        painter
            .stroke(path.to_rounded_rect(radius), &stroke, color)
            .draw();
    }

    /// Paints the line along the inside of a rect with this corner radius.
    ///
    /// This is for a widget at the edge of a parent that clips it.
    pub(crate) fn paint_inside(
        self,
        ctx: &PaintCtx<'_>,
        painter: &mut Painter<'_>,
        rect: Rect,
        corner_radius: f64,
        border_color: BorderColor,
    ) {
        let width = match self {
            Self::Line { width, .. } => width,
            Self::Auto | Self::None => AUTO_WIDTH,
        };
        let taken = GAP + width.get();
        let rect = rect.inflate(-taken, -taken);
        self.paint(ctx, painter, rect, corner_radius - taken, border_color);
    }
}
