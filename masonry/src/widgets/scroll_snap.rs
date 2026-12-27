// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::ops::Range;

use crate::core::SnapArea;

/// How far past where it may start or end a row can be and still count as showing, as
/// scrolling moves by whole device pixels.
const SLACK: f64 = 1.;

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
/// A position is how far the content is scrolled down. Without rows, every position up to
/// [`end`](Self::end) is one to rest at.
#[derive(Debug, Default)]
pub(crate) struct ScrollSnap {
    /// From the top down, none of them over another.
    rows: Vec<Row>,
    content_length: f64,
    view_length: f64,
    /// What a hint that there is more takes from the view, at each end that has one.
    hint_length: f64,
}

impl ScrollSnap {
    /// Creates the places to rest for `areas`, which are in the content's coordinate space.
    pub(crate) fn new(
        mut areas: Vec<SnapArea>,
        content_length: f64,
        view_length: f64,
        hint_length: f64,
    ) -> Self {
        areas.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));
        let mut rows: Vec<Row> = Vec::new();
        for SnapArea { rect, group } in areas {
            match rows.last_mut() {
                Some(row) if rect.y0 < row.bottom => row.bottom = row.bottom.max(rect.y1),
                _ => rows.push(Row {
                    top: rect.y0,
                    bottom: rect.y1,
                    group_top: group.map(|group| group.y0),
                }),
            }
        }
        Self {
            rows,
            content_length,
            view_length,
            hint_length,
        }
    }

    /// Whether scrolling can rest anywhere and shows no hint.
    pub(crate) fn is_free(&self) -> bool {
        self.rows.is_empty() && self.hint_length == 0.
    }

    pub(crate) fn hint_length(&self) -> f64 {
        self.hint_length
    }

    /// The last position. What is left of the view then shows nothing, below the last row.
    pub(crate) fn end(&self) -> f64 {
        self.next_rest((self.content_length - self.view_length).max(0.))
    }

    /// The place to rest that is nearest to `position`.
    pub(crate) fn rest(&self, position: f64) -> f64 {
        let next = self.next_rest(position);
        let before = self
            .rows_before(next)
            .checked_sub(1)
            .map_or(0., |index| self.rest_at(index));
        if position - before < next - position {
            before
        } else {
            next
        }
    }

    /// The first place to rest from `position` on.
    ///
    /// In or just after a row that is too long to ever show whole, that is `position`.
    fn next_rest(&self, position: f64) -> f64 {
        let next = self.rows_before(position);
        let is_after_long_row = next
            .checked_sub(1)
            .is_some_and(|before| self.is_too_long(self.rows[before]));
        if next == self.rows.len() || is_after_long_row {
            return position;
        }
        self.rest_at(next)
    }

    /// How many rows start before the first one that shows whole at `position`.
    fn rows_before(&self, position: f64) -> usize {
        if position < SLACK {
            return 0;
        }
        self.rows
            .partition_point(|row| row.top < position + self.hint_length - SLACK)
    }

    /// The position with this row first, under the hint. Before the first row there is no hint.
    fn rest_at(&self, index: usize) -> f64 {
        if index == 0 {
            0.
        } else {
            self.rows[index].top - self.hint_length
        }
    }

    fn is_too_long(&self, row: Row) -> bool {
        row.bottom - row.top > self.view_length - 2. * self.hint_length
    }

    /// The position a page after `position`, where what comes next is the first that shows.
    pub(crate) fn page_after(&self, position: f64) -> f64 {
        position + self.shown(position).end - self.hint_length
    }

    /// The position a page before `position`, where what came before is the last that shows.
    pub(crate) fn page_before(&self, position: f64) -> f64 {
        let shown_from = self.shown(position).start;
        let last = self
            .rows_before(position)
            .checked_sub(1)
            .map_or(shown_from, |index| {
                shown_from.min(self.rows[index].bottom - position)
            });
        self.next_rest(position + last - (self.view_length - self.hint_length))
    }

    /// Whether there is more to scroll to before `position`, and after it.
    pub(crate) fn has_more(&self, position: f64) -> [bool; 2] {
        [position >= SLACK, position <= self.end() - SLACK]
    }

    /// The part of the view that shows whole rows at `position`, from the top of the view.
    ///
    /// Only a row that is too long to ever show whole is cut off by it.
    pub(crate) fn shown(&self, position: f64) -> Range<f64> {
        let [before, after] = self
            .has_more(position)
            .map(|has_more| if has_more { self.hint_length } else { 0. });
        let (top, bottom) = (before, self.view_length - after);
        let first = self
            .rows
            .partition_point(|row| row.top - position < top - SLACK);
        let end = self
            .rows
            .partition_point(|row| row.bottom - position <= bottom + SLACK);
        let row_in_view = |index: usize| {
            self.rows.get(index).map(|row| Row {
                top: row.top - position,
                bottom: row.bottom - position,
                ..*row
            })
        };
        let is_cut_off = |row: &Row, line: f64| row.top < line && row.bottom > line;

        let row_before = first.checked_sub(1).and_then(row_in_view);
        let start = match row_before {
            Some(row) if is_cut_off(&row, top) && self.is_too_long(row) => top,
            _ => cut_between(
                row_before.map(|row| row.bottom),
                row_in_view(first).map(|row| row.top),
                top,
            ),
        };
        let row_after = row_in_view(end);
        let last = end.checked_sub(1).and_then(row_in_view);
        let end = match row_after {
            Some(row) if is_cut_off(&row, bottom) && self.is_too_long(row) => bottom,
            _ => cut_between(
                row_after.map(|row| row.top),
                last.map(|row| row.bottom),
                bottom,
            ),
        };
        start..end
    }

    /// The position nearest to `position` that shows `target` whole.
    ///
    /// If the view is long enough, it also shows the start of the group that `target` is in, and
    /// the rows before and after it.
    pub(crate) fn to_show(&self, position: f64, target: Range<f64>) -> f64 {
        let middle = f64::midpoint(target.start, target.end);
        let index = self.rows.partition_point(|row| row.bottom < middle);
        let last = self.rows.len().saturating_sub(1);
        let group = self
            .rows
            .get(index)
            .and_then(|row| row.group_top)
            .map_or(index, |top| self.rows.partition_point(|row| row.top < top));
        let (before, after) = (index.saturating_sub(1), (index + 1).min(last));

        for (first, end) in [
            (group.min(before), after),
            (group, index),
            (before, after),
            (index, index),
        ] {
            let Some(end_row) = self.rows.get(end) else {
                break;
            };
            let top = self.rest_at(first);
            let bottom = if end == last {
                self.content_length
            } else {
                end_row.bottom + self.hint_length
            };
            if bottom - top <= self.view_length {
                return self.next_rest(position.max(bottom - self.view_length).min(top));
            }
        }
        let from = target.end + self.hint_length - self.view_length;
        self.next_rest(position.max(from).min(target.start - self.hint_length))
    }
}

