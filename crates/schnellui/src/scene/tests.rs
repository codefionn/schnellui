use crate::scene::*;

#[test]
fn rect_union_treats_empty_as_identity() {
    let a = Rect::ZERO;
    let b = Rect::new(10.0, 10.0, 5.0, 5.0);
    assert_eq!(a.union(&b), b);
    assert_eq!(b.union(&a), b);
}

#[test]
fn rect_union_and_intersect() {
    let a = Rect::new(0.0, 0.0, 10.0, 10.0);
    let b = Rect::new(5.0, 5.0, 10.0, 10.0);
    assert_eq!(a.union(&b), Rect::new(0.0, 0.0, 15.0, 15.0));
    assert_eq!(a.intersect(&b), Rect::new(5.0, 5.0, 5.0, 5.0));
    let c = Rect::new(100.0, 100.0, 1.0, 1.0);
    assert!(a.intersect(&c).is_empty());
}

#[test]
fn rect_contains() {
    let r = Rect::new(0.0, 0.0, 10.0, 10.0);
    assert!(r.contains(Point { x: 5.0, y: 5.0 }));
    assert!(!r.contains(Point { x: 10.0, y: 5.0 })); // half-open
}

#[test]
fn dirty_flags_orthogonal() {
    let mut d = DirtyFlags::NONE;
    d.insert(DirtyFlags::PAINT);
    assert!(d.contains(DirtyFlags::PAINT));
    assert!(!d.contains(DirtyFlags::LAYOUT));
    d.insert(DirtyFlags::A11Y);
    assert!(d.contains(DirtyFlags::A11Y));
    assert!(d.contains(DirtyFlags::PAINT));
}

#[test]
fn tree_insert_parents_and_marks_paint_dirty() {
    let mut s = Scene::new();
    let root = s.insert(WidgetKind::Column, None);
    s.set_root(root);
    let child = s.insert(WidgetKind::Text, Some(root));
    assert_eq!(s.node(root).unwrap().children.as_slice(), &[child]);
    s.set_layout(
        child,
        LayoutBox {
            rect: Rect::new(0.0, 0.0, 20.0, 8.0),
            content: Rect::ZERO,
        },
    );
    s.mark_dirty(child, DirtyFlags::PAINT);
    assert!(s.paint_dirty().contains(&child));
    s.clear_dirty();
    assert!(s.paint_dirty().is_empty());
    assert!(s.dirty_flags(child).is_empty());
}

#[test]
fn a11y_dirty_tracked_once() {
    let mut s = Scene::new();
    let n = s.insert(WidgetKind::Button, None);
    s.mark_dirty(n, DirtyFlags::A11Y);
    s.mark_dirty(n, DirtyFlags::A11Y);
    assert_eq!(s.a11y_dirty(), &[n]);
}

#[test]
fn visibility_change_invalidates_retained_renderer_traversal() {
    let mut scene = Scene::new();
    let terminal = scene.insert(WidgetKind::TerminalGrid, None);
    let visible_revision = scene.render_revision();

    scene.set_visible(terminal, false);
    let hidden_revision = scene.render_revision();
    assert_ne!(hidden_revision, visible_revision);

    scene.set_visible(terminal, false);
    assert_eq!(scene.render_revision(), hidden_revision);

    scene.set_visible(terminal, true);
    assert_ne!(scene.render_revision(), hidden_revision);
}

#[test]
fn fresh_scenes_have_distinct_renderer_cache_keys() {
    let first = Scene::new();
    let second = Scene::new();

    assert_eq!(first.render_revision(), second.render_revision());
    assert_ne!(first.render_key(), second.render_key());
}

#[test]
fn kind_container_classification() {
    assert!(WidgetKind::Column.is_container());
    assert!(!WidgetKind::Button.is_container());
}

// --- property-mutation channel routing (SOUL §3.2, §8.1) ---

/// A painted leaf under a root, with a layout box and one solid-rect fragment.
/// Returned already-clean (dirty channels reset) so tests start from a settled
/// frame — mount is the "first frame may allocate" phase (SOUL §4).
fn painted_node() -> (Scene, WidgetId, Rect) {
    let mut s = Scene::new();
    let root = s.insert(WidgetKind::Column, None);
    s.set_root(root);
    let n = s.insert(WidgetKind::Button, Some(root));
    let rect = Rect::new(4.0, 6.0, 20.0, 10.0);
    s.set_layout(
        n,
        LayoutBox {
            rect,
            content: Rect::ZERO,
        },
    );
    s.replace_primitives(
        n,
        [Primitive::SolidRect {
            rect,
            color: Color::WHITE,
            corner_radius: 0.0,
        }],
    );
    s.clear_dirty();
    (s, n, rect)
}

#[test]
fn set_color_dirties_paint_only() {
    let (mut s, n, _rect) = painted_node();
    s.set_color(n, Color::BLACK);
    let f = s.dirty_flags(n);
    assert!(f.contains(DirtyFlags::PAINT));
    assert!(!f.contains(DirtyFlags::LAYOUT), "color must not relayout");
    assert!(!f.contains(DirtyFlags::A11Y), "color is not semantic");
    assert!(s.layout_dirty().is_empty());
    assert!(s.a11y_dirty().is_empty());
    assert_eq!(s.paint_dirty(), &[n]);
}

#[test]
fn idempotent_set_color_stays_clean() {
    let (mut s, n, _rect) = painted_node();
    s.set_color(n, Color::WHITE); // already white → no-op, no paint dirt
    assert!(s.dirty_flags(n).is_empty());
    assert!(s.paint_dirty().is_empty());
}

#[test]
fn clean_frame_yields_no_paint_dirt() {
    let (mut s, n, _rect) = painted_node();
    // Settled: no mutation since the helper's clear_dirty.
    assert!(s.paint_dirty().is_empty());
    assert!(s.dirty_flags(n).is_empty());
    // A mutate → present → clear cycle returns to empty.
    s.set_color(n, Color::BLACK);
    assert!(!s.paint_dirty().is_empty());
    s.clear_dirty();
    assert!(s.paint_dirty().is_empty());
    assert!(s.a11y_dirty().is_empty());
    assert!(s.layout_dirty().is_empty());
}

