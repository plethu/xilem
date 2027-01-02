// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::collections::HashSet;

use dpi::LogicalPosition;
use smallvec::SmallVec;
use tracing::info_span;

use crate::app::{RenderRoot, RenderRootSignal, RenderRootState};
use crate::core::{CursorIcon, PointerId, PointerInfo, PointerType, TimerData, Update, WidgetId};
use crate::passes::event::cancel_pointer;
use crate::passes::timers::duration_to_timer_ticks;
use crate::passes::update::{PathStatus, run_single_update_pass, update_path_status};

#[derive(Debug)]
pub(crate) struct TrackedPointer {
    pub(crate) info: PointerInfo,
    pub(crate) position: Option<LogicalPosition<f64>>,
    pub(crate) capture: Option<WidgetId>,
    pub(crate) hovered: Option<WidgetId>,
    pub(crate) hit: Option<WidgetId>,
    pub(crate) moved: bool,
    pub(crate) hover_dirty: bool,
}

impl TrackedPointer {
    pub(crate) fn id(&self) -> PointerId {
        self.info.pointer_id.unwrap_or(PointerId::PRIMARY)
    }

    pub(crate) fn new(info: PointerInfo) -> Self {
        Self {
            info,
            position: None,
            capture: None,
            hovered: None,
            hit: None,
            moved: false,
            hover_dirty: false,
        }
    }
}

/// The pointer state associated with one event dispatch, including a hit test at its position.
#[derive(Clone, Copy)]
pub(crate) struct PointerDispatch {
    pub(crate) id: PointerId,
    pub(crate) hovered: Option<WidgetId>,
    pub(crate) allow_capture: bool,
    pub(crate) drives_cursor: bool,
}

impl RenderRootState {
    pub(crate) fn capture_target(&self, id: PointerId) -> Option<WidgetId> {
        self.pointers.get(&id)?.capture
    }

    pub(crate) fn any_pointer_capture(&self) -> Option<WidgetId> {
        self.pointers.values().find_map(|pointer| pointer.capture)
    }

    pub(crate) fn widget_has_capture(&self, id: WidgetId) -> bool {
        self.pointers
            .values()
            .any(|pointer| pointer.capture == Some(id))
    }

    pub(crate) fn cursor_pointer(&self) -> Option<&TrackedPointer> {
        let can_drive_cursor = |pointer: &&TrackedPointer| {
            pointer.info.pointer_type == PointerType::Mouse
                || (pointer.info.pointer_type == PointerType::Unknown
                    && pointer.id().is_primary_pointer())
        };
        self.pointers.values().find(can_drive_cursor)
    }
}

pub(crate) fn hit_test(
    root: &RenderRoot,
    position: Option<LogicalPosition<f64>>,
) -> Option<WidgetId> {
    let pos = position?;
    root.get_widget(root.root_id())
        .expect("root widget not in widget tree")
        .find_widget_under_pointer((pos.x, pos.y).into())
        .map(|widget| widget.id())
}

pub(crate) fn hover_target(
    root: &RenderRoot,
    hit: Option<WidgetId>,
    capture: Option<WidgetId>,
) -> Option<WidgetId> {
    let hit = hit?;
    let target = match capture {
        Some(capture) if capture == hit || root.is_within(hit, capture) => capture,
        Some(_) => return None,
        None => hit,
    };
    root.is_still_interactive(target).then_some(target)
}

pub(crate) fn run_update_pointer_pass(root: &mut RenderRoot) {
    let geometry_changed = std::mem::take(&mut root.global_state.needs_pointer_pass);
    let pointer_changed = std::mem::take(&mut root.global_state.pointer_state_changed);
    if !geometry_changed && !pointer_changed {
        return;
    }
    let _span = info_span!("update_pointer").entered();

    if geometry_changed {
        let invalid: Vec<_> = root
            .global_state
            .pointers
            .values()
            .filter(|pointer| {
                pointer
                    .capture
                    .is_some_and(|id| !root.is_still_interactive(id))
            })
            .map(|pointer| pointer.info)
            .collect();
        for pointer in invalid {
            cancel_pointer(root, pointer);
        }
    }

    let picking = root.global_state.inspector_state.is_picking_widget;
    let hits: SmallVec<[_; 2]> = root
        .global_state
        .pointers
        .values()
        .filter(|pointer| geometry_changed || pointer.hover_dirty)
        .map(|pointer| {
            let hit = if geometry_changed {
                hit_test(root, pointer.position)
            } else {
                pointer.hit
            };
            (pointer.id(), hit, hover_target(root, hit, pointer.capture))
        })
        .collect();
    for (id, hit, hovered) in hits {
        let pointer = root.global_state.pointers.get_mut(&id).unwrap();
        pointer.hit = hit;
        pointer.hovered = hovered;
        pointer.hover_dirty = false;
    }

    if picking {
        let hit = root
            .global_state
            .cursor_pointer()
            .and_then(|pointer| pointer.hit);
        root.global_state.inspector_state.hovered_widget = hit;
        root.root_state_mut().needs_paint = true;
    }

    let mut explicit_active = std::mem::take(&mut root.global_state.explicit_active_widgets);
    explicit_active.retain(|&id| {
        if root.is_still_interactive(id) {
            true
        } else {
            if root.has_widget(id) {
                root.widget_arena.get_state_mut(id).is_explicitly_active = false;
            }
            false
        }
    });
    root.global_state.explicit_active_widgets = explicit_active;

    let active = InteractionPath::new(
        root,
        root.global_state
            .pointers
            .values()
            .filter_map(|pointer| pointer.capture)
            .chain(root.global_state.explicit_active_widgets.iter().copied()),
    );
    let previous = std::mem::take(&mut root.global_state.active_path);
    active.apply(root, &previous, Interaction::Active);
    root.global_state.active_path = active.path;

    let hovered = InteractionPath::new(
        root,
        root.global_state
            .pointers
            .values()
            .filter_map(|pointer| if picking { None } else { pointer.hovered }),
    );
    let previous = std::mem::take(&mut root.global_state.hovered_path);
    hovered.apply(root, &previous, Interaction::Hovered);
    root.global_state.hovered_path = hovered.path;
    if !picking {
        update_cursor(root);
    }
    update_tooltip(root, picking);
}

