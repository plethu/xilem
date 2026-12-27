// Copyright 2026 the Xilem Authors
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

/// Rounding in the length a row reported may not be what turns it into a column.
const TOLERANCE: f64 = 1e-6;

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
/// [`Dim::Stretch`]: crate::layout::Dim::Stretch
/// [`LineBreaking::WordWrap`]: crate::properties::LineBreaking::WordWrap
///
#[doc = concat!(
    "![Two buttons in a row, and two longer ones in a column](",
    include_doc_path!("screenshots/row_or_column.png"),
    ")",
)]
#[derive(Default)]
pub struct RowOrColumn {
    children: Vec<Child>,
}

struct Child {
    widget: WidgetPod<dyn Widget>,
    size_resolved: Size,
    origin_resolved: Point,
}

impl Child {
    fn new(widget: NewWidget<impl Widget + ?Sized>) -> Self {
        Self {
            widget: widget.erased().to_pod(),
            size_resolved: Size::ZERO,
            origin_resolved: Point::ORIGIN,
        }
    }
}

// --- MARK: BUILDERS
impl RowOrColumn {
    /// Creates a new container with no children.
    pub fn new() -> Self {
        Self::default()
    }

    /// Builder-style method to add a child widget.
    pub fn with(mut self, child: NewWidget<impl Widget + ?Sized>) -> Self {
        self.children.push(Child::new(child));
        self
    }
}

// --- MARK: METHODS
impl RowOrColumn {
    /// Returns the width of the widest child, before it is known what width it gets.
    fn widest(
        &mut self,
        len_def: LenDef,
        mut compute_length: impl FnMut(&mut WidgetPod<dyn Widget>, LenDef, LayoutSize, Axis) -> Length,
    ) -> f64 {
        self.children
            .iter_mut()
            .map(|child| {
                compute_length(
                    &mut child.widget,
                    len_def,
                    LayoutSize::NONE,
                    Axis::Horizontal,
                )
            })
            .fold(0., |widest, width| widest.max(width.get()))
    }

    /// Returns the width a row needs for the `widest` child to fit in each share of it.
    fn row_width(&self, widest: f64, gap: Length) -> f64 {
        self.children.len() as f64 * widest + self.total_gap(gap)
    }

    fn total_gap(&self, gap: Length) -> f64 {
        self.children.len().saturating_sub(1) as f64 * gap.get()
    }

    /// Decides on a row or a column for this width, and the size and origin of each child in it.
    ///
    /// Measuring, measuring baselines and laying out all go by this, so that what one answers the
    /// others do. A child's relative size is that of its share, as in a `Grid`.
    ///
    /// Returns the height of the content.
    fn arrange(
        &mut self,
        width: f64,
        height: Option<f64>,
        gap: Length,
        mut compute_length: impl FnMut(
            &mut WidgetPod<dyn Widget>,
            LenDef,
            LayoutSize,
            Axis,
            Option<Length>,
        ) -> Length,
    ) -> f64 {
        let widest = self.widest(LenDef::MaxContent, |child, len_def, context, axis| {
            compute_length(child, len_def, context, axis, None)
        });
        let is_row = self.row_width(widest, gap) <= width + TOLERANCE;
        let share = if is_row {
            (width - self.total_gap(gap)) / self.children.len().max(1) as f64
        } else {
            width
        };
        let share = share.max(0.).px();
        let context = LayoutSize::one(Axis::Horizontal, share);
        let height = match height {
            Some(height) if is_row => LenDef::Fixed(height.px()),
            _ => LenDef::MaxContent,
        };

        let mut origin = Point::ORIGIN;
        let mut content_height = 0.;
        for Child {
            widget,
            size_resolved,
            origin_resolved,
        } in &mut self.children
        {
            let auto_width = LenDef::Fixed(share);
            let width = compute_length(widget, auto_width, context, Axis::Horizontal, None);
            let height = compute_length(widget, height, context, Axis::Vertical, Some(width));
            *size_resolved = Size::new(width.get(), height.get());
            *origin_resolved = origin;
            content_height = f64::max(content_height, origin.y + height.get());
            if is_row {
                origin.x += share.get() + gap.get();
            } else {
                origin.y += height.get() + gap.get();
            }
        }
        content_height
    }

