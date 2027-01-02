// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use accesskit::{Node, Role};
use tracing::{Span, trace_span};

use crate::core::keyboard::{Key, NamedKey};
use crate::core::{
    AccessCtx, AccessEvent, ChildrenIds, CollectionWidget, ComposeCtx, EventCtx, LayoutCtx,
    MeasureCtx, NewWidget, NoAction, PaintCtx, PointerButton, PointerButtonEvent, PointerEvent,
    PropertiesMut, PropertiesRef, RegisterCtx, Subwindow, TextEvent, Update, UpdateCtx,
    UsesProperty, Widget, WidgetId, WidgetMut, WidgetPod,
};
use crate::imaging::Painter;
use crate::kurbo::{Axis, Point, Size};
use crate::layout::{AsUnit, LayoutSize, LenDef, LenReq, Length, SizeDef};
use crate::properties::Gap;
use crate::widgets::{SelectionChanged, Selector};

/// A [`Subwindow`] representing a list of options for a [`Selector`] widget.
pub struct SelectorMenu {
    creator: WidgetId,
    children: Vec<WidgetPod<dyn Widget>>,
    /// Whether removal of this menu subwindow has already been requested.
    closed: bool,
    /// Item on which Enter or Space was pressed and not yet released or cancelled.
    armed_item: Option<WidgetId>,
}

// --- MARK: BUILDERS
impl SelectorMenu {
    /// Creates a new empty menu.
    pub fn new(creator: WidgetId) -> Self {
        Self {
            creator,
            children: Vec::new(),
            closed: false,
            armed_item: None,
        }
    }

    /// Builder-style method to add a child widget.
    pub fn with(mut self, child: NewWidget<impl Widget + ?Sized>) -> Self {
        let child = child.erased().to_pod();
        self.children.push(child);
        self
    }
}

// --- MARK: COLLECTIONWIDGET
impl CollectionWidget<()> for SelectorMenu {
    /// Returns the number of children.
    fn len(&self) -> usize {
        self.children.len()
    }

    /// Returns `true` if there are no children.
    fn is_empty(&self) -> bool {
        self.children.is_empty()
    }

    /// Returns a mutable reference to the child widget at the given index.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of bounds.
    fn get_mut<'t>(this: &'t mut WidgetMut<'_, Self>, idx: usize) -> WidgetMut<'t, dyn Widget> {
        let child = &mut this.widget.children[idx];
        this.ctx.get_mut(child)
    }

    /// Appends a child widget to the collection.
    fn add(
        this: &mut WidgetMut<'_, Self>,
        child: NewWidget<impl Widget + ?Sized>,
        _params: impl Into<()>,
    ) {
        let child = child.erased().to_pod();
        this.widget.children.push(child);
        this.ctx.children_changed();
    }

    /// Inserts a child widget at the given index.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is larger than the number of children.
    fn insert(
        this: &mut WidgetMut<'_, Self>,
        idx: usize,
        child: NewWidget<impl Widget + ?Sized>,
        _params: impl Into<()>,
    ) {
        let child = child.erased().to_pod();
        this.widget.children.insert(idx, child);
        this.ctx.children_changed();
    }

    /// Replaces the child widget at the given index.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of bounds.
    fn set(
        this: &mut WidgetMut<'_, Self>,
        idx: usize,
        child: NewWidget<impl Widget + ?Sized>,
        _params: impl Into<()>,
    ) {
        let child = child.erased().to_pod();
        let old_child = std::mem::replace(&mut this.widget.children[idx], child);
        this.ctx.remove_child(old_child);
    }

