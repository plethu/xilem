// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::cell::Cell;
use std::rc::Rc;

use crate::app::{FocusOutcome, FocusStep};
use crate::core::FocusDirection::{self, Down, Left, Right, Up};
use crate::core::keyboard::{Key, KeyState, NamedKey};
use crate::core::{
    ChildrenIds, DirectionUse, NewWidget, PropertySet, TextEvent, Widget, WidgetId, WidgetMut,
    WidgetTag,
};
use crate::kurbo::{Axis, Point};
use crate::layout::Length;
use crate::layout::UnitPoint;
use crate::properties::types::CrossAxisAlignment;
use crate::properties::{Dimensions, Gap};
use crate::testing::{ModularWidget, TestHarness};
use crate::theme::test_property_set;
use crate::widgets::{
    Flex, IndexedStack, Portal, SizedBox, Slider, SliderMoved, Split, VirtualScroll,
    VirtualScrollAction, ZStack,
};

/// A focusable box, with a name to tell it by.
type Stop = ModularWidget<&'static str>;

fn stop(name: &'static str, width: u32, height: u32) -> NewWidget<Stop> {
    ModularWidget::new(name)
        .accepts_focus(true)
        .prepare()
        .with_props(sized(width, height))
}

fn blank(width: u32, height: u32) -> NewWidget<SizedBox> {
    SizedBox::empty().prepare().with_props(sized(width, height))
}

fn sized(width: u32, height: u32) -> PropertySet {
    PropertySet::one(Dimensions::fixed(
        Length::px(width.into()),
        Length::px(height.into()),
    ))
}

fn show(root: Flex) -> TestHarness<Flex> {
    let root = root.prepare().with_props(Gap::ZERO);
    TestHarness::create_with_size(test_property_set(), root, (400, 400))
}

fn at(harness: &TestHarness<Flex>) -> &'static str {
    harness
        .focused_widget()
        .and_then(|widget| Some(widget.downcast::<Stop>()?.inner().state))
        .unwrap_or("something else")
}

fn focus(harness: &mut TestHarness<Flex>, name: &str) {
    fn find(widget: crate::core::WidgetRef<'_, dyn Widget>, name: &str) -> Option<WidgetId> {
        let is_it = widget
            .downcast::<Stop>()
            .is_some_and(|stop| stop.inner().state == name);
        if is_it {
            return Some(widget.id());
        }
        let mut children = widget.children().into_iter();
        children.find_map(|child| find(child, name))
    }
    let id = find(harness.root_widget().as_dyn(), name).unwrap();
    let tag = harness.make_dyn_tag_for_widget(id);
    harness.focus_on(tag);
}

/// Where the focus is after each of these.
fn walk(harness: &mut TestHarness<Flex>, directions: &[FocusDirection]) -> Vec<&'static str> {
    directions
        .iter()
        .map(|&direction| {
            harness.focus_toward(direction);
            at(harness)
        })
        .collect()
}

fn top_of<W: Widget>(harness: &TestHarness<Flex>, tag: WidgetTag<W>) -> f64 {
    harness.get_widget(tag).ctx().to_window(Point::ORIGIN).y
}

// --- MARK: NEAREST

/// ```text
/// [ a ] [ b ] [ c ]
/// [      wide     ]
///       [ d ]
/// ```
fn grid() -> TestHarness<Flex> {
    let row = Flex::row()
        .with_fixed(stop("a", 60, 20))
        .with_fixed(stop("b", 60, 20))
        .with_fixed(stop("c", 60, 20));
    let last = Flex::row()
        .with_fixed(blank(70, 20))
        .with_fixed(stop("d", 60, 20))
        .with_fixed(blank(70, 20));
    let mut harness = show(
        Flex::column()
            .with_fixed(row.prepare())
            .with_fixed(stop("wide", 200, 20))
            .with_fixed(last.prepare())
            .cross_axis_alignment(CrossAxisAlignment::Start),
    );
    focus(&mut harness, "a");
    harness
}

