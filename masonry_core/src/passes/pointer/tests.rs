// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use accesskit::{Node, Role};
use dpi::PhysicalPosition;
use kurbo::{Axis, Point, Size};

use crate::app::{RenderRoot, RenderRootOptions, WindowSizePolicy};
use crate::core::{
    AccessCtx, ChildrenIds, DefaultProperties, EventCtx, LayoutCtx, MeasureCtx, NoAction, PaintCtx,
    PointerButtonEvent, PointerEvent, PointerId, PointerInfo, PointerState, PointerType,
    PointerUpdate, PropertiesMut, PropertiesRef, QueryCtx, RegisterCtx, Update, UpdateCtx, Widget,
    WidgetPod, WidgetRef, find_widget_under_pointer,
};
use crate::imaging::Painter;
use crate::layout::{AsUnit, LenReq, Length, SizeDef};

#[derive(Default)]
struct Counts {
    hit_tests: Cell<usize>,
    status_updates: Cell<usize>,
}

struct Probe {
    counts: Rc<Counts>,
    children: Vec<WidgetPod<Self>>,
}

impl Widget for Probe {
    type Action = NoAction;

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        if matches!(event, PointerEvent::Down(_)) {
            ctx.capture_pointer();
            ctx.set_handled();
        }
    }

    fn update(&mut self, _: &mut UpdateCtx<'_>, _: &mut PropertiesMut<'_>, event: &Update) {
        if matches!(
            event,
            Update::ActiveChanged(_)
                | Update::ChildActiveChanged(_)
                | Update::HoveredChanged(_)
                | Update::ChildHoveredChanged(_)
        ) {
            self.counts
                .status_updates
                .set(self.counts.status_updates.get() + 1);
        }
    }

    fn find_widget_under_pointer<'a>(
        &'a self,
        ctx: QueryCtx<'a>,
        pos: Point,
    ) -> Option<WidgetRef<'a, dyn Widget>> {
        self.counts.hit_tests.set(self.counts.hit_tests.get() + 1);
        find_widget_under_pointer(self, ctx, pos)
    }

    fn children_ids(&self) -> ChildrenIds {
        self.children.iter().map(WidgetPod::id).collect()
    }

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        for child in &mut self.children {
            ctx.register_child(child);
        }
    }

    fn measure(
        &mut self,
        _: &mut MeasureCtx<'_>,
        _: &PropertiesRef<'_>,
        axis: Axis,
        _: LenReq,
        _: Option<Length>,
    ) -> Length {
        match axis {
            Axis::Horizontal if !self.children.is_empty() => {
                (10. * f64::from(u32::try_from(self.children.len()).unwrap())).px()
            }
            _ => 10.px(),
        }
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _: &PropertiesRef<'_>, size: Size) {
        let mut x = 0.;
        for child in &mut self.children {
            let child_size = ctx.compute_size(child, SizeDef::fit(size), size.into());
            ctx.run_layout(child, child_size);
            ctx.place_child(child, Point::new(x, 0.));
            x += child_size.width;
        }
    }

    fn paint(&mut self, _: &mut PaintCtx<'_>, _: &PropertiesRef<'_>, _: &mut Painter<'_>) {}

    fn accessibility_role(&self) -> Role {
        Role::GenericContainer
    }

    fn accessibility(&mut self, _: &mut AccessCtx<'_>, _: &PropertiesRef<'_>, _: &mut Node) {}
}

fn fixture(widgets: u32) -> (RenderRoot, Rc<Counts>) {
    let counts = Rc::new(Counts::default());
    let children = (0..widgets)
        .map(|_| {
            Probe {
                counts: counts.clone(),
                children: Vec::new(),
            }
            .prepare()
            .to_pod()
        })
        .collect();
    let root = RenderRoot::new(
        Probe {
            counts: counts.clone(),
            children,
        }
        .prepare(),
        |_| {},
        RenderRootOptions {
            default_properties: Arc::new(DefaultProperties::new()),
            use_system_fonts: false,
            size_policy: WindowSizePolicy::User,
            size: (widgets * 10, 10).into(),
            scale_factor: 1.,
            window_title: String::new(),
            test_font: None,
        },
    );
    (root, counts)
}

