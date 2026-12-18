use crate::layout::types::*;
use schnellui::scene::{LayoutBox, Point, Rect, Scene, Size, WidgetId, WidgetKind};
use slotmap::SecondaryMap;
use taffy::style_helpers::{length, percent};

/// Overflow below this many logical pixels is layout rounding, not content. It
/// matches the threshold that decides whether a viewport can scroll.
const SUB_PIXEL_OVERFLOW: f32 = 0.5;

/// Whether a scrollbar viewport currently reserves its gutter, and the size it
/// had when that was last decided.
#[derive(Clone, Copy, Default)]
struct Gutter {
    on: bool,
    size: [f32; 2],
}

/// Geometry of one node as last written to the scene's layout column.
#[derive(Clone, Copy, PartialEq)]
struct Placed {
    /// Absolute window-space origin.
    abs: [f32; 2],
    size: [f32; 2],
    /// Border plus padding on the left, top, right and bottom edges.
    inset: [f32; 4],
}

/// Intrinsic-size provider for a content leaf: either a fixed `Copy` size
/// (no heap closure) or a boxed closure for dynamic/stateful leaves.
enum Measure {
    Fixed(Size),
    Fn(MeasureFn),
}

pub struct LayoutEngine {
    taffy: taffy::TaffyTree<WidgetId>,
    /// The window box offered to the last whole-tree pass. Anchored popups
    /// stay inside it.
    viewport: Option<Rect>,
    map: SecondaryMap<WidgetId, taffy::NodeId>,
    styles: SecondaryMap<WidgetId, ContainerStyle>,
    /// Per-child flex factors (SOUL §8.1) — folded into the node's Taffy style
    /// after its container/leaf base, so only explicitly-set fields override.
    flexes: SecondaryMap<WidgetId, FlexChild>,
    measures: SecondaryMap<WidgetId, Measure>,
    /// Content leaves whose width should fill the parent's content box (SOUL §8.1) —
    /// set for *wrapping* text so Taffy hands the leaf a **definite** available width
    /// and it wraps to the line box instead of sizing to its unwrapped max-content.
    /// The leaf's height still comes from its width-aware measurement.
    fills: SecondaryMap<WidgetId, ()>,
    /// Responsive rules registered by node-transparent `show_when` wrappers.
    responsive: SecondaryMap<WidgetId, ResponsiveQuery>,
    /// Last resolved direct visibility for each responsive root. Absent means
    /// visible; descendants inherit hiddenness during downstream tree walks.
    responsive_visible: SecondaryMap<WidgetId, bool>,
    /// Content leaves whose measurement depends on the offered width (wrapped text,
    /// rich text, wrapping text areas). Only these are offered to the [`DynMeasure`]
    /// hook; every other leaf is measured by its registered fixed [`MeasureFn`].
    width_aware: SecondaryMap<WidgetId, ()>,
    /// The smallest and largest height each width-aware leaf answered a
    /// definite width with in the current layout pass (see [`Self::run_taffy`]).
    provisional: SecondaryMap<WidgetId, (f32, f32)>,
    /// Width-aware leaves a second pass answers at this width: the one they
    /// were finally laid out at in the first.
    pins: SecondaryMap<WidgetId, f32>,
    /// The geometry last written to the scene for each node (Taffy size, padding and
    /// border plus the absolute origin). `write_boxes` compares against it so a node
    /// whose placement did not move costs one comparison and nothing below it is
    /// revisited unless a dirty descendant lives there.
    placed: SecondaryMap<WidgetId, Placed>,
    /// Nodes whose Taffy cache this engine invalidated since the last `compute`.
    /// Taffy dirties their ancestors too, so the union of their ancestor chains is
    /// exactly the set of nodes Taffy may have relaid out without their own
    /// placement changing.
    touched: Vec<WidgetId>,
    /// Generation stamps marking the ancestor chains of `touched` for one
    /// `write_boxes` pass (a stamp equal to `path_gen` means "on a dirty path").
    path: SecondaryMap<WidgetId, u32>,
    path_gen: u32,
    /// Grow-only traversal stack, cleared-and-refilled per `compute` (SOUL §4.4) so
    /// writing the layout column allocates nothing in steady state.
    scratch: Vec<(WidgetId, Point)>,
    /// Retained scratch for `sync_node` (explicit stack, visit order) and for the
    /// child lists handed to Taffy, so syncing allocates nothing once warm.
    sync_stack: Vec<WidgetId>,
    sync_order: Vec<WidgetId>,
    kids: Vec<taffy::NodeId>,
    /// Grow-only query-resolution scratch. Responsive resize work may grow it once;
    /// subsequent relayouts clear-and-refill without allocating.
    responsive_scratch: Vec<(WidgetId, bool)>,
    /// Scroll viewports that draw a scrollbar, with the gutter state of each.
    gutters: SecondaryMap<WidgetId, Gutter>,
    /// The ids in `gutters`. Dead ids are dropped lazily, so a pass costs the
    /// number of scrollbar viewports and not the size of the document.
    gutter_ids: Vec<WidgetId>,
    /// Grow-only scratch for one gutter decision: each viewport under the pass
    /// root and whether it was already re-measured at full width.
    gutter_scratch: Vec<(WidgetId, bool)>,
}

impl Default for LayoutEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl LayoutEngine {
    /// A fresh engine with an empty Taffy tree.
    ///
    /// Rounding is **disabled** so measured sizes pass through geometry exactly —
    /// pixel snapping is the renderer/compositor's job, not layout's, and exact
    /// geometry keeps the screenshot goldens deterministic (SOUL §7.3).
    pub fn new() -> LayoutEngine {
        let mut taffy = taffy::TaffyTree::new();
        taffy.disable_rounding();
        LayoutEngine {
            taffy,
            map: SecondaryMap::new(),
            viewport: None,
            styles: SecondaryMap::new(),
            flexes: SecondaryMap::new(),
            measures: SecondaryMap::new(),
            fills: SecondaryMap::new(),
            responsive: SecondaryMap::new(),
            responsive_visible: SecondaryMap::new(),
            width_aware: SecondaryMap::new(),
            provisional: SecondaryMap::new(),
            pins: SecondaryMap::new(),
            placed: SecondaryMap::new(),
            touched: Vec::new(),
            path: SecondaryMap::new(),
            path_gen: 0,
            scratch: Vec::new(),
            sync_stack: Vec::new(),
            sync_order: Vec::new(),
            kids: Vec::new(),
            responsive_scratch: Vec::new(),
            gutters: SecondaryMap::new(),
            gutter_ids: Vec::new(),
            gutter_scratch: Vec::new(),
        }
    }

    /// Registers a responsive visibility rule against a node's own Taffy style.
    /// The wrapper is node-transparent: when the query matches this is the exact
    /// same tree; when it does not, Taffy's `display: none` removes the whole
    /// subtree from layout.
    pub fn set_responsive(&mut self, id: WidgetId, query: ResponsiveQuery) {
        self.responsive.insert(id, query);
        self.responsive_visible.insert(id, true);
        self.invalidate(id);
    }

    /// Shows or hides a retained subtree without reconstructing it.
    ///
    /// Hidden roots use Taffy's `display: none` and the scene's matching
    /// visibility bit, so layout, paint, hit-testing, and accessibility all agree.
    /// Interactive widgets use this for local structural-looking changes whose
    /// complete set of children is already known at mount time.
    pub fn set_visible(&mut self, scene: &mut Scene, id: WidgetId, visible: bool) -> bool {
        self.apply_responsive_visibility(scene, id, visible)
    }