    /// Not applicable.
    fn set_params(_this: &mut WidgetMut<'_, Self>, _idx: usize, _params: impl Into<()>) {}

    /// Swaps the index of two children.
    ///
    /// # Panics
    ///
    /// Panics if `a` or `b` are out of bounds.
    fn swap(this: &mut WidgetMut<'_, Self>, a: usize, b: usize) {
        this.widget.children.swap(a, b);
        this.ctx.children_changed();
    }

    /// Removes the child at the given index.
    ///
    /// # Panics
    ///
    /// Panics if `idx` is out of bounds.
    fn remove(this: &mut WidgetMut<'_, Self>, idx: usize) {
        let child = this.widget.children.remove(idx);
        this.ctx.remove_child(child);
    }

    /// Removes all children.
    fn clear(this: &mut WidgetMut<'_, Self>) {
        for child in this.widget.children.drain(..) {
            this.ctx.remove_child(child);
        }
    }
}

// --- MARK: HELPERS
impl SelectorMenu {
    fn child_index(&self, target: WidgetId) -> Option<usize> {
        self.children.iter().position(|child| child.id() == target)
    }

    fn focus_child(&self, ctx: &mut EventCtx<'_>, index: usize) {
        if let Some(child) = self.children.get(index) {
            ctx.set_focus(child.id());
        }
    }

    fn select_and_close(&mut self, ctx: &mut EventCtx<'_>, index: usize) {
        if self.closed {
            return;
        }
        let Some(self_id) = ctx.subwindow_id() else {
            return;
        };
        self.closed = true;
        self.armed_item = None;
        let menu_widget_id = ctx.widget_id();
        ctx.remove_subwindow(self_id);
        ctx.set_focus(self.creator);

        ctx.mutate_later(self.creator, move |mut selector| {
            let mut selector = selector.downcast::<Selector>();
            if selector.widget.open_menu_id == Some(menu_widget_id) {
                selector.widget.open_menu_id = None;
            }
            if let Some(selected_content) = selector.widget.options.get(index).cloned() {
                let action = SelectionChanged {
                    selected_content,
                    index,
                };
                selector.ctx.submit_action::<SelectionChanged>(action);
                Selector::select_option(&mut selector, index);
            } else {
                selector.ctx.request_accessibility_update();
            }
        });
    }

    fn dismiss(&mut self, ctx: &mut EventCtx<'_>, restore_focus: bool) {
        if self.closed {
            return;
        }
        let Some(self_id) = ctx.subwindow_id() else {
            return;
        };
        self.closed = true;
        self.armed_item = None;
        let menu_widget_id = ctx.widget_id();
        ctx.remove_subwindow(self_id);
        if restore_focus {
            ctx.set_focus(self.creator);
        }
        ctx.mutate_later(self.creator, move |mut selector| {
            let mut selector = selector.downcast::<Selector>();
            if selector.widget.open_menu_id == Some(menu_widget_id) {
                selector.widget.open_menu_id = None;
            }
            selector.ctx.request_accessibility_update();
        });
    }

    /// Each child's border-box size and content-box origin, stacked down a content-box of
    /// `size` and sharing its height. Measuring baselines and laying out share this.
    fn arrange(
        &mut self,
        size: Size,
        gap_length: f64,
        mut compute_size: impl FnMut(&mut WidgetPod<dyn Widget>, SizeDef, LayoutSize) -> Size,
    ) -> Vec<(Size, Point)> {
        let gap_count = self.children.len().saturating_sub(1) as f64;
        let total_child_vertical_space = size.height - gap_length * gap_count;
        let child_vertical_space = total_child_vertical_space / self.children.len() as f64;

        let width_def = LenDef::FitContent(size.width.px());
        let height_def = LenDef::FitContent(child_vertical_space.max(0.).px());
        let auto_size = SizeDef::new(width_def, height_def);
        let context_size = size.into();

        let mut y_offset = 0.0;
        self.children
            .iter_mut()
            .map(|child| {
                let mut child_size = compute_size(child, auto_size, context_size);
                child_size.width = size.width;
                let origin = Point::new(0.0, y_offset);
                y_offset += child_size.height + gap_length;
                (child_size, origin)
            })
            .collect()
    }
}

impl UsesProperty<Gap> for SelectorMenu {}

impl Widget for SelectorMenu {
    type Action = NoAction;

