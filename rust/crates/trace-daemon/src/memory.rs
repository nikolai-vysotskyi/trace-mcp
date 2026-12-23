// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Process memory guards: vitals breadcrumb, heap-pressure guard and the
//! `GET /debug/memory` report.
//!
//! Mirrors `src/daemon/vitals-log.ts`, `src/daemon/heap-guard.ts` and
//! `src/daemon/memory-report.ts`. The native build has no V8 heap, so the
//! process RSS is the single measurement path: `build_vitals` and the heap
//! guard both read through [`read_rss_bytes`], and the report's `heap.used`
//! tracks RSS against the configured ceiling.

use serde::Serialize;
use std::process::Command;

/// Default heap ceiling in MB (V8's default old-space limit in TS).
pub const DEFAULT_HEAP_LIMIT_MB: u64 = 4096;
/// Warn threshold as a fraction of the ceiling (75 %).
pub const HEAP_WARN_FRACTION: f64 = 0.75;
/// Restart threshold as a fraction of the ceiling (87 %).
pub const HEAP_RESTART_FRACTION: f64 = 0.87;
/// Sampling interval for the heap guard and vitals (60 s).
pub const HEAP_GUARD_INTERVAL_MS: u64 = 60_000;
/// Vitals cadence (60 s).
pub const VITALS_INTERVAL_MS: u64 = 60_000;
/// Cap for the per-session journal pressure list in `/debug/memory`.
pub const SESSION_JOURNAL_TOP_N: usize = 10;

// ── RSS measurement ──────────────────────────────────────────────────────

/// Parse `ps -o rss= -p <pid>` output (KiB).
pub fn parse_ps_rss_kb(output: &str) -> Option<u64> {
    output
        .split_whitespace()
        .next()
        .and_then(|token| token.parse::<u64>().ok())
}

fn rss_from_ps() -> Option<u64> {
    #[cfg(unix)]
    {
        let pid = std::process::id().to_string();
        let output = Command::new("ps")
            .args(["-o", "rss=", "-p", &pid])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        parse_ps_rss_kb(&text).map(|kb| kb * 1024)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// Current resident set size in bytes (0 when the OS probe is unavailable).
pub fn read_rss_bytes() -> u64 {
    if let Some(bytes) = rss_from_ps() {
        return bytes;
    }
    #[cfg(unix)]
    {
        // Fallback: getrusage maxrss (macOS reports bytes, Linux KiB).
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        if rc == 0 && usage.ru_maxrss > 0 {
            let value = usage.ru_maxrss as u64;
            return if cfg!(target_os = "macos") {
                value
            } else {
                value * 1024
            };
        }
    }
    0
}

/// Resident set size in MB (rounded, matching TS `toMb`).
pub fn read_rss_mb() -> u64 {
    (read_rss_bytes() as f64 / 1024.0 / 1024.0).round() as u64
}

// ── Vitals (TRA-267 / TRA-1625 / TRA-1665) ───────────────────────────────

/// Idle-sweep eligibility breakdown supplied by the caller.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SweepBreakdown {
    pub busy: usize,
    pub pinned: usize,
    pub fresh: usize,
    pub evictable: usize,
}

/// Dropped-event / reconcile tally supplied by the caller.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReconcileCounts {
    pub drops: u64,
    pub reconciles: u64,
    pub suppressed: u64,
}

/// Project counts for one vitals line.
#[derive(Debug, Clone, Default)]
pub struct ProjectCounts {
    pub loaded: usize,
    pub indexing: usize,
    pub sweep: Option<SweepBreakdown>,
    pub reconcile: Option<ReconcileCounts>,
}

/// One structured vitals breadcrumb (field names match TS `DaemonVitals`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DaemonVitals {
    pub rss_mb: u64,
    pub heap_used_mb: u64,
    pub heap_total_mb: u64,
    pub external_mb: u64,
    pub uptime_s: u64,
    pub projects_loaded: usize,
    pub projects_indexing: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sweep_busy: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sweep_pinned: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sweep_fresh: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sweep_evictable: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fs_drops: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fs_reconciles: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fs_reconcile_suppressed: Option<u64>,
}

