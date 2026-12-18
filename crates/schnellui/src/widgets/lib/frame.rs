use super::*;

pub fn measure_text(
    runtime: &Runtime,
    id: WidgetId,
    avail: Size,
    shaper: &mut TextShaper,
) -> Option<Size> {
    // Rich text views flow through their own width-aware measure (SOUL §8.1),
    // sharing this single hook so the umbrella threads exactly one DynMeasure.
    if let Some(sz) = rich::measure_rich(runtime, id, avail, shaper) {
        return Some(sz);
    }
    if let Some(sz) = text_area::measure_wrapped_area(runtime, id, avail, shaper) {
        return Some(sz);
    }
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let tl = rt.text_layouts.get_mut(id)?;
        let w = avail.width;
        if let Some(sz) = tl.cache.get(w) {
            return Some(sz);
        }
        let inv = 1.0 / norm_scale(tl.scale);
        let shaped = tl.shape(shaper, w);
        let sz = Size {
            width: shaped.width * inv,
            height: shaped.height * inv,
        };
        // Bounded ring: distinct widths (a resize sweep) overwrite the oldest
        // rather than growing without limit; steady-state same-width probes hit.
        tl.cache.insert(w, sz);
        Some(sz)
    })
}

/// The post-layout paint pass for wrapping text leaves (SOUL §8.1). Runs right after
/// [`LayoutEngine::compute`](schnellui::layout::LayoutEngine::compute) each layout-dirty
/// frame: for every registered [`TextLayout`] whose laid-out box changed (or whose
/// text changed), it re-shapes at the box width and re-emits the multi-line glyph
/// quads at their **absolute** aligned positions via [`rasterize_lines_and_push`],
/// then flags the node paint-dirty.
///
/// **Idempotent + proportional (Directive #3):** a node whose box and text are both
/// unchanged is skipped (no re-shape, no heap touch). Because the whole layout block
/// is itself skipped on a clean frame (nothing layout-dirty), a steady-state re-render
/// with wrapping text present but unchanged does **zero** work here (SOUL §1). The
/// glyphs are emitted at their final positions, so [`reposition_node`] deliberately
/// leaves these nodes untouched — sliding them would collapse the alignment offset.
pub fn emit_wrapped_paint(
    runtime: &Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
) {
    // Snapshot ids into pooled scratch: no heap once it has grown, however many
    // wrapped sites the document holds (§4.4).
    let mut ids = runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let mut ids = std::mem::take(&mut rt.layout_scratch);
        ids.extend(rt.text_layouts.keys());
        ids
    });
    // The whole text of a cut label, reused across the leaves and frames.
    let mut label_scratch =
        runtime.with(|rt| std::mem::take(&mut rt.borrow_mut().tooltip_label_scratch));
    for &id in &ids {
        if scene.node(id).is_none() {
            continue;
        }
        let rect = match scene.layout(id) {
            Some(b) if !b.rect.is_empty() => b.rect,
            Some(_) => {
                // A box squeezed to nothing paints nothing, as a fresh mount
                // at that size does; glyphs shaped for a wider box must not
                // linger and reappear stale.
                let had_paint = runtime.with(|rt| {
                    rt.borrow_mut()
                        .text_layouts
                        .get_mut(id)
                        .is_some_and(|tl| tl.last_emit.take().is_some())
                });
                if had_paint {
                    scene.paint_mut(id).primitives.clear();
                    forget_hover_tooltip(runtime, id);
                    scene.mark_dirty(id, DirtyFlags::PAINT);
                }
                continue;
            }
            None => continue,
        };
        // Resolve the scoped theme before mutably borrowing the widget runtime
        // below; `theme_for` reads the same registry.
        let theme = theme_for(runtime, id);
        let text_color = theme.text;
        let tip_ink = tooltip_ink(&theme);
        // `Some((scale, preserved_tooltip))` when the paint was emitted again;
        // `label` holds the whole text when the ellipsis cut it and its tooltip
        // still needs to be created.
        let mut label = std::mem::take(&mut label_scratch);
        label.clear();
        let emitted = runtime.with(|rt| {
            let mut rt = rt.borrow_mut();
            let was_dirty = rt.text_layouts.get(id)?.dirty;
            let skip = {
                let tl = rt.text_layouts.get(id)?;
                !tl.dirty && tl.last_emit == Some(rect)
            };
            if skip {
                return None; // box and text unchanged ⇒ nothing to re-emit
            }
            let (phys, scale, keep_tooltip) = {
                let tl = rt.text_layouts.get_mut(id)?;
                let phys = phys_size_px(tl.size_px, tl.scale) as u32;
                let scale = tl.scale;
                // Shape at the laid-out box width (the wrap width the measure pass used).
                // The measure pass usually left this width's shape in the layout.
                let _ = tl.shape(shaper, rect.width);
                let keep = tl.ellipsis && tl.truncated && !was_dirty;
                (phys, scale, keep)
            };
            let existing_tooltip = keep_tooltip
                .then(|| {
                    let tooltip = rt.hover_tooltips.get(id).copied()?;
                    let same_label = rt
                        .tooltip_labels
                        .get(id)
                        .is_some_and(|l| l == &rt.text_layouts[id].text);
                    if !same_label
                        || tooltip.background_color != theme.text
                        || tooltip.text_color != tip_ink
                    {
                        return None;
                    }
                    let len = scene.paint(id)?.primitives.len();
                    let valid = tooltip.base_primitive_end <= len
                        && tooltip.background >= tooltip.base_primitive_end
                        && tooltip.background < len
                        && tooltip.glyph_start > tooltip.background
                        && tooltip.glyph_start <= tooltip.glyph_end
                        && tooltip.glyph_end <= len;
                    valid.then_some(tooltip)
                })
                .flatten();

            let preserved_tooltip = if let Some(mut tooltip) = existing_tooltip {
                // Keep the already-shaped, already-rasterized hover tooltip in
                // place and splice only the truncated label's base glyphs.
                let mut scratch = std::mem::take(&mut rt.wrapped_paint_scratch);
                scratch.primitives.clear();
                let shaped = &rt.text_layouts[id].shaped;
                rasterize_lines_and_push(
                    &mut scratch,
                    shaper,
                    atlas,
                    shaped,
                    phys,
                    text_color,
                    scale,
                    Point {
                        x: rect.x,
                        y: rect.y,
                    },
                );
                let new_base_end = scratch.primitives.len();
                let old_base_end = tooltip.base_primitive_end;
                let pd = scene.paint_mut(id);
                pd.primitives
                    .splice(..old_base_end, scratch.primitives.drain(..));
                rt.wrapped_paint_scratch = scratch;
                let remap = |index: usize| index - old_base_end + new_base_end;
                tooltip.base_primitive_end = new_base_end;
                tooltip.background = remap(tooltip.background);
                tooltip.glyph_start = remap(tooltip.glyph_start);
                tooltip.glyph_end = remap(tooltip.glyph_end);
                rt.hover_tooltips.insert(id, tooltip);
                true
            } else {
                let shaped = &rt.text_layouts[id].shaped;
                let pd = scene.paint_mut(id);
                pd.primitives.clear();
                pd.primitives.reserve(shaped.glyphs.len());
                rasterize_lines_and_push(
                    pd,
                    shaper,
                    atlas,
                    shaped,
                    phys,
                    text_color,
                    scale,
                    Point {
                        x: rect.x,
                        y: rect.y,
                    },
                );
                false
            };

            let tl = rt.text_layouts.get_mut(id)?;
            tl.last_emit = Some(rect);
            tl.dirty = false;
            if !preserved_tooltip && tl.ellipsis && tl.truncated {
                label.push_str(&tl.text);
            }
            scene.mark_dirty(id, DirtyFlags::PAINT);
            Some((scale, preserved_tooltip))
        });
        // The paint was cleared, and the tooltip's primitives with it. A cut
        // label offers its whole text on hover again (or repositions the
        // preserved tooltip).
        if let Some((scale, preserved_tooltip)) = emitted {
            if preserved_tooltip {
                position_hover_tooltip(runtime, scene, id);
            } else {
                forget_hover_tooltip(runtime, id);
                if !label.is_empty() {
                    let size = Size {
                        width: rect.width,
                        height: rect.height,
                    };
                    register_hover_tooltip(runtime, scene, shaper, atlas, id, &label, size, scale);
                    elevate_tooltip_host(scene, id);
                    // The label is lifted after the controls round it were, so it
                    // came out on top of them: a button laid over a cut name lost
                    // its press to the name. Text stays under the controls.
                    scene.send_overlay_to_back(id);
                    position_hover_tooltip(runtime, scene, id);
                }
            }
        }
        label_scratch = label;
    }
    ids.clear();
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        rt.layout_scratch = ids;
        rt.tooltip_label_scratch = label_scratch;
    });
    // Rich text views defer their paint the same way (measure during layout,
    // emit after), and a text area whose box was resized by an edit re-anchors
    // its paint into the new rect — one post-layout pass covers both (SOUL §8.1).
    rich::emit_rich_paint(runtime, scene, shaper, atlas);
    text_area::reemit_moved_areas(runtime, scene, shaper, atlas);
}

