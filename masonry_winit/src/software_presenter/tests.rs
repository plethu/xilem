// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use imaging::render::ImageRenderer;
use imaging::{Composite, Filter, GroupRef};
use imaging_vello_cpu::VelloCpuRenderer;
use masonry::app::{Damage, VisualLayerPlan};
use masonry::core::{LayoutCtx, NewWidget, SubwindowId, Widget, WidgetMut, WidgetTag, WindowEvent};
use masonry::dpi::PhysicalSize;
use masonry::kurbo::{Affine, Point, Rect, Size};
use masonry::layout::{AsUnit, Length};
use masonry::palette::css::{BLUE, GREEN, ORANGE, PURPLE, RED};
use masonry::peniko::{Color, Compose};
use masonry::properties::Background;
use masonry::properties::types::CrossAxisAlignment;
use masonry::testing::{ModularWidget, TestHarness, TestHarnessParams};
use masonry::theme::default_property_set;
use masonry::widgets::{Flex, IndexedStack, Label, Portal, SizedBox, TextArea};

use super::Presentation;
use super::framebuffer::{Framebuffer, PixelRect};
use crate::masonry_app::compose_layers;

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
        let physical = PhysicalSize::new(size.0, size.1);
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

    #[track_caller]
    fn changed_pixels<W: Widget>(&mut self, harness: &mut TestHarness<W>) -> Damage {
        let before = self.full.pixels().to_vec();
        let (plan, _) = harness.redraw();
        let size = harness.window_size();
        let scale = harness.render_root().scale_factor();
        self.compare(&plan, (size.width, size.height), scale, "changed");
        assert_ne!(before, self.full.pixels(), "the edit must affect pixels");
        if let Some(rects) = plan.damage.rects() {
            for (index, (old, new)) in before.iter().zip(self.full.pixels()).enumerate() {
                if old != new {
                    let x = index as u32 % size.width;
                    let y = index as u32 / size.width;
                    let center =
                        Point::new((f64::from(x) + 0.5) / scale, (f64::from(y) + 0.5) / scale);
                    assert!(
                        rects.iter().any(|rect| rect.contains(center)),
                        "changed pixel ({x}, {y}) is outside damage: {rects:?}"
                    );
                }
            }
        }
        plan.damage
    }
}