fn to_mb(bytes: u64) -> u64 {
    ((bytes as f64) / 1024.0 / 1024.0).round() as u64
}

/// Build the vitals payload from injected process measurements.
pub fn build_vitals_at(
    counts: &ProjectCounts,
    rss_bytes: u64,
    heap_used_bytes: u64,
    heap_total_bytes: u64,
    external_bytes: u64,
    uptime_s: u64,
) -> DaemonVitals {
    let mut vitals = DaemonVitals {
        rss_mb: to_mb(rss_bytes),
        heap_used_mb: to_mb(heap_used_bytes),
        heap_total_mb: to_mb(heap_total_bytes),
        external_mb: to_mb(external_bytes),
        uptime_s,
        projects_loaded: counts.loaded,
        projects_indexing: counts.indexing,
        sweep_busy: None,
        sweep_pinned: None,
        sweep_fresh: None,
        sweep_evictable: None,
        fs_drops: None,
        fs_reconciles: None,
        fs_reconcile_suppressed: None,
    };
    if let Some(sweep) = counts.sweep {
        vitals.sweep_busy = Some(sweep.busy);
        vitals.sweep_pinned = Some(sweep.pinned);
        vitals.sweep_fresh = Some(sweep.fresh);
        vitals.sweep_evictable = Some(sweep.evictable);
    }
    if let Some(reconcile) = counts.reconcile {
        vitals.fs_drops = Some(reconcile.drops);
        vitals.fs_reconciles = Some(reconcile.reconciles);
        vitals.fs_reconcile_suppressed = Some(reconcile.suppressed);
    }
    vitals
}

/// Build vitals using the live RSS probe (native build: RSS is the heap proxy).
pub fn build_vitals(counts: &ProjectCounts, uptime_s: u64) -> DaemonVitals {
    let rss = read_rss_bytes();
    build_vitals_at(counts, rss, rss, rss, 0, uptime_s)
}

pub fn vitals_to_json(vitals: &DaemonVitals) -> String {
    serde_json::to_string(vitals).unwrap_or_else(|_| "{}".to_string())
}

// ── Heap-pressure guard (TRA-2056 / TRA-2682) ────────────────────────────

/// Resolved warn/restart thresholds in MB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeapThresholds {
    pub warn_mb: u64,
    pub restart_mb: u64,
}

/// Resolved thresholds plus whether the guard is enabled
/// (`TRACE_MCP_HEAP_GUARD=0` disables it).
pub fn resolve_heap_thresholds(
    env: impl Fn(&str) -> Option<String>,
    limit_mb: u64,
) -> (HeapThresholds, bool) {
    if env("TRACE_MCP_HEAP_GUARD").as_deref() == Some("0") {
        return (
            HeapThresholds {
                warn_mb: u64::MAX,
                restart_mb: u64::MAX,
            },
            false,
        );
    }
    let limit_mb = if limit_mb == 0 {
        DEFAULT_HEAP_LIMIT_MB
    } else {
        limit_mb
    };
    let limit_f = limit_mb as f64;
    let num_env = |name: &str| -> Option<u64> {
        let raw = env(name)?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        trimmed
            .parse::<i64>()
            .ok()
            .filter(|n| *n > 0)
            .map(|n| n as u64)
    };
    let warn_mb = num_env("TRACE_MCP_HEAP_WARN_MB")
        .unwrap_or_else(|| (limit_f * HEAP_WARN_FRACTION).round() as u64);
    let restart_mb = num_env("TRACE_MCP_HEAP_RESTART_MB")
        .unwrap_or_else(|| (limit_f * HEAP_RESTART_FRACTION).round() as u64);
    // Keep the ordering invariant even under odd overrides: restart above warn.
    let restart_mb = restart_mb.max(warn_mb.saturating_add(1));
    (
        HeapThresholds {
            warn_mb,
            restart_mb,
        },
        true,
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeapPressure {
    Ok,
    Warn,
    Restart,
}

/// Pure threshold verdict.
pub fn evaluate_heap_pressure(used_mb: u64, thresholds: &HeapThresholds) -> HeapPressure {
    if used_mb >= thresholds.restart_mb {
        HeapPressure::Restart
    } else if used_mb >= thresholds.warn_mb {
        HeapPressure::Warn
    } else {
        HeapPressure::Ok
    }
}

/// One heap measurement.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeapSample {
    pub used_mb: u64,
    pub total_mb: u64,
    pub limit_mb: u64,
}

/// Measure the process heap proxy (RSS) against `limit_mb`.
pub fn read_heap_sample(limit_mb: u64) -> HeapSample {
    let used_mb = read_rss_mb();
    let limit_mb = if limit_mb == 0 {
        DEFAULT_HEAP_LIMIT_MB
    } else {
        limit_mb
    };
    HeapSample {
        used_mb,
        total_mb: used_mb,
        limit_mb,
    }
}

/// Outcome of one guard tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeapGuardAction {
    /// Nothing to log.
    None,
    /// Pressure relieved by a collection attempt (logged at info).
    GcRelieved {
        pressure: HeapPressure,
        sample: HeapSample,
    },
    /// First warn in this episode (logged at warn).
    Warn { sample: HeapSample },
    /// Restart threshold reached (logged at error; request graceful shutdown).
    Restart { sample: HeapSample },
}