/// Re-emits text areas inside a Scroll whose emitted row band no longer covers
/// the rows the viewport shows. A scroll moves only the offset, so this runs on
/// every settled frame; areas still inside their band do no emission.
pub fn emit_scrolled_text_areas(
    runtime: &Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
) {
    text_area::reemit_scrolled_areas(runtime, scene, shaper, atlas);
}

/// Re-emits terminal grids whose retained model changed.
///
/// Terminal output is paint-only unless its row or column count changes, so this
/// pass must run independently of the layout-only deferred paint above.
pub fn emit_terminal_grid_paint(
    runtime: &Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
) {
    terminal_grid::emit_terminal_grids(runtime, scene, shaper, atlas);
}

/// Delivers ready dynamic Text/RichText/TerminalGrid bindings and mutates their
/// retained nodes in place. Text changes flag **paint** + **a11y** (name/value is
/// semantic, §6.2); a measured-width change flags **layout** as well. This is the
/// widgets-side "pull" the paint pass drives; work is proportional to affected,
/// rather than registered, dynamic sites.
///
/// The producer is taken out of the registry before it runs, so no registry borrow
/// is held across user code (§3.1 discipline). Re-shaping runs through the pooled
/// context (amortized zero once warm — the budgeted `text_edit` path, §4.1).
pub fn run_dynamic_slots(
    runtime: &Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
) {
    // Signal-core has already identified precisely which tracked producers may
    // need work. Drain its per-runtime queue instead of scanning every dynamic
    // text/rich/grid site after every unrelated signal write.
    let ids = runtime.take_ready_dynamic_ids();
    for raw_id in &ids {
        let id = WidgetId::from(slotmap::KeyData::from_ffi(*raw_id));
        if scene.node(id).is_none() {
            continue;
        }
        let taken = runtime.with(|rt| {
            let mut rt = rt.borrow_mut();
            rt.slots.get_mut(id).and_then(|s| {
                s.f.take().map(|f| {
                    (
                        f,
                        std::mem::take(&mut s.buf),
                        s.size_px,
                        s.role,
                        s.scale,
                        s.wrapped,
                    )
                })
            })
        });
        let Some((mut f, mut cur, size_px, role, scale, wrapped)) = taken else {
            if rich::poll_dynamic_source(runtime, scene, id) {
                continue;
            }
            if runtime.terminal_grid.has_any() {
                let _ = terminal_grid::poll_dynamic_source(runtime, scene, id);
            }
            continue;
        };
        // Run and re-track with no registry borrow held (§3.1).
        // The producer appends into the slot's reused buffer; the comparison
        // with the last value is by borrow, so an unchanged slot allocates nothing.
        cur.clear();
        runtime.track_dynamic(id, || f(&mut cur));
        let changed = runtime.with(|rt| rt.borrow().slots.get(id).is_none_or(|s| s.last != cur));
        let mut new_size = None;
        if changed && wrapped {
            // A wrapping/aligned text slot (SOUL §8.1): its paint is owned by
            // `emit_wrapped_paint` and its height depends on the wrap width, so we
            // don't shape here. Update the retained text + a11y and flag the channels;
            // the frame's layout pass re-measures (line count / height may change) and
            // `emit_wrapped_paint` re-emits the glyphs at the laid-out width. Invalidate
            // the measure cache so the next measure re-shapes the new text.
            {
                // Reuse the node's existing a11y string capacity.
                let a = scene.a11y_text_mut(id);
                let slot = if role == Role::Status {
                    &mut a.value
                } else {
                    &mut a.name
                };
                let dst = slot.get_or_insert_with(String::new);
                dst.clear();
                dst.push_str(&cur);
            }
            runtime.with(|rt| {
                let mut rt = rt.borrow_mut();
                if let Some(tl) = rt.text_layouts.get_mut(id) {
                    tl.text.clear();
                    tl.text.push_str(&cur);
                    tl.text_changed();
                }
            });
            scene.mark_dirty(id, DirtyFlags::PAINT);
            // Wrapped text height depends on content, so always re-measure (LAYOUT).
            scene.mark_dirty(id, DirtyFlags::LAYOUT);
        } else if changed {
            {
                // Reuse the node's existing a11y string capacity (`a11y_text_mut`
                // marks A11Y dirty).
                let a = scene.a11y_text_mut(id);
                let slot = if role == Role::Status {
                    &mut a.value
                } else {
                    &mut a.name
                };
                let dst = slot.get_or_insert_with(String::new);
                dst.clear();
                dst.push_str(&cur);
            }
            // Emit directly at the node's laid-out origin so we skip the separate
            // `reposition_node` slide pass (`paint_mut` marks PAINT dirty).
            let origin = scene
                .layout(id)
                .map(|b| b.rect)
                .filter(|r| r.width > 0.0 || r.height > 0.0)
                .map_or(Point { x: 0.0, y: 0.0 }, |r| Point { x: r.x, y: r.y });
            let new_sz = emit_text_paint_face_at(
                scene,
                shaper,
                atlas,
                id,
                &cur,
                size_px,
                theme_for(runtime, id).text,
                scale,
                FontFace::default(),
                origin,
            );
            if runtime.with(|rt| rt.borrow().hover_tooltips.contains_key(id)) {
                position_hover_tooltip(runtime, scene, id);
            }
            new_size = Some(new_sz);
        }
        // Return the producer, advance last on change, and update shared intrinsic size.
        let mut width_changed = false;
        runtime.with(|rt| {
            let mut rt = rt.borrow_mut();
            if let Some(s) = rt.slots.get_mut(id) {
                s.f = Some(f);
                if changed {
                    // Swap rather than clone: the old `last` becomes next run's buffer.
                    std::mem::swap(&mut s.last, &mut cur);
                }
                s.buf = cur;
                if let Some(new_sz) = new_size {
                    let old_sz = *s.shared.borrow();
                    *s.shared.borrow_mut() = new_sz;
                    if (old_sz.width - new_sz.width).abs() > 0.001 {
                        width_changed = true;
                    }
                }
            }
        });
        // Only a *measured-width* change touches the layout channel (§8.1).
        if width_changed {
            scene.mark_dirty(id, DirtyFlags::LAYOUT);
        }
    }
    runtime.return_ready_dynamic_ids(ids);
    // Versioned terminal grids are externally clocked (for example by a PTY),
    // so they retain their independent revision polling path.
    if runtime.terminal_grid.has_any() {
        terminal_grid::poll_dynamic_sources(runtime, scene);
    }
}

