// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::marker::PhantomData;

use masonry::core::CollectionWidget;
use masonry::kurbo::Axis;
use masonry::properties::types::{CrossAxisAlignment, MainAxisAlignment};
use masonry::widgets;
use smallvec::SmallVec;

use crate::core::{
    MessageCtx, MessageResult, Mut, SuperElement, View, ViewElement, ViewId, ViewMarker,
    ViewPathTracker,
};
use crate::views::flex::{FlexElement, FlexElementMut, add_flex_element, insert_flex_element};
use crate::{Pod, ViewCtx, WidgetView as _};

/// A [`Flex`](super::Flex) layout that reconciles its children by caller-supplied keys
/// rather than positional index.
///
/// Unlike [`flex`](fn@super::flex) with a `Vec`, reordering, inserting, or removing items keeps
/// surviving child widgets, their `WidgetId`s, AccessKit/AT-SPI node identities, keyboard focus,
/// view states, and callback routes attached to their keys. Removing a focused item removes its
/// widget so focus clears cleanly instead of moving to another row, and reinserting a previously
/// removed key allocates a fresh widget and route so stale messages are discarded.
///
/// Keys should be unique within a single list. If duplicate keys appear, earlier occurrences pair
/// with earlier occurrences from the previous frame in order.
///
/// Most use cases should prefer [`keyed_flex_row`] or [`keyed_flex_col`].
///
/// # Example
///
/// ```
/// # use xilem_masonry as xilem;
/// use xilem::masonry::kurbo::Axis;
/// use xilem::views::{keyed_flex, label};
/// # use xilem::WidgetView;
///
/// fn list(items: &[(u64, String)]) -> impl WidgetView<()> + use<> {
///     keyed_flex(
///         Axis::Vertical,
///         items.iter().map(|(id, text)| (*id, label(text.clone()))),
///     )
/// }
/// ```
pub fn keyed_flex<K, V, State: 'static, Action: 'static>(
    axis: Axis,
    items: impl IntoIterator<Item = (K, V)>,
) -> KeyedFlex<K, V, State, Action>
where
    K: Eq + Hash + Send + Sync + 'static,
    V: View<State, Action, ViewCtx> + ViewMarker + Send + Sync,
    V::Element: ViewElement,
    FlexElement: SuperElement<V::Element, ViewCtx>,
{
    KeyedFlex {
        items: items.into_iter().collect(),
        axis,
        cross_axis_alignment: CrossAxisAlignment::Center,
        main_axis_alignment: MainAxisAlignment::Start,
        phantom: PhantomData,
    }
    .check_impl_widget_view()
}

/// A horizontal [`keyed_flex`] layout whose children are reconciled by key.
pub fn keyed_flex_row<K, V, State: 'static, Action: 'static>(
    items: impl IntoIterator<Item = (K, V)>,
) -> KeyedFlex<K, V, State, Action>
where
    K: Eq + Hash + Send + Sync + 'static,
    V: View<State, Action, ViewCtx> + ViewMarker + Send + Sync,
    V::Element: ViewElement,
    FlexElement: SuperElement<V::Element, ViewCtx>,
{
    keyed_flex(Axis::Horizontal, items)
}

/// A vertical [`keyed_flex`] layout whose children are reconciled by key.
pub fn keyed_flex_col<K, V, State: 'static, Action: 'static>(
    items: impl IntoIterator<Item = (K, V)>,
) -> KeyedFlex<K, V, State, Action>
where
    K: Eq + Hash + Send + Sync + 'static,
    V: View<State, Action, ViewCtx> + ViewMarker + Send + Sync,
    V::Element: ViewElement,
    FlexElement: SuperElement<V::Element, ViewCtx>,
{
    keyed_flex(Axis::Vertical, items)
}