    /// Marks a content leaf as **width-filling** (SOUL §8.1): its Taffy width becomes
    /// `100%` of the parent content box, so the measure pass is handed a definite
    /// available width and a *wrapping* text leaf wraps to the line box (its height
    /// still comes from the width-aware [`DynMeasure`]). Idempotent; invalidates the
    /// node's cache so the next [`Self::compute`] picks up the new style.
    pub fn set_fill_width(&mut self, id: WidgetId) {
        self.fills.insert(id, ());
        self.invalidate(id);
    }

    /// Marks a content leaf as **width-aware**: its intrinsic size depends on the
    /// width it is offered (wrapped text, rich text, a wrapping text area), so
    /// [`Self::compute_with`] consults the [`DynMeasure`] hook for it. Leaves that
    /// are never flagged skip the hook entirely. Idempotent.
    pub fn set_width_aware(&mut self, id: WidgetId) {
        self.width_aware.insert(id, ());
        self.invalidate(id);
    }

    /// Invalidates a node's Taffy cache (and so its ancestors') and remembers it
    /// for the next `write_boxes` pass.
    fn invalidate(&mut self, id: WidgetId) {
        if let Some(&t) = self.map.get(id) {
            let _ = self.taffy.mark_dirty(t);
            self.touched.push(id);
        }
    }

    /// Registers/overwrites a container node's style (SOUL §8.1).
    ///
    /// The style is applied to the Taffy node on the next [`Self::sync_tree`]; if
    /// the node is already synced its cache is invalidated so the next
    /// [`Self::compute`] relayouts it and its ancestors.
    pub fn set_container(&mut self, id: WidgetId, style: ContainerStyle) {
        // A stable gutter is always there, so it needs no overflow bookkeeping.
        if style.scrollbar_gutter
            && !style.scrollbar_gutter_stable
            && style.container == Container::Scroll
        {
            if !self.gutters.contains_key(id) {
                self.gutters.insert(id, Gutter::default());
                self.gutter_ids.push(id);
            }
        } else {
            self.gutters.remove(id);
        }
        self.styles.insert(id, style);
        self.invalidate(id);
    }

    /// Returns the retained style registered for a container. Interactive
    /// components use this to update one geometric property (for example a
    /// dialog's absolute position or size) without reconstructing its other
    /// padding/alignment settings.
    pub fn container_style(&self, id: WidgetId) -> Option<ContainerStyle> {
        self.styles.get(id).copied()
    }

    /// Returns the retained per-child overrides.
    pub fn flex(&self, id: WidgetId) -> FlexChild {
        self.flexes.get(id).copied().unwrap_or_default()
    }

    /// Updates the height of a virtual list's trailing spacer in place without
    /// running Taffy when the enclosing scroll viewport already has a fixed
    /// height and stays strictly overflowing on both sides of the change.
    ///
    /// Returns `true` when updated in place (so the caller can skip a full
    /// layout pass); returns `false` without mutating when any precondition
    /// fails and a normal Taffy pass is required.
    pub(crate) fn try_resize_tail_spacer_in_place(
        &mut self,
        scene: &mut Scene,
        scroll: WidgetId,
        content: WidgetId,
        after: WidgetId,
        new_height: f32,
    ) -> bool {
        let new_height = new_height.max(0.0);
        let Some(scroll_style) = self.styles.get(scroll).copied() else {
            return false;
        };
        if scroll_style.height.is_none() && scroll_style.fixed_size.is_none() {
            return false;
        }
        let Some(content_style) = self.styles.get(content).copied() else {
            return false;
        };
        if content_style.height.is_some()
            || content_style.fixed_size.is_some()
            || content_style.min_height.is_some()
        {
            return false;
        }
        let Some(scroll_node) = scene.node(scroll) else {
            return false;
        };
        if scroll_node.children.as_slice() != [content] {
            return false;
        }
        let Some(content_node) = scene.node(content) else {
            return false;
        };
        if content_node.children.last().copied() != Some(after) {
            return false;
        }
        let (Some(scroll_box), Some(content_box), Some(after_box)) = (
            scene.layout(scroll).copied(),
            scene.layout(content).copied(),
            scene.layout(after).copied(),
        ) else {
            return false;
        };
        if (content_box.rect.bottom() - after_box.rect.bottom()).abs() > 0.01 {
            return false;
        }
        let delta = new_height - after_box.rect.height;
        let old_content_h = content_box.rect.height;
        let new_content_h = old_content_h + delta;
        // Both before and after must strictly overflow the viewport so the
        // scrollbar gutter never toggles and the viewport box never moves.
        if old_content_h - scroll_box.rect.height < SUB_PIXEL_OVERFLOW
            || new_content_h - scroll_box.rect.height < SUB_PIXEL_OVERFLOW
        {
            return false;
        }
        let Some(&t_after) = self.map.get(after) else {
            return false;
        };
        if !self.placed.contains_key(after) || !self.placed.contains_key(content) {
            return false;
        }

        // Keep ContainerStyle, Taffy style, and Placed caches in sync so any
        // subsequent full layout produces the exact same geometry.
        let mut after_style = self
            .styles
            .get(after)
            .copied()
            .unwrap_or_else(|| ContainerStyle::new(Container::Column));
        after_style.height = Some(new_height);
        self.styles.insert(after, after_style);
        let taffy_style = self.build_style(scene, after);
        let _ = self.taffy.set_style(t_after, taffy_style);
        if !self.touched.contains(&after) {
            self.touched.push(after);
        }

        if delta.abs() <= f32::EPSILON {
            return true;
        }

        if let Some(p) = self.placed.get_mut(after) {
            p.size[1] = new_height;
        }
        if let Some(p) = self.placed.get_mut(content) {
            p.size[1] = new_content_h;
        }
        let mut next_after = after_box;
        next_after.rect.height = new_height;
        next_after.content.height = (after_box.content.height + delta).max(0.0);
        let mut next_content = content_box;
        next_content.rect.height = new_content_h;
        next_content.content.height = (content_box.content.height + delta).max(0.0);
        let geom_was_empty = scene.geometry_changed().is_empty();
        scene.set_layout(after, next_after);
        scene.set_layout(content, next_content);
        if geom_was_empty {
            scene.clear_geometry_changed();
        }
        true
    }

    /// Registers/overwrites a node's per-child flex factors (SOUL §8.1) — its
    /// responsive share of the flex parent's main axis. Applies to containers and
    /// content leaves alike; only the [`FlexChild`] fields that are `Some` override
    /// the node's base style.
    ///
    /// Like [`Self::set_container`], the factors are applied to the Taffy node on
    /// the next [`Self::sync_tree`]; an already-synced node's cache is invalidated
    /// so the next sync + [`Self::compute`] relayouts it and its ancestors.
    pub fn set_flex(&mut self, id: WidgetId, flex: FlexChild) {
        self.flexes.insert(id, flex);
        self.invalidate(id);
    }

    /// Registers a content leaf's intrinsic-size measurement (SOUL §8.1).
    ///
    /// The measurement is looked up *live* during [`Self::compute`], so swapping it
    /// only needs a Taffy cache invalidation (this node + its ancestors) — the
    /// *layout-dirty* channel: the next `compute` re-measures the minimal region.
    pub fn set_measure(&mut self, id: WidgetId, measure: MeasureFn) {
        self.measures.insert(id, Measure::Fn(measure));
        self.invalidate(id);
    }

