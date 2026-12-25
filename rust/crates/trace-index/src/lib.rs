// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Indexing pipeline for trace-mcp: deterministic walker, parser dispatch,
//! SQLite persistence and AST-level edge resolution.

pub mod filter;
pub mod integrations;
pub mod integrations_backend;
pub mod integrations_web;
pub mod pipeline;
pub mod resolvers;
pub mod walk;

pub use filter::{PathFilter, PathFilterConfig};
pub use integrations::ProjectIntegrations;
pub use pipeline::{
    index_paths, index_project, index_repository, resolve_edges, IndexOptions, IndexReport,
    PendingFile, ResolveOutcome,
};
pub use walk::{
    check_repo_limits, check_repo_limits_with_cancel, check_repo_limits_with_filter_cancel,
    check_repo_limits_with_filter_policy_cancel, check_rooted_match_at_root, walk_repo,
    walk_repo_report, CancelToken, LimitBreach, LimitKind, LimitWarning, RepoLimitCheck,
    RepoLimitPolicy, RepoLimits, WalkOptions, WalkReport, WalkedFile, DEFAULT_IGNORED_DIRS,
    DEFAULT_MAX_FILES, DEFAULT_MAX_FILE_BYTES, DEFAULT_MAX_TOTAL_BYTES, HARD_MAX_FILES,
    HARD_MAX_TOTAL_BYTES,
};