#[derive(Clone, Copy)]
enum Interaction {
    Active,
    Hovered,
}

struct InteractionPath {
    targets: HashSet<WidgetId>,
    members: HashSet<WidgetId>,
    path: Vec<WidgetId>,
}

impl InteractionPath {
    fn new(root: &RenderRoot, targets: impl Iterator<Item = WidgetId>) -> Self {
        let mut result = Self {
            targets: HashSet::new(),
            members: HashSet::new(),
            path: Vec::new(),
        };
        for target in targets {
            if !result.targets.insert(target) {
                continue;
            }
            let start = result.path.len();
            let mut current = Some(target);
            while let Some(id) = current.filter(|&id| result.members.insert(id)) {
                result.path.push(id);
                current = root.widget_arena.parent_of(id);
            }
            result.path[start..].reverse();
        }
        // Each new branch extends a previously visited parent, so reversing visits children first.
        result.path.reverse();
        result
    }

    fn apply(&self, root: &mut RenderRoot, previous: &[WidgetId], interaction: Interaction) {
        let status = match interaction {
            Interaction::Active => PathStatus::Active,
            Interaction::Hovered => PathStatus::Hovered,
        };
        update_path_status(root, previous, &self.path, &self.members, status);

        let leaving = previous
            .iter()
            .copied()
            .filter(|id| !self.members.contains(id));
        for id in leaving.chain(self.path.iter().copied()) {
            let Some(node) = root.widget_arena.nodes.find(id) else {
                continue;
            };
            let state = &node.item.state;
            let was = match interaction {
                Interaction::Active => state.is_active,
                Interaction::Hovered => state.is_hovered,
            };
            let is = self.targets.contains(&id);
            if was != is {
                run_single_update_pass(root, Some(id), |widget, ctx, props| {
                    let state = &mut ctx.widget_state;
                    state.request_update_props = true;
                    state.needs_update_props = true;
                    let update = match interaction {
                        Interaction::Active => {
                            state.is_active = is;
                            state.class_diff.is_active = Some(is);
                            Update::ActiveChanged(is)
                        }
                        Interaction::Hovered => {
                            state.is_hovered = is;
                            state.class_diff.is_hovered = Some(is);
                            Update::HoveredChanged(is)
                        }
                    };
                    widget.update(ctx, props, &update);
                });
            }
        }
    }
}

fn update_cursor(root: &mut RenderRoot) {
    let icon = if let Some(pointer) = root.global_state.cursor_pointer()
        && let Some(pos) = pointer.position
        && let Some(widget) = pointer
            .capture
            .or(pointer.hovered)
            .and_then(|id| root.get_widget(id))
        && !widget.ctx().is_disabled()
    {
        widget.get_cursor(widget.ctx(), (pos.x, pos.y).into())
    } else {
        Some(CursorIcon::Default)
    };
    if root.global_state.cursor_icon != icon {
        root.global_state
            .emit_signal(RenderRootSignal::SetCursor(icon));
        root.global_state.cursor_icon = icon;
    }
}

fn update_tooltip(root: &mut RenderRoot, picking: bool) {
    let pointer = root.global_state.cursor_pointer();
    let hover = pointer
        .filter(|pointer| !picking && pointer.capture.is_none())
        .and_then(|pointer| Some((pointer.id(), pointer.hovered?)));
    let moved = pointer.is_some_and(|pointer| pointer.moved);
    for pointer in root.global_state.pointers.values_mut() {
        pointer.moved = false;
    }

    let state = &mut root.global_state;
    if state.tooltip_hover != hover {
        state.tooltip_hover = hover;
        state.tooltip_already_fired = false;
        if let Some(id) = state.tooltip_timer_id.take() {
            state.timers.cancel(id);
        }
    }
    if let Some((_, widget)) = hover
        && moved
        && !state.tooltip_already_fired
        && root.widget_arena.get_state(widget).accepts_tooltips
    {
        if let Some(id) = state.tooltip_timer_id.take() {
            state.timers.cancel(id);
        }
        let now = state.timer_ticks();
        let delay = duration_to_timer_ticks(state.tooltip_delay);
        state.tooltip_timer_id = Some(state.timers.schedule_once(
            TimerData::TooltipHover(widget),
            now,
            delay,
        ));
    }
}

#[cfg(test)]
mod tests;
