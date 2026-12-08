//! Explainer dialogs, elements above the spotlight dim, and spotlight theming.

use super::*;
use schnellui::a11y::{dump_tree, A11yNodeDump, Role};
use schnellui::layout::{Align, Justify};
use schnellui::scene::{Color, ComponentRef, Point, Rect, WidgetKind};
use schnellui::widgets::{
    Button, Column, Dialog, Scroll, Spotlight, SpotlightInfo, SpotlightPlacement, SpotlightStyle,
    Stack, Text, Theme, ThemeProvider, View,
};
use std::cell::Cell;
use std::rc::Rc;

fn centre(rect: Rect) -> Point {
    Point {
        x: rect.x + rect.width * 0.5,
        y: rect.y + rect.height * 0.5,
    }
}

fn find(node: &A11yNodeDump, f: &dyn Fn(&A11yNodeDump) -> bool) -> Option<A11yNodeDump> {
    if f(node) {
        return Some(node.clone());
    }
    node.children.iter().find_map(|child| find(child, f))
}

fn kind_of(app: &App, id: Option<schnellui::scene::WidgetId>) -> Option<WidgetKind> {
    id.and_then(|id| app.scene().node(id)).map(|node| node.kind)
}

fn rect_of(app: &App, reference: ComponentRef) -> Rect {
    let id = app.resolve_ref(reference).expect("resolves");
    app.scene().composited_rect(id)
}

/// The target in the middle of the window, with room on every side.
fn centred(target: ComponentRef) -> Column {
    Column::new()
        .fill()
        .justify(Justify::Center)
        .align(Align::Center)
        .child(Button::new("Target").with_ref(target))
}

fn explainer(target: ComponentRef) -> Dialog {
    Dialog::new("Tip")
        .explains(target)
        .modeless()
        .child(Text::new("Body text."))
}

#[test]
fn an_explainer_dialog_sits_beside_its_target_on_every_side() {
    let target = ComponentRef::new();
    for placement in [
        SpotlightPlacement::Below,
        SpotlightPlacement::Above,
        SpotlightPlacement::End,
        SpotlightPlacement::Start,
    ] {
        let mut app = App::mount_with_size(
            centred(target).child(explainer(target).explain_placement(placement)),
            1000,
            500,
        );
        app.frame();
        let info = app.spotlights()[0];
        let (hole, callout) = (info.hole.expect("hole"), info.callout.expect("dialog"));
        let tip = info.pointer_tip.expect("the dialog points at its target");
        match placement {
            SpotlightPlacement::Below => {
                assert!(callout.y >= hole.bottom(), "{callout:?} {hole:?}");
                assert!(tip.y >= hole.bottom() && tip.y <= callout.y + 0.01);
                assert!(tip.x >= callout.x && tip.x <= callout.right());
            }
            SpotlightPlacement::Above => {
                assert!(callout.bottom() <= hole.y + 0.01, "{callout:?} {hole:?}");
                assert!(tip.y <= hole.y && tip.y >= callout.bottom() - 0.01);
            }
            SpotlightPlacement::End => {
                assert!(callout.x >= hole.right(), "{callout:?} {hole:?}");
                assert!(tip.x >= hole.right() && tip.x <= callout.x + 0.01);
                assert!(tip.y >= callout.y && tip.y <= callout.bottom());
            }
            _ => {
                assert!(callout.right() <= hole.x + 0.01, "{callout:?} {hole:?}");
                assert!(tip.x <= hole.x && tip.x >= callout.right() - 0.01);
            }
        }
        // The arrow aims at the target's middle where the dialog is wide enough.
        let middle = centre(rect_of(&app, target));
        match placement {
            SpotlightPlacement::Below | SpotlightPlacement::Above => {
                assert!(
                    (tip.x - middle.x).abs() < 1.0,
                    "tip {tip:?} target {middle:?}"
                )
            }
            _ => assert!((tip.y - middle.y).abs() < 1.0),
        }
        // It is a real dialog, named by its title, drawn where it was placed.
        let panel = app.find_widget(Role::Dialog, Some("Tip")).expect("dialog");
        assert_eq!(app.scene().composited_rect(panel), callout);
    }
}

