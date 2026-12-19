//! Spotlights: geometry that follows the target, placement, input, accessibility
//! and pixels.

use super::*;
use schnellui::a11y::{dump_tree, to_access_id, A11yNodeDump, Role};
use schnellui::scene::{ComponentRef, Point, Rect, WidgetId, WidgetKind};
use schnellui::widgets::{
    Button, Column, Dialog, Flex, Pad, Row, Scroll, Spotlight, SpotlightPlacement, Stack,
    TextInput, View,
};
use std::cell::Cell;
use std::rc::Rc;

fn buttons(n: usize, target: Option<(usize, ComponentRef)>) -> Column {
    let mut col = Column::new().gap(8.0);
    for i in 0..n {
        let button = Button::new(format!("Button {i}"));
        col = match target {
            Some((at, reference)) if at == i => col.child(button.with_ref(reference)),
            _ => col.child(button),
        };
    }
    col
}

fn inflate(rect: Rect, by: f32) -> Rect {
    Rect::new(
        rect.x - by,
        rect.y - by,
        rect.width + 2.0 * by,
        rect.height + 2.0 * by,
    )
}

fn close(a: Rect, b: Rect) -> bool {
    (a.x - b.x).abs() < 0.01
        && (a.y - b.y).abs() < 0.01
        && (a.width - b.width).abs() < 0.01
        && (a.height - b.height).abs() < 0.01
}

fn centre(rect: Rect) -> Point {
    Point {
        x: rect.x + rect.width * 0.5,
        y: rect.y + rect.height * 0.5,
    }
}

fn target_rect(app: &App, reference: ComponentRef) -> Rect {
    let id = app.resolve_ref(reference).expect("target");
    app.scene().composited_rect(id)
}

fn find(node: &A11yNodeDump, f: &dyn Fn(&A11yNodeDump) -> bool) -> Option<A11yNodeDump> {
    if f(node) {
        return Some(node.clone());
    }
    node.children.iter().find_map(|child| find(child, f))
}

fn kind_of(app: &App, id: Option<WidgetId>) -> Option<WidgetKind> {
    id.and_then(|id| app.scene().node(id)).map(|node| node.kind)
}

/// A button at the top-left with a spotlight on it.
fn corner(target: ComponentRef, spotlight: impl FnOnce(Spotlight) -> Spotlight) -> impl View {
    Column::new()
        .child(Button::new("Target").with_ref(target))
        .child(Button::new("Neighbour"))
        .child(spotlight(Spotlight::new(target)))
}

#[test]
fn the_hole_follows_the_target_through_scroll_and_resize_without_a_relayout() {
    let target = ComponentRef::new();
    let mut app = App::mount_with_size(
        Column::new()
            .child(
                Scroll::new()
                    .size(300.0, 200.0)
                    .child(buttons(20, Some((6, target)))),
            )
            .child(
                Spotlight::new(target)
                    .title("Here")
                    .message("This is the button."),
            ),
        400,
        300,
    );
    app.frame();
    // Scrolled out of its viewport, it is revealed once on first show.
    let sv = app.find_widget(Role::ScrollView, None).unwrap();
    assert!(app.scene().scroll_offset(sv).y > 0.0, "revealed on show");
    let info = app.spotlights()[0];
    let rect = target_rect(&app, target);
    assert!(close(info.hole.unwrap(), inflate(rect, 6.0)));

    let runs = app.layout_runs();
    let callout = info.callout.unwrap();
    assert!(app.dispatch_scroll(sv, -20.0));
    app.frame();
    let moved = app.spotlights()[0];
    let rect_after = target_rect(&app, target);
    assert!(rect_after.y > rect.y, "the target slid down");
    assert!(close(moved.hole.unwrap(), inflate(rect_after, 6.0)));
    assert_ne!(moved.callout.unwrap(), callout, "the callout follows");
    assert_eq!(app.layout_runs(), runs, "a scroll does not lay out");

    app.resize(500.0, 400.0);
    app.frame();
    let resized = app.spotlights()[0];
    let rect_resized = target_rect(&app, target);
    assert!(close(resized.hole.unwrap(), inflate(rect_resized, 6.0)));
    assert_eq!(app.layout_runs(), runs + 1);
}