/// The [`View`] created by [`keyed_flex`], [`keyed_flex_row`], or [`keyed_flex_col`].
#[must_use = "View values do nothing unless provided to Xilem."]
pub struct KeyedFlex<K, V, State, Action = ()> {
    items: Vec<(K, V)>,
    axis: Axis,
    cross_axis_alignment: CrossAxisAlignment,
    main_axis_alignment: MainAxisAlignment,
    phantom: PhantomData<fn() -> (State, Action)>,
}

impl<K, V, State, Action> KeyedFlex<K, V, State, Action> {
    /// Set the flex direction (see [`Axis`]).
    pub fn direction(mut self, axis: Axis) -> Self {
        self.axis = axis;
        self
    }

    /// Set the children's [`CrossAxisAlignment`].
    pub fn cross_axis_alignment(mut self, axis: CrossAxisAlignment) -> Self {
        self.cross_axis_alignment = axis;
        self
    }

    /// Set the children's [`MainAxisAlignment`].
    pub fn main_axis_alignment(mut self, axis: MainAxisAlignment) -> Self {
        self.main_axis_alignment = axis;
        self
    }
}

struct KeyedEntry<ViewState> {
    route_id: ViewId,
    view_state: ViewState,
}

/// Internal view state for [`KeyedFlex`].
#[doc(hidden)]
pub struct KeyedFlexState<ViewState> {
    entries: Vec<KeyedEntry<ViewState>>,
    route_to_index: HashMap<u64, usize>,
    next_route_id: u64,
}

impl<ViewState> KeyedFlexState<ViewState> {
    fn alloc_route_id(&mut self) -> ViewId {
        let id = ViewId::new(self.next_route_id);
        self.next_route_id = self.next_route_id.wrapping_add(1);
        id
    }

    fn refresh_route_index(&mut self) {
        self.route_to_index.clear();
        self.route_to_index.reserve(self.entries.len());
        for (idx, entry) in self.entries.iter().enumerate() {
            self.route_to_index.insert(entry.route_id.routing_id(), idx);
        }
    }
}

impl<K, V, State, Action> ViewMarker for KeyedFlex<K, V, State, Action> {}

