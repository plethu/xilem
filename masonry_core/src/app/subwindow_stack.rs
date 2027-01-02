// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;

use accesskit::{Node, Role};
use kurbo::{Axis, Point, Rect, Size};
use tracing::{Span, trace_span};

use crate::core::{
    AccessCtx, ChildrenIds, LayoutCtx, MeasureCtx, NewWidget, NoAction, PaintCtx, PropertiesRef,
    RegisterCtx, SubwindowId, SubwindowPlacement, UpdateCtx, Widget, WidgetId, WidgetMut,
    WidgetPod,
};
use crate::imaging::Painter;
use crate::layout::{AsUnit, LenDef, LenReq, Length, SizeDef};

/// A widget representing the top-level stack of visible subwindows owned by [`RenderRoot`](crate::app::RenderRoot).
///
/// This stack must always have at least one child, representing the "main subwindow",
/// e.g. most of the stuff drawn in the app.
///
/// Other subwindows can represent tooltips, menus, dialogs, etc.
/// They have an associated position and are drawn on top of the main subwindow.
///
/// Ensure that `SubwindowStack` has [`Dimensions`] set via props to [`Dimensions::MAX`].
/// Max preferred size of `SubwindowStack` means that the question of size
/// will get passed through to its main subwindow, and doesn't mean that it will
/// necessarily map to the max preferred size of the main subwindow.
///
/// [`Dimensions`]: crate::properties::Dimensions
/// [`Dimensions::MAX`]: crate::properties::Dimensions::MAX
pub(crate) struct SubwindowStack {
    subwindows: Vec<SubwindowEntry>,
}

/// A persistent entry in the top-level subwindow stack.
///
/// This is widget ownership state, not a derived visual/render subwindow.
struct SubwindowEntry {
    /// Id of the subwindow
    id: SubwindowId,
    /// Root widget owned by this top-level subwindow entry.
    root: WidgetPod<dyn Widget>,
    /// Position of this subwindow entry in the `SubwindowStack`'s content-box coordinates.
    position: Point,
    placement: SubwindowPlacement,
}

const CREATOR_GAP: f64 = 6.;
const EDGE_INSET: f64 = 4.;

fn vertical_space(creator: Rect, window: Size) -> (f64, f64) {
    (
        creator.y0 - CREATOR_GAP - EDGE_INSET,
        window.height - EDGE_INSET - creator.y1 - CREATOR_GAP,
    )
}

fn above_or_below(creator: Rect, popup: Size, window: Size) -> Point {
    let (above, below) = vertical_space(creator, window);
    let y = if above >= popup.height || above >= below {
        creator.y0 - CREATOR_GAP - popup.height
    } else {
        creator.y1 + CREATOR_GAP
    };
    let x = creator.center().x - popup.width / 2.;
    let clamp = |origin: f64, popup_length: f64, window_length: f64| {
        let max = (window_length - popup_length - EDGE_INSET).max(0.);
        origin.clamp(EDGE_INSET.min(max), max)
    };
    Point::new(
        clamp(x, popup.width, window.width),
        clamp(y, popup.height, window.height),
    )
}

// --- MARK: IMPL SUBWINDOW_STACK
impl SubwindowStack {
    /// Creates a stack with the provided main subwindow.
    pub(crate) fn new(root: NewWidget<impl Widget + ?Sized>) -> Self {
        // TODO - Return this?
        let main_subwindow_id = SubwindowId::next();
        let subwindow = SubwindowEntry {
            id: main_subwindow_id,
            root: root.erased().to_pod(),
            position: Point::ZERO,
            placement: SubwindowPlacement::Fixed,
        };
        Self {
            subwindows: vec![subwindow],
        }
    }

    pub(crate) fn anchored_subwindows(&self) -> impl Iterator<Item = SubwindowId> + '_ {
        self.subwindows.iter().filter_map(|entry| {
            matches!(entry.placement, SubwindowPlacement::AboveOrBelow(_)).then_some(entry.id)
        })
    }

    /// Returns the number of subwindows, including the main subwindow.
    pub(crate) fn subwindow_count(&self) -> usize {
        self.subwindows.len()
    }

    /// The [`WidgetId`] of the root widget of the given subwindow.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of bounds.
    pub(crate) fn subwindow_root_id(&self, idx: usize) -> WidgetId {
        self.subwindows[idx].root.id()
    }
}

// --- MARK: IMPL WIDGETMUT
impl SubwindowStack {
    /// Adds a new subwindow at the end of the stack, with the given widget as its root, at the given position.
    ///
    /// The given `pos` must be in this `SubwindowStack`'s content-box coordinate space.
    /// If this `SubwindowStack` is used as the root widget with no borders, padding, or transforms,
    /// then that coordinate space will exactly match the window's coordinate space.
    pub(crate) fn add_subwindow(
        this: &mut WidgetMut<'_, Self>,
        id: SubwindowId,
        root: NewWidget<impl Widget + ?Sized>,
        position: Point,
    ) -> SubwindowId {
        let mut root = NewWidget {
            subwindow_id: Some(id),
            ..root
        };
        let placement = root
            .widget
            .as_subwindow()
            .map_or(SubwindowPlacement::Fixed, |subwindow| subwindow.placement());
        let subwindow = SubwindowEntry {
            id,
            root: root.erased().to_pod(),
            position,
            placement,
        };
        this.widget.subwindows.push(subwindow);
        this.ctx.children_changed();
        id
    }

