// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Finds the widget that lies in some direction from another.

use std::cmp::Ordering;

use accesskit::{Action, Role};

use crate::app::RenderRoot;
use crate::core::keyboard::NamedKey;
use crate::core::{DirectionUse, FocusDirection, Handled, Widget, WidgetId, WidgetRef};
use crate::kurbo::{Axis, Point, Rect, Vec2};
use crate::passes::update::{find_first_focusable, get_id_path};

/// How far past what a scrolling area shows to look for a widget before scrolling, in logical
/// pixels. This is as far as one step scrolls it.
const SCROLL_STEP: f64 = 120.0;
/// Further than any area scrolls, in logical pixels.
const FAR: f64 = 1e9;
/// How much more a gap ahead counts for than the same gap to the side.
///
/// From Android's `FocusFinder`.
const AHEAD_WEIGHT: f64 = 13.0;
/// Edges this close are level, in logical pixels.
const TOLERANCE: f64 = 0.5;

/// A request to move the focus in a direction.
///
/// See [`RenderRoot::focus_toward`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusStep {
    /// Where to look for the next widget.
    pub direction: FocusDirection,
    /// Whether this comes from an input that is still held, rather than from a new press.
    pub repeat: bool,
    /// The part of the tree that the focus stays in, such as a dialog or one player's side of a
    /// shared window.
    ///
    /// The first widget in it gets the focus if that is somewhere else. If `None`, the focus stays
    /// in its subwindow, or in the last open [focus scope]. A scope inside of this part still
    /// keeps the focus, and one outside of it is left alone.
    ///
    /// [focus scope]: crate::doc::masonry_concepts#focus-scopes
    pub within: Option<WidgetId>,
}

impl FocusStep {
    /// A new press, with nothing given to stay within.
    pub const fn new(direction: FocusDirection) -> Self {
        Self {
            direction,
            repeat: false,
            within: None,
        }
    }

    /// Builder method to set [`repeat`](Self::repeat).
    pub const fn with_repeat(mut self, repeat: bool) -> Self {
        self.repeat = repeat;
        self
    }

    /// Builder method to set [`within`](Self::within).
    pub const fn with_within(mut self, within: WidgetId) -> Self {
        self.within = Some(within);
        self
    }
}

impl From<FocusDirection> for FocusStep {
    fn from(direction: FocusDirection) -> Self {
        Self::new(direction)
    }
}

/// What came of a [`FocusStep`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusOutcome {
    /// This widget has the focus now.
    Moved(WidgetId),
    /// The focused widget [kept](DirectionUse::Keep) the direction for itself.
    Kept,
    /// This widget scrolled, and the focus is where it was.
    Scrolled(WidgetId),
    /// There was nothing in that direction, or nothing to start from.
    Unmoved,
}

impl FocusOutcome {
    /// Whether the step did anything.
    pub fn handled(self) -> Handled {
        Handled::from(self != Self::Unmoved)
    }
}

type Node<'a> = WidgetRef<'a, dyn Widget>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Next {
    Focus(WidgetId),
    Scroll(WidgetId),
}

#[derive(Clone, Copy, Debug)]
struct Stop {
    widget: WidgetId,
    /// In the window's coordinate space.
    rect: Rect,
}

/// What a step in this direction leads to from the widget `from`, without leaving `within`, or its
/// subwindow if that is `None`.
///
/// What `from` holds comes first. Then each scrolling area around it is searched, and scrolled,
/// before anything outside of it. If nothing lies in that direction, an area that can't take the
/// focus but has more to show scrolls, as there is no other way to read it.
pub(crate) fn find_next(
    root: &RenderRoot,
    from: WidgetId,
    step: FocusStep,
    within: Option<WidgetId>,
) -> Option<Next> {
    let direction = step.direction;
    let path = path_within(root, from, within)?;
    let scope = root.get_widget(*path.last()?)?;
    let focused = root.get_widget(from)?;
    // A slider at its end, for instance.
    let beside_only = direction_use(focused, direction.opposite()) == DirectionUse::Keep;
    let nearest = |stops: &[Stop], start| nearest(stops, start, direction, beside_only);
    let areas = path[1..]
        .iter()
        .filter_map(|&id| root.get_widget(id))
        .filter(|&widget| is_scrollable(widget));

    // `from` is entered by the edge that comes first.
    let mut start = direction.opposite().last_edge(view(focused));
    for area in std::iter::once(focused).chain(areas) {
        let view = view(area);
        let scrolls = can_scroll(area, direction);
        let reach = if scrolls {
            direction.extend(view, SCROLL_STEP)
        } else {
            view
        };
        let mut stops = Vec::new();
        for child in area.children() {
            collect_stops(child, Some(reach), &mut stops);
        }
        if let Some(widget) = nearest(&stops, start) {
            return Some(Next::Focus(widget));
        }
        if scrolls {
            return (!beside_only).then(|| Next::Scroll(area.id()));
        }
        // From here on, it is this area that is being left.
        start = if area.id() == from {
            view
        } else {
            direction.leave(start, view)
        };
    }

    let stops = shown_stops(root, scope);
    if let Some(next) = nearest(&stops, start) {
        let entered = entered_area(root, next, within, &path);
        let next = entered
            .and_then(|area| first_met(area, start, direction))
            .unwrap_or(next);
        return Some(Next::Focus(next));
    }
    if beside_only {
        return None;
    }
    // From a place on a map with no other further on, a new press goes to the map itself. A held
    // one would go to and fro between them.
    if !step.repeat
        && let Some(under) = stops
            .iter()
            .filter(|stop| stop.widget != from && stop.rect.contains_rect(start))
            .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
    {
        return Some(Next::Focus(under.widget));
    }
    if let Some(area) = readable_area(scope, direction) {
        return Some(Next::Scroll(area));
    }
    if step.repeat {
        None
    } else {
        other_end(scope, &stops, from, direction).map(Next::Focus)
    }
}

