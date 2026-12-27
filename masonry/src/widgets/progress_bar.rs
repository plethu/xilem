// Copyright 2019 the Xilem Authors and the Druid Authors
// SPDX-License-Identifier: Apache-2.0

use std::any::TypeId;

use accesskit::{Node, Role};
use include_doc_path::include_doc_path;
use tracing::{Span, trace_span};

use crate::core::{
    AccessCtx, ArcStr, ChildrenIds, LayoutCtx, MeasureCtx, NoAction, PaintCtx, PrePaintProps,
    PropertiesMut, PropertiesRef, Property, RegisterCtx, Update, UpdateCtx, Widget, WidgetId,
    WidgetMut, WidgetPod, paint_background, paint_border, paint_box_shadow,
};
use crate::imaging::Painter;
use crate::kurbo::{Axis, Size};
use crate::layout::{LayoutSize, LenReq, Length, SizeDef};
use crate::peniko::{Color, Gradient};
use crate::properties::{BarColor, BorderColor, BorderWidth, CornerRadius, LineBreaking};
use crate::theme;
use crate::widgets::Label;

// TODO - NaN probably shouldn't be a meaningful value in our API.

/// A progress bar.
///
#[doc = concat!(
    "![25% progress bar](",
    include_doc_path!("screenshots/progress_bar_25_percent.png"),
    ")",
)]
pub struct ProgressBar {
    /// A value in the range `[0, 1]` inclusive, where 0 is 0% and 1 is 100% complete.
    ///
    /// `None` variant can be used to show a progress bar without a percentage.
    /// It is also used if an invalid float (outside of [0, 1]) is passed.
    progress: Option<f64>,
    label: Option<WidgetPod<Label>>,
    accessible_value_text: Option<ArcStr>,
}

// --- MARK: BUILDERS
impl ProgressBar {
    /// Creates a new `ProgressBar`.
    ///
    /// The progress value will be clamped to [0, 1].
    ///
    /// A `None` value (or NaN) will show an indeterminate progress bar.
    pub fn new(progress: Option<f64>) -> Self {
        let progress = clamp_progress(progress);
        Self {
            progress,
            label: Some(Self::label(progress)),
            accessible_value_text: None,
        }
    }

    /// Sets the progress as assistive technology says it, such as "3 of 12 chapters", in place
    /// of the bare number, which is still reported.
    ///
    /// The bar doesn't know what the text means, so it keeps it when the progress changes.
    /// Set the text again along with the progress.
    ///
    /// See [`Slider::with_accessible_value_text`](crate::widgets::Slider::with_accessible_value_text)
    /// for the platforms that speak it.
    pub fn with_accessible_value_text(mut self, text: impl Into<ArcStr>) -> Self {
        self.accessible_value_text = Some(text.into());
        self
    }

    /// Sets whether the percentage is written on the bar, as it is by default.
    ///
    /// Without it, the bar can be thinner than a line of text. Give it a height with
    /// [`Dimensions`](crate::properties::Dimensions).
    pub fn with_label_shown(mut self, shown: bool) -> Self {
        self.label = shown.then(|| Self::label(self.progress));
        self
    }
}

// --- MARK: METHODS
impl ProgressBar {
    fn label(progress: Option<f64>) -> WidgetPod<Label> {
        Label::new(Self::value(progress))
            .prepare()
            .with_props(LineBreaking::Overflow)
            .to_pod()
    }

    fn value_accessibility(&self) -> Box<str> {
        if let Some(value) = self.progress {
            format!("{:.0}%", value * 100.).into()
        } else {
            "progress unspecified".into()
        }
    }

    fn value(progress: Option<f64>) -> ArcStr {
        if let Some(value) = progress {
            format!("{:.0}%", value * 100.).into()
        } else {
            "".into()
        }
    }
}

// --- MARK: WIDGETMUT
impl ProgressBar {
    /// Sets the progress displayed by the bar.
    ///
    /// The progress value will be clamped to [0, 1].
    ///
    /// A `None` value (or NaN) will show an indeterminate progress bar.
    ///
    /// If there is an accessible value text, set that as well, with
    /// [`set_accessible_value_text`](Self::set_accessible_value_text).
    pub fn set_progress(this: &mut WidgetMut<'_, Self>, progress: Option<f64>) {
        let progress = clamp_progress(progress);
        let progress_changed = this.widget.progress != progress;
        if progress_changed {
            this.widget.progress = progress;
            if let Some(label) = &mut this.widget.label {
                let mut label = this.ctx.get_mut(label);
                Label::set_text(&mut label, Self::value(progress));
            }
        }
        this.ctx.request_layout();
        this.ctx.request_render();
    }

