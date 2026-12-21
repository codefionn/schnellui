# AGENTS.md

schnellui is a Rust GUI framework: `view!` macros build a retained scene driven by signals, laid out by taffy and drawn by wgpu, with an HTML renderer and AccessKit accessibility. [SOUL.md](SOUL.md) settles design disputes. Its first rule, zero heap allocations on a steady-state re-render, is a CI gate.

The framework lives in `crates/schnellui`. The macro is in `crates/schnellui-macro` and `crates/schnellui-view-parser`. Examples are listed in [examples/README.md](examples/README.md).

## Checks

- `scripts/ci.sh` is the gate. Run tests with `--test-threads=1` because the signal graph is process-global.
- The Servo crates (`crates/schnellui-servo`, `examples/servo`) are a separate workspace rooted at `crates/schnellui-servo`, with its own lockfile. Servo 0.8 and 0.9 pin ICU 2.1, and schnellui's default parley (0.13 or 0.14) needs ICU 2.3, so they cannot share one. That workspace uses schnellui's `parley-0-11` feature. Run its commands with `--manifest-path crates/schnellui-servo/Cargo.toml`.
- The text code has two paths: parley 0.13/0.14 (default feature `parley-0-13`) and parley 0.11 (`--no-default-features --features parley-0-11`). Check both after touching `crates/schnellui/src/text`.

## Dependency versions

A requirement is a floor: the lowest version the code builds and passes tests with, so downstream crates can resolve a wide range.

- When a newer major also compiles unchanged, accept both majors: `ashpd = ">=0.13.6, <0.15"`.
- After changing a dependency or starting to use a newer API, test the floors: run `cargo +nightly update -Z direct-minimal-versions`, then `cargo check --workspace --all-targets` and the tests. A floor that fails moves up to the first version that passes. `cargo update` restores the latest lockfile, which is the one to commit. The Servo workspace has its own `Cargo.lock`, so repeat this there.
- Platform crates (`windows-sys`, `objc2*`) compile only on their targets: check with `--target x86_64-pc-windows-gnu` and `--target aarch64-apple-darwin`.
