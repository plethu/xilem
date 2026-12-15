// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use crate::core::{BrushIndex, StyleProperty};
use crate::parley::editing::Generation;
use crate::parley::{FontContext, LayoutContext, PlainEditor};
use crate::theme::default_text_styles;
use crate::{TextAlign, theme};

/// Bullet character used to mask protected text visually and for assistive technology.
const MASK_CHAR: char = '•';

/// Parallel masked editor and grapheme-aligned offset table for a protected [`super::TextArea`].
pub(super) struct MaskedState {
    editor: PlainEditor<BrushIndex>,
    synced_generation: Option<Generation>,
    styles_dirty: bool,
    /// Byte offsets in the real text for each grapheme cluster (plus trailing `real.len()`).
    grapheme_starts: Vec<usize>,
    /// Byte offsets in the masked text corresponding 1-to-1 with `grapheme_starts`.
    mask_starts: Vec<usize>,
}

impl MaskedState {
    pub(super) fn new() -> Self {
        let mut editor = PlainEditor::new(theme::TEXT_SIZE_NORMAL);
        default_text_styles(editor.edit_styles());
        Self {
            editor,
            synced_generation: None,
            styles_dirty: true,
            grapheme_starts: vec![0],
            mask_starts: vec![0],
        }
    }

    pub(super) fn editor(&self) -> &PlainEditor<BrushIndex> {
        &self.editor
    }

    pub(super) fn editor_mut(&mut self) -> &mut PlainEditor<BrushIndex> {
        &mut self.editor
    }

    pub(super) fn mark_styles_dirty(&mut self) {
        self.styles_dirty = true;
    }

    pub(super) fn invalidate_sync(&mut self) {
        self.synced_generation = None;
    }

    pub(super) fn set_width(&mut self, max_advance: Option<f32>) {
        self.editor.set_width(max_advance);
    }

    pub(super) fn clear(&mut self) {
        self.editor.set_text("");
        self.grapheme_starts.clear();
        self.grapheme_starts.push(0);
        self.mask_starts.clear();
        self.mask_starts.push(0);
        self.synced_generation = None;
    }

    pub(super) fn real_byte_to_mask_byte(&self, real_byte: usize) -> usize {
        let idx = self.grapheme_starts.partition_point(|&b| b < real_byte);
        let clamped = idx.min(self.mask_starts.len().saturating_sub(1));
        self.mask_starts[clamped]
    }

    pub(super) fn mask_byte_to_real_byte(&self, mask_byte: usize) -> usize {
        let idx = self.mask_starts.partition_point(|&b| b < mask_byte);
        let clamped = idx.min(self.grapheme_starts.len().saturating_sub(1));
        self.grapheme_starts[clamped]
    }

    pub(super) fn sync_from(
        &mut self,
        real_editor: &mut PlainEditor<BrushIndex>,
        text_alignment: TextAlign,
        max_advance: Option<f32>,
        fctx: &mut FontContext,
        lctx: &mut LayoutContext<BrushIndex>,
    ) {
        let real_gen = real_editor.generation();
        if self.synced_generation == Some(real_gen) && !self.styles_dirty {
            return;
        }
        if self.styles_dirty {
            let styles: Vec<StyleProperty> = real_editor
                .edit_styles()
                .inner()
                .values()
                .cloned()
                .collect();
            let mask_styles = self.editor.edit_styles();
            mask_styles.retain(|_| false);
            for prop in styles {
                mask_styles.insert(prop);
            }
            self.editor.set_alignment(text_alignment);
            self.editor.set_width(max_advance);
            self.styles_dirty = false;
        }

        // Collect grapheme cluster boundaries from Parley's layout of the real text so each
        // bullet aligns 1-to-1 with Parley's own caret stops (combining marks, ZWJ emoji,
        // and hard line breaks).
        let layout = real_editor.layout(fctx, lctx);
        let mut starts = vec![0];
        for line in layout.lines() {
            for run in line.runs() {
                for cluster in run.clusters() {
                    let range = cluster.text_range();
                    starts.push(range.start);
                    starts.push(range.end);
                }
            }
        }
        let raw = real_editor.raw_text();
        for (idx, ch) in raw.char_indices() {
            if ch == '\n' {
                starts.push(idx);
                starts.push(idx + 1);
            }
        }
        starts.push(raw.len());
        starts.sort_unstable();
        starts.dedup();

        let mut masked = String::with_capacity(starts.len().saturating_mul(MASK_CHAR.len_utf8()));
        let mut mask_starts = Vec::with_capacity(starts.len());
        mask_starts.push(0);
        for window in starts.windows(2) {
            let segment = &raw[window[0]..window[1]];
            if segment == "\n" {
                masked.push('\n');
            } else {
                masked.push(MASK_CHAR);
            }
            mask_starts.push(masked.len());
        }

        self.grapheme_starts = starts;
        self.mask_starts = mask_starts;

        let sel = real_editor.raw_selection();
        let mask_anchor = self.real_byte_to_mask_byte(sel.anchor().index());
        let mask_focus = self.real_byte_to_mask_byte(sel.focus().index());
        self.editor.set_text(&masked);
        self.editor
            .driver(fctx, lctx)
            .select_byte_range(mask_anchor, mask_focus);
        self.synced_generation = Some(real_editor.generation());
    }

    pub(super) fn apply_selection_to_real(
        &mut self,
        real_editor: &mut PlainEditor<BrushIndex>,
        fctx: &mut FontContext,
        lctx: &mut LayoutContext<BrushIndex>,
    ) {
        let sel = self.editor.raw_selection();
        let real_anchor = self.mask_byte_to_real_byte(sel.anchor().index());
        let real_focus = self.mask_byte_to_real_byte(sel.focus().index());
        let prev = real_editor.raw_selection();
        if prev.anchor().index() != real_anchor || prev.focus().index() != real_focus {
            real_editor
                .driver(fctx, lctx)
                .select_byte_range(real_anchor, real_focus);
        }
        self.synced_generation = Some(real_editor.generation());
    }
}
