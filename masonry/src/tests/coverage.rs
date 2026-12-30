// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::cell::Cell;
use std::f64::consts::FRAC_PI_4;
use std::rc::Rc;

use masonry_testing::{ModularWidget, TestHarness, TestHarnessParams, TestWidgetExt};

use crate::accesskit::{Node, Role};
use crate::core::{
    AccessCtx, ChildrenIds, DefaultProperties, LayoutCtx, MeasureCtx, NewWidget, NoAction,
    PaintCtx, PropertiesRef, PropertyStack, QueryCtx, RegisterCtx, Selector, SubwindowId, Widget,
    WidgetTag,
};
use crate::imaging::Painter;
use crate::kurbo::{Affine, Axis, Circle, Point, Rect, Shape, Size, Vec2};
use crate::layout::{AsUnit, LenReq, Length, UnitPoint};
use crate::peniko::Color;
use crate::properties::types::Gradient;
use crate::properties::{Background, BorderColor, BorderWidth, CornerRadius, Dimensions, Padding};
use crate::widgets::{Align, Button, IndexedStack, SizedBox, TextInput};

fn square(side: i32) -> NewWidget<SizedBox> {
    SizedBox::empty().size(side.px(), side.px()).prepare()
}

#[test]
fn coverage_uses_child_defaults_and_focus_without_changing_hit_targets() {
    let panel = square(40);
    let overlay = Align::new(UnitPoint::TOP_LEFT, panel).prepare();
    let mut props = DefaultProperties::new();
    props.insert::<SizedBox, _>(Background::Color(Color::BLACK));
    let mut harness = TestHarness::create_with_size(props, overlay, (100, 100));
    let root = harness.render_root();
    let game = Point::new(80.0, 80.0);
    assert!(root.covers(Point::new(20.0, 20.0)));
    assert!(!root.covers(game));
    let overlay = root.get_subwindow_root(0);
    assert_eq!(
        overlay.find_widget_under_pointer(game).unwrap().id(),
        overlay.id()
    );

    let button = Button::with_text("").prepare();
    let mut harness = TestHarness::create_with_size(DefaultProperties::new(), button, (40, 40));
    assert!(harness.render_root().covers(Point::new(20.0, 20.0)));
}

#[test]
fn coverage_tracks_the_disabled_style_of_a_child() {
    let tag = WidgetTag::unique();
    let mut background = PropertyStack::new();
    background.push_layer(
        Selector::new().with_disabled(true),
        Background::Color(Color::BLACK),
    );
    let mut props = DefaultProperties::new();
    props.insert_stack::<SizedBox>(background);
    let overlay = Align::new(UnitPoint::TOP_LEFT, square(40).with_tag(tag)).prepare();
    let mut harness = TestHarness::create_with_size(props, overlay, (100, 100));
    let point = Point::new(20.0, 20.0);
    assert!(!harness.render_root().covers(point));
    harness.edit_widget(tag, |mut child| child.ctx.set_disabled(true));
    assert!(harness.render_root().covers(point));
    harness.edit_widget(tag, |mut child| child.ctx.set_disabled(false));
    assert!(!harness.render_root().covers(point));
}

#[test]
fn fills_follow_rounded_geometry_and_background_alpha() {
    let tint = Color::BLACK.with_alpha(0.2);
    for (background, covers) in [
        (Background::Color(Color::TRANSPARENT), false),
        (Background::Color(tint), true),
        (
            Gradient::new_linear(0.0)
                .with_stops([Color::TRANSPARENT, Color::TRANSPARENT])
                .into(),
            false,
        ),
        (
            Gradient::new_linear(0.0)
                .with_stops([tint, Color::TRANSPARENT])
                .into(),
            true,
        ),
    ] {
        let widget = square(40).with_props((background, CornerRadius::all(10.px())));
        let mut harness = TestHarness::create_with_size(DefaultProperties::new(), widget, (40, 40));
        let root = harness.render_root();
        assert_eq!(root.covers(Point::new(20.0, 20.0)), covers);
        assert!(!root.covers(Point::new(1.0, 1.0)));
    }
}

#[test]
fn border_coverage_leaves_the_interior_and_rounded_corners_open() {
    for (color, radius, corner_covered) in [
        (Color::BLACK, 0, true),
        (Color::BLACK, 10, false),
        (Color::TRANSPARENT, 10, false),
    ] {
        let widget = square(40).with_props((
            BorderWidth::all(2.2.px()),
            BorderColor::new(color),
            CornerRadius::all(radius.px()),
        ));
        let mut harness = TestHarness::create_with(
            DefaultProperties::new(),
            widget,
            TestHarnessParams::default()
                .with_size((40, 40))
                .with_scale(2.0),
        );
        let root = harness.render_root();
        assert_eq!(root.covers(Point::new(20.0, 1.9)), color == Color::BLACK);
        assert!(!root.covers(Point::new(20.0, 2.1)));
        assert!(!root.covers(Point::new(20.0, 20.0)));
        assert_eq!(root.covers(Point::new(1.0, 1.0)), corner_covered);
        assert_eq!(
            root.covers(Point::new(4.0, 4.0)),
            radius > 0 && color == Color::BLACK
        );
    }
}