    /// Sets or removes the progress as assistive technology says it.
    ///
    /// See [`with_accessible_value_text`](Self::with_accessible_value_text).
    pub fn set_accessible_value_text(
        this: &mut WidgetMut<'_, Self>,
        text: Option<impl Into<ArcStr>>,
    ) {
        this.widget.accessible_value_text = text.map(Into::into);
        this.ctx.request_accessibility_update();
    }

    /// Sets whether the percentage is written on the bar.
    ///
    /// See [`with_label_shown`](Self::with_label_shown).
    pub fn set_label_shown(this: &mut WidgetMut<'_, Self>, shown: bool) {
        match this.widget.label.take() {
            Some(label) if shown => this.widget.label = Some(label),
            Some(label) => this.ctx.remove_child(label),
            None if shown => {
                this.widget.label = Some(Self::label(this.widget.progress));
                this.ctx.children_changed();
            }
            None => {}
        }
    }
}

/// Helper to ensure progress is either a number between [0, 1] inclusive, or `None`.
///
/// NaNs are converted to `None`.
fn clamp_progress(progress: Option<f64>) -> Option<f64> {
    let progress = progress?;
    if progress.is_nan() {
        None
    } else {
        Some(progress.clamp(0., 1.))
    }
}

// --- MARK: IMPL WIDGET
impl Widget for ProgressBar {
    type Action = NoAction;

    fn register_children(&mut self, ctx: &mut RegisterCtx<'_>) {
        if let Some(label) = &mut self.label {
            ctx.register_child(label);
        }
    }

    fn property_changed(&mut self, ctx: &mut UpdateCtx<'_>, property_type: TypeId) {
        if BarColor::matches(property_type)
            || BorderWidth::matches(property_type)
            || BorderColor::matches(property_type)
            || CornerRadius::matches(property_type)
        {
            ctx.request_paint_only();
        }
    }

    fn update(
        &mut self,
        _ctx: &mut UpdateCtx<'_>,
        _props: &mut PropertiesMut<'_>,
        _event: &Update,
    ) {
    }

    fn measure(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        axis: Axis,
        len_req: LenReq,
        cross_length: Option<Length>,
    ) -> Length {
        // TODO: Move this to theme?
        const DEFAULT_WIDTH: Length = Length::const_px(400.);

        let potential_length = match axis {
            Axis::Horizontal => match len_req {
                LenReq::MinContent | LenReq::MaxContent => DEFAULT_WIDTH,
                LenReq::FitContent(space) => space,
            },
            Axis::Vertical => theme::BASIC_WIDGET_HEIGHT,
        };

        let Some(label) = &mut self.label else {
            return potential_length;
        };
        let auto_length = len_req.into();
        let context_size = LayoutSize::maybe(axis.cross(), cross_length);
        let label_length = ctx.compute_length(label, auto_length, context_size, axis, cross_length);

        // Make sure we always report a length big enough to fit our painting
        potential_length.max(label_length)
    }

    fn measure_baselines(
        &mut self,
        ctx: &mut MeasureCtx<'_>,
        _props: &PropertiesRef<'_>,
        size: Size,
    ) -> Option<(f64, f64)> {
        let label = self.label.as_mut()?;
        let child_size = ctx.compute_size(label, SizeDef::fit(size), size.into());
        let child_origin = ((size - child_size).to_vec2() * 0.5).to_point();
        Some(ctx.derived_baselines(label, child_size, child_origin))
    }

    fn layout(&mut self, ctx: &mut LayoutCtx<'_>, _props: &PropertiesRef<'_>, size: Size) {
        let Some(label) = &mut self.label else {
            ctx.clear_baselines();
            return;
        };
        let label_size = ctx.compute_size(label, SizeDef::fit(size), size.into());
        ctx.run_layout(label, label_size);

        let child_origin = ((size - label_size).to_vec2() * 0.5).to_point();
        ctx.place_child(label, child_origin);

        ctx.derive_baselines(label);
    }

    fn pre_paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let bbox = ctx.border_box();
        let p = PrePaintProps::fetch(ctx, props);

