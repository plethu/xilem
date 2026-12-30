// Copyright 2026 the Xilem Authors
// SPDX-License-Identifier: Apache-2.0

//! Conservative bounds of recorded scenes, and of the draws that differ between two of them.

use kurbo::{Rect, Shape};

use super::bounds::{
    GlyphRunShape, UNBOUNDED, blur_pad, glyph_run_bounds, is_source_over, stroke_pad,
};
use super::{Effect, SlotBounds, SlotChange, axis_aligned, clamp_to};
use crate::imaging::record::{Clip, Command, Draw, Geometry, Group, Scene};

/// How far the scene diff looks ahead to resynchronise after an inserted or removed draw.
const RESYNC_WINDOW: usize = 16;

/// Compares a slot's previous scene with its new contents.
pub(super) fn slot_change(old: &Scene, new: &Scene) -> SlotChange {
    let tokens = tokenize(new);
    let bounds = summarize(&tokens);
    let changed = if old == new {
        None
    } else {
        diff_tokens(old, &tokenize(old), new, &tokens)
    };
    SlotChange { bounds, changed }
}

fn geometry_bounds(geometry: &Geometry) -> Rect {
    match geometry {
        Geometry::Rect(rect) => *rect,
        Geometry::RoundedRect(rect) => rect.rect(),
        Geometry::Path(path) => path.bounding_box(),
    }
}

/// Conservative bounds of one draw, ignoring clips.
fn draw_bounds(draw: &Draw) -> Option<Rect> {
    match draw {
        Draw::Fill {
            transform,
            shape,
            composite,
            ..
        } => Some(if is_source_over(*composite) {
            transform.transform_rect_bbox(geometry_bounds(shape))
        } else {
            UNBOUNDED
        }),
        Draw::Stroke {
            transform,
            stroke,
            shape,
            composite,
            ..
        } => Some(if is_source_over(*composite) {
            let pad = stroke_pad(stroke);
            transform.transform_rect_bbox(geometry_bounds(shape).inflate(pad, pad))
        } else {
            UNBOUNDED
        }),
        Draw::GlyphRun(run) => {
            if is_source_over(run.composite) {
                let shape = GlyphRunShape {
                    font: &run.font,
                    transform: run.transform,
                    glyph_transform: run.glyph_transform,
                    font_size: run.font_size,
                    font_embolden: run.font_embolden,
                    normalized_coords: &run.normalized_coords,
                    style: run.style.as_ref(),
                };
                glyph_run_bounds(&shape, run.glyphs.iter().copied())
            } else {
                Some(UNBOUNDED)
            }
        }
        Draw::BlurredRoundedRect(draw) => Some(if is_source_over(draw.composite) {
            let pad = blur_pad(draw.std_dev);
            draw.transform
                .transform_rect_bbox(draw.rect.inflate(pad, pad))
        } else {
            UNBOUNDED
        }),
    }
}

fn clip_bounds(clip: &Clip) -> Rect {
    match clip {
        Clip::Fill {
            transform, shape, ..
        } => transform.transform_rect_bbox(geometry_bounds(shape)),
        Clip::Stroke {
            transform,
            shape,
            stroke,
        } => {
            let pad = stroke_pad(stroke);
            transform.transform_rect_bbox(geometry_bounds(shape).inflate(pad, pad))
        }
    }
}

/// A scene command the diff compares, with its effect on the window.
#[derive(Clone, Copy)]
struct Token<'a> {
    command: &'a Command,
    effect: Option<Effect>,
    backdrop: bool,
}

impl Token<'_> {
    fn is_draw(&self) -> bool {
        matches!(self.command, Command::Draw(_))
    }

    /// How many more clips and groups are open after this command than before it.
    fn depth_change(&self) -> isize {
        match self.command {
            Command::PushClip(_) | Command::PushGroup(_) => 1,
            Command::PopClip | Command::PopGroup => -1,
            Command::Draw(_) | Command::PushContext(_) | Command::PopContext => 0,
        }
    }
}