    /// The first baseline of the first child and the last of the last one, as `Flex` has them.
    fn own_baselines(
        &mut self,
        mut derive: impl FnMut(&mut Child) -> (f64, f64),
    ) -> Option<(f64, f64)> {
        let (first, last) = derive(self.children.first_mut()?);
        let last = match &mut self.children[..] {
            [_, .., child] => derive(child).1,
            _ => last,
        };
        Some((first, last))
    }
}

impl UsesProperty<Gap> for RowOrColumn {}

// --- MARK: COLLECTIONWIDGET
impl CollectionWidget<()> for RowOrColumn {
    /// Returns the number of children.
    fn len(&self) -> usize {
        self.children.len()
    }

    /// Returns `true` if there are no children.
    fn is_empty(&self) -> bool {
        self.children.is_empty()
    }

    /// Returns a mutable reference to the child widget at the given index.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of bounds.
    fn get_mut<'t>(this: &'t mut WidgetMut<'_, Self>, idx: usize) -> WidgetMut<'t, dyn Widget> {
        let child = &mut this.widget.children[idx];
        this.ctx.get_mut(&mut child.widget)
    }

    /// Appends a child widget to the collection.
    fn add(
        this: &mut WidgetMut<'_, Self>,
        child: NewWidget<impl Widget + ?Sized>,
        _params: impl Into<()>,
    ) {
        this.widget.children.push(Child::new(child));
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
        _params: impl Into<()>,
    ) {
        this.widget.children.insert(idx, Child::new(child));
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
        _params: impl Into<()>,
    ) {
        let old_child = std::mem::replace(&mut this.widget.children[idx], Child::new(child));
        this.ctx.remove_child(old_child.widget);
    }

    /// Not applicable.
    fn set_params(_this: &mut WidgetMut<'_, Self>, _idx: usize, _params: impl Into<()>) {}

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
        this.ctx.remove_child(child.widget);
    }

    /// Removes all children.
    fn clear(this: &mut WidgetMut<'_, Self>) {
        for child in this.widget.children.drain(..) {
            this.ctx.remove_child(child.widget);
        }
    }
}

