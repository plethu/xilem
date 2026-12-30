// Copyright 2024 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! The layout pass, which provides the size and position of each widget
//! before any translations applied in [`compose`](crate::passes::compose).
//!
//! The framework helps orchestrate the size computation alongside [`Widget::measure`].
//! The layout size is passed to [`Widget::layout`].

use dpi::LogicalSize;
use tracing::{info_span, trace};
use tree_arena::ArenaMut;

use crate::app::{RenderRoot, RenderRootSignal, RenderRootState, WindowSizePolicy};
use crate::core::{
    ChildrenIds, LayoutCtx, MeasureCtx, PropertiesRef, PropertyArena, Widget, WidgetArenaNode,
    WidgetState,
};
use crate::kurbo::{Axis, Insets, Point, Size};
use crate::layout::{
    AsUnit, LayoutSize, LenDef, LenReq, Length, MeasurementInputs, PixelGrid, SizeDef,
};
use crate::passes::{enter_span_if, recurse_on_children};
use crate::properties::{BorderWidth, BoxShadow, Dimensions, Padding};
use crate::util::Sanitize;

// --- MARK: COMPUTE SIZE

/// Measures the preferred border-box length of `widget` on the given `axis`.
fn measure_border_box(
    widget: &mut dyn Widget,
    ctx: &mut MeasureCtx<'_>,
    props: &PropertiesRef<'_>,
    axis: Axis,
    len_req: LenReq,
    cross_length: Option<Length>,
) -> Length {
    let scale_factor = ctx.scale_factor();
    let cache = ctx.property_cache();
    let (border, padding) = props
        .get::<BorderWidth>(cache)
        .snapped_with_padding(props.get::<Padding>(cache), scale_factor);

    let border_and_padding_length = border.length(axis).saturating_add(padding.length(axis));

    // Reduce the border-box length by the border and padding length to get the content-box length.
    let len_req = len_req.reduce(border_and_padding_length);
    let cross_length = cross_length.map(|cross_length| {
        let cross = axis.cross();
        cross_length
            .saturating_sub(border.length(cross))
            .saturating_sub(padding.length(cross))
    });

    // Measure the content-box length.
    let content_length = widget.measure(ctx, props, axis, len_req, cross_length);

    // Add border and padding to the content-box length to return the border-box length.
    content_length.saturating_add(border_and_padding_length)
}

/// Resolves the [`LenDef`] of the provided `axis`.
///
/// Unless `Fixed`, this will result in a [`measure`] invocation.
///
/// [`measure`]: Widget::measure
fn resolve_len_def(
    widget: &mut dyn Widget,
    ctx: &mut MeasureCtx<'_>,
    props: &PropertiesRef<'_>,
    axis: Axis,
    len_def: LenDef,
    cross_length: Option<Length>,
) -> Length {
    let len_req = match len_def {
        LenDef::Fixed(val) => return val,
        LenDef::MinContent => LenReq::MinContent,
        LenDef::MaxContent => LenReq::MaxContent,
        LenDef::FitContent(space) => LenReq::FitContent(space),
    };

    let inputs = MeasurementInputs::new(axis, len_req, cross_length);
    let cached_result = ctx.widget_state.measurement_cache.get(&inputs);

    #[cfg(debug_assertions)]
    let result = {
        // With debug assertions enabled, we will always measure regardless of cache.
        let result = measure_border_box(widget, ctx, props, axis, len_req, cross_length);
        // If the cache did have the result, we verify that it matches.
        if let Some(cached_result) = cached_result {
            if cached_result != result {
                panic!(
                    "Widget '{}' {} measurement for {inputs:?} returned {result} \
                    but cache already had {cached_result}. Widget::measure needs \
                    to always return the same result for the same inputs. If some other data \
                    changed which influenced the results, you need to request layout!",
                    widget.short_type_name(),
                    ctx.widget_id(),
                );
            }
            return cached_result;
        }
        result
    };
    #[cfg(not(debug_assertions))]
    let result = {
        if let Some(cached_result) = cached_result {
            return cached_result;
        }
        measure_border_box(widget, ctx, props, axis, len_req, cross_length)
    };

    if ctx.cache_result {
        ctx.widget_state.measurement_cache.insert(inputs, result);
    }

    result
}

