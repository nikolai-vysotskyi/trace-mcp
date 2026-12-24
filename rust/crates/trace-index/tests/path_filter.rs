// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Parity tests for [`trace_index::PathFilter`] and the filter-aware preflight
//! walk against the TypeScript `collectFiles()` stack.

use std::path::Path;
use std::sync::Arc;

use trace_index::{
    check_repo_limits_with_filter_cancel, walk_repo_report, PathFilter, PathFilterConfig,
    RepoLimits, WalkOptions, WalkReport, DEFAULT_IGNORED_DIRS,
};
use trace_testkit::{write_file, TempDir};

fn default_ignored_dirs() -> Vec<String> {
    DEFAULT_IGNORED_DIRS
        .iter()
        .map(|dir| (*dir).to_string())
        .collect()
}

fn filter_options(root: &Path, config: PathFilterConfig) -> (PathFilter, WalkOptions) {
    let filter = PathFilter::new(root, &config);
    let options = WalkOptions {
        filter: Some(Arc::new(filter.clone())),
        ..WalkOptions::default()
    };
    (filter, options)
}

fn walk_names(root: &Path, options: &WalkOptions) -> Vec<String> {
    walk_repo_report(root, options)
        .unwrap()
        .files
        .into_iter()
        .map(|file| file.relative_path)
        .collect()
}

fn preflight(
    root: &Path,
    filter: Option<&PathFilter>,
    limits: RepoLimits,
) -> trace_index::RepoLimitCheck {
    check_repo_limits_with_filter_cancel(
        root,
        &default_ignored_dirs(),
        1024 * 1024,
        limits,
        filter,
        None,
    )
    .unwrap()
}

#[test]
fn container_root_applies_project_include_and_root_gitignore() {
    let tmp = TempDir::new("filter-general");
    let root = tmp.path();
    write_file(root, ".gitignore", "/thewed/\n/noise/\n");
    write_file(root, "app/Http/Controller.php", "<?php class Controller {}");
    write_file(root, "resources/views/home.blade.php", "<h1>home</h1>");
    write_file(root, "routes/web.php", "<?php Route::get('/', 'Home');");
    write_file(root, "scripts/tool.py", "print('tool')\n");
    write_file(root, "README.md", "# docs\n");
    write_file(root, "app/Http/notes.js", "console.log('not included');\n");
    write_file(root, "storage/framework/cache/blob.dat", &"s".repeat(300));
    write_file(
        root,
        "thewed/thewed-laravel/app/Models/User.php",
        "<?php class User {}",
    );
    write_file(root, "noise/package.py", "print('ignored')\n");
    for index in 0..12 {
        write_file(
            root,
            &format!("thewed/thewed-front/pages/page-{index}.vue"),
            &"t".repeat(200),
        );
    }

    let config = PathFilterConfig {
        include: vec![
            "**/*.py".to_string(),
            "app/**/*.php".to_string(),
            "resources/views/**/*.blade.php".to_string(),
            "routes/**/*.php".to_string(),
        ],
        exclude: vec![
            "**/node_modules/**".to_string(),
            "**/storage/**".to_string(),
        ],
        ignore_gitignore: true,
        ..PathFilterConfig::default()
    };
    let filter = PathFilter::new(root, &config);
    let options = WalkOptions {
        filter: Some(Arc::new(filter.clone())),
        ..WalkOptions::default()
    };
    let report: WalkReport = walk_repo_report(root, &options).unwrap();
    let names: Vec<&str> = report
        .files
        .iter()
        .map(|file| file.relative_path.as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "app/Http/Controller.php",
            "resources/views/home.blade.php",
            "routes/web.php",
            "scripts/tool.py",
        ]
    );

    // The giant git-ignored container trees must not trip the preflight caps.
    let limits = RepoLimits {
        max_files: 10,
        max_total_bytes: 500,
    };
    let check = preflight(root, Some(&filter), limits);
    assert!(
        check.breach.is_none(),
        "unexpected breach: {:?}",
        check.breach
    );
    assert_eq!(check.files, report.files.len() as u64);
    assert_eq!(
        check.total_bytes,
        report.files.iter().map(|file| file.size).sum::<u64>()
    );

    // Without the filter the same fixture breaches the total-bytes cap,
    // reproducing the old false quarantine.
    let unfiltered = preflight(root, None, limits);
    assert!(
        unfiltered.breach.is_some(),
        "unfiltered preflight should breach the fixture limits"
    );
}

