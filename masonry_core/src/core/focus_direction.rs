// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use crate::kurbo::Axis;

/// A direction to move the [text focus] in, from where the focused widget is.
///
/// See [`RenderRoot::focus_toward`](crate::app::RenderRoot::focus_toward).
///
/// [text focus]: crate::doc::masonry_concepts#text-focus
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FocusDirection {
    /// Toward the top of the window.
    Up,
    /// Toward the bottom of the window.
    Down,
    /// Toward the left of the window.
    Left,
    /// Toward the right of the window.
    Right,
}

impl FocusDirection {
    pub(crate) const ALL: [Self; 4] = [Self::Up, Self::Down, Self::Left, Self::Right];

    /// The direction that leads back.
    pub fn opposite(self) -> Self {
        match self {
            Self::Up => Self::Down,
            Self::Down => Self::Up,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    /// The axis this direction runs along.
    pub fn axis(self) -> Axis {
        match self {
            Self::Up | Self::Down => Axis::Vertical,
            Self::Left | Self::Right => Axis::Horizontal,
        }
    }

    /// Whether this direction leads away from the window's origin.
    pub fn is_forward(self) -> bool {
        matches!(self, Self::Down | Self::Right)
    }
}

/// What a widget does with a [`FocusDirection`] before the focus moves by it.
///
/// See [`Widget::direction_use`](crate::core::Widget::direction_use).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DirectionUse {
    /// The focus moves on from the widget.
    #[default]
    MoveFocus,
    /// While it is focused, the widget uses the direction itself, as a slider does.
    ///
    /// Masonry gives it the arrow key for that direction instead of moving the focus.
    Keep,
    /// The widget holds more content in that direction than it shows.
    ///
    /// Masonry looks for the next widget within it first. If there is none, it gives the widget
    /// the accessibility action that scrolls in that direction.
    Scroll,
    /// The widget shows all that it has in that direction, and has asked for more, as a list does
    /// that loads its rows.
    ///
    /// An input that is [held](crate::app::FocusStep::repeat) stops there until the rest has come.
    /// A new press leaves the widget, as the rest may never come.
    AwaitMore,
}

/// How far an arrow key or a step scrolls a view of this length, in logical pixels.
///
/// This is less than the view, so that a line of text that was cut off at its end shows whole at
/// its start.
pub fn scroll_step(view_length: f64) -> f64 {
    const STEP: f64 = 120.;
    const LINE: f64 = 20.;
    STEP.min((view_length - LINE).max(view_length / 2.))
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scroll_step_keeps_a_line_in_view() {
        assert_eq!(scroll_step(400.), 120.);
        assert_eq!(scroll_step(110.), 90.);
        // At least half of a view that is hardly longer than a line.
        assert_eq!(scroll_step(30.), 15.);
    }
}
