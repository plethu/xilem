// Copyright 2024 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::collections::{HashMap, HashSet};

use tracing::{info_span, trace};
use tree_arena::{ArenaMut, ArenaMutList};
use ui_events::pointer::PointerType;

use crate::app::{RenderRoot, RenderRootSignal, RenderRootState, first_stop};
use crate::core::{
    ClassSetDiff, ComposeCtx, CursorIcon, DefaultProperties, Ime, PointerEvent, PointerInfo,
    PropertiesMut, PropertiesRef, PropertyArena, PropertyCache, QueryCtx, RegisterCtx, TextEvent,
    Update, UpdateCtx, Widget, WidgetArenaNode, WidgetId, WidgetState,
};
use crate::kurbo::{Rect, Size, Vec2};
use crate::layout::PixelGrid;
use crate::passes::event::{run_on_pointer_event_pass, run_on_text_event_pass};
use crate::passes::{enter_span, enter_span_if, merge_state_up, recurse_on_children};
use crate::properties::core_property_changed;
use crate::util::ParentLinkedList;

// --- MARK: HELPERS
/// Returns the id path starting from the given widget id and ending at the root.
///
/// If `widget_id` is `None`, returns an empty `Vec`.
pub(crate) fn get_id_path(root: &RenderRoot, widget_id: Option<WidgetId>) -> Vec<WidgetId> {
    let Some(widget_id) = widget_id else {
        return Vec::new();
    };

    root.widget_arena
        .nodes
        .get_id_path(widget_id)
        .iter()
        .map(|&id| WidgetId(id.try_into().unwrap()))
        .collect()
}

fn is_ancestor_of(root: &RenderRoot, ancestor_id: WidgetId, widget_id: Option<WidgetId>) -> bool {
    let Some(id) = widget_id else {
        return false;
    };
    root.widget_arena
        .nodes
        .get_id_path(id)
        .iter()
        .any(|id| *id == ancestor_id.to_raw())
}

/// Make a dummy [`PointerEvent::Cancel`].
fn dummy_pointer_cancel() -> PointerEvent {
    PointerEvent::Cancel(PointerInfo {
        pointer_id: None,
        persistent_device_id: None,
        pointer_type: PointerType::default(),
    })
}

fn run_targeted_update_pass(
    root: &mut RenderRoot,
    target: Option<WidgetId>,
    mut pass_fn: impl FnMut(&mut dyn Widget, &mut UpdateCtx<'_>, &mut PropertiesMut<'_>),
) {
    let mut current_id = target;
    while let Some(widget_id) = current_id {
        let parent_id = root.widget_arena.parent_of(widget_id);
        let node = root.widget_arena.get_node_mut(widget_id);

        let children = node.children;
        let widget = &mut *node.item.widget;
        let state = &mut node.item.state;
        let properties = &mut node.item.properties;
        let class_set = &node.item.class_set;
        let stack = root
            .property_arena
            .get(state.property_stack_id, widget.type_id());

        let mut ctx = UpdateCtx {
            global_state: &mut root.global_state,
            widget_state: state,
            children,
            ancestors: None,
            property_arena: &root.property_arena,
        };
        let mut props = PropertiesMut {
            local: properties,
            default_map: root
                .property_arena
                .default_properties
                .for_widget(widget.type_id()),
            stack,
            class_set,
        };
        pass_fn(widget, &mut ctx, &mut props);

        merge_state_up(&mut root.widget_arena, widget_id);
        current_id = parent_id;
    }
}

pub(crate) fn run_single_update_pass(
    root: &mut RenderRoot,
    target: Option<WidgetId>,
    mut pass_fn: impl FnMut(&mut dyn Widget, &mut UpdateCtx<'_>, &mut PropertiesMut<'_>),
) {
    let Some(target) = target else {
        return;
    };
    if !root.widget_arena.has(target) {
        return;
    }

    let node = root.widget_arena.get_node_mut(target);

    let children = node.children;
    let widget = &mut *node.item.widget;
    let state = &mut node.item.state;
    let properties = &mut node.item.properties;
    let class_set = &node.item.class_set;
    let stack = root
        .property_arena
        .get(state.property_stack_id, widget.type_id());

    let mut ctx = UpdateCtx {
        global_state: &mut root.global_state,
        widget_state: state,
        children,
        ancestors: None,
        property_arena: &root.property_arena,
    };
    let mut props = PropertiesMut {
        local: properties,
        default_map: root
            .property_arena
            .default_properties
            .for_widget(widget.type_id()),
        stack,
        class_set,
    };
    pass_fn(widget, &mut ctx, &mut props);

    let mut current_id = Some(target);
    while let Some(widget_id) = current_id {
        merge_state_up(&mut root.widget_arena, widget_id);
        current_id = root.widget_arena.parent_of(widget_id);
    }
}

// --- MARK: TREE
fn update_widget_tree(
    global_state: &mut RenderRootState,
    default_properties: &DefaultProperties,
    property_arena: &PropertyArena,
    node: ArenaMut<'_, WidgetArenaNode>,
    ancestors: Option<&ParentLinkedList<'_>>,
) {
    let mut children = node.children;
    let widget = &mut *node.item.widget;
    let state = &mut node.item.state;
    let properties = &mut node.item.properties;
    let class_set = &node.item.class_set;
    let id = state.id;

    let trace = global_state.trace.update_tree;
    let _span = enter_span_if(trace, state);

    if !state.children_changed {
        return;
    }

    register_children(global_state, widget, state, children.reborrow_mut());

    if state.is_new {
        let stack = property_arena.get(state.property_stack_id, widget.type_id());
        let mut ctx = UpdateCtx {
            global_state,
            widget_state: state,
            children: children.reborrow_mut(),
            ancestors,
            property_arena,
        };
        let mut props = PropertiesMut {
            local: properties,
            default_map: default_properties.for_widget(widget.type_id()),
            stack,
            class_set,
        };
        widget.update(&mut ctx, &mut props, &Update::WidgetAdded);
        if trace {
            trace!("{} received Update::WidgetAdded", widget.short_type_name());
        }
        state.accepts_pointer_interaction = widget.accepts_pointer_interaction();
        state.accepts_tooltips = widget.accepts_tooltips();
        state.propagates_pointer_interaction = widget.propagates_pointer_interaction();
        state.accepts_focus = widget.accepts_focus();
        state.accepts_text_input = widget.accepts_text_input();
        state.ime_purpose = widget.ime_purpose();
        state.trace_span = widget.make_trace_span(state.id);
        state.is_new = false;

        if state.children_changed {
            register_children(global_state, widget, state, children.reborrow_mut());
        }
    }

    // We can recurse on this widget's children, because they have already been added
    // to the arena above.
    let parent_state = state;
    recurse_on_children(id, widget, children, |mut node| {
        let ancestors = ParentLinkedList {
            widget,
            id,
            parent: ancestors,
        };
        update_widget_tree(
            global_state,
            default_properties,
            property_arena,
            node.reborrow_mut(),
            Some(&ancestors),
        );
        parent_state.merge_up(&mut node.item.state);
    });
}

