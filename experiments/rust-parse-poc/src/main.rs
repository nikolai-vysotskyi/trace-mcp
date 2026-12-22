//! Throwaway PoC spike: parse TS/TSX/JS/PHP with tree-sitter, extract
//! functions/classes/methods, persist files + symbols + FTS5 into SQLite.
//!
//! Modes:
//!   index       --corpus DIR --db FILE [--json OUT]
//!   incremental --corpus DIR --db FILE --file REL_OR_ABS [--json OUT]
//!   sync        --corpus DIR --db FILE [--json OUT]
//!
//! Timings are measured with std::time::Instant; peak RSS via getrusage.
//! Not production code — no edges, no framework plugins, no concurrency.

use rusqlite::{params, Connection, OptionalExtension, Statement};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::env;
use std::error::Error;
use std::fmt::Write as FmtWrite;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tree_sitter::{Node, Parser};
use walkdir::WalkDir;

type Res<T> = Result<T, Box<dyn Error>>;

// ---------------------------------------------------------------------------
// Schema (mirrors the trace-mcp shape: files, symbols, external-content FTS5)
// ---------------------------------------------------------------------------

const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS files (
    id              INTEGER PRIMARY KEY,
    path            TEXT NOT NULL UNIQUE,
    language        TEXT,
    content_hash    TEXT,
    byte_length     INTEGER,
    mtime_ms        INTEGER,
    indexed_at      TEXT NOT NULL,
    symbol_count    INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS symbols (
    id          INTEGER PRIMARY KEY,
    file_id     INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    symbol_id   TEXT NOT NULL UNIQUE,
    name        TEXT NOT NULL,
    kind        TEXT NOT NULL,
    fqn         TEXT,
    parent_id   INTEGER REFERENCES symbols(id),
    signature   TEXT,
    summary     TEXT,
    byte_start  INTEGER NOT NULL,
    byte_end    INTEGER NOT NULL,
    line_start  INTEGER,
    line_end    INTEGER
);

CREATE INDEX IF NOT EXISTS idx_symbols_file ON symbols(file_id);
CREATE INDEX IF NOT EXISTS idx_symbols_name ON symbols(name);

CREATE VIRTUAL TABLE IF NOT EXISTS symbols_fts USING fts5(
    name, fqn, signature, summary,
    content='symbols', content_rowid='id'
);

CREATE TRIGGER IF NOT EXISTS symbols_ai AFTER INSERT ON symbols BEGIN
  INSERT INTO symbols_fts(rowid, name, fqn, signature, summary)
  VALUES (new.id, new.name, coalesce(new.fqn, ''), coalesce(new.signature, ''), coalesce(new.summary, ''));
END;

CREATE TRIGGER IF NOT EXISTS symbols_ad AFTER DELETE ON symbols BEGIN
  INSERT INTO symbols_fts(symbols_fts, rowid, name, fqn, signature, summary)
  VALUES ('delete', old.id, coalesce(old.name, ''), coalesce(old.fqn, ''), coalesce(old.signature, ''), coalesce(old.summary, ''));
END;

CREATE TRIGGER IF NOT EXISTS symbols_au AFTER UPDATE ON symbols BEGIN
  INSERT INTO symbols_fts(symbols_fts, rowid, name, fqn, signature, summary)
  VALUES ('delete', old.id, coalesce(old.name, ''), coalesce(old.fqn, ''), coalesce(old.signature, ''), coalesce(old.summary, ''));
  INSERT INTO symbols_fts(rowid, name, fqn, signature, summary)
  VALUES (new.id, new.name, coalesce(new.fqn, ''), coalesce(new.signature, ''), coalesce(new.summary, ''));
END;
"#;

const RESET_SQL: &str = r#"
DROP TABLE IF EXISTS symbols_fts;
DROP TABLE IF EXISTS symbols;
DROP TABLE IF EXISTS files;
"#;

const UPSERT_FILE_SQL: &str = r#"
INSERT INTO files (path, language, content_hash, byte_length, mtime_ms, indexed_at, symbol_count)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
ON CONFLICT(path) DO UPDATE SET
    language = excluded.language,
    content_hash = excluded.content_hash,
    byte_length = excluded.byte_length,
    mtime_ms = excluded.mtime_ms,
    indexed_at = excluded.indexed_at,
    symbol_count = excluded.symbol_count
RETURNING id
"#;

const DELETE_SYMBOLS_SQL: &str = "DELETE FROM symbols WHERE file_id = ?1";

const INSERT_SYMBOL_SQL: &str = r#"
INSERT INTO symbols
    (file_id, symbol_id, name, kind, fqn, parent_id, signature, summary,
     byte_start, byte_end, line_start, line_end)
VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, NULL, ?8, ?9, ?10, ?11)
"#;

