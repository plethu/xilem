// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use crate::core::{QueryCtx, Widget, WidgetRef};
use crate::kurbo::{Point, Rect, Shape};
use crate::properties::{Background, BorderColor, BorderWidth, CornerRadius};

pub(crate) fn subtree_covers(widget: WidgetRef<'_, dyn Widget>, pos: Point) -> bool {
    let ctx = *widget.ctx();
    if ctx.is_stashed() || !ctx.bounding_box().contains(pos) {
        return false;
    }

    let local_pos = if let Some(clip) = ctx.clip_path() {
        let point = ctx.to_local(pos);
        if !clip.contains(point) {
            return false;
        }
        Some(point)
    } else {
        None
    };

    if ctx.propagates_pointer_interaction()
        && widget
            .children_ids()
            .iter()
            .rev()
            .any(|&id| subtree_covers(ctx.get(id), pos))
    {
        return true;
    }

    if !ctx.accepts_pointer_interaction() {
        return false;
    }
    let local_pos = local_pos.unwrap_or_else(|| ctx.to_local(pos));
    ctx.border_box().contains(local_pos) && widget.covers(&ctx, local_pos)
}

/// Returns the standard coverage used by [`Widget::covers`].
///
/// Use this from an override to combine custom drawing with styled coverage. The point is
/// in content-box coordinates and the caller has checked the widget's bounds and clips.
pub fn default_widget_coverage(ctx: &QueryCtx<'_>, pos: Point) -> bool {
    if ctx.accepts_focus() {
        return true;
    }

    let has_background = match ctx.get_prop::<Background>() {
        Background::Color(color) => color.components[3] > 0.0,
        Background::Gradient(gradient) => gradient
            .stops
            .iter()
            .any(|stop| stop.color.components[3] > 0.0),
    };
    let border_width = ctx.get_prop::<BorderWidth>().snapped(ctx.scale_factor());
    let has_border =
        border_width.width.get() > 0.0 && ctx.get_prop::<BorderColor>().color.components[3] > 0.0;
    if !has_background && !has_border {
        return false;
    }

    let bounds = ctx.border_box();
    let corners = ctx.get_prop::<CornerRadius>();
    (has_background && border_width.bg_rect(bounds, corners).contains(pos))
        || (has_border && border_covers(bounds, border_width, *corners, pos))
}

fn border_covers(bounds: Rect, width: BorderWidth, corners: CornerRadius, pos: Point) -> bool {
    let centerline = width.border_rect(bounds, &corners);
    let radius = centerline.radii().top_left;
    let half_width = width.width.get() / 2.0;
    // A zero-radius centerline has mitered corners. Rounded strokes offset the centerline arcs.
    if radius > 0.0 && !bounds.to_rounded_rect(radius + half_width).contains(pos) {
        return false;
    }
    let inner = bounds.inset(-width.width.get());
    let inside_fill = inner.contains(pos)
        && inner
            .to_rounded_rect((radius - half_width).max(0.0))
            .contains(pos);
    !inside_fill
}
