// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::cell::Cell;
use std::ops::{Range, RangeTo};
use std::rc::Rc;

use crate::app::{FocusOutcome, FocusStep};
use crate::core::FocusDirection::{self, Down, Left, Right, Up};
use crate::core::keyboard::{Key, KeyState, NamedKey};
use crate::core::{
    ChildrenIds, DirectionUse, NewWidget, PropertySet, TextEvent, Widget, WidgetId, WidgetMut,
    WidgetTag,
};
use crate::kurbo::{Axis, Point, Size};
use crate::layout::{AsUnit, Length, UnitPoint};
use crate::properties::types::CrossAxisAlignment;
use crate::properties::{Background, BorderColor, BorderWidth, Dimensions, Gap, Padding};
use crate::testing::{ModularWidget, TestHarness};
use crate::theme::test_property_set;
use crate::widgets::{
    Button, Divider, Flex, IndexedStack, Label, Portal, SizedBox, Slider, SliderMoved, Split,
    VirtualScroll, VirtualScrollAction, ZStack,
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

/// Something to read.
fn words(width: u32, height: u32) -> NewWidget<Label> {
    Label::new("text")
        .prepare()
        .with_props(sized(width, height))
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

#[test]
fn revealing_focus_costs_the_same_in_a_longer_list() {
    let passes = |rows: usize| {
        let passed = Rc::new(Cell::new(0));
        let page = WidgetTag::unique();
        let mut content = Flex::column()
            .with_fixed(stop("first", 60, 20))
            .with_fixed(words(60, 220))
            .with_fixed(milestone(passed.clone()));
        for _ in 0..rows {
            content = content.with_fixed(stop("row", 60, 20));
        }
        let mut harness = show(Flex::column().with_fixed(closed(content, 100).with_tag(page)));
        focus(&mut harness, "first");
        let page = harness.get_widget(page).id();
        assert_eq!(harness.focus_toward(Down), FocusOutcome::Scrolled(page));
        passed.set(0);
        assert_eq!(harness.focus_toward(Up), FocusOutcome::Scrolled(page));
        let count = passed.get();
        assert_eq!(at(&harness), "first");
        assert_eq!(
            harness.focused_widget().unwrap().ctx().bounding_box().y0,
            0.
        );
        count
    };
    let short = passes(5);
    assert!(short <= 1);
    assert_eq!(passes(500), short);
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
        .with_fixed(words(60, 500).with_tag(text))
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
        .with_fixed(words(60, 300));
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
fn padding_past_the_last_control_of_an_area_costs_no_step() {
    let padding = || blank(60, 30);
    let rows = Flex::column()
        .with_fixed(padding())
        .with_fixed(stop("a", 60, 40))
        .with_fixed(stop("b", 60, 40))
        .with_fixed(stop("c", 60, 40))
        .with_fixed(padding());
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(scrolling(rows, 100))
            .with_fixed(stop("below", 60, 20)),
    );
    for held in [false, true] {
        focus(&mut harness, "above");
        let mut walk = |direction: FocusDirection| {
            let step = FocusStep::new(direction).with_repeat(held);
            [(); 4].map(|()| {
                let outcome = harness.focus_toward(step);
                assert!(matches!(outcome, FocusOutcome::Moved(_)), "{outcome:?}");
                at(&harness)
            })
        };
        assert_eq!(walk(Down), ["a", "b", "c", "below"]);
        assert_eq!(walk(Up), ["c", "b", "a", "above"]);
    }
}

#[test]
fn words_past_the_last_control_of_an_area_are_shown_before_it_is_left() {
    let rows = Flex::column()
        .with_fixed(stop("a", 60, 40))
        .with_fixed(stop("b", 60, 40))
        .with_fixed(words(60, 20))
        .with_fixed(blank(60, 10));
    let mut harness = show(
        Flex::column()
            .with_fixed(scrolling(rows, 90))
            .with_fixed(stop("below", 60, 20)),
    );
    focus(&mut harness, "b");
    assert_eq!(walk(&mut harness, &[Down, Down]), ["b", "below"]);
}

#[test]
fn words_at_the_end_of_areas_in_each_other_are_shown_before_each_is_left() {
    let inner = Flex::column()
        .with_fixed(stop("a", 60, 40))
        .with_fixed(stop("b", 60, 40))
        .with_fixed(words(60, 20));
    let outer = Flex::column()
        .with_fixed(scrolling(inner, 90))
        .with_fixed(words(60, 20));
    let mut harness = show(
        Flex::column()
            .with_fixed(scrolling(outer, 95))
            .with_fixed(stop("below", 60, 20)),
    );
    focus(&mut harness, "b");
    let went = walk(&mut harness, &[Down; 3]);
    assert_eq!(went, ["b", "b", "below"]);
}

#[test]
fn a_list_that_is_left_is_not_entered_again() {
    let inner = Flex::column()
        .with_fixed(words(60, 130))
        .with_fixed(stop("a", 60, 30))
        .with_fixed(stop("b", 60, 50));
    let list = Portal::new(inner.prepare().with_props(Gap::ZERO)).focusable(true);
    let outer = Flex::column()
        .with_fixed(list.prepare().with_props(sized(200, 160)))
        .with_fixed(stop("c", 60, 20));
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(scrolling(outer, 70)),
    );
    focus(&mut harness, "b");
    let mut went = walk(&mut harness, &[Up; 8]);
    went.dedup();
    assert_eq!(went, ["a", "above"]);
}

/// Where the focus goes from the last control of an area that ends with this.
fn walk_past(last: NewWidget<impl Widget>) -> [&'static str; 2] {
    let rows = Flex::column()
        .with_fixed(stop("a", 60, 40))
        .with_fixed(stop("b", 60, 40))
        .with_fixed(last);
    let mut harness = show(
        Flex::column()
            .with_fixed(scrolling(rows, 90))
            .with_fixed(stop("below", 60, 20)),
    );
    let _ = harness.redraw();
    focus(&mut harness, "b");
    [(); 2].map(|()| walk(&mut harness, &[Down])[0])
}

#[test]
fn what_is_painted_past_the_last_control_is_shown_before_an_area_is_left() {
    let black = crate::palette::css::BLACK;
    let colored = || PropertySet::one(Background::Color(black));
    let framed = PropertySet::new()
        .with(BorderWidth::all(1.px()))
        .with(BorderColor::new(black));
    let around = |child| Flex::column().with_fixed(child).prepare();
    let divider = Divider::horizontal().thickness(4.px()).prepare();
    let shown = ["b", "below"];
    assert_eq!(walk_past(blank(60, 30).with_props(colored())), shown);
    assert_eq!(walk_past(blank(60, 30).with_props(framed)), shown);
    assert_eq!(
        walk_past(around(blank(60, 30)).with_props(colored())),
        shown
    );
    assert_eq!(walk_past(divider.with_props(sized(60, 30))), shown);

    assert_eq!(walk_past(blank(60, 30))[0], "below");
    assert_eq!(walk_past(around(blank(60, 30)))[0], "below");
}

#[test]
fn the_color_behind_an_areas_rows_is_not_shown_for_itself() {
    let rows = Flex::column()
        .with_fixed(stop("a", 60, 40))
        .with_fixed(stop("b", 60, 40))
        .with_fixed(blank(60, 30));
    let color = Background::Color(crate::palette::css::BLACK);
    let rows = rows.prepare().with_props((Gap::ZERO, color));
    let list = Portal::new(rows).prepare().with_props(sized(200, 90));
    let mut harness = show(
        Flex::column()
            .with_fixed(list)
            .with_fixed(stop("below", 60, 20)),
    );
    let _ = harness.redraw();
    focus(&mut harness, "b");
    assert_eq!(walk(&mut harness, &[Down]), ["below"]);
}

#[test]
fn padding_at_the_end_of_areas_in_each_other_costs_no_step() {
    let padded = |rows: Flex| {
        let rows = Flex::column()
            .with_fixed(blank(60, 30))
            .with_fixed(rows.prepare().with_props(Gap::ZERO));
        rows.with_fixed(blank(60, 30))
    };
    let inner = Flex::column()
        .with_fixed(stop("a", 60, 40))
        .with_fixed(stop("b", 60, 40))
        .with_fixed(stop("c", 60, 40));
    let middle = Flex::column().with_fixed(scrolling(padded(inner), 90));
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(scrolling(padded(middle), 100))
            .with_fixed(stop("below", 60, 20)),
    );
    focus(&mut harness, "above");
    assert_eq!(walk(&mut harness, &[Down; 4]), ["a", "b", "c", "below"]);
    assert_eq!(walk(&mut harness, &[Up; 4]), ["c", "b", "a", "above"]);
}

