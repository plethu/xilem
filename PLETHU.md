# plethu patches to Xilem and Masonry

This fork's `main` sits on top of Xilem 0.5.0 (`0762143`) and carries the Masonry and Xilem changes needed by plethu's native apps. They are split into one commit per theme, in the order below, so any theme can be dropped or proposed upstream on its own. The goal is to stop forking (#1): each theme is either a gap any Xilem app would hit, shaped as something Linebender could take, or it belongs in the app that needs it.

| Project | Relies on |
| --- | --- |
| [Recite](https://github.com/plethu/recite)'s Writer | every theme |
| [cuebook](https://github.com/plethu/cuebook)'s lab | CPU rendering, the accessibility properties, and the slider, label, flex, portal and focus work added for it |
| [dapple](https://github.com/plethu/dapple)'s lab | CPU rendering |

Each project pins a revision of `main`. `masonry_winit` depends on [plethu/copypasta](https://github.com/plethu/copypasta)'s `main` by revision for the clipboard change, so apps need no Copypasta patch. Writer's screen-reader fixes depend on [plethu/accesskit](https://github.com/plethu/accesskit)'s `main`, which apps patch for `accesskit`, `accesskit_consumer`, `accesskit_atspi_common` and `accesskit_unix`. None of these changes is upstream yet. Every section notes when its patch can go: once equivalent upstream behaviour lands and the projects' checks pass on it.

## Host and platform

Closing the app through an accessibility action now exits cleanly. An embedding host that changes focus or scrolling directly on a `RenderRoot` calls `flush_signals` so redraw and accessibility updates finish without waiting for another input event. The clipboard is built from the display the app owns, which requires the Copypasta fork, and a failed clipboard write is logged instead of panicking. No unsafe-code lint exception is added to Masonry. Drop each of these when upstream matches this behaviour; the clipboard change needs plethu/copypasta#3 upstream first.

## Accessibility updates

In Masonry's compose pass, an accessibility node is rebuilt only when that widget's own transform changes. Upstream marks every descendant of a moved widget even though AccessKit nodes carry parent-relative transforms and the descendants themselves are unchanged. Panning Writer's map used to resend every mounted card's subtree each frame as a result. Paint is still requested for the whole subtree. `compose_accessibility` checks the emitted node set and consumer-computed descendant bounds, and Writer's map panning regression bounds nodes per pan frame. Platform adapters must derive descendant geometry from ancestor transforms, which Writer's AT-SPI exposure regressions verify.

## Accessibility properties

Any widget can carry an accessible name, description, role, invalid state, level, live setting and modal state, or be hidden with everything inside it, through eight core properties: `AccessibleLabel`, `AccessibleDescription`, `AccessibleRole`, `AccessibleInvalid`, `AccessibleLevel`, `AccessibleLive`, `AccessibleModal` and `AccessibleHidden`. Like `Background`, every widget accepts them, and the accessibility pass applies them after the widget has built its own node, so the app's choice replaces the widget's default. Xilem's `Accessibility` trait, beside `Style`, gives every view a method for each. Together they make any container a named group, list, tab list, dialog, heading or live region without a wrapper widget (#14), so Writer's `Group` can go. Xilem's `passthrough(child)` view hosts a child in Masonry's `Passthrough`, a box with no layout, drawing or semantics of its own, so a region can carry these properties while its child keeps its own role. Xilem's `disabled(bool, child)` view disables any view's widget and its descendants without a widget of its own, for the content behind a modal surface; with `accessibility_hidden` it covers that content for assistive technology too.

This replaces seven separate per-widget overrides the previous series carried (on `Button`, `RadioButton`, `Portal`, `VirtualScroll`, `Slider` and `Flex`, and a `TextAreaLabel` property). Writer names scroll regions, tabs, toggles and fields with it, and cuebook's lab reads each heard entry as one list item, a `Flex` row given `Role::ListItem` and a name. `TextInput`'s own node is a generic container that assistive technology skips, so it forwards these properties to its text area, as upstream already forwards caret and selection colours. Masonry core owns the list (`is_accessibility_property`, and `AccessibilityProperties` to read and write them together), so that forwarding names no property itself.

Drop it when upstream gives widgets a way to override their semantics.

## Text editing and text views

`TextArea` has bounded undo and redo. Unhandled Control and Meta chords are rejected, while explicit AltGraph and Option text still goes through, so they reach upstream's `UnhandledTextEvent`.

Xilem's `text_input` and `prose` views accept a `line_height` builder, just as `label` does. The view applies it to the inner `TextArea` when building the widget so the first frame uses it, and reinserts it on rebuild whenever the value changes. Its default is `theme::TEXT_LINE_HEIGHT`, which `default_text_styles` already set. `prose` also accepts a chosen font, and a `label` view's `overflow_wrap` lets a wrapping label break a word too long for its line. The `text_input` view sets its placeholder in the field's own font, size, weight and line height, which upstream's TODO in `TextInput` asks for, through `TextInput::with_placeholder_style`, the build-time counterpart of `placeholder_mut`.

A wrapping `Label` can stop at a number of lines with an ellipsis (`with_max_lines`, and the `label` view's `max_lines`), while its accessibility node keeps the whole text and its own layout (#13). The cut falls at a logical cluster end on the last kept line, found by a binary search over that line's clusters, so its cost follows one line's length rather than the text's; `the_ellipsis_search_shapes_a_bounded_number_of_candidates` holds it there. cuebook's lab can drop its character-count `clipped_to`. Writer's `ShapedText` keeps its byte-range styles, which `Label` doesn't take.

Writer sets Literata at 1.45 on its manuscript inputs. These stay until upstream views provide the same.

## Portals and scrolling

`Portal` normalises its scroll bars after its content resizes. A `focusable` flag, which Xilem's `portal` view exposes, keeps a portal out of the Tab order, though unhandled key events from focused descendants still bubble to its keyboard scrolling. Because Masonry caches `accepts_focus` when a widget is added, an `accepts_focus_changed` context method re-reads it in the next focusable pass. A portal that loses focusability while focused keeps focus until it moves. Viewport changes request an accessibility update so `scroll_y` does not go stale, since compose no longer rebuilds the portal's own node (`portal_accessibility_node_exposes_scroll`).

With `content_fits`, a portal sizes its content to the view, growing past it only to the content's minimum, and sizing exactly to the view along a constrained axis. That lets cuebook's lab page fill a tall window and scroll in a short one while its heard list keeps room for a few lines. Writer's own `FitContent` overlaps with it (#17).

`ScrollBar` paints its thumb from a `ScrollThumbColor { fill, edge }` property instead of the `SCROLLBAR_COLOR` and `SCROLLBAR_BORDER_COLOR` constants, which stay the defaults, avoiding a white thumb in a dark window. Drop these as upstream portals and scroll bars gain them.

## Buttons and choice controls

`Button` accepts a `ButtonAccessState` (`with_access_state`, `set_access_state`), writing its `expanded`, `selected` and `toggled` values to the AccessKit node; Xilem's `button` view adds builders for them. Writer uses these instead of "▸/▾" in disclosure names, for selected picker and list rows, and for toggles such as "Pin reference". A `toggled` value causes AT-SPI to expose a toggle button with a pressed state. `DisclosureButton` reports its disclosed state as `expanded` and advertises `Click`.

A `focusable` flag (`with_focusable`, `set_focusable`, and `focusable` on the view) lets Writer build roving-focus tab lists: buttons given `Role::Tab`, a name and `selected` through the accessibility properties, inside its own `TabList` group, where only the selected tab is focusable and Writer handles the arrow keys. A non-focusable button behaves like `tabindex="-1"`: Tab skips it, while pointer presses, `request_focus`, `set_focus` and AccessKit's `Focus` action still focus it, and it still activates. AT-SPI exposes such a node as a selectable, selected page tab.

Key activation now requires the button to have received the key's press as well as its release. Upstream fires on any Enter or Space release, so pressing Enter in a field that opens a dialog focused on its primary button also confirmed the dialog: Writer's inline rename could stage a project-wide rename from the keystroke meant to review it. `a_key_released_without_its_press_does_not_activate` covers this.

Checkbox and radio indicators take their side and gap from a `CheckmarkSize` property, shared across mount and live property changes, instead of theme constants. Each piece can be dropped when upstream controls support it; key arming and the disclosure state are bug fixes worth proposing first.

## Virtual scroll lists

`VirtualScroll` takes the same focusable flag as `Portal`, and scrolling requests an accessibility update so the node's scroll position and actions stay current. Writer's picker results use this.

Overscan is configurable via `with_overscan` (and `overscan` on the view), setting how many viewport lengths of items stay loaded on either side of the view instead of a fixed one before and two after; those remain the default as `VirtualScroll::DEFAULT_OVERSCAN`. Writer's beat list loads one row on either side of the rows in view, so a scene of thousands of beats mounts about a dozen rows.

`scroll_into_view` scrolls an item into view placed by understory's `ScrollAlign`, which `VirtualScroll` already uses: `Nearest` moves only as far as needed to show the whole item, and `Center` brings it to the middle. The view's `reveal` builder calls it whenever its index changes, aligned by `reveal_align`, which is how Writer's beat list follows the selected beat without moving the list when a beat already in view is pressed. A list at its start or end leaves wheel events unhandled so they bubble to an enclosing `Portal` instead of both scrolling at once.

A child that falls outside the loaded range is stashed before the driver removes it. Previously, a relayout in between, such as scrolling a short list far and then resizing it, panicked while measuring it. Layout now unstashes each child before measuring and stashes it again if it is still outside. This stays until upstream virtual scroll handles each of these.

## Layout

`FlexBasis::Length` gives a flex child a fixed basis before free space is shared, so a flexible child holds that minimum while the row has room for every basis. Writer's file tab stays at least 96px wide and grows from there. A row of parts reads as one item by hiding the parts (`AccessibleHidden`) and naming the row through the accessibility properties.

`FlexParams::with_shrink` lets a flex child give up main-axis length when the row's bases don't fit, in proportion to its shrink factor times its basis and never below its `MinContent` length, as CSS's `flex-shrink` does with an auto basis (#16). It is opt-in: the default factor of zero leaves every existing layout unchanged. Both layout and a parent measuring the row's cross length shrink the same way, so wrapping text in the shrunk child sets the row's height. Writer's speaker control wraps a long name in what its chevron leaves (plethu/recite#486).

`Grid` sizes its columns first and then measures each child's height at the width of the columns it spans. Upstream measured every child at the grid's full width, both in layout and when a parent measured the grid's height, leaving wrapping text in a narrower column with a row sized for fewer lines that ran into the row below (plethu/recite#453). An empty-column grid keeps its rows at the grid's width. `wrapped_text_sets_its_row_at_its_columns_width` covers both paths. Remove each part when upstream layout covers it.

A row that aligns children by `FirstBaseline` or `LastBaseline` is now as tall as its aligned children reach, matching how CSS sizes a flex line. Its height is the deepest first baseline plus the deepest extent below a first baseline, and the same applies for last baselines. Upstream measured the row at its tallest child's height, then shifted children to the shared baseline in `layout`. When the tallest child had a shallower baseline than its neighbours, it ran past the row's bottom into whatever came next. In Writer, speaker names wrapping in a small-type margin beside larger manuscript text ran onto the next speaker (plethu/recite#486). Measuring needs a child's baselines before any layout, so `Widget::measure_baselines` reports where `layout` would set them at a given size. `MeasureCtx::compute_baselines` queries a child and caches the result beside its measurements. `MeasureCtx::derived_baselines` gives a wrapper the baselines `LayoutCtx::derive_baselines` would set, rounding the child's origin the same way. `compute_size` is available while measuring, so a wrapper sizes its child as its `layout` does. Every widget that sets or derives baselines reports them, including Writer's own. `Flex`, `Grid` and the selector menu share their arrangement between `layout` and `measure_baselines`. `Flex` measures a row's height with the same main-axis lengths that layout gives its children. With debug assertions enabled, layout panics when a widget's baselines differ from what it reported for the same size. It also warns once per widget when a widget sets baselines it never measured. As in CSS, a row's baseline-aligned children are now sized to their content height in both measuring and layout rather than filling the row. That way their baselines do not depend on the row's height. Masonry's baseline snapshots change because of that sizing, and because `Grid` now takes its own baselines from its children's rounded origins, as placing them does. `measured_baselines_match_laid_out_ones` lays out every Masonry widget that can sit in a row and sets or derives baselines. It does this in both kinds of row and at fractional offsets. The subwindow widgets were checked by review. `baseline_rows_measure_children_at_their_laid_out_widths` covers shrinking and flexible children. `nested_baseline_rows_ask_each_widget_a_bounded_number_of_times` keeps nested rows at one baseline query per widget until a widget inside requests layout. Linebender has not been asked about this yet. It touches the same code as their open snapping rework (linebender/xilem#1803). Remove this change when upstream measures baseline alignment.

## Slider and split values

Sliders take `accessible_value_text`, and both sliders and splits set their string value only from text meant to be spoken while continuing to report the number as before. AccessKit publishes that string as AT-SPI `Value.Text` from its #891, which the accesskit fork carries until it is released, so leaving a split's width or a slider's bare number in it would have them read as floating-point digits. This can go when upstream sliders and splits speak their values the same way.

## Focus into view

Moving focus with Tab, Shift-Tab or AccessKit's `Focus` action brings its widget into view, matching an accessibility `ScrollIntoView`. Previously, tabbing to a control below a scroll view's fold left it hidden both from sight and from assistive technology, since AccessKit only gives assistive technology what is in view. Pointer presses do not scroll, so content never moves under a held button, and neither does the app's own `focus_on`, letting Writer's map keep managing its scroll. As `request_scroll_to` documents, the scroll pass asks only the target's ancestors to pan, so a focused scroll view keeps its place; like Masonry's, it honours only one scrolling ancestor. This meets WCAG 2.4.11; remove it when upstream focus brings its widget into view.

## CPU rendering

These two themes are the least aligned with upstream. They exist so Writer stays usable on hosts with no hardware GPU, where Masonry otherwise renders through an emulated GPU such as llvmpipe or panics when wgpu has no adapter at all. They are a stopgap for that situation, not a design upstream has agreed to.

### Damage reporting

The paint pass reports damage regions (linebender/xilem#789). `VisualLayerPlan::damage` lists the window rectangles that changed since the previous frame using each widget's recorded draw bounds rather than its layout box. That covers moved, resized, stashed, added, removed and reordered widgets, scrolled viewports and subwindows, and diffs a repainted widget's old and new scenes so only changed draws count. Widgets' window transforms include where their subwindow sits, so tracking needs no knowledge of how a host composites layers. Full damage is reported on the first frame, on resize, scale factor and default property changes, when subwindows are reordered, around debug and inspector overlays, and past 60% of the window. A public `CullingSink` uses the same draw bounds to drop draws outside a region before they reach a renderer. Twelve tests in `masonry/src/tests/damage.rs` cover what each kind of change damages.

### Presenting through softbuffer

With `softbuffer_fallback`, which `xilem` forwards, `masonry_winit` presents through `softbuffer` whenever every wgpu adapter is a CPU implementation or wgpu cannot present to the window. Going through wgpu on a CPU-only adapter only adds an emulated GPU copy. Upstream's #1882 says `masonry_winit` should eventually get a dedicated fallback renderer built on `imaging::ImageRenderer`, and this follows that shape: the presenter draws the same composed scene as the wgpu path through any `ImageRenderer`, and only its constructor names Vello CPU. `vello_cpu_multithreading` lets Vello CPU use its worker pool. The choice is logged once with `presenter="softbuffer"` and a reason, and `MASONRY_PRESENTER=softbuffer|wgpu` overrides it.

Each window keeps a framebuffer. Damaged rectangles are widened to Vello CPU's 256×4 wide tiles and re-rasterised by rendering the frame clipped to each one, culling draws outside it. Because Wayland's compositor keeps the window's buffer, Wayland presents only the damage. X11 and Win32 can discard window contents, so presents there cover the whole window, which is a copy: rasterising stays limited to the damage. At scale factors 1.0 and 1.5, `damage_limited_rendering_matches_full_rendering` renders every frame of a typing, scrolling, hovering, recolouring, stashing and subwindow sequence both ways and finds them identical pixel for pixel.

The previous design measured, on a 4-core host with no GPU, Writer's rasterising per keystroke at a 3.4 ms p50 against 12 ms in full, and typing at 0.66 cores against 1.1–1.2 through llvmpipe (plethu/recite#283). This redesign has not been measured yet; those figures are what it must match.

The way to similar gains upstream is in pieces: damage reporting through #789, which also needs the Masonry-side culling #1883 mentions; a CPU presenter in `masonry_winit` as #1882 describes; and, in `imaging`, image targets with a row stride or a sub-rectangle, which would remove the full-size render and copy per region. Drop these themes as each lands.

## Mounting views in tests

`xilem::testing::ViewHarness`, behind a `testing` feature, mounts an app's view from its state in Masonry's `TestHarness` without a window (#15). `settle` delivers the actions widgets emit and the messages tasks and workers send through its proxy, rebuilding after each as `MasonryDriver` does, then rebuilds from the state, which a test can change through `state_mut`, and redraws, repeating until a redraw raises nothing new, as a virtual list does when it asks for the items it has scrolled to; `root_widget` is the view's own widget inside the root an app's window would add; `find_by_name` finds a control by the name AccessKit's platform adapters give it, skipping hidden content; and the harness renders at whatever size and scale its parameters give. It replaces the do-nothing proxies and hand-written build, settle and render steps in Writer's `Mounted` and gallery stage, cuebook's gallery test and dapple's `offscreen`. `TestHarness::accessibility_click_on` now flushes the actions it causes, as every other input method already did. Drop the theme when upstream Xilem offers view-level test support.
