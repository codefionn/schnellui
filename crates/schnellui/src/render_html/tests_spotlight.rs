//! Spotlights in the HTML backend: markup, accessibility wiring, update paths
//! and, where a Chromium is installed, real layout.

use std::cell::Cell;
use std::rc::Rc;

use crate::render_html::renderer::*;
use crate::render_html::scripts::SPOTLIGHT_SCRIPT;

use schnellui::scene::Color;
use schnellui::template::{
    column, dialog, spotlight, Button, ComponentRef, DriveAction, Pad, Role, SpotlightPlacement,
    SpotlightStyle, Template, Text,
};
use schnellui::widgets::Theme;

fn fixture(target: ComponentRef) -> impl Template {
    column()
        .child(Pad::all(200.0).child(Button::new("Target").with_ref(target)))
        .child(
            spotlight(target)
                .title("Step <1>")
                .message("Press & hold")
                .child(Button::new("Next")),
        )
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

/// The page's markup with the (process-unique) ref id replaced.
fn normalized(html: &str, target: ComponentRef) -> String {
    let id = target.id();
    html.replace(&format!(r#"data-sui-ref="{id}""#), r#"data-sui-ref="T""#)
        .replace(
            &format!(r#"data-sui-target="{id}""#),
            r#"data-sui-target="T""#,
        )
        .replace(&format!("sui-ref-{id}"), "sui-ref-T")
        .replace(&format!("sui-spot-{id}"), "sui-spot-T")
}

#[test]
fn the_spotlight_is_native_markup_with_its_accessibility_wiring() {
    let target = ComponentRef::new();
    let id = target.id();
    let page = HtmlRenderer::new(640, 480).render_page(fixture(target));
    let body = page.body();

    // The callout is a non-modal dialog named by its escaped title.
    assert!(body.contains(r#"role="dialog""#));
    assert!(body.contains(&format!(r#"aria-labelledby="sui-spot-{id}-title""#)));
    assert!(body.contains(&format!(r#"id="sui-spot-{id}-title">Step &lt;1&gt;</div>"#)));
    assert!(body.contains(&format!(r#"id="sui-spot-{id}-msg">Press &amp; hold</p>"#)));
    assert!(!body.contains("aria-modal"));
    assert!(!body.contains("<script"), "no raw markup from strings");
    // The target is found by its ref, anchored for CSS and described by the message.
    assert!(body.contains(&format!(r#"data-sui-target="{id}""#)));
    assert!(body.contains(&format!(
        r#"data-sui-ref="{id}" aria-describedby="sui-spot-{id}-msg""#
    )));
    assert_eq!(count(body, "aria-describedby"), 1);
    assert!(page.style().contains(&format!(
        r#"[data-sui-ref="{id}"] {{ anchor-name: --sui-ref-{id}; }}"#
    )));
    assert!(!body.contains("data-sui-missing"));
    // The callout's own content stays real elements.
    assert!(body.contains(r#"data-sui-name="Next""#));
    // The dim, the ring and the arrow are decoration.
    for part in [
        "sui-spotlight-hole",
        "sui-spotlight-ring",
        "sui-spotlight-arrow",
    ] {
        assert!(body.contains(part), "{part}");
    }
}

#[test]
fn a_target_after_the_spotlight_is_described_too() {
    let target = ComponentRef::new();
    let id = target.id();
    let page = HtmlRenderer::new(320, 200).render_page(
        column()
            .child(spotlight(target).title("Before").message("Declared first."))
            .child(Button::new("Late").with_ref(target)),
    );
    assert!(page.body().contains(&format!(
        r#"data-sui-ref="{id}" aria-describedby="sui-spot-{id}-msg""#
    )));
    assert!(!page.body().contains("data-sui-missing"));
}

#[test]
fn a_title_only_spotlight_describes_its_target_by_the_callout() {
    let target = ComponentRef::new();
    let id = target.id();
    let page = HtmlRenderer::new(320, 200).render_page(
        column()
            .child(Button::new("T").with_ref(target))
            .child(spotlight(target).title("Only a title")),
    );
    assert!(page
        .body()
        .contains(&format!(r#"aria-describedby="sui-spot-{id}""#)));
    assert!(!page.body().contains("sui-spotlight-message"));
}

#[test]
fn a_missing_target_marks_the_spotlight_and_describes_nothing() {
    let page = HtmlRenderer::new(320, 200).render_page(
        column().child(Button::new("Page")).child(
            spotlight(ComponentRef::new())
                .title("Nowhere")
                .message("No target."),
        ),
    );
    let body = page.body();
    assert_eq!(count(body, "data-sui-missing"), 1);
    assert_eq!(count(body, "aria-describedby"), 0);
    // The callout still exists; the stylesheet centres it over a full dim.
    assert!(body.contains("sui-spotlight-callout"));
    assert!(body.contains("sui-spotlight-pane-full"));
    assert!(page
        .style()
        .contains(".sui-spotlight[data-sui-missing] .sui-spotlight-callout"));
}

#[test]
fn dim_ring_and_pointer_each_switch_their_parts_off() {
    let target = ComponentRef::new();
    let page = HtmlRenderer::new(320, 200).render_page(
        column().child(Button::new("T").with_ref(target)).child(
            spotlight(target)
                .title("Bare")
                .dim(false)
                .ring(false)
                .pointer(false)
                .padding(2.0)
                .radius(9.0)
                .max_width(200.0),
        ),
    );
    let body = page.body();
    for part in [
        "sui-spotlight-pane",
        "sui-spotlight-hole",
        "sui-spotlight-ring",
        "sui-spotlight-arrow",
        "sui-spotlight-esc",
    ] {
        assert!(!body.contains(part), "{part}");
    }
    assert!(body.contains(
        "--sui-spot-gap:var(--sui-spot-gap-plain);--sui-spot-max:200px;--sui-spot-pad:2px;--sui-spot-radius:9px;"
    ));
}

#[test]
fn the_dim_and_escape_share_one_dismiss_binding() {
    let target = ComponentRef::new();
    let dismissed = Rc::new(Cell::new(0));
    let sink = dismissed.clone();
    let mut page = HtmlRenderer::new(320, 200).render_page(
        column().child(Button::new("T").with_ref(target)).child(
            spotlight(target)
                .title("Dismiss me")
                .on_dismiss(move || sink.set(sink.get() + 1)),
        ),
    );
    assert_eq!(page.handlers.len(), 1);
    let call = format!(r#"onclick="{RUST_BINDING}(JSON.stringify({{id:0,value:''}}))""#);
    // Four panes around the hole, the full pane and the Escape element.
    assert_eq!(count(page.body(), &call), 6);
    let payload = BindingPayload {
        id: 0,
        value: String::new(),
        checked: false,
    };
    invoke_handler(&mut page.handlers[0], &payload).unwrap();
    assert_eq!(dismissed.get(), 1);
}

#[test]
fn placement_and_text_are_data_not_script() {
    let target = ComponentRef::new();
    let page = HtmlRenderer::new(320, 200).render_page(
        column().child(Button::new("T").with_ref(target)).child(
            spotlight(target)
                .title("a\"b")
                .placement(SpotlightPlacement::Start),
        ),
    );
    assert!(page.body().contains(r#"data-sui-placement="start""#));
    assert!(page.body().contains(r#"data-sui-name="a&quot;b""#));
}

#[test]
fn the_golden_markup_of_a_spotlight() {
    let target = ComponentRef::new();
    let page = HtmlRenderer::new(640, 480).render_page(fixture(target));
    let actual = normalized(page.body(), target);
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/render_html/snapshots/spotlight_body.html"
    );
    if std::env::var_os("SCHNELLUI_UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(path).expect("golden snapshot is committed");
    assert!(
        actual == expected.replace("\r\n", "\n"),
        "spotlight markup changed; review the diff and regenerate with SCHNELLUI_UPDATE_SNAPSHOTS=1"
    );
}

#[test]
fn only_pages_with_a_spotlight_carry_the_positioning_script() {
    let target = ComponentRef::new();
    let renderer = HtmlRenderer::new(640, 480);
    let with = renderer.render(fixture(target));
    assert_eq!(count(with.as_str(), SPOTLIGHT_SCRIPT), 1);
    assert!(with.as_str().trim_end().ends_with("</body>\n</html>"));
    let without = renderer.render(Text::new("plain"));
    assert!(!without.as_str().contains("__schnelluiSpotlights"));
    // Without script the stylesheet alone positions it with anchors.
    assert!(with.as_str().contains("@supports (position-area: bottom)"));
    assert!(with.as_str().contains("position-try-fallbacks"));
}

#[cfg(feature = "ssr")]
#[test]
fn server_rendered_pages_carry_a_complete_spotlight() {
    let target = ComponentRef::new();
    let html = HtmlRenderer::new(640, 480)
        .ssr(())
        .render(|_| fixture(target));
    let html = html.as_str();
    assert!(html.contains(&format!(
        r#"aria-describedby="sui-spot-{}-msg""#,
        target.id()
    )));
    assert!(html.contains("sui-spotlight-callout"));
    assert!(html.contains(&format!("anchor-name: --sui-ref-{}", target.id())));
}

#[test]
fn the_stylesheet_follows_the_set_of_targets() {
    let target = ComponentRef::new();
    let renderer = HtmlRenderer::new(320, 200);
    let with = renderer.render_page(fixture(target));
    let without = renderer.render_page(column().child(Button::new("Target").with_ref(target)));
    assert_ne!(with.style_hash(), without.style_hash());
    assert!(!without.style().contains("anchor-name: --sui-ref-"));
}

// ---- real layout, where a browser exists ----

const MEASURE: &str = r#"(() => {
  const box = s => { const e = document.querySelector(s); if (!e) return null;
    const b = e.getBoundingClientRect(); return { x: b.left, y: b.top, w: b.width, h: b.height,
      display: getComputedStyle(e).display }; };
  const t = document.querySelector('[data-sui-ref]').getBoundingClientRect();
  const at = (x, y) => { const e = document.elementFromPoint(x, y); return e ? e.className + '|' + e.textContent.slice(0, 12) : null; };
  return {
    target: box('[data-sui-ref]'), hole: box('.sui-spotlight-hole'), ring: box('.sui-spotlight-ring'),
    callout: box('.sui-spotlight-callout'), arrow: box('.sui-spotlight-arrow'),
    inside: at(t.left + t.width / 2, t.top + t.height / 2), outside: at(5, 5),
    corner: at(635, 475), view: [innerWidth, innerHeight],
  };
})()"#;

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1.5
}

fn run_browser(html: &str, script: &str) -> Option<serde_json::Value> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    let value = runtime.block_on(HtmlRenderer::new(640, 480).evaluate_in_browser(html, script));
    if value.is_none() {
        eprintln!("skipped: no Chromium could be launched");
    }
    value
}

fn field(v: &serde_json::Value, path: &[&str]) -> f64 {
    let mut at = v;
    for key in path {
        at = &at[*key];
    }
    at.as_f64().unwrap_or_else(|| panic!("{path:?} in {v}"))
}

/// The hole, ring and callout land where the retained spotlight puts them:
/// the hole is the target grown by the padding, the callout sits one arrow
/// reach and air below it, and input in the hole reaches the target.
fn check_layout(m: &serde_json::Value, arrow: bool) {
    let (tx, ty, tw, th) = (
        field(m, &["target", "x"]),
        field(m, &["target", "y"]),
        field(m, &["target", "w"]),
        field(m, &["target", "h"]),
    );
    for part in ["hole", "ring"] {
        assert!(near(field(m, &[part, "x"]), tx - 6.0), "{part} x in {m}");
        assert!(near(field(m, &[part, "y"]), ty - 6.0), "{part} y in {m}");
        assert!(near(field(m, &[part, "w"]), tw + 12.0), "{part} w in {m}");
        assert!(near(field(m, &[part, "h"]), th + 12.0), "{part} h in {m}");
    }
    let callout_top = field(m, &["callout", "y"]);
    assert!(
        near(callout_top, ty + th + 6.0 + 11.0),
        "callout below in {m}"
    );
    let callout_centre = field(m, &["callout", "x"]) + field(m, &["callout", "w"]) / 2.0;
    assert!(
        near(callout_centre, tx + tw / 2.0),
        "centred on the target in {m}"
    );
    assert!(m["inside"].as_str().unwrap().contains("Target"), "{m}");
    assert!(
        m["outside"]
            .as_str()
            .unwrap()
            .contains("sui-spotlight-pane"),
        "{m}"
    );
    assert!(
        m["corner"].as_str().unwrap().contains("sui-spotlight-pane"),
        "{m}"
    );
    let shown = m["arrow"]["display"] == "block";
    assert_eq!(shown, arrow, "arrow in {m}");
    if arrow {
        let ax = field(m, &["arrow", "x"]) + field(m, &["arrow", "w"]) / 2.0;
        let ay = field(m, &["arrow", "y"]) + field(m, &["arrow", "h"]) / 2.0;
        assert!(
            near(ax, tx + tw / 2.0),
            "arrow aims at the target centre in {m}"
        );
        assert!(
            near(ay, callout_top),
            "arrow sits on the callout's top edge in {m}"
        );
    }
}

#[test]
fn script_places_the_parts_like_the_retained_spotlight() {
    let target = ComponentRef::new();
    let html = HtmlRenderer::new(640, 480)
        .render(fixture(target))
        .into_string();
    let Some(m) = run_browser(&html, MEASURE) else {
        return;
    };
    check_layout(&m, true);
}

#[test]
fn css_alone_places_the_parts_with_anchor_positioning() {
    let target = ComponentRef::new();
    let html = HtmlRenderer::new(640, 480)
        .render(fixture(target))
        .into_string()
        .replace(SPOTLIGHT_SCRIPT, "");
    assert!(!html.contains("__schnelluiSpotlights"));
    let Some(m) = run_browser(&html, MEASURE) else {
        return;
    };
    check_layout(&m, false);
}

#[test]
fn escape_and_the_dim_call_the_dismiss_handler() {
    let target = ComponentRef::new();
    let html = HtmlRenderer::new(640, 480)
        .render(
            column()
                .child(Pad::all(200.0).child(Button::new("Target").with_ref(target)))
                .child(spotlight(target).title("Hi").on_dismiss(|| {})),
        )
        .into_string();
    let script = r#"(() => {
      window.__calls = [];
      window.__schnellui_rust_event = payload => window.__calls.push(payload);
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
      const pane = document.elementFromPoint(5, 5);
      pane.click();
      return window.__calls;
    })()"#;
    let Some(calls) = run_browser(&html, script) else {
        return;
    };
    assert_eq!(calls.as_array().map(Vec::len), Some(2), "{calls}");
}

#[test]
fn the_callout_flips_and_clamps_inside_the_window() {
    // A target at the bottom edge sends the callout above it.
    let target = ComponentRef::new();
    let html = HtmlRenderer::new(640, 480)
        .render(
            column()
                .child(Pad::all(0.0).child(Text::new("filler")))
                .child(column().height(440.0).child(Text::new("top")))
                .child(Button::new("Low").with_ref(target))
                .child(
                    spotlight(target)
                        .title("Above please")
                        .message("Not enough room below."),
                ),
        )
        .into_string();
    let Some(m) = run_browser(&html, MEASURE) else {
        return;
    };
    let (ty, cy, ch) = (
        field(&m, &["target", "y"]),
        field(&m, &["callout", "y"]),
        field(&m, &["callout", "h"]),
    );
    assert!(cy + ch <= ty, "callout above the target: {m}");
    assert!(cy >= 12.0 - 1.0, "inside the window margin: {m}");
}

#[test]
fn a_missing_target_centres_the_callout_over_a_full_dim() {
    let html = HtmlRenderer::new(640, 480)
        .render(
            column().child(Button::new("Page")).child(
                spotlight(ComponentRef::new())
                    .title("Nowhere")
                    .message("No target."),
            ),
        )
        .into_string();
    let script = r#"(() => {
      const c = document.querySelector('.sui-spotlight-callout').getBoundingClientRect();
      const e = document.elementFromPoint(20, 20);
      return { cx: c.left + c.width / 2, cy: c.top + c.height / 2, hit: e.className,
        hole: getComputedStyle(document.querySelector('.sui-spotlight-pane-full')).display };
    })()"#;
    let Some(m) = run_browser(&html, script) else {
        return;
    };
    assert!(
        near(field(&m, &["cx"]), 320.0) && near(field(&m, &["cy"]), 240.0),
        "{m}"
    );
    assert!(
        m["hit"]
            .as_str()
            .unwrap()
            .contains("sui-spotlight-pane-full"),
        "{m}"
    );
}

/// A live update that moves the spotlight to another target and then removes
/// it reconciles to exactly the expected DOM (the scenario errors if not).
#[test]
fn a_live_update_retargets_and_removes_the_spotlight() {
    let step = Rc::new(Cell::new(0u8));
    let (first, second) = (ComponentRef::new(), ComponentRef::new());
    let shared = step.clone();
    let view = move || {
        let advance = shared.clone();
        let spot = match shared.get() {
            0 => Some(spotlight(first).title("One").message("Step message.")),
            1 => Some(spotlight(second).title("Two").message("Step message.")),
            _ => None,
        };
        SpotlightPage {
            page: column()
                .child(Button::new("First").with_ref(first))
                .child(Button::new("Second").with_ref(second))
                .child(Button::new("Next").on_click(move || advance.set(advance.get() + 1))),
            spot,
        }
    };
    let png = std::env::temp_dir().join(format!("sui-spotlight-{}.png", std::process::id()));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let result = runtime.block_on(HtmlRenderer::new(480, 320).render_scenario(
        view,
        &[
            DriveAction::click(Role::Button, "Next"),
            DriveAction::click(Role::Button, "Next"),
        ],
        &png,
    ));
    let _ = std::fs::remove_file(&png);
    match result {
        Ok(_) => assert_eq!(step.get(), 2),
        // No browser on this machine: the layout tests above skip the same way.
        Err(error) if step.get() == 0 => eprintln!("skipped: {error}"),
        Err(error) => panic!("{error}"),
    }
}

/// A page and, while a step is active, its spotlight.
struct SpotlightPage<P, S> {
    page: P,
    spot: Option<S>,
}

impl<P: Template, S: Template> Template for SpotlightPage<P, S> {
    fn render<R: schnellui::template::TemplateRenderer>(self, renderer: &mut R) -> R::Node {
        let mut kids = vec![self.page.render(renderer)];
        if let Some(spot) = self.spot {
            kids.push(spot.render(renderer));
        }
        renderer.container(
            schnellui::template::ContainerProps::new(schnellui::template::ContainerKind::Column),
            kids,
        )
    }
}

// ---- explainer dialogs, exempt elements and theme tokens ----

fn explainer_fixture(target: ComponentRef) -> impl Template {
    column()
        .child(Pad::all(200.0).child(Button::new("Target").with_ref(target)))
        .child(
            dialog()
                .label("Tip")
                .explains(target)
                .explain_dim(true)
                .explain_ring(true)
                .on_click(|| {})
                .child(Text::new("Body text.")),
        )
}

#[test]
fn an_explainer_dialog_is_a_spotlight_with_a_dialog_callout() {
    let target = ComponentRef::new();
    let id = target.id();
    let page = HtmlRenderer::new(640, 480).render_page(explainer_fixture(target));
    let body = page.body();
    assert_eq!(count(body, r#"data-sui-component="Spotlight""#), 1);
    assert!(!body.contains("<dialog"), "no second, static dialog");
    assert!(body.contains(r#"class="sui-spotlight-callout sui-spotlight-dialog""#));
    assert!(body.contains(&format!(r#"id="sui-spot-{id}-title">Tip</div>"#)));
    // A dismiss handler gives it a close button, bound like the dim.
    assert!(body.contains(r#"aria-label="Close Tip""#));
    assert_eq!(page.handlers.len(), 1);
    // The target is described by the dialog's whole body, children included.
    assert!(body.contains(&format!(r#"aria-describedby="sui-spot-{id}-msg""#)));
    assert!(body.contains(&format!(
        r#"<div class="sui-spotlight-body" id="sui-spot-{id}-msg">"#
    )));
    assert!(body.contains("Body text."));
    // Not modal by default: no pointer capture in the hole.
    assert!(!body.contains("sui-spotlight-modal"));

    let modal = HtmlRenderer::new(640, 480).render_page(
        column().child(Button::new("T").with_ref(target)).child(
            dialog()
                .label("Tip")
                .explains(target)
                .explain_modal(true)
                .child(Text::new("x")),
        ),
    );
    assert!(modal.body().contains("sui-spotlight-modal"));
    // Modal with no dim still has panes and a clear hole that take input.
    assert!(modal.body().contains("sui-spotlight-undimmed"));
    assert!(modal.body().contains("sui-spotlight-pane-top"));
}

#[test]
fn an_exempt_template_carries_a_marker_and_no_extra_node() {
    let plain = HtmlRenderer::new(320, 200)
        .render_page(column().child(Button::new("Keep")))
        .body()
        .to_owned();
    let marked = HtmlRenderer::new(320, 200)
        .render_page(column().child(Button::new("Keep").above_spotlight()))
        .body()
        .to_owned();
    assert!(marked.contains(r#"data-sui-above-spotlight"#));
    assert_eq!(
        marked.replace(" data-sui-above-spotlight", ""),
        plain,
        "only the attribute differs"
    );
    let css = HtmlRenderer::new(320, 200)
        .render(column().child(Button::new("Keep").above_spotlight()))
        .into_string();
    assert!(css.contains("[data-sui-above-spotlight] { z-index: 1001; }"));
}

#[test]
fn theme_tokens_become_custom_properties_a_page_can_override() {
    let defaults = HtmlRenderer::new(320, 200)
        .render(column().child(Button::new("T")))
        .into_string();
    for token in [
        "--sui-spot-scrim: var(--sui-scrim);",
        "--sui-spot-ring: var(--sui-accent);",
        "--sui-spot-ring-width: 2px;",
        "--sui-spot-hole-pad: 6px;",
        "--sui-spot-surface: var(--sui-surface);",
        "--sui-spot-callout-pad: 14px;",
        "--sui-spot-arrow: 7px;",
    ] {
        assert!(defaults.contains(token), "{token}");
    }
    assert!(
        !defaults.contains("--sui-spot-hole-radius:"),
        "derived from --sui-radius"
    );
    let themed = Theme {
        spotlight: SpotlightStyle {
            scrim: Some(Color::rgb(200, 0, 0)),
            ring: Some(Color::rgb(0, 200, 0)),
            ring_width: Some(4.0),
            hole_radius: Some(11.0),
            callout_shadow: Some(false),
            ..SpotlightStyle::AUTO
        },
        ..Theme::default()
    };
    let html = HtmlRenderer::new(320, 200)
        .with_theme(themed)
        .render(column().child(Button::new("T")))
        .into_string();
    assert!(
        html.contains("--sui-spot-scrim: rgb(200, 0, 0);")
            || html.contains("--sui-spot-scrim: #c80000;")
            || html.contains("--sui-spot-scrim: rgba(200,0,0,1);"),
        "{}",
        html.lines()
            .find(|l| l.contains("--sui-spot-scrim"))
            .unwrap_or("")
    );
    assert!(html.contains("--sui-spot-ring-width: 4px;"));
    assert!(html.contains("--sui-spot-hole-radius: 11px;"));
    assert!(html.contains("--sui-spot-shadow: none;"));
    // An instance override sits on the layer, over the page's.
    let target = ComponentRef::new();
    let page = HtmlRenderer::new(320, 200).render_page(
        column().child(Button::new("T").with_ref(target)).child(
            spotlight(target)
                .scrim(Color::rgb(1, 2, 3))
                .ring_color(Color::rgb(4, 5, 6)),
        ),
    );
    assert!(page.body().contains("--sui-spot-scrim:"));
    assert!(page.body().contains("--sui-spot-ring:"));
    assert!(!page.body().contains("--sui-spot-surface:"));
}

#[test]
fn chromium_places_an_explainer_like_a_spotlight_callout() {
    let target = ComponentRef::new();
    let html = HtmlRenderer::new(640, 480)
        .render(explainer_fixture(target))
        .into_string();
    let Some(m) = run_browser(&html, MEASURE) else {
        return;
    };
    check_layout(&m, true);
    let css_only = html.replace(SPOTLIGHT_SCRIPT, "");
    let Some(m) = run_browser(&css_only, MEASURE) else {
        return;
    };
    check_layout(&m, false);
}

#[test]
fn chromium_exempt_elements_stay_clickable_and_undimmed_over_the_dim() {
    let target = ComponentRef::new();
    let html = HtmlRenderer::new(640, 480)
        .render(
            column()
                .child(Pad::all(100.0).child(Button::new("Target").with_ref(target)))
                .child(Button::new("Plain"))
                .child(Button::new("Exempt").above_spotlight())
                .child(spotlight(target).title("Here")),
        )
        .into_string();
    let script = r#"(() => {
      const of = text => [...document.querySelectorAll('button')].find(b => b.textContent === text);
      const centre = e => { const r = e.getBoundingClientRect(); return [r.left + r.width / 2, r.top + r.height / 2]; };
      const top = e => { const [x, y] = centre(e); const hit = document.elementFromPoint(x, y); return hit ? hit.className + '|' + hit.textContent.slice(0, 8) : null; };
      return { exempt: top(of('Exempt')), plain: top(of('Plain')), target: top(of('Target')) };
    })()"#;
    for html in [html.clone(), html.replace(SPOTLIGHT_SCRIPT, "")] {
        let Some(m) = run_browser(&html, script) else {
            return;
        };
        assert!(m["exempt"].as_str().unwrap().contains("Exempt"), "{m}");
        assert!(
            m["plain"].as_str().unwrap().contains("sui-spotlight-pane"),
            "{m}"
        );
        assert!(m["target"].as_str().unwrap().contains("Target"), "{m}");
    }
}

#[test]
fn chromium_theme_tokens_reach_the_painted_dim_and_ring() {
    let target = ComponentRef::new();
    let themed = Theme {
        spotlight: SpotlightStyle {
            scrim: Some(Color::rgb(200, 0, 0)),
            ring: Some(Color::rgb(0, 200, 0)),
            ring_width: Some(4.0),
            ..SpotlightStyle::AUTO
        },
        ..Theme::default()
    };
    let page = || {
        column()
            .child(Pad::all(100.0).child(Button::new("Target").with_ref(target)))
            .child(spotlight(target).title("Here"))
    };
    let html = HtmlRenderer::new(640, 480)
        .with_theme(themed)
        .render(page())
        .into_string();
    let script = r#"(() => {
      const hole = getComputedStyle(document.querySelector('.sui-spotlight-hole'));
      const ring = getComputedStyle(document.querySelector('.sui-spotlight-ring'));
      return { shadow: hole.boxShadow, ring: ring.borderTopColor, width: ring.borderTopWidth };
    })()"#;
    let Some(m) = run_browser(&html, script) else {
        return;
    };
    assert!(
        m["shadow"].as_str().unwrap().contains("rgb(200, 0, 0)"),
        "{m}"
    );
    assert_eq!(m["ring"], "rgb(0, 200, 0)", "{m}");
    assert_eq!(m["width"], "4px", "{m}");
    // The page's own CSS wins by setting the token.
    let overridden = html.replace(
        "</head>",
        "<style>:root { --sui-spot-scrim: rgb(0, 0, 250); }</style></head>",
    );
    let Some(m) = run_browser(&overridden, script) else {
        return;
    };
    assert!(
        m["shadow"].as_str().unwrap().contains("rgb(0, 0, 250)"),
        "{m}"
    );
}