fn contact(id: u64, column: u32) -> PointerButtonEvent {
    PointerButtonEvent {
        pointer: PointerInfo {
            pointer_id: PointerId::new(id),
            pointer_type: PointerType::Touch,
            persistent_device_id: None,
        },
        button: None,
        state: PointerState {
            position: PhysicalPosition::new(f64::from(column) * 10. + 5., 5.),
            ..Default::default()
        },
    }
}

#[test]
fn pointer_update_cost_tracks_live_hits_and_widget_paths() {
    const MOVES: usize = 128;
    for (widgets, live) in [(8, 1), (8, 8), (64, 1), (64, 8)] {
        let (mut root, counts) = fixture(widgets);
        let first = root.get_subwindow_root(0).children()[0].id();
        for column in 0..live {
            root.handle_pointer_event(PointerEvent::Down(contact(u64::from(column) + 2, column)));
        }
        counts.hit_tests.set(0);
        counts.status_updates.set(0);
        for _ in 0..MOVES {
            let event = contact(2, 0);
            root.handle_pointer_event(PointerEvent::Move(PointerUpdate {
                pointer: event.pointer,
                current: event.state,
                coalesced: Vec::new(),
                predicted: Vec::new(),
            }));
        }
        let moves = counts.hit_tests.replace(0);
        root.global_state.needs_pointer_pass = true;
        root.run_rewrite_passes();
        let refresh = counts.hit_tests.get();
        let widget_visits = usize::try_from(widgets + 1).unwrap();
        let full_refresh_visits = (0..live)
            .map(|column| usize::try_from(widgets + 1 - column).unwrap())
            .sum();
        tracing::info!(
            "{widgets} widgets, {live} contacts: {moves} visits in {MOVES} moves, {refresh} visits on geometry refresh"
        );
        assert_eq!(moves, MOVES * widget_visits);
        assert_eq!(refresh, full_refresh_visits);
        assert_eq!(counts.status_updates.get(), 0);
        assert_eq!(
            root.pointer_capture_target_for(PointerId::new(2)),
            Some(first)
        );
        assert_eq!(root.pointer_hover_target(PointerId::new(2)), Some(first));
        assert_eq!(
            root.global_state.hovered_path.len(),
            usize::try_from(live + 2).unwrap()
        );
        assert_eq!(
            root.global_state.active_path.len(),
            usize::try_from(live + 2).unwrap()
        );
    }
}

#[test]
fn pointer_churn_keeps_only_live_state_and_work() {
    let (mut root, counts) = fixture(8);
    let held = contact(2, 0);
    root.handle_pointer_event(PointerEvent::Down(held.clone()));
    let target = root
        .pointer_capture_target_for(held.pointer.pointer_id)
        .unwrap();
    counts.hit_tests.set(0);
    counts.status_updates.set(0);
    for id in 3..=1026 {
        let transient = contact(id, 0);
        root.handle_pointer_event(PointerEvent::Down(transient.clone()));
        match id % 3 {
            0 => root.handle_pointer_event(PointerEvent::Up(transient)),
            1 => root.handle_pointer_event(PointerEvent::Cancel(transient.pointer)),
            _ => root.handle_pointer_event(PointerEvent::Leave(transient.pointer)),
        };
        assert_eq!(root.global_state.pointers.len(), 1);
        assert_eq!(
            root.pointer_capture_target_for(held.pointer.pointer_id),
            Some(target)
        );
        assert_eq!(
            root.pointer_hover_target(held.pointer.pointer_id),
            Some(target)
        );
    }
    let visits = counts.hit_tests.replace(0);
    assert_eq!(counts.status_updates.get(), 0);
    root.global_state.needs_pointer_pass = true;
    root.run_rewrite_passes();
    let refresh = counts.hit_tests.get();
    tracing::info!(
        "1024 transient contacts: {visits} widget visits, {refresh} on geometry refresh after churn"
    );
    assert!(visits <= 12_300, "{visits}");
    assert_eq!(refresh, 9);
    root.handle_pointer_event(PointerEvent::Up(held));
    assert!(root.global_state.pointers.is_empty());
    assert!(root.global_state.active_path.is_empty());
    assert!(root.global_state.hovered_path.is_empty());
}
