// Copyright 2025 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! We test core Masonry features and passes here instead of in `masonry_testing`,
//! both to centralize tests in a single crate and to have access to the `masonry`
//! widget/property set in our tests if needed.

use crate::kurbo::{Point, Rect, Vec2};

mod accessibility;
mod action;
mod anim;
mod compose;
mod coverage;
mod damage;
mod debug_tools;
mod event;
mod focus_scope;
mod focus_toward;
mod layout;
mod mutate;
mod paint;
mod properties;
mod snap;
mod text_size;
mod transforms;
mod update;
mod widget_tag;

#[track_caller]
pub(crate) fn assert_approx_eq(name: &str, actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= 1e-9,
        "{name}: expected {expected}, got {actual}"
    );
}

#[track_caller]
pub(crate) fn assert_point_approx_eq(name: &str, actual: Point, expected: Point) {
    assert_approx_eq(&format!("{name}.x"), actual.x, expected.x);
    assert_approx_eq(&format!("{name}.y"), actual.y, expected.y);
}

#[track_caller]
pub(crate) fn assert_vec2_approx_eq(name: &str, actual: Vec2, expected: Vec2) {
    assert_approx_eq(&format!("{name}.x"), actual.x, expected.x);
    assert_approx_eq(&format!("{name}.y"), actual.y, expected.y);
}

#[track_caller]
pub(crate) fn assert_rect_approx_eq(name: &str, actual: Rect, expected: Rect) {
    assert_approx_eq(&format!("{name}.x0"), actual.x0, expected.x0);
    assert_approx_eq(&format!("{name}.y0"), actual.y0, expected.y0);
    assert_approx_eq(&format!("{name}.x1"), actual.x1, expected.x1);
    assert_approx_eq(&format!("{name}.y1"), actual.y1, expected.y1);
}

/// Whether there are pixels to look at. Without, every picture is a single white one.
pub(crate) fn has_pixels() -> bool {
    !std::env::var("SKIP_RENDER_TESTS").is_ok_and(|it| !it.is_empty())
}
