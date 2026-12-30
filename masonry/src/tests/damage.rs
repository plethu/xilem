// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Damage regions reported by the paint pass.
//!
//! `masonry_winit` checks that rendering only the damage matches rendering the whole window.

use std::sync::Arc;

use crate::app::{CullingSink, Damage, RenderRoot, RenderRootOptions, WindowSizePolicy};
use crate::core::{
    ChildrenIds, CollectionWidget, NewWidget, SubwindowId, Widget, WidgetPod, WidgetTag,
    WindowEvent,
};
use crate::dpi::PhysicalSize;
use crate::imaging::record::{Glyph, Scene};
use crate::imaging::{ClipRef, Filter, GroupRef, PaintSink, Painter};
use crate::kurbo::{Affine, Point, Rect};
use crate::layout::{AsUnit, Length, SizeDef, UnitPoint};
use crate::palette::css::{BLUE, GREEN, ORANGE, PURPLE, RED};
use crate::peniko::{Blob, Color, FontData};
use crate::properties::Background;
use crate::testing::{ModularWidget, ROBOTO, TestHarness};
use crate::theme::test_property_set;
use crate::widgets::{Flex, IndexedStack, Portal, SizedBox, TextArea, ZStack};

const BOX: Length = Length::const_px(40.);

fn colored_box(color: Color) -> NewWidget<SizedBox> {
    NewWidget::new(SizedBox::empty().width(BOX).height(BOX)).with_props(Background::Color(color))
}

fn damage<W: Widget>(harness: &mut TestHarness<W>) -> Damage {
    harness.redraw().0.damage
}

fn window_rect<W: Widget>(harness: &TestHarness<W>, tag: WidgetTag<impl Widget>) -> Rect {
    harness.get_widget(tag).ctx().bounding_box()
}

fn window_bounds<W: Widget>(harness: &mut TestHarness<W>) -> Rect {
    let size = harness.window_size();
    let scale = harness.render_root().scale_factor();
    Rect::new(
        0.,
        0.,
        f64::from(size.width) / scale,
        f64::from(size.height) / scale,
    )
}

#[track_caller]
fn assert_contains(outer: Rect, inner: Rect) {
    assert!(
        outer.x0 <= inner.x0
            && outer.y0 <= inner.y0
            && outer.x1 >= inner.x1
            && outer.y1 >= inner.y1,
        "{outer:?} does not contain {inner:?}"
    );
}

#[track_caller]
fn assert_region(damage: &Damage) -> &[Rect] {
    match damage {
        Damage::Full => panic!("expected a damage region, got full damage"),
        Damage::Region(rects) => rects,
    }
}

// --- MARK: FULL DAMAGE

#[test]
fn first_frame_is_full_and_idle_frames_are_empty() {
    let test_font = Blob::new(Arc::new(ROBOTO));
    let mut root = RenderRoot::new(
        colored_box(RED).erased(),
        |_| {},
        RenderRootOptions {
            default_properties: Arc::new(test_property_set()),
            use_system_fonts: false,
            size_policy: WindowSizePolicy::User,
            size: PhysicalSize::new(100, 100),
            scale_factor: 1.0,
            window_title: String::new(),
            test_font: Some(test_font),
        },
    );
    assert_eq!(root.redraw().0.damage, Damage::Full);
    assert!(root.redraw().0.damage.is_empty());
}

