// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Port of `extractTypeORMEntity` from
//! `src/indexer/plugins/integration/orm/typeorm/index.ts`.
//!
//! TypeORM entities are TypeScript/JavaScript classes decorated with
//! `@Entity()`. Columns become `orm_models.fields`; relation decorators
//! (`@OneToMany(() => Post)`, ...) become `orm_associations` rows. Like TS,
//! this pass produces no graph edges (the `typeorm_*` edge types are not
//! seeded in v37 and the plugin's `resolveEdges` returns `[]`).

use serde_json::{json, Map, Value};

use super::{IntegrationOutput, RawOrmAssociation, RawOrmModel};
use crate::regex_base::static_regex;

/// Extract a TypeORM entity model from TS/JS source, when one is present.
pub fn extract(source: &str) -> IntegrationOutput {
    let mut out = IntegrationOutput::new("typeorm");

    let entity_re = static_regex(
        r#"@Entity\s*\(\s*(?:['"]([^'"]+)['"]|\{[^}]*tableName\s*:\s*['"]([^'"]+)['"][^}]*\})?\s*\)[\s\S]*?class\s+(\w+)"#,
    )
    .expect("valid @Entity regex");
    let Some(entity_match) = entity_re.captures(source) else {
        return out;
    };

    let table_name = entity_match
        .get(1)
        .or_else(|| entity_match.get(2))
        .map(|m| m.as_str().to_string());
    let class_name = entity_match[3].to_string();

    let mut fields: Vec<Value> = Vec::new();
    let mut associations: Vec<RawOrmAssociation> = Vec::new();
    let mut indices: Vec<String> = Vec::new();

    let column_re = static_regex(
        r"@(PrimaryGeneratedColumn|PrimaryColumn|Column|CreateDateColumn|UpdateDateColumn|DeleteDateColumn)\s*(?:\([^)]*\))?\s*(?:\w+\s*[?!]?\s*:\s*[\w|]+\s*)*\s*(\w+)\s*[?!]?\s*:\s*([\w|\[\]<>]+)",
    )
    .expect("valid column regex");
    for col in column_re.captures_iter(source) {
        let decorator = &col[1];
        let field_name = &col[2];
        let field_type = &col[3];
        let mut field = Map::new();
        field.insert("name".into(), json!(field_name));
        field.insert("type".into(), json!(field_type));
        if decorator.starts_with("Primary") {
            field.insert("primaryKey".into(), json!(true));
        }
        match decorator {
            "PrimaryGeneratedColumn" => {
                field.insert("autoIncrement".into(), json!(true));
            }
            "CreateDateColumn" => {
                field.insert("createdAt".into(), json!(true));
            }
            "UpdateDateColumn" => {
                field.insert("updatedAt".into(), json!(true));
            }
            "DeleteDateColumn" => {
                field.insert("deletedAt".into(), json!(true));
            }
            _ => {}
        }
        fields.push(Value::Object(field));
    }

    let relation_re =
        static_regex(r"@(OneToMany|ManyToOne|OneToOne|ManyToMany)\s*\(\s*\(\)\s*=>\s*(\w+)")
            .expect("valid relation regex");
    for rel in relation_re.captures_iter(source) {
        associations.push(RawOrmAssociation {
            source_model_name: class_name.clone(),
            target_model_name: rel[2].to_string(),
            kind: rel[1].to_string(),
            options: None,
            line: None,
        });
    }

    let index_re = static_regex(r"@Index\s*\(\s*\[([^\]]+)\]").expect("valid @Index regex");
    for idx in index_re.captures_iter(source) {
        indices.push(idx[1].to_string());
    }

    let mut metadata = Map::new();
    if !indices.is_empty() {
        metadata.insert("indices".into(), json!(indices));
    }

    out.framework_role = Some("typeorm_entity".to_string());
    out.orm_models.push(RawOrmModel {
        name: class_name,
        orm: "typeorm".to_string(),
        collection_or_table: table_name,
        fields: Some(Value::Array(fields)),
        options: None,
        metadata: if metadata.is_empty() {
            None
        } else {
            Some(Value::Object(metadata))
        },
    });
    out.orm_associations = associations;

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_entity_columns_and_relations() {
        let src = r#"
import { Entity, PrimaryGeneratedColumn, Column, OneToMany, ManyToOne, Index } from 'typeorm';

@Entity('users')
export class User {
  @PrimaryGeneratedColumn()
  id: number;

  @Column({ unique: true })
  email: string;

  @OneToMany(() => Post, (post) => post.author)
  posts: Post[];
}
"#;
        let out = extract(src);
        assert_eq!(out.framework_role.as_deref(), Some("typeorm_entity"));
        assert_eq!(out.orm_models.len(), 1);
        let model = &out.orm_models[0];
        assert_eq!(model.name, "User");
        assert_eq!(model.orm, "typeorm");
        assert_eq!(model.collection_or_table.as_deref(), Some("users"));
        let fields = model.fields.as_ref().unwrap().as_array().unwrap();
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0]["name"], "id");
        assert_eq!(fields[0]["primaryKey"], true);
        assert_eq!(fields[0]["autoIncrement"], true);
        assert_eq!(fields[1]["name"], "email");
        assert_eq!(out.orm_associations.len(), 1);
        assert_eq!(out.orm_associations[0].source_model_name, "User");
        assert_eq!(out.orm_associations[0].target_model_name, "Post");
        assert_eq!(out.orm_associations[0].kind, "OneToMany");
        assert!(out.edges.is_empty());
    }

    #[test]
    fn ignores_non_entity_files() {
        let out = extract("export class Plain { x: number; }");
        assert!(out.orm_models.is_empty());
        assert!(out.framework_role.is_none());
    }

    #[test]
    fn parses_table_name_object_and_index_block() {
        let src = r#"
@Entity({ tableName: 'posts' })
@Index(["authorId", "title"])
export class Post {
  @Column()
  title: string;
}
"#;
        let out = extract(src);
        let model = &out.orm_models[0];
        assert_eq!(model.collection_or_table.as_deref(), Some("posts"));
        assert_eq!(
            model.metadata.as_ref().unwrap()["indices"],
            json!(["\"authorId\", \"title\""])
        );
    }
}
