// Copyright 2018 the Xilem Authors and the Druid Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;
use std::borrow::Cow;
use std::mem::{Discriminant, discriminant};

use accesskit::{Node, Role};
use tracing::{Span, trace_span};

use crate::core::keyboard::{Key, KeyState, Modifiers, NamedKey};
use crate::core::{
    AccessCtx, AccessEvent, ArcStr, BrushIndex, ChildrenIds, CursorIcon, EventCtx, Ime, ImePurpose,
    LayoutCtx, MeasureCtx, PaintCtx, PlainEditorAccessibility, PointerButton, PointerButtonEvent,
    PointerEvent, PointerUpdate, PropertiesMut, PropertiesRef, PropertyCache, QueryCtx,
    RegisterCtx, StyleProperty, TextEvent, TimerKey, Update, UpdateCtx, UsesProperty, Widget,
    WidgetId, WidgetMut, render_text, set_accesskit_brush_properties,
};
use crate::imaging::Painter;
use crate::kurbo::{Affine, Axis, Point, Rect, Size};
use crate::layout::{AsUnit, LenReq, Length};
use crate::parley::{FontContext, Layout, LayoutContext, PlainEditor};

mod history;
mod masked;
use crate::parley::editing::{Generation, PlainEditorDriver, SplitString};
use crate::properties::{CaretColor, ContentColor, SelectionColor, TextSize};
use crate::theme::default_text_styles;
use crate::util::{Duration, Instant, bounding_box_to_rect, debug_panic};
use crate::{TextAlign, theme};
use history::{History, Snapshot};
use masked::MaskedState;

/// The time for half of a cursor blink cycle.
const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(500);
const CURSOR_BLINK_TIMER: TimerKey = TimerKey::new(0);
/// The timeout after which the cursor will stop blinking and stay solid.
const CURSOR_BLINK_TIMEOUT: Duration = Duration::from_secs(10);
// TODO: These should be read from system settings, but we currently
// aren't aware of a robust way to read that cross-platform.

/// `TextArea` implements the core of interactive text.
///
/// It is used to implement [`TextInput`](super::TextInput) and [`Prose`](super::Prose).
/// It is rare that you will use a raw `TextArea` as a widget in your app; most users
/// should prefer one of those wrappers.
///
/// This ensures that the editable and read-only text have the same text selection and
/// copy/paste behaviour.
///
/// The `USER_EDITABLE` const generic parameter determines whether the text area's contents can be
/// edited by the user of the app.
/// This is true for `TextInput` and false for `Prose`.
///
/// The [`TextSize`] property supplies the font size unless a font size style is set.
///
/// This widget emits [`TextAction`] only when `USER_EDITABLE` is true.
///
/// The exact semantics of how much horizontal space this widget takes up has not been determined.
/// In particular, this has consequences when the text alignment is set.
// TODO: RichTextInput 👀
// TODO: Support for links - https://github.com/linebender/xilem/issues/360
pub struct TextArea<const USER_EDITABLE: bool> {
    /// The underlying `PlainEditor`, which provides a high-level interface for us to dispatch into.
    editor: PlainEditor<BrushIndex>,
    font_size_override: Option<f32>,
    /// Last effective size, to avoid dirtying Parley's styles on every measure.
    editor_font_size: f32,
    /// Maps the editor's layout onto AccessKit nodes.
    accessibility: PlainEditorAccessibility,
    history: History,
    composition_start: Option<Snapshot>,
    pending_changes: Option<usize>,
    /// Placeholder text exposed to accessibility APIs by an editable text area.
    placeholder: ArcStr,
    /// The generation of `editor` which we have rendered.
    ///
    /// TODO: Split into rendered and layout generation. This will make the `edited` mechanism in [`on_text_event`](Widget::on_text_event).
    rendered_generation: Generation,

    /// Whether to wrap words in this area.
    ///
    /// Note that if clipping is desired, that should be added by the parent widget.
    /// Can be set using [`set_word_wrap`](Self::set_word_wrap).
    word_wrap: bool,
    /// The value of `max_advance` when this layout was last calculated.
    ///
    /// If it has changed, we need to re-perform line-breaking.
    last_max_advance: Option<f32>,

    /// Whether to hint whilst drawing the text.
    ///
    /// Should be disabled whilst an animation involving this text is ongoing.
    /// Can be set using [`set_hint`](Self::set_hint).
    // TODO: What classes of animations? I.e does scrolling count?
    hint: bool,

    /// What key combination should trigger a newline insertion.
    /// If this is set to `InsertNewline::OnEnter` then `Enter` will insert a newline and _not_ trigger a [`TextAction::Entered`] event.
    insert_newline: InsertNewline,

    /// Whether to show the cursor when focused.
    cursor_visible: bool,

    /// When an active blink should stop.
    cursor_blink_deadline: Option<Instant>,

    /// Text alignment mirrored for masked rendering.
    text_alignment: TextAlign,

    /// Present when this text area is a protected/password field.
    masked: Option<Box<MaskedState>>,
}

// --- MARK: BUILDERS
impl TextArea<true> {
    /// Creates a new `TextArea` which can be edited.
    ///
    /// Useful for creating a styled [`TextInput`](super::TextInput).
    // This is written out fully to appease rust-analyzer; StyleProperty is imported but not recognised.
    /// To change the font size, use `with_style`, setting [`StyleProperty::FontSize`](crate::parley::StyleProperty::FontSize).
    pub fn new_editable(text: &str) -> Self {
        Self::new(text)
    }

    /// Tracks emitted changes for a controller that takes [`TextAction::Changed`] in order.
    ///
    /// Acknowledge each change with [`Self::acknowledge_change`] and apply the controller's
    /// text with [`Self::sync_text`].
    pub fn with_tracked_changes(mut self) -> Self {
        self.pending_changes = Some(0);
        self
    }

    /// Acknowledges delivery of one [`TextAction::Changed`].
    pub fn acknowledge_change(this: &mut WidgetMut<'_, Self>) {
        if let Some(pending) = &mut this.widget.pending_changes {
            *pending = pending.saturating_sub(1);
        }
    }

    /// Applies the controller's text once all tracked changes have been delivered.
    ///
    /// If the text already matches, retains the caret, selection, and undo history.
    pub fn sync_text(this: &mut WidgetMut<'_, Self>, text: &str) {
        if this.widget.pending_changes.unwrap_or(0) == 0 && this.widget.text() != text {
            Self::reset_text(this, text);
        }
    }

    /// Marks this text area as a protected (password) input.
    ///
    /// Protected text areas draw masked bullets instead of plaintext, expose
    /// [`Role::PasswordInput`] with bullet-only accessibility text runs, disable clipboard copy,
    /// cut, and undo history, signal [`ImePurpose::Password`] to the host, omit debug text, and
    /// clear widget-held text on clear and drop.
    pub fn with_protected(mut self, protected: bool) -> Self {
        self.masked = protected.then(|| Box::new(MaskedState::new()));
        self
    }

    /// The runtime equivalent of [`with_protected`](Self::with_protected).
    pub fn set_protected(this: &mut WidgetMut<'_, Self>, protected: bool) {
        if this.widget.is_protected() == protected {
            return;
        }
        if protected {
            this.widget.history = History::default();
            this.widget.composition_start = None;
            this.widget.masked = Some(Box::new(MaskedState::new()));
        } else {
            this.widget.masked = None;
        }
        this.ctx.ime_purpose_changed();
        this.ctx.request_layout();
        this.ctx.request_accessibility_update();
    }
}

impl TextArea<false> {
    /// Creates a new `TextArea` which cannot be edited by the user.
    ///
    /// Useful for creating a styled [`Prose`](super::Prose).
    // This is written out fully to appease rust-analyzer; StyleProperty is imported but not recognised.
    /// To change the font size, use `with_style`, setting [`StyleProperty::FontSize`](crate::parley::StyleProperty::FontSize).
    pub fn new_immutable(text: &str) -> Self {
        Self::new(text)
    }
}

impl<const EDITABLE: bool> TextArea<EDITABLE> {
    /// Creates a new `TextArea` with the given text and default settings.
    ///
    // This is written out fully to appease rust-analyzer; StyleProperty is imported but not recognised.
    /// To change the font size, use `with_style`, setting [`StyleProperty::FontSize`](crate::parley::StyleProperty::FontSize).
    pub fn new(text: &str) -> Self {
        let mut editor = PlainEditor::new(theme::TEXT_SIZE_NORMAL);
        default_text_styles(editor.edit_styles());
        editor.set_text(text);
        Self {
            editor,
            font_size_override: None,
            editor_font_size: theme::TEXT_SIZE_NORMAL,
            accessibility: PlainEditorAccessibility::default(),
            history: History::default(),
            composition_start: None,
            pending_changes: None,
            placeholder: "".into(),
            rendered_generation: Generation::default(),
            word_wrap: true,
            last_max_advance: None,
            hint: true,
            insert_newline: InsertNewline::default(),
            cursor_visible: true,
            cursor_blink_deadline: None,
            text_alignment: TextAlign::default(),
            masked: None,
        }
    }

    /// Sets a style property for the new text area.
    ///
    /// Style properties set by this method include [text size], [font family], [font weight],
    /// and [variable font parameters]. The styles inserted here apply to the entire text;
    /// we currently do not support inline rich text.
    ///
    /// Setting [`StyleProperty::Brush`] is not supported.
    /// Use [`ContentColor`] property instead.
    /// This is also not additive for [font family],
    /// and instead overwrites any previous font stack.
    ///
    /// To set a style property on an active text area, use [`insert_style`](Self::insert_style).
    ///
    /// [text size]: crate::parley::StyleProperty::FontSize
    /// [font family]: crate::parley::StyleProperty::FontFamily
    /// [font weight]: crate::parley::StyleProperty::FontWeight
    /// [variable font parameters]: crate::parley::StyleProperty::FontVariations
    /// [`StyleProperty::Brush`]: crate::parley::StyleProperty::Brush
    #[track_caller]
    pub fn with_style(mut self, property: impl Into<StyleProperty>) -> Self {
        self.insert_style_inner(property.into());
        self
    }

    /// Sets a style property for the new text area, returning the old value.
    ///
    /// For a font size, the returned value is the previous explicit style, if any.
    ///
    /// Most users should prefer [`with_style`](Self::with_style) instead.
    pub fn try_with_style(
        mut self,
        property: impl Into<StyleProperty>,
    ) -> (Self, Option<StyleProperty>) {
        let old = self.insert_style_inner(property.into());
        (self, old)
    }

    /// Control [word wrapping](https://en.wikipedia.org/wiki/Line_wrap_and_word_wrap) for the new text area.
    ///
    /// When enabled, the text will be laid out to fit within the available width.
    /// If word wrapping is disabled, the text will likely flow past the available area.
    /// Note that parent widgets will often clip this, so the overflow will not be visible.
    ///
    /// This widget does not currently support scrolling to the cursor,
    /// so it is recommended to leave word wrapping enabled.
    ///
    /// To modify this on an active text area, use [`set_word_wrap`](Self::set_word_wrap).
    pub fn with_word_wrap(mut self, wrap_words: bool) -> Self {
        self.word_wrap = wrap_words;
        self
    }

    /// Sets the [text alignment](https://en.wikipedia.org/wiki/Typographic_alignment) of the text.
    ///
    /// To modify this on an active text area, use [`set_text_alignment`](Self::set_text_alignment).
    pub fn with_text_alignment(mut self, text_alignment: TextAlign) -> Self {
        self.text_alignment = text_alignment;
        self.editor.set_alignment(text_alignment);
        if let Some(masked) = &mut self.masked {
            masked.mark_styles_dirty();
        }
        self
    }

    /// Sets whether [hinting](https://en.wikipedia.org/wiki/Font_hinting) will be used for this text area.
    ///
    /// Hinting is a process where text is drawn "snapped" to pixel boundaries to improve fidelity.
    /// The default is true, i.e. hinting is enabled by default.
    ///
    /// This should be set to false if the text area will be animated at creation.
    /// The kinds of relevant animations include changing variable font parameters,
    /// translating or scaling.
    /// Failing to do so will likely lead to an unpleasant shimmering effect, as different parts of the
    /// text "snap" at different times.
    ///
    /// To modify this on an active text area, use [`set_hint`](Self::set_hint).
    /// You should do so as an animation starts and ends.
    // TODO: Should we tell each widget if smooth scrolling is ongoing so they can disable their hinting?
    // Alternatively, we should automate disabling hinting at the Vello layer when composing.
    pub fn with_hint(mut self, hint: bool) -> Self {
        self.hint = hint;
        self
    }