    /// Registers an invariant intrinsic size for a content leaf without boxing a
    /// closure (SOUL §8.1).
    pub fn set_fixed_measure(&mut self, id: WidgetId, size: Size) {
        self.measures.insert(id, Measure::Fixed(size));
        self.invalidate(id);
    }

    /// (Re)builds the Taffy node graph from the scene's tree for a subtree —
    /// called on structure change / mount (SOUL §4 mount may allocate).
    ///
    /// Idempotent: already-synced nodes get their style + child list refreshed;
    /// new nodes are created (content leaves carry their [`WidgetId`] as context).
    pub fn sync_tree(&mut self, scene: &Scene, root: WidgetId) {
        if scene.node(root).is_some() {
            self.sync_node(scene, root);
        }
    }

    /// Drops the layout-side records for scene nodes that no longer exist.
    ///
    /// Structural subtree replacement calls this before syncing the new branch;
    /// unaffected Taffy nodes and their cached measurements remain resident.
    pub fn remove_nodes(&mut self, nodes: &[WidgetId]) {
        // Parent-first: Taffy detaches a removed node's children in one step, so
        // removing their entries afterwards never searches a parent's child list.
        // Only the branch root is unlinked from a surviving parent.
        let has_styles = !self.styles.is_empty();
        let has_gutters = !self.gutters.is_empty();
        let has_flexes = !self.flexes.is_empty();
        let has_measures = !self.measures.is_empty();
        let has_fills = !self.fills.is_empty();
        let has_width_aware = !self.width_aware.is_empty();
        let has_placed = !self.placed.is_empty();
        let has_path = !self.path.is_empty();
        let has_responsive = !self.responsive.is_empty();
        let has_responsive_visible = !self.responsive_visible.is_empty();
        for &id in nodes {
            if let Some(node) = self.map.remove(id) {
                let _ = self.taffy.remove(node);
            }
            if has_styles {
                self.styles.remove(id);
            }
            if has_gutters {
                self.gutters.remove(id);
            }
            if has_flexes {
                self.flexes.remove(id);
            }
            if has_measures {
                self.measures.remove(id);
            }
            if has_fills {
                self.fills.remove(id);
            }
            if has_width_aware {
                self.width_aware.remove(id);
            }
            if has_placed {
                self.placed.remove(id);
            }
            if has_path {
                self.path.remove(id);
            }
            if has_responsive {
                self.responsive.remove(id);
            }
            if has_responsive_visible {
                self.responsive_visible.remove(id);
            }
        }
        // `scratch` and `responsive_scratch` are cleared before every use, so only
        // `touched` can hold removed ids; a removed node has no map entry left.
        let map = &self.map;
        self.touched.retain(|id| map.contains_key(*id));
    }

    /// Syncs a newly built branch and reconnects only its direct parent.
    ///
    /// Existing siblings already have Taffy nodes, so refreshing the parent's
    /// child-id list avoids a whole-scene structural walk. If this is called
    /// before the first layout, it falls back to syncing that parent normally.
    pub fn sync_replacement(
        &mut self,
        scene: &Scene,
        new_root: WidgetId,
        parent: Option<WidgetId>,
    ) {
        let _ = self.sync_node(scene, new_root);
        let Some(parent) = parent else {
            return;
        };
        let Some(parent_node) = scene.node(parent) else {
            return;
        };
        let Some(parent_taffy) = self.map.get(parent).copied() else {
            let _ = self.sync_node(scene, parent);
            return;
        };
        let mut children = std::mem::take(&mut self.kids);
        children.clear();
        for child in &parent_node.children {
            if scene.is_placed_by_hand(*child) {
                continue;
            }
            let Some(child_taffy) = self.map.get(*child).copied() else {
                self.kids = children;
                let _ = self.sync_node(scene, parent);
                return;
            };
            children.push(child_taffy);
        }
        let _ = self
            .taffy
            .set_style(parent_taffy, self.build_style(scene, parent));
        let _ = self.taffy.set_children(parent_taffy, &children);
        let _ = self.taffy.mark_dirty(parent_taffy);
        self.touched.push(parent);
        self.kids = children;
    }

    /// Refreshes only scene nodes present in the layout-dirty queue.
    ///
    /// Post-mount style changes need their retained Taffy style updated, but do
    /// not require recursively revisiting clean siblings. Missing nodes (for a
    /// custom structural mutation) are synchronized with their descendants.
    pub fn sync_dirty_nodes(&mut self, scene: &Scene, nodes: &[WidgetId]) {
        for &id in nodes {
            let Some(scene_node) = scene.node(id) else {
                continue;
            };
            if placed_by_hand(scene, id) {
                continue;
            }
            let Some(taffy_node) = self.map.get(id).copied() else {
                let _ = self.sync_node(scene, id);
                continue;
            };
            let _ = self
                .taffy
                .set_style(taffy_node, self.build_style(scene, id));
            if scene_node.kind.is_container() {
                let mut children = std::mem::take(&mut self.kids);
                children.clear();
                for &child in &scene_node.children {
                    if scene.is_placed_by_hand(child) {
                        continue;
                    }
                    let child = match self.map.get(child).copied() {
                        // A Stack's children read its alignment into their own
                        // insets, so a restyled Stack restyles them too.
                        Some(t) if scene_node.kind == WidgetKind::Stack => {
                            let _ = self.taffy.set_style(t, self.build_style(scene, child));
                            t
                        }
                        Some(t) => t,
                        None => self.sync_node(scene, child),
                    };
                    children.push(child);
                }
                let _ = self.taffy.set_children(taffy_node, &children);
                self.kids = children;
            }
            let _ = self.taffy.mark_dirty(taffy_node);
            self.touched.push(id);
        }
    }

    /// Mirror one scene node (and its subtree) into Taffy, returning the backing
    /// Taffy node id. Mount-time; may allocate (SOUL §4). Iterative, so a deep tree
    /// cannot overflow the call stack and no child list is cloned: pass one creates
    /// or restyles every node in pre-order, pass two links each node to its
    /// (by then existing) children.
    fn sync_node(&mut self, scene: &Scene, root: WidgetId) -> taffy::NodeId {
        let mut stack = std::mem::take(&mut self.sync_stack);
        let mut order = std::mem::take(&mut self.sync_order);
        let mut kids = std::mem::take(&mut self.kids);
        stack.clear();
        order.clear();
        stack.push(root);
        while let Some(id) = stack.pop() {
            let node = scene.node(id).expect("sync_node: id must be live");
            let kind = node.kind;
            let style = self.build_style(scene, id);
            match self.map.get(id).copied() {
                Some(t) => {
                    let _ = self.taffy.set_style(t, style);
                }
                None => {
                    let t = if kind.is_container() {
                        self.taffy.new_leaf(style).expect("taffy new_leaf")
                    } else {
                        // content leaf: carry the WidgetId so the measure pass can find
                        // its MeasureFn (SOUL §8.1 intrinsic-size seam).
                        self.taffy
                            .new_leaf_with_context(style, id)
                            .expect("taffy new_leaf_with_context")
                    };
                    self.map.insert(id, t);
                }
            }
            order.push(id);
            // A rich text view is a measured leaf. Its scene children are the
            // link nodes its own paint pass places, so the layout never sees them.
            if kind != WidgetKind::RichText {
                stack.extend(
                    node.children
                        .iter()
                        .rev()
                        .copied()
                        .filter(|c| !scene.is_placed_by_hand(*c)),
                );
            }
        }
        for &id in &order {
            let node = scene.node(id).expect("sync_node: id must be live");
            let t = self.map[id];
            if !node.children.is_empty() && node.kind != WidgetKind::RichText {
                kids.clear();
                // A node placed by hand never got a Taffy node.
                kids.extend(
                    node.children
                        .iter()
                        .filter(|c| !scene.is_placed_by_hand(**c))
                        .map(|c| self.map[*c]),
                );
                let _ = self.taffy.set_children(t, &kids);
            } else if taffy::TraversePartialTree::child_count(&self.taffy, t) > 0 {
                let _ = self.taffy.set_children(t, &[]);
            }
            self.touched.push(id);
        }
        let t = self.map[root];
        self.sync_stack = stack;
        self.sync_order = order;
        self.kids = kids;
        t
    }