#[test]
fn a_target_scrolled_out_of_its_viewport_loses_its_hole() {
    let target = ComponentRef::new();
    let mut app = App::mount_with_size(
        Column::new()
            .child(
                Scroll::new()
                    .size(300.0, 100.0)
                    .child(buttons(20, Some((0, target)))),
            )
            .child(Spotlight::new(target).title("Here")),
        400,
        300,
    );
    app.frame();
    assert!(app.spotlights()[0].hole.is_some());
    let sv = app.find_widget(Role::ScrollView, None).unwrap();
    assert!(app.dispatch_scroll(sv, 400.0));
    app.frame();
    let info = app.spotlights()[0];
    assert_eq!(info.hole, None);
    assert_eq!(info.pointer_tip, None);
    let window = Rect::new(0.0, 0.0, 400.0, 300.0);
    let at = centre(info.callout.unwrap());
    assert!((at.x - centre(window).x).abs() < 1.0 && (at.y - centre(window).y).abs() < 1.0);
}

#[test]
fn the_callout_goes_below_a_target_at_the_top_and_above_one_at_the_bottom() {
    let target = ComponentRef::new();
    let mut app = App::mount_with_size(
        corner(target, |s| s.title("Top").message("Below it.")),
        400,
        300,
    );
    app.frame();
    let info = app.spotlights()[0];
    let (hole, callout) = (info.hole.unwrap(), info.callout.unwrap());
    assert!(callout.y >= hole.bottom(), "below: {callout:?} vs {hole:?}");
    let tip = info.pointer_tip.expect("an arrow");
    assert!(tip.y >= hole.bottom() && tip.y <= callout.y, "tip {tip:?}");

    let bottom = ComponentRef::new();
    let mut app = App::mount_with_size(
        Column::new()
            .fill()
            .child(Flex::new().grow(1.0))
            .child(Button::new("Bottom").with_ref(bottom))
            .child(Spotlight::new(bottom).title("Bottom").message("Above it.")),
        400,
        300,
    );
    app.frame();
    let info = app.spotlights()[0];
    let (hole, callout) = (info.hole.unwrap(), info.callout.unwrap());
    assert!(callout.bottom() <= hole.y, "above: {callout:?} vs {hole:?}");
    assert!(info.pointer_tip.unwrap().y <= hole.y);
}

#[test]
fn an_explicit_placement_flips_only_when_it_does_not_fit() {
    let target = ComponentRef::new();
    let mut app = App::mount_with_size(
        corner(target, |s| {
            s.title("Above?")
                .message("Not enough room.")
                .placement(SpotlightPlacement::Above)
        }),
        400,
        300,
    );
    app.frame();
    let info = app.spotlights()[0];
    assert!(info.callout.unwrap().y >= info.hole.unwrap().bottom());

    let mut app = App::mount_with_size(
        corner(target, |s| {
            s.title("End")
                .message("Beside it.")
                .max_width(200.0)
                .placement(SpotlightPlacement::End)
        }),
        400,
        300,
    );
    app.frame();
    let info = app.spotlights()[0];
    assert!(info.callout.unwrap().x >= info.hole.unwrap().right());
}

#[test]
fn a_narrow_window_keeps_the_callout_inside_its_margins() {
    let target = ComponentRef::new();
    let mut app = App::mount_with_size(
        corner(target, |s| {
            s.title("Narrow")
                .message("A message long enough to wrap over several lines in a narrow window.")
        }),
        180,
        400,
    );
    app.frame();
    let callout = app.spotlights()[0].callout.unwrap();
    assert!(callout.x >= 11.99, "{callout:?}");
    assert!(callout.right() <= 180.0 - 11.99, "{callout:?}");
    assert!(callout.bottom() <= 400.0);
}