/// Resolves the widget's preferred border-box length on the given `axis`.
///
/// `auto_length` specifies the fallback behavior if a widget's dimension is [`Dim::Auto`].
///
/// # Panics
///
/// Panics if a dimension resolves to a non-finite or negative value
/// and debug assertions are enabled. This can happen if the involved numbers are huge,
/// e.g. a logical size of `f64::MAX` scaled by `1.5`.
///
/// [`Dim::Auto`]: crate::layout::Dim::Auto
pub(crate) fn resolve_length(
    global_state: &mut RenderRootState,
    property_arena: &PropertyArena,
    node: ArenaMut<'_, WidgetArenaNode>,
    auto_length: LenDef,
    context_size: LayoutSize,
    axis: Axis,
    cross_length: Option<Length>,
) -> Length {
    // Get the dimensions
    let class_set = &node.item.class_set;
    let cache = &mut node.item.state.property_cache;
    let widget = &mut *node.item.widget;
    let stack = property_arena.get(node.item.state.property_stack_id, widget.type_id());
    let props = PropertiesRef {
        local: &node.item.properties,
        default_map: property_arena
            .default_properties
            .for_widget(widget.type_id()),
        stack,
        class_set,
    };
    let dims = props.get::<Dimensions>(cache);

    // Resolve the dimension on the given axis
    let len_def = dims
        .dim(axis)
        .resolve(context_size.length(axis))
        .unwrap_or(auto_length);

    // Return immediately if we already have a fixed length
    if let LenDef::Fixed(length) = len_def {
        return length;
    }

    // Otherwise fall back to measurement
    let mut children = node.children;
    let mut ctx = MeasureCtx {
        global_state,
        widget_state: &mut node.item.state,
        children: children.reborrow_mut(),
        property_arena,
        auto_length,
        context_size,
        cache_result: true,
    };

    // Resolve the cross dimension in case it's fixed
    let cross_length = cross_length.or_else(|| {
        let cross = axis.cross();
        dims.dim(cross)
            .resolve(context_size.length(cross))
            .and_then(|cross_len_def| cross_len_def.fixed())
    });

    // Measure
    resolve_len_def(widget, &mut ctx, &props, axis, len_def, cross_length)
}

/// Resolves the widget's preferred border-box size.
///
/// The returned size will be finite, non-negative, and in logical pixels.
///
/// `auto_size` specifies the fallback behavior if a widget's dimension is [`Dim::Auto`].
///
/// # Panics
///
/// Panics if a dimension resolves to a non-finite or negative value
/// and debug assertions are enabled. This can happen if the involved numbers are huge,
/// e.g. a logical size of `f64::MAX` scaled by `1.5`.
///
/// [`Dim::Auto`]: crate::layout::Dim::Auto
pub(crate) fn resolve_size(
    global_state: &mut RenderRootState,
    property_arena: &PropertyArena,
    node: ArenaMut<'_, WidgetArenaNode>,
    auto_size: SizeDef,
    context_size: LayoutSize,
) -> Size {
    // Currently we only support the common horizontal-tb writing mode,
    // so the assignments are hardcoded here, but the rest of the function adapts.
    let (inline, block) = (Axis::Horizontal, Axis::Vertical);

    // Get the dimensions
    let class_set = &node.item.class_set;
    let cache = &mut node.item.state.property_cache;
    let widget = &mut *node.item.widget;
    let stack = property_arena.get(node.item.state.property_stack_id, widget.type_id());
    let props = PropertiesRef {
        local: &node.item.properties,
        default_map: property_arena
            .default_properties
            .for_widget(widget.type_id()),
        stack,
        class_set,
    };
    let dims = props.get::<Dimensions>(cache);

    // Resolve the dimensions
    let inline_auto = auto_size.dim(inline);
    let inline_def = dims
        .dim(inline)
        .resolve(context_size.length(inline))
        .unwrap_or(inline_auto);
    let block_auto = auto_size.dim(block);
    let block_def = dims
        .dim(block)
        .resolve(context_size.length(block))
        .unwrap_or(block_auto);

    // Return immediately if we already have a fixed size
    let inline_length = inline_def.fixed();
    let block_length = block_def.fixed();
    if let Some(inline_length) = inline_length
        && let Some(block_length) = block_length
    {
        return inline.pack_size(inline_length.get(), block_length.get());
    }

    // Otherwise fall back to measurement
    let mut children = node.children;
    let mut ctx = MeasureCtx {
        global_state,
        widget_state: &mut node.item.state,
        children: children.reborrow_mut(),
        property_arena,
        auto_length: inline_auto,
        context_size,
        cache_result: true,
    };

    let inline_length = inline_length.unwrap_or_else(|| {
        resolve_len_def(widget, &mut ctx, &props, inline, inline_def, block_length)
    });

    // Update the auto length
    ctx.auto_length = block_auto;

    // Even if the inline measurement couldn't cache, the block one might be able to.
    ctx.cache_result = true;

    let block_length = block_length.unwrap_or_else(|| {
        resolve_len_def(
            widget,
            &mut ctx,
            &props,
            block,
            block_def,
            Some(inline_length),
        )
    });

    inline.pack_size(inline_length.get(), block_length.get())
}

