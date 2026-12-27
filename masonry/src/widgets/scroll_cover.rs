// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::ops::Range;

use accesskit::{Node, Role};
use tracing::{Span, trace_span};

use crate::core::{
    AccessCtx, AllowRawMut, AsDynWidget, ChildrenIds, LayoutCtx, MeasureCtx, NoAction, PaintCtx,
    PropertiesRef, QueryCtx, RegisterCtx, Widget, WidgetId, WidgetRef, find_widget_under_pointer,
};
use crate::imaging::Painter;
use crate::kurbo::{Axis, BezPath, Cap, Point, Rect, Size, Stroke};
use crate::layout::{LenReq, Length};
use crate::peniko::Color;
use crate::properties::Background;

/// What a [`Portal`](crate::widgets::Portal) paints over the ends of its content, but under its
/// scroll bars: the arrows of a [`ScrollHint`](crate::properties::ScrollHint), and what they hide.
///
/// What it hides can't be pressed.
#[derive(Debug)]
pub(crate) struct ScrollCover {
    pub(crate) hint_length: f64,
    /// Whether there is a hint at the top, and at the bottom.
    pub(crate) has_more: [bool; 2],
    /// The part of the view that isn't covered, from its top.
    pub(crate) shown: Range<f64>,
    /// Where the view ends, above a scroll bar if there is one below.
    pub(crate) view_end: f64,
    pub(crate) background: Background,
    pub(crate) arrow_color: Color,
}

impl Default for ScrollCover {
    fn default() -> Self {
        Self {
            hint_length: 0.,
            has_more: [false; 2],
            shown: 0. ..0.,
            view_end: 0.,
            background: Background::Color(Color::TRANSPARENT),
            arrow_color: Color::TRANSPARENT,
        }
    }
}

impl AllowRawMut for ScrollCover {}

/// Paints an arrow that points at `edge`, in a hint of `length` from there into the view.
///
/// `length` is negative at the end of the view.
fn paint_arrow(painter: &mut Painter<'_>, center: f64, edge: f64, length: f64, color: Color) {
    // Leaves the same space at the tip and at the open end.
    let tip = edge + length * 0.25;
    let open_end = edge + length * 0.7;
    let half_width = length.abs() / 2.;
    let mut arrow = BezPath::new();
    arrow.move_to((center - half_width, open_end));
    arrow.line_to((center, tip));
    arrow.line_to((center + half_width, open_end));
    let stroke = Stroke::new(length.abs() / 6.).with_caps(Cap::Round);
    painter.stroke(arrow, &stroke, color).draw();
}

// --- MARK: IMPL WIDGET
impl Widget for ScrollCover {
    type Action = NoAction;

    fn register_children(&mut self, _ctx: &mut RegisterCtx<'_>) {}

    fn measure(
        &mut self,
        _ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        _axis: Axis,
        _len_req: LenReq,
        _cross_length: Option<Length>,
    ) -> Length {
        Length::ZERO
    }

    fn layout(&mut self, _ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, _size: Size) {}

    fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        if self.hint_length <= 0. {
            return;
        }
        let view = ctx.content_box();
        let background = self.background.get_peniko_brush_for_rect(view);
        let [before, after] = self.has_more;
        let ends = [
            (before, view.y0, 1., view.y0..view.y0 + self.shown.start),
            (
                after,
                view.y0 + self.view_end,
                -1.,
                view.y0 + self.shown.end..view.y1,
            ),
        ];
        for (_, edge, inward, hidden) in ends.into_iter().filter(|(has_more, ..)| *has_more) {
            let hidden = Rect::new(view.x0, hidden.start, view.x1, hidden.end);
            painter.fill(ctx.snap_rect(hidden), &background).draw();
            let length = inward * self.hint_length;
            paint_arrow(painter, view.center().x, edge, length, self.arrow_color);
        }
    }

    fn find_widget_under_pointer<'c>(
        &'c self,
        ctx: QueryCtx<'c>,
        pos: Point,
    ) -> Option<WidgetRef<'c, dyn Widget>> {
        let y = ctx.to_local(pos).y;
        let [before, after] = self.has_more;
        let is_covered = before && y < self.shown.start || after && y >= self.shown.end;
        if self.hint_length > 0. && is_covered {
            find_widget_under_pointer(self.as_dyn(), ctx, pos)
        } else {
            None
        }
    }

    fn accessibility_role(&self) -> Role {
        Role::GenericContainer
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        _node: &mut Node,
    ) {
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("ScrollCover", id = id.trace())
    }
}