#[test]
fn controls_that_are_scrolled_out_of_sight_are_not_passed_over() {
    let told = Flex::column()
        .with_fixed(words(60, 150))
        .with_fixed(stop("a", 60, 30))
        .with_fixed(stop("b", 60, 30))
        .with_fixed(words(60, 150));
    let told = Portal::new(told.prepare().with_props(Gap::ZERO)).focusable(false);
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(told.prepare().with_props(sized(200, 100)))
            .with_fixed(stop("below", 60, 20)),
    );
    let went = |harness: &mut TestHarness<Flex>, direction, last| {
        let mut went = Vec::new();
        while went.last() != Some(&last) && went.len() < 12 {
            went.extend(walk(harness, &[direction]));
        }
        went.dedup();
        went
    };
    focus(&mut harness, "above");
    assert_eq!(went(&mut harness, Down, "below"), ["a", "b", "below"]);
    assert_eq!(went(&mut harness, Up, "above"), ["b", "a", "above"]);
}

#[test]
fn words_before_a_control_that_is_out_of_sight_are_scrolled_through() {
    let list = WidgetTag::unique();
    let told = Flex::column()
        .with_fixed(words(60, 340))
        .with_fixed(stop("in it", 60, 30));
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(closed(told, 100).with_tag(list))
            .with_fixed(stop("below", 60, 20)),
    );
    let list = harness.get_widget(list).id();
    focus(&mut harness, "above");
    for _ in 0..3 {
        assert_eq!(harness.focus_toward(Down), FocusOutcome::Scrolled(list));
    }
    assert_eq!(walk(&mut harness, &[Down, Down]), ["in it", "below"]);
    assert_eq!(walk(&mut harness, &[Up]), ["in it"]);
}