#[test]
fn each_direction_goes_to_the_nearest_and_stops_at_a_grids_edges() {
    let mut harness = grid();
    assert_eq!(walk(&mut harness, &[Right, Right, Right]), ["b", "c", "c"]);
    assert_eq!(walk(&mut harness, &[Down, Down, Down]), ["wide", "d", "d"]);
    // Whichever is most in line.
    assert_eq!(walk(&mut harness, &[Up, Up, Up]), ["wide", "b", "b"]);
    assert_eq!(walk(&mut harness, &[Left, Left]), ["a", "a"]);
}

#[test]
fn outcomes_tell_a_move_from_an_edge() {
    let mut harness = grid();
    let FocusOutcome::Moved(id) = harness.focus_toward(Right) else {
        panic!("b is right of a");
    };
    assert_eq!(harness.focused_widget_id(), Some(id));
    assert_eq!(harness.focus_toward(Up), FocusOutcome::Unmoved);
    harness.clear_focus();
    assert_eq!(harness.focus_toward(Down), FocusOutcome::Unmoved);
}

#[test]
fn sideways_prefers_the_same_row() {
    let first = Flex::row()
        .with_fixed(stop("here", 60, 20))
        .with_fixed(blank(150, 20))
        .with_fixed(stop("far", 60, 20));
    let second = Flex::row()
        .with_fixed(blank(70, 20))
        .with_fixed(stop("near", 60, 20))
        .with_fixed(blank(140, 20));
    let mut harness = show(
        Flex::column()
            .with_fixed(first.prepare())
            .with_fixed(second.prepare()),
    );
    focus(&mut harness, "here");
    let went = walk(&mut harness, &[Right, Left, Down]);
    assert_eq!(went, ["far", "here", "near"]);
    // Nothing else is in this one's row.
    let went = walk(&mut harness, &[Right, Down, Left]);
    assert_eq!(went, ["far", "near", "here"]);
}

#[test]
fn stashed_and_disabled_widgets_are_passed_over() {
    let mut off = stop("off", 60, 20);
    off.options.disabled = true;
    let pages = IndexedStack::new()
        .with(stop("shown", 60, 20))
        .with(stop("stashed", 60, 20));
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("a", 60, 20))
            .with_fixed(off)
            .with_fixed(pages.prepare())
            .with_fixed(stop("b", 60, 20)),
    );
    focus(&mut harness, "a");
    let went = walk(&mut harness, &[Down, Down, Up]);
    assert_eq!(went, ["shown", "b", "shown"]);
}

#[test]
fn only_a_new_press_goes_round_a_column() {
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("a", 60, 20))
            .with_fixed(stop("b", 60, 20))
            .with_fixed(stop("c", 60, 20)),
    );
    focus(&mut harness, "a");
    assert_eq!(walk(&mut harness, &[Up, Down, Down]), ["c", "a", "b"]);
    assert_eq!(walk(&mut harness, &[Left, Right]), ["b", "b"]);

    let held = FocusStep::new(Down).with_repeat(true);
    assert!(matches!(
        harness.focus_toward(held),
        FocusOutcome::Moved(..)
    ));
    assert_eq!(at(&harness), "c");
    assert_eq!(harness.focus_toward(held), FocusOutcome::Unmoved);
    assert_eq!(walk(&mut harness, &[Down]), ["a"]);
}

#[test]
fn the_focus_stays_within_the_given_widget() {
    let region = WidgetTag::unique();
    let left = Flex::column()
        .with_fixed(stop("a", 60, 20))
        .with_fixed(stop("b", 60, 20));
    let mut harness = show(
        Flex::column().with_fixed(
            Flex::row()
                .with_fixed(left.prepare().with_tag(region))
                .with_fixed(stop("beside", 60, 40))
                .prepare(),
        ),
    );
    let region = harness.get_widget(region).id();
    focus(&mut harness, "a");
    let right = FocusStep::new(Right).with_within(region);
    assert_eq!(harness.focus_toward(right), FocusOutcome::Unmoved);
    // It goes round the widget, and not everything that shows.
    let up = FocusStep::new(Up).with_within(region);
    assert!(matches!(harness.focus_toward(up), FocusOutcome::Moved(..)));
    assert_eq!(at(&harness), "b");

    // From somewhere else, it first goes in.
    focus(&mut harness, "beside");
    assert!(matches!(harness.focus_toward(up), FocusOutcome::Moved(..)));
    assert_eq!(at(&harness), "a");
}