/// Refreshes versioned image sources directly in their retained atlas regions.
/// This is intentionally independent of the signal-version gate: embedders such
/// as Servo publish frames from their own event loop.
pub fn poll_dynamic_images(runtime: &Runtime, scene: &mut Scene) {
    let mut ids = runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        let mut ids = std::mem::take(&mut rt.dynamic_image_scratch);
        ids.extend_from_slice(&rt.dynamic_image_ids);
        ids
    });
    for &id in &ids {
        if scene.node(id).is_none() {
            continue;
        }
        let source = runtime.with(|rt| {
            let mut rt = rt.borrow_mut();
            let state = rt.dynamic_images.get_mut(id)?;
            let current_revision = (state.revision)();
            if current_revision == state.observed_revision {
                return None;
            }
            Some((
                current_revision,
                state.frame.take()?,
                state.display,
                state.texels,
            ))
        });
        let Some((current_revision, mut frame_source, display, previous_texels)) = source else {
            continue;
        };
        let frame = frame_source();
        let mut next_texels = previous_texels;
        let updated = frame.is_some_and(|frame| {
            if frame.width == 0
                || frame.height == 0
                || frame.pixels.len() < frame.width as usize * frame.height as usize * 4
            {
                return false;
            }
            let fits = |allocation: TexelRect| {
                frame.width <= allocation.width && frame.height <= allocation.height
            };
            let allocation = match previous_texels {
                // Steady state: same-size (or smaller) frames overwrite the
                // existing region. Keep the largest allocation as capacity, while
                // sampling only the current frame, so shrink/grow oscillation
                // never leaks atlas shelves.
                Some(allocation) if fits(allocation) => allocation,
                // A larger frame needs a new region; the old one goes back to the
                // atlas below. Grow by at least a quarter in each direction, so a
                // panel dragged wider re-allocates a handful of times instead of
                // once per pixel. If the atlas is exhausted (or the frame exceeds
                // `ImageAtlas::MAX_DIM`), fall back to the largest region we can
                // get and show the frame's top-left crop rather than freezing.
                previous => {
                    let max = schnellui::scene::ImageAtlas::MAX_DIM;
                    let (want_w, want_h) = match previous {
                        Some(old) => (
                            frame.width.max(old.width + old.width / 4),
                            frame.height.max(old.height + old.height / 4),
                        ),
                        None => (frame.width, frame.height),
                    };
                    let exact = (frame.width.min(max), frame.height.min(max));
                    let images = scene.images_mut();
                    match images
                        .reserve(want_w.min(max), want_h.min(max))
                        .or_else(|| images.reserve(exact.0, exact.1))
                        .or(previous)
                    {
                        Some(allocation) => allocation,
                        None => return false,
                    }
                }
            };
            let used = TexelRect {
                x: allocation.x,
                y: allocation.y,
                width: frame.width.min(allocation.width),
                height: frame.height.min(allocation.height),
            };
            if !scene
                .images_mut()
                .write_rect_shared(used, frame.pixels, frame.width)
            {
                return false;
            }
            let rect = node_rect(scene, id, display);
            let expected = Primitive::ImageQuad {
                rect,
                atlas_uv: Rect::new(
                    used.x as f32,
                    used.y as f32,
                    used.width as f32,
                    used.height as f32,
                ),
                tint: Color::WHITE,
            };
            let quad_matches = scene
                .paint(id)
                .and_then(|paint| paint.primitives.first())
                .is_some_and(|first| *first == expected);
            if !quad_matches {
                replace_dynamic_image_quad(runtime, scene, id, used, display);
            }
            if let Some(previous) = previous_texels.filter(|previous| *previous != allocation) {
                scene.images_mut().free(previous);
            }
            next_texels = Some(allocation);
            true
        });
        runtime.with(|rt| {
            if let Some(state) = rt.borrow_mut().dynamic_images.get_mut(id) {
                state.frame = Some(frame_source);
                if updated {
                    state.observed_revision = current_revision;
                    state.texels = next_texels;
                }
            }
        });
        if updated {
            scene.mark_dirty(id, DirtyFlags::PAINT);
        }
    }
    ids.clear();
    runtime.with(|rt| rt.borrow_mut().dynamic_image_scratch = ids);
}