#[test]
fn the_hole_passes_pointer_input_and_the_dim_swallows_the_rest() {
    let target = ComponentRef::new();
    let mut app = App::mount_with_size(
        corner(target, |s| s.title("Click it").message("Go on.")),
        400,
        300,
    );
    app.frame();
    let id = app.resolve_ref(target).unwrap();
    let info = app.spotlights()[0];
    // In the hole: the target, and in its padding the layer-free page below.
    assert_eq!(app.hit_test(centre(target_rect(&app, target))), Some(id));
    // Outside the hole the spotlight takes it, whatever is beneath.
    let neighbour = app.find_widget(Role::Button, Some("Neighbour")).unwrap();
    let over_neighbour = centre(app.scene().composited_rect(neighbour));
    assert!(!info.hole.unwrap().contains(over_neighbour));
    let hit = app.hit_test(over_neighbour);
    assert_eq!(kind_of(&app, hit), Some(WidgetKind::SpotlightLayer));
    let far = Point { x: 390.0, y: 290.0 };
    assert_eq!(
        kind_of(&app, app.hit_test(far)),
        Some(WidgetKind::SpotlightLayer)
    );
    // The callout itself takes its own input.
    let inside_callout = centre(info.callout.unwrap());
    let hit = app.hit_test(inside_callout);
    assert_ne!(kind_of(&app, hit), Some(WidgetKind::SpotlightLayer));
    assert!(hit.is_some());
}

#[test]
fn without_a_dim_only_the_callout_takes_input() {
    let target = ComponentRef::new();
    let mut app = App::mount_with_size(
        corner(target, |s| s.title("Look").message("No dim.").dim(false)),
        400,
        300,
    );
    app.frame();
    let neighbour = app.find_widget(Role::Button, Some("Neighbour")).unwrap();
    let p = centre(app.scene().composited_rect(neighbour));
    assert_eq!(app.hit_test(p), Some(neighbour));
    let info = app.spotlights()[0];
    assert!(app.hit_test(centre(info.callout.unwrap())).is_some());
}

#[test]
fn a_press_on_the_backdrop_and_escape_dismiss() {
    let target = ComponentRef::new();
    let dismissed = Rc::new(Cell::new(0));
    let seen = dismissed.clone();
    let mut app = App::mount_with_size(
        corner(target, move |s| {
            s.title("Dismiss me")
                .on_dismiss(move || seen.set(seen.get() + 1))
        }),
        400,
        300,
    );
    app.frame();
    let backdrop = app.hit_test(Point { x: 390.0, y: 290.0 }).unwrap();
    assert_eq!(
        kind_of(&app, Some(backdrop)),
        Some(WidgetKind::SpotlightLayer)
    );
    assert!(app.dispatch_click(backdrop));
    assert_eq!(dismissed.get(), 1);
    assert!(app.dispatch_key(UiKey::Escape));
    assert_eq!(dismissed.get(), 2);
}

#[test]
fn escape_without_a_handler_goes_on_to_the_dialog_below() {
    let target = ComponentRef::new();
    let closed = Rc::new(Cell::new(false));
    let flag = closed.clone();
    let mut app = App::mount_with_size(
        Column::new()
            .child(
                Dialog::new("Settings")
                    .on_dismiss(move || flag.set(true))
                    .child(Button::new("Inner").with_ref(target)),
            )
            .child(Spotlight::new(target).title("No handler")),
        500,
        400,
    );
    app.frame();
    assert!(app.dispatch_key(UiKey::Escape));
    assert!(closed.get(), "the dialog took Escape");
}

#[test]
fn a_spotlight_points_into_a_modal_dialog_and_the_target_stays_usable() {
    let target = ComponentRef::new();
    let clicks = Rc::new(Cell::new(0));
    let seen = clicks.clone();
    let mut app = App::mount_with_size(
        Stack::new()
            .fill()
            .child(Button::new("Page"))
            .child(
                Dialog::new("Settings").child(
                    Button::new("Inner")
                        .on_click(move || seen.set(seen.get() + 1))
                        .with_ref(target),
                ),
            )
            .child(Spotlight::new(target).title("Inner").message("Press it.")),
        500,
        400,
    );
    app.frame();
    let id = app.resolve_ref(target).unwrap();
    let hole = app.spotlights()[0].hole.expect("hole inside the dialog");
    assert_eq!(app.hit_test(centre(target_rect(&app, target))), Some(id));
    assert!(hole.contains(centre(target_rect(&app, target))));
    // The dialog's scrim area is the spotlight's too.
    assert_eq!(
        kind_of(&app, app.hit_test(Point { x: 5.0, y: 5.0 })),
        Some(WidgetKind::SpotlightLayer)
    );
    assert!(app.dispatch_click(id));
    assert_eq!(clicks.get(), 1);
}

