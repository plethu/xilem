// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;

use crate::core::{PaintCtx, Property, UpdateCtx};
use crate::imaging::Painter;
use crate::kurbo::{Join, Rect, Stroke};
use crate::layout::Length;
use crate::peniko::Color;
use crate::properties::BorderColor;
use crate::theme;

/// The line drawn around a control and its label, such as a
/// [`Checkbox`](crate::widgets::Checkbox)'s, or along the inside of a scrolling area, such as a
/// [`Portal`](crate::widgets::Portal).
///
/// It takes no space in layout. Around a control, leave room for its width and 1 more on each side:
/// what lies beside the control can cover it, and a parent that clips its content cuts it off. In a
/// scrolling area it covers what is at the edge, unless the area has a [`Padding`] as wide as the
/// line, which is 4 for [`Auto`](Self::Auto).
///
/// [`Padding`]: crate::properties::Padding
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Outline {
    /// A line in the [`BorderColor`], only while the control is hovered or focused.
    ///
    /// A scrolling area has a light and a dark line while it is focused, as it can have anything
    /// behind it.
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

/// The second line of a scrolling area.
const AREA_CONTRAST_COLOR: Color = Color::BLACK;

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

    /// Whether there is a line in the [`BorderColor`] now.
    pub(crate) fn takes_border_color(self, ctx: &PaintCtx<'_>) -> bool {
        self == Self::Auto && (ctx.is_focus_target() || ctx.is_hovered())
    }

    /// How much of each side of a rect a line along its inside takes, with a gap after it.
    ///
    /// This is zero without a line that can be seen.
    pub(crate) fn inside_length(self, ctx: &PaintCtx<'_>, border_color: BorderColor) -> f64 {
        let is_visible = |color: Color| color.components[3] > 0.;
        match self {
            Self::Line { width, color, .. } if width.get() > 0. && is_visible(color) => {
                width.get() + GAP
            }
            Self::Auto if self.takes_border_color(ctx) && is_visible(border_color.color) => {
                AUTO_WIDTH.get() + GAP
            }
            Self::Auto | Self::None | Self::Line { .. } => 0.,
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
            Self::Auto if self.takes_border_color(ctx) => (AUTO_WIDTH, None, border_color.color),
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

    /// Paints the line along the inside of a scrolling area, over its content.
    ///
    /// Call this from [`Widget::post_paint`](crate::core::Widget::post_paint).
    pub(crate) fn paint_in_area(self, ctx: &PaintCtx<'_>, painter: &mut Painter<'_>) {
        let area = ctx.border_box();
        let paint = |painter: &mut Painter<'_>, width: Length, color| {
            let line = Self::Line {
                width,
                radius: Length::ZERO,
                color,
            };
            line.paint_inside(ctx, painter, area, 0., BorderColor::default());
        };
        match self {
            Self::Auto if ctx.is_focus_target() => {
                // The lighter one covers the outer half.
                let both = AUTO_WIDTH.saturating_add(AUTO_WIDTH);
                paint(painter, both, AREA_CONTRAST_COLOR);
                paint(painter, AUTO_WIDTH, theme::FOCUS_COLOR);
            }
            Self::Line { width, color, .. } => paint(painter, width, color),
            Self::Auto | Self::None => {}
        }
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
        let taken = self.inside_length(ctx, border_color);
        let rect = rect.inflate(-taken, -taken);
        self.paint(ctx, painter, rect, corner_radius - taken, border_color);
    }
}
