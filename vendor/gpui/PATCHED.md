# GPUI 0.2.2, local patch for mtga-overlay

Source: crates.io `gpui` 0.2.2 (zed-industries/zed, `crates/gpui`, commit in `.cargo_vcs_info.json`),
Apache-2.0, see `LICENSE-APACHE`. Removed: `examples/`, `docs/`, `tests/`, `Cargo.lock`,
`Cargo.toml.orig`, and the `[[example]]`/`[[test]]` targets in `Cargo.toml`.
Added: `rustfmt.toml`, `[lints.rust] warnings = "allow"` in `Cargo.toml`, this file.

Changes, each marked `PATCH(mtga-overlay)`:

- `src/platform/mac/display_link.rs`: `start`/`stop` are idempotent so GCD suspend/resume stay
  paired; the link remembers its display.
- `src/platform/mac/window.rs`: `start_display_link`/`stop_display_link` resume and pause one
  link, recreating it only for another display or after an error. `NSScreenNumber` keys
  are autoreleased.
- `src/platform/mac/display.rs`: `NSScreenNumber` key is autoreleased.

Reason: mtga-overlay `docs/decision-log.md`, decision 026.