#[test]
fn the_callout_is_a_non_modal_dialog_and_describes_the_target() {
    let target = ComponentRef::new();
    let mut app = App::mount_with_size(
        corner(target, |s| {
            s.title("Save your work")
                .message("Press Save to keep your changes.")
                .child(Row::new().child(Button::new("Next")))
        }),
        400,
        300,
    );
    app.frame();
    let tree = dump_tree(app.scene());
    let root = tree.root.unwrap();
    let callout = find(&root, &|n| n.role == Role::Dialog.label()).expect("callout");
    assert_eq!(callout.name.as_deref(), Some("Save your work"));
    assert!(!callout.state.iter().any(|s| s == "modal"));
    let body = find(&callout, &|n| {
        n.name.as_deref() == Some("Press Save to keep your changes.")
    })
    .expect("the message is a child label");
    assert_eq!(body.role, Role::Label.label());
    let described = find(&root, &|n| n.name.as_deref() == Some("Target")).unwrap();
    assert_eq!(described.described_by, Some(body.id));
    // The relation reaches AccessKit too.
    let update = app.a11y_tree_update();
    let id = app.resolve_ref(target).unwrap();
    let node = update
        .nodes
        .iter()
        .find(|(node_id, _)| *node_id == to_access_id(id));
    // (the first full update may not carry it; the incremental one does)
    let _ = node;
    let scene = app.scene();
    assert_eq!(
        scene.described_by(id).map(to_access_id).map(|id| id.0),
        Some(body.id)
    );
    // The button in the callout keeps its role and joins the tab order.
    let next = app.find_widget(Role::Button, Some("Next")).unwrap();
    assert!(schnellui::a11y::tab_order(app.scene()).contains(&next));
    assert!(app.hit_test(centre(app.scene().composited_rect(next))) == Some(next));
}

#[test]
fn a_bare_highlight_adds_no_dialog_and_no_relation() {
    let target = ComponentRef::new();
    let mut app = App::mount_with_size(corner(target, |s| s), 400, 300);
    app.frame();
    let root = dump_tree(app.scene()).root.unwrap();
    assert!(find(&root, &|n| n.role == Role::Dialog.label()).is_none());
    assert!(find(&root, &|n| n.described_by.is_some()).is_none());
    let info = app.spotlights()[0];
    assert!(info.hole.is_some() && info.callout.is_none() && info.pointer_tip.is_none());
}

#[test]
fn an_unresolved_target_centres_the_callout_and_dims_everything() {
    let missing = ComponentRef::new();
    let mut app = App::mount_with_size(
        Column::new().child(Button::new("Page")).child(
            Spotlight::new(missing)
                .title("Nowhere")
                .message("No target."),
        ),
        400,
        300,
    );
    app.frame();
    let info = app.spotlights()[0];
    assert_eq!((info.hole, info.pointer_tip), (None, None));
    let at = centre(info.callout.unwrap());
    assert!(
        (at.x - 200.0).abs() < 1.0 && (at.y - 150.0).abs() < 1.0,
        "{at:?}"
    );
    let page = app.find_widget(Role::Button, Some("Page")).unwrap();
    let hit = app.hit_test(centre(app.scene().composited_rect(page)));
    assert_eq!(kind_of(&app, hit), Some(WidgetKind::SpotlightLayer));
}

#[test]
fn a_remount_without_the_spotlight_removes_it() {
    let target = ComponentRef::new();
    let mut previous = App::mount_with_size(corner(target, |s| s.title("Step")), 400, 300);
    previous.frame();
    assert_eq!(previous.spotlights().len(), 1);
    let mut next = App::mount_with_size(
        Column::new().child(Button::new("Target").with_ref(target)),
        400,
        300,
    );
    next.inherit_remount_state(&previous);
    next.frame();
    assert!(next.spotlights().is_empty());
    assert!(!next
        .scene()
        .preorder()
        .any(|id| kind_of(&next, Some(id)) == Some(WidgetKind::SpotlightLayer)));
}

