// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::ops::Range;

use crate::core::SnapArea;
use crate::widgets::portal::compute_pan_range;

/// Layout lengths are sums of floating-point offsets.
const EPSILON: f64 = 1e-9;

#[derive(Clone, Copy, Debug)]
struct Row {
    top: f64,
    bottom: f64,
    group_top: Option<f64>,
    /// Inclusive interval of resting positions for this row.
    start: f64,
    end: f64,
}

/// Where the vertical axis can rest. Tall rows have intervals of stops.
#[derive(Debug, Default)]
pub(crate) struct ScrollSnap {
    rows: Vec<Row>,
    view_length: f64,
    hint_length: f64,
    end: f64,
}

impl ScrollSnap {
    pub(crate) fn new(
        mut areas: Vec<SnapArea>,
        content_length: f64,
        view_length: f64,
        hint_length: f64,
    ) -> Self {
        // Even in a short viewport, a page must advance through a tall area.
        let hint_length = hint_length.min(view_length / 4.);
        areas.retain(|area| {
            area.rect.y0.is_finite()
                && area.rect.y1.is_finite()
                && area.rect.y1 > area.rect.y0
                && area.rect.y1 > 0.
                && area.rect.y0 < content_length
        });
        areas.sort_by(|a, b| a.rect.y0.total_cmp(&b.rect.y0));
        let mut rows: Vec<Row> = Vec::new();
        for SnapArea { rect, group } in areas {
            let top = rect.y0.max(0.);
            let bottom = rect.y1.min(content_length);
            match rows.last_mut() {
                Some(row) if top + EPSILON < row.bottom => row.bottom = row.bottom.max(bottom),
                _ => rows.push(Row {
                    top,
                    bottom,
                    group_top: group.map(|group| group.y0.max(0.)),
                    start: (top - hint_length).max(0.),
                    end: 0.,
                }),
            }
        }
        for row in &mut rows {
            row.end = if row.bottom - row.top > view_length - 2. * hint_length {
                (row.bottom - hint_length).max(row.start)
            } else {
                row.start
            };
        }
        let mut snap = Self {
            rows,
            view_length,
            hint_length,
            end: (content_length - view_length).max(0.),
        };
        if let Some(rest) = snap.ceil_row_stop(snap.end) {
            snap.end = rest;
        }
        snap
    }

    pub(crate) fn is_free(&self) -> bool {
        self.rows.is_empty() && self.hint_length == 0.
    }

    pub(crate) fn hint_length(&self) -> f64 {
        self.hint_length
    }

    pub(crate) fn end(&self) -> f64 {
        self.end
    }

    fn ceil_row_stop(&self, position: f64) -> Option<f64> {
        self.rows
            .get(self.rows.partition_point(|row| row.end < position))
            .map(|row| position.max(row.start))
    }

    fn ceil_stop(&self, position: f64) -> f64 {
        let position = position.clamp(0., self.end);
        if position == 0. || self.rows.is_empty() {
            return position;
        }
        self.ceil_row_stop(position)
            .unwrap_or(self.end)
            .min(self.end)
    }

    fn floor_stop(&self, position: f64) -> f64 {
        let position = position.clamp(0., self.end);
        if position == self.end || self.rows.is_empty() {
            return position;
        }
        self.rows[..self.rows.partition_point(|row| row.start <= position)]
            .last()
            .map_or(0., |row| position.min(row.end))
    }

    pub(crate) fn rest(&self, position: f64) -> f64 {
        let next = self.ceil_stop(position);
        let before = self.floor_stop(position);
        if position - before < next - position {
            before
        } else {
            next
        }
    }

    /// Moves at least one stop even if a key or accessibility step is shorter than a row.
    pub(crate) fn step(&self, position: f64, delta: f64) -> f64 {
        let target = self.rest(position + delta);
        if delta > 0. && target <= position {
            self.ceil_stop(position + delta)
        } else if delta < 0. && target >= position {
            self.floor_stop(position + delta)
        } else {
            target
        }
    }

    pub(crate) fn page_after(&self, position: f64) -> f64 {
        self.ceil_stop(position + self.shown(position).end - self.hint_length)
            .max(self.step(position, EPSILON))
    }

    pub(crate) fn page_before(&self, position: f64) -> f64 {
        let start = position + self.shown(position).start;
        let index = self
            .rows
            .partition_point(|row| row.bottom <= start + EPSILON);
        let bottom = if self
            .rows
            .get(index)
            .is_some_and(|row| row.top < start - EPSILON)
        {
            start
        } else {
            self.rows[..index].last().map_or(start, |row| row.bottom)
        };
        let target = self.ceil_stop(bottom - (self.view_length - self.hint_length));
        if target >= position {
            self.floor_stop(position - EPSILON)
        } else {
            target
        }
    }

    pub(crate) fn has_more(&self, position: f64) -> [bool; 2] {
        [position > EPSILON, position < self.end - EPSILON]
    }

