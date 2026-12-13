// Copyright 2018 the Xilem Authors and the Druid Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;

use accesskit::{Node, Role};
use include_doc_path::include_doc_path;
use tracing::{Span, trace_span};

use crate::core::{
    AccessCtx, ChildrenIds, CollectionWidget, LayoutCtx, MeasureCtx, NewWidget, NoAction, PaintCtx,
    PropertiesRef, RegisterCtx, UpdateCtx, UsesProperty, Widget, WidgetId, WidgetMut, WidgetPod,
};
use crate::imaging::Painter;
use crate::kurbo::{Axis, Point, Size};
use crate::layout::{AsUnit, LayoutSize, LenDef, LenReq, Length};
use crate::properties::Gap;
use crate::properties::types::{CrossAxisAlignment, MainAxisAlignment};
use crate::util::Sanitize;

/// A container with either horizontal or vertical layout.
///
/// This widget is the foundation of most layouts, and is highly configurable.
///
/// Every child has a `Flex` specific configuration in the form of [`FlexParams`].
/// This configuration sets the flex factor, the basis, and the cross axis alignment.
///
/// The basis determines the starting size of each child. For fixed children this will default to
/// [`FlexBasis::Auto`] which means that they will be at their preferred size.
/// Flexible children, that is children with a flex factor greater than zero,
/// will default to [`FlexBasis::Zero`] and thus fully depend on extra space distribution.
///
/// Once all the bases have been resolved, all the remaining free space will get
/// distributed among its children based on everyone's share of the sum of all flex factors.
/// Fixed children have a flex factor of zero, so they don't get anything and stay at their basis.
/// Flexible children will get extra space on top of their basis.
///
/// If there is at least one flexible child, it will use up all the extra space.
/// However, if there are only fixed children and there is extra space,
/// then that gets distributed according to [`MainAxisAlignment`].
///
/// When the bases don't fit, children given a shrink factor through [`FlexParams::with_shrink`]
/// give up main-axis length in proportion to their shrink factor times their basis, as CSS's
/// `flex-shrink` does, but never below their `MinContent` length. Children without a shrink
/// factor keep their basis and overflow, so shrinking is opt-in. A shrunk child is laid out at its
/// shrunk length, so wrapping text inside it wraps at what its neighbours leave.
///
#[doc = concat!(
    "![Flex column with multiple labels](",
    include_doc_path!("screenshots/flex_col_main_axis_spaceAround.png"),
    ")",
)]
pub struct Flex {
    direction: Axis,
    cross_alignment: CrossAxisAlignment,
    main_alignment: MainAxisAlignment,
    children: Vec<Child>,
}

/// The initial size of a [`Flex`] child before extra space distribution.
///
/// Children are ensured this initial size and if there is any extra space left,
/// that remaining space gets divided among the children based on their flex factors.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub enum FlexBasis {
    /// Automatically determine the basis based on how the child wants to be sized.
    ///
    /// If the child has no defined size, then its `MaxContent` will be measured.
    ///
    /// # Performance
    ///
    /// If used in combination with a non-zero flex factor it will cause
    /// an additional measurement pass on this child during [`Flex`]'s layout.
    #[default]
    Auto,
    /// Always use a zero basis for the child, regardless of its sizing wishes.
    Zero,
    /// Use a fixed basis for the child, regardless of its sizing wishes.
    ///
    /// The child is ensured this main-axis length before any free space is distributed,
    /// so a flexible child with a length basis never gets less than that length
    /// while the container has room for every basis.
    Length(Length),
}

/// Optional parameters for an item in a [`Flex`] container (row or column).
///
/// Generally, when you would like to add a flexible child to a container,
/// you can simply call [`with`](Flex::with) or [`add`](Flex::add),
/// passing the child and the desired flex factor as a `f64`, which has an impl of
/// `Into<FlexParams>`.
///
/// The flex factor must be finite and non-negative.
///
/// You can also add spacers and flexible spacers using e.g. [`with_spacer`](Flex::with_spacer).
/// Spacers are children which take up space but don't paint anything.
#[derive(Default, Debug, Copy, Clone, PartialEq)]
pub struct FlexParams {
    flex: f64,
    shrink: f64,
    basis: Option<FlexBasis>,
    alignment: Option<CrossAxisAlignment>,
}

/// Returns the in-effect basis.
///
/// Either unwraps the given `basis`, or gives a reasonable default.
///
/// `FlexBasis::Auto` if `flex` is zero and `FlexBasis::Zero` otherwise.
fn effective_basis(basis: Option<FlexBasis>, flex: f64) -> FlexBasis {
    basis.unwrap_or(if flex == 0. {
        FlexBasis::Auto
    } else {
        FlexBasis::Zero
    })
}

// TODO: Remove these ephemeral scratch spaces, they are a real foot-gun.
//       Currently it's fine because we always write to them before reading.
//       However, having the compiler enforce that by using a local variable would be much better.
//       Problems arise if e.g. measure() writes and then layout() reads-before-writing.
enum Child {
    Widget {
        widget: WidgetPod<dyn Widget>,
        alignment: Option<CrossAxisAlignment>,
        flex: f64,
        shrink: f64,
        basis: Option<FlexBasis>,
        /// Ephemeral resolved basis.
        ///
        /// It is a logic error to read this value before writing to it in the same method.
        basis_resolved: Length,
        /// Ephemeral `MinContent` floor of a child that is still shrinking.
        ///
        /// Only [`shrink_bases`] reads and writes it.
        shrink_floor: Option<Length>,
        /// Ephemeral main-axis length, written by [`Flex::main_lengths`].
        ///
        /// It is a logic error to read this value before writing to it in the same method.
        main_resolved: Length,
        /// Ephemeral border-box size, written by [`Flex::arrange`].
        ///
        /// It is a logic error to read this value before writing to it in the same method.
        size_resolved: Size,
        /// Ephemeral origin in the content-box, written by [`Flex::place`].
        ///
        /// It is a logic error to read this value before writing to it in the same method.
        origin_resolved: Point,
    },
    Spacer {
        flex: f64,
        basis: Length,
        /// Ephemeral resolved basis.
        ///
        /// It is a logic error to read this value before writing to it in the same method.
        basis_resolved: Length,
        /// Ephemeral resolved length.
        ///
        /// It is a logic error to read this value before writing to it in the same method.
        length_resolved: Length,
    },
}

// --- MARK: BUILDERS
impl Flex {
    /// Creates a new `Flex` oriented along the provided axis.
    pub fn for_axis(axis: Axis) -> Self {
        Self {
            direction: axis,
            children: Vec::new(),
            cross_alignment: CrossAxisAlignment::Center,
            main_alignment: MainAxisAlignment::Start,
        }
    }

    /// Creates a new horizontal container.
    ///
    /// The child widgets are laid out horizontally, from left to right.
    ///
    pub fn row() -> Self {
        Self::for_axis(Axis::Horizontal)
    }

    /// Creates a new vertical container.
    ///
    /// The child widgets are laid out vertically, from top to bottom.
    pub fn column() -> Self {
        Self::for_axis(Axis::Vertical)
    }

    /// Builder-style method for specifying the children's [`CrossAxisAlignment`].
    pub fn cross_axis_alignment(mut self, alignment: CrossAxisAlignment) -> Self {
        self.cross_alignment = alignment;
        self
    }

    /// Builder-style method for specifying the children's [`MainAxisAlignment`].
    pub fn main_axis_alignment(mut self, alignment: MainAxisAlignment) -> Self {
        self.main_alignment = alignment;
        self
    }

    /// Builder-style variant of [`Flex::add_fixed`].
    ///
    /// Convenient for assembling a group of widgets in a single expression.
    pub fn with_fixed(mut self, child: NewWidget<impl Widget + ?Sized>) -> Self {
        let child = new_child(0., child.erased().to_pod());
        self.children.push(child);
        self
    }

    /// Builder-style method to add a flexible child to the container.
    pub fn with(
        mut self,
        child: NewWidget<impl Widget + ?Sized>,
        params: impl Into<FlexParams>,
    ) -> Self {
        let child = new_child(params, child.erased().to_pod());
        self.children.push(child);
        self
    }

    /// Builder-style method for adding a fixed-size spacer child to the container.
    ///
    /// A good default is [`DEFAULT_SPACER_LEN`](crate::theme::DEFAULT_SPACER_LEN).
    pub fn with_fixed_spacer(mut self, len: Length) -> Self {
        let new_child = Child::Spacer {
            flex: 0.,
            basis: len,
            basis_resolved: Length::ZERO,
            length_resolved: Length::ZERO,
        };
        self.children.push(new_child);
        self
    }

    /// Builder-style method for adding a `flex` spacer child to the container.
    ///
    /// The `flex` factor must be finite and non-negative.
    /// Non-finite or negative flex factor will fall back to zero with a logged warning.
    ///
    /// # Panics
    ///
    /// Panics if `flex` is non-finite or negative and debug assertions are enabled.
    pub fn with_spacer(mut self, flex: f64) -> Self {
        let flex = flex.sanitize("spacer flex factor");
        let new_child = Child::Spacer {
            flex,
            basis: Length::ZERO,
            basis_resolved: Length::ZERO,
            length_resolved: Length::ZERO,
        };
        self.children.push(new_child);
        self
    }
}

// --- MARK: WIDGETMUT
impl Flex {
    /// Sets the flex direction (see [`Axis`]).
    pub fn set_direction(this: &mut WidgetMut<'_, Self>, direction: Axis) {
        this.widget.direction = direction;
        this.ctx.request_layout();
    }

    /// Sets the children's [`CrossAxisAlignment`].
    pub fn set_cross_axis_alignment(this: &mut WidgetMut<'_, Self>, alignment: CrossAxisAlignment) {
        this.widget.cross_alignment = alignment;
        this.ctx.request_layout();
    }

    /// Sets the children's [`MainAxisAlignment`].
    pub fn set_main_axis_alignment(this: &mut WidgetMut<'_, Self>, alignment: MainAxisAlignment) {
        this.widget.main_alignment = alignment;
        this.ctx.request_layout();
    }

    /// Adds a non-flex child widget.
    ///
    /// See also [`with_fixed`].
    ///
    /// [`with_fixed`]: Flex::with_fixed
    pub fn add_fixed(this: &mut WidgetMut<'_, Self>, child: NewWidget<impl Widget + ?Sized>) {
        let child = new_child(0., child.erased().to_pod());
        this.widget.children.push(child);
        this.ctx.children_changed();
    }

    /// Adds an empty spacer child with the given size.
    ///
    /// A good default is [`DEFAULT_SPACER_LEN`](crate::theme::DEFAULT_SPACER_LEN).
    pub fn add_fixed_spacer(this: &mut WidgetMut<'_, Self>, len: Length) {
        let new_child = Child::Spacer {
            flex: 0.,
            basis: len,
            basis_resolved: Length::ZERO,
            length_resolved: Length::ZERO,
        };
        this.widget.children.push(new_child);
        this.ctx.request_layout();
    }

    /// Adds an empty spacer child with a specific `flex` factor.
    ///
    /// The `flex` factor must be finite and non-negative.
    /// Non-finite or negative flex factor will fall back to zero with a logged warning.
    ///
    /// # Panics
    ///
    /// Panics if `flex` is non-finite or negative and debug assertions are enabled.
    pub fn add_spacer(this: &mut WidgetMut<'_, Self>, flex: f64) {
        let flex = flex.sanitize("spacer flex factor");
        let new_child = Child::Spacer {
            flex,
            basis: Length::ZERO,
            basis_resolved: Length::ZERO,
            length_resolved: Length::ZERO,
        };
        this.widget.children.push(new_child);
        this.ctx.request_layout();
    }

    /// Inserts a non-flex child widget at the given index.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is larger than the number of children.
    pub fn insert_fixed(
        this: &mut WidgetMut<'_, Self>,
        idx: usize,
        child: NewWidget<impl Widget + ?Sized>,
    ) {
        let child = new_child(0., child.erased().to_pod());
        this.widget.children.insert(idx, child);
        this.ctx.children_changed();
    }

