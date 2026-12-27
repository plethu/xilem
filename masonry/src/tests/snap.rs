// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::collections::HashSet;

use crate::core::{NewWidget, Widget, WidgetId, WidgetMut, WidgetTag, WindowEvent};
use crate::dpi::PhysicalSize;
use crate::kurbo::{Axis, Point, Rect, Vec2};
use crate::layout::AsUnit;
use crate::palette::css::{BLACK, BLUE, GREEN, RED};
use crate::peniko::Color;
use crate::properties::types::CrossAxisAlignment;
use crate::properties::{Background, BorderColor, BorderWidth, Dimensions, Gap, Padding};
use crate::testing::{Record, TestHarness, TestHarnessParams, TestWidgetExt};
use crate::theme::test_property_set;
use crate::widgets::{
    Checkbox, CollapsePanel, Divider, Flex, Portal, ProgressBar, ScrollBar, SizedBox, Slider,
    Split, StepInput, Switch, TextInput, VirtualScroll, VirtualScrollAction,
    VirtualScrollFetchAction,
};

const SCALES: [f64; 6] = [1., 1.07, 1.25, 1.5, 1.75, 2.];

/// Whether there are pixels to look at. Without, every picture is a single white one.
fn has_pixels() -> bool {
    !std::env::var("SKIP_RENDER_TESTS").is_ok_and(|it| !it.is_empty())
}

fn at_scale<W: Widget>(root: NewWidget<W>, scale: f64) -> TestHarness<W> {
    let params = TestHarnessParams::default()
        .with_size((120, 120))
        .with_scale(scale)
        .with_background(BLACK);
    TestHarness::create_with(test_property_set(), root, params)
}

/// The widget's border-box in the window's device pixels.
fn device_box<W: Widget>(harness: &TestHarness<impl Widget>, tag: WidgetTag<W>) -> Rect {
    device_box_of(harness, harness.get_widget(tag).id())
}

fn device_box_of(harness: &TestHarness<impl Widget>, id: WidgetId) -> Rect {
    let widget = harness.get_widget_with_id(id);
    let ctx = widget.ctx();
    let corner = |point| (ctx.to_window(point).to_vec2() * ctx.scale_factor()).to_point();
    let border_box = ctx.border_box();
    Rect::from_points(
        corner(border_box.origin()),
        corner(Point::new(border_box.x1, border_box.y1)),
    )
}

fn padded(child: NewWidget<impl Widget>, padding: f64) -> NewWidget<SizedBox> {
    SizedBox::new(child)
        .prepare()
        .with_props(Padding::all(padding.px()))
}

#[test]
fn edges_in_line_share_a_pixel_at_any_depth() {
    for scale in SCALES {
        let (deep, shallow) = (WidgetTag::unique(), WidgetTag::unique());
        let content = |tag| {
            SizedBox::empty()
                .size(20.px(), 10.px())
                .prepare()
                .with_tag(tag)
        };
        let nested = padded(padded(padded(content(deep), 3.), 3.), 3.);
        let root = Flex::column()
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .with_fixed(nested)
            .with_fixed(padded(content(shallow), 9.))
            .prepare();
        let harness = at_scale(root, scale);

        let (deep, shallow) = (device_box(&harness, deep), device_box(&harness, shallow));
        assert!(
            (deep.x0 - shallow.x0).abs() < 1e-6,
            "{scale}: {deep} {shallow}"
        );
        assert!(
            (deep.x1 - shallow.x1).abs() < 1e-6,
            "{scale}: {deep} {shallow}"
        );
        assert!((deep.x0 - deep.x0.round()).abs() < 1e-6, "{scale}: {deep}");
    }
}

