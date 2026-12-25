# SchnellUI architecture

This document describes the code as it is today. Each mechanism names the file and
function that implements it, so you can check a claim against the source. Where
[SOUL.md](../SOUL.md) promises something the code does not do yet, the gap is listed
in [Known gaps against SOUL.md](#known-gaps-against-soulmd).

SchnellUI has two complementary UI paths:

- A retained native path: build a `View` tree once, then update the retained scene
  incrementally and render it with WGPU (`render_wgpu`) or the SIMD CPU fallback
  (`render_soft`).
- A renderer-generic path: express components as `Template` values and render the
  same value into the retained tree, semantic HTML (`render_html`), or native
  Android views (`render_android`).

The umbrella [`schnellui`](../crates/schnellui/src/lib.rs) crate is the application
boundary. It re-exports the public building blocks and owns the native runtime.

```mermaid
flowchart TB
  app[Application]
  core["schnellui<br/>App and public re-exports"]
  authoring["Authoring<br/>macro, template, signal, store, localization"]
  retained["Retained native<br/>widgets, scene, layout, text, a11y"]
  outputs["Outputs<br/>WGPU, SIMD CPU, HTML, Android, platform, testing"]

  app --> core
  core --> authoring
  core --> retained
  retained --> outputs
  authoring --> outputs
```

## Workspace layers

The pillars are separated by responsibility rather than by widget:

| Layer | Modules of `schnellui` | Responsibility |
| --- | --- | --- |
| Authoring | [`schnellui-macro`](../crates/schnellui-macro), [`schnellui-view-parser`](../crates/schnellui-view-parser), [`schnellui::template`](../crates/schnellui/src/template), [`schnellui::signal`](../crates/schnellui/src/signal), [`schnellui::store`](../crates/schnellui/src/store), [`schnellui::localization`](../crates/schnellui/src/localization) | `view!` parsing and code generation, renderer-neutral component values, local signals, selector-backed shared state, messages. |
| Retained model | [`schnellui::widgets`](../crates/schnellui/src/widgets), [`schnellui::scene`](../crates/schnellui/src/scene), [`schnellui::layout`](../crates/schnellui/src/layout), [`schnellui::text`](../crates/schnellui/src/text) | Builds widgets into a retained scene, computes geometry, shapes text, keeps interaction callbacks. |
| Native integration | [`schnellui`](../crates/schnellui), [`schnellui::render_wgpu`](../crates/schnellui/src/render_wgpu), [`schnellui::render_soft`](../crates/schnellui/src/render_soft), [`schnellui::platform`](../crates/schnellui/src/platform), [`schnellui::a11y`](../crates/schnellui/src/a11y) | App lifecycle, GPU and SIMD CPU presentation, window events, AccessKit trees, system-wide (global) shortcuts, the system's global menu bar (macOS only; never drawn in the window). |
| Alternative output and support | [`schnellui::render_html`](../crates/schnellui/src/render_html), [`schnellui::render_android`](../crates/schnellui/src/render_android), [`schnellui::testing`](../crates/schnellui/src/testing), themes, icons, charts, Servo | Semantic DOM/CSS/SSR rendering, native Android view op-buffers, scenario testing, optional domain integrations. |

`schnellui::store` is a signal-backed facade for shared application models. A
`Store<T>` owns the state, and `Selector` values expose equality-gated derived
projections to the reactive graph. Retained dynamic widgets attach callback-free
subscriptions to that graph, so a frame evaluates only producers whose tracked
projection may have changed. The `!Send` producer and all scene mutation stay with
the app-local widget runtime.

Examples are workspace members too. Start with [`hello`](../examples/hello/src/main.rs),
[`counter`](../examples/counter/src/main.rs) and
[`html_native`](../examples/html_native/src/main.rs). The full list is in
[examples/README.md](../examples/README.md).

## Retained native runtime

`App::mount*` calls `View::build` once ([`App::mount_boxed`](../crates/schnellui/src/app_new.rs)).
The resulting widgets populate an app-owned runtime (callbacks and dynamic slots) and
a retained [`Scene`](../crates/schnellui/src/scene/retained.rs). Later frames do not
rebuild the view. Signal subscriptions and dynamic slots mutate the affected scene
data, and the dirty channels (below) name the work left to do.

Normal reactivity updates existing nodes. There is no virtual DOM. A tree-shape change
is explicit: replace a referenced subtree with
[`App::replace_subtree`](../crates/schnellui/src/app_lifecycle.rs), or use one of the
windowed remount and update hooks in
[`structural_update`](../crates/schnellui/src/structural_update.rs).

`view!` emits a typed builder chain and a hoisted `Template` constant. The parser
classifies inert subtrees and dynamic sites at compile time. Static text constructors
read their literal from this shared skeleton. `TemplateNodeView` records the retained
node at each source path during mount; `TemplateView` registers the macro site by its
compiled `file:line:column`. Later signal updates drain subscriptions without walking
the skeleton. A `(expr)` child becomes `Text::dynamic_into`.

Closure-valued attributes use `View::reactive_attr`. The producer runs under tracking
at mount and after its dependencies change. It updates the same retained node and
keeps its previous value, so an unchanged result produces no dirty work. Supported
properties include color, font size, width and height, min/max bounds, flex factors,
gap, padding, disabled, and checked. Plain Rust configuration expressions and event
handlers keep their builder semantics. For example:

```rust,ignore
use schnellui::{scene::Color, signal::create_signal, view};
let color = create_signal(Color::BLACK);
let size = create_signal(16.0_f32);
let view = view! {
    text(color = move || color.get(), size = move || size.get()) { "Reactive style" }
};
```

Hot reload is opt-in through `App::enable_hot_reload("127.0.0.1:0")`. It accepts
newline-delimited JSON `TemplateBlueprint` data and validates every mounted instance
before applying an edit. Static text, supported literal attributes, and static
text/container child insertions and removals can change without rebuilding Rust.
Dynamic nodes and their subscriptions keep their identities even when static siblings
shift. Rust expression or handler changes, unsupported widget edits, and attribute
removals return `ReloadError::RebuildRequired`. `take_hot_reload_results` exposes
successes and failures. The native host polls the endpoint every 50 ms while enabled.

The parser example sends replacements or watches a file containing one `view!` body:

```sh
cargo run -p schnellui-view-parser --example hot_reload -- \
  --watch view.body 'src/main.rs:20:16' 127.0.0.1:7777
```

Use the compiled macro site's ID from `view.template().id`; source positions are the
identity, so moving the Rust macro itself requires rebuilding.

```rust,ignore
use schnellui::{view, App};
use schnellui::widgets::View;

fn ui() -> impl View {
    view! { column { text { "Hello, schnellui" } } }
}

let mut app = App::mount_with_size(ui(), 400, 160);
app.frame();
app.render_to_png("hello.png")?;
```

### The signal runtime

[`schnellui::signal`](../crates/schnellui/src/signal/mod.rs) keeps its graph in one
arena behind a process-wide lock ([`arena.rs`](../crates/schnellui/src/signal/arena.rs),
`RUNTIME`). `Runtime::flush` returns early when both queues are empty. Otherwise it
drains pending effects and subscriptions until the queues are empty, and gives up after
`MAX_FLUSH_ROUNDS` (1000) rounds, which means a reactive cycle. Ready-queue removal is
O(1) ([`subscription.rs`](../crates/schnellui/src/signal/subscription.rs)).

A `Subscription` is a callback-free dependency tracker. `Subscription::track(f)` runs
`f` with the subscription as the observer, replaces its old edges and consumes its
ready state. A nested `track` on a running subscription joins the outer run. A
`SubscriptionGroup` owns many subscriptions and one ready-key queue. UI code drains
the queue with `drain_ready_into`, so the arena stores integer keys and never the
closures themselves.

## The frame pass

[`App::frame`](../crates/schnellui/src/app_lifecycle.rs) runs `settle_frame`, then
`Scene::clear_dirty`. The native host calls `settle_frame` directly so it can publish
accessibility changes and present pixels before it clears the channels
([`WindowedApp::redraw`](../crates/schnellui/src/windowed/host.rs)). One-shot headless
rendering has no event loop. The persistent headless windowed host uses a channel
loop instead of winit, with the same frame, remount, timer, and controller-wake
handling. It creates no native window, accessibility adapter, or system clipboard
connection. Debug screenshots use the offscreen renderer; viewport dimensions
stay at the mounted size. `SCHNELLUI_HEADLESS_WINDOWED=1` selects it for every
`App::run_windowed*` method, or callers can use `App::run_headless_windowed`.
`settle_frame` does this, in order:

1. `Runtime::flush`, then `poll_theme_binding`
   ([`app_theme.rs`](../crates/schnellui/src/app_theme.rs)). A reactive theme binding
   re-runs only when a signal it read changed. A changed theme rebuilds the whole tree
   first, so the rest of the frame works on the replacement. The opt-in template
   reload endpoint applies validated data edits before the remaining passes.
2. A second `Runtime::flush` to deliver subscription readiness.
3. `PaintBindings::run` ([`bindings.rs`](../crates/schnellui/src/bindings.rs)). Each
   `bind_paint` closure owns a `Subscription` and runs on the first frame and then only
   after a signal it read changed. The result goes through `Scene::set_color`, which
   compares before writing, so an unchanged colour stays clean. No relayout, no
   allocation.
4. `run_reactive_attributes` applies ready style/state producers, then
   `run_dynamic_slots` ([`frame.rs`](../crates/schnellui/src/widgets/lib/frame.rs)).
   Dynamic text, rich text and terminal grids are tracked the same way
   ([`reactivity.rs`](../crates/schnellui/src/widgets/lib/reactivity.rs)).
   Externally clocked terminals (`dynamic_versioned` and `patched`) are polled at
   the end of `run_dynamic_slots` by `poll_dynamic_sources` on every settled frame,
   with or without a signal change (see [Terminal grids](#terminal-grids)). Only ready
   producers run, and each writes into a reused buffer. The slot compares the new text
   with the last value by borrow, so an unchanged value allocates nothing. A changed
   value updates the a11y name or value, re-emits the glyphs, and flags paint and
   a11y. It flags layout as well only when the measured width changed, or always for
   wrapped text.
5. Other pulls: dynamic images, edge auto-scroll, spinners and floating labels (the
   last two only when animations are enabled), and finished async SVG rasters.
6. Layout, in a loop of at most three passes (a virtual list may need follow-up
   passes). A pass runs when the tree was never laid out, a virtual list changed, or
   `Scene::layout_dirty` is not empty and `Scene::layout_epoch` moved past
   `layout_consumed_epoch` (the list outlives a settle, the epoch does not). The first pass calls
   `LayoutEngine::sync_tree`. Later passes call `sync_dirty_nodes` for the nodes on
   `Scene::layout_dirty` only. Then `compute_with` runs Taffy (see below), followed by
   `clamp_scroll_offsets`, `emit_wrapped_paint` and `reposition_paint`.
7. Per-frame paint emitters that do not depend on layout: `emit_terminal_grid_paint`
   and `emit_scrolled_text_areas`. A text area paints only a band of rows: the rows
   that can show plus one screenful of overscan on each side. Inside a `Scroll` the
   viewport decides which rows show. Outside one, the host window does, after the
   composited translation and clips apply. Lines outside the band own no
   primitives, so an edit's splice moves only band rows, never the document below
   the window. Scrolling and a compositor slide never relayout, and a window resize
   can leave the area's box where it was, so this pass re-emits the area once its
   band no longer covers what shows.
   Without a known window (a bare `Scene` with no host) every line is painted.
8. `PaintBindings::reapply` puts bound colours back on nodes that widget code
   repainted in step 4 to 7, without calling the closures.

### Layout, change tracking and repositioning

[`LayoutEngine`](../crates/schnellui/src/layout/engine.rs) keeps a resident Taffy
tree. `compute_with` takes a width-aware `DynMeasure` hook
([`types.rs`](../crates/schnellui/src/layout/types.rs)). Only leaves flagged with
`set_width_aware` (wrapped text, rich text, wrapping text areas) are offered to the
hook. Every other leaf uses its fixed `MeasureFn`. The hook the app passes is
[`measure_text`](../crates/schnellui/src/widgets/lib/frame.rs), which caches sizes per
width in a small ring on the text layout. Wrapped text is shaped once per width, and
`emit_wrapped_paint` reuses that shape.

After Taffy runs, `write_boxes` compares each node with the `Placed` geometry last
written for it. A node whose placement did not change is skipped, and the walk
descends past it only when it lies on the ancestor chain of a node the engine
invalidated (`touched`). A changed box goes through `Scene::set_layout`, which
marks the node paint-dirty and a11y-dirty, appends it to `Scene::geometry_changed`,
and advances the geometry epoch. An identical box is a no-op.

`reposition_paint` walks `Scene::geometry_changed` and slides each node's primitives
so their origin matches the laid-out origin (`reposition_node`). Widgets paint at a
provisional origin during build and when text changes. Nodes that already sit at their
origin are not written. Wrapped text, rich text and terminal grids emit absolute
positions themselves and are skipped. The pass then calls `Scene::clear_geometry_changed`.

Rich text links are scene children the layout never sees. Each span built with
`RichSpan::href` is a `WidgetKind::Link` child of its `RichText`, so hit testing, the tab
order, hover, press and focus decoration, the pointer cursor, Enter and AccessKit `Click`
all treat it as the `Link` widget and end in one click handler that calls
`RichText::on_link`. `LayoutEngine::sync_node` stops at a `RichText`, so these nodes never
get a Taffy node. The document flow (`flow_with_links` in
[`rich/view.rs`](../crates/schnellui/src/widgets/rich/view.rs)) paints the link glyphs and
underlines into the link nodes instead of the view, tagging each span's glyphs through the
shaper so adjacent links stay apart, and sets each node's box to the union of its line
boxes. Hit testing uses the per-line boxes, so the gap in a wrapped link is not the link.
The flow runs at build (provisional paint, so a remount can restore focus before layout)
and in `emit_rich_paint` when the box or the document changed, never on a clean frame.
`lift_decorations` and `restore_decorations` wrap that repaint so hover, press and focus
decoration, including that of an enclosing scroll view, never points at replaced
primitives. `sync_links` adds, renames, retargets and removes link nodes when a dynamic
document changes. A press on a link is captured like a possible drag, so the click fires on
release over the link, and a press released elsewhere fires nothing.

## Dirty channels and their consumers

The [`Scene`](../crates/schnellui/src/scene/retained.rs) tracks changes as sparse lists
and counters, not as a damage rectangle. `Scene::mark_dirty` is the only writer.

| Channel | Where it lives | Who reads it |
| --- | --- | --- |
| Paint | `paint_dirty()` list, monotonic `paint_epoch()`, `paint_dirty_base_epoch()` | The GPU renderer patches instance slots for the listed nodes. Hit-test caching compares the epoch. |
| Geometry | `geometry_changed()` list, geometry epoch inside `render_key()` | `reposition_paint`. A renderer that caches absolute geometry compares the whole `SceneRenderKey`. |
| A11y | `a11y_dirty()` list | `build_incremental_tree_update` and `plan_accessibility_update`. |
| Layout | `layout_dirty()` list, `layout_epoch()` | `settle_frame` and `sync_dirty_nodes`. |
| Structure | `render_revision()` | Only structural changes bump it: insert, remove, reorder, root, visibility, overlay stacking. The renderer and the a11y planner treat a change as "rebuild". |

Details worth knowing:

- `clear_dirty` drains only nodes that were dirtied (it keeps a `dirtied` list) and
  sets `dirty_base_epoch` to the current paint epoch. It does not reset
  `paint_epoch`, so a renderer that remembers the epoch it last drew can tell whether
  anything was painted since, even after the lists were cleared.
- `paint_mut` and `a11y_mut` mark the node dirty before returning the reference, so
  an edit cannot be missed. `a11y_text_mut` is for name and value writes only. It
  keeps the modal, focus and tab-order caches.
- The scene stores no union damage rectangle. Renderer tile fingerprints identify
  raster damage, including the vacated area of moved or removed primitives.

## The GPU path

[`schnellui::render_wgpu`](../crates/schnellui/src/render_wgpu/mod.rs) has two entry
points in [`renderer.rs`](../crates/schnellui/src/render_wgpu/renderer.rs): the
offscreen `Renderer` (PNG and RGBA readback) and the windowed `SurfaceRenderer`. Both
wrap one `GpuCore` ([`gpu_core.rs`](../crates/schnellui/src/render_wgpu/gpu_core.rs)).
`GpuCore` owns the device, buffers and atlas textures. The CPU mirrors of the
instance buffers live in `Instances`
([`instances.rs`](../crates/schnellui/src/render_wgpu/instances.rs)), which the CPU
renderer shares (see [The CPU path](#the-cpu-path)).
`App::render_to_png`, `render_rgba8` and `render_to_surface`
([`app_render.rs`](../crates/schnellui/src/app_render.rs)) hand it the scene and the
glyph atlas.

Each renderer keeps its own view of the scene. `Instances` stores
`retained_scene_key` (a `SceneRenderKey`) and `retained_paint_epoch`, so the headless
renderer and a windowed one can share one scene and each stay current.

`GpuCore::upload_scene` calls `Instances::prepare`, which tries `try_incremental` first:

- Per-node retained instance slots. The last full `gather` records, for each node, the
  range it occupies in the quad, glyph and image instance buffers (`FragmentTable`). A
  paint-dirty node re-encodes only its own primitives (`update_node`) and rewrites its
  slot. If the node outgrew its slot, `grow_slot` splices the CPU mirror, shifts every
  slot drawn after it and moves the layer boundaries, so draw order stays the same.
  Only the changed bytes are uploaded (`upload_range`).
- Ranged node patches. A node written through `Scene::paint_range_mut`
  ([`retained.rs`](../crates/schnellui/src/scene/retained.rs)) records the changed
  primitive ranges, and `Scene::paint_dirty_ranges` returns them until the next
  `clear_dirty`. Any other paint write this frame (`paint_mut`, `mark_dirty`,
  `set_color`) makes the node whole-node dirty again. `Instances::update_node_ranges`
  re-encodes only the primitives in those ranges and writes them over the instances
  they produced last time, found through a per-node `PrimPrefix` (instance offsets per
  primitive, built by `rebuild_prefix` the first time a node reports ranges and after
  each whole-node re-encode of it). If a range now produces a different number of
  quad, glyph or image instances, or the prefix no longer matches the fragment's
  offset, clip, primitive count or live counts, the node falls back to `update_node`.
  A full gather drops every prefix; a scroll re-walk drops those of the fragments it
  stamped. `GpuUploadWork::ranges_patched` and `primitives_encoded` count the work.
- Scroll re-gather. A dirty `Scroll` node re-walks its content (`regather_scroll`)
  because its offset moved every descendant, and rebuilds its run of slots. The walk
  skips children that drew nothing before and draw nothing now, using child indices
  (below), so a scroll step visits the visible nodes plus the ones entering or leaving
  the viewport. The upload is the visible instances.
- Epoch check. If `retained_paint_epoch == scene.paint_epoch()`, nothing was painted
  and no work is needed, even when the frame pass already cleared the lists.

`upload_scene` still does a full `gather` and uploads every buffer when
`try_incremental` returns `false`. That happens when:

- the scene identity or `render_revision` differs from the retained key (a remount,
  or any structural change);
- `layout_dirty` is not empty;
- the renderer last drew before the most recent `clear_dirty`
  (`retained_paint_epoch < paint_dirty_base_epoch()`), so the dirty list no longer
  names everything it missed;
- the dirty list is empty but the epoch differs;
- a dirty node is missing from the scene, or is visible but was never reached by the
  last gather;
- a dirty overlay root changed its level or order (`overlay_unchanged`);
- a scroll region cannot be rebuilt in place.

Child indices make the scroll re-walk proportional to what is visible. A full
gather gives every node with 16 or more children inside scroll content (or a
`Scroll` with that many) a `ChildIndex` ([`types.rs`](../crates/schnellui/src/render_wgpu/types.rs)):
a segment tree of the bounds each child's subtree can draw into. Bounds are in the
content coordinates of the nearest `Scroll`, which are window coordinates minus the
offset that scroll hands its children, so a scroll step changes the query, not the
bounds. A node's bounds are its primitives; a text leaf with a layout box uses that
box, because `leaf_culled` drops it whole outside the clip; a nested `Scroll` uses its
viewport, which clips its content at any offset. The index keeps a window: the
children whose bounds reach the clip, compared with a slack of 2 px plus 1e-5 of the
coordinate size, so float rounding can only keep too many. At an indexed node the
re-walk pushes the old window merged with the children the new clip reaches and keeps
the latter. A 50,000-row list scrolled by one row visits 141 nodes, the same as a
5000-row one.

This works because of three invariants:

- A child outside its index's window emits no instances, and every fragment in its
  subtree has an empty slot. The full gather pads a slot only to the power of two
  above its live count, which is zero for those fragments. A re-walk gives every
  fragment it visits an exact slot, and a child only leaves the window during a walk
  that visits it.
- A fragment outside a window (`Instances::dormant`, a walk up the index chain) may keep
  a stale offset, clip and slot position. Nothing reads them. Repaints of dormant
  nodes are skipped, a dormant `Scroll` skips its re-walk, and a walk that brings the
  node back into a window refreshes it. The run planners (`plan_content`,
  `plan_chrome`) pack the slots of the fragments the walk visited, in the order it
  recorded them (`walk_seq`, `exit_seq`). Skipped slots are empty, so the packed
  slots still tile the run.
- Bounds only grow until the next full gather. Before the re-walks, `try_incremental`
  unions every repainted node's new bounds into its leaf (only the dirty ranges for a
  ranged edit) and up the index chain. If a leaf outside the window now reaches the
  clip, the index's scroll is queued for a re-walk, which brings the child in.

A scroll whose content holds an overlay root still falls back to a full gather, as
before. Composite translations and clips are structural changes, so they also come
with a full gather. Nodes with fewer than 16 children are walked whole, so a scroll of
a few wide rows, or a list nested as a chain of narrow nodes, costs the nodes under it.
At 1920x1080 a one-row step over a list of rows with a bar and a six-glyph label took
about 430 µs in `upload_scene` at 5000 rows and 7.5 ms at 50,000 rows. With the
index it takes about 14 µs at both sizes. Building the indices makes a full gather of
that list 10 to 20 percent slower: about 510 µs instead of 455 µs at 5000 rows.

Atlases are shared with other renderers. `sync_atlas` reads the glyph atlas write log
through `GlyphAtlas::delta_since(generation)` and uploads nothing, one sub-rect or the
whole texture. A different atlas id forces a full upload. `ensure_image_atlas` does the
same for the image atlas. `SurfaceRenderer::invalidate_atlases` and
`reconcile_remount_atlases` handle remounts.

Uploads are counted. `Renderer::last_upload_bytes` and `SurfaceRenderer::last_upload_bytes`
return `UploadBytes` (`instance_bytes` and `other_bytes`, which holds uniforms and
atlas texels). The counter is always on, and a frame with nothing painted reports
zero. The crate's tests also read `GpuUploadWork` (full gathers, nodes patched, scroll
regions, grown slots) to prove a paint change did not fall back to a full gather
([`retained_tests.rs`](../crates/schnellui/src/render_wgpu/retained_tests.rs)).

An incremental update only notes the instance spans it changed in the CPU mirrors.
Once the frame's edits are done, `Instances::merge_spans` joins spans that touch or
sit within `UPLOAD_MERGE_GAP` (8) instances of each other into `changed_spans`, and
`GpuCore::upload_scene` writes each one. Each `write_buffer` costs a staging
allocation and a copy command, so 2000 adjacent nodes that change colour go out as
one write. Two nodes far apart stay two small writes.

Overlays (dropdown lists, dialogs, context menus) are deferred out of the base walk
and drawn after it, in `(level, order)` order, as separate layers.

`Scene::set_composite_properties` records translation and clip properties separately
from layout and paint. Parent links resolve inherited properties for rendering,
pointer and wheel targeting, and accessibility bounds. Changes invalidate geometry
indexes and dirty affected accessibility nodes without requesting a layout pass.

Both renderers have a persistent GPU picture cache split into 128-pixel tiles
([`tile_cache.rs`](../crates/schnellui/src/render_wgpu/tile_cache.rs)). Each tile has a
fingerprint: the hashes of the instances that touch it, folded in draw order, seeded
with the scale and the clear colour. An instance's hash covers its bytes and its layer
tag, and for glyphs and images the atlas identity and revision. An unchanged frame
skips fingerprinting and raster work. `merge_dirty_tiles` groups the changed tiles
into rectangles. Each rectangle is one scissored draw into a scratch texture and one
copy into the resident picture, so a full repaint draws the scene once. Removed or
moved content changes the old tile's fingerprint, which clears its vacated pixels.
`last_tile_cache_stats` reports hits and rasterized tiles. Native surfaces receive a
copy of the cached picture; surfaces without `COPY_DST` support use full raster.

Fingerprinting follows what the upload changed. The tile cache keeps one entry per
instance of each CPU mirror, index for index: the instance's hash and the tiles its
clipped bounds touch. The atlas key is left out of the stored hash and mixed in when
the hash is folded. `Instances::merge_spans` records the merged spans of the frame in
`changed_spans`. On every frame, `TileDamage::sync_instances` re-hashes only the
instances in those spans. A slot that grows, or a scroll run that changes size,
reports everything from the splice to the end of the buffer, so instances that only
moved are re-hashed too. The cache also compares the layer boundaries (`base_quads`,
`base_chrome_start`, `base_glyphs`, `base_images`, `overlay_layers`) with the ones it
last saw, and re-hashes every entry from the lowest boundary that moved, since an
instance's layer tag can change without its bytes changing. Each re-hashed or dropped
entry marks the tiles under its old and its new span. `fingerprint_tiles` restarts
only the marked tiles from the seed and folds into them the stored hashes of the
entries that touch them; the other tiles keep last frame's fingerprint.

The cache re-hashes every instance and refolds every tile when it cannot trust its
entries. That happens on its first frame, which includes the first frame after a
surface resize because resize builds a new `TileCache`. It also happens after a full
gather (`Instances::gather_serial` moved), after a scale change, and when the cache
missed an upload: `Instances::upload_serial` is not one past the upload it last
applied, as when `SurfaceRenderer::render` uploads and then cannot acquire the
surface. A new clear colour, glyph atlas key or image atlas key refolds every tile
from the stored hashes without re-hashing. `TileDamage::instances_hashed` counts the
instances the last frame hashed, and the tests in
[`retained_tests.rs`](../crates/schnellui/src/render_wgpu/retained_tests.rs) assert
that one recoloured node out of 14,000 instances hashes one instance, and that the
cached picture equals a full repaint after random edits, splices, layer shifts,
atlas writes and skipped draws.

At 1920x1080 with 14,000 instances, fingerprinting a one-node colour change fell from
about 300 µs to about 20 µs. What remains is a scan of every stored span to find the
entries that touch a marked tile. The scan reads 16 bytes per instance and hashes
nothing, but a changed frame is still linear in the instance count. The
cache has one picture rather than separate slices by update frequency. Dirty frames
clear the scratch attachment as a whole, and property edits still gather instance
coordinates. These costs remain candidates for further performance work.

The window surface asks for a `desired_maximum_frame_latency` of 1. With 2, a drag or
a scroll that redraws every refresh keeps one finished frame queued, which adds a
refresh interval between input and pixels.

## The CPU path

[`schnellui::render_soft`](../crates/schnellui/src/render_soft/mod.rs) draws the
same picture without a GPU. `SoftRenderer` owns an `Instances` and a `TileDamage`,
the CPU halves of the GPU path, so it walks the scene, patches node slots and
picks dirty tiles exactly as `Renderer` does. For each dirty rectangle it clears
the pixels and runs the instance kernels in GPU draw order: per layer, quads, then
images, then glyphs, then scroll chrome.

The kernels in [`raster.rs`](../crates/schnellui/src/render_soft/raster.rs) transcribe
the WGSL: pixel-centre coverage, the rounded-rect distance field and its smoothstep,
the clip test with its slack, the glyph texel nudge, nearest image sampling and
`SrcAlpha, OneMinusSrcAlpha` into an 8-bit sRGB picture quantized after every draw.
Vertex edges snap to a 1/256 grid, as GPU rasterizers do, so pixel centres on an
edge fall the same way. They run on eight lanes through the `Lanes` trait in
[`simd.rs`](../crates/schnellui/src/render_soft/simd.rs): AVX intrinsics when the CPU
has AVX, plain arrays the compiler vectorizes otherwise (`SCHNELLUI_SIMD=portable`
forces them). The math avoids FMA and approximations, so both produce the same bytes.
Interiors skip the distance field: an opaque one is a `fill`, a large translucent one
a per-instance byte table. Rotated quads compute each row's covered interval.
Before a kernel works out its pixel spans, a bounds test with two pixels of margin
skips every instance that cannot reach the rectangle, so a small edit no longer
walks every glyph's clip arithmetic. Text coverage blends one pixel at a time
through a memo keyed by paint, coverage byte and destination word: text over a
plain background decodes and encodes each pair once per paint, not once per pixel,
with the same arithmetic as the lanes.

A repaint of 256 × 256 pixels or more (a resize, a scroll) is cut into bands of
whole picture rows ([`pool.rs`](../crates/schnellui/src/render_soft/pool.rs)).
Worker threads, started by the first such repaint, claim bands under a mutex
alongside the calling thread, which returns once every claimed band is drawn; a
worker that wakes after the last band is claimed finds nothing to do and costs no
wait. Each pixel depends only on its position, so a banded frame has the
single-thread bytes. `SCHNELLUI_SOFT_THREADS` or `SoftRenderer::set_threads` sets
the count (default: the cores, at most 8). Smaller repaints stay on the caller.
On a 1920 × 1080 text page a full repaint went from 2.9 ms to 1.3 ms on one thread
and 0.46 ms on eight; a one-row recolour went from 365 µs to 84 µs.

`App` picks the renderer from `Backend`. `Backend::Cpu` or `SCHNELLUI_BACKEND=cpu`
chooses the CPU renderer; `Backend::Auto` falls back to it when wgpu finds no
adapter. Windows present its picture through softbuffer
([`surface.rs`](../crates/schnellui/src/render_soft/surface.rs)), copying only the
rectangles the buffer's age says it lacks, and present with this frame's
rectangles as damage: the X11 backend then uploads only those through
`shm::PutImage` and waits only for that upload before the next frame, and a
Wayland compositor recomposes only those. A frame that repainted nothing, such as
an expose, presents the whole buffer.

A window with a GPU backend also opens on the CPU renderer. `WindowRenderer`
([`window_renderer.rs`](../crates/schnellui/src/windowed/window_renderer.rs)) starts
the GPU on a worker thread through `SurfaceBoot::prepare` (instance, surface,
adapter, device and pipelines; macOS creates the surface on the main thread) and
wakes the event loop when it is done. The next redraw configures the surface with
`SurfaceDevice::attach`, draws on the GPU, and only then drops the softbuffer
presenter. If the start fails the window stays on the CPU. On this machine's
Wayland session a debug build of the playground showed its first CPU frame after
42 ms and switched to the GPU at 204 ms.

The tests in [`tests.rs`](../crates/schnellui/src/render_soft/tests.rs) compare it
with the GPU on random worlds and on widgets and text, compare a retained picture
with a fresh repaint after random edits, and check that the AVX and portable lanes
draw the same bytes. Most pixels match within one code; a few edge ties differ more.
`rerender_drawn_on_the_cpu_allocates_nothing` in
[`alloc_budget.rs`](../crates/schnellui/tests/alloc_budget.rs) holds
`set_signal + frame + render` at zero allocations. A 1920x1080 frame of a
40-row app draws in about 1.6 ms (release, AVX); an unchanged frame draws nothing.

## Text

[`schnellui::text`](../crates/schnellui/src/text/mod.rs) has two pieces.

- `TextShaper` ([`shaper.rs`](../crates/schnellui/src/text/shaper.rs)) wraps Parley.
  The font collections are built once per process and each shaper clones them, so
  creating an app does not reload fonts. `BaseFonts` holds the embedded faces and is
  built in microseconds. `SystemFonts` adds the installed fonts, which costs a
  fontconfig scan of about 20 ms. The first shaper starts that scan on a background
  thread (`SystemFonts::prewarm`) and a shaper takes the collection only when text
  needs it, waiting for the scan if it is still running. An app whose text the
  embedded faces cover never waits for it. `shape_into` shapes
  into a caller-owned `ShapedText` that keeps its capacity, so a call site shapes
  without allocating once it has grown. `shape` and `shape_with` return a fresh value
  and are for cold paths. `TextShaper::detached` is a font-less stand-in used for a
  shaper that will be dropped.

  The shaper holds two font collections. One has the embedded faces plus the system
  fonts, for named families and glyph fallback. The other has the embedded faces
  alone. With system fonts loaded, a generic family is the embedded face followed by
  every matching system family (188 on the machine this was measured on), and Parley
  copies that list into its font query for every shaped item, and again per cluster
  for digits and other characters that have an emoji form. `TextShaper::covered`
  checks each character against a per-face coverage bitmap (`FaceCoverage`, filled in
  64-codepoint blocks on first use). Text the face covers is shaped against the
  embedded-only collection. Parley stops at the first font that maps a whole cluster
  and the embedded face is first in both lists, so the glyphs are the same.

  Text with a character the face lacks (an emoji, "✓", CJK) uses the full collection,
  but usually not the full stack. `TextShaper::narrow_stacks` builds a short stack:
  the embedded families, then only the system families that map at least one of the
  lacking characters, in their original order. The short stack goes into a generic
  family that fontconfig leaves empty (`UiSerif` for the sans faces, `UiMonospace` for
  mono) on the shaper's own collection, and the text is shaped with that generic.
  Names would not work, because the embedded symbol face is also called "DejaVu Sans".

  Which families map a character is a row of bits, one per family of the stack, kept
  process-wide in `FamilyRows` and keyed by character and face (the face fixes the
  stack and the attributes). Every shaper, fork and remount shares the rows. Working
  one out means querying every system family of the stack, about 187 here, which
  loads their font files: 270 to 460 ms for the first character, milliseconds for
  later ones. So the shaping thread never does it. On a missing row it requests the
  row and shapes the text with the full stack, which gives the same glyphs. One worker
  thread, "schnellui-font-rows", owns its own collection clone and source cache,
  scans requests in order, and unmaps the font files when its queue runs dry. The
  next shape of the text finds the rows and takes the short stack. A shape that hits
  only reads the rows under one uncontended lock. On wasm32 there is no worker, so
  rows never arrive and text keeps the full stack. Tests wait for rows with
  `TextShaper::wait_for_family_rows`, and
  `an_unseen_character_shapes_on_the_full_stack_without_scanning` checks that a miss
  neither blocks nor scans.

  The glyphs come out the same because of how Parley picks a font per cluster. It
  keeps the first font that maps the whole cluster, else the one that first mapped the
  largest share, else the first font. A dropped family maps nothing the embedded face
  lacks, so in any cluster it maps a subset of what the embedded face (always first)
  already mapped, and Parley discards it. The emoji generic and script fallbacks that
  Parley appends are unchanged. Parley also maps a cluster's NFC and NFD forms, which
  can hold characters that are not in the text. For a lacking kana the row also marks
  families that map the kana it composes with or decomposes into (`KANA_PAIRS`, 58
  pairs). Any other lacking character that takes part in canonical composition sends
  the text down the full stack (`normalization_inert`: Hangul, Indic letters, arrows
  and math operators from U+2190 to U+22FF, accented letters).

  Digits and emoji still cost something on the short path: for those clusters Parley
  appends the Emoji generic, which on a desktop is about 184 system families. The
  tests `covered_text_shapes_the_same_as_the_full_family_stack` and
  `covered_spans_shape_the_same_as_the_full_family_stack` compare every path with the
  full stack (`TextShaper::set_full_stack_only`), and
  `uncovered_text_takes_the_short_family_stack` checks which texts take the short
  path.
- `GlyphAtlas` ([`types.rs`](../crates/schnellui/src/text/types.rs)) is a shelf-packed R8
  texture. Every written rect bumps `generation` and goes into a bounded write log.
  When a glyph does not fit, the rasterizer calls `grow` (doubling the height up to a
  cap) only if `can_ever_fit` says growth can help. Growth bumps the generation and
  drops the log, so renderers re-upload fully. `has_headroom` tells callers whether an
  atlas is too full to carry over.

The text engine (shaper and atlas) outlives the tree it was built for:

- Theme rebuilds. `rebuild_with_theme` ([`app_theme.rs`](../crates/schnellui/src/app_theme.rs))
  moves the shaper and atlas into the replacement app and leaves the old app a
  detached shaper and a 1x1 atlas. Glyphs already rasterized stay cache hits and the
  renderer keeps its texture. If the atlas has no headroom, the replacement starts
  fresh.
- Remount hooks. `App::with_remount_engine`
  ([`app_new.rs`](../crates/schnellui/src/app_new.rs)) lets a hook build its
  replacement on the running engine. The first `App::new` inside the hook claims a
  fork: `TextShaper::fork` copies the glyph cache and font ids, and `GlyphAtlas::fork`
  keeps the atlas id and write log. The host calls `GlyphAtlas::resolve_fork` when it
  installs the replacement ([`host.rs`](../crates/schnellui/src/windowed/host.rs),
  `poll_remount`). The fork keeps the id only if the running atlas wrote nothing since
  the fork. Otherwise it gets a new id and the renderer treats it as a new atlas.
  `App::adopt_text_engine` does the same by swap for a freshly constructed app.

## Terminal grids

[`TerminalGrid`](../crates/schnellui/src/widgets/terminal_grid.rs) paints a fixed-cell
terminal viewport. Its model is `TerminalGridModel`, a row-major `Vec<TerminalCell>`.

Cells own no heap memory in the common case. `TerminalCell::grapheme` is a
`CompactString` (the `compact_str` crate, re-exported from the module), which keeps
up to 24 bytes inline, and `TerminalCell::hyperlink` is an `Option<Arc<str>>`, so a
run of linked cells shares one allocation. Cloning a cell or `clone_from` never
allocates (`terminal_cell_clone_allocates_nothing` in
[`alloc_budget.rs`](../crates/schnellui/tests/alloc_budget.rs)). The per-face glyph
shape cache, `TerminalGridState::glyph_shape_cache`, is keyed by `CompactString` and
looked up by `&str`, so a cache hit allocates nothing.

There are four sources:

| Constructor | How updates arrive | Per-update work |
| --- | --- | --- |
| `TerminalGrid::new` | none | none |
| `TerminalGrid::dynamic` | a tracked signal subscription | the closure builds a full model, `plan_incremental_paint` diffs every cell |
| `TerminalGrid::dynamic_versioned` | a polled `u64` revision | same as `dynamic`, only when the revision moves |
| `TerminalGrid::patched` | a polled `u64` revision | the host writes changed rows in place; no clone, no diff |

`TerminalGrid::patched(revision, patch)` hands the closure a `TerminalGridPatch`
([`patch.rs`](../crates/schnellui/src/widgets/terminal_grid/patch.rs)) that borrows
the retained state. `row_mut` returns one row's cells and marks that row's paint and
accessible text dirty. `set_cursor` and `set_selection` compare first and dirty only
the old and new rows. `resize` keeps the overlapping cells, requests layout and marks
everything dirty. `set_colors`, `set_images` and `images_mut` cover the rest. The
patch also runs once during `View::build`, against an empty 0x0 model, so the host
fills the grid before the first frame.

`apply_patch` ([`interaction.rs`](../crates/schnellui/src/widgets/terminal_grid/interaction.rs))
removes the `TerminalGridState` from the registry while the closure runs, so no
registry borrow is held across user code, then puts it back and publishes the
channels it touched. The host wakes the window with `App::redraw_signal()`.
`WindowedApp::redraw` runs `settle_frame`, which reaches `poll_dynamic_sources`
through `run_dynamic_slots`.

Dirty rows live in a `RowSet` (a flag per row plus a list of the set rows). Paint
work is proportional to the dirty rows:

- `emit_one` returns at once when nothing is dirty. Otherwise
  `rebuild_dirty_rows` walks the list and re-emits each row's background runs and
  glyphs into its cached `TerminalRowPaint`.
- `pad_row_fragment` pads each row's background and glyph fragments with
  invisible 1x1 primitives (zero alpha, inside the row) up to a grow-only capacity,
  1.5x the largest count seen plus 4. Typing at a prompt therefore fills a spare slot
  instead of growing the row. Rows that never held content stay empty, so a blank
  grid is still one backdrop primitive.
- `patch_dirty_rows` sorts the list in place. If no row changed its primitive
  count, each row's background and glyph fragments are copied over their ranges with
  `Scene::paint_range_mut`, so the renderer re-encodes only those rows (see
  [The GPU path](#the-gpu-path)), and `TerminalPaintCache::reindex` (O(rows)) is
  skipped. Otherwise the rows are spliced through `paint_mut` and the node is
  re-encoded whole. A cursor change of unchanged length rewrites only the cursor
  range, the last section, the same way.
- `emit_one` is the only place a terminal marks itself paint-dirty.
  `apply_patch` and `apply_dynamic_model` leave paint to it, because a blanket
  `mark_dirty(PAINT)` would turn the recorded ranges back into a whole-node update.

The accessible value is the grid's plain text, rows joined by `\n`.
`sync_a11y_value` keeps it in the node's existing `A11yData::value` string. After
mount or a resize it rebuilds the value in place. Otherwise it re-renders only the
rows on `a11y_rows` into a scratch buffer, compares each with its byte range
(`a11y_row_ends`) and splices a changed row with `String::replace_range`, shifting the
later offsets when the length moved. An identical rewrite leaves the node a11y-clean.
The full-model sources use the same function, fed by the rows
`plan_incremental_paint` found with changed text, so they no longer allocate a fresh
`plain_text` string per update.

Measured on an 80-column grid, one row rewritten with glyphs already cached:

| Path | 24 rows | 240 rows |
| --- | --- | --- |
| `dynamic_versioned`, before this change | 48 allocations, 127,006 bytes | 52 allocations, 1,294,366 bytes |
| `dynamic_versioned`, now | 1 allocation, 107,520 bytes | 1 allocation, 1,075,200 bytes |
| `patched` | 0 | 0 |

The counts cover one `App::frame` after the revision moved. The remaining
`dynamic_versioned` allocation is the host closure's full model clone.

`patched_terminal_row_rewrite_allocates_nothing` gates the last row. Building the
AccessKit `TreeUpdate` for the changed terminal node copies the whole value into
AccessKit's `Node`, so it is budgeted separately
(`patched_terminal_a11y_update_stays_within_budget`, `TERMINAL_A11Y_UPDATE_BUDGET`).
Its allocation count is the same at 24 and 240 rows; its bytes follow the text length.

On the renderer side, `terminal_row_echo_reencodes_and_uploads_one_row`
([`retained_tests.rs`](../crates/schnellui/src/render_wgpu/retained_tests.rs)) echoes
one 200-glyph row in a 200x60 grid (12,061 primitives). Through `paint_mut` the
renderer re-encodes all 12,061 primitives and `patch_slot` then finds the 12,800
changed bytes. Through `paint_range_mut` it re-encodes the row's 200 primitives and
uploads the same 12,800 bytes (200 glyph instances). Typing one character into a
padded row re-encodes 1 primitive and uploads 64 bytes. The same character inserted
into an unpadded row re-encodes 12,062 primitives and uploads 371,264 bytes, because
every later glyph instance shifts. `ranged_edits_match_a_full_gather` checks ranged
patches against a full gather after every step. The bench measures only the CPU frame
pass, so this GPU-side number has no bench row.

## Streamed images

`Image::dynamic_rgba_versioned(revision, frame)`
([`media.rs`](../crates/schnellui/src/widgets/lib/media.rs)) shows a stream of RGBA
frames, such as a browser panel, without remounting. `poll_dynamic_images`
([`frame.rs`](../crates/schnellui/src/widgets/lib/frame.rs)) calls `revision` every
frame and `frame` only when it moved:

- A frame no larger than the image's allocation is copied over its existing texels
  with `ImageAtlas::write_rect_strided`
  ([`types.rs`](../crates/schnellui/src/scene/types.rs)). The write is logged, so
  `GpuCore::ensure_image_atlas` uploads that sub-rect only. The quad samples just the
  current frame, so shrinking keeps the larger allocation as capacity.
- A larger frame needs a new region. The old one goes back with `ImageAtlas::free`
  once the new one is in place. The new allocation is at least 1.25x the old one in
  each direction, so a panel dragged wider re-allocates a few times rather than once
  per pixel.
- When the atlas cannot fit the frame (it is capped at `ImageAtlas::MAX_DIM`, 4096,
  per side) the image keeps the largest region it can get and shows the frame's
  top-left crop rather than freezing.

A 1920x1080 frame fits. The first one grows the shared atlas to 2048x2048, a one-time
full upload. `ImageAtlas::log_write` reserves its bounded write log on first use, so a
same-size frame update allocates nothing (`streamed_image_frame_allocates_nothing`,
bench row `browser_frame_stream`). The [`servo`](../examples/servo/src/main.rs)
example publishes each new Servo frame into a `FrameFeed` behind this constructor and
remounts only when navigation state, the viewport or the address bar changes.

Image regions follow their widgets. When a subtree is replaced, `purge_nodes` hands
the regions of its pixel images, streamed images and terminal grid images back with
`ImageAtlas::free`, which clears them and keeps them on a free list. Allocation takes
the smallest free region that fits before it opens new shelf space, and freed
neighbours merge, so a panel that remounts with the same image reuses its old region
instead of growing the atlas toward `MAX_DIM`.

## Accessibility

Widgets record roles, names, values, states, actions and bounds in the scene's a11y
column. [`schnellui::a11y`](../crates/schnellui/src/a11y/mod.rs) turns that data into
AccessKit `TreeUpdate`s. The retained widget id is the AccessKit node id
(`to_access_id`).

The native host chooses one of three updates per frame
([`plan_accessibility_update`](../crates/schnellui/src/windowed/host.rs)):

- `Skip`: nothing is a11y-dirty and the focus target did not change
  (`incremental_update_needed`).
- `Incremental`: send only the nodes on `a11y_dirty()` (`build_incremental_tree_update`).
  A node whose box moved is on that list because `set_layout` marks it, so a reflow
  does not need a full tree.
- `Full`: first publish, remount, resize, a title change, a different `render_revision`
  than the one last published, or a different active modal root.

Caches live on the scene so repeated queries do not walk the tree:

- The `(active modal root, focused widget)` pair (`a11y_scope_cache`, filled by
  `scope` in the a11y crate).
- The keyboard tab order (`with_tab_order_cache`, filled by `with_tab_order`).

`a11y_mut`, `set_visible` and structural edits invalidate both. `set_a11y_state`
invalidates them only when a FOCUSED, MODAL or DISABLED bit flips. Table row and
column facts are memoized per parent in the incremental build (`TableMemo`).

Raw input for focused surfaces (terminals, browser panels) is routed by
`App::dispatch_focused_input` and `dispatch_focused_key_handler`
([`app_input.rs`](../crates/schnellui/src/app_input.rs)). Both find the binding by
borrowing the focused node's role and name, so a key event does not copy the name
(`focused_key_dispatch_allocates_nothing`).

Pointer, keyboard and assistive actions converge on the widget dispatch path.
`App::dispatch_action` routes AccessKit `Click`, `SetValue`, scrolling, focus and
slider adjustments to the same handlers native interaction uses. The renderer-neutral
`DriveAction` applies the same role-and-name targeting to the retained and HTML paths.

```rust,ignore
use schnellui::{a11y::Role, signal::create_signal, template::DriveAction, view, App};
use schnellui::widgets::View;

fn counter() -> impl View {
    let count = create_signal(0_i64);
    view! {
        column {
            text(role = Role::Status) { (count.get().to_string()) }
            button(on:click = move || count.update(|value| *value += 1)) { "Increment" }
        }
    }
}

let mut app = App::mount(counter());
assert!(app.drive_action(&DriveAction::click(Role::Button, "Increment")));
app.frame();
```

```mermaid
flowchart LR
  P[Pointer or keyboard] --> D[Widget dispatch]
  K[AccessKit action] --> D
  Q[DriveAction role and name] --> D
  D --> C[Widget callback or edit handler]
  C --> S[Signal or retained-state change]
  S --> F[Retained path: next dirty frame]
  F --> A[AccessKit update]
  F --> O[WGPU scene]
  S --> H[HTML path: rerender template]
  H --> R[Reconcile semantic DOM]
```

The [`counter`](../examples/counter/src/main.rs) example locates a button by role and
name, dispatches real `ActionRequest`s, then checks the accessibility tree.

## Hit testing

`hit_test` ([`interaction.rs`](../crates/schnellui/src/widgets/lib/interaction.rs))
returns the top-most content leaf at a point. It follows the same scroll offsets and
clips the renderer applies.

- Subtree bounds. `Scene::subtree_bounds` returns the union of a subtree's rects, or
  just the viewport for a clipping `Scroll`. `leaf_hit` skips a whole branch when the
  point is outside it. Bounds are cached per node and recomputed lazily, only along the
  ancestor chains of nodes whose geometry or structure changed (`mark_bounds_dirty`).
- Child index. A parent with 16 or more children (`CHILD_INDEX_MIN`) keeps its
  children sorted by the top edge of their bounds, with a running maximum bottom edge.
  `child_hit_candidates` answers a point with a binary search and a short backward scan.
  The caller re-tests each candidate exactly.
- Overlays. `Scene::overlays` iterates a dense root list, so the cost is the number of
  overlays, not the size of the scene. `overlay_hit` picks the overlay with the highest
  `(level, order)` that contains the point, which matches paint order. The base walk
  runs with overlays skipped. An active modal dialog layer is searched alone, and a
  miss inside it hits the backdrop, so everything else is inert.
- Per-event cache. `App::update_pointer_proximity` stores the resolved hit as a
  `PointerHit` with the point, `render_key()` and `paint_epoch()`
  ([`lib.rs`](../crates/schnellui/src/lib.rs),
  [`app_interaction.rs`](../crates/schnellui/src/app_interaction.rs)). `cursor_at` reuses
  it through `pointer_hit_at` when all three still match. The entry is stored after
  the hover decoration is applied, so that paint-only change does not invalidate it.

### Touch

[`windowed/touch.rs`](../crates/schnellui/src/windowed/touch.rs) decides what a finger
means and plays it through the mouse handlers, so widgets see one kind of pointer. A
gesture starts `Pending` and becomes a pan, a drag or a long press once the finger
moves 8 px or rests 500 ms; otherwise the lift is a click. While a finger owns the
pointer, mouse motion only updates where the mouse is, because X11 also moves the
mouse pointer along with the first finger. A mouse button or wheel takes the pointer
back.

A pan latches one viewport
([`widgets/lib/touch_scroll.rs`](../crates/schnellui/src/widgets/lib/touch_scroll.rs))
and moves it through the same path as the scrollbar, without allocating. The fling
after it is a frame activity: its offset is computed from the time since the lift, so
it ends at the same place at any frame rate. A remount carries both over to the
counterpart viewport.

## The `Template` renderer seam, HTML and Android

[`Template`](../crates/schnellui/src/template/mod.rs) is a statically typed component
value. Its `render` method accepts a `TemplateRenderer`, whose associated `Node` is
chosen by the backend. Component defaults, composition, semantics and callback
ownership stay in `schnellui::template`. Renderers only map them to nodes.

The retained adapter is
[`SceneTemplate`](../crates/schnellui/src/widgets/template.rs): it returns `AnyView`,
which `App::mount_template` mounts normally. It builds the real retained widget for
every component the Android renderer maps natively: Switch and Radio with their label
beside them, Dropdown, Dialog, TabBar and Tab, List and ListItem, Table and TableRow,
RichText, ThemeProvider (`"dark"` or `"light"`), DragHandle, ProgressBar and the rest.
A dropdown's options and a table's rows are data in the retained widgets, but a template
renders them as children first. Each one renders to a placeholder and leaves its data
with the adapter, and the parent claims the data by the placeholder's address. The
retained Dropdown is controlled: `open` comes from the props, and `on_toggle` receives
the state the user asked for. Retained table cells hold text only, so a TableRow's
children are not shown. DockArea, GroupedTabList, TabGroup and TabNode stay a column of
their children led by their label. The HTML branch (feature `render-html`)
uses [`HtmlRenderer`](../crates/schnellui/src/render_html/renderer.rs) and `DomTemplate`
([`template.rs`](../crates/schnellui/src/render_html/template.rs)) to emit semantic DOM
and CSS. It uses no canvas and does not translate WGPU draw commands. SSR and routing
(feature `ssr`) are in [`ssr.rs`](../crates/schnellui/src/render_html/ssr.rs) and
[`ssr/router.rs`](../crates/schnellui/src/render_html/ssr/router.rs). The Android branch
(feature `render-android`) uses
[`AndroidRenderer`](../crates/schnellui/src/render_android/renderer.rs) and
`AndroidTemplate` to diff a node tree into a binary op buffer applied to real
`android.widget` views over JNI (see [android-renderer.md](android-renderer.md)).

```rust,ignore
use schnellui::template::{column, Button, Text};
use schnellui::App;

let page = column()
    .child(Text::new("Template component"))
    .child(Button::new("Continue"));

// Native retained scene:
let app = App::mount_template(page);
```

A template value is consumed when rendered. Create it again (often from a small view
factory) when targeting more than one backend:

```rust,ignore
use schnellui::render_html::HtmlRenderer;
use schnellui::template::{column, Button, Text};

let document = HtmlRenderer::new(640, 360).render(
    column().child(Text::new("Template component")).child(Button::new("Continue")),
);
assert!(document.as_str().contains("Continue"));
```

```mermaid
flowchart LR
  T[Template component tree] --> R{TemplateRenderer}
  R --> ST[SceneTemplate]
  ST --> V[retained View]
  V --> N[App, Scene, layout, WGPU / SIMD CPU]
  R --> DT[DomTemplate]
  DT --> H[HTML and CSS]
  H --> B[Browser or SSR hydration]
  R --> AT[AndroidTemplate]
  AT --> AO[Diffed binary op buffer]
  AO --> AW[android.widget views via JNI]
```

How the HTML path works:

- Single-buffer emission. `DomTemplate` appends each node's own markup to one
  `String` (`buf`) while the template renders bottom-up. A `NodeRec` records the
  node's range, its children and an optional key and ref. `Display for Rendered` walks
  the node table once and writes the document in order, so every byte is copied once
  into the buffer and once into the output, whatever the depth. Attributes added after
  the fact (`key`, `ref`) are written between the opening tag and the children at
  serialization time, not spliced into finished text.
- Keys. `TemplateRenderer::keyed` stores an escaped `data-sui-key`. If a node is keyed
  twice, the outermost key wins.
- Rendering a page. `HtmlRenderer::render_page` returns a `RenderedPage` with the body,
  the responsive CSS and the handlers. The theme stylesheet (`StyleBase`) is built once
  per renderer. `style_hash` hashes only the responsive rules, because only they vary
  between renders, and `style_update` sends the stylesheet only when the hash changed.
- Installed reconcile function. [`reconcile.js`](../crates/schnellui/src/render_html/reconcile.js)
  defines `globalThis.__schnelluiPatch(bodyHtml, styleText)` once per page. Native
  Chromium installs it with `RECONCILE_SCRIPT`, then each update calls it through
  `patch_call_params` ([`scripts.rs`](../crates/schnellui/src/render_html/scripts.rs)),
  which passes the markup as a CDP call argument. In the browser, `wasm_install_patch`
  evaluates the script once and `wasm_patch` calls the function. The script never
  contains the document, so its size is constant. The function owns a
  `<style id="schnellui-native-styles">` element and the `#schnellui-root` element, so
  a host page's own styles are left alone.
- Keyed patching. The reconciler matches children by `id`, then `data-sui-key`, then
  `role` plus `name`. It moves matched nodes, patches attributes and text, syncs form
  state, and walks the live children with a `nextSibling` cursor. It records stats
  (`attributes`, `text`, `inserted`, `removed`, `replaced`, `moved`) and a `matches`
  flag from `isEqualNode`. After patching it restores focus by key path and keeps the
  text selection. It runs against a fake DOM in
  [`reconcile_test.mjs`](../crates/schnellui/src/render_html/reconcile_test.mjs).
- SVG. A `TrustedHtml` markup value
  ([`schnellui::template`](../crates/schnellui/src/template/mod.rs)) is inserted
  verbatim. SVG source given as a plain value is emitted as
  `<img src="data:image/svg+xml;base64,...">`, so scripts in the source cannot run,
  and the GPU backend draws the same source as an image.
- SSR. `SsrChain` and `HtmlRouter` render documents on the server and carry a typed
  hydration payload. In the browser `take_hydration` and `HtmlRouter::mount`
  (wasm32 only) start the client.

The complete native-HTML gallery and its driven scenario are in
[`examples/html_native`](../examples/html_native/src/main.rs).

## Allocation and time gates

SOUL.md makes zero allocation on the re-render path a hard rule. Two things enforce it.

- [`crates/schnellui/tests/alloc_budget.rs`](../crates/schnellui/tests/alloc_budget.rs)
  measures the second `set_signal` plus `frame` call of a paint-binding scenario and
  asserts zero allocations and zero bytes. Other tests in the file bound the text path
  and the other budgeted rows. Run it with:

  ```sh
  cargo test -p schnellui --features count-allocations --test alloc_budget
  ```

- [`bench/`](../bench/src/main.rs) is the `schnellui-bench` binary. Its table of paths
  ([`config.rs`](../bench/src/config.rs), `paths`) has 19 `Zero` rows, 3 `Bounded`
  rows and 11 `Report` rows. A zero row must allocate nothing in every measured
  iteration, so a drifting count fails. The 19 scale rows (`scale_paths`) run a path at
  n = 10, 100 and 1000 and print `SCALES-FLAT` only if the time ratio stays under 3x
  and allocation counts and bytes are identical with no net retained allocations.
  The process exits non-zero on any failed budget or scale row. `--allocations-only`
  gates counts, bytes, and balance while reporting wall-clock timing without gating it.

  ```sh
  cargo build --release -p schnellui-bench
  ./target/release/schnellui-bench --iters 300
  ./target/release/schnellui-bench --list
  ./target/release/schnellui-bench --filter text_edit --json
  ```

[`scripts/ci.sh`](../scripts/ci.sh) runs formatting, core unit and integration tests,
HTML and Android renderer tests, live headless-windowed tests, allocation tests, and
the release benchmark's deterministic allocation gate. The GitHub Actions workflow
installs a software Vulkan adapter so GPU pixel equivalence tests can run on a hosted
Linux runner, and retains the JSON allocation report. Wall-clock scaling remains a
local benchmark check. There is no instruction-count gate yet.

Budgets only go down. Never raise one, and never turn a zero row into a non-zero row.
The debugging servers are described in
[docs/debugging](debugging/DEBUG_INSTRUMENTATION.md).

## Known gaps against SOUL.md

SOUL.md describes the target design. This list is what the code does not do yet, each
with the evidence.

- `Codegen` still targets native widgets; `RenderMode::WebGl2` does not select an
  alternate backend. There is no WebGL2 backend.
- Reactive attributes require explicit closures. Unsupported closure properties
  produce a compile error; ordinary configuration expressions run only at mount.
- Hot reload supports text/button labels and a reviewed set of literal attributes.
  New static child types are text, column, row, stack and spacer. Other widget
  changes and attribute removals request a rebuild. Templates own data descriptors,
  not preallocated scene nodes shared between applications.
- Tile caching currently uses one picture rather than separate slices by update
  frequency. Incremental fingerprinting re-hashes only instances in `changed_spans`,
  but refolding a marked tile still scans every stored instance span linearly, dirty
  frames clear the scratch attachment as a whole, and scroll/property updates still
  re-gather instance coordinates rather than compositing independently cached slices.
- No interned primitive scene, GPU indirection cache, or indirect draws. `PaintData`
  owns primitives and GPU buffers hold direct quad, glyph and image instances.
- CI enforces deterministic allocation counts and bytes. `iai-callgrind` and `divan`
  are not dependencies, so SOUL.md's instruction-count gate is still outstanding.
- The signal runtime is process-global. `RUNTIME` in
  [`arena.rs`](../crates/schnellui/src/signal/arena.rs) is one static
  `Lazy<Mutex<Runtime>>`, and `FLUSH_LOCK` serializes flushes. Two apps in one process
  share a graph. SOUL.md directive 7 asks for a runtime that does not force a single
  global store.
- The SVG caches are process-global as well. `parsed_svg_cache` and `raster_svg_cache`
  ([`svg.rs`](../crates/schnellui/src/widgets/svg.rs)) and the async raster pool
  ([`svg/async_raster.rs`](../crates/schnellui/src/widgets/svg/async_raster.rs)) are
  `OnceLock` statics shared by all apps.
- The a11y path allocates. `TreeUpdate` and `Node` own their storage, so the
  incremental update is budgeted, not zero. SOUL.md accepts this. For a terminal the
  copied value is the whole grid text, so its bytes grow with the grid size.
- A terminal row that outgrows its padded capacity, or whose edit turns a padding
  glyph into a quad-buffer primitive (an underline or strike `Line`), still takes a
  whole-node re-encode in `Instances::update_node`. Capacity grows by half each time,
  so this happens O(log n) times per row.