impl<K, V, State, Action> View<State, Action, ViewCtx> for KeyedFlex<K, V, State, Action>
where
    K: Eq + Hash + 'static,
    State: 'static,
    Action: 'static,
    V: View<State, Action, ViewCtx> + ViewMarker,
    V::Element: ViewElement,
    FlexElement: SuperElement<V::Element, ViewCtx>,
{
    type Element = Pod<widgets::Flex>;

    type ViewState = KeyedFlexState<V::ViewState>;

    fn build(&self, ctx: &mut ViewCtx, app_state: &mut State) -> (Self::Element, Self::ViewState) {
        let mut widget = widgets::Flex::for_axis(self.axis)
            .cross_axis_alignment(self.cross_axis_alignment)
            .main_axis_alignment(self.main_axis_alignment);
        let mut state = KeyedFlexState {
            entries: Vec::with_capacity(self.items.len()),
            route_to_index: HashMap::with_capacity(self.items.len()),
            next_route_id: 0,
        };

        let mut seen_keys = HashSet::with_capacity(self.items.len());
        let mut warned_duplicate = false;
        for (idx, (key, view)) in self.items.iter().enumerate() {
            if !seen_keys.insert(key) && !warned_duplicate {
                tracing::warn!("KeyedFlex received duplicate keys; keys should be unique per list");
                warned_duplicate = true;
            }
            let route_id = state.alloc_route_id();
            let (child_el, view_state) = ctx.with_id(route_id, |ctx| view.build(ctx, app_state));
            let flex_el = FlexElement::upcast(ctx, child_el);
            widget = add_flex_element(widget, flex_el);
            state.route_to_index.insert(route_id.routing_id(), idx);
            state.entries.push(KeyedEntry {
                route_id,
                view_state,
            });
        }

        (ctx.create_pod(widget), state)
    }

    fn rebuild(
        &self,
        prev: &Self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
        app_state: &mut State,
    ) {
        if prev.axis != self.axis {
            widgets::Flex::set_direction(&mut element, self.axis);
        }
        if prev.cross_axis_alignment != self.cross_axis_alignment {
            widgets::Flex::set_cross_axis_alignment(&mut element, self.cross_axis_alignment);
        }
        if prev.main_axis_alignment != self.main_axis_alignment {
            widgets::Flex::set_main_axis_alignment(&mut element, self.main_axis_alignment);
        }

        // Fast path: when keys and order are unchanged, rebuild in place with zero allocations.
        if self.items.len() == prev.items.len()
            && self
                .items
                .iter()
                .zip(&prev.items)
                .all(|((k1, _), (k2, _))| k1 == k2)
        {
            for (idx, (((_, view), (_, prev_view)), entry)) in self
                .items
                .iter()
                .zip(&prev.items)
                .zip(&mut state.entries)
                .enumerate()
            {
                let route_id = entry.route_id;
                let mut_el = FlexElementMut::new(element.reborrow_mut(), idx);
                ctx.with_id(route_id, |ctx| {
                    FlexElement::with_downcast(mut_el, |downcast| {
                        view.rebuild(prev_view, &mut entry.view_state, ctx, downcast, app_state);
                    });
                });
            }
            return;
        }

        // Phase 0: Match each new item to a previous index by key (earliest occurrence first).
        let mut prev_by_key: HashMap<&K, SmallVec<[usize; 1]>> =
            HashMap::with_capacity(prev.items.len());
        for (old_idx, (key, _)) in prev.items.iter().enumerate().rev() {
            prev_by_key.entry(key).or_default().push(old_idx);
        }

        let mut surviving = vec![false; prev.items.len()];
        let mut matched_old = Vec::with_capacity(self.items.len());
        let mut seen_keys = HashSet::with_capacity(self.items.len());
        let mut warned_duplicate = false;
        for (key, _) in &self.items {
            if !seen_keys.insert(key) && !warned_duplicate {
                tracing::warn!("KeyedFlex received duplicate keys; keys should be unique per list");
                warned_duplicate = true;
            }
            let old_idx = prev_by_key.get_mut(key).and_then(SmallVec::pop);
            if let Some(old_idx) = old_idx {
                surviving[old_idx] = true;
            }
            matched_old.push(old_idx);
        }

        // Phase 1: Teardown and remove non-surviving items in reverse index order so earlier
        // indices stay valid while removals run.
        let mut cur_old_indices: Vec<usize> = (0..prev.items.len()).collect();
        for old_idx in (0..prev.items.len()).rev() {
            if !surviving[old_idx] {
                let entry = &mut state.entries[old_idx];
                let route_id = entry.route_id;
                let mut_el = FlexElementMut::new(element.reborrow_mut(), old_idx);
                ctx.with_id(route_id, |ctx| {
                    FlexElement::with_downcast(mut_el, |downcast| {
                        prev.items[old_idx]
                            .1
                            .teardown(&mut entry.view_state, ctx, downcast);
                    });
                });
                widgets::Flex::remove(&mut element, old_idx);
                state.entries.remove(old_idx);
                cur_old_indices.remove(old_idx);
            }
        }

        // Phase 2: Reorder surviving widgets into their target relative order using `Flex::swap`.
        let mut old_idx_to_cur_pos = vec![0; prev.items.len()];
        for (cur_pos, &old_idx) in cur_old_indices.iter().enumerate() {
            old_idx_to_cur_pos[old_idx] = cur_pos;
        }
        for (target_pos, &old_idx) in matched_old.iter().flatten().enumerate() {
            let cur_pos = old_idx_to_cur_pos[old_idx];
            if cur_pos != target_pos {
                widgets::Flex::swap(&mut element, target_pos, cur_pos);
                state.entries.swap(target_pos, cur_pos);
                cur_old_indices.swap(target_pos, cur_pos);
                old_idx_to_cur_pos[old_idx] = target_pos;
                let displaced_old = cur_old_indices[cur_pos];
                old_idx_to_cur_pos[displaced_old] = cur_pos;
            }
        }

        // Phase 3: Walk the target list forward, rebuilding surviving items in place and inserting
        // newly added items at their exact target indices.
        for (new_idx, ((_, view), matched)) in self.items.iter().zip(matched_old).enumerate() {
            if let Some(old_idx) = matched {
                let entry = &mut state.entries[new_idx];
                let route_id = entry.route_id;
                let mut_el = FlexElementMut::new(element.reborrow_mut(), new_idx);
                ctx.with_id(route_id, |ctx| {
                    FlexElement::with_downcast(mut_el, |downcast| {
                        view.rebuild(
                            &prev.items[old_idx].1,
                            &mut entry.view_state,
                            ctx,
                            downcast,
                            app_state,
                        );
                    });
                });
            } else {
                let route_id = state.alloc_route_id();
                let (child_el, view_state) =
                    ctx.with_id(route_id, |ctx| view.build(ctx, app_state));
                let flex_el = FlexElement::upcast(ctx, child_el);
                insert_flex_element(&mut element, new_idx, flex_el);
                state.entries.insert(
                    new_idx,
                    KeyedEntry {
                        route_id,
                        view_state,
                    },
                );
            }
        }

        state.refresh_route_index();
    }

    fn teardown(
        &self,
        state: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        mut element: Mut<'_, Self::Element>,
    ) {
        for idx in (0..self.items.len()).rev() {
            let entry = &mut state.entries[idx];
            let route_id = entry.route_id;
            let mut_el = FlexElementMut::new(element.reborrow_mut(), idx);
            ctx.with_id(route_id, |ctx| {
                FlexElement::with_downcast(mut_el, |downcast| {
                    self.items[idx]
                        .1
                        .teardown(&mut entry.view_state, ctx, downcast);
                });
            });
            widgets::Flex::remove(&mut element, idx);
        }
        state.entries.clear();
        state.route_to_index.clear();
    }

    fn message(
        &self,
        state: &mut Self::ViewState,
        message: &mut MessageCtx,
        element: Mut<'_, Self::Element>,
        app_state: &mut State,
    ) -> MessageResult<Action> {
        let Some(route_id) = message.take_first() else {
            return MessageResult::Stale;
        };
        let Some(&idx) = state.route_to_index.get(&route_id.routing_id()) else {
            return MessageResult::Stale;
        };
        let entry = &mut state.entries[idx];
        let mut_el = FlexElementMut::new(element, idx);
        FlexElement::with_downcast_val(mut_el, |downcast| {
            self.items[idx]
                .1
                .message(&mut entry.view_state, message, downcast, app_state)
        })
        .1
    }
}

