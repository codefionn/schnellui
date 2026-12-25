use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use crate::a11y::Role;
use crate::scene::{Point, Size, WidgetId};
use crate::widgets::{
    Button, Column, ContextMenu, ContextMenuItem, Dialog, List, ListItem, ListRow, Pad, Scroll,
    Slider, Stack, Text, TextInput, View,
};
use crate::windowed::headless::{HeadlessHost, PointerButton, PointerRoute, TouchPhase};
use crate::{App, FocusedInputEvent, FocusedInputResult, RawPointerAction, RawWheelDelta};

const FRAME: Duration = Duration::from_millis(16);

fn mount(view: impl View) -> HeadlessHost {
    let mut app = App::mount_with_size(view, 400, 300);
    app.frame();
    HeadlessHost::new(app)
}

fn find(host: &HeadlessHost, role: Role, name: &str) -> WidgetId {
    host.app()
        .find_widget(role, Some(name))
        .unwrap_or_else(|| panic!("no {role:?} {name:?}"))
}

fn centre(host: &HeadlessHost, role: Role, name: &str) -> Point {
    let r = host.app().scene().composited_rect(find(host, role, name));
    Point {
        x: r.x + r.width / 2.0,
        y: r.y + r.height / 2.0,
    }
}

fn at(p: Point, dx: f32, dy: f32) -> Point {
    Point {
        x: p.x + dx,
        y: p.y + dy,
    }
}

fn counter() -> (Rc<Cell<u32>>, impl FnMut()) {
    let count = Rc::new(Cell::new(0));
    let seen = count.clone();
    (count, move || seen.set(seen.get() + 1))
}

/// Sixty rows with a button on top, in a window that shows a few of them.
fn page(on_click: impl FnMut() + 'static) -> HeadlessHost {
    let mut rows = List::new();
    for i in 0..60 {
        rows = rows.child(ListItem::new(format!("Row {i}")));
    }
    mount(
        Scroll::new().fill().label("Page").scrollbar(true).child(
            Column::new()
                .child(Button::new("Top").on_click(on_click))
                .child(
                    Slider::new(50.0, 0.0, 100.0)
                        .name("Level")
                        .on_change(|_| {}),
                )
                .child(rows),
        ),
    )
}

fn offset(host: &HeadlessHost) -> f32 {
    let page = host
        .app()
        .scene()
        .preorder()
        .find(|&id| {
            host.app()
                .scene()
                .a11y(id)
                .is_some_and(|a| a.name.as_deref() == Some("Page"))
        })
        .expect("a viewport named Page");
    host.app().scene().scroll_offset(page).y
}

fn idle(host: &HeadlessHost) {
    assert_eq!(host.touch_state(), ("idle".into(), 0));
    assert_eq!(host.pointer(), None, "no pointer stays behind");
}

#[test]
fn a_tap_clicks_once_and_leaves_no_hover() {
    let (clicks, on_click) = counter();
    let mut host = mount(Pad::all(20.0).child(Button::new("Go").on_click(on_click)));
    let go = centre(&host, Role::Button, "Go");
    host.touch(TouchPhase::Down, 0, go);
    assert_eq!(clicks.get(), 0, "a finger that is down may still scroll");
    host.touch(TouchPhase::Move, 0, at(go, 3.0, -4.0));
    host.touch(TouchPhase::Up, 0, at(go, 3.0, -4.0));
    assert_eq!(clicks.get(), 1);
    idle(&host);
}

#[test]
fn sliding_off_a_button_does_not_click_it() {
    let (clicks, on_click) = counter();
    let mut host = mount(Pad::all(20.0).child(Button::new("Go").on_click(on_click)));
    let go = centre(&host, Role::Button, "Go");
    host.touch(TouchPhase::Down, 0, go);
    host.touch(TouchPhase::Move, 0, at(go, 60.0, 0.0));
    host.touch(TouchPhase::Move, 0, go);
    host.touch(TouchPhase::Up, 0, go);
    assert_eq!(clicks.get(), 0);
    idle(&host);
}

#[test]
fn a_cancelled_tap_does_nothing() {
    let (clicks, on_click) = counter();
    let mut host = mount(Pad::all(20.0).child(Button::new("Go").on_click(on_click)));
    let go = centre(&host, Role::Button, "Go");
    host.touch(TouchPhase::Down, 0, go);
    host.touch(TouchPhase::Cancel, 0, go);
    host.touch(TouchPhase::Up, 0, go);
    assert_eq!(clicks.get(), 0);
    idle(&host);
}

