# Live debug instrumentation

Live SchnellUI apps built in debug mode start a local HTTP service. On Unix it
uses a private Unix-domain socket; on other platforms it asks the OS for a free
ephemeral loopback port. The service exposes the live semantic tree, screenshots,
pointer state, keyboard input, and AccessKit actions. Commands execute on the UI
thread and settle a frame before replying, so a CLI agent can inspect immediately
after an interaction without a desktop automation tool or timing sleeps.

For agent sessions, start a native example with `--headless-windowed`. It runs a
persistent offscreen host with the same debug API and application update hooks,
without creating a window, accessing the system clipboard, or attaching native
accessibility. `status` includes `"mode": "headless_windowed"`; ordinary desktop
sessions report `"mode": "windowed"`. Screenshots capture the app's current
viewport through the offscreen renderer.

Set `SCHNELLUI_HEADLESS_WINDOWED=1` to route existing `App::run_windowed*` calls
through this host. The debug server is required, so disabled instrumentation or
a failed server startup returns an error. No display server is needed. See the
[complete launch and cleanup example](../../examples/README.md#live-apps-without-a-desktop-window).

At startup the application prints its URL:

```text
schnellui debug instrumentation listening on unix:///tmp/schnellui-debug-1234-….sock
```

Every process writes a unique `/tmp/schnellui-debug-<pid>-<nonce>.json` discovery
record. It carries the endpoint and a per-run bearer token, and is created with
owner-only permissions. With one application running, the first-party CLI selects
it automatically and presents the token on every request:

```sh
cargo run -p schnellui-debug -- status
cargo run -p schnellui-debug -- tree
cargo run -p schnellui-debug -- snapshot
cargo run -p schnellui-debug -- capture --duration 5s
cargo run -p schnellui-debug -- capture --role dialog --name Settings --duration 10s
cargo run -p schnellui-debug -- wait --role dialog --name Settings --timeout 5s
cargo run -p schnellui-debug -- wait --role document --name Editor --remounts 2
cargo run -p schnellui-debug -- wait --remounts 1 --remount-reason route_changed
cargo run -p schnellui-debug -- wait --remount-count 3 --remount-reason route_changed
cargo run -p schnellui-debug -- --jq '.remounts.total' status
cargo run -p schnellui-debug -- tree --jq '.. | objects | select(.role == "button")'
cargo run -p schnellui-debug -- click \
  --selector '.. | objects | select(.role == "button" and .name == "increment")'
cargo run -p schnellui-debug -- script <<'EOF'
wait --role button --name increment
click --role button --name increment
wait --selector '.tree | .. | objects | select(.role == "status" and .value == "1")'
EOF
cargo run -p schnellui-debug -- click --role button --name increment
cargo run -p schnellui-debug -- action set_value --role text_input --value 'hello'
cargo run -p schnellui-debug -- move 120 80
cargo run -p schnellui-debug -- click-at 120 80
cargo run -p schnellui-debug -- press 120 80 --button left
cargo run -p schnellui-debug -- release
cargo run -p schnellui-debug -- drag 10 80 300 80 --steps 12
cargo run -p schnellui-debug -- leave
cargo run -p schnellui-debug -- wheel 120 80 0 -3          # 3 notches down at 120,80 (negative dy scrolls content up)
cargo run -p schnellui-debug -- wheel 120 80 0 -48 --pixels # logical px, as a trackpad reports them
cargo run -p schnellui-debug -- tap 120 80                  # a finger: also long-press X Y, swipe X1 Y1 X2 Y2
cargo run -p schnellui-debug -- touch start 120 80 --id 1  # one finger event: start, move, end or cancel
cargo run -p schnellui-debug -- resize 800 600              # headless-windowed only: logical size
cargo run -p schnellui-debug -- ime preedit 'にほん' --cursor 0,9
cargo run -p schnellui-debug -- ime commit '日本'
cargo run -p schnellui-debug -- ime cancel                  # empty preedit, then the IME turns off
cargo run -p schnellui-debug -- key tab
cargo run -p schnellui-debug -- type 'typed into the focused input'
cargo run -p schnellui-debug -- key text --text x --ctrl   # Ctrl+X: cuts, as a keyboard would
cargo run -p schnellui-debug -- global-shortcuts            # registered, bound by the system, last error
cargo run -p schnellui-debug -- global-shortcut toggle      # press and release the global shortcut `toggle`
cargo run -p schnellui-debug -- global-menu                 # the global menu tree and whether the system shows one
cargo run -p schnellui-debug -- global-menu-item file.open  # choose the menu action `file.open`
cargo run -p schnellui-debug -- drop-files a.txt b.txt --at 40 60  # hover, then drop files at a logical point
cargo run -p schnellui-debug -- screenshot /tmp/live.png
cargo run -p schnellui-debug -- record /tmp/live.webm --duration 5s --fps 30
cargo run -p schnellui-debug -- quit
```

Several applications can run side by side without endpoint collisions. List them,
then select one by process id or exact window title:

```sh
cargo run -p schnellui-debug -- list
cargo run -p schnellui-debug -- --pid 1234 tree
cargo run -p schnellui-debug -- --title counter click --role button --name increment
```

When more than one application matches, the CLI refuses to guess. `--info` and
`--socket` provide unambiguous alternatives. Standard HTTP tooling can use the
same Unix socket, presenting the discovery record's token:

```sh
curl --unix-socket /tmp/schnellui-debug-1234-….sock \
  -H "X-Schnellui-Debug-Token: $TOKEN" http://localhost/v1/tree
curl --unix-socket /tmp/schnellui-debug-1234-….sock \
  -H "X-Schnellui-Debug-Token: $TOKEN" \
  -X POST http://localhost/v1/action \
  -H 'content-type: application/json' \
  -d '{"action":"click","target":{"role":"button","name":"increment"}}'
```

Every request must carry the token in `X-Schnellui-Debug-Token`; without it the
server answers `401`. Pass it explicitly with `--token` (or
`SCHNELLUI_DEBUG_TOKEN`) when connecting by `--url` or `--socket` instead of
through the discovery record. TCP requests must also present a `Host` matching
the bound address and no foreign `Origin`, so neither DNS rebinding nor a web
page can reach the endpoint.

The endpoints are `GET /v1/status`, `GET /v1/tree`, `GET /v1/snapshot`,
`GET /v1/screenshot`, `GET /v1/frame`, and
`POST /v1/action`, `/v1/pointer/move`, `/v1/pointer/click`, `/v1/pointer/press`,
`/v1/pointer/release`, `/v1/pointer/drag`, `/v1/pointer/leave`, `/v1/pointer/wheel`,
`/v1/touch`, `/v1/resize`, `/v1/ime`, `/v1/key`, `/v1/quit`.
`wheel`, `resize` and `ime` run the window's own `CursorMoved` plus `MouseWheel`,
`Resized` and `Ime` handlers. `touch` runs the `Touch` handler with
`{"phase": "start" | "move" | "end" | "cancel", "id": 0, "x": ..., "y": ...}`; the
app's own clock times long presses and flings between the requests. A wheel moves the pointer to its X Y first, so hover
updates; `{"unit": "pixels"}` deltas are logical px and reach the handler as physical
px at the window's scale. `resize` takes a logical size (1 to 16384 physical px) and
keeps dialogs, focus and hover, but a context menu closes, as it does on a real
resize; a native window answers 422, because the window system resizes it. `ime`
bodies are `{"action": "preedit", "text": ..., "cursor": [a, b]}`, `{"action": "commit",
"text": ...}` and `{"action": "cancel"}`. A preedit reaches a focused raw surface as is. A focused text field (`TextInput`,
`PasswordInput`, `TextArea`, so the rich_text editor too) draws it inline at the caret,
over the selection if there is one, underlined, with the cursor range as the caret or
as a thicker segment of the underline. The field's value, its accessible value,
`on_input` and its undo history do not change until the commit. Each commit is
one undo step. The cursor offsets are UTF-8 bytes in the preedit text. An empty
preedit, `cancel`, `Disabled`, blur, Escape, an editing key or a click ends the
display. Remounting a matching field with the same value preserves composition.
While composing, the window reports the preedit cursor box as the IME area. `key ime_commit
--text X` still commits without going through the window handler.
With an interaction trace on (`SCHNELLUI_INTERACTION_TRACE`, see
`INTERACTION_DEBUGGING.md`), `/v1/key` (`key` and `type`) and `/v1/action` are
recorded as `key_input` and `a11y_action` records in order with the pointer
records, exactly as real keyboard and accessibility input is. Typed text is
recorded by length only unless `SCHNELLUI_INTERACTION_TRACE_TEXT=1`.
`GET /v1/global-shortcuts` lists the app's global shortcuts, the bindings the
system reported and any error. `POST /v1/global-shortcut/trigger` with
`{"id": "...", "phase": "press"|"release"|"tap"}` fires one as the system would
(`tap`, the default, is a press then a release); it answers 404 for an unknown id.
`GET /v1/global-menu` lists the app's global menu tree (menus, actions with id,
label, enabled, checked and key equivalent, separators, submenus, standard items)
and `supported`, whether the system has a global menu at all. `POST
/v1/global-menu/trigger` with `{"id": "..."}` chooses an action as the system
menu would. It answers 404 for an unknown id and 409 for a disabled item or one
with no handler. Where `supported` is false the menu is only a model, and this
route is how a test reaches it.
A `text` key with `ctrl` is a chord, not typing: Ctrl+C, X, V, A, Z and Y
copy, cut, paste, select all, undo and redo through the same code as a
keyboard, and application shortcuts see it first.
Tree nodes include their logical-pixel `rect`. Semantic targets accept either
`{"id": <tree id>}` or a stable role/name query.
Supported actions are `click`, `focus`, `blur`, `increment`, `decrement`,
`scroll_up`, `scroll_down`, `show_context_menu`, and `set_value`.