/// Heap guard state: warns once per warn episode and requests restart once.
/// `collect` is the native stand-in for V8 `tryCollectGarbage` (no-op false
/// here, injectable for tests).
pub struct HeapGuard {
    thresholds: HeapThresholds,
    warned: bool,
    restarted: bool,
}

impl HeapGuard {
    pub fn new(thresholds: HeapThresholds) -> Self {
        Self {
            thresholds,
            warned: false,
            restarted: false,
        }
    }

    pub fn thresholds(&self) -> HeapThresholds {
        self.thresholds
    }

    /// Evaluate one sample, mirroring `startHeapGuard`'s tick body:
    /// - `ok` clears the warn latch;
    /// - `restart` attempts GC first; if relieved it logs info and avoids
    ///   restart (warning instead when still in the warn band), else requests
    ///   restart exactly once;
    /// - `warn` (once per episode) attempts GC; a relieved `ok` avoids the
    ///   warning, otherwise warns with the fresh sample.
    pub fn evaluate(
        &mut self,
        mut sample: HeapSample,
        read_heap: &dyn Fn() -> HeapSample,
        collect_garbage: &mut dyn FnMut() -> bool,
    ) -> HeapGuardAction {
        let mut pressure = evaluate_heap_pressure(sample.used_mb, &self.thresholds);
        if pressure == HeapPressure::Ok {
            self.warned = false;
            return HeapGuardAction::None;
        }
        if pressure == HeapPressure::Restart {
            if collect_garbage() {
                let fresh = read_heap();
                let fresh_pressure = evaluate_heap_pressure(fresh.used_mb, &self.thresholds);
                if fresh_pressure != HeapPressure::Restart {
                    sample = fresh;
                    pressure = fresh_pressure;
                    if pressure == HeapPressure::Ok {
                        self.warned = false;
                        return HeapGuardAction::GcRelieved { pressure, sample };
                    }
                    // Still in the warn band after relief: latch the warn and
                    // report the relief (TS logs info and returns).
                    self.warned = true;
                    return HeapGuardAction::GcRelieved { pressure, sample };
                }
            }
            if self.restarted {
                return HeapGuardAction::None;
            }
            self.restarted = true;
            return HeapGuardAction::Restart { sample };
        }
        // Warn band, not yet warned in this episode.
        if !self.warned {
            if collect_garbage() {
                let fresh = read_heap();
                if evaluate_heap_pressure(fresh.used_mb, &self.thresholds) == HeapPressure::Ok {
                    self.warned = false;
                    return HeapGuardAction::GcRelieved {
                        pressure: HeapPressure::Ok,
                        sample: fresh,
                    };
                }
                sample = fresh;
            }
            self.warned = true;
            return HeapGuardAction::Warn { sample };
        }
        HeapGuardAction::None
    }

    pub fn warned(&self) -> bool {
        self.warned
    }

    pub fn restarted(&self) -> bool {
        self.restarted
    }
}