#[test]
fn a_swipe_scrolls_by_its_way_past_the_slop_and_clicks_nothing() {
    let (clicks, on_click) = counter();
    let mut host = page(on_click);
    let top = centre(&host, Role::Button, "Top");
    let start = at(top, 0.0, 200.0);
    host.touch(TouchPhase::Down, 0, start);
    host.touch(TouchPhase::Move, 0, at(start, 0.0, -30.0));
    assert_eq!(offset(&host), 22.0);
    host.touch(TouchPhase::Move, 0, at(start, 0.0, -130.0));
    assert_eq!(offset(&host), 122.0);
    host.touch(TouchPhase::Move, 0, at(start, 0.0, -100.0));
    assert_eq!(offset(&host), 92.0, "the content follows the finger back");
    // It rests before it lifts, so nothing flings.
    host.advance(Duration::from_millis(200));
    host.touch(TouchPhase::Up, 0, at(start, 0.0, -100.0));
    assert!(!host.animating());
    assert_eq!(offset(&host), 92.0);
    assert_eq!(clicks.get(), 0);
    idle(&host);
}

#[test]
fn a_swipe_that_starts_on_a_button_scrolls() {
    let (clicks, on_click) = counter();
    let mut host = page(on_click);
    let top = centre(&host, Role::Button, "Top");
    host.touch(TouchPhase::Down, 0, at(top, 0.0, 0.0));
    host.touch(TouchPhase::Move, 0, at(top, 0.0, -10.0));
    host.touch(TouchPhase::Up, 0, at(top, 0.0, -10.0));
    assert!((offset(&host) - 2.0).abs() < 0.01);
    assert_eq!(clicks.get(), 0);
}

fn flick(host: &mut HeadlessHost) {
    let from = Point { x: 60.0, y: 250.0 };
    host.swipe(from, at(from, 0.0, -160.0), 8, Duration::from_millis(10));
}

#[test]
fn a_flick_flings_on_to_the_same_place_at_any_frame_rate() {
    let mut ends = Vec::new();
    for step in [4, 16, 100, 5000] {
        let mut host = page(|| {});
        flick(&mut host);
        let lifted = offset(&host);
        assert!(host.animating(), "a flick goes on");
        host.run_animations(Duration::from_millis(step), Duration::from_secs(20), |_| {});
        assert!(!host.animating());
        assert!(offset(&host) > lifted + 200.0);
        ends.push(offset(&host));
    }
    for end in &ends {
        assert!((end - ends[0]).abs() < 0.05, "{ends:?}");
    }
}

#[test]
fn a_shift_at_the_lift_does_not_fling_a_finger_that_rested() {
    let mut host = page(|| {});
    let p = Point { x: 60.0, y: 250.0 };
    host.touch(TouchPhase::Down, 0, p);
    for dy in [-30.0, -60.0, -90.0] {
        host.advance(Duration::from_millis(10));
        host.touch(TouchPhase::Move, 0, at(p, 0.0, dy));
    }
    host.advance(Duration::from_millis(80));
    host.touch(TouchPhase::Up, 0, at(p, 0.0, -90.5));
    assert!(!host.animating());
    assert_eq!(offset(&host), 82.5);
}

/// A finger that scrolls and the fling after it re-render every frame.
#[test]
fn a_scroll_by_touch_and_its_fling_allocate_nothing() {
    let mut host = page(|| {});
    let p = Point { x: 60.0, y: 280.0 };
    let mut y = 0.0;
    let mut step = |host: &mut HeadlessHost| {
        y -= 6.0;
        host.advance(FRAME);
        host.touch(TouchPhase::Move, 0, at(p, 0.0, y));
    };
    host.touch(TouchPhase::Down, 0, p);
    for _ in 0..25 {
        step(&mut host);
    }
    let before = offset(&host);
    let pan = allocation_counter::measure(|| {
        for _ in 0..5 {
            step(&mut host);
        }
    });
    assert_eq!(offset(&host), before + 30.0);
    assert_eq!(pan.count_total, 0, "pan");
    host.touch(TouchPhase::Up, 0, at(p, 0.0, y));
    host.advance(FRAME);
    let before = offset(&host);
    let fling = allocation_counter::measure(|| {
        for _ in 0..5 {
            host.advance(FRAME);
        }
    });
    assert!(offset(&host) > before);
    assert_eq!(fling.count_total, 0, "fling");
}

