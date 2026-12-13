use super::*;
use schnellui::a11y::Role;

/// With nothing focused, the scroll keys page the first viewport like a
/// browser scrolls its document: arrows a notch, Space/PageDown a page
/// (Shift+Space back), Home/End to the boundaries (SOUL §6.3).
#[test]
fn scroll_keys_page_the_viewport() {
    use schnellui::widgets::{Column, Scroll, Text};

    let view = {
        let mut col = Column::new().gap(2.0);
        for i in 0..40 {
            col = col.child(Text::new(format!("Row {i}")));
        }
        Scroll::new().size(320.0, 220.0).child(col)
    };
    let mut app = App::mount_with_size(view, 400, 300);
    app.frame();
    let sv = app.find_widget(Role::ScrollView, None).unwrap();
    let page = 220.0 - SCROLL_STEP;

    assert!(app.dispatch_key(UiKey::Down { shift: false }));
    assert_eq!(app.scene().scroll_offset(sv).y, SCROLL_STEP);
    assert!(app.dispatch_key(UiKey::Up { shift: false }));
    assert_eq!(app.scene().scroll_offset(sv).y, 0.0);
    assert!(app.dispatch_key(UiKey::PageDown));
    assert_eq!(app.scene().scroll_offset(sv).y, page);
    assert!(app.dispatch_key(UiKey::Space { shift: false }));
    assert_eq!(app.scene().scroll_offset(sv).y, 2.0 * page);
    assert!(app.dispatch_key(UiKey::Space { shift: true }));
    assert_eq!(app.scene().scroll_offset(sv).y, page);
    assert!(app.dispatch_key(UiKey::End {
        shift: false,
        ctrl: false
    }));
    let max = app.scene().scroll_offset(sv).y;
    assert!(max > 2.0 * page, "End pins to the far end");
    assert!(!app.dispatch_key(UiKey::PageDown), "already at the end");
    assert!(app.dispatch_key(UiKey::Home {
        shift: false,
        ctrl: false
    }));
    assert_eq!(app.scene().scroll_offset(sv).y, 0.0);
}

#[test]
fn content_remount_preserves_and_clamps_scroll_offset() {
    use schnellui::widgets::{Column, Scroll, Text};

    fn view(rows: usize) -> Scroll {
        let mut content = Column::new();
        for row in 0..rows {
            content = content.child(Text::new(format!("Row {row}")));
        }
        Scroll::new()
            .label("results")
            .size(240.0, 100.0)
            .scrollbar(true)
            .child(content)
    }

    let mut previous = App::mount_with_size(view(40), 320, 180);
    previous.frame();
    let previous_scroll = previous
        .find_widget(Role::ScrollView, Some("results"))
        .unwrap();
    assert!(schnellui::widgets::dispatch_scroll(
        &previous.widgets,
        &mut previous.scene,
        previous_scroll,
        240.0,
    ));

    let mut same_content = App::mount_with_size(view(40), 320, 180);
    same_content.inherit_scroll_offsets(&previous);
    same_content.frame();
    let same_scroll = same_content
        .find_widget(Role::ScrollView, Some("results"))
        .unwrap();
    assert_eq!(same_content.scene().scroll_offset(same_scroll).y, 240.0);

    let mut shorter = App::mount_with_size(view(8), 320, 180);
    shorter.inherit_scroll_offsets(&previous);
    shorter.frame();
    let shorter_scroll = shorter
        .find_widget(Role::ScrollView, Some("results"))
        .unwrap();
    let clamped = shorter.scene().scroll_offset(shorter_scroll).y;
    assert!(clamped < 240.0);
    assert!(clamped >= 0.0);
}

#[test]
fn remount_restores_a_scroll_at_zero_over_a_new_initial_offset() {
    use schnellui::widgets::{Column, Scroll, Text};

    fn view() -> Scroll {
        let mut content = Column::new();
        for row in 0..20 {
            content = content.child(Text::new(format!("Row {row}")));
        }
        Scroll::new()
            .label("results")
            .restoration_key("results-scroll")
            .initial_offset(80.0)
            .size(240.0, 100.0)
            .child(content)
    }

    let mut previous = App::mount_with_size(view(), 320, 180);
    previous.frame();
    let previous_scroll = previous
        .find_widget(Role::ScrollView, Some("results"))
        .unwrap();
    assert!(schnellui::widgets::dispatch_scroll(
        &previous.widgets,
        &mut previous.scene,
        previous_scroll,
        -80.0,
    ));
    assert_eq!(previous.scene().scroll_offset(previous_scroll).y, 0.0);

    let mut replacement = App::mount_with_size(view(), 320, 180);
    replacement.inherit_remount_state(&previous);
    replacement.frame();
    let replacement_scroll = replacement
        .find_widget(Role::ScrollView, Some("results"))
        .unwrap();
    assert_eq!(replacement.scene().scroll_offset(replacement_scroll).y, 0.0);
    assert_eq!(
        replacement
            .scene()
            .a11y(replacement_scroll)
            .unwrap()
            .value
            .as_deref(),
        Some("0")
    );
}

#[test]
fn remount_scroll_offsets_follow_component_refs_across_reordering() {
    use schnellui::widgets::{Column, ComponentRef, Scroll, Text, View as _};

    fn scroll(reference: ComponentRef) -> impl View {
        Scroll::new()
            .label("duplicate")
            .size(180.0, 80.0)
            .child(
                Column::new()
                    .child(Text::new("row 1"))
                    .child(Text::new("row 2"))
                    .child(Text::new("row 3")),
            )
            .with_ref(reference)
    }

    fn view(first: ComponentRef, second: ComponentRef, reversed: bool) -> Column {
        if reversed {
            Column::new().child(scroll(second)).child(scroll(first))
        } else {
            Column::new().child(scroll(first)).child(scroll(second))
        }
    }

    let first_ref = schnellui::widgets::ComponentRef::new();
    let second_ref = schnellui::widgets::ComponentRef::new();
    let mut previous = App::mount(view(first_ref, second_ref, false));
    previous.frame();
    let first = previous.resolve_ref(first_ref).unwrap();
    let second = previous.resolve_ref(second_ref).unwrap();
    previous
        .scene_mut()
        .set_scroll_offset(first, Point { x: 0.0, y: 18.0 });
    previous
        .scene_mut()
        .set_scroll_offset(second, Point { x: 0.0, y: 42.0 });

    let mut replacement = App::mount(view(first_ref, second_ref, true));
    replacement.inherit_remount_state(&previous);
    let first = replacement.resolve_ref(first_ref).unwrap();
    let second = replacement.resolve_ref(second_ref).unwrap();
    assert_eq!(replacement.scene().scroll_offset(first).y, 18.0);
    assert_eq!(replacement.scene().scroll_offset(second).y, 42.0);
}

#[test]
fn content_remount_preserves_focused_text_area_selection() {
    use schnellui::widgets::TextArea;

    let mut previous = App::mount(TextArea::new("draft").placeholder("Message"));
    let previous_area = previous
        .find_widget(Role::MultilineTextInput, Some("Message"))
        .unwrap();
    previous.focus(Some(previous_area));
    assert!(previous.dispatch_key(UiKey::Home {
        shift: false,
        ctrl: false
    }));
    assert!(previous.dispatch_key(UiKey::Right {
        shift: true,
        ctrl: false,
    }));
    assert!(previous.dispatch_key(UiKey::Right {
        shift: true,
        ctrl: false,
    }));
    assert_eq!(previous.selected_text().as_deref(), Some("dr"));

    let mut replacement = App::mount(TextArea::new("draft").placeholder("Message"));
    let replacement_area = replacement
        .find_widget(Role::MultilineTextInput, Some("Message"))
        .unwrap();
    replacement.inherit_remount_state(&previous);
    assert_eq!(replacement.focused_widget(), Some(replacement_area));
    assert_eq!(replacement.selected_text().as_deref(), Some("dr"));
    assert!(replacement.dispatch_key(UiKey::Char("X")));
    assert_eq!(
        replacement
            .scene()
            .a11y(replacement_area)
            .unwrap()
            .value
            .as_deref(),
        Some("Xaft")
    );

    let mut changed = App::mount(TextArea::new("server value").placeholder("Message"));
    let changed_area = changed
        .find_widget(Role::MultilineTextInput, Some("Message"))
        .unwrap();
    assert!(!schnellui::widgets::inherit_remount_state(
        &changed.widgets,
        &mut changed.scene,
        changed_area,
        &previous.widgets,
        previous_area,
    ));
}

#[test]
fn remount_keeps_an_empty_focused_input_label_floated() {
    use schnellui::widgets::TextInput;

    let mut previous = App::mount(TextInput::new("").label("Project name"));
    let previous_input = previous
        .find_widget(Role::TextInput, Some("Project name"))
        .unwrap();
    assert!(previous.focus(Some(previous_input)));
    let start = std::time::Instant::now();
    for frame in 0..16 {
        previous.frame_at(start + std::time::Duration::from_millis(16) * frame);
    }
    assert!(!schnellui::widgets::has_floating_label_animations(
        &previous.widgets
    ));

    let mut replacement = App::mount(TextInput::new("").label("Project name"));
    let replacement_input = replacement
        .find_widget(Role::TextInput, Some("Project name"))
        .unwrap();
    replacement.inherit_remount_state(&previous);

    assert_eq!(replacement.focused_widget(), Some(replacement_input));
    assert!(
        !schnellui::widgets::has_floating_label_animations(&replacement.widgets),
        "restoring focus must not restart the label from its resting position"
    );
}

#[test]
fn focused_input_label_stays_floated_when_a_remount_clears_its_value() {
    use schnellui::widgets::TextInput;

    let mut previous = App::mount(TextInput::new("x").label("Project name"));
    let previous_input = previous
        .find_widget(Role::TextInput, Some("Project name"))
        .unwrap();
    assert!(previous.focus(Some(previous_input)));

    let mut replacement = App::mount(TextInput::new("").label("Project name"));
    let replacement_input = replacement
        .find_widget(Role::TextInput, Some("Project name"))
        .unwrap();
    replacement.inherit_remount_state(&previous);

    assert_eq!(replacement.focused_widget(), Some(replacement_input));
    assert!(
        !schnellui::widgets::has_floating_label_animations(&replacement.widgets),
        "clearing the controlled value must not restart a focused label"
    );
}