fn register_children(
    global_state: &mut RenderRootState,
    widget: &mut (dyn Widget + 'static),
    state: &mut WidgetState,
    mut children: ArenaMutList<'_, WidgetArenaNode>,
) {
    state.children_changed = false;

    let mut ctx = RegisterCtx {
        global_state,
        children: children.reborrow_mut(),
        #[cfg(debug_assertions)]
        registered_ids: Vec::new(),
    };
    // The widget will call `RegisterCtx::register_child` on all its children,
    // which will add the new widgets to the arena.
    widget.register_children(&mut ctx);

    #[cfg(debug_assertions)]
    {
        let children_ids = widget.children_ids();
        for child_id in ctx.registered_ids {
            if !children_ids.contains(&child_id) {
                panic!(
                    "Error in '{}' {}: method register_children() called \
                    RegisterCtx::register_child() on child {}, which isn't \
                    in the list returned by children_ids()",
                    widget.short_type_name(),
                    state.id,
                    child_id
                );
            }
        }
    }

    #[cfg(debug_assertions)]
    for child_id in widget.children_ids() {
        if !children.has(child_id) {
            panic!(
                "Error in '{}' {}: method register_children() did not call \
                RegisterCtx::register_child() on child {} returned by children_ids()",
                widget.short_type_name(),
                state.id,
                child_id
            );
        }
    }
}

/// See the [passes documentation](crate::doc::pass_system#update-tree-pass).
pub(crate) fn run_update_widget_tree_pass(root: &mut RenderRoot) {
    let _span = info_span!("update_new_widgets").entered();

    // INIT TREE
    if root.subwindow_stack.incomplete() {
        let mut ctx = RegisterCtx {
            global_state: &mut root.global_state,
            children: root.widget_arena.nodes.roots_mut(),
            #[cfg(debug_assertions)]
            registered_ids: Vec::new(),
        };
        ctx.register_child(&mut root.subwindow_stack);
    }

    let root_node = root.widget_arena.get_node_mut(root.root_id());
    update_widget_tree(
        &mut root.global_state,
        &root.property_arena.default_properties,
        &root.property_arena,
        root_node,
        None,
    );
}

// ----------------

// --- MARK: DISABLED
/// See the [passes documentation](crate::doc::pass_system#update-passes).
/// See the [disabled status documentation](../doc/06_masonry_concepts.md#disabled).
fn update_disabled_for_widget(
    global_state: &mut RenderRootState,
    default_properties: &DefaultProperties,
    property_arena: &PropertyArena,
    node: ArenaMut<'_, WidgetArenaNode>,
    parent_disabled: bool,
) {
    let mut children = node.children;
    let widget = &mut *node.item.widget;
    let state = &mut node.item.state;
    let properties = &mut node.item.properties;
    let class_set = &node.item.class_set;
    let id = state.id;

    let _span = enter_span(state);

    let disabled = state.is_explicitly_disabled || parent_disabled;
    if !state.needs_update_disabled && disabled == state.is_disabled {
        return;
    }

    if disabled != state.is_disabled {
        let stack = property_arena.get(state.property_stack_id, widget.type_id());
        let mut ctx = UpdateCtx {
            global_state,
            widget_state: state,
            children: children.reborrow_mut(),
            ancestors: None,
            property_arena,
        };
        let mut props = PropertiesMut {
            local: properties,
            default_map: default_properties.for_widget(widget.type_id()),
            stack,
            class_set,
        };
        widget.update(&mut ctx, &mut props, &Update::DisabledChanged(disabled));
        state.is_disabled = disabled;
        state.class_diff.is_disabled = Some(disabled);
        state.request_update_props = true;
        state.needs_update_props = true;
        state.needs_update_focusable = true;
        state.request_accessibility = true;
        state.needs_accessibility = true;
    }

    state.needs_update_disabled = false;

    let parent_state = state;
    recurse_on_children(id, widget, children, |mut node| {
        update_disabled_for_widget(
            global_state,
            default_properties,
            property_arena,
            node.reborrow_mut(),
            disabled,
        );
        parent_state.merge_up(&mut node.item.state);
    });
}

pub(crate) fn run_update_disabled_pass(root: &mut RenderRoot) {
    let _span = info_span!("update_disabled").entered();

    // If a widget was enabled or disabled, the pointer icon may need to change.
    if root.root_state().needs_update_disabled {
        root.global_state.needs_pointer_pass = true;
    }

    let root_node = root.widget_arena.get_node_mut(root.root_id());
    update_disabled_for_widget(
        &mut root.global_state,
        &root.property_arena.default_properties,
        &root.property_arena,
        root_node,
        false,
    );
}

// ----------------

// *Stashed* is for widgets that are no longer "part of the graph". So they can't get keyboard events, don't get painted, etc, but should keep some state.
// Scrolled-out widgets are *not* stashed.

// --- MARK: STASHED
/// See the [passes documentation](crate::doc::pass_system#update-passes).
/// See the [stashed status documentation](../doc/06_masonry_concepts.md#stashed).
fn update_stashed_for_widget(
    global_state: &mut RenderRootState,
    default_properties: &DefaultProperties,
    property_arena: &PropertyArena,
    node: ArenaMut<'_, WidgetArenaNode>,
    parent_stashed: bool,
) {
    let mut children = node.children;
    let widget = &mut *node.item.widget;
    let state = &mut node.item.state;
    let properties = &mut node.item.properties;
    let class_set = &node.item.class_set;
    let id = state.id;

    let _span = enter_span(state);

    let stashed = state.is_explicitly_stashed || parent_stashed;
    if !state.needs_update_stashed && stashed == state.is_stashed {
        return;
    }

    if stashed != state.is_stashed {
        let stack = property_arena.get(state.property_stack_id, widget.type_id());
        let mut ctx = UpdateCtx {
            global_state,
            widget_state: state,
            children: children.reborrow_mut(),
            ancestors: None,
            property_arena,
        };
        let mut props = PropertiesMut {
            local: properties,
            default_map: default_properties.for_widget(widget.type_id()),
            stack,
            class_set,
        };
        widget.update(&mut ctx, &mut props, &Update::StashedChanged(stashed));
        state.is_stashed = stashed;
        state.needs_update_focusable = true;

        // Items may have been changed while they were stashed in ways that require a
        // relayout and a re-render.
        if stashed {
            global_state.clear_widget_child_access_nodes(id);
        } else {
            state.set_needs_layout(true);
            state.request_layout = true;
            state.request_paint = true;
            state.needs_paint = true;
            state.needs_accessibility = true;
            state.request_accessibility = true;
            // Unstashing counts as the widget "appearing", so `auto_focus` can be applied again.
            state.just_appeared = true;
        }
    }

    state.needs_update_stashed = false;

    let parent_state = state;
    recurse_on_children(id, widget, children, |mut node| {
        update_stashed_for_widget(
            global_state,
            default_properties,
            property_arena,
            node.reborrow_mut(),
            stashed,
        );
        parent_state.merge_up(&mut node.item.state);
    });
}

pub(crate) fn run_update_stashed_pass(root: &mut RenderRoot) {
    let _span = info_span!("update_stashed").entered();

    if root.root_state().needs_update_stashed {
        root.global_state.needs_pointer_pass = true;
    }

    let root_node = root.widget_arena.get_node_mut(root.root_id());
    update_stashed_for_widget(
        &mut root.global_state,
        &root.property_arena.default_properties,
        &root.property_arena,
        root_node,
        false,
    );
}

// ----------------

// --- MARK: FOCUSABLE

fn update_focusable_for_widget(
    global_state: &mut RenderRootState,
    node: ArenaMut<'_, WidgetArenaNode>,
    autofocus_candidates: &mut Vec<WidgetId>,
) {
    let children = node.children;
    let widget = &mut *node.item.widget;
    let state = &mut node.item.state;
    let id = state.id;

    let _span = enter_span(state);

    if !state.needs_update_focusable {
        return;
    }

    if state.accepts_focus_changed {
        state.accepts_focus = widget.accepts_focus();
        state.accepts_focus_changed = false;
    }

    if state.ime_purpose_changed {
        let new_purpose = widget.ime_purpose();
        state.ime_purpose_changed = false;
        if state.ime_purpose != new_purpose {
            state.ime_purpose = new_purpose;
            if global_state.focused_widget == Some(id) && global_state.is_ime_active {
                global_state.emit_signal(RenderRootSignal::ImePurpose(new_purpose));
            }
        }
    }

    // Collect all candidates in tree order. The caller picks the first one whose
    // subtree contains a focusable widget. This is only known after all children have
    // been visited.
    // Picking the first candidate here could select one without a
    // focusable widget which would block the candidates following.
    if state.auto_focus && state.just_appeared && !state.is_stashed {
        autofocus_candidates.push(id);
    }
    state.just_appeared = false;
    state.descendant_is_focusable = false;

    let is_open_scope = state.is_focus_scope && !state.is_stashed && !state.is_disabled;
    let scopes = &mut global_state.focus_scopes;
    match scopes.iter_mut().find(|scope| scope.widget == id) {
        Some(scope) => scope.is_open = is_open_scope,
        None if is_open_scope => scopes.push(FocusScope::new(id)),
        None => {}
    }

    if state.accepts_focus && !state.is_disabled && !state.is_stashed {
        state.descendant_is_focusable = true;
    }

    let parent_state = &mut *state;
    recurse_on_children(id, widget, children, |mut node| {
        update_focusable_for_widget(global_state, node.reborrow_mut(), autofocus_candidates);

        if node.item.state.descendant_is_focusable {
            parent_state.descendant_is_focusable = true;
        }
    });

    state.needs_update_focusable = false;
}

pub(crate) fn run_update_focusable_pass(root: &mut RenderRoot) {
    let _span = info_span!("update_focusable").entered();

    let mut autofocus_candidates = Vec::new();
    let root_node = root.widget_arena.get_node_mut(root.root_id());
    update_focusable_for_widget(&mut root.global_state, root_node, &mut autofocus_candidates);

    // The first candidate in tree order whose subtree contains a focusable widget is picked.
    // Candidates without focusables are skipped, so they cannot block a later candidate.
    // This overrides any previous focus, which is what we want:
    // the currently shown control takes focus.
    if let Some(target) = autofocus_candidates
        .into_iter()
        .find_map(|id| find_first_focusable(root, &[], id, true))
    {
        root.global_state.next_focused_widget = Some(target);
    }
}

pub(crate) fn find_next_focusable(root: &mut RenderRoot, forward: bool) -> Option<WidgetId> {
    let mut focus_anchor_id = root.global_state.focus_anchor;

    if let Some(id) = focus_anchor_id
        && !root.has_widget(id)
    {
        focus_anchor_id = None;
    }

    // If the anchor is inside a subwindow that is already closing, continue Tab
    // navigation from the widget that opened it rather than from the doomed subwindow.
    if let Some(id) = focus_anchor_id
        && !root.global_state.removing_subwindows.is_empty()
    {
        let path = get_id_path(root, Some(id));
        if let Some(creator) = path.into_iter().find_map(|ancestor| {
            let subwindow_id = root.widget_arena.get_state(ancestor).subwindow_id?;
            root.global_state
                .removing_subwindows
                .get(&subwindow_id)
                .copied()
        }) {
            focus_anchor_id = creator.filter(|&creator_id| root.has_widget(creator_id));
        }
    }

    // A focus scope is searched as if it were the entire tree, along with what opened over it.
    let parts = match root.focus_scope() {
        Some(scope) => [vec![scope], root.subwindows_over(scope)].concat(),
        None => vec![root.root_id()],
    };
    let anchor = focus_anchor_id.and_then(|id| {
        let part = parts.iter().position(|&part| root.is_within(id, part))?;
        Some((id, part))
    });
    let Some((id, part)) = anchor else {
        return find_first_focusable_in(root, parts, forward);
    };

    // The idea of this algorithm is that we iterate through the entire tree in preorder
    // (or reversed post-order), skipping everything before the ancestors of the anchor.
    // We return the first focusable widget we find that way *except* the anchor widget,
    // which we've temporarily "yanked" out of the search.
    let anchor_state = root.widget_arena.get_state_mut(id);
    let anchor_was_focusable = anchor_state.accepts_focus;
    let anchor_had_focusable = anchor_state.descendant_is_focusable;
    if forward {
        anchor_state.accepts_focus = false;
    } else {
        anchor_state.descendant_is_focusable = false;
    }

    // The list of items to skip, from the anchor to the root (which is left out).
    let mut anchor_path = get_id_path(root, Some(id));
    let root_index = anchor_path.iter().position(|id| *id == parts[part]);
    anchor_path.truncate(root_index.unwrap_or(0));

    let found = find_first_focusable(root, &anchor_path, parts[part], forward);

    // Restore the anchor.
    let anchor_state = root.widget_arena.get_state_mut(id);
    anchor_state.accepts_focus = anchor_was_focusable;
    anchor_state.descendant_is_focusable = anchor_had_focusable;

    // If we haven't found anything after the anchor, we go through the other parts,
    // and then through its own again, this time without the anchor path.
    found.or_else(|| {
        let mut others = parts;
        others.rotate_left(if forward { part + 1 } else { part });
        find_first_focusable_in(root, others, forward)
    })
}

/// Searches each of `parts`, starting with the last one if `forward` is false.
fn find_first_focusable_in(
    root: &mut RenderRoot,
    mut parts: Vec<WidgetId>,
    forward: bool,
) -> Option<WidgetId> {
    if !forward {
        parts.reverse();
    }
    let mut parts = parts.into_iter();
    parts.find_map(|part| find_first_focusable(root, &[], part, forward))
}

pub(crate) fn find_first_focusable(
    root: &mut RenderRoot,
    anchor_path: &[WidgetId],
    node: WidgetId,
    forward: bool,
) -> Option<WidgetId> {
    let item = root.widget_arena.get_node_mut(node);
    let widget = &mut *item.item.widget;
    let state = &mut item.item.state;
    if let Some(subwindow_id) = state.subwindow_id
        && root
            .global_state
            .removing_subwindows
            .contains_key(&subwindow_id)
    {
        return None;
    }
    let accepts_focus = state.accepts_focus;

    if !state.descendant_is_focusable {
        return None;
    }

    let children = widget.children_ids();
    let children = if let Some((anchor, anchor_path)) = anchor_path.split_last() {
        let anchor_idx = children.iter().position(|id| *id == *anchor).unwrap();

        // First we try the anchor
        if let Some(found) = find_first_focusable(root, anchor_path, children[anchor_idx], forward)
        {
            return Some(found);
        }

        // Then everything after, at which point we're outside the anchor path.
        if forward {
            &children[anchor_idx + 1..]
        } else {
            &children[..anchor_idx]
        }
    } else {
        // If our parent didn't get an anchor path,
        // or went past it, just check all children.
        &children[..]
    };

    if forward {
        if anchor_path.is_empty() && accepts_focus {
            return Some(node);
        }
        for child in children.iter() {
            if let Some(found) = find_first_focusable(root, &[], *child, forward) {
                return Some(found);
            }
        }
    } else {
        for child in children.iter().rev() {
            if let Some(found) = find_first_focusable(root, &[], *child, forward) {
                return Some(found);
            }
        }
        if accepts_focus {
            return Some(node);
        }
    }

    None
}

// ----------------

// --- MARK: FOCUS SCOPES
/// An entry in the stack of [focus scopes](crate::doc::masonry_concepts#focus-scopes).
///
/// One that has closed stays in it while a later one is open, as what a dialog covers is often
/// disabled until the dialog closes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FocusScope {
    pub(crate) widget: WidgetId,
    /// Whether the widget is neither stashed nor disabled.
    is_open: bool,
    /// Whether the focus has yet to be moved into the scope.
    is_new: bool,
    /// Where the focus goes as the scope closes.
    return_to: Option<ReturnTo>,
}