    /// Configures how this text area handles the user pressing Enter <kbd>↵</kbd>.
    pub fn with_insert_newline(mut self, insert_newline: InsertNewline) -> Self {
        self.insert_newline = insert_newline;
        self
    }

    /// Shared logic between `with_style` and `insert_style`
    #[track_caller]
    fn insert_style_inner(&mut self, property: StyleProperty) -> Option<StyleProperty> {
        if let StyleProperty::FontSize(size) = property {
            let old = self.font_size_override.replace(size);
            self.apply_font_size(size);
            return old.map(StyleProperty::FontSize);
        }

        if let StyleProperty::Brush(idx @ BrushIndex(1..))
        | StyleProperty::UnderlineBrush(Some(idx @ BrushIndex(1..)))
        | StyleProperty::StrikethroughBrush(Some(idx @ BrushIndex(1..))) = &property
        {
            debug_panic!(
                "Can't set a non-zero brush index ({idx:?}) on a `TextArea`, as it only supports global styling.\n\
                To modify the active brush, use `set_brush` or `with_brush` instead"
            );
            None
        } else {
            if let Some(masked) = &mut self.masked {
                masked.mark_styles_dirty();
            }
            self.editor.edit_styles().insert(property)
        }
    }
}

// --- MARK: METHODS
impl<const EDITABLE: bool> TextArea<EDITABLE> {
    /// Returns the current text of this text area.
    ///
    /// To update the text of an active text area, use [`reset_text`](Self::reset_text).
    ///
    /// The return value is not just `&str` to handle IME preedits.
    pub fn text(&self) -> SplitString<'_> {
        self.editor.text()
    }

    /// Check if this text area holds nothing, including IME preedit content.
    pub fn is_empty(&self) -> bool {
        self.editor.raw_text().is_empty()
    }

    /// Returns whether this text area masks and protects its contents as a password field.
    pub fn is_protected(&self) -> bool {
        self.masked.is_some()
    }

    /// Returns the IME area from the visible editor, accounting for padding.
    ///
    /// This should only be called when the editor layout is available.
    fn ime_area(&self) -> Rect {
        let editor = match &self.masked {
            Some(masked) => masked.editor(),
            None => &self.editor,
        };
        debug_assert!(
            editor.try_layout().is_some(),
            "TextArea::ime_area should only be called when the editor layout is available"
        );
        bounding_box_to_rect(editor.ime_cursor_area())
    }
}

impl<const EDITABLE: bool> Drop for TextArea<EDITABLE> {
    fn drop(&mut self) {
        if let Some(masked) = &mut self.masked {
            self.editor.set_text("");
            masked.clear();
            self.history = History::default();
            self.composition_start = None;
        }
    }
}

// --- MARK: WIDGETMUT
impl<const EDITABLE: bool> TextArea<EDITABLE> {
    /// Sets font styling for an active text area.
    ///
    /// Style properties set by this method include [text size], [font family], [font weight],
    /// and [variable font parameters]. The styles inserted here apply to the entire text;
    /// we currently do not support inline rich text.
    ///
    /// Setting [`StyleProperty::Brush`] is not supported.
    /// Use [`ContentColor`] property instead.
    /// This is also not additive for [font family],
    /// and instead overwrites any previous font stack.
    ///
    /// This is the runtime equivalent of [`with_style`](Self::with_style).
    ///
    /// [text size]: crate::parley::StyleProperty::FontSize
    /// [font family]: crate::parley::StyleProperty::FontFamily
    /// [font weight]: crate::parley::StyleProperty::FontWeight
    /// [variable font parameters]: crate::parley::StyleProperty::FontVariations
    /// [`StyleProperty::Brush`]: crate::parley::StyleProperty::Brush
    ///
    /// For a font size, the returned value is the previous explicit style, if any.
    #[track_caller]
    pub fn insert_style(
        this: &mut WidgetMut<'_, Self>,
        property: impl Into<StyleProperty>,
    ) -> Option<StyleProperty> {
        let old = this.widget.insert_style_inner(property.into());

        this.ctx.request_layout();
        old
    }

    /// [Retains](std::vec::Vec::retain) only the styles for which `f` returns true.
    ///
    /// Styles which are removed return to Parley's default values.
    /// In most cases, these are the defaults for this widget.
    ///
    /// Removing [`FontSize`](crate::parley::StyleProperty::FontSize) restores [`TextSize`].
    pub fn retain_styles(
        this: &mut WidgetMut<'_, Self>,
        mut f: impl FnMut(&StyleProperty) -> bool,
    ) {
        this.widget
            .editor
            .edit_styles()
            .retain(|style| matches!(style, StyleProperty::FontSize(_)) || f(style));
        this.widget.font_size_override = this
            .widget
            .font_size_override
            .filter(|size| f(&StyleProperty::FontSize(*size)));
        if let Some(masked) = &mut this.widget.masked {
            masked.mark_styles_dirty();
        }

        this.ctx.request_layout();
    }

    /// Removes the style with the discriminant `property`.
    ///
    /// Styles which are removed return to Parley's default values.
    /// In most cases, these are the defaults for this widget.
    ///
    /// To get the discriminant requires constructing a valid `StyleProperty` for the
    /// the desired property and passing it to [`core::mem::discriminant`].
    /// Getting this discriminant is usually possible in a `const` context.
    ///
    /// Removing [`FontSize`](crate::parley::StyleProperty::FontSize) restores [`TextSize`].
    pub fn remove_style(
        this: &mut WidgetMut<'_, Self>,
        property: Discriminant<StyleProperty>,
    ) -> Option<StyleProperty> {
        if property == discriminant(&StyleProperty::FontSize(0.0)) {
            let old = this.widget.font_size_override.take();
            this.ctx.request_layout();
            return old.map(StyleProperty::FontSize);
        }
        let old = this.widget.editor.edit_styles().remove(property);
        if let Some(masked) = &mut this.widget.masked {
            masked.mark_styles_dirty();
        }

        this.ctx.request_layout();
        old
    }

    /// Sets the text displayed in this widget.
    ///
    /// This is likely to be disruptive if the user is focused on this widget,
    /// as it does not retain selections, and may cause undesirable interactions with IME.
    pub fn reset_text(this: &mut WidgetMut<'_, Self>, new_text: &str) {
        // If the IME is currently composing, we need to clear the compose first. This is quite
        // disruptive, but we've warned about that. The platform's state is not reset, and the
        // preedit will show up again when the platform updates it.
        if this.widget.editor.is_composing() {
            let (fctx, lctx) = this.ctx.text_contexts();
            this.widget.editor.driver(fctx, lctx).clear_compose();
        }
        this.widget.history = History::default();
        this.widget.composition_start = None;
        this.widget.editor.set_text(new_text);

        let (fctx, lctx) = this.ctx.text_contexts();
        this.widget.editor.driver(fctx, lctx).move_to_text_end();
        if let Some(masked) = &mut this.widget.masked {
            if new_text.is_empty() {
                masked.clear();
            } else {
                masked.invalidate_sync();
            }
        }

        this.ctx.request_layout();
    }

    /// Sets [word wrapping](https://en.wikipedia.org/wiki/Line_wrap_and_word_wrap) for the text area.
    ///
    /// When enabled, the text will be laid out to fit within the available width.
    /// If word wrapping is disabled, the text will likely flow past the available area.
    /// Note that parent widgets will often clip this, so the overflow will not be visible.
    ///
    /// This widget does not currently support scrolling to the cursor,
    /// so it is recommended to leave word wrapping enabled.
    ///
    /// The runtime equivalent of [`with_word_wrap`](Self::with_word_wrap).
    pub fn set_word_wrap(this: &mut WidgetMut<'_, Self>, wrap_words: bool) {
        this.widget.word_wrap = wrap_words;
        this.ctx.request_layout();
    }

    /// Sets the [text alignment](https://en.wikipedia.org/wiki/Typographic_alignment) of the text.
    ///
    /// The runtime equivalent of [`with_text_alignment`](Self::with_text_alignment).
    pub fn set_text_alignment(this: &mut WidgetMut<'_, Self>, text_alignment: TextAlign) {
        this.widget.text_alignment = text_alignment;
        this.widget.editor.set_alignment(text_alignment);
        if let Some(masked) = &mut this.widget.masked {
            masked.mark_styles_dirty();
        }

        this.ctx.request_layout();
    }

    /// Configures how this text area handles the user pressing Enter <kbd>↵</kbd>.
    pub fn set_insert_newline(this: &mut WidgetMut<'_, Self>, insert_newline: InsertNewline) {
        this.widget.insert_newline = insert_newline;
        this.ctx.request_accessibility_update();
    }

    pub(super) fn set_placeholder(this: &mut WidgetMut<'_, Self>, placeholder: impl Into<ArcStr>) {
        this.widget.placeholder = placeholder.into();
        this.ctx.request_accessibility_update();
    }

    /// Sets whether [hinting](https://en.wikipedia.org/wiki/Font_hinting) will be used for this text area.
    ///
    /// The runtime equivalent of [`with_hint`](Self::with_hint).
    /// For full documentation, see that method.
    pub fn set_hint(this: &mut WidgetMut<'_, Self>, hint: bool) {
        this.widget.hint = hint;
        this.ctx.request_paint_only();
    }

    /// Sets the selection to the given byte range.
    ///
    /// No-op if either index is not a char boundary.
    pub fn select_byte_range(this: &mut WidgetMut<'_, Self>, start: usize, end: usize) {
        let (fctx, lctx) = this.ctx.text_contexts();
        this.widget
            .editor
            .driver(fctx, lctx)
            .select_byte_range(start, end);
        if let Some(masked) = &mut this.widget.masked {
            masked.invalidate_sync();
        }
        this.ctx.request_render();
    }

    /// Sets the selection to the first instance of the given text.
    ///
    /// This is mostly useful for testing.
    ///
    /// No-op if the text isn't found.
    pub fn select_text(this: &mut WidgetMut<'_, Self>, text: &str) {
        let Some(start) = this.widget.text().to_string().find(text) else {
            return;
        };
        let end = start + text.len();
        Self::select_byte_range(this, start, end);
    }
}

/// Text in a text area has been changed or submitted with enter.
#[derive(PartialEq, Debug)]
// TODO: Should this be two different structs?
pub enum TextAction {
    /// The text has been changed.
    Changed(String),
    /// The text has been submitted with the enter key.
    ///
    /// Whether this action gets emitted depends on the [`InsertNewline`] setting
    /// and with [`InsertNewline::OnShiftEnter`] also on if the shift key is pressed.
    Entered(String),
    /// The Escape key was pressed, signalling a cancel action.
    Cancelled,
    // TODO: TextCursor changed, ImeChanged
}

/// The `(first, last)` baselines of `layout`'s lines, or `None` without lines.
fn line_baselines(layout: &Layout<BrushIndex>) -> Option<(f64, f64)> {
    let first = layout.get(0)?;
    let last = layout.get(layout.len() - 1)?;
    Some((
        first.metrics().baseline as f64,
        last.metrics().baseline as f64,
    ))
}

impl<const USER_EDITABLE: bool> TextArea<USER_EDITABLE> {
    fn apply_default_text_size(&mut self, props: &PropertiesRef<'_>, cache: &mut PropertyCache) {
        if self.font_size_override.is_none() {
            self.apply_font_size(props.get_copy::<TextSize>(cache).0);
        }
    }

    fn apply_font_size(&mut self, size: f32) {
        if self.editor_font_size != size {
            self.editor_font_size = size;
            self.editor
                .edit_styles()
                .insert(StyleProperty::FontSize(size));
            if let Some(masked) = &mut self.masked {
                masked.mark_styles_dirty();
            }
        }
    }

