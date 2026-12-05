# Ripple

A fast, honest desktop oscilloscope for the **Hantek 6022BE** on Linux, written in
Rust with a Slint UI and a custom wgpu waveform renderer.

**Status:** M0, workspace skeleton and CI. Nothing talks to hardware yet.

- Build plan and milestones: [docs/PLAN.md](docs/PLAN.md)
- Architecture: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- Decisions log: [docs/DECISIONS.md](docs/DECISIONS.md)

## Building

```sh
cargo build --workspace
cargo test --workspace
scripts/check-deps.sh   # crate-boundary check, also run in CI
```