#[test]
fn a_finger_stops_a_fling_without_clicking() {
    let (clicks, on_click) = counter();
    let mut host = page(on_click);
    flick(&mut host);
    host.advance(FRAME);
    let caught = offset(&host);
    let p = Point { x: 60.0, y: 100.0 };
    host.touch(TouchPhase::Down, 0, p);
    host.advance(Duration::from_secs(1));
    assert_eq!(offset(&host), caught);
    host.touch(TouchPhase::Up, 0, p);
    assert_eq!(clicks.get(), 0);
    idle(&host);
}

#[test]
fn a_wheel_a_key_and_a_click_stop_a_fling() {
    use crate::windowed::headless::HostKey;
    let inputs: [fn(&mut HeadlessHost); 3] = [
        |host| host.wheel(1.0),
        |host| host.key(&HostKey::Escape, false, false),
        |host| {
            host.click_at(Point { x: 200.0, y: 2.0 })
                .then_some(())
                .unwrap()
        },
    ];
    for input in inputs {
        let mut host = page(|| {});
        host.pointer_move(Point { x: 60.0, y: 100.0 });
        flick(&mut host);
        assert!(host.animating());
        input(&mut host);
        assert!(!host.animating());
    }
}

#[test]
fn a_fling_ends_at_the_end_of_the_content() {
    let mut host = page(|| {});
    for _ in 0..30 {
        flick(&mut host);
    }
    host.run_animations(FRAME, Duration::from_secs(20), |_| {});
    let end = offset(&host);
    flick(&mut host);
    host.advance(FRAME);
    assert!(!host.animating(), "nothing is left to scroll");
    assert_eq!(offset(&host), end);
}

#[test]
fn a_second_finger_takes_the_scroll_over_without_a_jump() {
    let mut host = page(|| {});
    let (a, b) = (Point { x: 60.0, y: 250.0 }, Point { x: 200.0, y: 120.0 });
    host.touch(TouchPhase::Down, 1, a);
    host.touch(TouchPhase::Move, 1, at(a, 0.0, -108.0));
    assert_eq!(offset(&host), 100.0);
    host.touch(TouchPhase::Down, 2, b);
    host.touch(TouchPhase::Up, 1, at(a, 0.0, -108.0));
    assert_eq!(offset(&host), 100.0);
    host.touch(TouchPhase::Move, 2, at(b, 0.0, -40.0));
    assert_eq!(offset(&host), 140.0);
    host.advance(Duration::from_millis(100));
    host.touch(TouchPhase::Up, 2, at(b, 0.0, -40.0));
    idle(&host);
}

#[test]
fn two_fingers_put_down_and_lifted_click_nothing() {
    let (clicks, on_click) = counter();
    let mut host = page(on_click);
    let top = centre(&host, Role::Button, "Top");
    host.touch(TouchPhase::Down, 1, top);
    host.touch(TouchPhase::Down, 2, at(top, 5.0, 0.0));
    host.advance(Duration::from_secs(1));
    host.touch(TouchPhase::Up, 1, top);
    host.touch(TouchPhase::Up, 2, at(top, 5.0, 0.0));
    assert_eq!(clicks.get(), 0);
    idle(&host);
}

fn level(host: &HeadlessHost) -> String {
    let id = find(host, Role::Slider, "Level");
    host.app().scene().a11y(id).unwrap().value.clone().unwrap()
}

#[test]
fn a_slider_on_a_page_scrubs_sideways_and_scrolls_up_and_down() {
    let mut host = page(|| {});
    let slider = centre(&host, Role::Slider, "Level");
    host.touch(TouchPhase::Down, 0, slider);
    host.touch(TouchPhase::Move, 0, at(slider, 1.0, -30.0));
    host.touch(TouchPhase::Up, 0, at(slider, 1.0, -30.0));
    assert_eq!(level(&host), "50");
    assert!(offset(&host) > 0.0);

    let mut host = page(|| {});
    host.touch(TouchPhase::Down, 0, slider);
    host.touch(TouchPhase::Move, 0, at(slider, 40.0, 5.0));
    host.touch(TouchPhase::Up, 0, at(slider, 40.0, 5.0));
    assert_ne!(level(&host), "50");
    assert_eq!(offset(&host), 0.0);
    idle(&host);
}