/// The ids from `widget` up to `within`, or up to the root of its subwindow.
fn path_within(
    root: &RenderRoot,
    widget: WidgetId,
    within: Option<WidgetId>,
) -> Option<Vec<WidgetId>> {
    let mut path = get_id_path(root, Some(widget));
    let len = match within {
        Some(within) => path.iter().position(|&id| id == within)? + 1,
        // The last one is the subwindow stack.
        None => path.len().checked_sub(1)?,
    };
    path.truncate(len);
    Some(path)
}

/// The other end of a single row or column that is shown whole, if `from` isn't already there.
///
/// Going round a grid, or a list with more to it than it shows, would lose the user's place.
fn other_end(
    scope: Node<'_>,
    stops: &[Stop],
    from: WidgetId,
    direction: FocusDirection,
) -> Option<WidgetId> {
    if has_hidden_content(scope, direction) {
        return None;
    }
    let shared = stops
        .iter()
        .map(|stop| Oriented::new(stop.rect, direction).across)
        .reduce(|a, b| Span {
            start: a.start.max(b.start),
            end: a.end.min(b.end),
        })?;
    if shared.start >= shared.end {
        return None;
    }
    let start = |stop: &Stop| Oriented::new(stop.rect, direction).along.start;
    let first = stops
        .iter()
        .min_by(|a, b| start(a).total_cmp(&start(b)))?
        .widget;
    (first != from).then_some(first)
}

// --- MARK: STOPS

/// The widget that takes the focus as a dialog or another part of the tree is entered.
///
/// One that only scrolls is passed over for the others, unless it has more to show.
pub(crate) fn first_stop(root: &mut RenderRoot, within: WidgetId) -> Option<WidgetId> {
    let mut stops = Vec::new();
    collect_stops(root.get_widget(within)?, None, &mut stops);
    let first = stops.first().map(|stop| stop.widget);
    first.or_else(|| find_first_focusable(root, &[], within, true))
}

fn shown_stops(root: &RenderRoot, scope: Node<'_>) -> Vec<Stop> {
    let window = root.get_kurbo_size().to_rect();
    let mut stops = Vec::new();
    collect_stops(scope, Some(window), &mut stops);
    stops
}

/// Collects the widgets from this one down that a direction can stop on, and that show in
/// `within` if there is one.
///
/// A widget that holds others is passed over for them, and one that only scrolls is a stop if it
/// has more to show.
fn collect_stops(widget: Node<'_>, within: Option<Rect>, stops: &mut Vec<Stop>) {
    let ctx = widget.ctx();
    if ctx.is_stashed() || ctx.is_disabled() {
        return;
    }
    let len_before = stops.len();
    let clip = ctx.clip_path().map(|_| view(widget));
    let inside = within.map(|part| clip.map_or(part, |clip| clip.intersect(part)));
    for child in widget.children() {
        collect_stops(child, inside, stops);
    }
    let rect = border_box_in_window(widget);
    let shows = within.is_none_or(|part| !part.intersect(rect).is_zero_area());
    if stops.len() > len_before || !shows || !ctx.accepts_focus() {
        return;
    }
    let is_stop = match widget.accessibility_role() {
        Role::ScrollBar => false,
        Role::ScrollView => is_scrollable(widget),
        _ => true,
    };
    if is_stop {
        stops.push(Stop {
            widget: widget.id(),
            rect,
        });
    }
}