/// The top of the first of a column of bordered rows, and the bottom of every row.
fn row_edges(scale: f64) -> Vec<f64> {
    let tags: Vec<_> = (0..12).map(|_| WidgetTag::unique()).collect();
    let mut column = Flex::column().cross_axis_alignment(CrossAxisAlignment::Start);
    for tag in &tags {
        let row = SizedBox::new(SizedBox::empty().size(30.px(), 9.px()).prepare())
            .prepare()
            .with_tag(*tag)
            .with_props((BorderWidth::all(1.px()), Padding::all(3.px())));
        column = column.with_fixed(row);
    }
    let harness = at_scale(column.prepare().with_props(Gap::ZERO), scale);
    let rows: Vec<_> = tags.iter().map(|tag| device_box(&harness, *tag)).collect();
    let bottoms = rows.iter().map(|row| row.y1);
    std::iter::once(rows[0].y0).chain(bottoms).collect()
}

#[test]
fn rows_with_borders_do_not_creep() {
    for scale in SCALES {
        let edges = row_edges(scale);
        // Rounding is done once for each edge, so it never adds up from row to row.
        let height = 17. * scale;
        for (row, edge) in edges.iter().enumerate() {
            let exact = row as f64 * height;
            assert!((edge - exact).abs() <= 0.5 + 1e-3, "{scale}: {edges:?}");
        }
    }
}

#[test]
fn whole_units_stay_where_they_are_at_whole_scales() {
    for scale in [1., 2.] {
        let expected: Vec<_> = (0..=12).map(|row| f64::from(row) * 17. * scale).collect();
        assert_eq!(row_edges(scale), expected);
    }
}

#[test]
fn padded_content_lines_up_whatever_border_is_around_it() {
    for scale in SCALES {
        let content_from_left = |border: f64| {
            let tag = WidgetTag::unique();
            let content = SizedBox::empty().size(9.px(), 9.px()).prepare();
            let root = SizedBox::new(content.with_tag(tag)).prepare().with_props((
                BorderWidth::all(border.px()),
                Padding::all((18. - border).px()),
            ));
            device_box(&at_scale(root, scale), tag).x0
        };
        for border in [0.5, 1., 2., 3.3, 4.] {
            assert_eq!(
                content_from_left(border),
                content_from_left(0.),
                "{border} at {scale}"
            );
        }
    }
}

#[test]
fn a_child_that_fills_its_parent_leaves_the_border_free() {
    if !has_pixels() {
        return;
    }
    for scale in SCALES {
        for top in [0., 1., 2., 3.] {
            let child = SizedBox::empty()
                .prepare()
                .with_props((Background::Color(GREEN), Dimensions::MAX));
            let card = SizedBox::new(child)
                .size(21.px(), 11.px())
                .prepare()
                .with_props((
                    BorderColor::new(RED),
                    BorderWidth::all(1.px()),
                    Background::Color(BLUE),
                ));
            let root = Flex::column()
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .with_fixed_spacer(top.px())
                .with_fixed(card)
                .prepare()
                .with_props(Gap::ZERO);
            let image = at_scale(root, scale).render();

            let mut runs: Vec<(Color, usize)> = Vec::new();
            for y in 0..40 {
                let [r, g, b, a] = image.get_pixel(10, y).0;
                let color = Color::from_rgba8(r, g, b, a);
                match runs.last_mut() {
                    Some((last, count)) if *last == color => *count += 1,
                    _ => runs.push((color, 1)),
                }
            }
            runs.retain(|(color, _)| *color != BLACK);
            let border = (scale + 1e-6).round().max(1.) as usize;
            let colors: Vec<_> = runs.iter().map(|(color, _)| *color).collect();
            assert_eq!(colors, [RED, GREEN, RED], "{scale}, {top} from the top");
            assert_eq!((runs[0].1, runs[2].1), (border, border), "{scale} {top}");
        }
    }
}