#[test]
fn a_finger_drags_the_scrollbar_thumb() {
    let mut host = page(|| {});
    let thumb = Point { x: 395.0, y: 8.0 };
    host.touch(TouchPhase::Down, 0, thumb);
    host.touch(TouchPhase::Move, 0, at(thumb, 0.0, 60.0));
    assert!(host.pointer_state().contains("\"scrollbar_drag\":true"));
    assert!(
        offset(&host) > 60.0,
        "the thumb moves the content the other way"
    );
    host.touch(TouchPhase::Up, 0, at(thumb, 0.0, 60.0));
    assert!(host.pointer_state().contains("\"scrollbar_drag\":false"));
    idle(&host);
}

#[test]
fn a_finger_moves_a_dialog_by_its_title() {
    let mut host = mount(
        Stack::new().fill().child(
            Dialog::new("Notes")
                .modeless()
                .non_fixed()
                .movable()
                .at(40.0, 40.0)
                .size(200.0, 120.0)
                .child(Text::new("Body")),
        ),
    );
    let place = |host: &HeadlessHost| {
        let id = find(host, Role::Dialog, "Notes");
        host.app().scene().layout(id).unwrap().rect
    };
    let before = place(&host);
    let title = Point {
        x: before.x + 40.0,
        y: before.y + 10.0,
    };
    host.touch(TouchPhase::Down, 0, title);
    host.touch(TouchPhase::Move, 0, at(title, 0.0, 30.0));
    host.touch(TouchPhase::Up, 0, at(title, 20.0, 30.0));
    let after = place(&host);
    assert_eq!((after.x - before.x, after.y - before.y), (20.0, 30.0));
    idle(&host);
}

fn shelf(dropped: Rc<Cell<bool>>, clicks: Rc<Cell<u32>>) -> HeadlessHost {
    mount(
        Column::new()
            .gap(40.0)
            .child(
                Button::new("Card")
                    .on_drag_start(|| {})
                    .on_click(move || clicks.set(clicks.get() + 1)),
            )
            .child(Button::new("Bin").on_drop(move || dropped.set(true))),
    )
}

#[test]
fn a_finger_drags_and_drops() {
    let (dropped, clicks) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
    let mut host = shelf(dropped.clone(), clicks.clone());
    let card = centre(&host, Role::Button, "Card");
    let bin = centre(&host, Role::Button, "Bin");
    host.touch(TouchPhase::Down, 0, card);
    host.touch(TouchPhase::Move, 0, at(card, 0.0, 40.0));
    host.touch(TouchPhase::Move, 0, bin);
    host.touch(TouchPhase::Up, 0, bin);
    assert!(dropped.get());
    assert_eq!(clicks.get(), 0);
    idle(&host);
}

#[test]
fn a_cancelled_drag_drops_nothing() {
    let (dropped, clicks) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
    let mut host = shelf(dropped.clone(), clicks.clone());
    let card = centre(&host, Role::Button, "Card");
    let bin = centre(&host, Role::Button, "Bin");
    host.touch(TouchPhase::Down, 0, card);
    host.touch(TouchPhase::Move, 0, bin);
    host.touch(TouchPhase::Cancel, 0, bin);
    assert!(!dropped.get());
    assert_eq!(clicks.get(), 0);
    assert!(!host.app().content_drag_pending());
    idle(&host);
}

#[test]
fn a_long_press_picks_a_card_up_and_a_lift_puts_it_back() {
    let (dropped, clicks) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
    let mut host = shelf(dropped.clone(), clicks.clone());
    let card = centre(&host, Role::Button, "Card");
    host.long_press(card);
    assert_eq!(clicks.get(), 0);
    idle(&host);
    host.tap(card);
    assert_eq!(clicks.get(), 1);
}

fn menu_row(picked: Rc<Cell<bool>>, opened: Rc<Cell<u32>>) -> HeadlessHost {
    mount(
        Pad::all(20.0).child(
            ListRow::new("Report")
                .on_click(move || opened.set(opened.get() + 1))
                .context_menu(
                    ContextMenu::new()
                        .item(ContextMenuItem::new("Rename").on_select(move || picked.set(true))),
                ),
        ),
    )
}

#[test]
fn a_long_press_opens_the_context_menu_and_a_tap_picks_from_it() {
    let (picked, opened) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
    let mut host = menu_row(picked.clone(), opened.clone());
    let row = centre(&host, Role::Button, "Report");
    host.touch(TouchPhase::Down, 0, row);
    host.advance(Duration::from_millis(499));
    assert!(!host.app().context_menu_is_open());
    host.advance(Duration::from_millis(1));
    assert!(host.app().context_menu_is_open(), "opens under the finger");
    host.touch(TouchPhase::Up, 0, row);
    assert!(host.app().context_menu_is_open(), "the lift leaves it open");
    assert_eq!(opened.get(), 0, "a long press is no tap");
    let rename = centre(&host, Role::MenuItem, "Rename");
    host.tap(rename);
    assert!(picked.get());
    assert!(!host.app().context_menu_is_open());
}

