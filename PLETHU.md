# plethu patches to Xilem and Masonry

This fork's `main` sits on top of Xilem revision `dc496876a2f6ff2ce7687bfc8c19bd311bb553dc` and carries the Masonry and Xilem changes needed by plethu's native apps. They are split into one commit per theme, in the order below, so any theme can be dropped or proposed upstream on its own.

| Project | Relies on |
| --- | --- |
| [Recite](https://github.com/plethu/recite)'s Writer | every theme |
| [cuebook](https://github.com/plethu/cuebook)'s lab | CPU rendering, and the slider, label, flex, portal and focus work added for it |
| [dapple](https://github.com/plethu/dapple)'s lab | CPU rendering |

Each project pins a revision of `main`. The clipboard change depends on [plethu/copypasta](https://github.com/plethu/copypasta)'s `main`, and Writer's screen-reader fixes depend on [plethu/accesskit](https://github.com/plethu/accesskit)'s `main`. None of these changes is upstream yet. Every section notes when its patch can go: once equivalent upstream behaviour lands and the projects' checks pass on it.

## Host and platform

Closing the app through an accessibility action now exits cleanly. After a direct native focus change, the host delivers its signals so redraw and accessibility updates finish without waiting for another input event. The clipboard is built from the display the app owns, which requires the copypasta fork, and no unsafe-code lint exception is added to Masonry. Drop each of these when upstream matches this behaviour.

## Accessibility updates

In Masonry's compose pass, an accessibility node is rebuilt only when that widget's own transform changes. Upstream marks every descendant of a moved widget even though AccessKit nodes carry parent-relative transforms and the descendants themselves are unchanged. Panning Writer's map used to resend every mounted card's subtree each frame as a result. Paint is still requested for the whole subtree. `compose_accessibility` checks the emitted node set and consumer-computed descendant bounds, and Writer's map panning regression bounds nodes per pan frame. Platform adapters must derive descendant geometry from ancestor transforms, which Writer's AT-SPI exposure regressions verify.

## CPU rendering

Windows can render with Vello CPU. Under `imaging_vello_cpu`, each frame is rasterised on the host and uploaded into the target texture, leaving presentation as a pixel copy. `vello_cpu_fallback` builds both backends and picks one per adapter: Vello CPU when wgpu reports a CPU adapter such as llvmpipe or WARP, and GPU Vello otherwise. The selection is logged once at `info`, can be overridden with `MASONRY_IMAGING_BACKEND=vello|vello_cpu`, and can use Vello CPU's worker pool via `vello_cpu_multithreading`. On a 4-core host with no GPU, Writer's edit-to-paint p50 fell from 26 ms (GPU Vello on llvmpipe) to 13 ms, and frame pacing rose from about 35 to 60 fps (plethu/recite#283).

`softbuffer_fallback` skips wgpu and presents Vello CPU frames through `softbuffer` whenever every adapter is a CPU implementation, or when wgpu cannot create a surface at all (such as on a host with no Vulkan, Metal, D3D or GL driver, where Masonry previously panicked). Going through wgpu on a CPU-only adapter only adds an emulated GPU copy. On the same host, Writer typed using 0.66 cores of CPU through `softbuffer` against 1.1–1.2 through llvmpipe, at the same 60 fps and edit-to-paint. The presenter choice is logged with `presenter="softbuffer"` and overridden with `MASONRY_IMAGING_BACKEND=softbuffer|vello_cpu|vello`.

The paint pass reports damage regions (linebender/xilem#789). `VisualLayerPlan::damage` lists the window rectangles that changed since the previous frame using each widget's recorded draw bounds rather than its layout box. That covers moved, resized, stashed, added, removed and reordered widgets, scrolled viewports and layers, and diffs a repainted widget's old and new scenes so only changed draws count. Full damage is reported on the first frame, on resize, scale factor and default property changes, around debug and inspector overlays, and past 60% of the window.

The softbuffer presenter keeps a persistent framebuffer, widens damaged rectangles to Vello CPU's 256×4 tiles, culls off-region draws, and re-rasterises only what changed. Because Wayland's compositor keeps the window's buffer, Wayland presents only the damage. X11 and Win32 can discard window contents, and winit merges their redraw requests with Masonry's, so presents there cover the whole window; the same holds after unrequested redraws, resizes, scale changes and the window becoming visible. The wgpu presenters, including Vello CPU through wgpu, still render in full. Geometry and text match a full render exactly, and image and gradient pixels within one unit. In Writer's gallery at 1200×800, typing into a draft re-rasterised about 5% of the window per keystroke, reducing rasterising from a 12 ms p50 to 3.4 ms with identical pixels. Damage tracking added about 0.15 ms per redraw optimised and about 1 ms unoptimised.

This theme is ready to drop when Masonry picks a CPU renderer for software adapters, presents CPU frames without wgpu, and reports damage that a host presents. Because upstream's 0.5.0 moved this code into `masonry_winit` and removed `masonry_imaging`, rebasing onto it will mean redesigning this theme rather than porting it.

## Text editing and text views

`TextArea` has bounded undo and redo, an explicit accessible name, and a label carrying a description and an invalid state. Unhandled Control and Meta chords are rejected, while explicit AltGraph and Option text still goes through. Placeholders take their field's type and scale with the font on mount and on live property changes.

Xilem's `text_input` and `prose` views accept a `line_height` builder, just as `label` does. The view applies it to the inner `TextArea` when building the widget so the first frame uses it, and reinserts it on rebuild whenever the value changes. Its default is `theme::TEXT_LINE_HEIGHT`, which `default_text_styles` already set. `prose` also accepts a chosen font, and a `label` view's `overflow_wrap` lets a wrapping label break a word too long for its line.

Writer sets Literata at 1.45 on its manuscript inputs. Byte-range `Label` styles and a `Label` line cap used to live here for Recite before its own `ShapedText` widget took over both (plethu/recite#288). These stay until upstream views provide the same.

## Portals and scrolling

`Portal` normalises its scroll bars after its content resizes. It also accepts an optional accessible label, written to its `ScrollView` node, and a `focusable` flag; Xilem's `portal` view exposes both. A non-focusable portal stays out of the Tab order, though unhandled key events from focused descendants still bubble to its keyboard scrolling. Because Masonry caches `accepts_focus` when a widget is added, an `accepts_focus_changed` context method re-reads it in the next focusable pass. A portal that loses focusability while focused keeps focus until it moves. Viewport changes request an accessibility update so `scroll_y` does not go stale, since compose no longer rebuilds the portal's own node (`portal_accessibility_node_exposes_scroll`).

With `content_fits`, a portal sizes its content to the view, growing past it only to the content's minimum, and sizing exactly to the view along a constrained axis. That lets cuebook's lab page fill a tall window and scroll in a short one while its heard list keeps room for a few lines.

`ScrollBar` paints its thumb from a `ScrollThumbColor { fill, edge }` property instead of the `SCROLLBAR_COLOR` and `SCROLLBAR_BORDER_COLOR` constants, which stay the defaults, avoiding a white thumb in a dark window. Drop these as upstream portals and scroll bars gain them.

## Buttons and choice controls

`Button` accepts a `ButtonAccessState` (`with_access_state`, `set_access_state`), writing its `expanded`, `selected` and `toggled` values to the AccessKit node; Xilem's `button` view adds builders for them. Writer uses these instead of "▸/▾" in disclosure names, for selected picker and list rows, and for toggles such as "Pin reference". A `toggled` value causes AT-SPI to expose a toggle button with a pressed state. `DisclosureButton` reports its disclosed state as `expanded` and advertises `Click`. Buttons can also carry an accessible description.

Role overrides (`with_role`), explicit accessible labels (`with_accessible_label`) and a `focusable` flag (`with_focusable`) are also supported on `Button`, each with a setter, alongside `role`, `accessible_label` and `focusable` on the view. Writer builds roving-focus tab lists from these: `Role::Tab` buttons with `selected` inside its own `TabList` group, where only the selected tab is focusable and Writer handles the arrow keys. A non-focusable button behaves like `tabindex="-1"`: Tab skips it, while pointer presses, `request_focus`, `set_focus` and AccessKit's `Focus` action still focus it, and it still activates. Because AccessKit names `Button` roles from their descendant labels but not `Tab`, tabs need the explicit label. AT-SPI exposes such a node as a selectable, selected page tab.

Key activation now requires the button to have received the key's press as well as its release. Upstream fires on any Enter or Space release, so pressing Enter in a field that opens a dialog focused on its primary button also confirmed the dialog: Writer's inline rename could stage a project-wide rename from the keystroke meant to review it. `a_key_released_without_its_press_does_not_activate` covers this.

`RadioButton` takes an explicit accessible label so a short face ("Left | Right") can keep a name that makes sense out of context ("Script pane on the left"). Checkbox and radio indicators share their sizing across mount and live property changes. Each piece can be dropped when upstream controls support it.

## Virtual scroll lists

`VirtualScroll` takes the same accessible label and focusable flag as `Portal`, and scrolling requests an accessibility update so the node's scroll position and actions stay current. Writer's picker results use this.

Overscan is configurable via `with_overscan` (and `overscan` on the view), setting how many viewport lengths of items stay loaded on either side of the view instead of a fixed one before and two after; those remain the default as `VirtualScroll::DEFAULT_OVERSCAN`. Writer's beat list loads one row on either side of the rows in view, so a scene of thousands of beats mounts about a dozen rows.

`scroll_into_view` scrolls only as far as needed to show a whole item, and a revealed item can also be brought to the middle of the view. The view's `reveal` builder calls it whenever its index changes, which is how Writer's beat list follows the selected beat without moving the list when a beat already in view is pressed. A list at its start or end leaves wheel events unhandled so they bubble to an enclosing `Portal` instead of both scrolling at once.

A child that falls outside the loaded range is stashed before the driver removes it. Previously, a relayout in between, such as scrolling a short list far and then resizing it, panicked while measuring it. Layout now unstashes each child before measuring and stashes it again if it is still outside. This stays until upstream virtual scroll handles each of these.

## Layout

`FlexBasis::Length` gives a flex child a fixed basis before free space is shared, so a flexible child holds that minimum while the row has room for every basis. Writer's file tab stays at least 96px wide and grows from there. A `flex` container can also carry an accessibility role and name, and a label view can hide itself from assistive technology so a row of parts reads as one item; cuebook's lab names each heard entry a list item this way.

`Grid` sizes its columns first and then measures each child's height at the width of the columns it spans. Upstream measured every child at the grid's full width, both in layout and when a parent measured the grid's height, leaving wrapping text in a narrower column with a row sized for fewer lines that ran into the row below (plethu/recite#453). An empty-column grid keeps its rows at the grid's width. `wrapped_text_sets_its_row_at_its_columns_width` covers both paths. Remove each part when upstream layout covers it.

## Slider and split values

Sliders take an accessible name and `accessible_value_text`, and both sliders and splits set their string value only from text meant to be spoken while continuing to report the number as before. Because the accesskit fork publishes that string as AT-SPI `Value.Text`, leaving a split's width or a slider's bare number in it would otherwise have them read as floating-point digits. This can go when upstream sliders and splits speak their values the same way.

## Focus into view

Moving focus with Tab, Shift-Tab or AccessKit's `Focus` action brings its widget into view, matching an accessibility `ScrollIntoView`. Previously, tabbing to a control below a scroll view's fold left it hidden both from sight and from assistive technology, since AccessKit only gives assistive technology what is in view. Pointer presses do not scroll, so content never moves under a held button, and neither does the app's own `focus_on`, letting Writer's map keep managing its scroll. As `request_scroll_to` documents, the scroll pass asks only the target's ancestors to pan, so a focused scroll view keeps its place; like Masonry's, it honours only one scrolling ancestor. This meets WCAG 2.4.11; remove it when upstream focus brings its widget into view.