#[test]
fn a_page_scrolls_before_the_area_in_it_whose_control_is_out_of_sight() {
    // How high the area, the words in it and the space below it are, and what scrolls until its
    // control is near.
    for (height, told, below, on_the_way) in [
        (400, 350, 0, vec!["page"]),
        // Neither hides a whole step, and both together do.
        (200, 300, 0, vec!["page", "area"]),
        (200, 500, 0, vec!["page", "area", "area"]),
        // The page shows all of the area as it is.
        (100, 300, 200, vec!["area", "area"]),
    ] {
        let (page, area) = (WidgetTag::unique(), WidgetTag::unique());
        let told = Flex::column()
            .with_fixed(words(60, told))
            .with_fixed(stop("in it", 60, 30));
        let content = Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(closed(told, height).with_tag(area))
            .with_fixed(blank(60, below));
        let mut harness = show(Flex::column().with_fixed(scrolling(content, 160).with_tag(page)));
        let (page, area) = (harness.get_widget(page).id(), harness.get_widget(area).id());
        focus(&mut harness, "above");
        for scrolled in on_the_way {
            let scrolled = if scrolled == "page" { page } else { area };
            assert_eq!(harness.focus_toward(Down), FocusOutcome::Scrolled(scrolled));
        }
        assert_eq!(walk(&mut harness, &[Down]), ["in it"]);
    }
}

#[test]
fn all_that_the_lists_on_a_page_tell_shows_on_the_way() {
    /// The part of the words that shows, from the start of them.
    fn shown(
        harness: &TestHarness<Flex>,
        told: WidgetTag<Label>,
        around: [WidgetTag<Portal<Flex>>; 2],
    ) -> Range<f64> {
        let told = harness.get_widget(told).ctx().bounding_box();
        let areas = around.map(|area| harness.get_widget(area).ctx().bounding_box());
        let shown = areas
            .into_iter()
            .fold(told, |shown, area| shown.intersect(area));
        shown.y0 - told.y0..shown.y1 - told.y0
    }

    for window in [150, 160, 200, 260] {
        let page_tag = WidgetTag::unique();
        let all = [(); 2].map(|()| (WidgetTag::unique(), WidgetTag::unique()));
        let [first, second] = all.map(|(told, list_tag)| {
            let told = words(60, 340).with_tag(told);
            let list = Flex::column()
                .with_fixed(stop("first", 60, 30))
                .with_fixed(told)
                .with_fixed(stop("last", 60, 30));
            closed(list, 200).with_tag(list_tag)
        });
        let page = Flex::column()
            .with_fixed(stop("above", 60, 30))
            .with_fixed(first)
            .with_fixed(second)
            .with_fixed(stop("below", 60, 30));
        let mut harness = show(Flex::column().with_fixed(closed(page, window).with_tag(page_tag)));
        focus(&mut harness, "above");
        for (direction, end) in [(Down, "below"), (Up, "above")] {
            let mut seen =
                all.map(|(told, list)| (told, list, vec![shown(&harness, told, [list, page_tag])]));
            for _ in 0..40 {
                if walk(&mut harness, &[direction]) == [end] {
                    break;
                }
                for (told, list, seen) in &mut seen {
                    seen.push(shown(&harness, *told, [*list, page_tag]));
                }
            }
            assert_eq!(at(&harness), end);
            for (list, (.., mut seen)) in seen.into_iter().enumerate() {
                seen.retain(|part| part.start < part.end);
                seen.sort_by(|a, b| a.start.total_cmp(&b.start));
                let seen_to = seen.into_iter().fold(0., |to: f64, part| {
                    let missed = part.start - to;
                    assert!(missed < 1., "{direction:?} in {window}, list {list}: {to}");
                    to.max(part.end)
                });
                assert!(seen_to > 339., "{direction:?} in {window}, list {list}");
            }
        }
    }
}

#[test]
fn reversing_shows_the_whole_padded_control_below_the_view() {
    let (page, control) = (WidgetTag::unique(), WidgetTag::unique());
    let button = stop("in it", 60, 30)
        .with_props(Padding::all(12.px()))
        .with_tag(control);
    let content = Flex::column()
        .with_fixed(words(60, 250))
        .with_fixed(button)
        .with_fixed(words(60, 30));
    let mut harness = show(Flex::column().with_fixed(closed(content, 100).with_tag(page)));
    harness.focus_on(control);
    harness.edit_widget(page, |mut page| {
        Portal::set_viewport_pos(&mut page, Point::ORIGIN);
    });
    let page_id = harness.get_widget(page).id();
    assert_eq!(harness.focus_toward(Down), FocusOutcome::Scrolled(page_id));
    assert_eq!(at(&harness), "in it");
    let page = harness.get_widget(page).ctx().bounding_box();
    let button = harness.get_widget(control).ctx().bounding_box();
    assert!(
        page.contains_rect(button),
        "{page:?} should show {button:?}"
    );
}

