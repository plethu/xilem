// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::sync::{Arc, mpsc};

use crate::app::{Damage, RenderRoot, RenderRootOptions, RenderRootSignal, WindowSizePolicy};
use crate::core::keyboard::{Key, KeyState, Modifiers, NamedKey};
use crate::core::{KeyboardEvent, TextEvent, Widget, WidgetTag};
use crate::dpi::PhysicalSize;
use crate::testing::{ModularWidget, TestHarness};
use crate::theme::test_property_set;
use crate::widgets::{Button, Flex, Label};

fn press(key: NamedKey) -> KeyboardEvent {
    KeyboardEvent {
        key: Key::Named(key),
        state: KeyState::Down,
        ..KeyboardEvent::default()
    }
}

#[test]
fn shortcut_dispatch_preserves_widget_priority_and_host_fallback() {
    let widget = ModularWidget::new(())
        .accepts_focus(true)
        .text_event_fn(|_, ctx, _, event| {
            if matches!(event, TextEvent::Keyboard(key)
                if matches!(key.key, Key::Named(NamedKey::F11 | NamedKey::F12))
                    && key.modifiers.shift())
            {
                ctx.set_handled();
            }
        });
    let widget = widget.prepare();
    let id = widget.id();
    let (send, signals) = mpsc::channel();
    let mut root = RenderRoot::new(
        widget,
        move |signal| {
            if matches!(
                signal,
                RenderRootSignal::RequestRedraw | RenderRootSignal::UnhandledTextEvent(_)
            ) {
                send.send(signal).unwrap();
            }
        },
        RenderRootOptions {
            default_properties: Arc::new(test_property_set()),
            use_system_fonts: false,
            size_policy: WindowSizePolicy::User,
            size: PhysicalSize::new(100, 100),
            scale_factor: 1.0,
            window_title: String::new(),
            test_font: None,
        },
    );
    root.redraw();
    signals.try_iter().for_each(drop);

    for key in [NamedKey::F11, NamedKey::F12] {
        let claimed = KeyboardEvent {
            modifiers: Modifiers::SHIFT,
            ..press(key)
        };
        assert!(
            root.handle_keyboard_event_with_target(claimed, id)
                .is_handled()
        );
        assert!(signals.try_recv().is_err());

        let release = KeyboardEvent {
            state: KeyState::Up,
            ..press(key)
        };
        assert!(
            !root
                .handle_text_event(TextEvent::Keyboard(release))
                .is_handled()
        );
        assert!(!signals.try_iter().any(is_redraw));
        assert!(
            root.handle_text_event(TextEvent::Keyboard(press(key)))
                .is_handled()
        );
        assert!(signals.try_iter().any(is_redraw));
        root.redraw();
        signals.try_iter().for_each(drop);
    }

    root.set_debug_shortcuts_enabled(false);
    for key in [NamedKey::F11, NamedKey::F12] {
        let claimed = KeyboardEvent {
            modifiers: Modifiers::SHIFT,
            ..press(key)
        };
        assert!(
            root.handle_keyboard_event_with_target(claimed.clone(), id)
                .is_handled()
        );
        assert_eq!(root.focused_widget(), None);
        assert!(signals.try_recv().is_err());

        // Without the one-event target, this key reaches the host.
        assert!(
            !root
                .handle_text_event(TextEvent::Keyboard(claimed))
                .is_handled()
        );
        assert!(matches!(
            signals.try_recv(),
            Ok(RenderRootSignal::UnhandledTextEvent(TextEvent::Keyboard(event)))
            if event.key == Key::Named(key)
        ));
    }
    assert!(
        root.handle_text_event(TextEvent::Keyboard(press(NamedKey::Tab)))
            .is_handled()
    );
    assert_eq!(root.focused_widget(), Some(id));
    root.redraw();
    signals.try_iter().for_each(drop);

    root.toggle_widget_inspector();
    assert!(signals.try_iter().any(is_redraw));
    signals.try_iter().for_each(drop);
    root.toggle_debug_paint();
    assert!(signals.try_iter().any(is_redraw));
}

fn is_redraw(signal: RenderRootSignal) -> bool {
    matches!(signal, RenderRootSignal::RequestRedraw)
}

#[test]
fn removing_debug_overlays_damages_the_previous_frame() {
    let button = WidgetTag::unique();
    let root = Flex::column()
        .with_fixed(Label::new("Debug tools").prepare())
        .with_fixed(Button::with_text("Inspect me").prepare().with_tag(button));
    let mut harness = TestHarness::create_with_size(test_property_set(), root.prepare(), (160, 96));
    // Use an overlay-free baseline even if the test was launched with debug paint on.
    if std::env::var("MASONRY_DEBUG_PAINT").is_ok_and(|value| !value.is_empty()) {
        harness.render_root().toggle_debug_paint();
    }
    let baseline = harness.render();

    harness.render_root().toggle_widget_inspector();
    harness.mouse_move_to(button);
    let inspector = harness.render();
    if super::has_pixels() {
        assert_ne!(inspector, baseline);
    }

    // A lost pointer must erase the highlight even while picking is still active.
    harness.process_text_event(TextEvent::WindowFocusChange(false));
    assert_eq!(harness.redraw().0.damage, Damage::Full);
    assert_eq!(harness.render(), baseline);
    assert!(harness.redraw().0.damage.is_empty());
    harness.process_text_event(TextEvent::WindowFocusChange(true));

    harness.mouse_move_to(button);
    assert_eq!(harness.redraw().0.damage, Damage::Full);
    harness.process_text_event(TextEvent::Keyboard(press(NamedKey::F11)));
    assert_eq!(harness.redraw().0.damage, Damage::Full);
    assert_eq!(harness.render(), baseline);

    // Starting a new pick must wait for pointer motion before highlighting again.
    harness.process_text_event(TextEvent::Keyboard(press(NamedKey::F11)));
    assert_eq!(harness.render(), baseline);
    harness.render_root().toggle_widget_inspector();

    harness.process_text_event(TextEvent::Keyboard(press(NamedKey::F12)));
    let debug_paint = harness.render();
    if super::has_pixels() {
        assert_ne!(debug_paint, baseline);
    }
    harness.render_root().toggle_debug_paint();
    assert_eq!(harness.redraw().0.damage, Damage::Full);
    assert_eq!(harness.render(), baseline);
    assert!(harness.redraw().0.damage.is_empty());
}