#[test]
fn remount_preserves_every_editor_and_uses_component_refs_across_reordering() {
    use schnellui::widgets::{Column, ComponentRef, TextInput, View as _};

    fn view(first: ComponentRef, second: ComponentRef, reversed: bool) -> Column {
        let first = TextInput::new("alpha").placeholder("Field").with_ref(first);
        let second = TextInput::new("bravo")
            .placeholder("Field")
            .with_ref(second);
        if reversed {
            Column::new().child(second).child(first)
        } else {
            Column::new().child(first).child(second)
        }
    }

    let first_ref = schnellui::widgets::ComponentRef::new();
    let second_ref = schnellui::widgets::ComponentRef::new();
    let mut previous = App::mount(view(first_ref, second_ref, false));
    let first = previous.scene().resolve_ref(first_ref).unwrap();
    let second = previous.scene().resolve_ref(second_ref).unwrap();
    assert!(previous.focus(Some(first)));
    assert!(previous.dispatch_key(UiKey::Home {
        shift: false,
        ctrl: false
    }));
    assert!(previous.focus(Some(second)));
    assert!(previous.dispatch_key(UiKey::Home {
        shift: false,
        ctrl: false
    }));
    assert!(previous.dispatch_key(UiKey::Right {
        shift: false,
        ctrl: false,
    }));
    assert!(previous.dispatch_key(UiKey::Right {
        shift: false,
        ctrl: false,
    }));

    let mut replacement = App::mount(view(first_ref, second_ref, true));
    replacement.inherit_remount_state(&previous);
    let first = replacement.scene().resolve_ref(first_ref).unwrap();
    let second = replacement.scene().resolve_ref(second_ref).unwrap();
    assert_eq!(replacement.focused_widget(), Some(second));
    assert!(replacement.dispatch_key(UiKey::Char("X")));
    assert_eq!(
        replacement.scene().a11y(second).unwrap().value.as_deref(),
        Some("brXavo")
    );

    assert!(replacement.focus(Some(first)));
    assert!(replacement.dispatch_key(UiKey::Char("Y")));
    assert_eq!(
        replacement.scene().a11y(first).unwrap().value.as_deref(),
        Some("Yalpha"),
        "an unfocused editor's caret must survive too"
    );
}

#[test]
fn remount_does_not_move_focus_to_an_unrelated_same_role_control() {
    use schnellui::widgets::Button;

    let mut previous = App::mount(Button::new("Removed"));
    let removed = previous.find_widget(Role::Button, Some("Removed")).unwrap();
    assert!(previous.focus(Some(removed)));

    let mut replacement = App::mount(Button::new("Unrelated"));
    replacement.inherit_remount_state(&previous);
    assert_eq!(replacement.focused_widget(), None);
}

#[test]
fn remount_keeps_new_modal_focus_instead_of_restoring_behind_it() {
    use schnellui::widgets::{Button, Dialog, Stack};

    let mut previous = App::mount(Stack::new().child(Button::new("Background")));
    let background = previous
        .find_widget(Role::Button, Some("Background"))
        .unwrap();
    assert!(previous.focus(Some(background)));

    let mut replacement = App::mount(
        Stack::new()
            .child(Button::new("Background"))
            .child(Dialog::new("Blocking").child(Button::new("Modal action"))),
    );
    replacement.inherit_remount_state(&previous);
    let modal_action = replacement
        .find_widget(Role::Button, Some("Modal action"))
        .unwrap();
    assert_eq!(replacement.focused_widget(), Some(modal_action));
}

#[test]
fn remount_restores_a_closed_option_to_its_own_trigger() {
    use schnellui::widgets::{Column, Dropdown, DropdownOption};

    fn view(first_open: bool) -> Column {
        Column::new()
            .child(
                Dropdown::new("First")
                    .open(first_open)
                    .option(DropdownOption::new("First A"))
                    .option(DropdownOption::new("First B")),
            )
            .child(
                Dropdown::new("Second")
                    .option(DropdownOption::new("Second A"))
                    .option(DropdownOption::new("Second B")),
            )
    }

    let mut previous = App::mount(view(true));
    let option = previous
        .find_widget(Role::ListBoxOption, Some("First B"))
        .unwrap();
    assert!(previous.focus(Some(option)));

    let mut replacement = App::mount(view(false));
    let first_trigger = replacement
        .find_widget(Role::ComboBox, Some("First"))
        .unwrap();
    replacement.inherit_remount_state(&previous);

    assert_eq!(replacement.focused_widget(), Some(first_trigger));
}

#[test]
fn remount_preserves_pointer_focus_modality_without_synthetic_focus_events() {
    use std::cell::Cell;
    use std::rc::Rc;

    use schnellui::widgets::{Button, Column, Scroll, Text};

    let mut pointer_previous = App::mount(Button::new("Pointer target"));
    let pointer_target = pointer_previous
        .find_widget(Role::Button, Some("Pointer target"))
        .unwrap();
    assert!(pointer_previous.pointer_focus(Some(pointer_target)));
    assert!(!schnellui::widgets::focus_ring_visible(
        &pointer_previous.widgets,
        pointer_target
    ));
    let mut pointer_replacement = App::mount(Button::new("Pointer target"));
    pointer_replacement.inherit_remount_state(&pointer_previous);
    let pointer_target = pointer_replacement
        .find_widget(Role::Button, Some("Pointer target"))
        .unwrap();
    assert_eq!(pointer_replacement.focused_widget(), Some(pointer_target));
    assert!(!schnellui::widgets::focus_ring_visible(
        &pointer_replacement.widgets,
        pointer_target
    ));

    let surface = || {
        Scroll::new()
            .label("Raw surface")
            .child(Column::new().child(Text::new("content")))
    };
    let mut raw_previous = App::mount(surface());
    let raw = raw_previous
        .find_widget(Role::ScrollView, Some("Raw surface"))
        .unwrap();
    assert!(raw_previous.focus(Some(raw)));

    let gains = Rc::new(Cell::new(0));
    let observed_gains = gains.clone();
    let mut raw_replacement = App::mount(surface());
    raw_replacement.register_focused_input_handler(
        Role::ScrollView,
        Some("Raw surface"),
        move |event| {
            if matches!(event, FocusedInputEvent::Focus(RawFocusEvent::WidgetGained)) {
                observed_gains.set(observed_gains.get() + 1);
            }
            FocusedInputResult::Ignored
        },
    );
    raw_replacement.inherit_remount_state(&raw_previous);
    assert!(raw_replacement.focused_widget().is_some());
    assert_eq!(gains.get(), 0, "remount continuity is not a focus gain");
}

#[test]
fn follow_end_tracks_growth_until_the_user_scrolls_up_and_isolates_keys() {
    use schnellui::widgets::{Column, Scroll, Text};

    fn view(key: &'static str, rows: usize) -> Scroll {
        let mut content = Column::new();
        for row in 0..rows {
            content = content.child(Text::new(format!("Row {row}")));
        }
        Scroll::new()
            .label("transcript")
            .restoration_key(key)
            .size(240.0, 100.0)
            .scrollbar(true)
            .follow_end(true)
            .child(content)
    }

    let mut original = App::mount_with_size(view("agent-a", 40), 320, 180);
    original.frame();
    let original_scroll = original
        .find_widget(Role::ScrollView, Some("transcript"))
        .unwrap();
    assert!(schnellui::widgets::scroll_is_at_end(
        original.scene(),
        original_scroll
    ));

    let mut grown = App::mount_with_size(view("agent-a", 60), 320, 180);
    grown.inherit_scroll_offsets(&original);
    grown.frame();
    let grown_scroll = grown
        .find_widget(Role::ScrollView, Some("transcript"))
        .unwrap();
    assert!(schnellui::widgets::scroll_is_at_end(
        grown.scene(),
        grown_scroll
    ));

    assert!(schnellui::widgets::dispatch_scroll(
        &grown.widgets,
        &mut grown.scene,
        grown_scroll,
        -80.0,
    ));
    let reading_offset = grown.scene().scroll_offset(grown_scroll).y;
    let mut grown_again = App::mount_with_size(view("agent-a", 80), 320, 180);
    grown_again.inherit_scroll_offsets(&grown);
    grown_again.frame();
    let grown_again_scroll = grown_again
        .find_widget(Role::ScrollView, Some("transcript"))
        .unwrap();
    assert_eq!(
        grown_again.scene().scroll_offset(grown_again_scroll).y,
        reading_offset,
        "new content must not pull a user away from an older reading position"
    );

    let mut other_agent = App::mount_with_size(view("agent-b", 50), 320, 180);
    other_agent.inherit_scroll_offsets(&grown);
    other_agent.frame();
    let other_scroll = other_agent
        .find_widget(Role::ScrollView, Some("transcript"))
        .unwrap();
    assert!(schnellui::widgets::scroll_is_at_end(
        other_agent.scene(),
        other_scroll
    ));
}

/// Keys inside a focused text input belong to the input (browser: typing and
/// caret keys never scroll the page); PageDown still pages the enclosing
/// viewport, as it does in a browser field (SOUL §6.3).
#[test]
fn focused_text_input_consumes_keys_before_scrolling() {
    use schnellui::widgets::{Column, Scroll, Text, TextInput};

    let view = {
        let mut col = Column::new().gap(2.0).child(TextInput::new("ab"));
        for i in 0..40 {
            col = col.child(Text::new(format!("Row {i}")));
        }
        Scroll::new().size(320.0, 220.0).child(col)
    };
    let mut app = App::mount_with_size(view, 400, 300);
    app.frame();
    let sv = app.find_widget(Role::ScrollView, None).unwrap();
    let input = app.find_widget(Role::TextInput, None).unwrap();
    app.focus(Some(input));

    // Typing / caret keys mutate the input, never the viewport.
    assert!(app.dispatch_key(UiKey::Char("c")));
    assert!(app.dispatch_key(UiKey::Space { shift: false }));
    assert_eq!(
        app.scene().a11y(input).unwrap().value.as_deref(),
        Some("abc ")
    );
    assert!(app.dispatch_key(UiKey::Left {
        shift: false,
        ctrl: false
    }));
    assert!(app.dispatch_key(UiKey::Home {
        shift: false,
        ctrl: false
    }));
    assert_eq!(
        app.scene().scroll_offset(sv).y,
        0.0,
        "no page scroll leaked"
    );
    // Enter is consumed as a (single-line) no-op — it must not activate or scroll.
    assert!(!app.dispatch_key(UiKey::Enter));
    assert_eq!(app.scene().scroll_offset(sv).y, 0.0);
    // PageDown falls through to the enclosing viewport, like a browser field.
    assert!(app.dispatch_key(UiKey::PageDown));
    assert!(app.scene().scroll_offset(sv).y > 0.0);
}

