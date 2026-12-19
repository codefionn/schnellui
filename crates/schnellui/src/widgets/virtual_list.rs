//! Retained, variable-height virtual lists.
//!
//! A [`VirtualListController`] owns data identity and geometry; [`VirtualList`]
//! owns only the mounted shell.  The controller therefore stays useful outside a
//! view factory (streaming rows can be refreshed one key at a time), while the
//! mounted shell retains rows that overlap consecutive pixel windows.  The
//! implementation deliberately keeps the expensive pieces behind this small
//! interface: callers provide keys and a row factory, never spacers, ranges, or
//! layout feedback plumbing.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::rc::Rc;

use schnellui::a11y::Role;
use schnellui::layout::{Container, ContainerStyle, LayoutEngine};
use schnellui::scene::{DirtyFlags, Point, Scene, WidgetId, WidgetKind};
use schnellui::text::{GlyphAtlas, TextShaper};

use crate::widgets::{purge_nodes, scroll_metrics, AnyView, BuildCtx, Runtime, Scroll, View};

/// Pixels kept mounted above and below the visible viewport by default.
pub const DEFAULT_OVERSCAN: f32 = 320.0;

/// Cloneable, UI-thread handle for a virtualized sequence.
///
/// Keys are unique and define row identity.  `replace`, `insert`, `remove`, and
/// `refresh` only mark the controller; the next retained frame reconciles the
/// pixel window.  Rows whose key remains in that window retain their exact
/// [`WidgetId`] and all widget-local state.
pub struct VirtualListController<K> {
    inner: Rc<RefCell<Controller<K>>>,
}

