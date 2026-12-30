// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::marker::PhantomData;

use masonry::core::{CollectionWidget, FromDynWidget, Widget, WidgetMut};
use masonry::widgets;

use crate::core::{
    AppendVec, ElementSplice, MessageCtx, MessageResult, Mut, SuperElement, View, ViewElement,
    ViewMarker, ViewSequence,
};
use crate::{Pod, ViewCtx, WidgetView};

/// A container that places its children in a row of equal widths, or in a column if one of them
/// wouldn't fit in its share of that row.
///
/// Use it for a few controls that belong together, such as the buttons at the end of a dialog,
/// where a translation or a larger font can make them too long for a row.
///
/// It is as wide as it needs to be, so one that isn't stretched gets much narrower as it turns
/// into a column. In a dialog, give it a width of [`Dim::Stretch`]. In a parent that scrolls
/// sideways it always has room, and stays a row. A label too long even for a column needs
/// [`LineBreaking::WordWrap`] to go on to a second line.
///
/// [`Dim::Stretch`]: masonry::layout::Dim::Stretch
/// [`LineBreaking::WordWrap`]: masonry::properties::LineBreaking::WordWrap
///
/// # Example
/// ```
/// # use xilem_masonry as xilem;
/// use xilem::views::{row_or_column, text_button};
/// # use xilem::WidgetView;
///
/// # fn view() -> impl WidgetView<bool> {
/// row_or_column((
///     text_button("Stay", |leave: &mut bool| *leave = false),
///     text_button("Leave without saving", |leave: &mut bool| *leave = true),
/// ))
/// # }
/// ```
pub fn row_or_column<State: 'static, Action: 'static, Seq: RowOrColumnSequence<State, Action>>(
    sequence: Seq,
) -> RowOrColumn<Seq, State, Action> {
    RowOrColumn {
        sequence,
        phantom: PhantomData,
    }
    .check_impl_widget_view()
}

/// The [`View`] created by [`row_or_column`] from a sequence.
///
/// See `row_or_column` documentation for more context.
#[must_use = "View values do nothing unless provided to Xilem."]
pub struct RowOrColumn<Seq, State, Action = ()> {
    sequence: Seq,

    /// Used to associate the State and Action in the call to `row_or_column()` with the State and
    /// Action used in the View implementation, so that they can be inferred from it.
    phantom: PhantomData<fn() -> (State, Action)>,
}

mod hidden {
    use super::RowOrColumnElement;
    use crate::core::AppendVec;

    #[doc(hidden)]
    #[expect(
        unnameable_types,
        reason = "Implementation detail, public because of trait visibility rules"
    )]
    pub struct RowOrColumnState<SeqState> {
        pub(crate) seq_state: SeqState,
        pub(crate) scratch: AppendVec<RowOrColumnElement>,
    }
}

use hidden::RowOrColumnState;

impl<Seq, State, Action> ViewMarker for RowOrColumn<Seq, State, Action> {}

impl<State, Action, Seq> View<State, Action, ViewCtx> for RowOrColumn<Seq, State, Action>
where
    State: 'static,
    Action: 'static,
    Seq: RowOrColumnSequence<State, Action>,
{
    type Element = Pod<widgets::RowOrColumn>;

    type ViewState = RowOrColumnState<Seq::SeqState>;

    fn build(&self, ctx: &mut ViewCtx, app_state: &mut State) -> (Self::Element, Self::ViewState) {
        let mut elements = AppendVec::default();
        let mut widget = widgets::RowOrColumn::new();
        let seq_state = self.sequence.seq_build(ctx, &mut elements, app_state);
        for element in elements.drain() {
            widget = widget.with(element.child.new_widget);
        }
        let pod = ctx.create_pod(widget);
        (
            pod,
            RowOrColumnState {
                seq_state,
                scratch: elements,
            },
        )
    }

    fn rebuild(
        &self,
        prev: &Self,
        RowOrColumnState { seq_state, scratch }: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        element: Mut<'_, Self::Element>,
        app_state: &mut State,
    ) {
        let mut splice = RowOrColumnSplice::new(element, scratch);
        self.sequence
            .seq_rebuild(&prev.sequence, seq_state, ctx, &mut splice, app_state);
        debug_assert!(scratch.is_empty());
    }

    fn teardown(
        &self,
        RowOrColumnState { seq_state, scratch }: &mut Self::ViewState,
        ctx: &mut ViewCtx,
        element: Mut<'_, Self::Element>,
    ) {
        let mut splice = RowOrColumnSplice::new(element, scratch);
        self.sequence.seq_teardown(seq_state, ctx, &mut splice);
        debug_assert!(scratch.is_empty());
    }

    fn message(
        &self,
        RowOrColumnState { seq_state, scratch }: &mut Self::ViewState,
        message: &mut MessageCtx,
        element: Mut<'_, Self::Element>,
        app_state: &mut State,
    ) -> MessageResult<Action> {
        let mut splice = RowOrColumnSplice::new(element, scratch);
        let result = self
            .sequence
            .seq_message(seq_state, message, &mut splice, app_state);
        debug_assert!(scratch.is_empty());
        result
    }
}