#[test]
fn a_clipped_text_field_covers_its_visible_border_and_padding() {
    let field = TextInput::new("").with_clip(true).prepare().with_props((
        Background::Color(Color::BLACK),
        BorderWidth::all(4.px()),
        BorderColor::new(Color::WHITE),
        Padding::all(6.px()),
    ));
    let mut harness = TestHarness::create_with_size(DefaultProperties::new(), field, (100, 48));
    let image = harness.render();
    if super::has_pixels() {
        assert_eq!(image.get_pixel(2, 24).0, [255, 255, 255, 255]);
        assert_eq!(image.get_pixel(7, 24).0, [0, 0, 0, 255]);
    }
    let root = harness.render_root();
    for x in [2.5, 7.5] {
        let point = Point::new(x, 24.5);
        let field = root.get_subwindow_root(0);
        let ctx = field.ctx();
        assert!(!ctx.clip_path().unwrap().contains(ctx.to_local(point)));
        assert!(root.covers(point), "{point:?}");
    }
}

#[test]
fn clip_and_transform_are_checked_in_widget_space() {
    let child = square(40).with_props(Background::Color(Color::BLACK));
    let clip = Rect::new(0.0, 0.0, 20.0, 40.0);
    let parent = ModularWidget::new_parent(child)
        .layout_fn(move |child, ctx, _, _| {
            ctx.run_layout(child, Size::new(40.0, 40.0));
            ctx.place_child(child, Point::ORIGIN);
            ctx.set_clip_path(clip);
        })
        .prepare()
        .with_transform(Affine::rotate(FRAC_PI_4).then_translate(Vec2::new(50.0, 20.0)))
        .with_props(Padding::all(4.px()));
    let mut harness = TestHarness::create_with_size(DefaultProperties::new(), parent, (100, 100));
    let root = harness.render_root();
    let parent = root.get_subwindow_root(0);
    let point = |x, y| parent.ctx().to_window(Point::new(x, y));
    assert!(root.covers(point(10.0, 20.0)));
    assert!(!root.covers(point(25.0, 20.0)));
    assert!(!root.covers(point(8.0, -2.0)));

    let child = square(40)
        .with_transform(Affine::rotate(FRAC_PI_4).then_translate(Vec2::new(50.0, 20.0)))
        .with_props(Background::Color(Color::BLACK));
    let parent = Align::new(UnitPoint::TOP_LEFT, child).prepare();
    let mut harness = TestHarness::create_with_size(DefaultProperties::new(), parent, (100, 100));
    let root = harness.render_root();
    assert!(root.covers(Point::new(50.0, 45.0)));
    assert!(!root.covers(Point::new(26.0, 22.0)));
}

#[test]
fn pointer_flags_control_self_and_descendants_independently() {
    for (accepts, propagates, background, expected) in [
        (false, true, Color::TRANSPARENT, true),
        (true, false, Color::TRANSPARENT, false),
        (false, false, Color::BLACK, false),
        (true, false, Color::BLACK, true),
    ] {
        let child = square(40).with_props(Background::Color(Color::BLACK));
        let parent = ModularWidget::new_parent(child)
            .accepts_pointer_interaction(accepts)
            .propagates_pointer_interaction(propagates)
            .prepare()
            .with_props(Background::Color(background));
        let mut harness = TestHarness::create_with_size(DefaultProperties::new(), parent, (40, 40));
        assert_eq!(
            harness.render_root().covers(Point::new(20.0, 20.0)),
            expected
        );
    }
}

#[test]
fn stashed_pages_do_not_cover() {
    let stack = IndexedStack::new()
        .with(square(40).with_props(Background::Color(Color::BLACK)))
        .with(square(40))
        .prepare();
    let mut harness = TestHarness::create_with_size(DefaultProperties::new(), stack, (40, 40));
    let point = Point::new(20.0, 20.0);
    assert!(harness.render_root().covers(point));
    harness.edit_root_widget(|mut stack| IndexedStack::set_active_child(&mut stack, 1));
    assert!(!harness.render_root().covers(point));
}

struct Canvas {
    radius: f64,
}

impl Canvas {
    fn circle(&self, bounds: Rect) -> Circle {
        Circle::new(bounds.center(), self.radius)
    }
}

impl Widget for Canvas {
    type Action = NoAction;