    /// Build the Taffy [`Style`](taffy::Style) for one node from its registered
    /// [`ContainerStyle`] (containers) or a bare auto-sized leaf style (content).
    fn build_style(&self, scene: &Scene, id: WidgetId) -> taffy::Style {
        let node = scene.node(id).expect("build_style: id must be live");
        let kind = node.kind;
        let parent_kind = node.parent.and_then(|p| scene.node(p)).map(|n| n.kind);

        let mut s = taffy::Style::DEFAULT;
        // Every node is the containing block of its absolute children. Taffy 0.15
        // defaults to `Static`, which would place an absolute child against the
        // nearest positioned ancestor instead (often the window).
        s.position = taffy::Position::Relative;

        if kind.is_container() {
            let style = self
                .styles
                .get(id)
                .copied()
                .unwrap_or_else(|| ContainerStyle::new(default_container(kind)));
            apply_container(&mut s, &style);
            if self.gutters.get(id).is_some_and(|g| g.on)
                || (style.scrollbar_gutter
                    && style.scrollbar_gutter_stable
                    && style.container == Container::Scroll)
            {
                s.scrollbar_width = SCROLLBAR_GUTTER;
            }
        }
        // else: a content leaf keeps auto size — its MeasureFn supplies the
        // intrinsic size during compute. A *width-filling* leaf (wrapping text,
        // SOUL §8.1) instead takes 100% of the parent content width so the measure
        // pass is offered a definite width to wrap against; its height stays auto.
        if !kind.is_container() && !self.fills.is_empty() && self.fills.contains_key(id) {
            s.size.width = percent(1.0_f32);
        }

        // A child of a Stack overlays in Z: position it absolutely and pin both
        // insets of an axis to 0 so it fills the stack's box on that axis (SOUL
        // §8.1 `stack`) — unless the child carries its own anchor, whose explicit
        // inset must survive. An axis the stack centers or ends is left unpinned:
        // pinning would stretch the child's box to the stack's, and a leaf paints
        // from its box origin, so a 20 px icon in a 30 px stack would sit in the
        // top-left corner however the stack aligns. Unpinned, Taffy places the
        // child at its own size by the stack's `justify` (horizontal) and `align`
        // (vertical).
        if parent_kind == Some(WidgetKind::Stack)
            && !self.styles.get(id).is_some_and(|st| st.anchor.is_some())
        {
            let (justify, align) = node
                .parent
                .and_then(|p| self.styles.get(p))
                .map_or((Justify::Start, Align::Start), |st| (st.justify, st.align));
            s.position = taffy::Position::Absolute;
            s.inset = taffy::style_helpers::zero();
            if matches!(justify, Justify::Center | Justify::End) {
                s.inset.left = taffy::style_helpers::auto();
                s.inset.right = taffy::style_helpers::auto();
            }
            if matches!(align, Align::Center | Align::End) {
                s.inset.top = taffy::style_helpers::auto();
                s.inset.bottom = taffy::style_helpers::auto();
            }
        }

        // Content inside a scroll viewport scrolls instead of shrinking to fit.
        // Without this, a child with an explicit `min_height` gives up the
        // automatic content minimum, shrinks to that height, and its rows
        // overflow where the viewport can't reach them.
        if parent_kind == Some(WidgetKind::Scroll) {
            s.flex_shrink = 0.0;
        }

        // Per-child flex factors last (SOUL §8.1): only set fields override the
        // base style above, so e.g. a Spacer's built-in grow survives an empty
        // FlexChild while an explicit `grow` re-weights it.
        if !self.flexes.is_empty() {
            if let Some(flex) = self.flexes.get(id) {
                apply_flex(&mut s, flex);
            }
        }

        if !self.responsive_visible.is_empty()
            && self.responsive_visible.get(id).copied() == Some(false)
        {
            s.display = taffy::Display::None;
        }

        s
    }

    /// Computes layout for the smallest dirty subtree and writes each node's
    /// [`LayoutBox`] into the scene layout column (SOUL §8.1). `available` is the
    /// viewport (or subtree) constraint. Steady-state relayout reuses Taffy's
    /// caches — only the affected subtree recomputes, and only that subtree's boxes
    /// are (re)written, so clean siblings keep their geometry.
    pub fn compute(&mut self, scene: &mut Scene, root: WidgetId, available: Size) {
        self.compute_inner(scene, root, available, None);
    }

    /// Like [`Self::compute`] but threads a **width-aware** [`DynMeasure`] hook so a
    /// leaf whose intrinsic size depends on the offered width (wrapping text, SOUL
    /// §8.1) can shape on demand. The hook is tried first for every leaf flagged with
    /// [`Self::set_width_aware`]; a `None` result falls back to the node's registered
    /// fixed [`MeasureFn`]. Other leaves (buttons, single-line text, images) never
    /// reach the hook and keep their build-time size.
    pub fn compute_with(
        &mut self,
        scene: &mut Scene,
        root: WidgetId,
        available: Size,
        measurer: DynMeasure,
    ) {
        self.compute_inner(scene, root, available, Some(measurer));
    }

    fn compute_inner(
        &mut self,
        scene: &mut Scene,
        root: WidgetId,
        available: Size,
        mut measurer: Option<DynMeasure>,
    ) {
        let root_t = match self.map.get(root).copied() {
            Some(t) => t,
            None => return,
        };
        let avail = taffy::Size {
            width: taffy::AvailableSpace::Definite(available.width),
            height: taffy::AvailableSpace::Definite(available.height),
        };
        self.resolve_viewport_queries(scene, available);
        if scene.root() == Some(root) || scene.node(root).and_then(|n| n.parent).is_none() {
            self.viewport = Some(Rect::new(0.0, 0.0, available.width, available.height));
        }
        self.run_with_gutters(scene, root, root_t, avail, &mut measurer);
        self.write_boxes(scene, root);

        // Parent/container queries need the parent's computed content box. Resolve
        // them after the first pass, then immediately recompute once if a rule
        // changed so callers never observe a one-frame layout flash.
        if self.resolve_container_queries(scene) {
            self.run_with_gutters(scene, root, root_t, avail, &mut measurer);
            self.write_boxes(scene, root);
        }
        // Drop only the invalidations this pass consumed. A subtree relayout leaves
        // entries outside `root` pending: Taffy still holds them dirty, and the next
        // pass over their ancestors needs them to descend and write the new boxes.
        if scene.root() == Some(root) || scene.node(root).and_then(|n| n.parent).is_none() {
            self.touched.clear();
        } else {
            self.touched.retain(|&id| {
                let mut cur = Some(id);
                while let Some(c) = cur {
                    if c == root {
                        return false;
                    }
                    cur = scene.node(c).and_then(|n| n.parent);
                }
                true
            });
        }
    }

