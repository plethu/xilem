// Copyright 2024 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use kurbo::Rect;
use tracing::{info_span, trace};

use crate::app::{RenderRoot, RenderRootSignal};
use crate::core::keyboard::{Key, KeyState, NamedKey};
use crate::core::{
    AccessEvent, EventCtx, Handled, Ime, PointerButtonEvent, PointerEvent, PointerGestureEvent,
    PointerId, PointerInfo, PointerScrollEvent, PointerType, PointerUpdate, PropertiesMut,
    TextEvent, Widget, WidgetId,
};
use crate::dpi::PhysicalPosition;
use crate::passes::pointer::{PointerDispatch, TrackedPointer, hit_test, hover_target};
use crate::passes::update::{ScrollRequest, find_next_focusable};
use crate::passes::{enter_span, merge_state_up};

// --- MARK: HELPERS
fn pointer_info(event: &PointerEvent) -> PointerInfo {
    match event {
        PointerEvent::Down(PointerButtonEvent { pointer, .. })
        | PointerEvent::Up(PointerButtonEvent { pointer, .. })
        | PointerEvent::Move(PointerUpdate { pointer, .. })
        | PointerEvent::Scroll(PointerScrollEvent { pointer, .. })
        | PointerEvent::Gesture(PointerGestureEvent { pointer, .. })
        | PointerEvent::Enter(pointer)
        | PointerEvent::Leave(pointer)
        | PointerEvent::Cancel(pointer) => *pointer,
    }
}

/// `true` if this [`PointerEvent`] type is likely to occur every frame.
fn is_very_frequent(e: &PointerEvent) -> bool {
    matches!(e, PointerEvent::Move(..) | PointerEvent::Scroll { .. })
}

/// Short name for a [`PointerEvent`].
fn pointer_event_short_name(e: &PointerEvent) -> &'static str {
    match e {
        PointerEvent::Down(..) => "Down",
        PointerEvent::Up(..) => "Up",
        PointerEvent::Move(..) => "Move",
        PointerEvent::Enter(..) => "Enter",
        PointerEvent::Leave(..) => "Leave",
        PointerEvent::Cancel(..) => "Cancel",
        PointerEvent::Scroll(..) => "Scroll",
        PointerEvent::Gesture(..) => "Gesture",
    }
}

/// A position if the event has one.
fn try_event_position(event: &PointerEvent) -> Option<PhysicalPosition<f64>> {
    match event {
        PointerEvent::Down(PointerButtonEvent { state, .. })
        | PointerEvent::Up(PointerButtonEvent { state, .. })
        | PointerEvent::Move(PointerUpdate { current: state, .. })
        | PointerEvent::Scroll(PointerScrollEvent { state, .. })
        | PointerEvent::Gesture(PointerGestureEvent { state, .. }) => Some(state.position),
        _ => None,
    }
}

fn run_event_pass<E>(
    root: &mut RenderRoot,
    target: Option<WidgetId>,
    event: &E,
    skip_if_disabled: bool,
    pointer: Option<PointerDispatch>,
    pass_fn: impl FnMut(&mut dyn Widget, &mut EventCtx<'_>, &mut PropertiesMut<'_>, &E),
    trace: bool,
) -> Handled {
    let mut pass_fn = pass_fn;

    if let Some(id) = target
        && !root.has_widget(id)
    {
        debug_panic!("Cannot send event to non-existent widget {id}.");
        return Handled::No;
    }

    let original_target = target;
    let mut target_widget_id = target;
    let mut is_handled = false;
    while let Some(widget_id) = target_widget_id {
        let parent_id = root.widget_arena.parent_of(widget_id);
        let mut node = root.widget_arena.get_node_mut(widget_id);

        if skip_if_disabled && node.item.state.is_disabled {
            // If the widget is disabled, we skip it and bubble to its parent.
            target_widget_id = parent_id;
            continue;
        }

        if !is_handled {
            let _span = enter_span(&node.item.state);
            let widget_type_id = node.item.widget.type_id();
            let stack = root
                .property_arena
                .get(node.item.state.property_stack_id, widget_type_id);
            let mut ctx = EventCtx {
                global_state: &mut root.global_state,
                widget_state: &mut node.item.state,
                children: node.children.reborrow_mut(),
                property_arena: &root.property_arena,
                target: original_target.unwrap(),
                pointer,
                is_handled: false,
            };
            let widget = &mut *node.item.widget;
            if trace {
                trace!(
                    "Widget '{}' {} visited",
                    widget.short_type_name(),
                    widget_id,
                );
            }

            let mut props = PropertiesMut {
                local: &mut node.item.properties,
                default_map: root
                    .property_arena
                    .default_properties
                    .for_widget(widget.type_id()),
                stack,
                class_set: &node.item.class_set,
            };
            pass_fn(widget, &mut ctx, &mut props, event);
            is_handled = ctx.is_handled;
        }

        merge_state_up(&mut root.widget_arena, widget_id);
        target_widget_id = parent_id;
    }

    Handled::from(is_handled)
}

