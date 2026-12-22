// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! POSIX signal handling for graceful `serve-http` shutdown.

use std::sync::atomic::{AtomicI32, Ordering};

static SHUTDOWN_SIGNAL: AtomicI32 = AtomicI32::new(0);

#[cfg(unix)]
extern "C" fn handle_signal(sig: libc::c_int) {
    SHUTDOWN_SIGNAL.store(sig, Ordering::SeqCst);
}

/// Install handlers for SIGINT, SIGTERM and SIGHUP (only the first signal is
/// recorded; repeated signals stay harmless).
pub fn install_signal_handlers() {
    #[cfg(unix)]
    unsafe {
        let handler = handle_signal as *const () as usize as libc::sighandler_t;
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::signal(sig, handler);
        }
    }
}

/// Non-blocking read of the recorded shutdown signal name.
pub fn take_shutdown_signal() -> Option<&'static str> {
    let sig = SHUTDOWN_SIGNAL.load(Ordering::SeqCst);
    if sig == 0 {
        return None;
    }
    Some(signal_name(sig))
}

fn signal_name(sig: libc::c_int) -> &'static str {
    match sig {
        libc::SIGINT => "SIGINT",
        libc::SIGTERM => "SIGTERM",
        libc::SIGHUP => "SIGHUP",
        _ => "signal",
    }
}