    /// Runs Taffy, then settles which scrollbar viewports under `root` reserve their
    /// gutter. Overflow is judged at full width: a viewport whose content changed is
    /// laid out without its gutter first, and takes the gutter only if the content
    /// then overflows. Content that overflows at full width is at least as tall
    /// narrower, so a viewport that takes the gutter keeps it and the decision
    /// cannot oscillate. A viewport that kept the gutter and was not invalidated is
    /// left alone unless its own size changed, and then it is re-measured the same way.
    fn run_with_gutters(
        &mut self,
        scene: &Scene,
        root: WidgetId,
        root_t: taffy::NodeId,
        avail: taffy::Size<taffy::AvailableSpace>,
        measurer: &mut Option<DynMeasure>,
    ) {
        if self.gutter_ids.is_empty() {
            self.run_taffy(root_t, avail, measurer);
            return;
        }
        let gutters = &self.gutters;
        self.gutter_ids.retain(|id| gutters.contains_key(*id));
        let mut active = std::mem::take(&mut self.gutter_scratch);
        active.clear();
        for index in 0..self.gutter_ids.len() {
            let id = self.gutter_ids[index];
            let Some(&t) = self.map.get(id) else { continue };
            if !is_within(scene, id, root) {
                continue;
            }
            let mut remeasured = false;
            if self.gutters[id].on && self.taffy.dirty(t).unwrap_or(true) {
                self.set_gutter(scene, id, false);
                remeasured = true;
            }
            active.push((id, remeasured));
        }
        self.run_taffy(root_t, avail, measurer);
        // Each round flips at most the viewports whose answer changed. Three rounds
        // cover a viewport nested in another one; a fourth never ran in practice.
        for _ in 0..4 {
            let mut changed = false;
            for entry in active.iter_mut() {
                let id = entry.0;
                let Some(&t) = self.map.get(id) else { continue };
                let Some(gutter) = self.gutters.get(id).copied() else {
                    continue;
                };
                let Ok(own) = self.taffy.layout(t) else {
                    continue;
                };
                let size = [own.size.width, own.size.height];
                let overflows = self.overflows(t, size[1]);
                match (gutter.on, overflows) {
                    (false, true) => {
                        self.set_gutter(scene, id, true);
                        changed = true;
                    }
                    (true, false) => {
                        self.set_gutter(scene, id, false);
                        changed = true;
                    }
                    (true, true) if !entry.1 && size != gutter.size => {
                        self.set_gutter(scene, id, false);
                        entry.1 = true;
                        changed = true;
                    }
                    _ => {}
                }
            }
            if !changed {
                break;
            }
            self.run_taffy(root_t, avail, measurer);
        }
        for &(id, _) in &active {
            let Some(&t) = self.map.get(id) else { continue };
            if let (Ok(own), Some(gutter)) = (self.taffy.layout(t), self.gutters.get_mut(id)) {
                gutter.size = [own.size.width, own.size.height];
            }
        }
        self.gutter_scratch = active;
    }

    /// Whether the children of a viewport reach below its bottom edge, by the same
    /// measure the scroll offset clamps to.
    fn overflows(&self, viewport: taffy::NodeId, height: f32) -> bool {
        use taffy::TraversePartialTree;
        let mut bottom = 0.0_f32;
        for child in self.taffy.child_ids(viewport) {
            if let Ok(layout) = self.taffy.layout(child) {
                bottom = bottom.max(layout.location.y + layout.size.height);
            }
        }
        bottom - height >= SUB_PIXEL_OVERFLOW
    }

    fn set_gutter(&mut self, scene: &Scene, id: WidgetId, on: bool) {
        if let Some(gutter) = self.gutters.get_mut(id) {
            gutter.on = on;
        }
        if let Some(&t) = self.map.get(id) {
            let style = self.build_style(scene, id);
            let _ = self.taffy.set_style(t, style);
            self.touched.push(id);
        }
    }

    fn run_taffy(
        &mut self,
        root: taffy::NodeId,
        available: taffy::Size<taffy::AvailableSpace>,
        measurer: &mut Option<DynMeasure>,
    ) {
        self.provisional.clear();
        self.taffy_pass(root, available, measurer);
        // Taffy sizes a flex item whose width is not settled yet (an item of a
        // column that is not stretched, which CSS sizes at fit-content) by
        // laying its content out at the available width. When the item then
        // comes out wider, a wrapping leaf in it is laid out at the wider width
        // and is shorter than the height its ancestors were sized for. Such a
        // leaf answered a definite width with a height other than the one it
        // has at its final width; a second pass answers it at its final width,
        // so every height agrees.
        self.pins.clear();
        for (wid, &(low, high)) in self.provisional.iter() {
            let Some(&node) = self.map.get(wid) else {
                continue;
            };
            let Ok(layout) = self.taffy.layout(node) else {
                continue;
            };
            let width = layout.size.width;
            let Some(at_final) = measurer.as_mut().and_then(|m| {
                m(
                    wid,
                    Size {
                        width,
                        height: f32::INFINITY,
                    },
                )
            }) else {
                continue;
            };
            let height = on_grid(at_final.height);
            if (low - height).abs() > 0.5 || (high - height).abs() > 0.5 {
                self.pins.insert(wid, width);
            }
        }
        if self.pins.is_empty() {
            return;
        }
        for (wid, _) in self.pins.iter() {
            if let Some(&node) = self.map.get(wid) {
                let _ = self.taffy.mark_dirty(node);
            }
        }
        self.taffy_pass(root, available, measurer);
        self.pins.clear();
    }

    /// One Taffy layout of `root`. Records the heights each width-aware leaf
    /// answers a definite width with in [`Self::provisional`], and answers a pinned leaf
    /// ([`Self::pins`]) with its height at the pinned width.
    fn taffy_pass(
        &mut self,
        root: taffy::NodeId,
        available: taffy::Size<taffy::AvailableSpace>,
        measurer: &mut Option<DynMeasure>,
    ) {
        // Disjoint field borrows: the measure closure needs `measures`, the compute
        // needs `taffy`. Never hold anything across the closure that Taffy touches.
        let taffy = &mut self.taffy;
        let measures = &mut self.measures;
        let width_aware = &self.width_aware;
        let provisional = &mut self.provisional;
        let pins = &self.pins;
        let _ = taffy.compute_layout_with_measure(
            root,
            available,
            |inputs, _node, ctx: Option<&mut WidgetId>, style| {
                taffy::compute_leaf_layout(
                    inputs,
                    style,
                    |_, _| 0.0,
                    |known, space| {
                        let measured = match ctx {
                            Some(wid) => {
                                let wid = *wid;
                                let aware =
                                    !width_aware.is_empty() && width_aware.contains_key(wid);
                                let aw = resolve_available(known.width, space.width);
                                let ah = resolve_available(known.height, space.height);
                                let avail = Size {
                                    width: aw,
                                    height: ah,
                                };
                                let mut measure = |avail: Size| {
                                    measurer
                                        .as_mut()
                                        .filter(|_| aware)
                                        .and_then(|m| m(wid, avail))
                                        .or_else(|| {
                                            measures.get_mut(wid).map(|m| match m {
                                                Measure::Fixed(sz) => *sz,
                                                Measure::Fn(f) => f(avail),
                                            })
                                        })
                                };
                                let mut out = measure(avail);
                                if aware {
                                    let definite = known.width.is_some()
                                        || matches!(
                                            space.width,
                                            taffy::AvailableSpace::Definite(_)
                                        );
                                    if let Some(h) =
                                        out.filter(|_| definite).map(|s| on_grid(s.height))
                                    {
                                        let seen = provisional.get(wid).copied().unwrap_or((h, h));
                                        provisional.insert(wid, (seen.0.min(h), seen.1.max(h)));
                                    }
                                    if let (Some(&pin), Some(sz)) = (pins.get(wid), out.as_mut()) {
                                        if (pin - aw).abs() > 0.01 {
                                            if let Some(at_pin) = measure(Size {
                                                width: pin,
                                                height: ah,
                                            }) {
                                                sz.height = at_pin.height;
                                            }
                                        }
                                    }
                                }
                                match out {
                                    Some(s) => taffy::Size {
                                        width: on_grid(s.width),
                                        height: on_grid(s.height),
                                    },
                                    None => taffy::Size {
                                        width: 0.0,
                                        height: 0.0,
                                    },
                                }
                            }
                            None => taffy::Size {
                                width: 0.0,
                                height: 0.0,
                            },
                        };
                        // A widget sized from NaN or a negative number would
                        // hand Taffy a box it asserts against; size it 0 instead.
                        taffy::Size {
                            width: sane_extent(known.width.unwrap_or(measured.width)),
                            height: sane_extent(known.height.unwrap_or(measured.height)),
                        }
                    },
                )
            },
        );
    }