/// The fewest clips and groups open anywhere in `tokens`, and those open at their end, both
/// relative to their start.
fn depths(tokens: &[Token<'_>]) -> (isize, isize) {
    tokens.iter().fold((0, 0), |(lowest, depth), token| {
        let depth = depth + token.depth_change();
        (lowest.min(depth), depth)
    })
}

/// Reduces a scene to tokens, computing each command's clipped effect.
///
/// Context annotations are dropped: they do not affect pixels.
fn tokenize(scene: &Scene) -> Vec<Token<'_>> {
    let mut tokens = Vec::with_capacity(scene.commands().len());
    let mut stack = Vec::new();
    let mut state = Scope {
        clip: UNBOUNDED,
        rotated_clip: false,
        group_output: None,
    };
    for command in scene.commands() {
        let mut backdrop = false;
        let effect = match command {
            Command::PushContext(_) | Command::PopContext => continue,
            Command::PushClip(id) => {
                stack.push(state);
                state.clip(scene.clip(*id));
                None
            }
            Command::PopClip | Command::PopGroup => {
                if let Some(parent) = stack.pop() {
                    state = parent;
                }
                None
            }
            Command::PushGroup(id) => {
                stack.push(state);
                let group = scene.group(*id);
                if let Some(clip) = &group.clip {
                    state.clip(clip);
                }
                backdrop = !group.backdrop_filters.is_empty();
                // Vello CPU can composite filters and destination-changing groups past canvas
                // clips. Even a clip on a draw inside a filter only bounds the filter's input.
                if !group.filters.is_empty() || !is_source_over(group.composite) {
                    state.group_output = Some(Effect::Unbounded);
                } else if backdrop && state.group_output.is_none() {
                    state.group_output = Some(state.bounded(state.clip, false));
                }
                state.group_output
            }
            Command::Draw(id) => {
                let draw = scene.draw_op(*id);
                state.group_output.or_else(|| {
                    let transform = match draw {
                        Draw::Fill { transform, .. } | Draw::Stroke { transform, .. } => *transform,
                        Draw::GlyphRun(run) => run.transform,
                        Draw::BlurredRoundedRect(draw) => draw.transform,
                    };
                    draw_bounds(draw).map(|rect| state.bounded(rect, !axis_aligned(transform)))
                })
            }
        };
        tokens.push(Token {
            command,
            effect,
            backdrop,
        });
    }
    tokens
}

#[derive(Clone, Copy)]
struct Scope {
    clip: Rect,
    rotated_clip: bool,
    group_output: Option<Effect>,
}

impl Scope {
    fn clip(&mut self, clip: &Clip) {
        self.clip = clamp_to(clip_bounds(clip), self.clip);
        let (Clip::Fill { transform, .. } | Clip::Stroke { transform, .. }) = clip;
        self.rotated_clip |= !axis_aligned(*transform);
    }

    fn bounded(self, rect: Rect, rotated: bool) -> Effect {
        Effect::Bounded {
            // Keep the edge that they can share before the device scale is known.
            rect: clamp_to(rect, self.clip),
            rotated: rotated || self.rotated_clip,
        }
    }
}

