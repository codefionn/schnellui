//! Keyboard focus and the text caret scroll every enclosing `Scroll` the least
//! distance that shows them, as a browser does. Pointer focus does not scroll,
//! because the target is already under the pointer.

use super::*;
use schnellui::a11y::Role;
use schnellui::scene::{Rect, WidgetId};
use schnellui::widgets::{
    Button, Column, Dropdown, DropdownOption, List, ListItem, Radio, Scroll, Tab, TabBar, Table,
    TextArea, TextInput,
};

fn offset(app: &App, scroll: WidgetId) -> f32 {
    app.scene().scroll_offset(scroll).y
}

/// Whether `id`'s laid-out rect lies inside `scroll`'s visible window.
fn visible_in(app: &App, scroll: WidgetId, id: WidgetId) -> bool {
    let viewport = app.scene().layout(scroll).unwrap().rect;
    let rect = app.scene().layout(id).unwrap().rect;
    let top = viewport.y + offset(app, scroll);
    rect.y >= top - 0.5 && rect.bottom() <= top + viewport.height + 0.5
}

fn buttons(n: usize) -> Column {
    let mut col = Column::new().gap(8.0);
    for i in 0..n {
        col = col.child(Button::new(format!("Button {i}")));
    }
    col
}

fn button(app: &App, i: usize) -> WidgetId {
    let name = format!("Button {i}");
    app.find_widget(Role::Button, Some(name.as_str())).unwrap()
}

fn scroll_of(app: &App) -> WidgetId {
    app.find_widget(Role::ScrollView, None).unwrap()
}

fn caret_area_rect(app: &App, id: WidgetId) -> Rect {
    app.scene().layout(id).unwrap().rect
}

#[test]
fn tab_through_a_form_taller_than_its_viewport_keeps_the_focus_visible() {
    let mut app = App::mount_with_size(
        Scroll::new().size(300.0, 120.0).child(buttons(20)),
        400,
        300,
    );
    app.frame();
    let sv = scroll_of(&app);
    for i in 0..20 {
        assert!(app.dispatch_key(UiKey::Tab { shift: false }));
        assert_eq!(app.focused_widget(), Some(button(&app, i)));
        assert!(visible_in(&app, sv, button(&app, i)), "button {i} visible");
    }
    // Wrapping back to the first scrolls back up; Shift+Tab walks down again.
    assert!(app.dispatch_key(UiKey::Tab { shift: false }));
    assert_eq!(offset(&app, sv), 0.0);
    assert!(app.dispatch_key(UiKey::Tab { shift: true }));
    assert!(visible_in(&app, sv, button(&app, 19)));
    assert!(offset(&app, sv) > 0.0);
}

#[test]
fn a_visible_focus_target_does_not_move_the_viewport() {
    let mut app =
        App::mount_with_size(Scroll::new().size(300.0, 300.0).child(buttons(3)), 400, 400);
    app.frame();
    let sv = scroll_of(&app);
    assert!(app.focus(Some(button(&app, 2))));
    assert_eq!(offset(&app, sv), 0.0);
}

#[test]
fn programmatic_focus_and_the_accesskit_focus_action_scroll_to_the_control() {
    let mut app = App::mount_with_size(
        Scroll::new().size(300.0, 120.0).child(buttons(20)),
        400,
        300,
    );
    app.frame();
    let sv = scroll_of(&app);
    let last = button(&app, 19);
    assert!(app.focus(Some(last)));
    assert!(visible_in(&app, sv, last));
    assert!(app.focus(Some(button(&app, 0))));
    assert_eq!(offset(&app, sv), 0.0);

    let request = |action, target| accesskit_action::ActionRequest {
        action,
        target_tree: accesskit_reexport::TreeId::ROOT,
        target_node: schnellui::a11y::to_access_id(target),
        data: None,
    };
    let mid = button(&app, 12);
    assert!(app.dispatch_action(&request(accesskit_action::Action::Focus, mid)));
    assert!(visible_in(&app, sv, mid));
}

/// A dropdown opens by a remount that keeps focus on its trigger. Its list
/// floats below the trigger, so a trigger at a viewport's lower edge opened
/// a list the viewport cut off; the reveal now takes in the open list.
#[test]
fn focusing_an_open_dropdown_reveals_its_list_too() {
    let mut col = Column::new().gap(8.0).child(buttons(2));
    let mut dropdown = Dropdown::new("Mode").open(true);
    for name in ["Off", "Balanced", "Quiet"] {
        dropdown = dropdown.option(DropdownOption::new(name));
    }
    col = col.child(dropdown).child(buttons(6));
    let mut app = App::mount_with_size(Scroll::new().size(300.0, 200.0).child(col), 400, 400);
    app.frame();
    let sv = scroll_of(&app);
    let trigger = app.find_widget(Role::ComboBox, Some("Mode")).unwrap();
    let quiet = app.find_widget(Role::ListBoxOption, Some("Quiet")).unwrap();
    assert!(visible_in(&app, sv, trigger));
    assert!(!visible_in(&app, sv, quiet));
    assert!(app.focus(Some(trigger)));
    assert!(visible_in(&app, sv, quiet), "the open list shows whole");
    assert!(visible_in(&app, sv, trigger), "and its trigger with it");
}