#[test]
fn an_explainer_flips_when_its_side_does_not_fit_and_follows_a_resize() {
    let target = ComponentRef::new();
    let top = Column::new()
        .child(Button::new("Target").with_ref(target))
        .child(explainer(target).explain_placement(SpotlightPlacement::Above));
    let mut app = App::mount_with_size(top, 400, 300);
    app.frame();
    let info = app.spotlights()[0];
    assert!(
        info.callout.unwrap().y >= info.hole.unwrap().bottom(),
        "no room above a target at the top: below it"
    );
    let before = info.callout.unwrap();
    app.resize(500.0, 200.0);
    app.frame();
    let after = app.spotlights()[0].callout.unwrap();
    assert!(
        after.bottom() <= 200.0 - 12.0 + 0.01,
        "kept inside the window"
    );
    assert_ne!(before, after);
}

#[test]
fn an_explainer_describes_its_target_and_is_a_dialog_in_the_tree() {
    let target = ComponentRef::new();
    let mut app = App::mount_with_size(centred(target).child(explainer(target)), 600, 400);
    app.frame();
    let root = dump_tree(app.scene()).root.unwrap();
    let dialog = find(&root, &|n| n.role == Role::Dialog.label()).expect("dialog");
    assert_eq!(dialog.name.as_deref(), Some("Tip"));
    assert!(!dialog.state.iter().any(|s| s == "modal"));
    let described = find(&root, &|n| n.name.as_deref() == Some("Target")).unwrap();
    let by = described.described_by.expect("described_by");
    assert!(
        find(&dialog, &|n| n.id == by).is_some(),
        "the description is the dialog's body"
    );
    assert!(find(&dialog, &|n| n.name.as_deref() == Some("Body text.")).is_some());

    // An alert explainer takes the alert role.
    let mut app = App::mount_with_size(centred(target).child(explainer(target).alert()), 600, 400);
    app.frame();
    assert!(app.find_widget(Role::AlertDialog, Some("Tip")).is_some());
}

#[test]
fn an_explainer_keeps_the_dialog_controls_and_modality() {
    let target = ComponentRef::new();
    let dismissed = Rc::new(Cell::new(0));
    let seen = dismissed.clone();
    let nexts = Rc::new(Cell::new(0));
    let next_seen = nexts.clone();
    let mut app = App::mount_with_size(
        centred(target).child(
            explainer(target)
                .on_dismiss(move || seen.set(seen.get() + 1))
                .child(Button::new("Next").on_click(move || next_seen.set(next_seen.get() + 1))),
        ),
        600,
        400,
    );
    app.frame();
    let next = app.find_widget(Role::Button, Some("Next")).unwrap();
    assert!(app.dispatch_click(next));
    assert_eq!(nexts.get(), 1);
    let close = app
        .find_widget(Role::Button, Some("Close Tip"))
        .expect("close");
    assert!(app.dispatch_click(close));
    assert_eq!(dismissed.get(), 1);
    assert!(app.dispatch_key(UiKey::Escape));
    assert_eq!(dismissed.get(), 2);
    // Modeless: no dim, input outside the dialog goes to the page.
    let far = Point { x: 5.0, y: 5.0 };
    assert_ne!(
        kind_of(&app, app.hit_test(far)),
        Some(WidgetKind::SpotlightLayer)
    );
    let target_id = app.resolve_ref(target).unwrap();
    assert_eq!(app.hit_test(centre(rect_of(&app, target))), Some(target_id));

    // Persistent: no close button, Escape and a backdrop press do nothing.
    let mut app = App::mount_with_size(
        centred(target).child(
            Dialog::new("Tip")
                .explains(target)
                .persistent()
                .on_dismiss(|| panic!("persistent"))
                .child(Text::new("Body.")),
        ),
        600,
        400,
    );
    app.frame();
    assert!(app.find_widget(Role::Button, Some("Close Tip")).is_none());
    assert!(!app.dispatch_key(UiKey::Escape));
    let backdrop = app.hit_test(Point { x: 5.0, y: 5.0 }).unwrap();
    assert!(!app.dispatch_click(backdrop));

    // Modal (the default): dims, and takes the pointer in the hole too.
    let hits = Rc::new(Cell::new(0));
    let seen = hits.clone();
    let mut app = App::mount_with_size(
        Column::new()
            .fill()
            .justify(Justify::Center)
            .align(Align::Center)
            .child(
                Button::new("Target")
                    .on_click(move || seen.set(seen.get() + 1))
                    .with_ref(target),
            )
            .child(
                Dialog::new("Tip")
                    .explains(target)
                    .child(Text::new("Body.")),
            ),
        600,
        400,
    );
    app.frame();
    let info = app.spotlights()[0];
    let hole_hit = app.hit_test(centre(info.hole.unwrap()));
    assert_eq!(kind_of(&app, hole_hit), Some(WidgetKind::SpotlightLayer));
    assert!(hole_hit != app.resolve_ref(target));
    assert_eq!(hits.get(), 0);
}