    /// Returns a mutable reference to the root widget of the subwindow at `idx`.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of bounds.
    #[expect(dead_code, reason = "Might be useful later")]
    pub(crate) fn subwindow_root_mut<'t>(
        this: &'t mut WidgetMut<'_, Self>,
        idx: usize,
    ) -> WidgetMut<'t, dyn Widget> {
        let subwindow = &mut this.widget.subwindows[idx].root;
        this.ctx.get_mut(subwindow)
    }

    /// Removes the subwindow with the given id.
    ///
    /// The main subwindow cannot be removed.
    ///
    /// # Panics
    ///
    /// Panics in debug mode if the intended subwindow is the main subwindow or
    /// is not found.
    pub(crate) fn remove_subwindow(this: &mut WidgetMut<'_, Self>, id: SubwindowId) {
        let idx = this.widget.subwindows.iter().position(|subw| subw.id == id);
        match idx {
            Some(0) => debug_panic!("Cannot remove main subwindow"),
            None => debug_panic!("subwindow with root widget {id:?} not found"),
            Some(idx) => {
                let child = this.widget.subwindows.remove(idx).root;
                this.ctx.remove_child(child);
            }
        }
    }

    /// Repositions the subwindow with the given id.
    ///
    /// The given `new_origin` must be in this `SubwindowStack`'s content-box coordinate space.
    /// If this `SubwindowStack` is used as the root widget with no borders, padding, or transforms,
    /// then that coordinate space will exactly match the window's coordinate space.
    ///
    /// The main subwindow cannot be repositioned.
    ///
    /// # Panics
    ///
    /// Panics in debug mode if the intended subwindow is the main subwindow or
    /// is not found.
    pub(crate) fn reposition_subwindow(
        this: &mut WidgetMut<'_, Self>,
        id: SubwindowId,
        new_origin: Point,
    ) {
        let idx = this.widget.subwindows.iter().position(|subw| subw.id == id);
        match idx {
            Some(0) => debug_panic!("Cannot reposition main subwindow"),
            None => debug_panic!("subwindow with root widget {id:?} not found"),
            Some(idx) => {
                this.widget.subwindows[idx].position = new_origin;
                this.ctx.request_layout();
            }
        }
    }
}

// --- MARK: IMPL WIDGET
impl Widget for SubwindowStack {
    type Action = NoAction;

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        for subwindow in self.subwindows.iter_mut() {
            ctx.register_child(&mut subwindow.root);
        }
    }

    fn property_changed(&mut self, _ctx: &mut UpdateCtx<'_>, _property_type: TypeId) {}

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        axis: Axis,
        _len_req: LenReq,
        cross_length: Option<Length>,
    ) -> Length {
        // First child is the main subwindow, for which we do measure passthrough.
        let Some(main_subwindow) = self.subwindows.first_mut() else {
            debug_panic!("Missing first subwindow");
            return Length::ZERO;
        };
        // Let the main subwindow handle the response
        ctx.redirect_measurement(&mut main_subwindow.root, axis, cross_length)
    }

    fn measure_baselines(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        size: Size,
    ) -> Option<(f64, f64)> {
        let main_subwindow = self.subwindows.first_mut()?;
        Some(ctx.derived_baselines(&mut main_subwindow.root, size, Point::ORIGIN))
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, size: Size) {
        // First child is the main subwindow, for which we do layout passthrough.
        let Some(main_subwindow) = self.subwindows.first_mut() else {
            debug_panic!("Missing first subwindow");
            return;
        };

        // Our measurement is just the passed on result from the main subwindow,
        // so the size we received is effectively meant for the main subwindow.
        ctx.run_layout(&mut main_subwindow.root, size);
        // The main subwindow is always located at our origin.
        ctx.place_child(&mut main_subwindow.root, Point::ORIGIN);

        ctx.derive_baselines(&main_subwindow.root);

        for subwindow in &mut self.subwindows[1..] {
            // Other subwindows don't take part in our measurement,
            // so RenderRoot has no idea what they want and instead we control them.
            let (subwindow_size, position) = match subwindow.placement {
                SubwindowPlacement::Fixed => (
                    ctx.compute_size(&mut subwindow.root, SizeDef::MAX, size.into()),
                    subwindow.position,
                ),
                SubwindowPlacement::AboveOrBelow(creator_size) => {
                    let creator = Rect::from_origin_size(subwindow.position, creator_size);
                    let limit = Size::new(
                        (size.width - 2. * EDGE_INSET).max(0.),
                        (size.height - 2. * EDGE_INSET).max(0.),
                    );
                    let mut popup = ctx
                        .compute_size(&mut subwindow.root, SizeDef::fit(limit), size.into())
                        .min(limit);
                    let (above, below) = vertical_space(creator, size);
                    let available = above.max(below);
                    if available > 0. && popup.height > available {
                        let min = ctx.compute_size(
                            &mut subwindow.root,
                            SizeDef::new(LenDef::Fixed(popup.width.px()), LenDef::MinContent),
                            size.into(),
                        );
                        if min.height <= available {
                            popup.height = available;
                        }
                    }
                    (popup, above_or_below(creator, popup, size))
                }
            };
            ctx.run_layout(&mut subwindow.root, subwindow_size);
            ctx.place_child(&mut subwindow.root, position);
        }
    }

    fn paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        _painter: &mut Painter<'_>,
    ) {
    }

    fn accessibility_role(&self) -> Role {
        Role::GenericContainer
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        _node: &mut Node,
    ) {
    }

    fn children_ids(&self) -> ChildrenIds {
        self.subwindows
            .iter()
            .map(|child| child.root.id())
            .collect()
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("SubwindowStack", id = id.trace())
    }
}
