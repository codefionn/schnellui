//! A label cut with an ellipsis shows its whole text in a tooltip: a list
//! row's title or subtitle under the pointer and under keyboard focus, and an
//! ellipsized text under the pointer. A label that fits gets none.

use super::*;
use schnellui::a11y::Role;
use schnellui::scene::{Point, Primitive, WidgetId};
use schnellui::widgets::{Button, Column, ListRow, Stack, Text};

const LONG: &str = "a project name far too long for the narrow row it sits in";

/// Visible glyphs in the paint of `id` and of its children, where a list row
/// keeps its tooltip: a shown tooltip adds its label's.
fn glyphs(app: &App, id: WidgetId) -> usize {
    let own = app.scene().paint(id).map_or(0, |paint| {
        paint
            .primitives
            .iter()
            .filter(|p| matches!(p, Primitive::GlyphQuad { color, .. } if color.a != 0))
            .count()
    });
    let children = app.scene().node(id).map(|node| node.children.clone());
    own + children
        .into_iter()
        .flatten()
        .map(|child| glyphs(app, child))
        .sum::<usize>()
}

fn centre(app: &App, id: WidgetId) -> Point {
    let rect = app.scene().composited_rect(id);
    Point {
        x: rect.x + rect.width / 2.0,
        y: rect.y + rect.height / 2.0,
    }
}

#[test]
fn a_cut_row_title_shows_whole_in_its_tooltip() {
    let mut app = App::mount_with_size(
        Column::new()
            .gap(40.0)
            .child(ListRow::new(LONG).width(120.0).on_click(|| {}))
            .child(ListRow::new("short").width(120.0).on_click(|| {})),
        400,
        300,
    );
    app.frame();
    let long = app.find_widget(Role::Button, Some(LONG)).unwrap();
    let short = app.find_widget(Role::Button, Some("short")).unwrap();
    assert_eq!(app.tooltip_label(long).as_deref(), Some(LONG));
    assert_eq!(app.tooltip_label(short), None, "a title that fits has none");

    let hidden = glyphs(&app, long);
    app.update_pointer_proximity(centre(&app, long));
    app.frame();
    assert!(glyphs(&app, long) > hidden, "the pointer brings it up");
    app.update_pointer_proximity(Point { x: 390.0, y: 290.0 });
    app.frame();
    assert_eq!(glyphs(&app, long), hidden, "and takes it away");
}

#[test]
fn a_cut_subtitle_comes_before_the_rows_own_tooltip() {
    let mut app = App::mount_with_size(
        ListRow::new("main")
            .subtitle(LONG)
            .tooltip("ssh host")
            .width(140.0)
            .on_click(|| {}),
        400,
        200,
    );
    app.frame();
    let row = app.find_widget(Role::Button, Some("main")).unwrap();
    assert_eq!(
        app.tooltip_label(row).as_deref(),
        Some(format!("{LONG} · ssh host").as_str())
    );
}

#[test]
fn keyboard_focus_shows_a_cut_rows_tooltip() {
    let mut app = App::mount_with_size(
        Column::new()
            .gap(40.0)
            .child(ListRow::new(LONG).width(120.0).on_click(|| {}))
            .child(
                ListRow::new("plain")
                    .tooltip("words")
                    .width(120.0)
                    .on_click(|| {}),
            ),
        400,
        300,
    );
    app.frame();
    let long = app.find_widget(Role::Button, Some(LONG)).unwrap();
    let plain = app.find_widget(Role::Button, Some("plain")).unwrap();
    let hidden = glyphs(&app, long);
    let plain_hidden = glyphs(&app, plain);
    assert!(app.focus(Some(long)));
    app.frame();
    let shown = glyphs(&app, long);
    assert!(shown > hidden, "focus brings the whole title up");
    // The pointer moving elsewhere leaves it, as it is the keys'.
    app.update_pointer_proximity(Point { x: 390.0, y: 290.0 });
    app.frame();
    assert_eq!(glyphs(&app, long), shown);
    // A tooltip that says something else stays a pointer's matter.
    assert!(app.focus(Some(plain)));
    app.frame();
    assert_eq!(glyphs(&app, long), hidden, "it goes with the focus");
    assert_eq!(glyphs(&app, plain), plain_hidden);
}

#[test]
fn an_ellipsized_text_shows_whole_under_the_pointer_when_it_is_cut() {
    let view = Column::new()
        .gap(40.0)
        .child(
            Column::new()
                .width(120.0)
                .child(Text::new(LONG).size(14.0).ellipsis()),
        )
        .child(
            Column::new()
                .width(880.0)
                .child(Text::new("roomy").size(14.0).ellipsis()),
        );
    let mut app = App::mount_with_size(view, 900, 200);
    app.frame();
    let text = app.find_widget(Role::Label, Some(LONG)).unwrap();
    let roomy = app.find_widget(Role::Label, Some("roomy")).unwrap();
    assert_eq!(app.tooltip_label(text).as_deref(), Some(LONG));
    assert_eq!(app.tooltip_label(roomy), None, "a text that fits has none");
    let hidden = glyphs(&app, text);
    app.update_pointer_proximity(centre(&app, text));
    app.frame();
    assert!(glyphs(&app, text) > hidden);
}

#[test]
fn a_button_over_a_cut_text_still_takes_the_press() {
    // A tile's name under the tile's own button, as a call grid lays them out.
    let mut app = App::mount_with_size(
        Stack::new()
            .size(120.0, 40.0)
            .child(Text::new(LONG).size(14.0).ellipsis())
            .child(
                Button::new("Show larger")
                    .tooltip("Show larger")
                    .width(120.0)
                    .height(40.0)
                    .on_click(|| {}),
            ),
        400,
        200,
    );
    app.frame();
    let text = app.find_widget(Role::Label, Some(LONG)).unwrap();
    let button = app.find_widget(Role::Button, Some("Show larger")).unwrap();
    assert_eq!(app.tooltip_label(text).as_deref(), Some(LONG));
    assert_eq!(app.hit_test(centre(&app, text)), Some(button));
}

#[test]
fn a_long_tooltip_wraps_inside_the_window() {
    let long = "word ".repeat(80);
    let mut app = App::mount_with_size(
        ListRow::new(long.trim().to_owned())
            .width(120.0)
            .on_click(|| {}),
        900,
        400,
    );
    app.frame();
    let row = app.find_widget(Role::Button, Some(long.trim())).unwrap();
    app.update_pointer_proximity(centre(&app, row));
    app.frame();
    let tip = app.scene().node(row).unwrap().children[0];
    let paint = app.scene().paint(tip).unwrap();
    let own = app.scene().layout(row).unwrap().rect;
    let (mut left, mut right, mut tops) = (f32::MAX, f32::MIN, Vec::new());
    for primitive in &paint.primitives {
        if let Primitive::GlyphQuad { rect, color, .. } = primitive {
            if color.a != 0 {
                assert!(rect.bottom() <= own.y || rect.y >= own.bottom());
                left = left.min(rect.x);
                right = right.max(rect.right());
                tops.push((rect.y / 4.0).round() as i32);
            }
        }
    }
    tops.dedup();
    assert!(right - left <= 400.0 + 1.0, "{left}..{right}");
    assert!(tops.len() > 1, "it runs over several lines");
}