#[test]
fn set_rect_marks_paint_only() {
    let (mut s, n, _old) = painted_node();
    let new = Rect::new(40.0, 6.0, 20.0, 10.0);
    s.set_rect(n, new);
    assert_eq!(s.layout(n).unwrap().rect, new);
    assert_eq!(s.paint_dirty(), &[n]);
    assert_eq!(
        s.geometry_changed(),
        &[n],
        "the move is tracked as geometry"
    );
    let f = s.dirty_flags(n);
    assert!(f.contains(DirtyFlags::PAINT));
    assert!(
        !f.contains(DirtyFlags::LAYOUT),
        "writing a rect is not a relayout"
    );
    assert!(s.layout_dirty().is_empty());
}

#[test]
fn set_layout_and_set_rect_share_the_geometry_contract() {
    let (mut s, n, old) = painted_node();
    let revision = s.render_revision();
    let key = s.render_key();
    let moved = Rect::new(40.0, 6.0, 20.0, 10.0);
    s.set_layout(
        n,
        LayoutBox {
            rect: moved,
            content: moved,
        },
    );
    assert!(s.dirty_flags(n).contains(DirtyFlags::PAINT));
    assert!(!s.dirty_flags(n).contains(DirtyFlags::LAYOUT));
    assert_eq!(s.paint_dirty(), &[n]);
    assert_eq!(s.geometry_changed(), &[n]);
    assert_eq!(s.render_revision(), revision, "geometry is not structural");
    assert_ne!(
        s.render_key(),
        key,
        "renderer caches must still see the move"
    );

    // An identical write is a no-op everywhere.
    s.clear_dirty();
    let key = s.render_key();
    s.set_layout(
        n,
        LayoutBox {
            rect: moved,
            content: moved,
        },
    );
    assert!(s.paint_dirty().is_empty());
    assert!(s.geometry_changed().is_empty());
    assert_eq!(s.render_key(), key);

    // set_rect records the node as well.
    s.set_rect(n, old);
    assert_eq!(s.geometry_changed(), &[n]);
}

#[test]
fn removed_node_leaves_the_geometry_list() {
    let (mut s, n, _) = painted_node();
    s.set_rect(n, Rect::new(1.0, 1.0, 5.0, 5.0));
    assert_eq!(s.geometry_changed(), &[n]);
    let _ = s.remove_subtree(n);
    assert!(s.geometry_changed().is_empty());
}

#[test]
fn set_a11y_value_dirties_a11y_only_no_pixels() {
    let (mut s, n, _rect) = painted_node();
    s.set_a11y_value(n, Some("42".to_string()));
    let f = s.dirty_flags(n);
    assert!(f.contains(DirtyFlags::A11Y));
    assert!(
        !f.contains(DirtyFlags::PAINT),
        "semantic value change paints nothing"
    );
    assert!(!f.contains(DirtyFlags::LAYOUT));
    assert_eq!(s.a11y_dirty(), &[n]);
    assert!(s.paint_dirty().is_empty());
    assert_eq!(s.a11y(n).unwrap().value.as_deref(), Some("42"));
}

#[test]
fn set_a11y_state_dirties_a11y_only() {
    let (mut s, n, _rect) = painted_node();
    s.set_a11y_state(n, 0b1);
    assert!(s.dirty_flags(n).contains(DirtyFlags::A11Y));
    assert!(!s.dirty_flags(n).contains(DirtyFlags::PAINT));
    assert_eq!(s.a11y_dirty(), &[n]);
    // Re-setting the same state is a no-op (stays out of the dirty set once).
    s.set_a11y_state(n, 0b1);
    assert_eq!(s.a11y_dirty(), &[n]);
}

#[test]
fn set_text_content_dirties_paint_and_a11y_not_layout() {
    let (mut s, n, _rect) = painted_node();
    s.set_text_content(n, "hello");
    let f = s.dirty_flags(n);
    assert!(f.contains(DirtyFlags::PAINT));
    assert!(f.contains(DirtyFlags::A11Y));
    assert!(
        !f.contains(DirtyFlags::LAYOUT),
        "label text: box unchanged (§8.1)"
    );
    assert!(s.layout_dirty().is_empty());
    assert_eq!(s.a11y_dirty(), &[n]);
    assert_eq!(s.paint_dirty(), &[n]);
    assert_eq!(s.a11y(n).unwrap().value.as_deref(), Some("hello"));
}

#[test]
fn content_leaf_kinds_are_not_containers() {
    for k in [
        WidgetKind::ProgressBar,
        WidgetKind::LoadingSpinner,
        WidgetKind::Switch,
        WidgetKind::Radio,
        WidgetKind::Divider,
        WidgetKind::Chart,
        WidgetKind::Link,
        WidgetKind::Badge,
        WidgetKind::Tab,
        WidgetKind::ListItem,
        WidgetKind::TableCell,
        WidgetKind::Dropdown,
        WidgetKind::DropdownOption,
    ] {
        assert!(
            !k.is_container(),
            "{k:?} is a content leaf, not a container"
        );
    }
    // TabBar/List/Table/TableRow are semantic containers (like Scroll):
    // geometry from children, a role of their own.
    assert!(WidgetKind::TabBar.is_container());
    assert!(WidgetKind::List.is_container());
    assert!(WidgetKind::Table.is_container());
    assert!(WidgetKind::TableRow.is_container());
}

/// `set_color` reaches a `Line` primitive's colour like it does rects/glyphs
/// (SOUL §3.2 — the line rides the quad family). Pure visual → paint-dirty only.
#[test]
fn set_color_updates_line_primitive() {
    let mut s = Scene::new();
    let root = s.insert(WidgetKind::Column, None);
    s.set_root(root);
    let n = s.insert(WidgetKind::Chart, Some(root));
    let rect = Rect::new(0.0, 0.0, 40.0, 40.0);
    s.set_layout(
        n,
        LayoutBox {
            rect,
            content: Rect::ZERO,
        },
    );
    s.replace_primitives(
        n,
        [Primitive::Line {
            from: Point { x: 0.0, y: 0.0 },
            to: Point { x: 40.0, y: 40.0 },
            width: 2.0,
            color: Color::WHITE,
        }],
    );
    s.clear_dirty();

    s.set_color(n, Color::BLACK);
    // colour actually changed on the line
    match s.paint(n).unwrap().primitives[0] {
        Primitive::Line { color, .. } => assert_eq!(color, Color::BLACK),
        ref p => panic!("expected a Line, got {p:?}"),
    }
    let f = s.dirty_flags(n);
    assert!(f.contains(DirtyFlags::PAINT));
    assert!(!f.contains(DirtyFlags::LAYOUT), "colour is not a relayout");
    assert!(!f.contains(DirtyFlags::A11Y));
    assert_eq!(s.paint_dirty(), &[n]);
}

