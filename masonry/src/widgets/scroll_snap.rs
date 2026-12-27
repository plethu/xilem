// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::ops::Range;

use crate::core::SnapArea;

/// The most that an edge moves when it is rounded to a device pixel.
const ROUNDING: f64 = 0.51;

/// How far apart two edges can be and still count as in the same place, once both are rounded.
const SLACK: f64 = 1.;

/// How much shows around an area next to a hint, for the line that shows the focus.
const OUTLINE: f64 = 5.;

/// The view is at least this many times as long as a hint, as otherwise little else would show.
const MIN_VIEW_IN_HINTS: f64 = 4.;

/// Snap areas side by side, from the top of the content.
#[derive(Clone, Copy, Debug)]
struct Row {
    top: f64,
    bottom: f64,
    /// The top of the group that the row is in.
    group_top: Option<f64>,
}

/// Where scrolling along the vertical axis comes to rest.
///
/// A position is how far the content is scrolled down. Some of the view at its top and bottom goes
/// to a hint, while there is more that way. What is left lies between two lines.
///
/// It rests wherever the first line cuts through no row, so what isn't marked as a snap area can
/// be rested on anywhere. It also rests at both ends, and all along a row that is too long to show
/// whole. A row that is cut off elsewhere is hidden. Nothing else is, apart from what a hint is
/// painted over.
#[derive(Debug, Default)]
pub(crate) struct ScrollSnap {
    /// From the top down, none of them over another.
    rows: Vec<Row>,
    content_length: f64,
    view_length: f64,
    /// The last position.
    end: f64,
    hint_length: f64,
    /// The length of what was last scrolled to. While it doesn't fit between two hints, they give
    /// way.
    target_length: f64,
}