fn nearest(
    stops: &[Stop],
    start: Rect,
    direction: FocusDirection,
    beside_only: bool,
) -> Option<WidgetId> {
    let mut found: Vec<(&Stop, Distance)> = stops
        .iter()
        .filter_map(|stop| Some((stop, Distance::between(start, stop.rect, direction)?)))
        .filter(|(_, distance)| distance.in_line || !beside_only)
        .collect();
    let mut nearest = None;
    // From one place on a map, the others go before the map itself, as not all of them may be
    // the nearest from there.
    while let Some(&(stop, _)) = found.iter().min_by(|(_, a), (_, b)| a.compare(b)) {
        nearest = Some(stop.widget);
        if !stop.rect.contains_rect(start) {
            break;
        }
        found.retain(|(other, _)| {
            other.widget != stop.widget && stop.rect.contains_rect(other.rect)
        });
    }
    nearest
}

// --- MARK: AREAS

fn direction_use(widget: Node<'_>, direction: FocusDirection) -> DirectionUse {
    widget.direction_use(widget.ctx(), direction)
}

fn can_scroll(widget: Node<'_>, direction: FocusDirection) -> bool {
    direction_use(widget, direction) == DirectionUse::Scroll
}

fn is_scrollable(widget: Node<'_>) -> bool {
    FocusDirection::ALL
        .iter()
        .any(|&direction| can_scroll(widget, direction))
}

/// Whether anything that shows, from this widget down, would scroll along the direction's axis.
fn has_hidden_content(widget: Node<'_>, direction: FocusDirection) -> bool {
    !widget.ctx().is_stashed()
        && (can_scroll(widget, direction)
            || can_scroll(widget, direction.opposite())
            || widget
                .children()
                .into_iter()
                .any(|child| has_hidden_content(child, direction)))
}

/// The first area that has more to show in this direction and nothing to stop on.
fn readable_area(widget: Node<'_>, direction: FocusDirection) -> Option<WidgetId> {
    if widget.ctx().is_stashed() {
        return None;
    }
    if can_scroll(widget, direction) {
        let mut stops = Vec::new();
        collect_stops(widget, None, &mut stops);
        if stops.is_empty() {
            return Some(widget.id());
        }
    }
    widget
        .children()
        .into_iter()
        .find_map(|child| readable_area(child, direction))
}

/// The outermost scrolling area that holds `next`, and none of the `left` widgets.
fn entered_area<'a>(
    root: &'a RenderRoot,
    next: WidgetId,
    within: Option<WidgetId>,
    left: &[WidgetId],
) -> Option<Node<'a>> {
    path_within(root, next, within)?
        .into_iter()
        .skip(1)
        .rev()
        .filter(|id| !left.contains(id))
        .filter_map(|id| root.get_widget(id))
        .find(|&area| is_scrollable(area))
}

/// The first stop to come to in an area that is entered in this direction, wherever it was
/// scrolled to: from below, that is the last row of a list.
fn first_met(area: Node<'_>, start: Rect, direction: FocusDirection) -> Option<WidgetId> {
    let shown_by_scrolling = FocusDirection::ALL
        .into_iter()
        .filter(|&direction| can_scroll(area, direction))
        .fold(view(area), |shown, direction| direction.extend(shown, FAR));
    let mut stops = Vec::new();
    for child in area.children() {
        collect_stops(child, Some(shown_by_scrolling), &mut stops);
    }
    let first = stops
        .iter()
        .map(|stop| Oriented::new(stop.rect, direction).along.start)
        .reduce(f64::min)?;
    // As if `start` were right before the first of them.
    let overlap = Oriented::new(start, direction).along.end - first;
    let start = direction.translate(start, -overlap.max(0.0));
    nearest(&stops, start, direction, false)
}

/// The part of the window in which an area shows its content.
fn view(area: Node<'_>) -> Rect {
    let ctx = area.ctx();
    match ctx.clip_path() {
        Some(clip) => {
            let to_window = |point| ctx.to_window(point);
            Rect::from_points(
                to_window(clip.origin()),
                to_window(Point::new(clip.x1, clip.y1)),
            )
        }
        None => border_box_in_window(area),
    }
}

fn border_box_in_window(widget: Node<'_>) -> Rect {
    let ctx = widget.ctx();
    ctx.window_transform().transform_rect_bbox(ctx.border_box())
}

// --- MARK: GEOMETRY

