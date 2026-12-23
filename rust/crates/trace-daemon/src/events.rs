// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! In-memory daemon event bus backing `GET /api/events` (SSE).
//!
//! All frames are `data: <JSON>\n\n` with no named `event:` fields. Progress
//! variants (`indexing_progress`, `embed_progress`) are throttled to one event
//! per 200 ms per `(project, pipeline)` bucket; terminal pipeline events clear
//! the bucket and always pass through. Mirrors `src/daemon/progress-throttle.ts`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::Mutex;

use serde_json::Value;

use crate::time::now_ms;

/// Minimum interval between throttled progress events for one bucket.
pub const PROGRESS_THROTTLE_MS: u64 = 200;
/// Soft cap on throttle buckets before stale entries are swept inline.
pub const PROGRESS_MAP_SOFT_CAP: usize = 1024;
/// Buckets older than this are dropped during a passive sweep.
pub const PROGRESS_STALE_MS: u64 = 60 * 60 * 1000;
/// Per-subscriber queued-event bound. A stalled SSE reader drops new events
/// instead of growing an unbounded in-process queue; live readers drain far
/// faster than this.
pub const SUBSCRIBER_QUEUE_CAPACITY: usize = 1024;

/// Bucket key for a throttle-eligible event (`None` = bypass throttle).
pub fn throttle_key_for(event: &Value) -> Option<String> {
    let kind = event.get("type").and_then(Value::as_str)?;
    let project = event
        .get("project")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "indexing_progress" => {
            let pipeline = event
                .get("pipeline")
                .and_then(Value::as_str)
                .unwrap_or_default();
            Some(format!("{project}::{pipeline}"))
        }
        "embed_progress" => Some(format!("{project}::embed")),
        _ => None,
    }
}

/// Drop the bucket key for terminal pipeline events.
pub fn clear_key_for_terminal_event(map: &mut HashMap<String, u64>, event: &Value) {
    let Some(kind) = event.get("type").and_then(Value::as_str) else {
        return;
    };
    match kind {
        "reindex_completed" | "reindex_errored" => {
            if let (Some(project), Some(pipeline)) = (
                event.get("project").and_then(Value::as_str),
                event.get("pipeline").and_then(Value::as_str),
            ) {
                map.remove(&format!("{project}::{pipeline}"));
            }
        }
        "embed_completed" => {
            if let Some(project) = event.get("project").and_then(Value::as_str) {
                map.remove(&format!("{project}::embed"));
            }
        }
        _ => {}
    }
}

/// Decide whether a progress event passes the 200 ms floor, stamping the
/// bucket when it does.
pub fn should_emit_throttled(
    map: &mut HashMap<String, u64>,
    event: &Value,
    now: u64,
    throttle_ms: u64,
) -> bool {
    let Some(key) = throttle_key_for(event) else {
        return true;
    };
    let last = map.get(&key).copied().unwrap_or(0);
    if now.saturating_sub(last) < throttle_ms {
        return false;
    }
    map.insert(key, now);
    true
}

fn prune_stale(map: &mut HashMap<String, u64>, now: u64, max_age_ms: u64) {
    let cutoff = now.saturating_sub(max_age_ms);
    map.retain(|_, ts| *ts >= cutoff);
}

/// Broadcast bus with per-subscriber bounded channels.
pub struct EventBus {
    subscribers: Mutex<Vec<(u64, SyncSender<Value>)>>,
    throttle: Mutex<HashMap<String, u64>>,
    next_id: AtomicU64,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl EventBus {
    pub fn new() -> Self {
        Self {
            subscribers: Mutex::new(Vec::new()),
            throttle: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
        }
    }

    /// Register a subscriber; returns its id and receiver.
    pub fn subscribe(&self) -> (u64, Receiver<Value>) {
        let (tx, rx) = mpsc::sync_channel(SUBSCRIBER_QUEUE_CAPACITY);
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let mut guard = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        guard.push((id, tx));
        (id, rx)
    }

    /// Remove a subscriber (idempotent).
    pub fn unsubscribe(&self, id: u64) {
        let mut guard = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|(sub_id, _)| *sub_id != id);
    }

    /// Number of live subscribers (test/diagnostics).
    pub fn subscriber_count(&self) -> usize {
        self.subscribers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Apply throttle bookkeeping and deliver `event` to every subscriber.
    /// Returns `true` when the event passed the throttle floor.
    pub fn broadcast(&self, event: &Value) -> bool {
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        let touches_throttle = matches!(
            kind,
            "indexing_progress"
                | "embed_progress"
                | "reindex_completed"
                | "reindex_errored"
                | "embed_completed"
        );
        if touches_throttle {
            let now = now_ms();
            let mut throttle = self.throttle.lock().unwrap_or_else(|e| e.into_inner());
            if throttle.len() > PROGRESS_MAP_SOFT_CAP {
                prune_stale(&mut throttle, now, PROGRESS_STALE_MS);
            }
            if !should_emit_throttled(&mut throttle, event, now, PROGRESS_THROTTLE_MS) {
                return false;
            }
            clear_key_for_terminal_event(&mut throttle, event);
        }
        let mut guard = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|(_, tx)| match tx.try_send(event.clone()) {
            Ok(()) => true,
            // Bounded queue: a lagging client misses this event rather than
            // pinning unbounded memory; a dropped client disconnects.
            Err(TrySendError::Full(_)) => true,
            Err(TrySendError::Disconnected(_)) => false,
        });
        true
    }