#[test]
fn a_late_frame_does_not_turn_a_tap_into_a_long_press() {
    let (picked, opened) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
    let mut host = menu_row(picked, opened.clone());
    let row = centre(&host, Role::Button, "Report");
    // Both events waited while the app was busy.
    host.set_batching(true);
    host.touch(TouchPhase::Down, 0, row);
    host.touch(TouchPhase::Up, 0, row);
    host.set_batching(false);
    host.advance(Duration::from_secs(2));
    assert!(!host.app().context_menu_is_open());
    assert_eq!(opened.get(), 1);
}

#[test]
fn a_long_press_selects_a_word_and_offers_the_menu() {
    let mut host = mount(Pad::all(20.0).child(TextInput::new("hello world").width(200.0)));
    let id = host.app().find_widget(Role::TextInput, None).unwrap();
    let r = host.app().scene().layout(id).unwrap().rect;
    let word = Point {
        x: r.x + 24.0,
        y: r.y + r.height / 2.0,
    };
    host.touch(TouchPhase::Down, 0, word);
    host.advance(Duration::from_millis(600));
    assert_eq!(host.app().selected_text().as_deref(), Some("hello"));
    assert!(!host.app().context_menu_is_open());
    host.touch(TouchPhase::Up, 0, word);
    assert_eq!(host.app().selected_text().as_deref(), Some("hello"));
    assert!(host.app().context_menu_is_open());
    idle(&host);
}

#[test]
fn a_double_tap_selects_a_word_with_a_finger_s_aim() {
    let mut host = mount(Pad::all(20.0).child(TextInput::new("hello world").width(200.0)));
    let id = host.app().find_widget(Role::TextInput, None).unwrap();
    let r = host.app().scene().layout(id).unwrap().rect;
    let word = Point {
        x: r.x + 20.0,
        y: r.y + r.height / 2.0,
    };
    host.tap(word);
    host.advance(Duration::from_millis(120));
    host.tap(at(word, 12.0, 6.0));
    assert_eq!(host.app().selected_text().as_deref(), Some("hello"));
}

#[test]
fn a_long_press_shows_the_tooltip_until_the_lift() {
    let (clicks, on_click) = counter();
    let mut host = mount(
        Pad::all(60.0).child(
            Button::new("Save")
                .tooltip("Save the draft")
                .on_click(on_click),
        ),
    );
    let save = centre(&host, Role::Button, "Save");
    host.touch(TouchPhase::Down, 0, save);
    assert!(host.pointer().is_none());
    host.advance(Duration::from_millis(600));
    assert!(host.pointer().is_some(), "the finger hovers");
    host.touch(TouchPhase::Up, 0, save);
    assert_eq!(clicks.get(), 0);
    idle(&host);
}

#[test]
fn the_mouse_takes_over_from_a_finger() {
    let (clicks, on_click) = counter();
    let mut host = page(on_click);
    let top = centre(&host, Role::Button, "Top");
    let far = Point { x: 60.0, y: 250.0 };
    host.pointer_move(top);
    host.touch(TouchPhase::Down, 0, far);
    // X11 drags the mouse pointer along; it must not hover or scroll.
    host.pointer_move(far);
    assert_eq!(host.pointer(), None);
    host.pointer_move(top);
    host.press(PointerButton::Left);
    assert_eq!(clicks.get(), 1, "the click lands where the mouse is");
    host.release(PointerButton::Left);
    host.touch(TouchPhase::Move, 0, at(far, 0.0, -100.0));
    host.touch(TouchPhase::Up, 0, at(far, 0.0, -100.0));
    assert_eq!(offset(&host), 0.0);
    assert_eq!(clicks.get(), 1);
}

#[test]
fn a_mouse_that_never_moved_clicks_where_it_rests_after_a_touch() {
    let (clicks, on_click) = counter();
    let mut host = page(on_click);
    let top = centre(&host, Role::Button, "Top");
    host.pointer_move(top);
    host.tap(Point { x: 300.0, y: 280.0 });
    assert_eq!(clicks.get(), 0);
    host.press(PointerButton::Left);
    host.release(PointerButton::Left);
    assert_eq!(clicks.get(), 1);
}

