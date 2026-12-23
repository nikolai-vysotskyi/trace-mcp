// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! `generate_sbom` — port of `src/tools/project/sbom.ts`.

#![allow(clippy::regex_creation_in_loops)]

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use regex::Regex;
use serde_json::{json, Map, Value};

use trace_core::{Result, TraceError};

use crate::tools::{Tool, ToolContext};

use super::helpers::*;
use super::schemas;

#[derive(Debug, Clone)]
struct Component {
    name: String,
    version: String,
    ecosystem: &'static str,
    license: Option<String>,
    direct: bool,
    resolved: Option<String>,
}

impl Component {
    fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("name".into(), json!(self.name));
        map.insert("version".into(), json!(self.version));
        map.insert("ecosystem".into(), json!(self.ecosystem));
        if let Some(l) = &self.license {
            map.insert("license".into(), json!(l));
        }
        map.insert("direct".into(), json!(self.direct));
        if let Some(r) = &self.resolved {
            map.insert("resolved".into(), json!(r));
        }
        Value::Object(map)
    }
}

const COPYLEFT_LICENSES: &[&str] = &[
    "GPL-2.0",
    "GPL-2.0-only",
    "GPL-2.0-or-later",
    "GPL-3.0",
    "GPL-3.0-only",
    "GPL-3.0-or-later",
    "AGPL-3.0",
    "AGPL-3.0-only",
    "AGPL-3.0-or-later",
    "LGPL-2.1",
    "LGPL-2.1-only",
    "LGPL-2.1-or-later",
    "LGPL-3.0",
    "LGPL-3.0-only",
    "LGPL-3.0-or-later",
    "SSPL-1.0",
    "EUPL-1.2",
];

fn read_json(path: &Path) -> Option<Value> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn read_lines(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .map(|s| s.split('\n').map(String::from).collect())
        .unwrap_or_default()
}

fn json_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn parse_npm(root: &Path, include_dev: bool, include_transitive: bool) -> Vec<Component> {
    let Some(pkg) = read_json(&root.join("package.json")) else {
        return Vec::new();
    };
    let Some(obj) = pkg.as_object() else {
        return Vec::new();
    };
    let deps = obj
        .get("dependencies")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let dev_deps = if include_dev {
        obj.get("devDependencies")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default()
    } else {
        serde_json::Map::new()
    };
    let mut direct_names: HashSet<String> = HashSet::new();
    for k in deps.keys().chain(dev_deps.keys()) {
        direct_names.insert(k.clone());
    }
    let lock = read_json(&root.join("package-lock.json"));
    let mut components = Vec::new();
    if let Some(lock) = lock.filter(|_| include_transitive) {
        let packages = lock
            .get("packages")
            .and_then(Value::as_object)
            .or_else(|| lock.get("dependencies").and_then(Value::as_object));
        if let Some(packages) = packages {
            for (key, info) in packages {
                if key.is_empty() {
                    continue;
                }
                let name = key
                    .rsplit("node_modules/")
                    .next()
                    .unwrap_or(key)
                    .to_string();
                if name.is_empty() {
                    continue;
                }
                let version = info.get("version").map(json_to_string).unwrap_or_default();
                let license = info
                    .get("license")
                    .filter(|v| !v.is_null())
                    .map(json_to_string);
                let is_dev = info.get("dev").and_then(Value::as_bool) == Some(true);
                if is_dev && !include_dev {
                    continue;
                }
                let resolved = info
                    .get("resolved")
                    .and_then(Value::as_str)
                    .map(String::from);
                components.push(Component {
                    name: name.clone(),
                    version,
                    ecosystem: "npm",
                    license,
                    direct: direct_names.contains(&name),
                    resolved,
                });
            }
        }
    } else {
        let mut merged: Vec<(String, String)> = Vec::new();
        for (k, v) in deps.iter().chain(dev_deps.iter()) {
            merged.push((k.clone(), json_to_string(v)));
        }
        for (name, ver) in merged {
            components.push(Component {
                name,
                version: ver
                    .trim_start_matches(['^', '~', '>', '=', '<'])
                    .to_string(),
                ecosystem: "npm",
                license: None,
                direct: true,
                resolved: None,
            });
        }
    }
    components
}

