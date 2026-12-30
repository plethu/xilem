// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Finds the widget that lies in some direction from another.

use std::cmp::Ordering;

use accesskit::{Action, Role};

use crate::app::RenderRoot;
use crate::core::keyboard::NamedKey;
use crate::core::{
    DirectionUse, FocusDirection, Handled, Widget, WidgetId, WidgetRef, scroll_step,
};
use crate::kurbo::{Axis, Point, Rect, Vec2};
use crate::passes::update::{ScrollRequest, find_first_focusable, get_id_path};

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
    /// This widget has the focus now, and what was around the last one may have scrolled.
    Moved(WidgetId),
    /// The focused widget [kept](DirectionUse::Keep) the direction for itself.
    Kept,
    /// This widget scrolled, and the focus is where it was.
    Scrolled(WidgetId),
    /// There was nothing in that direction, or nothing to start from, or a held direction
    /// [waits for more](DirectionUse::AwaitMore).
    ///
    /// A host that passes directions on that it didn't [handle](Self::handled) does so during such
    /// a wait too.
    Unmoved,
}

impl FocusOutcome {
    /// Whether the step did anything.
    pub fn handled(self) -> Handled {
        Handled::from(self != Self::Unmoved)
    }
}

type Node<'a> = WidgetRef<'a, dyn Widget>;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Next {
    Focus(WidgetId),
    Scroll(WidgetId),
    /// Scroll `area` until it shows the requested part of a widget in it.
    Show {
        area: WidgetId,
        request: ScrollRequest,
    },
}

#[derive(Clone, Copy, Debug)]
struct Stop {
    widget: WidgetId,
    /// In the window's coordinate space, and only what the areas around it show of it: from
    /// outside of an area, a widget that is partly scrolled out is no further away than the area.
    rect: Rect,
    /// Whether this is a scrolling area that shows nothing to stop on in it.
    is_area: bool,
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
    let is_left = |stop: &Stop| stop.is_area && path.contains(&stop.widget);
    let enter = |next, start| enter(root, next, start, direction, within, &path);
    let approach = |next, start| approach(root, enter(next, start)?, direction, within);
    let around = path[1..].iter().filter_map(|&id| root.get_widget(id));
    let window = root.get_kurbo_size().to_rect();
    let (origin, search_from) =
        match search_origin(focused, around.clone(), scope, window, direction) {
            Origin::Control(rect) => (rect, from),
            Origin::Clip { rect, area } => (rect, area),
            Origin::Reveal(area) => {
                return Some(Next::Show {
                    area,
                    request: ScrollRequest::focused(from, focused.ctx().border_box().size()),
                });
            }
        };
    let mut start = if search_from == from {
        direction.opposite().last_edge(view(focused))
    } else {
        origin
    };
    let areas = std::iter::once(focused)
        .chain(around)
        .skip_while(|area| area.id() != search_from);
    for area in areas {
        let view = view(area);
        if area.id() != from && !is_scrollable(area) {
            // As the stops are cut off too, `from` would else lie ahead of itself.
            if area.ctx().clip_path().is_some() {
                start = move_into(start, view);
            }
            continue;
        }
        let scrolls = can_scroll(area, direction);
        let reach = if scrolls {
            let length = view.size().get_coord(direction.axis());
            direction.extend(view, scroll_step(length))
        } else {
            view
        };
        let mut stops = Vec::new();
        for child in area.children() {
            collect_stops(child, Some(reach), None, &mut stops);
        }
        stops.retain(|stop| stop.widget != from && !is_left(stop));
        if let Some(next) = nearest(&stops, start) {
            return approach(next, start);
        }
        if scrolls {
            return if beside_only {
                None
            } else {
                scroll(root, area, direction, within)
            };
        }
        if step.repeat && direction_use(area, direction) == DirectionUse::AwaitMore {
            return None;
        }
        // From here on, it is this area that is being left.
        start = if area.id() == from {
            origin
        } else {
            direction.leave(start, view)
        };
    }

    let mut stops = Vec::new();
    collect_stops(scope, Some(window), None, &mut stops);
    stops.retain(|stop| !is_left(stop));
    if let Some(next) = nearest(&stops, start) {
        return approach(next, start);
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
        return enter(under.widget, start).map(Next::Focus);
    }
    if let Some(area) = readable_area(scope, direction) {
        return scroll(root, area, direction, within);
    }
    if step.repeat {
        None
    } else {
        let other_end = other_end(scope, &stops, from, direction)?;
        enter(other_end, direction.opposite().last_edge(view(scope))).map(Next::Focus)
    }
}

