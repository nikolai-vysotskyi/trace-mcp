// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Cross-file resolution of integration edges to unified graph nodes.
//!
//! Endpoints are resolved against indexed files, symbols (FQN / name) and
//! extracted components, producing `EdgeSpec`s inserted by the pipeline.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::Value;
use trace_core::{EdgeSpec, NodeRef, Result, TraceError};
use trace_parse::integrations::{vue, Endpoint, IntegrationOutput};
use trace_store::Store;

use crate::integrations::persist;

/// Indexed `IN` chunk size for scoped lookups (`LOOKUP_CHUNK` in pipeline.rs).
const LOOKUP_CHUNK: usize = 500;

#[cfg(test)]
thread_local! {
    /// Number of full-table `SymbolIndex::load` scans performed on this thread.
    pub(crate) static FULL_SYMBOL_LOADS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    /// Number of full-table `ComponentIndex::load` scans performed on this thread.
    pub(crate) static FULL_COMPONENT_LOADS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

#[derive(Debug, Clone)]
struct SymbolRef {
    symbol_id: String,
    kind: String,
}

/// In-memory symbol lookup built from the `symbols` table.
#[derive(Debug, Default)]
pub struct SymbolIndex {
    by_fqn: HashMap<String, Vec<String>>,
    by_name: HashMap<String, Vec<SymbolRef>>,
}

impl SymbolIndex {
    pub fn load(store: &Store) -> Result<Self> {
        #[cfg(test)]
        FULL_SYMBOL_LOADS.with(|loads| loads.set(loads.get() + 1));
        let mut stmt = store
            .connection()
            .prepare("SELECT symbol_id, name, kind, fqn FROM symbols ORDER BY symbol_id")
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(TraceError::db)?;
        let mut index = SymbolIndex::default();
        for row in rows {
            let (symbol_id, name, kind, fqn) = row.map_err(TraceError::db)?;
            if let Some(fqn) = fqn.filter(|f| !f.is_empty()) {
                index.by_fqn.entry(fqn).or_default().push(symbol_id.clone());
            }
            index.by_name.entry(name).or_default().push(SymbolRef {
                symbol_id,
                kind: kind.unwrap_or_default(),
            });
        }
        Ok(index)
    }

    /// Scoped counterpart to [`Self::load`]: query only the symbols whose FQN
    /// or name is referenced by the pending batch.
    ///
    /// Rows are merged into a `BTreeMap` keyed by `symbol_id` before building
    /// the maps, reproducing the full load's `ORDER BY symbol_id` precedence
    /// (first FQN/name match wins) byte-for-byte.
    pub fn load_for(store: &Store, fqns: &HashSet<&str>, names: &HashSet<&str>) -> Result<Self> {
        if fqns.is_empty() && names.is_empty() {
            return Ok(Self::default());
        }
        let conn = store.connection();
        let mut rows: BTreeMap<String, (String, String, Option<String>)> = BTreeMap::new();
        if !fqns.is_empty() {
            let mut values: Vec<&str> = fqns.iter().copied().collect();
            values.sort_unstable();
            query_symbol_rows(conn, "fqn", &values, &mut rows)?;
        }
        if !names.is_empty() {
            let mut values: Vec<&str> = names.iter().copied().collect();
            values.sort_unstable();
            query_symbol_rows(conn, "name", &values, &mut rows)?;
        }
        let mut index = SymbolIndex::default();
        for (symbol_id, (name, kind, fqn)) in rows {
            if let Some(fqn) = fqn.filter(|f| !f.is_empty()) {
                index.by_fqn.entry(fqn).or_default().push(symbol_id.clone());
            }
            index
                .by_name
                .entry(name)
                .or_default()
                .push(SymbolRef { symbol_id, kind });
        }
        Ok(index)
    }

    fn resolve_fqn(&self, fqn: &str) -> Option<String> {
        self.by_fqn.get(fqn).and_then(|ids| ids.first()).cloned()
    }

    fn resolve_name(&self, name: &str, kind: Option<&str>, current_file: &str) -> Option<String> {
        let candidates = self.by_name.get(name)?;
        let matching: Vec<&SymbolRef> = candidates
            .iter()
            .filter(|c| kind.map(|k| c.kind == k).unwrap_or(true))
            .collect();
        let prefix = format!("{current_file}::");
        matching
            .iter()
            .find(|c| c.symbol_id.starts_with(&prefix))
            .or_else(|| matching.first())
            .map(|c| c.symbol_id.clone())
    }
}

fn query_symbol_rows(
    conn: &rusqlite::Connection,
    column: &str,
    values: &[&str],
    rows: &mut BTreeMap<String, (String, String, Option<String>)>,
) -> Result<()> {
    for chunk in values.chunks(LOOKUP_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT symbol_id, name, kind, fqn FROM symbols WHERE {column} IN ({placeholders})"
        );
        let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
        let mapped = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })
            .map_err(TraceError::db)?;
        for row in mapped {
            let (symbol_id, name, kind, fqn) = row.map_err(TraceError::db)?;
            rows.entry(symbol_id)
                .or_insert_with(|| (name, kind.unwrap_or_default(), fqn));
        }
    }
    Ok(())
}