#[test]
fn a_new_scale_keeps_the_scroll_position() {
    let tag = WidgetTag::unique();
    let content = SizedBox::empty().size(100.px(), 2000.px()).prepare();
    let root = Portal::new(content).prepare().with_tag(tag);
    let params = TestHarnessParams::default()
        .with_size((200, 300))
        .with_scale(2.);
    let mut harness = TestHarness::create_with(test_property_set(), root, params);
    // The end of the content, which the old size at the new scale would not reach.
    harness.edit_widget(tag, |mut portal| {
        Portal::set_viewport_pos(&mut portal, Point::new(0., 1700.));
    });

    harness.process_window_event(WindowEvent::Rescale(1.));
    harness.process_window_event(WindowEvent::Resize(PhysicalSize::new(200, 300)));

    let portal = harness.get_widget(tag);
    assert_eq!(portal.inner().get_viewport_pos().y, 1700.);
}

#[test]
fn a_new_scale_without_a_new_size_takes_effect_at_the_next_redraw() {
    let tag = WidgetTag::unique();
    let root = padded(
        SizedBox::empty()
            .size(10.3.px(), 10.3.px())
            .prepare()
            .with_tag(tag),
        1.1,
    );
    let mut harness = at_scale(root, 1.);
    harness.process_window_event(WindowEvent::Rescale(1.5));
    let _ = harness.redraw();
    let device = device_box(&harness, tag);
    assert!((device.x0 - 2.).abs() < 1e-6, "{device}");
    assert!((device.x1 - device.x1.round()).abs() < 1e-6, "{device}");
}

#[test]
fn a_widget_that_only_moves_is_not_laid_out() {
    for scale in SCALES {
        let (spacer, child) = (WidgetTag::unique(), WidgetTag::unique());
        let moved = padded(
            SizedBox::empty()
                .size(10.px(), 10.px())
                .record()
                .prepare()
                .with_tag(child),
            1.3,
        );
        let root = Flex::column()
            .with_fixed(
                SizedBox::empty()
                    .size(10.px(), 1.px())
                    .prepare()
                    .with_tag(spacer),
            )
            .with_fixed(moved)
            .prepare();
        let mut harness = at_scale(root, scale);
        let before = device_box(&harness, child);
        harness.flush_records_of(child);

        for height in 2..40 {
            harness.edit_widget(spacer, |mut spacer| {
                SizedBox::set_height(&mut spacer, height.px());
            });
        }

        let after = device_box(&harness, child);
        assert!((after.y0 - before.y0 - 38. * scale).abs() < 1., "{scale}");
        let layouts = harness
            .take_records_of(child)
            .into_iter()
            .filter(|record| matches!(record, Record::Layout(_)))
            .count();
        assert_eq!(layouts, 0, "{scale}");
    }
}

#[test]
fn a_moved_widget_looks_as_if_it_had_always_been_there() {
    let column = |spacer: NewWidget<SizedBox>| {
        let card = SizedBox::empty()
            .size(20.px(), 11.px())
            .prepare()
            .with_props((
                Background::Color(GREEN),
                BorderColor::new(BLUE),
                BorderWidth::all(1.px()),
            ));
        Flex::column()
            .with_fixed(spacer)
            .with_fixed(padded(card, 1.3))
            .prepare()
            .with_props(Gap::ZERO)
    };
    for scale in SCALES {
        let tag = WidgetTag::unique();
        let spacer = |height: f64| SizedBox::empty().size(20.px(), height.px()).prepare();
        let mut moved = at_scale(column(spacer(10.).with_tag(tag)), scale);
        let _ = moved.render();
        moved.edit_widget(tag, |mut spacer| {
            SizedBox::set_height(&mut spacer, 11.px());
        });
        let mut fresh = at_scale(column(spacer(11.)), scale);
        assert!(moved.render() == fresh.render(), "{scale}");
    }
}