    /// Inserts an empty spacer child with the given size at the given index.
    ///
    /// A good default is [`DEFAULT_SPACER_LEN`](crate::theme::DEFAULT_SPACER_LEN).
    pub fn insert_fixed_spacer(this: &mut WidgetMut<'_, Self>, idx: usize, len: Length) {
        let new_child = Child::Spacer {
            flex: 0.,
            basis: len,
            basis_resolved: Length::ZERO,
            length_resolved: Length::ZERO,
        };
        this.widget.children.insert(idx, new_child);
        this.ctx.request_layout();
    }

    /// Adds an empty spacer child with a specific `flex` factor.
    ///
    /// The `flex` factor must be finite and non-negative.
    /// Non-finite or negative flex factor will fall back to zero with a logged warning.
    ///
    /// # Panics
    ///
    /// Panics if `flex` is non-finite or negative and debug assertions are enabled.
    ///
    /// Panics if `idx` is larger than the number of children.
    pub fn insert_spacer(this: &mut WidgetMut<'_, Self>, idx: usize, flex: f64) {
        let flex = flex.sanitize("spacer flex factor");
        let new_child = Child::Spacer {
            flex,
            basis: Length::ZERO,
            basis_resolved: Length::ZERO,
            length_resolved: Length::ZERO,
        };
        this.widget.children.insert(idx, new_child);
        this.ctx.request_layout();
    }

    /// Replaces the child widget at the given index with a new non-flex one.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of bounds.
    pub fn set_fixed(
        this: &mut WidgetMut<'_, Self>,
        idx: usize,
        child: NewWidget<impl Widget + ?Sized>,
    ) {
        let child = new_child(0., child.erased().to_pod());
        let old_child = std::mem::replace(&mut this.widget.children[idx], child);
        if let Child::Widget { widget, .. } = old_child {
            this.ctx.remove_child(widget);
        }
        this.ctx.children_changed();
    }

    /// Replaces the child widget at the given index with an empty spacer.
    ///
    /// A good default is [`DEFAULT_SPACER_LEN`](crate::theme::DEFAULT_SPACER_LEN).
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of bounds.
    pub fn set_fixed_spacer(this: &mut WidgetMut<'_, Self>, idx: usize, len: Length) {
        let new_child = Child::Spacer {
            flex: 0.,
            basis: len,
            basis_resolved: Length::ZERO,
            length_resolved: Length::ZERO,
        };
        let old_child = std::mem::replace(&mut this.widget.children[idx], new_child);
        if let Child::Widget { widget, .. } = old_child {
            this.ctx.remove_child(widget);
        }
        this.ctx.request_layout();
    }

    /// Replaces the child widget at the given index
    /// with an empty spacer with a specific `flex` factor.
    ///
    /// The `flex` factor must be finite and non-negative.
    /// Non-finite or negative flex factor will fall back to zero with a logged warning.
    ///
    /// # Panics
    ///
    /// Panics if `flex` is non-finite or negative and debug assertions are enabled.
    ///
    /// Panics if `idx` is out of bounds.
    pub fn set_spacer(this: &mut WidgetMut<'_, Self>, idx: usize, flex: f64) {
        let flex = flex.sanitize("spacer flex factor");
        let new_child = Child::Spacer {
            flex,
            basis: Length::ZERO,
            basis_resolved: Length::ZERO,
            length_resolved: Length::ZERO,
        };
        let old_child = std::mem::replace(&mut this.widget.children[idx], new_child);
        if let Child::Widget { widget, .. } = old_child {
            this.ctx.remove_child(widget);
        }
        this.ctx.request_layout();
    }
}

// --- MARK: COLLECTIONWIDGET
impl CollectionWidget<FlexParams> for Flex {
    /// Returns the number of children (widgets and spacers).
    fn len(&self) -> usize {
        self.children.len()
    }

    /// Returns `true` if there are no children (widgets or spacers).
    fn is_empty(&self) -> bool {
        self.children.is_empty()
    }

    /// Returns a mutable reference to the child widget at the given index.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of bounds.
    ///
    /// Panics if `idx` contains a spacer instead of a widget.
    fn get_mut<'t>(this: &'t mut WidgetMut<'_, Self>, idx: usize) -> WidgetMut<'t, dyn Widget> {
        let child = match &mut this.widget.children[idx] {
            Child::Widget { widget, .. } => widget,
            Child::Spacer { .. } => panic!("The provided Flex idx contains a spacer"),
        };
        this.ctx.get_mut(child)
    }

    /// Appends a child widget to the collection.
    fn add(
        this: &mut WidgetMut<'_, Self>,
        child: NewWidget<impl Widget + ?Sized>,
        params: impl Into<FlexParams>,
    ) {
        let child = child.erased().to_pod();
        let child = new_child(params, child);

        this.widget.children.push(child);
        this.ctx.children_changed();
    }

    /// Inserts a child widget at the given index.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is larger than the number of children.
    fn insert(
        this: &mut WidgetMut<'_, Self>,
        idx: usize,
        child: NewWidget<impl Widget + ?Sized>,
        params: impl Into<FlexParams>,
    ) {
        let child = child.erased().to_pod();
        let child = new_child(params, child);
        this.widget.children.insert(idx, child);
        this.ctx.children_changed();
    }

    /// Replaces the child widget at the given index.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of bounds.
    fn set(
        this: &mut WidgetMut<'_, Self>,
        idx: usize,
        child: NewWidget<impl Widget + ?Sized>,
        params: impl Into<FlexParams>,
    ) {
        let child = child.erased().to_pod();
        let child = new_child(params, child);
        let old_child = std::mem::replace(&mut this.widget.children[idx], child);
        if let Child::Widget { widget, .. } = old_child {
            this.ctx.remove_child(widget);
        }
        this.ctx.children_changed();
    }

    /// Sets the child params at the given index.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of bounds.
    ///
    /// Panics if `idx` contains a spacer instead of a widget.
    fn set_params(this: &mut WidgetMut<'_, Self>, idx: usize, params: impl Into<FlexParams>) {
        let child = &mut this.widget.children[idx];
        let child_val = std::mem::replace(
            child,
            Child::Spacer {
                flex: 0.,
                basis: Length::ZERO,
                basis_resolved: Length::ZERO,
                length_resolved: Length::ZERO,
            },
        );
        let widget = match child_val {
            Child::Widget { widget, .. } => widget,
            Child::Spacer { .. } => {
                panic!("Can't update flex parameters of a spacer element");
            }
        };
        let new_child = new_child(params, widget);
        *child = new_child;
        this.ctx.children_changed();
    }

    /// Swaps the index of two children.
    ///
    /// # Panics
    ///
    /// Panics if `a` or `b` are out of bounds.
    fn swap(this: &mut WidgetMut<'_, Self>, a: usize, b: usize) {
        this.widget.children.swap(a, b);
        this.ctx.children_changed();
    }

    /// Removes the child at the given index.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of bounds.
    fn remove(this: &mut WidgetMut<'_, Self>, idx: usize) {
        let child = this.widget.children.remove(idx);
        if let Child::Widget { widget, .. } = child {
            this.ctx.remove_child(widget);
        } else {
            // We need to explicitly request layout in case of spacer removal
            this.ctx.request_layout();
        }
    }

    /// Removes all children.
    fn clear(this: &mut WidgetMut<'_, Self>) {
        if !this.widget.children.is_empty() {
            for child in this.widget.children.drain(..) {
                if let Child::Widget { widget, .. } = child {
                    this.ctx.remove_child(widget);
                }
            }
            // We need to explicitly request layout in case we had any spacers
            this.ctx.request_layout();
        }
    }
}

// --- MARK: OTHER IMPLS
impl FlexParams {
    /// Creates custom `FlexParams` with a specific `flex` factor,
    /// and optionally with [`FlexBasis`] and [`CrossAxisAlignment`].
    ///
    /// You likely only need to create these manually if you need to specify
    /// a custom basis or alignment; if you only need to use a custom `flex` factor you
    /// can pass an `f64` to any of the functions that take `FlexParams`.
    ///
    /// The `flex` factor must be finite and non-negative.
    /// Non-finite or negative flex factor will fall back to zero with a logged warning.
    ///
    /// By default, the widget uses either [`FlexBasis::Auto`] or [`FlexBasis::Zero`],
    /// depending on whether the flex factor is zero or not.
    ///
    /// By default, the widget uses the alignment of its parent [`Flex`] container.
    ///
    /// # Panics
    ///
    /// Panics if `flex` is non-finite or negative and debug assertions are enabled.
    pub fn new(
        flex: f64,
        basis: impl Into<Option<FlexBasis>>,
        alignment: impl Into<Option<CrossAxisAlignment>>,
    ) -> Self {
        let flex = flex.sanitize("flex factor");
        Self {
            flex,
            shrink: 0.,
            basis: basis.into(),
            alignment: alignment.into(),
        }
    }

    /// Lets the child give up main-axis length when the container's children don't fit.
    ///
    /// The overflow is shared among shrinking children in proportion to their shrink factor
    /// times their basis, as CSS's `flex-shrink` does, and no child shrinks below its
    /// `MinContent` length. The default factor of zero keeps the child at its basis.
    ///
    /// The `shrink` factor must be finite and non-negative.
    /// Non-finite or negative shrink factor will fall back to zero with a logged warning.
    ///
    /// # Panics
    ///
    /// Panics if `shrink` is non-finite or negative and debug assertions are enabled.
    pub fn with_shrink(mut self, shrink: f64) -> Self {
        self.shrink = shrink.sanitize("shrink factor");
        self
    }
}

impl From<f64> for FlexParams {
    fn from(flex: f64) -> Self {
        Self::new(flex, None, None)
    }
}

impl From<CrossAxisAlignment> for FlexParams {
    fn from(alignment: CrossAxisAlignment) -> Self {
        Self {
            alignment: Some(alignment),
            ..Default::default()
        }
    }
}

impl Child {
    fn basis_resolved(&self) -> Length {
        match self {
            Self::Widget { basis_resolved, .. } | Self::Spacer { basis_resolved, .. } => {
                *basis_resolved
            }
        }
    }

    fn is_widget(&self) -> bool {
        matches!(self, Self::Widget { .. })
    }

    fn widget_mut(&mut self) -> Option<&mut WidgetPod<dyn Widget>> {
        match self {
            Self::Widget { widget, .. } => Some(widget),
            _ => None,
        }
    }

    fn widget(&self) -> Option<&WidgetPod<dyn Widget>> {
        match self {
            Self::Widget { widget, .. } => Some(widget),
            _ => None,
        }
    }
}

/// Creates a new [`Child::Widget`].
fn new_child(params: impl Into<FlexParams>, child: WidgetPod<dyn Widget>) -> Child {
    let params = params.into();
    Child::Widget {
        widget: child,
        alignment: params.alignment,
        flex: params.flex,
        shrink: params.shrink,
        basis: params.basis,
        basis_resolved: Length::ZERO,
        shrink_floor: None,
        main_resolved: Length::ZERO,
        size_resolved: Size::ZERO,
        origin_resolved: Point::ZERO,
    }
}