## Recording video

Run `schnellui-debug record demo.webm --duration 5s` while the app is running.
The `.webm` extension selects the open WebM container and VP9 video codec.
Install FFmpeg from your system package manager and make sure `ffmpeg` is on
your PATH. Check that `ffmpeg -hide_banner -encoders` lists `libvpx-vp9`.
Only the CLI needs FFmpeg.

The CLI writes a silent video to a new local file and prints the path on
success. Use `--window KEY` to select a secondary window.

The CLI announces the first frame on stderr. You can then interact with the app
or run commands from another terminal against the same session. For example,
if the headless counter has PID 1234, start a recording in one terminal.

```sh
schnellui-debug --pid 1234 record counter.webm --duration 10s
```

Click the increment button from another terminal while the recording runs.

```sh
schnellui-debug --pid 1234 click --role button --name increment
```

The duration accepts seconds or an `ms`, `s`, or `m` suffix. The output rate
defaults to 30 fps. Use `--fps` to choose 1–60. If the app or encoder falls
behind, the CLI repeats frames to keep playback at real-time speed. The video
length rounds up to a whole frame. A `record` line in a script waits for the
recording to finish before the next command runs.

Each authenticated `GET /v1/frame` returns the app viewport as uncompressed
RGBA8 in a PAM image. This works in native and headless windowed sessions and
excludes desktop content and the OS cursor. The first frame sets the video
size in physical pixels, padded to even dimensions. Resized views fit inside
that frame with their aspect ratio preserved.