#[test]
fn a_padded_list_is_shown_whole_before_its_text_scrolls() {
    let (page, list) = (WidgetTag::unique(), WidgetTag::unique());
    let content = Flex::column()
        .with_fixed(words(60, 380))
        .with_fixed(stop("last", 60, 20));
    let list_widget = closed(content, 200)
        .with_props(Padding::all(6.px()))
        .with_tag(list);
    let content = Flex::column()
        .with_fixed(stop("above", 60, 30))
        .with_fixed(list_widget)
        .with_fixed(stop("below", 60, 30));
    let mut harness = show(Flex::column().with_fixed(closed(content, 200).with_tag(page)));
    focus(&mut harness, "above");
    let page_id = harness.get_widget(page).id();
    assert_eq!(harness.focus_toward(Down), FocusOutcome::Scrolled(page_id));
    let page = harness.get_widget(page).ctx().bounding_box();
    let list = harness.get_widget(list).ctx().bounding_box();
    assert!(page.contains_rect(list), "{page:?} should show {list:?}");
}

#[test]
fn a_control_that_sticks_out_of_its_box_is_not_out_of_sight() {
    let told = Flex::column()
        .with_fixed(words(60, 100))
        .with_fixed(stop("in it", 60, 20));
    let told = SizedBox::new(told.prepare().with_props(Gap::ZERO));
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(told.prepare().with_props(sized(60, 20))),
    );
    focus(&mut harness, "above");
    assert_eq!(walk(&mut harness, &[Down]), ["in it"]);
}

#[test]
fn reversing_at_the_end_of_a_page_first_shows_the_focused_control() {
    let page = WidgetTag::unique();
    let control = WidgetTag::unique();
    let told = Flex::column()
        .with_fixed(stop("above", 60, 20))
        .with_fixed(
            Button::with_text("Read")
                .prepare()
                .with_props(sized(60, 30))
                .with_tag(control),
        )
        .with_fixed(words(60, 250));
    let mut harness = show(Flex::column().with_fixed(closed(told, 100).with_tag(page)));
    harness.focus_on(control);
    let focused = harness.get_widget(control).id();
    let page_id = harness.get_widget(page).id();
    let control_bounds = |harness: &TestHarness<Flex>| {
        let button = harness.get_widget(control);
        let ctx = button.ctx();
        ctx.window_transform().transform_rect_bbox(ctx.border_box())
    };
    let initial_top = control_bounds(&harness).y0;
    for step in 1..=3 {
        assert_eq!(harness.focus_toward(Down), FocusOutcome::Scrolled(page_id));
        assert_eq!(
            harness.focused_widget().map(|widget| widget.id()),
            Some(focused)
        );
        let bounds = control_bounds(&harness);
        if step < 3 {
            assert_eq!(bounds.y0, initial_top - 80. * f64::from(step));
        }
        assert!(bounds.y1 <= 0.);
    }
    assert_eq!(harness.focus_toward(Down), FocusOutcome::Unmoved);

    assert_eq!(harness.focus_toward(Up), FocusOutcome::Scrolled(page_id));
    assert_eq!(
        harness.focused_widget().map(|widget| widget.id()),
        Some(focused)
    );
    let bounds = control_bounds(&harness);
    let viewport = harness.get_widget(page).ctx().bounding_box();
    assert!(viewport.contains_rect(bounds));
    assert!(bounds.y0 > viewport.y0);
    assert_eq!(walk(&mut harness, &[Up]), ["above"]);
}

#[test]
fn a_control_that_still_shows_keeps_the_normal_reading_step_on_reversal() {
    let page = WidgetTag::unique();
    let control = WidgetTag::unique();
    let told = Flex::column()
        .with_fixed(words(60, 100))
        .with_fixed(stop("in it", 60, 60).with_tag(control))
        .with_fixed(words(60, 250));
    let mut harness = show(Flex::column().with_fixed(closed(told, 100).with_tag(page)));
    focus(&mut harness, "in it");
    harness.edit_widget(page, |mut page| {
        Portal::set_viewport_pos(&mut page, Point::new(0., 120.));
    });
    let page = harness.get_widget(page).id();
    assert_eq!(top_of(&harness, control), -20.);
    assert_eq!(harness.focus_toward(Up), FocusOutcome::Scrolled(page));
    assert_eq!(at(&harness), "in it");
    assert_eq!(top_of(&harness, control), 60.);
}

#[test]
fn reversing_shows_the_focused_control_through_nested_clips() {
    let (page, list, control) = (
        WidgetTag::unique(),
        WidgetTag::unique(),
        WidgetTag::unique(),
    );
    let told = Flex::column()
        .with_fixed(stop("in it", 60, 30).with_tag(control))
        .with_fixed(words(60, 220));
    let contents = Flex::column()
        .with_fixed(closed(told, 140).with_tag(list))
        .with_fixed(words(60, 220));
    let mut harness = show(Flex::column().with_fixed(closed(contents, 100).with_tag(page)));
    focus(&mut harness, "in it");
    let page_id = harness.get_widget(page).id();
    let list_id = harness.get_widget(list).id();
    for (inner, outer, scrolled) in [(0., 90., page_id), (90., 190., list_id)] {
        harness.edit_widget(list, |mut list| {
            Portal::set_viewport_pos(&mut list, Point::new(0., inner));
        });
        harness.edit_widget(page, |mut page| {
            Portal::set_viewport_pos(&mut page, Point::new(0., outer));
        });
        assert!(top_of(&harness, control) < -30.);
        assert_eq!(harness.focus_toward(Up), FocusOutcome::Scrolled(scrolled));
        assert_eq!(at(&harness), "in it");
        let control = harness.get_widget(control).ctx().bounding_box();
        assert!(
            harness
                .get_widget(list)
                .ctx()
                .bounding_box()
                .contains_rect(control)
        );
        assert!(
            harness
                .get_widget(page)
                .ctx()
                .bounding_box()
                .contains_rect(control)
        );
    }
}