#[test]
fn an_explainer_can_dim_and_ring_like_a_spotlight() {
    use crate::render_soft::SoftRenderer;
    let target = ComponentRef::new();
    let (w, h) = (600u32, 400u32);
    let paint = |dialog: Option<Dialog>| {
        let page = centred(target);
        let mut app = match dialog {
            Some(dialog) => App::mount_with_size(page.child(dialog), w, h),
            None => App::mount_with_size(page, w, h),
        };
        app.frame();
        let mut renderer = SoftRenderer::new(w, h);
        (
            renderer.render(app.scene(), app.glyph_atlas()).to_vec(),
            app,
        )
    };
    let (plain, _) = paint(None);
    let at = |frame: &[u8], x: u32, y: u32| {
        let i = ((y * w + x) * 4) as usize;
        [frame[i], frame[i + 1], frame[i + 2]]
    };
    let (modeless, _) = paint(Some(explainer(target)));
    assert_eq!(
        at(&plain, 5, 5),
        at(&modeless, 5, 5),
        "a modeless explainer dims nothing"
    );
    let (dimmed, _) = paint(Some(explainer(target).explain_dim(true)));
    assert_ne!(at(&plain, 5, 5), at(&dimmed, 5, 5));
    let (modal, _) = paint(Some(
        Dialog::new("Tip")
            .explains(target)
            .child(Text::new("Body.")),
    ));
    assert_ne!(
        at(&plain, 5, 5),
        at(&modal, 5, 5),
        "a modal one dims by default"
    );
    let (ringed, app) = paint(Some(explainer(target).explain_ring(true)));
    let hole = app.spotlights()[0].hole.unwrap();
    let row = hole.y as u32 + hole.height as u32 / 2;
    let edge = (hole.x as u32 - 1)..(hole.x as u32 + 4);
    assert!(
        edge.clone()
            .any(|x| at(&ringed, x, row) != at(&plain, x, row)),
        "the ring is drawn"
    );
    assert!(edge
        .into_iter()
        .all(|x| at(&modeless, x, row) == at(&plain, x, row)));
}

// --- elements above the dim ---

fn page_with_exempt(target: ComponentRef, exempt: bool) -> Column {
    let mid: Box<dyn View> = if exempt {
        Box::new(Button::new("Exempt").above_spotlight())
    } else {
        Box::new(Button::new("Exempt"))
    };
    Column::new()
        .gap(8.0)
        .child(Button::new("Target").with_ref(target))
        .child(Button::new("Other"))
        .child(mid)
        .child(Button::new("Last"))
}

