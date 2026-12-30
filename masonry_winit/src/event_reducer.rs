// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::collections::BTreeMap;

use ui_events_winit::{WindowEventReducer, WindowEventTranslation};
use winit::event::{DeviceId, Touch, TouchPhase, WindowEvent};

#[derive(Debug, Default)]
pub(crate) struct EventReducer {
    inner: WindowEventReducer,
    contacts: BTreeMap<(DeviceId, u64), u64>,
    next_contact: u64,
}

impl EventReducer {
    pub(crate) fn reduce(
        &mut self,
        scale_factor: f64,
        event: &WindowEvent,
    ) -> Option<WindowEventTranslation> {
        match event {
            WindowEvent::Touch(touch) => {
                let key = (touch.device_id, touch.id);
                let id = match touch.phase {
                    TouchPhase::Started => *self.contacts.entry(key).or_insert_with(|| {
                        // The reducer adds one; zero would alias the primary mouse.
                        self.next_contact = self
                            .next_contact
                            .checked_add(1)
                            .expect("touch ID exhausted");
                        self.next_contact
                    }),
                    TouchPhase::Moved => *self.contacts.get(&key)?,
                    TouchPhase::Ended | TouchPhase::Cancelled => self.contacts.remove(&key)?,
                };
                let touch = Touch { id, ..*touch };
                self.inner.reduce(scale_factor, &WindowEvent::Touch(touch))
            }
            WindowEvent::Focused(false) => {
                // Retire the reducer's tap state for interrupted contacts too. RenderRoot
                // delivers the cancellations to widgets when it handles window focus loss.
                for ((device_id, _), id) in std::mem::take(&mut self.contacts) {
                    self.inner.reduce(
                        scale_factor,
                        &WindowEvent::Touch(Touch {
                            device_id,
                            phase: TouchPhase::Cancelled,
                            location: winit::dpi::PhysicalPosition::default(),
                            force: None,
                            id,
                        }),
                    );
                }
                None
            }
            _ => self.inner.reduce(scale_factor, event),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::assert_matches;

    use masonry_core::core::{PointerEvent, PointerId};
    use winit::event::{ElementState, MouseButton};

    use super::*;

    #[test]
    fn touch_ids_stay_distinct_from_mouse_and_retire_on_focus_loss() {
        let mut reducer = EventReducer::default();
        let device_id = DeviceId::dummy();
        let touch = |id, phase, x| {
            WindowEvent::Touch(Touch {
                device_id,
                phase,
                location: (x, 0.).into(),
                force: None,
                id,
            })
        };

        let mouse = reducer.reduce(
            1.,
            &WindowEvent::MouseInput {
                device_id,
                state: ElementState::Pressed,
                button: MouseButton::Left,
            },
        );
        assert_matches!(
            mouse,
            Some(WindowEventTranslation::Pointer(PointerEvent::Down(event)))
                if event.pointer.pointer_id == Some(PointerId::PRIMARY)
        );
        let Some(WindowEventTranslation::Pointer(PointerEvent::Down(first))) =
            reducer.reduce(1., &touch(0, TouchPhase::Started, 20.))
        else {
            panic!("expected a touch press");
        };
        let Some(WindowEventTranslation::Pointer(PointerEvent::Down(second))) =
            reducer.reduce(1., &touch(u64::MAX, TouchPhase::Started, 40.))
        else {
            panic!("expected a second touch press");
        };
        assert_ne!(first.pointer.pointer_id, Some(PointerId::PRIMARY));
        assert_ne!(first.pointer.pointer_id, second.pointer.pointer_id);
        assert_matches!(
            reducer.reduce(1., &touch(0, TouchPhase::Ended, 20.)),
            Some(WindowEventTranslation::Pointer(PointerEvent::Up(event)))
                if event.pointer == first.pointer
        );
        assert_matches!(
            reducer.reduce(1., &touch(u64::MAX, TouchPhase::Moved, 45.)),
            Some(WindowEventTranslation::Pointer(PointerEvent::Move(event)))
                if event.pointer == second.pointer
        );
        reducer.reduce(1., &WindowEvent::Focused(false));
        assert!(reducer.contacts.is_empty());
        assert!(
            reducer
                .reduce(1., &touch(u64::MAX, TouchPhase::Moved, 45.))
                .is_none()
        );
        assert!(
            reducer
                .reduce(1., &touch(u64::MAX, TouchPhase::Cancelled, 45.))
                .is_none()
        );
    }
}
