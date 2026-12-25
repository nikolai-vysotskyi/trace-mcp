// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Missing project root policy (mirrors `src/missing-root.ts`).
//!
//! A registered root whose directory no longer exists is pruned at daemon
//! startup and on project-list requests. One safety exception: a root whose
//! nearest existing ancestor is a mount point (or whose `/Volumes/<name>`,
//! `/media/<name>`, `/mnt/<name>`, `/run/media/<user>/<name>` volume is
//! absent) is preserved, because the drive may simply be unmounted.

use std::path::{Path, PathBuf};

use trace_core::normalize_abs;

/// Parent directories that hold mountable volumes on macOS and Linux.
const VOLUME_PARENT_DIRS: &[&str] = &["/Volumes", "/media", "/mnt", "/run/media"];

/// True when `root` does not exist and may safely be removed from the
/// registry (it is not on a volume that is currently unmounted).
pub fn is_prunable_missing_root(root: &str) -> bool {
    let abs = normalize_abs(Path::new(root));
    if abs.exists() {
        return false;
    }
    !is_on_unmounted_volume(&abs)
}

fn is_on_unmounted_volume(abs: &Path) -> bool {
    // Windows: a drive letter whose root does not resolve is not mounted.
    #[cfg(windows)]
    {
        use std::path::Component;
        if let Some(Component::Prefix(prefix)) = abs.components().next() {
            let drive = format!("{}\\", prefix.as_os_str().to_string_lossy());
            if !Path::new(&drive).exists() {
                return true;
            }
        }
    }

    // Unix volume parents: `/Volumes/MyDrive/...` where the volume directory
    // is absent. Checked by path shape so it behaves the same on machines
    // where the parent directory does not exist at all.
    for parent in VOLUME_PARENT_DIRS {
        let parent_path = Path::new(parent);
        if abs != parent_path && !abs.starts_with(parent_path) {
            continue;
        }
        let Ok(rel) = abs.strip_prefix(parent_path) else {
            return true;
        };
        let parts: Vec<&std::ffi::OsStr> = rel.iter().collect();
        if parts.is_empty() {
            return true;
        }
        // Linux removable media lives at `/run/media/<user>/<volume>`.
        let depth = if *parent == "/run/media" { 2 } else { 1 };
        if parts.len() < depth {
            return true;
        }
        let mut volume = PathBuf::from(parent);
        for part in &parts[..depth] {
            volume.push(part);
        }
        if !volume.exists() {
            return true;
        }
        // Volume is mounted: fall through so the mount-point check below can
        // still protect a project missing under a mount-point root.
        break;
    }

    // Arbitrary mount points: walk up to the nearest existing ancestor and
    // treat a mount point root (stat device differs from its parent) as
    // protected.
    let mut nearest = abs.to_path_buf();
    while !nearest.exists() {
        match nearest.parent() {
            Some(parent) if parent != nearest.as_path() => nearest = parent.to_path_buf(),
            _ => break,
        }
    }
    if nearest == abs || nearest.parent().is_none() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let Some(parent) = nearest.parent() {
            if let (Ok(nearest_meta), Ok(parent_meta)) =
                (std::fs::metadata(&nearest), std::fs::metadata(parent))
            {
                if nearest_meta.dev() != parent_meta.dev() {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_root_is_not_prunable() {
        let tmp = trace_testkit::TempDir::new("missing-root-live");
        let root = tmp.path().to_string_lossy().into_owned();
        assert!(!is_prunable_missing_root(&root));
    }

    #[test]
    fn missing_ordinary_root_is_prunable() {
        let tmp = trace_testkit::TempDir::new("missing-root-gone");
        let gone = tmp.path().join("container").join("nested").join("project");
        assert!(!gone.exists());
        assert!(is_prunable_missing_root(&gone.to_string_lossy()));
    }

    #[test]
    fn missing_root_on_unmounted_volume_is_preserved() {
        let volume = format!(
            "/Volumes/trace-mcp-missing-root-test-{}-{}",
            std::process::id(),
            crate::time::now_ms()
        );
        if Path::new(&volume).exists() {
            return;
        }
        let root = format!("{volume}/repo");
        assert!(!is_prunable_missing_root(&root));
    }
}
