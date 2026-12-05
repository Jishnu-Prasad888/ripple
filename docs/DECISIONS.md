# Decisions

One entry per non-obvious choice: what was decided and why. Newest at the
bottom. New dependencies also get an entry here (PLAN.md §11 rule 7).

## D1: Rust edition 2024, stable toolchain, MSRV 1.85 (M0)

Edition 2024 is the current edition and stable since Rust 1.85, so that is the
declared `rust-version`. `rust-toolchain.toml` tracks `stable` rather than a
pinned version: CI and the developer machine both use the latest stable, and
the lockfile pins the dependencies. If a toolchain upgrade ever breaks the
build, pin the channel to a specific version here.

## D2: Inter-crate edges added on first use (M0)

The target dependency graph is in ARCHITECTURE.md. Current Cargo warns about
unused dependencies, and CI treats warnings as errors, so placeholder crates
don't declare edges they don't yet use. The boundary rule (pure crates never
reach USB, Slint or wgpu) is checked by `scripts/check-deps.sh` against the
resolved tree, so it holds as edges appear.

## D3: Lints (M0)

`clippy::unwrap_used` and `clippy::expect_used` are on for the whole workspace
and become errors under `clippy -D warnings`. Tests and start-up code that
legitimately need them opt out locally with `#[allow(...)]` and a comment,
which keeps the "no `unwrap()` in the acquisition path" rule mechanical rather
than a matter of review.

## D4: CI on GitHub Actions, ubuntu-24.04 (M0)

Steps: `fmt --check`, `clippy --all-targets -D warnings`, `test`, the crate
boundary check, release build, all with `--locked` so the committed
`Cargo.lock` is what gets tested. `Swatinem/rust-cache` keeps runs fast. M1
will add `libusb-1.0-0-dev` to the runner (or use rusb's `vendored` feature,
decided then).

## Open questions for the owner

- **Project licence.** Not set yet. The 6022BE firmware is GPL and will be
  embedded with `include_bytes!` and uploaded to the device at runtime. Whether
  that counts as mere aggregation or makes the binary GPL is your call; the
  simplest safe choice is GPL-3.0 for Ripple itself. Until decided, crates have
  no `license` field.
- **`ripple-sim` → `ripple-file`.** PLAN.md §5 lists `ripple-sim` as depending
  only on `ripple-core`, but §5 and §12 also have it replay `.ripple` files,
  which means parsing them. Proposal: allow `ripple-sim` → `ripple-file`
  (both are pure crates, so no USB/UI/GPU leaks). Alternative: move replay
  into `ripple-file` as a second `Device` implementation.
- **`app` → `hantek-usb` and `ripple-sim`.** The app has to construct a
  concrete `Device` (real scope, `--demo`, or an opened file), but §5's app
  dependency list leaves out both crates that provide one. Proposal: `app`
  depends on both and uses them only to build a `Box<dyn Device>`; everything
  past that point sees only the trait.