#[derive(Clone, Copy, Debug)]
enum ReturnTo {
    /// This widget, which had the focus as the scope opened.
    Focused(WidgetId),
    /// The first one that accepts focus in this widget, which held the one that had it.
    Within(WidgetId),
}

impl ReturnTo {
    fn id(self) -> WidgetId {
        match self {
            Self::Focused(id) | Self::Within(id) => id,
        }
    }
}

impl FocusScope {
    fn new(widget: WidgetId) -> Self {
        Self {
            widget,
            is_open: true,
            is_new: true,
            return_to: None,
        }
    }

    pub(crate) fn replace_return_to(&mut self, removed: WidgetId, heir: Option<WidgetId>) {
        if self.return_to.is_some_and(|to| to.id() == removed) {
            self.return_to = heir.map(ReturnTo::Within);
        }
    }
}

/// Moves the focus into the scopes that have opened, and back out of those that have closed.
fn update_focus_scopes(root: &mut RenderRoot) {
    if root.global_state.focus_scopes.is_empty() {
        return;
    }
    let mut scopes = std::mem::take(&mut root.global_state.focus_scopes);

    // What a scope that is gone would have given the focus back to, for the one opened after it.
    let mut handed_on = None;
    for scope in &mut scopes {
        scope.return_to = scope.return_to.or(handed_on.take());
        if !root.has_widget(scope.widget) {
            scope.is_open = false;
            handed_on = scope.return_to;
        }
    }

    let first_new = scopes.iter().position(|scope| scope.is_new);
    let mut opened = scopes.split_off(first_new.unwrap_or(scopes.len()));

    let next_focused = root.global_state.next_focused_widget;
    let is_free = next_focused.is_none_or(|id| !root.is_still_interactive(id));
    let owed_to = scopes.iter().rev().find_map(|scope| scope.return_to);
    let mut is_owing = false;
    // One that opens again while the focus is owed is still in the stack, so it isn't new.
    let was_owing = root.global_state.focus_is_owed;
    if is_free && scopes.last().is_some_and(|last| !last.is_open || was_owing) {
        let returned = returned_focus(root, &scopes);
        root.global_state.next_focused_widget = returned;
        if returned.is_none() && owed_to.is_some() {
            is_owing = true;
            root.global_state.focus_anchor = owed_to.map(ReturnTo::id);
        }
    }

    let mut focused = root.global_state.focused_widget;
    for scope in &mut opened {
        scope.is_new = false;
        // If what had the focus was disabled before the scope opened, it is still the anchor.
        let anchor = root.global_state.focus_anchor;
        let anchor = anchor.filter(|&id| root.accepts_focus(id));
        let had_focus = focused.filter(|&id| root.has_widget(id)).or(anchor);
        let had_focus = had_focus.filter(|&id| !root.is_within(id, scope.widget));
        scope.return_to = had_focus.map(ReturnTo::Focused).or(scope.return_to);

        let next_focused = root.global_state.next_focused_widget;
        if next_focused.is_none_or(|id| !root.is_within(id, scope.widget)) {
            root.global_state.next_focused_widget = first_stop(root, scope.widget);
        }
        focused = root.global_state.next_focused_widget;
    }

    scopes.append(&mut opened);
    let last_open = scopes.iter().rposition(|scope| scope.is_open);
    is_owing &= last_open.is_none();
    if !is_owing {
        scopes.truncate(last_open.map_or(0, |last_open| last_open + 1));
        // Otherwise dialogs that take each other's place would add up.
        scopes.retain(|scope| root.has_widget(scope.widget));
    }
    root.global_state.focus_is_owed = is_owing;
    root.global_state.focus_scopes = scopes;
}