#[test]
fn multi_root_children_index_despite_container_gitignore() {
    let tmp = TempDir::new("filter-multiroot");
    let root = tmp.path();
    write_file(
        root,
        ".gitignore",
        "/thewed-front/\n/thewed-laravel/\n/thewed-novakit/\n/top100/\n",
    );
    let children = [
        root.join("thewed-front"),
        root.join("thewed-laravel"),
        root.join("thewed-novakit"),
        root.join("top100/child"),
    ];
    write_file(root, "thewed-front/app/pages/index.vue", "<template />");
    write_file(root, "thewed-front/app/main.ts", "export const main = 1;");
    write_file(root, "thewed-front/components/Button.vue", "<template />");
    write_file(root, "thewed-front/other/skip.vue", "<template />");
    write_file(
        root,
        "thewed-laravel/app/Models/User.php",
        "<?php class User {}",
    );
    write_file(
        root,
        "thewed-laravel/routes/web.php",
        "<?php Route::get('/', 'Home');",
    );
    write_file(
        root,
        "thewed-laravel/vendor/pkg/Skip.php",
        "<?php class Skip {}",
    );
    write_file(
        root,
        "thewed-novakit/resources/views/welcome.blade.php",
        "<h1>welcome</h1>",
    );
    write_file(
        root,
        "top100/child/src/keep.ts",
        "export const keep = true;",
    );
    write_file(
        root,
        "top100/other/src/drop.ts",
        "export const drop = true;",
    );
    for index in 0..16 {
        write_file(
            root,
            &format!("thewed-front/unmatched/junk-{index}.txt"),
            &"j".repeat(128),
        );
    }

    let config = PathFilterConfig {
        include: vec![
            "thewed-front/app/**/*.{vue,ts}".to_string(),
            "thewed-front/components/**/*.vue".to_string(),
            "thewed-laravel/app/**/*.php".to_string(),
            "thewed-laravel/routes/**/*.php".to_string(),
            "thewed-novakit/resources/views/**/*.blade.php".to_string(),
            "top100/*/src/**/*.ts".to_string(),
        ],
        exclude: vec![
            "thewed-laravel/**/vendor/**".to_string(),
            "**/vendor/**".to_string(),
        ],
        ignore_gitignore: true,
        children: children
            .iter()
            .map(|child| child.to_string_lossy().into_owned())
            .collect(),
        ..PathFilterConfig::default()
    };
    let filter = PathFilter::new(root, &config);
    let options = WalkOptions {
        filter: Some(Arc::new(filter.clone())),
        ..WalkOptions::default()
    };
    let names = walk_names(root, &options);
    assert_eq!(
        names,
        vec![
            "thewed-front/app/main.ts",
            "thewed-front/app/pages/index.vue",
            "thewed-front/components/Button.vue",
            "thewed-laravel/app/Models/User.php",
            "thewed-laravel/routes/web.php",
            "thewed-novakit/resources/views/welcome.blade.php",
            "top100/child/src/keep.ts",
        ]
    );

    let check = preflight(
        root,
        Some(&filter),
        RepoLimits {
            max_files: 8,
            max_total_bytes: 1024,
        },
    );
    assert!(check.breach.is_none());
    assert_eq!(check.files, 7);
}

#[test]
fn rooted_include_reanchors_to_declared_workspaces() {
    let tmp = TempDir::new("filter-workspace-include");
    let root = tmp.path();
    write_file(root, ".gitignore", "/service/\n");
    let child = root.join("service");
    write_file(root, "app/root.php", "<?php class Root {}");
    write_file(root, "service/app/Child.php", "<?php class Child {}");
    write_file(root, "other/app/Other.php", "<?php class Other {}");
    let config = PathFilterConfig {
        include: vec!["app/**/*.php".to_string()],
        ignore_gitignore: true,
        children: vec![child.to_string_lossy().into_owned()],
        ..PathFilterConfig::default()
    };
    let (_, options) = filter_options(root, config);
    assert_eq!(
        walk_names(root, &options),
        vec!["app/root.php", "service/app/Child.php"]
    );
}