// --- MARK: COMPUTE BASELINES

/// Resolves the baselines the widget's [`layout`] would set at the given border-box `size`.
///
/// Returns the border-box size the widget would actually be given, expanded like
/// [`run_layout_on`] does to fit its borders and padding, and its `(first, last)` baselines
/// relative to the top of that border-box, or `None` if it would set none.
///
/// [`layout`]: Widget::layout
pub(crate) fn resolve_baselines(
    global_state: &mut RenderRootState,
    property_arena: &PropertyArena,
    node: ArenaMut<'_, WidgetArenaNode>,
    size: Size,
) -> (Size, Option<(f64, f64)>) {
    let size = Size::new(
        size.width.sanitize("baseline border-box size width"),
        size.height.sanitize("baseline border-box size height"),
    );

    let class_set = &node.item.class_set;
    let cache = &mut node.item.state.property_cache;
    let widget = &mut *node.item.widget;
    let stack = property_arena.get(node.item.state.property_stack_id, widget.type_id());
    let props = PropertiesRef {
        local: &node.item.properties,
        default_map: property_arena
            .default_properties
            .for_widget(widget.type_id()),
        stack,
        class_set,
    };
    let (border, padding) = props
        .get::<BorderWidth>(cache)
        .snapped_with_padding(props.get::<Padding>(cache), global_state.scale_factor);

    let border_box_size = padding.size_up(border.size_up(Size::ZERO)).max(size);
    if let Some(baselines) = node
        .item
        .state
        .measurement_cache
        .get_baselines(border_box_size)
    {
        return (border_box_size, baselines);
    }

    let border_box_insets = padding.insets_up(border.insets_up(Insets::ZERO));
    let content_box_size = padding.size_down(border.size_down(border_box_size));

    let mut children = node.children;
    let mut ctx = MeasureCtx {
        global_state,
        widget_state: &mut node.item.state,
        children: children.reborrow_mut(),
        property_arena,
        auto_length: LenDef::Fixed(content_box_size.height.px()),
        context_size: content_box_size.into(),
        cache_result: true,
    };
    let baselines = widget
        .measure_baselines(&mut ctx, &props, content_box_size)
        .map(|(first, last)| (first + border_box_insets.y0, last + border_box_insets.y0));
    // Unlike a length, the answer depends on nothing but the size, which is the cache key,
    // so it is cached even when the widget read its context.
    node.item
        .state
        .measurement_cache
        .insert_baselines(border_box_size, baselines);

    (border_box_size, baselines)
}

