// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use crate::core::{
    CollectionWidget, DefaultProperties, FromDynWidget, NewWidget, Property, PropertyStack,
    Selector, UsesProperty, Widget, WidgetTag,
};
use crate::kurbo::{Point, Rect};
use crate::layout::{AsUnit, Length};
use crate::palette::css::{BLUE, GOLD, GRAY, LIGHT_BLUE};
use crate::peniko::Color;
use crate::properties::types::CrossAxisAlignment;
use crate::properties::{
    Background, BorderColor, BorderWidth, ContentColor, Dimensions, Gap, LineBreaking, ObjectFit,
    Outline, Padding,
};
use crate::testing::{TestHarness, TestHarnessParams, assert_render_snapshot};
use crate::tests::{assert_rect_approx_eq, has_pixels};
use crate::theme::test_property_set;
use crate::widgets::{
    Button, Checkbox, CollapsePanel, Flex, Label, Portal, RadioButton, RadioGroup, SizedBox,
    Slider, Switch, VirtualScroll,
};

#[test]
fn widget_new_properties() {
    let widget = Button::with_text("").prepare();

    // Set Dimensions, Gap, ContentColor to some values.
    let widget = widget
        .with_props(Dimensions::STRETCH)
        .with_props(Gap::new(10.px()))
        .with_props(ContentColor::new(BLUE));

    let props = &widget.properties;
    assert_eq!(props.get::<Dimensions>(), Some(&Dimensions::STRETCH));
    assert_eq!(props.get::<Gap>(), Some(&Gap::new(10.px())));
    assert_eq!(props.get::<ContentColor>(), Some(&ContentColor::new(BLUE)));

    // Override Dimensions and Gap but not ContentColor.
    let widget = widget.with_props((Dimensions::MIN, Gap::ZERO));

    let props = &widget.properties;
    assert_eq!(props.get::<Dimensions>(), Some(&Dimensions::MIN));
    assert_eq!(props.get::<Gap>(), Some(&Gap::ZERO));
    assert_eq!(props.get::<ContentColor>(), Some(&ContentColor::new(BLUE)));
}

#[test]
fn object_fit_affine_stretch_maps_rect_to_rect() {
    let container = Rect::new(10., -20., 110., 30.);
    let content = Rect::new(-5., 10., 15., 20.);

    let transform = ObjectFit::Stretch.affine(container, content);

    assert_rect_approx_eq(
        "transformed",
        transform.transform_rect_bbox(content),
        container,
    );
}

#[test]
fn object_fit_affine_contain_handles_negative_origins() {
    let container = Rect::new(-30., -20., 70., 30.);
    let content = Rect::new(-10., -5., 10., 15.);

    let transform = ObjectFit::Contain.affine(container, content);

    assert_rect_approx_eq(
        "transformed",
        transform.transform_rect_bbox(content),
        Rect::new(-5., -20., 45., 30.),
    );
}

#[test]
fn an_outline_can_be_set_and_is_painted_on_whole_pixels() {
    fn check<W: Widget + FromDynWidget + UsesProperty<Outline>>(control: W) {
        let tag = WidgetTag::unique();
        let control = control.prepare().with_tag(tag);
        let root = RadioGroup::new(Flex::column().with_fixed(control).prepare()).prepare();
        let root = root.with_props(Padding::all(10.px()));
        let params = TestHarnessParams::default()
            .with_size((140, 60))
            .with_scale(1.25);
        let mut harness = TestHarness::create_with(test_property_set(), root, params);
        let without = harness.render();

        let mut render_with = |width: Length| {
            harness.edit_widget(tag, |mut control| {
                control.insert_prop(Outline::Line {
                    width,
                    radius: 0.px(),
                    color: GOLD,
                });
            });
            harness.render()
        };
        let with = render_with(2.px());
        let mut painted = with
            .pixels()
            .zip(without.pixels())
            .filter(|(new, old)| new != old)
            .map(|(new, _)| new.0)
            .peekable();
        assert!(painted.peek().is_some() || !has_pixels());
        assert!(painted.all(|pixel| pixel == GOLD.to_rgba8().to_u8_array()));

        assert!(render_with(0.px()) == without);
    }

    check(Checkbox::new(true, "Checkbox"));
    check(RadioButton::new(true, "Radio"));
    check(Slider::new(0., 1., 0.5));
    check(Switch::new(true));
}