#[test]
fn root_gitignore_precedence_negation_and_root_only_scope() {
    let tmp = TempDir::new("filter-gitignore");
    let root = tmp.path();
    write_file(
        root,
        ".gitignore",
        "# comment\n/skipdir/\n*.tmp\n!important.tmp\nignored/\n!ignored/keep.ts\n",
    );
    write_file(root, "sub/.gitignore", "hidden-by-child.ts\n");
    write_file(root, "skipdir/out.ts", "export const out = 1;");
    write_file(root, "src/a.ts", "export const a = 1;");
    write_file(root, "x.tmp", "x");
    write_file(root, "important.tmp", "keep");
    write_file(root, "ignored/keep.ts", "export const keep = 1;");
    write_file(root, "ignored/other.ts", "export const other = 1;");
    write_file(root, "sub/hidden-by-child.ts", "export const child = 1;");
    let config = PathFilterConfig {
        include: vec!["**/*.{ts,tmp}".to_string()],
        ignore_gitignore: true,
        ..PathFilterConfig::default()
    };
    let (_, options) = filter_options(root, config.clone());
    assert_eq!(
        walk_names(root, &options),
        vec![
            "ignored/keep.ts",
            "important.tmp",
            "src/a.ts",
            "sub/hidden-by-child.ts",
        ]
    );

    let disabled = PathFilterConfig {
        ignore_gitignore: false,
        ..config
    };
    let (_, options) = filter_options(root, disabled);
    let names = walk_names(root, &options);
    assert!(names.contains(&"skipdir/out.ts".to_string()));
    assert!(names.contains(&"ignored/other.ts".to_string()));
    assert!(names.contains(&"x.tmp".to_string()));
}

#[test]
fn traceignore_patterns_directories_negation_and_precedence() {
    let tmp = TempDir::new("filter-traceignore");
    let root = tmp.path();
    write_file(
        root,
        ".traceignore",
        "generated/\n!generated/keep.ts\n*.generated.ts\n!keep.generated.ts\n",
    );
    write_file(root, "generated/keep.ts", "export const k = 1;");
    write_file(root, "generated/x.ts", "export const x = 1;");
    write_file(root, "keep.generated.ts", "export const k = 1;");
    write_file(root, "other.generated.ts", "export const o = 1;");
    write_file(root, "extra/reincluded.ts", "export const r = 1;");
    write_file(root, "extra/drop.ts", "export const d = 1;");
    write_file(root, "custom_cache/z.ts", "export const z = 1;");
    write_file(root, "node_modules/pkg/a.ts", "export const a = 1;");
    write_file(root, "src/a.ts", "export const a = 1;");
    let config = PathFilterConfig {
        include: vec!["**/*.ts".to_string()],
        ignore_directories: vec!["custom_cache".to_string()],
        ignore_patterns: vec!["extra/**".to_string(), "!extra/reincluded.ts".to_string()],
        ignore_gitignore: true,
        ..PathFilterConfig::default()
    };
    let (_, options) = filter_options(root, config);
    assert_eq!(
        walk_names(root, &options),
        vec![
            "extra/reincluded.ts",
            "generated/keep.ts",
            "keep.generated.ts",
            "src/a.ts",
        ]
    );
}

#[test]
fn include_negation_and_deep_fallback_follow_ts_rules() {
    let tmp = TempDir::new("filter-deep-include");
    let root = tmp.path();
    write_file(root, "src/a.ts", "export const a = 1;");
    write_file(root, "src/a.test.ts", "test('a', () => {});");
    write_file(root, "src/b.tsx", "export const B = () => null;");
    let config = PathFilterConfig {
        include: vec!["**/*.{ts,tsx}".to_string(), "!**/*.test.ts".to_string()],
        ignore_gitignore: true,
        ..PathFilterConfig::default()
    };
    let (_, options) = filter_options(root, config);
    assert_eq!(walk_names(root, &options), vec!["src/a.ts", "src/b.tsx"]);

    // Rooted pattern matches at the root: no deep fallback runs.
    let tmp = TempDir::new("filter-deep-rooted");
    let root = tmp.path();
    write_file(root, "src/root.ts", "export const root = 1;");
    write_file(root, "packages/app/src/deep.ts", "export const deep = 1;");
    let config = PathFilterConfig {
        include: vec!["src/**/*.ts".to_string()],
        ignore_gitignore: true,
        ..PathFilterConfig::default()
    };
    let (_filter, options) = filter_options(root, config.clone());
    assert_eq!(walk_names(root, &options), vec!["src/root.ts"]);

    // No rooted match at the root: `**/<rooted>` fallback finds nested code.
    let tmp = TempDir::new("filter-deep-fallback");
    let root = tmp.path();
    write_file(root, "packages/app/src/deep.ts", "export const deep = 1;");
    let (filter, options) = filter_options(root, config);
    assert_eq!(walk_names(root, &options), vec!["packages/app/src/deep.ts"]);
    let check = preflight(
        root,
        Some(&filter),
        RepoLimits {
            max_files: 5,
            max_total_bytes: 1024,
        },
    );
    assert!(check.breach.is_none());
    assert_eq!(check.files, 1);
}