#[test]
fn losing_the_focus_forgets_the_fingers() {
    let mut host = page(|| {});
    let p = Point { x: 60.0, y: 250.0 };
    host.touch(TouchPhase::Down, 0, p);
    host.touch(TouchPhase::Move, 0, at(p, 0.0, -58.0));
    host.window_focus(false);
    idle(&host);
    host.touch(TouchPhase::Move, 0, at(p, 0.0, -200.0));
    host.touch(TouchPhase::Up, 0, at(p, 0.0, -200.0));
    assert_eq!(offset(&host), 50.0);
    // The next touch starts afresh.
    host.touch(TouchPhase::Down, 1, p);
    host.touch(TouchPhase::Move, 1, at(p, 0.0, -18.0));
    assert_eq!(offset(&host), 60.0);
}

#[test]
fn a_finger_scrolls_a_raw_surface_with_wheel_pixels() {
    let mut app = App::mount_with_size(Pad::all(10.0).child(TextInput::new("shell")), 400, 300);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    app.register_focused_input_handler(Role::TextInput, None, move |event| {
        let FocusedInputEvent::Pointer(event) = event else {
            return FocusedInputResult::Ignored;
        };
        match event.action {
            RawPointerAction::Wheel(RawWheelDelta::Pixels { x, y }) => {
                log.borrow_mut().push((x, y));
                FocusedInputResult::Handled
            }
            _ => FocusedInputResult::Ignored,
        }
    });
    app.frame();
    let mut host = HeadlessHost::new(app);
    let p = Point { x: 40.0, y: 26.0 };
    host.touch(TouchPhase::Down, 0, p);
    host.touch(TouchPhase::Move, 0, at(p, 0.0, 18.0));
    host.touch(TouchPhase::Move, 0, at(p, 3.0, 118.0));
    host.touch(TouchPhase::Up, 0, at(p, 3.0, 118.0));
    assert_eq!(*seen.borrow(), [(0.0, 10.0), (3.0, 100.0)]);
    idle(&host);
}

#[test]
fn a_pan_and_a_fling_go_on_across_a_theme_rebuild() {
    let view = || {
        let mut rows = List::new();
        for i in 0..60 {
            rows = rows.child(ListItem::new(format!("Row {i}")));
        }
        Scroll::new().fill().label("Page").child(rows)
    };
    let mut app = App::mount_themed_with_size_scaled(
        crate::ThemeMode::Fixed(crate::theme::LIGHT),
        view,
        400,
        300,
        1.0,
    );
    app.frame();
    let mut host = HeadlessHost::new(app);
    let p = Point { x: 60.0, y: 280.0 };
    host.touch(TouchPhase::Down, 0, p);
    host.touch(TouchPhase::Move, 0, at(p, 0.0, -58.0));
    host.set_theme(crate::theme::DARK);
    host.touch(TouchPhase::Move, 0, at(p, 0.0, -98.0));
    assert_eq!(offset(&host), 90.0);
    for i in 1..=5 {
        host.advance(FRAME);
        host.touch(TouchPhase::Move, 0, at(p, 0.0, -98.0 - 25.0 * i as f32));
    }
    host.touch(TouchPhase::Up, 0, at(p, 0.0, -223.0));
    let lifted = offset(&host);
    host.set_theme(crate::theme::LIGHT);
    assert!(host.animating());
    host.run_animations(FRAME, Duration::from_secs(20), |_| {});
    assert!(offset(&host) > lifted + 100.0);
}

#[test]
fn the_debug_server_drives_a_finger() {
    let (clicks, on_click) = counter();
    let mut host = page(on_click);
    host.set_route(PointerRoute::Debug);
    let top = centre(&host, Role::Button, "Top");
    host.tap(top);
    assert_eq!(clicks.get(), 1);
    let p = Point { x: 60.0, y: 250.0 };
    host.touch(TouchPhase::Down, 7, p);
    host.touch(TouchPhase::Move, 7, at(p, 0.0, -58.0));
    assert_eq!(host.touch_state(), ("pan".into(), 1));
    assert_eq!(offset(&host), 50.0);
    host.touch(TouchPhase::Cancel, 7, p);
    idle(&host);
}

#[test]
fn a_scale_change_ends_the_gesture() {
    let mut host = page(|| {});
    let size: Size = host.app().size();
    host.touch(TouchPhase::Down, 0, Point { x: 60.0, y: 250.0 });
    host.scale_factor_changed(2.0);
    idle(&host);
    assert!(size.width > 0.0);
}