    /// Returns what `f` reads from the editor's layout at `max_advance`, for measurement.
    fn speculative_layout<R>(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        max_advance: Option<f32>,
        f: impl FnOnce(&Layout<BrushIndex>) -> R,
    ) -> R {
        let (fctx, lctx) = ctx.text_contexts();
        let editor = match &mut self.masked {
            Some(masked) => {
                masked.sync_from(
                    &mut self.editor,
                    self.text_alignment,
                    self.last_max_advance,
                    fctx,
                    lctx,
                );
                masked.editor_mut()
            }
            None => &mut self.editor,
        };

        let mut reset_max_advance = None;
        if self.last_max_advance != max_advance {
            reset_max_advance = Some(self.last_max_advance);
            editor.set_width(max_advance);
            self.last_max_advance = max_advance;
        }

        // TODO: PlainEditor::layout will do alignment and all,
        //       but that's potentially wasted work for measure.
        //       Should probably split up that PlainEditor method.

        let result = f(editor.layout(fctx, lctx));

        // TODO: Remove this hack and do efficient side-effect free measurement with no alignment
        // HACK: Perform layout again with the old value so that speculative measure() calls
        //       won't affect paint() calls which expect the old layout() result to be present.
        if let Some(reset_max_advance) = reset_max_advance {
            editor.set_width(reset_max_advance);
            self.last_max_advance = reset_max_advance;
            editor.refresh_layout(fctx, lctx);
        }

        result
    }
}

// --- MARK: IMPL WIDGET
impl<const EDITABLE: bool> TextArea<EDITABLE> {
    fn history_snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.editor.raw_text().to_owned(),
            selection: self.history_selection(),
        }
    }

    fn history_selection(&self) -> [usize; 2] {
        let selection = self.editor.raw_selection();
        [selection.anchor().index(), selection.focus().index()]
    }

    fn normalize_external_text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        match self.insert_newline {
            InsertNewline::Never => {
                if text.contains(['\r', '\n']) {
                    Cow::Owned(text.chars().filter(|&c| c != '\r' && c != '\n').collect())
                } else {
                    Cow::Borrowed(text)
                }
            }
            InsertNewline::OnEnter | InsertNewline::OnShiftEnter => {
                if text.contains('\r') {
                    Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
                } else {
                    Cow::Borrowed(text)
                }
            }
        }
    }

    fn navigate_visible(
        &mut self,
        fctx: &mut FontContext,
        lctx: &mut LayoutContext<BrushIndex>,
        f: impl FnOnce(&mut PlainEditorDriver<'_, BrushIndex>),
    ) {
        if let Some(masked) = &mut self.masked {
            masked.sync_from(
                &mut self.editor,
                self.text_alignment,
                self.last_max_advance,
                fctx,
                lctx,
            );
            f(&mut masked.editor_mut().driver(fctx, lctx));
            masked.apply_selection_to_real(&mut self.editor, fctx, lctx);
        } else {
            f(&mut self.editor.driver(fctx, lctx));
        }
    }

    fn replace_selected_text(
        &mut self,
        ctx: &mut EventCtx<'_>,
        text: &str,
        before: Option<Snapshot>,
    ) {
        let normalized = self.normalize_external_text(text);
        if !normalized.is_empty() || self.editor.selected_text().is_some_and(|s| !s.is_empty()) {
            let (fctx, lctx) = ctx.text_contexts();
            self.editor
                .driver(fctx, lctx)
                .insert_or_replace_selection(normalized.as_ref());
            self.finish_external_edit(ctx, before);
        }
    }

    fn submit_change(&mut self, ctx: &mut EventCtx<'_>, text: String) {
        if let Some(pending) = &mut self.pending_changes {
            *pending += 1;
        }
        ctx.submit_action::<TextAction>(TextAction::Changed(text));
    }

    fn finish_external_edit(&mut self, ctx: &mut EventCtx<'_>, before: Option<Snapshot>) {
        if let Some(masked) = &mut self.masked {
            masked.invalidate_sync();
        }
        if let Some(before) = before {
            let selection = self.history_selection();
            self.history
                .record(before, self.editor.raw_text(), selection);
        }
        let new_generation = self.editor.generation();
        if new_generation != self.rendered_generation {
            self.submit_change(ctx, self.text().into_iter().collect());
            ctx.request_layout();
            self.rendered_generation = new_generation;
        }
    }

    fn replay_history(&mut self, ctx: &mut EventCtx<'_>, redo: bool) {
        let replay = if redo {
            self.history.redo()
        } else {
            self.history.undo()
        };
        let Some(replay) = replay else {
            return;
        };
        let (fctx, lctx) = ctx.text_contexts();
        let mut driver = self.editor.driver(fctx, lctx);
        driver.select_byte_range(replay.range.start, replay.range.end);
        driver.insert_or_replace_selection(&replay.text);
        driver.select_byte_range(replay.selection[0], replay.selection[1]);
        self.rendered_generation = self.editor.generation();
        self.submit_change(ctx, self.editor.raw_text().to_owned());
        ctx.request_layout();
    }
}

fn action_modifier(modifiers: Modifiers) -> bool {
    !modifiers.contains(Modifiers::ALT_GRAPH)
        && if cfg!(target_os = "macos") {
            modifiers.meta()
        } else {
            modifiers.ctrl()
        }
}

/// Returns whether a named key is a dead, compose, or input-method key that
/// belongs to text composition rather than host shortcuts.
fn is_ime_or_composition_key(key: NamedKey) -> bool {
    matches!(
        key,
        NamedKey::AllCandidates
            | NamedKey::Alphanumeric
            | NamedKey::CodeInput
            | NamedKey::Compose
            | NamedKey::Convert
            | NamedKey::Dead
            | NamedKey::FinalMode
            | NamedKey::ModeChange
            | NamedKey::NextCandidate
            | NamedKey::NonConvert
            | NamedKey::PreviousCandidate
            | NamedKey::Process
            | NamedKey::SingleCandidate
            | NamedKey::HangulMode
            | NamedKey::HanjaMode
            | NamedKey::JunjaMode
            | NamedKey::Eisu
            | NamedKey::Hankaku
            | NamedKey::Hiragana
            | NamedKey::HiraganaKatakana
            | NamedKey::KanaMode
            | NamedKey::KanjiMode
            | NamedKey::Katakana
            | NamedKey::Romaji
            | NamedKey::Zenkaku
            | NamedKey::ZenkakuHankaku
    )
}

impl<const EDITABLE: bool> UsesProperty<TextSize> for TextArea<EDITABLE> {}

impl<const EDITABLE: bool> Widget for TextArea<EDITABLE> {
    type Action = TextAction;

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        if self.editor.is_composing() {
            return;
        }