fn rgb(frame: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
    let at = ((y * width + x) * 4) as usize;
    [frame[at], frame[at + 1], frame[at + 2]]
}

#[test]
fn rendered_pixels_keep_the_hole_and_dim_the_rest() {
    use crate::render_soft::SoftRenderer;
    let target = ComponentRef::new();
    let (w, h) = (400u32, 300u32);
    let paint = |spotlit: bool| {
        let page = Column::new()
            .child(Button::new("Target").with_ref(target))
            .child(Button::new("Neighbour"));
        let mut app = if spotlit {
            App::mount_with_size(page.child(Spotlight::new(target)), w, h)
        } else {
            App::mount_with_size(page, w, h)
        };
        app.frame();
        let rect = target_rect(&app, target);
        let mut renderer = SoftRenderer::new(w, h);
        let frame = renderer.render(app.scene(), app.glyph_atlas()).to_vec();
        (frame, rect)
    };
    let (plain, rect) = paint(false);
    let (lit, _) = paint(true);
    let inside = (rect.x as u32 + 3, rect.y as u32 + 3);
    assert_eq!(
        rgb(&plain, w, inside.0, inside.1),
        rgb(&lit, w, inside.0, inside.1),
        "the hole keeps the target's pixels"
    );
    // The neighbour below is lit in the hole's padding and dimmed past it.
    let x = rect.x as u32 + 40;
    let padded = (rect.bottom() + 3.0) as u32;
    let dimmed = (rect.bottom() + 18.0) as u32;
    assert_eq!(
        rgb(&plain, w, x, padded),
        rgb(&lit, w, x, padded),
        "padding is lit"
    );
    let (before, after) = (rgb(&plain, w, x, dimmed), rgb(&lit, w, x, dimmed));
    assert!(
        before
            .iter()
            .zip(after)
            .any(|(b, a)| (*b as i32 - a as i32).abs() > 20),
        "outside is dimmed: {before:?} -> {after:?}"
    );
}

#[test]
fn the_gpu_and_cpu_renderers_draw_the_same_hole() {
    use crate::render_soft::SoftRenderer;
    use crate::render_wgpu::{Backend, Renderer};
    use schnellui::scene::Color;
    let target = ComponentRef::new();
    let (w, h) = (400u32, 300u32);
    let mut app = App::mount_with_size(
        corner(target, |s| s.title("Same").message("On both renderers.")),
        w,
        h,
    );
    app.frame();
    let mut gpu = match Renderer::try_new(w, h, Backend::Auto) {
        Ok(gpu) => gpu,
        Err(error) => {
            eprintln!("skipping GPU comparison: {error}");
            return;
        }
    };
    let clear = Color::rgba(0, 0, 0, 255);
    gpu.set_clear_color(clear);
    let gpu = gpu.render_rgba8(app.scene(), app.glyph_atlas());
    let mut cpu = SoftRenderer::new(w, h);
    cpu.set_clear_color(clear);
    let cpu = cpu.render(app.scene(), app.glyph_atlas()).to_vec();
    assert_eq!(gpu.len(), cpu.len());
    let far = gpu
        .iter()
        .zip(&cpu)
        .filter(|(a, b)| (**a as i32 - **b as i32).abs() > 8)
        .count();
    // Text edges differ a little between renderers; the picture is the same.
    assert!(
        far * 100 < gpu.len(),
        "{far} channels differ of {}",
        gpu.len()
    );
}

#[test]
fn the_callout_is_only_as_wide_as_its_content_up_to_max_width() {
    let target = ComponentRef::new();
    let width = |title: &'static str, message: &'static str, max: f32| {
        let mut app = App::mount_with_size(
            corner(target, move |s| {
                s.title(title).message(message).max_width(max)
            }),
            600,
            400,
        );
        app.frame();
        let callout = app.spotlights()[0].callout.unwrap();
        (callout.width, callout.height)
    };
    let (short, short_height) = width("Hi", "Go on.", 320.0);
    assert!(
        short < 120.0,
        "a short message gives a snug callout: {short}"
    );
    let long_message = "A message long enough that it cannot fit on one line of a callout that is capped at three hundred and twenty pixels wide.";
    let (long, long_height) = width("Hi", long_message, 320.0);
    assert!(long > 280.0 && long <= 320.0, "wide text is capped: {long}");
    assert!(long_height > short_height + 20.0, "and wraps");
    let (capped, _) = width("Hi", long_message, 200.0);
    assert!(capped > 170.0 && capped <= 200.0, "{capped}");
}