#[test]
fn scrolled_to_the_end_the_content_ends_where_the_view_does() {
    for scale in SCALES {
        for (top, view) in [(0., 40.), (1., 41.), (2., 43.), (3., 42.)] {
            for length in [90., 91., 92., 93.] {
                let (portal_tag, content_tag) = (WidgetTag::unique(), WidgetTag::unique());
                let content = SizedBox::empty()
                    .size(10.px(), length.px())
                    .prepare()
                    .with_tag(content_tag);
                let portal = Portal::new(content).prepare().with_tag(portal_tag);
                let root = Flex::column()
                    .with_fixed_spacer(top.px())
                    .with_fixed(SizedBox::new(portal).size(30.px(), view.px()).prepare())
                    .prepare()
                    .with_props(Gap::ZERO);
                let mut harness = at_scale(root, scale);
                harness.edit_widget(portal_tag, |mut portal| {
                    Portal::set_viewport_pos(&mut portal, Point::new(0., f64::from(u16::MAX)));
                });
                let view = device_box(&harness, portal_tag);
                let content = device_box(&harness, content_tag);
                assert!(
                    (view.y1 - content.y1).abs() < 1e-6,
                    "{scale}: {view} {content}"
                );
                assert!(
                    (content.y1 - content.y1.round()).abs() < 1e-6,
                    "{scale}: {content}"
                );
            }
        }
    }
}

/// Adds and removes the rows that a [`VirtualScroll`] asks for.
fn load_rows(harness: &mut TestHarness<VirtualScroll>, height: f64) {
    fn load(
        mut scroll: WidgetMut<'_, VirtualScroll>,
        action: &VirtualScrollFetchAction,
        height: f64,
    ) {
        VirtualScroll::will_handle_action(&mut scroll, action);
        for idx in action.old_active().clone() {
            if !action.target().contains(&idx) {
                VirtualScroll::remove_child(&mut scroll, idx);
            }
        }
        for idx in action.target().clone() {
            if !action.old_active().contains(&idx) {
                let row = SizedBox::empty().size(40.px(), height.px()).prepare();
                VirtualScroll::add_child(&mut scroll, idx, row.erased());
            }
        }
    }
    while let Some((action, _)) = harness.pop_action::<VirtualScrollAction>() {
        if let VirtualScrollAction::Fetch(action) = action {
            harness.edit_root_widget(|scroll| load(scroll, &action, height));
        }
    }
}

#[test]
fn rows_that_scroll_together_stay_together() {
    for scale in SCALES {
        for height in [20., 21., 17.3] {
            let mut harness = at_scale(VirtualScroll::new(0, 20).prepare(), scale);
            load_rows(&mut harness, height);
            harness.mouse_move((10., 10.));
            // Past the end, where the last row ends with the view.
            for step in 0..300 {
                harness.mouse_wheel(Vec2::new(0., -1.3));
                load_rows(&mut harness, height);
                let ids = harness.root_widget().children_ids();
                let rows: Vec<_> = ids.iter().map(|id| device_box_of(&harness, *id)).collect();
                for pair in rows.windows(2) {
                    let apart = pair[1].y0 - pair[0].y1;
                    assert!(apart.abs() < 1e-6, "{height} at {scale}, {step}: {rows:?}");
                }
            }
            let last = *harness.root_widget().children_ids().last().unwrap();
            let end = device_box_of(&harness, last).y1;
            let view = device_box_of(&harness, harness.root_id()).y1;
            assert!(
                (end - view).abs() < 1e-6,
                "{height} at {scale}: {end} {view}"
            );
        }
    }
}

#[test]
fn scrolled_to_the_end_stays_there_when_the_view_moves() {
    for scale in SCALES {
        let [spacer, portal, content] = [0, 1, 2].map(|_| WidgetTag::unique());
        let content_box = SizedBox::empty().size(10.px(), 91.px()).prepare();
        let view = Portal::new(content_box.with_tag(content)).prepare();
        let root = Flex::column()
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .with_fixed(SizedBox::empty().prepare().with_tag(spacer))
            .with_fixed(
                SizedBox::new(view)
                    .size(30.px(), 40.3.px())
                    .prepare()
                    .with_tag(portal),
            )
            .prepare()
            .with_props(Gap::ZERO);
        let mut harness = at_scale(root, scale);
        harness.mouse_move((5., 20.));
        harness.mouse_wheel(Vec2::new(0., -500.));
        for step in 0..20 {
            harness.edit_widget(spacer, |mut spacer| {
                SizedBox::set_height(&mut spacer, (f64::from(step) * 0.13).px());
            });
            let (view, content) = (device_box(&harness, portal), device_box(&harness, content));
            let apart = view.y1 - content.y1;
            assert!(apart.abs() < 1e-6, "{scale}, {step}: {view} {content}");
        }
    }
}