// --- MARK: POINTER_EVENT
/// See the [passes documentation](crate::doc::pass_system#event-passes).
pub(crate) fn run_on_pointer_event_pass(root: &mut RenderRoot, event: &PointerEvent) -> Handled {
    let _span = info_span!("dispatch_pointer_event").entered();

    trace!(
        "Running ON_POINTER_EVENT pass with {}",
        pointer_event_short_name(event)
    );

    if matches!(event, PointerEvent::Down { .. }) {
        root.drop_owed_focus();
    }

    let info = pointer_info(event);
    let id = info.pointer_id.unwrap_or(PointerId::PRIMARY);
    let ending = matches!(event, PointerEvent::Cancel(..) | PointerEvent::Leave(..));
    let position = try_event_position(event).map(|p| p.to_logical(root.global_state.scale_factor));
    let hit = hit_test(root, position);
    let capture = root.global_state.capture_target(id);
    if !ending || root.global_state.pointers.contains_key(&id) {
        let pointer = root
            .global_state
            .pointers
            .entry(id)
            .or_insert_with(|| TrackedPointer::new(info));
        // An event may omit device details which were present earlier in the stream.
        if info.pointer_type != PointerType::Unknown {
            pointer.info = info;
        }
        pointer.position = position;
        pointer.hit = hit;
        pointer.hover_dirty = true;
        pointer.moved = matches!(event, PointerEvent::Move(..));
    }
    root.global_state.pointer_state_changed = true;

    let target_widget_id = capture.filter(|&id| root.has_widget(id)).or(hit);
    let pointer = PointerDispatch {
        id,
        hovered: hover_target(root, hit, capture),
        allow_capture: matches!(event, PointerEvent::Down(..)),
        drives_cursor: root
            .global_state
            .cursor_pointer()
            .is_some_and(|pointer| pointer.id() == id),
    };

    if root.global_state.inspector_state.is_picking_widget
        && matches!(event, PointerEvent::Move(..))
    {
        return Handled::Yes;
    }

    // If the widget picker is active and this is a click event,
    // we select the widget under the mouse and short-circuit the event pass.
    if root.global_state.inspector_state.is_picking_widget
        && matches!(event, PointerEvent::Down { .. })
    {
        let target_widget_id = hit;
        if let Some(target_widget_id) = target_widget_id {
            root.global_state
                .emit_signal(RenderRootSignal::WidgetSelectedInInspector(
                    target_widget_id,
                ));
        }
        root.toggle_widget_inspector();
        return Handled::Yes;
    }

    let root_node = root.widget_arena.get_node_mut(root.root_id());
    let subwindow_ids = root_node.item.widget.children_ids();
    for subwindow_id in subwindow_ids {
        let mut subwindow_root = root.widget_arena.get_node_mut(subwindow_id);
        let subwindow_type_id = subwindow_root.item.widget.type_id();
        if let Some(subwindow) = subwindow_root.item.widget.as_subwindow() {
            let stack = root.property_arena.get(
                subwindow_root.item.state.property_stack_id,
                subwindow_type_id,
            );
            let mut ctx = EventCtx {
                global_state: &mut root.global_state,
                widget_state: &mut subwindow_root.item.state,
                children: subwindow_root.children.reborrow_mut(),
                property_arena: &root.property_arena,
                target: subwindow_id,
                pointer: Some(PointerDispatch {
                    allow_capture: false,
                    ..pointer
                }),
                is_handled: false,
            };
            let mut props = PropertiesMut {
                local: &mut subwindow_root.item.properties,
                default_map: root
                    .property_arena
                    .default_properties
                    .for_widget(subwindow.type_id()),
                stack,
                class_set: &subwindow_root.item.class_set,
            };

            subwindow.capture_pointer_event(&mut ctx, &mut props, event);
        }
    }

    if matches!(event, PointerEvent::Down { .. })
        && let Some(target_widget_id) = target_widget_id
    {
        // The next tab event will assign focus around this widget.
        root.global_state.focus_anchor = Some(target_widget_id);

        // If we click outside of the focused widget, we clear the focus.
        if let Some(focused_widget) = root.global_state.focused_widget {
            // Focused_widget isn't ancestor of target_widget_id
            if !root
                .widget_arena
                .nodes
                .get_id_path(target_widget_id)
                .contains(&focused_widget.to_raw())
            {
                root.global_state.next_focused_widget = None;
            }
        }
    }

    let skip_if_disabled = !matches!(event, PointerEvent::Cancel { .. });
    let handled = run_event_pass(
        root,
        target_widget_id,
        event,
        skip_if_disabled,
        Some(pointer),
        |widget, ctx, props, event| {
            widget.on_pointer_event(ctx, props, event);
        },
        !is_very_frequent(event),
    );

    if matches!(event, PointerEvent::Leave(..)) && root.global_state.capture_target(id).is_some() {
        // Deliver the leave first, then cancel the ongoing interaction.
        let tracked = root.global_state.pointers[&id].info;
        cancel_pointer(root, tracked);
    } else if ending
        || matches!(event, PointerEvent::Up(..))
            && root.global_state.pointers[&id].info.pointer_type == PointerType::Touch
    {
        root.global_state.pointers.remove(&id);
    } else if matches!(event, PointerEvent::Up(..)) {
        let pointer = root.global_state.pointers.get_mut(&id).unwrap();
        pointer.capture = None;
        pointer.hover_dirty = true;
    }

    if !is_very_frequent(event) {
        trace!(
            focused_widget = root.global_state.focused_widget.map(|id| id.0),
            handled = handled.is_handled(),
            "ON_POINTER_EVENT finished",
        );
    }

    handled
}

