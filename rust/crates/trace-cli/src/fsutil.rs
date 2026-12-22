// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Small filesystem helpers shared by the client-config and launcher modules.
//!
//! Mirrors the TypeScript `atomicWriteString` contract: write to a per-process
//! temporary file in the destination directory, fsync, then rename onto the
//! target. Symlinks at the target are rejected (`lstat`, not `stat`) so a
//! planted link cannot redirect a control-plane write. Existing permissions
//! are preserved on rewrite unless an explicit mode is supplied.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Read a UTF-8 file, returning `None` for a missing file (other I/O errors
/// propagate). Mirrors `readIfExists` in `src/utils/safe-fs.ts`.
pub fn read_if_exists(path: &Path) -> io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(content) => Ok(Some(content)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// `lstat`-based symlink check (does not follow the link).
pub fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
}

/// Create `dir` (recursively). On Unix apply `mode` when the directory is
/// newly created, matching the 0700 state-dir convention.
pub fn ensure_dir(dir: &Path, mode: Option<u32>) -> io::Result<()> {
    if dir.exists() {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    if let Some(mode) = mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = mode;
    Ok(())
}

fn tmp_suffix() -> String {
    let n = TMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{}-{}-{n}-{nanos}", std::process::id(), rand_hex(6))
}

/// Cheap non-cryptographic hex suffix for temp names (uniqueness, not secrecy).
fn rand_hex(bytes: usize) -> String {
    let mut state = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
        ^ (TMP_COUNTER
            .load(Ordering::SeqCst)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut out = String::with_capacity(bytes * 2);
    for _ in 0..bytes {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        let byte = (state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 56) as u8;
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Atomic UTF-8 write with optional symlink rejection and mode.
///
/// `reject_symlinks` defaults to true at call sites (we expose the parameter so
/// launcher shim installs can document their choice). A trailing newline is
/// added by the caller where TS `atomicWriteString` would add one; this helper
/// writes bytes verbatim.
pub fn atomic_write_string(
    target: &Path,
    payload: &str,
    mode: Option<u32>,
    reject_symlinks: bool,
) -> io::Result<()> {
    let dir = target.parent().unwrap_or_else(|| Path::new("."));
    if !dir.as_os_str().is_empty() {
        ensure_dir(dir, None)?;
    }
    let existing = fs::symlink_metadata(target).ok();
    if reject_symlinks {
        if let Some(meta) = existing.as_ref() {
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "atomic-write: refusing to overwrite symlink at {}",
                        target.display()
                    ),
                ));
            }
        }
    }
    // Preserve existing permissions on rewrite when no explicit mode given.
    let effective_mode = mode.or_else(|| {
        existing.as_ref().and_then(|meta| {
            if meta.is_file() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    Some(meta.permissions().mode() & 0o777)
                }
                #[cfg(not(unix))]
                {
                    None
                }
            } else {
                None
            }
        })
    });
    let base = target
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    let tmp = dir.join(format!(".{base}.tmp.{}", tmp_suffix()));
    let result = (|| -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if let Some(mode) = effective_mode {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(mode);
        }
        let mut file: File = options.open(&tmp)?;
        file.write_all(payload.as_bytes())?;
        let _ = file.sync_all();
        drop(file);
        #[cfg(unix)]
        if let Some(mode) = effective_mode {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
        }
        fs::rename(&tmp, target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Atomic write of a JSON value pretty-printed with two-space indentation and
/// a trailing newline (matching `atomicWriteJson`).
pub fn atomic_write_json<T: serde::Serialize>(
    target: &Path,
    value: &T,
    mode: Option<u32>,
    reject_symlinks: bool,
) -> io::Result<()> {
    let rendered = serde_json::to_string_pretty(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    atomic_write_string(target, &format!("{rendered}\n"), mode, reject_symlinks)
}

/// Canonical hex SHA-256 of a byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Path -> platform-native string (matches Node `path.join` output).
pub fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Lexically normalised absolute path rendered with forward slashes, for
/// platform-stable comparisons (launcher legacy/target equality, ownership).
pub fn normalize_for_compare(path: &Path) -> String {
    let abs = trace_core::normalize_abs(path);
    let text = abs.to_string_lossy().replace('\\', "/");
    // Normalise Windows drive letters to lowercase for comparisons.
    if text.len() >= 2 && text.as_bytes()[1] == b':' {
        let mut chars = text.chars();
        let first = chars
            .next()
            .map(|c| c.to_ascii_lowercase())
            .unwrap_or_default();
        format!("{first}{}", chars.as_str())
    } else {
        text
    }
}
