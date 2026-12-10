// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! A trait for telling assistive technology what a view is.

use masonry::accesskit::Role;
use masonry::core::{ArcStr, UsesProperty};
pub use masonry::properties::{
    AccessibleDescription, AccessibleInvalid, AccessibleLabel, AccessibleRole,
};

use crate::WidgetView;
use crate::view::Prop;

/// Trait implemented by widget views that lets you override what assistive technology is told
/// about them.
///
/// Every widget accepts these overrides, which replace the role and name it would report.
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
}

impl<State, Action, V> Accessibility<State, Action> for V
where
    State: 'static,
    Action: 'static,
    V: WidgetView<State, Action> + Sized,
{
}