#[test]
fn choice_controls_have_an_outline_of_their_own_for_each_state() {
    fn states() -> PropertyStack {
        let hovered = Outline::Line {
            width: 1.px(),
            radius: 4.px(),
            color: LIGHT_BLUE,
        };
        let focused = Outline::Line {
            width: 4.px(),
            radius: 8.px(),
            color: GOLD,
        };
        let disabled = Outline::Line {
            width: 1.px(),
            radius: 0.px(),
            color: GRAY,
        };
        let mut stack = PropertyStack::new();
        stack.push_layer(Selector::new().with_hovered(true), hovered);
        stack.push_layer(Selector::new().with_focused(true), focused);
        stack.push_layer(Selector::new().with_disabled(true), disabled);
        stack
    }
    let mut default_properties = test_property_set();
    default_properties.insert_stack::<Checkbox>(states());
    default_properties.insert_stack::<RadioButton>(states());
    default_properties.insert_stack::<Slider>(states());

    let (checkbox, radio, slider) = (
        WidgetTag::unique(),
        WidgetTag::unique(),
        WidgetTag::unique(),
    );
    let column = Flex::column()
        .with_fixed(Checkbox::new(true, "Checkbox").prepare().with_tag(checkbox))
        .with_fixed(RadioButton::new(true, "Radio").prepare().with_tag(radio))
        .with_fixed(Slider::new(0., 1., 0.5).prepare().with_tag(slider))
        .prepare()
        .with_props(Padding::all(10.px()));
    let root = RadioGroup::new(column).prepare();
    let mut harness = TestHarness::create_with_size(default_properties, root, (140, 120));

    harness.mouse_move_to(checkbox);
    harness.focus_on(radio);
    assert_render_snapshot!(harness, "outline_checkbox_hovered_radio_focused");

    harness.mouse_move_to(radio);
    harness.focus_on(slider);
    assert_render_snapshot!(harness, "outline_radio_hovered_slider_focused");

    harness.mouse_move_to(slider);
    harness.focus_on(checkbox);
    assert_render_snapshot!(harness, "outline_slider_hovered_checkbox_focused");

    harness.edit_widget(checkbox, |mut checkbox| checkbox.ctx.set_disabled(true));
    harness.edit_widget(radio, |mut radio| radio.ctx.set_disabled(true));
    harness.edit_widget(slider, |mut slider| slider.ctx.set_disabled(true));
    assert_render_snapshot!(harness, "outline_all_disabled");

    harness.edit_widget(checkbox, |mut checkbox| {
        checkbox.insert_prop(Outline::None);
    });
    assert_render_snapshot!(harness, "outline_none_and_two_disabled");
}

/// Looks that were written before there was an [`Outline`] have only this.
#[test]
fn an_automatic_outline_follows_the_state_and_the_border_color() {
    fn check<W: Widget + FromDynWidget + UsesProperty<BorderColor>>(control: W) {
        let mut border_colors = PropertyStack::new();
        border_colors.push_layer(Selector::new().with_focused(true), BorderColor::new(GOLD));
        let mut default_properties = test_property_set();
        default_properties.insert_stack::<W>(border_colors);

        let tag = WidgetTag::unique();
        let control = control.prepare().with_tag(tag);
        let root = RadioGroup::new(Flex::column().with_fixed(control).prepare()).prepare();
        let root = root.with_props(Padding::all(10.px()));
        let mut harness = TestHarness::create_with_size(default_properties, root, (140, 60));
        let idle = harness.render();

        let mut previous = idle.clone();
        let mut assert_shown = |harness: &mut TestHarness<RadioGroup>, after: &str| {
            let shown = harness.render();
            assert!(
                shown != previous || !has_pixels(),
                "nothing changed after {after}"
            );
            harness.edit_widget(tag, |mut control| control.ctx.request_render());
            assert!(
                shown == harness.render(),
                "not all was painted after {after}"
            );
            previous = shown.clone();
            shown
        };
        harness.mouse_move_to(tag);
        assert_shown(&mut harness, "hovering");
        harness.mouse_move((139., 59.));
        assert!(assert_shown(&mut harness, "leaving") == idle);
        harness.focus_on(tag);
        assert_shown(&mut harness, "focusing");
        harness.edit_widget(tag, |mut control| {
            control.insert_prop(BorderColor::new(LIGHT_BLUE));
        });
        assert_shown(&mut harness, "setting a color");
    }

    check(Checkbox::new(true, "Checkbox"));
    check(RadioButton::new(true, "Radio"));
    check(Slider::new(0., 1., 0.5));
    check(Switch::new(true));
}

#[test]
fn a_collapse_panel_shows_the_color_that_its_line_is_given() {
    let panel = CollapsePanel::new(false, "Header", SizedBox::empty().prepare());
    let line = (BorderWidth::all(2.px()), BorderColor::new(GOLD));
    let panel = panel.prepare().with_props(line);
    let mut harness = TestHarness::create_with_size(test_property_set(), panel, (100, 60));
    let _ = harness.render();
    harness.edit_root_widget(|mut panel| {
        panel.insert_prop(BorderColor::new(BLUE));
    });
    // The border around the panel is painted by itself.
    let shown = harness.render();
    harness.edit_root_widget(|mut panel| panel.ctx.request_render());
    assert!(shown == harness.render());
}

