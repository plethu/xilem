// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use tree_arena::ArenaRef;

use crate::core::WidgetArenaNode;
use crate::kurbo::{Affine, Rect};

/// The bounds of a widget marked as a scrolling stop.
///
/// See [scroll snapping](crate::doc::masonry_concepts#scroll-snapping).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapArea {
    /// The widget's layout border-box.
    pub rect: Rect,
    /// The layout border-box of the innermost snap area around this one, if there is one.
    pub group: Option<Rect>,
}

/// Adds the innermost laid-out snap areas in tree order.
/// `transform` maps this node's border box to the queried child's border box.
pub(crate) fn collect_snap_areas(
    node: ArenaRef<'_, WidgetArenaNode>,
    transform: Affine,
    group: Option<Rect>,
    areas: &mut Vec<SnapArea>,
) {
    let state = &node.item.state;
    if state.is_explicitly_stashed || !state.has_snap_areas {
        return;
    }
    let area = state
        .is_snap_area
        .then(|| transform.transform_rect_bbox(state.layout_border_box_size.to_rect()));
    let len_before = areas.len();
    // Another scrolling area snaps to its own content.
    if state.layout_clip_path.is_none() {
        for id in node.item.widget.children_ids() {
            let child = node.children.item(id).unwrap();
            let state = &child.item.state;
            if state.has_snap_areas && !state.is_explicitly_stashed {
                let local = state
                    .transform
                    .then_translate(state.layout_origin.to_vec2());
                collect_snap_areas(child, transform * local, area.or(group), areas);
            }
        }
    }
    if let Some(rect) = area
        && areas.len() == len_before
    {
        areas.push(SnapArea { rect, group });
    }
}