        match event {
            PointerEvent::Down(PointerButtonEvent {
                button: None | Some(PointerButton::Primary),
                state,
                ..
            }) if !ctx.has_pointer_capture() || ctx.is_pointer_capture_target() => {
                let cursor_pos = ctx.local_position(state.position);
                let (fctx, lctx) = ctx.text_contexts();
                if let Some(masked) = &mut self.masked {
                    masked.sync_from(
                        &mut self.editor,
                        self.text_alignment,
                        self.last_max_advance,
                        fctx,
                        lctx,
                    );
                    {
                        let mut drv = masked.editor_mut().driver(fctx, lctx);
                        if state.count >= 2 {
                            drv.select_all();
                        } else if state.modifiers.shift() {
                            drv.shift_click_extension(cursor_pos.x as f32, cursor_pos.y as f32);
                        } else {
                            drv.move_to_point(cursor_pos.x as f32, cursor_pos.y as f32);
                        }
                    }
                    masked.apply_selection_to_real(&mut self.editor, fctx, lctx);
                } else {
                    let mut drv = self.editor.driver(fctx, lctx);
                    match state.count {
                        2 => drv.select_word_at_point(cursor_pos.x as f32, cursor_pos.y as f32),
                        3 => {
                            drv.select_hard_line_at_point(cursor_pos.x as f32, cursor_pos.y as f32);
                        }
                        _ => {
                            if state.modifiers.shift() {
                                drv.shift_click_extension(cursor_pos.x as f32, cursor_pos.y as f32);
                            } else {
                                drv.move_to_point(cursor_pos.x as f32, cursor_pos.y as f32);
                            }
                        }
                    }
                }
                let new_generation = self.editor.generation();
                if new_generation != self.rendered_generation {
                    ctx.request_render();
                    ctx.set_ime_area(self.ime_area());
                    self.rendered_generation = new_generation;
                }
                ctx.request_focus();
                ctx.capture_pointer();
            }
            PointerEvent::Move(PointerUpdate { current, .. })
                if ctx.is_pointer_capture_target() =>
            {
                let cursor_pos = ctx.local_position(current.position);
                let (fctx, lctx) = ctx.text_contexts();
                if let Some(masked) = &mut self.masked {
                    masked.sync_from(
                        &mut self.editor,
                        self.text_alignment,
                        self.last_max_advance,
                        fctx,
                        lctx,
                    );
                    masked
                        .editor_mut()
                        .driver(fctx, lctx)
                        .extend_selection_to_point(cursor_pos.x as f32, cursor_pos.y as f32);
                    masked.apply_selection_to_real(&mut self.editor, fctx, lctx);
                } else {
                    self.editor
                        .driver(fctx, lctx)
                        .extend_selection_to_point(cursor_pos.x as f32, cursor_pos.y as f32);
                }
                let new_generation = self.editor.generation();
                if new_generation != self.rendered_generation {
                    ctx.request_render();
                    ctx.set_ime_area(self.ime_area());
                    self.rendered_generation = new_generation;
                }
            }
            _ => {}
        }
    }

    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        if ctx.is_window_focused()
            && ctx.is_focus_target()
            && !matches!(event, TextEvent::WindowFocusChange(false))
        {
            if !self.cursor_visible {
                self.cursor_visible = true;
                ctx.request_paint_only();
            }
            self.cursor_blink_deadline = Some(ctx.now() + CURSOR_BLINK_TIMEOUT);
            ctx.set_timer(CURSOR_BLINK_TIMER, CURSOR_BLINK_INTERVAL);
        } else {
            self.cursor_blink_deadline = None;
            ctx.cancel_timer(CURSOR_BLINK_TIMER);
        }

        // Store only committed changes. A composition is one transaction, regardless of preedit updates.
        // Protected inputs never keep undo/redo history.
        let mut before = if EDITABLE {
            match event {
                TextEvent::Keyboard(key)
                    if key.state == KeyState::Down && !self.editor.is_composing() =>
                {
                    let action_mod = action_modifier(key.modifiers);
                    if let Key::Character(character) = &key.key {
                        if action_mod && character.eq_ignore_ascii_case("v") {
                            if ctx.request_clipboard() {
                                ctx.set_handled();
                            }
                            return;
                        }
                        let undo = action_mod && character.eq_ignore_ascii_case("z");
                        let redo = action_mod && character.eq_ignore_ascii_case("y");
                        if undo || redo {
                            if !self.is_protected() {
                                self.replay_history(ctx, redo || key.modifiers.shift());
                            }
                            ctx.set_handled();
                            return;
                        }
                    }
                    self.composition_start = None;
                    (!self.is_protected()).then(|| self.history_snapshot())
                }
                TextEvent::Ime(Ime::Preedit(text, _)) => {
                    if !text.is_empty() && !self.editor.is_composing() {
                        self.composition_start = Some(self.history_snapshot());
                    }
                    None
                }
                TextEvent::Ime(Ime::Disabled) => None,
                TextEvent::Ime(Ime::Commit(_)) | TextEvent::ClipboardPaste(_) => {
                    if self.is_protected() {
                        self.composition_start = None;
                        None
                    } else {
                        Some(
                            self.composition_start
                                .take()
                                .unwrap_or_else(|| self.history_snapshot()),
                        )
                    }
                }
                _ => None,
            }
        } else {
            None
        };

        match event {
            TextEvent::Keyboard(key_event) => {
                if self.editor.is_composing() {
                    ctx.set_handled();
                    return;
                }
                if key_event.state != KeyState::Down {
                    return;
                }
                let shift = key_event.modifiers.shift();
                let action_mod = action_modifier(key_event.modifiers);
                // Unhandled command chords must not fall through to literal text.
                // Option text and explicit AltGraph remain text-producing input.
                let inserts_text = key_event.modifiers.contains(Modifiers::ALT_GRAPH)
                    || !(key_event.modifiers.ctrl() || key_event.modifiers.meta());
                let (fctx, lctx) = ctx.text_contexts();
                // Whether the text was changed.
                let mut edited = false;
                match &key_event.key {
                    // Cut
                    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
                    Key::Character(x)
                        if EDITABLE && action_mod && x.as_str().eq_ignore_ascii_case("x") =>
                    {
                        if !self.is_protected()
                            && let Some(text) = self.editor.selected_text()
                            && !text.is_empty()
                        {
                            let text = text.to_string();
                            self.editor.driver(fctx, lctx).delete_selection();
                            edited = true;
                            ctx.set_clipboard(text);
                        }
                    }
                    // Copy
                    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
                    Key::Character(c) if action_mod && c.as_str().eq_ignore_ascii_case("c") => {
                        if !self.is_protected()
                            && let Some(text) = self.editor.selected_text()
                            && !text.is_empty()
                        {
                            ctx.set_clipboard(text.to_string());
                        }
                    }
                    Key::Character(a) if action_mod && a.as_str().eq_ignore_ascii_case("a") => {
                        self.navigate_visible(fctx, lctx, |drv| {
                            if shift {
                                drv.collapse_selection();
                            } else {
                                drv.select_all();
                            }
                        });
                    }
                    Key::Named(NamedKey::ArrowLeft) => {
                        let protected = self.is_protected();
                        self.navigate_visible(fctx, lctx, |drv| {
                            if action_mod {
                                if protected {
                                    if shift {
                                        drv.select_to_text_start();
                                    } else {
                                        drv.move_to_text_start();
                                    }
                                } else if shift {
                                    drv.select_word_left();
                                } else {
                                    drv.move_word_left();
                                }
                            } else if shift {
                                drv.select_left();
                            } else {
                                drv.move_left();
                            }
                        });
                    }
                    Key::Named(NamedKey::ArrowRight) => {
                        let protected = self.is_protected();
                        self.navigate_visible(fctx, lctx, |drv| {
                            if action_mod {
                                if protected {
                                    if shift {
                                        drv.select_to_text_end();
                                    } else {
                                        drv.move_to_text_end();
                                    }
                                } else if shift {
                                    drv.select_word_right();
                                } else {
                                    drv.move_word_right();
                                }
                            } else if shift {
                                drv.select_right();
                            } else {
                                drv.move_right();
                            }
                        });
                    }
                    Key::Named(NamedKey::ArrowUp) => {
                        self.navigate_visible(fctx, lctx, |drv| {
                            if shift {
                                drv.select_up();
                            } else {
                                drv.move_up();
                            }
                        });
                    }
                    Key::Named(NamedKey::ArrowDown) => {
                        self.navigate_visible(fctx, lctx, |drv| {
                            if shift {
                                drv.select_down();
                            } else {
                                drv.move_down();
                            }
                        });
                    }
                    Key::Named(NamedKey::Home) => {
                        self.navigate_visible(fctx, lctx, |drv| {
                            if action_mod {
                                if shift {
                                    drv.select_to_text_start();
                                } else {
                                    drv.move_to_text_start();
                                }
                            } else if shift {
                                drv.select_to_line_start();
                            } else {
                                drv.move_to_line_start();
                            }
                        });
                    }
                    Key::Named(NamedKey::End) => {
                        self.navigate_visible(fctx, lctx, |drv| {
                            if action_mod {
                                if shift {
                                    drv.select_to_text_end();
                                } else {
                                    drv.move_to_text_end();
                                }
                            } else if shift {
                                drv.select_to_line_end();
                            } else {
                                drv.move_to_line_end();
                            }
                        });
                    }
                    Key::Named(NamedKey::Delete) if EDITABLE => {
                        let mut drv = self.editor.driver(fctx, lctx);
                        if action_mod {
                            if self.masked.is_some() {
                                drv.select_to_text_end();
                                drv.delete_selection();
                            } else {
                                drv.delete_word();
                            }
                        } else {
                            drv.delete();
                        }

                        edited = true;
                    }
                    Key::Named(NamedKey::Backspace) if EDITABLE => {
                        let mut drv = self.editor.driver(fctx, lctx);
                        if action_mod {
                            if self.masked.is_some() {
                                drv.select_to_text_start();
                                drv.delete_selection();
                            } else {
                                drv.backdelete_word();
                            }
                        } else {
                            drv.backdelete();
                        }

                        edited = true;
                    }
                    Key::Character(sp) if EDITABLE && inserts_text && sp.as_str() == " " => {
                        self.editor
                            .driver(fctx, lctx)
                            .insert_or_replace_selection(" ");
                        edited = true;
                    }
                    Key::Named(NamedKey::Enter) => {
                        let insert_newline = match self.insert_newline {
                            InsertNewline::OnEnter => true,
                            InsertNewline::OnShiftEnter => shift,
                            InsertNewline::Never => false,
                        };
                        if insert_newline {
                            let (fctx, lctx) = ctx.text_contexts();
                            self.editor
                                .driver(fctx, lctx)
                                .insert_or_replace_selection("\n");
                            edited = true;
                        } else {
                            ctx.submit_action::<Self::Action>(TextAction::Entered(
                                self.text().to_string(),
                            ));
                        }
                    }

                    Key::Named(NamedKey::Tab) => {
                        // Intentionally do nothing so that tabbing from a TextInput/Prose works.
                        // Note that this doesn't allow input of the tab character; we need to be more clever here at some point
                        return;
                    }
                    Key::Named(NamedKey::Escape) => {
                        ctx.submit_action::<Self::Action>(TextAction::Cancelled);
                    }
                    Key::Character(text) if EDITABLE && inserts_text => {
                        self.editor
                            .driver(fctx, lctx)
                            .insert_or_replace_selection(text);
                        edited = true;
                    }
                    Key::Named(named) if EDITABLE && is_ime_or_composition_key(*named) => {}
                    _ => {
                        // Do nothing, don't set as handled.
                        return;
                    }
                }
                ctx.set_handled();
                let new_generation = self.editor.generation();
                if new_generation != self.rendered_generation {
                    if edited {
                        if let Some(masked) = &mut self.masked {
                            masked.invalidate_sync();
                        }
                        self.submit_change(ctx, self.text().into_iter().collect());
                        ctx.request_layout();
                    } else {
                        ctx.request_render();
                        ctx.set_ime_area(self.ime_area());
                    }
                    self.rendered_generation = new_generation;
                }
            }

            TextEvent::WindowFocusChange(_) => {
                // To use a different selection color when unfocused.
                ctx.request_paint_only();
            }

            TextEvent::Ime(e) => {
                // TODO: Handle the cursor movement things from https://github.com/rust-windowing/winit/pull/3824
                let (fctx, lctx) = ctx.text_contexts();

                // Whether the returned text has changed.
                // We don't send a TextChanged when the preedit changes
                let mut edited = false;
                match e {
                    Ime::Disabled => {
                        self.editor.driver(fctx, lctx).clear_compose();
                        if let Some(start) = self.composition_start.take() {
                            self.editor.set_text(&start.text);
                            self.editor
                                .driver(fctx, lctx)
                                .select_byte_range(start.selection[0], start.selection[1]);
                            edited = true;
                        }
                    }
                    Ime::Preedit(text, cursor) => {
                        if text.is_empty() {
                            self.editor.driver(fctx, lctx).clear_compose();
                            if let Some(start) = self.composition_start.as_ref() {
                                self.editor.set_text(&start.text);
                                self.editor
                                    .driver(fctx, lctx)
                                    .select_byte_range(start.selection[0], start.selection[1]);
                                edited = true;
                            }
                        } else {
                            self.editor.driver(fctx, lctx).set_compose(text, *cursor);
                            edited = true;
                        }
                    }
                    Ime::Commit(text) => {
                        self.editor.driver(fctx, lctx).clear_compose();
                        self.editor
                            .driver(fctx, lctx)
                            .insert_or_replace_selection(text);
                        edited = true;
                    }
                    Ime::Enabled => {}
                }

                ctx.set_handled();
                if edited {
                    let text = self.text().into_iter().collect();
                    self.submit_change(ctx, text);
                }

                let new_generation = self.editor.generation();
                if new_generation != self.rendered_generation {
                    ctx.request_layout();
                    self.rendered_generation = new_generation;
                }
            }

            TextEvent::PasteRequest => {
                if EDITABLE && !self.editor.is_composing() && ctx.request_clipboard() {
                    ctx.set_handled();
                }
            }
            TextEvent::ClipboardPaste(text) => {
                if EDITABLE {
                    ctx.set_handled();
                    self.replace_selected_text(ctx, text, before.take());
                }
            }
        }
        if let Some(before) = before {
            let selection = self.history_selection();
            self.history
                .record(before, self.editor.raw_text(), selection);
        }
    }

    fn accepts_focus(&self) -> bool {
        EDITABLE
    }

    fn accepts_text_input(&self) -> bool {
        EDITABLE
    }

    fn ime_purpose(&self) -> ImePurpose {
        if self.is_protected() {
            ImePurpose::Password
        } else {
            ImePurpose::Normal
        }
    }

    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        match event.action {
            accesskit::Action::SetTextSelection => {
                if self.editor.is_composing() {
                    return;
                }

                if let Some(accesskit::ActionData::SetTextSelection(selection)) = &event.data {
                    let (fctx, lctx) = ctx.text_contexts();
                    if let Some(masked) = &mut self.masked {
                        masked.sync_from(
                            &mut self.editor,
                            self.text_alignment,
                            self.last_max_advance,
                            fctx,
                            lctx,
                        );
                        self.accessibility.select_from_access_selection(
                            &mut masked.editor_mut().driver(fctx, lctx),
                            selection,
                        );
                        masked.apply_selection_to_real(&mut self.editor, fctx, lctx);
                    } else {
                        self.accessibility.select_from_access_selection(
                            &mut self.editor.driver(fctx, lctx),
                            selection,
                        );
                    }
                    let new_generation = self.editor.generation();
                    if new_generation != self.rendered_generation {
                        ctx.request_render();
                        ctx.set_ime_area(self.ime_area());
                        self.rendered_generation = new_generation;
                    }
                }
            }
            accesskit::Action::ReplaceSelectedText
                if EDITABLE
                    && ctx.target() == ctx.widget_id()
                    && !ctx.is_stashed()
                    && !self.editor.is_composing() =>
            {
                if let Some(accesskit::ActionData::Value(text)) = &event.data {
                    let before = (!self.is_protected()).then(|| self.history_snapshot());
                    self.replace_selected_text(ctx, text, before);
                    ctx.set_handled();
                }
            }
            accesskit::Action::SetValue if EDITABLE => {
                if let Some(accesskit::ActionData::Value(value)) = &event.data {
                    let normalized = self.normalize_external_text(value);
                    let was_composing = self.editor.is_composing();
                    if !was_composing && self.editor.raw_text() == normalized.as_ref() {
                        ctx.set_handled();
                        return;
                    }
                    let before = if self.is_protected() {
                        self.composition_start = None;
                        None
                    } else {
                        Some(
                            self.composition_start
                                .take()
                                .unwrap_or_else(|| self.history_snapshot()),
                        )
                    };
                    if was_composing {
                        // Like `reset_text`, this clears local compose state; Masonry has no
                        // widget-initiated signal to reset platform IME preedit state.
                        let (fctx, lctx) = ctx.text_contexts();
                        self.editor.driver(fctx, lctx).clear_compose();
                    }
                    self.editor.set_text(normalized.as_ref());
                    {
                        let (fctx, lctx) = ctx.text_contexts();
                        self.editor.driver(fctx, lctx).move_to_text_end();
                    }
                    ctx.set_handled();
                    self.finish_external_edit(ctx, before);
                }
            }
            _ => {}
        }
    }

    fn register_children(&mut self, _ctx: &mut RegisterCtx<'_>) {}

    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        CaretColor::prop_changed(ctx, property_type);
        ContentColor::prop_changed(ctx, property_type);
        SelectionColor::prop_changed(ctx, property_type);
        if property_type == TypeId::of::<TextSize>() && self.font_size_override.is_none() {
            ctx.request_layout();
        }
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        match event {
            Update::FontsChanged => {
                // HACK: We force the editor to relayout by pretending to edit the styles.
                //       We know that the lifecycle of dirty tracking in Parley's
                //       editor will need to change eventually anyway...
                let _ = self.editor.edit_styles();
                if let Some(masked) = &mut self.masked {
                    masked.mark_styles_dirty();
                }
                ctx.request_layout();
            }
            Update::FocusChanged(true) => {
                self.cursor_visible = true;
                if ctx.is_window_focused() {
                    self.cursor_blink_deadline = Some(ctx.now() + CURSOR_BLINK_TIMEOUT);
                    ctx.set_timer(CURSOR_BLINK_TIMER, CURSOR_BLINK_INTERVAL);
                }
                ctx.request_render();
            }
            Update::FocusChanged(false) | Update::DisabledChanged(_) => {
                self.cursor_blink_deadline = None;
                ctx.cancel_timer(CURSOR_BLINK_TIMER);
                // We might need to use the disabled brush, and stop displaying the selection.
                ctx.request_render();
            }
            Update::TimerFired(CURSOR_BLINK_TIMER) => {
                let Some(deadline) = self.cursor_blink_deadline.take() else {
                    return;
                };
                if !ctx.is_window_focused() || !ctx.is_focus_target() {
                    return;
                }

                // TODO - Remove this once repeating timers are implemented in Masonry.
                let remaining = deadline.saturating_duration_since(ctx.now());
                let visible = remaining.is_zero() || !self.cursor_visible;
                if self.cursor_visible != visible {
                    self.cursor_visible = visible;
                    ctx.request_paint_only();
                }
                if !remaining.is_zero() {
                    ctx.set_timer(CURSOR_BLINK_TIMER, CURSOR_BLINK_INTERVAL.min(remaining));
                    self.cursor_blink_deadline = Some(deadline);
                }
            }
            _ => {}
        }
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross_length: Option<Length>,
    ) -> Length {
        self.apply_default_text_size(props, ctx.property_cache());
        // Currently we only support the common horizontal-tb writing mode,
        // so we hardcode the assumption that inline axis is horizontal.
        let inline = Axis::Horizontal;

        // TODO: The following max_advance calculation is very similar to Label widget's measure,
        //       so these could be more unified and share a single implementation.

        // Calculate the max advance for the inline axis, with None indicating unbounded.
        let max_advance = match self.word_wrap {
            true => {
                if axis == inline {
                    // Inline axis measurement ignores cross_length as a performance optimization.
                    // The search complexity of dealing with it is just too prohibitive.
                    // This is a common optimization also present on the web.
                    match len_req {
                        // Zero space will get us the length of longest unbreakable word
                        LenReq::MinContent => Some(Length::ZERO),
                        // Unbounded space will get us the length of the unwrapped string
                        LenReq::MaxContent => None,
                        // Attempt to wrap according to the parent's request
                        LenReq::FitContent(space) => Some(space),
                    }
                } else {
                    // Block axis is dependent on the inline axis, so cross_length dominates.
                    // If there is no explicit cross_length present, we fall back to inline defaults.
                    match len_req {
                        // Fallback is inline axis MinContent
                        LenReq::MinContent => cross_length.or(Some(Length::ZERO)),
                        // Fallback is inline axis MaxContent, even for FitContent, because
                        // as we don't have the inline space bound we'll consider it unbounded.
                        LenReq::MaxContent | LenReq::FitContent(_) => cross_length,
                    }
                }
            }
            // If we're never wrapping, then there's no max advance.
            false => None,
        }
        .map(|v| v.get() as f32);

        let text_size = self.speculative_layout(ctx, max_advance, |layout| {
            let text_width = max_advance.unwrap_or(layout.full_width());
            Size::new(text_width.into(), layout.height().into())
        });

        text_size.get_coord(axis).px()
    }

    fn measure_baselines(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        props: &PropertiesRef<'_>,
        size: Size,
    ) -> Option<(f64, f64)> {
        self.apply_default_text_size(props, ctx.property_cache());
        let max_advance = self.word_wrap.then_some(size.width as f32);
        self.speculative_layout(ctx, max_advance, line_baselines)
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, props: &PropertiesRef<'_>, size: Size) {
        self.apply_default_text_size(props, ctx.property_cache());
        // Currently we only support the common horizontal-tb writing mode,
        // so we hardcode the assumption that inline axis is horizontal.
        let inline = Axis::Horizontal;

        let inline_space = size.get_coord(inline) as f32;

        let max_advance = match self.word_wrap {
            true => Some(inline_space),
            false => None,
        };

        if self.last_max_advance != max_advance {
            self.editor.set_width(max_advance);
            if let Some(masked) = &mut self.masked {
                masked.set_width(max_advance);
            }
            self.last_max_advance = max_advance;
        }

        let (fctx, lctx) = ctx.text_contexts();
        let baselines = match &mut self.masked {
            Some(masked) => {
                masked.sync_from(
                    &mut self.editor,
                    self.text_alignment,
                    self.last_max_advance,
                    fctx,
                    lctx,
                );
                line_baselines(masked.editor_mut().layout(fctx, lctx))
            }
            None => line_baselines(self.editor.layout(fctx, lctx)),
        };

        let new_generation = self.editor.generation();
        if new_generation != self.rendered_generation {
            self.rendered_generation = new_generation;
        }

        match baselines {
            Some((first_baseline, last_baseline)) => {
                ctx.set_baselines(first_baseline, last_baseline);
            }
            None => ctx.clear_baselines(),
        }

        ctx.set_ime_area(self.ime_area());
    }

    fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let editor = match &mut self.masked {
            Some(masked) => {
                let (fctx, lctx) = ctx.text_contexts();
                masked.sync_from(
                    &mut self.editor,
                    self.text_alignment,
                    self.last_max_advance,
                    fctx,
                    lctx,
                );
                if masked.editor().try_layout().is_none() {
                    masked.editor_mut().refresh_layout(fctx, lctx);
                }
                masked.editor_mut()
            }
            None => &mut self.editor,
        };
        let layout = if let Some(layout) = editor.try_layout() {
            layout
        } else {
            debug_panic!("Widget `layout` should have happened before paint");
            let (fctx, lctx) = ctx.text_contexts();
            // The `layout` method takes `&mut self`, so we get borrow-checker errors if we return it from this block.
            editor.refresh_layout(fctx, lctx);
            editor.try_layout().unwrap()
        };
        if ctx.is_focus_target() {
            let (caret_color, selection_color) = {
                let cache = ctx.property_cache();
                (
                    props.get::<CaretColor>(cache).color,
                    props.get::<SelectionColor>(cache).color,
                )
            };
            for (rect, _) in editor.selection_geometry().iter() {
                let rect = bounding_box_to_rect(*rect);
                painter.fill(rect, selection_color).draw();
            }
            if let Some(cursor) = editor.cursor_geometry(1.5)
                && self.cursor_visible
                && ctx.is_window_focused()
            {
                let rect = bounding_box_to_rect(cursor);
                painter.fill(rect, caret_color).draw();
            };
        }

        let cache = ctx.property_cache();
        let text_color = props.get::<ContentColor>(cache);

        render_text(
            painter,
            Affine::IDENTITY,
            layout,
            &[text_color.color.into()],
            self.hint,
        );
    }

    fn get_cursor(&self, _ctx: &QueryCtx<'_>, _pos: Point) -> Option<CursorIcon> {
        Some(CursorIcon::Text)
    }

    fn accessibility_role(&self) -> Role {
        if EDITABLE {
            if self.is_protected() {
                Role::PasswordInput
            } else {
                match self.insert_newline {
                    InsertNewline::OnShiftEnter | InsertNewline::OnEnter => {
                        Role::MultilineTextInput
                    }
                    _ => Role::TextInput,
                }
            }
        } else {
            Role::Document
        }
    }

    fn accessibility(
        &mut self,
        ctx: &mut AccessCtx<'_>,
        props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        if !EDITABLE {
            node.set_read_only();
        } else if !ctx.is_disabled() {
            node.add_action(accesskit::Action::SetValue);
            node.add_action(accesskit::Action::ReplaceSelectedText);
        }
        if !self.placeholder.is_empty() {
            node.set_placeholder(self.placeholder.to_string());
        }

        let cache = ctx.property_cache();
        let text_color = props.get::<ContentColor>(cache);
        let text_origin_in_border_box_space = Point::ORIGIN + ctx.border_box_translation();

        // For protected inputs, build runs from the masked bullet editor so assistive technology
        // gets character count, caret position, and selection without ever receiving plaintext.
        let editor = match &self.masked {
            Some(masked) => masked.editor(),
            None => &self.editor,
        };
        let updated = self.accessibility.build_nodes(
            editor,
            ctx.tree_update(),
            node,
            AccessCtx::next_node_id,
            text_origin_in_border_box_space.x,
            text_origin_in_border_box_space.y,
            |node, style| set_accesskit_brush_properties(node, style, &[text_color.color.into()]),
        );

        let Some(()) = updated else {
            // We always perform layout before accessibility, so this panic should be unreachable.
            debug_panic!("Could not generate accessibility nodes for text area");
            return;
        };
    }

    fn children_ids(&self) -> ChildrenIds {
        ChildrenIds::new()
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("TextArea", id = id.trace())
    }

    fn get_debug_text(&self) -> Option<String> {
        if self.is_protected() {
            None
        } else {
            Some(self.editor.text().chars().take(100).collect())
        }
    }
}