#[test]
fn a_clip_ends_on_device_pixels() {
    for scale in SCALES {
        for top in [0.3, 1., 1.4, 2.7] {
            let tag = WidgetTag::unique();
            let content = SizedBox::empty().size(10.px(), 90.px()).prepare();
            let view = Portal::new(content).prepare().with_tag(tag);
            let root = Flex::column()
                .with_fixed_spacer(top.px())
                .with_fixed(SizedBox::new(view).size(30.px(), 40.3.px()).prepare())
                .prepare()
                .with_props(Gap::ZERO);
            let harness = at_scale(root, scale);
            let clip = harness.get_widget(tag).ctx().clip_path().unwrap();
            let border_box = harness.get_widget(tag).ctx().border_box();
            assert_eq!(clip, border_box, "{scale}, {top} from the top");
        }
    }
}

/// Moves a widget by less than a device pixel at a time, with one inside it that stays where it
/// is in its parent. The edges of both can be rounded differently each time.
#[test]
fn a_move_by_less_than_a_pixel_reaches_everything_inside() {
    for scale in SCALES {
        let [spacer, inner] = [0, 1].map(|_| WidgetTag::unique());
        let content = SizedBox::empty().size(20.px(), 10.2.px()).prepare();
        let moved = padded(content.with_tag(inner), 1.3);
        let root = |height: f64, moved| {
            let spacer_box = SizedBox::empty().size(1.px(), height.px()).prepare();
            Flex::column()
                .with_fixed(spacer_box.with_tag(spacer))
                .with_fixed(moved)
                .prepare()
                .with_props(Gap::ZERO)
        };
        let mut harness = at_scale(root(0., moved), scale);
        let _ = harness.redraw();
        for step in 1..40 {
            let height = f64::from(step) * 0.07;
            harness.edit_widget(spacer, |mut spacer| {
                SizedBox::set_height(&mut spacer, height.px());
            });
            let _ = harness.redraw();
            let moved = device_box(&harness, inner);

            let top = ((height + 1.3) * scale + 0.5 + 1e-6).floor();
            let bottom = ((height + 11.5) * scale + 0.5 + 1e-6).floor();
            assert!((moved.y0 - top).abs() < 1e-6, "{scale}, {height}: {moved}");
            assert!(
                (moved.y1 - bottom).abs() < 1e-6,
                "{scale}, {height}: {moved}"
            );

            let node = harness.access_node(inner).unwrap();
            let told = node.bounding_box().unwrap();
            assert!((told.y0 - top).abs() < 1e-6, "{scale}, {height}: {told:?}");
            assert!(
                (told.y1 - bottom).abs() < 1e-6,
                "{scale}, {height}: {told:?}"
            );
        }
    }
}

#[test]
fn a_solid_split_bar_meets_what_is_beside_it() {
    if !has_pixels() {
        return;
    }
    for scale in SCALES {
        for step in 0..40 {
            let side = || {
                SizedBox::empty()
                    .prepare()
                    .with_props((Background::Color(GREEN), Dimensions::MAX))
            };
            let split = Split::new(side(), side())
                .split_fraction(0.2 + f64::from(step) * 0.013)
                .bar_thickness(5.px())
                .solid_bar(true)
                .prepare();
            let image = at_scale(split, scale).render();
            let row: Vec<_> = (0..image.width())
                .map(|x| image.get_pixel(x, 20).0)
                .collect();
            // Two children and the bar.
            assert_eq!(row.chunk_by(|a, b| a == b).count(), 3, "{scale}, {step}");
        }
    }
}

