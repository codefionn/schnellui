//! A pointer outside the window sends it nothing: a press there belongs to
//! whatever is under the pointer, and so do the moves and the release that
//! follow it. The headless host behaves the same, so a property that aims
//! past the window's edge does not click the control at the edge.

use super::*;
use crate::windowed::headless::{HeadlessHost, PointerButton};
use schnellui::a11y::Role;
use schnellui::scene::Point;
use schnellui::widgets::{Button, Column};
use std::cell::Cell;
use std::rc::Rc;

fn edge_button() -> (HeadlessHost, Rc<Cell<u32>>) {
    let clicks = Rc::new(Cell::new(0));
    let counter = clicks.clone();
    let mut host = HeadlessHost::new(App::mount_with_size(
        Column::new().child(Button::new("Edge").on_click(move || counter.set(counter.get() + 1))),
        200,
        100,
    ));
    host.frame();
    (host, clicks)
}

#[test]
fn a_click_outside_the_window_does_not_reach_it() {
    let (mut host, clicks) = edge_button();
    let edge = host.app().find_widget(Role::Button, None).unwrap();
    let r = host.app().scene().layout(edge).unwrap().rect;
    let inside = Point {
        x: r.x + 4.0,
        y: r.y + r.height / 2.0,
    };
    host.pointer_move(inside);
    assert!(host.pointer().is_some());
    // Straight left of the button, past the window's edge.
    let outside = Point {
        x: -20.0,
        y: inside.y,
    };
    host.pointer_move(outside);
    assert_eq!(host.pointer(), None, "the pointer left the window");
    assert!(!host.click_at(outside));
    host.press(PointerButton::Left);
    // Dragged in over the button and let go there: the press was not ours.
    host.pointer_move(inside);
    assert_eq!(host.pointer(), None, "another window holds the pointer");
    host.release(PointerButton::Left);
    assert_eq!(clicks.get(), 0);
    assert_eq!(
        host.pointer(),
        Some(inside),
        "the pointer is back over the button"
    );
    assert!(host.click_at(inside));
    assert_eq!(clicks.get(), 1);
}

#[test]
fn a_press_the_window_holds_follows_the_pointer_to_its_edge() {
    let (mut host, _) = edge_button();
    let edge = host.app().find_widget(Role::Button, None).unwrap();
    let r = host.app().scene().layout(edge).unwrap().rect;
    host.pointer_move(Point {
        x: r.x + 4.0,
        y: r.y + r.height / 2.0,
    });
    host.press(PointerButton::Left);
    host.pointer_move(Point { x: -50.0, y: -50.0 });
    assert_eq!(host.pointer(), Some(Point { x: 0.0, y: 0.0 }));
    host.release(PointerButton::Left);
}

#[test]
fn a_point_on_the_last_row_of_pixels_stays_where_it_is() {
    // The window reports the pointer anywhere short of its size, so a point
    // 0.6 of a pixel above the bottom edge is pressed there, by the handlers
    // as by the debug `drag` command, which takes the point as given.
    let (mut host, _) = edge_button();
    let low = Point { x: 10.0, y: 99.6 };
    host.pointer_move(low);
    assert_eq!(host.pointer(), Some(low));
    host.press(PointerButton::Left);
    let right = Point { x: 199.5, y: 99.6 };
    host.pointer_move(right);
    assert_eq!(host.pointer(), Some(right));
    host.release(PointerButton::Left);
}