#[test]
fn backdrop_damage_across_commands_slots_and_widgets() {
    #[derive(Clone, Copy, PartialEq)]
    enum Backdrop {
        SameSlot,
        AnotherSlot,
        ChildWidget,
        InsideClippedGroup,
    }

    fn draw_panel(painter: &mut Painter<'_, impl PaintSink + ?Sized>, panel: Rect) {
        let blur = [Filter::blur(8.)];
        painter.with_group(
            GroupRef::new()
                .with_clip(ClipRef::fill(panel))
                .with_backdrop_filters(&blur),
            |_| {},
        );
    }

    let source = Rect::new(20., 20., 30., 30.);
    let panel = Rect::new(35., 15., 60., 60.);
    for placement in [
        Backdrop::SameSlot,
        Backdrop::AnotherSlot,
        Backdrop::ChildWidget,
        Backdrop::InsideClippedGroup,
    ] {
        let tag = WidgetTag::unique();
        let child = ModularWidget::new(()).paint_fn(move |_, _, _, painter| {
            if placement == Backdrop::ChildWidget {
                draw_panel(painter, panel);
            }
        });
        let root = ModularWidget::new((RED, child.prepare().to_pod()))
            .children_fn(|(_, child)| ChildrenIds::from_slice(&[child.id()]))
            .register_children_fn(|(_, child), ctx| ctx.register_child(child))
            .layout_fn(|(_, child), ctx, _, size| {
                ctx.run_layout(child, size);
                ctx.place_child(child, Point::ORIGIN);
            })
            .pre_paint_fn(move |(color, _), _, _, painter| {
                if placement == Backdrop::InsideClippedGroup {
                    // The source is outside the enclosing group's result clip, but it is
                    // available while the backdrop reads that group's intermediate image.
                    painter.with_group(
                        GroupRef::new().with_clip(ClipRef::fill(panel)),
                        |painter| {
                            painter.fill_rect(source, *color);
                            draw_panel(painter, panel);
                        },
                    );
                } else {
                    painter.fill_rect(source, *color);
                    if placement == Backdrop::SameSlot {
                        draw_panel(painter, panel);
                    }
                }
            })
            .paint_fn(move |_, _, _, painter| {
                if placement == Backdrop::AnotherSlot {
                    draw_panel(painter, panel);
                }
            });
        let mut harness = TestHarness::create_with_size(
            test_property_set(),
            root.prepare().with_tag(tag),
            (200, 150),
        );
        assert!(damage(&mut harness).is_empty());
        harness.edit_widget(tag, |mut root| {
            root.widget.state.0 = BLUE;
            root.ctx.request_pre_paint();
        });
        let changed = damage(&mut harness);
        let rects = assert_region(&changed);
        if placement == Backdrop::InsideClippedGroup {
            assert_eq!(rects, [panel]);
        } else {
            assert_eq!(rects.len(), 2);
            assert!(rects.contains(&source));
        }
        assert!(rects.contains(&panel));
        assert!(damage(&mut harness).is_empty());
    }
}

#[test]
fn resize_scale_and_theme_changes_are_full() {
    let mut harness =
        TestHarness::create_with_size(test_property_set(), colored_box(RED), (200, 100));
    assert!(damage(&mut harness).is_empty());

    harness.process_window_event(WindowEvent::Resize(PhysicalSize::new(240, 120)));
    assert_eq!(damage(&mut harness), Damage::Full);
    assert!(damage(&mut harness).is_empty());

    harness.process_window_event(WindowEvent::Rescale(2.0));
    assert_eq!(damage(&mut harness), Damage::Full);
    assert!(damage(&mut harness).is_empty());

    harness.set_default_properties(Arc::new(test_property_set()));
    assert_eq!(damage(&mut harness), Damage::Full);
    assert!(damage(&mut harness).is_empty());
}

#[test]
fn damage_covering_most_of_the_window_is_full() {
    let tag = WidgetTag::unique();
    let big = NewWidget::new(SizedBox::empty().width(190.px()).height(90.px()))
        .with_props(Background::Color(RED))
        .with_tag(tag);
    let mut harness = TestHarness::create_with_size(test_property_set(), big, (200, 100));
    harness.edit_widget(tag, |mut widget| {
        widget.insert_prop(Background::Color(BLUE));
    });
    assert_eq!(damage(&mut harness), Damage::Full);
}

// --- MARK: REPAINT

fn three_boxes(tags: [WidgetTag<SizedBox>; 3]) -> NewWidget<Flex> {
    NewWidget::new(
        Flex::row()
            .with_fixed(colored_box(RED).with_tag(tags[0]))
            .with_fixed(colored_box(GREEN).with_tag(tags[1]))
            .with_fixed(colored_box(BLUE).with_tag(tags[2])),
    )
}