/// When to insert a newline in a text area.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum InsertNewline {
    /// Insert a newline when the user presses Enter.
    ///
    /// Note that if this is enabled, then the text area will never emit a [`TextAction::Entered`] event.
    OnEnter,
    /// Insert a newline when the user presses Shift+Enter.
    OnShiftEnter,
    /// Never insert a newline.
    #[default]
    Never,
}

// TODO: What other tests can we have? Some options:
// - Clicking in the right place changes the selection as expected?
// - Keyboard actions have expected results?

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use masonry_testing::{TestHarnessParams, assert_render_snapshot};

    use super::*;
    use crate::core::{KeyboardEvent, Modifiers, NewWidget, PropertySet};
    use crate::palette;
    use crate::testing::TestHarness;
    use crate::theme::test_property_set;
    // Tests of alignment happen in Prose.

    #[test]
    fn cursor_blink_stops_after_elapsed_timeout() {
        let area = TextArea::new_editable("Text").prepare();
        let mut harness = TestHarness::create(test_property_set(), area);
        harness.focus_on(harness.root_tag());
        harness.advance_time(CURSOR_BLINK_INTERVAL);
        assert!(!harness.root_widget().cursor_visible);

        // Only one timer callback is delivered after a long pause.
        harness.advance_time(CURSOR_BLINK_TIMEOUT);
        assert!(harness.root_widget().cursor_visible);
        assert_eq!(harness.render_root().next_timer_deadline(), None);
    }

    #[test]
    fn edit_wordwrap() {
        let base_with_wrapping = {
            let area = TextArea::new_immutable("String which will wrap")
                .with_word_wrap(true)
                .prepare();

            let mut harness = TestHarness::create_with_size(test_property_set(), area, (60, 40));

            harness.render()
        };

        {
            let area = TextArea::new_immutable("String which will wrap")
                .with_word_wrap(false)
                .prepare();

            let mut harness = TestHarness::create_with_size(test_property_set(), area, (60, 40));

            let without_wrapping = harness.render();

            // Hack: If we are using `SKIP_RENDER_TESTS`, the output image is a 1x1 white pixel
            // This means that the not equal comparison won't work, so we skip it.
            // We should have a more principled solution here (or even better, get render tests working on windows)
            if !std::env::var("SKIP_RENDER_TESTS").is_ok_and(|it| !it.is_empty()) {
                // We don't use assert_eq because we don't want rich assert
                assert!(
                    base_with_wrapping != without_wrapping,
                    "Word wrapping being disabled should be obvious"
                );
            }

            harness.edit_root_widget(|mut area| {
                TextArea::set_word_wrap(&mut area, true);
            });

            let with_enabled_wrap = harness.render();

            // We don't use assert_eq because we don't want rich assert
            assert!(
                base_with_wrapping == with_enabled_wrap,
                "Updating the word wrap should correctly update"
            );
        };
    }

    #[test]
    fn edit_textarea() {
        let test_params = TestHarnessParams::default().with_size((200, 20));

        let base_target = {
            let area = TextArea::new_immutable("Test string")
                .prepare()
                .with_props(PropertySet::new().with(ContentColor::new(palette::css::AZURE)));

            let mut harness = TestHarness::create_with(test_property_set(), area, test_params);

            harness.render()
        };

        {
            let area = TextArea::new_immutable("Different string")
                .prepare()
                .with_props(PropertySet::new().with(ContentColor::new(palette::css::AZURE)));

            let mut harness = TestHarness::create_with(test_property_set(), area, test_params);

            harness.edit_root_widget(|mut area| {
                TextArea::reset_text(&mut area, "Test string");
            });

            let with_updated_text = harness.render();

            // We don't use assert_eq because we don't want rich assert
            assert!(
                base_target == with_updated_text,
                "Updating the text should match with base text"
            );

            harness.edit_root_widget(|mut area| {
                area.insert_prop(ContentColor::new(palette::css::BROWN));
            });

            let with_updated_brush = harness.render();

            // Hack: If we are using `SKIP_RENDER_TESTS`, the output image is a 1x1 white pixel
            // This means that the not equal comparison won't work, so we skip it.
            if !std::env::var("SKIP_RENDER_TESTS").is_ok_and(|it| !it.is_empty()) {
                // We don't use assert_eq because we don't want rich assert
                assert!(
                    base_target != with_updated_brush,
                    "Updating the brush should have a visible change"
                );
            }
        };
    }

    #[test]
    fn insert_newline_behavior() {
        #[derive(Debug)]
        struct Scenario {
            insert_newline: InsertNewline,
            key: Key,
            modifiers: Modifiers,
            expect_text_entered_event: bool,
        }
        let scenarios = vec![
            Scenario {
                insert_newline: InsertNewline::OnEnter,
                key: Key::Named(NamedKey::Enter),
                modifiers: Modifiers::default(),
                expect_text_entered_event: false,
            },
            Scenario {
                insert_newline: InsertNewline::OnShiftEnter,
                key: Key::Named(NamedKey::Enter),
                modifiers: Modifiers::default(),
                expect_text_entered_event: true,
            },
            Scenario {
                insert_newline: InsertNewline::OnShiftEnter,
                key: Key::Named(NamedKey::Enter),
                modifiers: Modifiers::SHIFT,
                expect_text_entered_event: false,
            },
            Scenario {
                insert_newline: InsertNewline::Never,
                key: Key::Named(NamedKey::Enter),
                modifiers: Modifiers::default(),
                expect_text_entered_event: true,
            },
            Scenario {
                insert_newline: InsertNewline::Never,
                key: Key::Named(NamedKey::Enter),
                modifiers: Modifiers::SHIFT,
                expect_text_entered_event: true,
            },
        ];
        for scenario in scenarios {
            let area = TextArea::new_editable("hello world")
                .with_insert_newline(scenario.insert_newline)
                .prepare();

            let mut harness = TestHarness::create(test_property_set(), area);
            let text_tag = harness.root_tag();
            let text_id = harness.root_id();

            harness.focus_on(text_tag);
            harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
                key: scenario.key,
                modifiers: scenario.modifiers,
                ..Default::default()
            }));

            let area = harness.root_widget();
            let text = area.text().to_string();
            let (action, widget_id) = harness.pop_action::<TextAction>().unwrap();
            assert_eq!(widget_id, text_id);

            // Check that only the one action was emitted so we don't miss an error case
            // where Entered _and_ Changed actions are emitted
            assert!(harness.pop_action_erased().is_none());

            if scenario.expect_text_entered_event {
                assert_eq!(action, TextAction::Entered("hello world".to_string()));
                assert_eq!(text, "hello world");
            } else {
                assert_eq!(action, TextAction::Changed("\nhello world".to_string()));
                assert_eq!(text, "\nhello world");
            }
        }
    }

    #[test]
    fn escape_emits_cancelled() {
        let area = TextArea::new_editable("hello world").prepare();

        let mut harness = TestHarness::create(test_property_set(), area);
        let text_tag = harness.root_tag();
        let text_id = harness.root_id();

        harness.focus_on(text_tag);
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            key: Key::Named(NamedKey::Escape),
            modifiers: Modifiers::default(),
            ..Default::default()
        }));

        let area = harness.root_widget();
        let text = area.text().to_string();
        let (action, widget_id) = harness.pop_action::<TextAction>().unwrap();
        assert_eq!(widget_id, text_id);
        assert_eq!(action, TextAction::Cancelled);
        assert!(harness.pop_action_erased().is_none());
        assert_eq!(text, "hello world");
    }

    #[test]
    fn mouse_selection() {
        let area = TextArea::new_editable("hello world").prepare();

        let mut harness = TestHarness::create(test_property_set(), area);
        let area_tag = harness.root_tag();

        assert_render_snapshot!(harness, "text_area_no_selection");

        let (start, end) = {
            let node = harness
                .access_node(area_tag)
                .expect("node for text_area should exist");

            let point_at = |index| {
                let position = node
                    .text_position_from_global_usv_index(index)
                    .expect("character index out of bounds");
                let boxes = position.to_degenerate_range().bounding_boxes();
                let caret = boxes.first().expect("missing box for position");
                ((caret.x0 + caret.x1) / 2.0, (caret.y0 + caret.y1) / 2.0)
            };

            // selecting "llo w"
            (point_at(2), point_at(7))
        };

        harness.mouse_move(start);
        harness.mouse_button_press(Some(PointerButton::Primary));
        harness.mouse_move(end);
        harness.mouse_button_release(Some(PointerButton::Primary));

        assert_render_snapshot!(harness, "text_area_selection");
    }

    #[test]
    fn text_paste() {
        let area = TextArea::new_editable("[Initial]").prepare();
        let mut harness = TestHarness::create(test_property_set(), area);
        let area_id = harness.root_id();
        let area_tag = harness.root_tag();

        let modifiers = if cfg!(target_os = "macos") {
            Modifiers::META
        } else {
            Modifiers::CONTROL
        };

        harness.focus_on(area_tag);
        harness.edit_root_widget(|mut area| {
            TextArea::select_text(&mut area, "Initial");
        });

        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Character("c".into()),
            modifiers,
            ..Default::default()
        }));
        assert_eq!(harness.clipboard_contents(), "Initial");
        assert_eq!(harness.root_widget().text().to_string(), "[Initial]");
        assert!(harness.pop_action_erased().is_none());

        harness.process_text_event(TextEvent::ClipboardPaste("<PASTED>".into()));

        // shows [<PASTED>] replacing "Initial"
        assert_eq!(harness.root_widget().text().to_string(), "[<PASTED>]");
        assert_eq!(
            harness.pop_action::<TextAction>(),
            Some((TextAction::Changed("[<PASTED>]".into()), area_id)),
        );
    }

    #[test]
    fn an_unfocused_keyboard_target_cannot_claim_paste() {
        let mut harness =
            TestHarness::create(test_property_set(), TextArea::new_editable("").prepare());
        let target = harness.root_id();
        let key = KeyboardEvent {
            key: Key::Character("v".into()),
            state: KeyState::Down,
            modifiers: if cfg!(target_os = "macos") {
                Modifiers::META
            } else {
                Modifiers::CONTROL
            },
            ..Default::default()
        };
        assert!(
            !harness
                .render_root()
                .handle_keyboard_event_with_target(key, target)
                .is_handled()
        );
        let _ = harness.redraw();
        assert!(harness.pop_clipboard_request().is_none());
        assert!(matches!(
            harness.pop_root_text_event(),
            Some(TextEvent::Keyboard(_))
        ));
    }

    #[test]
    fn clipboard_shortcut_requests_once_and_preserves_editing() {
        let mut harness = TestHarness::create(
            test_property_set(),
            TextArea::new_editable("[old]").prepare(),
        );
        harness.focus_on(harness.root_tag());
        harness.edit_root_widget(|mut area| {
            TextArea::select_text(&mut area, "old");
        });
        let command = if cfg!(target_os = "macos") {
            Modifiers::META
        } else {
            Modifiers::CONTROL
        };
        let key = |text: &str, state, modifiers| {
            TextEvent::Keyboard(KeyboardEvent {
                key: Key::Character(text.into()),
                state,
                modifiers,
                ..Default::default()
            })
        };

        harness.process_text_event(key("v", KeyState::Up, command));
        assert!(harness.pop_clipboard_request().is_none());
        harness.process_text_event(key("v", KeyState::Down, command | Modifiers::ALT_GRAPH));
        assert_eq!(harness.root_widget().text().to_string(), "[v]");
        assert!(harness.pop_clipboard_request().is_none());
        harness.edit_root_widget(|mut area| {
            TextArea::select_text(&mut area, "v");
        });

        assert!(
            harness
                .process_text_event(key("V", KeyState::Down, command))
                .is_handled()
        );
        let request = harness.pop_clipboard_request().unwrap();
        assert_eq!(request.widget(), harness.root_id());
        harness.process_text_event(key("v", KeyState::Down, command));
        assert!(harness.pop_clipboard_request().is_none());
        assert_eq!(harness.root_widget().text().to_string(), "[v]");

        assert!(
            harness
                .complete_clipboard_request(request, Some("n\r\new".into()))
                .is_handled()
        );
        assert_eq!(harness.root_widget().text().to_string(), "[new]");
        harness.process_text_event(key("z", KeyState::Down, command));
        assert_eq!(harness.root_widget().text().to_string(), "[v]");
        assert!(
            !harness
                .complete_clipboard_request(request, Some("duplicate".into()))
                .is_handled()
        );
    }

    #[test]
    fn clipboard_reply_expires_on_focus_changes() {
        use crate::core::{Handled, WidgetTag};
        use crate::widgets::Flex;

        let first = WidgetTag::named("first");
        let second = WidgetTag::named("second");
        let build = || {
            Flex::column()
                .with_fixed(TextArea::new_editable("").prepare().with_tag(first))
                .with_fixed(TextArea::new_editable("").prepare().with_tag(second))
                .prepare()
        };
        let mut harness = TestHarness::create(test_property_set(), build());
        let mut other_window = TestHarness::create(test_property_set(), build());

        harness.focus_on(first);
        assert_eq!(
            harness.process_text_event(TextEvent::PasteRequest),
            Handled::Yes
        );
        let old_request = harness.pop_clipboard_request().unwrap();
        harness.focus_on(second);
        assert_eq!(
            harness.complete_clipboard_request(old_request, Some("stale".into())),
            Handled::No
        );
        assert_eq!(harness.get_widget(second).text().to_string(), "");

        harness.focus_on(first);
        harness.process_text_event(TextEvent::PasteRequest);
        let request = harness.pop_clipboard_request().unwrap();
        other_window.focus_on(first);
        other_window.process_text_event(TextEvent::PasteRequest);
        let other_request = other_window.pop_clipboard_request().unwrap();
        assert_eq!(
            other_window.complete_clipboard_request(request, Some("wrong window".into())),
            Handled::No
        );
        assert_eq!(
            harness.complete_clipboard_request(old_request, Some("stale".into())),
            Handled::No
        );
        assert_eq!(
            harness.complete_clipboard_request(request, Some("mine".into())),
            Handled::Yes
        );
        assert_eq!(harness.get_widget(first).text().to_string(), "mine");
        assert_eq!(other_window.get_widget(first).text().to_string(), "");
        assert_eq!(
            other_window.complete_clipboard_request(other_request, None),
            Handled::No
        );
        other_window.process_text_event(TextEvent::PasteRequest);
        assert!(other_window.pop_clipboard_request().is_some());
    }

    #[test]
    fn clipboard_reply_expires_on_window_blur_or_preedit() {
        let mut harness =
            TestHarness::create(test_property_set(), TextArea::new_editable("").prepare());
        harness.focus_on(harness.root_tag());
        harness.process_text_event(TextEvent::PasteRequest);
        let request = harness.pop_clipboard_request().unwrap();
        harness.process_text_event(TextEvent::WindowFocusChange(false));
        assert!(
            !harness
                .process_text_event(TextEvent::PasteRequest)
                .is_handled()
        );
        harness.process_text_event(TextEvent::WindowFocusChange(true));
        assert!(
            !harness
                .complete_clipboard_request(request, Some("stale".into()))
                .is_handled()
        );

        harness.process_text_event(TextEvent::PasteRequest);
        let request = harness.pop_clipboard_request().unwrap();
        harness.process_text_event(TextEvent::Ime(Ime::Preedit("あ".into(), Some((0, 3)))));
        assert!(
            !harness
                .process_text_event(TextEvent::PasteRequest)
                .is_handled()
        );
        assert!(harness.pop_clipboard_request().is_none());
        assert!(
            !harness
                .complete_clipboard_request(request, Some("stale".into()))
                .is_handled()
        );
        assert!(harness.root_widget().editor.is_composing());
        harness.process_text_event(TextEvent::Ime(Ime::Commit("亜".into())));
        assert_eq!(harness.root_widget().text().to_string(), "亜");
    }

    #[test]
    fn clipboard_reply_expires_after_disable_stash_or_removal() {
        use crate::core::WidgetTag;
        use crate::testing::ModularWidget;
        use crate::widgets::Flex;

        let tag = WidgetTag::named("area");
        let area = TextArea::new_editable("").prepare().with_tag(tag);
        let parent_tag = WidgetTag::named("parent");
        let parent = ModularWidget::new_parent(area)
            .prepare()
            .with_tag(parent_tag);
        let mut harness = TestHarness::create(
            test_property_set(),
            Flex::column().with_fixed(parent).prepare(),
        );
        harness.focus_on(tag);
        harness.process_text_event(TextEvent::PasteRequest);
        let request = harness.pop_clipboard_request().unwrap();
        harness.set_disabled(tag, true);
        assert!(
            !harness
                .complete_clipboard_request(request, Some("disabled".into()))
                .is_handled()
        );
        harness.set_disabled(tag, false);
        harness.focus_on(tag);
        harness.process_text_event(TextEvent::PasteRequest);
        let request = harness.pop_clipboard_request().unwrap();
        harness.edit_widget(parent_tag, |mut parent| {
            parent.ctx.set_stashed(&mut parent.widget.state, true);
        });
        assert!(
            !harness
                .complete_clipboard_request(request, Some("stashed".into()))
                .is_handled()
        );
        harness.edit_widget(parent_tag, |mut parent| {
            parent.ctx.set_stashed(&mut parent.widget.state, false);
        });
        harness.focus_on(tag);
        assert_eq!(harness.get_widget(tag).text().to_string(), "");
        harness.process_text_event(TextEvent::PasteRequest);
        let request = harness.pop_clipboard_request().unwrap();
        harness.edit_root_widget(|mut flex| {
            Flex::set_fixed(
                &mut flex,
                0,
                TextArea::new_editable("").prepare().with_tag(tag),
            );
        });
        harness.focus_on(tag);
        assert!(
            !harness
                .complete_clipboard_request(request, Some("removed".into()))
                .is_handled()
        );
        assert_eq!(harness.get_widget(tag).text().to_string(), "");
    }

    #[test]
    fn unhandled_clipboard_reply_reaches_only_the_requester() {
        use crate::core::WidgetTag;
        use crate::testing::ModularWidget;

        let tag = WidgetTag::named("requester");
        let requester = ModularWidget::new(())
            .accepts_focus(true)
            .text_event_fn(|_, ctx, _, event| {
                if matches!(event, TextEvent::PasteRequest) {
                    assert!(ctx.request_clipboard());
                    ctx.set_handled();
                }
            })
            .prepare()
            .with_tag(tag);
        let parent = ModularWidget::new_parent(requester)
            .text_event_fn(|_, _, _, event| assert!(!matches!(event, TextEvent::ClipboardPaste(_))))
            .prepare();
        let mut harness = TestHarness::create(test_property_set(), parent);
        harness.focus_on(tag);
        harness.process_text_event(TextEvent::PasteRequest);
        let request = harness.pop_clipboard_request().unwrap();
        assert!(
            !harness
                .complete_clipboard_request(request, Some("private".into()))
                .is_handled()
        );
        assert!(harness.pop_root_text_event().is_none());
    }

    #[test]
    fn access_replace_selected_text_uses_paste_editing_without_a_read() {
        let mut harness = TestHarness::create(
            test_property_set(),
            TextArea::new_editable("[old]").prepare(),
        );
        let id = harness.root_id();
        assert!(
            harness
                .access_node(harness.root_tag())
                .unwrap()
                .data()
                .supports_action(accesskit::Action::ReplaceSelectedText)
        );
        harness.edit_root_widget(|mut area| {
            TextArea::select_text(&mut area, "old");
        });

        harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::ReplaceSelectedText,
            target_tree: accesskit::TreeId::ROOT,
            target_node: id.to_raw().into(),
            data: Some(accesskit::ActionData::Value("n\r\new".into())),
        });
        assert_eq!(harness.root_widget().text().to_string(), "[new]");
        assert!(harness.pop_clipboard_request().is_none());
    }

    #[test]
    fn access_set_value_replaces_unicode_text_and_clears_compose() {
        let area = NewWidget::new(TextArea::new_editable("before"));
        let mut harness = TestHarness::create(test_property_set(), area);
        let area_id = harness.root_id();
        let area_tag = harness.root_tag();

        let node = harness.access_node(area_tag).unwrap();
        assert!(
            node.data().supports_action(accesskit::Action::SetValue),
            "editable text area should advertise SetValue"
        );

        // Start an IME composition before replacing via accessibility.
        harness.focus_on(area_tag);
        harness.process_text_event(TextEvent::Ime(Ime::Preedit("にほ".into(), Some((0, 6)))));
        let _ = harness.pop_action::<TextAction>();

        let replacement = "café 🚀 日本語";
        harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::SetValue,
            target_tree: accesskit::TreeId::ROOT,
            target_node: area_id.to_raw().into(),
            data: Some(accesskit::ActionData::Value(replacement.into())),
        });

        assert!(!harness.root_widget().editor.is_composing());
        assert_eq!(harness.root_widget().text().to_string(), replacement);
        assert_eq!(
            harness.pop_action::<TextAction>(),
            Some((TextAction::Changed(replacement.into()), area_id)),
        );
        let _ = harness.redraw();
        let node = harness.access_node(area_tag).unwrap();
        assert_eq!(node.value().as_deref(), Some(replacement));

        // Setting the same value again must not emit a spurious `TextAction::Changed`.
        harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::SetValue,
            target_tree: accesskit::TreeId::ROOT,
            target_node: area_id.to_raw().into(),
            data: Some(accesskit::ActionData::Value(replacement.into())),
        });
        assert!(
            harness.pop_action_erased().is_none(),
            "setting identical value should not emit TextAction::Changed"
        );

        // Undo after SetValue restores the text from before the accessibility replacement.
        let modifiers = if cfg!(target_os = "macos") {
            Modifiers::META
        } else {
            Modifiers::CONTROL
        };
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Character("z".into()),
            modifiers,
            ..Default::default()
        }));
        assert_eq!(harness.root_widget().text().to_string(), "before");
        assert_eq!(
            harness.pop_action::<TextAction>(),
            Some((TextAction::Changed("before".into()), area_id)),
        );
    }

    #[test]
    fn set_value_and_paste_normalize_newlines_for_insert_newline_mode() {
        // Single-line field strips CR and LF from both SetValue and ClipboardPaste.
        let single = NewWidget::new(TextArea::new_editable(""));
        let mut harness = TestHarness::create(test_property_set(), single);
        let id = harness.root_id();
        let tag = harness.root_tag();

        harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::SetValue,
            target_tree: accesskit::TreeId::ROOT,
            target_node: id.to_raw().into(),
            data: Some(accesskit::ActionData::Value("a\r\nb\nc".into())),
        });
        assert_eq!(harness.root_widget().text().to_string(), "abc");
        assert_eq!(
            harness.pop_action::<TextAction>(),
            Some((TextAction::Changed("abc".into()), id)),
        );

        harness.focus_on(tag);
        harness.process_text_event(TextEvent::ClipboardPaste("\nd\r\ne".into()));
        assert_eq!(harness.root_widget().text().to_string(), "abcde");
        assert_eq!(
            harness.pop_action::<TextAction>(),
            Some((TextAction::Changed("abcde".into()), id)),
        );

        // Multiline field keeps newlines and normalizes CRLF to LF.
        let multi =
            NewWidget::new(TextArea::new_editable("").with_insert_newline(InsertNewline::OnEnter));
        let mut multi_harness = TestHarness::create(test_property_set(), multi);
        let multi_id = multi_harness.root_id();
        multi_harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::SetValue,
            target_tree: accesskit::TreeId::ROOT,
            target_node: multi_id.to_raw().into(),
            data: Some(accesskit::ActionData::Value("line1\r\nline2".into())),
        });
        assert_eq!(
            multi_harness.root_widget().text().to_string(),
            "line1\nline2"
        );
        assert_eq!(
            multi_harness.pop_action::<TextAction>(),
            Some((TextAction::Changed("line1\nline2".into()), multi_id)),
        );
    }

    #[test]
    fn access_set_value_is_rejected_when_disabled_or_immutable() {
        let disabled_area = NewWidget::new(TextArea::new_editable("locked")).disabled(true);
        let mut disabled_harness = TestHarness::create(test_property_set(), disabled_area);
        let disabled_id = disabled_harness.root_id();
        let disabled_tag = disabled_harness.root_tag();

        assert!(
            !disabled_harness
                .access_node(disabled_tag)
                .unwrap()
                .data()
                .supports_action(accesskit::Action::SetValue),
            "disabled text area should not advertise SetValue"
        );
        disabled_harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::SetValue,
            target_tree: accesskit::TreeId::ROOT,
            target_node: disabled_id.to_raw().into(),
            data: Some(accesskit::ActionData::Value("changed".into())),
        });
        assert_eq!(disabled_harness.root_widget().text().to_string(), "locked");
        assert!(disabled_harness.pop_action_erased().is_none());

        let immutable_area = NewWidget::new(TextArea::new_immutable("read only"));
        let mut immutable_harness = TestHarness::create(test_property_set(), immutable_area);
        let immutable_id = immutable_harness.root_id();
        let immutable_tag = immutable_harness.root_tag();

        assert!(
            !immutable_harness
                .access_node(immutable_tag)
                .unwrap()
                .data()
                .supports_action(accesskit::Action::SetValue),
            "immutable text area should not advertise SetValue"
        );
        immutable_harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::SetValue,
            target_tree: accesskit::TreeId::ROOT,
            target_node: immutable_id.to_raw().into(),
            data: Some(accesskit::ActionData::Value("changed".into())),
        });
        assert_eq!(
            immutable_harness.root_widget().text().to_string(),
            "read only"
        );
        assert!(immutable_harness.pop_action_erased().is_none());
    }

    #[test]
    fn protected_text_area_masks_rendering_and_hides_debug_text() {
        let test_params = TestHarnessParams::default().with_size((200, 30));
        let secret = "s3cr3t!";

        let masked_image = {
            let area = NewWidget::new(TextArea::new_editable(secret).with_protected(true));
            let mut harness = TestHarness::create_with(test_property_set(), area, test_params);
            assert_eq!(harness.root_widget().text().to_string(), secret);
            assert_eq!(harness.root_widget().get_debug_text(), None);
            harness.render()
        };

        let expected_bullets_image = {
            let area = NewWidget::new(TextArea::new_editable("•••••••"));
            let mut harness = TestHarness::create_with(test_property_set(), area, test_params);
            harness.render()
        };

        let plaintext_image = {
            let area = NewWidget::new(TextArea::new_editable(secret));
            let mut harness = TestHarness::create_with(test_property_set(), area, test_params);
            harness.render()
        };

        assert!(
            masked_image == expected_bullets_image,
            "protected text area should render bullets matching its grapheme count"
        );
        if !std::env::var("SKIP_RENDER_TESTS").is_ok_and(|it| !it.is_empty()) {
            assert!(
                masked_image != plaintext_image,
                "protected text area must not render plaintext characters"
            );
        }
    }

    #[test]
    fn protected_text_area_accessibility_exposes_masked_runs_set_selection_and_set_value() {
        let area = NewWidget::new(TextArea::new_editable("hunter2").with_protected(true));
        let mut harness = TestHarness::create(test_property_set(), area);
        let area_id = harness.root_id();
        let area_tag = harness.root_tag();

        let node = harness.access_node(area_tag).unwrap();
        assert_eq!(node.role(), Role::PasswordInput);
        assert_eq!(
            node.value().as_deref(),
            Some("•••••••"),
            "screen readers should see masked bullets, never plaintext"
        );
        for child in node.children() {
            let run_val = child.data().value().unwrap_or("");
            assert!(
                run_val.chars().all(|c| c == '•'),
                "accessibility TextRun must contain only bullets, got {run_val:?}"
            );
        }
        assert!(
            node.data().supports_action(accesskit::Action::SetValue),
            "protected editable text area should advertise SetValue"
        );
        assert!(
            node.data()
                .supports_action(accesskit::Action::SetTextSelection),
            "protected editable text area should advertise SetTextSelection"
        );

        // Select bullets 1..5 ("unte") via AccessKit SetTextSelection and delete them.
        let access_selection = {
            let node = harness.access_node(area_tag).unwrap();
            let start = node
                .text_position_from_global_usv_index(1)
                .unwrap()
                .to_raw();
            let end = node
                .text_position_from_global_usv_index(5)
                .unwrap()
                .to_raw();
            accesskit::TextSelection {
                anchor: start,
                focus: end,
            }
        };
        harness.focus_on(area_tag);
        harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::SetTextSelection,
            target_tree: accesskit::TreeId::ROOT,
            target_node: area_id.to_raw().into(),
            data: Some(accesskit::ActionData::SetTextSelection(access_selection)),
        });
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(NamedKey::Backspace),
            ..Default::default()
        }));
        assert_eq!(harness.root_widget().text().to_string(), "hr2");
        assert_eq!(
            harness.pop_action::<TextAction>(),
            Some((TextAction::Changed("hr2".into()), area_id)),
        );

        // SetValue replaces with Unicode secret and updates bullet count without leaking text.
        let replacement = "päss🔑";
        harness.process_access_event(accesskit::ActionRequest {
            action: accesskit::Action::SetValue,
            target_tree: accesskit::TreeId::ROOT,
            target_node: area_id.to_raw().into(),
            data: Some(accesskit::ActionData::Value(replacement.into())),
        });
        assert_eq!(harness.root_widget().text().to_string(), replacement);
        assert_eq!(
            harness.pop_action::<TextAction>(),
            Some((TextAction::Changed(replacement.into()), area_id)),
        );
        let _ = harness.redraw();
        let node = harness.access_node(area_tag).unwrap();
        assert_eq!(node.role(), Role::PasswordInput);
        assert_eq!(node.value().as_deref(), Some("•••••"));
    }

    #[test]
    fn protected_text_area_blocks_copy_cut_and_wipes_prior_history() {
        let area = NewWidget::new(TextArea::new_editable("one"));
        let mut harness = TestHarness::create(test_property_set(), area);
        let area_id = harness.root_id();
        let area_tag = harness.root_tag();

        let modifiers = if cfg!(target_os = "macos") {
            Modifiers::META
        } else {
            Modifiers::CONTROL
        };

        // Edit while unprotected so undo history is populated, then enable protection.
        harness.focus_on(area_tag);
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Character("!".into()),
            ..Default::default()
        }));
        assert_eq!(harness.root_widget().text().to_string(), "!one");
        let _ = harness.pop_action::<TextAction>();

        harness.edit_root_widget(|mut area| {
            TextArea::set_protected(&mut area, true);
        });

        // Undo must not restore prior unprotected history once protected.
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Character("z".into()),
            modifiers,
            ..Default::default()
        }));
        assert_eq!(harness.root_widget().text().to_string(), "!one");
        assert!(harness.pop_action_erased().is_none());

        // Select all, then verify Copy and Cut are both blocked.
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Character("a".into()),
            modifiers,
            ..Default::default()
        }));
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Character("c".into()),
            modifiers,
            ..Default::default()
        }));
        assert_eq!(harness.clipboard_contents(), "");
        assert_eq!(harness.root_widget().text().to_string(), "!one");

        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Character("x".into()),
            modifiers,
            ..Default::default()
        }));
        assert_eq!(harness.clipboard_contents(), "");
        assert_eq!(harness.root_widget().text().to_string(), "!one");
        assert!(harness.pop_action_erased().is_none());

        // Pasting into a protected input still works.
        harness.process_text_event(TextEvent::PasteRequest);
        let request = harness.pop_clipboard_request().unwrap();
        assert!(
            harness
                .complete_clipboard_request(request, Some("pasted-secret".into()))
                .is_handled()
        );
        assert_eq!(harness.root_widget().text().to_string(), "pasted-secret");
        assert_eq!(
            harness.pop_action::<TextAction>(),
            Some((TextAction::Changed("pasted-secret".into()), area_id)),
        );
    }

    #[test]
    fn protected_text_area_restores_secret_when_ime_disabled_mid_composition() {
        let area = NewWidget::new(TextArea::new_editable("secret").with_protected(true));
        let mut harness = TestHarness::create(test_property_set(), area);
        let area_tag = harness.root_tag();

        harness.focus_on(area_tag);
        harness.process_text_event(TextEvent::Ime(Ime::Preedit("にほ".into(), Some((0, 6)))));
        assert!(harness.root_widget().editor.is_composing());
        let _ = harness.pop_action::<TextAction>();

        harness.process_text_event(TextEvent::Ime(Ime::Disabled));
        assert!(!harness.root_widget().editor.is_composing());
        assert_eq!(harness.root_widget().text().to_string(), "secret");
    }

    #[test]
    fn protected_text_area_maps_pointer_selection_and_grapheme_clusters() {
        // Combining mark ("e\u{301}z"), ZWJ emoji ("👨‍👩‍👧‍👦x"), and ASCII ligature pair ("fi")
        // should each display exactly 2 bullets (one per grapheme cluster).
        for (secret, expected_bullets) in [("e\u{301}z", "••"), ("👨‍👩‍👧‍👦x", "••"), ("fi", "••")]
        {
            let area = NewWidget::new(TextArea::new_editable(secret).with_protected(true));
            let harness = TestHarness::create(test_property_set(), area);
            let node = harness.access_node(harness.root_tag()).unwrap();
            assert_eq!(
                node.value().as_deref(),
                Some(expected_bullets),
                "secret {secret:?} should mask to {expected_bullets:?}"
            );
        }

        // In "e\u{301}z", one ArrowLeft from the end lands between "e\u{301}" and "z" (byte 3),
        // and Shift+ArrowLeft selects the whole combining grapheme "e\u{301}" so Backspace
        // removes it completely, leaving "z".
        let area = NewWidget::new(TextArea::new_editable("e\u{301}z").with_protected(true));
        let mut harness = TestHarness::create(test_property_set(), area);
        let area_tag = harness.root_tag();
        harness.focus_on(area_tag);
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(NamedKey::End),
            ..Default::default()
        }));
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(NamedKey::ArrowLeft),
            ..Default::default()
        }));
        assert_eq!(
            harness.root_widget().editor.raw_selection().focus().index(),
            "e\u{301}".len(),
            "one ArrowLeft from end of \"e\\u{{301}}z\" should land between the two graphemes"
        );
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(NamedKey::ArrowLeft),
            modifiers: Modifiers::SHIFT,
            ..Default::default()
        }));
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(NamedKey::Backspace),
            ..Default::default()
        }));
        assert_eq!(harness.root_widget().text().to_string(), "z");

        // Dragging across masked bullets 1..4 ("bcd" in "abcde") maps pointer selection back
        // to the real secret offsets.
        let area = NewWidget::new(TextArea::new_editable("abcde").with_protected(true));
        let mut harness = TestHarness::create(test_property_set(), area);
        let area_tag = harness.root_tag();
        let (start, end) = {
            let node = harness.access_node(area_tag).unwrap();
            let point_at = |idx| {
                let pos = node.text_position_from_global_usv_index(idx).unwrap();
                let boxes = pos.to_degenerate_range().bounding_boxes();
                let caret = boxes.first().unwrap();
                ((caret.x0 + caret.x1) / 2.0, (caret.y0 + caret.y1) / 2.0)
            };
            (point_at(1), point_at(4))
        };
        harness.mouse_move(start);
        harness.mouse_button_press(Some(PointerButton::Primary));
        harness.mouse_move(end);
        harness.mouse_button_release(Some(PointerButton::Primary));
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(NamedKey::Backspace),
            ..Default::default()
        }));
        assert_eq!(harness.root_widget().text().to_string(), "ae");
    }

    #[test]
    fn protected_text_area_multiline_and_wrapped_navigation() {
        // Explicit multi-line protected field: ArrowDown + Home lands at the start of line 2.
        let area = NewWidget::new(
            TextArea::new_editable("abc\ndef")
                .with_insert_newline(InsertNewline::OnEnter)
                .with_protected(true),
        );
        let mut harness = TestHarness::create(test_property_set(), area);
        let area_tag = harness.root_tag();
        harness.focus_on(area_tag);

        assert_eq!(
            harness
                .root_widget()
                .masked
                .as_ref()
                .expect("protected")
                .editor()
                .raw_text(),
            "•••\n•••"
        );
        let node = harness.access_node(area_tag).unwrap();
        assert_eq!(node.role(), Role::PasswordInput);
        // `accesskit_consumer` masks every character of `Role::PasswordInput` (including `\n`).
        assert_eq!(node.value().as_deref(), Some("•••••••"));

        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(NamedKey::ArrowDown),
            ..Default::default()
        }));
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(NamedKey::Home),
            ..Default::default()
        }));
        harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(NamedKey::Delete),
            ..Default::default()
        }));
        assert_eq!(harness.root_widget().text().to_string(), "abc\nef");

        // Wrapped narrow protected field: bullet lines wrap visibly and ArrowDown/End follow
        // the wrapped bullet layout rather than an unmasked layout.
        let wrapped = NewWidget::new(
            TextArea::new_editable("iiiiiiiiiiiiiiii")
                .with_style(StyleProperty::OverflowWrap(
                    crate::parley::OverflowWrap::Anywhere,
                ))
                .with_protected(true),
        );
        let mut wrapped_harness =
            TestHarness::create_with_size(test_property_set(), wrapped, (40, 120));
        let tag = wrapped_harness.root_tag();
        wrapped_harness.focus_on(tag);
        let masked_lines = wrapped_harness
            .root_widget()
            .masked
            .as_ref()
            .expect("protected")
            .editor()
            .try_layout()
            .expect("laid out")
            .len();
        assert!(
            masked_lines > 1,
            "bullets should wrap across multiple lines at 40px width"
        );
        // End on the first wrapped bullet line stops before the full string end.
        wrapped_harness.process_text_event(TextEvent::Keyboard(KeyboardEvent {
            state: KeyState::Down,
            key: Key::Named(NamedKey::End),
            ..Default::default()
        }));
        let focus_after_end = wrapped_harness
            .root_widget()
            .editor
            .raw_selection()
            .focus()
            .index();
        assert!(
            focus_after_end > 0 && focus_after_end < 16,
            "End should stop at the end of the first wrapped bullet line, got {focus_after_end}"
        );
    }

    #[test]
    fn protected_text_area_signals_ime_purpose_and_clears_secret_state() {
        let area = NewWidget::new(TextArea::new_editable("secret").with_protected(true));
        let mut harness = TestHarness::create(test_property_set(), area);
        let area_tag = harness.root_tag();

        assert!(!harness.has_ime_session());
        assert_eq!(harness.ime_purpose(), ImePurpose::Normal);

        harness.focus_on(area_tag);
        assert!(harness.has_ime_session());
        assert_eq!(harness.ime_purpose(), ImePurpose::Password);

        // Toggling protection while focused updates both IME purpose and AccessKit role.
        harness.edit_root_widget(|mut area| {
            TextArea::set_protected(&mut area, false);
        });
        assert_eq!(harness.ime_purpose(), ImePurpose::Normal);
        let _ = harness.redraw();
        let node = harness.access_node(area_tag).unwrap();
        assert_eq!(node.role(), Role::TextInput);
        assert_eq!(node.value().as_deref(), Some("secret"));

        harness.edit_root_widget(|mut area| {
            TextArea::set_protected(&mut area, true);
        });
        assert_eq!(harness.ime_purpose(), ImePurpose::Password);
        let _ = harness.redraw();
        let node = harness.access_node(area_tag).unwrap();
        assert_eq!(node.role(), Role::PasswordInput);
        assert_eq!(node.value().as_deref(), Some("••••••"));

        // Clearing resets both real and masked editors cleanly.
        harness.edit_root_widget(|mut area| {
            TextArea::reset_text(&mut area, "");
        });
        assert!(harness.root_widget().is_empty());
        assert_eq!(harness.root_widget().text().to_string(), "");
        let area = harness.root_widget();
        let masked = area
            .masked
            .as_ref()
            .expect("text area should remain protected after clearing");
        assert!(masked.editor().raw_text().is_empty());
    }
}
