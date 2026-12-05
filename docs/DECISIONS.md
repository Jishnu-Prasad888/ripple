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

## D5: Licence GPL-3.0-or-later (owner decision)

The owner chose GPL-3.0. It is also compatible with the firmware: its source
headers are LGPL-2.1+ / GPL-2.0+ and its repository is GPL-3.0, so embedding
the `.hex` in a GPL-3.0 binary raises no conflict. The full text is in `LICENSE`.
