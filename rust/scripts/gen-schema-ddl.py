#!/usr/bin/env python3
"""Regenerate rust/crates/trace-store/src/schema_ddl.rs from src/db/schema.ts.

The Rust store mirrors the TypeScript schema verbatim: the `DDL` template,
`SEED_NODE_TYPES` and `SEED_EDGE_TYPES` arrays are extracted from
`src/db/schema.ts` so a Rust-created database has the same tables, columns,
FTS5 virtual tables, triggers and seed edge types as the TS schema (v38 at
the time of writing).

Usage (from the repository root):
    python3 rust/scripts/gen-schema-ddl.py
    cargo test -p trace-store

When the TS schema version changes, update SCHEMA_VERSION in
`crates/trace-core/src/types.rs` and rerun this script; `schema.rs` asserts
the generated constant matches.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

EXPECTED_SCHEMA_VERSION = 38


def parse_seed_edges(block: str) -> list[tuple[str, str, str]]:
    # Split the array body into top-level `{ ... }` object literals.
    objects: list[str] = []
    depth = 0
    start = None
    for idx, ch in enumerate(block):
        if ch == "{":
            if depth == 0:
                start = idx
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0 and start is not None:
                objects.append(block[start : idx + 1])
                start = None

    def field(obj: str, name: str) -> str | None:
        match = re.search(
            rf"\b{name}\s*:\s*('(?:[^'\\]|\\.)*'|\"(?:[^\"\\]|\\.)*\")", obj
        )
        if not match:
            return None
        raw = match.group(1)
        if raw[0] == "'":
            body = raw[1:-1].replace("\\'", "'").replace('"', '\\"')
            return json.loads('"' + body + '"')
        return json.loads(raw)

    edges: list[tuple[str, str, str]] = []
    for obj in objects:
        name = field(obj, "name")
        category = field(obj, "category")
        description = field(obj, "description") or ""
        if not name or not category:
            raise SystemExit(f"failed to parse SEED_EDGE_TYPES object: {obj!r}")
        edges.append((name, category, description))
    return edges


def rs_str(value: str) -> str:
    return json.dumps(value, ensure_ascii=False)


def main() -> int:
    repo_root = Path(__file__).resolve().parents[2]
    schema_ts = repo_root / "src" / "db" / "schema.ts"
    out_path = (
        repo_root
        / "rust"
        / "crates"
        / "trace-store"
        / "src"
        / "schema_ddl.rs"
    )
    source = schema_ts.read_text(encoding="utf-8")

    version_match = re.search(r"const SCHEMA_VERSION\s*=\s*(\d+)\s*;", source)
    if not version_match:
        raise SystemExit("SCHEMA_VERSION not found in src/db/schema.ts")
    version = int(version_match.group(1))
    if version != EXPECTED_SCHEMA_VERSION:
        print(
            f"note: TS schema version is {version} (expected {EXPECTED_SCHEMA_VERSION}); "
            "update EXPECTED_SCHEMA_VERSION and trace-core SCHEMA_VERSION",
            file=sys.stderr,
        )

    ddl_start = source.index("const DDL = `")
    ddl_body_start = ddl_start + len("const DDL = `")
    ddl_end = source.index("`;", ddl_body_start)
    ddl = source[ddl_body_start:ddl_end]
    if "`" in ddl:
        raise SystemExit("DDL template contains a backtick; cannot copy verbatim")

    nodes_match = re.search(r"const SEED_NODE_TYPES = \[(.*?)\];", source, re.S)
    if not nodes_match:
        raise SystemExit("SEED_NODE_TYPES not found")
    node_types = re.findall(r"'([^']+)'", nodes_match.group(1))

    edges_match = re.search(r"const SEED_EDGE_TYPES = \[(.*?)\n\];", source, re.S)
    if not edges_match:
        raise SystemExit("SEED_EDGE_TYPES not found")
    edge_types = parse_seed_edges(edges_match.group(1))

    lines: list[str] = [
        f"// @generated from src/db/schema.ts (schema v{version}) by scripts — keep in sync with TS schema.",
        "// The DDL below is copied verbatim from the TypeScript `DDL` template so a Rust-created",
        f"// database has the same tables, columns, FTS5 virtual tables, triggers and indexes as TS v{version}.",
        "// Regenerate with: python3 rust/scripts/gen-schema-ddl.py",
        "",
        f"pub const SCHEMA_VERSION: i64 = {version};",
        "",
        "pub const SEED_NODE_TYPES: &[&str] = &[",
    ]
    lines += [f"    {rs_str(node)}," for node in node_types]
    lines += [
        "];",
        "",
        "/// (name, category, description) seeded into `edge_types` on fresh databases.",
        "pub const SEED_EDGE_TYPES: &[(&str, &str, &str)] = &[",
    ]
    lines += [
        f"    ({rs_str(name)}, {rs_str(category)}, {rs_str(description)}),"
        for name, category, description in edge_types
    ]
    lines += [
        "];",
        "",
        "/// Extra indexes that `seedDatabase()` creates after migrations (v9 columns).",
        'pub const SEED_EXTRA_INDEXES: &str = r#"',
        "CREATE INDEX IF NOT EXISTS idx_files_workspace ON files(workspace);",
        "CREATE INDEX IF NOT EXISTS idx_edges_cross_ws ON edges(is_cross_ws) WHERE is_cross_ws = 1;",
        '"#;',
        "",
        f"/// Verbatim copy of the TypeScript v{version} bootstrap DDL.",
        'pub const SCHEMA_DDL: &str = r###"' + ddl + '"###;',
        "",
    ]
    out_path.write_text("\n".join(lines), encoding="utf-8")
    print(
        f"wrote {out_path.relative_to(repo_root)} "
        f"(schema v{version}, {len(node_types)} node types, {len(edge_types)} edge types, {len(ddl)} DDL chars)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