impl<K> Clone for VirtualListController<K> {
    fn clone(&self) -> Self {
        Self {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<K> VirtualListController<K>
where
    K: Clone + Eq + Hash + 'static,
{
    /// Creates a controller. Unknown rows use `estimated_height` until their
    /// retained row has completed one layout pass. A key that repeats keeps only
    /// its first row.
    pub fn new(keys: impl IntoIterator<Item = K>, estimated_height: f32) -> Self {
        let estimated_height = sane_height(estimated_height);
        let keys = unique_keys(keys);
        Self {
            inner: Rc::new(RefCell::new(Controller::new(keys, estimated_height))),
        }
    }

    /// Replaces sequence order and membership. Existing keys keep their measured
    /// height; new keys start from the estimate. A key that repeats keeps only
    /// its first row.
    pub fn replace(&self, keys: impl IntoIterator<Item = K>) {
        let keys = unique_keys(keys);
        self.inner.borrow_mut().replace(keys);
    }

    /// Inserts `key` at `index` (or at the end when the index is too large). A
    /// key already in the list moves to `index` of the list without it.
    pub fn insert(&self, index: usize, key: K) {
        self.inner.borrow_mut().insert(index, key);
    }

    /// Removes one key. Returns whether it was present.
    pub fn remove(&self, key: &K) -> bool {
        self.inner.borrow_mut().remove(key)
    }

    /// Requests a retained replacement of one currently mounted row. Offscreen
    /// rows are simply rebuilt when they next enter the pixel window.
    pub fn refresh(&self, key: &K) {
        self.inner.borrow_mut().refresh(key);
    }

    /// Requests retained refreshes for every mounted row.
    pub fn refresh_all(&self) {
        self.inner.borrow_mut().refresh_all();
    }

    /// Scrolls so the row named `key` starts at the top of the viewport, or as
    /// near to it as the end of the list allows. The row need not be mounted.
    /// The next retained frame moves the viewport and mounts the rows around
    /// it. Returns false, and scrolls nothing, when the list has no such key.
    pub fn scroll_to_key(&self, key: &K) -> bool {
        self.inner.borrow_mut().scroll_to_key(key)
    }

    /// Sets the retained overscan in logical pixels.
    pub fn overscan(&self, pixels: f32) {
        let mut inner = self.inner.borrow_mut();
        let pixels = pixels.max(0.0);
        if (inner.overscan - pixels).abs() > f32::EPSILON {
            inner.overscan = pixels;
            inner.dirty = true;
        }
    }

    /// Current estimated total height. This is O(1), even for long transcripts.
    pub fn estimated_height(&self) -> f32 {
        self.inner.borrow().heights.total()
    }

    /// Number of source rows, including rows that are currently offscreen.
    pub fn len(&self) -> usize {
        self.inner.borrow().keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the viewport shows the end of the list, as of the last scroll or layout.
    pub fn at_end(&self) -> bool {
        self.inner.borrow().at_end
    }

    /// Notes a user scroll. Returns the new end state when it changed.
    fn note_scroll(&self, offset: f32) -> Option<bool> {
        let mut inner = self.inner.borrow_mut();
        let before = inner.at_end;
        inner.note_scroll(offset);
        (inner.at_end != before).then_some(inner.at_end)
    }
}

/// A scroll viewport backed by a [`VirtualListController`].
///
/// `row` is called only for rows entering the retained pixel window, plus a
/// single bootstrap row before the first viewport layout. It may return any
/// regular SchnellUI view, including rich markdown cards.
/// The row factory of a [`VirtualList`]: builds one visible row's view from its key.
type RowFactory<K> = Box<dyn FnMut(&K) -> AnyView>;

pub struct VirtualList<K> {
    controller: VirtualListController<K>,
    row: Option<RowFactory<K>>,
    scroll: Scroll,
    align_end: bool,
    roving: bool,
    on_end_change: Option<Rc<dyn Fn(bool)>>,
}

impl<K> VirtualList<K>
where
    K: Clone + Eq + Hash + 'static,
{
    pub fn new<V>(
        controller: VirtualListController<K>,
        mut row: impl FnMut(&K) -> V + 'static,
    ) -> Self
    where
        V: View,
    {
        Self {
            controller,
            row: Some(Box::new(move |key| Box::new(row(key)))),
            scroll: Scroll::new(),
            align_end: false,
            roving: false,
            on_end_change: None,
        }
    }

    /// Makes the rows one Tab stop, as the rows of a [`List`](crate::widgets::List) are:
    /// Tab enters at the selected row, else the first mounted one, and the arrow keys move
    /// between rows. The focused row scrolls into view, which mounts the rows past it.
    pub fn roving(mut self, roving: bool) -> Self {
        self.roving = roving;
        self
    }

    pub fn label(mut self, name: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.scroll = self.scroll.label(name);
        self
    }

    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.scroll = self.scroll.size(width, height);
        self
    }

    pub fn min_width(mut self, width: f32) -> Self {
        self.scroll = self.scroll.min_width(width);
        self
    }

    pub fn min_height(mut self, height: f32) -> Self {
        self.scroll = self.scroll.min_height(height);
        self
    }

    pub fn scrollbar(mut self, visible: bool) -> Self {
        self.scroll = self.scroll.scrollbar(visible);
        self
    }

    /// With a scrollbar: keeps the bar's strip reserved even while the rows fit,
    /// so the rows do not shift when the list starts to overflow.
    pub fn stable_gutter(mut self, stable: bool) -> Self {
        self.scroll = self.scroll.stable_gutter(stable);
        self
    }

    /// Fades the rows into `ground` at an edge with more rows beyond it. See
    /// [`Scroll::edge_fade`].
    pub fn edge_fade(mut self, ground: crate::Color, height: f32) -> Self {
        self.scroll = self.scroll.edge_fade(ground, height);
        self
    }

    /// Pins the list to its end while it is already at the end, including when
    /// streamed data changes the estimated or measured content extent.
    pub fn follow_end(mut self, enabled: bool) -> Self {
        self.scroll = self.scroll.follow_end(enabled);
        self
    }

    pub fn restoration_key(mut self, key: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.scroll = self.scroll.restoration_key(key);
        self
    }

    /// Puts the rows at the end of the viewport while they are shorter than it, as a
    /// chat does: the newest row sits right above what follows the list, and the free
    /// room is above the first row. A list that fills its viewport is unchanged.
    pub fn align_end(mut self, enabled: bool) -> Self {
        self.align_end = enabled;
        self
    }

    /// Calls `f` with the new state when a user scroll brings the end of the list into
    /// view or takes it out. Runs after the controller is released, so `f` may use it.
    pub fn on_end_change(mut self, f: impl Fn(bool) + 'static) -> Self {
        self.on_end_change = Some(Rc::new(f));
        self
    }
}

impl<K> View for VirtualList<K>
where
    K: Clone + Eq + Hash + 'static,
{
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let mut this = *self;
        this.controller.inner.borrow_mut().follow_end = this.scroll.follow_end;
        this.controller.inner.borrow_mut().align_end = this.align_end;
        let controller = this.controller.clone();
        let callback_controller = controller.clone();
        let on_end_change = this.on_end_change.take();
        this.scroll = this.scroll.on_scroll(move |offset| {
            if let (Some(at_end), Some(f)) =
                (callback_controller.note_scroll(offset), &on_end_change)
            {
                f(at_end);
            }
        });
        let content = VirtualListContent {
            roving: this.roving,
            controller,
            row: this
                .row
                .take()
                .expect("VirtualList row factory is built once"),
        };
        Box::new(this.scroll.child(content)).build(ctx, parent)
    }
}

struct VirtualListContent<K> {
    roving: bool,
    controller: VirtualListController<K>,
    row: RowFactory<K>,
}

impl<K> View for VirtualListContent<K>
where
    K: Clone + Eq + Hash + 'static,
{
    fn build(self: Box<Self>, ctx: &mut BuildCtx, parent: Option<WidgetId>) -> WidgetId {
        let scroll = parent.expect("VirtualListContent must be mounted below Scroll");
        // A roving list's content is a list, so its rows are one Tab stop. It lays out
        // as the column it otherwise is.
        let kind = if self.roving {
            WidgetKind::List
        } else {
            WidgetKind::Column
        };
        let content = ctx.scene.insert(kind, Some(scroll));
        ctx.scene.a11y_mut(content).role = Role::List.as_u16();
        ctx.layout
            .set_container(content, ContainerStyle::new(Container::Column));

        let before = spacer(ctx, content, 0.0);
        let after = spacer(ctx, content, self.controller.estimated_height());
        register_virtual_list(
            &ctx.runtime,
            Box::new(MountedList {
                controller: self.controller,
                row: self.row,
                scroll,
                content,
                before,
                after,
                mounted: HashMap::new(),
                scratch: Scratch::default(),
                lead: 0.0,
            }),
        );
        content
    }
}

fn spacer(ctx: &mut BuildCtx, parent: WidgetId, height: f32) -> WidgetId {
    let id = ctx.scene.insert(WidgetKind::Column, Some(parent));
    ctx.scene.a11y_mut(id).role = Role::Group.as_u16();
    let mut style = ContainerStyle::new(Container::Column);
    style.height = Some(height.max(0.0));
    ctx.layout.set_container(id, style);
    id
}

/// Invoked by `App::frame` before layout. It updates only virtualized hosts whose
/// controller/window changed and leaves overlapping row roots resident.
pub fn reconcile_virtual_lists(
    runtime: &Runtime,
    context: &crate::widgets::Context,
    scene: &mut Scene,
    layout: &mut LayoutEngine,
    text: &mut TextShaper,
    atlas: &mut GlyphAtlas,
    scale: f32,
) -> bool {
    let mut hosts = take_virtual_lists(runtime);
    let mut changed = false;
    for host in &mut hosts {
        changed |= host.reconcile(runtime, context, scene, layout, text, atlas, scale);
    }
    hosts.retain(|host| host.alive(scene));
    return_virtual_lists(runtime, hosts);
    changed
}

/// Invoked after layout. Measured row heights feed the prefix index; if that
/// changes an anchor or spacer, the caller performs one bounded follow-up pass.
pub fn measure_virtual_lists(
    runtime: &Runtime,
    scene: &mut Scene,
    layout: &mut LayoutEngine,
) -> bool {
    let mut hosts = take_virtual_lists(runtime);
    let mut changed = false;
    for host in &mut hosts {
        changed |= host.measure(scene, layout);
    }
    hosts.retain(|host| host.alive(scene));
    return_virtual_lists(runtime, hosts);
    changed
}

pub(crate) trait MountedVirtualList {
    fn alive(&self, scene: &Scene) -> bool;
    // Grouping these into a parameter struct would only move the list around.
    #[allow(clippy::too_many_arguments)]
    fn reconcile(
        &mut self,
        runtime: &Runtime,
        context: &crate::widgets::Context,
        scene: &mut Scene,
        layout: &mut LayoutEngine,
        text: &mut TextShaper,
        atlas: &mut GlyphAtlas,
        scale: f32,
    ) -> bool;
    fn measure(&mut self, scene: &mut Scene, layout: &mut LayoutEngine) -> bool;
    /// The controller this mount shows, as an address that tells it apart.
    fn controller(&self) -> *const ();
    /// When `focused` lies in a mounted row, keeps it on the controller for the
    /// list's next mount and returns true.
    fn keep_row_focus(&self, runtime: &Runtime, scene: &Scene, focused: WidgetId) -> bool;
}

struct MountedList<K> {
    controller: VirtualListController<K>,
    row: RowFactory<K>,
    scroll: WidgetId,
    content: WidgetId,
    before: WidgetId,
    after: WidgetId,
    mounted: HashMap<K, WidgetId>,
    scratch: Scratch<K>,
    /// The free room above the first row of an end-aligned list, as last applied.
    lead: f32,
}

/// Buffers a window shift reuses, so scrolling through a long list stops
/// allocating once they have grown to the window size (SOUL §1).
struct Scratch<K> {
    /// Keys of window rows that are not mounted yet.
    missing: Vec<K>,
    /// Roots of mounted rows that left the window or were refreshed.
    stale: Vec<WidgetId>,
    /// The window's row roots in order, between the two spacers.
    order: Vec<WidgetId>,
    /// Swapped with the controller's pending refresh set and cleared again.
    refresh: HashSet<K>,
}

impl<K> Default for Scratch<K> {
    fn default() -> Self {
        Self {
            missing: Vec::new(),
            stale: Vec::new(),
            order: Vec::new(),
            refresh: HashSet::new(),
        }
    }
}

impl<K> MountedVirtualList for MountedList<K>
where
    K: Clone + Eq + Hash + 'static,
{
    fn alive(&self, scene: &Scene) -> bool {
        scene.node(self.scroll).is_some() && scene.node(self.content).is_some()
    }

    fn reconcile(
        &mut self,
        runtime: &Runtime,
        context: &crate::widgets::Context,
        scene: &mut Scene,
        layout: &mut LayoutEngine,
        text: &mut TextShaper,
        atlas: &mut GlyphAtlas,
        scale: f32,
    ) -> bool {
        if !self.alive(scene) {
            return false;
        }
        let mut scratch = std::mem::take(&mut self.scratch);
        let focused = schnellui::a11y::focused(scene);
        let mut refocus: Option<(K, WidgetId, WidgetId)> = None;
        let (range, pin_end, sync_offset) = {
            let mut state = self.controller.inner.borrow_mut();
            // The scene owns the final clamped position. A row can measure far
            // beyond its estimate, so use that live value before choosing the
            // next pixel window instead of trusting a stale controller offset.
            // A pending controller sync is deliberate, for example an anchor
            // restoration after an insertion, and must win over the old scene.
            if state.scroll_sync.is_none() && !(state.follow_end && state.at_end) {
                if let Some(metrics) = scroll_metrics(scene, self.scroll) {
                    state.note_live_scroll(metrics.offset, metrics.max_offset);
                }
            }
            let range = state.window();
            let same_window = state.mounted_range == Some(range);
            if !state.dirty && same_window && state.refresh.is_empty() {
                self.scratch = scratch;
                return false;
            }
            state.dirty = false;
            state.mounted_range = Some(range);
            let pin_end = state.follow_end && state.at_end;
            let sync_offset = state.take_scroll_sync();

            // Fast path: the mounted window and refresh set are unchanged (for
            // example, appending offscreen rows to the end of a long list).
            // Update only the trailing spacer in place if the viewport stays
            // strictly overflowing, avoiding a full Taffy relayout.
            // A list built again on a controller that outlived its last mount has
            // the same window but none of its rows yet, so it takes the full path.
            if same_window
                && state.refresh.is_empty()
                && !pin_end
                && sync_offset.is_none()
                && self.mounted.len() == range.1 - range.0
            {
                let new_lead = state.lead();
                let before = (state.heights.prefix(range.0) + new_lead).max(0.0);
                let after = (state.heights.total() - state.heights.prefix(range.1)).max(0.0);
                drop(state);
                let before_unchanged = new_lead == self.lead
                    && layout.container_style(self.before).and_then(|s| s.height) == Some(before);
                if before_unchanged
                    && layout.try_resize_tail_spacer_in_place(
                        scene,
                        self.scroll,
                        self.content,
                        self.after,
                        after,
                    )
                {
                    crate::widgets::emit_scrollbar_paint(runtime, scene, self.scroll);
                    self.scratch = scratch;
                    return false;
                }
                self.lead = new_lead;
                set_spacer_height(layout, self.before, before);
                set_spacer_height(layout, self.after, after);
                layout.sync_dirty_nodes(scene, &[self.content, self.before, self.after]);
                let mut dirty = DirtyFlags::LAYOUT;
                dirty.insert(DirtyFlags::PAINT);
                dirty.insert(DirtyFlags::A11Y);
                scene.mark_dirty(self.content, dirty);
                self.scratch = scratch;
                return true;
            }

            std::mem::swap(&mut state.refresh, &mut scratch.refresh);
            // Mounted rows outside the window (or pending a refresh) go; the
            // retained ones keep their ids. Positions answer membership
            // without cloning keys or building a set.
            scratch.stale.clear();
            let refresh = &scratch.refresh;
            let stale = &mut scratch.stale;
            let refocus = &mut refocus;
            self.mounted.retain(|key, root| {
                let inside = state
                    .positions
                    .get(key)
                    .is_some_and(|&index| index >= range.0 && index < range.1);
                let keep = inside && !refresh.contains(key);
                if !keep {
                    stale.push(*root);
                    // A row rebuilt in place that holds focus hands it to its new self.
                    if inside {
                        if let Some(id) =
                            focused.filter(|id| crate::widgets::is_in_subtree(scene, *id, *root))
                        {
                            *refocus = Some((key.clone(), *root, id));
                        }
                    }
                }
                keep
            });
            scratch.refresh.clear();
            scratch.missing.clear();
            for key in &state.keys[range.0..range.1] {
                if !self.mounted.contains_key(key) {
                    scratch.missing.push(key.clone());
                }
            }
            (range, pin_end, sync_offset)
        };

        // The focused control's role and name, and how many before it in its row share
        // both, to find it again in the rebuilt row. A list mounted again by a rebuild
        // of the whole tree finds it on the controller.
        // Focus that rebuild carried is continuity: it goes back without
        // scrolling, as a remount restores focus.
        let (likeness, kept) = match refocus
            .as_ref()
            .and_then(|(key, root, id)| row_focus(runtime, scene, key, *root, *id))
        {
            Some(likeness) => (Some(likeness), false),
            None => (self.controller.inner.borrow_mut().refocus.take(), true),
        };
        for &root in &scratch.stale {
            let nodes = scene.subtree_nodes(root);
            purge_nodes(runtime, scene, &nodes);
            layout.remove_nodes(&nodes);
            let _ = scene.remove_subtree_nodes(root, nodes);
        }

        for key in scratch.missing.drain(..) {
            let view = (self.row)(&key);
            let id = view.build(
                &mut BuildCtx {
                    context: context.clone(),
                    runtime: runtime.clone(),
                    scene,
                    layout,
                    text,
                    atlas,
                    scale,
                },
                Some(self.content),
            );
            if let Some((_, role, name, nth, at, before, ring)) = likeness
                .as_ref()
                .filter(|(focus_key, ..)| *focus_key == key)
            {
                // The same control, else the one at its place in the row. A row that lost
                // controls gives focus to the one before the gone one (a revealed spoiler's
                // link hands it to the name before it), or its last when the controls after
                // it went too (a closed bar hands it to its toggle).
                let heir = alike_nodes(scene, id, *role, name)
                    .get(*nth)
                    .copied()
                    .or_else(|| {
                        let all = focusable_nodes(scene, id);
                        let place = if all.len() < *before {
                            at.saturating_sub(1)
                        } else {
                            *at
                        };
                        all.get(place.min(all.len().saturating_sub(1))).copied()
                    });
                if let Some(heir) = heir {
                    runtime.with(|rt| {
                        let mut rt = rt.borrow_mut();
                        rt.row_refocus = Some((heir, *ring));
                        rt.row_refocus_kept = kept;
                    });
                }
            }
            self.mounted.insert(key, id);
        }

        // The spacer nodes stay permanently mounted. Reordering retained row roots
        // between them preserves WidgetIds for the overlapping window; the scene
        // rewrites the child list once and only if the order changed.
        scratch.order.clear();
        scratch.order.push(self.before);
        {
            // A row factory may have edited the controller while building;
            // clamp to what exists. The edit marked it dirty, so the next
            // frame reconciles the new window.
            let state = self.controller.inner.borrow();
            let end = range.1.min(state.keys.len());
            let start = range.0.min(end);
            scratch.order.extend(
                state.keys[start..end]
                    .iter()
                    .filter_map(|key| self.mounted.get(key).copied()),
            );
        }
        scratch.order.push(self.after);
        scene.set_child_order(self.content, &scratch.order);
        self.scratch = scratch;
        let (before, after) = {
            let state = self.controller.inner.borrow();
            self.lead = state.lead();
            (
                state.heights.prefix(range.0) + self.lead,
                state.heights.total() - state.heights.prefix(range.1),
            )
        };
        set_spacer_height(layout, self.before, before);
        set_spacer_height(layout, self.after, after);
        layout.sync_dirty_nodes(scene, &[self.content, self.before, self.after]);
        let mut dirty = DirtyFlags::LAYOUT;
        dirty.insert(DirtyFlags::PAINT);
        dirty.insert(DirtyFlags::A11Y);
        scene.mark_dirty(self.content, dirty);
        if pin_end {
            scene.set_scroll_offset(
                self.scroll,
                Point {
                    x: 0.0,
                    y: f32::MAX,
                },
            );
        } else if let Some(offset) = sync_offset {
            place_scroll(scene, self.scroll, offset);
        }
        true
    }

    fn controller(&self) -> *const () {
        Rc::as_ptr(&self.controller.inner).cast()
    }

    fn keep_row_focus(&self, runtime: &Runtime, scene: &Scene, focused: WidgetId) -> bool {
        let Some((key, root)) = self
            .mounted
            .iter()
            .find(|(_, root)| crate::widgets::is_in_subtree(scene, focused, **root))
        else {
            return false;
        };
        let Some(focus) = row_focus(runtime, scene, key, *root, focused) else {
            return false;
        };
        self.controller.inner.borrow_mut().refocus = Some(focus);
        true
    }

    fn measure(&mut self, scene: &mut Scene, layout: &mut LayoutEngine) -> bool {
        if !self.alive(scene) {
            return false;
        }
        let viewport = scene
            .layout(self.scroll)
            .map_or(0.0, |rect| rect.rect.height);
        let width = scene
            .layout(self.content)
            .map_or(0.0, |rect| rect.rect.width);
        let mut state = self.controller.inner.borrow_mut();
        // Layout has just clamped the viewport, which is more reliable than
        // the controller's estimate while variable-height rows settle.
        let mut changed = false;
        if state.scroll_sync.is_none() && !(state.follow_end && state.at_end) {
            if let Some(metrics) = scroll_metrics(scene, self.scroll) {
                changed |= state.note_live_scroll(metrics.offset, metrics.max_offset);
            }
        }
        changed |= state.set_viewport(viewport);
        changed |= state.invalidate_width(width);
        // In list order: each height change re-anchors the offset on the row it
        // left at the top, so the order the rows are measured in shows in where
        // the viewport ends up. A hash map's own order would differ from one
        // mount to the next.
        let (first, last) = state.mounted_range.unwrap_or((0, 0));
        for index in first..last.min(state.keys.len()) {
            let Some(id) = state.keys.get(index).and_then(|key| self.mounted.get(key)) else {
                continue;
            };
            if let Some(box_) = scene.layout(*id) {
                changed |= state.set_height_at(index, box_.rect.height);
            }
        }
        // The free room above the rows of an end-aligned list follows the viewport and
        // the rows' heights.
        let lead = state.lead();
        if !changed && lead == self.lead {
            return false;
        }
        self.lead = lead;
        let range = state.mounted_range.unwrap_or((0, 0));
        let before = state.heights.prefix(range.0) + lead;
        let after = state.heights.total() - state.heights.prefix(range.1);
        let pin_end = state.follow_end && state.at_end;
        let sync_offset = state.take_scroll_sync();
        drop(state);
        set_spacer_height(layout, self.before, before);
        set_spacer_height(layout, self.after, after);
        layout.sync_dirty_nodes(scene, &[self.content, self.before, self.after]);
        let mut dirty = DirtyFlags::LAYOUT;
        dirty.insert(DirtyFlags::PAINT);
        scene.mark_dirty(self.content, dirty);
        if pin_end {
            scene.set_scroll_offset(
                self.scroll,
                Point {
                    x: 0.0,
                    y: f32::MAX,
                },
            );
        } else if let Some(offset) = sync_offset {
            place_scroll(scene, self.scroll, offset);
        }
        true
    }
}

/// Moves the viewport to `offset` for the list's own reasons (an anchor kept
/// across an insertion) and tells assistive technology where it went.
fn place_scroll(scene: &mut Scene, scroll: WidgetId, offset: f32) {
    scene.set_scroll_offset(scroll, Point { x: 0.0, y: offset });
    scene.set_a11y_value_i64(scroll, offset.round() as i64);
}

fn set_spacer_height(layout: &mut LayoutEngine, id: WidgetId, height: f32) {
    let mut style = layout
        .container_style(id)
        .unwrap_or_else(|| ContainerStyle::new(Container::Column));
    let height = height.max(0.0);
    if style.height != Some(height) {
        style.height = Some(height);
        layout.set_container(id, style);
    }
}

fn register_virtual_list(runtime: &Runtime, host: Box<dyn MountedVirtualList>) {
    runtime.with(|rt| rt.borrow_mut().virtual_lists.push(host));
}

/// What finds the focused `id` again in a rebuilt row `root` of `key`.
fn row_focus<K: Clone>(
    runtime: &Runtime,
    scene: &Scene,
    key: &K,
    root: WidgetId,
    id: WidgetId,
) -> Option<RowFocus<K>> {
    let a11y = scene.a11y(id)?;
    let (role, name) = (a11y.role, a11y.name.clone()?);
    let nth = alike_nodes(scene, root, role, &name)
        .iter()
        .take_while(|n| **n != id)
        .count();
    let old = focusable_nodes(scene, root);
    let at = old.iter().take_while(|n| **n != id).count();
    let ring = crate::widgets::focus_ring_visible(runtime, id);
    Some((key.clone(), role, name, nth, at, old.len(), ring))
}

/// Hands focus on a virtual row of `previous` to `next`, a rebuild of the whole
/// tree that mounts the same list again but has not built its rows yet: the new
/// mount focuses the same control once it builds that row. Returns whether a list
/// took it.
pub(crate) fn hand_off_row_focus(
    previous: &Runtime,
    scene: &Scene,
    next: &Runtime,
    focused: WidgetId,
) -> bool {
    let remounted = |controller: *const ()| {
        next.with(|rt| {
            rt.borrow()
                .virtual_lists
                .iter()
                .any(|list| list.controller() == controller)
        })
    };
    previous.with(|rt| {
        rt.borrow().virtual_lists.iter().any(|list| {
            remounted(list.controller()) && list.keep_row_focus(previous, scene, focused)
        })
    })
}

/// The focusable nodes of the branch at `root`, in the branch's order.
fn focusable_nodes(scene: &Scene, root: WidgetId) -> Vec<WidgetId> {
    scene
        .subtree_nodes(root)
        .into_iter()
        .filter(|id| {
            scene.a11y(*id).is_some_and(|a| {
                schnellui::a11y::ActionFlags(a.actions)
                    .contains(schnellui::a11y::ActionFlags::FOCUS)
            })
        })
        .collect()
}

/// The focusable nodes of the branch at `root` with `role` and `name`, in the branch's order.
fn alike_nodes(scene: &Scene, root: WidgetId, role: u16, name: &str) -> Vec<WidgetId> {
    scene
        .subtree_nodes(root)
        .into_iter()
        .filter(|id| {
            scene.a11y(*id).is_some_and(|a| {
                a.role == role
                    && a.name.as_deref() == Some(name)
                    && schnellui::a11y::ActionFlags(a.actions)
                        .contains(schnellui::a11y::ActionFlags::FOCUS)
            })
        })
        .collect()
}

/// The control a refreshed row rebuilt for the one that had focus, with whether that one
/// wore the ring, once: the app hands focus to it after the reconcile pass.
pub fn take_row_refocus(runtime: &Runtime) -> Option<(WidgetId, bool)> {
    runtime.with(|rt| rt.borrow_mut().row_refocus.take())
}

/// Whether the refocus [`take_row_refocus`] handed out gives back focus a rebuild of
/// the whole tree carried, rather than following a row rebuilt in place. Once.
pub(crate) fn take_row_refocus_kept(runtime: &Runtime) -> bool {
    runtime.with(|rt| std::mem::take(&mut rt.borrow_mut().row_refocus_kept))
}

fn take_virtual_lists(runtime: &Runtime) -> Vec<Box<dyn MountedVirtualList>> {
    runtime.with(|rt| std::mem::take(&mut rt.borrow_mut().virtual_lists))
}

fn return_virtual_lists(runtime: &Runtime, hosts: Vec<Box<dyn MountedVirtualList>>) {
    runtime.with(|rt| {
        let mut runtime = rt.borrow_mut();
        // A row factory can mount another list while its parent list is detached
        // for reconciliation. Preserve those new registrations on return.
        let mut nested = std::mem::take(&mut runtime.virtual_lists);
        let mut hosts = hosts;
        hosts.append(&mut nested);
        runtime.virtual_lists = hosts;
    });
}

struct Controller<K> {
    keys: Vec<K>,
    positions: HashMap<K, usize>,
    heights: HeightIndex,
    estimate: f32,
    overscan: f32,
    offset: f32,
    viewport: f32,
    width: f32,
    follow_end: bool,
    /// Rows shorter than the viewport sit at its end.
    align_end: bool,
    at_end: bool,
    dirty: bool,
    refresh: HashSet<K>,
    mounted_range: Option<(usize, usize)>,
    anchor: Option<(K, f32)>,
    scroll_sync: Option<f32>,
    /// Focus a rebuild of the whole tree took off a row of this list's last mount,
    /// for the next mount to give back once it builds that row again.
    refocus: Option<RowFocus<K>>,
}

/// A focused control in a row, told apart from its siblings: the row's key, the
/// control's role and name, how many controls before it in the row share both,
/// its place among the row's focusable controls and how many there were, and
/// whether it wore the ring.
type RowFocus<K> = (K, u16, String, usize, usize, usize, bool);

impl<K> Controller<K>
where
    K: Clone + Eq + Hash,
{
    fn new(keys: Vec<K>, estimate: f32) -> Self {
        let positions = positions(&keys);
        Self {
            heights: HeightIndex::new(keys.len(), estimate),
            keys,
            positions,
            estimate,
            overscan: DEFAULT_OVERSCAN,
            offset: 0.0,
            viewport: 0.0,
            width: 0.0,
            follow_end: false,
            align_end: false,
            at_end: true,
            dirty: true,
            refresh: HashSet::new(),
            mounted_range: None,
            anchor: None,
            scroll_sync: None,
            refocus: None,
        }
    }

    fn replace(&mut self, keys: Vec<K>) {
        self.capture_anchor();
        let old = std::mem::replace(&mut self.keys, keys);
        let old_positions = std::mem::take(&mut self.positions);
        let old_heights = std::mem::replace(&mut self.heights, HeightIndex::new(0, self.estimate));
        self.positions = positions(&self.keys);
        let mut heights = Vec::with_capacity(self.keys.len());
        for key in &self.keys {
            heights.push(
                old_positions
                    .get(key)
                    .map(|index| old_heights.value(*index))
                    .unwrap_or(self.estimate),
            );
        }
        self.heights = HeightIndex::from_values(heights);
        drop(old);
        self.refresh.clear();
        self.mounted_range = None;
        self.restore_anchor();
        self.dirty = true;
    }

    fn insert(&mut self, index: usize, key: K) {
        // A repeated key would leave two rows behind one position entry.
        self.remove(&key);
        let index = index.min(self.keys.len());
        if index == self.keys.len() {
            // Streaming append: one hash insert and one Fenwick node, so the
            // cost is logarithmic instead of a rebuild of both indexes.
            // Appending at the end never shifts any earlier row's offset, so a
            // non-end-following anchor stays put and the mounted range stays
            // valid until `window()` checks whether the new row entered it.
            let follow = self.follow_end && self.at_end;
            self.positions.insert(key.clone(), index);
            self.keys.push(key);
            self.heights.push(self.estimate);
            if follow {
                self.offset = (self.heights.total() - self.viewport).max(0.0);
                self.scroll_sync = Some(self.offset);
                self.mounted_range = None;
            }
        } else {
            self.capture_anchor();
            self.positions.insert(key.clone(), index);
            self.keys.insert(index, key);
            self.reindex_from(index + 1);
            self.heights.insert(index, self.estimate);
            self.mounted_range = None;
            self.restore_anchor();
        }
        self.dirty = true;
    }

    fn remove(&mut self, key: &K) -> bool {
        let Some(index) = self.positions.remove(key) else {
            return false;
        };
        self.capture_anchor();
        self.keys.remove(index);
        self.reindex_from(index);
        self.heights.remove(index);
        self.refresh.remove(key);
        self.mounted_range = None;
        self.restore_anchor();
        self.dirty = true;
        true
    }

    /// Rewrites the stored position of every key from `start` on, after a
    /// mid-sequence insert or remove shifted them. Keys before `start` keep
    /// theirs, so edits near the end are cheap.
    fn reindex_from(&mut self, start: usize) {
        for (offset, key) in self.keys[start..].iter().enumerate() {
            if let Some(position) = self.positions.get_mut(key) {
                *position = start + offset;
            }
        }
    }

    fn refresh(&mut self, key: &K) {
        if self.positions.contains_key(key) {
            self.refresh.insert(key.clone());
            self.dirty = true;
        }
    }

    fn refresh_all(&mut self) {
        self.refresh.extend(self.keys.iter().cloned());
        self.dirty = true;
    }

    fn note_scroll(&mut self, offset: f32) {
        let offset = offset.max(0.0);
        let max = (self.heights.total() - self.viewport).max(0.0);
        self.at_end = max - offset <= 1.0;
        if (self.offset - offset).abs() > f32::EPSILON {
            self.offset = offset;
            self.scroll_sync = None;
            self.dirty = true;
        }
    }

    fn scroll_to_key(&mut self, key: &K) -> bool {
        let Some(&index) = self.positions.get(key) else {
            return false;
        };
        let top = self.heights.prefix(index);
        // Before the first layout the viewport is unknown, and the scene clamps
        // the offset once it is.
        let max = if self.viewport > 0.0 {
            (self.heights.total() - self.viewport).max(0.0)
        } else {
            top
        };
        self.offset = top.min(max);
        // A list that follows its end stops following unless the row is there.
        self.at_end = self.viewport > 0.0 && max - self.offset <= 1.0;
        self.anchor = None;
        self.scroll_sync = Some(self.offset);
        self.dirty = true;
        true
    }

    /// Reconciles the controller with the position that layout actually kept.
    /// Unlike [`note_scroll`], `at_end` comes from the scene's measured extent,
    /// which may temporarily differ from this controller's estimates.
    fn note_live_scroll(&mut self, offset: f32, max_offset: f32) -> bool {
        let offset = offset.max(0.0);
        let at_end = max_offset - offset <= 1.0;
        let changed = (self.offset - offset).abs() > f32::EPSILON || self.at_end != at_end;
        self.offset = offset;
        self.at_end = at_end;
        self.dirty |= changed;
        changed
    }

    /// The free room above the first row: what the viewport has left over when the list
    /// is end-aligned and its rows are shorter than the viewport.
    fn lead(&self) -> f32 {
        if self.align_end {
            (self.viewport - self.heights.total()).max(0.0)
        } else {
            0.0
        }
    }

    fn set_viewport(&mut self, viewport: f32) -> bool {
        let viewport = viewport.max(0.0);
        if (self.viewport - viewport).abs() <= f32::EPSILON {
            return false;
        }
        self.viewport = viewport;
        if self.follow_end && self.at_end {
            self.offset = (self.heights.total() - viewport).max(0.0);
            self.scroll_sync = Some(self.offset);
        }
        self.dirty = true;
        true
    }

    fn invalidate_width(&mut self, width: f32) -> bool {
        let width = width.max(0.0);
        if (self.width - width).abs() <= 0.5 {
            return false;
        }
        self.capture_anchor();
        self.width = width;
        // Measured heights stay as estimates: a re-wrapped row is usually
        // close to its old height, and the mounted rows re-measure in this
        // same pass. Offscreen rows are corrected when they next mount.
        self.restore_anchor();
        self.dirty = true;
        true
    }

    #[cfg(test)]
    fn set_height(&mut self, key: &K, height: f32) -> bool {
        match self.positions.get(key) {
            Some(&index) => self.set_height_at(index, height),
            None => false,
        }
    }

    fn set_height_at(&mut self, index: usize, height: f32) -> bool {
        let height = sane_height(height);
        self.capture_anchor();
        if self.heights.set(index, height) {
            self.restore_anchor();
            self.dirty = true;
            true
        } else {
            false
        }
    }

    fn window(&self) -> (usize, usize) {
        if self.keys.is_empty() {
            return (0, 0);
        }
        if self.viewport <= 0.0 {
            return (0, 1);
        }
        let start = self
            .heights
            .lower_bound((self.offset - self.overscan).max(0.0));
        let end = self
            .heights
            .lower_bound(self.offset + self.viewport + self.overscan)
            .saturating_add(1)
            .min(self.keys.len());
        (
            start.min(self.keys.len()),
            end.max(start + 1).min(self.keys.len()),
        )
    }

    fn capture_anchor(&mut self) {
        if (self.follow_end && self.at_end) || self.keys.is_empty() {
            return;
        }
        let index = self
            .heights
            .lower_bound(self.offset)
            .min(self.keys.len() - 1);
        self.anchor = Some((
            self.keys[index].clone(),
            (self.offset - self.heights.prefix(index)).max(0.0),
        ));
    }

    fn restore_anchor(&mut self) {
        if self.follow_end && self.at_end {
            self.offset = (self.heights.total() - self.viewport).max(0.0);
            self.scroll_sync = Some(self.offset);
            return;
        }
        let Some((key, intra)) = self.anchor.take() else {
            return;
        };
        if let Some(&index) = self.positions.get(&key) {
            self.offset = self.heights.prefix(index) + intra;
            self.scroll_sync = Some(self.offset);
        }
    }

    fn take_scroll_sync(&mut self) -> Option<f32> {
        self.scroll_sync.take()
    }
}

/// Fenwick-backed prefix index. Point updates, searches and appends are
/// logarithmic; a mid-sequence insert or remove rebuilds the tree in linear time.
struct HeightIndex {
    values: Vec<f32>,
    tree: Vec<f32>,
}

impl HeightIndex {
    fn new(len: usize, estimate: f32) -> Self {
        Self::from_values(vec![estimate; len])
    }
    fn from_values(values: Vec<f32>) -> Self {
        let mut index = Self {
            tree: Vec::new(),
            values,
        };
        index.rebuild();
        index
    }
    fn total(&self) -> f32 {
        self.prefix(self.values.len())
    }
    fn value(&self, index: usize) -> f32 {
        self.values[index]
    }
    fn prefix(&self, mut end: usize) -> f32 {
        let mut sum = 0.0;
        while end > 0 {
            sum += self.tree[end];
            end &= end - 1;
        }
        sum
    }
    fn set(&mut self, index: usize, value: f32) -> bool {
        if (self.values[index] - value).abs() <= 0.25 {
            return false;
        }
        let delta = value - self.values[index];
        self.values[index] = value;
        self.add(index, delta);
        true
    }
    /// Appends one row. Its Fenwick node covers the `lowbit` rows ending at it,
    /// which is the new value plus the already-indexed rows it spans.
    fn push(&mut self, value: f32) {
        self.values.push(value);
        let node = self.values.len();
        let span_start = node - (node & node.wrapping_neg());
        let covered = self.prefix(node - 1) - self.prefix(span_start);
        self.tree.push(value + covered);
    }
    fn insert(&mut self, index: usize, value: f32) {
        self.values.insert(index, value);
        self.rebuild();
    }
    fn remove(&mut self, index: usize) {
        self.values.remove(index);
        self.rebuild();
    }
    /// Linear-time Fenwick construction: each node pushes its sum to its parent.
    fn rebuild(&mut self) {
        self.tree.clear();
        self.tree.push(0.0);
        self.tree.extend_from_slice(&self.values);
        for i in 1..self.tree.len() {
            let parent = i + (i & i.wrapping_neg());
            if parent < self.tree.len() {
                let sum = self.tree[i];
                self.tree[parent] += sum;
            }
        }
    }
    fn add(&mut self, index: usize, delta: f32) {
        let mut i = index + 1;
        while i < self.tree.len() {
            self.tree[i] += delta;
            i += i & i.wrapping_neg();
        }
    }
    /// First row whose trailing edge exceeds `offset`.
    fn lower_bound(&self, offset: f32) -> usize {
        if offset <= 0.0 {
            return 0;
        }
        let mut bit = 1usize;
        while bit < self.tree.len() {
            bit <<= 1;
        }
        let mut index = 0usize;
        let mut sum = 0.0;
        while bit != 0 {
            let next = index + bit;
            if next < self.tree.len() && sum + self.tree[next] <= offset {
                index = next;
                sum += self.tree[next];
            }
            bit >>= 1;
        }
        index.min(self.values.len())
    }
}

fn sane_height(height: f32) -> f32 {
    if height.is_finite() {
        height.max(1.0)
    } else {
        1.0
    }
}
fn positions<K: Clone + Eq + Hash>(keys: &[K]) -> HashMap<K, usize> {
    keys.iter()
        .cloned()
        .enumerate()
        .map(|(i, key)| (key, i))
        .collect()
}
/// `keys` with every repeat of a key after its first dropped.
fn unique_keys<K: Clone + Eq + Hash>(keys: impl IntoIterator<Item = K>) -> Vec<K> {
    let mut keys: Vec<K> = keys.into_iter().collect();
    let mut seen = HashSet::with_capacity(keys.len());
    if !keys.iter().all(|key| seen.insert(key)) {
        let mut seen = HashSet::with_capacity(keys.len());
        keys.retain(|key| seen.insert(key.clone()));
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::{Controller, HeightIndex};

    #[test]
    fn prefix_index_finds_mixed_height_and_giant_rows_without_scanning() {
        let mut index = HeightIndex::from_values(vec![12.0, 1_200.0, 18.0, 24.0]);
        assert_eq!(index.total(), 1_254.0);
        assert_eq!(index.lower_bound(0.0), 0);
        assert_eq!(index.lower_bound(11.0), 0);
        assert_eq!(index.lower_bound(12.0), 1);
        assert_eq!(index.lower_bound(500.0), 1, "a giant card remains one row");
        assert_eq!(index.lower_bound(1_212.0), 2);
        assert!(index.set(1, 40.0));
        assert_eq!(index.total(), 94.0);
        assert_eq!(index.lower_bound(51.0), 1);
        assert_eq!(index.lower_bound(52.0), 2);
    }

    #[test]
    fn controller_preserves_measured_heights_across_keyed_reorder() {
        let mut controller = Controller::new(vec!["a", "b", "c"], 20.0);
        assert!(controller.set_height(&"b", 91.0));
        controller.replace(vec!["c", "b", "d"]);
        assert_eq!(controller.heights.value(0), 20.0);
        assert_eq!(controller.heights.value(1), 91.0);
        assert_eq!(controller.heights.value(2), 20.0);
    }

    #[test]
    fn pixel_overscan_bounds_mounts_even_for_a_long_sequence() {
        let keys: Vec<_> = (0..10_000).collect();
        let mut controller = Controller::new(keys, 20.0);
        controller.set_viewport(100.0);
        controller.overscan = 40.0;
        controller.note_scroll(4_000.0);
        let range = controller.window();
        assert_eq!(range, (198, 208));
        assert!(range.1 - range.0 < 16);
    }

    #[test]
    fn keyed_reader_anchor_survives_insertions_above_it() {
        let mut controller = Controller::new(vec!["a", "b", "c", "d"], 10.0);
        controller.set_viewport(10.0);
        controller.note_scroll(25.0); // key c, five pixels into the row.
        controller.insert(0, "before");
        assert_eq!(controller.offset, 35.0);
        assert_eq!(controller.take_scroll_sync(), Some(35.0));
    }

    #[test]
    fn scroll_to_key_puts_the_row_at_the_top_or_stops_at_the_end() {
        let keys: Vec<_> = (0..100).collect();
        let mut controller = Controller::new(keys, 20.0);
        controller.set_viewport(100.0);
        assert!(controller.set_height(&3, 50.0));
        controller.take_scroll_sync();

        // Row 40 starts after 39 rows of 20 and one of 50.
        assert!(controller.scroll_to_key(&40));
        assert_eq!(controller.offset, 830.0);
        assert_eq!(controller.take_scroll_sync(), Some(830.0));
        let (start, end) = controller.window();
        assert!(start <= 40 && 40 < end, "the row is in the mounted window");
        assert!(!controller.at_end);

        // The last row cannot reach the top: the list stops at its end.
        assert!(controller.scroll_to_key(&99));
        assert_eq!(controller.offset, controller.heights.total() - 100.0);
        assert!(controller.at_end);

        // An unknown key scrolls nothing.
        controller.take_scroll_sync();
        assert!(!controller.scroll_to_key(&1_000));
        assert_eq!(controller.take_scroll_sync(), None);

        let handle = super::VirtualListController::new(0..10, 20.0);
        assert!(handle.scroll_to_key(&5));
        assert!(!handle.scroll_to_key(&50));
    }

    #[test]
    fn fenwick_append_matches_a_rebuild() {
        let mut grown = HeightIndex::new(0, 1.0);
        let mut values = Vec::new();
        for i in 0..300 {
            let value = 10.0 + (i % 7) as f32 * 3.0;
            grown.push(value);
            values.push(value);
            let rebuilt = HeightIndex::from_values(values.clone());
            assert_eq!(grown.tree, rebuilt.tree, "tree after {} rows", i + 1);
        }
        assert_eq!(
            grown.lower_bound(1_000.0),
            HeightIndex::from_values(values).lower_bound(1_000.0)
        );
    }

    #[test]
    fn append_and_mid_edits_keep_positions_and_heights_consistent() {
        let mut controller = Controller::new((0..50).collect::<Vec<_>>(), 20.0);
        assert!(controller.set_height(&10, 55.0));
        controller.insert(50, 50); // append
        controller.insert(5, 100); // middle
        assert!(controller.remove(&20));
        assert!(!controller.remove(&20));
        assert_eq!(controller.keys.len(), controller.heights.values.len());
        for (index, key) in controller.keys.iter().enumerate() {
            assert_eq!(controller.positions[key], index, "position of {key}");
        }
        assert_eq!(controller.positions.len(), controller.keys.len());
        assert_eq!(controller.heights.value(controller.positions[&10]), 55.0);
        assert_eq!(controller.heights.value(controller.positions[&50]), 20.0);
        let total: f32 = controller.heights.values.iter().sum();
        assert_eq!(controller.heights.total(), total);
    }

    #[test]
    fn width_change_keeps_measured_heights_as_estimates() {
        let mut controller = Controller::new(vec!["a", "b", "c"], 20.0);
        assert!(controller.set_height(&"b", 91.0));
        assert!(controller.invalidate_width(240.0));
        assert_eq!(controller.heights.value(1), 91.0);
        assert_eq!(controller.heights.total(), 20.0 + 91.0 + 20.0);
    }
}