#[test]
fn clipboard_edit_operations_drive_text_inputs_and_areas() {
    use schnellui::widgets::{TextArea, TextInput};

    let mut input_app = App::mount(TextInput::new("café"));
    input_app.frame();
    let input = input_app.find_widget(Role::TextInput, None).unwrap();
    input_app.focus(Some(input));
    assert!(input_app.dispatch_key(UiKey::SelectAll));
    assert_eq!(input_app.selected_text().as_deref(), Some("café"));
    assert!(input_app.delete_text_selection());
    assert_eq!(
        input_app.scene().a11y(input).unwrap().value.as_deref(),
        Some("")
    );
    assert!(input_app.paste_text("one\r\ntwo\n"));
    assert_eq!(
        input_app.scene().a11y(input).unwrap().value.as_deref(),
        Some("onetwo"),
        "single-line paste strips line breaks"
    );

    let mut area_app = App::mount(TextArea::new("one\ntwo"));
    area_app.frame();
    let area = area_app
        .find_widget(Role::MultilineTextInput, None)
        .unwrap();
    area_app.focus(Some(area));
    assert!(area_app.dispatch_key(UiKey::SelectAll));
    assert_eq!(area_app.selected_text().as_deref(), Some("one\ntwo"));
    assert!(area_app.delete_text_selection());
    assert!(area_app.paste_text("a\r\nb\rc"));
    assert_eq!(
        area_app.scene().a11y(area).unwrap().value.as_deref(),
        Some("a\nb\nc"),
        "multi-line paste normalizes platform line endings"
    );
}

#[test]
fn editable_context_menu_defaults_replace_append_and_clamp() {
    use schnellui::a11y::accesskit_reexport::{Action, ActionRequest, TreeId};
    use schnellui::a11y::to_access_id;
    use schnellui::a11y::{ActionFlags, StateFlags};
    use schnellui::widgets::{ContextMenu, ContextMenuItem, TextInput};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn menu_items(scene: &Scene) -> Vec<scene::WidgetId> {
        fn collect(scene: &Scene, id: scene::WidgetId, out: &mut Vec<scene::WidgetId>) {
            if scene
                .a11y(id)
                .is_some_and(|semantics| Role::from_u16(semantics.role) == Role::MenuItem)
            {
                out.push(id);
            }
            if let Some(node) = scene.node(id) {
                for child in &node.children {
                    collect(scene, *child, out);
                }
            }
        }

        let mut items = Vec::new();
        if let Some(root) = scene.root() {
            collect(scene, root, &mut items);
        }
        items
    }

    let mut app = App::mount_with_size(TextInput::new("draft"), 400, 300);
    app.frame();
    let input = app.find_widget(Role::TextInput, None).unwrap();
    assert!(ActionFlags(app.scene().a11y(input).unwrap().actions)
        .contains(ActionFlags::SHOW_CONTEXT_MENU));
    assert!(app.dispatch_action(&ActionRequest {
        action: Action::ShowContextMenu,
        target_tree: TreeId::ROOT,
        target_node: to_access_id(input),
        data: None,
    }));
    assert!(app.context_menu_is_open());
    assert!(app.dispatch_key(UiKey::Escape));
    assert!(!app.context_menu_is_open());
    assert!(app.open_text_context_menu(input, Point { x: 399.0, y: 299.0 }, false));
    let menu = app.find_widget(Role::Menu, Some("Text editing")).unwrap();
    let menu_rect = app.scene().layout(menu).unwrap().rect;
    assert!(menu_rect.x >= 0.0 && menu_rect.y >= 0.0);
    assert!(menu_rect.x + menu_rect.width <= 400.0);
    assert!(menu_rect.y + menu_rect.height <= 300.0);
    let defaults = menu_items(app.scene());
    assert_eq!(defaults.len(), 4);
    assert_eq!(
        defaults
            .iter()
            .map(|id| app.scene().a11y(*id).unwrap().name.as_deref().unwrap())
            .collect::<Vec<_>>(),
        ["Cut", "Copy", "Paste", "Select All"]
    );
    for id in &defaults[..3] {
        assert!(StateFlags(app.scene().a11y(*id).unwrap().state).contains(StateFlags::DISABLED));
    }
    assert!(
        !StateFlags(app.scene().a11y(defaults[3]).unwrap().state).contains(StateFlags::DISABLED)
    );
    assert!(app.dismiss_context_menu());

    let custom_fired = Rc::new(RefCell::new(0));
    let sink = custom_fired.clone();
    let custom = ContextMenu::new()
        .item(ContextMenuItem::new("Inspect").on_select(move || *sink.borrow_mut() += 1));
    let mut custom_app = App::mount(TextInput::new("x").context_menu(custom));
    custom_app.frame();
    let custom_input = custom_app.find_widget(Role::TextInput, None).unwrap();
    assert!(custom_app.open_text_context_menu(custom_input, Point { x: 10.0, y: 10.0 }, true));
    let custom_items = menu_items(custom_app.scene());
    assert_eq!(custom_items.len(), 1, "replacement omits default commands");
    assert_eq!(
        custom_app
            .scene()
            .a11y(custom_items[0])
            .unwrap()
            .name
            .as_deref(),
        Some("Inspect")
    );
    assert_eq!(
        custom_app
            .activate_context_menu_item(custom_items[0])
            .unwrap()
            .action,
        widgets::ContextMenuAction::Custom
    );
    assert_eq!(*custom_fired.borrow(), 1);
    assert!(!custom_app.context_menu_is_open());

    let mut appended_app = App::mount(
        TextInput::new("x").context_menu_item(ContextMenuItem::new("Inspect").on_select(|| {})),
    );
    appended_app.frame();
    let appended_input = appended_app.find_widget(Role::TextInput, None).unwrap();
    assert!(appended_app.open_text_context_menu(appended_input, Point { x: 10.0, y: 10.0 }, true));
    assert_eq!(
        menu_items(appended_app.scene()).len(),
        5,
        "append keeps the four default commands"
    );
}

#[test]
fn tab_context_menu_opens_through_the_generic_accessibility_action() {
    use schnellui::a11y::accesskit_reexport::{Action, ActionRequest, TreeId};
    use schnellui::a11y::to_access_id;
    use schnellui::widgets::{ContextMenu, ContextMenuItem, Tab};

    let menu = ContextMenu::new().item(ContextMenuItem::new("Close others").on_select(|| {}));
    let mut app = App::mount_with_size(Tab::new("Editor").context_menu(menu), 400, 300);
    app.frame();
    let tab = app.find_widget(Role::Tab, Some("Editor")).unwrap();
    assert!(app.dispatch_action(&ActionRequest {
        action: Action::ShowContextMenu,
        target_tree: TreeId::ROOT,
        target_node: to_access_id(tab),
        data: None,
    }));
    assert!(app.context_menu_is_open());
    assert!(app.find_widget(Role::Menu, Some("Editor menu")).is_some());
    assert!(app
        .find_widget(Role::MenuItem, Some("Close others"))
        .is_some());
}

#[test]
fn list_row_context_menu_opens_and_runs_its_command() {
    use std::cell::Cell;
    use std::rc::Rc;

    use schnellui::a11y::accesskit_reexport::{Action, ActionRequest, TreeId};
    use schnellui::a11y::to_access_id;
    use schnellui::a11y::ActionFlags;
    use schnellui::widgets::{ContextMenuItem, ListRow};

    let ran = Rc::new(Cell::new(0));
    let sink = ran.clone();
    let mut app = App::mount_with_size(
        ListRow::new("feature").on_click(|| {}).context_menu_item(
            ContextMenuItem::new("Remove").on_select(move || sink.set(sink.get() + 1)),
        ),
        400,
        300,
    );
    app.frame();
    let row = app.find_widget(Role::Button, Some("feature")).unwrap();
    assert!(ActionFlags(app.scene().a11y(row).unwrap().actions)
        .contains(ActionFlags::SHOW_CONTEXT_MENU));
    assert!(app.dispatch_action(&ActionRequest {
        action: Action::ShowContextMenu,
        target_tree: TreeId::ROOT,
        target_node: to_access_id(row),
        data: None,
    }));
    assert!(app.context_menu_is_open());
    let item = app.find_widget(Role::MenuItem, Some("Remove")).unwrap();
    assert!(app.activate_context_menu_item(item).is_some());
    assert_eq!(ran.get(), 1);
    assert!(!app.context_menu_is_open());
}

#[test]
fn a_button_with_a_menu_opens_it_on_click_and_runs_the_chosen_item() {
    use std::cell::Cell;
    use std::rc::Rc;

    use schnellui::widgets::{Button, ContextMenu, ContextMenuItem};

    let ran = Rc::new(Cell::new(0));
    let sink = ran.clone();
    let menu = ContextMenu::new()
        .item(ContextMenuItem::new("Tab 3").on_select(move || sink.set(sink.get() + 1)));
    let mut app = App::mount_with_size(Button::new("2 more tabs").menu(menu), 400, 300);
    app.frame();
    let button = app.find_widget(Role::Button, Some("2 more tabs")).unwrap();
    assert!(!app.context_menu_is_open());
    assert!(app.dispatch_click(button));
    assert!(app.context_menu_is_open());
    let item = app.find_widget(Role::MenuItem, Some("Tab 3")).unwrap();
    assert!(app.activate_context_menu_item(item).is_some());
    assert_eq!(ran.get(), 1);
    assert!(!app.context_menu_is_open());
}

#[test]
fn a_menu_with_a_smaller_text_size_has_shorter_rows() {
    use schnellui::widgets::{Button, ContextMenu, ContextMenuItem};

    let row_height = |menu: ContextMenu| {
        let mut app = App::mount_with_size(Button::new("Tabs").menu(menu), 400, 300);
        app.frame();
        let button = app.find_widget(Role::Button, Some("Tabs")).unwrap();
        assert!(app.dispatch_click(button));
        let item = app.find_widget(Role::MenuItem, Some("1 shell")).unwrap();
        app.scene().layout(item).unwrap().rect.height
    };
    let default = row_height(ContextMenu::new().item(ContextMenuItem::new("1 shell")));
    let small = row_height(
        ContextMenu::new()
            .text_size(13.0)
            .item(ContextMenuItem::new("1 shell")),
    );
    assert!(small < default, "{small} < {default}");
    let tall = row_height(
        ContextMenu::new()
            .text_size(13.0)
            .row_height(28.0)
            .item(ContextMenuItem::new("1 shell")),
    );
    assert_eq!(tall, 28.0);
}