        paint_box_shadow(painter, bbox, p.box_shadow, p.corner_radius);
        paint_background(
            painter,
            bbox,
            p.background,
            &p.border_width,
            p.corner_radius,
        );
        // We need to delay painting the border until after we paint the filled bar area.
    }

    fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        props: &PropertiesRef<'_>,
        painter: &mut Painter<'_>,
    ) {
        let border_box = ctx.border_box();
        let scale_factor = ctx.scale_factor();
        let cache = ctx.property_cache();
        let border_width = props.get::<BorderWidth>(cache).snapped(scale_factor);
        let corner_radius = *props.get::<CornerRadius>(cache);
        let border_color = *props.get::<BorderColor>(cache);

        let progress = self.progress.unwrap_or(1.);
        if progress > 0. {
            // The bar width is without the borders.
            let bar_width = border_box.width() - 2. * border_width.width.get();
            if bar_width > 0. {
                let bar_color = props.get::<BarColor>(cache).0;
                // Paint with a gradient so we get a straight line slice of the rounded rect.
                let gradient = Gradient::new_linear((0., 0.), (bar_width, 0.)).with_stops([
                    (0., bar_color),
                    (progress as f32, bar_color),
                    (progress as f32, Color::TRANSPARENT),
                    (1., Color::TRANSPARENT),
                ]);

                // Currently bg_rect() gives a rect without borders, so we can use it.
                // However in the future when bg_rect() gets expanded to include borders,
                // we'll need to create a special sans-border rect for this fill.
                let bg_rect = border_width.bg_rect(border_box, &corner_radius);

                painter.fill(bg_rect, &gradient).draw();
            }
        }

        paint_border(
            painter,
            border_box,
            &border_color,
            &border_width,
            &corner_radius,
        );
    }

    fn accessibility_role(&self) -> Role {
        Role::ProgressIndicator
    }

    fn accessibility(
        &mut self,
        _ctx: &mut AccessCtx<'_>,
        _props: &PropertiesRef<'_>,
        node: &mut Node,
    ) {
        node.set_min_numeric_value(0.0);
        node.set_max_numeric_value(1.0);
        if let Some(value) = self.progress {
            node.set_numeric_value(value);
        }
        if let Some(text) = &self.accessible_value_text {
            node.set_value(&**text);
        }
    }

    fn children_ids(&self) -> ChildrenIds {
        self.label.iter().map(|label| label.id()).collect()
    }

    fn make_trace_span(&self, id: WidgetId) -> Span {
        trace_span!("ProgressBar", id = id.trace())
    }

    fn get_debug_text(&self) -> Option<String> {
        Some(self.value_accessibility().into())
    }
}