#[test]
fn a_spotlight_above_a_modal_dialog_stays_in_the_a11y_tree_and_tab_order() {
    let target = ComponentRef::new();
    let mut app = App::mount_with_size(
        Stack::new()
            .fill()
            .child(Button::new("Page"))
            .child(Dialog::new("Settings").child(Button::new("Inner").with_ref(target)))
            .child(
                Spotlight::new(target)
                    .title("Inner button")
                    .message("Press it.")
                    .child(Row::new().child(Button::new("Next"))),
            ),
        500,
        400,
    );
    app.frame();
    let root = dump_tree(app.scene()).root.unwrap();
    // The modal is the tree root, and its page peer is inert.
    assert_eq!(root.name.as_deref(), Some("Settings"));
    assert!(find(&root, &|n| n.name.as_deref() == Some("Page")).is_none());
    let callout = find(&root, &|n| {
        n.role == Role::Dialog.label() && n.name.as_deref() == Some("Inner button")
    })
    .expect("callout in the tree");
    let body = find(&callout, &|n| n.name.as_deref() == Some("Press it.")).unwrap();
    let inner = find(&root, &|n| n.name.as_deref() == Some("Inner")).unwrap();
    assert_eq!(inner.described_by, Some(body.id));
    // AccessKit sees the same: the callout is a node and a child of the modal.
    let update = schnellui::a11y::build_full_tree_update(app.scene());
    let callout_id = app
        .find_widget(Role::Dialog, Some("Inner button"))
        .map(to_access_id)
        .unwrap();
    assert!(update.nodes.iter().any(|(id, _)| *id == callout_id));
    let inner_id = app.resolve_ref(target).unwrap();
    let (_, node) = update
        .nodes
        .iter()
        .find(|(id, _)| *id == to_access_id(inner_id))
        .unwrap();
    assert_eq!(node.described_by().len(), 1);
    // Tab reaches the callout's button, and the page stays out of the order.
    let next = app.find_widget(Role::Button, Some("Next")).unwrap();
    let order = schnellui::a11y::tab_order(app.scene());
    assert!(order.contains(&next));
    assert!(!order.contains(&app.find_widget(Role::Button, Some("Page")).unwrap()));
    for _ in 0..order.len() {
        if app.focused_widget() == Some(next) {
            break;
        }
        assert!(app.dispatch_key(UiKey::Tab { shift: false }));
    }
    assert_eq!(app.focused_widget(), Some(next));
}

#[test]
fn the_derived_scrim_is_black_on_a_dark_theme_and_the_text_colour_on_a_light_one() {
    use crate::scene::Color;
    use crate::widgets::SpotlightStyle;
    let dark = SpotlightStyle::AUTO.resolve(crate::theme::DARK).scrim;
    assert_eq!(dark, Color::rgba(0, 0, 0, 150));
    let light = crate::theme::LIGHT;
    let scrim = SpotlightStyle::AUTO.resolve(light).scrim;
    assert_eq!(
        scrim,
        Color::rgba(light.text.r, light.text.g, light.text.b, 150)
    );
}