/// Replaces a dynamic image's ordinary paint while retaining any tooltip and
/// interaction decorations appended after it. Dynamic images can begin as a
/// placeholder and receive their first atlas allocation after layout, so using
/// `push_image_quad` here would clear that retained tail and leave the tooltip's
/// primitive indices dangling.
fn replace_dynamic_image_quad(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    texels: TexelRect,
    display: Size,
) {
    let rect = node_rect(scene, id, display);
    let image = Primitive::ImageQuad {
        rect,
        atlas_uv: Rect::new(
            texels.x as f32,
            texels.y as f32,
            texels.width as f32,
            texels.height as f32,
        ),
        tint: Color::WHITE,
    };
    let tooltip = runtime.with(|rt| rt.borrow().hover_tooltips.get(id).copied());
    let mut adjusted_tooltip = None;
    let mut invalid_tooltip = false;
    {
        let paint = scene.paint_mut(id);
        if let Some(mut tooltip) = tooltip {
            let valid = tooltip.base_primitive_end <= paint.primitives.len()
                && tooltip.background >= tooltip.base_primitive_end
                && tooltip.background < paint.primitives.len()
                && tooltip.glyph_start > tooltip.background
                && tooltip.glyph_start <= tooltip.glyph_end
                && tooltip.glyph_end <= paint.primitives.len();
            if valid {
                let old_base_end = tooltip.base_primitive_end;
                paint
                    .primitives
                    .splice(..old_base_end, std::iter::once(image));
                let remap = |index: usize| index - old_base_end + 1;
                tooltip.base_primitive_end = 1;
                tooltip.background = remap(tooltip.background);
                tooltip.glyph_start = remap(tooltip.glyph_start);
                tooltip.glyph_end = remap(tooltip.glyph_end);
                adjusted_tooltip = Some(tooltip);
            } else {
                paint.primitives.clear();
                paint.primitives.push(image);
                invalid_tooltip = true;
            }
        } else {
            paint.primitives.clear();
            paint.primitives.push(image);
        }
    }
    runtime.with(|rt| {
        let mut rt = rt.borrow_mut();
        if let Some(tooltip) = adjusted_tooltip {
            rt.hover_tooltips.insert(id, tooltip);
        } else if invalid_tooltip {
            rt.hover_tooltips.remove(id);
            rt.tooltip_ids.retain(|tooltip| *tooltip != id);
        }
    });
}