#[test]
fn the_accesskit_scroll_into_view_action_reveals_any_node_without_clicking_it() {
    use std::cell::Cell;
    use std::rc::Rc;
    let clicks = Rc::new(Cell::new(0));
    let counted = clicks.clone();
    let mut col = Column::new().gap(8.0);
    for i in 0..20 {
        col = if i == 15 {
            let counted = counted.clone();
            col.child(Button::new("Target").on_click(move || counted.set(counted.get() + 1)))
        } else {
            col.child(Button::new(format!("Button {i}")))
        };
    }
    let mut app = App::mount_with_size(Scroll::new().size(300.0, 120.0).child(col), 400, 300);
    app.frame();
    let sv = scroll_of(&app);
    let target = app.find_widget(Role::Button, Some("Target")).unwrap();
    assert!(!visible_in(&app, sv, target));
    let request = accesskit_action::ActionRequest {
        action: accesskit_action::Action::ScrollIntoView,
        target_tree: accesskit_reexport::TreeId::ROOT,
        target_node: schnellui::a11y::to_access_id(target),
        data: None,
    };
    assert!(app.dispatch_action(&request));
    assert!(visible_in(&app, sv, target));
    assert_eq!(clicks.get(), 0, "revealing is not activating");
    assert_eq!(app.focused_widget(), None, "revealing is not focusing");
}

#[test]
fn nested_scrolls_are_revealed_innermost_first() {
    let inner = Scroll::new()
        .label("inner")
        .size(260.0, 100.0)
        .child(buttons(12));
    let outer = Scroll::new().label("outer").size(300.0, 150.0).child(
        Column::new()
            .child(Button::new("Before"))
            .child(inner)
            .child(buttons(10)),
    );
    let mut app = App::mount_with_size(outer, 400, 400);
    app.frame();
    let inner_id = app.find_widget(Role::ScrollView, Some("inner")).unwrap();
    let outer_id = app.find_widget(Role::ScrollView, Some("outer")).unwrap();
    let deep = button(&app, 11);
    assert!(app.focus(Some(deep)));
    assert!(offset(&app, inner_id) > 0.0, "inner scrolled");
    // The inner window sits inside the outer one: the control is on screen.
    let shift = offset(&app, inner_id);
    let viewport = app.scene().layout(outer_id).unwrap().rect;
    let rect = app.scene().layout(deep).unwrap().rect;
    let top = viewport.y + offset(&app, outer_id);
    assert!(rect.y - shift >= top - 0.5);
    assert!(rect.bottom() - shift <= top + viewport.height + 0.5);
}

#[test]
fn an_inner_scroll_that_is_already_scrolled_is_revealed_where_it_now_shows_the_control() {
    let inner = Scroll::new()
        .label("inner")
        .size(260.0, 100.0)
        .child(buttons(12));
    let outer = Scroll::new().label("outer").size(300.0, 90.0).child(
        Column::new()
            .child(Button::new("Before"))
            .child(inner)
            .child(buttons(10)),
    );
    let mut app = App::mount_with_size(outer, 400, 400);
    app.frame();
    let inner_id = app.find_widget(Role::ScrollView, Some("inner")).unwrap();
    let outer_id = app.find_widget(Role::ScrollView, Some("outer")).unwrap();
    // Down at the end of the inner list, with the outer scrolled to show it.
    assert!(app.focus(Some(button(&app, 11))));
    assert!(offset(&app, inner_id) > 0.0 && offset(&app, outer_id) > 0.0);
    // Back up to a row near the start of the inner list: the inner scroll
    // moves up to it, and the outer one has to follow to where the inner
    // window now shows it, which is above what the outer window shows.
    let target = button(&app, 6);
    assert!(app.focus(Some(target)));
    let drawn = app.scene().composited_rect(target);
    let laid = app.scene().layout(target).unwrap().rect;
    assert!(
        (drawn.height - laid.height).abs() < 0.5,
        "the control is drawn whole at {drawn:?}, laid out as {laid:?}"
    );
}