/// What gets the focus when the last of these scopes closes.
///
/// That is what had it before, or else what had it before the scope below opened, and so on down
/// to one that is still open, which starts afresh.
fn returned_focus(root: &mut RenderRoot, scopes: &[FocusScope]) -> Option<WidgetId> {
    for scope in scopes.iter().rev() {
        if scope.is_open {
            return first_stop(root, scope.widget);
        }
        let returned = scope.return_to.and_then(|to| returned_to(root, to));
        if returned.is_some() {
            return returned;
        }
    }
    None
}

/// What can take the focus there now.
fn returned_to(root: &mut RenderRoot, to: ReturnTo) -> Option<WidgetId> {
    match to {
        // Whether it accepts focus only counts for the Tab key.
        ReturnTo::Focused(id) => root.is_still_interactive(id).then_some(id),
        ReturnTo::Within(id) if root.is_still_interactive(id) && root.accepts_focus(id) => Some(id),
        ReturnTo::Within(id) => first_stop(root, id),
    }
}

// ----------------

// --- MARK: FOCUS
/// See the [passes documentation](crate::doc::pass_system#update-passes).
/// See the [focus status documentation](../doc/06_masonry_concepts.md#text-focus).
pub(crate) fn run_update_focus_pass(root: &mut RenderRoot) {
    let _span = info_span!("update_focus").entered();

    // Resolve a deferred subtree-focus request (Autofocus/Focus)
    // i.e. from `MutateCtx::focus_subtree`, Xilem's `.focus(true)`:
    // focus the first focusable widget in the requesting widget's subtree.
    // Done here instead of in the mutate pass because `descendant_is_focusable` is only
    // up to date after the focusable pass, which runs just before this one.
    let pending = std::mem::take(&mut root.global_state.focus_subtree_pending);
    for id in pending {
        if root.has_widget(id)
            && let Some(target) = find_first_focusable(root, &[], id, true)
        {
            root.global_state.next_focused_widget = Some(target);
            break;
        }
    }

    update_focus_scopes(root);

    // If the next-focused widget is disabled, stashed or removed, we set
    // the focused id to None
    if let Some(id) = root.global_state.next_focused_widget
        && !root.is_still_interactive(id)
    {
        root.global_state.next_focused_widget = None;
    }
    // We are more permissive with the anchor.
    if let Some(id) = root.global_state.focus_anchor
        && !root.has_widget(id)
    {
        root.global_state.focus_anchor = None;
    }

    let prev_focused = root.global_state.focused_widget;
    let into_view = std::mem::take(&mut root.global_state.focus_into_view);
    let was_ime_active = root.global_state.is_ime_active;

    if was_ime_active && prev_focused != root.global_state.next_focused_widget {
        // IME was active, but the next focused widget is going to receive the Ime::Disabled event
        // sent by the platform. Synthesize an `Ime::Disabled` event here and send it to the widget
        // about to be unfocused.

        // HACK: It's not valid to send an event to a non-existent widget, so we check that the "previously"
        // focused widget hasn't just been deleted.
        // This means that if a parent widget was handling IME events, it won't get this event.
        // We know that IME events bubbling is not the correct behaviour, but have chosen to keep it for consistency,
        // as we also are planning to refactor how IME is delivered as we update to use Android View.
        if let Some(prev_focused) = prev_focused
            && root.has_widget(prev_focused)
        {
            run_on_text_event_pass(root, &TextEvent::Ime(Ime::Disabled), None);
        }

        // Disable the IME, which was enabled specifically for this widget. Note that if the newly
        // focused widget also requires IME, we will request it again - this resets the platform's
        // state, ensuring that partial IME inputs do not "travel" between widgets
        root.global_state.emit_signal(RenderRootSignal::EndIme);

        // Note: handling of the Ime::Disabled event sent above may have changed the next focused
        // widget. In particular, focus may have changed back to the original widget we just
        // disabled IME for.
        //
        // In this unlikely case, the rest of this handler will short-circuit, and IME would not be
        // re-enabled for this widget. Re-enable IME here; the resultant `Ime::Enabled` event sent
        // by the platform will be routed to this widget as it remains the focused widget. We don't
        // handle this as above to avoid loops.
        //
        // First do the disabled, stashed or removed check again.
        if let Some(id) = root.global_state.next_focused_widget
            && !root.is_still_interactive(id)
        {
            root.global_state.next_focused_widget = None;
        }
        if prev_focused == root.global_state.next_focused_widget {
            tracing::warn!(
                id = prev_focused.map(|id| id.trace()),
                "request_focus called whilst handling Ime::Disabled"
            );
            let ime_purpose = prev_focused
                .map(|id| root.widget_arena.get_state(id).ime_purpose)
                .unwrap_or_default();
            root.global_state.emit_signal(RenderRootSignal::StartIme);
            root.global_state
                .emit_signal(RenderRootSignal::ImePurpose(ime_purpose));
        }
    }

    let next_focused = root.global_state.next_focused_widget;

    // "Focused path" means the focused widget, and all its parents.
    let prev_focused_path = std::mem::take(&mut root.global_state.focused_path);
    let next_focused_path = get_id_path(root, next_focused);

    // We don't just compare `prev_focused` and `next_focused` because
    // they could be the same widget but one of their ancestors could have been reparented.
    // (assuming we ever implement reparenting)
    if prev_focused_path != next_focused_path {
        let mut focused_set = HashSet::new();
        for widget_id in &next_focused_path {
            focused_set.insert(*widget_id);
        }

        trace!("prev_focused_path: {:?}", prev_focused_path);
        trace!("next_focused_path: {:?}", next_focused_path);

        // This is the same algorithm as the one in
        // run_update_pointer_pass
        // See comment in that function.

        fn update_focused_status_of(
            root: &mut RenderRoot,
            widget_id: WidgetId,
            focused_set: &HashSet<WidgetId>,
        ) {
            run_targeted_update_pass(root, Some(widget_id), |widget, ctx, props| {
                let has_focused = focused_set.contains(&ctx.widget_id());

                if ctx.widget_state.has_focus_target != has_focused {
                    widget.update(ctx, props, &Update::ChildFocusChanged(has_focused));
                    ctx.widget_state.class_diff.has_focus_target = Some(has_focused);
                    ctx.widget_state.request_update_props = true;
                    ctx.widget_state.needs_update_props = true;
                }
                ctx.widget_state.has_focus_target = has_focused;
            });
        }

        // TODO - Add unit test to check items are iterated from the bottom up.
        for widget_id in prev_focused_path.iter().copied() {
            if root.widget_arena.has(widget_id)
                && root.widget_arena.get_state_mut(widget_id).has_focus_target
                    != focused_set.contains(&widget_id)
            {
                update_focused_status_of(root, widget_id, &focused_set);
            }
        }
        for widget_id in next_focused_path.iter().copied() {
            if root.widget_arena.has(widget_id)
                && root.widget_arena.get_state_mut(widget_id).has_focus_target
                    != focused_set.contains(&widget_id)
            {
                update_focused_status_of(root, widget_id, &focused_set);
            }
        }
    }

    // Refocus if the focused widget changed.
    if prev_focused != next_focused {
        // We send FocusChange event to widget that lost and the widget that gained focus.
        // We also request accessibility, because build_access_node() depends on the focus state.
        run_single_update_pass(root, prev_focused, |widget, ctx, props| {
            widget.update(ctx, props, &Update::FocusChanged(false));
            ctx.widget_state.request_accessibility = true;
            ctx.widget_state.needs_accessibility = true;
        });
        run_single_update_pass(root, next_focused, |widget, ctx, props| {
            widget.update(ctx, props, &Update::FocusChanged(true));
            ctx.widget_state.request_accessibility = true;
            ctx.widget_state.needs_accessibility = true;
        });

        if let Some(next_focused) = next_focused {
            let widget_state = root.widget_arena.get_state(next_focused);
            let accepts_text_input = widget_state.accepts_text_input;
            let ime_purpose = widget_state.ime_purpose;
            // Focus moved by the keyboard or assistive technology brings its
            // widget into view, as an accessibility `ScrollIntoView` does: a
            // control tabbed to below a scroll view's fold would otherwise
            // stay hidden, from sight and from assistive technology, which is
            // given what is in view. A pointer press doesn't: the content
            // would move under the held button and turn the press into a
            // drag selection.
            if into_view {
                let request =
                    ScrollRequest::focused(next_focused, widget_state.border_box().size());
                root.global_state.scroll_requests.push(request);
            }

            root.global_state.is_ime_active = accepts_text_input;
            if accepts_text_input {
                root.global_state.emit_signal(RenderRootSignal::StartIme);
                root.global_state
                    .emit_signal(RenderRootSignal::ImePurpose(ime_purpose));
            }
        } else {
            root.global_state.is_ime_active = false;
        }
    }

    if next_focused.is_some() {
        root.global_state.focus_anchor = next_focused;
    }

    if prev_focused != next_focused {
        root.global_state.clipboard_request = None;
    }
    root.global_state.focused_widget = next_focused;
    root.global_state.focused_path = next_focused_path;
}