/// Anchors every node's paint fragments to its computed [`LayoutBox`] origin
/// (SOUL §8.1 pass order — paint reads geometry *after* layout runs). Widgets emit
/// paint during `build`, before the first layout pass, so their primitives sit at a
/// provisional origin; once Taffy has written absolute rects this pass slides each
/// node's whole primitive set by the delta between its current min-origin and its
/// laid-out origin, preserving intra-node offsets (a button's label keeps its pad).
///
/// Driven by [`Scene::geometry_changed`], which the pass drains.
///
/// **Idempotent and zero-alloc in steady state:** after the first slide a node's
/// min-origin already equals its layout origin, so the delta is zero and nothing is
/// written — a clean re-frame touches no memory (Directive #1). Only nodes whose
/// layout rect actually moved get repositioned, and only the primitive `rect`
/// fields are mutated in place (no `Vec` growth).
pub fn reposition_paint(runtime: &Runtime, scene: &mut Scene) {
    // Only nodes whose geometry changed need anchoring, so the pass costs what moved
    // rather than the tree size. `reposition_node` may add entries (a re-emit that
    // writes geometry), so walk by index and re-read the length.
    let mut scroll_parents: SmallVec<[WidgetId; 8]> = SmallVec::new();
    // Tooltips are placed against the window (or the root's box), so a resize moves
    // them even where their own control stays put.
    let viewport_changed = crate::widgets::take_window_resized(runtime)
        | scene
            .root()
            .is_some_and(|root| scene.geometry_changed().contains(&root));
    let (has_panels, has_text_layouts, has_tooltips) = runtime.with(|rt| {
        let rt = rt.borrow();
        (
            !rt.panels.is_empty(),
            !rt.text_layouts.is_empty(),
            !rt.hover_tooltips.is_empty(),
        )
    });
    let mut i = 0;
    while i < scene.geometry_changed().len() {
        let id = scene.geometry_changed()[i];
        i += 1;
        reposition_node_with(
            runtime,
            scene,
            id,
            has_panels,
            has_text_layouts,
            has_tooltips,
        );
        // A scroll viewport's scrollbar is derived from its children's extent, so a
        // moved or resized child re-anchors the viewport once per pass.
        let Some(parent) = scene.node(id).and_then(|node| node.parent) else {
            continue;
        };
        if scene
            .node(parent)
            .is_some_and(|node| node.kind == WidgetKind::Scroll)
            && !scroll_parents.contains(&parent)
        {
            if scroll_parents.len() < scroll_parents.inline_size() {
                scroll_parents.push(parent);
            }
            reposition_node_with(
                runtime,
                scene,
                parent,
                has_panels,
                has_text_layouts,
                has_tooltips,
            );
        }
    }
    if viewport_changed {
        let mut i = 0;
        while let Some(id) = runtime.with(|rt| rt.borrow().tooltip_ids.get(i).copied()) {
            i += 1;
            if scene.node(id).is_some() {
                position_hover_tooltip(runtime, scene, id);
            }
        }
    }
    scene.clear_geometry_changed();
}

/// Re-emits text fields whose laid-out box no longer matches the box their
/// paint was emitted for. A field's build-time paint is sized to its intrinsic
/// width; a container that stretches it (a dialog's content column) gives it a
/// wider box, and the translate-only [`reposition_node`] cannot widen a frame.
/// Runs after layout and before [`reposition_paint`], over the nodes whose
/// geometry changed, so a settled frame does no work here.
pub fn fit_text_fields(
    runtime: &Runtime,
    scene: &mut Scene,
    shaper: &mut TextShaper,
    atlas: &mut GlyphAtlas,
) {
    let mut i = 0;
    while i < scene.geometry_changed().len() {
        let id = scene.geometry_changed()[i];
        i += 1;
        if scene.node(id).map(|n| n.kind) != Some(WidgetKind::TextInput) {
            continue;
        }
        let Some(rect) = scene
            .layout(id)
            .map(|b| b.rect)
            .filter(|r| r.width > 0.0 || r.height > 0.0)
        else {
            continue;
        };
        // The field's frame is its first primitive.
        let painted = scene.paint(id).and_then(|pd| match pd.primitives.first() {
            Some(Primitive::SolidRect { rect, .. }) => Some(*rect),
            _ => None,
        });
        let Some(scale) = runtime.with(|rt| rt.borrow().edits.get(id).map(|e| norm_scale(e.scale)))
        else {
            continue;
        };
        // Its glyph rows were rounded to device pixels where the paint was
        // emitted. A slide by a whole number of device pixels keeps them as a
        // fresh paint at the new place would round them; any other slide
        // rounds them anew from a different start, a device pixel off from
        // where the field paints them after its next edit or focus.
        let off_grid = |delta: f32| {
            let device = delta * scale;
            (device - device.round()).abs() > 0.01
        };
        if painted.is_none_or(|p| {
            (p.width - rect.width).abs() < 0.01
                && (p.height - rect.height).abs() < 0.01
                && !off_grid(rect.x - p.x)
                && !off_grid(rect.y - p.y)
        }) {
            continue;
        }
        // The emit lays hover, press and focus again itself. Doing it twice
        // would forget the records of the first set while its primitives stay
        // in the paint, and stack a second set over them.
        crate::widgets::text_edit::emit_text_input_paint(runtime, scene, shaper, atlas, id);
        scene.mark_dirty(id, DirtyFlags::PAINT);
    }
}