enum Origin {
    Control(Rect),
    Clip { rect: Rect, area: WidgetId },
    Reveal(WidgetId),
}

fn search_origin<'a>(
    focused: Node<'_>,
    ancestors: impl Iterator<Item = Node<'a>>,
    scope: Node<'_>,
    window: Rect,
    direction: FocusDirection,
) -> Origin {
    let control = view(focused);
    let mut rect = control;
    let mut reveal_in = None;
    let mut side_clip = None;
    let across = |rect| Oriented::new(rect, direction).across;
    let mut child = focused.ctx().widget_state;
    for area in ancestors {
        let state = area.ctx().widget_state;
        let clip = state.child_clip(child);
        let has_child_clip = child.parent_clip.is_some();
        child = state;
        let Some(clip) = clip else {
            continue;
        };
        let clip = if has_child_clip {
            state.window_transform.transform_rect_bbox(clip)
        } else {
            view(area)
        };
        let along = Oriented::new(rect, direction).along;
        let viewport = Oriented::new(clip, direction).along;
        if along.start >= viewport.end && can_scroll(area, direction) {
            reveal_in = reveal_in.or(Some(area.id()));
        }
        let clipped = move_into(rect, clip);
        if across(clipped).length() == 0.0 && across(clipped) != across(rect) {
            side_clip = Some(area.id());
        }
        rect = clipped;
    }
    let clipped = move_into(rect, window);
    if clipped.is_zero_area()
        && focused.ctx().is_focus_target()
        && let Some(area) = reveal_in
    {
        return Origin::Reveal(area);
    }
    // Keep the reading position until the search leaves the area that hid it.
    if Oriented::new(clipped, direction).along.length() == 0.0 {
        return Origin::Control(control);
    }
    if across(clipped).length() == 0.0 && across(clipped) != across(rect) {
        side_clip = Some(scope.id());
    }
    // A search inside the clip would consider controls on the hidden row.
    match side_clip {
        Some(area) => Origin::Clip {
            rect: clipped,
            area,
        },
        None => Origin::Control(clipped),
    }
}

/// Where the children of an area are in the window, to tell how far it scrolls.
pub(crate) fn places_in(root: &RenderRoot, area: WidgetId) -> Vec<(WidgetId, Point)> {
    let Some(area) = root.get_widget(area) else {
        return Vec::new();
    };
    let place = |child: Node<'_>| (child.id(), child.ctx().to_window(Point::ORIGIN));
    area.children().into_iter().map(place).collect()
}

/// Whether an area is at its end in this direction and showed nothing more by getting there, such
/// as the padding below the last row of a list.
///
/// `before` is where its children were.
pub(crate) fn ended_on_empty_space(
    root: &RenderRoot,
    area: WidgetId,
    direction: FocusDirection,
    before: &[(WidgetId, Point)],
) -> bool {
    let Some(widget) = root.get_widget(area) else {
        return false;
    };
    if has_more(widget, direction) {
        return false;
    }
    let moved = |(child, place): (WidgetId, Point)| {
        let (_, before) = before.iter().find(|(id, _)| *id == child)?;
        Some((place - *before).get_coord(direction.axis()).abs())
    };
    let moved = places_in(root, area).into_iter().filter_map(moved);
    let moved = moved.fold(0.0, f64::max);
    let edge = direction.last_edge(view(widget));
    !shows_content(root, widget, direction.opposite().extend(edge, moved))
}

/// Whether any of this part of the window shows something in this widget to see or read.
///
/// A box that paints nothing is there for the space, and what one paints behind its content
/// belongs to that.
fn shows_content(root: &RenderRoot, widget: Node<'_>, part: Rect) -> bool {
    let ctx = widget.ctx();
    if ctx.is_stashed() || part.intersect(border_box_in_window(widget)).is_zero_area() {
        return false;
    }
    let shows = |child| shows_content(root, child, part);
    widget.children().into_iter().any(shows)
        || (has_content(root, widget) && !holds_content(root, widget))
}

/// Whether there is something in this widget to see or read, wherever it is.
fn has_content(root: &RenderRoot, widget: Node<'_>) -> bool {
    match widget.accessibility_role() {
        _ if widget.ctx().is_stashed() => false,
        Role::ScrollBar => false,
        role if role != Role::GenericContainer && widget.children().is_empty() => true,
        _ => root.paints(widget.id()) || holds_content(root, widget),
    }
}