/// Component name (Pascal + kebab variants) → repo-relative file path.
#[derive(Debug, Default)]
pub struct ComponentIndex {
    by_name: HashMap<String, String>,
}

impl ComponentIndex {
    pub fn load(store: &Store) -> Result<Self> {
        #[cfg(test)]
        FULL_COMPONENT_LOADS.with(|loads| loads.set(loads.get() + 1));
        let mut stmt = store
            .connection()
            .prepare(
                "SELECT c.name, f.path FROM components c \
                 JOIN files f ON f.id = c.file_id ORDER BY c.id",
            )
            .map_err(TraceError::db)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(TraceError::db)?;
        let mut index = ComponentIndex::default();
        for row in rows {
            let (name, path) = row.map_err(TraceError::db)?;
            for variant in [
                name.clone(),
                vue::to_pascal_case(&name),
                vue::to_kebab_case(&name),
            ] {
                index.by_name.entry(variant).or_insert_with(|| path.clone());
            }
        }
        Ok(index)
    }

    /// Scoped counterpart to [`Self::load`]: query only component rows whose
    /// stored name can collide with a variant of one of `tags`.
    ///
    /// The SQL predicate uses `components.name IN (...)` (served by
    /// `idx_components_name`); candidate spellings are a superset of every
    /// stored name whose `{name, Pascal(name), kebab(name)}` variants can hit
    /// a tag variant. Rows are then replayed in `c.id` order through the same
    /// variant insertion logic as the full load, so resolution precedence is
    /// identical.
    pub fn load_for(store: &Store, tags: &HashSet<&str>) -> Result<Self> {
        if tags.is_empty() {
            return Ok(Self::default());
        }
        let mut query_names: BTreeSet<String> = BTreeSet::new();
        for tag in tags {
            query_names.extend(component_name_lookup_forms(tag));
        }
        let names: Vec<&str> = query_names.iter().map(String::as_str).collect();
        let conn = store.connection();
        let mut rows: BTreeMap<i64, (String, String)> = BTreeMap::new();
        for chunk in names.chunks(LOOKUP_CHUNK) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT c.id, c.name, f.path FROM components c \
                 JOIN files f ON f.id = c.file_id \
                 WHERE c.name IN ({placeholders}) ORDER BY c.id"
            );
            let mut stmt = conn.prepare_cached(&sql).map_err(TraceError::db)?;
            let mapped = stmt
                .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(TraceError::db)?;
            for row in mapped {
                let (id, name, path) = row.map_err(TraceError::db)?;
                rows.entry(id).or_insert((name, path));
            }
        }
        let mut index = ComponentIndex::default();
        for (name, path) in rows.into_values() {
            for variant in [
                name.clone(),
                vue::to_pascal_case(&name),
                vue::to_kebab_case(&name),
            ] {
                index.by_name.entry(variant).or_insert_with(|| path.clone());
            }
        }
        Ok(index)
    }

    fn resolve(&self, tag: &str) -> Option<String> {
        for variant in [
            tag.to_string(),
            vue::to_pascal_case(tag),
            vue::to_kebab_case(tag),
        ] {
            if let Some(path) = self.by_name.get(&variant) {
                return Some(path.clone());
            }
        }
        None
    }
}

/// Stored component spellings that can produce a variant of `tag` under the
/// `{name, PascalCase(name), kebab-case(name)}` normalisation.
///
/// The generator is deliberately a superset (extra names just join the exact
/// in-memory map and can never win a variant they do not actually produce).
fn component_name_lookup_forms(tag: &str) -> HashSet<String> {
    let pascal = vue::to_pascal_case(tag);
    let kebab = vue::to_kebab_case(tag);
    let mut forms = HashSet::new();
    let mut seeds: Vec<String> = vec![
        tag.to_string(),
        pascal.clone(),
        kebab.clone(),
        lower_first(&pascal),
        lower_first(tag),
        kebab.replace('-', "_"),
        vue::to_kebab_case(&pascal).replace('-', "_"),
    ];
    seeds.push(pascal.to_lowercase());
    for seed in seeds {
        forms.insert(seed.clone());
        forms.insert(seed.to_lowercase());
        forms.insert(seed.to_uppercase());
        push_pascal_preimages(&seed, &mut forms);
        push_kebab_preimages(&vue::to_kebab_case(&seed), &mut forms);
    }
    forms
}