    fn resolve_viewport_queries(&mut self, scene: &mut Scene, viewport: Size) {
        self.responsive_scratch.clear();
        for (id, query) in self.responsive.iter() {
            if query.target == ResponsiveTarget::Viewport {
                self.responsive_scratch.push((id, query.matches(viewport)));
            }
        }
        for index in 0..self.responsive_scratch.len() {
            let (id, visible) = self.responsive_scratch[index];
            self.apply_responsive_visibility(scene, id, visible);
        }
    }

    fn resolve_container_queries(&mut self, scene: &mut Scene) -> bool {
        self.responsive_scratch.clear();
        for (id, query) in self.responsive.iter() {
            if query.target != ResponsiveTarget::Viewport {
                let target = match query.target {
                    ResponsiveTarget::Viewport => None,
                    ResponsiveTarget::Parent => scene.node(id).and_then(|node| node.parent),
                    ResponsiveTarget::Component(reference) => scene
                        .resolve_ref(reference)
                        .filter(|target| is_strict_ancestor(scene, *target, id)),
                };
                let visible = target
                    .and_then(|target| scene.layout(target))
                    .map(|layout| Size {
                        width: layout.content.width,
                        height: layout.content.height,
                    })
                    .is_some_and(|size| query.matches(size));
                self.responsive_scratch.push((id, visible));
            }
        }
        let mut changed = false;
        for index in 0..self.responsive_scratch.len() {
            let (id, visible) = self.responsive_scratch[index];
            changed |= self.apply_responsive_visibility(scene, id, visible);
        }
        changed
    }

    fn apply_responsive_visibility(
        &mut self,
        scene: &mut Scene,
        id: WidgetId,
        visible: bool,
    ) -> bool {
        if self.responsive_visible.get(id).copied() == Some(visible) {
            scene.set_visible(id, visible);
            return false;
        }
        self.responsive_visible.insert(id, visible);
        scene.set_visible(id, visible);
        if let Some(&node) = self.map.get(id) {
            let style = self.build_style(scene, id);
            let _ = self.taffy.set_style(node, style);
            let _ = self.taffy.mark_dirty(node);
            self.touched.push(id);
        }
        true
    }

    /// Fold Taffy's parent-relative rects into absolute window-space [`LayoutBox`]es
    /// for the nodes whose placement changed. A subtree relayout keeps `root` at its
    /// previously-computed origin so siblings above are not disturbed.
    ///
    /// The walk compares each node with the placement last written for it
    /// ([`Placed`]). Taffy keeps clean subtrees identical, so below a node whose
    /// placement is unchanged only descendants that were invalidated can differ: the
    /// walk descends past an unchanged node only when it lies on the ancestor chain
    /// of a node this engine invalidated (`touched`). A changed node moves its whole
    /// subtree's absolute origin, so everything below it is revisited. Each changed
    /// box goes through [`Scene::set_layout`], which records it in
    /// [`Scene::geometry_changed`].
    fn write_boxes(&mut self, scene: &mut Scene, root: WidgetId) {
        let is_true_root =
            scene.root() == Some(root) || scene.node(root).and_then(|n| n.parent).is_none();
        let origin = if is_true_root {
            Point { x: 0.0, y: 0.0 }
        } else {
            scene
                .layout(root)
                .map(|b| Point {
                    x: b.rect.x,
                    y: b.rect.y,
                })
                .unwrap_or(Point { x: 0.0, y: 0.0 })
        };

        // Stamp the ancestor chain of every invalidated node. A chain stops at the
        // first already-stamped ancestor, so the cost is the number of distinct
        // nodes on dirty paths, not touched-count times depth.
        self.path_gen = self.path_gen.wrapping_add(1);
        if self.path_gen == 0 {
            self.path.clear();
            self.path_gen = 1;
        }
        let gen = self.path_gen;
        for &id in &self.touched {
            let mut cur = Some(id);
            while let Some(c) = cur {
                if self.path.get(c) == Some(&gen) {
                    break;
                }
                self.path.insert(c, gen);
                cur = scene.node(c).and_then(|n| n.parent);
            }
        }

        self.scratch.clear();
        self.scratch.push((root, origin));

        while let Some((wid, abs)) = self.scratch.pop() {
            let t = match self.map.get(wid).copied() {
                Some(t) => t,
                None => continue,
            };
            let layout = match self.taffy.layout(t) {
                Ok(l) => *l,
                Err(_) => continue,
            };

            let inset_l = layout.border.left + layout.padding.left;
            let inset_t = layout.border.top + layout.padding.top;
            let inset_r = layout.border.right + layout.padding.right;
            let inset_b = layout.border.bottom + layout.padding.bottom;

            let placed = Placed {
                abs: [abs.x, abs.y],
                size: [layout.size.width, layout.size.height],
                inset: [inset_l, inset_t, inset_r, inset_b],
            };
            let changed = self.placed.get(wid) != Some(&placed);
            if changed {
                self.placed.insert(wid, placed);
                let rect = Rect::new(abs.x, abs.y, layout.size.width, layout.size.height);
                let content = Rect::new(
                    abs.x + inset_l,
                    abs.y + inset_t,
                    (layout.size.width - inset_l - inset_r).max(0.0),
                    (layout.size.height - inset_t - inset_b).max(0.0),
                );
                scene.set_layout(wid, LayoutBox { rect, content });
            } else if self.path.get(wid) != Some(&gen) {
                // Same placement and nothing below was invalidated.
                continue;
            }

            if let Some(node) = scene.node(wid) {
                for &child in &node.children {
                    if let Some(&ct) = self.map.get(child) {
                        if let Ok(cl) = self.taffy.layout(ct) {
                            let mut at = Point {
                                x: abs.x + cl.location.x,
                                y: abs.y + cl.location.y,
                            };
                            if let Some(style) = self.styles.get(child) {
                                if style.anchor.is_some() && style.keep_in_view {
                                    let view = self
                                        .viewport
                                        .map(|window| visible_from(scene, child, window));
                                    at = keep_anchored_in_view(view, style, at, cl.size);
                                }
                            }
                            self.scratch.push((child, at));
                        }
                    }
                }
            }
        }
    }