#[test]
fn the_search_goes_on_from_a_widget_that_was_disabled() {
    let off = WidgetTag::unique();
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("a", 60, 20))
            .with_fixed(stop("off", 60, 20).with_tag(off))
            .with_fixed(stop("b", 60, 20))
            .with_fixed(stop("c", 60, 20)),
    );
    harness.focus_on(off);
    harness.edit_widget(off, |mut widget| widget.ctx.set_disabled(true));
    assert_eq!(walk(&mut harness, &[Down]), ["b"]);
}

#[test]
fn a_button_over_the_corner_of_a_card_is_reached_from_it() {
    let cards = ["left", "right"].into_iter().map(|name| {
        ZStack::new()
            .with(stop(name, 100, 60), UnitPoint::CENTER)
            .with(stop("star", 20, 20), UnitPoint::TOP_RIGHT)
            .prepare()
    });
    let row = cards.fold(Flex::row(), |row, card| row.with_fixed(card));
    let mut harness = show(row);
    focus(&mut harness, "left");
    let went = walk(&mut harness, &[Up, Left, Right, Right, Right, Down]);
    assert_eq!(went, ["star", "left", "star", "right", "star", "right"]);
}

#[test]
fn every_place_on_a_map_is_reached_from_the_others() {
    let places = [
        ("top left", UnitPoint::TOP_LEFT),
        ("top right", UnitPoint::TOP_RIGHT),
        ("bottom left", UnitPoint::BOTTOM_LEFT),
        ("bottom", UnitPoint::BOTTOM),
        ("bottom right", UnitPoint::BOTTOM_RIGHT),
        ("inland", UnitPoint::new(0.3, 0.4)),
        ("harbour", UnitPoint::new(0.8, 0.35)),
    ];
    let map = ZStack::new().with(stop("map", 360, 360), UnitPoint::CENTER);
    let map = places.iter().fold(map, |map, &(name, point)| {
        map.with(stop(name, 60, 20), point)
    });
    let mut harness = show(Flex::column().with_fixed(map.prepare()));

    assert_eq!(reached_from(&mut harness, "map", None).len(), 8);
    for (name, _) in places {
        let reached = reached_from(&mut harness, name, Some("map"));
        assert_eq!(reached.len(), 7, "{name} only leads to {reached:?}");
        let reached = reached_from(&mut harness, name, None);
        assert!(reached.contains(&"map"), "{name} doesn't lead to the map");
    }

    focus(&mut harness, "top left");
    let held = FocusStep::new(Up).with_repeat(true);
    assert_eq!(harness.focus_toward(held), FocusOutcome::Unmoved);
    assert_eq!(walk(&mut harness, &[Up]), ["map"]);
}

#[test]
fn a_place_leads_to_the_smallest_map_it_lies_on() {
    let maps = ZStack::new()
        .with(stop("world", 360, 360), UnitPoint::CENTER)
        .with(stop("country", 200, 200), UnitPoint::CENTER)
        .with(stop("town", 60, 20), UnitPoint::CENTER);
    let mut harness = show(Flex::column().with_fixed(maps.prepare()));
    focus(&mut harness, "town");
    assert_eq!(walk(&mut harness, &[Up]), ["country"]);
}

