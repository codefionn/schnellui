//! A tooltip with no room above its control flips below it. It must then paint
//! over the control below, even when that control carries a tooltip too and so
//! sits at the same overlay level, later in tree order.
//!
//! Skips when no GPU adapter is present (SOUL §7.2).

use schnellui::a11y::Role;
use schnellui::scene::{Color, Point, Primitive, Rect, WidgetId};
use schnellui::widgets::{Button, Column, ListRow, Row, Scroll, Stack};
use schnellui::App;

fn pixel(app: &App, rgba: &[u8], x: f32, y: f32) -> [u8; 4] {
    let w = (app.size().width * app.scale()).round() as usize;
    let (x, y) = ((x * app.scale()) as usize, (y * app.scale()) as usize);
    let i = (y * w + x) * 4;
    [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
}

/// The shown tooltip's background: the host's opaque rect outside its own box.
fn tooltip_background(app: &App, host: WidgetId) -> (Rect, Color) {
    let own = app.scene().layout(host).unwrap().rect;
    app.scene()
        .paint(host)
        .unwrap()
        .primitives
        .iter()
        .find_map(|p| match p {
            Primitive::SolidRect { rect, color, .. }
                if color.a == 255 && rect.intersect(&own) != *rect =>
            {
                Some((*rect, *color))
            }
            _ => None,
        })
        .expect("the tooltip is shown")
}

#[test]
fn a_tooltip_flipped_below_paints_over_the_tooltip_control_below() {
    let mut app = App::mount_with_size(
        Column::new()
            .child(Button::new("Top").tooltip("The top button's tooltip"))
            .child(
                Button::new("Below")
                    .tooltip("The lower tooltip")
                    .width(300.0)
                    .height(60.0),
            ),
        320,
        200,
    );
    app.frame();
    let top = app.find_widget(Role::Button, Some("Top")).unwrap();
    let below = app.find_widget(Role::Button, Some("Below")).unwrap();
    let rect = app.scene().composited_rect(top);
    let at = Point {
        x: rect.x + rect.width / 2.0,
        y: rect.y + rect.height / 2.0,
    };
    app.update_pointer_proximity(Point {
        x: at.x + 1.0,
        ..at
    });
    app.frame();
    app.update_pointer_proximity(at);
    app.frame();

    let (tip, color) = tooltip_background(&app, top);
    let lower = app.scene().composited_rect(below);
    assert!(tip.y >= rect.bottom(), "{tip:?} flipped below {rect:?}");
    // A point in the tooltip's top padding, above its text, over the button below.
    let probe = Point {
        x: tip.x + tip.width / 2.0,
        y: tip.y + 1.5,
    };
    assert!(lower.contains(probe), "{probe:?} lies on {lower:?}");

    let Some(rgba) = app.render_rgba8() else {
        eprintln!("skipping: no GPU adapter");
        return;
    };
    let got = pixel(&app, &rgba, probe.x, probe.y);
    let near = |a: u8, b: u8| a.abs_diff(b) <= 2;
    assert!(
        near(got[0], color.r) && near(got[1], color.g) && near(got[2], color.b),
        "pixel {got:?} at {probe:?} is not the tooltip's {color:?}"
    );
}

/// A sidebar's scrolling list beside a panel: the row's tooltip is wider than
/// the list. It paints over the panel, past the list's scroll viewport, and over
/// controls there that carry tooltips themselves, while a button laid over the
/// row stays on top of the row and keeps its press.
#[test]
fn a_list_rows_tooltip_leaves_its_scroll_view_and_covers_the_panel_beside_it() {
    let mut rows = Column::new();
    for index in 0..12 {
        rows = rows.child(
            Stack::new()
                .size(100.0, 30.0)
                .child(
                    ListRow::new(format!("row {index}"))
                        .width(100.0)
                        .height(30.0)
                        .tooltip("a tooltip much wider than the narrow row it belongs to")
                        .on_click(|| {}),
                )
                .child(
                    Button::new(format!("close {index}"))
                        .width(20.0)
                        .height(20.0)
                        .on_click(|| {}),
                ),
        );
    }
    let mut app = App::mount_with_size(
        Row::new()
            .child(
                Scroll::new()
                    .label("sidebar")
                    .size(100.0, 200.0)
                    .child(rows),
            )
            .child(
                Button::new("panel")
                    .tooltip("the panel")
                    .width(400.0)
                    .height(200.0),
            ),
        500,
        200,
    );
    app.frame();
    let sidebar = app.find_widget(Role::ScrollView, Some("sidebar")).unwrap();
    let panel = app.find_widget(Role::Button, Some("panel")).unwrap();
    // The row starts below the window, so its tooltip was placed for a row there.
    app.scene_mut()
        .set_scroll_offset(sidebar, Point { x: 0.0, y: 150.0 });
    app.frame();
    let row = app.find_widget(Role::Button, Some("row 9")).unwrap();
    let close = app.find_widget(Role::Button, Some("close 9")).unwrap();
    let over = app.scene().composited_rect(close);
    assert_eq!(
        app.hit_test(Point {
            x: over.x + 5.0,
            y: over.y + 5.0,
        }),
        Some(close)
    );
    let rect = app.scene().composited_rect(row);
    app.update_pointer_proximity(Point {
        x: rect.right() - 10.0,
        y: rect.y + rect.height / 2.0,
    });
    app.frame();

    let tip_node = *app.scene().node(row).unwrap().children.first().unwrap();
    let Primitive::SolidRect {
        rect: tip, color, ..
    } = app.scene().paint(tip_node).unwrap().primitives[0]
    else {
        panic!("the tooltip's background comes first");
    };
    let (offset, clip) = app.scene().composite_context(tip_node);
    let tip = Rect::new(tip.x + offset.x, tip.y + offset.y, tip.width, tip.height);
    assert_eq!(color.a, 255, "the tooltip is shown");
    assert!(
        (rect.y - tip.bottom() - 8.0).abs() < 0.1,
        "{tip:?} {rect:?}"
    );
    let probe = Point {
        x: tip.right() - 20.0,
        y: tip.y + 1.5,
    };
    assert!(clip.contains(probe), "{clip:?} cuts the tooltip");
    assert!(app.scene().composited_rect(panel).contains(probe));

    if let Some(rgba) = app.render_rgba8() {
        let got = pixel(&app, &rgba, probe.x, probe.y);
        let near = |a: u8, b: u8| a.abs_diff(b) <= 2;
        assert!(
            near(got[0], color.r) && near(got[1], color.g) && near(got[2], color.b),
            "pixel {got:?} at {probe:?} is not the tooltip's {color:?}"
        );
    } else {
        eprintln!("skipping the pixels: no GPU adapter");
    }

    // The pointer goes: the tooltip's node leaves the draw list again.
    app.update_pointer_proximity(Point { x: 490.0, y: 190.0 });
    app.frame();
    assert!(!app.scene().is_visible(tip_node));
}
