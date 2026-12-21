# SchnellUI + Servo example

This example embeds a Servo 0.4 webview in SchnellUI. Servo renders the page to
an offscreen RGBA frame; SchnellUI displays that frame as an image, supplies the
native toolbar, and forwards focused pointer, keyboard, wheel, focus, and IME
events back to Servo.

The Servo crates are a separate workspace rooted at `crates/schnellui-servo`
(Servo 0.8 and 0.9 pin ICU 2.1, older than parley 0.13 needs), so the commands below
name its manifest. Run them from the repository root.

Run the deterministic built-in page interactively:

```bash
cargo run --manifest-path crates/schnellui-servo/Cargo.toml -p servo_demo --release -- --windowed
```

Capture it headlessly, or open another URL:

```bash
cargo run --manifest-path crates/schnellui-servo/Cargo.toml -p servo_demo --release -- --out servo.png
cargo run --manifest-path crates/schnellui-servo/Cargo.toml -p servo_demo --release -- --url https://servo.org --windowed
```

Keep the app live offscreen for agent control through `schnellui-debug`:

```bash
cargo run --manifest-path crates/schnellui-servo/Cargo.toml -p servo_demo --release --features schnellui/debug-instrumentation -- --headless-windowed
```

This runs the live browser update hook without creating a desktop window. See
the [offscreen session workflow](../README.md#live-apps-without-a-desktop-window)
for launching with a private endpoint, taking screenshots, and shutting down.

In the window, click the address field, type a URL or a bare host such as
`servo.org` and press Enter to load it. Bare hosts get `https://`, except
`localhost` and `127.0.0.1`, which get `http://`. Escape restores the current
page's URL.

Session persistence is opt-in:

```bash
cargo run --manifest-path crates/schnellui-servo/Cargo.toml -p servo_demo --release -- --windowed --state target/servo-session.json
```

The persisted state includes the active tab, navigation history, zoom, scroll
position, and cookies. Close the native window with Escape or its window button.
