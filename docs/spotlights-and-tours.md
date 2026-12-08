# Spotlights, Explainers & Tours

A spotlight points at one component. It dims the rest of the window, cuts a hole around the target, draws a ring around the hole, and shows a small callout with an arrow. A tour is a list of spotlights shown one at a time. The framework gives you the spotlight; you keep the step state.

![The Save button lit by a spotlight, with a callout under it holding Next and Skip](images/tour-callout.png)

*The `callout_below` scenario of the `tour` example. Regenerate it with `cargo run -p tour -- --scenario callout_below --scale 2 --out docs/images/tour-callout.png`.*

## Spotlight

Tag the target with a `ComponentRef`, then declare a `Spotlight` anywhere in the same view tree:

```rust
let save = ComponentRef::new();

let page = Column::new()
    .child(Button::new("Save").with_ref(save))
    .child(
        Spotlight::new(save)
            .title("Save your note")
            .message("Save keeps a copy on this device.")
            .child(Row::new().child(Button::new("Next").on_click(next)))
            .on_dismiss(end_tour),
    );
```

A spotlight portals to the root like a fixed `Dialog` and paints above modal dialogs, menus and popups. Its presence in the tree is its visibility. To go to the next step, remount or update the tree so it holds a different spotlight, as you do for dialogs. The `tour` example does this with a small state value and the remount hook of `run_windowed_with_viewport`.

What the user sees:

- The dim covers the window except the hole. The hole is the target's box plus a padding (6 px by default). Pointer input inside the hole reaches the target, so the lit control still works. Input anywhere else stops at the spotlight.
- The callout is placed below the target, then above, to the end, to the start, taking the first side where it fits. If none fits, it takes the side with the most room. `SpotlightPlacement::Above`, `Below`, `Start` and `End` choose a side. A chosen side flips to the opposite one only when it does not fit. `Start` and `End` mean left and right, because the layout engine has no right-to-left flow yet.
- The arrow sits on the callout edge that faces the target and points at the target's centre. Its tip stands a few pixels off the hole.
- Escape, or a press and release on the dim, calls `on_dismiss`. Without a handler both do nothing.

Switches: `.dim(false)` keeps the ring and drops the dim (a bare highlight, no callout needed), `.ring(false)`, `.pointer(false)`, `.modal(true)` (the hole stops taking input too), `.placement(..)`, `.max_width(..)`, `.padding(..)`, `.radius(..)`, `.dismiss_on_escape(..)`, `.dismiss_on_backdrop(..)`.

### Accessibility

The callout is a `Role::Dialog` named by its title. The target gets an AccessKit `described_by` relation to the message. A bare highlight adds neither. Keyboard focus is not moved, and the callout's buttons join the tab order. `App::spotlights()` returns a `SpotlightInfo` per mounted spotlight with the `hole`, `callout` and `pointer_tip` in window coordinates, which is what the `tour` assertions check.

### When the target is not there

A target that cannot be found, is hidden, is empty or is scrolled out of its viewport has no hole, ring or arrow. The callout is centred in the window under a full dim. The first time a spotlight shows, its target is scrolled into view once; after that the user scrolls freely and the hole follows the target.

## Explainer dialogs

`Dialog::explains(target)` turns a dialog into a callout with the full dialog chrome: a heading, a divider, a close button, and the arrow to the target.

```rust
Dialog::new("Note title")
    .explains(title)
    .explain_ring(true)
    .on_dismiss(close)
    .child(Text::new("The title is the first line readers see."))
```

It follows the modality of the dialog: a modal explainer dims the page and takes the pointer everywhere, a `.modeless()` one dims nothing and leaves the page usable. Tune it with `explain_placement`, `explain_pointer`, `explain_dim`, `explain_ring` and `explain_style`. A `.persistent()` explainer has no close button and ignores Escape.

## Elements above the dim

`.above_spotlight()` on any view, and `Dialog::above_spotlight()` for a dialog, lifts it over every dim. It is not dimmed and takes the pointer first. Use it for a stepper dialog ("Step 2 of 4" with Back and Next) that must stay usable while a spotlight lights something else.

The element keeps its place in layout, its scroll offset and clip, its tab order and its accessibility node. Only painting and hit testing move to the layer above the dims. Popups, tooltips and dialogs that an exempt element opens are overlays of their own and stay under the dim. `Spotlight::above_spotlight()` puts one spotlight over another.

## Theming

`Theme.spotlight` is a `SpotlightStyle` of optional tokens. `SpotlightStyle::AUTO` leaves all of them to the theme.

| Token | Derived value |
| --- | --- |
| `scrim` | The text colour at 60% opacity. Black at 60% when the text is lighter than the page, so a dark theme is not veiled in grey. |
| `ring`, `ring_width` | The accent, 2 px |
| `hole_padding`, `hole_radius` | 6 px, the control radius plus half the padding |
| `callout_surface`, `callout_text` | `Theme::surface`, `Theme::text` |
| `callout_border` | `Theme::outline`. Also the outline of buttons inside the callout. |
| `callout_shadow`, `callout_radius`, `callout_padding` | On, the popup radius, 14 px |
| `arrow_size`, `gap` | 7 px, 8 px |

`Spotlight::style(..)`, `scrim(..)` and `ring_color(..)` override single tokens for one spotlight. The `themed_dark` scenario of the `tour` example sets a deeper scrim, an amber ring and a lighter callout on top of `theme::DARK`.

## Per renderer

- **Retained scene (wgpu and `render_soft`).** The spotlight is a layer sized to the window. The dim, ring and arrow are four fixed primitives that a frame rewrites in place, so a moving target costs one ref lookup and a rect, and a scroll does not lay out.- **HTML (`render_html`).** The markup uses CSS anchor positioning where the browser has it. `spotlight.js` places the hole, callout and arrow itself where it does not. Escape reaches the topmost spotlight through a hidden dismiss element. The scrim token is a CSS variable, so a theme can change it without new markup.
- **Android (`render_android`).** The spotlight is a zero-size placeholder in its parent. The overlay (`SpotlightView`) lives on top of the activity's content, finds the target by node id, and applies the `SPOT_*` properties listed in the [Android renderer spec](android-renderer.md). Back dismisses it when the app handles `DISMISS`.

All three read the same `Template` description (`template::spotlight`, `Dialog::explains` and the exempt wrapper), so a tour written against the template API runs on each.

## Limits

- One target per spotlight.
- A tour is not a widget. The framework does not count steps, store progress or choose the next step.
- `Start` and `End` are fixed to left and right.
- The ring and hole are rounded rectangles. A circular target is lit by its bounding box.
- The hole follows the target's rectangle, not its visible content.

## Running the example

```sh
cargo run -p tour -- --list
cargo run -p tour -- --all --assert --out-dir shots/tour
cargo run -p tour -- --scenario callout_below --windowed
```

In `--windowed` mode the scenarios are the steps of a tour. Next, Back and Skip move between them, and Escape ends it. See the [examples catalog](../examples/README.md).