/// Slides a **single** node's paint fragments so their min-origin lands on that node's
/// laid-out [`LayoutBox`] origin (the per-node core of [`reposition_paint`], SOUL
/// §8.1). A no-op — and never a heap touch — when the node has no laid-out box yet
/// (mount, before the first layout pass), has no primitives, or is already anchored
/// (idempotent, the steady-state zero-alloc case, Directive #1). Only the primitive
/// `rect` fields are mutated in place. Exposed to [`run_dynamic_slots`] so a value-only
/// re-emit (which does not flag the layout channel, hence skips the frame's full
/// `reposition_paint`) can still anchor exactly the one node it touched.
pub fn reposition_node(runtime: &Runtime, scene: &mut Scene, id: WidgetId) {
    let (has_panels, has_text_layouts, has_tooltips) = runtime.with(|rt| {
        let rt = rt.borrow();
        (
            !rt.panels.is_empty(),
            !rt.text_layouts.is_empty(),
            !rt.hover_tooltips.is_empty(),
        )
    });
    reposition_node_with(
        runtime,
        scene,
        id,
        has_panels,
        has_text_layouts,
        has_tooltips,
    );
}

fn reposition_node_with(
    runtime: &Runtime,
    scene: &mut Scene,
    id: WidgetId,
    has_panels: bool,
    has_text_layouts: bool,
    has_tooltips: bool,
) {
    let Some(kind) = scene.node(id).map(|node| node.kind) else {
        return;
    };
    match kind {
        // Scrollbar geometry depends on both the final viewport and content extent.
        WidgetKind::Scroll => {
            if emit_scrollbar_paint(runtime, scene, id) {
                return;
            }
        }
        // A text area re-emits its paint into its final box after layout
        // (`reemit_moved_areas`), so the paint is already anchored. A slide by the
        // min-origin would also drag a frame pinned to a scrolled viewport back
        // to the area's top.
        // A spotlight layer paints in window space and is rewritten by
        // `update_spotlights`; sliding it to its layout origin would break it.
        WidgetKind::TextArea | WidgetKind::SpotlightLayer => return,
        // Dialog scrims and surfaces derive both origin and size from their final
        // layout boxes, so they own a post-layout re-emit rather than a translation.
        WidgetKind::DialogLayer | WidgetKind::Dialog => {
            if dialog::reposition(runtime, scene, id) {
                return;
            }
        }
        WidgetKind::RichText => {
            if runtime.with(|rt| rt.borrow().rich.contains_key(id)) {
                return;
            }
        }
        WidgetKind::Link => {
            if runtime.with(|rt| rt.borrow().rich_links.contains_key(id)) {
                return;
            }
        }
        WidgetKind::TerminalGrid if terminal_grid::contains(runtime, id) => return,
        _ => {}
    }
    // Content-sized panels derive their paint from their final child-driven box.
    if has_panels && panel::reposition(runtime, scene, id) {
        return;
    }
    // Wrapping/aligned text owns its own absolute positioning (SOUL §8.1):
    // `emit_wrapped_paint` emits its glyphs at final aligned coordinates, so a
    // min-origin slide here would collapse the per-line alignment offset. Skip it.
    if has_text_layouts
        && kind == WidgetKind::Text
        && runtime.with(|rt| rt.borrow().text_layouts.contains_key(id))
    {
        return;
    }
    let (target, lay_rect) = match scene.layout(id) {
        // A box squeezed to zero width or height (a heading in a window
        // shrunk to nothing) is laid out and still owns an origin. Only a box
        // empty on both axes can be one that was never laid out.
        Some(b) if b.rect.width > 0.0 || b.rect.height > 0.0 => (
            Point {
                x: b.rect.x,
                y: b.rect.y,
            },
            b.rect,
        ),
        _ => return,
    };
    // A filling slider learns its width from layout: it paints again at the laid-out box.
    if kind == WidgetKind::Slider
        && crate::widgets::resize_slider_paint(runtime, scene, id, lay_rect)
    {
        return;
    }
    // A Divider is a *width-spanning* hairline (SOUL §8.1): its build-time paint
    // carries a provisional zero width (a leaf cannot know its span before layout),
    // so the generic translate-only path below would keep it invisible. Anchor it by
    // overwriting its rect with the laid-out box instead, keeping the emitted
    // thickness as the height — idempotent, in-place, no heap touch (Directive #1).
    // v0 special case until paint can subscribe to geometry (§3.2 property tree).
    if kind == WidgetKind::Divider {
        // Read first: `paint_mut` marks the node paint-dirty, so take it only when
        // the hairline actually needs to change.
        let new = match scene.paint(id).and_then(|pd| pd.primitives.first()) {
            Some(Primitive::SolidRect { rect, .. }) => {
                // On a whole pixel: a hairline centred at half a pixel, as between a row's
                // text and its middle, spread over two rows at half strength and all but went.
                let new = Rect::new(lay_rect.x, lay_rect.y.round(), lay_rect.width, rect.height);
                (*rect != new).then_some(new)
            }
            _ => None,
        };
        if let Some(new) = new {
            if let Some(Primitive::SolidRect { rect, .. }) =
                scene.paint_mut(id).primitives.first_mut()
            {
                *rect = new;
            }
        }
        return;
    }
    let Some(pd) = scene.paint(id) else { return };
    if pd.primitives.is_empty() {
        return;
    }
    // Paint that records its box origin (text runs) slides by that origin, so
    // the ascent gap above the tallest glyph survives the move.
    if let Some(origin) = pd.origin {
        let (dx, dy) = (target.x - origin.x, target.y - origin.y);
        if dx.abs() >= 0.001 || dy.abs() >= 0.001 {
            let pd = scene.paint_mut(id);
            translate_primitives(&mut pd.primitives, dx, dy);
            pd.origin = Some(target);
        }
        if has_tooltips {
            position_hover_tooltip(runtime, scene, id);
        }
        if matches!(kind, WidgetKind::Tab | WidgetKind::ListItem) {
            selection::resize_tab_surface(runtime, scene, id);
        }
        return;
    }
    // Current min-origin of this node's ordinary primitives. A tooltip may sit
    // above/left of its target; exclude that overflow so revealing it never
    // changes the anchor used to position the widget itself.
    let primitive_end = ordinary_primitive_end(runtime, id, pd);
    let washes = super::interaction::decoration_washes(runtime, id);
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    for (index, prim) in pd.primitives[..primitive_end].iter().enumerate() {
        if washes.contains(&index) {
            continue;
        }
        let (px, py) = match *prim {
            Primitive::SolidRect { rect, .. } | Primitive::StrokeRect { rect, .. } => {
                (rect.x, rect.y)
            }
            Primitive::GlyphQuad { rect, .. } => (rect.x, rect.y),
            Primitive::ImageQuad { rect, .. } => (rect.x, rect.y),
            // A line's top-left bound is min(from,to) inset by half its stroke width,
            // so the stroke's extent is included when anchoring (SOUL §3.2).
            Primitive::Line {
                from, to, width, ..
            } => (
                from.x.min(to.x) - width * 0.5,
                from.y.min(to.y) - width * 0.5,
            ),
        };
        min_x = min_x.min(px);
        min_y = min_y.min(py);
    }
    let dx = target.x - min_x;
    let dy = target.y - min_y;
    if dx.abs() >= 0.001 || dy.abs() >= 0.001 {
        translate_primitives(&mut scene.paint_mut(id).primitives, dx, dy);
        // A text field's glyph rows were placed on whole device pixels when
        // it was painted. A move by a fractional amount keeps them there, or
        // the atlas is sampled between texel rows and the text smears.
        let field_scale = runtime.with(|rt| rt.borrow().edits.get(id).map(|e| e.scale));
        if let Some(scale) = field_scale {
            snap_glyph_rows(&mut scene.paint_mut(id).primitives, norm_scale(scale));
        }
    }
    position_hover_tooltip(runtime, scene, id);
    selection::resize_tab_surface(runtime, scene, id);
}

