// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Incremental web integration parity tests for `index_paths`.
//!
//! Every scenario maintains two identical fixture trees: one updated via
//! dirty-set `index_paths` and one updated via full-walk `index_repository`.
//! After each step the `index_paths` graph is compared against both the
//! full-walk graph and a fresh cold `index_repository` graph of the final file
//! tree (roles, routes, components, migrations, ORM models/associations, all
//! symbols, all edges with metadata/tier/confidence, and file metadata).

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use trace_index::{index_paths, index_repository, IndexOptions};
use trace_store::Store;
use trace_testkit::{write_file, TempDir};

fn fixture_tmp(label: &str, name: &str) -> TempDir {
    TempDir::from_fixture(
        &format!("web-inc-{label}-{name}"),
        &format!("integrations/web/{name}"),
    )
}

fn json_opt(raw: Option<String>) -> Value {
    raw.and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .unwrap_or(Value::Null)
}

fn node_desc(conn: &rusqlite::Connection, node_id: i64) -> String {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT node_type, ref_id FROM nodes WHERE id = ?1",
            [node_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .unwrap();
    let Some((nt, ref_id)) = row else {
        return format!("missing-node:{node_id}");
    };
    match nt.as_str() {
        "symbol" => conn
            .query_row(
                "SELECT symbol_id FROM symbols WHERE id = ?1",
                [ref_id],
                |r| r.get::<_, String>(0),
            )
            .map(|s| format!("symbol:{s}"))
            .unwrap_or_else(|_| format!("missing-symbol:{ref_id}")),
        "file" => conn
            .query_row("SELECT path FROM files WHERE id = ?1", [ref_id], |r| {
                r.get::<_, String>(0)
            })
            .map(|s| format!("file:{s}"))
            .unwrap_or_else(|_| format!("missing-file:{ref_id}")),
        "orm_model" => conn
            .query_row(
                "SELECT f.path, m.name, m.orm FROM orm_models m \
                 JOIN files f ON f.id = m.file_id WHERE m.id = ?1",
                [ref_id],
                |r| {
                    Ok(format!(
                        "{}|{}|{}",
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?
                    ))
                },
            )
            .map(|s| format!("orm:{s}"))
            .unwrap_or_else(|_| format!("missing-orm:{ref_id}")),
        other => format!("{other}:#{ref_id}"),
    }
}

fn sorted_values(mut rows: Vec<Value>) -> Vec<Value> {
    rows.sort_by_key(|v| serde_json::to_string(v).unwrap());
    rows
}

fn snapshot_db(db_path: &std::path::Path) -> Value {
    let store = Store::open(db_path).unwrap();
    let conn = store.connection();

    let mut files = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT path, language, framework_role, status, content_hash, byte_length, metadata \
                 FROM files",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "path": r.get::<_, String>(0)?,
                    "language": r.get::<_, Option<String>>(1)?,
                    "role": r.get::<_, Option<String>>(2)?,
                    "status": r.get::<_, Option<String>>(3)?,
                    "hash": r.get::<_, Option<String>>(4)?,
                    "len": r.get::<_, Option<i64>>(5)?,
                    "meta": json_opt(r.get::<_, Option<String>>(6)?),
                }))
            })
            .unwrap();
        for r in rows {
            files.push(r.unwrap());
        }
    }

    let mut symbols = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, s.symbol_id, s.name, s.kind, s.fqn, s.parent_id, s.signature, \
                 s.byte_start, s.byte_end, s.line_start, s.line_end, s.metadata \
                 FROM symbols s JOIN files f ON f.id = s.file_id",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, Option<i64>>(9)?,
                    r.get::<_, Option<i64>>(10)?,
                    r.get::<_, Option<String>>(11)?,
                ))
            })
            .unwrap();
        for r in rows {
            let (fp, sid, name, kind, fqn, pid, sig, bs, be, ls, le, meta) = r.unwrap();
            let parent: Option<String> = pid.and_then(|p| {
                conn.query_row("SELECT symbol_id FROM symbols WHERE id = ?1", [p], |r| {
                    r.get(0)
                })
                .ok()
            });
            symbols.push(json!({
                "file": fp, "id": sid, "name": name, "kind": kind, "fqn": fqn,
                "parent": parent, "sig": sig, "bs": bs, "be": be, "ls": ls, "le": le,
                "meta": json_opt(meta),
            }));
        }
    }

    let mut routes = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, r.method, r.uri, r.name, r.handler, r.controller_symbol_id, r.middleware, r.metadata, r.line \
                 FROM routes r LEFT JOIN files f ON f.id = r.file_id",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                ))
            })
            .unwrap();
        for r in rows {
            let (fp, method, uri, name, handler, csid, mw, meta, line) = r.unwrap();
            let csym: Option<String> = csid.and_then(|id| {
                conn.query_row("SELECT symbol_id FROM symbols WHERE id = ?1", [id], |r| {
                    r.get(0)
                })
                .ok()
            });
            routes.push(json!({
                "file": fp, "method": method, "uri": uri, "name": name, "handler": handler,
                "controller": csym, "mw": json_opt(mw), "meta": json_opt(meta), "line": line,
            }));
        }
    }

    let mut components = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, c.name, c.kind, c.props, c.emits, c.slots, c.composables, c.framework \
                 FROM components c JOIN files f ON f.id = c.file_id",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "file": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?,
                    "kind": r.get::<_, String>(2)?, "props": json_opt(r.get::<_, Option<String>>(3)?),
                    "emits": json_opt(r.get::<_, Option<String>>(4)?),
                    "slots": json_opt(r.get::<_, Option<String>>(5)?),
                    "comp": json_opt(r.get::<_, Option<String>>(6)?),
                    "fw": r.get::<_, String>(7)?,
                }))
            })
            .unwrap();
        for r in rows {
            components.push(r.unwrap());
        }
    }

    let mut migrations = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, m.table_name, m.operation, m.columns, m.indices, m.timestamp \
                 FROM migrations m JOIN files f ON f.id = m.file_id",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "file": r.get::<_, String>(0)?, "table": r.get::<_, String>(1)?,
                    "op": r.get::<_, String>(2)?, "cols": json_opt(r.get::<_, Option<String>>(3)?),
                    "idx": json_opt(r.get::<_, Option<String>>(4)?), "ts": r.get::<_, Option<String>>(5)?,
                }))
            })
            .unwrap();
        for r in rows {
            migrations.push(r.unwrap());
        }
    }

    let mut orm_models = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT f.path, m.name, m.orm, m.collection_or_table, m.fields, m.options, m.metadata \
                 FROM orm_models m JOIN files f ON f.id = m.file_id",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "file": r.get::<_, String>(0)?, "name": r.get::<_, String>(1)?,
                    "orm": r.get::<_, String>(2)?, "col": r.get::<_, Option<String>>(3)?,
                    "fields": json_opt(r.get::<_, Option<String>>(4)?),
                    "opts": json_opt(r.get::<_, Option<String>>(5)?),
                    "meta": json_opt(r.get::<_, Option<String>>(6)?),
                }))
            })
            .unwrap();
        for r in rows {
            orm_models.push(r.unwrap());
        }
    }

    let mut orm_associations = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT sf.path, sm.name, sm.orm, a.target_model_id, a.target_model_name, a.kind, a.options, a.line \
                 FROM orm_associations a JOIN orm_models sm ON sm.id = a.source_model_id \
                 JOIN files sf ON sf.id = sm.file_id",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                ))
            })
            .unwrap();
        for r in rows {
            let (fp, sname, sorm, tid, tname, kind, opts, line) = r.unwrap();
            let resolved: Option<Value> = tid.and_then(|id| {
                conn.query_row(
                    "SELECT f.path, m.name, m.orm FROM orm_models m JOIN files f ON f.id = m.file_id WHERE m.id = ?1",
                    [id],
                    |r| Ok(json!([r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?])),
                )
                .ok()
            });
            orm_associations.push(json!({
                "file": fp, "src": sname, "src_orm": sorm, "resolved_target": resolved,
                "target": tname, "kind": kind, "opts": json_opt(opts), "line": line,
            }));
        }
    }

    let mut edges = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "SELECT et.name, e.source_node_id, e.target_node_id, e.resolved, e.resolution_tier, e.confidence, e.metadata \
                 FROM edges e JOIN edge_types et ON et.id = e.edge_type_id",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, f64>(5)?,
                    r.get::<_, Option<String>>(6)?,
                ))
            })
            .unwrap();
        for r in rows {
            let (et, s, t, res, tier, conf, meta) = r.unwrap();
            edges.push(json!({
                "type": et, "src": node_desc(conn, s), "tgt": node_desc(conn, t),
                "res": res, "tier": tier, "conf": (conf * 1000.0).round() / 1000.0,
                "meta": json_opt(meta),
            }));
        }
    }

    let orphan_nodes: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM nodes n WHERE \
             (n.node_type = 'symbol' AND NOT EXISTS (SELECT 1 FROM symbols s WHERE s.id = n.ref_id)) OR \
             (n.node_type = 'file' AND NOT EXISTS (SELECT 1 FROM files f WHERE f.id = n.ref_id)) OR \
             (n.node_type = 'orm_model' AND NOT EXISTS (SELECT 1 FROM orm_models m WHERE m.id = n.ref_id)) OR \
             (n.node_type = 'route' AND NOT EXISTS (SELECT 1 FROM routes r WHERE r.id = n.ref_id)) OR \
             (n.node_type = 'component' AND NOT EXISTS (SELECT 1 FROM components c WHERE c.id = n.ref_id)) OR \
             (n.node_type = 'migration' AND NOT EXISTS (SELECT 1 FROM migrations m WHERE m.id = n.ref_id))",
            [],
            |r| r.get(0),
        )
        .unwrap();

    json!({
        "files": sorted_values(files),
        "symbols": sorted_values(symbols),
        "routes": sorted_values(routes),
        "components": sorted_values(components),
        "migrations": sorted_values(migrations),
        "orm_models": sorted_values(orm_models),
        "orm_associations": sorted_values(orm_associations),
        "edges": sorted_values(edges),
        "orphan_nodes": orphan_nodes,
    })
}

