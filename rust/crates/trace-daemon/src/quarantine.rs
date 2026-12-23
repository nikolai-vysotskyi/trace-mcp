// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Persisted quarantine for project roots the daemon must not auto-load.
//!
//! `<data_dir>/quarantine.json` records two classes of roots:
//!
//! - `oversized`: a root whose preflight walk exceeded `security.max_files`
//!   or the total-bytes cap (or that failed loading in a way that must not
//!   retry on every boot). It stays quarantined until an explicit
//!   `POST /api/projects` / `POST /api/projects/reindex` clears it.
//! - `heap_pressure`: roots that were resident/indexing when the daemon shut
//!   down under heap pressure. The next startup excludes them from eager
//!   load. A normal (non-pressure) shutdown clears these entries, matching
//!   "normal restarts reset cooldown".
//!
//! Writes are atomic (temp file + rename) so a crash mid-write never leaves a
//! corrupt quarantine that would let an offender load again.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use trace_core::normalize_abs;

use crate::registry::same_path;
use crate::time::iso8601_now;

fn default_version() -> u32 {
    1
}

/// Why a root is quarantined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuarantineReason {
    Oversized,
    HeapPressure,
}

impl QuarantineReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Oversized => "oversized",
            Self::HeapPressure => "heap_pressure",
        }
    }
}

/// One quarantined root row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuarantineEntry {
    pub root: String,
    pub reason: QuarantineReason,
    pub message: String,
    #[serde(rename = "quarantinedAt")]
    pub quarantined_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct QuarantineFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, QuarantineEntry>,
}

impl Default for QuarantineFile {
    fn default() -> Self {
        Self {
            version: 1,
            entries: BTreeMap::new(),
        }
    }
}

/// In-process handle for `<data_dir>/quarantine.json`.
pub struct QuarantineStore {
    path: PathBuf,
    inner: Mutex<BTreeMap<String, QuarantineEntry>>,
}