fn holds_content(root: &RenderRoot, widget: Node<'_>) -> bool {
    let mut children = widget.children().into_iter();
    children.any(|child| has_content(root, child))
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
    collect_stops(root.get_widget(within)?, None, None, &mut stops);
    let first = stops.first().map(|stop| stop.widget);
    first.or_else(|| find_first_focusable(root, &[], within, true))
}

/// As much of `rect` as is in `view`, or its nearest edge there if nothing is.
fn move_into(rect: Rect, view: Rect) -> Rect {
    let x = |x: f64| x.clamp(view.x0, view.x1);
    let y = |y: f64| y.clamp(view.y0, view.y1);
    Rect::new(x(rect.x0), y(rect.y0), x(rect.x1), y(rect.y1))
}

/// Collects the widgets from this one down that a direction can stop on, and that show in
/// `within` if there is one.
///
/// A widget that holds others is passed over for them, and one that only scrolls is a stop if it
/// has more to show, or a way in to the others if it can't take the focus itself.
///
/// `clip` is what the areas around it show, which are in the one that is searched.
fn collect_stops(
    widget: Node<'_>,
    within: Option<Rect>,
    clip: Option<Rect>,
    stops: &mut Vec<Stop>,
) {
    let ctx = widget.ctx();
    if ctx.is_stashed() || ctx.is_disabled() {
        return;
    }
    let len_before = stops.len();
    let view = ctx.clip_path().map(|_| view(widget));
    let cut = |part: Option<Rect>| match (part, view) {
        (Some(part), Some(view)) => Some(part.intersect(view)),
        (part, view) => part.or(view),
    };
    for child in widget.children() {
        collect_stops(child, within.and(cut(within)), cut(clip), stops);
    }
    let rect = border_box_in_window(widget);
    let is_out_of_sight = within.is_some_and(|part| part.intersect(rect).is_zero_area());
    if stops.len() > len_before || is_out_of_sight {
        return;
    }
    let role = widget.accessibility_role();
    let is_entrance = !ctx.accepts_focus();
    let rect = clip.map_or(rect, |clip| clip.intersect(rect));
    let rect = match role {
        Role::ScrollBar => None,
        // It leads to the stops in it that are out of sight.
        _ if is_entrance => {
            (is_scrollable(widget) && !stops_by_scrolling(widget).is_empty()).then_some(rect)
        }
        Role::ScrollView => is_scrollable(widget).then_some(rect),
        _ => Some(rect),
    };
    if let Some(rect) = rect {
        stops.push(Stop {
            widget: widget.id(),
            rect,
            is_area: is_entrance || role == Role::ScrollView,
        });
    }
}

/// The widgets in an area that a direction can stop on, wherever the area is scrolled to.
fn stops_by_scrolling(area: Node<'_>) -> Vec<Stop> {
    let shown_by_scrolling = FocusDirection::ALL
        .into_iter()
        .filter(|&direction| can_scroll(area, direction))
        .fold(view(area), |shown, direction| direction.extend(shown, FAR));
    let mut stops = Vec::new();
    for child in area.children() {
        collect_stops(child, Some(shown_by_scrolling), None, &mut stops);
    }
    stops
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
        .any(|&direction| has_more(widget, direction))
}

/// Whether there is more in this direction than shows, if not all of it has come yet.
fn has_more(widget: Node<'_>, direction: FocusDirection) -> bool {
    matches!(
        direction_use(widget, direction),
        DirectionUse::Scroll | DirectionUse::AwaitMore
    )
}

/// Whether anything that shows, from this widget down, would scroll along the direction's axis.
fn has_hidden_content(widget: Node<'_>, direction: FocusDirection) -> bool {
    !widget.ctx().is_stashed()
        && (has_more(widget, direction)
            || has_more(widget, direction.opposite())
            || widget
                .children()
                .into_iter()
                .any(|child| has_hidden_content(child, direction)))
}