#[cfg(test)]
mod tests {
    use masonry::core::WidgetId;
    use masonry::testing::TestHarness;
    use masonry::theme::default_property_set;
    use masonry::widgets;

    use super::{KeyedFlex, keyed_flex_col};
    use crate::core::{DynMessage, Environment, MessageCtx, MessageResult, View, ViewId};
    use crate::test_util::view_ctx;
    use crate::views::{FlexExt as _, text_button};

    struct AppState {
        clicked: Vec<u64>,
    }

    fn child_ids(harness: &TestHarness<widgets::Flex>) -> Vec<WidgetId> {
        harness
            .root_widget()
            .children()
            .into_iter()
            .map(|c| c.id())
            .collect()
    }

    fn make_list(
        items: &[(u64, &str)],
    ) -> KeyedFlex<u64, impl crate::WidgetView<AppState> + use<>, AppState, ()> {
        keyed_flex_col(items.iter().map(|&(id, title)| {
            (
                id,
                text_button(title.to_owned(), move |state: &mut AppState| {
                    state.clicked.push(id);
                }),
            )
        }))
    }

    #[test]
    fn reorder_insert_remove_preserve_widget_ids_focus_and_routes() {
        let mut app = AppState {
            clicked: Vec::new(),
        };
        let mut ctx = view_ctx();

        let v1 = make_list(&[(1, "Alpha"), (2, "Beta"), (3, "Gamma")]);
        let (pod, mut view_state) = View::build(&v1, &mut ctx, &mut app);
        let mut harness = TestHarness::create(default_property_set(), pod.new_widget);

        let ids_v1 = child_ids(&harness);
        assert_eq!(ids_v1.len(), 3);
        let [id_1, id_2, id_3] = [ids_v1[0], ids_v1[1], ids_v1[2]];
        let tag_2 = harness.make_dyn_tag_for_widget(id_2);
        harness.focus_on(tag_2);
        assert_eq!(harness.focused_widget_id(), Some(id_2));

        // Reorder, remove key 1, and insert key 4 in front and key 5 in the middle.
        let v2 = make_list(&[
            (4, "Delta"),
            (3, "Gamma updated"),
            (5, "Epsilon"),
            (2, "Beta updated"),
        ]);
        harness.edit_root_widget(|element| {
            View::rebuild(&v2, &v1, &mut view_state, &mut ctx, element, &mut app);
        });

        let ids_v2 = child_ids(&harness);
        assert_eq!(ids_v2.len(), 4);
        let [id_4, surv_3, id_5, surv_2] = [ids_v2[0], ids_v2[1], ids_v2[2], ids_v2[3]];
        assert_eq!(surv_3, id_3, "surviving key 3 must keep its WidgetId");
        assert_eq!(surv_2, id_2, "surviving key 2 must keep its WidgetId");
        assert_ne!(id_4, id_1);
        assert_ne!(id_5, id_1);

        // Focus stayed on key 2 even though it moved from index 1 to index 3.
        assert_eq!(harness.focused_widget_id(), Some(id_2));

        // AccessKit tree reflects the new order while keeping surviving NodeIds intact.
        let _ = harness.redraw();
        let root_node = harness.access_node(harness.root_tag()).unwrap();
        let access_children: Vec<u64> = root_node
            .child_ids()
            .map(|full_id| {
                let raw: u128 = full_id.into();
                (raw >> 64) as u64
            })
            .collect();
        assert_eq!(
            access_children,
            vec![id_4.to_raw(), id_3.to_raw(), id_5.to_raw(), id_2.to_raw(),]
        );

        // Clicking surviving widgets routes messages to their matching callbacks.
        for target_id in [id_3, id_2, id_4] {
            let tag = harness.make_dyn_tag_for_widget(target_id);
            harness.accessibility_click_on(tag);
            let (action, source_id) = harness
                .pop_action::<widgets::ButtonPress>()
                .expect("button action");
            assert_eq!(source_id, target_id);
            let path = ctx.get_id_path(source_id).expect("route path").clone();
            let mut msg = MessageCtx::new(Environment::new(), path, DynMessage::new(action));
            harness.edit_root_widget(|element| {
                let res = View::message(&v2, &mut view_state, &mut msg, element, &mut app);
                assert!(matches!(res, MessageResult::Action(())));
            });
        }
        assert_eq!(app.clicked, vec![3, 2, 4]);
    }