    fn on_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        match event {
            PointerEvent::Down(PointerButtonEvent {
                button: None | Some(PointerButton::Primary),
                ..
            }) if self.armed_item.is_some_and(|item| item != ctx.target())
                && self.child_index(ctx.target()).is_some() =>
            {
                self.armed_item = None;
            }
            PointerEvent::Up(PointerButtonEvent {
                button: None | Some(PointerButton::Primary),
                ..
            }) if ctx.is_pointer_over_target()
                && ctx.pointer_capture_target_id() == Some(ctx.target()) =>
            {
                if let Some(index) = self.child_index(ctx.target()) {
                    self.select_and_close(ctx, index);
                }
            }
            _ => (),
        }
    }

    // TODO - Handle text selection
    // (e.g. if options are A, B and C, typing "C" should set selected option to 2)
    fn on_text_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &TextEvent,
    ) {
        match event {
            TextEvent::Keyboard(event) => match &event.key {
                Key::Named(NamedKey::ArrowDown) if event.state.is_down() => {
                    self.armed_item = None;
                    if !self.children.is_empty() {
                        let next = self
                            .child_index(ctx.target())
                            .map_or(0, |idx| (idx + 1).min(self.children.len() - 1));
                        self.focus_child(ctx, next);
                    }
                    ctx.set_handled();
                }
                Key::Named(NamedKey::ArrowUp) if event.state.is_down() => {
                    self.armed_item = None;
                    if !self.children.is_empty() {
                        let prev = self
                            .child_index(ctx.target())
                            .map_or(self.children.len() - 1, |idx| idx.saturating_sub(1));
                        self.focus_child(ctx, prev);
                    }
                    ctx.set_handled();
                }
                Key::Named(NamedKey::Home) if event.state.is_down() => {
                    self.armed_item = None;
                    self.focus_child(ctx, 0);
                    ctx.set_handled();
                }
                Key::Named(NamedKey::End) if event.state.is_down() => {
                    self.armed_item = None;
                    if !self.children.is_empty() {
                        self.focus_child(ctx, self.children.len() - 1);
                    }
                    ctx.set_handled();
                }
                Key::Named(NamedKey::Escape) if event.state.is_down() => {
                    self.dismiss(ctx, true);
                    ctx.set_handled();
                }
                Key::Named(NamedKey::Tab) if event.state.is_down() => {
                    // Close the menu and leave Tab unhandled so Masonry moves focus
                    // relative to the creator Selector.
                    self.dismiss(ctx, false);
                }
                key if matches!(key, Key::Character(c) if c == " ")
                    || *key == Key::Named(NamedKey::Enter) =>
                {
                    let target = ctx.target();
                    if event.state.is_down() {
                        if self.child_index(target).is_some() {
                            self.armed_item = Some(target);
                            ctx.set_handled();
                        }
                    } else if self.armed_item.take() == Some(target)
                        && let Some(index) = self.child_index(target)
                    {
                        self.select_and_close(ctx, index);
                        ctx.set_handled();
                    }
                }
                _ => (),
            },
            TextEvent::WindowFocusChange(false) => {
                self.dismiss(ctx, ctx.has_focus_target());
            }
            _ => (),
        }
    }

    fn on_access_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &AccessEvent,
    ) {
        match event.action {
            accesskit::Action::Click => {
                if let Some(index) = self.child_index(ctx.target()) {
                    self.select_and_close(ctx, index);
                    ctx.set_handled();
                }
            }
            accesskit::Action::Focus => {
                self.armed_item = None;
            }
            _ => (),
        }
    }

    fn on_anim_frame(
        &mut self,
        _ctx: &mut UpdateCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        _interval: u64,
    ) {
    }

    fn update(&mut self, ctx: &mut UpdateCtx<'_>, _props: &mut PropertiesMut<'_>, event: &Update) {
        if let Update::ChildFocusChanged(false) = event {
            self.armed_item = None;
            if !self.closed
                && let Some(self_id) = ctx.subwindow_id()
            {
                self.closed = true;
                let menu_widget_id = ctx.widget_id();
                ctx.remove_subwindow(self_id);
                ctx.mutate_later(self.creator, move |mut selector| {
                    let mut selector = selector.downcast::<Selector>();
                    if selector.widget.open_menu_id == Some(menu_widget_id) {
                        selector.widget.open_menu_id = None;
                    }
                    selector.ctx.request_accessibility_update();
                });
            }
        }
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross_length: Option<Length>,
    ) -> Length {
        let cache = ctx.property_cache();
        let gap = props.get::<Gap>(cache);

        let gap_length = gap.gap.get();

        let (len_req, min_result) = match len_req {
            LenReq::MinContent | LenReq::MaxContent => (len_req, Length::ZERO),
            LenReq::FitContent(space) => (LenReq::MinContent, space),
        };

        let auto_length = len_req.into();
        let context_size = LayoutSize::maybe(axis.cross(), cross_length);

        let mut length = Length::ZERO;
        for child in &mut self.children {
            let child_length =
                ctx.compute_length(child, auto_length, context_size, axis, cross_length);
            match axis {
                Axis::Horizontal => length = length.max(child_length),
                Axis::Vertical => length = length.saturating_add(child_length),
            }
        }

        if axis == Axis::Vertical {
            let gap_count = self.children.len().saturating_sub(1) as f64;
            let gaps_length = gap_count * gap_length;
            length = length.saturating_add(gaps_length.px());
        }

        min_result.max(length)
    }

    fn measure_baselines(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        props: &PropertiesRef<'_>,
        size: Size,
    ) -> Option<(f64, f64)> {
        let cache = ctx.property_cache();
        let gap_length = props.get::<Gap>(cache).gap.get();
        let cells = self.arrange(size, gap_length, |child, auto_size, context_size| {
            ctx.compute_size(child, auto_size, context_size)
        });
        let (first_size, first_origin) = *cells.first()?;
        let (first_baseline, _) =
            ctx.derived_baselines(&mut self.children[0], first_size, first_origin);
        let (last_size, last_origin) = *cells.last()?;
        let (_, last_baseline) =
            ctx.derived_baselines(self.children.last_mut()?, last_size, last_origin);
        Some((first_baseline, last_baseline))
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, props: &PropertiesRef<'_>, size: Size) {
        let cache = ctx.property_cache();
        let gap_length = props.get::<Gap>(cache).gap.get();
        let cells = self.arrange(size, gap_length, |child, auto_size, context_size| {
            ctx.compute_size(child, auto_size, context_size)
        });
        for (child, (child_size, origin)) in self.children.iter_mut().zip(cells) {
            ctx.run_layout(child, child_size);
            ctx.place_child(child, origin);
        }

        if !self.children.is_empty() {
            let first_child = self.children.first().unwrap();
            let (first_baseline, _) = ctx.child_aligned_baselines(first_child);
            let first_child_origin = ctx.child_origin(first_child);
            let first_baseline = first_child_origin.y + first_baseline;

            let last_child = self.children.last().unwrap();
            let (_, last_baseline) = ctx.child_aligned_baselines(last_child);
            let last_child_origin = ctx.child_origin(last_child);
            let last_baseline = last_child_origin.y + last_baseline;

            ctx.set_baselines(first_baseline, last_baseline);
        } else {
            ctx.clear_baselines();
        }
    }

    fn compose(&mut self, _ctx: &mut ComposeCtx<'_>) {}

    fn paint(
        &mut self,
        _ctx: &mut PaintCtx<'_>,
        _props: &PropertiesRef<'_>,
        _painter: &mut Painter<'_>,
    ) {
    }

    fn accessibility_role(&self) -> Role {
        Role::ListBox
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.set_size_of_set(self.children.len());
    }

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        for child in &mut self.children {
            ctx.register_child(child);
        }
    }

    fn children_ids(&self) -> ChildrenIds {
        self.children.iter().map(|child| child.id()).collect()
    }

    fn as_subwindow(&mut self) -> Option<&mut dyn Subwindow> {
        Some(self)
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("SelectorMenu", id = id.trace())
    }
}

// --- MARK: IMPL SUBWINDOW
impl Subwindow for SelectorMenu {
    fn capture_pointer_event(
        &mut self,
        ctx: &mut EventCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        event: &PointerEvent,
    ) {
        if let PointerEvent::Down(PointerButtonEvent { state, .. }) = event {
            let local_pos = ctx.local_position(state.position);
            if !ctx.border_box().contains(local_pos) {
                self.dismiss(ctx, false);
            }
        }
    }
}