/// The first area that has more to show in this direction and nothing to stop on.
fn readable_area(widget: Node<'_>, direction: FocusDirection) -> Option<Node<'_>> {
    if widget.ctx().is_stashed() {
        return None;
    }
    if can_scroll(widget, direction) {
        let mut stops = Vec::new();
        collect_stops(widget, None, None, &mut stops);
        if stops.is_empty() {
            return Some(widget);
        }
    }
    widget
        .children()
        .into_iter()
        .find_map(|child| readable_area(child, direction))
}

/// The widget to stop on if `next` is the nearest: that one, unless it lies in a scrolling area,
/// or is one, that is entered with this step.
fn enter(
    root: &RenderRoot,
    next: WidgetId,
    start: Rect,
    direction: FocusDirection,
    within: Option<WidgetId>,
    left: &[WidgetId],
) -> Option<WidgetId> {
    let mut next = entered_area(root, next, within, left)
        .and_then(|area| first_met(area, start, direction))
        .unwrap_or(next);
    loop {
        let widget = root.get_widget(next)?;
        if widget.ctx().accepts_focus() {
            return Some(next);
        }
        next = first_met(widget, start, direction)?;
    }
}

/// Goes to `stop`, or scrolls towards it if that is more than one step away, so that what lies
/// before it can be read.
fn approach(
    root: &RenderRoot,
    stop: WidgetId,
    direction: FocusDirection,
    within: Option<WidgetId>,
) -> Option<Next> {
    let along = |rect| Oriented::new(rect, direction).along;
    let mut place = along(border_box_in_window(root.get_widget(stop)?)).start;
    let mut distance = 0.0;
    let mut innermost = None;
    let mut step = 0.0;
    for id in path_within(root, stop, within)?.into_iter().skip(1) {
        let area = root.get_widget(id)?;
        let view = along(view(area));
        if place > view.end && can_scroll(area, direction) {
            distance += place - view.end;
            place = view.end;
            innermost = innermost.or(Some(area));
            step = scroll_step(view.length());
        }
    }
    match innermost {
        Some(area) if distance >= step => scroll(root, area, direction, within),
        _ => Some(Next::Focus(stop)),
    }
}

/// Scrolls `area`, once each area around it shows as much as it can of the one within.
///
/// If the outer ones went on first, `area` could be past its best place before it is read. If it
/// went first itself, nobody would see what goes by in the part of it that doesn't show.
fn scroll(
    root: &RenderRoot,
    area: Node<'_>,
    direction: FocusDirection,
    within: Option<WidgetId>,
) -> Option<Next> {
    let mut areas = path_within(root, area.id(), within)?
        .into_iter()
        .skip(1)
        .rev()
        .filter_map(|id| root.get_widget(id))
        .filter(|&outer| can_scroll(outer, direction))
        .chain(std::iter::once(area));
    let mut outer = areas.next()?;
    for inner in areas {
        if let Some(next) = show_in(outer, inner, direction) {
            return Some(next);
        }
        outer = inner;
    }
    Some(Next::Scroll(area.id()))
}

/// Scrolls `outer` in this direction to where it shows all of `inner`, or only that if `inner` is
/// longer than it. Returns `None` if it is there or past it.
fn show_in(outer: Node<'_>, inner: Node<'_>, direction: FocusDirection) -> Option<Next> {
    /// Boxes are put on whole pixels, so one can end this much further on.
    const PIXEL: f64 = 1.0;

    let along = |rect| Oriented::new(rect, direction).along;
    let (place, view) = (border_box_in_window(inner), view(outer));
    let (start, length) = (along(view).start, along(view).length());
    let is_longer = along(place).length() > length;
    let ahead = if is_longer {
        along(place).start - start
    } else {
        along(place).end - along(view).end
    };
    if ahead <= PIXEL {
        return None;
    }
    if ahead >= scroll_step(length) {
        return Some(Next::Scroll(outer.id()));
    }
    let shown = direction.translate(view, ahead).intersect(place);
    Some(Next::Show {
        area: outer.id(),
        request: ScrollRequest {
            target: inner.id(),
            rect: shown - place.origin().to_vec2(),
            room: 0.,
        },
    })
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
    let stops = stops_by_scrolling(area);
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
        let in_line = from.across.overlap(to.across) > TOLERANCE
            || (from.across.length() == 0.0 && to.across.contains(from.across));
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

#[derive(Clone, Copy, Debug, PartialEq)]
struct Span {
    start: f64,
    end: f64,
}

impl Span {
    fn length(self) -> f64 {
        self.end - self.start
    }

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
        let across = Oriented::new(start, self).across;
        let along_edge = across.length() == 0.0
            && Oriented::new(view, self).across.contains(across)
            && Oriented::new(shown, self).along.length() > 0.0;
        if shown.is_zero_area() && !along_edge {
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