#[test]
fn a_side_turn_from_a_hidden_control_starts_at_the_visible_edge() {
    let list = WidgetTag::unique();
    let told = Flex::column()
        .with_fixed(stop("in it", 60, 30))
        .with_fixed(words(60, 250));
    let beside = Flex::column()
        .with_fixed(stop("at the edge", 60, 20))
        .with_fixed(blank(60, 20))
        .with_fixed(stop("at the middle", 60, 20));
    let row = Flex::row()
        .with_fixed(closed(told, 100).with_tag(list))
        .with_fixed(beside.prepare().with_props(Gap::ZERO))
        .cross_axis_alignment(CrossAxisAlignment::Start);
    let mut harness = show(Flex::column().with_fixed(row.prepare().with_props(Gap::ZERO)));
    focus(&mut harness, "in it");
    let list = harness.get_widget(list).id();
    assert_eq!(harness.focus_toward(Down), FocusOutcome::Scrolled(list));
    assert_eq!(
        walk(&mut harness, &[Right, Down]),
        ["at the edge", "at the middle"]
    );
}

#[test]
fn a_side_turn_skips_a_row_hidden_by_an_outer_clip() {
    let page = WidgetTag::unique();
    let hidden = Flex::row()
        .with_fixed(stop("in it", 60, 30))
        .with_fixed(stop("hidden beside", 60, 30));
    let visible = Flex::row()
        .with_fixed(blank(60, 30))
        .with_fixed(stop("visible beside", 60, 30));
    let told = Flex::column()
        .with_fixed(hidden.prepare().with_props(Gap::ZERO))
        .with_fixed(words(60, 50))
        .with_fixed(visible.prepare().with_props(Gap::ZERO))
        .with_fixed(words(60, 200));
    let contents = Flex::column()
        .with_fixed(closed(told, 160))
        .with_fixed(words(60, 60));
    let mut harness = show(Flex::column().with_fixed(closed(contents, 100).with_tag(page)));
    focus(&mut harness, "in it");
    harness.edit_widget(page, |mut page| {
        Portal::set_viewport_pos(&mut page, Point::new(0., 80.));
    });
    assert_eq!(walk(&mut harness, &[Right]), ["visible beside"]);
}

#[test]
fn a_long_gap_is_scrolled_through_in_steps() {
    let gap = WidgetTag::unique();
    let page = Flex::column()
        .with_fixed(stop("a", 60, 20))
        .with_fixed(blank(60, 500).with_tag(gap))
        .with_fixed(stop("b", 60, 20));
    let mut harness = show(Flex::column().with_fixed(scrolling(page, 100)));
    focus(&mut harness, "a");
    let start = top_of(&harness, gap);
    assert_eq!(walk(&mut harness, &[Down]), ["a"]);
    assert_eq!(start - top_of(&harness, gap), 80.);
}