/// Takes the amount by which the resolved bases overflow `space` out of shrinking children.
///
/// Each shrinking child gives up a share in proportion to its shrink factor times its basis.
/// A child that would go below its `MinContent` length (or its basis, if that is smaller)
/// stops there, and the rest is shared again among the others, as CSS resolves `flex-shrink`.
/// Whatever is left once every shrinking child is at its floor stays as overflow.
fn shrink_bases(
    children: &mut [Child],
    space: Length,
    mut min_content: impl FnMut(&mut WidgetPod<dyn Widget>) -> Length,
) {
    let total: f64 = children
        .iter()
        .map(|child| child.basis_resolved().get())
        .sum();
    let mut overflow = total - space.get();
    if overflow <= 0. {
        return;
    }

    for child in children.iter_mut() {
        if let Child::Widget {
            widget,
            shrink,
            basis_resolved,
            shrink_floor,
            ..
        } = child
        {
            *shrink_floor = (*shrink > 0.).then(|| min_content(widget).min(*basis_resolved));
        }
    }

    loop {
        let weight: f64 = children
            .iter()
            .map(|child| match child {
                Child::Widget {
                    shrink,
                    basis_resolved,
                    shrink_floor: Some(_),
                    ..
                } => *shrink * basis_resolved.get(),
                _ => 0.,
            })
            .sum();
        if weight <= 0. {
            return;
        }

        // Children that would pass their floor stop there; the rest share what remains.
        let mut stopped_any = false;
        for child in children.iter_mut() {
            if let Child::Widget {
                shrink,
                basis_resolved,
                shrink_floor,
                ..
            } = child
                && let Some(floor) = *shrink_floor
            {
                let share = overflow * *shrink * basis_resolved.get() / weight;
                if basis_resolved.get() - share < floor.get() {
                    overflow -= basis_resolved.get() - floor.get();
                    *basis_resolved = floor;
                    *shrink_floor = None;
                    stopped_any = true;
                }
            }
        }
        if stopped_any {
            continue;
        }

        for child in children.iter_mut() {
            if let Child::Widget {
                shrink,
                basis_resolved,
                shrink_floor,
                ..
            } = child
                && shrink_floor.take().is_some()
            {
                let share = overflow * *shrink * basis_resolved.get() / weight;
                *basis_resolved = basis_resolved.saturating_sub(share.px());
            }
        }
        return;
    }
}

/// Calculates `(space_before, space_between)` from the `extra` space given the `child_count`.
fn get_spacing(alignment: MainAxisAlignment, extra: f64, child_count: usize) -> (f64, f64) {
    #![expect(clippy::needless_late_init, reason = "Readability")]
    let space_before;
    let space_between;
    match alignment {
        _ if child_count == 0 => {
            space_before = 0.;
            space_between = 0.;
        }
        MainAxisAlignment::Start => {
            space_before = 0.;
            space_between = 0.;
        }
        MainAxisAlignment::End => {
            space_before = extra;
            space_between = 0.;
        }
        MainAxisAlignment::Center => {
            space_before = extra / 2.;
            space_between = 0.;
        }
        MainAxisAlignment::SpaceBetween => {
            let equal_space = extra / (child_count - 1).max(1) as f64;
            space_before = 0.;
            space_between = equal_space;
        }
        MainAxisAlignment::SpaceEvenly => {
            let equal_space = extra / (child_count + 1) as f64;
            space_before = equal_space;
            space_between = equal_space;
        }
        MainAxisAlignment::SpaceAround => {
            let equal_space = extra / (2 * child_count) as f64;
            space_before = equal_space;
            space_between = equal_space * 2.;
        }
    }
    (space_before, space_between)
}

/// Whether `alignment` aligns a row's children by their baselines.
fn is_baseline(alignment: CrossAxisAlignment) -> bool {
    matches!(
        alignment,
        CrossAxisAlignment::FirstBaseline | CrossAxisAlignment::LastBaseline
    )
}

/// Measures `widget`'s `main` length with `auto` as its fallback, in `cross_space` of cross-axis
/// space.
///
/// A child whose dimensions give it a cross length is measured at that length, as CSS measures a
/// flex item with a definite cross size; any other child is measured at `cross_space`.
fn measure_main(
    compute_length: &mut impl FnMut(
        &mut WidgetPod<dyn Widget>,
        LenDef,
        LayoutSize,
        Axis,
        Option<Length>,
    ) -> Length,
    widget: &mut WidgetPod<dyn Widget>,
    auto: LenDef,
    context_size: LayoutSize,
    main: Axis,
    cross_space: Option<Length>,
) -> Length {
    let cross_length = cross_space.map(|space| {
        compute_length(
            widget,
            LenDef::Fixed(space),
            context_size,
            main.cross(),
            None,
        )
    });
    compute_length(widget, auto, context_size, main, cross_length)
}

// --- MARK: ARRANGE
// Measuring baselines and laying out share these steps, so that what one answers the other does.
impl Flex {
    /// Sizes every child for a content-box of `size` and returns the free main-axis space to
    /// put `(before, between)` widgets.
    ///
    /// Widgets' border-box sizes go into `size_resolved` and spacers' lengths into
    /// `length_resolved`. `compute_length` is the context's [`MeasureCtx::compute_length`] or
    /// [`LayoutCtx::compute_length`].
    fn arrange(
        &mut self,
        size: Size,
        gap_length: f64,
        mut compute_length: impl FnMut(
            &mut WidgetPod<dyn Widget>,
            LenDef,
            LayoutSize,
            Axis,
            Option<Length>,
        ) -> Length,
    ) -> (f64, f64) {
        let gap_count = self.children.len().saturating_sub(1);

        let main = self.direction;
        let cross = main.cross();
        let cross_space = size.get_coord(cross).px();
        let cross_alignment = self.cross_alignment;

        let main_space_for_children = (size.get_coord(main) - gap_count as f64 * gap_length)
            .max(0.)
            .px();
        // Resolve bases.
        for child in &mut self.children {
            match child {
                Child::Widget {
                    widget,
                    flex,
                    basis,
                    basis_resolved,
                    ..
                } => {
                    *basis_resolved = match effective_basis(*basis, *flex) {
                        // Basis is always resolved with a MaxContent fallback
                        FlexBasis::Auto => measure_main(
                            &mut compute_length,
                            widget,
                            LenDef::MaxContent,
                            size.into(),
                            main,
                            Some(cross_space),
                        ),
                        // TODO: When min/max constraints become a real thing,
                        //      then need to account for them here.
                        FlexBasis::Zero => Length::ZERO,
                        FlexBasis::Length(length) => length,
                    };
                }
                Child::Spacer {
                    basis,
                    basis_resolved,
                    ..
                } => *basis_resolved = *basis,
            }
        }

        let main_space = self.main_lengths(main_space_for_children, |widget| {
            measure_main(
                &mut compute_length,
                widget,
                LenDef::MinContent,
                size.into(),
                main,
                Some(cross_space),
            )
        });

        for child in &mut self.children {
            if let Child::Widget {
                widget,
                alignment,
                main_resolved,
                size_resolved,
                ..
            } = child
            {
                let cross_auto = match alignment.unwrap_or(cross_alignment) {
                    // Cross stretch is merely an auto fallback, not an immediate choice.
                    // That means that an explicit child length will override it, matching web.
                    CrossAxisAlignment::Stretch => LenDef::Fixed(cross_space),
                    // Aligned by its baselines, a row's child is as tall as its content, as in
                    // CSS, so its baselines don't depend on the row's height.
                    alignment if main == Axis::Horizontal && is_baseline(alignment) => {
                        LenDef::MaxContent
                    }
                    _ => LenDef::FitContent(cross_space),
                };
                let child_cross_length =
                    compute_length(widget, cross_auto, size.into(), cross, Some(*main_resolved));
                *size_resolved = main.pack_size(main_resolved.get(), child_cross_length.get());
            }
        }

        // We only distribute free space around widgets, not spacers.
        let widget_count = self
            .children
            .iter()
            .filter(|child| child.is_widget())
            .count();
        get_spacing(self.main_alignment, main_space.get(), widget_count)
    }

    /// Shares `space`, the main length left for children once gaps are taken out, among the
    /// children with resolved bases, and returns what remains unused.
    ///
    /// Bases that don't fit shrink first; then each flexible child gets its share of the space the
    /// bases leave. Widgets' lengths go into `main_resolved` and spacers' into `length_resolved`.
    /// `min_content` gives a widget's `MinContent` main length, as far as a shrinking child goes.
    fn main_lengths(
        &mut self,
        space: Length,
        min_content: impl FnMut(&mut WidgetPod<dyn Widget>) -> Length,
    ) -> Length {
        shrink_bases(&mut self.children, space, min_content);
        let mut unused = self.children.iter().fold(space, |space, child| {
            space.saturating_sub(child.basis_resolved())
        });
        let flex_sum: f64 = self
            .children
            .iter()
            .map(|child| match child {
                Child::Widget { flex, .. } | Child::Spacer { flex, .. } => *flex,
            })
            .sum();
        // The amount of space per one flex factor.
        let flex_fraction = if flex_sum > 0. {
            unused.get() / flex_sum
        } else {
            0.
        };
        for child in &mut self.children {
            let (flex, basis, length) = match child {
                Child::Widget {
                    flex,
                    basis_resolved,
                    main_resolved,
                    ..
                } => (*flex, *basis_resolved, main_resolved),
                Child::Spacer {
                    flex,
                    basis_resolved,
                    length_resolved,
                    ..
                } => (*flex, *basis_resolved, length_resolved),
            };
            // Currently we just decide the space distribution in one go.
            // When min/max style constraints get implemented,
            // this distribution will need to evolve into a looped solver.
            *length = basis.saturating_add((flex * flex_fraction).px());
            unused = unused.saturating_sub(length.saturating_sub(basis));
        }
        unused
    }

    /// Places the arranged children in a content-box of `size`, writing `origin_resolved`, and
    /// returns the shared `(ascent, descent)` of a row's first and last baseline groups.
    ///
    /// `baselines` gives a child's border-box-relative `(first, last)` baselines at its size.
    fn place(
        &mut self,
        size: Size,
        gap_length: f64,
        (space_before, space_between): (f64, f64),
        mut baselines: impl FnMut(&mut WidgetPod<dyn Widget>, Size) -> (f64, f64),
    ) -> (Option<f64>, Option<f64>) {
        let main = self.direction;
        let cross = main.cross();
        let cross_space = size.get_coord(cross);

        // Determine the shared cross alignment baselines.
        // As we currently only support the horizontal-tb writing mode, we do it only for rows.
        let mut alignment_ascent: Option<f64> = None;
        let mut alignment_descent: Option<f64> = None;
        if main == Axis::Horizontal {
            for child in &mut self.children {
                if let Child::Widget {
                    widget,
                    alignment,
                    size_resolved,
                    ..
                } = child
                {
                    match alignment.unwrap_or(self.cross_alignment) {
                        CrossAxisAlignment::FirstBaseline => {
                            let (first_baseline, _) = baselines(widget, *size_resolved);
                            alignment_ascent = Some(
                                alignment_ascent
                                    .unwrap_or(first_baseline)
                                    .max(first_baseline),
                            );
                        }
                        CrossAxisAlignment::LastBaseline => {
                            let (_, last_baseline) = baselines(widget, *size_resolved);
                            let descent = size_resolved.get_coord(cross) - last_baseline;
                            alignment_descent =
                                Some(alignment_descent.unwrap_or(descent).max(descent));
                        }
                        _ => (),
                    }
                }
            }
        }

        // Distribute free space and place children
        let mut main_offset = space_before;
        let mut previous_was_widget = false;
        for child in &mut self.children {
            match child {
                Child::Widget {
                    widget,
                    alignment,
                    size_resolved,
                    origin_resolved,
                    ..
                } => {
                    if previous_was_widget {
                        main_offset += space_between;
                    }

                    let child_size = *size_resolved;
                    let alignment = alignment.unwrap_or(self.cross_alignment);
                    let child_origin_cross = match alignment {
                        CrossAxisAlignment::FirstBaseline if main == Axis::Horizontal => {
                            let (first_baseline, _) = baselines(widget, child_size);
                            alignment_ascent.unwrap() - first_baseline
                        }
                        CrossAxisAlignment::LastBaseline if main == Axis::Horizontal => {
                            let (_, last_baseline) = baselines(widget, child_size);
                            let descent = child_size.get_coord(cross) - last_baseline;
                            let end_gap = alignment_descent.unwrap() - descent;
                            let cross_unused = cross_space - child_size.get_coord(cross);
                            cross_unused - end_gap
                        }
                        _ => {
                            let cross_unused = cross_space - child_size.get_coord(cross);
                            alignment.offset(cross_unused)
                        }
                    };

                    *origin_resolved = main.pack_point(main_offset, child_origin_cross);

                    main_offset += child_size.get_coord(main);
                    main_offset += gap_length;
                    previous_was_widget = true;
                }
                Child::Spacer {
                    length_resolved, ..
                } => {
                    main_offset += length_resolved.get();
                    main_offset += gap_length;
                    previous_was_widget = false;
                }
            }
        }

        (alignment_ascent, alignment_descent)
    }