/// Checks the baselines `layout` set against any that were measured at the same size,
/// as a parent's measurement may have relied on them.
#[cfg(debug_assertions)]
fn check_measured_baselines(widget: &dyn Widget, state: &mut WidgetState) {
    let Some(measured) = state
        .measurement_cache
        .peek_baselines(state.layout_border_box_size)
    else {
        return;
    };
    let laid_out =
        (!state.first_baseline.is_nan()).then_some((state.first_baseline, state.last_baseline));
    match (measured, laid_out) {
        (Some(measured), Some(laid_out))
            if (measured.0 - laid_out.0).abs() < 1e-6 && (measured.1 - laid_out.1).abs() < 1e-6 => {
        }
        (None, None) => {}
        // Once per widget: a widget that doesn't measure its baselines doesn't on any relayout.
        (None, Some(laid_out)) => {
            if !state.warned_unmeasured_baselines {
                state.warned_unmeasured_baselines = true;
                tracing::warn!(
                    "Widget '{}' {} set baselines {laid_out:?} in layout but measured none at the \
                    same size, so a baseline-aligned parent sized it by its bottom edge. \
                    Implement Widget::measure_baselines.",
                    widget.short_type_name(),
                    state.id,
                );
            }
        }
        (measured, laid_out) => {
            debug_panic!(
                "Widget '{}' {} measured baselines {measured:?} at border-box size {} \
                but its layout set {laid_out:?}. Widget::measure_baselines needs to \
                return what layout will set at the same size.",
                widget.short_type_name(),
                state.id,
                state.layout_border_box_size,
            );
        }
    }
}