fn assert_snapshot_eq(actual: &Value, expected: &Value, label: &str) {
    for key in [
        "files",
        "symbols",
        "routes",
        "components",
        "migrations",
        "orm_models",
        "orm_associations",
        "edges",
        "orphan_nodes",
    ] {
        if actual[key] == expected[key] {
            continue;
        }
        let mut msg = format!("graph mismatch on `{key}` ({label})\n");
        if let (Some(a), Some(b)) = (actual[key].as_array(), expected[key].as_array()) {
            let aset: HashMap<String, usize> = {
                let mut m = HashMap::new();
                for v in a {
                    *m.entry(v.to_string()).or_insert(0) += 1;
                }
                m
            };
            let bset: HashMap<String, usize> = {
                let mut m = HashMap::new();
                for v in b {
                    *m.entry(v.to_string()).or_insert(0) += 1;
                }
                m
            };
            let mut only_a = Vec::new();
            let mut only_b = Vec::new();
            for (k, n) in &aset {
                let bn = bset.get(k).copied().unwrap_or(0);
                if *n > bn {
                    only_a.push(format!("{} (x{})", k, n - bn));
                }
            }
            for (k, n) in &bset {
                let an = aset.get(k).copied().unwrap_or(0);
                if *n > an {
                    only_b.push(format!("{} (x{})", k, n - an));
                }
            }
            only_a.sort();
            only_b.sort();
            msg.push_str(&format!("only in actual ({}):\n", only_a.len()));
            for line in only_a.iter().take(8) {
                msg.push_str(&format!("  - {line}\n"));
            }
            msg.push_str(&format!("only in expected ({}):\n", only_b.len()));
            for line in only_b.iter().take(8) {
                msg.push_str(&format!("  + {line}\n"));
            }
        } else {
            msg.push_str(&format!(
                "actual={} expected={}",
                actual[key], expected[key]
            ));
        }
        panic!("{msg}");
    }
}