#[test]
fn an_open_menu_casts_a_shadow_past_its_edges() {
    use schnellui::scene::Primitive;
    use schnellui::widgets::{Button, ContextMenu, ContextMenuItem};

    let menu = ContextMenu::new().item(ContextMenuItem::new("1 shell"));
    let mut app = App::mount_with_size(Button::new("Tabs").menu(menu), 400, 300);
    app.frame();
    let button = app.find_widget(Role::Button, Some("Tabs")).unwrap();
    assert!(app.dispatch_click(button));
    let item = app.find_widget(Role::MenuItem, Some("1 shell")).unwrap();
    let menu = app.scene().node(item).unwrap().parent.unwrap();
    let rects: Vec<_> = app
        .scene()
        .paint(menu)
        .unwrap()
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::SolidRect { rect, color, .. } => Some((*rect, *color)),
            _ => None,
        })
        .collect();
    let body = app.scene().layout(menu).unwrap().rect;
    // Translucent layers come first and reach past the menu on every side.
    let (shadow, color) = rects[0];
    assert!(color.a > 0 && color.a < 255);
    assert!(shadow.x < body.x && shadow.y + shadow.height > body.y + body.height);
    assert!(rects
        .iter()
        .any(|(rect, color)| *rect == body && color.a == 255));
}

#[test]
fn an_open_menu_marks_the_control_it_hangs_from() {
    use schnellui::scene::Primitive;
    use schnellui::widgets::{Button, ContextMenu, ContextMenuItem};

    let menu = ContextMenu::new().item(ContextMenuItem::new("1 shell"));
    let mut app = App::mount_with_size(Button::new("Tabs").menu(menu), 400, 300);
    app.frame();
    let button = app.find_widget(Role::Button, Some("Tabs")).unwrap();
    let at = app.scene().composited_rect(button);
    assert!(app.dispatch_click(button));
    let item = app.find_widget(Role::MenuItem, Some("1 shell")).unwrap();
    let menu = app.scene().node(item).unwrap().parent.unwrap();
    // A frame lies around the button while its menu is open, and no fill over it.
    let primitives = &app.scene().paint(menu).unwrap().primitives;
    assert!(primitives
        .iter()
        .any(|p| matches!(p, Primitive::StrokeRect { rect, .. } if *rect == at)));
    assert!(!primitives
        .iter()
        .any(|p| matches!(p, Primitive::SolidRect { rect, .. } if *rect == at)));
}

#[test]
fn a_selected_menu_item_wears_a_check_and_the_state() {
    use schnellui::a11y::StateFlags;
    use schnellui::scene::Primitive;
    use schnellui::widgets::{Button, ContextMenu, ContextMenuItem};

    let menu = ContextMenu::new()
        .item(ContextMenuItem::new("1 shell"))
        .item(ContextMenuItem::new("2 shell").selected(true));
    let mut app = App::mount_with_size(Button::new("Tabs").menu(menu), 400, 300);
    app.frame();
    let button = app.find_widget(Role::Button, Some("Tabs")).unwrap();
    assert!(app.dispatch_click(button));
    let fill = |name: &str| {
        let item = app.find_widget(Role::MenuItem, Some(name)).unwrap();
        let selected =
            StateFlags(app.scene().a11y(item).unwrap().state).contains(StateFlags::SELECTED);
        let primitives = &app.scene().paint(item).unwrap().primitives;
        let color = match primitives[0] {
            Primitive::SolidRect { color, .. } => color,
            _ => panic!("a menu row starts with its fill"),
        };
        let lines = primitives
            .iter()
            .filter(|p| matches!(p, Primitive::Line { .. }))
            .count();
        (selected, color, lines)
    };
    let (plain, plain_fill, plain_lines) = fill("1 shell");
    let (current, current_fill, current_lines) = fill("2 shell");
    assert!(!plain && current);
    // Rows rest on the panel; the chosen one carries a check of two strokes.
    assert_eq!(plain_fill.a, 0);
    assert_eq!(current_fill.a, 0);
    assert_eq!(plain_lines, 0);
    assert_eq!(current_lines, 2);
}

#[test]
fn down_in_a_pointer_opened_menu_steps_from_the_chosen_row() {
    use schnellui::widgets::{Button, ContextMenu, ContextMenuItem};

    let menu = ContextMenu::new()
        .item(ContextMenuItem::new("History").on_select(|| {}))
        .item(
            ContextMenuItem::new("Review")
                .selected(true)
                .on_select(|| {}),
        )
        .item(ContextMenuItem::new("Change").on_select(|| {}));
    let mut app = App::mount_with_size(Button::new("Mode").menu(menu), 400, 300);
    app.frame();
    let button = app.find_widget(Role::Button, Some("Mode")).unwrap();
    assert!(app.dispatch_click(button));
    app.frame();
    let change = app.find_widget(Role::MenuItem, Some("Change")).unwrap();
    assert!(app.dispatch_key(UiKey::Down { shift: false }));
    assert_eq!(app.focused_widget(), Some(change));
}

#[test]
fn down_in_a_pointer_opened_menu_steps_from_the_hovered_row() {
    use schnellui::widgets::{Button, ContextMenu, ContextMenuItem};

    let menu = ContextMenu::new()
        .item(ContextMenuItem::new("History").on_select(|| {}))
        .item(
            ContextMenuItem::new("Review")
                .selected(true)
                .on_select(|| {}),
        )
        .item(ContextMenuItem::new("Change").on_select(|| {}));
    let mut app = App::mount_with_size(Button::new("Mode").menu(menu), 400, 300);
    app.frame();
    let button = app.find_widget(Role::Button, Some("Mode")).unwrap();
    assert!(app.dispatch_click(button));
    app.frame();
    let history = app.find_widget(Role::MenuItem, Some("History")).unwrap();
    let review = app.find_widget(Role::MenuItem, Some("Review")).unwrap();
    let rect = app.scene().layout(history).unwrap().rect;
    app.update_pointer_proximity(scene::Point {
        x: rect.x + 4.0,
        y: rect.y + rect.height / 2.0,
    });
    app.frame();
    // The host takes hover off for a navigation key before it arrives.
    app.hold_pointer_hover();
    assert!(app.dispatch_key(UiKey::Down { shift: false }));
    assert_eq!(app.focused_widget(), Some(review));
}

#[test]
fn moving_the_pointer_onto_a_menu_row_moves_the_keyboard_row() {
    use schnellui::widgets::{Button, ContextMenu, ContextMenuItem};

    let menu = ContextMenu::new()
        .item(ContextMenuItem::new("History").on_select(|| {}))
        .item(ContextMenuItem::new("Review").on_select(|| {}))
        .item(ContextMenuItem::new("Change").on_select(|| {}));
    let mut app = App::mount_with_size(Button::new("Mode").menu(menu), 400, 300);
    app.frame();
    let button = app.find_widget(Role::Button, Some("Mode")).unwrap();
    assert!(app.dispatch_click(button));
    app.frame();
    assert!(app.dispatch_key(UiKey::Down { shift: false }));
    let history = app.find_widget(Role::MenuItem, Some("History")).unwrap();
    assert_eq!(app.focused_widget(), Some(history));
    let change = app.find_widget(Role::MenuItem, Some("Change")).unwrap();
    let rect = app.scene().layout(change).unwrap().rect;
    app.update_pointer_proximity(scene::Point {
        x: rect.x + 4.0,
        y: rect.y + rect.height / 2.0,
    });
    assert_eq!(app.focused_widget(), Some(change));
}

#[test]
fn combobox_search_filters_retained_rows_without_a_remount() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use schnellui::widgets::{ComboBox, ComboBoxOption};

    let accepted = Rc::new(RefCell::new(None));
    let accepted_value = accepted.clone();
    let mut app = App::mount_with_size(
        ComboBox::new("")
            .label("Fruit")
            .open(true)
            .allow_free_text(true)
            .option(ComboBoxOption::new("Apple"))
            .option(ComboBoxOption::new("Banana"))
            .option(ComboBoxOption::new("Grape"))
            .on_accept_free_text(move |value| {
                *accepted_value.borrow_mut() = Some(value.to_owned());
            }),
        400,
        300,
    );
    app.frame();
    let field = app.find_widget(Role::ComboBox, Some("Fruit")).unwrap();

    assert!(app.set_text_value(field, "ban"));
    app.frame();
    assert!(app
        .find_widget(Role::ListBoxOption, Some("Banana"))
        .is_some());
    assert!(app
        .find_widget(Role::ListBoxOption, Some("Apple"))
        .is_none());
    assert!(app.focus(Some(field)));
    assert!(app.dispatch_key(UiKey::Down { shift: false }));
    let focused = app.focused_widget().unwrap();
    assert_eq!(
        app.scene().a11y(focused).unwrap().name.as_deref(),
        Some("Banana"),
        "keyboard navigation must skip filtered-out retained rows"
    );
    let custom = app
        .find_widget(Role::ListBoxOption, Some("Use “ban”"))
        .expect("the retained free-text row tracks the live query");
    assert!(app.dispatch_click(custom));
    assert_eq!(accepted.borrow().as_deref(), Some("ban"));
}

#[test]
fn escape_closes_a_capped_combo_popup_inside_a_dialog_before_the_dialog() {
    use schnellui::signal::create_signal;
    use schnellui::widgets::{ComboBox, ComboBoxOption, Dialog};

    let mount = |toggles: schnellui::signal::Signal<i32>,
                 dismissals: schnellui::signal::Signal<i32>| {
        let mut combo = ComboBox::new("")
            .label("Font")
            .open(true)
            .max_popup_height(60.0)
            .on_toggle(move || toggles.update(|count| *count += 1));
        for index in 0..20 {
            combo = combo.option(ComboBoxOption::new(format!("Font {index}")));
        }
        let mut app = App::mount_with_size(
            Dialog::new("Settings")
                .modal()
                .on_dismiss(move || dismissals.update(|count| *count += 1))
                .child(combo),
            400,
            300,
        );
        app.frame();
        app
    };

    // From the field: Down reaches the first row inside the scroll viewport,
    // and Escape there closes the popup, not the dialog.
    let (toggles, dismissals) = (create_signal(0), create_signal(0));
    let mut app = mount(toggles, dismissals);
    let field = app.find_widget(Role::ComboBox, Some("Font")).unwrap();
    assert!(app.focus(Some(field)));
    assert!(app.dispatch_key(UiKey::Down { shift: false }));
    let focused = app.focused_widget().unwrap();
    assert_eq!(
        app.scene().a11y(focused).unwrap().name.as_deref(),
        Some("Font 0")
    );
    assert!(app.dispatch_key(UiKey::Escape));
    assert_eq!((toggles.get(), dismissals.get()), (1, 0));

    // On the field itself.
    let (toggles, dismissals) = (create_signal(0), create_signal(0));
    let mut app = mount(toggles, dismissals);
    let field = app.find_widget(Role::ComboBox, Some("Font")).unwrap();
    assert!(app.focus(Some(field)));
    assert!(app.dispatch_key(UiKey::Escape));
    assert_eq!((toggles.get(), dismissals.get()), (1, 0));
}

