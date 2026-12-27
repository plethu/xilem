// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use tree_arena::ArenaRef;

use crate::core::{WidgetArenaNode, WidgetState};
use crate::kurbo::{Affine, Rect};

/// Where a widget is that scrolling shouldn't leave cut off.
///
/// See [scroll snapping](crate::doc::masonry_concepts#scroll-snapping).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapArea {
    /// The widget's layout border-box.
    pub rect: Rect,
    /// The layout border-box of the innermost snap area around this one, if there is one.
    pub group: Option<Rect>,
}

/// Maps the border-box coordinate space of this widget to its parent's, by where layout puts it.
///
/// Where it is aligned to isn't known before all of layout is done.
pub(crate) fn layout_transform(state: &WidgetState) -> Affine {
    let translation = state.scroll_translation + state.layout_origin.to_vec2();
    state.transform.then_translate(translation)
}

/// Adds the innermost snap areas from this widget down, in tree order.
///
/// `transform` maps the border-box coordinate space of this widget's parent.
pub(crate) fn collect_snap_areas(
    node: ArenaRef<'_, WidgetArenaNode>,
    transform: Affine,
    group: Option<Rect>,
    areas: &mut Vec<SnapArea>,
) {
    let state = &node.item.state;
    if state.is_explicitly_stashed || !state.holds_snap_area {
        return;
    }
    let transform = transform * layout_transform(state);
    let rect = transform.transform_rect_bbox(state.layout_border_box_size.to_rect());
    let len_before = areas.len();
    // Another scrolling area snaps to its own content.
    if state.layout_clip_path.is_none() {
        let group = if state.is_snap_area {
            Some(rect)
        } else {
            group
        };
        for id in node.item.widget.children_ids() {
            if let Some(child) = node.children.item(id) {
                collect_snap_areas(child, transform, group, areas);
            }
        }
    }
    if state.is_snap_area && areas.len() == len_before {
        areas.push(SnapArea { rect, group });
    }
}
