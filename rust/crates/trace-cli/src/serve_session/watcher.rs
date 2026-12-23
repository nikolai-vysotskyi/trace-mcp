// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Polling `/health` watcher mirroring TS `PollingDaemonWatcher`.
//!
//! A daemon that answers `/health` at all is alive (`ok` or `starting`).
//! State changes are debounced by `stability`: the new state must survive the
//! window and be confirmed by a fresh probe before the event is sent.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::client;

pub enum WatcherEvent {
    /// Stable daemon state change: `true` = daemon reachable, `false` = gone.
    StableChange(bool),
}

pub struct PollingDaemonWatcher {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl PollingDaemonWatcher {
    pub fn start(
        port: u16,
        initial: bool,
        poll_interval: Duration,
        stability: Duration,
        tx: Sender<WatcherEvent>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            let mut reported = initial;
            let mut pending: Option<bool> = None;
            let mut pending_since: Option<Instant> = None;
            let mut next_poll = Instant::now() + poll_interval;

            while !stop_flag.load(Ordering::SeqCst) {
                let now = Instant::now();
                if now >= next_poll {
                    let state = client::probe_readiness(port).is_some();
                    let observed_at = Instant::now();
                    next_poll = observed_at + poll_interval;
                    if state == reported {
                        pending = None;
                        pending_since = None;
                    } else if pending == Some(state) {
                        if let Some(since) = pending_since {
                            if observed_at.duration_since(since) >= stability {
                                // Confirm once before reporting a change.
                                if client::probe_readiness(port).is_some() == state {
                                    reported = state;
                                    pending = None;
                                    pending_since = None;
                                    if tx.send(WatcherEvent::StableChange(state)).is_err() {
                                        break;
                                    }
                                } else {
                                    pending = None;
                                    pending_since = None;
                                }
                            }
                        }
                    } else {
                        pending = Some(state);
                        pending_since = Some(observed_at);
                    }
                }

                // Sleep until the next poll or the stability deadline, in short
                // slices so `stop()` is responsive.
                let mut wake = next_poll;
                if let Some(since) = pending_since {
                    let stability_at = since + stability;
                    if stability_at < wake {
                        wake = stability_at;
                    }
                }
                let mut remaining = wake.saturating_duration_since(Instant::now());
                while remaining > Duration::ZERO && !stop_flag.load(Ordering::SeqCst) {
                    let chunk = remaining.min(Duration::from_millis(100));
                    thread::sleep(chunk);
                    remaining = remaining.saturating_sub(chunk);
                }
            }
        });
        Self {
            stop,
            handle: Some(handle),
        }
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for PollingDaemonWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}