impl QuarantineStore {
    /// Load the persisted quarantine. A missing or corrupt file reads empty.
    pub fn load(data_dir: &Path) -> Self {
        let path = normalize_abs(data_dir).join("quarantine.json");
        let entries = read_entries(&path);
        Self {
            path,
            inner: Mutex::new(entries),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Entry for `root` (exact or `/private` alias match).
    pub fn get(&self, root: &str) -> Option<QuarantineEntry> {
        let key = normalize_abs(Path::new(root))
            .to_string_lossy()
            .into_owned();
        let guard = self.lock();
        if let Some(entry) = guard.get(&key) {
            return Some(entry.clone());
        }
        guard
            .values()
            .find(|entry| same_path(&entry.root, &key))
            .cloned()
    }

    pub fn contains(&self, root: &str) -> bool {
        self.get(root).is_some()
    }

    pub fn entries(&self) -> Vec<QuarantineEntry> {
        self.lock().values().cloned().collect()
    }

    pub fn roots(&self) -> Vec<String> {
        self.lock()
            .values()
            .map(|entry| entry.root.clone())
            .collect()
    }

    /// Record `root` as quarantined and persist. Overwrites an existing entry
    /// for the same root (e.g. a heap-pressure cooldown that later hit a
    /// limit breach).
    pub fn quarantine(
        &self,
        root: &str,
        reason: QuarantineReason,
        message: impl Into<String>,
    ) -> QuarantineEntry {
        let key = normalize_abs(Path::new(root))
            .to_string_lossy()
            .into_owned();
        let entry = QuarantineEntry {
            root: key.clone(),
            reason,
            message: message.into(),
            quarantined_at: iso8601_now(),
        };
        let mut guard = self.lock();
        let previous = guard.insert(key, entry.clone());
        if let Err(err) = self.save_locked(&guard) {
            eprintln!(
                "trace-daemon: failed to persist quarantine for {}: {err}",
                entry.root
            );
            if let Some(previous) = previous {
                guard.insert(entry.root.clone(), previous);
            } else {
                guard.remove(&entry.root);
            }
            return entry;
        }
        entry
    }

    /// Clear quarantine for one root (explicit reindex/add or removal).
    /// Returns true when an entry was removed.
    pub fn clear(&self, root: &str) -> bool {
        let key = normalize_abs(Path::new(root))
            .to_string_lossy()
            .into_owned();
        let mut guard = self.lock();
        let lookup = guard.get(&key).map(|_| key.clone()).or_else(|| {
            guard
                .iter()
                .find(|(_, entry)| same_path(&entry.root, &key))
                .map(|(k, _)| k.clone())
        });
        let Some(key) = lookup else {
            return false;
        };
        let Some(previous) = guard.remove(&key) else {
            return false;
        };
        if let Err(err) = self.save_locked(&guard) {
            eprintln!("trace-daemon: failed to persist quarantine clear: {err}");
            guard.insert(key, previous);
            return false;
        }
        true
    }

    /// Clear every entry with `reason`. Returns how many were removed.
    pub fn clear_reason(&self, reason: QuarantineReason) -> usize {
        let mut guard = self.lock();
        let keys: Vec<String> = guard
            .iter()
            .filter(|(_, entry)| entry.reason == reason)
            .map(|(key, _)| key.clone())
            .collect();
        if keys.is_empty() {
            return 0;
        }
        let removed: Vec<(String, QuarantineEntry)> = keys
            .iter()
            .filter_map(|key| guard.remove(key).map(|entry| (key.clone(), entry)))
            .collect();
        if let Err(err) = self.save_locked(&guard) {
            eprintln!("trace-daemon: failed to persist quarantine reset: {err}");
            for (key, entry) in removed {
                guard.insert(key, entry);
            }
            return 0;
        }
        keys.len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, QuarantineEntry>> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save_locked(&self, entries: &BTreeMap<String, QuarantineEntry>) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = QuarantineFile {
            version: 1,
            entries: entries.clone(),
        };
        let rendered = serde_json::to_string_pretty(&file).map_err(std::io::Error::other)?;
        let tmp = self.path.with_file_name(format!(
            ".quarantine.json.tmp.{}.{}",
            std::process::id(),
            uuid_suffix()
        ));
        fs::write(&tmp, format!("{rendered}\n"))?;
        match fs::rename(&tmp, &self.path) {
            Ok(()) => Ok(()),
            Err(first) => {
                // Windows cannot rename over an existing file.
                if fs::remove_file(&self.path).is_ok() && fs::rename(&tmp, &self.path).is_ok() {
                    Ok(())
                } else {
                    let _ = fs::remove_file(&tmp);
                    Err(first)
                }
            }
        }
    }
}

fn uuid_suffix() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{nanos}")
}

fn read_entries(path: &Path) -> BTreeMap<String, QuarantineEntry> {
    let Ok(raw) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    match serde_json::from_str::<QuarantineFile>(&raw) {
        Ok(file) if file.version == 1 => file.entries,
        Ok(_) => {
            eprintln!(
                "trace-daemon: ignoring quarantine file with unknown version: {}",
                path.display()
            );
            BTreeMap::new()
        }
        Err(err) => {
            eprintln!(
                "trace-daemon: ignoring corrupt quarantine file {}: {err}",
                path.display()
            );
            BTreeMap::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quarantine_persists_clears_and_resets_by_reason() {
        let tmp = trace_testkit::TempDir::new("quarantine");
        let data = tmp.path().join("data");
        let store = QuarantineStore::load(&data);
        assert!(!store.contains("/work/a"));

        store.quarantine(
            "/work/a",
            QuarantineReason::Oversized,
            "file count exceeds security.max_files",
        );
        store.quarantine(
            "/work/b",
            QuarantineReason::HeapPressure,
            "loaded at heap-pressure restart",
        );
        assert!(store.path().is_file());
        assert_eq!(store.entries().len(), 2);

        // Reload persists both entries and their reasons.
        let reloaded = QuarantineStore::load(&data);
        assert_eq!(
            reloaded.get("/work/a").map(|e| e.reason),
            Some(QuarantineReason::Oversized)
        );
        assert_eq!(
            reloaded.get("/work/b").map(|e| e.reason),
            Some(QuarantineReason::HeapPressure)
        );

        // A normal restart resets heap-pressure cooldowns only.
        assert_eq!(reloaded.clear_reason(QuarantineReason::HeapPressure), 1);
        assert!(reloaded.contains("/work/a"));
        assert!(!reloaded.contains("/work/b"));

        // Explicit add/reindex clears one root.
        assert!(reloaded.clear("/work/a"));
        assert!(!reloaded.clear("/work/a"));
        assert!(QuarantineStore::load(&data).entries().is_empty());
    }

    #[test]
    fn corrupt_quarantine_reads_empty_instead_of_aborting_boot() {
        let tmp = trace_testkit::TempDir::new("quarantine-corrupt");
        let data = tmp.path().join("data");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("quarantine.json"), "{ not json").unwrap();
        let store = QuarantineStore::load(&data);
        assert!(store.entries().is_empty());
        // Can still persist a fresh entry over the corrupt file.
        store.quarantine("/work/a", QuarantineReason::Oversized, "too many files");
        assert!(QuarantineStore::load(&data).contains("/work/a"));
    }
}