// --- MARK: METHODS
impl ScrollSnap {
    /// Creates the places to rest for `areas`, which are in the content's coordinate space.
    ///
    /// The hints are left out if the view is short.
    pub(crate) fn new(
        mut areas: Vec<SnapArea>,
        content_length: f64,
        view_length: f64,
        hint_length: f64,
        target_length: f64,
    ) -> Self {
        let mut snap = Self {
            rows: Vec::new(),
            content_length,
            view_length,
            end: (content_length - view_length).max(0.),
            hint_length: if view_length < MIN_VIEW_IN_HINTS * hint_length {
                0.
            } else {
                hint_length
            },
            target_length,
        };
        areas.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));
        for SnapArea { rect, group } in areas {
            let bottom_before = snap.rows.last().map_or(0., |row| row.bottom);
            if let Some(row) = snap.rows.last_mut()
                && rect.y0 < row.bottom - ROUNDING
            {
                row.bottom = row.bottom.max(rect.y1);
                continue;
            }
            let mut row = Row {
                top: rect.y0,
                bottom: rect.y1,
                group_top: group.map(|group| group.y0),
            };
            // A group's title belongs to its first row.
            if let Some(group_top) = row.group_top
                && group_top >= bottom_before - ROUNDING
            {
                let titled = Row {
                    top: group_top,
                    ..row
                };
                if !snap.is_too_long(titled) {
                    row = titled;
                }
            }
            snap.rows.push(row);
        }
        snap
    }

    /// The length of a hint, or zero while there is none.
    pub(crate) fn hint_length(&self) -> f64 {
        if self.target_length > self.view_length - 2. * self.hint_length + ROUNDING {
            0.
        } else {
            self.hint_length
        }
    }

    /// How much of the view the hints can take.
    pub(crate) fn scroll_padding(&self) -> f64 {
        self.hint_length
    }

    /// What was last scrolled to is this long.
    pub(crate) fn target_length(&self) -> f64 {
        self.target_length
    }

    /// Whether there are snap areas.
    pub(crate) fn has_rows(&self) -> bool {
        !self.rows.is_empty()
    }

    fn length_between_hints(&self) -> f64 {
        self.view_length - 2. * self.hint_length()
    }

    fn is_too_long(&self, row: Row) -> bool {
        row.bottom - row.top > self.length_between_hints() + ROUNDING
    }

    /// The last place to rest before what follows this row.
    fn last_rest(&self, row: Row) -> f64 {
        if self.is_too_long(row) {
            row.bottom + self.hint_length() - self.view_length
        } else {
            row.top - self.hint_length()
        }
    }

    /// The first place to rest from `position` on.
    fn next_rest(&self, position: f64) -> f64 {
        let next = self
            .rows
            .partition_point(|row| self.last_rest(*row) < position);
        let after_row = next
            .checked_sub(1)
            .map_or(0., |before| self.rows[before].bottom - self.hint_length());
        let last = self
            .rows
            .get(next)
            .map_or(f64::INFINITY, |row| self.last_rest(*row));
        position.max(after_row.min(last)).clamp(0., self.end)
    }

    /// The last place to rest up to `position`.
    fn rest_before(&self, position: f64) -> f64 {
        if position >= self.end {
            return self.end;
        }
        let next = self
            .rows
            .partition_point(|row| row.bottom - self.hint_length() <= position);
        let last = self
            .rows
            .get(next)
            .map_or(f64::INFINITY, |row| self.last_rest(*row));
        position.min(last).max(0.)
    }

    /// The place to rest that is nearest to `position`.
    pub(crate) fn rest(&self, position: f64) -> f64 {
        let (before, next) = (self.rest_before(position), self.next_rest(position));
        if position - before < next - position {
            before
        } else {
            next
        }
    }

    /// Where to rest when asked to scroll from one position to another: no further than that,
    /// unless there is no place in between.
    pub(crate) fn step(&self, from: f64, to: f64) -> f64 {
        if to > from {
            let rest = self.rest_before(to);
            if rest > from + SLACK {
                rest
            } else {
                self.next_rest(to.min(from + SLACK))
            }
        } else {
            let rest = self.next_rest(to);
            if rest < from - SLACK {
                rest
            } else {
                self.rest_before(to.max(from - SLACK))
            }
        }
    }

    /// The position a page after `position`, where what comes next is the first that shows.
    pub(crate) fn page_after(&self, position: f64) -> f64 {
        self.step(position, self.whole(position).end - self.hint_length())
    }

    /// The position a page before `position`, where what came before is the last that shows.
    pub(crate) fn page_before(&self, position: f64) -> f64 {
        let above = self.whole(position).start;
        self.step(position, above + self.hint_length() - self.view_length)
    }

    /// Whether there is more to scroll to before `position`, and after it.
    pub(crate) fn has_more(&self, position: f64) -> [bool; 2] {
        [position >= SLACK, position <= self.end - SLACK]
    }

    /// The part of the content between the hints.
    fn between_hints(&self, position: f64) -> Range<f64> {
        let [before, after] = self
            .has_more(position)
            .map(|has_more| if has_more { self.hint_length() } else { 0. });
        position + before..position + self.view_length - after
    }

    /// The part of the content between the hints, without the rows that are hidden.
    fn whole(&self, position: f64) -> Range<f64> {
        let between = self.between_hints(position);
        let hidden_at = |line: f64| {
            let row = self.rows.partition_point(|row| row.bottom <= line + SLACK);
            self.rows
                .get(row)
                .filter(|row| row.top < line - SLACK && !self.is_too_long(**row))
        };
        let start = hidden_at(between.start).map_or(between.start, |row| row.bottom);
        let end = hidden_at(between.end).map_or(between.end, |row| row.top);
        start..end.max(start)
    }

    /// The part of the view that isn't hidden, from the top of the view.
    ///
    /// Without hints that is all of it. While it `is_moving`, rows are cut off and not hidden, so
    /// that they don't come and go.
    pub(crate) fn shown(&self, position: f64, is_moving: bool) -> Range<f64> {
        let in_view = |part: Range<f64>| {
            let start = (part.start - position).clamp(0., self.view_length);
            start..(part.end - position).clamp(start, self.view_length)
        };
        if self.hint_length() == 0. {
            return 0. ..self.view_length;
        }
        if is_moving {
            return in_view(self.between_hints(position));
        }
        let mut shown = self.whole(position);
        let [before, after] = self.has_more(position);
        if before {
            let first = self
                .rows
                .partition_point(|row| row.top < shown.start - SLACK);
            let hidden = first.checked_sub(1).map(|index| self.rows[index].bottom);
            let hidden = hidden.filter(|bottom| *bottom <= shown.start + SLACK);
            let row = self.rows.get(first).map(|row| row.top);
            shown.start = edge_beside(shown.start, hidden, row, 1.);
        }
        if after {
            let end = self
                .rows
                .partition_point(|row| row.bottom <= shown.end + SLACK);
            let hidden = self.rows.get(end).map(|row| row.top);
            let hidden = hidden.filter(|top| *top >= shown.end - SLACK);
            let row = end.checked_sub(1).map(|index| self.rows[index].bottom);
            shown.end = edge_beside(shown.end, hidden, row, -1.);
        }
        in_view(shown)
    }

    /// The position nearest to `position` that shows `target` whole.
    ///
    /// If the view is long enough, it also shows the start of the group that `target` is in, and
    /// the rows before and after it.
    ///
    /// `view_length` is that of the view as it is drawn, which can be part of a pixel shorter.
    pub(crate) fn scroll_to(&mut self, position: f64, target: Range<f64>, view_length: f64) -> f64 {
        self.view_length = view_length;
        self.target_length = target.end - target.start;
        if self.target_length > self.view_length {
            let from = target.end - self.view_length;
            return self.rest(position.clamp(target.start.min(from), target.start.max(from)));
        }

        let middle = f64::midpoint(target.start, target.end);
        let target = target.start.max(0.)..target.end.min(self.content_length);
        let index = self.rows.partition_point(|row| row.bottom < middle);
        let row = self.rows.get(index).filter(|row| row.top <= middle);
        let Some(&row) = row.filter(|row| !self.is_too_long(**row)) else {
            return self.nearest_that_shows(position, &target).0;
        };
        let before = index
            .checked_sub(1)
            .map_or(0., |index| self.rows[index].top);
        let after = self
            .rows
            .get(index + 1)
            .map_or(self.content_length, |row| row.bottom);
        let group = row.group_top.unwrap_or(row.top);
        let with_target = |from: f64, to: f64| from.min(target.start)..to.max(target.end);
        for around in [
            with_target(group.min(before), after),
            with_target(group, row.bottom),
            with_target(before, after),
        ] {
            let (position, hidden) = self.nearest_that_shows(position, &around);
            if hidden == 0. {
                return position;
            }
        }
        self.nearest_that_shows(position, &with_target(row.top, row.bottom))
            .0
    }

    /// The place to rest nearest to `position` that hides the least at either end of `part`, and
    /// how much that is.
    fn nearest_that_shows(&self, position: f64, part: &Range<f64>) -> (f64, f64) {
        // The rows are where layout puts them, and `part` can be where it is drawn.
        let slack = if self.has_rows() { ROUNDING } else { 1e-6 };
        let last = part.start - self.hint_length();
        let first = part.end + self.hint_length() - self.view_length;
        let near = position.clamp(first.min(last), first.max(last));
        [
            self.rest_before(near),
            self.next_rest(near),
            // Nearer ones can hide a row that is in `part`, if that doesn't quite fit.
            self.rest_before(first),
            self.next_rest(first),
            self.rest_before(last),
            self.next_rest(last),
            0.,
            self.end,
        ]
        .into_iter()
        .map(|rest| {
            let whole = self.whole(rest);
            let hidden = (whole.start - part.start).max(part.end - whole.end);
            (rest, if hidden <= slack { 0. } else { hidden })
        })
        .min_by(|a, b| {
            let distance = |rest: f64| (rest - position).abs();
            a.1.total_cmp(&b.1)
                .then(distance(a.0).total_cmp(&distance(b.0)))
        })
        .unwrap_or((near, 0.))
    }
}

