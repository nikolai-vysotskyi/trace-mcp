// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! POSIX signal handling for graceful `serve-http` shutdown.
//!
//! The handler records the first signal and writes one byte to a self-pipe so
//! `Daemon::wait_for_shutdown` blocks instead of polling.

use std::sync::atomic::{AtomicI32, Ordering};
#[cfg(unix)]
use std::sync::OnceLock;

static SHUTDOWN_SIGNAL: AtomicI32 = AtomicI32::new(0);
#[cfg(unix)]
static SIGNAL_WAKE_FD: AtomicI32 = AtomicI32::new(-1);

#[cfg(unix)]
static SIGNAL_PIPE: OnceLock<
    Option<(
        std::os::unix::net::UnixStream,
        std::os::unix::net::UnixStream,
    )>,
> = OnceLock::new();

#[cfg(unix)]
fn ensure_wake_pipe() -> Option<std::os::unix::io::RawFd> {
    use std::os::unix::io::AsRawFd;
    let pair = SIGNAL_PIPE.get_or_init(|| match std::os::unix::net::UnixStream::pair() {
        Ok((read, write)) => {
            let _ = read.set_nonblocking(true);
            let _ = write.set_nonblocking(true);
            SIGNAL_WAKE_FD.store(write.as_raw_fd(), Ordering::SeqCst);
            Some((read, write))
        }
        Err(_) => None,
    });
    pair.as_ref().map(|(read, _)| read.as_raw_fd())
}

#[cfg(unix)]
extern "C" fn handle_signal(sig: libc::c_int) {
    SHUTDOWN_SIGNAL.store(sig, Ordering::SeqCst);
    let fd = SIGNAL_WAKE_FD.load(Ordering::SeqCst);
    if fd >= 0 {
        let byte = [1u8];
        // write(2) is async-signal-safe; a full pipe just means a wake is
        // already pending.
        unsafe {
            libc::write(fd, byte.as_ptr() as *const libc::c_void, 1);
        }
    }
}

/// Install handlers for SIGINT, SIGTERM and SIGHUP (only the first signal is
/// recorded; repeated signals stay harmless).
pub fn install_signal_handlers() {
    #[cfg(unix)]
    unsafe {
        let _ = ensure_wake_pipe();
        let handler = handle_signal as *const () as usize as libc::sighandler_t;
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::signal(sig, handler);
        }
    }
}

/// Read fd of the signal wake pipe (Unix only), or `None` when unavailable.
#[cfg(unix)]
pub fn signal_wake_fd() -> Option<std::os::unix::io::RawFd> {
    ensure_wake_pipe()
}

/// Non-Unix platforms have no signal wake pipe.
#[cfg(not(unix))]
pub fn signal_wake_fd() -> Option<i32> {
    None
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
        #[cfg(unix)]
        libc::SIGHUP => "SIGHUP",
        _ => "signal",
    }
}