// ----------------

// --- MARK: SCROLL
/// How much of what is around a focused widget is scrolled into view with it, in logical pixels.
///
/// The outline that shows the focus is painted there.
const FOCUS_ROOM: f64 = 8.0;

/// A request to scroll some of a widget into view.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScrollRequest {
    pub(crate) target: WidgetId,
    /// In the target's border-box coordinate space.
    pub(crate) rect: Rect,
    /// How much should show around `rect`, if there is space for it.
    pub(crate) room: f64,
}

impl ScrollRequest {
    pub(crate) fn focused(target: WidgetId, size: Size) -> Self {
        Self {
            target,
            rect: size.to_rect(),
            room: FOCUS_ROOM,
        }
    }

    /// Adds the room to each side of `rect`, or as much of it as a view of this size can show.
    fn with_room(&self, rect: Rect, view: Size) -> Rect {
        let across = ((view.width - rect.width()) / 2.).clamp(0., self.room);
        let down = ((view.height - rect.height()) / 2.).clamp(0., self.room);
        rect.inflate(across, down)
    }
}

fn child_state<'c>(ctx: &'c UpdateCtx<'_>, child: WidgetId) -> &'c WidgetState {
    let child = ctx.children.item(child);
    &child.expect("child_state: child not found").item.state
}