struct Env {
    inc_tmp: TempDir,
    walk_tmp: TempDir,
    ref_tmp: TempDir,
    inc_db: PathBuf,
    walk_db: PathBuf,
    cold_counter: usize,
}

impl Env {
    fn new(fixture: &str) -> Self {
        let inc_tmp = fixture_tmp("inc", fixture);
        let walk_tmp = fixture_tmp("walk", fixture);
        let ref_tmp = TempDir::new(&format!("web-inc-cold-{fixture}"));
        let inc_db = inc_tmp.path().join(".index/inc.db");
        let walk_db = walk_tmp.path().join(".index/walk.db");
        let options_inc = IndexOptions::new(inc_tmp.path(), &inc_db);
        let options_walk = IndexOptions::new(walk_tmp.path(), &walk_db);
        let r1 = index_repository(&options_inc).unwrap();
        let r2 = index_repository(&options_walk).unwrap();
        assert_eq!(r1.files_failed, 0, "{:?}", r1.errors);
        assert_eq!(r2.files_failed, 0, "{:?}", r2.errors);
        assert_snapshot_eq(
            &snapshot_db(&inc_db),
            &snapshot_db(&walk_db),
            "initial cold inc vs walk",
        );
        Self {
            inc_tmp,
            walk_tmp,
            ref_tmp,
            inc_db,
            walk_db,
            cold_counter: 0,
        }
    }

    fn inc_options(&self) -> IndexOptions {
        IndexOptions::new(self.inc_tmp.path(), &self.inc_db)
    }

    fn walk_options(&self) -> IndexOptions {
        IndexOptions::new(self.walk_tmp.path(), &self.walk_db)
    }

    fn apply_fs(&mut self, rel: &str, f: &dyn Fn(Option<String>) -> Option<String>) {
        let inc_path = self.inc_tmp.join(rel);
        let walk_path = self.walk_tmp.join(rel);
        let current = fs::read_to_string(&inc_path).ok();
        let next = f(current);
        for p in [&inc_path, &walk_path] {
            match &next {
                Some(content) => {
                    write_file(
                        p.parent().unwrap(),
                        p.file_name().unwrap().to_str().unwrap(),
                        content,
                    );
                }
                None => {
                    let _ = fs::remove_file(p);
                }
            }
        }
    }

