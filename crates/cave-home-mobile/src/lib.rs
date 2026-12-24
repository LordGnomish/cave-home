// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//
//! cave-home-mobile — Rust shim crate for the Flutter companion app.
//!
//! There is no app yet. A mock-up on invented data, written with Flutter, is
//! in the folder below; ADR-006, about what the app is to be made with, is a
//! draft:
//!
//!   `crates/cave-home-mobile/flutter_app/`
//!
//! See that directory's `README.md` for what its screens do.
//!
//! This Rust shim exists so:
//!   * the workspace `Cargo.toml` can list `cave-home-mobile` like
//!     every other cave-home crate, and
//!   * Phase 2b can publish FFI helpers here (via
//!     `flutter-rust-bridge`) without re-plumbing the workspace.

/// Path (relative to repo root) to the mock-up of the app.
pub const FLUTTER_APP_DIR: &str = "crates/cave-home-mobile/flutter_app";

/// Phase 2b will replace this with a real FFI surface bridged into the
/// Flutter app. For now it's an explicit marker so consumers can ask
/// "does this build of cave-home expose a mobile bridge?".
#[must_use]
pub const fn flutter_bridge_present() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flutter_app_dir_points_at_flutter_project() {
        assert!(FLUTTER_APP_DIR.contains("flutter_app"));
    }

    #[test]
    fn bridge_not_present_yet() {
        assert!(!flutter_bridge_present());
    }
}