/// Where `rect` ends up along one axis once a view from `start` to `end` has scrolled to it.
///
/// All of a longer one doesn't show.
fn scrolled_between(rect: (f64, f64), start: f64, end: f64) -> (f64, f64) {
    let length = (rect.1 - rect.0).min(end - start);
    let from = rect.0.min(end - length).max(start);
    (from, from + length)
}

// This pass will update scroll positions in cases where a widget has requested to be
// scrolled into view (usually a text input getting text events).
// Each parent that implements scrolling will update its scroll position to ensure the
// child is visible. (If the target area is larger than the parent, the parent will try
// to show the top left of that area.)
/// See the [passes documentation](crate::doc::pass_system#update-passes).
pub(crate) fn run_update_scroll_pass(root: &mut RenderRoot) {
    let _span = info_span!("update_scroll").entered();

    let scroll_requests = std::mem::take(&mut root.global_state.scroll_requests);
    for request in scroll_requests {
        // It may have been removed since.
        if !root.widget_arena.has(request.target) {
            continue;
        }
        let grid = PixelGrid::new(root.global_state.scale_factor);
        // Where layout puts the target in the window.
        let mut position = get_id_path(root, Some(request.target))
            .into_iter()
            .map(|id| root.widget_arena.get_state(id).layout_origin.to_vec2())
            .sum::<Vec2>()
            .to_point();

        // In the border-box space of `child`.
        let mut rect = request.rect;
        let mut child = request.target;

        // The target itself is left out: a scroll view brought into view would otherwise
        // read its own box as a rect in its child's space and scroll its content back to the top.
        let parent = root.widget_arena.parent_of(request.target);
        run_targeted_update_pass(root, parent, |widget, ctx, props| {
            // From the border-box space of `child` to that of this widget.
            let child_position = position;
            position -= child_state(ctx, child).layout_origin.to_vec2();
            rect = rect + grid.between(position, child_position);

            let to_border_box = ctx.widget_state.border_box_translation();
            let view = ctx.content_box().size();
            // Padding can end within a pixel, and the target would be cut off there.
            let shown = request.with_room(rect, view)
                + grid.insets_to_whole(ctx.widget_state.content_box());
            let event = Update::RequestPanToChild {
                child,
                rect: shown - to_border_box,
            };
            widget.update(ctx, props, &event);

            // The ancestors of this widget are asked to show the target where it is now.
            if ctx.widget_state.request_compose {
                widget.compose(&mut ComposeCtx {
                    global_state: ctx.global_state,
                    widget_state: ctx.widget_state,
                    children: ctx.children.reborrow_mut(),
                    property_arena: ctx.property_arena,
                });
            }
            rect = rect + child_state(ctx, child).scroll_translation;
            if let Some(view) = ctx.widget_state.child_clip(child_state(ctx, child)) {
                let (x0, x1) = scrolled_between((rect.x0, rect.x1), view.x0, view.x1);
                let (y0, y1) = scrolled_between((rect.y0, rect.y1), view.y0, view.y1);
                rect = Rect::new(x0, y0, x1, y1);
            }
            child = ctx.widget_id();
        });
    }
}

// ----------------

