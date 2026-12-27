// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use crate::core::{NewWidget, Widget, WidgetTag, WindowEvent};
use crate::dpi::PhysicalSize;
use crate::kurbo::{Point, Rect};
use crate::layout::AsUnit;
use crate::palette::css::{BLACK, BLUE, GREEN};
use crate::properties::types::CrossAxisAlignment;
use crate::properties::{Background, BorderColor, BorderWidth, Gap, Padding};
use crate::testing::{Record, TestHarness, TestHarnessParams, TestWidgetExt};
use crate::theme::test_property_set;
use crate::widgets::{Flex, Portal, SizedBox};

const SCALES: [f64; 6] = [1., 1.07, 1.25, 1.5, 1.75, 2.];

fn at_scale<W: Widget>(root: NewWidget<W>, scale: f64) -> TestHarness<W> {
    let params = TestHarnessParams::default()
        .with_size((120, 120))
        .with_scale(scale)
        .with_background(BLACK);
    TestHarness::create_with(test_property_set(), root, params)
}

/// The widget's border-box in the window's device pixels.
fn device_box<W: Widget>(harness: &TestHarness<impl Widget>, tag: WidgetTag<W>) -> Rect {
    let widget = harness.get_widget(tag);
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