#[test]
fn repaint_damage_is_bounded_by_the_widget() {
    let tags = [
        WidgetTag::unique(),
        WidgetTag::unique(),
        WidgetTag::unique(),
    ];
    let mut harness =
        TestHarness::create_with_size(test_property_set(), three_boxes(tags), (300, 100));
    let target = window_rect(&harness, tags[1]);

    harness.edit_widget(tags[1], |mut widget| {
        widget.insert_prop(Background::Color(ORANGE));
    });
    let damage = damage(&mut harness);
    let rects = assert_region(&damage);
    assert!(!rects.is_empty());
    for rect in rects {
        assert_contains(target, *rect);
    }
    assert_contains(damage.bounds(target).unwrap(), target);
}

#[test]
fn identical_repaint_has_no_damage() {
    let tags = [
        WidgetTag::unique(),
        WidgetTag::unique(),
        WidgetTag::unique(),
    ];
    let mut harness =
        TestHarness::create_with_size(test_property_set(), three_boxes(tags), (300, 100));
    harness.edit_widget(tags[1], |mut widget| {
        widget.ctx.request_paint_only();
    });
    assert!(damage(&mut harness).is_empty());
}

#[test]
fn paint_outside_the_layout_box_is_damaged() {
    // The child paints 30px beyond its 10x10 border box without declaring paint insets.
    let tag = WidgetTag::unique();
    let child = NewWidget::new(
        ModularWidget::new(GREEN)
            .measure_fn(|_, _, _, _, _, _| 10.px())
            .paint_fn(|color, _, _, painter| {
                painter.fill_rect(Rect::new(-30., -30., 40., 40.), *color);
            }),
    )
    .with_tag(tag);
    let parent = NewWidget::new(Flex::row().with_fixed_spacer(60.px()).with_fixed(child));
    let mut harness = TestHarness::create_with_size(test_property_set(), parent, (200, 100));
    let border_box = window_rect(&harness, tag);

    harness.edit_widget(tag, |mut widget| {
        widget.widget.state = RED;
        widget.ctx.request_paint_only();
    });
    let damage = damage(&mut harness);
    let painted = Rect::new(-30., -30., 40., 40.) + border_box.origin().to_vec2();
    assert_contains(
        damage.bounds(window_bounds(&mut harness)).unwrap(),
        painted.intersect(window_bounds(&mut harness)),
    );
}

#[test]
fn a_change_that_is_clipped_away_damages_nothing() {
    let tag = WidgetTag::unique();
    // A clip in a clip, between two pixels.
    let inner = Portal::new(colored_box(RED).with_tag(tag)).prepare();
    let inner = inner.with_transform(Affine::translate((0., 0.4)));
    let mut column = Flex::column().with_fixed_spacer(100.px());
    column = column.with_fixed(inner);
    let portal = NewWidget::new(Portal::new(NewWidget::new(column)));
    let portal = NewWidget::new(SizedBox::new(portal).width(80.px()).height(60.px()));
    let root = NewWidget::new(Flex::column().with_fixed(portal));
    let mut harness = TestHarness::create_with_size(test_property_set(), root, (300, 200));
    harness.edit_widget(tag, |mut widget| {
        widget.insert_prop(Background::Color(BLUE));
    });
    let damage = damage(&mut harness);
    assert!(damage.is_empty(), "{damage:?}");
}

// --- MARK: GEOMETRY

struct ChildAndPos {
    child: WidgetPod<dyn Widget>,
    pos: Point,
}

fn positioned(child: NewWidget<impl Widget + ?Sized>) -> ModularWidget<ChildAndPos> {
    ModularWidget::new(ChildAndPos {
        child: child.erased().to_pod(),
        pos: Point::new(10., 10.),
    })
    .layout_fn(|state, ctx, _, size| {
        let child_size = ctx.compute_size(&mut state.child, SizeDef::fit(size), size.into());
        ctx.run_layout(&mut state.child, child_size);
        ctx.place_child(&mut state.child, state.pos);
    })
    .register_children_fn(|state, ctx| ctx.register_child(&mut state.child))
    .children_fn(|state| ChildrenIds::from_slice(&[state.child.id()]))
}