#[test]
fn an_exempt_element_is_not_dimmed_and_takes_input_while_the_page_is_dimmed() {
    use crate::render_soft::SoftRenderer;
    let target = ComponentRef::new();
    let (w, h) = (400u32, 300u32);
    let clicks = Rc::new(Cell::new(0));
    let seen = clicks.clone();
    let build = |spotlit: bool, exempt: bool| {
        let seen = seen.clone();
        let page = Column::new()
            .gap(8.0)
            .child(Button::new("Target").with_ref(target))
            .child(Button::new("Other"))
            .child(if exempt {
                Box::new(
                    Button::new("Exempt")
                        .on_click(move || seen.set(seen.get() + 1))
                        .above_spotlight(),
                ) as Box<dyn View>
            } else {
                Box::new(Button::new("Exempt"))
            })
            .child(Button::new("Last"));
        let mut app = if spotlit {
            App::mount_with_size(page.child(Spotlight::new(target)), w, h)
        } else {
            App::mount_with_size(page, w, h)
        };
        app.frame();
        let mut renderer = SoftRenderer::new(w, h);
        let frame = renderer.render(app.scene(), app.glyph_atlas()).to_vec();
        (frame, app)
    };
    let (plain, _) = build(false, true);
    let (lit, app) = build(true, true);
    let (dimmed_exempt, _) = build(true, false);
    let exempt = app.find_widget(Role::Button, Some("Exempt")).unwrap();
    let rect = app.scene().composited_rect(exempt);
    let at = |frame: &[u8], x: f32, y: f32| {
        let i = ((y as u32 * w + x as u32) * 4) as usize;
        [frame[i], frame[i + 1], frame[i + 2]]
    };
    let probe = (rect.x + 4.0, rect.y + 4.0);
    assert_eq!(
        at(&plain, probe.0, probe.1),
        at(&lit, probe.0, probe.1),
        "not dimmed"
    );
    assert_ne!(
        at(&plain, probe.0, probe.1),
        at(&dimmed_exempt, probe.0, probe.1),
        "the same element is dimmed without the mark"
    );
    let other = app.find_widget(Role::Button, Some("Other")).unwrap();
    let other_rect = app.scene().composited_rect(other);
    assert_ne!(
        at(&plain, other_rect.x + 4.0, other_rect.y + 4.0),
        at(&lit, other_rect.x + 4.0, other_rect.y + 4.0),
        "its neighbour is dimmed"
    );
    // Input: the exempt element is hit first, its neighbour is under the dim.
    assert_eq!(app.hit_test(centre(rect)), Some(exempt));
    assert_eq!(
        kind_of(&app, app.hit_test(centre(other_rect))),
        Some(WidgetKind::SpotlightLayer)
    );
    let mut app = app;
    assert!(app.dispatch_click(exempt));
    assert_eq!(clicks.get(), 1);
    // It kept its place in layout and the tab order.
    let mut unmarked = App::mount_with_size(page_with_exempt(target, false), w, h);
    unmarked.frame();
    let plain_rect = unmarked
        .scene()
        .composited_rect(unmarked.find_widget(Role::Button, Some("Exempt")).unwrap());
    assert_eq!(rect, plain_rect);
    let names = |app: &App| -> Vec<String> {
        schnellui::a11y::tab_order(app.scene())
            .into_iter()
            .map(|id| {
                app.scene()
                    .a11y(id)
                    .and_then(|a| a.name.clone())
                    .unwrap_or_default()
            })
            .collect()
    };
    let marked = App::mount_with_size(page_with_exempt(target, true), w, h);
    assert_eq!(names(&marked), names(&unmarked));
}

#[test]
fn an_exempt_element_stays_clipped_by_its_scroll_viewport() {
    let target = ComponentRef::new();
    let mut col = Column::new().gap(8.0);
    for i in 0..12 {
        col = col.child(if i == 8 {
            Box::new(Button::new("Deep").above_spotlight()) as Box<dyn View>
        } else {
            Box::new(Button::new(format!("Row {i}")))
        });
    }
    let mut app = App::mount_with_size(
        Column::new()
            .child(Button::new("Target").with_ref(target))
            .child(Scroll::new().size(300.0, 120.0).child(col))
            .child(Spotlight::new(target).title("Here")),
        400,
        300,
    );
    app.frame();
    let deep = app.find_widget(Role::Button, Some("Deep")).unwrap();
    let viewport = app.find_widget(Role::ScrollView, None).unwrap();
    let viewport_rect = app.scene().composited_rect(viewport);
    // Scrolled out of the viewport: neither visible nor hit.
    let rect = app.scene().composited_rect(deep);
    assert!(rect.is_empty() || !viewport_rect.contains(centre(rect)));
    assert_ne!(app.hit_test(centre(viewport_rect)), Some(deep));
    // Scrolled into it, it takes input over the dim.
    assert!(app.dispatch_scroll(viewport, 8.0 * 36.0));
    app.frame();
    let rect = app.scene().composited_rect(deep);
    assert!(
        !rect.is_empty() && viewport_rect.contains(centre(rect)),
        "{rect:?}"
    );
    assert_eq!(app.hit_test(centre(rect)), Some(deep));
    // Below the viewport's bottom edge the clip holds.
    let below = Point {
        x: viewport_rect.x + 10.0,
        y: viewport_rect.bottom() + 6.0,
    };
    assert_ne!(app.hit_test(below), Some(deep));
}