    /// Run one or more dirty paths through `index_paths` on the inc side and
    /// full `index_repository` on the walk side, then verify three-way parity.
    fn run_dirty(&mut self, dirty: &[&str], label: &str) {
        let options_inc = self.inc_options();
        let paths: Vec<String> = dirty.iter().map(|s| s.to_string()).collect();
        let report = index_paths(&options_inc, &paths).unwrap();
        assert_eq!(report.files_failed, 0, "{label}: {:?}", report.errors);

        let options_walk = self.walk_options();
        let wreport = index_repository(&options_walk).unwrap();
        assert_eq!(wreport.files_failed, 0, "{label}: {:?}", wreport.errors);

        let inc_snap = snapshot_db(&self.inc_db);
        let walk_snap = snapshot_db(&self.walk_db);
        assert_snapshot_eq(&inc_snap, &walk_snap, &format!("{label}: inc vs full walk"));

        self.cold_counter += 1;
        let cold_db = self.ref_tmp.join(&format!("cold_{}.db", self.cold_counter));
        let cold_opts = IndexOptions::new(self.walk_tmp.path(), &cold_db);
        let creport = index_repository(&cold_opts).unwrap();
        assert_eq!(creport.files_failed, 0, "{label}: {:?}", creport.errors);
        let cold_snap = snapshot_db(&cold_db);
        assert_snapshot_eq(&inc_snap, &cold_snap, &format!("{label}: inc vs cold"));
    }

    fn edit_one(&mut self, rel: &str, append: &str, label: &str) {
        self.apply_fs(rel, &|cur| {
            Some(format!("{}\n{append}\n", cur.unwrap_or_default()))
        });
        self.run_dirty(&[rel], label);
    }
}

#[test]
fn next_app_index_paths_scoped_parity() {
    let mut env = Env::new("next-app");

    // 1. Edit an existing page's body and add a non-first export.
    env.edit_one(
        "app/users/[id]/page.tsx",
        "export const dynamic = 'force-dynamic';\nexport function helperUtil() { return 1; }",
        "edit page",
    );

    // 2. Add a new App Router page (only new path passed to index_paths).
    env.apply_fs("app/orders/[id]/page.tsx", &|_| {
        Some("export default function OrderPage() { return <div>Order</div>; }\n".to_string())
    });
    env.run_dirty(&["app/orders/[id]/page.tsx"], "add order page");

    // 3. Add a parallel route slot page under dashboard.
    env.apply_fs("app/dashboard/@billing/page.tsx", &|_| {
        Some("export default function BillingSlot() { return null; }\n".to_string())
    });
    env.run_dirty(&["app/dashboard/@billing/page.tsx"], "add parallel slot");

    // 4. Edit root layout (affects layout->page edges).
    env.edit_one(
        "app/layout.tsx",
        "export const metadataExtra = { title: 'x' };",
        "edit root layout",
    );

    // 5. Batch dirty set: edit two files at once (one unchanged dirty path too).
    env.apply_fs("app/page.tsx", &|cur| {
        Some(format!("{}\nexport const batchMark = 42;\n", cur.unwrap()))
    });
    env.apply_fs("pages/users/[id].tsx", &|cur| {
        Some(format!(
            "{}\nexport const getServerSideProps = async () => ({{ props: {{}} }});\n",
            cur.unwrap()
        ))
    });
    env.run_dirty(
        &["app/page.tsx", "pages/users/[id].tsx", "app/layout.tsx"],
        "batch dirty pages + unchanged layout",
    );

    // 6. Remove the newly added pages via index_paths (removal pruning).
    env.apply_fs("app/orders/[id]/page.tsx", &|_| None);
    env.apply_fs("app/dashboard/@billing/page.tsx", &|_| None);
    env.run_dirty(
        &[
            "app/orders/[id]/page.tsx",
            "app/dashboard/@billing/page.tsx",
        ],
        "remove added pages",
    );

    // 7. Non-Next file edit (react router) should leave Next edges intact.
    env.edit_one(
        "src/router.tsx",
        "export const routerExtra = true;",
        "edit non-next router file",
    );
}