/// End one pointer stream with its original identity.
pub(crate) fn cancel_pointer(root: &mut RenderRoot, info: PointerInfo) {
    run_on_pointer_event_pass(root, &PointerEvent::Cancel(info));
}

// --- MARK: TEXT EVENT
/// See the [passes documentation](crate::doc::pass_system#event-passes).
pub(crate) fn run_on_text_event_pass(
    root: &mut RenderRoot,
    event: &TextEvent,
    target_if_unfocused: Option<WidgetId>,
) -> Handled {
    if let TextEvent::WindowFocusChange(focused) = event {
        root.global_state.window_focused = *focused;
    }

    if matches!(event, TextEvent::WindowFocusChange(false)) {
        root.global_state.clipboard_request = None;
        let pointers: Vec<_> = root
            .global_state
            .pointers
            .values()
            .map(|pointer| pointer.info)
            .collect();
        for info in pointers {
            cancel_pointer(root, info);
        }
    }

    let _span = info_span!("dispatch_text_event").entered();

    trace!("Running ON_TEXT_EVENT pass with {}", event.short_name());

    let is_input = match event {
        TextEvent::Keyboard(key) => key.state == KeyState::Down,
        TextEvent::Ime(Ime::Commit(_)) | TextEvent::ClipboardPaste(_) => true,
        TextEvent::Ime(Ime::Preedit(text, _)) if !text.is_empty() => {
            root.global_state.clipboard_request = None;
            false
        }
        TextEvent::Ime(_) | TextEvent::WindowFocusChange(_) | TextEvent::PasteRequest => false,
    };
    if is_input {
        root.drop_owed_focus();
    }

    let target = root.global_state.focused_widget.or_else(|| {
        target_if_unfocused.filter(|&id| {
            root.is_still_interactive(id)
                && root
                    .focus_scope()
                    .is_none_or(|scope| root.is_within(id, scope) || root.is_over(id, scope))
        })
    });

    let skip_if_disabled = !matches!(event, TextEvent::Ime(Ime::Disabled));
    let mut handled = run_event_pass(
        root,
        target,
        event,
        skip_if_disabled,
        None,
        |widget, ctx, props, event| {
            widget.on_text_event(ctx, props, event);
        },
        true,
    );

    if let TextEvent::Keyboard(key) = event {
        // Handle Tab focus
        if key.key == Key::Named(NamedKey::Tab)
            && key.state == KeyState::Down
            && handled == Handled::No
        {
            let forward = !key.modifiers.shift();
            let next_focused_widget = find_next_focusable(root, forward);
            root.global_state.next_focused_widget = next_focused_widget;
            if next_focused_widget.is_some() {
                root.global_state.focus_into_view = true;
                handled = Handled::Yes;
            }
        }

        if root.global_state.debug_shortcuts_enabled
            && key.state == KeyState::Down
            && handled == Handled::No
        {
            match key.key {
                Key::Named(NamedKey::F11) => {
                    root.toggle_widget_inspector();
                    handled = Handled::Yes;
                }
                Key::Named(NamedKey::F12) => {
                    root.toggle_debug_paint();
                    handled = Handled::Yes;
                }
                _ => {}
            }
        }
    }

    trace!(
        focused_widget = root.global_state.focused_widget.map(|id| id.0),
        handled = handled.is_handled(),
        "ON_TEXT_EVENT finished",
    );

    handled
}