// ---------------------------------------------------------------------------
// Languages / parsers
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lang {
    Ts,
    Tsx,
    Js,
    Php,
}

impl Lang {
    fn from_path(path: &Path) -> Option<Lang> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "ts" => Some(Lang::Ts),
            "tsx" => Some(Lang::Tsx),
            "js" | "jsx" | "mjs" | "cjs" => Some(Lang::Js),
            "php" => Some(Lang::Php),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Lang::Ts => "typescript",
            Lang::Tsx => "tsx",
            Lang::Js => "javascript",
            Lang::Php => "php",
        }
    }

    fn scope_sep(self) -> &'static str {
        match self {
            Lang::Php => "::",
            _ => ".",
        }
    }
}

struct Parsers {
    ts: Parser,
    tsx: Parser,
    js: Parser,
    php: Parser,
}

impl Parsers {
    fn new() -> Res<Self> {
        let mut ts = Parser::new();
        ts.set_language(&tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())?;
        let mut tsx = Parser::new();
        tsx.set_language(&tree_sitter_typescript::LANGUAGE_TSX.into())?;
        let mut js = Parser::new();
        js.set_language(&tree_sitter_javascript::LANGUAGE.into())?;
        let mut php = Parser::new();
        php.set_language(&tree_sitter_php::LANGUAGE_PHP.into())?;
        Ok(Self { ts, tsx, js, php })
    }

    fn get_mut(&mut self, lang: Lang) -> &mut Parser {
        match lang {
            Lang::Ts => &mut self.ts,
            Lang::Tsx => &mut self.tsx,
            Lang::Js => &mut self.js,
            Lang::Php => &mut self.php,
        }
    }
}

// ---------------------------------------------------------------------------
// Extraction
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Symbol {
    symbol_id: String,
    name: String,
    kind: String,
    fqn: String,
    parent_symbol_id: Option<String>,
    signature: String,
    byte_start: usize,
    byte_end: usize,
    line_start: usize,
    line_end: usize,
}

struct ScopeEntry {
    fqn: String,
    symbol_id: String,
}

struct Extractor<'a> {
    src: &'a [u8],
    lang: Lang,
    rel_path: &'a str,
    symbols: Vec<Symbol>,
    seen_ids: HashSet<String>,
    collisions: usize,
}

impl<'a> Extractor<'a> {
    fn new(lang: Lang, rel_path: &'a str, src: &'a [u8]) -> Self {
        Self {
            src,
            lang,
            rel_path,
            symbols: Vec::new(),
            seen_ids: HashSet::new(),
            collisions: 0,
        }
    }

    fn text(&self, node: Node) -> String {
        match node.utf8_text(self.src) {
            Ok(s) => s.to_string(),
            Err(_) => {
                String::from_utf8_lossy(&self.src[node.start_byte()..node.end_byte()]).into_owned()
            }
        }
    }

    fn name_of(&self, node: Node) -> Option<String> {
        let name_node = node.child_by_field_name("name").or_else(|| {
            for i in 0..node.named_child_count() {
                if let Some(child) = node.named_child(i as u32) {
                    if matches!(
                        child.kind(),
                        "name" | "identifier" | "property_identifier" | "type_identifier"
                    ) {
                        return Some(child);
                    }
                }
            }
            None
        })?;
        let raw = self.text(name_node);
        let first = raw.lines().next().unwrap_or("").trim();
        let stripped = first.trim_matches('\'').trim_matches('"').trim();
        if stripped.is_empty() {
            None
        } else {
            Some(stripped.to_string())
        }
    }