fn parse_composer(root: &Path, include_dev: bool, include_transitive: bool) -> Vec<Component> {
    let manifest = read_json(&root.join("composer.json"));
    let mut direct_names: HashSet<String> = HashSet::new();
    if let Some(m) = &manifest {
        let req = m
            .get("require")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let req_dev = if include_dev {
            m.get("require-dev")
                .and_then(Value::as_object)
                .cloned()
                .unwrap_or_default()
        } else {
            serde_json::Map::new()
        };
        for name in req.keys().chain(req_dev.keys()) {
            if !name.starts_with("php") && !name.starts_with("ext-") {
                direct_names.insert(name.clone());
            }
        }
    }
    let Some(lock) = read_json(&root.join("composer.lock")) else {
        let mut names: Vec<String> = direct_names.into_iter().collect();
        names.sort();
        return names
            .into_iter()
            .map(|name| Component {
                name,
                version: String::new(),
                ecosystem: "composer",
                license: None,
                direct: true,
                resolved: None,
            })
            .collect();
    };
    let mut components = Vec::new();
    let mut packages: Vec<&Value> = lock
        .get("packages")
        .and_then(Value::as_array)
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    if include_dev {
        if let Some(dev) = lock.get("packages-dev").and_then(Value::as_array) {
            packages.extend(dev.iter());
        }
    }
    for pkg in packages {
        let name = pkg
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            continue;
        }
        if !include_transitive && !direct_names.contains(&name) {
            continue;
        }
        let license = pkg.get("license").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join(" OR ")
        });
        components.push(Component {
            name: name.clone(),
            version: pkg.get("version").map(json_to_string).unwrap_or_default(),
            ecosystem: "composer",
            license,
            direct: direct_names.contains(&name),
            resolved: None,
        });
    }
    components
}