/// Arrows on a focused radio move focus *and* selection within the group,
/// wrapping at the ends — the browser radio-group contract (SOUL §6.3).
#[test]
fn radio_arrows_move_and_select_within_the_group() {
    use schnellui::widgets::{Column, Radio};

    let view = Column::new()
        .child(Radio::new(true))
        .child(Radio::new(false))
        .child(Radio::new(false));
    let mut app = App::mount_with_size(view, 400, 300);
    app.frame();
    let root = app.scene().root().unwrap();
    let radios: Vec<_> = app.scene().node(root).unwrap().children.clone().to_vec();
    let checked = |app: &App, id| {
        schnellui::a11y::StateFlags(app.scene().a11y(id).unwrap().state)
            .contains(schnellui::a11y::StateFlags::CHECKED)
    };
    app.focus(Some(radios[0]));

    assert!(app.dispatch_key(UiKey::Down { shift: false }));
    assert_eq!(app.focused_widget(), Some(radios[1]));
    assert!(checked(&app, radios[1]) && !checked(&app, radios[0]));
    assert!(app.dispatch_key(UiKey::Right {
        shift: false,
        ctrl: false
    }));
    assert_eq!(app.focused_widget(), Some(radios[2]));
    assert!(checked(&app, radios[2]) && !checked(&app, radios[1]));
    // wraps forward to the first…
    assert!(app.dispatch_key(UiKey::Down { shift: false }));
    assert_eq!(app.focused_widget(), Some(radios[0]));
    assert!(checked(&app, radios[0]));
    // …and backward to the last.
    assert!(app.dispatch_key(UiKey::Up { shift: false }));
    assert_eq!(app.focused_widget(), Some(radios[2]));
    assert!(checked(&app, radios[2]));
}

/// A `Radio::row` radio fills its row: a click anywhere on it, over a label laid
/// under it, selects, and it is still the one focus stop with a round mark.
#[test]
fn a_radio_row_selects_when_the_label_under_it_is_clicked() {
    use schnellui::scene::{Point, Primitive};
    use schnellui::widgets::{Align, Column, Radio, Stack, Text};
    use std::cell::Cell;
    use std::rc::Rc;

    let picked = Rc::new(Cell::new(0));
    let hit = picked.clone();
    let view = Stack::new()
        .min_width(300.0)
        .min_height(30.0)
        .child(Text::new("A long label that sits under the radio"))
        .child(
            Column::new().align(Align::Stretch).child(
                Radio::new(false)
                    .name("Pick")
                    .row(30.0)
                    .on_select(move || hit.set(hit.get() + 1)),
            ),
        );
    let mut app = App::mount_with_size(view, 400, 300);
    app.frame();
    let radio = app.find_widget(Role::Radio, Some("Pick")).unwrap();
    let rect = app.scene().layout(radio).unwrap().rect;
    assert!(rect.width > 100.0 && rect.height >= 30.0, "{rect:?}");
    // The far end of the row, where only the label is painted.
    let over_label = Point {
        x: rect.x + rect.width - 20.0,
        y: rect.y + rect.height * 0.5,
    };
    assert_eq!(app.hit_test(over_label), Some(radio));
    assert!(app.dispatch_click(radio));
    assert_eq!(picked.get(), 1);
    // The mark is still a circle at the start of the row, level with the row's middle.
    let first = app
        .scene()
        .paint(radio)
        .unwrap()
        .primitives
        .first()
        .cloned();
    let Some(Primitive::SolidRect { rect: ring, .. }) = first else {
        panic!("no ring painted");
    };
    let (mid, ring_mid) = (rect.y + rect.height * 0.5, ring.y + ring.height * 0.5);
    assert!((mid - ring_mid).abs() < 0.5, "ring {ring:?} in {rect:?}");
    for p in &app.scene().paint(radio).unwrap().primitives {
        if let Primitive::SolidRect { rect: r, .. } = p {
            assert!(r.width <= 18.0 && r.x >= rect.x, "{r:?}");
        }
    }
}

/// Arrows walk a grouped tab list's rows across groups and depths; they move
/// focus only, as in a tab bar. Left and Right fold and unfold branches.
#[test]
fn grouped_tab_list_arrows_walk_rows_across_groups_and_fold_branches() {
    use schnellui::widgets::{GroupedTabList, TabGroup, TabNode};
    use std::cell::Cell;
    use std::rc::Rc;

    let asked = Rc::new(Cell::new(None::<bool>));
    let record = asked.clone();
    let mut app = App::mount_with_size(
        GroupedTabList::new()
            .tree()
            .group(
                TabGroup::new("One").tab(
                    TabNode::new("Branch")
                        .selected(true)
                        .on_toggle(move |next| record.set(Some(next)))
                        .child(TabNode::new("Child")),
                ),
            )
            .group(TabGroup::new("Two").tab(TabNode::new("Other"))),
        400,
        300,
    );
    app.frame();
    let id = |app: &App, name: &str| app.find_widget(Role::Tab, Some(name)).unwrap();
    let (branch, child, other) = (id(&app, "Branch"), id(&app, "Child"), id(&app, "Other"));
    app.focus(Some(branch));
    let key = |app: &mut App, key| {
        assert!(app.dispatch_key(key));
    };
    key(&mut app, UiKey::Down { shift: false });
    assert_eq!(app.focused_widget(), Some(child));
    key(&mut app, UiKey::Down { shift: false });
    assert_eq!(app.focused_widget(), Some(other), "across groups");
    key(&mut app, UiKey::Up { shift: false });
    assert_eq!(app.focused_widget(), Some(child));
    key(
        &mut app,
        UiKey::Home {
            shift: false,
            ctrl: false,
        },
    );
    assert_eq!(app.focused_widget(), Some(branch));
    key(
        &mut app,
        UiKey::End {
            shift: false,
            ctrl: false,
        },
    );
    assert_eq!(app.focused_widget(), Some(other));
    let selected = |app: &App, id| {
        schnellui::a11y::StateFlags(app.scene().a11y(id).unwrap().state)
            .contains(schnellui::a11y::StateFlags::SELECTED)
    };
    assert!(selected(&app, branch), "arrows leave selection alone");
    assert!(!selected(&app, other));

    app.focus(Some(branch));
    key(
        &mut app,
        UiKey::Left {
            shift: false,
            ctrl: false,
        },
    );
    assert_eq!(asked.get(), Some(false), "Left folds the open branch");
}

/// A scroll viewport is a Tab stop only when it can scroll; its ring steps in
/// from the viewport edge.
#[test]
fn only_an_overflowing_scroll_viewport_takes_tab_focus() {
    use schnellui::widgets::{Column, Scroll, Text};

    for (rows, stop) in [(2, false), (40, true)] {
        let mut col = Column::new();
        for i in 0..rows {
            col = col.child(Text::new(format!("Row {i}")));
        }
        let mut app = App::mount_with_size(Scroll::new().size(320.0, 220.0).child(col), 400, 300);
        app.frame();
        let sv = app.find_widget(Role::ScrollView, None).unwrap();
        app.focus_step(false);
        assert_eq!(app.focused_widget() == Some(sv), stop, "{rows} rows");
        if stop {
            let viewport = app.scene().layout(sv).unwrap().rect;
            fn ring(scene: &scene::Scene, id: scene::WidgetId) -> Option<scene::Rect> {
                let own = scene.paint(id).and_then(|paint| {
                    paint.primitives.iter().find_map(|p| match *p {
                        scene::Primitive::StrokeRect { rect, width, .. }
                            if width == schnellui::widgets::FOCUS_RING_W =>
                        {
                            Some(rect)
                        }
                        _ => None,
                    })
                });
                own.or_else(|| {
                    scene
                        .node(id)?
                        .children
                        .iter()
                        .find_map(|&child| ring(scene, child))
                })
            }
            let rect = ring(app.scene(), sv).expect("focus ring");
            assert_eq!(rect.x, viewport.x + 2.0);
        }
    }
}

/// A root laid out wider than the window (a non-fill Row holding wide content)
/// must not carry a tooltip past the window's right edge: tooltips are bounded
/// by the window, not by the root's box.
#[test]
fn a_tooltip_stays_in_the_window_when_the_root_overflows_it() {
    use schnellui::scene::{Point, Primitive};
    use schnellui::widgets::{Button, Column, Row, Text};
    let mut app = App::mount_with_size(
        Column::new().child(Text::new("Inbox")).child(
            Row::new()
                .gap(8.0)
                .child(Text::new("Long label"))
                .child(Button::new("Archive").tooltip("Archive it")),
        ),
        520,
        320,
    );
    app.frame();
    app.resize(120.0, 90.0);
    app.frame();
    let id = app.find_widget(Role::Button, Some("Archive")).unwrap();
    let r = app.scene().layout(id).unwrap().rect;
    assert!(
        r.x < 110.0 && r.right() > 120.0,
        "the button straddles the edge: {r:?}"
    );
    app.update_pointer_proximity(Point {
        x: r.x + 4.0,
        y: r.y + r.height * 0.5,
    });
    app.frame();
    let tooltip = app
        .scene()
        .paint(id)
        .unwrap()
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::SolidRect { rect, color, .. }
                if color.a > 0 && (rect.bottom() <= r.y || rect.y >= r.bottom()) =>
            {
                Some(*rect)
            }
            _ => None,
        })
        .next_back()
        .expect("the tooltip shows above or below the button");
    assert!(
        tooltip.x >= 0.0 && tooltip.right() <= 120.0,
        "tooltip {tooltip:?} leaves a 120px window"
    );
}

