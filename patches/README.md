# Patched dependencies

`gpui` 0.2.2 (the newest release on crates.io) depends on two crates whose last releases
trigger cargo's "will be rejected by a future version of Rust" (future-incompat) warning.
Neither has a fixed release, so `[patch.crates-io]` in the root `Cargo.toml` swaps them
for these copies of the published sources with the minimum fix applied.

| Crate | Pulled in by | Lint | Fix |
|---|---|---|---|
| `block` 0.1.6 | `cocoa`, `cocoa-foundation`, `metal`, `core-video`, `core-graphics2`, `gpui` | `uninhabited_static` ([rust#74840](https://github.com/rust-lang/rust/issues/74840)): `extern static _NSConcreteStackBlock: Class` where `Class` was an empty `enum` | `Class` is now an opaque `#[repr(C)]` zero-sized struct; `extern` blocks spell out `"C"` (same ABI, silences the `missing_abi` lint, since path dependencies are not lint-capped) |
| `proc-macro-error2` 2.0.1 | `stacksafe-macro` → `stacksafe` → `gpui` | E0365 ([rust#127909](https://github.com/rust-lang/rust/issues/127909)): `pub use proc_macro` re-exports a private `extern crate` | `pub extern crate proc_macro;` |

Upstream tests and dev-dependencies were removed; nothing else changed.

Remove a patch (and its folder) once `gpui` stops depending on the crate or a fixed
release appears: `cargo report future-incompatibilities` after a clean build should then
stay empty.