/// Where to cut between the row that is hidden and the one that shows, or at `line` without
/// either. Halfway, neither has to end on the pixel that the cut does.
fn cut_between(hidden: Option<f64>, shown: Option<f64>, line: f64) -> f64 {
    match (hidden, shown) {
        (Some(hidden), Some(shown)) => f64::midpoint(hidden, shown),
        (hidden, shown) => hidden.or(shown).unwrap_or(line),
    }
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
        ScrollSnap::new(areas, content_length, view_length, HINT)
    }

    fn twenty_rows() -> ScrollSnap {
        snap(row_areas(20), VIEW)
    }

    /// Every whole and half position up to the end.
    fn positions(snap: &ScrollSnap) -> impl Iterator<Item = f64> + use<> {
        let end = snap.end();
        (0..)
            .map(|step| f64::from(step) * 0.5)
            .take_while(move |position| *position <= end)
    }

    /// Which rows show whole at `position`. None of the others show at all.
    fn shown_rows(snap: &ScrollSnap, position: f64) -> Vec<usize> {
        let shown = snap.shown(position);
        let mut whole = Vec::new();
        for (index, row) in snap.rows.iter().enumerate() {
            let (top, bottom) = (row.top - position, row.bottom - position);
            if top >= shown.start && bottom <= shown.end {
                whole.push(index);
            } else {
                assert!(
                    bottom < shown.start || top > shown.end,
                    "{index} at {position}"
                );
            }
        }
        whole
    }

    fn to_show_row(snap: &ScrollSnap, position: f64, index: usize) -> f64 {
        let Row { top, bottom, .. } = snap.rows[index];
        snap.rest(snap.to_show(position, top..bottom))
    }

    #[test]
    fn without_areas_it_rests_anywhere() {
        let snap = ScrollSnap::new(Vec::new(), 1000., VIEW, 0.);
        assert!(snap.is_free());
        assert_eq!(snap.end(), 1000. - VIEW);
        for position in positions(&snap) {
            assert_eq!(snap.rest(position), position);
            assert_eq!(snap.shown(position), 0. ..VIEW);
        }
        assert_eq!(snap.page_after(100.), 100. + VIEW);
        assert_eq!(snap.page_before(500.), 500. - VIEW);
    }

    #[test]
    fn it_rests_with_a_row_right_under_the_hint() {
        let snap = twenty_rows();
        for position in positions(&snap) {
            let rest = snap.rest(position);
            let first = snap.rows[shown_rows(&snap, rest)[0]];
            let hint = if rest > 0. { HINT } else { 0. };
            assert_eq!(first.top - rest, hint, "{position}");
            assert!((rest - position).abs() <= STEP / 2., "{position}");
            assert_eq!(snap.rest(rest), rest);
        }
    }

    #[test]
    fn as_many_rows_show_as_fit() {
        let snap = twenty_rows();
        for position in positions(&snap) {
            assert_eq!(shown_rows(&snap, snap.rest(position)).len(), 3);
        }
    }

    #[test]
    fn small_steps_add_up() {
        let snap = twenty_rows();
        let mut rests: Vec<_> = (0..10)
            .map(|step| snap.rest(f64::from(step) * 7.))
            .collect();
        rests.dedup();
        assert_eq!(rests, [0., STEP - HINT, 2. * STEP - HINT]);
    }

    #[test]
    fn areas_side_by_side_are_one_row() {
        let mut areas = row_areas(3);
        areas.push(area(STEP + 10., STEP + ROW + 3.));
        let snap = snap(areas, VIEW);
        assert_eq!(snap.rows.len(), 3);
        assert_eq!(snap.rows[1].top, STEP);
        assert_eq!(snap.rows[1].bottom, STEP + ROW + 3.);
    }

    #[test]
    fn it_scrolls_no_further_than_it_must() {
        let snap = twenty_rows();
        for from in [0., snap.end()] {
            let rest = to_show_row(&snap, from, 8);
            assert_eq!(shown_rows(&snap, rest), [7, 8, 9]);
        }
        assert_eq!(to_show_row(&snap, 500., 1), 0.);
        assert_eq!(to_show_row(&snap, 0., 18), snap.end());
    }

    #[test]
    fn a_row_shows_alone_if_that_is_all_that_fits() {
        let snap = snap(row_areas(20), ROW + 2. * HINT + 1.);
        let rest = to_show_row(&snap, 0., 8);
        assert_eq!(shown_rows(&snap, rest), [8]);
    }

    #[test]
    fn a_row_shows_with_the_start_of_its_group_before_the_rows_around_it() {
        let shown = |index, rows: f64| {
            let mut areas = row_areas(20);
            for area in &mut areas[3..] {
                area.group = Some(Rect::new(0., STEP * 3., 300., STEP * 20.));
            }
            let snap = snap(areas, STEP * rows - (STEP - ROW) + 2. * HINT);
            shown_rows(&snap, to_show_row(&snap, 0., index))
        };
        assert_eq!(shown(5, 4.), [3, 4, 5, 6]);
        assert_eq!(shown(5, 3.), [3, 4, 5]);
        assert_eq!(shown(5, 2.), [4, 5]);
        assert_eq!(shown(3, 3.), [2, 3, 4]);
    }

    #[test]
    fn every_row_shows_when_going_a_page_at_a_time() {
        for view_length in 80..220 {
            let snap = snap(row_areas(20), f64::from(view_length));
            let all: Vec<_> = (0..20).collect();

            let mut position = 0.;
            let mut seen = shown_rows(&snap, position);
            while position < snap.end() {
                let next = snap.rest(snap.page_after(position).min(snap.end()));
                assert!(next > position, "{view_length} at {position}");
                position = next;
                seen.extend(shown_rows(&snap, position));
            }
            seen.sort_unstable();
            seen.dedup();
            assert_eq!(seen, all, "{view_length}");

            let mut seen = shown_rows(&snap, position);
            while position > 0. {
                let next = snap.rest(snap.page_before(position).max(0.));
                assert!(next < position, "{view_length} at {position}");
                position = next;
                seen.extend(shown_rows(&snap, position));
            }
            seen.sort_unstable();
            seen.dedup();
            assert_eq!(seen, all, "{view_length}");
        }
    }

    #[test]
    fn a_row_that_is_too_long_can_be_rested_in_and_is_cut_off() {
        let between_hints = VIEW - 2. * HINT;
        let rest = |length: f64| {
            let areas = vec![area(0., length), area(length, 2. * length)];
            snap(areas, VIEW).rest(60.)
        };
        assert_eq!(rest(between_hints), 0.);
        assert_eq!(rest(between_hints + 1.), 60.);

        let long = snap(vec![area(0., 1000.)], VIEW);
        assert_eq!(long.shown(300.), HINT..VIEW - HINT);
        assert_eq!(long.page_after(300.), 300. + between_hints);
        assert_eq!(long.page_before(300.), 300. - between_hints);
    }

    #[test]
    fn a_line_in_a_long_row_shows_whole() {
        let mut areas = row_areas(4);
        areas[3].rect.y1 = 1000.;
        let snap = snap(areas, VIEW);
        for top in 150..900 {
            let line = f64::from(top)..f64::from(top) + 20.;
            let rest = snap.rest(snap.to_show(0., line.clone()).min(snap.end()));
            let shown = snap.shown(rest);
            assert!(line.start - rest >= shown.start - SLACK, "{line:?}");
            assert!(line.end - rest <= shown.end + SLACK, "{line:?}");
        }
    }

    #[test]
    fn there_is_more_until_the_end() {
        let snap = twenty_rows();
        assert_eq!(snap.has_more(0.), [false, true]);
        assert_eq!(snap.has_more(STEP), [true, true]);
        assert_eq!(snap.has_more(snap.end()), [true, false]);
    }
}