/// Rounds the top of every glyph quad to a whole device pixel at `scale`.
fn snap_glyph_rows(primitives: &mut [Primitive], scale: f32) {
    for prim in primitives {
        if let Primitive::GlyphQuad { rect, .. } = prim {
            rect.y = (rect.y * scale).round() / scale;
        }
    }
}

/// Slides every primitive by `(dx, dy)`.
fn translate_primitives(primitives: &mut [Primitive], dx: f32, dy: f32) {
    for prim in primitives {
        match prim {
            Primitive::SolidRect { rect, .. }
            | Primitive::StrokeRect { rect, .. }
            | Primitive::GlyphQuad { rect, .. }
            | Primitive::ImageQuad { rect, .. } => {
                rect.x += dx;
                rect.y += dy;
            }
            // Slide both endpoints so the whole segment moves with the node (§3.2).
            Primitive::Line { from, to, .. } => {
                from.x += dx;
                from.y += dy;
                to.x += dx;
                to.y += dy;
            }
        }
    }
}

/// Routes a click/activation to a widget's stored handler — the single inbound path
/// shared by pointer input and an AccessKit `Click` `ActionRequest` (SOUL §6.3).
/// Toggles a checkbox's own state (marking paint + a11y dirty) before firing its
/// `on_toggle`. Returns `true` if a target handler ran. A disabled widget is inert.
///
/// The handler is taken out of the registry before it runs, so user code (which may
/// re-enter to dispatch another widget) never executes under the registry borrow
/// (§3.1 discipline).
/// Fires a text input's submit handler, the way Enter submits a browser
/// form field. Returns `None` when `id` has no submit handler, so the key
/// falls through to the field's normal editing.
pub fn dispatch_submit(runtime: &Runtime, scene: &Scene, id: WidgetId) -> Option<bool> {
    let disabled = scene
        .a11y(id)
        .map(|a| StateFlags(a.state).contains(StateFlags::DISABLED))
        .unwrap_or(false);
    let mut cb = runtime.with(|rt| {
        rt.borrow_mut()
            .handlers
            .get_mut(id)
            .and_then(|h| h.submit.take())
    })?;
    if !disabled {
        cb();
    }
    runtime.with(|rt| {
        if let Some(h) = rt.borrow_mut().handlers.get_mut(id) {
            h.submit = Some(cb);
        }
    });
    Some(!disabled)
}