// ── Memory report (`GET /debug/memory`) ──────────────────────────────────

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MemoryReportProcess {
    pub rss: u64,
    pub heap_used: u64,
    pub heap_total: u64,
    pub external: u64,
    pub array_buffers: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MemoryReportHeap {
    pub used: u64,
    pub total: u64,
    pub limit: u64,
    pub malloced: u64,
    pub peak_malloced: u64,
    pub used_ratio: f64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct MemoryReportCaches {
    pub clients: usize,
    #[serde(rename = "sseConnections")]
    pub sse_connections: usize,
    #[serde(rename = "rateBuckets")]
    pub rate_buckets: usize,
    #[serde(rename = "lastProgressEmittedAt")]
    pub last_progress_emitted_at: usize,
    #[serde(rename = "progressUnsubscribers")]
    pub progress_unsubscribers: usize,
    #[serde(rename = "projectSessions")]
    pub project_sessions: usize,
    #[serde(rename = "sessionTransports")]
    pub session_transports: usize,
    #[serde(rename = "sessionHandles")]
    pub session_handles: usize,
    #[serde(rename = "sessionClients")]
    pub session_clients: usize,
    #[serde(rename = "sessionLastSeen")]
    pub session_last_seen: usize,
    pub registered_projects: usize,
    pub recent_reindex_total_entries: usize,
    pub recent_reindex_projects: usize,
    pub project_stats_cache_entries: usize,
    pub tree_cache_entries: usize,
    pub tree_cache_approx_bytes: usize,
    pub descendant_wake_entries: usize,
    pub stall_warned_roots: usize,
    pub resource_pool_entries: usize,
    pub session_journal_total_entries: usize,
    pub session_journal_compact_bytes: usize,
}

/// Per-session journal pressure row.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SessionJournalPressure {
    #[serde(rename = "sessionId")]
    pub session_id: String,
    pub entries: usize,
    #[serde(rename = "compactBytes")]
    pub compact_bytes: usize,
}

/// Currently resident project row.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct LoadedProjectInfo {
    pub root: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemoryReport {
    pub process: MemoryReportProcess,
    pub heap: MemoryReportHeap,
    pub uptime_seconds: f64,
    pub caches: MemoryReportCaches,
    pub sessions_top: Vec<SessionJournalPressure>,
    pub loaded_projects: Vec<LoadedProjectInfo>,
}

/// Inputs for [`build_memory_report`] (all sizes from the daemon state).
#[derive(Debug, Clone, Default)]
pub struct MemoryReportDeps {
    pub clients: usize,
    pub sse_connections: usize,
    pub rate_buckets: usize,
    pub last_progress_emitted_at: usize,
    pub progress_unsubscribers: usize,
    pub project_sessions: usize,
    pub session_transports: usize,
    pub session_handles: usize,
    pub session_clients: usize,
    pub session_last_seen: usize,
    pub registered_projects: usize,
    pub recent_reindex_total_entries: usize,
    pub recent_reindex_projects: usize,
    pub project_stats_cache_entries: usize,
    pub tree_cache_entries: usize,
    pub tree_cache_approx_bytes: usize,
    pub descendant_wake_entries: usize,
    pub stall_warned_roots: usize,
    pub resource_pool_entries: usize,
    pub session_journal_entries: usize,
    pub session_journal_compact_bytes: usize,
    pub session_journals: Vec<SessionJournalPressure>,
    pub loaded_projects: Vec<LoadedProjectInfo>,
}

fn used_ratio(used: u64, limit: u64) -> f64 {
    if limit == 0 {
        0.0
    } else {
        ((used as f64 / limit as f64) * 1000.0).round() / 1000.0
    }
}

/// Build the `/debug/memory` payload from injected process measurements.
pub fn build_memory_report_at(
    deps: &MemoryReportDeps,
    sample: &MemoryReportProcess,
    limit_bytes: u64,
    uptime_seconds: f64,
) -> MemoryReport {
    let mut sessions_top = deps.session_journals.clone();
    sessions_top.sort_by(|a, b| {
        b.compact_bytes
            .cmp(&a.compact_bytes)
            .then_with(|| b.entries.cmp(&a.entries))
    });
    sessions_top.truncate(SESSION_JOURNAL_TOP_N);
    let caches = MemoryReportCaches {
        clients: deps.clients,
        sse_connections: deps.sse_connections,
        rate_buckets: deps.rate_buckets,
        last_progress_emitted_at: deps.last_progress_emitted_at,
        progress_unsubscribers: deps.progress_unsubscribers,
        project_sessions: deps.project_sessions,
        session_transports: deps.session_transports,
        session_handles: deps.session_handles,
        session_clients: deps.session_clients,
        session_last_seen: deps.session_last_seen,
        registered_projects: deps.registered_projects,
        recent_reindex_total_entries: deps.recent_reindex_total_entries,
        recent_reindex_projects: deps.recent_reindex_projects,
        project_stats_cache_entries: deps.project_stats_cache_entries,
        tree_cache_entries: deps.tree_cache_entries,
        tree_cache_approx_bytes: deps.tree_cache_approx_bytes,
        descendant_wake_entries: deps.descendant_wake_entries,
        stall_warned_roots: deps.stall_warned_roots,
        resource_pool_entries: deps.resource_pool_entries,
        session_journal_total_entries: deps.session_journal_entries,
        session_journal_compact_bytes: deps.session_journal_compact_bytes,
    };
    MemoryReport {
        process: sample.clone(),
        heap: MemoryReportHeap {
            used: sample.heap_used,
            total: sample.heap_total,
            limit: limit_bytes,
            malloced: 0,
            peak_malloced: 0,
            used_ratio: used_ratio(sample.heap_used, limit_bytes),
        },
        uptime_seconds,
        caches,
        sessions_top,
        loaded_projects: deps.loaded_projects.clone(),
    }
}

/// Live process memory sample (native build: RSS is the heap proxy).
pub fn read_memory_process(limit_mb: u64) -> MemoryReportProcess {
    let rss = read_rss_bytes();
    let _ = limit_mb;
    MemoryReportProcess {
        rss,
        heap_used: rss,
        heap_total: rss,
        external: 0,
        array_buffers: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn threshold_resolution_defaults_env_and_ordering() {
        let empty: HashMap<String, String> = HashMap::new();
        let env = |key: &str| empty.get(key).cloned();
        let (thresholds, enabled) = resolve_heap_thresholds(env, 4096);
        assert!(enabled);
        assert_eq!(thresholds.warn_mb, 3072);
        assert_eq!(thresholds.restart_mb, 3564);

        let mut overrides = HashMap::new();
        overrides.insert("TRACE_MCP_HEAP_WARN_MB".to_string(), "100".to_string());
        overrides.insert("TRACE_MCP_HEAP_RESTART_MB".to_string(), "50".to_string());
        let env = |key: &str| overrides.get(key).cloned();
        let (thresholds, enabled) = resolve_heap_thresholds(env, 4096);
        assert!(enabled);
        assert_eq!(thresholds.warn_mb, 100);
        assert_eq!(thresholds.restart_mb, 101, "restart stays above warn");

        let mut disabled = HashMap::new();
        disabled.insert("TRACE_MCP_HEAP_GUARD".to_string(), "0".to_string());
        let env = |key: &str| disabled.get(key).cloned();
        let (thresholds, enabled) = resolve_heap_thresholds(env, 4096);
        assert!(!enabled);
        assert_eq!(thresholds.warn_mb, u64::MAX);
        assert_eq!(thresholds.restart_mb, u64::MAX);
    }

    #[test]
    fn evaluate_pressure_bands() {
        let t = HeapThresholds {
            warn_mb: 3072,
            restart_mb: 3564,
        };
        assert_eq!(evaluate_heap_pressure(3071, &t), HeapPressure::Ok);
        assert_eq!(evaluate_heap_pressure(3072, &t), HeapPressure::Warn);
        assert_eq!(evaluate_heap_pressure(3563, &t), HeapPressure::Warn);
        assert_eq!(evaluate_heap_pressure(3564, &t), HeapPressure::Restart);
    }

    #[test]
    fn heap_guard_warns_once_persists_across_ok_and_restarts_once() {
        let t = HeapThresholds {
            warn_mb: 100,
            restart_mb: 200,
        };
        let mut guard = HeapGuard::new(t);
        let mut no_gc = || false;
        let fresh = || HeapSample {
            used_mb: 0,
            total_mb: 0,
            limit_mb: 4096,
        };
        let sample = |used: u64| HeapSample {
            used_mb: used,
            total_mb: used,
            limit_mb: 4096,
        };
        // Ok clears nothing yet; warn once.
        assert_eq!(
            guard.evaluate(sample(10), &fresh, &mut no_gc),
            HeapGuardAction::None
        );
        assert_eq!(
            guard.evaluate(sample(150), &fresh, &mut no_gc),
            HeapGuardAction::Warn {
                sample: sample(150)
            }
        );
        assert_eq!(
            guard.evaluate(sample(150), &fresh, &mut no_gc),
            HeapGuardAction::None,
            "latched warn"
        );
        // Restart threshold fires once.
        assert_eq!(
            guard.evaluate(sample(250), &fresh, &mut no_gc),
            HeapGuardAction::Restart {
                sample: sample(250)
            }
        );
        assert_eq!(
            guard.evaluate(sample(260), &fresh, &mut no_gc),
            HeapGuardAction::None
        );
        // Back to ok clears the warn latch: a new warn episode logs again.
        assert_eq!(
            guard.evaluate(sample(10), &fresh, &mut no_gc),
            HeapGuardAction::None
        );
        assert_eq!(
            guard.evaluate(sample(150), &fresh, &mut no_gc),
            HeapGuardAction::Warn {
                sample: sample(150)
            }
        );
    }

    #[test]
    fn heap_guard_gc_relief_avoids_restart_and_warn() {
        let t = HeapThresholds {
            warn_mb: 100,
            restart_mb: 200,
        };
        let mut guard = HeapGuard::new(t);
        let relieved = || HeapSample {
            used_mb: 50,
            total_mb: 50,
            limit_mb: 4096,
        };
        let mut gc = || true;
        assert_eq!(
            guard.evaluate(
                HeapSample {
                    used_mb: 250,
                    total_mb: 250,
                    limit_mb: 4096
                },
                &relieved,
                &mut gc
            ),
            HeapGuardAction::GcRelieved {
                pressure: HeapPressure::Ok,
                sample: relieved()
            }
        );
        assert!(!guard.restarted());
        assert!(!guard.warned());

        // Warn-band sample relieved to ok by GC → no warn logged.
        let mut guard = HeapGuard::new(t);
        assert_eq!(
            guard.evaluate(
                HeapSample {
                    used_mb: 150,
                    total_mb: 150,
                    limit_mb: 4096
                },
                &relieved,
                &mut gc
            ),
            HeapGuardAction::GcRelieved {
                pressure: HeapPressure::Ok,
                sample: relieved()
            }
        );
        assert!(!guard.warned());
    }

    #[test]
    fn vitals_payload_matches_ts_field_names_and_optional_groups() {
        let counts = ProjectCounts {
            loaded: 4,
            indexing: 1,
            sweep: Some(SweepBreakdown {
                busy: 1,
                pinned: 2,
                fresh: 0,
                evictable: 1,
            }),
            reconcile: Some(ReconcileCounts {
                drops: 3,
                reconciles: 2,
                suppressed: 1,
            }),
        };
        let vitals = build_vitals_at(&counts, 2 * 1024 * 1024 * 1024, 0, 0, 0, 90);
        assert_eq!(vitals.rss_mb, 2048);
        assert_eq!(vitals.projects_loaded, 4);
        assert_eq!(vitals.projects_indexing, 1);
        assert_eq!(vitals.sweep_busy, Some(1));
        assert_eq!(vitals.sweep_pinned, Some(2));
        assert_eq!(vitals.sweep_fresh, Some(0));
        assert_eq!(vitals.sweep_evictable, Some(1));
        assert_eq!(vitals.fs_drops, Some(3));
        assert_eq!(vitals.fs_reconciles, Some(2));
        assert_eq!(vitals.fs_reconcile_suppressed, Some(1));
        let json = serde_json::to_value(&vitals).unwrap();
        for key in [
            "rss_mb",
            "heap_used_mb",
            "heap_total_mb",
            "external_mb",
            "uptime_s",
            "projects_loaded",
            "projects_indexing",
            "sweep_busy",
            "sweep_pinned",
            "sweep_fresh",
            "sweep_evictable",
            "fs_drops",
            "fs_reconciles",
            "fs_reconcile_suppressed",
        ] {
            assert!(json.get(key).is_some(), "missing vitals key {key}");
        }

        // Optional groups omitted when absent.
        let bare = build_vitals_at(
            &ProjectCounts {
                loaded: 1,
                indexing: 0,
                sweep: None,
                reconcile: None,
            },
            0,
            0,
            0,
            0,
            1,
        );
        let json = serde_json::to_value(&bare).unwrap();
        assert!(json.get("sweep_busy").is_none());
        assert!(json.get("fs_drops").is_none());
    }

    #[test]
    fn memory_report_shape_sorting_and_ratio() {
        let deps = MemoryReportDeps {
            clients: 2,
            sse_connections: 1,
            rate_buckets: 3,
            last_progress_emitted_at: 4,
            progress_unsubscribers: 5,
            project_sessions: 6,
            session_transports: 7,
            session_handles: 8,
            session_clients: 9,
            session_last_seen: 10,
            registered_projects: 11,
            recent_reindex_total_entries: 12,
            recent_reindex_projects: 13,
            project_stats_cache_entries: 14,
            tree_cache_entries: 15,
            tree_cache_approx_bytes: 16,
            descendant_wake_entries: 17,
            stall_warned_roots: 18,
            resource_pool_entries: 19,
            session_journal_entries: 20,
            session_journal_compact_bytes: 21,
            session_journals: (0..12)
                .map(|i| SessionJournalPressure {
                    session_id: format!("s{i}"),
                    entries: i,
                    compact_bytes: i * 100,
                })
                .collect(),
            loaded_projects: vec![LoadedProjectInfo {
                root: "/p".into(),
                status: "ready".into(),
            }],
        };
        let sample = MemoryReportProcess {
            rss: 500 * 1024 * 1024,
            heap_used: 250 * 1024 * 1024,
            heap_total: 300 * 1024 * 1024,
            external: 10,
            array_buffers: 20,
        };
        let report = build_memory_report_at(&deps, &sample, 1024 * 1024 * 1024, 42.5);
        assert_eq!(report.heap.used_ratio, 0.244);
        assert_eq!(report.sessions_top.len(), SESSION_JOURNAL_TOP_N);
        assert_eq!(report.sessions_top[0].session_id, "s11");
        assert_eq!(report.sessions_top[1].session_id, "s10");
        assert_eq!(report.loaded_projects[0].status, "ready");

        let json = serde_json::to_value(&report).unwrap();
        assert_eq!(json["process"]["heapUsed"], 250 * 1024 * 1024);
        assert_eq!(json["process"]["arrayBuffers"], 20);
        assert_eq!(json["heap"]["usedRatio"], 0.244);
        assert_eq!(json["uptime_seconds"], 42.5);
        assert_eq!(json["caches"]["registered_projects"], 11);
        assert_eq!(json["caches"]["sseConnections"], 1);
        assert_eq!(json["caches"]["rateBuckets"], 3);
        assert_eq!(json["caches"]["lastProgressEmittedAt"], 4);
        assert_eq!(json["caches"]["session_journal_compact_bytes"], 21);
        assert_eq!(json["sessions_top"][0]["compactBytes"], 1100);
        assert_eq!(json["loaded_projects"][0]["root"], "/p");
        assert!(json.get("telemetry").is_none());
    }

    #[test]
    fn ps_rss_parser_reads_first_number() {
        assert_eq!(parse_ps_rss_kb(" 123456\n"), Some(123456));
        assert_eq!(parse_ps_rss_kb("  "), None);
        assert_eq!(parse_ps_rss_kb("not-a-number"), None);
    }
}