## Capturing tree changes

`capture --duration DURATION` records the initial accessibility tree and every
distinct tree value observed during that time. It polls every 50ms by default and
takes a final observation at the end of the duration. Use `--poll-interval` to
change the sampling frequency:

```sh
cargo run -p schnellui-debug -- capture --duration 2s --poll-interval 10ms
```

With no target options, `capture` observes the whole tree. `--id`, `--role` and
`--name` select exactly one subtree root; the options can be combined. A jq
`--selector` can select the root instead and must emit exactly one node object or
numeric node id:

```sh
cargo run -p schnellui-debug -- capture \
  --selector '.. | objects | select(.role == "list")' --duration 5s
```

The selected subtree is pinned by its initial node id, so it remains selected when
its properties change. If that node disappears, the next change has `"tree":
null`; if the same id reappears during the capture, it is recorded again.

The result uses the `schnellui-debug-capture-v1` schema. `initial` contains the
whole tree object or selected subtree. `changes` contains only distinct subsequent
values, each with an `elapsed_ms` timestamp and `tree` value. `duration_ms`,
`poll_interval_ms`, and `target` describe how the capture was made. The global
`--jq` option is applied once to the completed capture.

## Waiting for live state

`wait` polls atomic status/tree snapshots until all requested conditions hold. A
semantic target can be selected by id, role, accessible name, value, and repeated
`--state` flags. `--count N` waits for at least N matches; `--absent` waits for no
matches. `--remounts N` is relative to the snapshot taken when the command starts;
`--remount-count N` waits for an absolute session count, which is useful after a
script command synchronously triggered and settled a remount. Either can be
restricted to a stable host remount reason with `--remount-reason`.
Selectors and remount conditions compose, so the second example above waits for two
remounts and for the resulting component tree to contain the named document.

