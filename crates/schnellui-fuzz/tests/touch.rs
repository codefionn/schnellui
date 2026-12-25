//! Touch on every component.
//!
//! `tap`: one to three taps end as the same mouse clicks do.
//!
//! `cancelled`: a finger the window system takes away changes nothing.
//!
//! `follows`: a scroll moves one viewport by the finger's way past the slop.
//!
//! `fling`: a flick ends at the same place at any frame rate.
//!
//! `echo`: the mouse motion X11 sends along with a finger has no effect.
//!
//! Every other property mixes touch into its input as well.

use proptest::prelude::*;
use schnellui_fuzz::{clicks, components, config, mount, ops, serial, touch, verdict};

macro_rules! touch_properties {
    ($($component:ident),* $(,)?) => {$(
        mod $component {
            use super::*;

            fn component() -> components::Component {
                components::named(stringify!($component))
            }

            proptest! {
                #![proptest_config(config(24))]

                #[test]
                fn tap(
                    m in mount(&component()),
                    before in proptest::collection::vec(ops::op(), 0..12),
                    taps in clicks::any_multi_click(),
                    count in 1u8..=3,
                ) {
                    let _serial = serial();
                    verdict(touch::tap_is_a_click(&component(), m, &before, &taps, count))?;
                }

                #[test]
                fn cancelled(
                    m in mount(&component()),
                    before in proptest::collection::vec(ops::op(), 0..12),
                    n in any::<u8>(),
                    corner in any::<bool>(),
                    hold in 0u32..480,
                    wobble in (-5.0f32..5.0, -5.0f32..5.0),
                ) {
                    let _serial = serial();
                    verdict(touch::cancelled(&component(), m, &before, n, corner, hold, wobble))?;
                }

                #[test]
                fn follows(
                    m in mount(&component()),
                    before in proptest::collection::vec(ops::op(), 0..12),
                    from in (0.0f32..1.0, 0.0f32..1.0),
                    moves in proptest::collection::vec(-60.0f32..60.0, 1..12),
                ) {
                    let _serial = serial();
                    verdict(touch::follows(&component(), m, &before, from, &moves))?;
                }

                #[test]
                fn echo(
                    m in mount(&component()),
                    ops in proptest::collection::vec(touch::fingers_only(), 1..30),
                ) {
                    let _serial = serial();
                    verdict(touch::mouse_echo(&component(), m, &ops))?;
                }
            }
        }
    )*};
}

macro_rules! fling_property {
    ($($component:ident),* $(,)?) => {$(
        mod $component {
            use super::*;

            proptest! {
                #![proptest_config(config(24))]

                #[test]
                fn fling(
                    m in mount(&components::named(stringify!($component))),
                    before in proptest::collection::vec(ops::op(), 0..8),
                    swipe in ops::flick(),
                    frames in proptest::collection::vec(1u32..400, 1..12),
                ) {
                    let _serial = serial();
                    let component = components::named(stringify!($component));
                    verdict(touch::fling_ignores_frames(&component, m, &before, &swipe, &frames))?;
                }
            }
        }
    )*};
}

touch_properties!(
    buttons,
    toggles,
    sliders,
    tabs,
    list,
    table,
    text_input,
    text_area,
    scroll,
    scroll_form,
    scroll_nested,
    scroll_area,
    scroll_virtual,
    scroll_resize,
    dropdown,
    context_menu,
    dialogs,
    grouped_tabs,
    todo,
    rich_text,
    rich_links,
    click_targets,
    combobox,
    signin,
    splitter,
    dock,
    tour,
    modal,
    list_rows,
    status,
    responsive,
    terminal,
);

/// The components that scroll. Where `scroll_virtual` ends depends on the frames
/// it took with the wheel too (see `timing.rs`).
mod flings {
    use super::*;

    fling_property!(
        scroll,
        scroll_form,
        scroll_nested,
        scroll_area,
        scroll_resize
    );
}