#[test]
fn nuxt_app_index_paths_scoped_parity() {
    let mut env = Env::new("nuxt-app");

    // Pre-seed a page with a token that is not yet an exported composable.
    env.edit_one(
        "app/pages/about.vue",
        "",
        "touch about page (no-op content append newline)",
    );
    env.apply_fs("app/pages/about.vue", &|cur| {
        let mut s = cur.unwrap();
        if !s.contains("useBasket") {
            s = s.replace("<template>", "<template><!-- useBasket -->\n  ");
        }
        Some(s)
    });
    env.run_dirty(
        &["app/pages/about.vue"],
        "mention useBasket before it exists",
    );

    // Now add `useBasket` to the composables file ONLY (about.vue is NOT dirty):
    // global composable_map changes must still create nuxt_auto_imports for about.vue.
    env.edit_one(
        "app/composables/useAuth.ts",
        "export function useBasket() { return { items: [] }; }\n",
        "add useBasket composable only",
    );

    // Edit component template + a page -> check renders/references.
    env.apply_fs("app/components/AppHeader.vue", &|cur| {
        let s = cur.unwrap();
        Some(format!("{s}\n<!-- header edit -->\n"))
    });
    env.apply_fs("app/pages/index.vue", &|cur| {
        Some(format!("{}\n<!-- page edit -->\n", cur.unwrap()))
    });
    env.run_dirty(
        &["app/components/AppHeader.vue", "app/pages/index.vue"],
        "edit vue component and nuxt page",
    );

    // Middleware & layout map changes: add a named middleware file and reference in page.
    env.apply_fs("app/middleware/vip.ts", &|_| {
        Some("export default defineNuxtRouteMiddleware(() => {});\n".to_string())
    });
    env.apply_fs("app/pages/contact.vue", &|cur| {
        let s = cur.unwrap();
        let s = if s.contains("definePageMeta") {
            s
        } else {
            format!(
                "<script setup lang=\"ts\">definePageMeta({{ middleware: 'vip' }});</script>\n{s}"
            )
        };
        Some(s)
    });
    // Only pass the middleware file first, then page in next batch.
    env.run_dirty(&["app/middleware/vip.ts"], "add middleware file");
    env.run_dirty(&["app/pages/contact.vue"], "update contact page meta");

    // Server route add/remove + $fetch caller -> api_calls and implicit nuxt_server_route.
    env.apply_fs("server/api/orders.get.ts", &|_| {
        Some("export default defineEventHandler(() => [{ id: 1 }]);\n".to_string())
    });
    env.run_dirty(&["server/api/orders.get.ts"], "add server api route");

    env.apply_fs("app/pages/users/[id].vue", &|cur| {
        let mut s = cur.unwrap();
        s.push_str("\n<script setup lang=\"ts\">await $fetch('/api/orders');</script>\n");
        Some(s)
    });
    env.run_dirty(&["app/pages/users/[id].vue"], "page fetches new api route");

    env.apply_fs("server/api/orders.get.ts", &|_| None);
    env.run_dirty(&["server/api/orders.get.ts"], "remove server api route");

    // Plugin fan-out (plugin_registered).
    env.apply_fs("app/plugins/metrics.ts", &|_| {
        Some("export default defineNuxtPlugin(() => {});\n".to_string())
    });
    env.run_dirty(&["app/plugins/metrics.ts"], "add nuxt plugin");
}

#[test]
fn nestjs_and_validation_index_paths_scoped_parity() {
    {
        let mut env = Env::new("nestjs-app");
        // Rename UsersService class -> non-dirty controller's nest_injects target changes/drops.
        env.apply_fs("src/nest/users.service.ts", &|cur| {
            Some(cur.unwrap().replace("UsersService", "UsersServiceV2"))
        });
        env.run_dirty(&["src/nest/users.service.ts"], "rename UsersService class");

        // Update controller to inject the new name (only controller dirty).
        env.apply_fs("src/nest/users.controller.ts", &|cur| {
            Some(cur.unwrap().replace("UsersService", "UsersServiceV2"))
        });
        env.run_dirty(&["src/nest/users.controller.ts"], "inject renamed service");

        // Add new provider file and inject from gateway or module.
        env.apply_fs("src/nest/audit.service.ts", &|_| {
            Some("import { Injectable } from '@nestjs/common';\n@Injectable()\nexport class AuditService {}\n".to_string())
        });
        env.run_dirty(&["src/nest/audit.service.ts"], "add audit service provider");
        env.edit_one(
            "src/nest/users.module.ts",
            "// AuditService referenced\n",
            "touch users module",
        );
        env.apply_fs("src/nest/users.module.ts", &|cur| {
            Some(
                cur.unwrap()
                    .replace("imports: [", "imports: [AuditService, "),
            )
        });
        // Ensure module file references AuditService by name (resolve uses FQN/class name map).
        env.run_dirty(
            &["src/nest/users.module.ts"],
            "module references new provider",
        );
    }

    {
        let mut env = Env::new("validation-app");
        // Reference AddressDto2 in CreateUserDto before AddressDto2 class exists.
        env.apply_fs("src/validation/create-user.dto.ts", &|cur| {
            let s = cur.unwrap();
            Some(s.replace(
                "export class CreateUserDto {",
                "export class CreateUserDto {\n  @ValidateNested() address2?: AddressDto2;",
            ))
        });
        env.run_dirty(
            &["src/validation/create-user.dto.ts"],
            "dto references not-yet-existing class",
        );

        // Create AddressDto2 in a new file (only new file dirty) -> global classes map changes.
        env.apply_fs("src/validation/address2.dto.ts", &|_| {
            Some("import { IsString } from 'class-validator';\nexport class AddressDto2 {\n  @IsString()\n  city: string;\n}\n".to_string())
        });
        env.run_dirty(
            &["src/validation/address2.dto.ts"],
            "add AddressDto2 class file",
        );

        // Remove AddressDto2 file -> edges to it must disappear.
        env.apply_fs("src/validation/address2.dto.ts", &|_| None);
        env.run_dirty(
            &["src/validation/address2.dto.ts"],
            "remove AddressDto2 class file",
        );
    }
}