// --- scroll offset: the v0 property-tree stand-in (SOUL §3.2/§8.1) ---

#[test]
fn scroll_offset_defaults_to_zero_and_roundtrips() {
    let (mut s, n, _rect) = painted_node();
    assert_eq!(s.scroll_offset(n), Point::default());
    let off = Point { x: 0.0, y: 12.0 };
    s.set_scroll_offset(n, off);
    assert_eq!(s.scroll_offset(n), off);
}

#[test]
fn set_scroll_offset_dirties_paint_and_the_viewport_transform_only() {
    let (mut s, n, _rect) = painted_node();
    s.set_scroll_offset(n, Point { x: 0.0, y: 20.0 });
    let f = s.dirty_flags(n);
    assert!(f.contains(DirtyFlags::PAINT));
    assert!(
        !f.contains(DirtyFlags::LAYOUT),
        "scroll never relayouts (SOUL §3.2/§8.1)"
    );
    assert!(s.layout_dirty().is_empty());
    assert_eq!(
        s.a11y_dirty(),
        &[n],
        "the viewport re-publishes its transform; descendants stay clean"
    );
    assert_eq!(s.paint_dirty(), &[n]);
}

#[test]
fn a_box_keeps_its_top_in_view_while_its_parent_shows() {
    let mut s = Scene::new();
    let list = s.insert(WidgetKind::Scroll, None);
    let row = s.insert(WidgetKind::Column, Some(list));
    let bar = s.insert(WidgetKind::Row, Some(row));
    let boxed = |y: f32, h: f32| {
        let rect = Rect::new(0.0, y, 200.0, h);
        LayoutBox {
            rect,
            content: rect,
        }
    };
    s.set_layout(list, boxed(50.0, 300.0));
    s.set_layout(row, boxed(40.0, 60.0));
    s.set_layout(bar, boxed(44.0, 28.0));
    s.set_top_in_view(bar);
    // the bar's top shows: it stays
    s.set_scroll_offset(list, Point { x: 0.0, y: -10.0 });
    s.keep_tops_in_view();
    assert_eq!(s.composite_properties(bar).translation.y, 0.0);
    // the list's edge cuts its top: it slides down to it
    s.set_scroll_offset(list, Point { x: 0.0, y: 10.0 });
    assert_eq!(s.composite_properties(bar).translation.y, 16.0);
    assert!(s.layout_dirty().is_empty(), "the shift never relayouts");
    // only a sliver of the row shows: the bar stops at the row's bottom
    s.set_scroll_offset(list, Point { x: 0.0, y: 45.0 });
    assert_eq!(s.composite_properties(bar).translation.y, 28.0);
    // the row is out of view: the bar goes back to its place
    s.set_scroll_offset(list, Point { x: 0.0, y: 60.0 });
    assert_eq!(s.composite_properties(bar).translation.y, 0.0);
}

#[test]
fn idempotent_set_scroll_offset_stays_clean() {
    let (mut s, n, _rect) = painted_node();
    let off = Point { x: 3.0, y: 7.0 };
    s.set_scroll_offset(n, off);
    s.clear_dirty();
    // same offset → no-op, no paint dirt.
    s.set_scroll_offset(n, off);
    assert!(s.dirty_flags(n).is_empty());
    assert!(s.paint_dirty().is_empty());
}

/// The soul made executable (SOUL §1, §4.1): the second identical re-render
/// cycle — mutate one property, read paint dirt, clear — allocates **nothing**.
/// Run with `cargo test -p schnellui --features count-allocations --lib
/// mutation_cycle_allocates_nothing`.
#[cfg(feature = "count-allocations")]
#[test]
fn mutation_cycle_allocates_nothing() {
    let (mut s, n, _rect) = painted_node();
    // Warm capacity; first cycle may allocate — the covenant measures the 2nd.
    s.set_color(n, Color::BLACK);
    let _ = s.paint_dirty();
    s.clear_dirty();

    let info = allocation_counter::measure(|| {
        // WHITE differs from the warmup's BLACK → exercises the full
        // change→mark_dirty→clear path.
        s.set_color(std::hint::black_box(n), std::hint::black_box(Color::WHITE));
        std::hint::black_box(s.paint_dirty());
        s.clear_dirty();
    });
    assert_eq!(info.count_total, 0, "allocs on steady-state re-render");
    assert_eq!(info.bytes_total, 0, "bytes on steady-state re-render");
}

/// The scroll path is a re-render row too (SOUL §4.1 `scroll` — literal zero):
/// the second offset mutation cycle mutates the map slot in place and allocates
/// **nothing**. The first set (which allocates the slot) is the warmup grow event
/// (§4), deliberately excluded from the measured cycle.
#[cfg(feature = "count-allocations")]
#[test]
fn scroll_offset_mutation_cycle_allocates_nothing() {
    let (mut s, n, _rect) = painted_node();
    // Warm capacity: the first set allocates the `scroll` map slot (grow, §4).
    s.set_scroll_offset(n, Point { x: 0.0, y: 10.0 });
    let _ = s.paint_dirty();
    s.clear_dirty();

    let info = allocation_counter::measure(|| {
        s.set_scroll_offset(
            std::hint::black_box(n),
            std::hint::black_box(Point { x: 0.0, y: 20.0 }),
        );
        std::hint::black_box(s.paint_dirty());
        s.clear_dirty();
    });
    assert_eq!(info.count_total, 0, "allocs on steady-state scroll");
    assert_eq!(info.bytes_total, 0, "bytes on steady-state scroll");
}