#[test]
fn a_central_step_dialog_stays_usable_while_a_spotlight_dims_the_page() {
    use crate::render_soft::SoftRenderer;
    let target = ComponentRef::new();
    let (w, h) = (500u32, 400u32);
    let steps = Rc::new(Cell::new(0));
    let seen = steps.clone();
    let make = |spotlit: bool| {
        let seen = seen.clone();
        let page = Stack::new()
            .fill()
            .child(
                Column::new()
                    .child(Button::new("Target").with_ref(target))
                    .child(Button::new("Page")),
            )
            .child(
                Dialog::new("Step 2 of 5")
                    .modeless()
                    .above_spotlight()
                    .child(Button::new("Next").on_click(move || seen.set(seen.get() + 1))),
            );
        let mut app = if spotlit {
            App::mount_with_size(page.child(Spotlight::new(target).title("Here")), w, h)
        } else {
            App::mount_with_size(page, w, h)
        };
        app.frame();
        let mut renderer = SoftRenderer::new(w, h);
        let frame = renderer.render(app.scene(), app.glyph_atlas()).to_vec();
        (frame, app)
    };
    let (plain, _) = make(false);
    let (lit, mut app) = make(true);
    let panel = app.find_widget(Role::Dialog, Some("Step 2 of 5")).unwrap();
    let rect = app.scene().composited_rect(panel);
    let at = |frame: &[u8], x: f32, y: f32| {
        let i = ((y as u32 * w + x as u32) * 4) as usize;
        [frame[i], frame[i + 1], frame[i + 2]]
    };
    let probe = (rect.x + 4.0, rect.y + rect.height * 0.5);
    assert_eq!(
        at(&plain, probe.0, probe.1),
        at(&lit, probe.0, probe.1),
        "undimmed"
    );
    let next = app.find_widget(Role::Button, Some("Next")).unwrap();
    assert_eq!(
        app.hit_test(centre(app.scene().composited_rect(next))),
        Some(next)
    );
    assert!(app.dispatch_click(next));
    assert_eq!(steps.get(), 1);
    // The page is still under the dim.
    let page_button = app.find_widget(Role::Button, Some("Page")).unwrap();
    assert_eq!(
        kind_of(
            &app,
            app.hit_test(centre(app.scene().composited_rect(page_button)))
        ),
        Some(WidgetKind::SpotlightLayer)
    );
    // The dialog is still in the a11y tree and the tab order.
    assert!(schnellui::a11y::tab_order(app.scene()).contains(&next));
}

#[test]
fn an_exempt_modal_dialog_still_works_as_a_modal() {
    let target = ComponentRef::new();
    let dismissed = Rc::new(Cell::new(0));
    let seen = dismissed.clone();
    let mut app = App::mount_with_size(
        Stack::new()
            .fill()
            .child(
                Column::new()
                    .child(Button::new("Target").with_ref(target))
                    .child(Button::new("Page")),
            )
            .child(
                Dialog::new("Modal step")
                    .above_spotlight()
                    .on_dismiss(move || seen.set(seen.get() + 1))
                    .child(Button::new("Next")),
            )
            .child(Spotlight::new(target).title("Here")),
        500,
        400,
    );
    app.frame();
    let root = dump_tree(app.scene()).root.unwrap();
    assert_eq!(
        root.name.as_deref(),
        Some("Modal step"),
        "still the a11y modal"
    );
    let next = app.find_widget(Role::Button, Some("Next")).unwrap();
    assert_eq!(
        app.hit_test(centre(app.scene().composited_rect(next))),
        Some(next)
    );
    // Outside the panel the modal's own backdrop takes the pointer, above the dim.
    let backdrop = app.hit_test(Point { x: 490.0, y: 390.0 });
    assert_eq!(kind_of(&app, backdrop), Some(WidgetKind::DialogLayer));
    assert!(app.dispatch_click(backdrop.unwrap()));
    assert_eq!(dismissed.get(), 1);
}

// --- theming ---

fn px(frame: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * width + x) * 4) as usize;
    [frame[i], frame[i + 1], frame[i + 2]]
}

fn lit_frame(app: &mut App, w: u32, h: u32) -> Vec<u8> {
    use crate::render_soft::SoftRenderer;
    app.frame();
    SoftRenderer::new(w, h)
        .render(app.scene(), app.glyph_atlas())
        .to_vec()
}

