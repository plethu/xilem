// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use crate::kurbo::{Axis, Size};
use crate::layout::{LenReq, Length};

/// At the time of choosing this capacity,
/// 12 * 48 bytes = 576 bytes for the whole buffer.
///
/// With the current layout system this should be no lower than 8.
/// `(MaxContent + MinContent + FitContent(speculative) + FitContent(actual)) * 2 axes == 8`
/// A widget in a baseline-aligned row also answers for its baselines at its measured size,
/// and in a row that is measured before it's laid out, at its final size too.
/// As we get more experience with the new layout system we may find that
/// it is essential to have the minimum even higher.
const CAPACITY: usize = 12;

/// Contains a mapping of [`MeasurementInputs`] to lengths,
/// and of border-box sizes to the baselines measured at them.
///
/// Implemented as a linear search LRU cache over [`Vec`],
/// because we expect the dataset to be tiny.
///
/// We don't expect any `NaN`s to be in [`MeasurementInputs`],
/// but even if there are that is fine, because we clear the cache regularly.
#[derive(Clone, Debug)]
pub(crate) struct MeasurementCache {
    entries: Vec<Entry>,
}

#[derive(Copy, Clone, Debug)]
enum Entry {
    Length(MeasurementInputs, Length),
    /// The border-box-relative `(first, last)` baselines at a border-box size,
    /// or `None` if the widget would set none.
    Baselines(Size, Option<(f64, f64)>),
}

/// All the inputs that change [`measure`] output.
///
/// Notably this doesn't include properties, because the widget is
/// responsible for requesting layout when a relevant property changes.
///
/// [`measure`]: crate::core::Widget::measure
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct MeasurementInputs {
    axis: Axis,
    len_req: LenReq,
    cross_length: Option<Length>,
}

impl MeasurementInputs {
    /// Creates a new [`MeasurementInputs`] with the provided data.
    pub(crate) const fn new(axis: Axis, len_req: LenReq, cross_length: Option<Length>) -> Self {
        Self {
            axis,
            len_req,
            cross_length,
        }
    }
}

impl MeasurementCache {
    /// Creates a new [`MeasurementCache`].
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::with_capacity(CAPACITY),
        }
    }

    /// Inserts the `result` for the given `inputs` into the cache.
    pub(crate) fn insert(&mut self, inputs: MeasurementInputs, result: Length) {
        self.put(
            Entry::Length(inputs, result),
            |entry| matches!(entry, Entry::Length(cached, _) if *cached == inputs),
        );
    }

    /// Gets the cached result for the given `inputs`.
    pub(crate) fn get(&mut self, inputs: &MeasurementInputs) -> Option<Length> {
        match self.find(|entry| matches!(entry, Entry::Length(cached, _) if cached == inputs))? {
            Entry::Length(_, result) => Some(result),
            Entry::Baselines(..) => None,
        }
    }

    /// Inserts the `baselines` measured at border-box `size` into the cache.
    pub(crate) fn insert_baselines(&mut self, size: Size, baselines: Option<(f64, f64)>) {
        self.put(
            Entry::Baselines(size, baselines),
            |entry| matches!(entry, Entry::Baselines(cached, _) if *cached == size),
        );
    }

    /// Gets the baselines cached for border-box `size`.
    ///
    /// The outer `Option` says whether there is an entry, the inner one is the entry.
    #[expect(
        clippy::option_option,
        reason = "a missing entry differs from an entry recording no baselines"
    )]
    pub(crate) fn get_baselines(&mut self, size: Size) -> Option<Option<(f64, f64)>> {
        match self.find(|entry| matches!(entry, Entry::Baselines(cached, _) if *cached == size))? {
            Entry::Baselines(_, baselines) => Some(baselines),
            Entry::Length(..) => None,
        }
    }

    /// Gets the baselines cached for border-box `size` without marking them as recently used,
    /// so checking them doesn't change what the cache keeps.
    #[cfg(debug_assertions)]
    #[expect(
        clippy::option_option,
        reason = "a missing entry differs from an entry recording no baselines"
    )]
    pub(crate) fn peek_baselines(&self, size: Size) -> Option<Option<(f64, f64)>> {
        self.entries.iter().find_map(|entry| match entry {
            Entry::Baselines(cached, baselines) if *cached == size => Some(*baselines),
            _ => None,
        })
    }

    fn put(&mut self, entry: Entry, same: impl Fn(&Entry) -> bool) {
        if let Some(index) = self.entries.iter().position(same) {
            if index > 0 {
                // Keep recently referenced entries in front
                self.entries[0..=index].rotate_right(1);
            }
            // We already have this entry, but make sure its value is updated
            self.entries[0] = entry;
            return;
        }
        // We never grow beyond our capacity
        if self.entries.len() == CAPACITY {
            // The last entry is the least recently used
            self.entries.pop();
        }
        // New entries go to the front
        self.entries.insert(0, entry);
    }

    fn find(&mut self, matches: impl Fn(&Entry) -> bool) -> Option<Entry> {
        let index = self.entries.iter().position(matches)?;
        if index > 0 {
            // Keep recently referenced entries in front
            self.entries[0..=index].rotate_right(1);
        }
        Some(self.entries[0])
    }

    /// Clears the cache.
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }
}