/// How far one rectangle is from another in some direction.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Distance {
    /// Whether it is past the first, and not over it.
    past: bool,
    /// Whether some of it is straight ahead.
    in_line: bool,
    /// Going left or right, whether it is in another row.
    off_row: bool,
    weighted: f64,
    off_center: f64,
    /// Where it is, first ahead and then across, to tell apart two that are as far.
    place: (f64, f64),
}

impl Distance {
    /// Returns `None` if `to` doesn't lie in that direction.
    ///
    /// Two that are in line may overlap, by less than half of the first. If one lies over the
    /// other, such as a button in the corner of a card, it lies towards that corner.
    fn between(from: Rect, to: Rect, direction: FocusDirection) -> Option<Self> {
        let from = Oriented::new(from, direction);
        let to = Oriented::new(to, direction);
        let in_line = from.across.overlap(to.across) > TOLERANCE;
        let min_start = if in_line {
            from.along.center()
        } else {
            from.along.end - TOLERANCE
        };
        let past = !from.contains(to);
        let leads_there = if !past {
            to.along.start >= from.along.center()
        } else if to.contains(from) {
            to.along.center() >= from.along.end
        } else {
            to.along.start >= min_start && to.along.end > from.along.end
        };
        if !leads_there {
            return None;
        }
        let ahead = (to.along.start - from.along.end).max(0.0);
        let aside = (-from.across.overlap(to.across)).max(0.0);
        Some(Self {
            past,
            in_line,
            off_row: direction.axis() == Axis::Horizontal && !in_line,
            weighted: AHEAD_WEIGHT * ahead * ahead + aside * aside,
            off_center: (to.across.center() - from.across.center()).abs(),
            place: (to.along.start, to.across.start),
        })
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.past
            .cmp(&other.past)
            .then(self.off_row.cmp(&other.off_row))
            .then(self.weighted.total_cmp(&other.weighted))
            .then(self.off_center.total_cmp(&other.off_center))
            .then(self.place.0.total_cmp(&other.place.0))
            .then(self.place.1.total_cmp(&other.place.1))
    }
}

/// A rectangle seen along a direction, so that further in that direction is always more.
#[derive(Clone, Copy, Debug)]
struct Oriented {
    along: Span,
    across: Span,
}

impl Oriented {
    fn new(rect: Rect, direction: FocusDirection) -> Self {
        let (start, end) = rect.get_coords(direction.axis());
        let along = if direction.is_forward() {
            Span { start, end }
        } else {
            Span {
                start: -end,
                end: -start,
            }
        };
        let (start, end) = rect.get_coords(direction.axis().cross());
        Self {
            along,
            across: Span { start, end },
        }
    }

    fn contains(self, other: Self) -> bool {
        self.along.contains(other.along) && self.across.contains(other.across)
    }
}

#[derive(Clone, Copy, Debug)]
struct Span {
    start: f64,
    end: f64,
}

impl Span {
    fn center(self) -> f64 {
        f64::midpoint(self.start, self.end)
    }

    fn contains(self, other: Self) -> bool {
        self.start <= other.start && other.end <= self.end
    }

    /// How much of these is shared, or how far apart they are if this is negative.
    fn overlap(self, other: Self) -> f64 {
        self.end.min(other.end) - self.start.max(other.start)
    }
}

impl FocusDirection {
    pub(crate) fn arrow_key(self) -> NamedKey {
        match self {
            Self::Up => NamedKey::ArrowUp,
            Self::Down => NamedKey::ArrowDown,
            Self::Left => NamedKey::ArrowLeft,
            Self::Right => NamedKey::ArrowRight,
        }
    }

    pub(crate) fn scroll_action(self) -> Action {
        match self {
            Self::Up => Action::ScrollUp,
            Self::Down => Action::ScrollDown,
            Self::Left => Action::ScrollLeft,
            Self::Right => Action::ScrollRight,
        }
    }

    fn offset(self, by: f64) -> Vec2 {
        let by = if self.is_forward() { by } else { -by };
        self.axis().pack_vec2(by, 0.0)
    }

    fn translate(self, rect: Rect, by: f64) -> Rect {
        rect + self.offset(by)
    }

    fn extend(self, rect: Rect, by: f64) -> Rect {
        rect.union(self.translate(rect, by))
    }

    /// The edge of `rect` that is furthest in this direction.
    fn last_edge(self, rect: Rect) -> Rect {
        let Rect { x0, y0, x1, y1 } = rect;
        match self {
            Self::Up => Rect::new(x0, y0, x1, y0),
            Self::Down => Rect::new(x0, y1, x1, y1),
            Self::Left => Rect::new(x0, y0, x0, y1),
            Self::Right => Rect::new(x1, y0, x1, y1),
        }
    }

