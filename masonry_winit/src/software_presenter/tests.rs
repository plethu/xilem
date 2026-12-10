// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use imaging::render::ImageRenderer;
use imaging_vello_cpu::VelloCpuRenderer;
use masonry::app::VisualLayerPlan;
use masonry::core::{NewWidget, SubwindowId, Widget, WidgetTag};
use masonry::kurbo::Point;
use masonry::layout::{AsUnit, Length};
use masonry::palette::css::{BLUE, GREEN, ORANGE, PURPLE, RED};
use masonry::peniko::Color;
use masonry::properties::Background;
use masonry::testing::{TestHarness, TestHarnessParams};
use masonry::theme::default_property_set;
use masonry::widgets::{Flex, IndexedStack, Label, Portal, SizedBox, TextArea};

use super::Presentation;
use super::framebuffer::{Framebuffer, PixelRect};
use crate::event_loop_runner::compose_layers;

const LINE: [PixelRect; 1] = [PixelRect {
    x: 256,
    y: 204,
    width: 944,
    height: 48,
}];

#[test]
fn regions_are_presented_only_where_contents_are_retained() {
    assert_eq!(
        Presentation::choose(Some(&LINE), false, true),
        Presentation::Regions(&LINE)
    );
    assert_eq!(
        Presentation::choose(Some(&LINE), false, false),
        Presentation::Full
    );
    assert_eq!(Presentation::choose(None, false, true), Presentation::Full);
}

#[test]
fn unchanged_frames_are_skipped_only_when_retained() {
    assert_eq!(
        Presentation::choose(Some(&[]), false, true),
        Presentation::Skip
    );
    // Without retained contents an expose may be hiding behind a Masonry request.
    assert_eq!(
        Presentation::choose(Some(&[]), false, false),
        Presentation::Full
    );
    // A surface that may show something else is presented in full once.
    assert_eq!(
        Presentation::choose(Some(&LINE), true, true),
        Presentation::Full
    );
}

// --- MARK: PIXELS

const BOX: Length = Length::const_px(40.);

fn colored_box(color: Color) -> NewWidget<SizedBox> {
    NewWidget::new(SizedBox::empty().width(BOX).height(BOX)).with_props(Background::Color(color))
}

/// Renders every frame both in full and limited to its damage, and compares the pixels.
struct PixelCheck {
    renderer: VelloCpuRenderer,
    incremental: Framebuffer,
    full: Framebuffer,
    partial_frames: usize,
}

impl PixelCheck {
    fn new() -> Self {
        Self {
            renderer: VelloCpuRenderer::new(1, 1).expect("a 1x1 target is within limits"),
            incremental: Framebuffer::default(),
            full: Framebuffer::default(),
            partial_frames: 0,
        }
    }

    #[track_caller]
    fn frame<W: Widget>(&mut self, harness: &mut TestHarness<W>, step: &str) {
        let (plan, _) = harness.redraw();
        let size = harness.window_size();
        let scale = harness.render_root().scale_factor();
        self.compare(&plan, (size.width, size.height), scale, step);
    }

    #[track_caller]
    fn compare(&mut self, plan: &VisualLayerPlan, size: (u32, u32), scale: f64, step: &str) {
        let physical = masonry::dpi::PhysicalSize::new(size.0, size.1);
        let scene = compose_layers(plan, Color::WHITE, physical, scale);
        let renderer: &mut dyn ImageRenderer = &mut self.renderer;
        let updated = self
            .incremental
            .render(renderer, &scene, size, scale, &plan.damage)
            .unwrap();
        if updated.is_some() {
            self.partial_frames += 1;
        }
        self.full.invalidate();
        self.full
            .render(renderer, &scene, size, scale, &plan.damage)
            .unwrap();
        for (i, (actual, expected)) in self
            .incremental
            .pixels()
            .iter()
            .zip(self.full.pixels())
            .enumerate()
        {
            assert_eq!(
                actual,
                expected,
                "{step}: pixel ({}, {}) is stale, damage {:?}",
                i as u32 % size.0,
                i as u32 / size.0,
                plan.damage
            );
        }
    }
}