/// Everything that any number of steps from `start` lead to, without coming by `avoided`.
fn reached_from(
    harness: &mut TestHarness<Flex>,
    start: &'static str,
    avoided: Option<&str>,
) -> Vec<&'static str> {
    let mut reached = vec![start];
    let mut next = 0;
    while let Some(&from) = reached.get(next) {
        for direction in [Up, Down, Left, Right] {
            focus(harness, from);
            let to = walk(harness, &[direction])[0];
            if Some(to) != avoided && !reached.contains(&to) {
                reached.push(to);
            }
        }
        next += 1;
    }
    reached
}

/// A focusable box that counts how often it is asked for its children, which any walk of the
/// widgets does when it comes by.
fn milestone(passed: Rc<Cell<usize>>) -> NewWidget<Stop> {
    ModularWidget::new("milestone")
        .accepts_focus(true)
        .children_fn(move |_| {
            passed.set(passed.get() + 1);
            ChildrenIds::new()
        })
        .prepare()
        .with_props(sized(60, 20))
}

#[test]
fn a_step_costs_in_proportion_to_the_tree() {
    let passes = |rows: usize| {
        let passed = Rc::new(Cell::new(0));
        let mut column = Flex::column()
            .with_fixed(milestone(passed.clone()))
            .with_fixed(stop("a", 60, 20));
        for _ in 0..rows {
            column = column.with_fixed(stop("row", 60, 20));
        }
        let mut harness = show(Flex::column().with_fixed(scrolling(column, 200)));
        focus(&mut harness, "a");
        passed.set(0);
        assert_eq!(walk(&mut harness, &[Down]), ["row"]);
        passed.get()
    };
    let of_few = passes(5);
    assert!(of_few > 0, "a step passes the milestone");
    assert_eq!(passes(500), of_few);
}

// --- MARK: SCROLLING

fn scrolling(content: Flex, height: u32) -> NewWidget<Portal<Flex>> {
    let content = content.prepare().with_props(Gap::ZERO);
    Portal::new(content)
        .prepare()
        .with_props(sized(200, height))
}

#[test]
fn a_scrolling_area_is_gone_through_before_it_is_left() {
    let rows = ["a", "b", "c", "d", "e"]
        .into_iter()
        .fold(Flex::column(), |column, name| {
            column.with_fixed(stop(name, 200, 60))
        });
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 200, 20))
            .with_fixed(scrolling(rows, 100))
            .with_fixed(stop("below", 200, 20)),
    );
    focus(&mut harness, "above");
    let went = walk(&mut harness, &[Down; 7]);
    assert_eq!(went, ["a", "b", "c", "d", "e", "below", "below"]);
    assert_eq!(walk(&mut harness, &[Up, Up]), ["e", "d"]);
}

#[test]
fn what_an_area_cuts_off_for_good_is_not_reached() {
    let row = |shown, cut_off| {
        Flex::row()
            .with_fixed(stop(shown, 180, 60))
            .with_fixed(blank(30, 60))
            .with_fixed(stop(cut_off, 60, 60))
            .prepare()
            .with_props(Gap::ZERO)
    };
    let rows = Flex::column()
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .with_fixed(row("a", "past a"))
        .with_fixed(row("b", "past b"))
        .with_fixed(row("c", "past c"))
        .prepare()
        .with_props(Gap::ZERO);
    // It only scrolls down, and is 200 wide.
    let list = Portal::new(rows)
        .constrain_horizontal(true)
        .prepare()
        .with_props(sized(200, 100));
    let mut harness = show(
        Flex::row()
            .with_fixed(list)
            .with_fixed(blank(80, 100))
            .with_fixed(stop("beside", 20, 100)),
    );
    focus(&mut harness, "a");
    assert_eq!(walk(&mut harness, &[Right, Left]), ["beside", "a"]);
}