fn summarize(tokens: &[Token<'_>]) -> SlotBounds {
    let mut bounds = SlotBounds::default();
    for token in tokens {
        bounds.output = Effect::union(bounds.output, token.effect);
        if token.backdrop {
            bounds.backdrop = Effect::union(bounds.backdrop, token.effect);
        }
    }
    bounds
}

/// Whether two tokens from different scenes have identical effects in identical contexts.
fn same(old: &Scene, a: &Token<'_>, new: &Scene, b: &Token<'_>) -> bool {
    match (a.command, b.command) {
        (Command::Draw(a), Command::Draw(b)) => old.draw_op(*a) == new.draw_op(*b),
        (Command::PushClip(a), Command::PushClip(b)) => old.clip(*a) == new.clip(*b),
        (Command::PushGroup(a), Command::PushGroup(b)) => {
            // Named one by one, so that a field `Group` gains isn't left out unseen.
            let Group {
                clip,
                mask,
                filters,
                backdrop_filters,
                filter_transform,
                composite,
            } = old.group(*a);
            let b = new.group(*b);
            *clip == b.clip
                && *filters == b.filters
                && *backdrop_filters == b.backdrop_filters
                && *filter_transform == b.filter_transform
                && *composite == b.composite
                && match (mask, &b.mask) {
                    (None, None) => true,
                    (Some(a), Some(b)) => {
                        a.transform == b.transform && old.mask(a.mask) == new.mask(b.mask)
                    }
                    _ => false,
                }
        }
        (Command::PopClip, Command::PopClip) | (Command::PopGroup, Command::PopGroup) => true,
        _ => false,
    }
}

/// Conservative content bounds of a scene.
pub(crate) fn scene_bounds(scene: &Scene) -> SlotBounds {
    summarize(&tokenize(scene))
}

/// Bounds of the pixels that can differ between renderings of two tokenized scenes, `None` if
/// none can.
///
/// The common prefix and suffix are skipped. If the remaining commands have the same clip and
/// group structure, draws are matched in order within each structural segment, and only unmatched
/// draws are damaged; otherwise every remaining command is, with the part of the common suffix
/// that is inside a clip or group that differs.
fn diff_tokens(old: &Scene, a: &[Token<'_>], new: &Scene, b: &[Token<'_>]) -> Option<Effect> {
    let eq = |i: usize, j: usize| same(old, &a[i], new, &b[j]);

    let mut prefix = 0;
    while prefix < a.len() && prefix < b.len() && eq(prefix, prefix) {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < a.len() - prefix
        && suffix < b.len() - prefix
        && eq(a.len() - 1 - suffix, b.len() - 1 - suffix)
    {
        suffix += 1;
    }
    let mid_a = prefix..a.len() - suffix;
    let mid_b = prefix..b.len() - suffix;

    let structure_a: Vec<usize> = mid_a.clone().filter(|&i| !a[i].is_draw()).collect();
    let structure_b: Vec<usize> = mid_b.clone().filter(|&j| !b[j].is_draw()).collect();
    let same_structure = structure_a.len() == structure_b.len()
        && structure_a
            .iter()
            .zip(&structure_b)
            .all(|(&i, &j)| eq(i, j));

    let mut damage = None;
    if !same_structure {
        // Common commands after the difference draw something else while they are inside a clip or
        // group that differs.
        let (lowest_a, mut depth) = depths(&a[mid_a.clone()]);
        let (lowest_b, _) = depths(&b[mid_b.clone()]);
        let shared = lowest_a.min(lowest_b);
        let affected = a[mid_a.end..]
            .iter()
            .take_while(|token| {
                let inside = depth > shared;
                depth += token.depth_change();
                inside
            })
            .count();
        let changed_a = &a[mid_a.start..mid_a.end + affected];
        let changed_b = &b[mid_b.start..mid_b.end + affected];
        for token in changed_a.iter().chain(changed_b) {
            damage = Effect::union(damage, token.effect);
        }
        return damage;
    }

    // Diff the draws between consecutive structural commands.
    let mut start_a = mid_a.start;
    let mut start_b = mid_b.start;
    let ends_a = structure_a.iter().copied().chain([mid_a.end]);
    let ends_b = structure_b.iter().copied().chain([mid_b.end]);
    for (end_a, end_b) in ends_a.zip(ends_b) {
        let (mut i, mut j) = (start_a, start_b);
        while i < end_a && j < end_b {
            if eq(i, j) {
                i += 1;
                j += 1;
                continue;
            }
            // Resynchronise on the nearest draw that was inserted or removed.
            let skip = (1..=RESYNC_WINDOW).find_map(|k| {
                if i + k < end_a && eq(i + k, j) {
                    Some((k, 0))
                } else if j + k < end_b && eq(i, j + k) {
                    Some((0, k))
                } else {
                    None
                }
            });
            let (skip_a, skip_b) = skip.unwrap_or((1, 1));
            for token in &a[i..i + skip_a] {
                damage = Effect::union(damage, token.effect);
            }
            for token in &b[j..j + skip_b] {
                damage = Effect::union(damage, token.effect);
            }
            i += skip_a;
            j += skip_b;
        }
        for token in a[i..end_a].iter().chain(&b[j..end_b]) {
            damage = Effect::union(damage, token.effect);
        }
        start_a = end_a + 1;
        start_b = end_b + 1;
    }
    damage
}

#[cfg(test)]
mod tests {
    use kurbo::{Affine, Rect, Stroke};
    use peniko::{BlendMode, Color, Compose, Mix};

    use super::{Effect, diff_tokens, scene_bounds, tokenize};
    use crate::imaging::filter::FilterEffectsRef;
    use crate::imaging::record::Scene;
    use crate::imaging::{ClipRef, Composite, Filter, GroupRef, Painter};

    const RED: Color = Color::from_rgb8(255, 0, 0);
    const BLUE: Color = Color::from_rgb8(0, 0, 255);

    fn diff(old: &Scene, new: &Scene) -> Option<Rect> {
        if old == new {
            return None;
        }
        diff_tokens(old, &tokenize(old), new, &tokenize(new)).map(|effect| match effect {
            Effect::Bounded { rect, .. } => rect,
            Effect::Unbounded => super::UNBOUNDED,
        })
    }

    /// Ten stacked lines, each a filled rectangle; `caret` adds a caret before them.
    fn lines(changed: Option<usize>, caret: Option<f64>) -> Scene {
        let mut scene = Scene::new();
        let mut painter = Painter::new(&mut scene);
        if let Some(x) = caret {
            painter.fill_rect(Rect::new(x, 0., x + 1., 10.), BLUE);
        }
        for line in 0..10 {
            let y = f64::from(line) * 20.;
            let width = if changed == Some(line as usize) {
                150.
            } else {
                100.
            };
            painter.fill_rect(Rect::new(0., y, width, y + 10.), RED);
        }
        scene
    }

    #[test]
    fn identical_scenes_have_no_damage() {
        assert_eq!(diff(&lines(None, Some(5.)), &lines(None, Some(5.))), None);
    }

    #[test]
    fn a_changed_draw_damages_only_itself() {
        let damage = diff(&lines(None, None), &lines(Some(4), None)).unwrap();
        assert_eq!(damage, Rect::new(0., 80., 150., 90.));
    }

    #[test]
    fn an_inserted_draw_damages_only_itself() {
        let damage = diff(&lines(None, None), &lines(None, Some(30.))).unwrap();
        assert_eq!(damage, Rect::new(30., 0., 31., 10.));
    }

    #[test]
    fn a_moved_caret_and_an_edited_line_damage_both() {
        let damage = diff(&lines(None, Some(5.)), &lines(Some(7), Some(40.))).unwrap();
        // The caret's old and new rectangles, and line 7; lines between them are untouched by
        // pixels but inside the bounding rectangle.
        assert_eq!(damage, Rect::new(0., 0., 150., 150.));
        let caret_only = diff(&lines(None, Some(5.)), &lines(None, Some(40.))).unwrap();
        assert_eq!(caret_only, Rect::new(5., 0., 41., 10.));
    }

    #[test]
    fn structural_changes_damage_the_changed_range() {
        let old = lines(None, None);
        let mut new = Scene::new();
        {
            let mut painter = Painter::new(&mut new);
            painter.push_fill_clip(Rect::new(0., 0., 50., 400.));
            for line in 0..10 {
                let y = f64::from(line) * 20.;
                painter.fill_rect(Rect::new(0., y, 100., y + 10.), RED);
            }
            painter.pop_clip();
        }
        // Every line is now clipped: the whole content changes.
        assert_eq!(diff(&old, &new).unwrap(), Rect::new(0., 0., 100., 190.));
    }

    /// A line, a second line over it that is cut off at `cut`, and a third.
    fn cut_off(cut: f64) -> Scene {
        let mut scene = Scene::new();
        let mut painter = Painter::new(&mut scene);
        painter.fill_rect(Rect::new(0., 0., 100., 10.), RED);
        painter.push_fill_clip(Rect::new(0., 0., cut, 10.));
        painter.fill_rect(Rect::new(0., 0., 100., 10.), BLUE);
        painter.pop_clip();
        painter.fill_rect(Rect::new(0., 20., 100., 30.), RED);
        scene
    }

    #[test]
    fn a_changed_clip_damages_what_it_clips() {
        assert_eq!(
            diff(&cut_off(40.), &cut_off(60.)).unwrap(),
            Rect::new(0., 0., 60., 10.)
        );
        assert_eq!(
            diff(&cut_off(60.), &cut_off(40.)).unwrap(),
            Rect::new(0., 0., 60., 10.)
        );
    }

    #[test]
    fn a_draw_next_to_its_clip_damages_the_edge_they_can_share() {
        let next_to_clip = |color| {
            let mut scene = Scene::new();
            let mut painter = Painter::new(&mut scene);
            painter.push_fill_clip(Rect::new(39.75, 0., 60., 10.));
            painter.push_fill_clip(Rect::new(39.75, 0., 50., 10.));
            painter.fill_rect(Rect::new(0., 2., 39.5, 8.), color);
            painter.pop_clip();
            painter.pop_clip();
            scene
        };
        assert_eq!(
            diff(&next_to_clip(RED), &next_to_clip(BLUE)).unwrap(),
            Rect::new(39.75, 2., 39.75, 8.)
        );
    }

    #[test]
    fn a_draw_far_from_its_clip_damages_nothing_outside_of_it() {
        let beside = |y: f64, color| {
            let mut scene = Scene::new();
            let mut painter = Painter::new(&mut scene);
            painter.push_fill_clip(Rect::new(0., 0., 60., 60.));
            painter.fill_rect(Rect::new(5., 5., 15., 15.), color);
            painter.fill_rect(Rect::new(5., y, 15., y + 10.), color);
            painter.pop_clip();
            scene
        };
        let damage = |y| diff(&beside(y, RED), &beside(y, BLUE)).unwrap();
        assert_eq!(damage(20.), Rect::new(5., 5., 15., 30.));
        assert_eq!(damage(500.), Rect::new(5., 5., 15., 60.));

        let in_far_clip = |color| {
            let mut scene = Scene::new();
            let mut painter = Painter::new(&mut scene);
            painter.push_fill_clip(Rect::new(0., 0., 60., 60.));
            painter.push_fill_clip(Rect::new(500., 0., 560., 60.));
            painter.fill_rect(Rect::new(500., 5., 510., 15.), color);
            painter.pop_clip();
            painter.pop_clip();
            scene
        };
        assert_eq!(
            diff(&in_far_clip(RED), &in_far_clip(BLUE)).unwrap(),
            Rect::new(60., 5., 60., 15.)
        );
    }

    #[test]
    fn a_copy_group_can_damage_past_its_clips() {
        let copied = |alpha: f32| {
            let mut scene = Scene::new();
            let mut painter = Painter::new(&mut scene);
            painter.push_fill_clip(Rect::new(0., 0., 39.5, 10.));
            let group = GroupRef {
                clip: Some(ClipRef::fill(Rect::new(39.75, 2., 60., 8.))),
                composite: Composite::new(Compose::Copy.into(), alpha),
                ..GroupRef::new()
            };
            painter.with_group(group, |_| ());
            painter.pop_clip();
            scene
        };
        assert_eq!(diff(&copied(1.), &copied(0.5)).unwrap(), super::UNBOUNDED);
    }

    #[test]
    fn a_changed_group_damages_what_is_in_it() {
        let faded = |alpha: f32| {
            let mut scene = Scene::new();
            let mut painter = Painter::new(&mut scene);
            let group = GroupRef {
                composite: Composite::new(BlendMode::default(), alpha),
                ..GroupRef::new()
            };
            painter.with_group(group, |painter| {
                painter.fill_rect(Rect::new(10., 10., 20., 20.), RED);
            });
            painter.fill_rect(Rect::new(0., 40., 100., 50.), RED);
            scene
        };
        assert_eq!(
            diff(&faded(1.), &faded(0.5)).unwrap(),
            Rect::new(10., 10., 20., 20.)
        );
    }

    #[test]
    fn a_draw_that_changes_clip_is_damaged() {
        let scene = |second_clip: bool| {
            let mut scene = Scene::new();
            let mut painter = Painter::new(&mut scene);
            painter.push_fill_clip(Rect::new(0., 0., 100., 10.));
            painter.fill_rect(Rect::new(0., 0., 20., 10.), RED);
            if second_clip {
                painter.pop_clip();
                painter.push_fill_clip(Rect::new(0., 0., 100., 30.));
            }
            painter.fill_rect(Rect::new(50., 0., 80., 40.), BLUE);
            painter.pop_clip();
            painter.fill_rect(Rect::new(0., 60., 100., 70.), RED);
            scene
        };
        let damage = Rect::new(50., 0., 80., 30.);
        assert_eq!(diff(&scene(false), &scene(true)).unwrap(), damage);
        assert_eq!(diff(&scene(true), &scene(false)).unwrap(), damage);
    }

    #[test]
    fn filtered_groups_can_damage_past_their_clip() {
        let make = |color: Color| {
            let mut scene = Scene::new();
            let mut painter = Painter::new(&mut scene);
            painter.push_fill_clip(Rect::new(0., 0., 200., 100.));
            let blur = [Filter::blur(4.)];
            let group = GroupRef {
                filters: FilterEffectsRef::Chain(&blur),
                ..GroupRef::new()
            };
            painter.with_group(group, |painter| {
                painter.fill_rect(Rect::new(10., 10., 20., 20.), color);
            });
            painter.pop_clip();
            scene
        };
        assert_eq!(diff(&make(RED), &make(BLUE)).unwrap(), super::UNBOUNDED);

        let mut copy = Scene::new();
        Painter::new(&mut copy)
            .fill(Rect::new(10., 10., 20., 20.), RED)
            .composite(Composite::new(
                BlendMode::new(Mix::Normal, Compose::Copy),
                1.,
            ))
            .draw();
        let Some(Effect::Bounded { rect: bounds, .. }) = scene_bounds(&copy).output else {
            panic!("expected draw bounds");
        };
        assert!(bounds.contains_rect(Rect::new(-1e6, -1e6, 1e6, 1e6)));
    }

    #[test]
    fn a_change_to_how_a_group_filters_damages_its_clip() {
        let blur = [Filter::blur(4.)];
        let make = |group: GroupRef<'_>| {
            let mut scene = Scene::new();
            let mut painter = Painter::new(&mut scene);
            painter.push_fill_clip(Rect::new(0., 0., 200., 100.));
            painter.with_group(group, |painter| {
                painter.fill_rect(Rect::new(10., 10., 20., 20.), RED);
            });
            painter.pop_clip();
            scene
        };
        let larger = Affine::scale(2.);
        let blurred = GroupRef::new().with_filters(&blur);
        let behind = GroupRef::new().with_backdrop_filters(&blur);
        assert_eq!(
            diff(
                &make(blurred.clone()),
                &make(blurred.with_filter_transform(larger))
            ),
            Some(super::UNBOUNDED)
        );
        for [old, new] in [
            [GroupRef::new(), behind.clone()],
            [behind.clone(), behind.with_filter_transform(larger)],
        ] {
            let damage = diff(&make(old), &make(new)).unwrap();
            assert_eq!(damage, Rect::new(0., 0., 200., 100.));
        }
    }

    #[test]
    fn strokes_and_transforms_are_bounded() {
        let mut scene = Scene::new();
        Painter::new(&mut scene)
            .stroke(Rect::new(0., 0., 10., 10.), &Stroke::new(4.), RED)
            .transform(Affine::translate((100., 50.)))
            .draw();
        let Some(Effect::Bounded { rect: bounds, .. }) = scene_bounds(&scene).output else {
            panic!("expected stroke bounds");
        };
        assert!(
            bounds.contains_rect(Rect::new(98., 48., 112., 62.)),
            "{bounds:?}"
        );
        assert!(bounds.width() < 20., "{bounds:?}");
    }
}