#[test]
fn a_border_is_at_least_one_device_pixel() {
    if !has_pixels() {
        return;
    }
    let tag = WidgetTag::unique();
    let hairline = |width: f64| {
        SizedBox::empty()
            .size(20.px(), 20.px())
            .prepare()
            .with_props((BorderColor::new(RED), BorderWidth::all(width.px())))
    };
    let mut harness = at_scale(padded(hairline(0.2).with_tag(tag), 4.), 1.25);
    assert_eq!(harness.render().get_pixel(5, 20).0, [255, 0, 0, 255]);
    let mut harness = at_scale(padded(hairline(0.), 4.), 1.25);
    assert_eq!(harness.render().get_pixel(5, 20).0, [0, 0, 0, 255]);
}

/// How many colors there are on a line across the widget, at `place` along the other axis,
/// from 0 to 1.
fn colors_across(widget: NewWidget<dyn Widget>, across: Axis, place: f64, scale: f64) -> usize {
    let tag = WidgetTag::unique();
    let framed = SizedBox::new(widget)
        .size(80.px(), 40.px())
        .prepare()
        .with_tag(tag);
    let mut harness = at_scale(padded(framed, 7.), scale);
    let area = device_box(&harness, tag);
    let image = harness.render();
    let cross = across.cross();
    let along = area.origin().get_coord(cross) + area.size().get_coord(cross) * place;
    let start = area.origin().get_coord(across);
    let length = area.size().get_coord(across);
    let colors: HashSet<_> = (0..length as u32)
        .map(|step| {
            let point = across.pack_point(start + f64::from(step), along);
            image.get_pixel(point.x as u32, point.y as u32).0
        })
        .collect();
    colors.len()
}

#[test]
fn what_widgets_paint_themselves_has_no_soft_edges() {
    if !has_pixels() {
        return;
    }
    fn count(name: &str, make: impl Fn() -> NewWidget<dyn Widget>, across: Axis, place: f64) {
        let sharp = colors_across(make(), across, place, 1.);
        assert!(sharp > 1, "{name}: nothing is painted there");
        for scale in SCALES {
            let colors = colors_across(make(), across, place, scale);
            assert_eq!(colors, sharp, "{name} at {scale}");
        }
    }
    let empty = || SizedBox::empty().prepare();
    let (x, y) = (Axis::Horizontal, Axis::Vertical);

    // Each place is one that only straight edges cross.
    count(
        "checkbox",
        || Checkbox::new(false, "").prepare().erased(),
        y,
        0.1,
    );
    count(
        "slider",
        || Slider::new(0., 1., 0.).prepare().erased(),
        y,
        0.75,
    );
    count("switch", || Switch::new(false).prepare().erased(), y, 0.5);
    count(
        "progress bar",
        || ProgressBar::new(Some(1.)).prepare().erased(),
        y,
        0.2,
    );
    count(
        "divider",
        || Divider::horizontal().prepare().erased(),
        y,
        0.5,
    );
    count(
        "step input",
        || StepInput::new(5, 1, 0, 10).prepare().erased(),
        x,
        0.3,
    );
    count(
        "split",
        || Split::new(empty(), empty()).prepare().erased(),
        x,
        0.5,
    );
    let panel = || {
        CollapsePanel::new(false, "", empty())
            .prepare()
            .with_props((BorderColor::new(RED), BorderWidth::all(1.px())))
            .erased()
    };
    count("collapse panel", panel, y, 0.5);
    let bar = || ScrollBar::new(y, 40., 100.).prepare().erased();
    count("scroll bar", bar, x, 0.2);
    let input = || TextInput::new("").prepare().erased();
    count("text input", input, y, 0.5);
}
