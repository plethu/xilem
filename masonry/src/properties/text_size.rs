// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use crate::core::Property;
use crate::theme::TEXT_SIZE_NORMAL;

/// Default font size in logical pixels for a [label] or [text area].
///
/// An explicit [font size style] takes precedence. To set the size for both
/// widget types, including the text inside composite controls, use
/// [`theme::set_default_text_size`](crate::theme::set_default_text_size).
///
/// [label]: crate::widgets::Label
/// [text area]: crate::widgets::TextArea
/// [font size style]: crate::parley::StyleProperty::FontSize
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextSize(pub f32);

impl Property for TextSize {
    fn static_default() -> &'static Self {
        static DEFAULT: TextSize = TextSize(TEXT_SIZE_NORMAL);
        &DEFAULT
    }
}

impl Default for TextSize {
    fn default() -> Self {
        *Self::static_default()
    }
}