    fn match_symbol(&self, node: Node) -> Option<(&'static str, String)> {
        let kind = node.kind();
        match self.lang {
            Lang::Ts | Lang::Tsx | Lang::Js => match kind {
                "function_declaration" | "generator_function_declaration" => {
                    self.name_of(node).map(|n| ("function", n))
                }
                "class_declaration" | "abstract_class_declaration" => {
                    self.name_of(node).map(|n| ("class", n))
                }
                "method_definition" => self.name_of(node).map(|n| ("method", n)),
                "variable_declarator" => {
                    let value = node.child_by_field_name("value")?;
                    if matches!(
                        value.kind(),
                        "arrow_function" | "function_expression" | "function"
                    ) {
                        self.name_of(node).map(|n| ("function", n))
                    } else {
                        None
                    }
                }
                _ => None,
            },
            Lang::Php => match kind {
                "function_definition" => self.name_of(node).map(|n| ("function", n)),
                "class_declaration" => self.name_of(node).map(|n| ("class", n)),
                "interface_declaration" => self.name_of(node).map(|n| ("interface", n)),
                "trait_declaration" => self.name_of(node).map(|n| ("trait", n)),
                "enum_declaration" => self.name_of(node).map(|n| ("enum", n)),
                "method_declaration" => self.name_of(node).map(|n| ("method", n)),
                _ => None,
            },
        }
    }

    fn signature_of(&self, node: Node) -> String {
        // Read only the first line directly from the source slice; copying the
        // full node text for every function/class body is wasteful.
        let raw = &self.src[node.start_byte()..node.end_byte()];
        let line_end = raw.iter().position(|&b| b == b'\n').unwrap_or(raw.len());
        let first = String::from_utf8_lossy(&raw[..line_end]);
        let first = first.trim();
        let mut out = String::new();
        for (i, ch) in first.chars().enumerate() {
            if i >= 200 {
                out.push_str("...");
                break;
            }
            out.push(ch);
        }
        out
    }

    fn walk(&mut self, node: Node, scope: &mut Vec<ScopeEntry>) {
        let mut pushed = false;
        if let Some((kind, name)) = self.match_symbol(node) {
            let sep = self.lang.scope_sep();
            let fqn = match scope.last() {
                Some(parent) => format!("{}{}{}", parent.fqn, sep, name),
                None => name.clone(),
            };
            let line_start = node.start_position().row + 1;
            let line_end = node.end_position().row + 1;
            let mut symbol_id = format!("{}::{}#{}", self.rel_path, fqn, kind);
            if !self.seen_ids.insert(symbol_id.clone()) {
                self.collisions += 1;
                symbol_id = format!("{}::{}#{}@{}", self.rel_path, fqn, kind, line_start);
                let mut disambiguator = node.start_byte();
                while !self.seen_ids.insert(symbol_id.clone()) {
                    symbol_id = format!(
                        "{}::{}#{}@{}:{}",
                        self.rel_path, fqn, kind, line_start, disambiguator
                    );
                    disambiguator += 1;
                }
            }
            let parent = scope.last().map(|s| s.symbol_id.clone());
            let symbol = Symbol {
                symbol_id: symbol_id.clone(),
                name,
                kind: kind.to_string(),
                fqn: fqn.clone(),
                parent_symbol_id: parent,
                signature: self.signature_of(node),
                byte_start: node.start_byte(),
                byte_end: node.end_byte(),
                line_start,
                line_end,
            };
            self.symbols.push(symbol);
            scope.push(ScopeEntry { fqn, symbol_id });
            pushed = true;
        }

        for i in 0..node.named_child_count() {
            if let Some(child) = node.named_child(i as u32) {
                self.walk(child, scope);
            }
        }

        if pushed {
            scope.pop();
        }
    }
}

fn extract_tree(
    parser: &mut Parser,
    lang: Lang,
    rel_path: &str,
    bytes: &[u8],
) -> (Vec<Symbol>, bool, usize, f64, f64) {
    let t_parse = Instant::now();
    let tree = match parser.parse(bytes, None) {
        Some(t) => t,
        None => return (Vec::new(), true, 0, elapsed_ms(t_parse), 0.0),
    };
    let parse_ms = elapsed_ms(t_parse);
    let root = tree.root_node();
    let has_error = root.has_error();
    let t_extract = Instant::now();
    let mut extractor = Extractor::new(lang, rel_path, bytes);
    let mut scope: Vec<ScopeEntry> = Vec::new();
    extractor.walk(root, &mut scope);
    let extract_ms = elapsed_ms(t_extract);
    (
        extractor.symbols,
        has_error,
        extractor.collisions,
        parse_ms,
        extract_ms,
    )
}

// ---------------------------------------------------------------------------
// Persistence
// ---------------------------------------------------------------------------

struct Writer<'a> {
    upsert_file: Statement<'a>,
    delete_symbols: Statement<'a>,
    insert_symbol: Statement<'a>,
}