/// Tab to a button that opens a menu (the dockable workspace's "+" on a
/// pane) and press Enter or Space. Nothing opened: only a pointer click or
/// an accessibility click reached the menu.
/// The menu button contract: Enter or Space on a focused menu button opens
/// its menu with focus on the first row, the arrows walk the rows (wrapping),
/// Enter picks one, and Escape closes the menu. Either way focus goes back
/// to the button. Before this, Enter and Space did nothing on the
/// dockable_workspace "+" buttons and any key closed an open menu.
#[test]
fn enter_or_space_on_a_menu_button_opens_its_menu() {
    use schnellui::widgets::{Button, ContextMenu, ContextMenuItem};
    use std::cell::Cell;
    use std::rc::Rc;
    for key in [UiKey::Enter, UiKey::Space { shift: false }] {
        let picked = Rc::new(Cell::new(0));
        let on_notes = picked.clone();
        let menu = ContextMenu::new()
            .item(ContextMenuItem::new("Pulse").on_select(|| {}))
            .item(ContextMenuItem::new("Off").on_select(|| {}).enabled(false))
            .item(
                ContextMenuItem::new("Notes").on_select(move || on_notes.set(on_notes.get() + 1)),
            );
        let mut app = App::mount_with_size(Button::new("Add a widget").menu(menu), 400, 300);
        app.frame();
        let button = app.find_widget(Role::Button, Some("Add a widget")).unwrap();
        app.focus(Some(button));
        app.dispatch_key(key);
        app.frame();
        let pulse = app.find_widget(Role::MenuItem, Some("Pulse"));
        assert!(pulse.is_some(), "{key:?} opens the menu");
        assert_eq!(app.focused_widget(), pulse, "{key:?} focuses the first row");

        let notes = app.find_widget(Role::MenuItem, Some("Notes"));
        app.dispatch_key(UiKey::Down { shift: false });
        assert_eq!(app.focused_widget(), notes, "Down skips the disabled row");
        app.dispatch_key(UiKey::Down { shift: false });
        assert_eq!(app.focused_widget(), pulse, "Down wraps to the first row");
        app.dispatch_key(UiKey::Up { shift: false });
        assert_eq!(app.focused_widget(), notes, "Up wraps to the last row");
        app.dispatch_key(UiKey::Home {
            shift: false,
            ctrl: false,
        });
        assert_eq!(app.focused_widget(), pulse, "Home goes to the first row");
        app.dispatch_key(UiKey::End {
            shift: false,
            ctrl: false,
        });
        assert_eq!(app.focused_widget(), notes, "End goes to the last row");

        app.dispatch_key(key);
        app.frame();
        assert_eq!(picked.get(), 1, "{key:?} on a row picks it");
        assert!(!app.context_menu_is_open(), "picking a row closes the menu");
        assert_eq!(
            app.focused_widget(),
            Some(button),
            "focus returns to the button"
        );

        app.dispatch_key(key);
        app.frame();
        assert!(app.context_menu_is_open(), "{key:?} opens the menu again");
        app.dispatch_key(UiKey::Escape);
        app.frame();
        assert!(!app.context_menu_is_open(), "Escape closes the menu");
        assert_eq!(app.focused_widget(), Some(button), "Escape returns focus");
        assert_eq!(picked.get(), 1, "Escape picks nothing");
    }
}

/// A menu button inside a modal dialog walks its menu the same way, and a
/// row picked with the pointer after a keyboard open still gives focus back
/// to the button. A pointer-opened menu starts the walk on Down.
#[test]
fn a_menu_button_in_a_modal_keeps_its_keyboard_walk() {
    use schnellui::widgets::{Button, ContextMenu, ContextMenuItem, Dialog, Stack};
    let menu = ContextMenu::new()
        .item(ContextMenuItem::new("Rename").on_select(|| {}))
        .item(ContextMenuItem::new("Delete").on_select(|| {}));
    let mut app = App::mount_with_size(
        Stack::new()
            .child(Button::new("Background"))
            .child(Dialog::new("Pane").child(Button::new("More").menu(menu))),
        400,
        300,
    );
    app.frame();
    let more = app.find_widget(Role::Button, Some("More")).unwrap();
    app.focus(Some(more));
    app.dispatch_key(UiKey::Enter);
    app.frame();
    let rename = app.find_widget(Role::MenuItem, Some("Rename"));
    assert!(rename.is_some(), "Enter opens the menu inside the modal");
    assert!(
        app.a11y_json().contains("\"Rename\""),
        "the menu inside a modal is in the accessibility tree"
    );
    assert_eq!(app.focused_widget(), rename, "focus lands on the first row");
    app.dispatch_key(UiKey::Down { shift: false });
    let delete = app.find_widget(Role::MenuItem, Some("Delete")).unwrap();
    assert_eq!(app.focused_widget(), Some(delete));

    assert!(app.activate_context_menu_item(delete).is_some());
    app.frame();
    assert!(!app.context_menu_is_open());
    assert_eq!(
        app.focused_widget(),
        Some(more),
        "a pointer pick returns focus too"
    );

    assert!(app.dispatch_click(more), "a click opens the menu");
    app.frame();
    assert_eq!(
        app.focused_widget(),
        Some(more),
        "a click leaves focus alone"
    );
    app.dispatch_key(UiKey::Down { shift: false });
    let rename = app.find_widget(Role::MenuItem, Some("Rename"));
    assert_eq!(app.focused_widget(), rename, "Down starts the walk");
    app.dispatch_key(UiKey::Tab { shift: false });
    assert!(!app.context_menu_is_open(), "Tab closes the menu");
    assert_eq!(
        app.focused_widget(),
        Some(more),
        "Tab gives focus back first"
    );
}

/// Escape closes an open dropdown inside a dialog before the dialog, even
/// when the list was opened by an assistive click that left focus elsewhere.
/// Before this, Escape in the playground with the Theme list opened that way
/// skipped the list.
#[test]
fn escape_closes_an_open_list_before_its_dialog() {
    use schnellui::widgets::{Button, Dialog, Dropdown, DropdownOption, Stack};
    use std::cell::Cell;
    use std::rc::Rc;
    let dismissed = Rc::new(Cell::new(0));
    let on_dismiss = dismissed.clone();
    let toggled = Rc::new(Cell::new(0));
    let on_toggle = toggled.clone();
    let mut app = App::mount_with_size(
        Stack::new().child(Button::new("Background")).child(
            Dialog::new("Settings")
                .on_dismiss(move || on_dismiss.set(on_dismiss.get() + 1))
                .child(Button::new("Apply"))
                .child(
                    // Open as an assistive click leaves it: focus stays on Apply.
                    Dropdown::new("Theme")
                        .open(true)
                        .on_toggle(move || on_toggle.set(on_toggle.get() + 1))
                        .option(DropdownOption::new("Light"))
                        .option(DropdownOption::new("Dark")),
                ),
        ),
        600,
        400,
    );
    app.frame();
    let apply = app.find_widget(Role::Button, Some("Apply")).unwrap();
    app.focus(Some(apply));
    assert!(app.find_widget(Role::ListBoxOption, Some("Dark")).is_some());
    // Focus moves that close a static `open(true)` list fire it too.
    let before = toggled.get();
    // Dropdown visibility is structural: closing fires `on_toggle` and the
    // host remounts with the list shut.
    app.dispatch_key(UiKey::Escape);
    assert_eq!(toggled.get(), before + 1, "Escape asks the list to close");
    assert_eq!(dismissed.get(), 0, "the dialog stays open");
}

/// Down and Up from the trigger of an open dropdown step from the chosen
/// option and wrap, so reopening with the last option chosen and pressing
/// Down reaches the first option, not the chosen one again.
#[test]
fn arrows_from_an_open_dropdown_trigger_step_from_the_chosen_option() {
    use schnellui::widgets::{Dropdown, DropdownOption};
    const NAMES: [&str; 4] = ["Light", "Dark", "Sepia", "Candy"];
    // (chosen index or none, Down target, Up target)
    let cases = [
        (Some(3), "Light", "Sepia"),
        (Some(0), "Dark", "Candy"),
        (Some(1), "Sepia", "Light"),
        (None, "Light", "Candy"),
    ];
    for (chosen, down, up) in cases {
        for (key, want) in [
            (UiKey::Down { shift: false }, down),
            (UiKey::Up { shift: false }, up),
        ] {
            let mut dropdown = Dropdown::new("Theme").open(true);
            for (i, name) in NAMES.iter().enumerate() {
                dropdown = dropdown.option(DropdownOption::new(*name).selected(chosen == Some(i)));
            }
            let mut app = App::mount_with_size(dropdown, 400, 300);
            app.frame();
            let combo = app.find_widget(Role::ComboBox, Some("Theme")).unwrap();
            app.focus(Some(combo));
            assert!(app.dispatch_key(key), "{chosen:?} {key:?}");
            let landed = app.focused_widget().unwrap();
            let name = app.scene().a11y(landed).and_then(|a| a.name.clone());
            assert_eq!(name.as_deref(), Some(want), "{chosen:?} {key:?}");
        }
    }
}

/// Closing or picking from a menu whose row wears the focus ring takes the
/// ring with the row. Before this, right-click a text field, Up, then blur
/// left the ring's record on the removed row.
#[test]
fn closing_a_menu_drops_the_ring_of_its_focused_row() {
    use schnellui::widgets::{Button, ContextMenu, ContextMenuItem};
    // `None` blurs, as a click on empty space or another window does.
    let closers = [
        Some(UiKey::Tab { shift: false }),
        Some(UiKey::Escape),
        Some(UiKey::Char("x")),
        Some(UiKey::Enter),
        None,
    ];
    for close in closers {
        let menu = ContextMenu::new()
            .item(ContextMenuItem::new("Pulse").on_select(|| {}))
            .item(ContextMenuItem::new("Notes").on_select(|| {}));
        let mut app = App::mount_with_size(Button::new("Add").menu(menu), 400, 300);
        app.frame();
        let add = app.find_widget(Role::Button, Some("Add")).unwrap();
        app.focus(Some(add));
        assert!(app.dispatch_click(add), "a click opens the menu");
        app.frame();
        app.dispatch_key(UiKey::Up { shift: false });
        assert!(app.focused_context_menu_row().is_some());
        match close {
            Some(key) => app.dispatch_key(key),
            None => app.focus(None),
        };
        app.frame();
        assert!(!app.context_menu_is_open(), "{close:?} closes the menu");
        assert_eq!(
            schnellui::widgets::probes::decoration_faults(&app.widgets, app.scene()),
            None,
            "{close:?}"
        );
        let expected = close.map(|_| add);
        assert_eq!(app.focused_widget(), expected, "{close:?} returns focus");
    }
}