#[test]
fn spotlight_tokens_follow_the_theme_and_a_theme_switch_repaints() {
    let target = ComponentRef::new();
    let (w, h) = (400u32, 300u32);
    let red = Color::rgb(200, 0, 0);
    let green = Color::rgb(0, 200, 0);
    let themed = Theme {
        spotlight: SpotlightStyle {
            scrim: Some(red),
            ring: Some(green),
            ring_width: Some(4.0),
            ..SpotlightStyle::AUTO
        },
        ..crate::theme::LIGHT
    };
    let blue = Theme {
        spotlight: SpotlightStyle {
            scrim: Some(Color::rgb(0, 0, 200)),
            ..SpotlightStyle::AUTO
        },
        ..crate::theme::DARK
    };
    let mut app = App::mount_themed_with_size_scaled(
        themed,
        move || centred(target).child(Spotlight::new(target).title("Here")),
        w,
        h,
        1.0,
    );
    let frame = lit_frame(&mut app, w, h);
    assert_eq!(px(&frame, w, 390, 290), [200, 0, 0], "the theme's scrim");
    let hole = app.spotlights()[0].hole.unwrap();
    let row = (hole.y + hole.height * 0.5) as u32;
    let ring = (hole.x as u32 - 1..hole.x as u32 + 5).any(|x| px(&frame, w, x, row) == [0, 200, 0]);
    assert!(ring, "the theme's ring colour and width");

    assert!(app.set_theme(blue));
    let frame = lit_frame(&mut app, w, h);
    assert_eq!(
        px(&frame, w, 390, 290),
        [0, 0, 200],
        "a theme switch repaints it"
    );
    let ring_after =
        (hole.x as u32 - 1..hole.x as u32 + 5).any(|x| px(&frame, w, x, row) == [0, 200, 0]);
    assert!(!ring_after);

    // An instance override wins over the theme.
    let mut app = App::mount_themed_with_size_scaled(
        themed,
        move || {
            centred(target).child(
                Spotlight::new(target)
                    .title("Here")
                    .scrim(Color::rgb(10, 10, 220)),
            )
        },
        w,
        h,
        1.0,
    );
    let frame = lit_frame(&mut app, w, h);
    assert_eq!(px(&frame, w, 390, 290), [10, 10, 220]);
}

#[test]
fn a_theme_provider_around_a_spotlight_themes_it_and_its_callout() {
    let target = ComponentRef::new();
    let (w, h) = (400u32, 300u32);
    let themed = Theme {
        spotlight: SpotlightStyle {
            scrim: Some(Color::rgb(200, 0, 0)),
            callout_surface: Some(Color::rgb(0, 0, 255)),
            ..SpotlightStyle::AUTO
        },
        ..crate::theme::DARK
    };
    let mut app = App::mount_with_size(
        Column::new()
            .child(Button::new("Target").with_ref(target))
            .child(ThemeProvider::new(
                themed,
                Spotlight::new(target)
                    .title("Here")
                    .message("Inside a provider.")
                    .child(Button::new("Next")),
            )),
        w,
        h,
    );
    let frame = lit_frame(&mut app, w, h);
    assert_eq!(px(&frame, w, 390, 290), [200, 0, 0]);
    let callout = app.spotlights()[0].callout.unwrap();
    // The surface is the style's, not the app theme's.
    assert_eq!(
        px(&frame, w, callout.x as u32 + 4, callout.y as u32 + 4),
        [0, 0, 255]
    );
    // The theme the nodes remember is the provider's, for later repaints.
    let next = app.find_widget(Role::Button, Some("Next")).unwrap();
    assert_eq!(
        crate::widgets::theme_for(&app.widgets, next).text,
        themed.text
    );
}

#[test]
fn callout_tokens_reshape_the_callout() {
    let target = ComponentRef::new();
    let make = |style: SpotlightStyle| {
        let mut app = App::mount_with_size(
            Column::new()
                .child(Button::new("Target").with_ref(target))
                .child(
                    Spotlight::new(target)
                        .title("Here")
                        .message("Padding and arrow.")
                        .style(style),
                ),
            400,
            300,
        );
        app.frame();
        app.spotlights()[0]
    };
    let base = make(SpotlightStyle::AUTO);
    let roomy = make(SpotlightStyle {
        callout_padding: Some(30.0),
        hole_padding: Some(14.0),
        arrow_size: Some(12.0),
        ..SpotlightStyle::AUTO
    });
    assert!(roomy.callout.unwrap().width > base.callout.unwrap().width + 20.0);
    assert!(roomy.hole.unwrap().width > base.hole.unwrap().width + 10.0);
    let gap = |i: SpotlightInfo| i.pointer_tip.unwrap().y - i.hole.unwrap().bottom();
    assert!(gap(roomy) < gap(base) + 10.0);
    let tip_to_callout = |i: SpotlightInfo| i.callout.unwrap().y - i.pointer_tip.unwrap().y;
    assert!((tip_to_callout(roomy) - 12.0).abs() < 0.5);
    assert!((tip_to_callout(base) - 7.0).abs() < 0.5);
}