// --- MARK: IMPL WIDGET
impl Widget for RowOrColumn {
    type Action = NoAction;

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        for child in &mut self.children {
            ctx.register_child(&mut child.widget);
        }
    }

    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        Gap::prop_changed(ctx, property_type);
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross_length: Option<Length>,
    ) -> Length {
        let gap = props.get::<Gap>(ctx.property_cache()).gap;
        let mut widest = |len_def| {
            self.widest(len_def, |child, len_def, context, axis| {
                ctx.compute_length(child, len_def, context, axis, None)
            })
        };
        if axis == Axis::Horizontal && len_req == LenReq::MinContent {
            return widest(LenDef::MinContent).px();
        }
        let widest = widest(LenDef::MaxContent);
        let row_width = self.row_width(widest, gap);
        if axis == Axis::Vertical {
            let width = cross_length.map_or(row_width, Length::get);
            let height = self.arrange(width, None, gap, |child, len_def, context, axis, cross| {
                ctx.compute_length(child, len_def, context, axis, cross)
            });
            return height.px();
        }
        match len_req {
            LenReq::FitContent(space) if row_width > space.get() => space.min(widest.px()),
            _ => row_width.px(),
        }
    }

    fn measure_baselines(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        props: &PropertiesRef<'_>,
        size: Size,
    ) -> Option<(f64, f64)> {
        let gap = props.get::<Gap>(ctx.property_cache()).gap;
        self.arrange(
            size.width,
            Some(size.height),
            gap,
            |child, len_def, context, axis, cross| {
                ctx.compute_length(child, len_def, context, axis, cross)
            },
        );
        self.own_baselines(|child| {
            ctx.derived_baselines(
                &mut child.widget,
                child.size_resolved,
                child.origin_resolved,
            )
        })
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, props: &PropertiesRef<'_>, size: Size) {
        let gap = props.get::<Gap>(ctx.property_cache()).gap;
        self.arrange(
            size.width,
            Some(size.height),
            gap,
            |child, len_def, context, axis, cross| {
                ctx.compute_length(child, len_def, context, axis, cross)
            },
        );
        for child in &mut self.children {
            ctx.run_layout(&mut child.widget, child.size_resolved);
            ctx.place_child(&mut child.widget, child.origin_resolved);
        }

        let baselines = self.own_baselines(|child| {
            let (first, last) = ctx.child_aligned_baselines(&child.widget);
            let top = ctx.child_origin(&child.widget).y;
            (top + first, top + last)
        });
        if let Some((first, last)) = baselines {
            ctx.set_baselines(first, last);
        } else {
            ctx.clear_baselines();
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
            .map(|child| child.widget.id())
            .collect()
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("RowOrColumn", id = id.trace())
    }
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{PropertySet, WidgetTag};
    use crate::kurbo::Rect;
    use crate::layout::Dim;
    use crate::properties::types::CrossAxisAlignment;
    use crate::properties::{Dimensions, Padding};
    use crate::testing::{TestHarness, assert_render_snapshot};
    use crate::theme::test_property_set;
    use crate::widgets::{Button, Flex, Label, SizedBox};

    fn sized(width: u32, height: u32) -> NewWidget<SizedBox> {
        SizedBox::empty()
            .size(Length::px(width.into()), Length::px(height.into()))
            .prepare()
    }

    fn places(harness: &TestHarness<impl Widget>, tag: WidgetTag<RowOrColumn>) -> Vec<Rect> {
        let widget = harness.get_widget(tag);
        let children = widget.children().into_iter();
        children
            .map(|child| {
                child.ctx().bounding_box() - widget.ctx().bounding_box().origin().to_vec2()
            })
            .collect()
    }

    /// Two children of 40 by 20 and 60 by 30, in a flex row that has this much space for them.
    fn placed_in(width: u32) -> (Vec<Rect>, Size) {
        let tag = WidgetTag::unique();
        let widget = RowOrColumn::new()
            .with(sized(40, 20))
            .with(sized(60, 30))
            .prepare()
            .with_tag(tag);
        let root = Flex::column().with_fixed(widget).prepare();
        let harness = TestHarness::create_with_size(test_property_set(), root, (width, 200));
        let size = harness.get_widget(tag).ctx().border_box().size();
        (places(&harness, tag), size)
    }

    #[test]
    fn children_share_a_row_that_the_widest_fits_in() {
        // Twice the widest and the default gap
        for width in [130, 200] {
            let (places, size) = placed_in(width);
            assert_eq!(size, Size::new(130., 30.));
            let expected = [Rect::new(0., 0., 60., 30.), Rect::new(70., 0., 130., 30.)];
            assert_eq!(places, expected);
        }
    }

    #[test]
    fn children_go_in_a_column_if_one_does_not_fit_in_the_row() {
        let (places, size) = placed_in(129);
        assert_eq!(size, Size::new(60., 60.));
        let expected = [Rect::new(0., 0., 60., 20.), Rect::new(0., 30., 60., 60.)];
        assert_eq!(places, expected);
    }

    #[test]
    fn a_stretched_row_is_shared_equally() {
        let tag = WidgetTag::unique();
        let widget = RowOrColumn::new()
            .with(sized(40, 20))
            .with(sized(60, 30))
            .prepare()
            .with_tag(tag)
            .with_props((Gap::new(10.px()), Dimensions::STRETCH));
        let harness = TestHarness::create_with_size(test_property_set(), widget, (210, 50));
        let expected = [Rect::new(0., 0., 100., 50.), Rect::new(110., 0., 210., 50.)];
        assert_eq!(places(&harness, tag), expected);
    }

    /// The size of a widget with these children in a window this wide, and where they are in it.
    fn placed_with(
        children: [NewWidget<dyn Widget>; 2],
        props: impl Into<PropertySet>,
        width: u32,
    ) -> (Vec<Rect>, Size) {
        let tag = WidgetTag::unique();
        let widget = children
            .into_iter()
            .fold(RowOrColumn::new(), RowOrColumn::with)
            .prepare()
            .with_tag(tag)
            .with_props(props);
        let root = Flex::column().with_fixed(widget).prepare();
        let harness = TestHarness::create_with_size(test_property_set(), root, (width, 200));
        let size = harness.get_widget(tag).ctx().border_box().size();
        (places(&harness, tag), size)
    }

    #[test]
    fn a_child_of_a_relative_size_is_not_placed_outside() {
        for width in 60..300 {
            let relative = SizedBox::empty()
                .prepare()
                .with_props(Dimensions::new(Dim::Ratio(0.6), Dim::Fixed(20.px())));
            let children = [
                relative.erased(),
                Button::with_text("Leave").prepare().erased(),
            ];
            let (places, size) = placed_with(children, PropertySet::new(), width);
            for place in &places {
                assert!(
                    size.to_rect().contains_rect(*place),
                    "{place} in {size} at {width}"
                );
            }
            if places[0].y0 < places[1].y0 {
                let expected = 0.6 * size.width;
                assert!(
                    (places[0].width() - expected).abs() < 1.,
                    "{} of {expected} at {width}",
                    places[0]
                );
            }
        }
    }

    #[test]
    fn a_row_that_just_fits_stays_one_with_padding() {
        for tenths in 0..100 {
            let padding = Padding::all((f64::from(tenths) / 10.).px());
            let gap = Gap::new(6.3.px());
            let children = [sized(41, 20).erased(), sized(63, 30).erased()];
            let (places, _) = placed_with(children, (padding, gap), 400);
            assert_eq!(places[0].y0, places[1].y0, "with {padding:?}");
        }
    }

    #[test]
    fn it_can_be_as_narrow_as_its_widest_child() {
        let children = [sized(40, 20).erased(), sized(60, 30).erased()];
        let (_, size) = placed_with(children, Dimensions::width(Dim::MinContent), 400);
        assert_eq!(size, Size::new(60., 60.));
    }

    #[test]
    fn a_column_lines_up_with_a_label_as_a_flex_column_does() {
        let beside_label = |widget: NewWidget<dyn Widget>, alignment| {
            let (label, row) = (WidgetTag::unique(), WidgetTag::unique());
            let content = Flex::row()
                .cross_axis_alignment(alignment)
                .with_fixed(Label::new("x").prepare().with_tag(label))
                .with(widget, 1.)
                .prepare()
                .with_tag(row);
            let root = Flex::column().with_fixed(content).prepare();
            let harness = TestHarness::create_with_size(test_property_set(), root, (200, 200));
            let height = harness.get_widget(row).ctx().border_box().height();
            let top = harness.get_widget(label).ctx().bounding_box().y0;
            (height, top)
        };
        let button = |text| Button::with_text(text).prepare();
        let long = "too long for half of this window";
        for alignment in [
            CrossAxisAlignment::FirstBaseline,
            CrossAxisAlignment::LastBaseline,
        ] {
            let column = RowOrColumn::new().with(button("a")).with(button(long));
            let flex = Flex::column()
                .with_fixed(button("a"))
                .with_fixed(button(long));
            assert_eq!(
                beside_label(column.prepare().erased(), alignment),
                beside_label(flex.prepare().erased(), alignment),
                "{alignment:?}"
            );
        }
    }

    #[test]
    fn another_gap_moves_the_children() {
        let tag = WidgetTag::unique();
        let widget = RowOrColumn::new().with(sized(40, 20)).with(sized(60, 30));
        let root = Flex::column().with_fixed(widget.prepare().with_tag(tag));
        let mut harness =
            TestHarness::create_with_size(test_property_set(), root.prepare(), (200, 200));
        harness.edit_widget(tag, |mut widget| {
            widget.insert_prop(Gap::new(30.px()));
        });
        assert_eq!(places(&harness, tag)[1], Rect::new(90., 0., 150., 30.));
    }

    #[test]
    fn an_empty_one_takes_no_space() {
        let tag = WidgetTag::unique();
        let widget = RowOrColumn::new().prepare().with_tag(tag);
        let root = Flex::column().with_fixed(widget).prepare();
        let mut harness = TestHarness::create(test_property_set(), root);
        assert!(harness.get_widget(tag).ctx().border_box().is_zero_area());

        // One child is a row of its own.
        harness.edit_widget(tag, |mut widget| {
            RowOrColumn::add(&mut widget, sized(40, 20), ());
        });
        assert_eq!(places(&harness, tag), [Rect::new(0., 0., 40., 20.)]);
        harness.edit_widget(tag, |mut widget| RowOrColumn::remove(&mut widget, 0));
        assert!(harness.get_widget(tag).ctx().border_box().is_zero_area());
    }

    #[test]
    fn buttons() {
        let buttons = |texts: [&'static str; 2]| {
            texts
                .into_iter()
                .fold(RowOrColumn::new(), |row, text| {
                    row.with(Button::with_text(text).prepare())
                })
                .prepare()
                .with_props((Gap::new(6.px()), Dimensions::width(Dim::Stretch)))
        };
        let root = Flex::column()
            .with_fixed(buttons(["Stay", "Leave"]))
            .with_fixed(buttons(["Stay on this page", "Leave without saving"]))
            .prepare()
            .with_props((Gap::new(20.px()), Padding::all(10.px())));
        let mut harness = TestHarness::create_with_size(test_property_set(), root, (240, 170));

        assert_render_snapshot!(harness, "row_or_column");
    }
}