#[test]
fn text_between_widgets_is_scrolled_through() {
    let text = WidgetTag::unique();
    let page = Flex::column()
        .with_fixed(stop("a", 60, 20))
        .with_fixed(blank(60, 500).with_tag(text))
        .with_fixed(stop("b", 60, 20));
    let mut harness = show(Flex::column().with_fixed(scrolling(page, 100)));
    focus(&mut harness, "a");
    let start = top_of(&harness, text);
    assert!(matches!(
        harness.focus_toward(Down),
        FocusOutcome::Scrolled(..)
    ));
    assert_eq!(at(&harness), "a");
    // Less than the view's 100, so that no line is only shown in part.
    assert_eq!(start - top_of(&harness, text), 80.);
    let went = walk(&mut harness, &[Down; 5]);
    assert_eq!(went, ["a", "a", "a", "a", "b"]);
}

#[test]
fn an_area_is_left_from_where_it_was_scrolled_to() {
    let page = Flex::column()
        .with_fixed(stop("in it", 60, 20))
        .with_fixed(blank(60, 300));
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(scrolling(page, 100))
            .with_fixed(stop("below", 60, 20)),
    );
    focus(&mut harness, "above");
    // "in it" is far above the area once that has been scrolled through.
    let went = walk(&mut harness, &[Down; 6]);
    assert_eq!(went, ["in it", "in it", "in it", "in it", "below", "below"]);
}

#[test]
fn an_area_is_entered_by_its_nearest_end() {
    let rows = ["a", "b", "c", "d", "e", "f"]
        .into_iter()
        .fold(Flex::column(), |column, name| {
            column.with_fixed(stop(name, 60, 40))
        });
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(scrolling(rows, 100))
            .with_fixed(stop("below", 60, 20)),
    );
    focus(&mut harness, "below");
    assert_eq!(walk(&mut harness, &[Up, Up]), ["f", "e"]);
    focus(&mut harness, "above");
    assert_eq!(walk(&mut harness, &[Down, Down]), ["a", "b"]);
}

#[test]
fn an_area_with_nothing_to_stop_on_is_a_stop_if_it_scrolls() {
    for (height, scrolls) in [(300, true), (100, false)] {
        let area = WidgetTag::unique();
        let text = Flex::column().with_fixed(blank(60, height));
        let mut harness = show(
            Flex::column()
                .with_fixed(stop("a", 60, 20))
                .with_fixed(scrolling(text, 100).with_tag(area))
                .with_fixed(stop("b", 60, 20)),
        );
        focus(&mut harness, "a");
        if scrolls {
            let id = harness.get_widget(area).id();
            assert_eq!(harness.focus_toward(Down), FocusOutcome::Moved(id));
            for _ in 0..3 {
                assert_eq!(harness.focus_toward(Down), FocusOutcome::Scrolled(id));
            }
        }
        assert_eq!(walk(&mut harness, &[Down]), ["b"]);
    }
}

#[test]
fn text_that_cant_be_focused_scrolls_if_nothing_else_lies_that_way() {
    let area = WidgetTag::unique();
    let text = Portal::new(blank(60, 340)).focusable(false);
    let mut harness = show(
        Flex::column()
            .with_fixed(text.prepare().with_props(sized(200, 100)).with_tag(area))
            .with_fixed(stop("stay", 60, 20))
            .with_fixed(stop("leave", 60, 20)),
    );
    let area = harness.get_widget(area).id();
    focus(&mut harness, "stay");
    assert_eq!(walk(&mut harness, &[Down]), ["leave"]);
    for _ in 0..3 {
        assert_eq!(harness.focus_toward(Down), FocusOutcome::Scrolled(area));
    }
    assert_eq!(harness.focus_toward(Down), FocusOutcome::Unmoved);
    assert_eq!(walk(&mut harness, &[Up]), ["stay"]);
    assert_eq!(harness.focus_toward(Up), FocusOutcome::Scrolled(area));
}