    /// Derives this container's own content-box-relative `(first, last)` baselines from the
    /// `(ascent, descent)` that [`place`](Self::place) returned, or `None` without widgets.
    ///
    /// `derive` gives the baselines a placed child lends this container, as
    /// [`LayoutCtx::derive_baselines`] would set them, from its size and origin.
    fn own_baselines(
        &mut self,
        size: Size,
        (ascent, descent): (Option<f64>, Option<f64>),
        mut derive: impl FnMut(&mut WidgetPod<dyn Widget>, Size, Point) -> (f64, f64),
    ) -> Option<(f64, f64)> {
        let cross_length = size.get_coord(self.direction.cross());
        // The logic here aims to fairly closely match the CSS Flexbox spec.
        match (ascent, descent) {
            // If there is both a first baseline and a last baseline alignment group,
            // then use the corresponding shared alignment baselines as our own.
            (Some(ascent), Some(descent)) => Some((ascent, cross_length - descent)),
            // If there's only a first baseline alignment group, use it for both our baselines.
            (Some(ascent), None) => Some((ascent, ascent)),
            // If there's only a last baseline alignment group, use it for both our baselines.
            (None, Some(descent)) => {
                let baseline = cross_length - descent;
                Some((baseline, baseline))
            }
            // If there are no baseline alignment groups then derive it from specific children.
            // We use the startmost/endmost children. This is easier to implement
            // and provides more stable baselines, however it does mean that
            // the baselines won't necessarily match visual first/last baselines.
            (None, None) => {
                let mut widgets = self.children.iter_mut().filter_map(|child| match child {
                    Child::Widget {
                        widget,
                        size_resolved,
                        origin_resolved,
                        ..
                    } => Some((widget, *size_resolved, *origin_resolved)),
                    Child::Spacer { .. } => None,
                });
                let (widget, size, origin) = widgets.next()?;
                let (first_baseline, mut last_baseline) = derive(widget, size, origin);
                if let Some((widget, size, origin)) = widgets.last() {
                    (_, last_baseline) = derive(widget, size, origin);
                }
                Some((first_baseline, last_baseline))
            }
        }
    }
}

impl UsesProperty<Gap> for Flex {}