#[test]
fn damage_limited_rendering_matches_full_rendering() {
    for scale in [1.0, 1.5] {
        let area_tag = WidgetTag::unique();
        let label_tag = WidgetTag::unique();
        let portal_tag = WidgetTag::unique();
        let box_tag = WidgetTag::unique();
        let stack_tag = WidgetTag::unique();
        let mut column = Flex::column();
        for i in 0..12 {
            column = column.with_fixed(NewWidget::new(Label::new(format!("Row {i}"))));
        }
        let portal = NewWidget::new(Portal::new(NewWidget::new(column))).with_tag(portal_tag);
        let stack = NewWidget::new(
            IndexedStack::new()
                .with(colored_box(RED))
                .with(colored_box(BLUE)),
        )
        .with_tag(stack_tag);
        let root = NewWidget::new(
            Flex::column()
                .with_fixed(NewWidget::new(Label::new("Status: ready")).with_tag(label_tag))
                .with_fixed(NewWidget::new(
                    Flex::row()
                        .with_fixed(NewWidget::new(
                            SizedBox::new(
                                NewWidget::new(TextArea::new_editable("Hello world\nSecond line"))
                                    .with_tag(area_tag),
                            )
                            .width(220.px())
                            .height(90.px()),
                        ))
                        .with_fixed(NewWidget::new(
                            SizedBox::new(portal).width(90.px()).height(90.px()),
                        ))
                        .with_fixed(stack),
                ))
                .with_fixed(colored_box(GREEN).with_tag(box_tag)),
        );
        let mut params = TestHarnessParams::default().with_size((400, 260));
        params.scale_factor = scale;
        let mut harness = TestHarness::create_with(default_property_set(), root, params);
        let mut check = PixelCheck::new();
        check.frame(&mut harness, "first frame");

        harness.focus_on(area_tag);
        check.frame(&mut harness, "focus");
        for (i, chars) in ["a", "b", "\n", "cd", " "].iter().enumerate() {
            harness.keyboard_type_chars(chars);
            check.frame(&mut harness, &format!("typing {i}"));
        }
        for i in 0..3 {
            harness.animate_ms(600);
            check.frame(&mut harness, &format!("caret blink {i}"));
        }
        harness.edit_widget(label_tag, |mut label| {
            Label::set_text(&mut label, "Status: 5 words");
        });
        check.frame(&mut harness, "label");
        for y in [30., 55., 0.] {
            harness.edit_widget(portal_tag, |mut portal| {
                Portal::set_viewport_pos(&mut portal, Point::new(0., y));
            });
            check.frame(&mut harness, &format!("scroll to {y}"));
        }
        harness.mouse_move_to(box_tag);
        check.frame(&mut harness, "hover");
        harness.edit_widget(box_tag, |mut widget| {
            widget.insert_prop(Background::Color(PURPLE));
        });
        check.frame(&mut harness, "recolor");
        harness.edit_widget(stack_tag, |mut stack| {
            IndexedStack::set_active_child(&mut stack, 1);
        });
        check.frame(&mut harness, "stash");
        let subwindow = SubwindowId::next();
        harness
            .render_root()
            .add_subwindow(subwindow, colored_box(ORANGE), Point::new(300., 150.));
        check.frame(&mut harness, "add subwindow");
        harness
            .render_root()
            .reposition_subwindow(subwindow, Point::new(320., 40.));
        check.frame(&mut harness, "move subwindow");
        harness.render_root().remove_subwindow(subwindow);
        check.frame(&mut harness, "remove subwindow");
        harness.edit_widget(box_tag, |mut widget| {
            SizedBox::set_width(&mut widget, 80.px());
        });
        check.frame(&mut harness, "resize widget");

        assert!(
            check.partial_frames > 10,
            "only {} frames rendered partially",
            check.partial_frames
        );
    }
}