// --- image atlas (SOUL §3.2 — grow-only RGBA resource store) ---

#[test]
fn image_atlas_starts_empty_and_grows_on_first_insert() {
    let mut a = ImageAtlas::new_empty();
    assert!(a.is_empty());
    assert_eq!(a.pixels().len(), 0);
    assert_eq!(a.revision(), 0);

    let px = vec![0xffu8; 8 * 4 * 4];
    let r = a.insert(8, 4, &px).expect("first insert grows the store");
    assert!(!a.is_empty());
    assert_eq!((r.x, r.y, r.width, r.height), (0, 0, 8, 4));
    assert!(a.revision() > 0, "insert bumps the revision");
    // the pixels landed at the packed rect
    let stride = a.width() as usize * 4;
    assert_eq!(a.pixels()[0], 0xff);
    assert_eq!(a.pixels()[3 * stride + 8 * 4 - 1], 0xff);
    // just outside the rect stays cleared
    assert_eq!(a.pixels()[8 * 4], 0x00);
}

#[test]
fn image_atlas_packs_side_by_side_and_rejects_bad_input() {
    let mut a = ImageAtlas::new_empty();
    let px = vec![0x80u8; 16 * 16 * 4];
    let r1 = a.insert(16, 16, &px).unwrap();
    let r2 = a.insert(16, 16, &px).unwrap();
    assert_ne!((r1.x, r1.y), (r2.x, r2.y), "distinct slots");
    // short pixel buffer / zero dims / oversized are rejected
    assert!(a.insert(16, 16, &px[..10]).is_none());
    assert!(a.insert(0, 4, &px).is_none());
    assert!(a.insert(ImageAtlas::MAX_DIM + 1, 1, &[0u8; 8]).is_none());
}

#[test]
fn image_atlas_grow_preserves_content_and_bumps_revision() {
    let mut a = ImageAtlas::new_empty();
    // fill a whole 256-wide shelf so the next insert must grow
    let wide = vec![0xaau8; 256 * 256 * 4];
    let r1 = a.insert(256, 256, &wide).unwrap();
    let (w0, rev0) = (a.width(), a.revision());
    let px = vec![0x55u8; 64 * 64 * 4];
    let r2 = a.insert(64, 64, &px).unwrap();
    assert!(
        a.width() > w0 || a.height() > 256,
        "backing store grew to fit"
    );
    assert!(a.revision() > rev0);
    // old content survived the re-stride at its original texel rect
    let stride = a.width() as usize * 4;
    let old = (r1.y as usize + 10) * stride + (r1.x as usize + 10) * 4;
    assert_eq!(a.pixels()[old], 0xaa);
    let new = (r2.y as usize + 1) * stride + (r2.x as usize + 1) * 4;
    assert_eq!(a.pixels()[new], 0x55);
}

/// The async image pipeline's atlas half (SOUL §8.1): `reserve` hands out a
/// zeroed rect without bumping the revision (nothing visible changed), and a
/// later `write_rect` lands the pixels exactly there and bumps it.
#[test]
fn image_atlas_reserve_then_write_rect_lands_pixels() {
    let mut a = ImageAtlas::new_empty();
    let r = a.reserve(8, 4).expect("reserve grows the store");
    let rev_grow = a.revision();
    assert!(rev_grow > 0, "the first reserve grew (re-stride ⇒ bump)");
    assert!(a.reserve(8, 4).is_some());
    assert_eq!(
        a.revision(),
        rev_grow,
        "a pure reservation changes no texels"
    );
    // the reserved region is transparent until the pixels land
    let stride = a.width() as usize * 4;
    let idx = r.y as usize * stride + r.x as usize * 4;
    assert_eq!(a.pixels()[idx], 0);

    let px = vec![0xcdu8; 8 * 4 * 4];
    assert!(a.write_rect(r, &px));
    assert!(a.revision() > rev_grow, "write bumps the revision");
    assert_eq!(a.pixels()[idx], 0xcd);
    assert_eq!(
        a.pixels()[(r.y as usize + 3) * stride + (r.x as usize + 7) * 4 + 3],
        0xcd
    );

    // short pixels / out-of-bounds rects write nothing
    assert!(!a.write_rect(r, &px[..10]));
    let oob = TexelRect {
        x: a.width(),
        y: 0,
        width: 8,
        height: 4,
    };
    assert!(!a.write_rect(oob, &px));
}

#[test]
fn image_atlas_tracks_the_union_of_incremental_pixel_writes() {
    let mut atlas = ImageAtlas::new_empty();
    let first = atlas.reserve(8, 8).unwrap();
    // Initial growth changes the whole backing texture.
    assert_eq!(
        atlas.take_dirty(),
        Some(TexelRect {
            x: 0,
            y: 0,
            width: 256,
            height: 256,
        })
    );
    assert!(atlas.write_rect(first, &[0xff; 8 * 8 * 4]));
    let second = atlas.reserve(4, 4).unwrap();
    assert!(atlas.write_rect(second, &[0x80; 4 * 4 * 4]));

    assert_eq!(
        atlas.take_dirty(),
        Some(TexelRect {
            x: first.x.min(second.x),
            y: first.y.min(second.y),
            width: first
                .x
                .saturating_add(first.width)
                .max(second.x.saturating_add(second.width))
                - first.x.min(second.x),
            height: first
                .y
                .saturating_add(first.height)
                .max(second.y.saturating_add(second.height))
                - first.y.min(second.y),
        })
    );
    assert_eq!(atlas.take_dirty(), None);
}

#[test]
fn image_atlas_cached_resources_share_one_allocation() {
    let mut atlas = ImageAtlas::new_empty();
    let key = ImageCacheKey::new("test-icons", "home", "outlined", 24, 24);
    let (first, allocated) = atlas
        .reserve_cached(key.clone(), 24, 24)
        .expect("first cached reservation");
    assert!(allocated);
    let revision = atlas.revision();

    let (second, allocated) = atlas.reserve_cached(key, 24, 24).expect("cached lookup");
    assert!(!allocated, "equal resource must not reserve twice");
    assert_eq!(first, second);
    assert_eq!(atlas.cached_len(), 1);
    assert_eq!(
        atlas.revision(),
        revision,
        "a cache hit changes neither pixels nor GPU revision"
    );

    let other = ImageCacheKey::new("test-icons", "home", "outlined", 24, 24).with_format(1);
    let (third, allocated) = atlas
        .reserve_cached(other, 24, 24)
        .expect("different pixel representation");
    assert!(allocated);
    assert_ne!(first, third);
    assert_eq!(atlas.cached_len(), 2);
}