// Used to become a reference form for editing. It's provided to rebuild and teardown.
impl ViewElement for RowOrColumnElement {
    type Mut<'w> = RowOrColumnElementMut<'w>;
}

// Used to allow the item to be used as a generic item in ViewSequence.
impl SuperElement<Self, ViewCtx> for RowOrColumnElement {
    fn upcast(_ctx: &mut ViewCtx, child: Self) -> Self {
        child
    }

    fn with_downcast_val<R>(
        mut this: Mut<'_, Self>,
        f: impl FnOnce(Mut<'_, Self>) -> R,
    ) -> (Self::Mut<'_>, R) {
        let r = {
            let parent = this.parent.reborrow_mut();
            let reborrow = RowOrColumnElementMut {
                idx: this.idx,
                parent,
            };
            f(reborrow)
        };
        (this, r)
    }
}

impl<W: Widget + FromDynWidget + ?Sized> SuperElement<Pod<W>, ViewCtx> for RowOrColumnElement {
    fn upcast(_: &mut ViewCtx, child: Pod<W>) -> Self {
        Self {
            child: child.erased(),
        }
    }

    fn with_downcast_val<R>(
        mut this: Mut<'_, Self>,
        f: impl FnOnce(Mut<'_, Pod<W>>) -> R,
    ) -> (Mut<'_, Self>, R) {
        let ret = {
            let mut child = widgets::RowOrColumn::get_mut(&mut this.parent, this.idx);
            let downcast = child.downcast();
            f(downcast)
        };

        (this, ret)
    }
}

// Used for building and rebuilding the ViewSequence
impl ElementSplice<RowOrColumnElement> for RowOrColumnSplice<'_, '_> {
    fn with_scratch<R>(&mut self, f: impl FnOnce(&mut AppendVec<RowOrColumnElement>) -> R) -> R {
        let ret = f(self.scratch);
        for element in self.scratch.drain() {
            widgets::RowOrColumn::insert(&mut self.element, self.idx, element.child.new_widget, ());
            self.idx += 1;
        }
        ret
    }

    fn insert(&mut self, element: RowOrColumnElement) {
        widgets::RowOrColumn::insert(&mut self.element, self.idx, element.child.new_widget, ());
        self.idx += 1;
    }

    fn mutate<R>(&mut self, f: impl FnOnce(Mut<'_, RowOrColumnElement>) -> R) -> R {
        let child = RowOrColumnElementMut {
            parent: self.element.reborrow_mut(),
            idx: self.idx,
        };
        let ret = f(child);
        self.idx += 1;
        ret
    }

    fn skip(&mut self, n: usize) {
        self.idx += n;
    }

    fn index(&self) -> usize {
        self.idx
    }

    fn delete<R>(&mut self, f: impl FnOnce(Mut<'_, RowOrColumnElement>) -> R) -> R {
        let ret = {
            let child = RowOrColumnElementMut {
                parent: self.element.reborrow_mut(),
                idx: self.idx,
            };
            f(child)
        };
        widgets::RowOrColumn::remove(&mut self.element, self.idx);
        ret
    }
}

/// `RowOrColumnSequence` is what allows an input to the `row_or_column` that contains all its elements.
pub trait RowOrColumnSequence<State: 'static, Action = ()>:
    ViewSequence<State, Action, ViewCtx, RowOrColumnElement> + Send + Sync
{
}

impl<Seq, State, Action> RowOrColumnSequence<State, Action> for Seq
where
    Seq: ViewSequence<State, Action, ViewCtx, RowOrColumnElement> + Send + Sync,
    State: 'static,
{
}
/// A child widget within a [`RowOrColumn`] view.
pub struct RowOrColumnElement {
    /// The child widget.
    child: Pod<dyn Widget>,
}

/// A mutable reference to a [`RowOrColumnElement`], used internally by Xilem traits.
pub struct RowOrColumnElementMut<'w> {
    parent: WidgetMut<'w, widgets::RowOrColumn>,
    idx: usize,
}

// Used for manipulating the ViewSequence.
struct RowOrColumnSplice<'w, 's> {
    idx: usize,
    element: WidgetMut<'w, widgets::RowOrColumn>,
    scratch: &'s mut AppendVec<RowOrColumnElement>,
}

impl<'w, 's> RowOrColumnSplice<'w, 's> {
    fn new(
        element: WidgetMut<'w, widgets::RowOrColumn>,
        scratch: &'s mut AppendVec<RowOrColumnElement>,
    ) -> Self {
        Self {
            idx: 0,
            element,
            scratch,
        }
    }
}
