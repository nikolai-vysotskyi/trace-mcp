// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Reusable per-thread scratch buffers for import resolution.
//!
//! A resolver pass resolves many imports sequentially and previously built
//! candidate paths and lowercased language names with fresh `String`
//! allocations on every probe. The buffers here are cleared and reused across
//! calls on the same thread, then capped after each call so a single huge
//! path cannot pin an unbounded allocation for the thread's lifetime.
//!
//! These buffers hold no cached resolution state: they are scratch space
//! only, so sharing them per thread cannot leak results between projects or
//! stale file sets. Cross-call indexes live in [`super::ResolverContext`].

use std::cell::RefCell;

/// Retained capacity per scratch buffer after a resolver call. Paths longer
/// than this are still handled; the buffer is just shrunk back afterwards.
const SCRATCH_RETAIN_CAPACITY: usize = 4096;
/// Retained segment-boundary entries per scratch state (Python module paths).
const SCRATCH_RETAIN_SEGMENTS: usize = 256;

pub(crate) struct Scratch {
    /// Raw joined path before normalization (e.g. directory + specifier).
    pub(crate) raw: String,
    /// Normalized repo-relative path buffer.
    pub(crate) path: String,
    /// Candidate path buffer for extension probing and file lookups.
    pub(crate) candidate: String,
    /// Reusable text buffer for specifier substitutions.
    pub(crate) text: String,
    /// Start offsets of `/`-joined raw segments for safe segment popping.
    pub(crate) boundaries: Vec<usize>,
}

impl Scratch {
    const fn new() -> Self {
        Self {
            raw: String::new(),
            path: String::new(),
            candidate: String::new(),
            text: String::new(),
            boundaries: Vec::new(),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.raw.clear();
        self.path.clear();
        self.candidate.clear();
        self.text.clear();
        self.boundaries.clear();
    }

    fn shrink(&mut self) {
        for buf in [
            &mut self.raw,
            &mut self.path,
            &mut self.candidate,
            &mut self.text,
        ] {
            buf.clear();
            if buf.capacity() > SCRATCH_RETAIN_CAPACITY {
                buf.shrink_to(SCRATCH_RETAIN_CAPACITY);
            }
        }
        self.boundaries.clear();
        if self.boundaries.capacity() > SCRATCH_RETAIN_SEGMENTS {
            self.boundaries.shrink_to(SCRATCH_RETAIN_SEGMENTS);
        }
    }
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = const { RefCell::new(Scratch::new()) };
}

/// Run `f` with this thread's reusable scratch buffers. The buffers are
/// cleared before and capped after the call; resolvers never re-enter this
/// function while a borrow is held.
pub(crate) fn with_scratch<R>(f: impl FnOnce(&mut Scratch) -> R) -> R {
    SCRATCH.with(|cell| {
        let mut scratch = cell.borrow_mut();
        scratch.clear();
        let result = f(&mut scratch);
        scratch.shrink();
        result
    })
}

/// Push `text` onto an already normalized repo-relative path buffer,
/// resolving `/` separators, `.` and `..` exactly like
/// [`super::ts_js::normalize_relative_path`]. Returns `false` when the path
/// escapes above the repository root.
pub(crate) fn normalize_push(buf: &mut String, text: &str) -> bool {
    for segment in text.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if buf.is_empty() {
                    return false;
                }
                match buf.rfind('/') {
                    Some(index) => buf.truncate(index),
                    None => buf.clear(),
                }
            }
            other => {
                if !buf.is_empty() {
                    buf.push('/');
                }
                buf.push_str(other);
            }
        }
    }
    true
}

/// Normalize `text` into `buf`, clearing `buf` first.
pub(crate) fn normalize_into(buf: &mut String, text: &str) -> bool {
    buf.clear();
    normalize_push(buf, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn norm(input: &str) -> Option<String> {
        let mut buf = String::new();
        normalize_into(&mut buf, input).then_some(buf)
    }

    #[test]
    fn normalize_matches_original_segment_semantics() {
        assert_eq!(norm("src/utils/../auth").as_deref(), Some("src/auth"));
        assert_eq!(norm("./src/./a.ts").as_deref(), Some("src/a.ts"));
        assert_eq!(norm("../escape"), None);
        assert_eq!(norm("a/../../b"), None);
        assert_eq!(norm("a/..").as_deref(), Some(""));
        assert_eq!(norm("/").as_deref(), Some(""));
        assert_eq!(norm("").as_deref(), Some(""));
        assert_eq!(norm("//a//b//").as_deref(), Some("a/b"));
    }

    #[test]
    fn normalize_push_concatenates_like_a_slash_join() {
        let mut buf = String::new();
        assert!(normalize_push(&mut buf, "src/app"));
        assert!(normalize_push(&mut buf, "../lib/util.js"));
        assert_eq!(buf, "src/lib/util.js");

        buf.clear();
        assert!(normalize_push(&mut buf, ""));
        assert!(normalize_push(&mut buf, "./a"));
        assert_eq!(buf, "a");

        buf.clear();
        assert!(normalize_push(&mut buf, "a/b"));
        assert!(!normalize_push(&mut buf, "../../../escape"));
    }

    #[test]
    fn scratch_reuses_buffers_and_caps_retained_capacity() {
        let small = with_scratch(|scratch| {
            scratch.path.push_str("src/auth.ts");
            scratch.path.capacity()
        });
        // A huge probe must not pin its allocation for the thread's lifetime.
        let (grown, shrunk) = with_scratch(|scratch| {
            scratch.path.push_str(&"x/".repeat(50_000));
            scratch.boundaries.extend(0..10_000);
            let grown = scratch.path.capacity();
            (grown, grown)
        });
        assert!(grown > SCRATCH_RETAIN_CAPACITY * 4);
        let after = with_scratch(|scratch| {
            assert!(scratch.path.is_empty());
            assert!(scratch.raw.is_empty());
            assert!(scratch.candidate.is_empty());
            assert!(scratch.text.is_empty());
            assert!(scratch.boundaries.is_empty());
            (
                scratch.path.capacity(),
                scratch.raw.capacity(),
                scratch.candidate.capacity(),
                scratch.text.capacity(),
                scratch.boundaries.capacity(),
            )
        });
        assert!(
            after.0 <= SCRATCH_RETAIN_CAPACITY && after.0 < shrunk,
            "path capacity should shrink back: {after:?}, grew to {shrunk}"
        );
        assert!(after.1 <= SCRATCH_RETAIN_CAPACITY);
        assert!(after.2 <= SCRATCH_RETAIN_CAPACITY);
        assert!(after.3 <= SCRATCH_RETAIN_CAPACITY);
        assert!(after.4 <= SCRATCH_RETAIN_SEGMENTS);
        // Normal paths still reuse the retained buffers without reallocation.
        let reused = with_scratch(|scratch| {
            scratch.path.push_str("src/auth.ts");
            scratch.path.capacity()
        });
        assert!(reused >= small.min(SCRATCH_RETAIN_CAPACITY));
    }
}