// --- MARK: POINTER
/// See the [passes documentation](crate::doc::pass_system#update-passes).
pub(crate) fn run_update_pointer_pass(root: &mut RenderRoot) {
    if !root.global_state.needs_pointer_pass {
        return;
    }
    let _span = info_span!("update_pointer").entered();

    root.global_state.needs_pointer_pass = false;

    let pointer_pos = root
        .global_state
        .last_mouse_pos
        .map(|pos| (pos.x, pos.y).into());

    if root.global_state.inspector_state.is_picking_widget {
        root.global_state.inspector_state.hovered_widget = pointer_pos.and_then(|pos| {
            root.get_widget(root.root_id())
                .expect("root widget not in widget tree")
                .find_widget_under_pointer(pos)
                .map(|widget| widget.id())
        });
        root.root_state_mut().needs_paint = true;
        return;
    }

    // Release pointer capture if target can no longer hold it.
    if let Some(id) = root.global_state.pointer_capture_target
        && !root.is_still_interactive(id)
    {
        // The event pass will set pointer_capture_target to None.
        run_on_pointer_event_pass(root, &dummy_pointer_cancel());
    }

    // Clear explicit active state for widgets that are no longer interactive.
    let explicit_active = std::mem::take(&mut root.global_state.explicit_active_widgets);
    for id in explicit_active {
        if root.is_still_interactive(id) {
            root.global_state.explicit_active_widgets.push(id);
        } else if root.widget_arena.has(id) {
            root.widget_arena.get_state_mut(id).is_explicitly_active = false;
        }
    }

    // -- UPDATE ACTIVE --
    // TODO - There's a lot of duplication between this, UPDATE HOVERED
    // and UPDATE FOCUS. It would be nice to find ways to de-duplicate it without making
    // the code overly abstract.

    // "Active path" means every widget which is considered active, and all its ancestors.
    let prev_active_widgets = std::mem::take(&mut root.global_state.active_widgets);
    let prev_active_path = std::mem::take(&mut root.global_state.active_path);

    let mut next_active_widgets = Vec::new();
    if let Some(id) = root.global_state.pointer_capture_target {
        next_active_widgets.push(id);
    }
    for &id in &root.global_state.explicit_active_widgets {
        if !next_active_widgets.contains(&id) {
            next_active_widgets.push(id);
        }
    }

    let mut next_active_path = Vec::new();
    for &active_widget in &next_active_widgets {
        for widget_id in get_id_path(root, Some(active_widget)) {
            if !next_active_path.contains(&widget_id) {
                next_active_path.push(widget_id);
            }
        }
    }

    // We don't just compare `prev_active_widgets` and `next_active_widgets` because
    // they could be the same widgets but one of their ancestors could have been reparented.
    // (assuming we ever implement reparenting)
    if prev_active_path != next_active_path {
        let mut active_set = HashSet::new();
        for widget_id in &next_active_path {
            active_set.insert(*widget_id);
        }

        trace!("prev_active_path: {:?}", prev_active_path);
        trace!("next_active_path: {:?}", next_active_path);

        // This algorithm is written to be resilient to future changes like reparenting and multiple
        // cursors. In theory it's O(Depth² * CursorCount) in the worst case, which isn't too bad
        // (cursor count is usually 1 or 2, depth is usually small), but in practice it's virtually
        // always O(Depth * CursorCount) because we only need to update the active status of the
        // widgets that changed.
        // The above assumes that accessing the widget tree is O(1) for simplicity.

        fn update_active_status_of(
            root: &mut RenderRoot,
            widget_id: WidgetId,
            active_set: &HashSet<WidgetId>,
        ) {
            run_targeted_update_pass(root, Some(widget_id), |widget, ctx, props| {
                let has_active = active_set.contains(&ctx.widget_id());

                if ctx.widget_state.has_active != has_active {
                    widget.update(ctx, props, &Update::ChildActiveChanged(has_active));
                }
                ctx.widget_state.has_active = has_active;
            });
        }

        // TODO - Add unit test to check items are iterated from the bottom up.
        for widget_id in prev_active_path.iter().copied() {
            if root.widget_arena.has(widget_id)
                && root.widget_arena.get_state_mut(widget_id).has_active
                    != active_set.contains(&widget_id)
            {
                update_active_status_of(root, widget_id, &active_set);
            }
        }
        for widget_id in next_active_path.iter().copied() {
            if root.widget_arena.has(widget_id)
                && root.widget_arena.get_state_mut(widget_id).has_active
                    != active_set.contains(&widget_id)
            {
                update_active_status_of(root, widget_id, &active_set);
            }
        }
    }

    if prev_active_widgets != next_active_widgets {
        for &widget_id in &prev_active_widgets {
            if !next_active_widgets.contains(&widget_id) {
                run_single_update_pass(root, Some(widget_id), |widget, ctx, props| {
                    ctx.widget_state.is_active = false;
                    ctx.widget_state.class_diff.is_active = Some(false);
                    ctx.widget_state.request_update_props = true;
                    ctx.widget_state.needs_update_props = true;
                    widget.update(ctx, props, &Update::ActiveChanged(false));
                });
            }
        }
        for &widget_id in &next_active_widgets {
            if !prev_active_widgets.contains(&widget_id) {
                run_single_update_pass(root, Some(widget_id), |widget, ctx, props| {
                    ctx.widget_state.is_active = true;
                    ctx.widget_state.class_diff.is_active = Some(true);
                    ctx.widget_state.request_update_props = true;
                    ctx.widget_state.needs_update_props = true;
                    widget.update(ctx, props, &Update::ActiveChanged(true));
                });
            }
        }
    }

    // -- UPDATE HOVERED --
    let mut next_hovered_widget = if let Some(pos) = pointer_pos {
        root.get_widget(root.root_id())
            .expect("root widget not in widget tree")
            .find_widget_under_pointer(pos)
            .map(|widget| widget.id())
    } else {
        None
    };
    // If the pointer is captured, it can either hover its capture target or nothing.
    if let Some(capture_target) = root.global_state.pointer_capture_target
        && next_hovered_widget != Some(capture_target)
    {
        if is_ancestor_of(root, capture_target, next_hovered_widget) {
            next_hovered_widget = Some(capture_target);
        } else {
            next_hovered_widget = None;
        }
    }
    // Check if hovered widget is disabled
    if let Some(id) = next_hovered_widget
        && root.widget_arena.get_state(id).is_disabled
    {
        next_hovered_widget = None;
    }

    // "Hovered path" means the widget which is considered hovered, and all its parents.
    let prev_hovered_path = std::mem::take(&mut root.global_state.hovered_path);
    let next_hovered_path = get_id_path(root, next_hovered_widget);
    let prev_hovered_widget = prev_hovered_path.first().copied();

    // We don't just compare `prev_hovered_widget` and `next_hovered_widget`, because
    // they could be the same widget but one of their ancestors could have been reparented.
    // (assuming we ever implement reparenting)
    if prev_hovered_path != next_hovered_path {
        let mut hovered_set = HashSet::new();
        for widget_id in &next_hovered_path {
            hovered_set.insert(*widget_id);
        }

        trace!("prev_hovered_path: {:?}", prev_hovered_path);
        trace!("next_hovered_path: {:?}", next_hovered_path);

        // This algorithm is written to be resilient to future changes like reparenting and multiple
        // cursors. In theory it's O(Depth² * CursorCount) in the worst case, which isn't too bad
        // (cursor count is usually 1 or 2, depth is usually small), but in practice it's virtually
        // always O(Depth * CursorCount) because we only need to update the hovered status of the
        // widgets that changed.
        // The above assumes that accessing the widget tree is O(1) for simplicity.

        fn update_hovered_status_of(
            root: &mut RenderRoot,
            widget_id: WidgetId,
            hovered_set: &HashSet<WidgetId>,
        ) {
            run_targeted_update_pass(root, Some(widget_id), |widget, ctx, props| {
                let has_hovered = hovered_set.contains(&ctx.widget_id());

                if ctx.widget_state.has_hovered != has_hovered {
                    widget.update(ctx, props, &Update::ChildHoveredChanged(has_hovered));
                }
                ctx.widget_state.has_hovered = has_hovered;
            });
        }

        // TODO - Add unit test to check items are iterated from the bottom up.
        for widget_id in prev_hovered_path.iter().copied() {
            if root.widget_arena.has(widget_id)
                && root.widget_arena.get_state_mut(widget_id).has_hovered
                    != hovered_set.contains(&widget_id)
            {
                update_hovered_status_of(root, widget_id, &hovered_set);
            }
        }
        for widget_id in next_hovered_path.iter().copied() {
            if root.widget_arena.has(widget_id)
                && root.widget_arena.get_state_mut(widget_id).has_hovered
                    != hovered_set.contains(&widget_id)
            {
                update_hovered_status_of(root, widget_id, &hovered_set);
            }
        }
    }

    if prev_hovered_widget != next_hovered_widget {
        run_single_update_pass(root, prev_hovered_widget, |widget, ctx, props| {
            ctx.widget_state.is_hovered = false;
            ctx.widget_state.class_diff.is_hovered = Some(false);
            ctx.widget_state.request_update_props = true;
            ctx.widget_state.needs_update_props = true;
            widget.update(ctx, props, &Update::HoveredChanged(false));
        });
        run_single_update_pass(root, next_hovered_widget, |widget, ctx, props| {
            ctx.widget_state.is_hovered = true;
            ctx.widget_state.class_diff.is_hovered = Some(true);
            ctx.widget_state.request_update_props = true;
            ctx.widget_state.needs_update_props = true;
            widget.update(ctx, props, &Update::HoveredChanged(true));
        });

        // If the previously hovered widget is no longer under our pointer,
        // we cancel its tooltip.
        if let Some(id) = root.global_state.tooltip_timer_id {
            root.global_state.tooltip_timer_id = None;
            root.global_state.timers.cancel(id);
        }
        root.global_state.tooltip_already_fired = false;
    }

    // -- UPDATE CURSOR ICON --

    // If the pointer is captured, its icon always reflects the
    // capture target, even when not hovered.
    let icon_source = root
        .global_state
        .pointer_capture_target
        .or(next_hovered_widget);

    let new_icon = if let (Some(icon_source), Some(pos)) = (icon_source, pointer_pos) {
        let root_node = root.widget_arena.get_node(icon_source);
        let children = root_node.children;
        let widget = &*root_node.item.widget;
        let state = &root_node.item.state;
        let properties = &root_node.item.properties;

        let stack = root
            .property_arena
            .get(state.property_stack_id, widget.type_id());
        let ctx = QueryCtx {
            global_state: &root.global_state,
            widget_state: state,
            properties: PropertiesRef {
                local: properties,
                default_map: root
                    .property_arena
                    .default_properties
                    .for_widget(widget.type_id()),
                stack,
                class_set: &root_node.item.class_set,
            },
            children,
            property_arena: &root.property_arena,
        };

        if state.is_disabled {
            Some(CursorIcon::Default)
        } else {
            widget.get_cursor(&ctx, pos)
        }
    } else {
        Some(CursorIcon::Default)
    };

    if root.global_state.cursor_icon != new_icon {
        root.global_state
            .emit_signal(RenderRootSignal::SetCursor(new_icon));
    }

    root.global_state.cursor_icon = new_icon;
    root.global_state.hovered_path = next_hovered_path;
    root.global_state.active_widgets = next_active_widgets;
    root.global_state.active_path = next_active_path;
}