/// `set_color` reaches an `ImageQuad`'s tint like it does the other primitive
/// colours (SOUL §3.2). Pure visual → paint-dirty only.
#[test]
fn image_atlas_reuses_freed_regions_cleared() {
    let mut a = ImageAtlas::new_empty();
    let px = vec![0xffu8; 100 * 100 * 4];
    let first = a.insert(100, 100, &px).unwrap();
    let second = a.insert(100, 100, &px).unwrap();
    let size = (a.width(), a.height());
    a.free(first);
    assert_eq!(a.free_texels(), 100 * 100);
    let stride = a.width() as usize * 4;
    let at = (first.y as usize + 50) * stride + (first.x as usize + 50) * 4;
    assert_eq!(a.pixels()[at], 0, "a freed region is cleared");
    assert_eq!(a.delta_since(a.revision() - 1), ImageDelta::Rect(first));
    // The same size lands in the freed region, so the atlas does not grow
    // however often a widget remounts.
    for _ in 0..100 {
        let again = a.insert(100, 100, &px).unwrap();
        assert_eq!(again, first);
        a.free(again);
    }
    assert_eq!((a.width(), a.height()), size);
    assert_ne!(a.insert(100, 100, &px).unwrap(), second);
    assert_eq!(a.free_texels(), 0);
}

#[test]
fn image_atlas_splits_freed_regions_and_merges_them_back() {
    let mut a = ImageAtlas::new_empty();
    let big = a.insert(64, 64, &vec![1u8; 64 * 64 * 4]).unwrap();
    a.free(big);
    let small = a.reserve(16, 8).unwrap();
    assert_eq!((small.x, small.y), (big.x, big.y));
    assert_eq!(a.free_texels(), 64 * 64 - 16 * 8);
    let rest = a.reserve(48, 8).unwrap();
    assert_eq!((rest.x, rest.y), (big.x + 16, big.y));
    a.free(small);
    a.free(rest);
    assert_eq!(a.free_texels(), 64 * 64);
    assert_eq!(a.reserve(64, 64).unwrap(), big);
}

#[test]
fn image_atlas_free_drops_cache_entries_and_ignores_foreign_rects() {
    let mut a = ImageAtlas::new_empty();
    let key = ImageCacheKey::new("test", "icon", "", 8, 8);
    let (rect, _) = a
        .insert_cached(key.clone(), 8, 8, &[7u8; 8 * 8 * 4])
        .unwrap();
    a.free(rect);
    assert_eq!(a.cached(&key), None);
    let outside = TexelRect {
        x: a.width(),
        y: 0,
        width: 4,
        height: 4,
    };
    a.free(outside);
    assert_eq!(a.free_texels(), 8 * 8);
}

#[test]
fn set_color_updates_image_quad_tint() {
    let mut s = Scene::new();
    let n = s.insert(WidgetKind::Image, None);
    s.set_root(n);
    let rect = Rect::new(0.0, 0.0, 32.0, 32.0);
    s.set_layout(
        n,
        LayoutBox {
            rect,
            content: Rect::ZERO,
        },
    );
    s.replace_primitives(
        n,
        [Primitive::ImageQuad {
            rect,
            atlas_uv: Rect::new(0.0, 0.0, 32.0, 32.0),
            tint: Color::WHITE,
        }],
    );
    s.clear_dirty();
    s.set_color(n, Color::rgb(0xff, 0x00, 0x00));
    match s.paint(n).unwrap().primitives[0] {
        Primitive::ImageQuad { tint, .. } => assert_eq!(tint, Color::rgb(0xff, 0x00, 0x00)),
        ref p => panic!("expected an ImageQuad, got {p:?}"),
    }
    assert!(s.dirty_flags(n).contains(DirtyFlags::PAINT));
    assert!(!s.dirty_flags(n).contains(DirtyFlags::LAYOUT));
}

#[test]
fn component_refs_resolve_per_mount_and_clear_with_their_node() {
    let reference = ComponentRef::new();
    let mut scene = Scene::new();
    let node = scene.insert(WidgetKind::Text, None);

    scene.set_component_ref(node, reference);
    assert_eq!(scene.resolve_ref(reference), Some(node));
    assert_eq!(scene.component_ref(node), Some(reference));

    let _ = scene.remove_subtree(node);
    assert_eq!(scene.resolve_ref(reference), None);
    assert_eq!(scene.component_ref(node), None);
}

#[test]
fn preorder_is_parent_first_and_preserves_sibling_order() {
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Column, None);
    scene.set_root(root);
    let first = scene.insert(WidgetKind::Text, Some(root));
    let branch = scene.insert(WidgetKind::Row, Some(root));
    let nested = scene.insert(WidgetKind::Button, Some(branch));
    let last = scene.insert(WidgetKind::TextInput, Some(root));

    assert_eq!(
        scene.preorder().collect::<Vec<_>>(),
        vec![root, first, branch, nested, last]
    );
}

#[test]
fn preorder_handles_deep_trees_without_recursion() {
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Column, None);
    scene.set_root(root);
    let mut parent = root;
    for _ in 0..20_000 {
        parent = scene.insert(WidgetKind::Column, Some(parent));
    }

    assert_eq!(scene.preorder().count(), 20_001);
}

#[test]
fn remove_subtree_reports_position_and_keeps_siblings() {
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Column, None);
    scene.set_root(root);
    let first = scene.insert(WidgetKind::Text, Some(root));
    let branch = scene.insert(WidgetKind::Row, Some(root));
    let nested = scene.insert(WidgetKind::Button, Some(branch));
    let last = scene.insert(WidgetKind::TextInput, Some(root));

    let removed = scene.remove_subtree(branch).unwrap();

    assert_eq!(removed.parent, Some(root));
    assert_eq!(removed.child_index, 1);
    assert_eq!(removed.nodes, vec![branch, nested]);
    assert_eq!(scene.node(root).unwrap().children.as_slice(), [first, last]);
    assert!(scene.node(branch).is_none());
    assert!(scene.node(nested).is_none());
}