fn removable_rows(names: &[&str]) -> schnellui::widgets::Column {
    use schnellui::widgets::{Button, Column};
    names.iter().fold(Column::new(), |column, name| {
        column.child(Button::new(format!("Remove {name}")))
    })
}

fn remove_button(app: &App, name: &str) -> schnellui::scene::WidgetId {
    app.find_widget(Role::Button, Some(&format!("Remove {name}")))
        .unwrap()
}

/// Mounts `before`, focuses `focused` by keyboard or pointer, remounts `after`
/// and returns the replacement together with its focus ring state.
fn remount_without(before: &[&str], after: &[&str], focused: &str, keyboard: bool) -> (App, bool) {
    let mut previous = App::mount_with_size(removable_rows(before), 400, 300);
    previous.frame();
    let target = remove_button(&previous, focused);
    if keyboard {
        assert!(previous.focus(Some(target)));
        assert!(schnellui::widgets::focus_ring_visible(
            &previous.widgets,
            target
        ));
    } else {
        assert!(previous.pointer_focus(Some(target)));
    }
    let mut replacement = App::mount_with_size(removable_rows(after), 400, 300);
    replacement.inherit_remount_state(&previous);
    let ring = replacement
        .focused_widget()
        .is_some_and(|id| schnellui::widgets::focus_ring_visible(&replacement.widgets, id));
    (replacement, ring)
}

#[test]
fn remount_moves_focus_to_the_next_row_when_the_focused_one_is_removed() {
    let (app, ring) = remount_without(&["A", "B", "C"], &["A", "C"], "B", true);
    assert_eq!(app.focused_widget(), Some(remove_button(&app, "C")));
    assert!(ring, "keyboard focus keeps its ring");
}

#[test]
fn remount_moves_focus_to_the_previous_row_when_the_last_is_removed() {
    let (app, ring) = remount_without(&["A", "B", "C"], &["A", "B"], "C", true);
    assert_eq!(app.focused_widget(), Some(remove_button(&app, "B")));
    assert!(ring);
}

#[test]
fn remount_pointer_focus_is_cleared_and_tab_starts_at_the_neighbour() {
    let (mut app, ring) = remount_without(&["A", "B", "C"], &["A", "C"], "B", false);
    assert_eq!(app.focused_widget(), None, "no invisible focus on a row");
    assert!(!ring);
    assert!(app.dispatch_key(UiKey::Tab { shift: false }));
    assert_eq!(app.focused_widget(), Some(remove_button(&app, "C")));
}

#[test]
fn remount_drops_focus_when_no_neighbour_survives() {
    let (app, _) = remount_without(&["A", "B"], &["Z"], "B", true);
    assert_eq!(app.focused_widget(), None);
}

#[test]
fn replace_subtree_moves_focus_to_the_nearest_outside_neighbour() {
    use schnellui::widgets::{Button, Column};
    for (keyboard, expect_ring) in [(true, true), (false, false)] {
        let slot = schnellui::widgets::ComponentRef::new();
        let view = |inner: &str| {
            Column::new()
                .child(Button::new("Before"))
                .child(Button::new(inner.to_string()).with_ref(slot))
                .child(Button::new("After"))
        };
        let mut app = App::mount_with_size(view("Remove me"), 400, 300);
        app.frame();
        let target = app.find_widget(Role::Button, Some("Remove me")).unwrap();
        if keyboard {
            assert!(app.focus(Some(target)));
        } else {
            assert!(app.pointer_focus(Some(target)));
        }
        app.replace_subtree(slot, Column::new()).unwrap();
        app.frame();
        let after = app.find_widget(Role::Button, Some("After")).unwrap();
        if keyboard {
            assert_eq!(app.focused_widget(), Some(after));
            assert_eq!(app.focus_ring_shown(), expect_ring);
        } else {
            // Invisible pointer focus is cleared; Tab starts at the neighbour.
            assert_eq!(app.focused_widget(), None);
            assert!(app.dispatch_key(UiKey::Tab { shift: false }));
            assert_eq!(app.focused_widget(), Some(after));
        }

        // Removing the last control falls back to the previous one.
        let slot = schnellui::widgets::ComponentRef::new();
        let mut app = App::mount_with_size(
            Column::new()
                .child(Button::new("Before"))
                .child(Button::new("Last").with_ref(slot)),
            400,
            300,
        );
        app.frame();
        let last = app.find_widget(Role::Button, Some("Last")).unwrap();
        assert!(app.focus(Some(last)));
        app.replace_subtree(slot, Column::new()).unwrap();
        let before = app.find_widget(Role::Button, Some("Before")).unwrap();
        assert_eq!(app.focused_widget(), Some(before));
    }
}

#[test]
fn replace_subtree_keeps_focus_on_the_same_identity_inside_the_branch() {
    use schnellui::widgets::{Button, Column};
    let slot = schnellui::widgets::ComponentRef::new();
    let button = schnellui::widgets::ComponentRef::new();
    let mut app = App::mount_with_size(
        Column::new().child(Button::new("Before")).child(
            Column::new()
                .child(Button::new("Keep").with_ref(button))
                .with_ref(slot),
        ),
        400,
        300,
    );
    app.frame();
    let keep = app.find_widget(Role::Button, Some("Keep")).unwrap();
    assert!(app.focus(Some(keep)));
    app.replace_subtree(
        slot,
        Column::new().child(Button::new("Kept").with_ref(button)),
    )
    .unwrap();
    let kept = app.find_widget(Role::Button, Some("Kept")).unwrap();
    assert_eq!(app.focused_widget(), Some(kept));
}

/// A tab can carry a hover tooltip: the pointer over it paints the label
/// above the tab, and the tab keeps its role and accessible name.
#[test]
fn a_tab_shows_its_tooltip_on_hover() {
    use schnellui::scene::{Point, Primitive};
    use schnellui::widgets::{Column, Panel, Tab, TabBar};
    let mut app = App::mount_with_size(
        Column::new()
            .child(Panel::new().width(10.0).height(60.0))
            .child(
                TabBar::new()
                    .child(
                        Tab::new("Security")
                            .display("")
                            .tooltip("Security")
                            .selected(true),
                    )
                    .child(Tab::new("Audio").display("").tooltip("Audio")),
            ),
        320,
        200,
    );
    app.frame();
    let id = app.find_widget(Role::Tab, Some("Security")).unwrap();
    let r = app.scene().layout(id).unwrap().rect;
    let above = |app: &App| {
        app.scene()
            .paint(id)
            .unwrap()
            .primitives
            .iter()
            .filter(|p| {
                matches!(p, Primitive::SolidRect { rect, color, .. }
                if color.a > 0 && rect.bottom() <= r.y)
            })
            .count()
    };
    let before = above(&app);
    app.update_pointer_proximity(Point {
        x: r.x + r.width * 0.5,
        y: r.y + r.height * 0.5,
    });
    app.frame();
    assert!(above(&app) > before, "hovering the tab paints its tooltip");
}

/// `Tab::tooltip_when` shows the tooltip only while the window matches the query, and
/// follows a resize.
#[test]
fn a_tab_tooltip_shows_only_while_the_window_matches_its_query() {
    use schnellui::scene::{Point, Primitive};
    use schnellui::widgets::{Column, Panel, ResponsiveQuery, Tab, TabBar};
    let mut app = App::mount_with_size(
        Column::new()
            .child(Panel::new().width(10.0).height(60.0))
            .child(
                TabBar::new().child(
                    Tab::new("Audio")
                        .display("")
                        .tooltip("Audio")
                        .tooltip_when(ResponsiveQuery::viewport().max_width(300.0))
                        .selected(true),
                ),
            ),
        400,
        200,
    );
    app.frame();
    let id = app.find_widget(Role::Tab, Some("Audio")).unwrap();
    let r = app.scene().layout(id).unwrap().rect;
    let at = Point {
        x: r.x + r.width * 0.5,
        y: r.y + r.height * 0.5,
    };
    let painted = |app: &App| {
        app.scene()
            .paint(id)
            .unwrap()
            .primitives
            .iter()
            .filter(|p| {
                matches!(p, Primitive::SolidRect { rect, color, .. }
                if color.a > 0 && rect.bottom() <= r.y)
            })
            .count()
    };
    let before = painted(&app);
    // 400 wide: the query wants at most 300, so no tooltip.
    app.update_pointer_proximity(at);
    app.frame();
    assert_eq!(painted(&app), before, "a wide window shows no tooltip");
    // Narrower: the tooltip comes.
    app.resize(280.0, 200.0);
    app.frame();
    let r = app.scene().layout(id).unwrap().rect;
    let before = painted(&app);
    app.update_pointer_proximity(Point {
        x: r.x + r.width * 0.5,
        y: r.y + r.height * 0.5,
    });
    app.frame();
    assert!(painted(&app) > before, "a narrow window shows it");
}

/// A tab bar at the top of the window has no room above it, so the tooltip
/// opens below the tab, over the content that follows the bar. The tab paints
/// as an overlay, so the content laid out after it does not cover the tooltip.
#[test]
fn a_tab_tooltip_below_the_tab_stays_above_the_content_after_it() {
    use schnellui::scene::{Point, Primitive};
    use schnellui::widgets::{Column, Panel, Tab, TabBar};
    let (width, height) = (320_u32, 200_u32);
    let mut app = App::mount_with_size(
        Column::new()
            .child(
                TabBar::new().child(
                    Tab::new("Security")
                        .display("S")
                        .tooltip("Security settings")
                        .selected(true),
                ),
            )
            .child(Panel::new().width(320.0).height(180.0)),
        width,
        height,
    );
    app.frame();
    let id = app.find_widget(Role::Tab, Some("Security")).unwrap();
    let r = app.scene().layout(id).unwrap().rect;
    app.update_pointer_proximity(Point {
        x: r.x + r.width * 0.5,
        y: r.y + r.height * 0.5,
    });
    app.frame();
    let tip = app
        .scene()
        .paint(id)
        .unwrap()
        .primitives
        .iter()
        .filter_map(|p| match p {
            Primitive::SolidRect { rect, color, .. } if color.a > 0 && rect.y >= r.bottom() => {
                Some(*rect)
            }
            _ => None,
        })
        .next_back()
        .expect("the tooltip opens below the tab");
    let pixels = app.render_rgba8().unwrap();
    let at = |x: f32, y: f32| {
        let i = ((y as usize) * width as usize + x as usize) * 4;
        [pixels[i], pixels[i + 1], pixels[i + 2]]
    };
    let panel = at(width as f32 - 10.0, height as f32 - 10.0);
    assert_ne!(
        at(tip.x + tip.width * 0.5, tip.y + tip.height * 0.5),
        panel,
        "the panel after the tab bar covers the tooltip"
    );
}

