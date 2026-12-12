# Moving the plethu patch series onto Xilem 0.5.0

Fork-only record for plethu/xilem#2, plethu/accesskit#2 and plethu/copypasta#2. It goes when the
series is rewritten into `PLETHU.md` on `main`.

## Context

`main` carries ten themed patches on Xilem `dc49687`. Upstream released 0.5.0 (`0762143`) 29
commits later. The goal (plethu/xilem#1) is to stop forking: each patch either goes upstream,
moves into the app that needs it, or is dropped once upstream covers it. Replaying the series
unchanged would carry Writer-shaped APIs forward, so each theme was triaged first.

Targets: Xilem `0762143` (0.5.0, MSRV 1.100), AccessKit's latest release compatible with 0.5.0's
requirements (`accesskit_unix` 0.24.2, `accesskit_consumer` 0.39.3, release `6d0a5fe`), Copypasta
0.10.2 (unchanged, so plethu/copypasta needs no move for this).

## Decisions

Allie decided, 2026-12-10:

- **Triage before porting.** Every theme is sorted into: covered upstream (drop), only one app
  needs it (move to that app), or a general gap (keep, shaped as an upstream proposal). Recite,
  cuebook and dapple change their own code where needed; the fork carries nothing app-specific.
- **One accessibility override mechanism.** The seven per-widget accessible name, role and
  description APIs (Button, RadioButton, Portal, VirtualScroll, Slider and Flex builders, and the
  `TextAreaLabel` property) become one Masonry mechanism applied in the accessibility pass. It
  also covers plethu/xilem#14. Writer and cuebook move their call sites.
- **CPU rendering stays in the fork as an admitted stopgap.** The softbuffer presenter and
  paint-pass damage regions are redesigned against 0.5.0's `masonry_winit`. `PLETHU.md` must say
  plainly that this theme is the least aligned with upstream, exists to make Writer usable on
  GPU-less hosts, and must name the path to similar gains upstream (damage reporting through
  linebender/xilem#789, CPU presentation through `imaging`).
- **The CPU presenter follows 0.5.0's own shape.** Upstream's #1882 says `masonry_winit` should
  eventually get "a dedicated fallback renderer which imports masonry_cpu (or
  `imaging::ImageRenderer`) directly". So the presenter takes any `imaging::ImageRenderer`,
  chosen by the app as `run_with::<Renderer>` chooses the `TextureRenderer`, and draws the same
  composed scene `redraw_window` builds. No Vello-specific code stays in `masonry_winit`.
  Damage regions are reported per layer on `VisualLayerPlan`. The theme is done only after
  Writer's edit-to-paint and CPU figures are re-measured against plethu/recite#283.

Agent decisions under that direction, 2026-12-10:

- The "Vello CPU through wgpu" path is dropped rather than moved out: the softbuffer presenter
  already takes every host whose adapters are all CPU implementations, which is where that path
  applied. A host with a GPU keeps GPU Vello.
- CPU rendering is two themes, so each can go upstream or be dropped alone: damage reporting in
  `masonry_core` and the softbuffer presenter in `masonry_winit`.
- Damage is reported once per window, not per layer as first written. Widget window transforms
  already include where each subwindow sits, so the tracker needs no layer bookkeeping, and the
  presenter composites one framebuffer. A compositing host could intersect it with layer bounds.
- The draw-bounds rules live once, in `masonry_core::app::damage`, shared by the scene diff and a
  public `CullingSink` that hosts use to skip draws outside a damaged region before rendering.
- The presenter is chosen by Cargo feature, as 0.5.0's default `imaging_vello` feature chooses
  the GPU renderer, rather than by a new constructor parameter: `softbuffer_fallback` (which apps
  already used) and `vello_cpu_multithreading`, forwarded by `xilem`. The presenter holds a
  `Box<dyn ImageRenderer>`; only its constructor names Vello CPU. `MASONRY_PRESENTER=softbuffer|wgpu`
  overrides the choice, replacing `MASONRY_IMAGING_BACKEND`.
- `imaging_vello_cpu` 0.0.3 rebuilds its render context, worker pool included, whenever the
  target size changes, so each damaged region renders into a full-size target clipped to the
  region, as the previous series did, and is copied into the framebuffer. A strided or
  sub-rectangle `ImageBufferTarget` in `imaging` would remove the copy.
- The old event-loop flags tracking unrequested redraws are gone. Only Wayland keeps window
  contents, and there damage, frame size and buffer age decide what to present; elsewhere every
  frame presents the whole framebuffer, a copy, while rasterising stays limited to the damage.
- `MasonryState` gains `software: Option<SoftwarePresenter>` beside `device` rather than an enum
  over both, to keep the diff against upstream's device code small. At most one is set.
- `PlaceholderTextSize` is replaced by the `text_input` view giving the placeholder its field's
  size as well as its font, weight and line height, which upstream's own TODO in `text_input.rs`
  asks for. Writer drops its placeholder size settings. `TextInput::with_placeholder_style` stays:
  the view uses it, and it is the build-time counterpart of upstream's `placeholder_mut`. (The
  first triage wrongly listed it as unused.)