#[test]
fn a_step_that_shows_the_padding_at_the_end_doesnt_go_round() {
    let rows = Flex::column()
        .with_fixed(stop("a", 60, 60))
        .with_fixed(stop("b", 60, 60))
        .with_fixed(blank(60, 30));
    let mut harness = show(Flex::column().with_fixed(scrolling(rows, 100)));
    focus(&mut harness, "a");
    assert_eq!(walk(&mut harness, &[Down]), ["b"]);
    assert!(matches!(
        harness.focus_toward(Down),
        FocusOutcome::Scrolled(_)
    ));
    assert_eq!(harness.focus_toward(Down), FocusOutcome::Unmoved);
    assert_eq!(at(&harness), "b");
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

fn closed(content: Flex, height: u32) -> NewWidget<Portal<Flex>> {
    Portal::new(content.prepare().with_props(Gap::ZERO))
        .focusable(false)
        .prepare()
        .with_props(sized(200, height))
}

#[test]
fn an_area_in_one_that_is_gone_through_is_entered_by_its_last_row() {
    let pair = Flex::row()
        .with_fixed(stop("left", 60, 40))
        .with_fixed(stop("right", 60, 40));
    let inner = Flex::column()
        .with_fixed(pair.prepare().with_props(Gap::ZERO))
        .with_fixed(stop("b", 60, 60))
        .with_fixed(stop("c", 60, 30));
    let middle = Flex::column()
        .with_fixed(closed(inner, 100))
        .with_fixed(stop("tall", 60, 150));
    let outer = Flex::column()
        .with_fixed(closed(middle, 70))
        .with_fixed(stop("d", 60, 20))
        .with_fixed(stop("e", 60, 20));
    let mut harness = show(Flex::column().with_fixed(closed(outer, 150)));
    let _ = harness.redraw();
    focus(&mut harness, "tall");
    let mut went = walk(&mut harness, &[Up; 8]);
    went.dedup();
    assert_eq!(went, ["c", "b", "left"]);
}

/// An area that can't take the focus, and shows none of its controls yet.
fn closed_book() -> NewWidget<Portal<Flex>> {
    let page = Flex::column()
        .with_fixed(words(60, 150))
        .with_fixed(stop("in it", 60, 30));
    closed(page, 100)
}

#[test]
fn a_held_direction_doesnt_go_round_by_an_area_that_is_cut_off() {
    // Its control would be below "last" if it weren't scrolled out of sight.
    let told = Flex::column()
        .with_fixed(words(60, 130))
        .with_fixed(stop("in it", 60, 40));
    let page = Flex::column().with_fixed(closed(told, 160));
    let mut harness = show(
        Flex::column()
            .with_fixed(scrolling(page, 40))
            .with_fixed(stop("last", 60, 80)),
    );
    focus(&mut harness, "last");
    let held = FocusStep::new(Down).with_repeat(true);
    assert_eq!(harness.focus_toward(held), FocusOutcome::Unmoved);
}

#[test]
fn a_held_direction_enters_an_area_that_is_cut_off() {
    // Going up, what is cut off of the area lies past "last", and its control is less to the right.
    let told = Flex::column()
        .with_fixed(words(150, 260))
        .with_fixed(stop("in it", 60, 40));
    let page = Flex::column()
        .with_fixed(closed(told, 240))
        .with_fixed(stop("end", 60, 150));
    let mut harness = show(
        Flex::column()
            .with_fixed(scrolling(page, 160))
            .with_fixed(stop("last", 60, 60)),
    );
    focus(&mut harness, "last");
    harness.focus_toward(FocusStep::new(Up).with_repeat(true));
    assert_eq!(at(&harness), "end");
}

#[test]
fn going_round_a_row_leads_into_an_area_at_its_other_end() {
    let row = Flex::row()
        .with_fixed(closed_book())
        .with_fixed(stop("a", 60, 100));
    let mut harness = show(Flex::column().with_fixed(row.prepare()));
    focus(&mut harness, "a");
    assert_eq!(walk(&mut harness, &[Right]), ["in it"]);
}

#[test]
fn what_lies_over_an_area_leads_into_it() {
    let layers = ZStack::new()
        .with(closed_book(), UnitPoint::CENTER)
        .with(stop("over it", 20, 20), UnitPoint::CENTER);
    let row = Flex::row()
        .with_fixed(stop("first", 60, 100))
        .with_fixed(layers.prepare());
    let mut harness = show(Flex::column().with_fixed(row.prepare()));
    focus(&mut harness, "over it");
    assert_eq!(walk(&mut harness, &[Right]), ["in it"]);
}

#[test]
fn a_control_that_is_partly_scrolled_out_is_reached_from_outside() {
    let list = WidgetTag::unique();
    let page = || {
        let rows = Flex::column()
            .with_fixed(stop("in it", 60, 60))
            .with_fixed(words(60, 200));
        let row = Flex::row()
            .with_fixed(stop("beside", 60, 100))
            .with_fixed(closed(rows, 100).with_tag(list));
        Flex::column()
            .with_fixed(stop("above", 260, 20))
            .with_fixed(row.prepare().with_props(Gap::ZERO))
            .with_fixed(stop("below", 260, 20))
            .with_fixed(words(60, 200))
            .cross_axis_alignment(CrossAxisAlignment::Start)
    };
    let scrolls = Flex::column().with_fixed(scrolling(page(), 300));
    for root in [page(), scrolls] {
        let mut harness = show(root);
        for (from, direction) in [("above", Down), ("beside", Right)] {
            for hidden in [0., 20., 40., 55.] {
                harness.edit_widget(list, |mut list| {
                    Portal::set_viewport_pos(&mut list, Point::new(0., hidden));
                });
                focus(&mut harness, from);
                let went = walk(&mut harness, &[direction]);
                assert_eq!(went, ["in it"], "from {from} with {hidden} hidden");
            }
        }
    }
}

#[test]
fn a_control_that_is_cut_off_is_left_for_the_one_before_it() {
    let pair = |names: [&'static str; 2]| {
        let [first, second] = names.map(|name| stop(name, 60, 60));
        let row = Flex::row().with_fixed(first).with_fixed(second);
        row.prepare().with_props(Gap::ZERO)
    };
    let page = || {
        Flex::column()
            .with_fixed(pair(["one", "two"]))
            .with_fixed(words(60, 310))
            .with_fixed(pair(["three", "four"]))
    };
    let clipped = ModularWidget::new_parent(page().prepare().with_props(Gap::ZERO))
        .measure_fn(|_, _, _, _, _, _| 380.px())
        .layout_fn(|page, ctx, _, size| {
            ctx.run_layout(page, Size::new(size.width, 430.));
            ctx.place_child(page, Point::ORIGIN);
            ctx.set_clip_path(size.to_rect());
        });
    let clipped = Flex::column().with_fixed(clipped.prepare());
    for (by, root) in [("the window", page()), ("a widget", clipped)] {
        let mut harness = show(root);
        for (from, before) in [("three", "one"), ("four", "two")] {
            focus(&mut harness, from);
            assert_eq!(walk(&mut harness, &[Up]), [before], "cut off by {by}");
        }
    }
}

#[test]
fn an_area_is_left_from_the_control_and_not_from_its_middle() {
    let row = Flex::row()
        .with_fixed(blank(140, 60))
        .with_fixed(stop("in it", 60, 60));
    let list = Flex::column()
        .with_fixed(words(60, 100))
        .with_fixed(row.prepare().with_props(Gap::ZERO));
    // Its middle is as far from both of these.
    let below = Flex::row()
        .with_fixed(blank(100, 20))
        .with_fixed(stop("left", 60, 20))
        .with_fixed(blank(80, 20))
        .with_fixed(stop("right", 60, 20));
    let mut harness = show(
        Flex::column()
            .with_fixed(scrolling(list, 100))
            .with_fixed(below.prepare().with_props(Gap::ZERO)),
    );
    focus(&mut harness, "in it");
    assert_eq!(walk(&mut harness, &[Down, Down]), ["in it", "right"]);
}

#[test]
fn an_area_with_nothing_to_stop_on_is_a_stop_if_it_scrolls() {
    for (height, scrolls) in [(300, true), (100, false)] {
        let area = WidgetTag::unique();
        let text = Flex::column().with_fixed(words(60, height));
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
    let text = Portal::new(words(60, 340)).focusable(false);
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

const ROWS: usize = 12;
const ROW_NAMES: [&str; ROWS] = [
    "row 0", "row 1", "row 2", "row 3", "row 4", "row 5", "row 6", "row 7", "row 8", "row 9",
    "row 10", "row 11",
];

fn load_rows(harness: &mut TestHarness<Flex>, tag: WidgetTag<VirtualScroll>) {
    load_some_rows(harness, tag, ..ROWS);
}

/// Handles what the list asks for, but leaves out the rows that don't exist.
fn load_some_rows(
    harness: &mut TestHarness<Flex>,
    tag: WidgetTag<VirtualScroll>,
    existing: RangeTo<usize>,
) {
    while let Some((action, _)) = harness.pop_action::<VirtualScrollAction>() {
        let VirtualScrollAction::Fetch(fetch) = action else {
            continue;
        };
        harness.edit_widget(tag, |mut list: WidgetMut<'_, VirtualScroll>| {
            VirtualScroll::will_handle_action(&mut list, &fetch);
            let (old, new) = (fetch.old_active(), fetch.target());
            let removed = old.clone().filter(|row| !new.contains(row));
            for row in removed.filter(|row| existing.contains(row)) {
                VirtualScroll::remove_child(&mut list, row);
            }
            let added = new.clone().filter(|row| !old.contains(row));
            for row in added.filter(|row| existing.contains(row)) {
                let item = stop(ROW_NAMES[row], 60, 30);
                VirtualScroll::add_child(&mut list, row, item.erased());
            }
        });
    }
}

#[test]
fn a_list_that_loads_its_rows_is_gone_through_and_left() {
    let tag = WidgetTag::unique();
    let list = VirtualScroll::new(0, ROWS).prepare().with_tag(tag);
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(list.with_props(sized(200, 100)))
            .with_fixed(stop("below", 60, 20)),
    );
    load_rows(&mut harness, tag);
    focus(&mut harness, "above");

    let mut went = vec![at(&harness)];
    while went.last() != Some(&"below") && went.len() <= ROWS * 2 {
        harness.focus_toward(Down);
        load_rows(&mut harness, tag);
        went.push(at(&harness));
    }
    went.dedup();
    assert_eq!(went.first(), Some(&"above"));
    assert_eq!(went.last(), Some(&"below"));
    assert_eq!(went[1..went.len() - 1], ROW_NAMES);
}

#[test]
fn a_list_is_not_left_while_it_waits_for_its_last_or_first_rows() {
    let tag = WidgetTag::unique();
    let list = VirtualScroll::new(0, ROWS).with_overscan(0., 0.);
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(list.prepare().with_tag(tag).with_props(sized(200, 100)))
            .with_fixed(stop("below", 60, 20)),
    );
    load_rows(&mut harness, tag);
    focus(&mut harness, "row 0");
    for (direction, ends) in [
        (Down, ["row 10", "row 11", "below"]),
        (Up, ["row 1", "row 0", "above"]),
    ] {
        let held = FocusStep::new(direction).with_repeat(true);
        let mut went = Vec::new();
        while !went.ends_with(&ends[2..]) && went.len() < ROWS * 10 {
            went.extend(hold_to_the_end(&mut harness, held));
            for _ in 0..50 {
                harness.edit_widget(tag, |mut list| list.ctx.request_render());
                let _ = harness.redraw();
                assert_eq!(harness.focus_toward(held), FocusOutcome::Unmoved);
            }
            load_rows(&mut harness, tag);
        }
        assert!(went.ends_with(&ends), "{direction:?}: {went:?}");
    }
}