    /// The visible band in viewport coordinates. When there is a gap, cut inside it
    /// to leave room for painting beyond a whole row's border box.
    pub(crate) fn shown(&self, position: f64) -> Range<f64> {
        let [before, after] = self.has_more(position);
        let top = if before { self.hint_length } else { 0. };
        let bottom = self.view_length - if after { self.hint_length } else { 0. };
        let first = self
            .rows
            .partition_point(|row| row.top < position + top - EPSILON);
        let end = self
            .rows
            .partition_point(|row| row.bottom <= position + bottom + EPSILON);
        let previous = |index: usize| self.rows[..index].last();
        let start = if before {
            self.cut(previous(first), self.rows.get(first), position + top, true) - position
        } else {
            0.
        };
        let end = if after {
            self.cut(self.rows.get(end), previous(end), position + bottom, false) - position
        } else {
            self.view_length
        };
        let start = start.clamp(0., self.view_length);
        start..end.clamp(start, self.view_length)
    }

    fn cut(&self, hidden: Option<&Row>, shown: Option<&Row>, line: f64, is_top: bool) -> f64 {
        if let Some(row) = hidden
            && row.start < row.end
            && row.top < line
            && line < row.bottom
        {
            return line;
        }
        let hidden = hidden.map(|row| if is_top { row.bottom } else { row.top });
        let shown = shown.map(|row| if is_top { row.top } else { row.bottom });
        match (hidden, shown) {
            (Some(hidden), Some(shown)) => f64::midpoint(hidden, shown),
            (Some(hidden), None) if is_top => hidden.max(line),
            (Some(hidden), None) => hidden.min(line),
            _ => line,
        }
    }

    /// Finds a stop that shows the row containing the target. Prefer its group and neighbors
    /// when the entire span fits. A target in a tall row can scroll independently of its edges.
    pub(crate) fn to_show(&self, position: f64, target: Range<f64>) -> f64 {
        let middle = f64::midpoint(target.start, target.end);
        let index = self.rows.partition_point(|row| row.bottom < middle);
        let last = self.rows.len().saturating_sub(1);
        if let Some(row) = self.rows.get(index).filter(|row| row.top <= middle) {
            // A transform can place the requested row above its group's origin.
            let group = row.group_top.map_or(index, |top| {
                self.rows[..index].partition_point(|row| row.top < top)
            });
            let (before, after) = (index.saturating_sub(1), (index + 1).min(last));
            for (first, end, with_group) in [
                (group.min(before), after, true),
                (group, index, true),
                (before, after, false),
                (index, index, false),
            ] {
                let first = self.rows[first];
                let end = self.rows[end];
                let mut top = first.top.min(target.start);
                if with_group && let Some(group_top) = row.group_top {
                    top = top.min(group_top);
                }
                let bottom = end.bottom.max(target.end);
                if let Some(rest) = self.fit(position, top..bottom) {
                    return rest;
                }
                // Focus may ask for room extending beyond the only place this row can rest.
                // The row's own border box still needs to show.
                if first.top == row.top
                    && end.bottom == row.bottom
                    && let Some(rest) = self.fit(position, row.top..row.bottom)
                {
                    return rest;
                }
            }
        }
        self.fit(position, target.clone()).unwrap_or_else(|| {
            let visible = self.shown(position);
            let band = (position + visible.start)..(position + visible.end);
            let new_start = compute_pan_range(band, target).start;
            self.rest((new_start - visible.start).clamp(0., self.end))
        })
    }

    fn fit(&self, position: f64, target: Range<f64>) -> Option<f64> {
        let fits_at_edge = |edge: f64| {
            let shown = self.shown(edge);
            target.start >= edge + shown.start - EPSILON && target.end <= edge + shown.end + EPSILON
        };
        let min = target.end + self.hint_length - self.view_length;
        let max = target.start - self.hint_length;
        let from = self.ceil_stop(min - EPSILON);
        let to = self.floor_stop(max + EPSILON);
        let mut best = None;
        for candidate in [
            0.,
            self.end,
            self.rest(position.max(from).min(to)),
            from,
            to,
        ] {
            if fits_at_edge(candidate)
                && best
                    .is_none_or(|best: f64| (candidate - position).abs() < (best - position).abs())
            {
                best = Some(candidate);
            }
        }
        best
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
        let content_length = if areas.is_empty() {
            5. * VIEW
        } else {
            areas.iter().map(|area| area.rect.y1).fold(0., f64::max)
        };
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
                    bottom <= shown.start || top >= shown.end,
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
    fn a_group_can_start_above_its_first_marked_row() {
        let mut areas = row_areas(12);
        for area in &mut areas[3..] {
            area.group = Some(Rect::new(0., 145., 300., 594.));
        }
        let snap = snap(areas, 290.);
        let rest = to_show_row(&snap, 400., 5);
        let shown = snap.shown(rest);
        assert!(rest + shown.start <= 145.);
        assert!(rest + shown.end >= 344.);
    }

    #[test]
    fn a_transformed_row_can_start_above_its_group() {
        let mut areas = row_areas(10);
        areas[9].group = Some(Rect::new(0., 460., 300., 510.));
        let snap = snap(areas, 90.);
        assert_eq!(shown_rows(&snap, to_show_row(&snap, 0., 9)), [9]);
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
        let mut areas = row_areas(3);
        areas.push(area(200., 1000.));
        let mixed = snap(areas, VIEW);
        assert_eq!(mixed.page_before(600.), 600. - between_hints);
        assert_eq!(long.to_show(300., 0. ..1000.), 300.);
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
            assert!(line.start - rest >= shown.start - EPSILON, "{line:?}");
            assert!(line.end - rest <= shown.end + EPSILON, "{line:?}");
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