#[test]
fn orm_index_paths_scoped_parity() {
    let mut env = Env::new("orm-app");

    // Cross-file mongoose ref changes (non-dirty target model rows).
    env.apply_fs("mongoose/post.model.ts", &|cur| {
        Some(cur.unwrap().replace("ref: 'User'", "ref: 'Role'"))
    });
    env.run_dirty(&["mongoose/post.model.ts"], "change mongoose ref target");

    // Edit typeorm entity relations.
    env.edit_one(
        "typeorm/post.entity.ts",
        "export const extraTypeormConst = 1;",
        "edit typeorm post entity",
    );

    // Add brand-new ORM models with cross-file associations in a/b order.
    env.apply_fs("mongoose/aa.team.model.ts", &|_| {
        Some("import mongoose from 'mongoose';\nconst teamSchema = new mongoose.Schema({\n  lead: { type: mongoose.Schema.Types.ObjectId, ref: 'ZzTeamLead' },\n}, { collection: 'teams' });\nexport const Team = mongoose.model('Team', teamSchema);\n".to_string())
    });
    env.apply_fs("mongoose/zz.lead.model.ts", &|_| {
        Some("import mongoose from 'mongoose';\nconst leadSchema = new mongoose.Schema({\n  name: String,\n}, { collection: 'leads' });\nexport const ZzTeamLead = mongoose.model('ZzTeamLead', leadSchema);\n".to_string())
    });
    env.run_dirty(
        &["mongoose/aa.team.model.ts", "mongoose/zz.lead.model.ts"],
        "add mongoose team and lead models",
    );

    // Remove one model -> other model's association target_model_id and edges update.
    env.apply_fs("mongoose/zz.lead.model.ts", &|_| None);
    env.run_dirty(&["mongoose/zz.lead.model.ts"], "remove lead model");

    // Edit prisma schema (detection input file -> full-pass fallback must still be exact).
    env.edit_one(
        "prisma/schema.prisma",
        "\nmodel AuditLog {\n  id Int @id\n}\n",
        "edit prisma schema",
    );
}

#[test]
fn inertia_and_graphql_index_paths_scoped_parity() {
    {
        let mut env = Env::new("inertia-app");
        let controller = "app/Http/Controllers/UserController.php";
        // Point Inertia render at a Vue page that does not exist yet.
        env.apply_fs(controller, &|cur| {
            let s = cur.unwrap();
            Some(s.replace("Users/Index", "Reports/Quarterly"))
        });
        env.run_dirty(&[controller], "render page that does not exist yet");

        // Create the matching Vue page (only .vue dirty) -> inertia_renders to it appears.
        env.apply_fs("resources/js/Pages/Reports/Quarterly.vue", &|_| {
            Some("<template><div>Q</div></template>\n<script setup lang=\"ts\">const x = 1;</script>\n".to_string())
        });
        env.run_dirty(
            &["resources/js/Pages/Reports/Quarterly.vue"],
            "add rendered vue page",
        );

        // Delete the Vue page -> edge target gone.
        env.apply_fs("resources/js/Pages/Reports/Quarterly.vue", &|_| None);
        env.run_dirty(
            &["resources/js/Pages/Reports/Quarterly.vue"],
            "delete rendered vue page",
        );
    }

    {
        let mut env = Env::new("graphql-app");
        env.apply_fs("src/graphql/schema.ts", &|cur| {
            let s = cur.unwrap();
            Some(s.replace(
                "user:",
                "admin: (parent: any, args: any) => ({ id: 1 }),\n    user:",
            ))
        });
        env.run_dirty(&["src/graphql/schema.ts"], "add graphql resolver field");

        // New resolver file with unicode before resolver -> UTF-16 offsets + extra symbols.
        env.apply_fs("src/graphql/more.ts", &|_| {
            Some("// é 😀\nconst resolvers = {\n  Mutation: {\n    createItem: (parent, args, ctx) => args,\n  },\n};\n".to_string())
        });
        env.run_dirty(
            &["src/graphql/more.ts"],
            "add embedded graphql resolvers file",
        );

        // Edit non-GraphQL TS file -> unrelated GraphQL extra symbols stay intact and parity holds.
        env.edit_one(
            "src/graphql/schema.ts",
            "// trailing comment",
            "trailing edit schema",
        );

        // Remove extra symbols from more.ts (replace content with plain TS) -> tracked extras cleaned.
        env.apply_fs("src/graphql/more.ts", &|_| {
            Some("export const plain = 1;\n".to_string())
        });
        env.run_dirty(
            &["src/graphql/more.ts"],
            "strip graphql resolvers from file",
        );
    }
}