#[test]
fn arrowing_down_a_list_in_a_scroll_follows_the_focused_row() {
    let mut list = List::new();
    for i in 0..30 {
        list = list.child(ListItem::new(format!("Item {i}")));
    }
    let mut app = App::mount_with_size(Scroll::new().size(300.0, 120.0).child(list), 400, 300);
    app.frame();
    let sv = scroll_of(&app);
    assert!(app.dispatch_key(UiKey::Tab { shift: false }));
    for _ in 0..29 {
        assert!(app.dispatch_key(UiKey::Down { shift: false }));
        let focused = app.focused_widget().unwrap();
        assert!(visible_in(&app, sv, focused), "focused row stays visible");
    }
    let last = app.focused_widget().unwrap();
    assert!(offset(&app, sv) > 0.0);
    assert!(app.dispatch_key(UiKey::Home {
        shift: false,
        ctrl: false
    }));
    assert!(visible_in(&app, sv, app.focused_widget().unwrap()));
    assert_ne!(app.focused_widget(), Some(last));
    assert_eq!(offset(&app, sv), 0.0);
}

#[test]
fn arrowing_down_a_table_in_a_scroll_follows_the_focus() {
    let mut table = Table::new().columns(["A", "B"]).selected_row(0);
    for i in 0..30 {
        table = table.row([format!("r{i}"), format!("c{i}")]);
    }
    let mut app = App::mount_with_size(Scroll::new().size(300.0, 120.0).child(table), 400, 300);
    app.frame();
    let sv = scroll_of(&app);
    assert!(app.dispatch_key(UiKey::Tab { shift: false }));
    for _ in 0..25 {
        app.dispatch_key(UiKey::Down { shift: false });
        assert!(visible_in(&app, sv, app.focused_widget().unwrap()));
    }
    assert!(offset(&app, sv) > 0.0);
}

#[test]
fn arrowing_through_radios_in_a_scroll_follows_the_focus() {
    let mut radios = Column::new().child(Column::new().gap(40.0));
    let mut group = Column::new().gap(30.0);
    for i in 0..8 {
        group = group.child(Radio::new(i == 0).name(format!("Opt {i}")).row(40.0));
    }
    radios = radios.child(group);
    let mut app = App::mount_with_size(Scroll::new().size(300.0, 120.0).child(radios), 400, 300);
    app.frame();
    let sv = scroll_of(&app);
    assert!(app.dispatch_key(UiKey::Tab { shift: false }));
    for _ in 0..6 {
        app.dispatch_key(UiKey::Down { shift: false });
        assert!(visible_in(&app, sv, app.focused_widget().unwrap()));
    }
    assert!(offset(&app, sv) > 0.0);
}

#[test]
fn tabbing_to_a_tab_bar_below_the_fold_scrolls_to_it() {
    let mut bar = TabBar::new();
    for i in 0..3 {
        bar = bar.child(Tab::new(format!("Tab {i}")));
    }
    let mut app = App::mount_with_size(
        Scroll::new()
            .size(300.0, 60.0)
            .child(Column::new().child(buttons(8)).child(bar)),
        400,
        300,
    );
    app.frame();
    let sv = scroll_of(&app);
    for _ in 0..9 {
        assert!(app.dispatch_key(UiKey::Tab { shift: false }));
        assert!(visible_in(&app, sv, app.focused_widget().unwrap()));
    }
}

#[test]
fn pointer_focus_does_not_scroll() {
    let mut app = App::mount_with_size(
        Scroll::new().size(300.0, 120.0).child(buttons(20)),
        400,
        300,
    );
    app.frame();
    let sv = scroll_of(&app);
    // A control half under the bottom edge: a click focuses it in place.
    let target = (0..20)
        .map(|i| button(&app, i))
        .find(|&b| !visible_in(&app, sv, b) && app.scene().layout(b).unwrap().rect.y < 120.0)
        .expect("a partly visible button");
    assert!(app.pointer_focus(Some(target)));
    assert_eq!(offset(&app, sv), 0.0);
}