    #[test]
    fn removing_focused_item_clears_focus_and_reinsert_rejects_stale_messages() {
        let mut app = AppState {
            clicked: Vec::new(),
        };
        let mut ctx = view_ctx();

        let v1 = make_list(&[(10, "First"), (20, "Second")]);
        let (pod, mut view_state) = View::build(&v1, &mut ctx, &mut app);
        let mut harness = TestHarness::create(default_property_set(), pod.new_widget);

        let ids_v1 = child_ids(&harness);
        let [id_10_old, id_20] = [ids_v1[0], ids_v1[1]];
        let old_path_10 = ctx.get_id_path(id_10_old).expect("old route").clone();

        // Focus key 10, then remove it.
        let tag_10 = harness.make_dyn_tag_for_widget(id_10_old);
        harness.focus_on(tag_10);
        assert_eq!(harness.focused_widget_id(), Some(id_10_old));

        let v2 = make_list(&[(20, "Second")]);
        harness.edit_root_widget(|element| {
            View::rebuild(&v2, &v1, &mut view_state, &mut ctx, element, &mut app);
        });
        assert_eq!(child_ids(&harness), vec![id_20]);
        assert_eq!(
            harness.focused_widget_id(),
            None,
            "removing a focused keyed item must clear focus instead of shifting it to another row"
        );
        assert!(
            ctx.get_id_path(id_10_old).is_none(),
            "removed widget route should be torn down"
        );

        // Reinsert key 10; it must allocate a fresh widget ID and a fresh route.
        let v3 = make_list(&[(10, "First again"), (20, "Second")]);
        harness.edit_root_widget(|element| {
            View::rebuild(&v3, &v2, &mut view_state, &mut ctx, element, &mut app);
        });
        let ids_v3 = child_ids(&harness);
        let [id_10_new, id_20_after] = [ids_v3[0], ids_v3[1]];
        assert_eq!(id_20_after, id_20);
        assert_ne!(
            id_10_new, id_10_old,
            "reinserting a removed key must allocate a fresh widget"
        );
        let new_path_10 = ctx.get_id_path(id_10_new).expect("new route").clone();
        assert_ne!(
            new_path_10, old_path_10,
            "reinserting a removed key must allocate a fresh route"
        );

        // A stale message addressed to the removed route must be rejected even after reinsertion.
        let mut stale_msg = MessageCtx::new(
            Environment::new(),
            old_path_10,
            DynMessage::new(widgets::ButtonPress { button: None }),
        );
        harness.edit_root_widget(|element| {
            let res = View::message(&v3, &mut view_state, &mut stale_msg, element, &mut app);
            assert!(
                matches!(res, MessageResult::Stale),
                "stale message for removed key instance must not reach reinserted item"
            );
        });
        assert!(app.clicked.is_empty());

        // A message to the fresh route delivers normally.
        let mut fresh_msg = MessageCtx::new(
            Environment::new(),
            new_path_10,
            DynMessage::new(widgets::ButtonPress { button: None }),
        );
        harness.edit_root_widget(|element| {
            let res = View::message(&v3, &mut view_state, &mut fresh_msg, element, &mut app);
            assert!(matches!(res, MessageResult::Action(())));
        });
        assert_eq!(app.clicked, vec![10]);

        // An unknown route ID is also rejected cleanly as stale.
        let mut unknown_msg = MessageCtx::new(
            Environment::new(),
            vec![ViewId::new(999_999)],
            DynMessage::new(widgets::ButtonPress { button: None }),
        );
        harness.edit_root_widget(|element| {
            let res = View::message(&v3, &mut view_state, &mut unknown_msg, element, &mut app);
            assert!(matches!(res, MessageResult::Stale));
        });
    }