#[test]
fn moved_widget_damages_old_and_new_rects() {
    let child_tag = WidgetTag::unique();
    let parent_tag = WidgetTag::unique();
    let parent =
        NewWidget::new(positioned(colored_box(RED).with_tag(child_tag))).with_tag(parent_tag);
    let mut harness = TestHarness::create_with_size(test_property_set(), parent, (300, 200));
    let old = window_rect(&harness, child_tag);

    harness.edit_widget(parent_tag, |mut parent| {
        parent.widget.state.pos = Point::new(200., 120.);
        parent.ctx.request_layout();
    });
    let new = window_rect(&harness, child_tag);
    assert_ne!(old, new);

    let damage = damage(&mut harness);
    let rects = assert_region(&damage);
    assert!(
        rects.iter().any(|rect| rect.contains_rect(old)),
        "{rects:?}"
    );
    assert!(
        rects.iter().any(|rect| rect.contains_rect(new)),
        "{rects:?}"
    );
    // The space between them is not repainted.
    let between = Point::new(120., 90.);
    assert!(
        !rects.iter().any(|rect| rect.contains(between)),
        "{rects:?}"
    );
}

#[test]
fn scrolling_damages_the_viewport() {
    let portal_tag = WidgetTag::unique();
    let mut column = Flex::column();
    for i in 0..20 {
        let color = [RED, GREEN, BLUE, ORANGE][i % 4];
        column = column.with_fixed(colored_box(color));
    }
    let portal = NewWidget::new(Portal::new(NewWidget::new(column))).with_tag(portal_tag);
    let root = NewWidget::new(
        Flex::row()
            .with_fixed_spacer(30.px())
            .with_fixed(NewWidget::new(
                SizedBox::new(portal).width(80.px()).height(120.px()),
            )),
    );
    let mut harness = TestHarness::create_with_size(test_property_set(), root, (300, 200));
    let viewport = window_rect(&harness, portal_tag);

    harness.edit_widget(portal_tag, |mut portal| {
        Portal::set_viewport_pos(&mut portal, Point::new(0., 70.));
    });
    let damage = damage(&mut harness);
    let bounds = damage.bounds(window_bounds(&mut harness)).unwrap();
    assert_contains(viewport, bounds);
    // Content moved under the whole viewport.
    assert!(
        bounds.area() >= viewport.area() * 0.9,
        "{bounds:?} vs {viewport:?}"
    );
}

#[test]
fn removed_added_and_stashed_widgets_are_damaged() {
    let stack_tag = WidgetTag::unique();
    let first = WidgetTag::unique();
    let second = WidgetTag::unique();
    let stack = NewWidget::new(
        IndexedStack::new()
            .with(colored_box(RED).with_tag(first))
            .with(colored_box(BLUE).with_tag(second)),
    )
    .with_tag(stack_tag);
    let flex_tag = WidgetTag::unique();
    let removed = WidgetTag::unique();
    let flex = NewWidget::new(
        Flex::row()
            .with_fixed(stack)
            .with_fixed_spacer(100.px())
            .with_fixed(colored_box(GREEN).with_tag(removed)),
    )
    .with_tag(flex_tag);
    let mut harness = TestHarness::create_with_size(test_property_set(), flex, (300, 100));
    let shown = window_rect(&harness, first);

    // Switching the active child stashes one and unstashes the other at the same place.
    harness.edit_widget(stack_tag, |mut stack| {
        IndexedStack::set_active_child(&mut stack, 1);
    });
    let damage_after_switch = damage(&mut harness);
    let bounds = damage_after_switch
        .bounds(window_bounds(&mut harness))
        .unwrap();
    assert_contains(bounds, shown);

    let gone = window_rect(&harness, removed);
    harness.edit_widget(flex_tag, |mut flex| {
        Flex::remove(&mut flex, 2);
    });
    let damage_after_remove = damage(&mut harness);
    let bounds = damage_after_remove
        .bounds(window_bounds(&mut harness))
        .unwrap();
    assert_contains(bounds, gone);
    assert!(!bounds.contains(shown.center()));

    harness.edit_widget(flex_tag, |mut flex| {
        Flex::add_fixed(&mut flex, colored_box(PURPLE));
    });
    let damage_after_add = damage(&mut harness);
    let bounds = damage_after_add
        .bounds(window_bounds(&mut harness))
        .unwrap();
    assert_contains(bounds, gone);
}