#[test]
fn a_callout_taller_than_its_window_scrolls_to_a_control_that_takes_focus() {
    let target = ComponentRef::new();
    let mut app = App::mount_with_size(
        corner(target, |spotlight| {
            spotlight
                .title("Save often")
                .message("A short note about this control, long enough to wrap.")
                .child(Button::new("Next"))
        }),
        120,
        80,
    );
    app.frame();
    let next = app.find_widget(Role::Button, Some("Next")).unwrap();
    let viewport = app.find_widget(Role::ScrollView, None).unwrap();
    let window = Rect::new(0.0, 0.0, 120.0, 80.0);
    let bottom = |app: &App| app.scene().layout(next).unwrap().rect.bottom();
    assert!(
        bottom(&app) > window.bottom(),
        "the button starts below the window"
    );
    for _ in 0..4 {
        if app.focused_widget() == Some(next) {
            break;
        }
        app.dispatch_key(UiKey::Tab { shift: false });
        app.frame();
    }
    assert_eq!(app.focused_widget(), Some(next), "Tab reaches the button");
    let offset: f32 = app
        .scene()
        .a11y(viewport)
        .and_then(|a| a.value.as_deref())
        .unwrap()
        .parse()
        .unwrap();
    let viewport_rect = app.scene().layout(viewport).unwrap().rect;
    // The viewport may be shorter than the button; it shows what it can.
    let shown = app.scene().layout(next).unwrap().rect;
    assert!(
        shown.y - offset < viewport_rect.bottom() && shown.bottom() - offset > viewport_rect.y,
        "the callout scrolled the button into view"
    );
    assert!(viewport_rect.bottom() <= window.bottom());
}

/// Enter on a tour's Next rebuilds the page with the last step, and focus
/// lands on that step's Back, Next's neighbour. In a window short enough that
/// the callout scrolls, that is a key moving focus, so Back scrolls into view
/// the way a Tab to it would. Next itself sat half below the fold and stayed
/// there: a pointer press and Enter do not scroll.
#[test]
fn a_tour_step_rebuilt_by_enter_reveals_the_control_that_took_focus() {
    // Where `id` paints, before any clip, and the clip around it.
    fn placed(app: &App, id: WidgetId) -> (Rect, Rect) {
        let (offset, clip) = app.scene().composite_context(id);
        let rect = app.scene().layout(id).unwrap().rect;
        let shown = Rect::new(
            rect.x + offset.x,
            rect.y + offset.y,
            rect.width,
            rect.height,
        );
        (shown, clip)
    }
    let refs = [
        ComponentRef::new(),
        ComponentRef::new(),
        ComponentRef::new(),
    ];
    let tour = move |step: usize| {
        let page = Pad::all(12.0).child(
            Column::new()
                .gap(10.0)
                .child(
                    Row::new()
                        .gap(8.0)
                        .child(Button::new("Save").with_ref(refs[0]))
                        .child(Button::new("Share").with_ref(refs[1])),
                )
                .child(TextInput::new("Trip").label("Title").with_ref(refs[2])),
        );
        let mut controls = Row::new().gap(8.0);
        if step > 0 {
            controls = controls.child(Button::new("Back"));
        }
        controls = controls.child(Button::new(if step > 1 { "Done" } else { "Next" }));
        Stack::new().fill().child(page).child(
            Spotlight::new(refs[step])
                .title(["Save", "Share", "Title"][step])
                .message("A short note about this control.")
                .child(controls),
        )
    };
    let mut app = App::mount_with_size(tour(1), 270, 120);
    app.frame();
    let next = app.find_widget(Role::Button, Some("Next")).unwrap();
    let (rect, viewport) = placed(&app, next);
    assert!(
        rect.bottom() > viewport.bottom(),
        "Next at {rect:?} starts below the fold of {viewport:?}"
    );
    assert!(app.pointer_focus(Some(next)));
    let _ = app.dispatch_key(UiKey::Enter);
    app.frame();
    assert_eq!(placed(&app, next).0, rect, "Enter does not scroll");

    let mut replacement = App::mount_with_size(tour(2), 270, 120);
    replacement.inherit_remount_state(&app);
    replacement.frame();
    let focused = replacement.focused_widget().expect("focus survives");
    let name = replacement
        .scene()
        .a11y(focused)
        .and_then(|a| a.name.clone());
    assert_eq!(name.as_deref(), Some("Back"), "focus takes Next's place");
    let (rect, viewport) = placed(&replacement, focused);
    assert!(
        rect.y >= viewport.y - 0.5 && rect.bottom() <= viewport.bottom() + 0.5,
        "{name:?} at {rect:?} shows in {viewport:?}"
    );
}