impl<'a> Writer<'a> {
    fn new(conn: &'a Connection) -> Res<Self> {
        Ok(Self {
            upsert_file: conn.prepare(UPSERT_FILE_SQL)?,
            delete_symbols: conn.prepare(DELETE_SYMBOLS_SQL)?,
            insert_symbol: conn.prepare(INSERT_SYMBOL_SQL)?,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn write_file(
        &mut self,
        conn: &Connection,
        path: &str,
        language: &str,
        content_hash: &str,
        byte_length: usize,
        mtime_ms: i64,
        indexed_at: &str,
        symbols: &[Symbol],
    ) -> Res<()> {
        let file_id: i64 = self.upsert_file.query_row(
            params![
                path,
                language,
                content_hash,
                byte_length as i64,
                mtime_ms,
                indexed_at,
                symbols.len() as i64
            ],
            |row| row.get(0),
        )?;
        self.delete_symbols.execute(params![file_id])?;

        let mut id_by_symbol_id: HashMap<String, i64> = HashMap::with_capacity(symbols.len());
        for sym in symbols {
            let parent_id: Option<i64> = sym
                .parent_symbol_id
                .as_ref()
                .and_then(|pid| id_by_symbol_id.get(pid).copied());
            self.insert_symbol.execute(params![
                file_id,
                sym.symbol_id,
                sym.name,
                sym.kind,
                sym.fqn,
                parent_id,
                sym.signature,
                sym.byte_start as i64,
                sym.byte_end as i64,
                sym.line_start as i64,
                sym.line_end as i64,
            ])?;
            let rowid = conn.last_insert_rowid();
            id_by_symbol_id.insert(sym.symbol_id.clone(), rowid);
        }
        Ok(())
    }
}

fn open_db(path: &Path) -> Res<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA temp_store = MEMORY;
        PRAGMA cache_size = -65536;
        PRAGMA foreign_keys = ON;
        "#,
    )?;
    Ok(conn)
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

#[derive(Default, Serialize, Clone)]
struct Timings {
    discovery_ms: f64,
    schema_ms: f64,
    read_ms: f64,
    hash_ms: f64,
    parse_ms: f64,
    extract_ms: f64,
    persist_ms: f64,
    commit_ms: f64,
    scan_read_ms: f64,
    scan_hash_ms: f64,
    reread_ms: f64,
    prune_ms: f64,
    checkpoint_ms: f64,
    total_ms: f64,
    process_ms: f64,
}

fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut s = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(&mut s, "{:02x}", b);
    }
    s
}

fn unix_ms(time: SystemTime) -> i64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn read_file(path: &Path) -> Res<(Vec<u8>, i64)> {
    let meta = fs::metadata(path)?;
    let mtime_ms = meta.modified().map(unix_ms).unwrap_or(0);
    let bytes = fs::read(path)?;
    Ok((bytes, mtime_ms))
}

fn collect_files(root: &Path) -> Res<Vec<String>> {
    let mut files = Vec::new();
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| {
            if e.file_type().is_dir() {
                let name = e.file_name().to_string_lossy();
                return !matches!(name.as_ref(), ".git" | "node_modules" | "target");
            }
            true
        });
    for entry in walker {
        let entry = entry?;
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if Lang::from_path(path).is_none() {
            continue;
        }
        let rel = path.strip_prefix(root)?;
        let rel_str = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(part) => Some(part.to_string_lossy().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        files.push(rel_str);
    }
    files.sort();
    Ok(files)
}