/// Where the focus is after each step until one does nothing, as there is no more for now.
fn hold_to_the_end(harness: &mut TestHarness<Flex>, held: FocusStep) -> Vec<&'static str> {
    const ENOUGH: usize = 40;
    let mut went = Vec::new();
    while harness.focus_toward(held) != FocusOutcome::Unmoved {
        went.push(at(harness));
        assert!(went.len() < ENOUGH, "it goes on for ever: {went:?}");
    }
    went
}

#[test]
fn a_list_that_has_its_last_row_is_left_at_once() {
    let tag = WidgetTag::unique();
    let list = VirtualScroll::new(0, ROWS).with_overscan(0.5, 0.5);
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(list.prepare().with_tag(tag).with_props(sized(200, 100)))
            .with_fixed(stop("below", 60, 20)),
    );
    load_rows(&mut harness, tag);
    focus(&mut harness, "row 0");
    for (direction, near_end, last) in [
        (Down, "row 9", ["row 10", "row 11", "below"]),
        (Up, "row 2", ["row 1", "row 0", "above"]),
    ] {
        while at(&harness) != near_end {
            harness.focus_toward(direction);
            load_rows(&mut harness, tag);
        }
        let held = FocusStep::new(direction).with_repeat(true);
        assert_eq!(hold_to_the_end(&mut harness, held), last);
        let asks_for_other_rows = harness.pop_action::<VirtualScrollAction>().is_some();
        assert!(asks_for_other_rows, "it has nothing to wait for");
        load_rows(&mut harness, tag);
    }
}