#[test]
fn express_noop_unsupported_and_legacy_fallback_cases() {
    let mut env = Env::new("express-app");

    // Unchanged dirty path: web pass skipped entirely.
    let report = index_paths(&env.inc_options(), &["src/express/app.ts"]).unwrap();
    assert_eq!(report.files_skipped, 1);
    assert_eq!(report.files_indexed, 0);
    assert_eq!(report.edges_inserted, 0);

    // Unsupported file dirty -> no pending and no fingerprint change -> no-op.
    write_file(env.inc_tmp.path(), "notes.json", "{\"a\":1}\n");
    write_file(env.walk_tmp.path(), "notes.json", "{\"a\":1}\n");
    env.run_dirty(&["notes.json"], "unsupported json dirty");

    // Edit + unchanged + removed mixed in one dirty set.
    env.apply_fs("src/express/app.ts", &|cur| {
        Some(format!(
            "{}\napp.get('/added', (req, res) => res.send('ok'));\n",
            cur.unwrap()
        ))
    });
    env.apply_fs("src/express/param.ts", &|_| None);
    env.run_dirty(
        &[
            "src/express/app.ts",
            "src/express/param.ts",
            "src/express/middleware.ts",
        ],
        "mixed edit + remove + unchanged",
    );

    // Package.json dependency removal via index_paths -> detection change -> full pass.
    env.apply_fs("package.json", &|cur| {
        let mut v: Value = serde_json::from_str(&cur.unwrap()).unwrap();
        v["dependencies"].as_object_mut().unwrap().remove("express");
        Some(serde_json::to_string_pretty(&v).unwrap())
    });
    env.run_dirty(
        &["package.json"],
        "remove express dependency via package.json",
    );

    // Restore express dep.
    env.apply_fs("package.json", &|cur| {
        let mut v: Value = serde_json::from_str(&cur.unwrap()).unwrap();
        v["dependencies"]
            .as_object_mut()
            .unwrap()
            .insert("express".into(), json!("^4.19.0"));
        Some(serde_json::to_string_pretty(&v).unwrap())
    });
    env.run_dirty(&["package.json"], "restore express dependency");

    // Simulate legacy DB (no scope ctx) and interrupted pass (no fingerprint).
    for db in [&env.inc_db, &env.walk_db] {
        let store = Store::open(db).unwrap();
        store
            .connection()
            .execute(
                "DELETE FROM repo_metadata WHERE key IN ('web_integrations_fingerprint', 'web_integrations_scope_ctx')",
                [],
            )
            .unwrap();
    }
    env.edit_one(
        "src/express/app.ts",
        "// recovery edit",
        "legacy/interrupted marker recovery",
    );

    // Now a second incremental run uses the populated scope ctx (scoped pass).
    env.edit_one(
        "src/express/app.ts",
        "app.get('/second-edit', (req, res) => res.send('ok'));\n",
        "second edit after context populated",
    );
}

#[test]
fn scoped_pass_leaves_unrelated_files_untouched() {
    // On graphql-app, `src/graphql/schema.ts` gets web extra symbols + META_SYMBOLS
    // tracking. Editing an unrelated file via index_paths must NOT delete/re-insert
    // those extra symbols (their row ids and nodes stay put), proving scoping.
    let tmp = fixture_tmp("untouched", "graphql-app");
    let db = tmp.join(".index/db.sqlite");
    let options = IndexOptions::new(tmp.path(), &db);
    index_repository(&options).unwrap();

    let extra_ids_before = symbol_db_ids(&tmp, "src/graphql/schema.ts");
    assert!(
        !extra_ids_before.is_empty(),
        "fixture has extra GraphQL symbols"
    );

    write_file(
        tmp.path(),
        "src/unrelated.ts",
        "export function unrelatedHelper(): number { return 123; }\n",
    );
    let report = index_paths(&options, &["src/unrelated.ts"]).unwrap();
    assert_eq!(report.files_indexed, 1, "{:?}", report.errors);

    let extra_ids_after = symbol_db_ids(&tmp, "src/graphql/schema.ts");
    assert_eq!(
        extra_ids_before, extra_ids_after,
        "unrelated file's GraphQL extra symbol rows must not be re-inserted"
    );

    // Compare against fresh cold index on the same final tree.
    let cold_dir = TempDir::new("web-inc-untouched-cold");
    let cold_db = cold_dir.join("cold.db");
    index_repository(&IndexOptions::new(tmp.path(), &cold_db)).unwrap();
    assert_snapshot_eq(
        &snapshot_db(&db),
        &snapshot_db(&cold_db),
        "scoped vs cold after unrelated edit",
    );
}