// --- MARK: RUN LAYOUT
/// Run [`Widget::layout`] method on the given widget.
/// This will be called by [`LayoutCtx::run_layout`], which is itself called in the parent widget's `layout`.
///
/// The provided `size` will be the given widget's chosen border-box size.
///
/// If the chosen border-box `size` is smaller than what is required to fit the widget's
/// borders and padding, then the `size` will be expanded to meet those constraints.
///
/// The provided `size` must be finite, non-negative, and in logical pixels.
/// Non-finite or negative length will fall back to zero with a logged warning.
///
/// # Panics
///
/// Panics if `size` is non-finite or negative and debug assertions are enabled.
///
/// [`Widget::layout`]: crate::core::Widget::layout
pub(crate) fn run_layout_on(
    global_state: &mut RenderRootState,
    property_arena: &PropertyArena,
    node: ArenaMut<'_, WidgetArenaNode>,
    chosen_size: Size,
) {
    // Ensure the chosen size is sanitized.
    let chosen_size = Size::new(
        chosen_size.width.sanitize("chosen border-box size width"),
        chosen_size.height.sanitize("chosen border-box size height"),
    );

    let mut children = node.children;
    let widget = &mut *node.item.widget;
    let state = &mut node.item.state;
    let properties = &mut node.item.properties;
    let class_set = &node.item.class_set;
    let id = state.id;
    let trace = global_state.trace.layout;
    let _span = enter_span_if(trace, state);

    // This checks reads `is_explicitly_stashed` instead of `is_stashed` because the latter may be outdated.
    // A widget's `is_explicitly_stashed` flag is controlled by its direct parent.
    // The parent may set this flag during layout, in which case it should avoid calling `run_layout`.
    // Note that, because this check exits before recursing, `run_layout` can only ever be
    // reached for a widget whose parent is not stashed, which means `is_explicitly_stashed`
    // being false is sufficient to know the widget is non-stashed.
    if state.is_explicitly_stashed {
        debug_panic!(
            "Error in '{}' {}: trying to compute layout of stashed widget.",
            widget.short_type_name(),
            id,
        );
        state.layout_origin = Point::ZERO;
        state.origin = Point::ZERO;
        state.end_point = Point::ZERO;
        state.layout_border_box_size = Size::ZERO;
        return;
    }

    let stack = property_arena.get(state.property_stack_id, widget.type_id());
    let props = PropertiesRef {
        local: properties,
        default_map: property_arena
            .default_properties
            .for_widget(widget.type_id()),
        stack,
        class_set,
    };

    let cache = &mut state.property_cache;
    let (border_width, padding) = props
        .get::<BorderWidth>(cache)
        .snapped_with_padding(props.get::<Padding>(cache), global_state.scale_factor);

    // Force the border-box size to be large enough to actually contain the border and padding.
    let minimum_size = Size::ZERO;
    let minimum_size = border_width.size_up(minimum_size);
    let minimum_size = padding.size_up(minimum_size);
    let border_box_size = minimum_size.max(chosen_size);

    if !state.needs_layout() && state.layout_border_box_size == border_box_size {
        // We reset this to false to mark that the current widget has been visited.
        state.request_layout = false;
        return;
    }
    state.layout_border_box_size = border_box_size;

    // TODO - Not everything that has been re-laid out needs to be repainted.
    state.needs_paint = true;
    state.needs_compose = true;
    state.needs_accessibility = true;
    state.request_pre_paint = true;
    state.request_paint = true;
    state.request_post_paint = true;
    state.request_compose = true;
    state.request_accessibility = true;

    if trace {
        trace!(
            "Computing layout with border-box size {:?}",
            border_box_size
        );
    }

    // Again, this block reads `is_explicitly_stashed` instead of `is_stashed` because the latter
    // may be outdated if layout code has called `set_stashed`.
    let mut children_ids = ChildrenIds::new();
    if cfg!(debug_assertions) {
        children_ids = widget.children_ids();

        // We forcefully set request_layout to true for all children.
        // This is used below to check that widget.layout(..) visited all of them.
        for child_id in widget.children_ids() {
            let child_state = &mut children.item_mut(child_id).unwrap().item.state;
            if !child_state.is_explicitly_stashed {
                child_state.request_layout = true;
            }
        }
    }

    state.paint_box_insets = Insets::ZERO;

    // Compute the insets for deriving the content-box from the border-box
    let border_box_insets = border_width.insets_up(Insets::ZERO);
    let border_box_insets = padding.insets_up(border_box_insets);
    state.border_box_insets = border_box_insets;

    // Compute the content-box size
    let content_box_size = border_width.size_down(border_box_size);
    let content_box_size = padding.size_down(content_box_size);

    let mut ctx = LayoutCtx {
        global_state,
        widget_state: state,
        children: children.reborrow_mut(),
        property_arena,
    };

    // Run the widget's layout
    widget.layout(&mut ctx, &props, content_box_size);

    // If children are stashed, the layout pass will not recurse over them.
    // We reset need_layout and request_layout to false directly instead.
    //
    // See the notes about `is_explicitly_stashed` above.
    let mut has_snap_areas = state.is_snap_area;
    let include_children = state.layout_clip_path.is_none();
    recurse_on_children(id, widget, children.reborrow_mut(), |node| {
        if node.item.state.is_explicitly_stashed {
            clear_layout_flags(node);
        } else if include_children {
            has_snap_areas |= node.item.state.has_snap_areas;
        }
    });
    state.has_snap_areas = has_snap_areas;

    // Make sure the paint insets cover the shadow insets
    let shadow = props.get::<BoxShadow>(&mut state.property_cache);
    if shadow.is_visible() {
        let shadow_insets = shadow.get_insets();
        state.paint_box_insets = Insets {
            x0: state.paint_box_insets.x0.max(shadow_insets.x0),
            y0: state.paint_box_insets.y0.max(shadow_insets.y0),
            x1: state.paint_box_insets.x1.max(shadow_insets.x1),
            y1: state.paint_box_insets.y1.max(shadow_insets.y1),
        };
    }

    if trace {
        trace!(
            "Computed layout: border-box={}, first_baseline={}, last_baseline={} insets={:?}",
            border_box_size, state.first_baseline, state.last_baseline, state.paint_box_insets,
        );
    }

    #[cfg(debug_assertions)]
    check_measured_baselines(widget, state);

    state.request_layout = false;
    state.set_needs_layout(false);
    state.is_expecting_place_child_call = true;

    #[cfg(debug_assertions)]
    {
        let name = widget.short_type_name();
        for child_id in widget.children_ids() {
            let child_state = &mut children.item_mut(child_id).unwrap().item.state;

            if child_state.is_explicitly_stashed {
                // Above, we forcefully set `request_layout` for unstashed children, but children
                // may have become stashed in the meantime. Unset the flag for them.
                child_state.request_layout = false;
                continue;
            }

            if child_state.request_layout {
                debug_panic!(
                    "Error in '{}' {}: LayoutCtx::run_layout() was not called with child widget '{}' {}.",
                    name,
                    id,
                    child_state.widget_name,
                    child_state.id,
                );
            }

            if child_state.is_expecting_place_child_call {
                debug_panic!(
                    "Error in '{}' {}: LayoutCtx::place_child() was not called with child widget '{}' {}.",
                    name,
                    id,
                    child_state.widget_name,
                    child_state.id,
                );
            }
        }

        let new_children_ids = widget.children_ids();
        if children_ids != new_children_ids && !state.children_changed {
            debug_panic!(
                "Error in '{}' {}: children changed during layout pass",
                name,
                id,
            );
        }
    }
}