- The accessibility mechanism is four core properties in `masonry_core::properties`
  (`AccessibleLabel`, `AccessibleDescription`, `AccessibleRole`, `AccessibleInvalid`), applied to
  every widget like `Background`, with an `Accessibility` view trait beside `Style`. They apply
  after the widget builds its node, so the app's choice wins. Allie chose, 2026-12-10, that
  `TextInput` forwards them to its text area, as upstream already forwards `CaretColor`, rather
  than apps labelling the inner text area: a label on the outer `GenericContainer` would otherwise
  be silently ignored. Core owns the list (`is_accessibility_property`), so the forwarding names no
  property itself.
- `VirtualScroll::scroll_into_middle` and the view's `reveal_in_middle` become one
  `scroll_into_view` taking understory's `ScrollAlign`, which `VirtualScroll` already uses, and
  the view's `reveal_align`.
- AccessKit: the #715, #741 and disabled-state backports drop (in the 0.5.0 family). Value text is
  replaced by upstream's #891 (`f0a9cb9`) carried unchanged until it is released. Expanded state,
  reachable filtering and filtered exposure are ported.
- AccessKit's build commit that rewrote the patched crates to take `accesskit` from crates.io is
  dropped. At `6d0a5fe`, `accesskit` is the published 0.25.2 source, so apps patch `accesskit`
  alongside the other three crates at one revision instead.
- The fork depends on plethu/copypasta by revision in `masonry_winit`, because `main` calls its
  owned-display constructor and could not build on its own. Apps stop patching Copypasta.
- Each theme commit builds, passes clippy and keeps its own tests on its own. A test that needs a
  later theme lives in that later theme.

## Triage