/// The menu a keyboard or AccessKit request opens hangs from where the field is
/// drawn, not from its layout box: inside a scrolled view they differ.
#[test]
fn a_context_menu_opened_by_action_hangs_from_the_drawn_field() {
    use schnellui::a11y::accesskit_reexport::{Action, ActionRequest, TreeId};
    use schnellui::a11y::to_access_id;
    use schnellui::widgets::{Column, Scroll, Text, TextInput};

    let mut content = Column::new();
    for row in 0..30 {
        content = content.child(Text::new(format!("Row {row}")));
    }
    let mut app = App::mount_with_size(
        Scroll::new()
            .size(300.0, 200.0)
            .child(content.child(TextInput::new("draft").label("Note"))),
        400,
        800,
    );
    app.frame();
    let input = app.find_widget(Role::TextInput, Some("Note")).unwrap();
    let scroll = app.find_widget(Role::ScrollView, None).unwrap();
    assert!(schnellui::widgets::dispatch_scroll(
        &app.widgets,
        &mut app.scene,
        scroll,
        10_000.0,
    ));
    app.frame();
    let r = app.scene().layout(input).unwrap().rect;
    let drawn_bottom = r.bottom() + app.scene().composited_offset(input).y;
    assert!(drawn_bottom < r.bottom() - 50.0, "the field is scrolled");
    assert!(app.dispatch_action(&ActionRequest {
        action: Action::ShowContextMenu,
        target_tree: TreeId::ROOT,
        target_node: to_access_id(input),
        data: None,
    }));
    let menu = app.find_widget(Role::Menu, Some("Text editing")).unwrap();
    // Where it is drawn: the scroll view that holds the menu's layer moves its
    // layout box.
    let menu_y = app.scene().layout(menu).unwrap().rect.y + app.scene().composited_offset(menu).y;
    assert!(
        (menu_y - drawn_bottom).abs() < 6.0,
        "menu drawn at {menu_y}, field drawn down to {drawn_bottom}"
    );
}

/// Slider rows in a context menu.
mod menu_slider {
    use std::cell::Cell;
    use std::rc::Rc;

    use schnellui::widgets::{Column, ContextMenu, ContextMenuItem};

    use super::*;

    /// A menu with a heading, a slider from 0 to 10 at `level` that writes its moves to `moved`,
    /// and a command.
    fn level_menu(level: f32, moved: Rc<Cell<f32>>) -> ContextMenu {
        ContextMenu::new()
            .item(ContextMenuItem::heading(format!("Level {level}")))
            .item(
                ContextMenuItem::slider("Level", level, 0.0, 10.0)
                    .step(1.0)
                    .on_change(move |value| moved.set(value)),
            )
            .item(ContextMenuItem::new("Reset").on_select(|| {}))
    }

    fn set_slider(app: &mut App, slider: schnellui::scene::WidgetId, value: &str) -> bool {
        use schnellui::a11y::accesskit_reexport::{Action, ActionData, ActionRequest, TreeId};
        app.dispatch_action(&ActionRequest {
            action: Action::SetValue,
            target_tree: TreeId::ROOT,
            target_node: schnellui::a11y::to_access_id(slider),
            data: Some(ActionData::Value(value.into())),
        })
    }

    #[test]
    fn a_slider_row_moves_and_the_menu_stays_open() {
        use schnellui::widgets::Button;

        let moved = Rc::new(Cell::new(-1.0));
        let mut app = App::mount_with_size(
            Button::new("Volume").menu(level_menu(5.0, moved.clone())),
            400,
            300,
        );
        app.frame();
        let button = app.find_widget(Role::Button, Some("Volume")).unwrap();
        assert!(app.dispatch_click(button));
        let slider = app.find_widget(Role::Slider, Some("Level")).unwrap();
        assert_eq!(
            app.scene().a11y(slider).unwrap().value.as_deref(),
            Some("5")
        );
        // Its track runs inside the menu, beside the command's row.
        let reset = app.find_widget(Role::MenuItem, Some("Reset")).unwrap();
        let (track, row) = (
            app.scene().layout(slider).unwrap().rect,
            app.scene().layout(reset).unwrap().rect,
        );
        assert!(
            track.x > row.x && track.right() < row.right(),
            "{track:?} in {row:?}"
        );

        assert!(set_slider(&mut app, slider, "7"));
        assert_eq!(moved.get(), 7.0);
        assert!(app.context_menu_is_open(), "a move closed the menu");
        // Picking the slider does nothing; it is set, not chosen.
        assert!(app.activate_context_menu_item(slider).is_none());
        assert!(app.context_menu_is_open());

        // The keyboard: Right and Left step it, Enter leaves it be, Down walks on.
        assert!(app.focus(Some(slider)));
        assert!(app.dispatch_key(UiKey::Right {
            shift: false,
            ctrl: false
        }));
        assert_eq!(moved.get(), 8.0);
        assert!(app.dispatch_key(UiKey::PageDown));
        assert_eq!(moved.get(), 0.0);
        assert!(!app.dispatch_key(UiKey::Enter));
        assert!(
            app.context_menu_is_open(),
            "a key on the slider closed the menu"
        );
        assert!(app.dispatch_key(UiKey::Down { shift: false }));
        assert_eq!(app.focused_widget(), Some(reset));

        // Closing it takes the slider's state with it.
        assert!(app.dispatch_key(UiKey::Escape));
        assert!(!app.context_menu_is_open());
        assert!(app.scene().node(slider).is_none());
    }

    #[test]
    fn an_open_menu_follows_its_control_through_a_subtree_replacement() {
        use schnellui::widgets::{Button, ComponentRef};

        let (slot, other) = (ComponentRef::new(), ComponentRef::new());
        let moved = Rc::new(Cell::new(-1.0));
        let control = |level: f32| Button::new("Volume").menu(level_menu(level, moved.clone()));
        let mut app = App::mount_with_size(
            Column::new()
                .child(
                    Column::new()
                        .with_ref(other)
                        .child(Button::new("Elsewhere")),
                )
                .child(Column::new().with_ref(slot).child(control(5.0))),
            400,
            300,
        );
        app.frame();
        let button = app.find_widget(Role::Button, Some("Volume")).unwrap();
        assert!(app.dispatch_click(button));
        let slider = app.find_widget(Role::Slider, Some("Level")).unwrap();
        assert!(app.focus(Some(slider)));
        assert!(set_slider(&mut app, slider, "7"));

        // The app rebuilds the control at the new level: the menu stays, on the same nodes, and
        // shows the new value. The slider keeps the keyboard.
        app.replace_subtree(slot, Column::new().child(control(7.0)))
            .unwrap();
        app.frame();
        assert!(app.context_menu_is_open(), "the rebuild closed the menu");
        assert_eq!(app.find_widget(Role::Slider, Some("Level")), Some(slider));
        assert_eq!(app.focused_widget(), Some(slider));
        assert_eq!(
            app.scene().a11y(slider).unwrap().value.as_deref(),
            Some("7")
        );
        // Its moves reach the rebuilt control's menu.
        assert!(set_slider(&mut app, slider, "3"));
        assert_eq!(moved.get(), 3.0);

        // A rebuild of something else leaves the menu alone.
        app.replace_subtree(other, Button::new("Elsewhere"))
            .unwrap();
        app.frame();
        assert_eq!(app.find_widget(Role::Slider, Some("Level")), Some(slider));

        // A control whose menu has other rows opens that menu where the old one was.
        app.replace_subtree(
            slot,
            Column::new()
                .child(Button::new("Volume").menu(
                    ContextMenu::new().item(ContextMenuItem::new("Unmute").on_select(|| {})),
                )),
        )
        .unwrap();
        app.frame();
        app.frame();
        assert!(app.context_menu_is_open(), "the menu did not open again");
        assert!(app.find_widget(Role::MenuItem, Some("Unmute")).is_some());
        assert!(app.find_widget(Role::Slider, Some("Level")).is_none());

        // A control that goes closes its menu.
        app.replace_subtree(slot, Column::new()).unwrap();
        app.frame();
        assert!(!app.context_menu_is_open());
    }
}

/// A command that keeps its menu open when picked, as a delete that asks to be
/// picked again does.
#[test]
fn a_row_that_keeps_the_menu_open_changes_in_place_and_the_next_pick_closes_it() {
    use std::cell::Cell;
    use std::rc::Rc;

    use schnellui::widgets::{Button, Column, ComponentRef, ContextMenu, ContextMenuItem};

    let slot = ComponentRef::new();
    let picks = Rc::new(Cell::new(0));
    // Before the first pick the row arms the delete and keeps the menu open;
    // after it, the row deletes and the menu closes as usual.
    let control = |armed: bool| {
        let sink = picks.clone();
        let (label, keep) = if armed {
            ("Click again to delete", false)
        } else {
            ("Delete", true)
        };
        Button::new("Branch").menu(
            ContextMenu::new()
                .item(ContextMenuItem::new("Rename").on_select(|| {}))
                .item(
                    ContextMenuItem::new(label)
                        .keep_open(keep)
                        .on_select(move || sink.set(sink.get() + 1)),
                ),
        )
    };
    let mut app = App::mount_with_size(
        Column::new().child(Column::new().with_ref(slot).child(control(false))),
        400,
        300,
    );
    app.frame();
    let button = app.find_widget(Role::Button, Some("Branch")).unwrap();
    assert!(app.dispatch_click(button));
    let row = app.find_widget(Role::MenuItem, Some("Delete")).unwrap();
    assert!(app.focus(Some(row)));
    assert!(app.dispatch_key(UiKey::Enter));
    assert_eq!(picks.get(), 1);
    assert!(app.context_menu_is_open(), "the first pick closed the menu");
    assert_eq!(app.focused_widget(), Some(row), "the row lost the keyboard");

    // The app rebuilds the control with the armed row: the menu shows it on the
    // same node, and picking it runs the new callback and closes the menu.
    app.replace_subtree(slot, Column::new().child(control(true)))
        .unwrap();
    app.frame();
    assert!(app.context_menu_is_open(), "the rebuild closed the menu");
    let armed = app
        .find_widget(Role::MenuItem, Some("Click again to delete"))
        .unwrap();
    assert_eq!(armed, row);
    assert!(app.activate_context_menu_item(armed).is_some());
    assert_eq!(picks.get(), 2);
    assert!(!app.context_menu_is_open());
}