The default timeout is 10 seconds and the default polling interval is 50ms. Both
accept `ms`, `s`, or `m` suffixes. On success the CLI prints the matching snapshot;
on timeout it exits unsuccessfully with the last observed match/remount counts.

## jq selectors

The CLI embeds a jq-compatible evaluator. The global `--jq FILTER` option filters
the JSON result of `list`, `status`, `tree`, `snapshot`, `capture`, `wait`, and every
interaction command.
It can emit zero, one, or several JSON values just like jq. Both `screenshot`
and `record` reject `--jq` because they write binary files.

`click` and `action` also accept `--selector FILTER`. The filter receives the live
semantic tree and must emit exactly one node object (with an `id`) or one numeric
node id. `wait --selector FILTER` receives each atomic `{status, tree}` snapshot
and succeeds when the filter emits any value other than `false` or `null`. This can
be combined with the semantic shorthands and remount conditions; all supplied
conditions must hold in the same snapshot.

## Command scripts

`script [FILE]` runs one ordinary debug command per line against the same selected
application. If `FILE` is omitted or is `-`, commands are read from standard input.
Blank lines and lines whose first non-whitespace character is `#` are ignored, and
arguments use shell-style quoting. `wait`, jq selectors, interactions, screenshots,
and `quit` can be mixed in one script. Nested `script` commands and `list` are
rejected. Execution stops at the first error and reports the source line number.

For example:

```text
# settings-flow.sui
wait --role button --name Settings --timeout 5s
click --role button --name Settings
wait --selector '.tree | .. | objects | select(.role == "dialog")'
action set_value --role text_input --name Username --value 'Ada Lovelace'
tree --jq '.. | objects | select(.state | index("focused"))'
```

Run it with `schnellui-debug --title MyApp script settings-flow.sui`. A global
`--jq` on the outer command filters every JSON result; a `--jq` on an individual
script line overrides it for that command.

## Configuration and safety

Unix socket files are unique per process and mode `0600`. Windows and explicit
Unix TCP mode bind `127.0.0.1:0`, which always asks the OS for a free, unprivileged
ephemeral port. There is no fixed-port fallback.

- `SCHNELLUI_DEBUG_SERVER=off` disables startup.
- `SCHNELLUI_HEADLESS_WINDOWED=1` runs the live host offscreen. It requires enabled
  debug instrumentation and preserves timers, controller wakes, and remounts.
- `SCHNELLUI_DEBUG_SOCKET=/path/app.sock` selects a Unix socket path.
- `SCHNELLUI_DEBUG_TRANSPORT=tcp` requests ephemeral loopback TCP on Unix.
- `SCHNELLUI_DEBUG_INFO=/path/app.json` selects the discovery-file path.
- `SCHNELLUI_DEBUG_URL=http://127.0.0.1:<ephemeral-port>` selects TCP in the CLI.

SchnellUI's default `debug` Cargo feature includes the live server and interaction
tracing only when debug assertions are enabled. Standard release builds omit
them. To opt in explicitly in release, enable `schnellui/debug-instrumentation`.
To omit them in development, disable default features and select a text engine
such as `parley-0-13`. Even though requests require the per-run
bearer token in `X-Schnellui-Debug-Token` (and TCP requests also validate `Host`
and reject foreign `Origin` headers), never expose or forward the socket or port
outside the local machine: the server is designed strictly for local development
and automated testing workflows.