#[test]
fn reordered_children_damage_their_parent() {
    let stack_tag = WidgetTag::unique();
    let small = NewWidget::new(SizedBox::empty().width(20.px()).height(20.px()))
        .with_props(Background::Color(BLUE));
    let stack = NewWidget::new(
        ZStack::new()
            .with(colored_box(RED), UnitPoint::CENTER)
            .with(small, UnitPoint::CENTER),
    )
    .with_tag(stack_tag);
    let mut harness = TestHarness::create_with_size(test_property_set(), stack, (200, 200));
    let stack_rect = window_rect(&harness, stack_tag);

    harness.edit_widget(stack_tag, |mut stack| {
        ZStack::swap(&mut stack, 0, 1);
    });
    let damage = damage(&mut harness);
    let bounds = damage.bounds(window_bounds(&mut harness)).unwrap();
    assert_contains(
        bounds,
        stack_rect.intersect(Rect::new(80., 80., 120., 120.)),
    );
}

#[test]
fn subwindows_damage_their_content() {
    let mut harness =
        TestHarness::create_with_size(test_property_set(), colored_box(RED), (300, 200));
    let subwindow = SubwindowId::next();
    harness
        .render_root()
        .add_subwindow(subwindow, colored_box(GREEN), Point::new(150., 100.));
    let added = damage(&mut harness);
    let bounds = added.bounds(window_bounds(&mut harness)).unwrap();
    assert_contains(bounds, Rect::new(150., 100., 190., 140.));
    assert!(!bounds.contains(Point::new(20., 20.)));

    harness
        .render_root()
        .reposition_subwindow(subwindow, Point::new(200., 20.));
    let moved = damage(&mut harness);
    let bounds = moved.bounds(window_bounds(&mut harness)).unwrap();
    assert_contains(bounds, Rect::new(150., 100., 190., 140.));
    assert_contains(bounds, Rect::new(200., 20., 240., 60.));

    harness.render_root().remove_subwindow(subwindow);
    let removed = damage(&mut harness);
    let bounds = removed.bounds(window_bounds(&mut harness)).unwrap();
    assert_contains(bounds, Rect::new(200., 20., 240., 60.));
}

// --- MARK: TEXT

macro_rules! font {
    ($path:literal) => {
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/resources/fonts/",
            $path
        ))
    };
}
const NOTO_SANS_ARABIC: &[u8] = font!("noto_sans_arabic/NotoSansArabic-Subset.ttf");
const NOTO_SANS_MATH: &[u8] = font!("noto_sans_math/NotoSansMath-Subset.ttf");
const GEIST_MONO: &[u8] = font!("geist_mono/GeistMono-Subset.otf");

const REGULAR: &[i16] = &[];
/// The largest of the font's weights, in the units of 2.14 bits that variations have.
const BLACK: &[i16] = &[1 << 14];

#[derive(Clone, Copy)]
struct TestGlyph {
    font: &'static [u8],
    variation: &'static [i16],
    id: u32,
    /// Where it is, in ems from its origin.
    bounds: Rect,
}

/// Glyphs that are larger than most.
const LARGE_GLYPHS: [TestGlyph; 4] = [
    // ﷽
    TestGlyph {
        font: NOTO_SANS_ARABIC,
        variation: REGULAR,
        id: 2,
        bounds: Rect::new(0.008, -0.784, 9.747, 0.322),
    },
    TestGlyph {
        font: NOTO_SANS_ARABIC,
        variation: BLACK,
        id: 2,
        bounds: Rect::new(0.012, -0.913, 11.572, 0.338),
    },
    // `⟨` around something tall
    TestGlyph {
        font: NOTO_SANS_MATH,
        variation: REGULAR,
        id: 1,
        bounds: Rect::new(0.08, -3.104, 0.883, 2.548),
    },
    // The line in the middle of `--->`
    TestGlyph {
        font: GEIST_MONO,
        variation: REGULAR,
        id: 1,
        bounds: Rect::new(-1.738, -0.3, 0.5, -0.29),
    },
];