fn parse_pip(root: &Path, _include_dev: bool, include_transitive: bool) -> Vec<Component> {
    let mut components = Vec::new();
    let req_path = root.join("requirements.txt");
    if req_path.is_file() {
        let dep_re = Regex::new(r"^([a-zA-Z0-9_.-]+)\s*(?:[=~!><]=?\s*(.+))?").unwrap();
        for line in read_lines(&req_path) {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('-') {
                continue;
            }
            if let Some(c) = dep_re.captures(trimmed) {
                let version = c
                    .get(2)
                    .map(|m| m.as_str().trim().trim_start_matches('=').to_string())
                    .unwrap_or_default();
                components.push(Component {
                    name: c[1].to_string(),
                    version,
                    ecosystem: "pip",
                    license: None,
                    direct: true,
                    resolved: None,
                });
            }
        }
    }
    let poetry_lock = root.join("poetry.lock");
    if poetry_lock.is_file() && include_transitive {
        let content = fs::read_to_string(&poetry_lock).unwrap_or_default();
        let name_re = Regex::new(r#"^name\s*=\s*"([^"]+)""#).unwrap();
        let version_re = Regex::new(r#"^version\s*=\s*"([^"]+)""#).unwrap();
        let direct_names: HashSet<String> = components
            .iter()
            .map(|c| c.name.to_ascii_lowercase())
            .collect();
        let mut current_name = String::new();
        let mut current_version = String::new();
        let mut known: HashSet<String> = direct_names.clone();
        for line in content.lines() {
            if let Some(c) = name_re.captures(line) {
                current_name = c[1].to_string();
            }
            if let Some(c) = version_re.captures(line) {
                current_version = c[1].to_string();
            }
            if line.starts_with("[[package]]") && !current_name.is_empty() {
                let key = current_name.to_ascii_lowercase();
                if !direct_names.contains(&key) && known.insert(key) {
                    components.push(Component {
                        name: current_name.clone(),
                        version: current_version.clone(),
                        ecosystem: "pip",
                        license: None,
                        direct: false,
                        resolved: None,
                    });
                }
                current_name.clear();
                current_version.clear();
            }
        }
        if !current_name.is_empty() {
            let key = current_name.to_ascii_lowercase();
            if known.insert(key) {
                components.push(Component {
                    name: current_name,
                    version: current_version,
                    ecosystem: "pip",
                    license: None,
                    direct: false,
                    resolved: None,
                });
            }
        }
    }
    components
}

fn parse_go(root: &Path, _include_dev: bool, include_transitive: bool) -> Vec<Component> {
    let mod_path = root.join("go.mod");
    if !mod_path.is_file() {
        return Vec::new();
    }
    let mut components = Vec::new();
    let mut in_require = false;
    let dep_re = Regex::new(r"^\s*(?:require\s+)?(\S+)\s+(v\S+)").unwrap();
    for line in read_lines(&mod_path) {
        let trimmed = line.trim();
        if trimmed == "require (" {
            in_require = true;
            continue;
        }
        if trimmed == ")" {
            in_require = false;
            continue;
        }
        if in_require || trimmed.starts_with("require ") {
            if let Some(c) = dep_re.captures(trimmed) {
                let indirect = trimmed.contains("// indirect");
                if !include_transitive && indirect {
                    continue;
                }
                components.push(Component {
                    name: c[1].to_string(),
                    version: c[2].to_string(),
                    ecosystem: "go",
                    license: None,
                    direct: !indirect,
                    resolved: None,
                });
            }
        }
    }
    components
}

fn parse_cargo_toml_direct(path: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut in_deps = false;
    let header_re = Regex::new(r"^\[(?:dev-)?dependencies\]").unwrap();
    let dep_re = Regex::new(r#"^(\S+)\s*=\s*(?:"([^"]+)"|\{.*version\s*=\s*"([^"]+)")"#).unwrap();
    for line in read_lines(path) {
        if header_re.is_match(&line) {
            in_deps = true;
            continue;
        }
        if line.starts_with('[') {
            in_deps = false;
            continue;
        }
        if in_deps {
            if let Some(c) = dep_re.captures(&line) {
                let version = c
                    .get(2)
                    .or_else(|| c.get(3))
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_default();
                out.push((c[1].to_string(), version));
            }
        }
    }
    out
}

fn parse_cargo(root: &Path, _include_dev: bool, include_transitive: bool) -> Vec<Component> {
    let lock_path = root.join("Cargo.lock");
    if !lock_path.is_file() {
        let toml_path = root.join("Cargo.toml");
        if !toml_path.is_file() {
            return Vec::new();
        }
        return parse_cargo_toml_direct(&toml_path)
            .into_iter()
            .map(|(name, version)| Component {
                name,
                version,
                ecosystem: "cargo",
                license: None,
                direct: true,
                resolved: None,
            })
            .collect();
    }
    let name_re = Regex::new(r#"^name\s*=\s*"([^"]+)""#).unwrap();
    let version_re = Regex::new(r#"^version\s*=\s*"([^"]+)""#).unwrap();
    let checksum_re = Regex::new(r#"^checksum\s*=\s*"([^"]+)""#).unwrap();
    let mut components: Vec<Component> = Vec::new();
    let mut current_name = String::new();
    let mut current_version = String::new();
    let mut current_checksum = String::new();
    for line in read_lines(&lock_path) {
        if line.starts_with("[[package]]") {
            if !current_name.is_empty() {
                components.push(Component {
                    name: current_name.clone(),
                    version: current_version.clone(),
                    ecosystem: "cargo",
                    license: None,
                    direct: false,
                    resolved: if current_checksum.is_empty() {
                        None
                    } else {
                        Some(current_checksum.clone())
                    },
                });
            }
            current_name.clear();
            current_version.clear();
            current_checksum.clear();
            continue;
        }
        if let Some(c) = name_re.captures(&line) {
            current_name = c[1].to_string();
        }
        if let Some(c) = version_re.captures(&line) {
            current_version = c[1].to_string();
        }
        if let Some(c) = checksum_re.captures(&line) {
            current_checksum = c[1].to_string();
        }
    }
    if !current_name.is_empty() {
        components.push(Component {
            name: current_name,
            version: current_version,
            ecosystem: "cargo",
            license: None,
            direct: false,
            resolved: if current_checksum.is_empty() {
                None
            } else {
                Some(current_checksum)
            },
        });
    }
    if !include_transitive {
        let toml_path = root.join("Cargo.toml");
        if toml_path.is_file() {
            let direct_names: HashSet<String> = parse_cargo_toml_direct(&toml_path)
                .into_iter()
                .map(|(name, _)| name)
                .collect();
            let mut filtered = Vec::new();
            for mut c in components {
                c.direct = direct_names.contains(&c.name);
                if c.direct {
                    filtered.push(c);
                }
            }
            return filtered;
        }
    }
    components
}

fn parse_bundler(root: &Path, _include_dev: bool, include_transitive: bool) -> Vec<Component> {
    let lock_path = root.join("Gemfile.lock");
    if !lock_path.is_file() {
        return Vec::new();
    }
    let direct_re = Regex::new(r"^(\s{4})(\S+)\s+\(([^)]+)\)").unwrap();
    let trans_re = Regex::new(r"^\s{6,}(\S+)\s+\(([^)]+)\)").unwrap();
    let mut components = Vec::new();
    let mut in_specs = false;
    for line in read_lines(&lock_path) {
        if line.trim() == "specs:" {
            in_specs = true;
            continue;
        }
        if in_specs && Regex::new(r"^\S").unwrap().is_match(&line) {
            in_specs = false;
        }
        if in_specs {
            if let Some(c) = direct_re.captures(&line) {
                components.push(Component {
                    name: c[2].to_string(),
                    version: c[3].to_string(),
                    ecosystem: "bundler",
                    license: None,
                    direct: true,
                    resolved: None,
                });
                continue;
            }
            if include_transitive {
                if let Some(c) = trans_re.captures(&line) {
                    components.push(Component {
                        name: c[1].to_string(),
                        version: c[2].to_string(),
                        ecosystem: "bundler",
                        license: None,
                        direct: false,
                        resolved: None,
                    });
                }
            }
        }
    }
    components
}

fn parse_maven(root: &Path, _include_dev: bool, _include_transitive: bool) -> Vec<Component> {
    let pom_path = root.join("pom.xml");
    if !pom_path.is_file() {
        return Vec::new();
    }
    let content = fs::read_to_string(&pom_path).unwrap_or_default();
    let dep_re = Regex::new(
        r"(?s)<dependency>\s*<groupId>([^<]+)</groupId>\s*<artifactId>([^<]+)</artifactId>\s*(?:<version>([^<]+)</version>)?",
    )
    .unwrap();
    dep_re
        .captures_iter(&content)
        .map(|c| Component {
            name: format!("{}:{}", &c[1], &c[2]),
            version: c.get(3).map(|m| m.as_str().to_string()).unwrap_or_default(),
            ecosystem: "maven",
            license: None,
            direct: true,
            resolved: None,
        })
        .collect()
}

fn license_warning(component: &Component) -> Option<Value> {
    match &component.license {
        None => Some(json!({
            "component": component.name,
            "version": component.version,
            "license": "UNKNOWN",
            "reason": "No license specified",
        })),
        Some(license) => {
            let split = Regex::new(r"(?i)\s+OR\s+").unwrap();
            for part in split.split(license) {
                let trimmed = part.trim().trim_start_matches('(').trim_end_matches(')');
                if COPYLEFT_LICENSES.contains(&trimmed) {
                    return Some(json!({
                        "component": component.name,
                        "version": component.version,
                        "license": trimmed,
                        "reason": "Copyleft license — may require source disclosure",
                    }));
                }
            }
            None
        }
    }
}

pub struct GenerateSbomTool;

fn call_generate_sbom(ctx: &ToolContext, args: &Value) -> Result<Value> {
    let args = require_object(args)?;
    let format = optional_enum(args, "format", &["cyclonedx", "spdx", "json"])?
        .unwrap_or_else(|| "json".to_string());
    let include_dev = optional_bool(args, "include_dev")?.unwrap_or(false);
    let include_transitive = optional_bool(args, "include_transitive")?.unwrap_or(true);
    let root = &ctx.project_root;
    let mut all: Vec<Component> = Vec::new();
    all.extend(parse_npm(root, include_dev, include_transitive));
    all.extend(parse_composer(root, include_dev, include_transitive));
    all.extend(parse_pip(root, include_dev, include_transitive));
    all.extend(parse_go(root, include_dev, include_transitive));
    all.extend(parse_cargo(root, include_dev, include_transitive));
    all.extend(parse_bundler(root, include_dev, include_transitive));
    all.extend(parse_maven(root, include_dev, include_transitive));

    if all.is_empty() {
        return Err(TraceError::InvalidInput(format!(
            "No package manifests found under {} (checked package.json, composer.json, requirements.txt, go.mod, Cargo.toml, Gemfile.lock, pom.xml)",
            root.display()
        )));
    }
    let mut by_key: HashMap<String, usize> = HashMap::new();
    let mut deduped: Vec<Component> = Vec::new();
    for c in all {
        let key = format!("{}:{}", c.ecosystem, c.name);
        if let Some(&idx) = by_key.get(&key) {
            if c.direct && !deduped[idx].direct {
                deduped[idx] = c;
            }
        } else {
            by_key.insert(key, deduped.len());
            deduped.push(c);
        }
    }
    deduped.sort_by(|a, b| {
        a.ecosystem
            .cmp(b.ecosystem)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.version.cmp(&b.version))
    });
    let direct_count = deduped.iter().filter(|c| c.direct).count();
    let transitive_count = deduped.len() - direct_count;
    let mut license_summary: HashMap<String, i64> = HashMap::new();
    let mut warnings: Vec<Value> = Vec::new();
    for c in &deduped {
        let lic = c.license.clone().unwrap_or_else(|| "UNKNOWN".into());
        *license_summary.entry(lic).or_insert(0) += 1;
        if let Some(w) = license_warning(c) {
            warnings.push(w);
        }
    }
    let mut result = Map::new();
    result.insert("format".into(), json!(format));
    result.insert(
        "components".into(),
        json!(deduped.iter().map(Component::to_json).collect::<Vec<_>>()),
    );
    result.insert("direct_count".into(), json!(direct_count));
    result.insert("transitive_count".into(), json!(transitive_count));
    result.insert("license_summary".into(), json!(license_summary));
    result.insert("license_warnings".into(), json!(warnings));
    if format == "cyclonedx" {
        let comps: Vec<Value> = deduped
            .iter()
            .map(|c| {
                let purl = format!(
                    "pkg:{}/{}@{}",
                    c.ecosystem,
                    encode_uri_component(&c.name),
                    c.version
                );
                let mut map = Map::new();
                map.insert("type".into(), json!("library"));
                map.insert("bom-ref".into(), json!(purl));
                map.insert("name".into(), json!(c.name));
                map.insert("version".into(), json!(c.version));
                map.insert("purl".into(), json!(purl));
                if let Some(license) = &c.license {
                    map.insert("licenses".into(), json!([{ "license": { "id": license } }]));
                }
                Value::Object(map)
            })
            .collect();
        result.insert(
            "formatted".into(),
            json!({
                "bomFormat": "CycloneDX",
                "specVersion": "1.5",
                "version": 1,
                "metadata": {
                    "tools": [{
                        "vendor": "trace-mcp",
                        "name": "trace-mcp",
                        "version": env!("CARGO_PKG_VERSION"),
                    }],
                },
                "components": comps,
            }),
        );
    } else if format == "spdx" {
        let packages: Vec<Value> = deduped
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut map = Map::new();
                map.insert("SPDXID".into(), json!(format!("SPDXRef-Package-{i}")));
                map.insert("name".into(), json!(c.name));
                map.insert("versionInfo".into(), json!(c.version));
                map.insert(
                    "downloadLocation".into(),
                    json!(c.resolved.clone().unwrap_or_else(|| "NOASSERTION".into())),
                );
                map.insert(
                    "externalRefs".into(),
                    json!([{
                        "referenceCategory": "PACKAGE-MANAGER",
                        "referenceType": "purl",
                        "referenceLocator": format!(
                            "pkg:{}/{}@{}",
                            c.ecosystem,
                            encode_uri_component(&c.name),
                            c.version
                        ),
                    }]),
                );
                if let Some(license) = &c.license {
                    map.insert("licenseConcluded".into(), json!(license));
                    map.insert("licenseDeclared".into(), json!(license));
                } else {
                    map.insert("licenseConcluded".into(), json!("NOASSERTION"));
                    map.insert("licenseDeclared".into(), json!("NOASSERTION"));
                }
                Value::Object(map)
            })
            .collect();
        result.insert(
            "formatted".into(),
            json!({
                "spdxVersion": "SPDX-2.3",
                "dataLicense": "CC0-1.0",
                "SPDXID": "SPDXRef-DOCUMENT",
                "name": "trace-mcp-sbom",
                "documentNamespace": "https://trace-mcp.local/spdx/trace-mcp-sbom",
                "packages": packages,
            }),
        );
    }
    Ok(Value::Object(result))
}

impl Tool for GenerateSbomTool {
    fn name(&self) -> &'static str {
        "generate_sbom"
    }
    fn description(&self) -> &'static str {
        schemas::generate_sbom_description()
    }
    fn input_schema(&self) -> Value {
        schemas::generate_sbom_schema()
    }
    fn annotations(&self) -> Option<Value> {
        Some(schemas::generate_sbom_annotations())
    }
    fn call(&self, ctx: &ToolContext, args: &Value) -> Result<Value> {
        call_generate_sbom(ctx, args)
    }
}