| Theme | Verdict |
| --- | --- |
| Host and platform | Keep: exit after an accessibility close, clipboard errors not panicking, Wayland clipboard from the owned display (needs plethu/copypasta#3 upstream first), `flush_signals` for embedders |
| Accessibility updates | Keep: upstream bug-fix proposal |
| Text editing | Keep undo and redo, chord rejection, view builders. Reshape placeholders (above). Field labels move to the shared accessibility mechanism |
| Portals and scrolling | Keep scroll bar normalisation, focusable, `content_fits` (cuebook; see #17 for Writer's `FitContent`), `ScrollThumbColor`. Label moves to the shared mechanism |
| Buttons and choice controls | Keep key arming and `DisclosureButton` expanded as bug fixes, access state, focusable, `CheckmarkSize`. Role, label and description move to the shared mechanism |
| Virtual scroll lists | Keep overscan, wheel pass-through and the stash fix. Reshape reveal (above). Label moves to the shared mechanism |
| Layout | Keep `FlexBasis::Length`, label hiding and the grid measurement fix. Flex role and name move to the shared mechanism |
| Slider and split values | Keep value text. Slider label moves to the shared mechanism |
| Focus into view | Keep: WCAG 2.4.11 |
| CPU rendering | Redesign into the fork as a stopgap (above) |

## Slices

1. AccessKit fork onto release `6d0a5fe`.
2. Xilem fork: the replayed themes onto 0.5.0 (`integration/xilem-0.5.0`), then the reshaping
   above, one theme commit each.
3. Xilem fork: CPU rendering redesign.
4. Recite's Writer on the new pins (MSRV 1.100, `WidgetTag` tests, Parley 0.12, the reshaped APIs).
5. cuebook's lab and dapple's lab, each in its own PR.

## Progress

- Slice 1: done locally on plethu/accesskit `integration/accesskit-0.25` (`609814f`): the consumer
  and atspi-common themes, upstream #891, and `PLETHU.md`. Consumer, atspi-common and unix tests,
  clippy and rustfmt pass with Rust 1.100. Writer's AT-SPI regressions still need to run on it in
  slice 4.

- Slice 2: done locally on `integration/xilem-0.5.0`. The nine non-rendering themes are on 0.5.0
  with tests ported to `WidgetTag`, plus the accessibility properties theme placed before the
  widget themes. The seven per-widget accessibility APIs, `TextAreaLabel`, `PlaceholderTextSize`
  and `scroll_into_middle` are gone. Every commit passes clippy with all features; at the tip,
  rustfmt, default-feature clippy, nextest (389 of 389) and doc tests pass with Rust 1.100.
  `PLETHU.md` is rewritten when slice 3 lands.
- Slice 3: done locally. `Report the window region each paint pass changed` (core) and `Present
  through softbuffer on hosts without a hardware GPU` (winit). The 12 ported damage tests pass;
  at scale 1.0 and 1.5, every frame rendered only within its damage matches a full render pixel
  for pixel through typing, caret blink, scrolling, hover, recolouring, stashing, subwindows and
  resizing. Clippy passes for all features, default features and `softbuffer_fallback` alone;
  nextest 416 of 416. The `calc` example under `MASONRY_PRESENTER=softbuffer` on Wayland logs the
  softbuffer presenter and its screenshot matches the wgpu one. Not yet measured: Writer's
  edit-to-paint and CPU figures against plethu/recite#283, which needs Writer on these pins.
- `PLETHU.md` is rewritten for the series.
- Slice 4: done in plethu/recite#503 for plethu/recite#501, pinning this branch at `8446741` and
  plethu/accesskit at `609814f`, with auto-merge on. Writer builds on 0.5.0 with Rust 1.100; its
  1,135 tests pass, including the AT-SPI exposure and state regressions, and its workspace is
  clippy-clean. Writer changes: accessibility through the core properties and the `Accessibility`
  trait (builder order matters, since the trait wraps the view), `pane` taking the configured
  portal, `named_row` taking `disabled`, an effective-role helper for the keyboard code
  (`AccessibleRole` or the widget's own), `support::access_node` looking nodes up by widget id,
  `ShapedText` aligning as `Label` does under Parley 0.12, and `MasonryState::new` with
  `VelloRenderer`. Allie chose, 2026-12-10, to move all of Recite to Rust 1.100 and current
  dependencies in the same change, before 0.3.0.
- Deferred by Allie, 2026-12-10, to plethu/recite#487 because the machine is busy with other GPU
  and CPU work: Writer's edit-to-paint and CPU figures under `MASONRY_PRESENTER=softbuffer` against
  plethu/recite#283, and blessing Writer's gallery on the new toolkit. The CPU rendering themes
  stay unfinished until the figures are recorded here.
- Fork issues worked before `main` moves, 2026-12-10. Allie asked for as many of the fork's open
  issues resolved here as possible, each designed the way upstream would want it, with the apps
  adapting rather than the fork keeping app-shaped APIs.
  - #16, Flex shrink: `FlexParams::with_shrink`, CSS `flex-shrink` with an auto basis, opt-in,
    clamped at `MinContent`, shared by layout and cross-axis measurement. In the layout theme.
  - #13, label line cap: `Label::with_max_lines` and the view's `max_lines`, ending in an ellipsis
    found by a binary search over the last kept line's clusters, with the full text kept for
    assistive technology. In the text views theme. A cost test holds the search to a few shapes.
  - #14, semantics: four more core properties (`AccessibleHidden`, `AccessibleLevel`,
    `AccessibleLive`, `AccessibleModal`) rather than a wrapper widget, a `disabled(bool, child)`
    view for inert content, and `AccessibilityProperties` so `TextInput` forwards without naming
    them. The fork's own `Label::set_accessibility_hidden` and the label view's
    `accessibility_hidden` go in favour of the property; upstream's `Label::accessibility_hidden`
    builder stays, to keep the diff from upstream small.
  - #15, view testing: `xilem::testing::ViewHarness` behind a `testing` feature, as its own theme
    after CPU rendering, plus `TestHarness::accessibility_click_on` flushing its actions.
  - #17 evaluated: Writer keeps `NumberField` (Masonry's `StepInput` lacks numeric value and
    range for assistive technology, `SetValue`, bound-aware actions and a view), `reveal_focused`
    for focus it moves itself, and `FitContent` (it sizes the portal around its content, which
    `content_fits` doesn't). Its radio and modal Tab handling may go once it uses roving radios
    and `disabled`.
  - `test_util` moved into the accessibility properties theme, whose `disabled` test uses it.
  - Checking each theme commit in its own target directory found upstream's
    `portal_accessibility_node_exposes_scroll` failing from the transform theme until the
    portals theme: rebuilding only where a widget's own transform changed misses a portal's
    scroll position, which is in its own node. The portals theme's accessibility updates on
    panning moved into the transform theme. Every theme commit now passes clippy (all features)
    and nextest on its own.
- Moving Writer onto these pieces (plethu/recite#507) added to the series, 2026-12-10:
  - A `passthrough(child)` view over Masonry's `Passthrough`, in the accessibility properties
    theme. Writer's group helpers first used `sized_box`, which turns a parent's stretch request
    into content sizing and broke 15 layout tests; `Passthrough` redirects measurement, as
    Writer's own `Group` widget did, so a region can carry the properties with no change on
    screen. Writer's `Group` widget is gone.
  - `ViewHarness` gained `state_mut`, `harness`/`harness_mut`, `handles_actions`, `root_widget`
    (the view's own widget inside the window-style root), and a `settle` that delivers pending
    actions before rebuilding and redraws until nothing new arrives. `xilem` re-exports `testing`.
  - Moving Writer's `Mounted` onto `ViewHarness` is held back. Three of Writer's undo-history
    tests pass only when actions are delivered as a batch and the view rebuilt once, as
    `Mounted` did; xilem's `MasonryDriver`, which Writer runs, rebuilds after each action, as
    `ViewHarness` does. Four more tests differ for a structural reason not yet found. Both are
    recorded on plethu/recite#507 to investigate before `Mounted` moves.
- Each fork's `main` moved onto its integration branch on 2026-12-10 (plethu/xilem `788b327`,
  plethu/accesskit `609814f`), with the old series tips tagged `series-before-xilem-0.5.0` and
  `series-before-accesskit-0.25`. plethu/recite#503 merged on the pre-squash revision, kept
  reachable by the `recite-503-pin` tag until plethu/recite#506 pins `main`.
- Added a theme for baseline-aligned rows (plethu/recite#486) on 2026-12-12. Previously, a
  baseline-aligned row was measured at its tallest child's height, so wrapped speaker names in
  Writer's margin ran into the next speaker. Rows now measure where their children's baselines fall
  using a new `Widget::measure_baselines`; PLETHU.md describes the change and its tests. The theme
  is not being raised upstream for now because it overlaps linebender/xilem#1803 and the release
  cannot wait on that discussion. It sits on top of `main` as its own commit rather than being
  folded into the flex and grid sizing theme, so `main` is not rewritten and the revisions Writer
  has pinned stay reachable.
- Extended the view harness theme (#15) for plethu/recite#507 on 2026-12-12. `ViewHarness` now finds
  nodes with `get`, `try_get` and `all` over a `Query` instead of `find_by_name`, following Testing
  Library and egui_kittest; PLETHU.md gives the rules. An adversarial review found a lookup
  quadratic in its matches, captions hidden or counted twice, results changing with scope, and
  repeated conditions replacing each other. All were fixed before landing. The change sits on top of
  `main` as its own commit, so `main` is not rewritten and Writer's pinned revisions stay reachable.
- Fixed two view harness faults found during Writer's move onto `ViewHarness` (plethu/recite#507)
  on 2026-12-12. Lookups matched generic containers that assistive technology ignores, so a named
  text input matched twice. `TestHarness::redraw` left the actions submitted by its passes unqueued
  until the next input, so a virtual list opened by a rebuild never loaded its items. The same move
  added `ViewHarness::wait_for_message` and `ViewHarness::settle_with`, so Writer's gallery can
  wait for its live workers' replies and run its native host's keyboard upkeep where the host runs
  it, rather than keep its own proxy and settle loop. PLETHU.md describes all four changes, and
  each has a test. Two adversarial reviews found a focused container hidden from lookups, a skipped
  render snapshot that redrew another way, and an upkeep that never saw what input did before the
  input's actions arrived, unlike the host's; all three were fixed before landing. All four changes
  sit together on top of `main` in their own commit.
- Then slice 5: cuebook's lab and dapple's lab, once their CI starts jobs again.