/// Where the cover of a hint ends: at `line`, or next to it if a row starts there.
///
/// Then some of the space before the row shows, but nothing of the row that is `hidden`.
/// `inward` is 1 at the top of the view and -1 at its bottom.
fn edge_beside(line: f64, hidden: Option<f64>, row: Option<f64>, inward: f64) -> f64 {
    // From here on, larger is further into the view.
    let line = line * inward;
    let row = row.map_or(f64::INFINITY, |row| row * inward);
    let after_hidden = hidden.map_or(f64::NEG_INFINITY, |hidden| hidden * inward);
    let edge = line.min(row - OUTLINE).max(after_hidden).min(line.max(row));
    edge * inward
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use super::*;
    use crate::kurbo::Rect;

    const VIEW: f64 = 200.;
    const HINT: f64 = 18.;
    const ROW: f64 = 44.;
    /// From the start of one row to the next.
    const STEP: f64 = 50.;

    fn area(top: f64, bottom: f64) -> SnapArea {
        SnapArea {
            rect: Rect::new(0., top, 300., bottom),
            group: None,
        }
    }

    fn row_areas(count: u32) -> Vec<SnapArea> {
        (0..count)
            .map(|row| STEP * f64::from(row))
            .map(|top| area(top, top + ROW))
            .collect()
    }

    fn snap(areas: Vec<SnapArea>, view_length: f64) -> ScrollSnap {
        let content_length = areas.last().map_or(5. * VIEW, |area| area.rect.y1);
        ScrollSnap::new(areas, content_length, view_length, HINT, 0.)
    }

    fn twenty_rows() -> ScrollSnap {
        snap(row_areas(20), VIEW)
    }

    /// Rows and gaps of any length, in views of any length, with and without a hint.
    fn random_lists() -> impl Iterator<Item = ScrollSnap> {
        (1..400_u32).map(|seed| {
            let mut state = seed.wrapping_mul(0x9E37_79B9) | 1;
            let mut random = |max: u32| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                f64::from(state % max)
            };
            let view_length = 40. + random(200);
            let hint_length = if seed % 3 == 0 { 0. } else { HINT };
            let mut top = random(3) * random(150);
            let mut areas = Vec::new();
            for _ in 0..random(9) as u32 {
                let longest = if random(4) == 0. { 400 } else { 60 };
                let bottom = top + 1. + random(longest);
                areas.push(area(top, bottom));
                let longest_gap = if random(5) == 0. { 200 } else { 8 };
                top = bottom + random(3) * random(longest_gap);
            }
            let content_length = top + random(2) * random(150);
            ScrollSnap::new(areas, content_length, view_length, hint_length, 0.)
        })
    }

    /// Every whole and half position up to the end.
    fn positions(snap: &ScrollSnap) -> impl Iterator<Item = f64> + use<> {
        let end = snap.end;
        (0..)
            .map(|step| f64::from(step) * 0.5)
            .take_while(move |position| *position <= end)
            .chain([end])
    }

    /// Which rows show whole at `position`, going by what isn't covered.
    fn shown_rows(snap: &ScrollSnap, position: f64) -> Vec<usize> {
        let shown = snap.shown(position, false);
        let is_shown =
            |row: &Row| row.top - position >= shown.start && row.bottom - position <= shown.end;
        (0..snap.rows.len())
            .filter(|index| is_shown(&snap.rows[*index]))
            .collect()
    }

    fn to_show_row(snap: &mut ScrollSnap, position: f64, index: usize) -> f64 {
        let Row { top, bottom, .. } = snap.rows[index];
        snap.scroll_to(position, top..bottom, snap.view_length)
    }

    #[test]
    fn without_areas_it_rests_anywhere() {
        let snap = ScrollSnap::new(Vec::new(), 1000., VIEW, 0., 0.);
        assert_eq!(snap.end, 1000. - VIEW);
        for position in positions(&snap) {
            assert_eq!(snap.rest(position), position);
            assert_eq!(snap.shown(position, false), 0. ..VIEW);
        }
        assert_eq!(snap.step(100., 101.), 101.);
        assert_eq!(snap.step(100., 99.), 99.);
        assert_eq!(snap.page_after(100.), 100. + VIEW);
        assert_eq!(snap.page_before(500.), 500. - VIEW);
    }

    #[test]
    fn a_hint_cuts_off_no_row_where_it_rests() {
        for snap in random_lists() {
            for position in positions(&snap) {
                let rest = snap.rest(position);
                assert_eq!(snap.rest(rest), rest);
                let shown = snap.shown(rest, false);
                let hidden = [0. ..shown.start, shown.end..snap.view_length];
                for row in snap.rows.iter().filter(|row| !snap.is_too_long(**row)) {
                    let (top, bottom) = (row.top - rest, row.bottom - rest);
                    let is_cut_off = hidden.iter().any(|hidden| {
                        [hidden.start, hidden.end].iter().any(|line| {
                            top < line - SLACK
                                && bottom > line + SLACK
                                // Without a hint, the ends of the view cut off what they do.
                                && (0.5..snap.view_length - 0.5).contains(line)
                        })
                    });
                    assert!(!is_cut_off, "{row:?} at {rest} in {snap:?}");
                }
            }
        }
    }

    #[test]
    fn what_shows_is_always_in_the_view() {
        for snap in random_lists() {
            for position in positions(&snap) {
                for is_moving in [false, true] {
                    let shown = snap.shown(position, is_moving);
                    let is_in_view = 0. <= shown.start
                        && shown.start <= shown.end
                        && shown.end <= snap.view_length;
                    assert!(is_in_view, "{shown:?} at {position} in {snap:?}");
                }
            }
        }
    }

    #[test]
    fn all_of_a_list_shows_when_going_a_page_at_a_time() {
        for snap in random_lists() {
            let mut position = 0.;
            let mut shown_to = snap.whole(position).end;
            while position < snap.end {
                let next = snap.page_after(position);
                assert!(next > position, "at {position} in {snap:?}");
                position = next;
                let shown = snap.whole(position);
                assert!(shown.start <= shown_to + SLACK, "{position} in {snap:?}");
                shown_to = shown.end;
            }
            assert!(shown_to >= snap.content_length - SLACK, "{snap:?}");

            let mut shown_from = snap.whole(position).start;
            while position > 0. {
                let next = snap.page_before(position);
                assert!(next < position, "at {position} in {snap:?}");
                position = next;
                let shown = snap.whole(position);
                assert!(shown.end >= shown_from - SLACK, "{position} in {snap:?}");
                shown_from = shown.start;
            }
            assert_eq!(shown_from, 0.);
        }
    }

    #[test]
    fn it_steps_no_further_than_asked_unless_it_has_to() {
        for snap in random_lists() {
            for (length, direction) in [(20., 1.), (120., 1.), (20., -1.), (120., -1.)] {
                let (mut position, end) = if direction > 0. {
                    (0., snap.end)
                } else {
                    (snap.end, 0.)
                };
                while position != end {
                    let asked = position + direction * length;
                    let next = snap.step(position, asked);
                    let went = (next - position) * direction;
                    assert!(went > 0., "at {position} in {snap:?}");
                    if went > length {
                        let between = position + direction * (SLACK + ROUNDING);
                        let rests = [snap.next_rest(between), snap.rest_before(between)];
                        assert!(rests.contains(&next), "{position} to {next} in {snap:?}");
                    }
                    position = next;
                }
            }
        }
    }

    #[test]
    fn it_rests_with_a_row_right_under_the_hint() {
        let snap = twenty_rows();
        for index in 2..15_usize {
            let top = snap.rows[index].top;
            let rest = snap.rest(top - HINT);
            assert_eq!(rest, top - HINT);
            assert_eq!(shown_rows(&snap, rest)[0], index);
            // Partway through the row before, it goes on to this one or back to that one.
            assert_eq!(snap.rest(rest - 15.), rest - (STEP - ROW));
            assert_eq!(snap.rest(rest - 35.), rest - STEP);
        }
    }

    #[test]
    fn areas_side_by_side_are_one_row_and_those_that_touch_are_not() {
        let mut areas = row_areas(3);
        areas.push(area(STEP + 10., STEP + ROW + 3.));
        let bottom = areas[2].rect.y1;
        areas.push(area(bottom - ROUNDING / 2., bottom + ROW));
        let snap = snap(areas, VIEW);
        assert_eq!(snap.rows.len(), 4);
        assert_eq!(snap.rows[1].top, STEP);
        assert_eq!(snap.rows[1].bottom, STEP + ROW + 3.);
    }

    #[test]
    fn it_scrolls_no_further_than_it_must() {
        let mut snap = twenty_rows();
        // A row also comes with the one before and the one after it. From above, that leaves the
        // gap before them in view.
        assert_eq!(to_show_row(&mut snap, 0., 8), 6. * STEP + ROW - HINT);
        let end = snap.end;
        assert_eq!(to_show_row(&mut snap, end, 8), 7. * STEP - HINT);
        assert_eq!(to_show_row(&mut snap, 500., 1), 0.);
        assert_eq!(to_show_row(&mut snap, 0., 18), end);
        // Nothing moves if it shows already.
        assert_eq!(to_show_row(&mut snap, 0., 1), 0.);
    }

    #[test]
    fn whatever_is_scrolled_to_shows() {
        for mut snap in random_lists() {
            let (end, view_length) = (snap.end, snap.view_length);
            let mut edges = vec![0.];
            edges.extend(snap.rows.iter().flat_map(|row| [row.top, row.bottom]));
            edges.push(snap.content_length);
            // Parts of the rows and of what lies between them.
            let parts = edges.windows(2).flat_map(|part| {
                let (top, length) = (part[0], part[1] - part[0]);
                [(0., 1.), (0., 0.3), (0.3, 0.6), (0.7, 1.)]
                    .map(|(from, to)| top + from * length..top + to * length)
            });
            for target in parts.filter(|part| part.end - part.start <= view_length) {
                let left = view_length - 2. * snap.hint_length - (target.end - target.start);
                let room = (left / 2.).clamp(0., 8.);
                for from in [0., end / 2., end] {
                    let with_room = target.start - room..target.end + room;
                    let position = snap.scroll_to(from, with_room, view_length);
                    let shown = snap.whole(position);
                    assert!(
                        shown.start <= target.start + SLACK && shown.end >= target.end - SLACK,
                        "{target:?} from {from}, {shown:?} in {snap:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_row_shows_with_the_start_of_its_group_before_the_rows_around_it() {
        let shown = |index, rows: f64| {
            let mut areas = row_areas(20);
            for area in &mut areas[3..] {
                area.group = Some(Rect::new(0., STEP * 3., 300., STEP * 20.));
            }
            let mut snap = snap(areas, STEP * rows - (STEP - ROW) + 2. * HINT);
            let position = to_show_row(&mut snap, 0., index);
            shown_rows(&snap, position)
        };
        assert_eq!(shown(5, 4.), [3, 4, 5, 6]);
        assert_eq!(shown(5, 3.), [3, 4, 5]);
        assert_eq!(shown(5, 2.), [4, 5]);
        assert_eq!(shown(3, 3.), [2, 3, 4]);
    }

    #[test]
    fn the_title_of_a_group_belongs_to_its_first_row() {
        const TITLE: f64 = 30.;
        let row = |top: f64, group_top: f64| SnapArea {
            group: Some(Rect::new(0., group_top, 300., group_top + 400.)),
            ..area(top, top + ROW)
        };
        let areas = vec![
            area(0., ROW),
            row(100. + TITLE, 100.),
            row(100. + TITLE + STEP, 100.),
        ];
        let tops = |view_length| {
            let snap = snap(areas.clone(), view_length);
            snap.rows.iter().map(|row| row.top).collect::<Vec<_>>()
        };
        assert_eq!(tops(VIEW), [0., 100., 100. + TITLE + STEP]);
        // It would make the row too long to show whole.
        assert_eq!(tops(TITLE + ROW + HINT)[1], 100. + TITLE);
    }

    #[test]
    fn a_row_that_is_too_long_can_be_rested_in_and_is_cut_off() {
        let between_hints = VIEW - 2. * HINT;
        let rest = |length: f64| {
            let areas = vec![area(0., length), area(length, 2. * length)];
            snap(areas, VIEW).rest(20.)
        };
        assert_ne!(rest(between_hints), 20.);
        assert_eq!(rest(between_hints + 60.), 20.);

        let long = snap(vec![area(0., 1000.)], VIEW);
        assert_eq!(long.shown(300., false), HINT..VIEW - HINT);
        assert_eq!(long.page_after(300.), 300. + between_hints);
        assert_eq!(long.page_before(300.), 300. - between_hints);
    }

    #[test]
    fn hints_give_way_to_what_does_not_fit_between_them() {
        let mut snap = twenty_rows();
        assert_eq!(snap.hint_length(), HINT);
        snap.scroll_to(0., 300. ..300. + VIEW - HINT, VIEW);
        assert_eq!(snap.hint_length(), 0.);
        assert_eq!(snap.scroll_padding(), HINT);
        to_show_row(&mut snap, 0., 8);
        assert_eq!(snap.hint_length(), HINT);

        let short = ScrollSnap::new(row_areas(20), 1000., 4. * HINT - 1., HINT, 0.);
        assert_eq!(short.hint_length(), 0.);
    }

    #[test]
    fn the_line_around_a_row_shows_beside_a_hint() {
        let snap = twenty_rows();
        let gap = STEP - ROW;
        let shown = snap.shown(2. * STEP - HINT, false);
        assert_eq!(shown.start, HINT - OUTLINE);
        let last = 4. * STEP + ROW - (2. * STEP - HINT);
        assert_eq!(shown.end, last + gap);

        // Rows that touch leave no space for it.
        let touching = (0..20).map(|row| area(ROW * f64::from(row), ROW * f64::from(row + 1)));
        let touching = self::snap(touching.collect(), VIEW);
        assert_eq!(touching.shown(2. * ROW - HINT, false).start, HINT);
    }

    #[test]
    fn there_is_more_until_the_end() {
        let snap = twenty_rows();
        assert_eq!(snap.has_more(0.), [false, true]);
        assert_eq!(snap.has_more(STEP), [true, true]);
        assert_eq!(snap.has_more(snap.end), [true, false]);
    }
}