#[test]
fn child_reached_from_parent_uses_child_default_properties() {
    let mut default_properties = test_property_set();
    default_properties.insert::<Flex, _>(BorderColor::new(BLUE));
    default_properties.insert::<SizedBox, _>(BorderColor::new(GOLD));

    let child_tag = WidgetTag::unique();
    let child = SizedBox::empty().prepare().with_tag(child_tag);
    let child_id = child.id();
    let root = Flex::row().with_fixed(child).prepare();

    let mut harness = TestHarness::create(default_properties, root);

    {
        let root_ref = harness.root_widget();
        assert_eq!(root_ref.get_prop::<BorderColor>(), &BorderColor::new(BLUE));
        assert_eq!(
            harness.get_widget(child_tag).get_prop::<BorderColor>(),
            &BorderColor::new(GOLD)
        );

        let children = root_ref.children();
        assert_eq!(children.len(), 1);
        assert_eq!(
            children[0].get_prop::<BorderColor>(),
            &BorderColor::new(GOLD)
        );

        let via_query_ctx = root_ref.ctx().get(child_id);
        assert_eq!(
            via_query_ctx.get_prop::<BorderColor>(),
            &BorderColor::new(GOLD)
        );
    }

    harness.edit_root_widget(|mut flex| {
        let mut child_mut = Flex::get_mut(&mut flex, 0);
        assert_eq!(child_mut.get_prop::<BorderColor>(), &BorderColor::new(GOLD));
    });
}

#[test]
fn child_without_default_does_not_inherit_parent_default_property() {
    let mut default_properties = DefaultProperties::new();
    default_properties.insert::<Flex, _>(BorderColor::new(BLUE));

    let child = SizedBox::empty().prepare();
    let child_id = child.id();
    let root = Flex::row().with_fixed(child).prepare();

    let mut harness = TestHarness::create(default_properties, root);

    let root_ref = harness.root_widget();
    assert_eq!(root_ref.get_prop::<BorderColor>(), &BorderColor::new(BLUE));
    assert_eq!(
        root_ref.children()[0].get_prop::<BorderColor>(),
        BorderColor::static_default()
    );
    assert_eq!(
        root_ref.ctx().get(child_id).get_prop::<BorderColor>(),
        BorderColor::static_default()
    );

    harness.edit_root_widget(|mut flex| {
        let mut child_mut = Flex::get_mut(&mut flex, 0);
        assert_eq!(
            child_mut.get_prop::<BorderColor>(),
            BorderColor::static_default()
        );
    });
}

#[test]
fn a_focused_scrolling_area_has_an_outline_on_any_background() {
    fn check<W: Widget + FromDynWidget + UsesProperty<Outline>>(
        area: impl Fn(NewWidget<Flex>) -> W,
        [background, ink]: [Color; 2],
        padding: f64,
        scale: f64,
        name: &str,
    ) {
        let tag = WidgetTag::unique();
        let text = Label::new("The quick brown fox jumps over the lazy dog, again and again.")
            .prepare()
            .with_props((LineBreaking::WordWrap, ContentColor::new(ink)));
        let content = Flex::column()
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
            .with_fixed(text)
            .with_fixed(Button::with_text("Go").prepare())
            .with_fixed_spacer(200.px())
            .prepare();
        let area = area(content).prepare().with_tag(tag);
        let area = area.with_props((Dimensions::STRETCH, Padding::all(padding.px())));
        let root = SizedBox::new(area).prepare();
        let root = root.with_props((Padding::all(7.px()), Background::Color(background)));
        let params = TestHarnessParams::default()
            .with_size((160, 100))
            .with_scale(scale);
        let mut harness = TestHarness::create_with(test_property_set(), root, params);

        let unfocused = harness.render();
        harness.focus_on(tag);
        assert_render_snapshot!(harness, name);
        let focused = harness.render();
        assert!(focused != unfocused || !has_pixels());
        // Nothing moves.
        let edge = (10. * scale).ceil();
        let [width, height] = [focused.width(), focused.height()].map(f64::from);
        let inside = Rect::new(edge, edge, width - edge, height - edge);
        for ((x, y, new), old) in focused.enumerate_pixels().zip(unfocused.pixels()) {
            let at = Point::new(x.into(), y.into());
            assert!(new == old || !inside.contains(at));
        }

        harness.clear_focus();
        assert!(harness.render() == unfocused);
        harness.focus_on(tag);
        harness.edit_widget(tag, |mut area| {
            area.insert_prop(Outline::None);
        });
        assert!(harness.render() == unfocused);

        let mut render_with_radius = |radius| {
            harness.edit_widget(tag, |mut area| {
                area.insert_prop(Outline::Line {
                    width: 2.px(),
                    radius,
                    color: GOLD,
                });
            });
            harness.render()
        };
        assert!(render_with_radius(0.px()) != render_with_radius(10.px()) || !has_pixels());
    }

    let light = [Color::from_rgb8(0xf4, 0xf4, 0xf4), Color::BLACK];
    let dark = [Color::BLACK, Color::WHITE];
    let portal = |content| Portal::new(content).constrain_horizontal(true);
    check(portal, light, 0., 1., "outline_portal_light");
    check(portal, light, 4., 1.25, "outline_portal_light_padded");
    check(portal, dark, 0., 1.25, "outline_portal_dark");
    check(portal, dark, 4., 1., "outline_portal_dark_padded");
    let empty_list = |_| VirtualScroll::new(0, 0);
    check(empty_list, light, 0., 1., "outline_virtual_scroll_light");
}