// --- MARK: IMPL WIDGET
impl Widget for Flex {
    type Action = NoAction;

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        for child in self.children.iter_mut().filter_map(|x| x.widget_mut()) {
            ctx.register_child(child);
        }
    }

    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        Gap::prop_changed(ctx, property_type);
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        props: &PropertiesRef<'_>,
        // The usual axis input has been named measure_axis here,
        // to make it harder to use it in the wrong context by accident.
        measure_axis: Axis,
        len_req: LenReq,
        // The usual cross_length input has been named perp_length here,
        // to remove the collision with flex cross, which might not match.
        perp_length: Option<Length>,
    ) -> Length {
        let perp = measure_axis.cross();
        let main = self.direction;
        let cross = main.cross();

        let cache = ctx.property_cache();
        let gap = props.get::<Gap>(cache);

        let gap_length = gap.gap.get();
        let gap_count = self.children.len().saturating_sub(1);

        let (main_space, cross_space) = if perp == main {
            (perp_length, None)
        } else {
            (None, perp_length)
        };
        let context_size = LayoutSize::maybe(perp, perp_length);
        let main_length = |ctx: &mut MeasureCtx<'_>, widget: &mut WidgetPod<dyn Widget>, auto| {
            measure_main(
                &mut |widget, auto, context, axis, cross| {
                    ctx.compute_length(widget, auto, context, axis, cross)
                },
                widget,
                auto,
                context_size,
                main,
                cross_space,
            )
        };

        let (len_req, min_result) = match len_req {
            LenReq::MinContent | LenReq::MaxContent => (len_req, Length::ZERO),
            // We always want to use up all offered space but may need even more,
            // so we implement FitContent as space.max(MinContent).
            LenReq::FitContent(space) => (LenReq::MinContent, space),
        };

        // We can skip resolving bases if we don't know the main space when measuring cross.
        // That is because in that code path we don't ever read the resolved basis.
        let skip_resolving_bases = measure_axis == cross && main_space.is_none();

        // Resolve bases
        if !skip_resolving_bases {
            // Basis is always resolved with a MaxContent fallback
            let main_auto = LenDef::MaxContent;

            for child in &mut self.children {
                match child {
                    Child::Widget {
                        widget,
                        flex,
                        basis,
                        basis_resolved,
                        ..
                    } => match effective_basis(*basis, *flex) {
                        FlexBasis::Auto => {
                            *basis_resolved = main_length(ctx, widget, main_auto);
                        }
                        FlexBasis::Zero => {
                            // TODO: When min/max constraints become a real thing,
                            //      then need to account for them here.
                            *basis_resolved = Length::ZERO;
                        }
                        FlexBasis::Length(length) => {
                            *basis_resolved = length;
                        }
                    },
                    Child::Spacer {
                        basis,
                        basis_resolved,
                        ..
                    } => {
                        *basis_resolved = *basis;
                    }
                }
            }
        }

        let mut length = Length::ZERO;
        if measure_axis == main {
            // Calculate the main axis length

            // A shrinking child can go down to its MinContent length,
            // so that is what it contributes to the container's MinContent length.
            if len_req == LenReq::MinContent {
                for child in &mut self.children {
                    if let Child::Widget {
                        widget,
                        shrink,
                        basis_resolved,
                        ..
                    } = child
                        && *shrink > 0.
                    {
                        let min_content = main_length(ctx, widget, LenDef::MinContent);
                        *basis_resolved = min_content.min(*basis_resolved);
                    }
                }
            }

            // Find the largest desired flex fraction
            let mut flex_fraction: f64 = 0.;
            let main_auto = len_req.into();

            for child in &mut self.children {
                let desired_flex_fraction = match child {
                    Child::Widget {
                        widget,
                        flex,
                        basis,
                        ..
                    } => {
                        if *flex > 0. {
                            match effective_basis(*basis, *flex) {
                                FlexBasis::Auto => {
                                    // Auto basis is always MaxContent, so this child doesn't want
                                    // any extra flex space regardless if the request is Min or Max.
                                    0.
                                }
                                FlexBasis::Zero => {
                                    let child_length = main_length(ctx, widget, main_auto);
                                    // Flexible children with a zero basis want to reach
                                    // their target length purely with flex space.
                                    child_length.get() / *flex
                                }
                                FlexBasis::Length(length) => {
                                    let child_length = main_length(ctx, widget, main_auto);
                                    // Flexible children with a length basis want flex space
                                    // only for the part of their target the basis leaves out.
                                    child_length.saturating_sub(length).get() / *flex
                                }
                            }
                        } else {
                            // Inflexible children remain at their basis size,
                            // and don't want any extra flex space.
                            0.
                        }
                    }
                    Child::Spacer { .. } => {
                        // Spacer basis fully covers its preferred size,
                        // so spacers don't want any extra flex space.
                        0.
                    }
                };
                flex_fraction = flex_fraction.max(desired_flex_fraction);
            }

            // Calculate the total space needed for all children
            let total_space_needed = self
                .children
                .iter()
                .map(|child| match child {
                    Child::Widget {
                        flex,
                        basis_resolved,
                        ..
                    }
                    | Child::Spacer {
                        flex,
                        basis_resolved,
                        ..
                    } => basis_resolved.get() + *flex * flex_fraction,
                })
                .sum::<f64>();
            length = length.saturating_add(total_space_needed.px());

            // Add all the gap lengths
            let gap_lengths = gap_count as f64 * gap_length;
            length = length.saturating_add(gap_lengths.px());
        } else {
            // Calculate the cross axis length

            // If we know the main axis space then we can distribute it to children.
            // This is important, because some widgets need it for accurate measurement.
            // For example text uses it to set max advance.
            // Layout shares main space the same way, so a child is measured at its length there.
            let main_known = main_space.is_some();
            if let Some(main_space) = main_space {
                let gap_lengths = (gap_count as f64 * gap_length).px();
                self.main_lengths(main_space.saturating_sub(gap_lengths), |widget| {
                    main_length(ctx, widget, LenDef::MinContent)
                });
            }

            // Children aligned by their baselines extend the row by how far they reach once
            // aligned: the deepest first baseline plus the deepest extent below one, and the
            // deepest extent below a last baseline plus the deepest last baseline above it.
            let (mut first_ascent, mut first_descent) = (0_f64, 0_f64);
            let (mut last_ascent, mut last_descent) = (0_f64, 0_f64);

            // Calculate the total space needed for all children
            for child in &mut self.children {
                match child {
                    Child::Widget {
                        widget,
                        alignment,
                        main_resolved,
                        ..
                    } => {
                        let child_main_length = main_known.then_some(*main_resolved);
                        let alignment = alignment.unwrap_or(self.cross_alignment);
                        if main == Axis::Horizontal && is_baseline(alignment) {
                            // As `arrange` sizes it, at the height of its content. Without the
                            // row's width its length in layout is unknown, so it is measured at
                            // the width it would take alone.
                            let child_main_length = child_main_length.unwrap_or_else(|| {
                                ctx.compute_length(
                                    widget,
                                    LenDef::MaxContent,
                                    context_size,
                                    main,
                                    None,
                                )
                            });
                            let child_cross_length = ctx.compute_length(
                                widget,
                                LenDef::MaxContent,
                                context_size,
                                cross,
                                Some(child_main_length),
                            );
                            let child_size =
                                main.pack_size(child_main_length.get(), child_cross_length.get());
                            let (first, last) = ctx.compute_baselines(widget, child_size);
                            if alignment == CrossAxisAlignment::FirstBaseline {
                                first_ascent = first_ascent.max(first);
                                first_descent = first_descent.max(child_cross_length.get() - first);
                            } else {
                                last_ascent = last_ascent.max(last);
                                last_descent = last_descent.max(child_cross_length.get() - last);
                            }
                            length = length.max(child_cross_length);
                            continue;
                        }
                        let cross_auto = len_req.into();

                        let child_cross_length = ctx.compute_length(
                            widget,
                            cross_auto,
                            context_size,
                            cross,
                            child_main_length,
                        );

                        length = length.max(child_cross_length);
                    }
                    // Spacers don't contribute to cross length
                    Child::Spacer { .. } => (),
                }
            }
            length = length
                .max((first_ascent + first_descent).px())
                .max((last_ascent + last_descent).px());

            // Gaps don't contribute to the cross axis
        }

        min_result.max(length)
    }

    fn measure_baselines(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        props: &PropertiesRef<'_>,
        size: Size,
    ) -> Option<(f64, f64)> {
        let cache = ctx.property_cache();
        let gap_length = props.get::<Gap>(cache).gap.get();

        let spacing = self.arrange(size, gap_length, |widget, auto, context, axis, cross| {
            ctx.compute_length(widget, auto, context, axis, cross)
        });
        let shared = self.place(size, gap_length, spacing, |widget, size| {
            ctx.compute_baselines(widget, size)
        });
        self.own_baselines(size, shared, |widget, size, origin| {
            ctx.derived_baselines(widget, size, origin)
        })
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, props: &PropertiesRef<'_>, size: Size) {
        let cache = ctx.property_cache();
        let gap_length = props.get::<Gap>(cache).gap.get();

        let spacing = self.arrange(size, gap_length, |widget, auto, context, axis, cross| {
            ctx.compute_length(widget, auto, context, axis, cross)
        });
        for child in &mut self.children {
            if let Child::Widget {
                widget,
                size_resolved,
                ..
            } = child
            {
                ctx.run_layout(widget, *size_resolved);
            }
        }
        let shared = self.place(size, gap_length, spacing, |widget, _| {
            ctx.child_layout_baselines(widget)
        });
        for child in &mut self.children {
            if let Child::Widget {
                widget,
                origin_resolved,
                ..
            } = child
            {
                ctx.place_child(widget, *origin_resolved);
            }
        }
        let baselines = self.own_baselines(size, shared, |widget, _, _| {
            let (first, last) = ctx.child_aligned_baselines(widget);
            let top = ctx.child_origin(widget).y;
            (top + first, top + last)
        });
        match baselines {
            Some((first, last)) => ctx.set_baselines(first, last),
            // No child widgets, so fall back to default baselines.
            None => ctx.clear_baselines(),
        }
    }

    fn paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        _painter: &mut Painter<'_>,
    ) {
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
        self.children
            .iter()
            .filter_map(|child| child.widget())
            .map(|widget_pod| widget_pod.id())
            .collect()
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("Flex", id = id.trace())
    }
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::WidgetTag;
    use crate::kurbo::{Cap, Line, Rect, Stroke};
    use crate::layout::AsUnit;
    use crate::palette;
    use crate::properties::{BorderColor, BorderWidth, Dimensions, LineBreaking, Padding};
    use crate::testing::{ModularWidget, TestHarness, assert_debug_panics, assert_render_snapshot};
    use crate::theme::{ACCENT_COLOR, test_property_set};
    use crate::widgets::{Label, SizedBox};

    #[test]
    fn a_row_read_as_one_list_item() {
        use crate::properties::{AccessibleHidden, AccessibleLabel, AccessibleRole};

        let hidden = |text| {
            Label::new(text)
                .prepare()
                .with_props(AccessibleHidden::new(true))
        };
        let widget = Flex::row()
            .with_fixed(hidden("2.00s"))
            .with_fixed(hidden("the stage"))
            .prepare()
            .with_props((
                AccessibleRole::new(Role::ListItem),
                AccessibleLabel::new("2.00s, the stage"),
            ));
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 40));
        let row_tag = harness.root_tag();
        let _ = harness.render();
        let row = harness.access_node(row_tag).unwrap();
        assert_eq!(row.role(), Role::ListItem);
        assert_eq!(row.label().as_deref(), Some("2.00s, the stage"));
        assert!(row.children().all(|child| child.is_hidden()));

        harness.edit_root_widget(|mut row| {
            row.insert_prop(AccessibleLabel::new("3.00s, the stage"));
            row.remove_prop::<AccessibleRole>();
            let mut first = Flex::get_mut(&mut row, 0);
            first.remove_prop::<AccessibleHidden>();
        });
        let _ = harness.render();
        let row = harness.access_node(row_tag).unwrap();
        assert_eq!(row.role(), Role::GenericContainer);
        assert_eq!(row.label().as_deref(), Some("3.00s, the stage"));
        assert_eq!(row.children().filter(|child| child.is_hidden()).count(), 1);
    }

    #[test]
    fn test_main_axis_alignment_spacing() {
        let apply_align = |align, extra, child_count| {
            let (space_before, space_between) = get_spacing(align, extra, child_count);
            let space_after =
                extra - space_before - space_between * child_count.saturating_sub(1) as f64;
            (space_before, space_between, space_after)
        };

        // Formatting note: in the comments below:
        // `[-]` represents a child.
        // a number represents a non-zero amount of space.

        let align = MainAxisAlignment::Start;
        let (before, _, after) = apply_align(align, 10., 1);
        // Spacing: [-] 10
        assert_eq!(before, 0.);
        assert_eq!(after, 10.);

        let (before, between, after) = apply_align(align, 10., 2);
        // Spacing: [-][-] 10
        assert_eq!(before, 0.);
        assert_eq!(between, 0.);
        assert_eq!(after, 10.);

        let align = MainAxisAlignment::End;
        let (before, _, after) = apply_align(align, 10., 1);
        // Spacing: 10 [-]
        assert_eq!(before, 10.);
        assert_eq!(after, 0.);

        let (before, between, after) = apply_align(align, 10., 2);
        // Spacing: 10 [-][-]
        assert_eq!(before, 10.);
        assert_eq!(between, 0.);
        assert_eq!(after, 0.);

        let align = MainAxisAlignment::Center;
        let (before, _, after) = apply_align(align, 10., 1);
        // Spacing: 5 [-] 5
        assert_eq!(before, 5.);
        assert_eq!(after, 5.);

        let (before, between, after) = apply_align(align, 10., 3);
        // Spacing: 5 [-][-][-] 5
        assert_eq!(before, 5.);
        assert_eq!(between, 0.);
        assert_eq!(after, 5.);

        let (before, between, after) = apply_align(align, 5., 2);
        // Spacing: 2.5 [-][-] 2.5
        assert_eq!(before, 2.5);
        assert_eq!(between, 0.);
        assert_eq!(after, 2.5);

        let align = MainAxisAlignment::SpaceBetween;
        let (before, _, after) = apply_align(align, 10., 1);
        // Spacing: [-] 10
        assert_eq!(before, 0.);
        assert_eq!(after, 10.);

        let (before, between, after) = apply_align(align, 10., 2);
        // Spacing: [-] 10 [-]
        assert_eq!(before, 0.);
        assert_eq!(between, 10.);
        assert_eq!(after, 0.);

        let (before, between, after) = apply_align(align, 30., 5);
        // Spacing: [-] 7.5 [-] 7.5 [-] 7.5 [-] 7.5 [-]
        assert_eq!(before, 0.);
        assert_eq!(between, 7.5);
        assert_eq!(after, 0.);

        let align = MainAxisAlignment::SpaceEvenly;
        let (before, _, after) = apply_align(align, 10., 1);
        // Spacing: 5 [-] 5
        assert_eq!(before, 5.);
        assert_eq!(after, 5.);

        let (before, between, after) = apply_align(align, 10., 3);
        // Spacing: 2.5 [-] 2.5 [-] 2.5 [-] 2.5
        assert_eq!(before, 2.5);
        assert_eq!(between, 2.5);
        assert_eq!(after, 2.5);

        let align = MainAxisAlignment::SpaceAround;
        let (before, _, after) = apply_align(align, 10., 1);
        // Spacing: 5 [-] 5
        assert_eq!(before, 5.);
        assert_eq!(after, 5.);

        let (before, between, after) = apply_align(align, 10., 2);
        // Spacing: 2.5 [-] 5 [-] 2.5
        assert_eq!(before, 2.5);
        assert_eq!(between, 5.);
        assert_eq!(after, 2.5);

        let (before, between, after) = apply_align(align, 35., 5);
        // Spacing: 3.5 [-] 7 [-] 7 [-] 7 [-] 7 [-] 3.5
        assert_eq!(before, 3.5);
        assert_eq!(between, 7.);
        assert_eq!(after, 3.5);
    }

    #[test]
    fn invalid_flex_params() {
        assert_debug_panics!(
            FlexParams::new(f64::NAN, None, None),
            "flex factor must be finite. Received: NaN"
        );
        assert_debug_panics!(
            FlexParams::new(f64::INFINITY, None, None),
            "flex factor must be finite. Received: inf"
        );
        assert_debug_panics!(
            FlexParams::new(-0.5, None, None),
            "flex factor must be non-negative. Received: -0.5"
        );
        assert_debug_panics!(
            FlexParams::new(-1.0, None, None),
            "flex factor must be non-negative. Received: -1"
        );
    }

    #[test]
    fn flex_row_fixed_size_only() {
        let widget = NewWidget::new(
            Flex::row()
                .with_fixed(Label::new("hello").prepare())
                .with_fixed(Label::new("world").prepare())
                .with_fixed(Label::new("foo").prepare())
                .with_fixed(Label::new("bar").prepare()),
        )
        .with_props((BorderWidth::all(2.px()), BorderColor::new(ACCENT_COLOR)));

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 150));

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::Start);
        });
        assert_render_snapshot!(harness, "flex_row_fixed_children_start");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::Center);
        });
        assert_render_snapshot!(harness, "flex_row_fixed_children_center");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::End);
        });
        assert_render_snapshot!(harness, "flex_row_fixed_children_end");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::SpaceBetween);
        });
        assert_render_snapshot!(harness, "flex_row_fixed_children_spaceBetween");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::SpaceEvenly);
        });
        assert_render_snapshot!(harness, "flex_row_fixed_children_spaceEvenly");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::SpaceAround);
        });
        assert_render_snapshot!(harness, "flex_row_fixed_children_spaceAround");
    }

    #[test]
    fn equal_children_snap_shared_edges() {
        let child_1 = WidgetTag::unique();
        let child_2 = WidgetTag::unique();
        let child_3 = WidgetTag::unique();

        let widget = Flex::row()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with(SizedBox::empty().prepare().with_tag(child_1), 1.0)
            .with(SizedBox::empty().prepare().with_tag(child_2), 1.0)
            .with(SizedBox::empty().prepare().with_tag(child_3), 1.0)
            .prepare()
            .with_props(Gap::new(0.px()));

        let harness = TestHarness::create_with_size(test_property_set(), widget, (100, 10));

        let rect = |tag: WidgetTag<SizedBox>| {
            let widget = harness.get_widget(tag);
            let ctx = widget.ctx();
            ctx.window_transform().transform_rect_bbox(ctx.border_box())
        };
        let rect_1 = rect(child_1);
        let rect_2 = rect(child_2);
        let rect_3 = rect(child_3);

        assert_eq!(rect_1, Rect::new(0., 0., 33., 10.));
        assert_eq!(rect_2, Rect::new(33., 0., 67., 10.));
        assert_eq!(rect_3, Rect::new(67., 0., 100., 10.));
        assert_eq!(rect_1.x1, rect_2.x0);
        assert_eq!(rect_2.x1, rect_3.x0);
    }

    #[test]
    fn length_basis_keeps_a_flexible_child_at_its_minimum() {
        // The basis is taken first, and the free space is shared by flex factor.
        for (width, expected_shared, expected_floored) in [(100, 2., 98.), (300, 102., 198.)] {
            let shared = WidgetTag::unique();
            let floored = WidgetTag::unique();
            let widget = Flex::row()
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .with(SizedBox::empty().prepare().with_tag(shared), 1.0)
                .with(
                    SizedBox::empty().prepare().with_tag(floored),
                    FlexParams::new(1.0, FlexBasis::Length(96.px()), None),
                )
                .prepare()
                .with_props(Gap::new(0.px()));

            let harness = TestHarness::create_with_size(test_property_set(), widget, (width, 10));
            let width_of =
                |tag: WidgetTag<SizedBox>| harness.get_widget(tag).ctx().border_box().width();

            assert_eq!(width_of(shared), expected_shared);
            assert_eq!(width_of(floored), expected_floored);
        }
    }

    const LONG_NAME: &str = "Bartholomew Fitzgerald-Okonkwo the Younger of Easthaven";

    /// A row of a long label beside a 40 px box, `width` wide, with the label's params.
    fn label_beside_box(
        width: u32,
        label_params: FlexParams,
    ) -> (TestHarness<Flex>, WidgetTag<Label>, WidgetTag<SizedBox>) {
        let label = WidgetTag::unique();
        let chevron = WidgetTag::unique();
        let widget = Flex::row()
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .with(
                Label::new(LONG_NAME)
                    .prepare()
                    .with_tag(label)
                    .with_props(LineBreaking::WordWrap),
                label_params,
            )
            .with_fixed(
                SizedBox::empty()
                    .prepare()
                    .with_tag(chevron)
                    .with_props(Dimensions::fixed(40.px(), 10.px())),
            )
            .prepare()
            .with_props(Gap::new(0.px()));
        let harness = TestHarness::create_with_size(test_property_set(), widget, (width, 200));
        (harness, label, chevron)
    }

    fn origin_x<W: Widget>(harness: &TestHarness<Flex>, tag: WidgetTag<W>) -> f64 {
        harness
            .get_widget(tag)
            .ctx()
            .window_transform()
            .translation()
            .x
    }

    #[test]
    fn a_shrinking_child_wraps_in_what_its_neighbour_leaves() {
        let shrinking = FlexParams::new(0., None, None).with_shrink(1.);
        let (harness, label, chevron) = label_beside_box(200, shrinking);
        let shrunk = harness.get_widget(label).ctx().border_box();
        assert_eq!(shrunk.width(), 160.);
        assert_eq!(origin_x(&harness, chevron), 160.);

        let (natural, natural_label, _) = label_beside_box(1000, shrinking);
        let one_line = natural.get_widget(natural_label).ctx().border_box();
        assert!(
            one_line.width() > 160.,
            "the name fits on one line when there's room"
        );
        assert!(
            shrunk.height() > one_line.height(),
            "the shrunk name wraps onto more lines: {} against {}",
            shrunk.height(),
            one_line.height()
        );
    }

    #[test]
    fn a_child_without_a_shrink_factor_keeps_its_basis() {
        let (harness, label, chevron) = label_beside_box(200, FlexParams::new(0., None, None));
        let width = harness.get_widget(label).ctx().border_box().width();
        assert!(width > 160., "{width}");
        assert_eq!(origin_x(&harness, chevron), width);
    }

    #[test]
    fn a_shrinking_child_stops_at_its_min_content_length() {
        let shrinking = FlexParams::new(0., None, None).with_shrink(1.);
        let label = WidgetTag::unique();
        let word = "Unbreakable";
        let row = || {
            Flex::row()
                .with(
                    Label::new(word)
                        .prepare()
                        .with_tag(label)
                        .with_props(LineBreaking::WordWrap),
                    shrinking,
                )
                .with_fixed(
                    SizedBox::empty()
                        .prepare()
                        .with_props(Dimensions::fixed(40.px(), 10.px())),
                )
                .prepare()
                .with_props(Gap::new(0.px()))
        };
        let roomy = TestHarness::create_with_size(test_property_set(), row(), (1000, 50));
        let word_width = roomy.get_widget(label).ctx().border_box().width();
        let cramped = TestHarness::create_with_size(test_property_set(), row(), (50, 50));
        assert_eq!(
            cramped.get_widget(label).ctx().border_box().width(),
            word_width
        );
    }

    #[test]
    fn overflow_is_shared_by_shrink_factor_times_basis() {
        // 150 px of bases in 120 px: the 30 px overflow is taken 2:1 from 100 and 50.
        let wide = WidgetTag::unique();
        let narrow = WidgetTag::unique();
        let shrinking =
            |basis: f64| FlexParams::new(0., FlexBasis::Length(basis.px()), None).with_shrink(1.);
        let widget = Flex::row()
            .with(SizedBox::empty().prepare().with_tag(wide), shrinking(100.))
            .with(SizedBox::empty().prepare().with_tag(narrow), shrinking(50.))
            .prepare()
            .with_props(Gap::new(0.px()));
        let harness = TestHarness::create_with_size(test_property_set(), widget, (120, 10));
        let width_of =
            |tag: WidgetTag<SizedBox>| harness.get_widget(tag).ctx().border_box().width();
        assert_eq!(width_of(wide), 80.);
        assert_eq!(width_of(narrow), 40.);
    }

    #[test]
    fn a_row_with_a_shrunk_child_is_measured_at_its_wrapped_height() {
        let label = WidgetTag::unique();
        let below = WidgetTag::unique();
        let shrinking = FlexParams::new(0., None, None).with_shrink(1.);
        let row = Flex::row()
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .with(
                Label::new(LONG_NAME)
                    .prepare()
                    .with_tag(label)
                    .with_props(LineBreaking::WordWrap),
                shrinking,
            )
            .with_fixed(
                SizedBox::empty()
                    .prepare()
                    .with_props(Dimensions::fixed(40.px(), 10.px())),
            )
            .prepare()
            .with_props(Gap::new(0.px()));
        let widget = Flex::column()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_fixed(row)
            .with_fixed(
                SizedBox::empty()
                    .prepare()
                    .with_tag(below)
                    .with_props(Dimensions::height(10.px())),
            )
            .prepare()
            .with_props(Gap::new(0.px()));
        let harness = TestHarness::create_with_size(test_property_set(), widget, (200, 400));
        let label_height = harness.get_widget(label).ctx().border_box().height();
        let below_y = harness
            .get_widget(below)
            .ctx()
            .window_transform()
            .translation()
            .y;
        assert!(
            below_y >= label_height,
            "the row is as tall as the wrapped name: {below_y} against {label_height}"
        );
    }

    #[test]
    fn main_axis_spacing_snaps_shared_edges() {
        let child_1 = WidgetTag::unique();
        let child_2 = WidgetTag::unique();
        let child_3 = WidgetTag::unique();

        let child = |tag| {
            SizedBox::empty()
                .size(10.px(), 10.px())
                .prepare()
                .with_tag(tag)
        };
        let widget = Flex::row()
            .main_axis_alignment(MainAxisAlignment::SpaceEvenly)
            .with_fixed(child(child_1))
            .with_fixed(child(child_2))
            .with_fixed(child(child_3))
            .prepare()
            .with_props(Gap::new(0.px()));

        let harness = TestHarness::create_with_size(test_property_set(), widget, (101, 10));

        let rect = |tag: WidgetTag<SizedBox>| {
            let widget = harness.get_widget(tag);
            let ctx = widget.ctx();
            ctx.window_transform().transform_rect_bbox(ctx.border_box())
        };

        assert_eq!(rect(child_1), Rect::new(18., 0., 28., 10.));
        assert_eq!(rect(child_2), Rect::new(46., 0., 56., 10.));
        assert_eq!(rect(child_3), Rect::new(73., 0., 83., 10.));
    }

    #[test]
    fn center_cross_alignment_snap() {
        let child_tag = WidgetTag::unique();

        let widget = Flex::row()
            .cross_axis_alignment(CrossAxisAlignment::Center)
            .with_fixed(
                SizedBox::empty()
                    .size(10.px(), 5.4.px())
                    .prepare()
                    .with_tag(child_tag),
            )
            .prepare();

        let harness = TestHarness::create_with_size(test_property_set(), widget, (20, 10));
        let child = harness.get_widget(child_tag);
        let ctx = child.ctx();
        let rect = ctx.window_transform().transform_rect_bbox(ctx.border_box());

        assert_eq!(rect, Rect::new(0., 2., 10., 8.));
    }

    // TODO - Reduce copy-pasting?
    #[test]
    fn flex_row_cross_axis_snapshots() {
        let widget = NewWidget::new(
            Flex::row()
                .with_fixed(Label::new("hello").prepare())
                .with(Label::new("world").prepare(), 1.0)
                .with_fixed(Label::new("foo").prepare())
                .with(
                    Label::new("bar").prepare(),
                    FlexParams::new(2.0, None, CrossAxisAlignment::Start),
                ),
        )
        .with_props((BorderWidth::all(2.px()), BorderColor::new(ACCENT_COLOR)));

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 150));

        harness.edit_root_widget(|mut flex| {
            Flex::set_cross_axis_alignment(&mut flex, CrossAxisAlignment::Start);
        });
        assert_render_snapshot!(harness, "flex_row_cross_axis_start");

        harness.edit_root_widget(|mut flex| {
            Flex::set_cross_axis_alignment(&mut flex, CrossAxisAlignment::Center);
        });
        assert_render_snapshot!(harness, "flex_row_cross_axis_center");

        harness.edit_root_widget(|mut flex| {
            Flex::set_cross_axis_alignment(&mut flex, CrossAxisAlignment::End);
        });
        assert_render_snapshot!(harness, "flex_row_cross_axis_end");

        harness.edit_root_widget(|mut flex| {
            Flex::set_cross_axis_alignment(&mut flex, CrossAxisAlignment::FirstBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_cross_axis_first_baseline");

        harness.edit_root_widget(|mut flex| {
            Flex::set_cross_axis_alignment(&mut flex, CrossAxisAlignment::LastBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_cross_axis_last_baseline");

        // TODO: Stretch with text doesn't make sense, it's not visible,
        //       unless we paint borders or background for the Label widget.
        harness.edit_root_widget(|mut flex| {
            Flex::set_cross_axis_alignment(&mut flex, CrossAxisAlignment::Stretch);
        });
        assert_render_snapshot!(harness, "flex_row_cross_axis_stretch");
    }

    #[test]
    fn flex_row_main_axis_snapshots() {
        // ALl children need to be fixed, otherwise a flexible child will use up all the space.
        let widget = NewWidget::new(
            Flex::row()
                .with_fixed(Label::new("hello").prepare())
                .with_fixed(Label::new("world").prepare())
                .with_fixed(Label::new("foo").prepare())
                .with(Label::new("bar").prepare(), CrossAxisAlignment::Start),
        )
        .with_props((BorderWidth::all(2.px()), BorderColor::new(ACCENT_COLOR)));

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 150));

        // MAIN AXIS ALIGNMENT

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::Start);
        });
        assert_render_snapshot!(harness, "flex_row_main_axis_start");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::Center);
        });
        assert_render_snapshot!(harness, "flex_row_main_axis_center");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::End);
        });
        assert_render_snapshot!(harness, "flex_row_main_axis_end");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::SpaceBetween);
        });
        assert_render_snapshot!(harness, "flex_row_main_axis_spaceBetween");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::SpaceEvenly);
        });
        assert_render_snapshot!(harness, "flex_row_main_axis_spaceEvenly");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::SpaceAround);
        });
        assert_render_snapshot!(harness, "flex_row_main_axis_spaceAround");
    }

    #[test]
    fn flex_col_cross_axis_snapshots() {
        let widget = NewWidget::new(
            Flex::column()
                .with_fixed(Label::new("hello").prepare())
                .with(Label::new("world").prepare(), 1.0)
                .with_fixed(Label::new("foo").prepare())
                .with(
                    Label::new("bar").prepare(),
                    FlexParams::new(2.0, None, CrossAxisAlignment::Start),
                ),
        )
        .with_props((BorderWidth::all(2.px()), BorderColor::new(ACCENT_COLOR)));

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 150));

        harness.edit_root_widget(|mut flex| {
            Flex::set_cross_axis_alignment(&mut flex, CrossAxisAlignment::Start);
        });
        assert_render_snapshot!(harness, "flex_col_cross_axis_start");

        harness.edit_root_widget(|mut flex| {
            Flex::set_cross_axis_alignment(&mut flex, CrossAxisAlignment::Center);
        });
        assert_render_snapshot!(harness, "flex_col_cross_axis_center");

        harness.edit_root_widget(|mut flex| {
            Flex::set_cross_axis_alignment(&mut flex, CrossAxisAlignment::End);
        });
        assert_render_snapshot!(harness, "flex_col_cross_axis_end");

        harness.edit_root_widget(|mut flex| {
            Flex::set_cross_axis_alignment(&mut flex, CrossAxisAlignment::FirstBaseline);
        });
        assert_render_snapshot!(harness, "flex_col_cross_axis_first_baseline");

        harness.edit_root_widget(|mut flex| {
            Flex::set_cross_axis_alignment(&mut flex, CrossAxisAlignment::LastBaseline);
        });
        assert_render_snapshot!(harness, "flex_col_cross_axis_last_baseline");

        // TODO: Stretch with text doesn't make sense, it's not visible,
        //       unless we paint borders or background for the Label widget.
        harness.edit_root_widget(|mut flex| {
            Flex::set_cross_axis_alignment(&mut flex, CrossAxisAlignment::Stretch);
        });
        assert_render_snapshot!(harness, "flex_col_cross_axis_stretch");
    }

    #[test]
    fn flex_col_main_axis_snapshots() {
        // ALl children need to be fixed, otherwise a flexible child will use up all the space.
        let widget = NewWidget::new(
            Flex::column()
                .with_fixed(Label::new("hello").prepare())
                .with_fixed(Label::new("world").prepare())
                .with_fixed(Label::new("foo").prepare())
                .with(Label::new("bar").prepare(), CrossAxisAlignment::Start),
        )
        .with_props((BorderWidth::all(2.px()), BorderColor::new(ACCENT_COLOR)));

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 150));

        // MAIN AXIS ALIGNMENT

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::Start);
        });
        assert_render_snapshot!(harness, "flex_col_main_axis_start");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::Center);
        });
        assert_render_snapshot!(harness, "flex_col_main_axis_center");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::End);
        });
        assert_render_snapshot!(harness, "flex_col_main_axis_end");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::SpaceBetween);
        });
        assert_render_snapshot!(harness, "flex_col_main_axis_spaceBetween");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::SpaceEvenly);
        });
        assert_render_snapshot!(harness, "flex_col_main_axis_spaceEvenly");

        harness.edit_root_widget(|mut flex| {
            Flex::set_main_axis_alignment(&mut flex, MainAxisAlignment::SpaceAround);
        });
        assert_render_snapshot!(harness, "flex_col_main_axis_spaceAround");
    }

    #[test]
    fn flex_row_baselines() {
        let props = |top, bottom| {
            (
                Padding {
                    top,
                    bottom,
                    left: Length::ZERO,
                    right: Length::ZERO,
                },
                BorderWidth::all(1.px()),
                BorderColor::new(palette::css::CYAN),
            )
        };

        let flex_tag = WidgetTag::unique();

        let flex = NewWidget::new(
            Flex::row()
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .with_fixed(
                    Label::new("Left")
                        .prepare()
                        .with_props(props(0.px(), 0.px())),
                )
                .with_fixed(
                    Label::new("A\nB")
                        .prepare()
                        .with_props(props(30.px(), 10.px())),
                )
                .with_fixed(
                    Label::new("C\nD\nE")
                        .prepare()
                        .with_props(props(20.px(), 115.px())),
                )
                .with_fixed(
                    Label::new("F\nG\nH\nI")
                        .prepare()
                        .with_props(props(20.px(), 20.px())),
                )
                .with_fixed(
                    Label::new("J\nK\nL\nM\nN")
                        .prepare()
                        .with_props(props(0.px(), 30.px())),
                )
                .with_fixed(
                    Label::new("Right\nToo")
                        .prepare()
                        .with_props(props(50.px(), 50.px())),
                ),
        )
        .with_tag(flex_tag)
        .with_props((BorderWidth::all(2.px()), BorderColor::new(ACCENT_COLOR)));

        let root = Flex::row()
            .cross_axis_alignment(CrossAxisAlignment::FirstBaseline)
            .with_fixed(
                Label::new("Out")
                    .prepare()
                    .with_props(props(10.px(), 10.px())),
            )
            .with(flex, 1.0)
            .prepare()
            .with_props((Gap::new(0.px()), Padding::all(20.px())));

        let mut harness = TestHarness::create_with_size(test_property_set(), root, (240, 240));
        assert_render_snapshot!(harness, "flex_row_baselines_four_center_and_first");

        harness.edit_root_widget(|mut root| {
            Flex::set_cross_axis_alignment(&mut root, CrossAxisAlignment::LastBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_baselines_four_center_and_last");

        harness.edit_widget(flex_tag, |mut flex| {
            Flex::set_params(&mut flex, 1, CrossAxisAlignment::FirstBaseline);
            Flex::set_params(&mut flex, 2, CrossAxisAlignment::FirstBaseline);
            Flex::set_params(&mut flex, 3, CrossAxisAlignment::FirstBaseline);
            Flex::set_params(&mut flex, 4, CrossAxisAlignment::FirstBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_baselines_four_first_and_last");

        harness.edit_root_widget(|mut root| {
            Flex::set_cross_axis_alignment(&mut root, CrossAxisAlignment::FirstBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_baselines_four_first_and_first");

        harness.edit_widget(flex_tag, |mut flex| {
            Flex::set_params(&mut flex, 4, CrossAxisAlignment::LastBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_baselines_three_first_one_last_and_first");

        harness.edit_root_widget(|mut root| {
            Flex::set_cross_axis_alignment(&mut root, CrossAxisAlignment::LastBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_baselines_three_first_one_last_and_last");

        harness.edit_widget(flex_tag, |mut flex| {
            Flex::set_params(&mut flex, 3, CrossAxisAlignment::LastBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_baselines_two_first_two_last_and_last");

        harness.edit_root_widget(|mut root| {
            Flex::set_cross_axis_alignment(&mut root, CrossAxisAlignment::FirstBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_baselines_two_first_two_last_and_first");

        harness.edit_widget(flex_tag, |mut flex| {
            Flex::set_params(&mut flex, 2, CrossAxisAlignment::LastBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_baselines_one_first_three_last_and_first");

        harness.edit_root_widget(|mut root| {
            Flex::set_cross_axis_alignment(&mut root, CrossAxisAlignment::LastBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_baselines_one_first_three_last_and_last");

        harness.edit_widget(flex_tag, |mut flex| {
            Flex::set_params(&mut flex, 1, CrossAxisAlignment::LastBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_baselines_four_last_and_last");

        harness.edit_root_widget(|mut root| {
            Flex::set_cross_axis_alignment(&mut root, CrossAxisAlignment::FirstBaseline);
        });
        assert_render_snapshot!(harness, "flex_row_baselines_four_last_and_first");
    }

    // The green baseline should be a 1px straight line in both first and last baseline cases.
    // Currently that is not the case and so pixel snapping in relation to baselines needs work.
    #[test]
    fn flex_row_baseline_pixel_snapping() {
        struct Def {
            ascent: f64,
            descent: f64,
        }

        let child = |ascent: f64, descent: f64| {
            let def = Def { ascent, descent };
            ModularWidget::new(def)
                .measure_fn(|s, _, _, axis, _, _| match axis {
                    Axis::Horizontal => 10.px(),
                    Axis::Vertical => (s.ascent + s.descent).px(),
                })
                .layout_fn(|s, ctx, _, _| {
                    ctx.set_baselines(s.ascent, s.ascent);
                })
                .paint_fn(|s, ctx, _, scene| {
                    let style = Stroke::new(1.).with_caps(Cap::Butt);
                    let line_color = palette::css::LIME_GREEN;
                    let bg_color = palette::css::BLACK;
                    let border_box = ctx.border_box();
                    let line = Line::new(
                        (border_box.x0, s.ascent + 0.5),
                        (border_box.x1, s.ascent + 0.5),
                    );

                    scene.fill(border_box, bg_color).draw();
                    scene.stroke(line, &style, line_color).draw();
                })
                .prepare()
        };

        let mut first = Flex::row().main_axis_alignment(MainAxisAlignment::Center);
        for i in 0..21 {
            first = first.with(
                child(1. + i as f64 * 0.1, 1.),
                CrossAxisAlignment::FirstBaseline,
            );
        }
        for i in 0..21 {
            first = first.with(
                child(2., 1. + i as f64 * 0.1),
                CrossAxisAlignment::FirstBaseline,
            );
        }

        let mut last = Flex::row().main_axis_alignment(MainAxisAlignment::Center);
        for i in 0..21 {
            last = last.with(
                child(1. + i as f64 * 0.1, 1.),
                CrossAxisAlignment::LastBaseline,
            );
        }
        for i in 0..21 {
            last = last.with(
                child(2., 1. + i as f64 * 0.1),
                CrossAxisAlignment::LastBaseline,
            );
        }

        let props = (
            Gap::new(0.px()),
            BorderWidth::all(1.px()),
            BorderColor::new(palette::css::DARK_GRAY),
            Dimensions::height(14.px()),
        );

        let root = Flex::column()
            .main_axis_alignment(MainAxisAlignment::SpaceBetween)
            .with_fixed(first.prepare().with_props(props))
            .with_fixed(last.prepare().with_props(props))
            .prepare()
            .with_props((Gap::new(2.px()), Padding::all(10.px())));

        let mut harness = TestHarness::create_with_size(test_property_set(), root, (450, 50));

        assert_render_snapshot!(harness, "flex_row_baseline_pixel_snapping");
    }

    // A row is as tall as its baseline-aligned children reach once aligned, as in CSS: the
    // deepest first baseline plus the deepest extent below one, and likewise for last baselines.
    #[test]
    fn flex_row_counts_baseline_shifts_in_its_height() {
        let child = |ascent: f64, height: f64| {
            ModularWidget::new((ascent, height))
                .measure_fn(|&mut (_, height), _, _, axis, _, _| match axis {
                    Axis::Horizontal => 10.px(),
                    Axis::Vertical => height.px(),
                })
                .measure_baselines_fn(|&mut (ascent, _), _, _, _| Some((ascent, ascent)))
                .layout_fn(|&mut (ascent, _), ctx, _, _| ctx.set_baselines(ascent, ascent))
                .prepare()
        };
        for alignment in [
            CrossAxisAlignment::FirstBaseline,
            CrossAxisAlignment::LastBaseline,
        ] {
            let (row, deep, tall) = (
                WidgetTag::unique(),
                WidgetTag::unique(),
                WidgetTag::unique(),
            );
            // A short child with a deep baseline beside a tall one with a shallow baseline.
            let root = Flex::column()
                .with_fixed(
                    Flex::row()
                        .cross_axis_alignment(alignment)
                        .with_fixed(child(30., 32.).with_tag(deep))
                        .with_fixed(child(6., 60.).with_tag(tall))
                        .prepare()
                        .with_tag(row),
                )
                .prepare();
            let harness = TestHarness::create_with_size(test_property_set(), root, (100, 200));
            let bounds = |ctx: &crate::core::QueryCtx<'_>| {
                ctx.window_transform().transform_rect_bbox(ctx.border_box())
            };
            let row = bounds(harness.get_widget(row).ctx());
            let deep = bounds(harness.get_widget(deep).ctx());
            let tall = bounds(harness.get_widget(tall).ctx());
            // Aligned by first baselines 30 down, the tall child spans 24 to 84; by last
            // baselines 54 up from the bottom, the deep child spans 0 to 32 and the tall 24 to 84.
            for child in [deep, tall] {
                assert!(
                    child.y0 >= row.y0 && child.y1 <= row.y1,
                    "{alignment:?}: child {child:?} outside row {row:?}"
                );
            }
            assert_eq!(row.height(), 84., "{alignment:?}");
        }
    }

    // Nested baseline-aligned rows each ask their children for baselines while measuring. The
    // measurement cache keeps that from multiplying with depth: a widget answers for a size once,
    // and again only after it, or a widget inside it, requests layout.
    #[test]
    fn nested_baseline_rows_ask_each_widget_a_bounded_number_of_times() {
        use crate::testing::{Record, Recorder, Recording};
        use std::cell::Cell;
        use std::rc::Rc;

        const DEPTH: usize = 12;
        let leaf = |asked: Rc<Cell<usize>>| {
            ModularWidget::new(asked)
                .measure_fn(|_, _, _, axis, _, _| match axis {
                    Axis::Horizontal => 10.px(),
                    Axis::Vertical => 40.px(),
                })
                .measure_baselines_fn(|asked, _, _, _| {
                    asked.set(asked.get() + 1);
                    Some((8., 8.))
                })
                .layout_fn(|_, ctx, _, _| ctx.set_baselines(8., 8.))
        };
        let row = |child: Option<NewWidget<dyn Widget>>, leaf, recording: &Recording| {
            let mut row = Flex::row()
                .cross_axis_alignment(CrossAxisAlignment::FirstBaseline)
                .with_fixed(NewWidget::new(leaf));
            if let Some(child) = child {
                row = row.with_fixed(child);
            }
            NewWidget::new(Recorder::new(row, recording)).erased()
        };
        let deepest = Rc::new(Cell::new(0_usize));
        let others = Rc::new(Cell::new(0_usize));
        let deepest_tag = WidgetTag::unique();
        let recordings: Vec<Recording> = (0..DEPTH).map(|_| Recording::default()).collect();
        let mut nested = NewWidget::new(Recorder::new(
            Flex::row()
                .cross_axis_alignment(CrossAxisAlignment::FirstBaseline)
                .with_fixed(NewWidget::new(leaf(deepest.clone())).with_tag(deepest_tag)),
            &recordings[0],
        ))
        .erased();
        for recording in &recordings[1..] {
            nested = row(Some(nested), leaf(others.clone()), recording);
        }
        let root = Flex::column().with_fixed(nested).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (400, 400));
        let answers = |recordings: &[Recording]| -> Vec<usize> {
            recordings
                .iter()
                .map(|recording| {
                    recording
                        .drain()
                        .iter()
                        .filter(|record| matches!(record, Record::MeasureBaselines(_)))
                        .count()
                })
                .collect()
        };

        // Every widget in a baseline-aligned row answers once, however deep the row is; the
        // outermost row sits in a column, which doesn't align by baselines.
        let once: Vec<usize> = (0..DEPTH)
            .map(|depth| usize::from(depth + 1 < DEPTH))
            .collect();
        assert_eq!((deepest.replace(0), others.replace(0)), (1, DEPTH - 1));
        assert_eq!(answers(&recordings), once);

        // A relayout requested deep inside asks only that leaf and the rows around it again.
        harness.edit_widget(deepest_tag, |mut leaf| leaf.ctx.request_layout());
        assert_eq!((deepest.replace(0), others.replace(0)), (1, 0));
        assert_eq!(answers(&recordings), once);
    }

    // With debug assertions on, a widget that measures other baselines than its layout sets at
    // the same size fails loudly, since a parent sized itself by them.
    #[test]
    fn measured_baselines_must_match_laid_out_ones() {
        let disagreeing = ModularWidget::new(())
            .measure_fn(|_, _, _, _, _, _| 20.px())
            .measure_baselines_fn(|_, _, _, _| Some((4., 4.)))
            .layout_fn(|_, ctx, _, _| ctx.set_baselines(8., 8.))
            .prepare();
        let row = Flex::row()
            .cross_axis_alignment(CrossAxisAlignment::FirstBaseline)
            .with_fixed(disagreeing)
            .prepare();
        let root = Flex::column().with_fixed(row).prepare();
        assert_debug_panics!(
            TestHarness::create_with_size(test_property_set(), root, (400, 400)),
            "Widget::measure_baselines needs to return what layout will set"
        );
    }

    // A row measures its baseline-aligned children at the widths layout gives them, so a child
    // whose text wraps more when it shrinks or less when it flexes still sits inside the row.
    #[test]
    fn baseline_rows_measure_children_at_their_laid_out_widths() {
        let words = "Words that wrap when they shrink below their natural width";
        let wrapping =
            |text: &str| NewWidget::new(Label::new(text)).with_props(LineBreaking::WordWrap);
        for alignment in [
            CrossAxisAlignment::FirstBaseline,
            CrossAxisAlignment::LastBaseline,
        ] {
            let row_tag = WidgetTag::unique();
            let row = Flex::row()
                .cross_axis_alignment(alignment)
                .with(
                    wrapping(words),
                    FlexParams::new(0., FlexBasis::Length(160.px()), None).with_shrink(1.),
                )
                .with(wrapping("Flexing"), 1.)
                .with_fixed(
                    Label::new("Big")
                        .with_style(crate::core::StyleProperty::FontSize(40.))
                        .prepare(),
                )
                .prepare()
                .with_tag(row_tag);
            let root = Flex::column().with_fixed(row).prepare();
            let harness = TestHarness::create_with_size(test_property_set(), root, (120, 400));
            let row = harness.get_widget(row_tag);
            let bounds = row
                .ctx()
                .window_transform()
                .transform_rect_bbox(row.ctx().border_box());
            for child in row.children() {
                let child = child
                    .ctx()
                    .window_transform()
                    .transform_rect_bbox(child.ctx().border_box());
                assert!(
                    child.y0 >= bounds.y0 - 0.5 && child.y1 <= bounds.y1 + 0.5,
                    "{alignment:?}: {child:?} outside {bounds:?}"
                );
            }
        }
    }

    const WRAPPING: &str = "Words that wrap when they are given less than their natural width";

    /// The height of `WRAPPING` set across a column `width` wide.
    fn wrapped_height(width: u32) -> f64 {
        let label = WidgetTag::unique();
        let widget = Flex::column()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_fixed(
                Label::new(WRAPPING)
                    .prepare()
                    .with_tag(label)
                    .with_props(LineBreaking::WordWrap),
            )
            .prepare();
        let harness = TestHarness::create_with_size(test_property_set(), widget, (width, 400));
        harness.get_widget(label).ctx().border_box().height()
    }

    // A column measures a child with a fixed width at that width, so its wrapped text keeps
    // every line rather than the fewer it would take across the whole column, both when the
    // column is laid out and when a parent measures it.
    #[test]
    fn columns_measure_children_at_their_fixed_widths() {
        let expected = wrapped_height(120);
        for nested in [false, true] {
            let wrapped = WidgetTag::unique();
            let below = WidgetTag::unique();
            let column = Flex::column()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .with_fixed(
                    Label::new(WRAPPING)
                        .prepare()
                        .with_props((LineBreaking::WordWrap, Dimensions::width(120.px())))
                        .with_tag(wrapped),
                )
                .with_fixed(Label::new("Below").prepare().with_tag(below))
                .prepare()
                .with_props(Gap::ZERO);
            let root = if nested {
                Flex::column()
                    .with_fixed(column)
                    .with_fixed(Label::new("After").prepare())
                    .prepare()
            } else {
                column
            };
            let harness = TestHarness::create_with_size(test_property_set(), root, (400, 400));
            let bounds = |tag: WidgetTag<Label>| {
                let widget = harness.get_widget(tag);
                widget
                    .ctx()
                    .window_transform()
                    .transform_rect_bbox(widget.ctx().border_box())
            };
            let (wrapped, below) = (bounds(wrapped), bounds(below));
            assert_eq!(
                (wrapped.width(), wrapped.height()),
                (120., expected),
                "nested: {nested}"
            );
            assert_eq!(below.y0, wrapped.y1, "nested: {nested}");
        }
    }

    // A row measures a child whose dimensions fix its height at that height, so a width that
    // follows the height comes from the height the child is laid out at.
    #[test]
    fn rows_measure_children_at_their_fixed_heights() {
        let tag = WidgetTag::unique();
        let twice_as_wide = ModularWidget::new(())
            .measure_fn(|_, _, _, axis, _, cross_length| match axis {
                Axis::Horizontal => {
                    cross_length.map_or(Length::ZERO, |height| (height.get() * 2.).px())
                }
                Axis::Vertical => Length::ZERO,
            })
            .prepare()
            .with_props(Dimensions::height(30.px()))
            .with_tag(tag);
        let root = Flex::row().with_fixed(twice_as_wide).prepare();
        let harness = TestHarness::create_with_size(test_property_set(), root, (400, 400));
        let size = harness.get_widget(tag).ctx().border_box().size();
        assert_eq!((size.width, size.height), (60., 30.));
    }

    // A row measures a flexible child's height at the width it lays the child out at, whether
    // or not its dimensions fix a width.
    #[test]
    fn rows_measure_flexible_children_at_their_laid_out_widths() {
        for (fixed, laid_out) in [(None, 100), (Some(300), 300), (Some(40), 100)] {
            let wrapped = WidgetTag::unique();
            let label = Label::new(WRAPPING)
                .prepare()
                .with_props(LineBreaking::WordWrap)
                .with_tag(wrapped);
            let label = match fixed {
                Some(width) => label.with_props(Dimensions::width(width.px())),
                None => label,
            };
            let row = Flex::row()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .with(label, 1.)
                .with(SizedBox::empty().prepare(), 1.)
                .prepare()
                .with_props(Gap::ZERO);
            let root = Flex::column().with_fixed(row).prepare();
            let harness = TestHarness::create_with_size(test_property_set(), root, (200, 400));
            let wrapped = harness.get_widget(wrapped).ctx().border_box();
            assert_eq!(
                (wrapped.width(), wrapped.height()),
                (f64::from(laid_out), wrapped_height(laid_out)),
                "{fixed:?}"
            );
        }
    }

    #[test]
    fn edit_flex_container() {
        let window_size = (50, 300);

        let image_1 = {
            let widget = Flex::column()
                .with_fixed(Label::new("q").prepare())
                .with_fixed(Label::new("b").prepare())
                .with_fixed(Label::new("w").prepare())
                .with_fixed(Label::new("d").prepare())
                .prepare();
            // -> qbwd

            let mut harness =
                TestHarness::create_with_size(test_property_set(), widget, window_size);

            harness.edit_root_widget(|mut flex| {
                Flex::set_fixed(&mut flex, 0, Label::new("a").prepare());
                // -> abwd
                Flex::set(&mut flex, 2, Label::new("c").prepare(), 0.);
                // -> abcd
                Flex::remove(&mut flex, 1);
                // -> acd
                Flex::add_fixed(&mut flex, Label::new("x").prepare());
                // -> acdx
                Flex::add(&mut flex, Label::new("y").prepare(), 2.0);
                // -> acdxy
                Flex::add_fixed_spacer(&mut flex, 5.px());
                // -> acdxy_
                Flex::add_spacer(&mut flex, 1.0);
                // -> acdxy__
                Flex::insert_fixed(&mut flex, 2, Label::new("i").prepare());
                // -> acidxy__
                Flex::insert(&mut flex, 2, Label::new("j").prepare(), 2.0);
                // -> acjidxy__
                Flex::insert_fixed_spacer(&mut flex, 2, 5.px());
                // -> ac_jidxy__
                Flex::insert_spacer(&mut flex, 2, 1.0);
                // -> ac__jidxy__
            });

            harness.render()
        };

        let image_2 = {
            let widget = Flex::column()
                .with_fixed(Label::new("a").prepare())
                .with_fixed(Label::new("c").prepare())
                .with_spacer(1.0)
                .with_fixed_spacer(5.px())
                .with(Label::new("j").prepare(), 2.0)
                .with_fixed(Label::new("i").prepare())
                .with_fixed(Label::new("d").prepare())
                .with_fixed(Label::new("x").prepare())
                .with(Label::new("y").prepare(), 2.0)
                .with_fixed_spacer(5.px())
                .with_spacer(1.0)
                .prepare();

            let mut harness =
                TestHarness::create_with_size(test_property_set(), widget, window_size);
            harness.render()
        };

        // We don't use assert_eq because we don't want rich assert
        assert!(image_1 == image_2);
    }

    #[test]
    fn get_flex_child() {
        let widget = Flex::column()
            .with_fixed(Label::new("hello").prepare())
            .with_fixed(Label::new("world").prepare())
            .with_fixed_spacer(1.px())
            .prepare();

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 150));
        harness.edit_root_widget(|mut flex| {
            let mut child = Flex::get_mut(&mut flex, 1);
            assert_eq!(
                child
                    .try_downcast::<Label>()
                    .unwrap()
                    .widget
                    .text()
                    .to_string(),
                "world"
            );
            drop(child);
        });

        // TODO - test out-of-bounds access?
    }

    #[test]
    fn divide_by_zero() {
        let widget = Flex::column().with_spacer(0.0).prepare();

        // Running layout should not panic when the flex sum is zero.
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (200, 150));
        harness.render();
    }
}