#[test]
fn exclude_negation_prevents_directory_pruning() {
    let tmp = TempDir::new("filter-exclude-negation");
    let root = tmp.path();
    write_file(root, "src/a.ts", "export const a = 1;");
    write_file(root, "generated/drop/b.ts", "export const b = 1;");
    write_file(root, "generated/keep/c.ts", "export const c = 1;");
    write_file(root, "generated/keep/nested/d.ts", "export const d = 1;");
    let config = PathFilterConfig {
        include: vec!["**/*.ts".to_string()],
        exclude: vec!["generated/**".to_string(), "!generated/keep/**".to_string()],
        ..PathFilterConfig::default()
    };
    let (filter, options) = filter_options(root, config);
    assert!(filter.allows_file("generated/keep/c.ts"));
    assert!(!filter.allows_file("generated/drop/b.ts"));
    assert_eq!(
        walk_names(root, &options),
        vec![
            "generated/keep/c.ts",
            "generated/keep/nested/d.ts",
            "src/a.ts",
        ]
    );
    let check = preflight(
        root,
        Some(&filter),
        RepoLimits {
            max_files: 10,
            max_total_bytes: 1024 * 1024,
        },
    );
    assert!(check.breach.is_none());
    assert_eq!(check.files, 3);
}

#[test]
fn exclude_negation_keeps_rooted_probe_descending() {
    let tmp = TempDir::new("filter-exclude-negation-probe");
    let root = tmp.path();
    write_file(root, "src/keep/app.ts", "export const app = 1;");
    write_file(root, "other/app.ts", "export const other = 1;");
    let config = PathFilterConfig {
        include: vec!["src/keep/**/*.ts".to_string()],
        exclude: vec!["src/**".to_string(), "!src/keep/**".to_string()],
        ..PathFilterConfig::default()
    };
    let (_, options) = filter_options(root, config);
    assert!(trace_index::check_rooted_match_at_root(root, &options));
}

#[test]
fn workspace_gitignore_exemption_is_limited_to_child_root_rules() {
    let tmp = TempDir::new("filter-workspace-gitignore-scope");
    let root = tmp.path();
    write_file(
        root,
        ".gitignore",
        "/thewed-front/\n/thewed/\nsecrets/\n*.pem\n",
    );
    let children = [root.join("thewed-front"), root.join("thewed/child")];
    write_file(root, "thewed-front/app/main.ts", "export const main = 1;");
    write_file(
        root,
        "thewed-front/secrets/token.ts",
        "export const token = 1;",
    );
    write_file(root, "thewed-front/keys/private.pem", "secret");
    write_file(root, "thewed/child/app/main.ts", "export const child = 1;");
    write_file(
        root,
        "thewed/child/secrets/token.ts",
        "export const token = 1;",
    );
    write_file(root, "secrets/root.ts", "export const rootSecret = 1;");
    write_file(root, "src/public.ts", "export const pub = 1;");
    let config = PathFilterConfig {
        include: vec!["**/*.{ts,pem}".to_string()],
        ignore_gitignore: true,
        children: children
            .iter()
            .map(|child| child.to_string_lossy().into_owned())
            .collect(),
        ..PathFilterConfig::default()
    };
    let (filter, options) = filter_options(root, config);
    let mut names = walk_names(root, &options);
    names.sort();
    assert_eq!(
        names,
        vec![
            "src/public.ts",
            "thewed-front/app/main.ts",
            "thewed/child/app/main.ts",
        ]
    );
    let check = preflight(
        root,
        Some(&filter),
        RepoLimits {
            max_files: 3,
            max_total_bytes: 1024,
        },
    );
    assert!(check.breach.is_none());
    assert_eq!(check.files, 3);
}

#[test]
fn descendant_exclude_still_applies_inside_declared_child() {
    let tmp = TempDir::new("filter-descendant-in-child");
    let root = tmp.path();
    write_file(root, "packages/a/src/keep.ts", "export const keep = 1;");
    write_file(root, "packages/a/sub/owned.ts", "export const owned = 1;");
    let config = PathFilterConfig {
        include: vec!["**/*.ts".to_string()],
        ignore_gitignore: true,
        children: vec![root.join("packages/a").to_string_lossy().into_owned()],
        descendant_exclude: vec!["packages/a/sub/**".to_string()],
        ..PathFilterConfig::default()
    };
    let (filter, options) = filter_options(root, config);
    assert_eq!(walk_names(root, &options), vec!["packages/a/src/keep.ts"]);
    let check = preflight(
        root,
        Some(&filter),
        RepoLimits {
            max_files: 1,
            max_total_bytes: 1024,
        },
    );
    assert!(check.breach.is_none());
    assert_eq!(check.files, 1);
}