/// A parent with `siblings` leaf children plus one branch of exactly `branch`
/// nodes (a root, 99 children, the rest as grandchildren), every node laid out so
/// each sits in the paint-dirty queue. Returns `(scene, branch root)`.
fn wide_scene_with_branch(siblings: usize, branch: usize) -> (Scene, WidgetId) {
    let mut scene = Scene::new();
    let top = scene.insert(WidgetKind::Column, None);
    scene.set_root(top);
    for _ in 0..siblings {
        scene.insert(WidgetKind::Text, Some(top));
    }
    let root = scene.insert(WidgetKind::Column, Some(top));
    let mids: Vec<_> = (0..99)
        .map(|_| scene.insert(WidgetKind::Column, Some(root)))
        .collect();
    for i in 0..branch - 100 {
        scene.insert(WidgetKind::Text, Some(mids[i % mids.len()]));
    }
    let nodes = scene.subtree_nodes(root);
    assert_eq!(nodes.len(), branch);
    for (i, &id) in nodes.iter().enumerate() {
        scene.set_rect(id, Rect::new(0.0, i as f32, 10.0, 1.0));
    }
    (scene, root)
}

#[test]
fn removing_a_large_subtree_is_linear_in_its_size() {
    let work_for = |branch: usize| {
        let (mut scene, root) = wide_scene_with_branch(1_000, branch);
        let before = scene.removal_work();
        let removed = scene.remove_subtree(root).unwrap();
        assert_eq!(removed.nodes.len(), branch);
        assert!(scene
            .paint_dirty()
            .iter()
            .all(|id| scene.node(*id).is_some()));
        scene.removal_work() - before
    };
    let small = work_for(1_000);
    let large = work_for(10_000);
    // Per removed node: the root's 1000 siblings are scanned once, plus one pass
    // over each dirty queue. The old per-node retain was ~10_000 x 10_000.
    assert!(large < 10_000 * 8, "10k subtree cost {large} work units");
    let (small_per, large_per) = (small as f64 / 1_000.0, large as f64 / 10_000.0);
    assert!(
        large_per <= small_per,
        "per-node cost grew with subtree size: {small_per} -> {large_per}"
    );
}

#[test]
fn set_child_order_only_bumps_the_revision_when_something_moves() {
    let mut scene = Scene::new();
    let parent = scene.insert(WidgetKind::Column, None);
    scene.set_root(parent);
    let kids: Vec<_> = (0..5)
        .map(|_| scene.insert(WidgetKind::Text, Some(parent)))
        .collect();

    let revision = scene.render_revision();
    assert!(!scene.set_child_order(parent, &kids));
    assert_eq!(scene.render_revision(), revision, "same order is a no-op");
    scene.move_child_to_index(parent, kids[2], 2);
    scene.move_child_to_index(parent, kids[4], 99);
    assert_eq!(
        scene.render_revision(),
        revision,
        "in-place moves are no-ops"
    );

    let reordered = [kids[4], kids[0], kids[1], kids[2], kids[3]];
    assert!(scene.set_child_order(parent, &reordered));
    assert_eq!(
        scene.render_revision(),
        revision + 1,
        "one bump for the pass"
    );
    assert_eq!(scene.node(parent).unwrap().children.as_slice(), &reordered);

    // Unknown and repeated ids are ignored; omitted children keep their place last.
    let stranger = scene.insert(WidgetKind::Text, None);
    let revision = scene.render_revision();
    assert!(scene.set_child_order(parent, &[kids[3], stranger, kids[3], kids[2]]));
    assert_eq!(
        scene.node(parent).unwrap().children.as_slice(),
        &[kids[3], kids[2], kids[4], kids[0], kids[1]]
    );
    assert_eq!(scene.render_revision(), revision + 1);
}

#[test]
fn child_hit_candidates_follow_geometry_and_child_order() {
    let mut scene = Scene::new();
    let parent = scene.insert(WidgetKind::Column, None);
    scene.set_root(parent);
    scene.set_rect(parent, Rect::new(0.0, 0.0, 100.0, 1000.0));
    let kids: Vec<_> = (0..50)
        .map(|i| {
            let kid = scene.insert(WidgetKind::Text, Some(parent));
            scene.set_rect(kid, Rect::new(0.0, i as f32 * 20.0, 100.0, 20.0));
            kid
        })
        .collect();
    let at = |scene: &Scene, y: f32| {
        let mut out = smallvec::SmallVec::new();
        assert!(scene.child_hit_candidates(parent, Point { x: 10.0, y }, &mut out));
        out.into_vec()
    };
    assert_eq!(at(&scene, 205.0), vec![kids[10]]);
    assert_eq!(at(&scene, 2000.0), Vec::<WidgetId>::new());

    // Overlapping rows come back top-most (last child) first.
    scene.set_rect(kids[3], Rect::new(0.0, 200.0, 100.0, 40.0));
    assert_eq!(at(&scene, 205.0), vec![kids[10], kids[3]]);

    // A move after the index was built is picked up; a removal drops the child.
    scene.set_rect(kids[10], Rect::new(0.0, 1500.0, 100.0, 20.0));
    assert_eq!(at(&scene, 205.0), vec![kids[3]]);
    assert_eq!(at(&scene, 1505.0), vec![kids[10]]);
    scene.remove_subtree(kids[10]);
    assert!(at(&scene, 1505.0).is_empty());
    assert_eq!(scene.subtree_bounds(parent).y, 0.0);
}

#[test]
fn overlays_iterates_only_overlay_roots() {
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Stack, None);
    scene.set_root(root);
    let plain = scene.insert(WidgetKind::Text, Some(root));
    let layer = scene.insert(WidgetKind::Column, Some(root));
    scene.set_overlay(layer);
    assert_eq!(scene.overlays().collect::<Vec<_>>(), vec![layer]);
    let _ = scene.remove_subtree(layer);
    assert_eq!(scene.overlays().count(), 0);
    assert!(scene.node(plain).is_some());
}