    /// The Taffy node backing a widget, if synced.
    #[cfg(test)]
    pub(crate) fn taffy_node(&self, id: WidgetId) -> Option<taffy::NodeId> {
        self.map.get(id).copied()
    }
}

/// Rounds a measured length up to a 1/64 px grid.
///
/// Measured text and control sizes are arbitrary floats. Taffy sums them in one
/// order to size a flex container at its max-content and in another to decide
/// where a wrapping line breaks, so the two sums can differ in the last bit. A
/// row sized to hold its children on one line then broke before the last one,
/// and its parent, measured for the single line, was a line too short. Lengths
/// on a 1/64 grid add exactly in f32, in any order, so both sums agree. The
/// error is under 0.016 px, below what a pixel can show.
#[inline]
pub(crate) fn on_grid(length: f32) -> f32 {
    (length * 64.0).ceil() / 64.0
}

/// A measured length Taffy accepts: NaN and negative lengths become 0. An
/// unbounded max-content length stays as it is.
#[inline]
fn sane_extent(length: f32) -> f32 {
    if length > 0.0 {
        length
    } else {
        0.0
    }
}

/// Resolve the concrete available length handed to a [`MeasureFn`]: prefer a
/// dimension Taffy already fixed, else the definite constraint, else the
/// min/max-content sentinels (0 / ∞) so a widget can decide.
#[inline]
fn resolve_available(known: Option<f32>, space: taffy::AvailableSpace) -> f32 {
    known.unwrap_or(match space {
        taffy::AvailableSpace::Definite(v) => v,
        taffy::AvailableSpace::MinContent => 0.0,
        taffy::AvailableSpace::MaxContent => f32::INFINITY,
    })
}

/// `true` if `id` or an ancestor places itself ([`Scene::set_placed_by_hand`]). With no
/// such node in the scene, as when no menu is open, it answers without walking up.
fn placed_by_hand(scene: &Scene, mut id: WidgetId) -> bool {
    if !scene.any_placed_by_hand() {
        return false;
    }
    loop {
        if scene.is_placed_by_hand(id) {
            return true;
        }
        match scene.node(id).and_then(|n| n.parent) {
            Some(parent) => id = parent,
            None => return false,
        }
    }
}

/// Whether `id` is `root` or lies below it.
fn is_within(scene: &Scene, id: WidgetId, root: WidgetId) -> bool {
    let mut cur = Some(id);
    while let Some(c) = cur {
        if c == root {
            return true;
        }
        cur = scene.node(c).and_then(|n| n.parent);
    }
    false
}

/// The default [`Container`] for a bare container [`WidgetKind`] with no registered
/// [`ContainerStyle`]. Content kinds never reach here (they are not containers).
fn default_container(kind: WidgetKind) -> Container {
    match kind {
        WidgetKind::Row => Container::Row,
        WidgetKind::Column => Container::Column,
        WidgetKind::Stack => Container::Stack,
        WidgetKind::Grid => Container::Grid,
        WidgetKind::Scroll => Container::Scroll,
        WidgetKind::Spacer => Container::Spacer,
        WidgetKind::Pad => Container::Pad(EdgeInsets::default()),
        // semantic containers (SOUL §8.1): a tab bar rows its tabs, a list
        // columns its items, a table columns its rows and a table row rows
        // its cells.
        WidgetKind::TabBar => Container::Row,
        WidgetKind::List => Container::Column,
        WidgetKind::Table => Container::Column,
        WidgetKind::TableRow => Container::Row,
        WidgetKind::DialogLayer => Container::Pad(EdgeInsets::default()),
        WidgetKind::Dialog => Container::Pad(EdgeInsets::default()),
        WidgetKind::SpotlightLayer | WidgetKind::SpotlightCallout => {
            Container::Pad(EdgeInsets::default())
        }
        _ => Container::Column,
    }
}

/// Map a [`ContainerStyle`] onto a Taffy [`Style`](taffy::Style) (SOUL §8.1
/// container→Taffy mapping).
fn apply_container(s: &mut taffy::Style, style: &ContainerStyle) {
    let gap = taffy::Size {
        width: length(style.gap),
        height: length(style.gap),
    };
    match style.container {
        Container::Row => {
            s.display = taffy::Display::Flex;
            s.flex_direction = taffy::FlexDirection::Row;
            s.gap = gap;
            s.justify_content = map_justify(style.justify);
            s.align_items = map_align(style.align);
        }
        Container::Column => {
            s.display = taffy::Display::Flex;
            s.flex_direction = taffy::FlexDirection::Column;
            s.gap = gap;
            s.justify_content = map_justify(style.justify);
            s.align_items = map_align(style.align);
        }
        Container::Stack => {
            // Relative container; children are absolutely positioned to fill it,
            // or placed by `justify` and `align` on an axis the stack centers or
            // ends (handled per child in `build_style`).
            s.display = taffy::Display::Flex;
            s.justify_content = map_justify(style.justify);
            s.align_items = map_align(style.align);
        }
        Container::Grid => {
            s.display = taffy::Display::Grid;
            s.gap = gap;
            s.justify_content = map_justify(style.justify);
            s.align_items = map_align(style.align);
        }
        Container::Scroll => {
            s.display = taffy::Display::Flex;
            s.flex_direction = taffy::FlexDirection::Column;
            s.gap = gap;
            s.align_items = map_align(style.align);
            // Vertical scroll viewport; content offset is applied downstream, not
            // by layout (geometry only, SOUL §8.1).
            s.overflow = taffy::geometry::Point {
                x: taffy::Overflow::Visible,
                y: taffy::Overflow::Scroll,
            };
        }
        Container::Pad(insets) => {
            // A single padded child: the child lives in the content box, offset by
            // the insets.
            s.display = taffy::Display::Flex;
            s.flex_direction = taffy::FlexDirection::Column;
            s.align_items = taffy::AlignItems::STRETCH;
            s.padding = taffy::geometry::Rect {
                left: length(insets.left),
                right: length(insets.right),
                top: length(insets.top),
                bottom: length(insets.bottom),
            };
        }
        Container::Spacer => {
            // Flexible empty space: grows to fill the parent's main axis.
            s.flex_grow = 1.0;
            s.flex_shrink = 0.0;
            s.size = taffy::Size {
                width: length(0.0_f32),
                height: length(0.0_f32),
            };
        }
    }

    // Responsive flow (SOUL §8.1): overflowing children of a flex container wrap
    // onto additional lines instead of shrinking past their intrinsic size.
    // Meaningful for Row/Column; a no-op for the non-flex displays.
    if style.wrap {
        s.flex_wrap = taffy::FlexWrap::Wrap;
        // Pack the wrapped lines at the cross-axis start (separated only by `gap`),
        // like wrapped text. CSS's stretch default would instead distribute the
        // lines across a taller-than-content box — e.g. a viewport-filling card
        // row would smear its lines over the whole window height.
        s.align_content = taffy::AlignContent::FLEX_START;
    }

    // `fill` first: 100% of the parent content box (the viewport at the root, so a
    // filled layout tracks the window across resizes — SOUL §8.1). Any definite
    // size below overrides it per axis.
    if style.fill {
        s.size = taffy::Size {
            width: percent(1.0_f32),
            height: percent(1.0_f32),
        };
    }

    if let Some(sz) = style.fixed_size {
        s.size = taffy::Size {
            width: length(sz.width),
            height: length(sz.height),
        };
    }
    // Per-axis definite sizes win over `fixed_size` on their axis; the other axis
    // stays content-sized — e.g. a wrapping row with a definite width derives its
    // height from however many lines the children flow into.
    if let Some(w) = style.width {
        s.size.width = length(w);
    }
    if let Some(h) = style.height {
        s.size.height = length(h);
    }
    if let Some(w) = style.min_width {
        s.min_size.width = length(w);
    }
    if let Some(h) = style.min_height {
        s.min_size.height = length(h);
    }

    if style.fit_parent {
        s.max_size = taffy::Size {
            width: percent(1.0_f32),
            height: percent(1.0_f32),
        };
    }

    // An anchored container floats out of flow (SOUL §8.1): absolutely positioned
    // at the given (left, top) inset within its parent's box, so siblings lay out
    // as if it were not there — the dropdown-popup geometry. (`build_style` skips
    // its Stack fill-the-box override for anchored children, so this survives.)
    if let Some(a) = style.anchor {
        s.position = taffy::Position::Absolute;
        s.inset = taffy::geometry::Rect {
            left: length(a.x),
            top: length(a.y),
            right: taffy::style_helpers::auto(),
            bottom: taffy::style_helpers::auto(),
        };
    }
}

