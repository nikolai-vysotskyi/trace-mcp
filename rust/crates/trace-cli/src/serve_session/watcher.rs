// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Polling `/health` watcher mirroring TS `PollingDaemonWatcher`.
//!
//! A daemon that answers `/health` at all is alive (`ok` or `starting`).
//! State changes are debounced by `stability`: the new state must survive the
//! window and be confirmed by a fresh probe before the event is sent.

use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::client::{self, DataDirOwnership};

/// Stack reserve for the watcher thread: it only performs small loopback
/// HTTP probes, so the default 2 MiB thread stack is unnecessary.
const WATCHER_STACK_BYTES: usize = 512 * 1024;

#[derive(Debug)]
pub enum WatcherEvent {
    /// Stable daemon state change: `true` = daemon reachable, `false` = gone.
    StableChange(bool),
}

struct StopSignal {
    stopped: Mutex<bool>,
    wake: Condvar,
}

impl StopSignal {
    fn new() -> Self {
        Self {
            stopped: Mutex::new(false),
            wake: Condvar::new(),
        }
    }

    fn is_stopped(&self) -> bool {
        *self.stopped.lock().unwrap_or_else(|err| err.into_inner())
    }

    /// Wait until `deadline`, returning `true` when stop was requested.
    fn wait_until(&self, deadline: Instant) -> bool {
        let mut stopped = self.stopped.lock().unwrap_or_else(|err| err.into_inner());
        loop {
            if *stopped {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (guard, timeout) = self
                .wake
                .wait_timeout(stopped, deadline.saturating_duration_since(now))
                .unwrap_or_else(|err| err.into_inner());
            stopped = guard;
            if timeout.timed_out() && !*stopped {
                return false;
            }
        }
    }

    fn stop(&self) {
        let mut stopped = self.stopped.lock().unwrap_or_else(|err| err.into_inner());
        *stopped = true;
        self.wake.notify_all();
    }
}

pub struct PollingDaemonWatcher {
    signal: Arc<StopSignal>,
    handle: Option<JoinHandle<()>>,
}

impl PollingDaemonWatcher {
    pub fn start(
        port: u16,
        initial: bool,
        poll_interval: Duration,
        stability: Duration,
        ownership: DataDirOwnership,
        tx: Sender<WatcherEvent>,
    ) -> Self {
        let signal = Arc::new(StopSignal::new());
        let thread_signal = Arc::clone(&signal);
        let spawned = thread::Builder::new()
            .name("trace-daemon-watch".to_string())
            .stack_size(WATCHER_STACK_BYTES)
            .spawn(move || {
                run_watcher(
                    port,
                    initial,
                    poll_interval,
                    stability,
                    ownership,
                    tx,
                    &thread_signal,
                );
            });
        if let Err(err) = &spawned {
            eprintln!("trace-mcp (rust): daemon watcher thread failed to start: {err}");
        }
        Self {
            signal,
            handle: spawned.ok(),
        }
    }

    pub fn stop(&mut self) {
        self.signal.stop();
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

fn next_wake(next_poll: Instant, pending_since: Option<Instant>, stability: Duration) -> Instant {
    match pending_since {
        Some(since) => (since + stability).min(next_poll),
        None => next_poll,
    }
}

fn run_watcher(
    port: u16,
    initial: bool,
    poll_interval: Duration,
    stability: Duration,
    ownership: DataDirOwnership,
    tx: Sender<WatcherEvent>,
    signal: &StopSignal,
) {
    let mut reported = initial;
    let mut pending: Option<bool> = None;
    let mut pending_since: Option<Instant> = None;
    let mut next_poll = Instant::now() + poll_interval;

    while !signal.is_stopped() {
        let now = Instant::now();
        let stability_at = pending_since.map(|since| since + stability);
        let tick_at = match stability_at {
            Some(at) if at < next_poll => at,
            _ => next_poll,
        };
        if now >= tick_at {
            let state = client::probe_owned_readiness(port, &ownership).is_some();
            let observed_at = Instant::now();
            if observed_at >= next_poll {
                next_poll = observed_at + poll_interval;
            }
            if state == reported {
                pending = None;
                pending_since = None;
            } else if pending == Some(state) {
                if let Some(since) = pending_since {
                    if observed_at.duration_since(since) >= stability {
                        if client::probe_owned_readiness(port, &ownership).is_some() == state {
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
                } else {
                    pending_since = Some(observed_at);
                }
            } else {
                pending = Some(state);
                pending_since = Some(observed_at);
            }
        }

        let wake = next_wake(next_poll, pending_since, stability);
        if signal.wait_until(wake) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    struct FakeHealthServer {
        stop: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
        port: u16,
    }

    impl FakeHealthServer {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture port");
            listener
                .set_nonblocking(true)
                .expect("nonblocking listener");
            let port = listener.local_addr().expect("local addr").port();
            let stop = Arc::new(AtomicBool::new(false));
            let stop_flag = Arc::clone(&stop);
            let handle = thread::spawn(move || {
                while !stop_flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                            let mut request = [0u8; 512];
                            let _ = stream.read(&mut request);
                            let body =
                                br#"{"status":"ok","pid":1,"dataDir":"/trace-watcher-test-home"}"#;
                            let head = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = stream.write_all(head.as_bytes());
                            let _ = stream.write_all(body);
                            let _ = stream.flush();
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                stop,
                handle: Some(handle),
                port,
            }
        }
    }

    impl Drop for FakeHealthServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    #[test]
    fn watcher_reports_stable_up_and_down_transitions() {
        let server = FakeHealthServer::start();
        let port = server.port;
        let (tx, rx) = mpsc::channel();
        let mut watcher = PollingDaemonWatcher::start(
            port,
            false,
            Duration::from_millis(10),
            Duration::from_millis(20),
            DataDirOwnership::new("/trace-watcher-test-home", "/nonexistent/daemon.pid"),
            tx,
        );

        match rx.recv_timeout(Duration::from_secs(2)) {
            Ok(WatcherEvent::StableChange(true)) => {}
            other => panic!("expected daemon-up transition, got {other:?}"),
        }

        drop(server);
        loop {
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(WatcherEvent::StableChange(false)) => break,
                Ok(WatcherEvent::StableChange(true)) => continue,
                Err(err) => panic!("expected daemon-down transition: {err}"),
            }
        }
        watcher.stop();
    }

    #[test]
    fn watcher_stop_wakes_a_long_poll_sleep() {
        let port = TcpListener::bind("127.0.0.1:0")
            .expect("reserve port")
            .local_addr()
            .expect("local addr")
            .port();
        let (tx, _rx) = mpsc::channel();
        let mut watcher = PollingDaemonWatcher::start(
            port,
            false,
            Duration::from_secs(60),
            Duration::from_secs(60),
            DataDirOwnership::new("/trace-watcher-test-home", "/nonexistent/daemon.pid"),
            tx,
        );
        let started = Instant::now();
        watcher.stop();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "watcher stop waited on the poll timer"
        );
    }
}
