# plethu patches to Xilem and Masonry

This fork's `main` is upstream Xilem's `main` at `57a920fe8`, past 0.5.0, plus the changes plethu's
native apps need, one commit per theme, so any theme can be dropped or proposed upstream on its own.
The goal is to stop forking (#1): a theme is either a gap any Xilem app would hit, shaped so
Linebender could take it, or it belongs in the app that needs it. Each theme goes once upstream
covers it and the apps' checks pass without it.

Recite's Writer, cuebook's lab and dapple's lab pin revisions of `main`. `masonry_winit` takes
[plethu/copypasta](https://github.com/plethu/copypasta) at
`69dbd15657bc2e8f9753d6e8192a1b84138a22f2`.

All of AccessKit comes from [plethu/accesskit](https://github.com/plethu/accesskit) at
`02c9cc8502018e501ca707cb29ea9d59e9129ddc`, so an app gets that fork's changes without a patch
of its own. An app that names an AccessKit crate uses the same address and `rev` with all 40
digits. Cargo treats a shorter `rev` or a `branch` as a different source, even at the same commit,
so the types don't match.

Imaging comes from [plethu/imaging](https://github.com/plethu/imaging) at
`10b787a1fdbb937bbe2a4a4ac97528f6448e1805` in the same way, and an app that names one of its crates
does the same.

## Host and platform

An accessibility close exits cleanly, a failed clipboard write is logged instead of panicking, and
the clipboard is built from the display the app owns (needs plethu/copypasta#3 upstream).
`MasonryApp::flush_signals` lets an embedding host finish redraw and accessibility updates after
changing focus or scrolling on the `RenderRoot` directly.

Call `RenderRoot::set_debug_shortcuts_enabled(false)` before dispatching events to let widgets
and the host use F11 and F12 (#33). The shortcuts are on by default in all builds.
`toggle_widget_inspector` and `toggle_debug_paint` let a host put the same tools behind its own
bindings.

Hosts with their own event loop can mount a view with `xilem_masonry::ViewDriver` (#41).
Create a `RenderRoot` with the returned widget and queue its action signals in order. Call
`settle` after input or a task wakeup, and again on a later turn if it reaches the work limit.
Use `state_mut` and `rebuild` for host-initiated changes, and call `teardown` before discarding
the root. The host chooses when to redraw and how to route focus and other signals.

Embedded hosts can use `RenderRoot::covers` to ask whether the UI covers a point in logical
pixels. Transparent layout leaves the host's content available. Focusable controls and the
rounded geometry of styled backgrounds and borders count. A gradient with any visible stop
counts across the fill. Custom widgets can override `Widget::covers` for their own drawing,
including any clip applied in `paint`. Hosts still choose how to route modal and captured input.

Forward pointer events with a stable, distinct `PointerId` per live contact and reserve
`PointerId::PRIMARY` for the mouse. Events without an ID share the primary stream. Use
`RenderRoot::pointer_capture_target_for` with the event's ID when deciding whether your host
or Masonry owns that pointer. `pointer_capture_target()` still reports any capture, preferring
the primary pointer. `pointer_position` and `pointer_hover_target` also take an ID.
Forward leave, cancel, lift, and window focus loss so Masonry can retire the corresponding
state. `masonry_winit` assigns distinct IDs even when different touch devices reuse raw IDs.

Widget event handlers capture, release, and query the event's pointer with the existing context
methods. Use `EventCtx::is_pointer_hovered()` for click eligibility and `is_hovered()` or
`is_active()` for aggregate styling. A completed `Button` activation clears the other captures
on that button. The window cursor and hover tooltips follow the mouse, and keyboard focus is
shared by all pointers.

A test no longer writes a log of everything into the temporary folder, unless `MASONRY_TEST_LOG` is
set, and an app in a debug build keeps its last five (linebender/xilem#1556).

## Accessibility updates

Compose rebuilds a widget's accessibility node only when its own transform changes. Upstream marks
every descendant of a moved widget, although AccessKit transforms are parent-relative, so panning
Writer's map resent every card each frame.

`RenderRoot::handle_access_event` ignores requests targeting the window root node, removed widgets,
or other non-widget nodes instead of panicking, and routes `ScrollIntoView` (and `SetTextSelection`)
targeting a widget's child nodes such as `Role::TextRun` to the owning widget using the child
node's bounds (#35).

`RenderRootOptions::window_title` and `RenderRoot::set_window_title` give the root `Role::Window`
node an accessible label when non-empty, wired through `masonry_winit` and `xilem` so Linux screen
readers receive the window name over AT-SPI (#36).

## Accessibility properties

Eight core properties (`AccessibleLabel`, `AccessibleDescription`, `AccessibleRole`,
`AccessibleInvalid`, `AccessibleLevel`, `AccessibleLive`, `AccessibleModal`, `AccessibleHidden`)
apply to any widget after it builds its node, with an `Accessibility` view trait beside `Style`
(#14). They replace per-widget name and role overrides. `TextInput` forwards them to its text area,
whose node assistive technology reads. The `passthrough` view lets a region carry them without a
semantic wrapper, and the `disabled` view disables a subtree, such as content behind a modal.
When `AccessibleRole` overrides a `Label`'s role away from `Role::Label`, the label preserves its
full text as the node's label unless `AccessibleLabel` overrides it (#20).

## Text editing and text views

`TextArea` has bounded undo and redo, rejects unhandled Control and Meta chords so they reach
`UnhandledTextEvent`, and advertises and handles AccessKit `Action::SetValue` on enabled editable
text areas for AT-SPI `EditableText.SetTextContents` (#21). `text_input` and `prose` take
`line_height`, `prose` takes a font, `label` takes `overflow_wrap`, and a `text_input` placeholder
uses the field's own text style, as upstream's TODO asks. A wrapping `Label` can stop at `max_lines`
with an ellipsis while its accessibility node keeps the whole text (#13).

Set the app's text size with `masonry::theme::set_default_text_size(&mut properties, size)`,
starting with `theme::default_property_set()` or the app's own look. This sets `TextSize` for
`Label` and both kinds of `TextArea`, including text inside controls and input placeholders.
Pass the properties at startup or replace them with `RenderRoot::set_default_properties` while
the app runs. In Xilem, pass them through `XilemAppParams::with_default_properties` at startup
or `WindowView::with_default_properties` when changing the look. An explicit `FontSize` style
or `.text_size(…)` takes precedence. Reinstall the original properties to reset the app size.
When setting or removing a font size, the previous value is `None` if the widget was using
the theme size, even when the theme and the new size match.

## Protected text input

### IME purpose

`masonry_core` adds `ImePurpose` (`Normal`, `Password`, `Terminal`, mirroring winit),
`Widget::ime_purpose`, `MutateCtx::ime_purpose_changed` (following `accepts_focus_changed`), and
`RenderRootSignal::ImePurpose`. `masonry_winit` forwards the signal to `Window::set_ime_purpose`
and resets it to `Normal` on `EndIme`, so Wayland compositors and input methods treat password
fields as sensitive data (#23). This piece can go upstream on its own.

### Masked password entry

Editable `TextArea`, `TextInput`, and `xilem_masonry`'s `text_input` view support protected
password entry (`with_protected`, `set_protected`, and `.protected(bool)`) (#23). Protected fields
render bullets through a parallel masked editor aligned to Parley's grapheme clusters (driving
pointer, keyboard, and AccessKit `SetTextSelection` navigation through the bullet layout), expose
`Role::PasswordInput` with bullet-only `TextRun` nodes so screen readers keep character count,
caret position, and selection without receiving plaintext, disable clipboard copy, cut, and undo
history while keeping paste working, omit debug text, and clear widget-held text on clear and
drop. Plaintext copies still pass through `String`-based `TextAction`, event, and view payloads;
the protection covers display, clipboard, accessibility, IME hints, debug output, and undo history
rather than cryptographic memory erasure. Upstream would likely prefer a display transform in
Parley's `PlainEditor` over a parallel editor.

## Portals and scrolling

`Portal` keeps its scroll bars where a new layout would put them, however it was scrolled, and
finite along an axis with nothing to scroll. Its shared offset logic also covers upstream
linebender/xilem#1905. It can leave the Tab order (`focusable`), keeps
`scroll_y` current for assistive technology, and with `content_fits` sizes its content to the view
(#17 tracks the overlap with Writer's `FitContent`). `ScrollThumbColor` replaces the scroll bar
colour constants so dark themes don't get a white thumb. The thumb of a bar that is too short for it
is half of the bar, so that it can be dragged; upstream's runs out of the bar.

Mark rows with `NewWidget::with_snap_area`, `MutateCtx::set_snap_area`, or
`xilem_masonry::views::snap_area` to opt into vertical snapping. Mark a group around
those rows to bring its start into view with a row when there is room. `ScrollHint`
draws arrows and clips the Portal's content around whole rows, leaving scrollbars
usable and offscreen rows reachable by focus and AccessKit. A row taller than the
space between the hints can scroll through the view.

`Portal::get_viewport_pos` returns the requested offset, including accumulated wheel
motion. `Portal::resting_viewport_pos` returns the snapped offset used for display
and the Portal's AccessKit scroll position. Hosts can send controller directions
through `RenderRoot::focus_toward` and query pointer coverage with `RenderRoot::covers`.
When a winit host calls the render root directly, `MasonryApp::flush_signals` delivers
the resulting redraw and accessibility updates.

## Buttons and choice controls

A selector names each open option from the corresponding choice (#88).
AccessKit does not derive a listbox option's name from its child label.

`Button` reports expanded, selected and toggled state (`ButtonAccessState`) and can leave the Tab
order while still taking focus by pointer or AccessKit, for roving-focus tab lists. Key activation
on `Button`, `Switch`, `Checkbox`, `RadioButton`, `DisclosureButton`, and `Selector` requires both
the key press and its release, so a release that arrives after a dialog opens can't confirm it, and
marks the widget active via `set_active` while the key is held so `Selector::with_active(true)`
styling and repaints apply across pointer movement and clear on release, focus loss, window blur,
or disable (#28). `DisclosureButton` reports `expanded`, and `CollapsePanel` labels its disclosure
button from its header label (#47). `CheckmarkSize` replaces the indicator size constants. The
checkbox centres its box and mark beside the label as upstream does, with the configured size and
pixel snapping.

`Selector`, `SelectorMenu`, and `SelectorItem` implement the select-only combobox keyboard and
accessibility pattern (#37). `ArrowDown` and `ArrowUp` open a closed `Selector` without trapping
spatial `focus_toward`, opening focuses the selected `SelectorItem`, `ArrowDown`, `ArrowUp`, `Home`,
and `End` move focus within the menu while clamping at its ends, `Enter` and `Space` confirm,
`Escape` closes and restores focus to the `Selector`, and `Tab`, Shift-`Tab`, clicking outside, or
losing focus closes the menu cleanly while continuing `Tab` navigation from the `Selector`.
`Selector` exposes `expanded`, `has_popup`, `controls`, its selected `value`, and
`Action::SetValue`; `SelectorMenu` exposes `Role::ListBox` with `size_of_set`; and `SelectorItem`
accepts focus, exposes `Role::ListBoxOption` with `selected` state, and handles `Action::Click`.

A `Switch`'s track takes a `TrackLength`, or is twice as long as it is thick as upstream's is. Its
thumb keeps as far from the track's ends as from its sides (#45), only the primary button presses
it, and like a `Button` it ignores the release of a key pressed elsewhere. A disabled `Switch` or
`Slider` is painted in the colours it is given, with the default theme giving them fainter ones
(#44); upstream fades both whatever their colours. The default theme also makes a `Switch` a pill at
any thickness, and the empty part of a `Slider` light enough to see. A look that replaces the states
of one of these with `insert_stack` has to give the colours for `with_disabled(true)`: `TrackColor`
and `ThumbColor` of a `Slider`, `Background` and `ThumbColor` of a `Switch`, and, as upstream,
`Background` and `CheckmarkColor` of a `Checkbox` or `RadioButton`. Colours set on a widget itself
hold in every state.

`Outline` is the line drawn around a `Checkbox`, `RadioButton`, `Slider` or `Switch`, so each state
can have a width, radius and colour of its own (#43). Upstream draws a fixed line while one is
hovered or focused, and changes only its colour, along with the box's: `Outline::Auto`, the default,
is that. A `Switch` has only a border there. A `ScrollBar` has the line along its inside, and stays
shown while it has the focus; upstream's takes the focus for keyboard users, but nothing shows it.
The default colour of the focus is white, which can't be seen on a light ground: a light look has to
set `BorderColor` or `Outline` for `with_focused(true)`. So does a look that replaces the states of a
`ScrollBar` with `insert_stack`, as without a colour no line is drawn.

A focused `Portal` or `VirtualScroll` has an `Outline` along its inside, over its content, so that
someone with a keyboard sees what the next arrow scrolls (#69). `Outline::Auto` is a white line and a
black one there, as anything can be behind it. It covers 2 px of content that goes to the edge, unless
the area has that much `Padding`. Upstream shows nothing.

## Virtual scroll lists

`VirtualScroll` takes the `Portal` focusable flag, keeps its accessibility node current while
scrolling, has configurable overscan, and scrolls an item into view by understory's `ScrollAlign`
(`scroll_into_view` and the view's `reveal`). At either end it lets wheel events bubble to an
enclosing `Portal`. Children outside the loaded range are stashed before removal, which fixes a
panic when a list is laid out again after scrolling far.

A descendant that asks to be scrolled to shows whole wherever the list is, in each direction.
Upstream forgets how far the list is into its first row, and scrolls a reversed list the wrong way.
Rows that load before it don't move it: a list keeps its place by the first row in view that is
loaded, and keeps how that row is rounded to device pixels.

A list whose host hasn't answered a request for rows after some frames logs an error and asks again,
in every build. Upstream panics in a debug build, which a host that is only slow meets too.

## Layout

`FlexBasis::Length` gives a flex child a fixed basis. `FlexParams::with_shrink` gives up main-axis
length like CSS `flex-shrink` with an auto basis, never below the child's min-content (#16). `Grid`
measures each child at the width of the columns it spans, not the grid's full width, so wrapped text
no longer overruns its row. Baseline-aligned rows are as tall as their aligned children reach, as in
CSS, through `Widget::measure_baselines`. Upstream uses the tallest child's height, so a
shallow-baseline child runs into the next row. That change overlaps linebender/xilem#1803. `OneOf`
widgets pass their child's baselines up, so an `Either` in a baseline-aligned row lines up with its
neighbours; upstream's set no baselines and align by their bottom edge. Flex measures a child whose
dimensions fix its cross length at that length, as CSS does, so a fixed-width label in a column
wraps where it is laid out; upstream measures it at the column's width.

## Pixel snapping

Each edge of a box or a clip is rounded to a device pixel once, from where layout puts it in the
window. Upstream rounds to logical pixels, from the parent's rounded edge, which blurs lines at 125%
or 150% and adds up in nested widgets (linebender/xilem#1264). The rounding is one step of the compose
pass (`WidgetState::align`), so layout sees only exact places, and a widget that moves has its
descendants' edges rounded again without being laid out. `run_layout` and `place_child` are unchanged.

Upstream's drafts round in device pixels too. linebender/xilem#1803 and #1876 both do it before
`Widget::layout`, so that a widget is laid out at its rounded size; #1876 merges `run_layout` and
`place_child` for that, and lays out again when a widget moves by part of a pixel. It also rounds
inside a transform that scales, which this doesn't.

Around it:

- `WindowEvent::Rescale` lays everything out again, at the next `Resize` or redraw.
- Borders are a whole number of device pixels wide, in layout too, so a child can't cover its parent's
  border. Padding takes up the difference (`BorderWidth::snapped_with_padding`), so labels line up
  whatever borders are around them.
- Rows that a `VirtualScroll` moves together are rounded together, and its first and last row end at
  the edges of the view (`ComposeCtx::snap_scroll_translation`).
- `PaintCtx::snap_rect`, `snap_edges` and `snap_outline` put what a widget paints itself on device
  pixels. Masonry's own widgets use them.

Drop the rounding when upstream has its own. The borders and the three `PaintCtx` methods need only the
scale factor, and can stay or go apart from it.

## A row that turns into a column

`RowOrColumn`, with the view `row_or_column`, places its children in a row of equal widths, or in a
column if one of them wouldn't fit in its share. The buttons of a dialog need it, as a translation or
a larger font can make them too long for a row. Upstream's `Flex` doesn't wrap, and wrapping would
leave them at different widths. Drop it if upstream gets a container that does this.

## Keyed child reconciliation

`keyed_flex`, `keyed_flex_row`, and `keyed_flex_col` in `xilem_masonry` reconcile dynamic child
lists by caller-supplied keys using Masonry `Flex::swap`, `insert`, and `remove` (#22). Surviving
children keep their `WidgetId`, AccessKit/AT-SPI identity, keyboard focus, view state, and
message routes across reorders, insertions, and removals; removing a focused item removes its
widget so focus clears cleanly instead of shifting to another row, and reinserting a previously
removed key allocates a fresh widget and route so stale messages return `MessageResult::Stale`.

Upstream's likely direction (discussed in linebender/xilem#318) is a keyed `ViewSequence` in
`xilem_core` backed by a move/swap operation on `ElementSplice`, so `xilem_web` and other
containers share it. This fork keeps the change contained to a `Flex` container view in
`xilem_masonry` and drops it once upstream Xilem ships keyed view sequences.

## Slider, split and progress bar values

Sliders and progress bars take `accessible_value_text`, and sliders and splits put only speakable
text in their string value. AccessKit/accesskit#891, carried by the accesskit fork, publishes it as
AT-SPI `Value.Text`, where a bare float would be read out digit by digit. A `ProgressBar` can leave
out its percentage (`label_shown`), and then be thinner than a line of text.

## Focus into view

Tab, Shift-Tab and AccessKit `Focus` bring the focused widget into view (WCAG 2.4.11). Pointer
presses and the app's own `focus_on` don't scroll. The widget comes with some room round it, so that
its outline shows.

What is scrolled into view is no longer cut off by a pixel: `Update::RequestPanToChild` has the edges
that it is drawn with, as `content_box` does.

A scrolling widget inside another scrolls first, and the outer one is then asked for the place that
the target has there. Upstream asks for the place it would have without the inner one's scrolling
(a TODO in `run_update_scroll_pass`), and loses it.

`Update::RequestPanToChild` also says through which child the request comes. A `Portal` scrolls only
for its content: upstream's jumps to the start when Tab stops on its scroll bar. Whoever handles
the update matches on `RequestPanToChild { rect, .. }` instead of `RequestPanToChild(rect)`.

What is scrolled to also shows whole in a view whose padding ends within a pixel. A request from a
widget that is removed before it is scrolled to is skipped; upstream panics.

## Focus by direction

`RenderRoot::focus_toward` moves the focus up, down, left or right, for a game controller, a TV
remote or arrow keys (#38). It goes to the nearest widget that way, preferring one in the same row,
goes through a scrolling area before leaving it, and scrolls what has nothing to stop on. The
`FocusOutcome` says whether the focus moved, something scrolled, the focused widget kept the
direction for itself, or nothing lay that way, so a host can let the last go on to whatever else
listens. If all that is left to scroll to is empty space, such as the padding below the last row of
a list, the same step goes on to what is past it; text there gets a step of its own. An area that
can't take the focus itself is entered even if its controls are all scrolled out of sight, after
scrolling step by step through what lies before them. A held direction stops at the end of a
`VirtualScroll` that waits for more rows, however long that takes, and a new press leaves it, as they
may never come. In a view that is lower than a step, an arrow scrolls by less, so that no line of
text is passed over. For a step from one list to another or to what is beside it, a control counts by
the part of it that shows.

A page stops where an inner list is shown whole, or fills the page, before the arrow scrolls
the list itself (#73). If reading has scrolled the focused control out of sight, the first arrow
back toward it brings it into view and keeps the focus there (#70). A turn to the side starts at
the edge where the control was clipped.

`Widget::direction_use` says what a widget does with a direction as it is now: nothing, by default;
a slider, step input, split or scroll bar keeps its axis until it reaches the end; a `Portal` or
`VirtualScroll` scrolls, or awaits more. A widget that keeps a direction gets it as an arrow key.
Holding a direction down stops at a widget that would keep it, so passing over a slider doesn't
change it. From the end of its range a slider only lets the focus go to something beside it, and
otherwise has it stay.

`VirtualScroll` handles its arrow keys and scroll actions only when they move it, along its own axis
(#39). Controls that act on keys (`Button`, `Checkbox`, `Switch`, `RadioButton`, `DisclosureButton`,
`Selector`, `Slider`, `Split`, and `StepInput`) mark those keys as handled; `TextArea` also claims
clipboard paste, dead and input-method keys, and all keys while composing while leaving Tab and
unhandled chords free; and Tab / Shift-Tab are reported as handled only when something can take the
focus (#32).

Upstream has nothing on moving the focus by direction, and is likely to question a new `Widget`
method. Without it the host has to know every widget that uses arrow keys.

## Clipboard reads

Editable `TextArea` handles Cmd+V on macOS and Ctrl+V elsewhere. AltGr stays available
for typing. A host menu can send `TextEvent::PasteRequest` to the window's `RenderRoot`.
A focused widget can call `ctx.request_clipboard()` in response to a command and receive
`TextEvent::ClipboardPaste` when the host replies. The same root coalesces repeat requests
until the read completes. Focus loss, removal, disabling, stashing, and the start of IME
preedit expire a pending request.

Custom hosts should handle `RenderRootSignal::ClipboardLoad(request)` and return the
original token with `render_root.complete_clipboard_request(request, text)` on the emitting
window. Pass `None` on error or cancellation. The token is single use, and a valid reply
goes only to the original widget. Send `TextEvent::WindowFocusChange` to each root,
including when its window starts inactive. Close the root with its window and discard
replies for closed windows. Hosts that already have text to inject synchronously can still send
`TextEvent::ClipboardPaste(text)` through the ordinary text event path.

Segno can remove its paste shortcut interception, `Ask::Paste` destination tracking,
and late-focus check when it adopts this API. Exhaustive matches on `TextEvent` and
`RenderRootSignal` need the new variants. Hosts delegating winit callbacks to `MasonryApp`
must forward the `MasonryUserEvent::ClipboardReady` wakeup and can forward
`ApplicationHandler::exiting` to discard queued jobs promptly.

The winit worker owns the platform clipboard and keeps the winit display alive on Wayland.
It accepts a single read across all windows at a time. Accepted copies and reads run in
submission order, with a bounded queue. A busy or failed read is completed without text.
A copy that cannot enter the queue is dropped. Shutdown discards queued jobs, and an
already running native call can finish without delaying shutdown. Android and iOS have no
native provider in this backend.

AccessKit's `ReplaceSelectedText` lets an adapter supply replacement text directly for
an enabled editable area. It uses the same selection edit, newline filtering, and undo
behavior as paste. The pinned AccessKit API has no system clipboard paste action.

## Keyboard events without focus

`RenderRoot::handle_keyboard_event_with_target` lets a host send one key to a scrollable
ancestor while a dialog control is disabled (#86). A focused widget still gets the key first.
With no focus, the target must be interactive and inside the active scope or a subwindow over it.
Normal bubbling and Tab navigation still apply. The target expires with the event.

## Focus scopes

A widget can be a focus scope (`NewWidget::with_focus_scope`, `MutateCtx::set_focus_scope`, Xilem's
`focus_scope` view), as a dialog is. The first widget in it takes the focus as it opens, Tab and
`focus_toward` stay in it, and the focus goes back to what had it once the scope is gone, stashed or
disabled, also when dialogs lie over or take the place of each other. If that is disabled, it gets
the focus once it no longer is, unless there is a key press, text, a pointer press, a click by
assistive technology or a move of the focus before that. Unhandled key and text events reach
`AppDriver::on_root_text_event` following the removal of focus fallback in linebender/xilem#1909.
`AccessibleModal` only tells assistive technology about a modal surface, and disabling what it covers keeps Tab out but forgets what had
the focus. Upstream has neither; Flutter's `FocusScope` is the nearest relation. Drop the theme when
upstream has a dialog that does this.

## CPU rendering

These two themes are the least aligned with upstream. They are a stopgap so Writer stays usable on
hosts without a hardware GPU, where Masonry otherwise renders through llvmpipe or panics with no
adapter. Their performance target is the edit-to-paint and CPU figures in plethu/recite#283. The
upstream path is damage reporting (linebender/xilem#789, with the culling linebender/xilem#1883
mentions), a CPU presenter in `masonry_winit` as linebender/xilem#1882 describes, and strided or
sub-rectangle image targets in `imaging`.

### Damage reporting

`VisualLayerPlan`'s `damage` lists the window rectangles that changed since the previous frame, from
each widget's draw bounds, and `CullingSink` drops draws outside a region before they reach a
renderer. Damage includes shared pixels at clip edges and an antialiasing margin for turned
draws and clips. Changes to clipped content, foreground filters and destination-changing groups
account for output beyond the changed draw, including where Vello CPU writes past a clip.
Backdrop filters add their output to the damage when the frame changes. Glyphs are taken to fit
in a box of a few ems, and in the font's own bounds where it has larger ones, such as the
ligatures ﷽ and `--->`.

### Presenting through softbuffer

With `softbuffer_fallback`, `masonry_winit` presents through softbuffer when every wgpu adapter is a
CPU implementation or wgpu can't present. It re-rasterises damaged regions through an
`imaging::ImageRenderer`. When `CullingSink::requires_unclipped_raster` finds a filter or a group
that can replace the destination, the presenter renders the whole scene once and copies only
the damaged regions. Vello CPU reports backdrop filters as unsupported.
`MASONRY_PRESENTER=softbuffer|wgpu` overrides the choice of presenter.

## External images

An app can show its own wgpu texture as an image, for dapple's lab, which renders its viewport on
Masonry's device (plethu/dapple#249). Masonry's `Image` widget paints an `imaging::ImageBrush`, so
its image may be an `imaging::ExternalImage`: `Image::from_brush` and `set_brush` take one, while
`new` keeps taking peniko's brush. Xilem's `image_from_brush` view does the same. `WgpuContext` gains
`ExternalImages`, a cloneable handle that binds textures to images from any thread. Its requests
queue on an internal channel. A stateless `MasonryUserEvent::WakeUp` tells Masonry to drain the
channel and apply the requests to its `imaging_wgpu::TextureImageRenderer`. `contents_changed`
requests a redraw. A texture the renderer refuses shows as a blank image, because one image
painted unbound fails the whole frame.

`XilemAppParams::with_on_wgpu_ready` passes the context to Xilem apps.
`MasonryAppParams::wgpu_power_preference` sits alongside the requested features and limits.
`XilemAppParams::with_wgpu_power_preference` sets it for apps started with `XilemApp::run`.
The software presenter has no `WgpuContext`, so an app falls back to pixels there.

Upstream would likely push back on two choices. `MasonryApp::run_with` and `MasonryApp::new` require a
renderer that can bind images, which Vello's can; making that optional needs a capability query in
`imaging`. And a refused texture is found only when the event loop applies the request, since
`imaging_wgpu` has no way to ask a renderer which textures it samples.

This follows upstream's direction: linebender/xilem#1745 removed Vello's image override and named
external-texture handling as its replacement, which `imaging`'s `ExternalImage` now provides;
linebender/xilem#1319 discusses the same need. Drop it when upstream Masonry binds external images.

## Mounting views in tests

`xilem::testing::ViewHarness`, behind the `testing` feature, mounts a view from app state in
Masonry's `TestHarness` without a window (#15). It uses `ViewDriver` to deliver actions and task
messages, and redraws until nothing new arrives. `get`, `try_get` and `all` find widgets
by an accessibility `Query`, and like Testing Library they treat several matches as an error.
Dropping the harness drops queued messages so blocked workers can stop. Subsequent sends return
`ProxyError::DriverFinished` without a payload, as in Xilem's winit proxy. `TestHarness::redraw`
queues the actions its passes submit, and `accessibility_click_on` flushes its actions like every
other input method. Revisit sharing the harness with upstream's `CoreTestHarness` when it
accepts Masonry elements and actions. It still requires `TestElement` and `TestAction`.

## Widget lookup and paint history

Safe tree lookups keep short ancestor paths on the stack. A deeper tree spills to the heap,
so there is no depth limit. The public path query still returns a vector. Drop this change
when upstream lookups avoid allocating for ordinary widget trees.

Masonry allocates a widget's paint record on its first paint and reuses it on later frames.
This costs a separate allocation and an indirection per painted widget. In return, spare
slots in the arena and widgets awaiting paint no longer carry space for an entire record.
Reconsider this layout when the arena or damage tracking changes. Check both the cost of
opening a menu and the memory it retains while navigating.

## Inspecting fallback labels

`Widget::default_accessibility_label` lets a tool ask what a widget supplies for an effective
role without enabling the platform accessibility tree or guessing from debug text. Masonry uses
the same answer after applying the widget's own node and explicit properties. A label used as a
heading keeps its words, while an explicit label still wins. Drop the hook when upstream offers
an equivalent way to inspect a widget's accessible name.

## Widget tree and view lifecycle

Removing a widget unregisters all of its `WidgetTag`s, including tags on removed descendants, so
tags can be reused and `edit_widget_with_tag` reports the missing tag cleanly (#27).
`QueryCtx::get`, `WidgetRef::children`, and `MutateCtx::get_mut` resolve default properties for
the child's widget type rather than inheriting the parent's default map (#29).
`TextInput::teardown` removes its inner `TextArea`'s action source from `ViewCtx`, and
`Canvas::teardown` removes its own, so torn-down views do not leak routing entries (#42).