#[test]
fn a_list_that_loads_its_rows_is_gone_through_and_left() {
    const ROWS: usize = 12;
    const NAMES: [&str; ROWS] = [
        "row 0", "row 1", "row 2", "row 3", "row 4", "row 5", "row 6", "row 7", "row 8", "row 9",
        "row 10", "row 11",
    ];

    fn load(harness: &mut TestHarness<Flex>, tag: WidgetTag<VirtualScroll>) {
        while let Some((action, _)) = harness.pop_action::<VirtualScrollAction>() {
            let VirtualScrollAction::Fetch(fetch) = action else {
                continue;
            };
            harness.edit_widget(tag, |mut list: WidgetMut<'_, VirtualScroll>| {
                VirtualScroll::will_handle_action(&mut list, &fetch);
                let (old, new) = (fetch.old_active(), fetch.target());
                for row in old.clone().filter(|row| !new.contains(row)) {
                    VirtualScroll::remove_child(&mut list, row);
                }
                for row in new.clone().filter(|row| !old.contains(row)) {
                    let item = stop(NAMES[row], 60, 30);
                    VirtualScroll::add_child(&mut list, row, item.erased());
                }
            });
        }
    }

    let tag = WidgetTag::unique();
    let list = VirtualScroll::new(0, ROWS).prepare().with_tag(tag);
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(list.with_props(sized(200, 100)))
            .with_fixed(stop("below", 60, 20)),
    );
    load(&mut harness, tag);
    focus(&mut harness, "above");

    let mut went = vec![at(&harness)];
    while went.last() != Some(&"below") && went.len() <= ROWS * 2 {
        harness.focus_toward(Down);
        load(&mut harness, tag);
        went.push(at(&harness));
    }
    went.dedup();
    assert_eq!(went.first(), Some(&"above"));
    assert_eq!(went.last(), Some(&"below"));
    assert_eq!(went[1..went.len() - 1], NAMES);
}

// --- MARK: KEEPING

#[test]
fn a_slider_keeps_sideways_and_one_held_on_the_way_there_stops_at_it() {
    let slider = WidgetTag::unique();
    let mut harness = show(
        Flex::row()
            .with_fixed(stop("a", 60, 20))
            .with_fixed(
                Slider::new(0., 10., 5.)
                    .with_step(1.)
                    .prepare()
                    .with_props(sized(100, 20))
                    .with_tag(slider),
            )
            .with_fixed(stop("b", 60, 20)),
    );
    let slider = harness.get_widget(slider).id();
    focus(&mut harness, "a");
    let held = FocusStep::new(Right).with_repeat(true);
    assert_eq!(harness.focus_toward(held), FocusOutcome::Moved(slider));
    assert_eq!(harness.focus_toward(held), FocusOutcome::Unmoved);
    assert_eq!(harness.pop_action::<SliderMoved>(), None);

    // A new press works it, and goes on to while it is held.
    assert_eq!(harness.focus_toward(Right), FocusOutcome::Kept);
    assert_eq!(harness.focus_toward(held), FocusOutcome::Kept);
    for value in [6., 7.] {
        let moved = Some((SliderMoved { value }, slider));
        assert_eq!(harness.pop_action::<SliderMoved>(), moved);
    }
}

fn slider(value: f64) -> NewWidget<Slider> {
    Slider::new(0., 10., value)
        .with_step(1.)
        .prepare()
        .with_props(sized(100, 20))
}

#[test]
fn what_is_beside_a_slider_is_reached_from_its_end() {
    let tag = WidgetTag::unique();
    let mut harness = show(
        Flex::row()
            .with_fixed(slider(9.).with_tag(tag))
            .with_fixed(stop("reset", 60, 20)),
    );
    harness.focus_on(tag);
    let held = FocusStep::new(Right).with_repeat(true);
    assert_eq!(harness.focus_toward(Right), FocusOutcome::Kept);
    assert_eq!(harness.focus_toward(held), FocusOutcome::Unmoved);
    assert_eq!(walk(&mut harness, &[Right]), ["reset"]);
}

