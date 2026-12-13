//! Inputs and call patterns that used to panic inside schnellui. Each test
//! names what crashed before.
//!
//! The signal runtime is process-global; run with `--test-threads=1`.

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use schnellui::charts::{BarChart, LineChart, Sparkline};
use schnellui::scene::{Color, Point};
use schnellui::signal::{create_memo, create_scope, create_signal, dispose, run_in_scope};
use schnellui::testing::Simulator;
use schnellui::widgets::{
    Attribute, Button, Column, Slider, Text, TextInput, View, VirtualList, VirtualListController,
};

/// Reading a signal again inside its own `with` found the value cell taken
/// out of the arena and panicked with "Signal::get on a disposed node".
#[test]
fn a_signal_can_be_read_inside_its_own_read() {
    let items = create_signal(vec![1, 2, 3]);
    assert_eq!(items.with(|list| list.len() + items.get().len()), 6);
    assert_eq!(items.with(|a| items.with(|b| a.len() + b.len())), 6);
    assert_eq!(items.with(|a| items.peek(|b| a.len() * b.len())), 9);
    let total = create_memo(move || items.get().len());
    assert_eq!(total.with(|n| *n + total.get()), 6);
}

/// Writing a signal inside its own read cannot be honoured; it panics with a
/// message that names the mistake instead of claiming the node was disposed.
#[test]
#[should_panic(expected = "Signal updated while this thread is reading or updating it")]
fn updating_a_signal_inside_its_own_read_names_the_mistake() {
    let items = create_signal(vec![1]);
    items.with(|_| items.update(|list| list.push(2)));
}

/// A read on one thread took the value out of the arena, so a read or write
/// on another thread at the same moment panicked (or dropped the write).
#[test]
fn signals_and_memos_are_shared_between_threads() {
    let data = create_signal(vec![0u8; 256]);
    let first = create_memo(move || data.with(|v| v[0]));
    let worker = thread::spawn(move || {
        let mut seen = 0usize;
        for _ in 0..20_000 {
            seen += data.with(|v| v.len());
            seen += data.get().len();
            seen += first.get() as usize % 2;
        }
        seen
    });
    for i in 0..20_000u32 {
        data.update(|v| v[0] = i as u8);
        let _ = first.get();
        let _ = data.with(|v| v.len());
    }
    data.set(vec![1; 256]);
    assert!(worker.join().expect("worker panicked") >= 40_000 * 256);
    assert_eq!(first.get(), 1);
}

/// A thread waiting for a value another thread is reading wakes up, and sees
/// the node gone, when that reader disposes it.
#[test]
fn a_waiting_reader_sees_disposal() {
    let scope = create_scope();
    let value = run_in_scope(scope, || create_signal(String::from("x")));
    let (entered_tx, entered_rx) = mpsc::channel();
    let reader = thread::spawn(move || {
        value.with(|_| {
            entered_tx.send(()).unwrap();
            thread::sleep(Duration::from_millis(50));
            dispose(scope);
        })
    });
    entered_rx.recv().unwrap();
    assert_eq!(value.try_get(), None);
    reader.join().expect("reader panicked");
}

/// A chart sized from NaN or a negative number handed Taffy a negative box,
/// which trips its debug assertion during layout.
#[test]
fn charts_with_unusable_sizes_lay_out() {
    let view = Column::new()
        .child(BarChart::new(vec![1.0, 2.0]).size(f32::NAN, -1.0))
        .child(LineChart::new(vec![]).size(-5.0, f32::INFINITY))
        .child(Sparkline::new(vec![f32::NAN]).size(0.0, f32::NAN));
    let mut sim = Simulator::mount(view, 300, 200);
    sim.resize(120.0, 80.0);
    sim.frame();
}

/// Repeated keys failed an assertion in `VirtualListController`; now a
/// repeat keeps its first row and `insert` moves a key that is present.
#[test]
fn virtual_list_keys_that_repeat_keep_one_row() {
    let list = VirtualListController::new([1u32, 2, 2, 3, 1], 20.0);
    assert_eq!(list.len(), 3);
    list.replace([4u32, 4, 5]);
    assert_eq!(list.len(), 2);
    list.insert(0, 5);
    assert_eq!(list.len(), 2);
    let rows = list.clone();
    let view = Column::new().child(VirtualList::new(rows, |key: &u32| {
        Text::new(format!("row {key}"))
    }));
    let mut sim = Simulator::mount(view, 200, 200);
    list.insert(1, 4);
    list.replace([7u32, 7, 7]);
    sim.frame();
    assert_eq!(list.len(), 1);
}

/// A closure attribute whose value has the wrong type for its property (a
/// number for a color, say) panicked in the frame that applied it.
#[test]
fn closure_attributes_of_the_wrong_type_are_ignored() {
    let view = Column::new()
        .child(Button::new("Color").reactive_attr(Attribute::Color, || 4.0f32))
        .child(Button::new("Padding").reactive_attr(Attribute::Padding, || true))
        .child(Text::new("Size").reactive_attr(Attribute::FontSize, || Color::rgb(1, 1, 1)))
        .child(Button::new("Disabled").reactive_attr(Attribute::Disabled, || 1.0f32))
        .child(Slider::new(0.0, 0.0, 1.0).reactive_attr(Attribute::Value, || false))
        .child(TextInput::new("Invalid").reactive_attr(Attribute::Invalid, || 3u32));
    let mut sim = Simulator::mount(view, 300, 300);
    sim.click_at(Point { x: 20.0, y: 20.0 });
    sim.frame();
}