fn area_text(lines: usize) -> String {
    (0..lines)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn caret_visible(app: &App, sv: WidgetId, area: WidgetId, row: usize, rows: usize) -> bool {
    let rect = caret_area_rect(app, area);
    let viewport = app.scene().layout(sv).unwrap().rect;
    // The first row sits under the area's top padding, the last above its
    // bottom padding; the fixed 12px padding and a ~20px line is enough for
    // the check to be about the row, not the whole box.
    let line_h = (rect.height - 24.0) / rows as f32;
    let top = rect.y + 12.0 + row as f32 * line_h;
    let visible_top = viewport.y + offset(app, sv);
    top >= visible_top - 0.5 && top + line_h <= visible_top + viewport.height + 0.5
}

#[test]
fn typing_and_arrowing_past_the_viewport_follow_the_caret_in_a_text_area() {
    let mut app = App::mount_with_size(
        Scroll::new()
            .size(300.0, 120.0)
            .child(TextArea::new(String::new())),
        400,
        300,
    );
    app.frame();
    let sv = scroll_of(&app);
    let area = app.find_widget(Role::MultilineTextInput, None).unwrap();
    assert!(app.focus(Some(area)));
    let n = 12;
    for i in 0..n {
        assert!(app.dispatch_key(UiKey::Char("x")));
        assert!(app.dispatch_key(UiKey::Enter));
        app.frame();
        assert!(caret_visible(&app, sv, area, i + 1, i + 2), "typed row {i}");
    }
    assert!(offset(&app, sv) > 0.0);
    // Up walks the caret back to the top; the viewport follows it.
    for r in (0..n).rev() {
        assert!(app.dispatch_key(UiKey::Up { shift: false }));
        app.frame();
        assert!(caret_visible(&app, sv, area, r, n + 1), "up to row {r}");
    }
    assert_eq!(offset(&app, sv), 0.0);
    for r in 1..=n {
        assert!(app.dispatch_key(UiKey::Down { shift: false }));
        app.frame();
        assert!(caret_visible(&app, sv, area, r, n + 1), "down to row {r}");
    }
}

#[test]
fn paste_in_a_text_area_follows_the_caret() {
    let mut app = App::mount_with_size(
        Scroll::new()
            .size(300.0, 120.0)
            .child(TextArea::new(String::new())),
        400,
        300,
    );
    app.frame();
    let sv = scroll_of(&app);
    let area = app.find_widget(Role::MultilineTextInput, None).unwrap();
    assert!(app.focus(Some(area)));
    assert!(app.paste_text(&area_text(30)));
    app.frame();
    assert!(
        caret_visible(&app, sv, area, 29, 30),
        "paste lands the caret in view"
    );
    assert!(offset(&app, sv) > 0.0);
}

#[test]
fn the_caret_of_a_single_line_input_in_a_scroll_is_revealed_by_typing() {
    let mut app = App::mount_with_size(
        Scroll::new()
            .size(300.0, 120.0)
            .child(Column::new().child(buttons(12)).child(TextInput::new(""))),
        400,
        300,
    );
    app.frame();
    let sv = scroll_of(&app);
    let input = app.find_widget(Role::TextInput, None).unwrap();
    // Focus by the pointer leaves the viewport; typing then brings it in.
    assert!(app.pointer_focus(Some(input)));
    assert_eq!(offset(&app, sv), 0.0);
    assert!(app.dispatch_key(UiKey::Char("x")));
    app.frame();
    assert!(visible_in(&app, sv, input));
}

#[test]
fn a_remount_keeps_the_restored_scroll_offset() {
    let build = || {
        Scroll::new()
            .label("page")
            .restoration_key("page")
            .size(300.0, 120.0)
            .child(buttons(20))
    };
    let mut app = App::mount_with_size(build(), 400, 300);
    app.frame();
    let sv = scroll_of(&app);
    assert!(app.dispatch_key(UiKey::Tab { shift: false }));
    assert!(app.dispatch_scroll(sv, 80.0));
    let at = offset(&app, sv);
    let mut replacement = App::mount_with_size(build(), 400, 300);
    replacement.inherit_remount_state(&app);
    replacement.frame();
    assert_eq!(offset(&replacement, scroll_of(&replacement)), at);
}

/// The outermost edge of the keyboard ring on `id`, as a rect.
fn ring_rect(app: &App, id: WidgetId) -> Option<Rect> {
    app.scene()
        .paint(id)?
        .primitives
        .iter()
        .rev()
        .find_map(|p| match *p {
            schnellui::scene::Primitive::StrokeRect { rect, width, .. }
                if width == schnellui::widgets::FOCUS_RING_W =>
            {
                Some(rect)
            }
            _ => None,
        })
}

/// The ring may poke out of the content itself, where the first and last
/// control sit at its ends and there is nothing further to scroll to; every
/// other ring has to lie inside the window.
fn assert_ring_shown(app: &App, sv: WidgetId, i: usize, what: &str) {
    let viewport = app.scene().layout(sv).unwrap().rect;
    let ring = ring_rect(app, button(app, i)).expect("ring");
    let top = viewport.y + offset(app, sv);
    if offset(app, sv) > 0.0 {
        assert!(
            ring.y >= top - 0.01,
            "{what} {i}: ring top {} < {top}",
            ring.y
        );
    }
    if i < 19 {
        let bottom = top + viewport.height;
        assert!(
            ring.bottom() <= bottom + 0.01,
            "{what} {i}: ring bottom {} past {bottom}",
            ring.bottom()
        );
    }
}

#[test]
fn tab_to_a_control_at_the_viewport_edge_shows_its_whole_ring() {
    let mut app = App::mount_with_size(
        Scroll::new().size(300.0, 120.0).child(buttons(20)),
        400,
        300,
    );
    app.frame();
    let sv = scroll_of(&app);
    for i in 0..20 {
        assert!(app.dispatch_key(UiKey::Tab { shift: false }));
        assert_ring_shown(&app, sv, i, "button");
    }
    for i in (0..19).rev() {
        assert!(app.dispatch_key(UiKey::Tab { shift: true }));
        assert_ring_shown(&app, sv, i, "back");
    }
}

fn rows_viewport(scrollbar: bool) -> Scroll {
    let mut col = Column::new().gap(2.0);
    for i in 0..40 {
        col = col.child(schnellui::widgets::Text::new(format!("Row {i}")));
    }
    Scroll::new()
        .label("Rows")
        .scrollbar(scrollbar)
        .size(200.0, 100.0)
        .child(col)
}

/// A viewport with nothing focusable inside is a Tab stop. Scrolling it, by
/// the keys it now answers to, repainted its scrollbar chrome over the ring.
#[test]
fn a_focused_scroll_view_keeps_its_ring_while_the_keyboard_scrolls_it() {
    for scrollbar in [false, true] {
        let mut app = App::mount_with_size(rows_viewport(scrollbar), 400, 300);
        app.frame();
        let sv = scroll_of(&app);
        assert!(app.dispatch_key(UiKey::Tab { shift: false }));
        assert_eq!(app.focused_widget(), Some(sv));
        let viewport = app.scene().layout(sv).unwrap().rect;
        let ring = |app: &App| ring_rect(app, sv);
        let at_rest = ring(&app).unwrap_or_else(|| panic!("no ring (scrollbar {scrollbar})"));
        assert!(app.focus_ring_shown());
        for _ in 0..3 {
            assert!(app.dispatch_key(UiKey::Down { shift: false }));
            app.frame();
            assert!(offset(&app, sv) > 0.0);
            assert!(app.focus_ring_shown(), "scrollbar {scrollbar}");
            // Fixed to the viewport frame, inside it, whatever the offset.
            assert_eq!(ring(&app), Some(at_rest), "scrollbar {scrollbar}");
            assert!(at_rest.x >= viewport.x && at_rest.right() <= viewport.right());
            assert!(at_rest.y >= viewport.y && at_rest.bottom() <= viewport.bottom());
        }
        // The ring and AccessKit agree.
        let access = app.scene().a11y(sv).unwrap();
        assert!(schnellui::a11y::StateFlags(access.state)
            .contains(schnellui::a11y::StateFlags::FOCUSED));
        // Blurring takes the ring, and the scrollbar chrome stays.
        assert!(app.dispatch_key(UiKey::Tab { shift: false }) || app.focus(None));
        assert!(ring(&app).is_none(), "scrollbar {scrollbar}");
        if scrollbar {
            assert_eq!(app.scene().paint(sv).unwrap().primitives.len(), 2);
        }
    }
}

/// Whether the keyboard ring of `id` lies wholly inside the horizontal extent
/// the control may paint in (every enclosing viewport's clip).
fn ring_inside_clip_sides(app: &App, id: WidgetId) -> Result<(), String> {
    let ring = ring_rect(app, id).ok_or("no ring")?;
    let (offset, clip) = app.scene().composite_context(id);
    let (left, right) = (ring.x + offset.x, ring.right() + offset.x);
    if left < clip.x - 0.01 || right > clip.right() + 0.01 {
        return Err(format!(
            "ring {left}..{right} cut by clip {}..{}",
            clip.x,
            clip.right()
        ));
    }
    Ok(())
}

/// A control flush with the side of a viewport has no room outside its box
/// for the ring to stand in, and scrolling cannot make any. The ring steps in
/// at that side rather than being cut off.
#[test]
fn a_control_flush_with_the_viewport_side_shows_its_whole_ring() {
    use schnellui::widgets::Checkbox;
    let panel = || {
        Column::new()
            .width(200.0)
            .gap(8.0)
            .child(Button::new("Flush").width(200.0))
            .child(Checkbox::new(false))
    };
    let mut app = App::mount_with_size(Scroll::new().size(200.0, 120.0).child(panel()), 400, 300);
    app.frame();
    for _ in 0..2 {
        assert!(app.dispatch_key(UiKey::Tab { shift: false }));
        let id = app.focused_widget().unwrap();
        ring_inside_clip_sides(&app, id).unwrap();
    }
    // Nested viewports: the narrower one bounds the ring.
    let mut app = App::mount_with_size(
        Scroll::new().size(300.0, 200.0).child(
            Column::new()
                .width(300.0)
                .child(Scroll::new().size(150.0, 100.0).child(panel_flush(150.0))),
        ),
        400,
        300,
    );
    app.frame();
    assert!(app.dispatch_key(UiKey::Tab { shift: false }));
    let id = app.focused_widget().unwrap();
    ring_inside_clip_sides(&app, id).unwrap();
}

fn panel_flush(width: f32) -> Column {
    Column::new()
        .width(width)
        .child(Button::new("Flush").width(width))
}

#[test]
fn arrows_walk_the_buttons_of_a_list() {
    let mut list = List::new();
    for i in 0..5 {
        list = list.child(crate::widgets::Button::new(format!("Row {i}")));
    }
    let mut app = App::mount_with_size(Scroll::new().size(300.0, 200.0).child(list), 400, 300);
    app.frame();
    assert!(app.dispatch_key(UiKey::Tab { shift: false }));
    let first = app.focused_widget().unwrap();
    assert!(app.dispatch_key(UiKey::Down { shift: false }));
    let second = app.focused_widget().unwrap();
    assert_ne!(first, second, "Down moves to the next row");
    assert!(app.dispatch_key(UiKey::Up { shift: false }));
    assert_eq!(app.focused_widget(), Some(first), "Up goes back");
}

/// A wrapping text area whose top a scroll cut off, focused by Tab right after
/// a relayout that leaves its box as it was (a window resized to its own size,
/// a scale factor that did not change). The reveal waits for that layout and
/// must find the caret row where it would without the wait. On the way, layout
/// measured the area with and without the scrollbar's gutter and left its row
/// table describing the other width.
#[test]
fn a_wrapped_area_focused_before_a_same_size_relayout_reveals_its_caret_row() {
    let mount = || {
        let mut app = notes_page();
        // Nothing focused: Down scrolls the page.
        assert!(app.dispatch_key(UiKey::Down { shift: false }));
        app
    };
    let mut drawn = mount();
    drawn.frame();
    drawn.resize(300.0, 200.0);
    drawn.frame();
    assert!(drawn.dispatch_key(UiKey::Tab { shift: false }));
    drawn.frame();

    let mut waiting = mount();
    waiting.resize(300.0, 200.0);
    assert!(waiting.dispatch_key(UiKey::Tab { shift: false }));
    waiting.frame();

    let area = waiting.find_widget(Role::MultilineTextInput, None).unwrap();
    assert_eq!(waiting.focused_widget(), Some(area));
    assert_eq!(
        offset(&waiting, scroll_of(&waiting)),
        offset(&drawn, scroll_of(&drawn)),
        "the reveal read a stale row table"
    );
}

/// The window shrinks and Page Down arrives before the next frame. The page
/// is the viewport the window has now, not the one it had: the same as when
/// a frame came between them.
#[test]
fn page_down_right_after_a_resize_pages_by_the_new_viewport() {
    let mount = || {
        let mut app = App::mount_with_size(Scroll::new().fill().child(buttons(20)), 320, 220);
        app.frame();
        app
    };
    let mut drawn = mount();
    drawn.resize(320.0, 90.0);
    drawn.frame();
    assert!(drawn.dispatch_key(UiKey::PageDown));
    drawn.frame();

    let mut waiting = mount();
    waiting.resize(320.0, 90.0);
    assert!(waiting.dispatch_key(UiKey::PageDown));
    waiting.frame();

    assert!(offset(&drawn, scroll_of(&drawn)) < 90.0);
    assert_eq!(
        offset(&waiting, scroll_of(&waiting)),
        offset(&drawn, scroll_of(&drawn)),
        "Page Down paged by the viewport of the last frame"
    );
}

/// A short scrolling page with a two-row wrapping text area, laid out once.
fn notes_page() -> App {
    use schnellui::widgets::{Pad, Text, WrapMode};

    let mut page = Column::new()
        .gap(8.0)
        .child(Text::new("Notes"))
        .child(
            TextArea::new("a first line\nand a second")
                .rows(2)
                .wrap(WrapMode::Word),
        )
        .child(Button::new("Save"));
    for tag in ["red", "green", "blue", "gold"] {
        page = page.child(Button::new(format!("Tag {tag}")));
    }
    let mut app = App::mount_with_size(
        Column::new()
            .fill()
            .child(
                Scroll::new()
                    .fill()
                    .scrollbar(true)
                    .child(Pad::all(12.0).child(page)),
            )
            .child(Pad::all(6.0).child(Text::new("Footer"))),
        300,
        200,
    );
    app.frame();
    app
}

/// An input-method commit lands in a text area and queues a reveal of its
/// caret for the next frame; an assistive scroll action arrives before that
/// frame. The action scrolls from where the reveal puts the viewport, as it
/// does when a frame comes between them, and the reveal does not take the
/// scroll back afterwards.
#[test]
fn an_accesskit_scroll_after_an_edit_is_not_taken_back_by_its_reveal() {
    use crate::RawImeEvent;

    let mount = || {
        let mut app = notes_page();
        assert!(app.dispatch_key(UiKey::Down { shift: false }));
        app.frame();
        assert!(app.dispatch_key(UiKey::Tab { shift: false }));
        app.frame();
        app
    };
    let scroll_down = |app: &mut App| {
        let request = accesskit_action::ActionRequest {
            action: accesskit_action::Action::ScrollDown,
            target_tree: accesskit_reexport::TreeId::ROOT,
            target_node: schnellui::a11y::to_access_id(scroll_of(app)),
            data: None,
        };
        app.dispatch_action(&request)
    };

    let mut drawn = mount();
    drawn.dispatch_ime(RawImeEvent::Commit("仮名".into()));
    drawn.frame();
    assert!(scroll_down(&mut drawn));
    drawn.frame();

    let mut waiting = mount();
    waiting.dispatch_ime(RawImeEvent::Commit("仮名".into()));
    assert!(scroll_down(&mut waiting));
    waiting.frame();

    assert_eq!(
        offset(&waiting, scroll_of(&waiting)),
        offset(&drawn, scroll_of(&drawn)),
        "the edit's reveal took the scroll back"
    );
}

/// A page scrolled to its end, then the window shrinks and a wheel notch
/// arrives before the next frame. The wheel moves the viewport the window
/// has now and stops at its end, the same as when a frame came between them.
#[test]
fn a_wheel_right_after_a_resize_stops_at_the_new_end() {
    use crate::windowed::headless::{HeadlessHost, HostKey};

    let run = |batched: bool| {
        let mut host = HeadlessHost::new(App::mount_with_size(
            Scroll::new().fill().child(buttons(20)),
            300,
            220,
        ));
        host.frame();
        host.pointer_move(schnellui::scene::Point { x: 4.0, y: 4.0 });
        host.key(&HostKey::Tab, false, false);
        host.key(&HostKey::End, false, false);
        host.set_batching(batched);
        host.resize(60.0, 44.0);
        host.wheel(1.0);
        host.set_batching(false);
        let app = host.app();
        offset(app, scroll_of(app))
    };
    assert_eq!(run(true), run(false), "the wheel read the last frame's end");
}

/// A composition in a text area queues a reveal of its cursor for the next
/// frame; Tab moves focus on before that frame. The reveal still shows the
/// cursor first, as it does when a frame comes between them, and the reveal
/// of the newly focused control does not replace it.
#[test]
fn tab_right_after_a_preedit_keeps_the_preedit_reveal() {
    use crate::RawImeEvent;

    let run = |framed: bool| {
        let mut app = notes_page();
        assert!(app.dispatch_key(UiKey::End {
            shift: false,
            ctrl: false,
        }));
        app.frame();
        assert!(app.dispatch_key(UiKey::Tab { shift: false }));
        app.frame();
        app.dispatch_key(UiKey::SelectAll);
        app.frame();
        app.dispatch_ime(RawImeEvent::Preedit {
            text: "k".into(),
            cursor: Some((1, 1)),
        });
        if framed {
            app.frame();
        }
        assert!(app.dispatch_key(UiKey::Tab { shift: false }));
        app.frame();
        offset(&app, scroll_of(&app))
    };
    assert_eq!(run(false), run(true), "the preedit's reveal was dropped");
}

/// A composition queues a reveal of its cursor for the next frame, and an
/// assistive "scroll into view" on the viewport arrives before that frame.
/// The composition's reveal runs first, as it does when a frame comes between
/// them, rather than giving way to the one the action asks for.
#[test]
fn an_accesskit_scroll_into_view_right_after_a_preedit_keeps_its_reveal() {
    use crate::RawImeEvent;

    let run = |framed: bool| {
        let mut app = notes_page();
        assert!(app.dispatch_key(UiKey::Tab { shift: false }));
        app.frame();
        app.dispatch_key(UiKey::PageDown);
        app.frame();
        app.dispatch_ime(RawImeEvent::Preedit {
            text: "k".into(),
            cursor: Some((1, 1)),
        });
        if framed {
            app.frame();
        }
        let request = accesskit_action::ActionRequest {
            action: accesskit_action::Action::ScrollIntoView,
            target_tree: accesskit_reexport::TreeId::ROOT,
            target_node: schnellui::a11y::to_access_id(scroll_of(&app)),
            data: None,
        };
        app.dispatch_action(&request);
        app.frame();
        offset(&app, scroll_of(&app))
    };
    assert_eq!(run(false), run(true), "the preedit's reveal was dropped");
}

/// Cut everything out of a text area in a scrolled page, then paste it back.
/// Whether a frame comes between the two or both arrive in one burst, the
/// page ends where the caret puts it: the second edit first lets the first
/// one's layout and reveal run.
#[test]
fn a_cut_and_paste_in_one_burst_scroll_like_two_frames() {
    use schnellui::widgets::{Pad, Text, WrapMode};

    let run = |frame_between: bool| {
        let view = Column::new().fill().child(
            Scroll::new().fill().label("Notes").scrollbar(true).child(
                Pad::all(12.0).child(
                    Column::new()
                        .gap(8.0)
                        .child(Text::new("Notes"))
                        .child(
                            TextArea::new("a first line\nand a second")
                                .rows(2)
                                .wrap(WrapMode::Word),
                        )
                        .child(buttons(5)),
                ),
            ),
        );
        let mut app = App::mount_with_size(view, 300, 200);
        app.frame();
        let area = app.find_widget(Role::MultilineTextInput, None).unwrap();
        let sv = scroll_of(&app);
        assert!(app.pointer_focus(Some(area)));
        assert!(app.dispatch_scroll(sv, 48.0));
        app.frame();
        assert!(app.dispatch_edit_key(schnellui::widgets::EditKey::SelectAll));
        let text = app.selected_text().expect("all of it");
        assert!(app.delete_text_selection());
        if frame_between {
            app.frame();
        }
        assert!(app.paste_text(&text));
        app.frame();
        offset(&app, sv)
    };
    assert_eq!(run(false), run(true));
}

/// A window moves to a monitor of another scale while a virtual list is
/// scrolled near its end, so the rows it measured at the old scale come out
/// a little taller at the new one. Shift+Tab from the scrollbar focuses the
/// last row in view; once the rows the reveal scrolled to are built and
/// measured, that row shows in full.
#[test]
fn a_row_revealed_after_a_scale_change_shows_in_full() {
    use crate::windowed::headless::{HeadlessHost, HostKey, PointerButton};
    use schnellui::scene::Point;
    use schnellui::widgets::{Pad, Row, Theme, VirtualList, VirtualListController};

    let controller = VirtualListController::new(0_u32..60, 30.0);
    let mut host = HeadlessHost::new(App::mount_themed_with_size_scaled(
        ThemeMode::Fixed(Theme::default()),
        move || {
            let mut bar = Row::new().gap(6.0);
            for name in ["Append", "Prepend", "Trim", "Reset"] {
                bar = bar.child(Button::new(name));
            }
            Column::new()
                .gap(6.0)
                .child(Pad::all(8.0).child(bar))
                .child(
                    VirtualList::new(controller.clone(), |key: &u32| {
                        Button::new(format!("Row {key}"))
                    })
                    .label("Rows")
                    .size(300.0, 150.0)
                    .scrollbar(true),
                )
        },
        340,
        240,
        1.5,
    ));
    host.frame();
    // Drag the scrollbar thumb down to near the end of the list.
    let list = scroll_of(host.app());
    let viewport = host.app().scene().layout(list).unwrap().rect;
    let thumb = Point {
        x: viewport.right() - 7.0,
        y: viewport.y + 12.0,
    };
    host.press_at(thumb, PointerButton::Left);
    host.pointer_move(Point {
        x: 0.0,
        y: viewport.y + 119.0,
    });
    host.release(PointerButton::Left);
    assert!(offset(host.app(), list) > 1300.0);
    host.scale_factor_changed(2.0);
    host.key(&HostKey::Tab, true, false);

    let list = scroll_of(host.app());
    let focused = host.app().focused_widget().expect("a row has focus");
    assert!(
        visible_in(host.app(), list, focused),
        "{:?} at {:?} with the list at {}",
        host.app()
            .scene()
            .a11y(focused)
            .and_then(|a| a.name.clone()),
        host.app().scene().layout(focused).map(|l| l.rect),
        offset(host.app(), list)
    );
}

/// A composition in a text area of a scrolled page queues a reveal of its
/// cursor, and a drag already holding the area moves on before the next
/// frame. The drag reads the text where the reveal puts it, as it does when
/// a frame comes between them, so the page ends at the same offset either
/// way.
#[test]
fn a_text_drag_right_after_a_preedit_reads_the_revealed_page() {
    use crate::windowed::headless::{HeadlessHost, PointerButton};
    use crate::RawImeEvent;
    use schnellui::scene::Point;

    let run = |batched: bool| {
        let mut host = HeadlessHost::new(notes_page());
        let sv = scroll_of(host.app());
        assert!(host.app_mut().dispatch_scroll(sv, 48.0));
        host.frame();
        host.set_batching(batched);
        // On the area's first line, cut off by the top of the viewport.
        host.pointer_move(Point { x: 61.0, y: 0.0 });
        host.press(PointerButton::Left);
        host.ime(RawImeEvent::Preedit {
            text: "k".into(),
            cursor: Some((1, 1)),
        });
        host.pointer_move(Point { x: 144.0, y: 69.6 });
        host.release(PointerButton::Left);
        host.set_batching(false);
        host.frame();
        offset(host.app(), sv)
    };
    assert_eq!(
        run(true),
        run(false),
        "the drag read the page before the reveal"
    );
}