fn lower_first(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Characters `to_pascal_case` accepts as a segment start that capitalizes to
/// `ch`: uppercase letters may be lowercase in the input, and uncased chars
/// (digits, underscores, …) pass through capitalization unchanged.
fn capitalized_start_forms(ch: char) -> Vec<String> {
    let upper = ch.to_string();
    let mut forms = Vec::new();
    if ch.to_uppercase().to_string() == upper {
        forms.push(upper.clone());
    }
    if ch.is_uppercase() {
        let lower = ch.to_lowercase().to_string();
        if !forms.contains(&lower) {
            forms.push(lower);
        }
    }
    forms
}

/// Spellings `n` for which `to_pascal_case(n) == value`: hyphens split into
/// segments whose first char is capitalized (or passed through unchanged for
/// digits/underscores), and other characters stay as-is.
fn push_pascal_preimages(value: &str, out: &mut HashSet<String>) {
    const MAX_FORMS: usize = 1024;
    let chars: Vec<char> = value.chars().collect();
    let Some(&first) = chars.first() else {
        return;
    };
    let mut initial = capitalized_start_forms(first);
    if initial.is_empty() {
        initial.push(first.to_string());
    }
    let mut partials: Vec<String> = initial;
    for &ch in &chars[1..] {
        let hyphen_forms = capitalized_start_forms(ch);
        let mut next: Vec<String> = Vec::with_capacity(partials.len().min(MAX_FORMS));
        for prefix in &partials {
            let mut plain = prefix.clone();
            plain.push(ch);
            next.push(plain);
        }
        // Hyphenated segments are added while under the cap; beyond it the
        // retained partitions simply continue, so the cap yields fewer valid
        // spellings instead of discarding every form for the seed.
        'hyphens: for prefix in &partials {
            for form in &hyphen_forms {
                if next.len() >= MAX_FORMS {
                    break 'hyphens;
                }
                let mut hyphenated = prefix.clone();
                hyphenated.push('-');
                hyphenated.push_str(form);
                next.push(hyphenated);
            }
        }
        partials = next;
    }
    out.extend(partials);
}

/// Spellings `n` for which `to_kebab_case(n) == value`: hyphenated words kept
/// or joined back together by capitalizing the next word, with the casings
/// that kebab-case lowercases.
fn push_kebab_preimages(value: &str, out: &mut HashSet<String>) {
    const MAX_FORMS: usize = 1024;
    if value.is_empty() || value.chars().any(|c| c.is_uppercase()) {
        return;
    }
    let parts: Vec<&str> = value.split('-').collect();
    let mut current: Vec<String> = vec![String::new()];
    for (index, part) in parts.into_iter().enumerate() {
        let renderings = [part.to_string(), capitalize(part), part.to_uppercase()];
        let mut next = Vec::new();
        for prefix in &current {
            for rendering in &renderings {
                if index == 0 {
                    if next.len() < MAX_FORMS {
                        next.push(rendering.clone());
                    }
                    continue;
                }
                if next.len() >= MAX_FORMS {
                    break;
                }
                let mut hyphenated = prefix.clone();
                hyphenated.push('-');
                hyphenated.push_str(rendering);
                next.push(hyphenated);
                if rendering.chars().next().is_some_and(|c| c.is_uppercase())
                    && next.len() < MAX_FORMS
                {
                    let mut joined = prefix.clone();
                    joined.push_str(rendering);
                    next.push(joined);
                }
            }
        }
        current = next;
    }
    out.extend(current);
}

/// Indexes shared by all integration edge resolutions in one pipeline run.
pub struct EdgeIndexes<'a> {
    pub symbols: SymbolIndex,
    pub components: ComponentIndex,
    pub files: &'a HashSet<String>,
}

impl<'a> EdgeIndexes<'a> {
    /// Full-table load used for large/cold batches and differential tests.
    pub fn load(store: &Store, files: &'a HashSet<String>) -> Result<Self> {
        Ok(Self {
            symbols: SymbolIndex::load(store)?,
            components: ComponentIndex::load(store)?,
            files,
        })
    }

    /// Scoped load for an incremental batch: only the referenced symbols,
    /// component candidates and file candidates are queried.
    pub fn load_for(
        store: &Store,
        files: &'a HashSet<String>,
        fqns: &HashSet<&str>,
        names: &HashSet<&str>,
        component_tags: &HashSet<&str>,
    ) -> Result<Self> {
        Ok(Self {
            symbols: SymbolIndex::load_for(store, fqns, names)?,
            components: ComponentIndex::load_for(store, component_tags)?,
            files,
        })
    }
}