/// Checks that a change shows, and is rendered by its damage.
#[track_caller]
fn check_change<W: Widget>(
    root: NewWidget<impl Widget>,
    scale: f64,
    tag: WidgetTag<W>,
    change: impl FnOnce(WidgetMut<'_, W>),
) {
    let params = TestHarnessParams::default()
        .with_size((400, 260))
        .with_scale(scale);
    let mut harness = TestHarness::create_with(default_property_set(), root, params);
    let mut check = PixelCheck::new();
    check.frame(&mut harness, "first frame");
    let before = check.full.pixels().to_vec();
    harness.edit_widget(tag, change);
    check.frame(&mut harness, "changed");
    assert_ne!(check.full.pixels(), before, "the change doesn't show");
    assert_eq!(check.partial_frames, 1);
}

fn recolor(mut widget: WidgetMut<'_, ModularWidget<Color>>) {
    widget.widget.state = BLUE;
    widget.ctx.request_paint_only();
}

#[test]
fn changing_a_blurred_draw_covers_output_beyond_its_clip() {
    let clip = Rect::new(60.25, 60.25, 80.75, 80.75);
    for clip_inside in [true, false] {
        let tag = WidgetTag::unique();
        let shape = ModularWidget::new(RED).paint_fn(move |color, _, _, painter| {
            let filters = [Filter::blur(12.)];
            if !clip_inside {
                painter.push_fill_clip(clip);
            }
            painter.with_group(GroupRef::new().with_filters(&filters), |painter| {
                if clip_inside {
                    painter.push_fill_clip(clip);
                }
                painter.fill_rect(clip, *color);
                if clip_inside {
                    painter.pop_clip();
                }
            });
            if !clip_inside {
                painter.pop_clip();
            }
        });
        let mut harness = TestHarness::create_with_size(
            default_property_set(),
            shape.prepare().with_tag(tag),
            (520, 260),
        );
        let mut check = PixelCheck::new();
        check.frame(&mut harness, "first frame");
        harness.edit_widget(tag, recolor);
        let before = check.full.pixels().to_vec();
        check.changed_pixels(&mut harness);
        assert_ne!(before[55 * 520 + 70], check.full.pixels()[55 * 520 + 70]);
        let (idle, _) = harness.redraw();
        assert!(idle.damage.is_empty());
    }
}

#[test]
fn adding_and_removing_copy_under_a_clip_covers_the_cleared_pixels() {
    let tag = WidgetTag::unique();
    let rect = Rect::new(60.25, 60.25, 80.75, 80.75);
    let shape = ModularWidget::new(false).paint_fn(move |copy, _, _, painter| {
        painter.with_fill_clip(rect, |painter| {
            if *copy {
                let group =
                    GroupRef::new().with_composite(Composite::new(Compose::Copy.into(), 1.));
                painter.with_group(group, |painter| painter.fill_rect(rect, RED));
            }
        });
    });
    let mut harness = TestHarness::create_with_size(
        default_property_set(),
        shape.prepare().with_tag(tag),
        (520, 260),
    );
    let mut check = PixelCheck::new();
    check.frame(&mut harness, "first frame");
    for copy in [true, false] {
        harness.edit_widget(tag, |mut widget| {
            widget.widget.state = copy;
            widget.ctx.request_paint_only();
        });
        let before = check.full.pixels().to_vec();
        check.changed_pixels(&mut harness);
        assert_ne!(before[0], check.full.pixels()[0]);
    }
}

#[test]
fn a_partial_present_keeps_the_inputs_to_an_unchanged_blur() {
    let tag = WidgetTag::unique();
    let shape = ModularWidget::new(RED).paint_fn(|color, _, _, painter| {
        painter.fill_rect(Rect::new(240., 60., 248., 68.), *color);
        let filters = [Filter::blur(12.)];
        painter.with_group(GroupRef::new().with_filters(&filters), |painter| {
            painter.fill_rect(Rect::new(260., 58., 280., 70.), Color::BLACK);
        });
    });
    let mut harness = TestHarness::create_with_size(
        default_property_set(),
        shape.prepare().with_tag(tag),
        (520, 260),
    );
    let mut check = PixelCheck::new();
    check.frame(&mut harness, "first frame");
    harness.edit_widget(tag, recolor);
    let damage = check.changed_pixels(&mut harness);
    assert_eq!(damage.rects(), Some(&[Rect::new(240., 60., 248., 68.)][..]));
    assert_eq!(check.partial_frames, 1);
    assert!(harness.redraw().0.damage.is_empty());
}

/// They don't overlap, but the pixel they both end in shows some of the shape.
#[test]
fn a_shape_that_ends_in_the_pixel_a_clip_starts_in_is_rendered() {
    // At 133%, a whole logical pixel ends inside a device pixel.
    for (edge, moved, scale) in [(39.75, 0., 1.), (39.75, 0.3, 1.), (40., 0., 1.33)] {
        let tag = WidgetTag::unique();
        let shape = ModularWidget::new(RED)
            .measure_fn(|_, _, _, _, _, _| 80.px())
            .paint_fn(move |color, _, _, painter| {
                painter.push_fill_clip(Rect::new(edge, 0., 80., 80.));
                painter.fill_rect(Rect::new(0., 0., edge, 80.), *color);
                painter.pop_clip();
            });
        let transform = Affine::translate((moved, 0.));
        let shape = shape.prepare().with_tag(tag).with_transform(transform);
        let root = Flex::column()
            .cross_axis_alignment(CrossAxisAlignment::Start)
            .with_fixed(shape);
        check_change(root.prepare(), scale, tag, recolor);
    }
}

#[test]
fn a_clip_that_ends_in_the_pixel_the_next_one_starts_in_is_rendered() {
    let tag = WidgetTag::unique();
    let clipped = |ctx: &mut LayoutCtx<'_>, size: Size| ctx.set_clip_path(size.to_rect());
    let inner = ModularWidget::new(RED)
        .measure_fn(|_, _, _, _, _, _| 40.px())
        .layout_fn(move |_, ctx, _, size| clipped(ctx, size))
        .paint_fn(|color, ctx, _, painter| painter.fill_rect(ctx.border_box(), *color));
    let beside = Affine::translate((40.25, 0.));
    let inner = inner.prepare().with_tag(tag).with_transform(beside);
    let outer = ModularWidget::new_parent(inner).layout_fn(move |child, ctx, _, size| {
        clipped(ctx, size);
        ctx.run_layout(child, size);
        ctx.place_child(child, Point::ZERO);
    });
    let outer = outer.prepare().with_transform(Affine::translate((0.5, 0.)));
    check_change(Flex::column().with_fixed(outer).prepare(), 1., tag, recolor);
}

/// A widget that paints more than its clip shows, which is this high.
fn clipped(height: f64) -> ModularWidget<f64> {
    ModularWidget::new(height)
        .measure_fn(|_, _, _, _, _, _| 80.px())
        .layout_fn(|height, ctx, _, _| ctx.set_clip_path(Rect::new(0., 0., 80., *height)))
        .paint_fn(|_, ctx, _, painter| painter.fill_rect(ctx.border_box(), RED))
}

#[test]
fn a_clip_that_shrinks_cuts_what_its_widget_paints() {
    let tag = WidgetTag::unique();
    let root = Flex::column().with_fixed(clipped(40.).prepare().with_tag(tag));
    check_change(root.prepare(), 1., tag, |mut widget| {
        widget.widget.state = 20.;
        widget.ctx.request_layout();
    });
}

#[test]
fn a_clip_that_shrinks_cuts_a_widget_with_a_smaller_clip() {
    // What it paints before its content isn't clipped by itself.
    let inner = clipped(10.).pre_paint_fn(|_, ctx, _, painter| {
        painter.fill_rect(ctx.border_box(), BLUE);
    });
    let outer = ModularWidget::new_parent(inner.prepare()).layout_fn(|inner, ctx, _, size| {
        ctx.set_clip_path(size.to_rect());
        ctx.run_layout(inner, Size::new(80., 80.));
        ctx.place_child(inner, Point::ZERO);
    });
    let tag = WidgetTag::unique();
    let sized = SizedBox::new(outer.prepare())
        .width(80.px())
        .height(40.px());
    let root = Flex::column().with_fixed(sized.prepare().with_tag(tag));
    check_change(root.prepare(), 1., tag, |mut sized| {
        SizedBox::set_height(&mut sized, 20.px());
    });
}

#[test]
fn a_changed_clip_can_leave_descendant_bounds_unchanged() {
    check_clip_change(false);
}

#[test]
fn a_changed_child_view_clip_can_leave_descendant_bounds_unchanged() {
    check_clip_change(true);
}

fn check_clip_change(clip_child: bool) {
    let scaled_clip = [Rect::new(0., 0., 134., 80.), Rect::new(0., 0., 135., 80.)];
    let turned_clip = [Rect::new(20., 20., 60., 60.), Rect::new(10., 30., 70., 50.)];
    for ([before, after], transform, outer_clip, inner_clip) in [
        (
            scaled_clip,
            Affine::scale_non_uniform(0.3, 1.),
            Some(Rect::new(0., 0., 40., 100.)),
            None,
        ),
        // Here the changed clip has different bounds, but a tighter clip below
        // it still ends in the same pixel. Only the grandchild paints.
        (
            scaled_clip,
            Affine::scale_non_uniform(0.3, 1.),
            None,
            Some(scaled_clip[0]),
        ),
        (
            turned_clip,
            Affine::new([1., 1., -1., 1., 100., 20.]),
            None,
            None,
        ),
    ] {
        let tag = WidgetTag::unique();
        let draw = ModularWidget::new(())
            .paint_fn(|_, _, _, painter| painter.fill_rect(Rect::new(0., 0., 160., 100.), RED));
        let inner =
            ModularWidget::new_parent(draw.prepare()).layout_fn(move |child, ctx, _, size| {
                if let Some(clip) = inner_clip {
                    ctx.set_clip_path(clip);
                }
                ctx.run_layout(child, size);
                ctx.place_child(child, Point::ORIGIN);
            });
        let clipped = ModularWidget::new((before, inner.prepare().to_pod()))
            .children_fn(|(_, child)| masonry::core::ChildrenIds::from_slice(&[child.id()]))
            .register_children_fn(|(_, child), ctx| ctx.register_child(child))
            .layout_fn(move |(clip, child), ctx, _, size| {
                if !clip_child {
                    ctx.set_clip_path(*clip);
                }
                ctx.run_layout(child, size);
                ctx.place_child(child, Point::ORIGIN);
            })
            .compose_fn(move |(clip, child), ctx| {
                if clip_child {
                    ctx.set_child_view_clip(child, Some(*clip));
                }
            });
        let clipped = clipped.prepare().with_tag(tag).with_transform(transform);
        let outer = ModularWidget::new_parent(clipped).layout_fn(move |child, ctx, _, size| {
            if let Some(clip) = outer_clip {
                ctx.set_clip_path(clip);
            }
            ctx.run_layout(child, size);
            ctx.place_child(child, Point::ORIGIN);
        });
        let offset = if outer_clip.is_some() { 0.25 } else { 0. };
        let root = ModularWidget::new_parent(
            outer
                .prepare()
                .with_transform(Affine::translate((offset, 0.))),
        )
        .layout_fn(|child, ctx, _, size| {
            ctx.run_layout(child, size);
            ctx.place_child(child, Point::ORIGIN);
        })
        .prepare();
        let mut harness = TestHarness::create_with_size(default_property_set(), root, (520, 260));
        let mut check = PixelCheck::new();
        check.frame(&mut harness, "first frame");
        harness.edit_widget(tag, |mut widget| {
            widget.widget.state.0 = after;
            widget.ctx.request_layout();
        });
        assert!(!check.changed_pixels(&mut harness).is_full());
        assert_eq!(check.partial_frames, 1);
        assert!(harness.redraw().0.damage.is_empty());
    }
}

#[test]
fn a_widget_that_is_hidden_is_removed() {
    let tag = WidgetTag::unique();
    let root = ModularWidget::new_parent(colored_box(RED));
    check_change(root.prepare().with_tag(tag), 1., tag, |mut parent| {
        parent.ctx.set_stashed(&mut parent.widget.state, true);
    });
}

#[test]
fn a_widget_that_was_painted_larger_is_removed_whole() {
    let tag = WidgetTag::unique();
    let shape = ModularWidget::new(10.)
        .measure_fn(|_, _, _, _, _, _| 10.px())
        .paint_fn(|side, _, _, painter| {
            painter.fill_rect(Rect::new(0., 0., *side, *side), RED);
        });
    let root = Flex::column().with_fixed(shape.prepare().with_tag(tag));
    let params = TestHarnessParams::default().with_size((200, 200));
    let mut harness = TestHarness::create_with(default_property_set(), root.prepare(), params);
    let mut check = PixelCheck::new();
    check.frame(&mut harness, "first frame");
    harness.edit_widget(tag, |mut shape| {
        shape.widget.state = 30.;
        shape.ctx.request_paint_only();
    });
    check.frame(&mut harness, "larger");
    harness.edit_widget(tag, |mut shape| {
        shape.ctx.set_transform(Affine::translate((500., 0.)));
    });
    check.frame(&mut harness, "moved away");
}

/// At this scale they end in one pixel, and at the scale before they didn't.
#[test]
fn what_shows_in_a_shared_pixel_since_the_scale_changed_is_removed() {
    let tag = WidgetTag::unique();
    let shape = ModularWidget::new(RED)
        .measure_fn(|_, _, _, _, _, _| 80.px())
        .layout_fn(|_, ctx, _, _| ctx.set_clip_path(Rect::new(40., 0., 80., 80.)))
        .paint_fn(|color, _, _, painter| {
            painter.fill_rect(Rect::new(0., 0., 39.5, 80.), *color);
        });
    let root = Flex::column()
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .with_fixed(
            shape
                .prepare()
                .with_tag(tag)
                .with_transform(Affine::translate((-0.4, 0.))),
        );
    let params = TestHarnessParams::default()
        .with_size((200, 200))
        .with_scale(1.25);
    let mut harness = TestHarness::create_with(default_property_set(), root.prepare(), params);
    let mut check = PixelCheck::new();
    check.frame(&mut harness, "first frame");
    let is_blank = |check: &PixelCheck| check.full.pixels().windows(2).all(|two| two[0] == two[1]);
    assert!(is_blank(&check));
    // The window keeps its size in logical pixels.
    harness.process_window_event(WindowEvent::Rescale(1.));
    harness.process_window_event(WindowEvent::Resize(PhysicalSize::new(200, 200)));
    check.frame(&mut harness, "rescaled");
    assert!(!is_blank(&check), "they share no pixel");
    harness.edit_widget(tag, |mut shape| {
        shape.ctx.set_transform(Affine::translate((500., 0.)));
    });
    check.frame(&mut harness, "moved away");
    assert!(is_blank(&check));
}

/// At most of these heights a clip ends inside a device pixel, which can be the one that it ended
/// in before.
#[test]
fn a_view_that_grows_or_shrinks_is_rendered() {
    for (scale, zoom) in [(1.07, 1.), (1.25, 1.), (1., 0.5)] {
        let tag = WidgetTag::unique();
        let colors = [RED, GREEN, BLUE, ORANGE];
        let rows = colors.iter().cycle().take(12);
        let rows = rows.fold(Flex::column(), |rows, color| {
            rows.with_fixed(colored_box(*color))
        });
        let view = SizedBox::new(Portal::new(rows.prepare()).prepare()).width(60.px());
        let view = view.height(40.px()).prepare().with_tag(tag);
        let root = Flex::column().with_fixed(view.with_transform(Affine::scale(zoom)));
        let params = TestHarnessParams::default()
            .with_size((100, 260))
            .with_scale(scale);
        let mut harness = TestHarness::create_with(default_property_set(), root.prepare(), params);
        let mut check = PixelCheck::new();
        check.frame(&mut harness, "first frame");
        for height in (41..=90).chain((40..90).rev()) {
            harness.edit_widget(tag, |mut view| SizedBox::set_height(&mut view, height.px()));
            check.frame(
                &mut harness,
                &format!("{height} high at {scale} and {zoom}"),
            );
        }
        assert!(check.partial_frames > 50, "{}", check.partial_frames);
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

#[test]
fn a_turned_clip_and_shape_share_a_faint_pixel_past_their_bounds() {
    let tag = WidgetTag::unique();
    let rect = Rect::new(13.2, 0., 20., 6.4);
    let clip = Rect::new(0., 6.4, 13.2, 14.);
    let turn = Affine::rotate(4.5 / 257.);
    let corner = turn * Point::new(13.2, 6.4);
    let transform = Affine::translate(Point::new(87.49999, 22.99999) - corner) * turn;
    let shape = ModularWidget::new(RED).paint_fn(move |color, _, _, painter| {
        painter.with_fill_clip(clip, |painter| painter.fill_rect(rect, *color));
    });
    let root = ModularWidget::new_parent(shape.prepare().with_tag(tag).with_transform(transform))
        .layout_fn(|child, ctx, _, size| {
            ctx.run_layout(child, size);
            ctx.place_child(child, Point::ORIGIN);
        })
        .prepare();
    let mut harness = TestHarness::create_with_size(default_property_set(), root, (520, 260));
    let mut check = PixelCheck::new();
    check.frame(&mut harness, "first frame");
    let fringe = 23 * 520 + 87;
    let before = check.full.pixels()[fringe];
    harness.edit_widget(tag, recolor);
    let damage = check.changed_pixels(&mut harness);
    assert!(!damage.is_full());
    assert_ne!(before, check.full.pixels()[fringe]);
    assert_eq!(check.partial_frames, 1);
}