#[test]
fn a_new_press_leaves_a_list_whose_driver_never_answers() {
    for answers_once in [true, false] {
        for (direction, start, neighbor) in [(Down, 0, "below"), (Up, ROWS - 1, "above")] {
            let tag = WidgetTag::unique();
            let list = VirtualScroll::new(start, ROWS).prepare().with_tag(tag);
            let mut harness = show(
                Flex::column()
                    .with_fixed(stop("above", 60, 20))
                    .with_fixed(list.with_props(sized(200, 100)))
                    .with_fixed(stop("below", 60, 20)),
            );
            if answers_once {
                load_rows(&mut harness, tag);
            }
            harness.focus_on(tag);
            let held = FocusStep::new(direction).with_repeat(true);
            let _ = hold_to_the_end(&mut harness, held);
            assert_eq!(walk(&mut harness, &[direction]), [neighbor]);
        }
    }
}

#[test]
fn an_area_is_read_beside_a_list_that_waits() {
    let read = WidgetTag::unique();
    let list = VirtualScroll::new(0, 2).with_focusable(false);
    let text = Portal::new(blank(60, 200)).focusable(false);
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("a", 60, 20))
            .with_fixed(list.prepare().with_props(sized(200, 60)))
            .with_fixed(text.prepare().with_tag(read).with_props(sized(200, 60))),
    );
    focus(&mut harness, "a");
    let read = harness.get_widget(read).id();
    // The rows of the list count as long ones until they are there.
    let mut steps = std::iter::repeat_with(|| harness.focus_toward(Down));
    let outcome =
        steps.find(|outcome| !matches!(outcome, FocusOutcome::Scrolled(id) if *id != read));
    assert_eq!(outcome, Some(FocusOutcome::Scrolled(read)));
}

#[test]
fn a_list_whose_last_row_never_comes_can_be_left() {
    let tag = WidgetTag::unique();
    let list = VirtualScroll::new(0, ROWS);
    let mut harness = show(
        Flex::column()
            .with_fixed(list.prepare().with_tag(tag).with_props(sized(200, 100)))
            .with_fixed(stop("below", 60, 20)),
    );
    let all_but_last = ..ROWS - 1;
    load_some_rows(&mut harness, tag, all_but_last);
    focus(&mut harness, "row 0");
    let held = FocusStep::new(Down).with_repeat(true);
    for _ in 0..ROWS * 2 {
        harness.focus_toward(held);
        load_some_rows(&mut harness, tag, all_but_last);
    }
    assert_eq!(at(&harness), "below");
}

#[test]
fn a_press_that_scrolls_to_rows_that_are_missing_doesnt_leave_too() {
    let steps_to_the_end = |held| {
        let tag = WidgetTag::unique();
        let list = VirtualScroll::new(0, 2).prepare().with_tag(tag);
        let mut harness = show(
            Flex::column()
                .with_fixed(list.with_props(sized(200, 100)))
                .with_fixed(stop("below", 60, 20)),
        );
        harness.focus_on(tag);
        let list = harness.get_widget(tag).id();
        let step = FocusStep::new(Down).with_repeat(held);
        let outcomes = std::iter::repeat_with(|| harness.focus_toward(step));
        outcomes
            .take_while(|outcome| *outcome == FocusOutcome::Scrolled(list))
            .count()
    };
    assert_eq!(steps_to_the_end(false), steps_to_the_end(true));
}

#[test]
fn a_short_list_is_a_stop_while_it_has_no_rows_yet() {
    let tag = WidgetTag::unique();
    let list = VirtualScroll::new(0, 1).prepare().with_tag(tag);
    let mut harness = show(
        Flex::column()
            .with_fixed(stop("above", 60, 20))
            .with_fixed(list.with_props(sized(200, 200)))
            .with_fixed(stop("below", 60, 20)),
    );
    let list = harness.get_widget(tag).id();
    // Going round would lose the place, as in any list that has more than it shows.
    focus(&mut harness, "below");
    assert_eq!(harness.focus_toward(Down), FocusOutcome::Unmoved);

    focus(&mut harness, "above");
    let held = FocusStep::new(Down).with_repeat(true);
    assert_eq!(harness.focus_toward(held), FocusOutcome::Moved(list));
    assert_eq!(harness.focus_toward(held), FocusOutcome::Unmoved);
    load_rows(&mut harness, tag);
    assert_eq!(walk(&mut harness, &[Down, Down]), ["row 0", "below"]);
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