// --- MARK: TESTS
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{NewWidget, PropertySet, WidgetTag};
    use crate::layout::AsUnit;
    use crate::palette;
    use crate::properties::types::CrossAxisAlignment;
    use crate::properties::{BorderColor, CornerRadius, Dimensions};
    use crate::testing::{TestHarness, assert_render_snapshot};
    use crate::theme::test_property_set;
    use crate::widgets::Flex;

    #[test]
    fn indeterminate_progressbar() {
        let widget = NewWidget::new(ProgressBar::new(None));

        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (150, 60));

        assert_render_snapshot!(harness, "progress_bar_indeterminate");
    }

    #[test]
    fn _5_percent_styled_progressbar() {
        let widget = ProgressBar::new(Some(0.05)).prepare().with_props((
            CornerRadius::all(50.px()),
            BorderWidth::all(10.px()),
            BorderColor::new(palette::css::PINK),
        ));
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (150, 60));

        assert_render_snapshot!(harness, "progress_bar_5_percent_styled");
    }

    #[test]
    fn _95_percent_styled_progressbar() {
        let widget = ProgressBar::new(Some(0.95)).prepare().with_props((
            CornerRadius::all(50.px()),
            BorderWidth::all(10.px()),
            BorderColor::new(palette::css::PINK),
        ));
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (150, 60));

        assert_render_snapshot!(harness, "progress_bar_95_percent_styled");
    }

    #[test]
    fn _0_percent_progressbar() {
        let widget = NewWidget::new(ProgressBar::new(Some(0.)));
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (150, 60));

        assert_render_snapshot!(harness, "progress_bar_0_percent");
    }

    #[test]
    fn _25_percent_progressbar() {
        let widget = NewWidget::new(ProgressBar::new(Some(0.25)));
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (150, 60));

        assert_render_snapshot!(harness, "progress_bar_25_percent");
    }

    #[test]
    fn _50_percent_progressbar() {
        let widget = NewWidget::new(ProgressBar::new(Some(0.5)));
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (150, 60));

        assert_render_snapshot!(harness, "progress_bar_50_percent");
    }

    #[test]
    fn _75_percent_progressbar() {
        let widget = NewWidget::new(ProgressBar::new(Some(0.75)));
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (150, 60));

        assert_render_snapshot!(harness, "progress_bar_75_percent");
    }

    #[test]
    fn _100_percent_progressbar() {
        let widget = NewWidget::new(ProgressBar::new(Some(1.)));
        let mut harness = TestHarness::create_with_size(test_property_set(), widget, (150, 60));

        assert_render_snapshot!(harness, "progress_bar_100_percent");
    }

    #[test]
    fn thin_progressbar_without_label() {
        let bar = ProgressBar::new(Some(0.5))
            .with_label_shown(false)
            .prepare()
            .with_props((Dimensions::height(8.px()), CornerRadius::all(4.px())));
        let column = Flex::column().with_fixed(bar).prepare();
        let mut harness = TestHarness::create_with_size(test_property_set(), column, (150, 60));

        assert_render_snapshot!(harness, "progress_bar_without_label");
    }

    #[test]
    fn set_label_shown_matches_a_new_bar() {
        for shown in [false, true] {
            let create = |bar: ProgressBar| {
                TestHarness::create_with_size(test_property_set(), bar.prepare(), (60, 20))
            };
            let new = ProgressBar::new(Some(0.5));
            let mut expected = create(new.with_label_shown(shown));

            let mut harness = create(ProgressBar::new(Some(0.5)).with_label_shown(!shown));
            harness.edit_root_widget(|mut bar| ProgressBar::set_label_shown(&mut bar, shown));

            assert!(harness.render() == expected.render());
            let children = harness.root_widget().children().len();
            assert_eq!(children, usize::from(shown));
        }
    }

    #[test]
    fn a_bar_without_label_sits_on_the_baseline() {
        const BAR: WidgetTag<ProgressBar> = WidgetTag::named("bar");

        let create = |shown| {
            let bar = ProgressBar::new(Some(0.5))
                .with_label_shown(shown)
                .prepare()
                .with_props(Dimensions::fixed(60.px(), 8.px()));
            let row = Flex::row()
                .cross_axis_alignment(CrossAxisAlignment::FirstBaseline)
                .with_fixed(Label::new("Loading").prepare())
                .with_fixed(bar.with_tag(BAR));
            TestHarness::create_with_size(test_property_set(), row.prepare(), (150, 60))
        };
        let place = |harness: &TestHarness<Flex>| harness.get_widget(BAR).ctx().bounding_box();

        let (expected, mut harness) = (create(false), create(true));
        assert_ne!(place(&harness), place(&expected));
        harness.edit_widget(BAR, |mut bar| ProgressBar::set_label_shown(&mut bar, false));
        assert_eq!(place(&harness), place(&expected));
    }

    #[test]
    fn accessible_value_text_stands_beside_the_number() {
        let bar = ProgressBar::new(Some(0.25)).with_accessible_value_text("3 of 12 chapters");
        let mut harness =
            TestHarness::create_with_size(test_property_set(), bar.prepare(), (150, 60));
        let bar_tag = harness.root_tag();
        let _ = harness.render();

        let node = harness.access_node(bar_tag).unwrap();
        assert_eq!(node.value().as_deref(), Some("3 of 12 chapters"));
        assert_eq!(node.numeric_value(), Some(0.25));

        harness.edit_root_widget(|mut bar| {
            ProgressBar::set_accessible_value_text(&mut bar, None::<ArcStr>);
        });
        let _ = harness.render();
        let node = harness.access_node(bar_tag).unwrap();
        assert_eq!(node.value(), None);
        assert_eq!(node.numeric_value(), Some(0.25));
    }

    #[test]
    fn edit_progressbar() {
        let image_1 = {
            let bar = ProgressBar::new(Some(0.5))
                .prepare()
                .with_props(PropertySet::new().with(BarColor(palette::css::PURPLE)));

            let mut harness = TestHarness::create_with_size(test_property_set(), bar, (60, 20));

            harness.render()
        };

        let image_2 = {
            let bar = NewWidget::new(ProgressBar::new(None));

            let mut harness = TestHarness::create_with_size(test_property_set(), bar, (60, 20));

            harness.edit_root_widget(|mut bar| {
                ProgressBar::set_progress(&mut bar, Some(0.5));
                bar.insert_prop(BarColor(palette::css::PURPLE));
            });

            harness.render()
        };

        // We don't use assert_eq because we don't want rich assert
        assert!(image_1 == image_2);
    }
}