// ----------------

// --- MARK: PROPS
/// See the [passes documentation](crate::doc::pass_system#update-passes).
fn update_props_for_widget(
    global_state: &mut RenderRootState,
    property_arena: &PropertyArena,
    node: ArenaMut<'_, WidgetArenaNode>,
) {
    let widget_type_id = node.item.widget.type_id();
    let stack = property_arena.get(node.item.state.property_stack_id, widget_type_id);

    let mut children = node.children;
    let widget = &mut *node.item.widget;
    let state = &mut node.item.state;
    let class_set = &mut node.item.class_set;
    let id = state.id;

    if !state.needs_update_props {
        return;
    }

    if state.request_update_props {
        let class_diff = std::mem::take(&mut state.class_diff);
        class_set.apply(&class_diff);

        // Check whether to update cache entries before applying the diff.
        let reset_cache = cached_props_changed(&class_diff, &state.property_cache);

        if reset_cache {
            let old_entries = std::mem::take(&mut state.property_cache.entries);
            let mut new_entries = HashMap::with_capacity(old_entries.len());

            // For now we just check the entire cache, which might be expensive
            // if a widget has a lot of properties.
            for (type_id, index) in &old_entries {
                let new_index = stack.resolve_index(class_set, *type_id);

                if new_index != *index || state.property_cache.invalidated {
                    let mut ctx = UpdateCtx {
                        global_state,
                        widget_state: state,
                        children: children.reborrow_mut(),
                        ancestors: None,
                        property_arena,
                    };

                    core_property_changed(&mut ctx, *type_id);
                    widget.property_changed(&mut ctx, *type_id);
                } else {
                    new_entries.insert(*type_id, *index);
                }
            }
            state.property_cache.entries = new_entries;
        }
    }

    state.request_update_props = false;
    state.needs_update_props = false;
    state.property_cache.invalidated = false;

    let parent_state = state;
    recurse_on_children(id, widget, children, |mut node| {
        update_props_for_widget(global_state, property_arena, node.reborrow_mut());
        parent_state.merge_up(&mut node.item.state);
    });
}

/// Returns `true` if any change in `diff` could affect a cached property resolution
/// tracked in `cache`, or if the cache was invalidated.
fn cached_props_changed(diff: &ClassSetDiff, cache: &PropertyCache) -> bool {
    if cache.invalidated {
        return true;
    }
    if !diff.added.is_disjoint(&cache.relevant_classes) {
        return true;
    }
    if !diff.removed.is_disjoint(&cache.relevant_classes) {
        return true;
    }

    (diff.is_hovered.is_some() && cache.relevant_is_hovered)
        || (diff.is_active.is_some() && cache.relevant_is_active)
        || (diff.is_disabled.is_some() && cache.relevant_is_disabled)
        || (diff.has_focus_target.is_some() && cache.relevant_has_focus_target)
}

pub(crate) fn run_update_props_pass(root: &mut RenderRoot) {
    let _span = info_span!("update_props").entered();

    if !root.root_state().needs_update_props {
        return;
    }

    let root_node = root.widget_arena.get_node_mut(root.root_id());
    update_props_for_widget(&mut root.global_state, &root.property_arena, root_node);
}

// ----------------

// --- MARK: FONTS
/// See the [passes documentation](crate::doc::pass_system#update-passes).
fn update_fonts_for_widget(
    global_state: &mut RenderRootState,
    default_properties: &DefaultProperties,
    property_arena: &PropertyArena,
    node: ArenaMut<'_, WidgetArenaNode>,
) {
    let mut children = node.children;
    let widget = &mut *node.item.widget;
    let state = &mut node.item.state;
    let properties = &mut node.item.properties;
    let class_set = &node.item.class_set;
    let id = state.id;

    let _span = enter_span(state);

    let stack = property_arena.get(state.property_stack_id, widget.type_id());
    let mut ctx = UpdateCtx {
        global_state,
        widget_state: state,
        children: children.reborrow_mut(),
        ancestors: None,
        property_arena,
    };
    let mut props = PropertiesMut {
        local: properties,
        default_map: default_properties.for_widget(widget.type_id()),
        stack,
        class_set,
    };
    widget.update(&mut ctx, &mut props, &Update::FontsChanged);

    let parent_state = state;
    recurse_on_children(id, widget, children, |mut node| {
        update_fonts_for_widget(
            global_state,
            default_properties,
            property_arena,
            node.reborrow_mut(),
        );
        parent_state.merge_up(&mut node.item.state);
    });
}

pub(crate) fn run_update_fonts_pass(root: &mut RenderRoot) {
    let _span = info_span!("update_fonts").entered();

    let root_node = root.widget_arena.get_node_mut(root.root_id());
    update_fonts_for_widget(
        &mut root.global_state,
        &root.property_arena.default_properties,
        &root.property_arena,
        root_node,
    );
}

// ----------------
