// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::core::{NewWidget, SnapArea, Widget, WidgetPod, WidgetTag};
use crate::kurbo::Point;
use crate::layout::{AsUnit, SizeDef};
use crate::testing::{ModularWidget, TestHarness};
use crate::theme::test_property_set;
use crate::widgets::SizedBox;

type Column = ModularWidget<Vec<WidgetPod<dyn Widget>>>;

const GAP: f64 = 5.;

fn block(height: f64) -> NewWidget<dyn Widget> {
    SizedBox::empty()
        .size(40.px(), height.px())
        .prepare()
        .erased()
}

fn marked_block(height: f64) -> NewWidget<dyn Widget> {
    block(height).with_snap_area(true)
}

/// Places its children below each other, and counts how often it is asked which they are.
fn column(children: Vec<NewWidget<dyn Widget>>, visits: &Rc<Cell<usize>>) -> Column {
    let visits = visits.clone();
    ModularWidget::new_multi_parent(children)
        .layout_fn(|children, ctx, _, size| {
            let mut top = 0.;
            for child in children {
                let child_size = ctx.compute_size(child, SizeDef::fit(size), size.into());
                ctx.run_layout(child, child_size);
                ctx.place_child(child, Point::new(0., top));
                top += child_size.height + GAP;
            }
        })
        .children_fn(move |children| {
            visits.set(visits.get() + 1);
            children.iter().map(|child| child.id()).collect()
        })
}

type FoundAreas = Rc<RefCell<Vec<SnapArea>>>;

/// Shows `child`, and asks for its snap areas at each layout.
fn asks_for_areas(child: Column) -> (TestHarness<impl Widget>, FoundAreas) {
    let areas = FoundAreas::default();
    let found = areas.clone();
    let root = ModularWidget::new_parent(child.prepare()).layout_fn(move |child, ctx, _, size| {
        ctx.run_layout(child, size);
        ctx.place_child(child, Point::ORIGIN);
        *found.borrow_mut() = ctx.child_snap_areas(child);
    });
    let harness = TestHarness::create_with_size(test_property_set(), root.prepare(), (100, 300));
    (harness, areas)
}

fn heights(areas: &FoundAreas) -> Vec<(f64, f64)> {
    let areas = areas.borrow();
    areas
        .iter()
        .map(|area| (area.rect.y0, area.rect.y1))
        .collect()
}

#[test]
fn what_holds_no_areas_is_not_walked() {
    let visits_to_rows = |are_marked: bool, asks: bool| {
        let visits = Rc::default();
        let rows = (0..50).map(|_| block(1.).with_snap_area(are_marked));
        let rows = column(rows.collect(), &visits).prepare().erased();
        let list = column(vec![rows, marked_block(20.)], &Rc::default());
        if asks {
            let (_harness, areas) = asks_for_areas(list);
            assert_eq!(areas.borrow().len(), if are_marked { 51 } else { 1 });
        } else {
            let root = ModularWidget::new_parent(list.prepare());
            TestHarness::create_with_size(test_property_set(), root.prepare(), (100, 300));
        }
        visits.get()
    };
    assert_eq!(visits_to_rows(false, true), visits_to_rows(false, false));
    assert!(visits_to_rows(true, true) > visits_to_rows(true, false));
}

#[test]
fn an_area_that_holds_others_is_their_group() {
    let group = column(
        vec![block(10.), marked_block(20.), marked_block(20.)],
        &Rc::default(),
    );
    let group = group.prepare().erased().with_snap_area(true);
    let (_harness, areas) = asks_for_areas(column(vec![marked_block(30.), group], &Rc::default()));

    assert_eq!(heights(&areas), [(0., 30.), (50., 70.), (75., 95.)]);
    let groups: Vec<_> = areas.borrow().iter().map(|area| area.group).collect();
    assert_eq!(groups[0], None);
    assert_eq!(groups[1].unwrap().y0, 35.);
    assert_eq!(groups[1], groups[2]);
}

#[test]
fn areas_in_a_widget_that_clips_are_not_those_around_it() {
    let clips = column(vec![marked_block(20.)], &Rc::default());
    let clips = ModularWidget::new_parent(clips.prepare()).layout_fn(|child, ctx, _, size| {
        ctx.run_layout(child, size);
        ctx.place_child(child, Point::ORIGIN);
        ctx.set_clip_path(size.to_rect());
    });
    let (_harness, areas) = asks_for_areas(column(
        vec![clips.prepare().erased(), marked_block(20.)],
        &Rc::default(),
    ));
    assert_eq!(heights(&areas), [(25., 45.)]);
}

#[test]
fn a_change_of_areas_is_laid_out() {
    let tag = WidgetTag::unique();
    let row = SizedBox::empty()
        .size(40.px(), 20.px())
        .prepare()
        .with_tag(tag);
    let (mut harness, areas) =
        asks_for_areas(column(vec![block(10.), row.erased()], &Rc::default()));
    assert_eq!(heights(&areas), []);
    harness.edit_widget(tag, |mut row| row.ctx.set_snap_area(true));
    assert_eq!(heights(&areas), [(15., 35.)]);
    harness.edit_widget(tag, |mut row| row.ctx.set_snap_area(false));
    assert_eq!(heights(&areas), []);
}

#[test]
fn a_stashed_area_is_left_out() {
    let first = marked_block(20.);
    let children = vec![first, marked_block(30.)];
    let list = ModularWidget::new_multi_parent(children).layout_fn(|children, ctx, _, size| {
        ctx.set_stashed(&mut children[0], true);
        let child_size = ctx.compute_size(&mut children[1], SizeDef::fit(size), size.into());
        ctx.run_layout(&mut children[1], child_size);
        ctx.place_child(&mut children[1], Point::ORIGIN);
    });
    let (_harness, areas) = asks_for_areas(list);
    assert_eq!(heights(&areas), [(0., 30.)]);
}
