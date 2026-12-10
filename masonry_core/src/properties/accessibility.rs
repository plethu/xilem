// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Properties that override what assistive technology is told about a widget.
//!
//! Every widget accepts them. The accessibility pass applies each one after the widget has
//! built its own node, so an app's explicit choice replaces the widget's default.
//!
//! Together they let any container be a named group, list, tab list, dialog, heading or live
//! region, and let any widget be kept from assistive technology, without a wrapper widget.
//!
//! A widget whose semantic node is a child, such as `TextInput`'s text area, forwards
//! these properties to that child with [`AccessibilityProperties`]. Its own node is a
//! [`Role::GenericContainer`], which assistive technology never sees.

use accesskit::{Invalid, Live, Node, Role};

use crate::core::{
    ArcStr, PropertiesRef, Property, PropertyCache, UsesProperty, Widget, WidgetMut,
};

/// Declares an accessibility property: every widget uses it, and it defaults to `$default`.
macro_rules! accessibility_property {
    ($property:ident, $default:expr) => {
        impl<W: Widget> UsesProperty<$property> for W {}

        impl Property for $property {
            fn static_default() -> &'static Self {
                static DEFAULT: $property = $default;
                &DEFAULT
            }
        }
    };
}

accessibility_property!(AccessibleLabel, AccessibleLabel { label: None });
accessibility_property!(
    AccessibleDescription,
    AccessibleDescription { description: None }
);
accessibility_property!(AccessibleRole, AccessibleRole { role: None });
accessibility_property!(AccessibleInvalid, AccessibleInvalid { invalid: false });
accessibility_property!(AccessibleHidden, AccessibleHidden { hidden: false });
accessibility_property!(AccessibleLevel, AccessibleLevel { level: None });
accessibility_property!(AccessibleLive, AccessibleLive { live: None });
accessibility_property!(AccessibleModal, AccessibleModal { modal: false });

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

/// Whether a widget and everything inside it are kept from assistive technology.
///
/// Use it for content that repeats what assistive technology already hears elsewhere,
/// such as a decorative face or a visible label whose container carries the name,
/// and for content another surface covers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccessibleHidden {
    /// Whether the widget and its descendants are hidden.
    pub hidden: bool,
}

/// A widget's level in a hierarchy, such as a heading's.
///
/// Give a container [`Role::Heading`] and a level so assistive technology can move between
/// headings: 1 for a page or scene title, 2 for its sections, and so on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccessibleLevel {
    /// The level, counting from 1, or `None` for none.
    pub level: Option<usize>,
}

/// How assistive technology announces changes inside a widget: a live region.
///
/// A status line that reports the result of an action is [`Live::Polite`], announced when
/// the reader is idle. Give it [`Role::Status`] too. [`Live::Assertive`] interrupts, and suits
/// little beyond errors that need immediate attention.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccessibleLive {
    /// The live setting, or `None` to keep the widget's own.
    pub live: Option<Live>,
}

/// Whether a widget is a modal surface: while it is shown, assistive technology treats
/// everything outside it as unavailable.
///
/// Give the surface [`Role::Dialog`] or [`Role::AlertDialog`] and an [`AccessibleLabel`],
/// and disable what it covers, so that pointer and keyboard input agree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AccessibleModal {
    /// Whether the widget is modal.
    pub modal: bool,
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

impl AccessibleHidden {
    /// Hides a widget and its descendants from assistive technology, or shows them.
    pub fn new(hidden: bool) -> Self {
        Self { hidden }
    }
}

impl AccessibleLevel {
    /// Gives a widget a level, counting from 1.
    pub fn new(level: usize) -> Self {
        Self { level: Some(level) }
    }
}

impl AccessibleLive {
    /// Makes a widget a live region.
    pub fn new(live: Live) -> Self {
        Self { live: Some(live) }
    }
}

impl AccessibleModal {
    /// Marks a widget modal or not.
    pub fn new(modal: bool) -> Self {
        Self { modal }
    }
}

/// A widget's accessibility properties, read together to forward them to another widget.
///
/// A widget whose semantic node is a child, as `TextInput`'s is its text area, reads its own
/// with [`read`](Self::read) whenever [`is_accessibility_property`] says one changed, and
/// [`write`](Self::write)s them to that child, so it never lists them itself.
#[derive(Clone, Debug, PartialEq)]
pub struct AccessibilityProperties {
    label: AccessibleLabel,
    description: AccessibleDescription,
    role: AccessibleRole,
    invalid: AccessibleInvalid,
    hidden: AccessibleHidden,
    level: AccessibleLevel,
    live: AccessibleLive,
    modal: AccessibleModal,
}

impl AccessibilityProperties {
    /// The accessibility properties `widget` has.
    pub fn read(widget: &mut WidgetMut<'_, impl Widget + ?Sized>) -> Self {
        Self {
            label: widget.get_prop::<AccessibleLabel>().clone(),
            description: widget.get_prop::<AccessibleDescription>().clone(),
            role: *widget.get_prop::<AccessibleRole>(),
            invalid: *widget.get_prop::<AccessibleInvalid>(),
            hidden: *widget.get_prop::<AccessibleHidden>(),
            level: *widget.get_prop::<AccessibleLevel>(),
            live: *widget.get_prop::<AccessibleLive>(),
            modal: *widget.get_prop::<AccessibleModal>(),
        }
    }

    /// Gives `widget` these properties.
    pub fn write(self, widget: &mut WidgetMut<'_, impl Widget + ?Sized>) {
        widget.insert_prop(self.label);
        widget.insert_prop(self.description);
        widget.insert_prop(self.role);
        widget.insert_prop(self.invalid);
        widget.insert_prop(self.hidden);
        widget.insert_prop(self.level);
        widget.insert_prop(self.live);
        widget.insert_prop(self.modal);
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
        || AccessibleHidden::matches(property_type)
        || AccessibleLevel::matches(property_type)
        || AccessibleLive::matches(property_type)
        || AccessibleModal::matches(property_type)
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
    if props.get::<AccessibleHidden>(cache).hidden {
        node.set_hidden();
    }
    if let Some(level) = props.get::<AccessibleLevel>(cache).level {
        node.set_level(level);
    }
    if let Some(live) = props.get::<AccessibleLive>(cache).live {
        node.set_live(live);
    }
    if props.get::<AccessibleModal>(cache).modal {
        node.set_modal();
    }
}