fn normalize_rel(root: &Path, file: &str) -> Res<String> {
    let p = Path::new(file);
    let rel = if p.is_absolute() {
        p.strip_prefix(root)
            .map_err(|_| format!("--file is not inside corpus: {file}"))?
    } else {
        p
    };
    let rel_str = rel
        .components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(part.to_string_lossy().to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    if rel_str.is_empty() {
        return Err(format!("bad --file path: {file}").into());
    }
    if !root.join(&rel_str).is_file() {
        return Err(format!("--file does not exist under corpus: {rel_str}").into());
    }
    Ok(rel_str)
}

fn db_sidecar(db: &Path, suffix: &str) -> PathBuf {
    let mut os = db.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn size_of(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn db_sizes(db: &Path) -> Value {
    json!({
        "main_bytes": size_of(db),
        "wal_bytes": size_of(&db_sidecar(db, "-wal")),
        "shm_bytes": size_of(&db_sidecar(db, "-shm")),
    })
}

#[cfg(target_os = "macos")]
fn peak_rss_bytes() -> u64 {
    unsafe {
        let mut ru: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut ru) == 0 {
            ru.ru_maxrss as u64
        } else {
            0
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn peak_rss_bytes() -> u64 {
    unsafe {
        let mut ru: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut ru) == 0 {
            (ru.ru_maxrss as u64) * 1024
        } else {
            0
        }
    }
}

#[derive(Default, Serialize)]
struct LangStat {
    files: usize,
    bytes: u64,
    symbols: usize,
    parse_errors: usize,
}

#[derive(Default)]
struct Stats {
    file_count: usize,
    total_bytes: u64,
    symbol_count: usize,
    parse_error_files: usize,
    parse_error_paths: Vec<String>,
    collisions: usize,
    by_language: BTreeMap<String, LangStat>,
    by_kind: BTreeMap<String, usize>,
}

impl Stats {
    fn add(
        &mut self,
        path: &str,
        language: &str,
        byte_length: usize,
        parse_error: bool,
        collisions: usize,
        symbols: &[Symbol],
    ) {
        self.file_count += 1;
        self.total_bytes += byte_length as u64;
        self.symbol_count += symbols.len();
        if parse_error {
            self.parse_error_files += 1;
            self.parse_error_paths.push(path.to_string());
        }
        self.collisions += collisions;
        let entry = self.by_language.entry(language.to_string()).or_default();
        entry.files += 1;
        entry.bytes += byte_length as u64;
        entry.symbols += symbols.len();
        if parse_error {
            entry.parse_errors += 1;
        }
        for sym in symbols {
            *self.by_kind.entry(sym.kind.clone()).or_insert(0) += 1;
        }
    }
}

fn verify_db(conn: &Connection) -> Res<Value> {
    let files: i64 = conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?;
    let symbols: i64 = conn.query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))?;
    let fts_rows: i64 = conn.query_row("SELECT COUNT(*) FROM symbols_fts", [], |r| r.get(0))?;
    if fts_rows != symbols {
        return Err(
            format!("FTS row count mismatch: symbols={symbols}, symbols_fts={fts_rows}").into(),
        );
    }
    let sqlite_version: String = conn.query_row("SELECT sqlite_version()", [], |r| r.get(0))?;
    let quick_check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if quick_check != "ok" {
        return Err(format!("PRAGMA quick_check failed: {quick_check}").into());
    }

    let mut probe_name: Option<String> = conn
        .query_row(
            "SELECT name FROM symbols WHERE name GLOB '[A-Za-z]*' ORDER BY id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if probe_name.is_none() && symbols > 0 {
        probe_name = conn
            .query_row(
                "SELECT name FROM symbols WHERE length(name) > 0 ORDER BY id LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
    }
    let (probe, hits) = if let Some(name) = probe_name {
        let escaped = name.replace('"', "\"\"");
        let query = format!("\"{}\"", escaped);
        let hits: i64 = conn.query_row(
            "SELECT COUNT(*) FROM symbols_fts WHERE symbols_fts MATCH ?1",
            params![query],
            |r| r.get(0),
        )?;
        if hits <= 0 {
            return Err(format!("FTS MATCH probe for {name:?} returned no hits").into());
        }
        (Some(name), hits)
    } else {
        (None, 0)
    };

    Ok(json!({
        "db_files": files,
        "db_symbols": symbols,
        "db_fts_rows": fts_rows,
        "sqlite_version": sqlite_version,
        "quick_check": quick_check,
        "fts_probe_name": probe,
        "fts_probe_hits": hits,
    }))
}

fn finish_db(conn: &Connection, db_path: &Path, timings: &mut Timings) -> Res<(Value, Value)> {
    let before = db_sizes(db_path);
    let t = Instant::now();
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    timings.checkpoint_ms = elapsed_ms(t);
    let after = db_sizes(db_path);
    Ok((before, after))
}

// ---------------------------------------------------------------------------
// CLI modes
// ---------------------------------------------------------------------------

struct Opts {
    mode: String,
    corpus: PathBuf,
    db: PathBuf,
    file: Option<String>,
    json_out: Option<PathBuf>,
}

fn parse_args() -> Res<Opts> {
    let mut args = env::args().skip(1);
    let mode = args.next().ok_or("usage: rust-parse-poc <index|incremental|sync> --corpus DIR --db FILE [--file PATH] [--json OUT]")?;
    if mode == "--help" || mode == "-h" || mode == "help" {
        println!("usage: rust-parse-poc <index|incremental|sync> --corpus DIR --db FILE [--file PATH] [--json OUT]");
        std::process::exit(0);
    }
    let mut corpus: Option<PathBuf> = None;
    let mut db: Option<PathBuf> = None;
    let mut file: Option<String> = None;
    let mut json_out: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--corpus" => corpus = Some(PathBuf::from(args.next().ok_or("--corpus needs value")?)),
            "--db" => db = Some(PathBuf::from(args.next().ok_or("--db needs value")?)),
            "--file" => file = Some(args.next().ok_or("--file needs value")?),
            "--json" => json_out = Some(PathBuf::from(args.next().ok_or("--json needs value")?)),
            other => return Err(format!("unknown argument: {other}").into()),
        }
    }
    Ok(Opts {
        mode,
        corpus: corpus.ok_or("--corpus is required")?,
        db: db.ok_or("--db is required")?,
        file,
        json_out,
    })
}

fn cmd_index(opts: &Opts) -> Res<Value> {
    let t_all = Instant::now();
    let mut timings = Timings::default();

    let mut conn = open_db(&opts.db)?;
    let t = Instant::now();
    conn.execute_batch(RESET_SQL)?;
    conn.execute_batch(SCHEMA_SQL)?;
    timings.schema_ms = elapsed_ms(t);

    let t = Instant::now();
    let files = collect_files(&opts.corpus)?;
    timings.discovery_ms = elapsed_ms(t);

    let mut parsers = Parsers::new()?;
    let indexed_at = unix_ms(SystemTime::now()).to_string();
    let mut stats = Stats::default();

    {
        let tx = conn.transaction()?;
        let mut writer = Writer::new(&tx)?;
        for rel in &files {
            let abs = opts.corpus.join(rel);
            let lang = Lang::from_path(&abs).ok_or_else(|| format!("unsupported file: {rel}"))?;

            let t = Instant::now();
            let (bytes, mtime_ms) = read_file(&abs)?;
            timings.read_ms += elapsed_ms(t);

            let t = Instant::now();
            let hash = sha256_hex(&bytes);
            timings.hash_ms += elapsed_ms(t);

            let (symbols, parse_error, collisions, parse_ms, extract_ms) =
                extract_tree(parsers.get_mut(lang), lang, rel, &bytes);
            timings.parse_ms += parse_ms;
            timings.extract_ms += extract_ms;

            let t = Instant::now();
            writer.write_file(
                &tx,
                rel,
                lang.label(),
                &hash,
                bytes.len(),
                mtime_ms,
                &indexed_at,
                &symbols,
            )?;
            timings.persist_ms += elapsed_ms(t);

            stats.add(
                rel,
                lang.label(),
                bytes.len(),
                parse_error,
                collisions,
                &symbols,
            );
        }
        drop(writer);
        let t = Instant::now();
        tx.commit()?;
        timings.commit_ms = elapsed_ms(t);
    }

    timings.total_ms = elapsed_ms(t_all);

    let verification = verify_db(&conn)?;
    let (sizes_before, sizes_after) = finish_db(&conn, &opts.db, &mut timings)?;
    timings.process_ms = elapsed_ms(t_all);

    Ok(json!({
        "mode": "index",
        "corpus": opts.corpus.to_string_lossy(),
        "db": opts.db.to_string_lossy(),
        "file_count": stats.file_count,
        "total_bytes": stats.total_bytes,
        "symbol_count": stats.symbol_count,
        "parse_error_files": stats.parse_error_files,
        "parse_error_paths": stats.parse_error_paths,
        "symbol_id_collisions": stats.collisions,
        "by_language": stats.by_language,
        "by_kind": stats.by_kind,
        "timings_ms": timings,
        "db_size_before_checkpoint": sizes_before,
        "db_size_after_checkpoint": sizes_after,
        "peak_rss_bytes": peak_rss_bytes(),
        "verification": verification,
    }))
}

fn cmd_incremental(opts: &Opts) -> Res<Value> {
    let t_all = Instant::now();
    let mut timings = Timings::default();

    let mut conn = open_db(&opts.db)?;
    let t = Instant::now();
    conn.execute_batch(SCHEMA_SQL)?;
    timings.schema_ms = elapsed_ms(t);

    let file_arg = opts.file.as_deref().ok_or("incremental requires --file")?;
    let rel = normalize_rel(&opts.corpus, file_arg)?;
    let abs = opts.corpus.join(&rel);
    let lang = Lang::from_path(&abs).ok_or_else(|| format!("unsupported file: {rel}"))?;

    let t = Instant::now();
    let (bytes, mtime_ms) = read_file(&abs)?;
    timings.read_ms = elapsed_ms(t);

    let t = Instant::now();
    let hash = sha256_hex(&bytes);
    timings.hash_ms = elapsed_ms(t);

    let existing: Option<String> = conn
        .query_row(
            "SELECT content_hash FROM files WHERE path = ?1",
            params![rel],
            |r| r.get(0),
        )
        .optional()?;
    let changed = existing.as_deref() != Some(hash.as_str());

    let mut symbol_count = 0usize;
    let mut parse_error = false;
    let mut collisions = 0usize;
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();

    if changed {
        let mut parsers = Parsers::new()?;
        let (symbols, pe, col, parse_ms, extract_ms) =
            extract_tree(parsers.get_mut(lang), lang, &rel, &bytes);
        timings.parse_ms = parse_ms;
        timings.extract_ms = extract_ms;
        parse_error = pe;
        collisions = col;
        symbol_count = symbols.len();
        for sym in &symbols {
            *by_kind.entry(sym.kind.clone()).or_insert(0) += 1;
        }

        let indexed_at = unix_ms(SystemTime::now()).to_string();
        let tx = conn.transaction()?;
        {
            let mut writer = Writer::new(&tx)?;
            let t = Instant::now();
            writer.write_file(
                &tx,
                &rel,
                lang.label(),
                &hash,
                bytes.len(),
                mtime_ms,
                &indexed_at,
                &symbols,
            )?;
            timings.persist_ms = elapsed_ms(t);
        }
        let t = Instant::now();
        tx.commit()?;
        timings.commit_ms = elapsed_ms(t);
    }

    timings.total_ms = elapsed_ms(t_all);

    let verification = verify_db(&conn)?;
    let (sizes_before, sizes_after) = finish_db(&conn, &opts.db, &mut timings)?;
    timings.process_ms = elapsed_ms(t_all);

    Ok(json!({
        "mode": "incremental",
        "corpus": opts.corpus.to_string_lossy(),
        "db": opts.db.to_string_lossy(),
        "file": rel,
        "language": lang.label(),
        "changed": changed,
        "previous_hash": existing,
        "new_hash": hash,
        "symbol_count": symbol_count,
        "parse_error": parse_error,
        "symbol_id_collisions": collisions,
        "by_kind": by_kind,
        "timings_ms": timings,
        "db_size_before_checkpoint": sizes_before,
        "db_size_after_checkpoint": sizes_after,
        "peak_rss_bytes": peak_rss_bytes(),
        "verification": verification,
    }))
}

fn cmd_sync(opts: &Opts) -> Res<Value> {
    let t_all = Instant::now();
    let mut timings = Timings::default();

    let mut conn = open_db(&opts.db)?;
    let t = Instant::now();
    conn.execute_batch(SCHEMA_SQL)?;
    timings.schema_ms = elapsed_ms(t);

    let t = Instant::now();
    let files = collect_files(&opts.corpus)?;
    timings.discovery_ms = elapsed_ms(t);

    let mut existing: HashMap<String, String> = HashMap::new();
    {
        let mut stmt = conn.prepare("SELECT path, content_hash FROM files")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })?;
        for row in rows {
            let (path, hash) = row?;
            existing.insert(path, hash.unwrap_or_default());
        }
    }

    let scanned: HashSet<&str> = files.iter().map(String::as_str).collect();
    let mut deleted_paths: Vec<String> = existing
        .keys()
        .filter(|path| !scanned.contains(path.as_str()))
        .cloned()
        .collect();
    deleted_paths.sort();

    struct Changed {
        rel: String,
        lang: Lang,
        scan_hash: String,
    }

    let mut changed: Vec<Changed> = Vec::new();
    for rel in &files {
        let abs = opts.corpus.join(rel);
        let lang = Lang::from_path(&abs).ok_or_else(|| format!("unsupported file: {rel}"))?;
        let t = Instant::now();
        let (bytes, _mtime_ms) = read_file(&abs)?;
        timings.scan_read_ms += elapsed_ms(t);
        let t = Instant::now();
        let hash = sha256_hex(&bytes);
        timings.scan_hash_ms += elapsed_ms(t);
        if existing.get(rel).map(String::as_str) != Some(hash.as_str()) {
            changed.push(Changed {
                rel: rel.clone(),
                lang,
                scan_hash: hash,
            });
        }
    }

    let changed_paths: Vec<String> = changed.iter().map(|c| c.rel.clone()).collect();
    let mut symbol_count = 0usize;
    let mut parse_errors = 0usize;
    let mut parse_error_paths: Vec<String> = Vec::new();
    let mut kind_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut deleted_symbols = 0usize;
    let mut reread_hash_mismatches = 0usize;

    if !changed.is_empty() || !deleted_paths.is_empty() {
        let indexed_at = unix_ms(SystemTime::now()).to_string();
        let tx = conn.transaction()?;
        if !changed.is_empty() {
            let mut parsers = Parsers::new()?;
            let mut writer = Writer::new(&tx)?;
            for file in &changed {
                // Re-read one changed file at a time instead of retaining the
                // bytes of the whole changed set in memory; re-check the hash
                // so the stored row matches the bytes we actually parsed.
                let abs = opts.corpus.join(&file.rel);
                let t = Instant::now();
                let (bytes, mtime_ms) = read_file(&abs)?;
                let hash = sha256_hex(&bytes);
                timings.reread_ms += elapsed_ms(t);
                if hash != file.scan_hash {
                    reread_hash_mismatches += 1;
                }
                let (symbols, pe, _col, parse_ms, extract_ms) =
                    extract_tree(parsers.get_mut(file.lang), file.lang, &file.rel, &bytes);
                timings.parse_ms += parse_ms;
                timings.extract_ms += extract_ms;
                if pe {
                    parse_errors += 1;
                    parse_error_paths.push(file.rel.clone());
                }
                symbol_count += symbols.len();
                for sym in &symbols {
                    *kind_counts.entry(sym.kind.clone()).or_insert(0) += 1;
                }
                let t = Instant::now();
                writer.write_file(
                    &tx,
                    &file.rel,
                    file.lang.label(),
                    &hash,
                    bytes.len(),
                    mtime_ms,
                    &indexed_at,
                    &symbols,
                )?;
                timings.persist_ms += elapsed_ms(t);
            }
            drop(writer);
        }
        for rel in &deleted_paths {
            let count: i64 = tx.query_row(
                "SELECT COUNT(*) FROM symbols WHERE file_id IN (SELECT id FROM files WHERE path = ?1)",
                params![rel],
                |r| r.get(0),
            )?;
            deleted_symbols += count as usize;
            let t = Instant::now();
            // Delete symbols first so the symbols_ad FTS5 trigger fires.
            tx.execute(
                "DELETE FROM symbols WHERE file_id IN (SELECT id FROM files WHERE path = ?1)",
                params![rel],
            )?;
            tx.execute("DELETE FROM files WHERE path = ?1", params![rel])?;
            timings.prune_ms += elapsed_ms(t);
        }
        let t = Instant::now();
        tx.commit()?;
        timings.commit_ms = elapsed_ms(t);
    }

    timings.total_ms = elapsed_ms(t_all);

    let verification = verify_db(&conn)?;
    let (sizes_before, sizes_after) = finish_db(&conn, &opts.db, &mut timings)?;
    timings.process_ms = elapsed_ms(t_all);

    Ok(json!({
        "mode": "sync",
        "corpus": opts.corpus.to_string_lossy(),
        "db": opts.db.to_string_lossy(),
        "scanned_files": files.len(),
        "changed_files": changed.len(),
        "changed_paths": changed_paths,
        "deleted_files": deleted_paths.len(),
        "deleted_paths": deleted_paths,
        "deleted_symbols": deleted_symbols,
        "reread_hash_mismatches": reread_hash_mismatches,
        "symbol_count": symbol_count,
        "parse_error_files": parse_errors,
        "parse_error_paths": parse_error_paths,
        "by_kind": kind_counts,
        "timings_ms": timings,
        "db_size_before_checkpoint": sizes_before,
        "db_size_after_checkpoint": sizes_after,
        "peak_rss_bytes": peak_rss_bytes(),
        "verification": verification,
    }))
}

fn main() {
    let result = (|| -> Res<Value> {
        let opts = parse_args()?;
        match opts.mode.as_str() {
            "index" => cmd_index(&opts),
            "incremental" => cmd_incremental(&opts),
            "sync" => cmd_sync(&opts),
            other => Err(format!("unknown mode: {other}").into()),
        }
        .inspect(|value| {
            let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string());
            if let Some(out) = &opts.json_out {
                if let Some(parent) = out.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(out, &text);
            }
            println!("{text}");
        })
    })();

    if let Err(err) = result {
        eprintln!("rust-parse-poc error: {err}");
        std::process::exit(1);
    }
}