#[test]
fn overlays_iterates_dense_list_across_removals() {
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Column, None);
    scene.set_root(root);
    let a = scene.insert(WidgetKind::Column, Some(root));
    let b = scene.insert(WidgetKind::Column, Some(root));
    let c = scene.insert(WidgetKind::Column, Some(root));
    scene.set_overlay(a);
    scene.set_overlay_level(b, 3);
    scene.set_overlay(c);
    scene.set_overlay(a); // re-flagging must not duplicate
    let mut got: Vec<_> = scene.overlays().collect();
    got.sort();
    let mut want = vec![a, b, c];
    want.sort();
    assert_eq!(got, want);
    scene.remove_subtree(a);
    let mut got: Vec<_> = scene.overlays().collect();
    got.sort();
    let mut want = vec![b, c];
    want.sort();
    assert_eq!(got, want);
    scene.remove_subtree(c);
    assert_eq!(scene.overlays().collect::<Vec<_>>(), vec![b]);
    scene.remove_subtree(b);
    assert_eq!(scene.overlays().count(), 0);
}

#[test]
fn composited_geometry_resolves_nested_properties_and_scroll() {
    use crate::scene::CompositeProperties;
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Scroll, None);
    scene.set_root(root);
    scene.set_rect(root, Rect::new(0.0, 0.0, 100.0, 100.0));
    scene.set_composite_properties(
        root,
        CompositeProperties {
            translation: Point { x: 20.0, y: 10.0 },
            clip: None,
            ..Default::default()
        },
    );
    scene.set_scroll_offset(root, Point { x: 0.0, y: 30.0 });
    let child = scene.insert(WidgetKind::Column, Some(root));
    scene.set_rect(child, Rect::new(0.0, 40.0, 100.0, 100.0));
    scene.set_composite_properties(
        child,
        CompositeProperties {
            translation: Point { x: 5.0, y: 2.0 },
            clip: Some(Rect::new(0.0, 40.0, 50.0, 20.0)),
            ..Default::default()
        },
    );
    assert_eq!(scene.composited_offset(child), Point { x: 25.0, y: -18.0 });
    assert_eq!(
        scene.composited_rect(child),
        Rect::new(25.0, 22.0, 50.0, 20.0)
    );
    let key = scene.render_key();
    scene.clear_dirty();
    scene.set_composite_properties(child, scene.composite_properties(child));
    assert_eq!(scene.render_key(), key);
    assert!(scene.paint_dirty().is_empty());
    assert!(scene.layout_dirty().is_empty());
}

#[test]
fn a_viewport_squeezed_to_nothing_clips_all_but_an_unlaid_one_does_not() {
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Scroll, None);
    scene.set_root(root);
    let child = scene.insert(WidgetKind::Column, Some(root));
    scene.set_rect(child, Rect::new(0.0, 0.0, 50.0, 50.0));
    // Not laid out yet: no clip to apply.
    assert_eq!(
        scene.composited_rect(child),
        Rect::new(0.0, 0.0, 50.0, 50.0)
    );
    // Laid out, but squeezed to zero height: nothing of the content shows.
    scene.set_rect(root, Rect::new(0.0, 10.0, 100.0, 0.0));
    assert!(scene.composited_rect(child).is_empty());
    assert!(scene.composite_context(child).1.is_empty());
    scene.set_rect(root, Rect::new(0.0, 10.0, 100.0, 20.0));
    assert_eq!(
        scene.composited_rect(child),
        Rect::new(0.0, 10.0, 50.0, 20.0)
    );
}

#[test]
fn translated_child_invalidates_cached_subtree_and_hit_index() {
    use crate::scene::CompositeProperties;
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Stack, None);
    scene.set_root(root);
    let mut children = Vec::new();
    for i in 0..20 {
        let child = scene.insert(WidgetKind::Column, Some(root));
        scene.set_rect(child, Rect::new(0.0, i as f32 * 10.0, 10.0, 10.0));
        children.push(child);
    }
    let mut candidates = smallvec::SmallVec::new();
    assert!(scene.child_hit_candidates(root, Point { x: 5.0, y: 5.0 }, &mut candidates));
    assert!(candidates.contains(&children[0]));
    scene.set_composite_properties(
        children[0],
        CompositeProperties {
            translation: Point { x: 200.0, y: 0.0 },
            clip: None,
            ..Default::default()
        },
    );
    assert_eq!(scene.subtree_bounds(root).right(), 210.0);
    candidates.clear();
    assert!(scene.child_hit_candidates(root, Point { x: 205.0, y: 5.0 }, &mut candidates));
    assert!(candidates.contains(&children[0]));
    candidates.clear();
    scene.child_hit_candidates(root, Point { x: 5.0, y: 5.0 }, &mut candidates);
    assert!(!candidates.contains(&children[0]));
}

#[test]
#[allow(clippy::single_range_in_vec_init)]
fn paint_range_mut_records_ranges_until_an_untracked_write() {
    let mut scene = Scene::new();
    let id = scene.insert(WidgetKind::TerminalGrid, None);
    let quad = |x: f32| Primitive::SolidRect {
        rect: Rect::new(x, 0.0, 1.0, 1.0),
        color: Color::BLACK,
        corner_radius: 0.0,
    };
    scene.replace_primitives(id, (0..8).map(|i| quad(i as f32)));
    scene.clear_dirty();
    assert_eq!(
        scene.paint_dirty_ranges(id),
        None,
        "clean node has no ranges"
    );

    scene.paint_range_mut(id, 2..4)[0] = quad(20.0);
    scene.paint_range_mut(id, 6..7)[0] = quad(60.0);
    assert!(scene.dirty_flags(id).contains(DirtyFlags::PAINT));
    assert_eq!(scene.paint_dirty_ranges(id), Some(&[2..4, 6..7][..]));
    assert_eq!(scene.paint_dirty().len(), 1);

    // Any untracked paint write makes the node dirty as a whole.
    scene.set_color(id, Color::WHITE);
    assert_eq!(scene.paint_dirty_ranges(id), None);
    scene.clear_dirty();

    // A node already paint-dirty through another path stays whole.
    scene.mark_dirty(id, DirtyFlags::PAINT);
    scene.paint_range_mut(id, 0..1)[0] = quad(0.5);
    assert_eq!(scene.paint_dirty_ranges(id), None);
    scene.clear_dirty();

    // After a clear the next ranged write starts a fresh list.
    scene.paint_range_mut(id, 1..2)[0] = quad(1.5);
    assert_eq!(scene.paint_dirty_ranges(id), Some(&[1..2][..]));
}

