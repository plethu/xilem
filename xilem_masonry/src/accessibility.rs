// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! A trait for telling assistive technology what a view is.

use masonry::accesskit::{Live, Role};
use masonry::core::{ArcStr, UsesProperty};
pub use masonry::properties::{
    AccessibleDescription, AccessibleHidden, AccessibleInvalid, AccessibleLabel, AccessibleLevel,
    AccessibleLive, AccessibleModal, AccessibleRole,
};

use crate::WidgetView;
use crate::views::Prop;

/// Trait implemented by widget views that lets you override what assistive technology is told
/// about them.
///
/// Every widget accepts these overrides, which replace the role and name it would report.
/// Together they make any container a named group, list, tab list, dialog, heading or live
/// region. Each wraps the view, so call them after the view's own builder methods.
///
/// # Example
///
/// ```
/// # use xilem_masonry as xilem;
/// use xilem::accessibility::Accessibility as _;
/// use xilem::masonry::accesskit::{Live, Role};
/// use xilem::views::{flex_col, label};
/// # use xilem::WidgetView;
///
/// # fn view(saved: bool) -> impl WidgetView<()> {
/// flex_col((
///     label("Act one").accessibility_role(Role::Heading).accessible_level(1),
///     label(if saved { "Saved" } else { "" })
///         .accessibility_role(Role::Status)
///         .accessible_live(Live::Polite),
/// ))
/// # }
/// ```
pub trait Accessibility<State: 'static, Action: 'static>:
    WidgetView<State, Action> + Sized
{
    /// Sets the name assistive technology announces, replacing one derived from the content.
    fn accessible_label(
        self,
        label: impl Into<ArcStr>,
    ) -> Prop<AccessibleLabel, Self, State, Action>
    where
        Self::Widget: UsesProperty<AccessibleLabel>,
    {
        self.prop(AccessibleLabel::new(label))
    }

    /// Sets text assistive technology announces after the name.
    fn accessible_description(
        self,
        description: impl Into<ArcStr>,
    ) -> Prop<AccessibleDescription, Self, State, Action>
    where
        Self::Widget: UsesProperty<AccessibleDescription>,
    {
        self.prop(AccessibleDescription::new(description))
    }

    /// Sets the role assistive technology is told this view has.
    ///
    /// The view behaves as before; only what is reported changes.
    fn accessibility_role(self, role: Role) -> Prop<AccessibleRole, Self, State, Action>
    where
        Self::Widget: UsesProperty<AccessibleRole>,
    {
        self.prop(AccessibleRole::new(role))
    }

    /// Marks this view's value invalid, as for a field with an error.
    ///
    /// Say why with [`accessible_description`](Self::accessible_description).
    fn accessible_invalid(self, invalid: bool) -> Prop<AccessibleInvalid, Self, State, Action>
    where
        Self::Widget: UsesProperty<AccessibleInvalid>,
    {
        self.prop(AccessibleInvalid::new(invalid))
    }

    /// Keeps this view and everything inside it from assistive technology, as for a face that
    /// repeats words read elsewhere, or content another surface covers.
    fn accessibility_hidden(self, hidden: bool) -> Prop<AccessibleHidden, Self, State, Action>
    where
        Self::Widget: UsesProperty<AccessibleHidden>,
    {
        self.prop(AccessibleHidden::new(hidden))
    }

    /// Sets this view's level in a hierarchy, counting from 1, as for a heading.
    fn accessible_level(self, level: usize) -> Prop<AccessibleLevel, Self, State, Action>
    where
        Self::Widget: UsesProperty<AccessibleLevel>,
    {
        self.prop(AccessibleLevel::new(level))
    }

    /// Makes this view a live region, whose changes assistive technology announces.
    ///
    /// A status line is [`Live::Polite`], with the role [`Role::Status`].
    fn accessible_live(self, live: Live) -> Prop<AccessibleLive, Self, State, Action>
    where
        Self::Widget: UsesProperty<AccessibleLive>,
    {
        self.prop(AccessibleLive::new(live))
    }

    /// Marks this view a modal surface, outside which assistive technology treats everything
    /// as unavailable.
    ///
    /// Give it [`Role::Dialog`] and a label, and wrap what it covers in
    /// [`disabled`](crate::views::disabled).
    fn accessible_modal(self, modal: bool) -> Prop<AccessibleModal, Self, State, Action>
    where
        Self::Widget: UsesProperty<AccessibleModal>,
    {
        self.prop(AccessibleModal::new(modal))
    }
}

impl<State, Action, V> Accessibility<State, Action> for V
where
    State: 'static,
    Action: 'static,
    V: WidgetView<State, Action> + Sized,
{
}