// --- MARK: CLEAR LAYOUT
// This function is called on stashed widgets and their children
// to set all layout flags to false.
fn clear_layout_flags(node: ArenaMut<'_, WidgetArenaNode>) {
    let children = node.children;
    let widget = &mut *node.item.widget;
    let state = &mut node.item.state;
    let id = state.id;

    // If `needs_layout` is false, no descendant has layout flags set.
    if !state.needs_layout() {
        return;
    }

    state.set_needs_layout(false);
    state.request_layout = false;

    recurse_on_children(id, widget, children, |node| {
        clear_layout_flags(node);
    });
}

// --- MARK: PLACE WIDGET
/// Places the child at `origin` in its parent's border-box coordinate space.
///
/// Compose aligns the child to device pixels, once it is known where the parent is.
/// Until then it is aligned for where the parent was.
pub(crate) fn place_widget(child_state: &mut WidgetState, origin: Point, grid: PixelGrid) {
    if origin != child_state.layout_origin {
        child_state.layout_origin = origin;
        // Even if the child stays on the same pixel, its descendants may not.
        child_state.transform_changed = true;
        child_state.needs_compose = true;
    }
    child_state.align(grid);

    child_state.is_expecting_place_child_call = false;
}

// --- MARK: ROOT
/// See the [passes documentation](crate::doc::pass_system#layout-pass).
pub(crate) fn run_layout_pass(root: &mut RenderRoot) {
    if !root.root_state().needs_layout() {
        return;
    }

    let _span = info_span!("layout").entered();
    root.global_state.needs_pointer_pass = true;

    let window_size = root.get_kurbo_size();
    let mut root_node = root.widget_arena.get_node_mut(root.root_id());
    let root_node_size = match root.global_state.size_policy {
        WindowSizePolicy::User => resolve_size(
            &mut root.global_state,
            &root.property_arena,
            root_node.reborrow_mut(),
            SizeDef::fixed(window_size),
            window_size.into(),
        ),
        WindowSizePolicy::Content => resolve_size(
            &mut root.global_state,
            &root.property_arena,
            root_node.reborrow_mut(),
            SizeDef::MAX,
            LayoutSize::NONE,
        ),
    };

    run_layout_on(
        &mut root.global_state,
        &root.property_arena,
        root_node.reborrow_mut(),
        root_node_size,
    );
    place_widget(
        &mut root_node.item.state,
        Point::ORIGIN,
        PixelGrid::new(root.global_state.scale_factor),
    );

    if let WindowSizePolicy::Content = root.global_state.size_policy {
        // We use the aligned border-box size, which means that transforms won't affect window size.
        let size = root_node.item.state.border_box().size();
        let new_size =
            LogicalSize::new(size.width, size.height).to_physical(root.global_state.scale_factor);
        if root.global_state.size != new_size {
            root.global_state.size = new_size;
            root.global_state
                .emit_signal(RenderRootSignal::SetSize(new_size));
        }
    }
}