    #[test]
    fn supports_flex_items_and_duplicate_keys_without_panicking() {
        let mut app = AppState {
            clicked: Vec::new(),
        };
        let mut ctx = view_ctx();

        let make = |items: &[(u64, &str, f64)]| {
            keyed_flex_col(items.iter().map(|&(id, title, weight)| {
                (
                    id,
                    text_button(title.to_owned(), move |state: &mut AppState| {
                        state.clicked.push(id);
                    })
                    .flex(weight),
                )
            }))
        };

        let v1 = make(&[(1, "A", 1.0), (1, "B", 2.0)]);
        let (pod, mut view_state) = View::build(&v1, &mut ctx, &mut app);
        let mut harness = TestHarness::create(default_property_set(), pod.new_widget);
        let ids_v1 = child_ids(&harness);
        assert_eq!(ids_v1.len(), 2);

        let v2 = make(&[(1, "A2", 1.0), (2, "C", 1.0), (1, "B2", 3.0)]);
        harness.edit_root_widget(|element| {
            View::rebuild(&v2, &v1, &mut view_state, &mut ctx, element, &mut app);
        });
        let ids_v2 = child_ids(&harness);
        assert_eq!(ids_v2.len(), 3);
        assert_eq!(ids_v2[0], ids_v1[0]);
        assert_eq!(ids_v2[2], ids_v1[1]);
    }

