//! A window that moves to a monitor with another scale factor follows it: a
//! themed app rebuilds at the new scale and keeps its logical size and state;
//! a one-shot mount, which cannot rebuild, keeps its scale and its size.

use super::*;
use crate::windowed::headless::{HeadlessHost, HostKey};
use schnellui::a11y::Role;
use schnellui::signal::create_signal;
use schnellui::widgets::{Column, Text, TextInput, Theme};

fn view(text: schnellui::signal::Signal<String>) -> impl FnMut() -> Column {
    move || {
        Column::new()
            .child(Text::new("Name"))
            .child(TextInput::new(text.get()).on_input(move |v: &str| text.set(v.to_owned())))
    }
}

/// The texel sizes of the label's glyphs: rasterized for the scale.
fn glyph_rows(app: &App) -> Vec<(i32, i32)> {
    let id = app.find_widget(Role::Label, Some("Name")).unwrap();
    app.scene()
        .paint(id)
        .unwrap()
        .primitives
        .iter()
        .filter_map(|p| match p {
            schnellui::scene::Primitive::GlyphQuad { atlas_uv, .. } => {
                Some((atlas_uv.width as i32, atlas_uv.height as i32))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_themed_app_rebuilds_at_the_new_scale() {
    let text = create_signal(String::from("Ada"));
    let mut host = HeadlessHost::new(App::mount_themed_with_size_scaled(
        ThemeMode::Fixed(Theme::default()),
        view(text),
        300,
        200,
        1.0,
    ));
    host.frame();
    let field = host.app().find_widget(Role::TextInput, None).unwrap();
    host.app_mut().focus(Some(field));
    host.key(&HostKey::Text("x".into()), false, false);
    host.scale_factor_changed(2.0);
    assert_eq!(host.app().scale(), 2.0);
    assert_eq!(host.app().size().width, 300.0);
    assert_eq!(host.app().size().height, 200.0);
    assert_eq!(text.get(), "Adax", "state carries over");
    let fresh = App::mount_themed_with_size_scaled(
        ThemeMode::Fixed(Theme::default()),
        view(create_signal(String::from("Adax"))),
        300,
        200,
        2.0,
    );
    assert!(!glyph_rows(&fresh).is_empty());
    assert_ne!(
        glyph_rows(&fresh),
        glyph_rows(HeadlessHost::new(App::mount_with_size(Text::new("Name"), 300, 200)).app())
    );
    assert_eq!(
        glyph_rows(host.app()),
        glyph_rows(&fresh),
        "glyphs drawn for the new scale"
    );
    // Back to the first monitor.
    host.scale_factor_changed(1.0);
    assert_eq!(host.app().scale(), 1.0);
    assert_eq!(host.app().size().width, 300.0);
}

#[test]
fn a_one_shot_mount_keeps_its_scale_and_size() {
    let mut host = HeadlessHost::new(App::mount_with_size(Text::new("Name"), 300, 200));
    host.frame();
    host.scale_factor_changed(2.0);
    assert_eq!(host.app().scale(), 1.0);
    assert_eq!(host.app().size().width, 300.0);
    assert_eq!(host.app().size().height, 200.0);
}

/// The pointer rests over the window while it moves to a monitor with
/// another scale factor. The rebuilt app starts with no pointer of its own and
/// the cursor's logical position moved with the scale, so hover goes to what
/// is under it now, and a later layout change keeps it there.
#[test]
fn hover_follows_the_resting_pointer_across_a_scale_change() {
    use schnellui::widgets::Button;

    let view = || {
        let mut col = Column::new().gap(4.0);
        for i in 0..12 {
            col = col.child(Button::new(format!("Button {i}")));
        }
        col
    };
    let mut host = HeadlessHost::new(App::mount_themed_with_size_scaled(
        ThemeMode::Fixed(Theme::default()),
        view,
        300,
        400,
        1.0,
    ));
    host.frame();
    let first = host
        .app()
        .find_widget(Role::Button, Some("Button 3"))
        .unwrap();
    let r = host.app().scene().layout(first).unwrap().rect;
    host.pointer_move(schnellui::scene::Point {
        x: r.x + 10.0,
        y: r.y + r.height / 2.0,
    });
    let fault = |host: &HeadlessHost| {
        let app = host.app();
        crate::widgets::probes::hover_disagrees(
            &app.widgets,
            app.scene(),
            host.pointer().unwrap(),
            app.hover_hold.get().is_some(),
        )
    };
    assert_eq!(fault(&host), None);
    host.scale_factor_changed(1.5);
    assert_eq!(host.app().scale(), 1.5);
    assert_eq!(fault(&host), None, "after the scale change");
    host.resize(200.0, 500.0);
    assert_eq!(fault(&host), None, "after a resize");
}