fn symbol_db_ids(tmp: &TempDir, rel: &str) -> Vec<i64> {
    let store = Store::open(tmp.join(".index/db.sqlite")).unwrap();
    let mut stmt = store
        .connection()
        .prepare(
            "SELECT s.id FROM symbols s JOIN files f ON f.id = s.file_id \
             WHERE f.path = ?1 AND (s.symbol_id LIKE '%@embedded%' OR s.metadata LIKE '%resolverType%') \
             ORDER BY s.id",
        )
        .unwrap();
    let rows: Vec<i64> = stmt
        .query_map([rel], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    rows
}

#[test]
fn nextjs_parallel_slot_parent_layout_add_remove_parity() {
    let tmp = TempDir::new("web-inc-parallel-slot-isolated");
    // Custom App Router subtree where `sub/layout.tsx` initially wins `parent_layout`.
    write_file(
        tmp.path(),
        "package.json",
        "{\"dependencies\":{\"next\":\"^15.0.0\",\"react\":\"^19.0.0\"}}\n",
    );
    write_file(
        tmp.path(),
        "app/dash/@billing/page.tsx",
        "export default function BillingSlot() { return <div>Slot</div>; }\n",
    );
    write_file(
        tmp.path(),
        "app/dash/sub/layout.tsx",
        "export default function SubLayout({ children }: any) { return children; }\n",
    );
    write_file(
        tmp.path(),
        "app/layout.tsx",
        "export default function RootLayout({ children }: any) { return children; }\n",
    );

    let db = tmp.join(".index/inc.db");
    let options = IndexOptions::new(tmp.path(), &db);
    index_repository(&options).unwrap();

    let slot_edges = |db: &std::path::Path| -> Value {
        let snap = snapshot_db(db);
        let mut edges: Vec<Value> = snap["edges"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["type"] == "next_parallel_slot")
            .cloned()
            .collect();
        edges.sort_by_key(|v| v.to_string());
        Value::Array(edges)
    };
    assert_eq!(
        slot_edges(&db).as_array().unwrap().len(),
        1,
        "initial sub/layout slot edge"
    );

    // Add `app/dash/layout.tsx` (wins `files.iter().find` over `app/dash/sub/layout.tsx`).
    write_file(
        tmp.path(),
        "app/dash/layout.tsx",
        "export default function DashLayout({ children }: any) { return children; }\n",
    );
    index_paths(&options, &["app/dash/layout.tsx"]).unwrap();

    let cold_dir = TempDir::new("web-inc-slot-cold1");
    let cold_db = cold_dir.join("cold.db");
    index_repository(&IndexOptions::new(tmp.path(), &cold_db)).unwrap();
    assert_snapshot_eq(
        &snapshot_db(&db),
        &snapshot_db(&cold_db),
        "after adding dash/layout",
    );
    assert_eq!(slot_edges(&db).as_array().unwrap().len(), 1);

    // Remove `app/dash/layout.tsx` -> parent layout reverts to `sub/layout`.
    fs::remove_file(tmp.join("app/dash/layout.tsx")).unwrap();
    index_paths(&options, &["app/dash/layout.tsx"]).unwrap();

    let cold_db2 = cold_dir.join("cold2.db");
    index_repository(&IndexOptions::new(tmp.path(), &cold_db2)).unwrap();
    assert_snapshot_eq(
        &snapshot_db(&db),
        &snapshot_db(&cold_db2),
        "after removing dash/layout",
    );
    assert_eq!(
        slot_edges(&db)[0]["src"],
        json!("symbol:app/dash/sub/layout.tsx::SubLayout#function")
    );
}

#[test]
fn failed_scoped_web_pass_invalidates_markers_and_next_run_heals() {
    let mut env = Env::new("next-app");
    // Modify a page so `index_paths` core persistence commits before web pass.
    env.apply_fs("app/page.tsx", &|cur| {
        Some(format!("{}\nexport const failingEdit = 1;\n", cur.unwrap()))
    });

    // Inject a failure on web Pass-2 `next_entry_point` inserts (not emitted by core).
    {
        let store = Store::open(&env.inc_db).unwrap();
        store
            .connection()
            .execute_batch(
                "CREATE TRIGGER fail_next_entry BEFORE INSERT ON edges \
                 WHEN NEW.edge_type_id IN (SELECT id FROM edge_types WHERE name = 'next_entry_point') \
                 BEGIN SELECT RAISE(FAIL, 'injected scoped web failure'); END;",
            )
            .unwrap();
    }

    let err = index_paths(&env.inc_options(), &["app/page.tsx"]);
    assert!(
        err.is_err(),
        "injected trigger must fail the scoped web pass"
    );

    {
        let store = Store::open(&env.inc_db).unwrap();
        let count: i64 = store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM repo_metadata WHERE key IN ('web_integrations_fingerprint', 'web_integrations_scope_ctx')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            count, 0,
            "both completion markers must be absent after failed tx"
        );
        store
            .connection()
            .execute_batch("DROP TRIGGER fail_next_entry;")
            .unwrap();
    }

    // Sync walk side to same disk edits, then run index_paths on an unrelated file:
    // missing fingerprint must force a full rebuild that heals app/page.tsx.
    index_repository(&env.walk_options()).unwrap();
    env.run_dirty(
        &["app/users/[id]/page.tsx"],
        "recovery run on unrelated path heals failed dirty file",
    );
}