fn paint_glyph(glyph: TestGlyph, origin: Point) -> impl Fn(&mut Painter<'_>, Color) + 'static {
    let font = FontData::new(Blob::new(Arc::new(glyph.font)), 0);
    let (x, y) = (origin.x as f32, origin.y as f32);
    move |painter, color| {
        painter
            .glyphs(&font, color)
            .font_size(20.)
            .normalized_coords(glyph.variation)
            .fill_glyphs([Glyph { id: glyph.id, x, y }]);
    }
}

fn repainted_glyph_damage(glyph: TestGlyph, origin: Point) -> Rect {
    let paint = paint_glyph(glyph, origin);
    let tag = WidgetTag::unique();
    let widget =
        ModularWidget::new(GREEN).paint_fn(move |color, _, _, painter| paint(painter, *color));
    let widget = NewWidget::new(widget).with_tag(tag);
    let mut harness = TestHarness::create_with_size(test_property_set(), widget, (400, 200));
    let _ = damage(&mut harness);
    harness.edit_widget(tag, |mut widget| {
        widget.widget.state = RED;
        widget.ctx.request_paint_only();
    });
    let window = window_bounds(&mut harness);
    damage(&mut harness).bounds(window).unwrap()
}

#[test]
fn a_large_glyph_damages_all_of_itself() {
    let origin = Point::new(50., 80.);
    for glyph in LARGE_GLYPHS {
        let bounds = glyph.bounds.scale_from_origin(20.) + origin.to_vec2();
        assert_contains(repainted_glyph_damage(glyph, origin), bounds);
    }
}

#[test]
fn a_letter_in_a_font_with_a_large_glyph_damages_no_more_than_in_others() {
    for variation in [REGULAR, BLACK] {
        let alef = TestGlyph {
            font: NOTO_SANS_ARABIC,
            variation,
            id: 1,
            bounds: Rect::ZERO,
        };
        let damaged = repainted_glyph_damage(alef, Point::new(50., 60.));
        assert!(damaged.width() <= 80., "{damaged:?}");
    }
}

#[test]
fn a_large_glyph_is_kept_wherever_it_shows() {
    let is_kept = |glyph, region| {
        let mut scene = Scene::new();
        let mut sink = CullingSink::new(&mut scene, region);
        paint_glyph(glyph, Point::ZERO)(&mut Painter::new(&mut sink), RED);
        !scene.commands().is_empty()
    };
    for glyph in LARGE_GLYPHS {
        let Rect { x0, y0, x1, y1 } = glyph.bounds.scale_from_origin(20.);
        assert!(is_kept(glyph, Rect::new(x0, y0, x0 + 1., y1)));
        assert!(is_kept(glyph, Rect::new(x1 - 1., y0, x1, y1)));
        assert!(is_kept(glyph, Rect::new(x0, y0, x1, y0 + 1.)));
        assert!(is_kept(glyph, Rect::new(x0, y1 - 1., x1, y1)));
        assert!(!is_kept(glyph, Rect::new(300., y0, 301., y1)));
    }
}

#[test]
fn typing_and_caret_blink_damage_little() {
    let area_tag = WidgetTag::unique();
    let text = "The quick brown fox\njumps over the lazy dog\nand keeps on running\n";
    let area = NewWidget::new(TextArea::new_editable(&text.repeat(4))).with_tag(area_tag);
    let mut harness = TestHarness::create_with_size(
        test_property_set(),
        NewWidget::new(SizedBox::new(area).width(400.px()).height(300.px())),
        (400, 300),
    );
    harness.focus_on(area_tag);
    let _ = damage(&mut harness);
    let area_rect = window_rect(&harness, area_tag);

    harness.keyboard_type_chars("x");
    let typed = damage(&mut harness);
    let bounds = typed.bounds(area_rect).unwrap();
    assert_contains(area_rect, bounds);
    assert!(
        bounds.area() < area_rect.area() / 4.,
        "typing one character damaged {bounds:?} of {area_rect:?}"
    );

    // Let the caret blink off, then on.
    for _ in 0..4 {
        harness.animate_ms(600);
        let blink = damage(&mut harness);
        if let Some(bounds) = blink.bounds(area_rect) {
            assert!(bounds.width() < 40., "caret blink damaged {bounds:?}");
        }
    }
}