#[test]
fn a_slider_at_its_end_with_nothing_beside_it_keeps_the_focus() {
    let tag = WidgetTag::unique();
    let further = Flex::row()
        .with_fixed(blank(150, 20))
        .with_fixed(stop("further", 60, 20));
    let page = Flex::column()
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .with_fixed(stop("first", 60, 20))
        .with_fixed(slider(10.).with_tag(tag))
        .with_fixed(further.prepare())
        // Makes the page wider than its view.
        .with_fixed(blank(600, 20));
    let mut harness = show(Flex::column().with_fixed(scrolling(page, 200)));
    harness.focus_on(tag);
    let place = |harness: &TestHarness<Flex>| {
        let slider = harness.get_widget(tag);
        slider.ctx().to_window(Point::ORIGIN)
    };
    let start = place(&harness);
    assert_eq!(harness.focus_toward(Right), FocusOutcome::Unmoved);
    assert_eq!(place(&harness), start);
    assert_eq!(walk(&mut harness, &[Down]), ["further"]);
}

#[test]
fn a_slider_at_the_end_of_its_row_doesnt_send_the_focus_round() {
    let tag = WidgetTag::unique();
    let mut harness = show(
        Flex::row()
            .with_fixed(stop("start", 60, 20))
            .with_fixed(slider(10.).with_tag(tag)),
    );
    harness.focus_on(tag);
    assert_eq!(harness.focus_toward(Right), FocusOutcome::Unmoved);
}

/// A map that pans to the right a few times, and then has no more to show.
#[derive(Default)]
struct Map {
    left_to_pan: usize,
    released: usize,
}

fn map(left_to_pan: usize) -> NewWidget<ModularWidget<Map>> {
    ModularWidget::new(Map {
        left_to_pan,
        ..Default::default()
    })
    .accepts_focus(true)
    .direction_use_fn(|map, _, direction| {
        if direction == Right && map.left_to_pan > 0 {
            DirectionUse::Keep
        } else {
            DirectionUse::MoveFocus
        }
    })
    .text_event_fn(|map, ctx, _, event| {
        let TextEvent::Keyboard(event) = event else {
            return;
        };
        assert_eq!(event.key, Key::Named(NamedKey::ArrowRight));
        match event.state {
            KeyState::Down => map.left_to_pan -= 1,
            KeyState::Up => map.released += 1,
        }
        ctx.set_handled();
    })
    .prepare()
    .with_props(sized(60, 20))
}

#[test]
fn a_direction_that_is_held_stays_with_the_widget_that_used_it() {
    let tag = WidgetTag::unique();
    let mut harness = show(
        Flex::row()
            .with_fixed(map(2).with_tag(tag))
            .with_fixed(stop("a", 60, 20)),
    );
    harness.focus_on(tag);
    let held = FocusStep::new(Right).with_repeat(true);
    assert_eq!(harness.focus_toward(Right), FocusOutcome::Kept);
    assert_eq!(harness.focus_toward(held), FocusOutcome::Kept);
    assert_eq!(harness.focus_toward(held), FocusOutcome::Unmoved);
    assert_eq!(harness.focus_toward(held), FocusOutcome::Unmoved);
    let released = harness.get_widget(tag).inner().state.released;
    assert_eq!(released, 2);
    assert_eq!(walk(&mut harness, &[Right]), ["a"]);
}

#[test]
fn a_split_moves_along_its_axis_until_its_limit_and_lets_the_focus_in() {
    let tag = WidgetTag::unique();
    let split = Split::new(stop("left", 20, 20), stop("right", 20, 20))
        .split_axis(Axis::Horizontal)
        .split_fraction(0.99);
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 200, 20))
            .with_fixed(split.prepare().with_props(sized(200, 60)).with_tag(tag)),
    );
    // On the way, it is passed over for what it holds.
    focus(&mut harness, "above");
    assert_eq!(walk(&mut harness, &[Down, Right]), ["left", "right"]);

    harness.focus_on(tag);
    assert_eq!(harness.focus_toward(Right), FocusOutcome::Kept);
    let mut outcome = FocusOutcome::Kept;
    while outcome == FocusOutcome::Kept {
        outcome = harness.focus_toward(Right);
    }
    assert_eq!(at(&harness), "left");
    harness.focus_on(tag);
    assert_eq!(walk(&mut harness, &[Down]), ["left"]);
}