    fn register_children(&mut self, _: &mut RegisterCtx<'_>) {}

    fn measure(
        &mut self,
        _: &mut MeasureCtx<'_>,
        _: &PropertiesRef<'_>,
        _: Axis,
        _: LenReq,
        _: Option<Length>,
    ) -> Length {
        40.px()
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _: &PropertiesRef<'_>, size: Size) {
        // Only the left half of the painted circle is visible.
        ctx.set_clip_path(Rect::new(0.0, 0.0, size.width / 2.0, size.height));
    }

    fn paint(&mut self, ctx: &mut PaintCtx<'_>, _: &PropertiesRef<'_>, painter: &mut Painter<'_>) {
        painter
            .fill(self.circle(ctx.content_box()), Color::BLACK)
            .draw();
    }

    fn covers(&self, ctx: &QueryCtx<'_>, pos: Point) -> bool {
        self.radius > 0.0
            && ctx.clip_path().is_none_or(|clip| clip.contains(pos))
            && self.circle(ctx.content_box()).contains(pos)
    }

    fn accessibility_role(&self) -> Role {
        Role::GenericContainer
    }

    fn accessibility(&mut self, _: &mut AccessCtx<'_>, _: &PropertiesRef<'_>, _: &mut Node) {}

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }
}

#[test]
fn custom_canvas_and_scrim_cover_independently_in_subwindows() {
    let main = Align::new(
        UnitPoint::TOP_LEFT,
        square(20).with_props(Background::Color(Color::BLACK)),
    )
    .prepare();
    let mut harness = TestHarness::create_with_size(DefaultProperties::new(), main, (100, 100));
    let root = harness.render_root();
    let canvas = SubwindowId::next();
    let scrim = SubwindowId::next();
    root.add_subwindow(
        canvas,
        Canvas { radius: 8.0 }.record().prepare(),
        Point::new(40.0, 0.0),
    );
    root.add_subwindow(
        scrim,
        Canvas { radius: 0.0 }.prepare().with_props((
            Background::Color(Color::BLACK.with_alpha(0.2)),
            Dimensions::fixed(100.px(), 100.px()),
        )),
        Point::ORIGIN,
    );
    assert!(root.covers(Point::new(10.0, 10.0)));
    assert!(root.covers(Point::new(57.0, 20.0)));
    assert!(!root.covers(Point::new(63.0, 20.0)));
    assert!(!root.covers(Point::new(45.0, 5.0)));
    assert!(!root.covers(Point::new(100.0, 20.0)));

    root.reposition_subwindow(canvas, Point::new(60.0, 40.0));
    assert!(!root.covers(Point::new(57.0, 20.0)));
    assert!(root.covers(Point::new(77.0, 60.0)));
    root.remove_subwindow(canvas);
    assert!(!root.covers(Point::new(77.0, 60.0)));
}

#[test]
fn coverage_query_cost_on_a_stacked_overlay() {
    let expansions = Rc::new(Cell::new(0));
    let leaf = |side: i32, background| {
        let expansions = expansions.clone();
        ModularWidget::new(())
            .children_fn(move |_| {
                expansions.set(expansions.get() + 1);
                ChildrenIds::new()
            })
            .prepare()
            .with_props((
                Dimensions::fixed(side.px(), side.px()),
                Background::Color(background),
            ))
            .erased()
    };
    let count_branch = expansions.clone();
    let offscreen_branch =
        ModularWidget::new_multi_parent((0..32).map(|_| leaf(80, Color::BLACK)).collect())
            .children_fn(move |children| {
                count_branch.set(count_branch.get() + 1);
                children.iter().map(|child| child.id()).collect()
            })
            .prepare()
            .with_transform(Affine::translate((100.0, 0.0)))
            .erased();
    let mut children: Vec<_> = (0..32).map(|_| leaf(80, Color::TRANSPARENT)).collect();
    children.extend([
        leaf(40, Color::BLACK),
        leaf(80, Color::TRANSPARENT),
        offscreen_branch,
    ]);
    let count_overlay = expansions.clone();
    let overlay = ModularWidget::new_multi_parent(children)
        .children_fn(move |children| {
            count_overlay.set(count_overlay.get() + 1);
            children.iter().map(|child| child.id()).collect()
        })
        .prepare();
    let mut harness = TestHarness::create_with_size(DefaultProperties::new(), overlay, (200, 100));

    // Count child-list expansions in the fixture, after bounds and clip checks.
    const QUERIES: usize = 128;
    for (point, expected, max_expansions) in [
        ((20.0, 20.0), true, 3),
        ((60.0, 60.0), false, 34),
        ((120.0, 20.0), true, 3),
        ((200.0, 20.0), false, 0),
    ] {
        expansions.set(0);
        for _ in 0..QUERIES {
            assert_eq!(harness.render_root().covers(point.into()), expected);
        }
        let expansions = expansions.get();
        assert!(
            expansions <= QUERIES * max_expansions,
            "{point:?}: {expansions} widget expansions across {QUERIES} queries"
        );
    }
}
