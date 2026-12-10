// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Properties that override what assistive technology is told about a widget.
//!
//! Every widget accepts them. The accessibility pass applies each one after the widget has
//! built its own node, so an app's explicit choice replaces the widget's default.
//!
//! A widget whose semantic node is a child, such as `TextInput`'s text area, forwards
//! these properties to that child. Its own node is a [`Role::GenericContainer`], which
//! assistive technology never sees.

use accesskit::{Invalid, Node, Role};

use crate::core::{ArcStr, PropertiesRef, Property, PropertyCache, UsesProperty, Widget};

impl<W: Widget> UsesProperty<AccessibleLabel> for W {}
impl<W: Widget> UsesProperty<AccessibleDescription> for W {}
impl<W: Widget> UsesProperty<AccessibleRole> for W {}
impl<W: Widget> UsesProperty<AccessibleInvalid> for W {}

/// The name assistive technology announces for a widget, replacing any name the widget
/// would otherwise derive from its content.
///
/// Use it when the visible text doesn't make sense out of context, or when there is no
/// visible text, such as an icon button or a scrolling region.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessibleLabel {
    /// The name, or `None` to keep the widget's own.
    pub label: Option<ArcStr>,
}

/// Additional text assistive technology announces after a widget's name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessibleDescription {
    /// The description, or `None` to keep the widget's own.
    pub description: Option<ArcStr>,
}

/// The role assistive technology is told a widget has, replacing the widget's own.
///
/// Only what assistive technology is told changes: the widget behaves as before. Give a
/// container a role to make it a list, a list item or a tab list, or a button
/// [`Role::Tab`] for a tab inside a tab list. Roles that are not named from their content,
/// such as [`Role::Tab`], also need an [`AccessibleLabel`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccessibleRole {
    /// The role, or `None` to keep the widget's own.
    pub role: Option<Role>,
}

/// Whether a widget's value is invalid, as for a field with an error.
///
/// Say why in an [`AccessibleDescription`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccessibleInvalid {
    /// Whether the value is invalid.
    pub invalid: bool,
}

impl AccessibleLabel {
    /// Names a widget.
    pub fn new(label: impl Into<ArcStr>) -> Self {
        Self {
            label: Some(label.into()),
        }
    }
}

impl AccessibleDescription {
    /// Describes a widget.
    pub fn new(description: impl Into<ArcStr>) -> Self {
        Self {
            description: Some(description.into()),
        }
    }
}

impl AccessibleRole {
    /// Gives a widget a role.
    pub fn new(role: Role) -> Self {
        Self { role: Some(role) }
    }
}

impl AccessibleInvalid {
    /// Marks a widget's value valid or invalid.
    pub fn new(invalid: bool) -> Self {
        Self { invalid }
    }
}

impl Property for AccessibleLabel {
    fn static_default() -> &'static Self {
        static DEFAULT: AccessibleLabel = AccessibleLabel { label: None };
        &DEFAULT
    }
}

impl Property for AccessibleDescription {
    fn static_default() -> &'static Self {
        static DEFAULT: AccessibleDescription = AccessibleDescription { description: None };
        &DEFAULT
    }
}

impl Property for AccessibleRole {
    fn static_default() -> &'static Self {
        static DEFAULT: AccessibleRole = AccessibleRole { role: None };
        &DEFAULT
    }
}

impl Property for AccessibleInvalid {
    fn static_default() -> &'static Self {
        static DEFAULT: AccessibleInvalid = AccessibleInvalid { invalid: false };
        &DEFAULT
    }
}

/// Whether `property_type` is one of the accessibility properties.
///
/// A widget that forwards these properties to the child assistive technology sees, as
/// `TextInput` does, uses this in [`Widget::property_changed`] to know when to forward them.
pub fn is_accessibility_property(property_type: std::any::TypeId) -> bool {
    AccessibleLabel::matches(property_type)
        || AccessibleDescription::matches(property_type)
        || AccessibleRole::matches(property_type)
        || AccessibleInvalid::matches(property_type)
}

/// Applies a widget's accessibility properties to the node it built.
pub(crate) fn apply_accessibility_properties(
    props: &PropertiesRef<'_>,
    cache: &mut PropertyCache,
    node: &mut Node,
) {
    if let Some(role) = props.get::<AccessibleRole>(cache).role {
        node.set_role(role);
    }
    if let Some(label) = props.get::<AccessibleLabel>(cache).label.as_deref() {
        node.set_label(label);
    }
    if let Some(description) = props
        .get::<AccessibleDescription>(cache)
        .description
        .as_deref()
    {
        node.set_description(description);
    }
    if props.get::<AccessibleInvalid>(cache).invalid {
        node.set_invalid(Invalid::True);
    }
}
