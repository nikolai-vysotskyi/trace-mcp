// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Port of `parsePrismaSchema` from
//! `src/indexer/plugins/integration/orm/prisma/index.ts`.
//!
//! Prisma schemas are plain text: `model`/`enum`/`type` blocks become
//! `orm_models` rows; `@relation` fields with `fields:` produce
//! `orm_associations`. No graph edges are produced (TS emits none; the
//! registry edge types `prisma_relation` are not seeded in v37 and are never
//! emitted by the TS plugin).

use serde_json::{json, Map, Value};

use super::{IntegrationOutput, RawOrmAssociation, RawOrmModel};
use crate::regex_base::static_regex;

/// Extract Prisma models, enums, and associations from a `.prisma` file.
pub fn extract(source: &str) -> IntegrationOutput {
    let mut out = IntegrationOutput::new("prisma");
    out.framework_role = Some("prisma_schema".to_string());

    // Strip line comments.
    let comment_re = static_regex(r"//[^\n]*").expect("valid comment regex");
    let stripped = comment_re.replace_all(source, "");

    let block_re =
        static_regex(r"\b(model|enum|type)\s+(\w+)\s*\{([^}]*)\}").expect("valid block regex");
    let map_re = static_regex(r#"@@map\s*\(\s*["']([^"']+)["']\s*\)"#).expect("valid @@map regex");
    let field_re = static_regex(r"^(\w+)\s+([\w?\[\]]+)(.*)?$").expect("valid field regex");
    let default_re = static_regex(r"@default\(([^)]+)\)").expect("valid default regex");
    let map_attr_re =
        static_regex(r#"@map\s*\(\s*["']([^"']+)["']\s*\)"#).expect("valid @map regex");
    let relation_name_re = static_regex(r#"@relation\s*\(\s*(?:name\s*:\s*)?["']([^"']+)["']"#)
        .expect("valid relation name regex");
    let fields_re = static_regex(r"fields\s*:\s*\[([^\]]+)\]").expect("valid fields regex");
    let references_re =
        static_regex(r"references\s*:\s*\[([^\]]+)\]").expect("valid references regex");
    let id_attr_re = static_regex(r"@id\b").expect("valid @id regex");
    let unique_attr_re = static_regex(r"@unique\b").expect("valid @unique regex");
    let updated_attr_re = static_regex(r"@updatedAt\b").expect("valid @updatedAt regex");
    let relation_attr_re = static_regex(r"@relation\b").expect("valid @relation regex");

    for caps in block_re.captures_iter(&stripped) {
        let block_kind = &caps[1];
        let block_name = &caps[2];
        let block_body = &caps[3];

        if block_kind == "enum" {
            let values: Vec<Value> = block_body
                .split('\n')
                .map(|l| l.trim())
                .filter(|l| !l.is_empty() && !l.starts_with("@@"))
                .map(|l| Value::String(l.to_string()))
                .collect();
            out.orm_models.push(RawOrmModel {
                name: block_name.to_string(),
                orm: "prisma".to_string(),
                collection_or_table: None,
                fields: None,
                options: None,
                metadata: Some(json!({ "kind": "enum", "values": values })),
            });
            continue;
        }

        let mut fields: Vec<Value> = Vec::new();
        let mut indices: Vec<String> = Vec::new();
        let mut table_name: Option<String> = None;

        for raw_line in block_body.split('\n') {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with("@@map(") {
                if let Some(m) = map_re.captures(line) {
                    table_name = Some(m[1].to_string());
                }
                continue;
            }
            if line.starts_with("@@index")
                || line.starts_with("@@unique")
                || line.starts_with("@@id")
            {
                indices.push(line.to_string());
                continue;
            }
            if line.starts_with("@@") {
                continue;
            }

            let Some(field_match) = field_re.captures(line) else {
                continue;
            };
            let field_name = &field_match[1];
            let field_type = &field_match[2];
            let attrs = field_match.get(3).map(|m| m.as_str()).unwrap_or("");
            if field_name.starts_with("@@") || field_name.starts_with("//") {
                continue;
            }

            let mut field = Map::new();
            let stripped_type = field_type.replacen('?', "", 1).replacen("[]", "", 1);
            field.insert("name".into(), json!(field_name));
            field.insert("type".into(), json!(stripped_type));
            field.insert("optional".into(), json!(field_type.contains('?')));
            field.insert("list".into(), json!(field_type.contains("[]")));
            if id_attr_re.is_match(attrs) {
                field.insert("id".into(), json!(true));
            }
            if unique_attr_re.is_match(attrs) {
                field.insert("unique".into(), json!(true));
            }
            if attrs.contains("@default") {
                if let Some(dm) = default_re.captures(attrs) {
                    field.insert("default".into(), json!(&dm[1]));
                }
            }
            if updated_attr_re.is_match(attrs) {
                field.insert("updatedAt".into(), json!(true));
            }
            if let Some(map_match) = map_attr_re.captures(attrs) {
                field.insert("columnName".into(), json!(&map_match[1]));
            }

            if relation_attr_re.is_match(attrs) {
                let rel_name = relation_name_re.captures(attrs);
                let fields_match = fields_re.captures(attrs);
                let references_match = references_re.captures(attrs);
                let target_type = stripped_type.clone();

                if let Some(fm) = &fields_match {
                    let mut options = Map::new();
                    if let Some(rn) = &rel_name {
                        options.insert("name".into(), json!(&rn[1]));
                    }
                    options.insert(
                        "fields".into(),
                        json!(fm[1]
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .collect::<Vec<_>>()),
                    );
                    options.insert(
                        "references".into(),
                        match &references_match {
                            Some(rm) => json!(rm[1]
                                .split(',')
                                .map(|s| s.trim().to_string())
                                .collect::<Vec<_>>()),
                            None => json!(Vec::<String>::new()),
                        },
                    );
                    out.orm_associations.push(RawOrmAssociation {
                        source_model_name: block_name.to_string(),
                        target_model_name: target_type.clone(),
                        kind: if field_type.contains("[]") {
                            "hasMany".to_string()
                        } else {
                            "belongsTo".to_string()
                        },
                        options: Some(Value::Object(options)),
                        line: None,
                    });
                }

                field.insert("relation".into(), json!(true));
                field.insert(
                    "relationType".into(),
                    json!(if field_type.contains("[]") {
                        "hasMany"
                    } else {
                        "belongsTo"
                    }),
                );
                field.insert("relationTarget".into(), json!(target_type));
            }

            fields.push(Value::Object(field));
        }

        let mut metadata = Map::new();
        metadata.insert("kind".into(), json!(block_kind));
        if !indices.is_empty() {
            metadata.insert("indices".into(), json!(indices));
        }

        out.orm_models.push(RawOrmModel {
            name: block_name.to_string(),
            orm: "prisma".to_string(),
            collection_or_table: table_name,
            fields: Some(Value::Array(fields)),
            options: None,
            metadata: Some(Value::Object(metadata)),
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA: &str = r#"
// Comment model { notAModel }
model User {
  id        Int      @id @default(autoincrement())
  email     String   @unique
  name      String?  @map("full_name")
  posts     Post[]
  profile   Profile?
}

model Post {
  id        Int     @id @default(autoincrement())
  title     String
  author    User    @relation(fields: [authorId], references: [id])
  authorId  Int
  tags      Tag[]
  @@map("posts")
  @@index([authorId])
}

model Profile {
  id     Int  @id
  userId Int  @unique
  user   User @relation(fields: [userId], references: [id])
}

enum Role {
  USER
  ADMIN
  @@map("roles")
}
"#;

    #[test]
    fn extracts_models_associations_and_enums() {
        let out = extract(SCHEMA);
        assert_eq!(out.framework_role.as_deref(), Some("prisma_schema"));
        assert_eq!(out.orm_models.len(), 4);
        let names: Vec<&str> = out.orm_models.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["User", "Post", "Profile", "Role"]);

        let post = out.orm_models.iter().find(|m| m.name == "Post").unwrap();
        assert_eq!(post.collection_or_table.as_deref(), Some("posts"));
        let fields = post.fields.as_ref().unwrap().as_array().unwrap();
        let author = fields
            .iter()
            .find(|f| f["name"] == "author")
            .expect("author field");
        assert_eq!(author["type"], "User");
        assert_eq!(author["relation"], true);
        assert_eq!(author["relationType"], "belongsTo");

        let role = out.orm_models.iter().find(|m| m.name == "Role").unwrap();
        assert_eq!(role.metadata.as_ref().unwrap()["kind"], "enum");
        assert_eq!(
            role.metadata.as_ref().unwrap()["values"],
            json!(["USER", "ADMIN"])
        );

        // Only the relation side that declares `fields:` becomes an association.
        assert_eq!(out.orm_associations.len(), 2);
        let post_assoc = out
            .orm_associations
            .iter()
            .find(|a| a.source_model_name == "Post")
            .unwrap();
        assert_eq!(post_assoc.target_model_name, "User");
        assert_eq!(post_assoc.kind, "belongsTo");
        assert_eq!(
            post_assoc.options.as_ref().unwrap()["fields"],
            json!(["authorId"])
        );
        assert_eq!(
            post_assoc.options.as_ref().unwrap()["references"],
            json!(["id"])
        );
    }
}
