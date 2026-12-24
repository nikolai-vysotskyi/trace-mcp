// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Shared library for the `trace` CLI and the native `trace-mcp-launcher`.
//!
//! The CLI entry point lives in `app.rs`; modules here are reused by the
//! native launcher binary (`launcher_route`, `launcher`, `clients`).

pub mod app;
pub mod clients;
pub mod commands;
pub mod fsutil;
pub mod launcher;
pub mod launcher_route;
pub mod serve_session;

/// Run the `trace` CLI and exit on a non-zero status.
pub fn run() {
    if let Some(result) = serve_session::try_run_stdio() {
        match result {
            Ok(code) => {
                if code != 0 {
                    std::process::exit(code);
                }
            }
            Err(err) => {
                eprintln!("error: {err}");
                std::process::exit(1);
            }
        }
        return;
    }
    app::run_main();
}