/// A tail control whose box sits inside a frame clip escapes it even when its
/// height does not survive the round trip through its far edge in f32.
#[test]
fn a_tail_overlay_inside_a_sparing_frame_clip_escapes_it_and_one_outside_does_not() {
    use crate::scene::CompositeProperties;
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Column, None);
    scene.set_root(root);
    let frame = scene.insert(WidgetKind::Column, Some(root));
    scene.set_composite_properties(
        frame,
        CompositeProperties {
            clip: Some(Rect::new(519.0, 145.0, 368.0, 280.0)),
            clip_spares_overlays: true,
            ..Default::default()
        },
    );
    let inside = scene.insert(WidgetKind::Button, Some(frame));
    let outside = scene.insert(WidgetKind::Button, Some(frame));
    let popup = scene.insert(WidgetKind::Column, Some(frame));
    scene.set_rect(inside, Rect::new(834.0, 162.0, 36.0, 43.397_655));
    scene.set_rect(outside, Rect::new(834.0, 500.0, 36.0, 40.0));
    for id in [inside, outside, popup] {
        scene.set_overlay_level(id, 5);
    }
    scene.set_overlay_tail(inside);
    scene.set_overlay_tail(outside);
    assert!(scene.overlay_spares_frame_clips(inside));
    assert!(!scene.overlay_spares_frame_clips(outside));
    assert!(scene.overlay_spares_frame_clips(popup));
    assert!(scene.composited_rect(outside).is_empty());
    assert!(!scene.composited_rect(inside).is_empty());
}

/// A tooltip host that its scroll viewport shows whole paints its tail past
/// the viewport; one the viewport cuts stays clipped with it.
#[test]
fn a_tail_overlay_whole_inside_a_scroll_viewport_escapes_its_clip() {
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Column, None);
    scene.set_root(root);
    let list = scene.insert(WidgetKind::Scroll, Some(root));
    scene.set_rect(list, Rect::new(0.0, 100.0, 80.0, 200.0));
    let whole = scene.insert(WidgetKind::Button, Some(list));
    let cut = scene.insert(WidgetKind::Button, Some(list));
    let popup = scene.insert(WidgetKind::Column, Some(list));
    scene.set_rect(whole, Rect::new(12.0, 110.0, 44.0, 44.0));
    scene.set_rect(cut, Rect::new(12.0, 280.0, 44.0, 44.0));
    scene.set_rect(popup, Rect::new(12.0, 110.0, 44.0, 44.0));
    for id in [whole, cut, popup] {
        scene.set_overlay_level(id, 5);
    }
    scene.set_overlay_tail(whole);
    scene.set_overlay_tail(cut);
    let viewport = Rect::new(0.0, 100.0, 80.0, 200.0);
    assert!(scene.overlay_inherited_context(whole).1.width > 1000.0);
    assert_eq!(scene.overlay_inherited_context(cut).1, viewport);
    assert_eq!(scene.overlay_inherited_context(popup).1, viewport);
}

#[test]
fn writes_to_a_removed_node_are_dropped_after_its_slot_is_reused() {
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Column, None);
    scene.set_root(root);
    let old = scene.insert(WidgetKind::Text, Some(root));
    let _ = scene.remove_subtree(old);
    scene.clear_dirty();
    // The slot of `old` goes to a new node, whose newer id fills the columns.
    let new = scene.insert(WidgetKind::Text, Some(root));
    scene.mark_dirty(new, DirtyFlags::PAINT);
    scene.set_a11y_value(new, Some("new".into()));

    scene.mark_dirty(old, DirtyFlags::ALL);
    scene.paint_mut(old).primitives.clear();
    scene.a11y_mut(old).name = Some("old".into());
    scene.a11y_text_mut(old).value = Some("old".into());
    scene.replace_primitives(old, []);
    scene.set_a11y_name(old, Some("old".into()));
    scene.set_a11y_value(old, Some("old".into()));
    scene.set_a11y_value_i64(old, 7);
    scene.set_a11y_state(old, 1);
    scene.set_text_content(old, "old");

    assert!(scene.dirty_flags(old).is_empty());
    assert_eq!(
        scene.a11y(new).and_then(|a| a.value.as_deref()),
        Some("new")
    );
    assert_eq!(scene.a11y(new).and_then(|a| a.name.as_deref()), None);
}

#[test]
fn writes_to_a_removed_node_leave_no_entries() {
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Column, None);
    scene.set_root(root);
    let old = scene.insert(WidgetKind::Text, Some(root));
    let _ = scene.remove_subtree(old);
    scene.clear_dirty();

    scene.mark_dirty(old, DirtyFlags::ALL);
    scene.set_a11y_value(old, Some("old".into()));
    scene.replace_primitives(old, []);

    assert!(scene.dirty_flags(old).is_empty());
    assert!(scene.a11y(old).is_none());
    assert!(scene.paint(old).is_none());
}

#[test]
fn range_writes_to_a_removed_node_are_dropped() {
    let mut scene = Scene::new();
    let root = scene.insert(WidgetKind::Column, None);
    scene.set_root(root);
    let old = scene.insert(WidgetKind::Text, Some(root));
    let _ = scene.remove_subtree(old);
    scene.clear_dirty();
    let new = scene.insert(WidgetKind::Text, Some(root));
    scene.clear_dirty();

    assert_eq!(scene.paint_range_mut(old, 2..5).len(), 3);
    let (first, second) = scene.paint_two_ranges_mut(old, 0..1, 3..6);
    assert_eq!((first.len(), second.len()), (1, 3));

    assert!(scene.dirty_flags(old).is_empty());
    assert!(scene.dirty_flags(new).is_empty());
    assert!(scene.paint_dirty_ranges(old).is_none());
}