    /// Drop all subscribers (daemon shutdown).
    pub fn close(&self) {
        let mut guard = self.subscribers.lock().unwrap_or_else(|e| e.into_inner());
        guard.clear();
    }

    /// Number of progress-throttle buckets currently retained.
    pub fn throttle_len(&self) -> usize {
        self.throttle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Drop throttle keys for one project root (`<root>::<pipeline>`),
    /// mirroring teardown after a project is unloaded or removed.
    pub fn clear_project_throttle(&self, root: &str) -> usize {
        let prefix = format!("{root}::");
        let mut throttle = self.throttle.lock().unwrap_or_else(|e| e.into_inner());
        let before = throttle.len();
        throttle.retain(|key, _| !key.starts_with(&prefix));
        before - throttle.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn progress_throttle_keys_and_floor() {
        let mut map = HashMap::new();
        let progress = json!({
            "type": "indexing_progress",
            "project": "/p",
            "pipeline": "index",
            "phase": "parsing",
            "processed": 1,
            "total": 2
        });
        assert_eq!(throttle_key_for(&progress).as_deref(), Some("/p::index"));
        assert!(should_emit_throttled(&mut map, &progress, 1_000, 200));
        assert!(!should_emit_throttled(&mut map, &progress, 1_199, 200));
        assert!(should_emit_throttled(&mut map, &progress, 1_200, 200));

        // A different pipeline/project has its own bucket.
        let other = json!({"type":"indexing_progress","project":"/q","pipeline":"index"});
        assert!(should_emit_throttled(&mut map, &other, 1_200, 200));
        let embed = json!({"type":"embed_progress","project":"/p"});
        assert_eq!(throttle_key_for(&embed).as_deref(), Some("/p::embed"));
        assert!(should_emit_throttled(&mut map, &embed, 1_200, 200));
        assert!(!should_emit_throttled(&mut map, &embed, 1_201, 200));

        // Non-progress events bypass the floor.
        let status = json!({"type":"project_status","project":"/p","status":"ready"});
        assert_eq!(throttle_key_for(&status), None);
        assert!(should_emit_throttled(&mut map, &status, 1_201, 200));
    }

    #[test]
    fn terminal_events_clear_buckets() {
        let mut map = HashMap::new();
        let progress = json!({"type":"indexing_progress","project":"/p","pipeline":"index"});
        assert!(should_emit_throttled(&mut map, &progress, 1_000, 200));
        assert!(!should_emit_throttled(&mut map, &progress, 1_001, 200));
        let completed = json!({"type":"reindex_completed","project":"/p","pipeline":"index"});
        clear_key_for_terminal_event(&mut map, &completed);
        assert!(should_emit_throttled(&mut map, &progress, 1_002, 200));

        let embed = json!({"type":"embed_progress","project":"/p"});
        assert!(should_emit_throttled(&mut map, &embed, 1_003, 200));
        assert!(!should_emit_throttled(&mut map, &embed, 1_004, 200));
        clear_key_for_terminal_event(&mut map, &json!({"type":"embed_completed","project":"/p"}));
        assert!(should_emit_throttled(&mut map, &embed, 1_005, 200));
    }

    #[test]
    fn bus_delivers_to_subscribers_and_throttles() {
        let bus = EventBus::new();
        let (id, rx) = bus.subscribe();
        assert_eq!(bus.subscriber_count(), 1);
        let progress = json!({"type":"indexing_progress","project":"/p","pipeline":"index"});
        assert!(bus.broadcast(&progress));
        // Immediate duplicate is throttled away.
        assert!(!bus.broadcast(&progress));
        assert!(bus.broadcast(&json!({"type":"project_status","project":"/p","status":"ready"})));
        assert_eq!(rx.try_recv().unwrap()["type"], "indexing_progress");
        assert_eq!(rx.try_recv().unwrap()["type"], "project_status");
        assert!(rx.try_recv().is_err());
        bus.unsubscribe(id);
        assert_eq!(bus.subscriber_count(), 0);
        // Dropping the receiver cleans up the subscriber on the next broadcast.
        let (_id2, rx2) = bus.subscribe();
        drop(rx2);
        bus.broadcast(&json!({"type":"project_status","project":"/p","status":"removed"}));
        assert_eq!(bus.subscriber_count(), 0);
    }

    #[test]
    fn subscriber_queue_is_bounded() {
        let bus = EventBus::new();
        let (_id, rx) = bus.subscribe();
        let event = json!({"type":"project_status","project":"/p","status":"ready"});
        for _ in 0..(SUBSCRIBER_QUEUE_CAPACITY + 25) {
            bus.broadcast(&event);
        }
        // Queue is capped; the slow subscriber stays connected and receives
        // exactly the bounded backlog instead of pinning unbounded memory.
        assert_eq!(bus.subscriber_count(), 1);
        let mut received = 0usize;
        while rx.try_recv().is_ok() {
            received += 1;
        }
        assert_eq!(received, SUBSCRIBER_QUEUE_CAPACITY);
    }
}
