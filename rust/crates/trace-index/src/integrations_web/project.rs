// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Project-level detection context for the web framework plugins.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct ProjectInfo {
    pub root: PathBuf,
    /// `package.json` dependencies + devDependencies (name → version).
    pub deps: HashMap<String, String>,
    /// `package.json` dependencies only (name → version).
    pub runtime_deps: HashMap<String, String>,
    pub composer_require: HashSet<String>,
    pub root_entries: HashSet<String>,
}

impl ProjectInfo {
    pub fn load(root: &Path) -> Self {
        let mut deps = HashMap::new();
        let mut runtime_deps = HashMap::new();
        if let Ok(raw) = fs::read_to_string(root.join("package.json")) {
            if let Ok(pkg) = serde_json::from_str::<serde_json::Value>(&raw) {
                for key in ["dependencies", "devDependencies"] {
                    if let Some(obj) = pkg.get(key).and_then(|v| v.as_object()) {
                        for (name, version) in obj {
                            let version = version.as_str().unwrap_or("").to_string();
                            if key == "dependencies" {
                                runtime_deps.insert(name.clone(), version.clone());
                            }
                            deps.insert(name.clone(), version);
                        }
                    }
                }
            }
        }
        let mut composer_require = HashSet::new();
        if let Ok(raw) = fs::read_to_string(root.join("composer.json")) {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw) {
                if let Some(obj) = json.get("require").and_then(|v| v.as_object()) {
                    for (name, _) in obj {
                        composer_require.insert(name.clone());
                    }
                }
            }
        }
        let mut root_entries = HashSet::new();
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    root_entries.insert(name.to_string());
                }
            }
        }
        Self {
            root: root.to_path_buf(),
            deps,
            runtime_deps,
            composer_require,
            root_entries,
        }
    }

    pub fn dep(&self, name: &str) -> bool {
        self.deps.contains_key(name)
    }

    pub fn any_dep(&self, names: &[&str]) -> bool {
        names.iter().any(|n| self.deps.contains_key(*n))
    }

    pub fn any_runtime_dep(&self, names: &[&str]) -> bool {
        names.iter().any(|n| self.runtime_deps.contains_key(*n))
    }

    pub fn dep_version(&self, name: &str) -> Option<&str> {
        self.deps.get(name).map(|s| s.as_str())
    }

    pub fn exists(&self, rel: &str) -> bool {
        self.root.join(rel).exists()
    }

    fn is_dir(&self, rel: &str) -> bool {
        self.root.join(rel).is_dir()
    }

    /// Bounded `.vue` source existence check (ignoring deps/build/test dirs),
    /// mirroring `hasVueSourceFile` in the Vue framework plugin.
    pub fn has_vue_source_file(&self) -> bool {
        const IGNORED: &[&str] = &[
            "node_modules",
            ".git",
            "dist",
            "build",
            "out",
            ".next",
            ".nuxt",
            ".output",
            "coverage",
            ".cache",
            "vendor",
            "tests",
            "__tests__",
            "test",
            "__fixtures__",
            "fixtures",
        ];
        fn walk(dir: &Path, depth: usize, visited: &mut usize) -> bool {
            if depth > 6 || *visited >= 5000 {
                return false;
            }
            let Ok(entries) = fs::read_dir(dir) else {
                return false;
            };
            for entry in entries.flatten() {
                if *visited >= 5000 {
                    return false;
                }
                *visited += 1;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let path = entry.path();
                if path.is_dir() {
                    if name.starts_with('.') && name != "." {
                        continue;
                    }
                    if IGNORED.contains(&name.as_ref()) {
                        continue;
                    }
                    if walk(&path, depth + 1, visited) {
                        return true;
                    }
                } else if name.ends_with(".vue") {
                    return true;
                }
            }
            false
        }
        let mut visited = 0usize;
        walk(&self.root, 0, &mut visited)
    }

    pub fn has_nova_components_dir(&self) -> bool {
        self.is_dir("nova-components")
    }

    pub fn has_top_level_graphql(&self) -> bool {
        self.root_entries
            .iter()
            .any(|f| f.ends_with(".graphql") || f.ends_with(".gql"))
    }

    pub fn has_prisma_schema(&self) -> bool {
        self.exists("prisma/schema.prisma") || self.exists("schema.prisma")
    }
}
