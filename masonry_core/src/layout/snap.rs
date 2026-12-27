// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

use kurbo::{Point, Vec2};

/// How far apart two coordinates can be and still count as the same place, in device pixels.
const TOLERANCE: f64 = 1e-6;

/// The device pixels of a window, for things that are measured in logical pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PixelGrid {
    pixels_per_unit: f64,
}

impl PixelGrid {
    pub(crate) fn new(scale_factor: f64) -> Self {
        Self {
            pixels_per_unit: scale_factor,
        }
    }

    /// The device pixel that a coordinate is rounded to.
    ///
    /// Halves round up, also just below one, so that edges that are computed in different ways
    /// but meant to be in the same place end up on the same pixel.
    fn pixel(self, coordinate: f64) -> f64 {
        (coordinate * self.pixels_per_unit + 0.5 + TOLERANCE).floor()
    }

    /// Returns the vector between two points in the window, once both are rounded.
    pub(crate) fn between(self, from: Point, to: Point) -> Vec2 {
        // Subtracting whole numbers is exact, so the same distance always has the same result.
        Vec2::new(
            self.pixel(to.x) - self.pixel(from.x),
            self.pixel(to.y) - self.pixel(from.y),
        ) / self.pixels_per_unit
    }

    /// Returns whether `delta` is a whole number of device pixels, in x and in y.
    pub(crate) fn is_whole(self, delta: Vec2) -> bool {
        let is_whole = |length: f64| {
            let pixels = length * self.pixels_per_unit;
            (pixels - pixels.round()).abs() <= TOLERANCE
        };
        is_whole(delta.x) && is_whole(delta.y)
    }

    /// Returns `translation` in whole device pixels.
    pub(crate) fn translation(self, translation: Vec2) -> Vec2 {
        self.between(Point::ORIGIN, translation.to_point())
    }

    /// Returns `length` in whole device pixels, and at least one unless it is zero.
    pub(crate) fn length(self, length: f64) -> f64 {
        if length <= 0. {
            return length;
        }
        self.pixel(length).max(1.) / self.pixels_per_unit
    }

    /// Returns whether `length` is less than a device pixel, in either direction.
    pub(crate) fn is_within_a_pixel(self, length: f64) -> bool {
        length.abs() * self.pixels_per_unit < 1. - TOLERANCE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCALES: [f64; 6] = [0.75, 1., 1.07, 1.25, 1.5, 2.];

    #[test]
    fn edges_meant_for_one_place_share_a_pixel() {
        let grid = PixelGrid::new(1.);
        for half in [-1.5, -0.5, 0.5, 1.5, 1000.5] {
            assert_eq!(grid.pixel(half - 1e-9), grid.pixel(half));
            assert_eq!(grid.pixel(half + 1e-9), grid.pixel(half));
        }
    }

    #[test]
    fn rounding_is_the_same_everywhere() {
        let grid = PixelGrid::new(1.);
        for eighth in -16..16 {
            let coordinate = f64::from(eighth) / 8.;
            assert_eq!(grid.pixel(coordinate + 3.), grid.pixel(coordinate) + 3.);
        }
    }

    #[test]
    fn nothing_visible_is_rounded_away() {
        assert_eq!(PixelGrid::new(1.).length(0.1), 1.);
        assert_eq!(PixelGrid::new(1.).length(0.), 0.);
        assert_eq!(PixelGrid::new(1.5).length(1.) * 1.5, 2.);
        assert_eq!(PixelGrid::new(1.25).length(1.) * 1.25, 1.);
    }

    #[test]
    fn a_distance_does_not_change_when_both_ends_move_by_whole_pixels() {
        for scale in SCALES {
            let grid = PixelGrid::new(scale);
            let (from, to) = (Point::new(1.3, 2.7), Point::new(21.9, 9.4));
            let distance = grid.between(from, to);
            for pixels in 0..100 {
                let moved = Vec2::new(f64::from(pixels), -f64::from(pixels)) / scale;
                assert!(grid.is_whole(moved));
                assert_eq!(grid.between(from + moved, to + moved), distance);
            }
            assert!(!grid.is_whole(Vec2::new(0.3 / scale, 0.)));
        }
    }
}