    #[test]
    fn supports_spacers_and_whole_view_teardown() {
        use masonry::layout::AsUnit;

        use crate::views::{AnyFlexChild, FlexSpacer};

        let mut app = AppState {
            clicked: Vec::new(),
        };
        let mut ctx = view_ctx();

        let make = |items: &[(&'static str, Option<u64>)]| {
            keyed_flex_col(items.iter().map(|&(key, button_id)| {
                let child: AnyFlexChild<AppState, ()> = match button_id {
                    Some(id) => text_button(format!("Btn {id}"), move |state: &mut AppState| {
                        state.clicked.push(id);
                    })
                    .into_any_flex(),
                    None => FlexSpacer::Fixed(12.px()).into_any_flex(),
                };
                (key, child)
            }))
        };

        let v1 = make(&[("a", Some(1)), ("gap", None), ("b", Some(2))]);
        let (pod, mut view_state) = View::build(&v1, &mut ctx, &mut app);
        let mut harness = TestHarness::create(default_property_set(), pod.new_widget);
        let ids_v1 = child_ids(&harness);
        assert_eq!(ids_v1.len(), 2, "only widget children have WidgetIds");
        let [id_1, id_2] = [ids_v1[0], ids_v1[1]];

        // Reorder with the spacer moving to the front and an extra flex spacer added.
        let v2 = make(&[("gap", None), ("b", Some(2)), ("a", Some(1))]);
        harness.edit_root_widget(|element| {
            View::rebuild(&v2, &v1, &mut view_state, &mut ctx, element, &mut app);
        });
        assert_eq!(child_ids(&harness), vec![id_2, id_1]);

        // Whole-view teardown removes every child widget and unregisters all routes.
        harness.edit_root_widget(|element| {
            View::teardown(&v2, &mut view_state, &mut ctx, element);
        });
        assert!(child_ids(&harness).is_empty());
        assert!(ctx.get_id_path(id_1).is_none());
        assert!(ctx.get_id_path(id_2).is_none());
    }

    #[test]
    fn randomized_reorders_inserts_and_removals_preserve_identity_over_2000_rounds() {
        use std::collections::HashMap;

        struct XorShift64(u64);
        impl XorShift64 {
            fn next(&mut self) -> u64 {
                let mut x = self.0;
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                self.0 = x;
                x
            }
            fn next_usize(&mut self, bound: usize) -> usize {
                (self.next() as usize) % bound
            }
        }

        let mut rng = XorShift64(0x9E37_79B9_7F4A_7C15);
        let mut app = AppState {
            clicked: Vec::new(),
        };
        let mut ctx = view_ctx();

        let mut keys: Vec<u64> = vec![1, 2, 3, 4];
        let mut next_key = 5_u64;
        let mut prev_view = make_list(&keys.iter().map(|&k| (k, "item")).collect::<Vec<_>>());
        let (pod, mut view_state) = View::build(&prev_view, &mut ctx, &mut app);
        let mut harness = TestHarness::create(default_property_set(), pod.new_widget);

        let mut key_to_widget: HashMap<u64, WidgetId> =
            keys.iter().copied().zip(child_ids(&harness)).collect();

        for round in 0..2_000 {
            let mut next_keys = keys.clone();
            match rng.next_usize(5) {
                // Fast-path no-op order (tests zero-alloc path too)
                0 => {}
                // Remove a random element
                1 if !next_keys.is_empty() => {
                    let idx = rng.next_usize(next_keys.len());
                    next_keys.remove(idx);
                }
                // Insert a new key at a random position (occasionally reusing an older key)
                2 if next_keys.len() < 12 => {
                    let key = if rng.next_usize(3) == 0 && next_key > 1 {
                        let candidate = 1 + (rng.next() % (next_key - 1));
                        if next_keys.contains(&candidate) {
                            let k = next_key;
                            next_key += 1;
                            k
                        } else {
                            candidate
                        }
                    } else {
                        let k = next_key;
                        next_key += 1;
                        k
                    };
                    let idx = rng.next_usize(next_keys.len() + 1);
                    next_keys.insert(idx, key);
                }
                // Shuffle
                3 => {
                    for i in (1..next_keys.len()).rev() {
                        let j = rng.next_usize(i + 1);
                        next_keys.swap(i, j);
                    }
                }
                // Combined remove + shuffle + insert
                _ => {
                    if !next_keys.is_empty() {
                        let idx = rng.next_usize(next_keys.len());
                        next_keys.remove(idx);
                    }
                    for i in (1..next_keys.len()).rev() {
                        let j = rng.next_usize(i + 1);
                        next_keys.swap(i, j);
                    }
                    if next_keys.len() < 12 {
                        let k = next_key;
                        next_key += 1;
                        let idx = rng.next_usize(next_keys.len() + 1);
                        next_keys.insert(idx, k);
                    }
                }
            }

            let pairs: Vec<(u64, &str)> = next_keys.iter().map(|&k| (k, "item")).collect();
            let next_view = make_list(&pairs);
            harness.edit_root_widget(|element| {
                View::rebuild(
                    &next_view,
                    &prev_view,
                    &mut view_state,
                    &mut ctx,
                    element,
                    &mut app,
                );
            });

            let ids = child_ids(&harness);
            assert_eq!(ids.len(), next_keys.len(), "round {round}");
            let mut next_map = HashMap::with_capacity(next_keys.len());
            for (&key, &widget_id) in next_keys.iter().zip(&ids) {
                if let Some(&prev_id) = key_to_widget.get(&key) {
                    assert_eq!(
                        widget_id, prev_id,
                        "round {round}: surviving key {key} changed WidgetId"
                    );
                }
                assert!(
                    ctx.get_id_path(widget_id).is_some(),
                    "round {round}: missing route for key {key}"
                );
                next_map.insert(key, widget_id);
            }
            for (&old_key, &old_id) in &key_to_widget {
                if !next_map.contains_key(&old_key) {
                    assert!(
                        ctx.get_id_path(old_id).is_none(),
                        "round {round}: removed key {old_key} left stale widget route"
                    );
                }
            }

            keys = next_keys;
            key_to_widget = next_map;
            prev_view = next_view;
        }
    }

    #[cfg(feature = "testing")]
    #[test]
    fn view_harness_preserves_focus_and_click_routing_across_keyed_reorder() {
        use crate::testing::ViewHarness;

        struct ListApp {
            rows: Vec<(u64, String)>,
            activated: Vec<u64>,
        }

        let mut mounted = ViewHarness::new(
            ListApp {
                rows: vec![
                    (1, "First".into()),
                    (2, "Second".into()),
                    (3, "Third".into()),
                ],
                activated: Vec::new(),
            },
            |app: &mut ListApp| {
                keyed_flex_col(app.rows.iter().map(|(id, title)| {
                    let id = *id;
                    (
                        id,
                        text_button(title.clone(), move |app: &mut ListApp| {
                            app.activated.push(id);
                        }),
                    )
                }))
            },
        );

        let second_tag = mounted.get("Second");
        let second_id = mounted.harness().get_widget(second_tag).id();
        mounted.harness_mut().focus_on(second_tag);
        assert_eq!(mounted.harness().focused_widget_id(), Some(second_id));

        // Reorder rows and update labels, then rebuild through ViewHarness.
        mounted.state_mut().rows = vec![
            (3, "Third".into()),
            (2, "Second renamed".into()),
            (1, "First".into()),
        ];
        mounted.settle();

        let renamed_tag = mounted.get("Second renamed");
        assert_eq!(mounted.harness().get_widget(renamed_tag).id(), second_id);
        assert_eq!(mounted.harness().focused_widget_id(), Some(second_id));

        mounted.harness_mut().accessibility_click_on(renamed_tag);
        mounted.settle();
        assert_eq!(mounted.state().activated, vec![2]);
    }
}