pub fn dispatch_click(runtime: &Runtime, scene: &mut Scene, id: WidgetId) -> bool {
    let Some(node) = scene.node(id) else {
        return false;
    };
    let kind = node.kind;
    let disabled = scene
        .a11y(id)
        .map(|a| StateFlags(a.state).contains(StateFlags::DISABLED))
        .unwrap_or(false);
    if disabled {
        return false;
    }
    match kind {
        // A link activates exactly like a button: fire the stored click handler
        // (SOUL §6.3 — no state of its own to toggle).
        WidgetKind::Button | WidgetKind::Link => {
            let cb = runtime.with(|rt| {
                rt.borrow_mut()
                    .handlers
                    .get_mut(id)
                    .and_then(|h| h.click.take())
            });
            let mut handled = false;
            if let Some(mut cb) = cb {
                cb();
                runtime.with(|rt| {
                    if let Some(h) = rt.borrow_mut().handlers.get_mut(id) {
                        h.click = Some(cb);
                    }
                });
                handled = true;
            }
            // A submit button asks its form to submit after its own handler ran.
            // Pointer, keyboard and AccessKit all arrive here (SOUL §6.3).
            let submits =
                runtime.with(|rt| rt.borrow().handlers.get(id).is_some_and(|h| h.submits_form));
            if submits {
                if let Some(form) = enclosing_form(scene, id) {
                    request_submit(runtime, form);
                    handled = true;
                }
            }
            handled
        }
        WidgetKind::Checkbox => {
            let new = {
                let a = scene.a11y_mut(id);
                let mut s = StateFlags(a.state);
                let now = !s.contains(StateFlags::CHECKED);
                if now {
                    s.insert(StateFlags::CHECKED);
                } else {
                    s.0 &= !StateFlags::CHECKED.0;
                }
                a.state = s.0;
                now
            };
            if new {
                let _ = clear_invalid_on_value(scene, id);
            }
            emit_checkbox_paint(runtime, scene, id, new);
            // The re-emit cleared the primitives; a hovered or focused checkbox keeps
            // its decorations.
            redecorate_after_refill(runtime, scene, id);
            scene.mark_dirty(id, DirtyFlags::PAINT);
            scene.mark_dirty(id, DirtyFlags::A11Y);
            let tog = runtime.with(|rt| {
                rt.borrow_mut()
                    .handlers
                    .get_mut(id)
                    .and_then(|h| h.toggle.take())
            });
            if let Some(mut t) = tog {
                t(new);
                runtime.with(|rt| {
                    if let Some(h) = rt.borrow_mut().handlers.get_mut(id) {
                        h.toggle = Some(t);
                    }
                });
            }
            true
        }
        // Basic-widget kinds (SOUL §8.1) dispatch through the hook in [`basic`] so
        // that module owns its widgets' toggle/select semantics end-to-end (§6.3).
        WidgetKind::Switch | WidgetKind::Radio => {
            basic::dispatch_click_basic(runtime, scene, id, kind)
        }
        // Selection kinds (tabs / list items) dispatch through the hook in
        // [`selection`] — sibling-exclusive selection, recolored in place (§6.3).
        WidgetKind::Tab | WidgetKind::ListItem => {
            selection::dispatch_click_selection(runtime, scene, id, kind)
        }
        // Dropdown kinds dispatch through the hook in [`selection`]: the trigger
        // fires its toggle handler (the host remounts with `open` flipped); an
        // option selects exclusively and mirrors its label into the trigger's
        // accessible value (§6.3).
        WidgetKind::Dropdown | WidgetKind::DropdownOption => {
            selection::dispatch_click_dropdown(runtime, scene, id, kind)
        }
        WidgetKind::TextInput
            if scene
                .a11y(id)
                .is_some_and(|a| Role::from_u16(a.role) == Role::ComboBox) =>
        {
            selection::dispatch_click_dropdown(runtime, scene, id, kind)
        }
        // Table kinds dispatch through the hook in [`table`]: a cell click bubbles
        // to its row; an AccessKit Click targets the row directly (§6.3).
        WidgetKind::TableRow | WidgetKind::TableCell => {
            table::dispatch_click_table(runtime, scene, id, kind)
        }
        // The dialog layer is returned by modal backdrop hit-testing. A
        // persistent layer still captures the pointer; it simply has no action.
        WidgetKind::DialogLayer => dialog::dispatch_backdrop(runtime, scene, id),
        // A press and release on a spotlight's dim backdrop dismisses its step.
        WidgetKind::SpotlightLayer => spotlight::dispatch_backdrop(runtime, id),
        // A drag source's handle (a column) clicks when a press on it ends
        // without a drag, if it was given a click handler.
        WidgetKind::Column => {
            let cb = runtime.with(|rt| {
                let mut rt = rt.borrow_mut();
                let handlers = rt.handlers.get_mut(id)?;
                handlers.drag_start.as_ref()?;
                handlers.click.take()
            });
            let Some(mut cb) = cb else {
                return false;
            };
            cb();
            runtime.with(|rt| {
                if let Some(h) = rt.borrow_mut().handlers.get_mut(id) {
                    h.click = Some(cb);
                }
            });
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod glyph_row_tests {
    use super::*;

    #[test]
    fn glyph_rows_land_on_whole_device_pixels() {
        let quad = |y: f32| Primitive::GlyphQuad {
            rect: Rect::new(3.25, y, 7.0, 9.0),
            atlas_uv: Rect::new(0.0, 0.0, 7.0, 9.0),
            color: Color::WHITE,
        };
        let mut primitives = [quad(202.5), quad(10.3)];
        snap_glyph_rows(&mut primitives, 1.0);
        let tops: Vec<f32> = primitives
            .iter()
            .map(|p| match p {
                Primitive::GlyphQuad { rect, .. } => rect.y,
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(tops, [203.0, 10.0]);
        let mut doubled = [quad(10.3)];
        snap_glyph_rows(&mut doubled, 2.0);
        assert!(matches!(doubled[0], Primitive::GlyphQuad { rect, .. } if rect.y == 10.5));
    }
}