/// Resolve every integration edge of one file into graph `EdgeSpec`s.
/// Unresolved endpoints are skipped (matching TS, which drops edges without a
/// resolvable source/target).
pub fn resolve_output_edges(
    current_file: &str,
    outputs: &[IntegrationOutput],
    indexes: &EdgeIndexes<'_>,
) -> Vec<EdgeSpec> {
    let mut specs = Vec::new();
    for output in outputs {
        for edge in &output.edges {
            let Some(source) = resolve_endpoint(&edge.source, current_file, indexes) else {
                continue;
            };
            let Some(target) = resolve_endpoint(&edge.target, current_file, indexes) else {
                continue;
            };
            let mut metadata = edge.metadata.clone();
            // Blade `<script src>` asset candidates resolve to the first
            // existing file; TS stores the resolved path in edge metadata.
            if matches!(edge.target, Endpoint::FileCandidates(_)) {
                if let (NodeRef::File(path), Some(Value::Object(obj))) =
                    (&target, metadata.as_mut())
                {
                    obj.insert("resolved".to_string(), Value::String(path.clone()));
                }
            }
            let mut spec = EdgeSpec::new(source, target, edge.edge_type.clone());
            if let Some(metadata) = metadata {
                spec.metadata = Some(metadata.to_string());
            }
            specs.push(spec);
        }
    }
    specs
}

fn resolve_endpoint(
    ep: &Endpoint,
    current_file: &str,
    indexes: &EdgeIndexes<'_>,
) -> Option<NodeRef> {
    match ep {
        Endpoint::CurrentFile => Some(NodeRef::File(current_file.to_string())),
        Endpoint::FilePath(path) => indexes
            .files
            .contains(path)
            .then(|| NodeRef::File(path.clone())),
        Endpoint::FileCandidates(paths) => paths
            .iter()
            .find(|p| indexes.files.contains(*p))
            .map(|p| NodeRef::File(p.clone())),
        Endpoint::SymbolFqn(fqn) => indexes.symbols.resolve_fqn(fqn).map(NodeRef::Symbol),
        Endpoint::SymbolName { name, kind } => indexes
            .symbols
            .resolve_name(name, kind.as_deref(), current_file)
            .map(NodeRef::Symbol),
        Endpoint::ComponentName(tag) => indexes.components.resolve(tag).map(NodeRef::File),
    }
}

/// Stable dedupe key for a `NodeRef`.
pub fn node_key(node: &NodeRef) -> String {
    match node {
        NodeRef::File(path) => format!("file:{path}"),
        NodeRef::Symbol(symbol_id) => format!("symbol:{symbol_id}"),
    }
}

/// Link ORM associations left unresolved by persistence ordering.
pub fn link_orm_associations(store: &Store) -> Result<usize> {
    persist::link_orm_associations(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn component_variants_resolve_both_cases() {
        let mut idx = ComponentIndex::default();
        for variant in [
            "UserCard".to_string(),
            "UserCard".to_string(),
            "user-card".to_string(),
        ] {
            idx.by_name
                .entry(variant)
                .or_insert_with(|| "src/UserCard.vue".to_string());
        }
        assert_eq!(
            idx.resolve("user-card").as_deref(),
            Some("src/UserCard.vue")
        );
        assert_eq!(idx.resolve("UserCard").as_deref(), Some("src/UserCard.vue"));
        assert_eq!(idx.resolve("missing"), None);
    }

    #[test]
    fn component_lookup_forms_cover_digit_and_underscore_segments() {
        let forms = component_name_lookup_forms("Icon2x");
        assert!(forms.contains("icon-2x"), "missing digit-segment preimage");
        assert!(forms.contains("Icon-2x"));
        let forms = component_name_lookup_forms("Col12");
        assert!(forms.contains("col-12"), "missing digit-segment preimage");
        let forms = component_name_lookup_forms("Icon_2x");
        assert!(
            forms.contains("icon-_2x"),
            "missing underscore-segment preimage"
        );
    }

    #[test]
    fn component_lookup_forms_stay_valid_when_capped() {
        // Many digit segments exceed the combination cap; the capped result
        // must still contain complete spellings (not drop the seed entirely).
        let tag = "Comp000012345678";
        let forms = component_name_lookup_forms(tag);
        assert!(forms.contains(tag));
        assert!(forms.contains(&tag.to_lowercase()));
        assert!(forms.iter().any(|f| f.contains("-")));
        assert!(forms.iter().all(|f| f.len() <= tag.len() * 2));
    }
}
