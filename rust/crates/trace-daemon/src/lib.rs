// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! HTTP daemon + project registry for the trace-mcp Rust rewrite (WP-I).
//!
//! Provides:
//! - [`Daemon`] / [`DaemonConfig`]: `trace serve-http` on `127.0.0.1:3741`
//!   with loopback trust boundary, project registry lookup, Streamable-HTTP
//!   `/mcp` sessions, SSE `/api/events`, `/health`, project/client REST APIs
//!   and graceful shutdown;
//! - [`registry`]: `<data_dir>/registry.json` (TS-compatible entry schema),
//!   root markers and dangerous-root guard;
//! - [`locks`]: per-project reindex PID locks, DB holder markers and
//!   `daemon.pid`;
//! - [`http`]: minimal HTTP/1.1 + chunked SSE transport;
//! - [`events`]: broadcast bus with 200 ms progress throttling;
//! - [`mcp`]: pure project-resolution chain + JSON-RPC error envelopes.
//!
//! The MVP contract and the explicit list of post-MVP endpoints live in
//! `docs/rust-daemon.md`.

pub mod api_core;
pub mod api_projects_extra;
pub mod boundary;
pub mod config;
pub mod events;
pub mod http;
pub mod idle;
pub mod locks;
pub mod mcp;
pub mod memory;
pub mod missing_root;
pub mod quarantine;
pub mod registry;
pub mod session_db;
pub mod subproject;
pub mod telemetry;
pub mod time;
pub mod watcher;
pub mod worktree_delta;
pub mod worktree_index;

mod analysis_coverage;
mod analysis_graph;
mod analysis_packages;
mod analysis_security;
mod api;
mod api_ai;
mod api_analysis;
mod api_memory;
mod daemon;
mod signals;

pub use daemon::{
    check_bind_host, default_daemon_port, is_loopback_host, project_status_event, ClientEntry,
    Daemon, DaemonConfig, DaemonError, ProjectRuntime, ProjectStatus, Session, DEFAULT_DAEMON_PORT,
    SHUTDOWN_GRACE,
};
pub use signals::install_signal_handlers;
pub use time::{iso8601_from_ms, iso8601_now, now_ms, parse_iso8601_ms, uuid_v4};
