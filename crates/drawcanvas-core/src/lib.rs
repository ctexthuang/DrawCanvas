//! DrawCanvas Rust core — native boundary and stage-3 application surface.
//!
//! Scope of this crate today covers stage-2 host boundaries plus the first
//! stage-3 batches: the single `api` surface, restricted JSON, validated D12
//! snapshots/JCS, the D10 model catalog consumer, document parsing/round-trip,
//! graph rules, save state, managed media import/read and the document session
//! methods on `CoreApp`.
//!
//! Not implemented here (and not claimed as working):
//! - Real network task execution (mock image tasks, advance/cancel/repair/close
//!   are implemented by T2; provider/HTTP/task recovery remain later batches).
//! - OS keychain / credential encryption — needs a dependency and platform
//!   review; this batch wires `run_mode=real` to a fail-closed
//!   `ENCRYPTION_UNAVAILABLE` store and `run_mode=mock` to a RAM-only synthetic
//!   store, never to plaintext on disk.
//! - HTTP client, TLS, DNS resolution, and socket-address re-validation.
//! - Media playback/decoding — see `docs/migration/platform-spikes.md`.
//!
//! Contract references: `docs/migration/core-contracts.md` §3, §6, §8, §9, §10.

#![forbid(unsafe_code)]

pub mod api;
pub mod atomic;
pub mod error;
pub mod layout;
pub mod media;
pub mod net;
pub mod secret;

mod document;
mod graph;
mod graph_history;
mod input;
mod json;
mod managed;
mod model_catalog;
mod model_config;
mod recent_access;
mod runtime;
mod synthetic_store;
mod task_engine;
mod task_prepare;
mod task_resources;
mod task_store;
#[cfg(test)]
mod task_transport;

/// Prototype application identity, frozen by core-contracts §3.2 (plan D13).
pub const APP_IDENTITY: &str = "com.ctexthuang.drawcanvas.native-preview";
/// Prototype display name, frozen by core-contracts §3.2 (plan D13).
pub const APP_DISPLAY_NAME: &str = "DrawCanvas Native Preview";
/// Explicit stage-2 data root override.
pub const NATIVE_DATA_DIR_ENV: &str = "DRAW_CANVAS_NATIVE_DATA_DIR";
/// Platform directory that may contain the legacy Electron locator. It is only
/// ever read when the caller passes an explicit path; this crate never writes it.
pub const LEGACY_LOCATOR_FILE_NAME: &str = "draw-canvas-data-location.json";