/// What the window shows around the floating box `id`, in the layout space of
/// its parent: the window and the part of it the scroll viewports above `id`
/// leave uncut (both `(window, visible)`). Layout places boxes as if nothing
/// were scrolled; a page scrolled by `s` shows layout `y` at `y - s`.
fn visible_from(scene: &Scene, id: WidgetId, window: Rect) -> (Rect, Rect) {
    let (offset, clip) = scene.overlay_inherited_context(id);
    let unscroll = |r: Rect| Rect::new(r.x - offset.x, r.y - offset.y, r.width, r.height);
    (unscroll(window), unscroll(window.intersect(&clip)))
}

/// Moves an anchored, floating box back inside what the window shows:
/// shifts it left when it runs past the window's right edge, and opens it
/// upward (`anchor_above`) when it runs past the bottom of what shows and
/// fits above. `view` is `(window, visible)` from [`visible_from`]: the
/// visible part leaves out what scroll viewports cut off. A box that fits
/// on neither side of the visible part is judged against the whole window
/// instead, where a reveal can scroll it into view; when it fits on neither
/// side of the window it slides up to end at the bottom edge, top edge first.
///
/// A box that also fills its parent (a dialog layer scoped to a panel) is
/// pinned to that parent, not floating: it stays where the parent is, even
/// when the parent runs past the window.
fn keep_anchored_in_view(
    view: Option<(Rect, Rect)>,
    style: &ContainerStyle,
    at: Point,
    size: taffy::Size<f32>,
) -> Point {
    let Some((window, visible)) = view.filter(|_| !style.fill) else {
        return at;
    };
    let mut at = at;
    let right = window.x + window.width;
    if at.x + size.width > right {
        at.x = (right - size.width).max(window.x);
    }
    if let (Some(anchor), Some(above)) = (style.anchor, style.anchor_above) {
        // The parent's top in the same coordinates.
        let parent_y = at.y - anchor.y;
        let flipped = parent_y + above - size.height;
        let below_fits = |view: &Rect| at.y + size.height <= view.y + view.height;
        let above_fits = |view: &Rect| flipped >= view.y;
        if !visible.is_empty() && below_fits(&visible) {
            // stays below
        } else if !visible.is_empty() && above_fits(&visible) {
            at.y = flipped;
        } else if below_fits(&window) {
            // stays below
        } else if above_fits(&window) {
            at.y = flipped;
        } else {
            // Fits on neither side: slide up until the bottom edge is in
            // view, over the trigger if need be, but never past the top.
            at.y = (window.y + window.height - size.height).max(window.y);
        }
    }
    at
}

/// Fold a node's [`FlexChild`] factors onto its Taffy style (SOUL §8.1): only the
/// set fields override, so the container/leaf base style keeps its defaults.
fn apply_flex(s: &mut taffy::Style, flex: &FlexChild) {
    if let Some(insets) = flex.padding {
        s.padding = taffy::geometry::Rect {
            left: length(insets.left),
            right: length(insets.right),
            top: length(insets.top),
            bottom: length(insets.bottom),
        };
    }
    if let Some(w) = flex.width {
        s.size.width = length(w);
    }
    if let Some(h) = flex.height {
        s.size.height = length(h);
    }
    if let Some(g) = flex.grow {
        s.flex_grow = g;
    }
    if let Some(sh) = flex.shrink {
        s.flex_shrink = sh;
    }
    if let Some(b) = flex.basis {
        s.flex_basis = length(b);
    }
    if let Some(w) = flex.min_width {
        s.min_size.width = length(w);
    }
    if let Some(h) = flex.min_height {
        s.min_size.height = length(h);
    }
    if let Some(w) = flex.max_width {
        s.max_size.width = length(w);
    }
    if let Some(h) = flex.max_height {
        s.max_size.height = length(h);
    }
}

/// Map main-axis distribution onto Taffy's flex-relative `JustifyContent`.
fn map_justify(j: Justify) -> taffy::JustifyContent {
    match j {
        Justify::Start => taffy::JustifyContent::FLEX_START,
        Justify::Center => taffy::JustifyContent::CENTER,
        Justify::End => taffy::JustifyContent::FLEX_END,
        Justify::SpaceBetween => taffy::JustifyContent::SPACE_BETWEEN,
        Justify::SpaceAround => taffy::JustifyContent::SPACE_AROUND,
        Justify::SpaceEvenly => taffy::JustifyContent::SPACE_EVENLY,
    }
}

/// Map cross-axis alignment onto Taffy's flex-relative `AlignItems`.
fn map_align(a: Align) -> taffy::AlignItems {
    match a {
        Align::Start => taffy::AlignItems::FLEX_START,
        Align::Center => taffy::AlignItems::CENTER,
        Align::End => taffy::AlignItems::FLEX_END,
        Align::Stretch => taffy::AlignItems::STRETCH,
    }
}

#[cfg(test)]
mod anchored_tests {
    use super::*;

    fn popup_style() -> ContainerStyle {
        let mut style = ContainerStyle::new(Container::Column);
        // a 30px trigger with the popup 4px below it, 4px above it when flipped
        style.anchor = Some(Point { x: 0.0, y: 34.0 });
        style.anchor_above = Some(-4.0);
        style
    }

    fn place(view: (f32, f32), parent_y: f32, height: f32) -> f32 {
        let window = Rect::new(0.0, 0.0, view.0, view.1);
        let view = Some((window, window));
        let at = Point {
            x: 0.0,
            y: parent_y + 34.0,
        };
        let size = taffy::Size {
            width: 80.0,
            height,
        };
        keep_anchored_in_view(view, &popup_style(), at, size).y
    }

    #[test]
    fn a_popup_opens_below_then_above_then_slides_into_view() {
        // room below: stays below the trigger
        assert_eq!(place((200.0, 300.0), 10.0, 90.0), 44.0);
        // no room below, room above: opens upward
        assert_eq!(place((200.0, 300.0), 200.0, 120.0), 76.0);
        // room on neither side: slides up so its bottom edge is the window's
        assert_eq!(place((200.0, 153.0), 40.0, 110.0), 43.0);
        // taller than the window: its top edge stays in view
        assert_eq!(place((200.0, 117.0), 40.0, 140.0), 0.0);
    }
}
