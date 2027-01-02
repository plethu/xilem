// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Ending a label at its line cap with an ellipsis.

use std::num::NonZeroUsize;

use crate::core::{BrushIndex, StyleProperty, StyleSet};
use crate::parley::{FontContext, Layout, LayoutContext};
use crate::properties::TextSize;

/// The text a capped label draws in place of its own, and that text's layout.
pub(super) struct Abbreviation {
    pub(super) text: String,
    pub(super) layout: Layout<BrushIndex>,
}

/// Width tolerance for floating-point line breaking.
const EPSILON: f32 = 0.001;

/// Searches for the longest start of a text that fits a line cap once an ellipsis follows it.
pub(super) struct Abbreviator<'a> {
    pub(super) text: &'a str,
    pub(super) styles: &'a StyleSet,
    pub(super) default_size: TextSize,
    pub(super) max_advance: Option<f32>,
    pub(super) max_height: Option<f32>,
    pub(super) fonts: &'a mut FontContext,
    pub(super) layouts: &'a mut LayoutContext<BrushIndex>,
    /// Candidate layouts shaped by this search.
    pub(super) shapes: usize,
}

impl Abbreviator<'_> {
    /// The text up to `end` without trailing whitespace, optionally followed by an ellipsis.
    fn candidate(&mut self, end: usize, ellipsis: bool) -> Abbreviation {
        self.shapes += 1;
        let mut text = self.text[..end].trim_end().to_owned();
        if ellipsis {
            text.push('…');
        }
        let mut layout = Layout::new();
        let mut builder = self.layouts.ranged_builder(self.fonts, &text, 1.0, true);
        builder.push_default(StyleProperty::FontSize(self.default_size.0));
        for property in self.styles.inner().values() {
            builder.push_default(property.to_owned());
        }
        builder.build_into(&mut layout, &text);
        layout.break_all_lines(self.max_advance);
        Abbreviation { text, layout }
    }

    fn fits(&self, layout: &Layout<BrushIndex>, lines: NonZeroUsize) -> bool {
        layout.len() <= lines.get()
            && self
                .max_height
                .is_none_or(|height| layout.height() <= height)
            && self
                .max_advance
                .is_none_or(|width| layout.width() <= width + EPSILON)
    }

    /// An abbreviation of `original` within `lines`, or `None` when it already fits.
    ///
    /// If not even the ellipsis fits, the abbreviation is empty.
    pub(super) fn abbreviate(
        &mut self,
        original: &Layout<BrushIndex>,
        lines: NonZeroUsize,
    ) -> Option<Abbreviation> {
        if self.fits(original, lines) {
            return None;
        }
        let mut best = self.candidate(0, true);
        if !self.fits(&best.layout, lines) {
            return Some(self.candidate(0, false));
        }
        let Some(line) = original.get(lines.get().min(original.len()) - 1) else {
            return Some(best);
        };
        // Cut at the logical ends of the last kept line's clusters: in mixed-direction text the
        // visual run order is not the order text is dropped in.
        let mut boundaries = vec![line.text_range().start];
        for run in line.runs() {
            for cluster in run.clusters() {
                boundaries.push(cluster.text_range().end);
            }
        }
        boundaries.sort_unstable();
        boundaries.dedup();
        // Shaping is not strictly monotone, so this search keeps only a verified fit and may
        // drop slightly more text than the widest fit.
        let (mut low, mut high) = (0, boundaries.len());
        while low < high {
            let middle = low + (high - low) / 2;
            let candidate = self.candidate(boundaries[middle], true);
            if self.fits(&candidate.layout, lines) {
                best = candidate;
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        Some(best)
    }
}