    /// Where the focus leaves `view` from if it was at `start`: the part of it that shows, or the
    /// edge it goes out by if it has scrolled out of sight.
    fn leave(self, start: Rect, view: Rect) -> Rect {
        let shown = start.intersect(view);
        if shown.is_zero_area() {
            self.last_edge(view)
        } else {
            shown
        }
    }
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::FocusDirection::{Down, Left, Right, Up};

    const SIDE: f64 = 10.;

    fn square(x: f64, y: f64) -> Rect {
        Rect::new(x, y, x + SIDE, y + SIDE)
    }

    fn weighted(to: Rect, direction: FocusDirection) -> Option<f64> {
        Distance::between(square(50., 50.), to, direction).map(|distance| distance.weighted)
    }

    #[test]
    fn each_direction_only_leads_to_what_lies_that_way() {
        for (towards, to) in [
            (Up, square(50., 30.)),
            (Down, square(50., 70.)),
            (Left, square(30., 50.)),
            (Right, square(70., 50.)),
        ] {
            for direction in FocusDirection::ALL {
                let expected = (direction == towards).then_some(1300.);
                assert_eq!(
                    weighted(to, direction),
                    expected,
                    "{direction:?} to {towards:?}"
                );
            }
        }
    }

    #[test]
    fn a_gap_ahead_counts_for_more_than_one_to_the_side() {
        // By 5 ahead and by 7 aside: 13 * 25 + 49.
        assert_eq!(weighted(square(67., 65.), Down), Some(374.));
        // By 7 ahead and by 5 aside: 13 * 49 + 25.
        assert_eq!(weighted(square(65., 67.), Down), Some(662.));
        // One in line at a gap of 10 is as far as one with a gap of 5 that is 31.2 aside.
        assert!(weighted(square(91., 65.), Down) < weighted(square(50., 70.), Down));
        assert!(weighted(square(92., 65.), Down) > weighted(square(50., 70.), Down));
    }

    #[test]
    fn what_is_in_line_may_overlap_by_half() {
        assert_eq!(weighted(square(50., 55.), Down), Some(0.));
        assert_eq!(weighted(square(50., 54.), Down), None);
        // Beside it, it may not overlap at all.
        assert_eq!(weighted(square(70., 58.), Down), None);
        assert!(weighted(square(70., 60.), Down).is_some());
        // It has to reach further than the first.
        assert_eq!(weighted(Rect::new(45., 56., 55., 60.), Down), None);
    }

    #[test]
    fn what_lies_over_a_card_is_towards_its_corner() {
        let card = Rect::new(0., 0., 100., 60.);
        let corner = Rect::new(80., 5., 95., 20.);
        let leads = |from, to| {
            FocusDirection::ALL
                .into_iter()
                .filter(|&direction| Distance::between(from, to, direction).is_some())
                .collect::<Vec<_>>()
        };
        assert_eq!(leads(card, corner), [Up, Right]);
        assert_eq!(leads(corner, card), [Down, Left]);
        assert_eq!(leads(card, card), []);
    }

    #[test]
    fn of_two_as_far_the_first_in_the_window_is_nearer() {
        let distance = |to| Distance::between(square(50., 50.), to, Down).unwrap();
        let (left, right) = (distance(square(30., 70.)), distance(square(70., 70.)));
        assert_eq!(left.weighted, right.weighted);
        assert_eq!(left.compare(&right), Ordering::Less);
        assert_eq!(right.compare(&left), Ordering::Greater);
        // Both begin above the end of the first, and one more so.
        let (above, below) = (distance(square(50., 56.)), distance(square(50., 58.)));
        assert_eq!(above.weighted, below.weighted);
        assert_eq!(above.compare(&below), Ordering::Less);
    }

    #[test]
    fn rows_that_only_touch_are_not_the_same_row() {
        let off_row = |y| {
            let distance = Distance::between(square(50., 50.), square(70., y), Right);
            distance.map(|distance| distance.off_row)
        };
        assert_eq!(off_row(50. + SIDE), Some(true));
        assert_eq!(off_row(50. + SIDE - 1.), Some(false));
    }

    #[test]
    fn an_area_is_left_from_what_shows_or_from_its_edge() {
        let view = Rect::new(0., 0., 100., 100.);
        assert_eq!(
            Down.leave(square(20., 95.), view),
            Rect::new(20., 95., 30., 100.)
        );
        assert_eq!(
            Down.leave(square(20., 150.), view),
            Rect::new(0., 100., 100., 100.)
        );
        assert_eq!(
            Left.leave(square(20., 150.), view),
            Rect::new(0., 0., 0., 100.)
        );
    }
}