pub(crate) fn run_clipboard_event_pass(
    root: &mut RenderRoot,
    target: WidgetId,
    event: &TextEvent,
) -> Handled {
    run_event_pass(
        root,
        Some(target),
        event,
        true,
        None,
        |widget, ctx, props, event| {
            if ctx.widget_id() == target {
                widget.on_text_event(ctx, props, event);
            }
        },
        false,
    )
}

// --- MARK: ACCESS EVENT
/// See the [passes documentation](crate::doc::pass_system#event-passes).
pub(crate) fn run_on_access_event_pass(
    root: &mut RenderRoot,
    event: &AccessEvent,
    target: WidgetId,
    scroll_rect: Option<Rect>,
) -> Handled {
    let _span = info_span!("access_event").entered();
    trace!("Running ON_ACCESS_EVENT pass with {}", event.short_name());

    if !root.has_widget(target) {
        trace!("Ignoring access event for non-existent widget {target}");
        return Handled::No;
    }

    if event.action == accesskit::Action::Click {
        root.drop_owed_focus();
    }

    let skip_if_disabled = true;
    let mut handled = run_event_pass(
        root,
        Some(target),
        event,
        skip_if_disabled,
        None,
        |widget, ctx, props, event| {
            widget.on_access_event(ctx, props, event);
        },
        true,
    );

    // Handle focus events
    match event.action {
        accesskit::Action::Focus if !handled.is_handled() && root.is_still_interactive(target) => {
            root.global_state.next_focused_widget = Some(target);
            root.global_state.focus_into_view = true;
            handled = Handled::Yes;
        }
        accesskit::Action::Blur
            if !handled.is_handled() && root.global_state.next_focused_widget == Some(target) =>
        {
            root.global_state.next_focused_widget = None;
            handled = Handled::Yes;
        }
        accesskit::Action::ScrollIntoView if !handled.is_handled() => {
            if let Some(node) = root.widget_arena.nodes.find(target)
                && !node.item.state.is_stashed
            {
                let rect = scroll_rect.unwrap_or_else(|| node.item.state.border_box());
                let request = ScrollRequest {
                    target,
                    rect,
                    room: 0.,
                };
                root.global_state.scroll_requests.push(request);
                handled = Handled::Yes;
            }
        }
        _ => {}
    }

    trace!(
        focused_widget = root.global_state.focused_widget.map(|id| id.0),
        handled = handled.is_handled(),
        "ON_ACCESS_EVENT finished",
    );

    handled
}
