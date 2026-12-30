// Copyright 2024 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use kurbo::{Affine, Point};
use tracing::info_span;
use tree_arena::ArenaMut;

use crate::app::{RenderRoot, RenderRootState};
use crate::core::{ComposeCtx, PropertyArena, WidgetArenaNode};
use crate::layout::PixelGrid;
use crate::passes::{enter_span_if, recurse_on_children};

// --- MARK: RECURSE
fn compose_widget(
    global_state: &mut RenderRootState,
    property_arena: &PropertyArena,
    node: ArenaMut<'_, WidgetArenaNode>,
    parent_transformed: bool,
    parent_window_transform: Affine,
    parent_layout_position: Point,
) {
    let mut children = node.children;
    let widget = &mut *node.item.widget;
    let state = &mut node.item.state;
    let id = state.id;
    let _span = enter_span_if(global_state.trace.compose, state);

    if !parent_transformed && !state.transform_changed && !state.needs_compose {
        return;
    }

    let grid = PixelGrid::new(global_state.scale_factor);
    if !grid.is_whole(parent_layout_position - state.parent_layout_position) {
        // How far a child scrolls to reach the end depends on where the two ends are rounded to.
        state.request_compose = true;
    }
    state.parent_layout_position = parent_layout_position;
    state.align(grid);

    if parent_transformed && state.parent_clip.is_some() {
        state.parent_clip_changed = true;
    }
    let moved_locally = state.transform_changed;
    let transformed = parent_transformed || moved_locally;

    let local_transform = state.compose_local_transform();
    state.window_transform = parent_window_transform * local_transform;

    let paint_box = state.paint_box();
    state.bounding_box = state.window_transform.transform_rect_bbox(paint_box);

    let mut ctx = ComposeCtx {
        global_state,
        widget_state: state,
        children: children.reborrow_mut(),
        property_arena,
    };
    if ctx.widget_state.request_compose {
        widget.compose(&mut ctx);
    }

    // Accessibility nodes carry parent-relative transforms, so only a local transform change
    // alters this node; descendants of a moved ancestor keep their nodes. Repaint at the new
    // position regardless.
    if moved_locally {
        state.request_accessibility = true;
        state.needs_accessibility = true;
    }
    state.needs_paint = true;

    state.needs_compose = false;
    state.request_compose = false;
    state.transform_changed = false;

    let parent_transform = state.window_transform;
    let parent_position = state.layout_position();
    let parent_state = state;
    recurse_on_children(id, widget, children, |mut node| {
        compose_widget(
            global_state,
            property_arena,
            node.reborrow_mut(),
            transformed,
            parent_transform,
            parent_position,
        );
        let child = &mut node.item.state;
        let bounds = child.bounding_box;
        if let Some(clip) = parent_state.child_clip(child) {
            let clip = parent_transform.transform_rect_bbox(clip);
            if clip.overlaps(bounds) {
                parent_state.bounding_box = parent_state.bounding_box.union(clip.intersect(bounds));
            }
        } else {
            parent_state.bounding_box = parent_state.bounding_box.union(bounds);
        }

        parent_state.merge_up(child);
    });
}

// --- MARK: ROOT
/// See the [passes documentation](crate::doc::pass_system#compose-pass).
pub(crate) fn run_compose_pass(root: &mut RenderRoot) {
    let _span = info_span!("compose").entered();

    // If widgets have moved, pointer-related info may be stale.
    // For instance, the "hovered" widget may have moved and no longer be under the pointer.
    if root.root_state().needs_compose {
        root.global_state.needs_pointer_pass = true;
    }

    let root_node = root.widget_arena.get_node_mut(root.root_id());
    compose_widget(
        &mut root.global_state,
        &root.property_arena,
        root_node,
        false,
        Affine::IDENTITY,
        Point::ORIGIN,
    );
}
