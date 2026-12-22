// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! ORM integrations: Prisma, Drizzle, TypeORM, Sequelize, Mongoose.
//!
//! Extraction mirrors `src/indexer/plugins/integration/orm/*`; graph edges
//! are emitted by the shared ORM association resolver (`persist::orm_association_edges`,
//! equivalent to `src/indexer/edge-resolvers/orm.ts`).

use regex::Regex;
use serde_json::{json, Map, Value};
use trace_core::Language;

use super::model::{FileExtraction, WebOrmAssociation, WebOrmModel};

fn ts_or_js(language: Language) -> bool {
    matches!(language, Language::TypeScript | Language::JavaScript)
}

fn split_items(raw: &str) -> Vec<Value> {
    raw.split(',')
        .map(|s| Value::String(s.trim().to_string()))
        .collect()
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (k, v) in pairs {
        if !v.is_null() {
            map.insert(k.to_string(), v);
        }
    }
    Value::Object(map)
}

fn opt_obj(pairs: Vec<(&str, Value)>) -> Option<Value> {
    if pairs.is_empty() {
        None
    } else {
        Some(obj(pairs))
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Prisma
// ─────────────────────────────────────────────────────────────────────────

pub fn extract_prisma(source: &str, language: Language) -> FileExtraction {
    if language != Language::Prisma {
        return FileExtraction::default();
    }
    let stripped = Regex::new(r"//[^\n]*").unwrap().replace_all(source, "");
    let block_re = Regex::new(r"\b(model|enum|type)\s+(\w+)\s*\{([^}]*)\}").unwrap();
    let mut models: Vec<WebOrmModel> = Vec::new();
    let mut associations: Vec<WebOrmAssociation> = Vec::new();

    for cap in block_re.captures_iter(&stripped) {
        let block_kind = &cap[1];
        let block_name = &cap[2];
        let block_body = &cap[3];

        if block_kind == "enum" {
            let values: Vec<Value> = block_body
                .split('\n')
                .map(|l| l.trim())
                .filter(|l| !l.is_empty() && !l.starts_with("@@"))
                .map(|l| Value::String(l.to_string()))
                .collect();
            models.push(WebOrmModel {
                name: block_name.to_string(),
                orm: "prisma".into(),
                metadata: Some(json!({ "kind": "enum", "values": values })),
                ..Default::default()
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
                if let Some(cap) = Regex::new(r#"@@map\s*\(\s*["']([^"']+)["']\s*\)"#)
                    .unwrap()
                    .captures(line)
                {
                    table_name = Some(cap[1].to_string());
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
            let Some(field_cap) = Regex::new(r"^(\w+)\s+([\w?\[\]]+)(.*)?$")
                .unwrap()
                .captures(line)
            else {
                continue;
            };
            let field_name = field_cap[1].to_string();
            let field_type = field_cap[2].to_string();
            let attrs = field_cap.get(3).map(|m| m.as_str()).unwrap_or("");
            if field_name.starts_with("@@") || field_name.starts_with("//") {
                continue;
            }

            let mut field = Map::new();
            field.insert("name".into(), json!(field_name));
            field.insert(
                "type".into(),
                json!(field_type.replace('?', "").replace("[]", "")),
            );
            field.insert("optional".into(), json!(field_type.contains('?')));
            field.insert("list".into(), json!(field_type.contains("[]")));

            if Regex::new(r"@id\b").unwrap().is_match(attrs) {
                field.insert("id".into(), json!(true));
            }
            if Regex::new(r"@unique\b").unwrap().is_match(attrs) {
                field.insert("unique".into(), json!(true));
            }
            if attrs.contains("@default") {
                if let Some(dm) = Regex::new(r"@default\(([^)]+)\)").unwrap().captures(attrs) {
                    field.insert("default".into(), json!(dm[1].to_string()));
                }
            }
            if Regex::new(r"@updatedAt\b").unwrap().is_match(attrs) {
                field.insert("updatedAt".into(), json!(true));
            }
            if let Some(mm) = Regex::new(r#"@map\s*\(\s*["']([^"']+)["']\s*\)"#)
                .unwrap()
                .captures(attrs)
            {
                field.insert("columnName".into(), json!(mm[1].to_string()));
            }

            if Regex::new(r"@relation\b").unwrap().is_match(attrs) {
                let rel_name = Regex::new(r#"@relation\s*\(\s*(?:name\s*:\s*)?["']([^"']+)["']"#)
                    .unwrap()
                    .captures(attrs)
                    .map(|c| c[1].to_string());
                let fields_match = Regex::new(r"fields\s*:\s*\[([^\]]+)\]")
                    .unwrap()
                    .captures(attrs)
                    .map(|c| split_items(&c[1]));
                let references_match = Regex::new(r"references\s*:\s*\[([^\]]+)\]")
                    .unwrap()
                    .captures(attrs)
                    .map(|c| split_items(&c[1]));
                let target_type = field_type.replace('?', "").replace("[]", "");
                let is_list = field_type.contains("[]");

                if let Some(fields) = fields_match {
                    let mut options = Map::new();
                    if let Some(name) = &rel_name {
                        options.insert("name".into(), json!(name));
                    }
                    options.insert("fields".into(), Value::Array(fields));
                    options.insert(
                        "references".into(),
                        Value::Array(references_match.unwrap_or_default()),
                    );
                    associations.push(WebOrmAssociation {
                        source_model_name: block_name.to_string(),
                        target_model_name: target_type.clone(),
                        kind: if is_list { "hasMany" } else { "belongsTo" }.into(),
                        options: Some(Value::Object(options)),
                        line: None,
                    });
                }
                field.insert("relation".into(), json!(true));
                field.insert(
                    "relationType".into(),
                    json!(if is_list { "hasMany" } else { "belongsTo" }),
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
        models.push(WebOrmModel {
            name: block_name.to_string(),
            orm: "prisma".into(),
            collection_or_table: table_name,
            fields: Some(Value::Array(fields)),
            options: None,
            metadata: Some(Value::Object(metadata)),
        });
    }

    FileExtraction {
        framework_role: Some("prisma_schema".into()),
        orm_models: models,
        orm_associations: associations,
        ..Default::default()
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Drizzle
// ─────────────────────────────────────────────────────────────────────────

fn to_model_name(var_name: &str) -> String {
    let stripped = var_name.trim_end_matches("Table");
    let stripped = stripped.strip_suffix('s').unwrap_or(stripped);
    let mut chars = stripped.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn extract_columns_body(source: &str, pos: usize) -> String {
    let bytes = source.as_bytes();
    let mut start = pos.min(source.len());
    while start < bytes.len() && bytes[start] != b'{' && bytes[start] != b'(' {
        start += 1;
    }
    if start >= bytes.len() {
        return String::new();
    }
    let open = bytes[start];
    let close = if open == b'{' { b'}' } else { b')' };
    let mut depth = 0i32;
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == open {
            depth += 1;
        } else if bytes[i] == close {
            depth -= 1;
            if depth == 0 {
                return source[start + 1..i].to_string();
            }
        }
        i += 1;
    }
    String::new()
}

pub fn extract_drizzle(source: &str, language: Language) -> FileExtraction {
    if !ts_or_js(language) {
        return FileExtraction::default();
    }
    if !Regex::new(r"(?:pgTable|mysqlTable|sqliteTable|mySqlTable)\s*\(")
        .unwrap()
        .is_match(source)
    {
        return FileExtraction::default();
    }
    let mut models: Vec<WebOrmModel> = Vec::new();
    let mut associations: Vec<WebOrmAssociation> = Vec::new();

    let table_re = Regex::new(
        r#"(?:export\s+)?(?:const|let)\s+(\w+)\s*=\s*(?:pgTable|mysqlTable|mySqlTable|sqliteTable)\s*\(\s*['"]([^'"]+)['"]\s*,"#,
    )
    .unwrap();
    for cap in table_re.captures_iter(source) {
        let var_name = cap[1].to_string();
        let table_name = cap[2].to_string();
        let whole = cap.get(0).unwrap();
        let body_start = whole.end();
        let columns_body = extract_columns_body(source, body_start);
        let fields = parse_drizzle_columns(&columns_body);
        models.push(WebOrmModel {
            name: to_model_name(&var_name),
            orm: "drizzle".into(),
            collection_or_table: Some(table_name),
            fields: Some(Value::Array(fields)),
            options: None,
            metadata: Some(json!({ "varName": var_name })),
        });
    }

    let rel_re = Regex::new(
        r#"(?:export\s+)?(?:const|let)\s+(\w+Relations)\s*=\s*relations\s*\(\s*(\w+)\s*,"#,
    )
    .unwrap();
    for cap in rel_re.captures_iter(source) {
        let whole = cap.get(0).unwrap();
        let source_var = &cap[2];
        let source_model = to_model_name(source_var);
        let start_pos = whole.end();
        let Some(arrow_rel) = source[start_pos..].find("=>") else {
            continue;
        };
        let arrow_pos = start_pos + arrow_rel + 2;
        let rel_body = extract_columns_body(source, arrow_pos);
        let one_re = Regex::new(r"\bone\s*\(\s*(\w+)").unwrap();
        let many_re = Regex::new(r"\bmany\s*\(\s*(\w+)").unwrap();
        for m in one_re.captures_iter(&rel_body) {
            associations.push(WebOrmAssociation {
                source_model_name: source_model.clone(),
                target_model_name: to_model_name(&m[1]),
                kind: "belongsTo".into(),
                options: None,
                line: None,
            });
        }
        for m in many_re.captures_iter(&rel_body) {
            associations.push(WebOrmAssociation {
                source_model_name: source_model.clone(),
                target_model_name: to_model_name(&m[1]),
                kind: "hasMany".into(),
                options: None,
                line: None,
            });
        }
    }

    if models.is_empty() {
        return FileExtraction::default();
    }
    FileExtraction {
        framework_role: Some("drizzle_schema".into()),
        orm_models: models,
        orm_associations: associations,
        ..Default::default()
    }
}

fn parse_drizzle_columns(body: &str) -> Vec<Value> {
    let mut fields = Vec::new();
    let re = Regex::new(r"(\w+)\s*:\s*(\w+)\s*\([^)]*\)([^\n,]*)").unwrap();
    for cap in re.captures_iter(body) {
        let name = &cap[1];
        if ["one", "many", "relations"].contains(&name) {
            continue;
        }
        let col_type = &cap[2];
        let chain = cap.get(3).map(|m| m.as_str()).unwrap_or("");
        let mut field = Map::new();
        field.insert("name".into(), json!(name));
        field.insert("type".into(), json!(col_type));
        if chain.contains(".primaryKey(") {
            field.insert("primaryKey".into(), json!(true));
        }
        if chain.contains(".notNull(") {
            field.insert("notNull".into(), json!(true));
        }
        if chain.contains(".unique(") {
            field.insert("unique".into(), json!(true));
        }
        if chain.contains(".default(") {
            if let Some(dm) = Regex::new(r"\.default\(([^)]+)\)").unwrap().captures(chain) {
                field.insert("default".into(), json!(dm[1].trim()));
            }
        }
        if chain.contains(".references(") {
            if let Some(rm) = Regex::new(r"\.references\s*\(\s*\(\)\s*=>\s*(\w+)\s*\.\s*(\w+)")
                .unwrap()
                .captures(chain)
            {
                field.insert("references".into(), json!(format!("{}.{}", &rm[1], &rm[2])));
            }
        }
        fields.push(Value::Object(field));
    }
    fields
}

// ─────────────────────────────────────────────────────────────────────────
// TypeORM
// ─────────────────────────────────────────────────────────────────────────

pub fn extract_typeorm(source: &str, language: Language) -> FileExtraction {
    if !ts_or_js(language) {
        return FileExtraction::default();
    }
    if !Regex::new(r"@Entity\s*\(").unwrap().is_match(source) {
        return FileExtraction::default();
    }
    let entity_re = Regex::new(
        r#"(?s)@Entity\s*\(\s*(?:['"]([^'"]+)['"]|\{[^}]*tableName\s*:\s*['"]([^'"]+)['"][^}]*\})?\s*\)[\s\S]*?class\s+(\w+)"#,
    )
    .unwrap();
    let Some(entity_cap) = entity_re.captures(source) else {
        return FileExtraction::default();
    };
    let table_name = entity_cap
        .get(1)
        .or_else(|| entity_cap.get(2))
        .map(|m| m.as_str().to_string());
    let class_name = entity_cap[3].to_string();

    let mut fields: Vec<Value> = Vec::new();
    let column_re = Regex::new(
        r"@(PrimaryGeneratedColumn|PrimaryColumn|Column|CreateDateColumn|UpdateDateColumn|DeleteDateColumn)\s*(?:\([^)]*\))?\s*(?:\w+\s*[?!]?\s*:\s*[\w|]+\s*)*\s*(\w+)\s*[?!]?\s*:\s*([\w|\[\]<>]+)",
    )
    .unwrap();
    for cap in column_re.captures_iter(source) {
        let decorator = &cap[1];
        let field_name = &cap[2];
        let field_type = &cap[3];
        let mut field = Map::new();
        field.insert("name".into(), json!(field_name));
        field.insert("type".into(), json!(field_type));
        if decorator.starts_with("Primary") {
            field.insert("primaryKey".into(), json!(true));
        }
        if decorator == "PrimaryGeneratedColumn" {
            field.insert("autoIncrement".into(), json!(true));
        }
        if decorator == "CreateDateColumn" {
            field.insert("createdAt".into(), json!(true));
        }
        if decorator == "UpdateDateColumn" {
            field.insert("updatedAt".into(), json!(true));
        }
        if decorator == "DeleteDateColumn" {
            field.insert("deletedAt".into(), json!(true));
        }
        fields.push(Value::Object(field));
    }

    let mut associations = Vec::new();
    let relation_re =
        Regex::new(r"@(OneToMany|ManyToOne|OneToOne|ManyToMany)\s*\(\s*\(\)\s*=>\s*(\w+)").unwrap();
    for cap in relation_re.captures_iter(source) {
        associations.push(WebOrmAssociation {
            source_model_name: class_name.clone(),
            target_model_name: cap[2].to_string(),
            kind: cap[1].to_string(),
            options: None,
            line: None,
        });
    }

    let index_re = Regex::new(r"@Index\s*\(\s*\[([^\]]+)").unwrap();
    let indices: Vec<Value> = index_re
        .captures_iter(source)
        .map(|c| Value::String(c[1].to_string()))
        .collect();
    let metadata = if indices.is_empty() {
        None
    } else {
        Some(json!({ "indices": indices }))
    };

    FileExtraction {
        framework_role: Some("typeorm_entity".into()),
        orm_models: vec![WebOrmModel {
            name: class_name,
            orm: "typeorm".into(),
            collection_or_table: table_name,
            fields: Some(Value::Array(fields)),
            options: None,
            metadata,
        }],
        orm_associations: associations,
        ..Default::default()
    }
}

// ─────────────────────────────────────────────────────────────────────────
// Sequelize
// ─────────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct SeqResult {
    models: Vec<WebOrmModel>,
    associations: Vec<WebOrmAssociation>,
}

fn parse_sequelize_fields(body: &str) -> Vec<Value> {
    let mut fields = Vec::new();
    let field_re = Regex::new(
        r"(\w+)\s*:\s*(?:\{([^{}]*(?:\{[^{}]*\}[^{}]*)*)\}|DataTypes\.(\w+)|(Sequelize\.(\w+)))",
    )
    .unwrap();
    for cap in field_re.captures_iter(body) {
        let name = &cap[1];
        if ["type", "references", "key", "model"].contains(&name) {
            continue;
        }
        if let Some(obj_m) = cap.get(2) {
            let field_body = obj_m.as_str();
            let mut field = Map::new();
            field.insert("name".into(), json!(name));
            if let Some(tm) = Regex::new(r"type\s*:\s*(?:DataTypes|Sequelize)\.(\w+)")
                .unwrap()
                .captures(field_body)
            {
                field.insert("type".into(), json!(tm[1].to_string()));
            }
            if Regex::new(r"allowNull\s*:\s*false")
                .unwrap()
                .is_match(field_body)
            {
                field.insert("allowNull".into(), json!(false));
            }
            if Regex::new(r"unique\s*:\s*true")
                .unwrap()
                .is_match(field_body)
            {
                field.insert("unique".into(), json!(true));
            }
            if Regex::new(r"primaryKey\s*:\s*true")
                .unwrap()
                .is_match(field_body)
            {
                field.insert("primaryKey".into(), json!(true));
            }
            if Regex::new(r"autoIncrement\s*:\s*true")
                .unwrap()
                .is_match(field_body)
            {
                field.insert("autoIncrement".into(), json!(true));
            }
            if let Some(rm) = Regex::new(r#"references\s*:\s*\{\s*model\s*:\s*['"](\w+)['"].*?\}"#)
                .unwrap()
                .captures(field_body)
            {
                field.insert("references".into(), json!(rm[1].to_string()));
            }
            if let Some(vm) = Regex::new(r"validate\s*:\s*\{([^}]+)\}")
                .unwrap()
                .captures(field_body)
            {
                let validators: Vec<Value> = Regex::new(r"(\w+)\s*:")
                    .unwrap()
                    .captures_iter(&vm[1])
                    .map(|c| Value::String(c[1].to_string()))
                    .collect();
                field.insert("validate".into(), Value::Array(validators));
            }
            fields.push(Value::Object(field));
        } else {
            let type_name = cap
                .get(3)
                .or_else(|| cap.get(5))
                .map(|m| m.as_str())
                .unwrap_or("");
            fields.push(json!({ "name": name, "type": type_name }));
        }
    }
    fields
}

fn parse_sequelize_options(body: &str) -> Map<String, Value> {
    let mut options = Map::new();
    if let Some(tm) = Regex::new(r#"tableName\s*:\s*['"]([^'"]+)['"]"#)
        .unwrap()
        .captures(body)
    {
        options.insert("tableName".into(), json!(tm[1].to_string()));
    }
    if Regex::new(r"paranoid\s*:\s*true").unwrap().is_match(body) {
        options.insert("paranoid".into(), json!(true));
    }
    if Regex::new(r"timestamps\s*:\s*true").unwrap().is_match(body) {
        options.insert("timestamps".into(), json!(true));
    }
    if Regex::new(r"timestamps\s*:\s*false")
        .unwrap()
        .is_match(body)
    {
        options.insert("timestamps".into(), json!(false));
    }
    options
}

fn extract_class_associations(source: &str, class_name: &str) -> Vec<WebOrmAssociation> {
    let mut out = Vec::new();
    let pattern = format!(
        r"(?:{}|this)\.(hasMany|belongsTo|belongsToMany|hasOne)\s*\(\s*(?:models\.)?(\w+)(?:\.\w+)?\s*(?:,\s*\{{([^}}]*)\}})?",
        regex::escape(class_name)
    );
    let Ok(re) = Regex::new(&pattern) else {
        return out;
    };
    for cap in re.captures_iter(source) {
        let kind = &cap[1];
        let target = cap[2].to_string();
        let options_str = cap.get(3).map(|m| m.as_str()).unwrap_or("");
        let mut options = Map::new();
        if let Some(m) = Regex::new(r#"foreignKey\s*:\s*['"](\w+)['"]"#)
            .unwrap()
            .captures(options_str)
        {
            options.insert("foreignKey".into(), json!(m[1].to_string()));
        }
        if let Some(m) = Regex::new(r#"as\s*:\s*['"](\w+)['"]"#)
            .unwrap()
            .captures(options_str)
        {
            options.insert("as".into(), json!(m[1].to_string()));
        }
        if let Some(m) = Regex::new(r#"through\s*:\s*['"](\w+)['"]"#)
            .unwrap()
            .captures(options_str)
        {
            options.insert("through".into(), json!(m[1].to_string()));
        }
        out.push(WebOrmAssociation {
            source_model_name: class_name.to_string(),
            target_model_name: target,
            kind: kind.to_string(),
            options: if options.is_empty() {
                None
            } else {
                Some(Value::Object(options))
            },
            line: None,
        });
    }
    out
}

fn extract_decorator_associations(source: &str, class_name: &str) -> Vec<WebOrmAssociation> {
    let mut out = Vec::new();
    let re = Regex::new(r"@(HasMany|BelongsTo|BelongsToMany|HasOne)\s*\(\s*\(\)\s*=>\s*(\w+)\s*\)")
        .unwrap();
    for cap in re.captures_iter(source) {
        let kind = match &cap[1] {
            "HasMany" => "hasMany",
            "BelongsTo" => "belongsTo",
            "BelongsToMany" => "belongsToMany",
            "HasOne" => "hasOne",
            other => other,
        };
        out.push(WebOrmAssociation {
            source_model_name: class_name.to_string(),
            target_model_name: cap[2].to_string(),
            kind: kind.to_string(),
            options: None,
            line: None,
        });
    }
    out
}

fn extract_hooks(source: &str, class_name: &str) -> Vec<Value> {
    let mut hooks = Vec::new();
    let pattern = format!(
        r"{}\.(before|after)(Create|Update|Destroy|Find|Validate|Save|Sync|BulkCreate|BulkUpdate|BulkDestroy)",
        regex::escape(class_name)
    );
    if let Ok(re) = Regex::new(&pattern) {
        for cap in re.captures_iter(source) {
            hooks.push(Value::String(format!("{}{}", &cap[1], &cap[2])));
        }
    }
    let hook_pattern = format!(
        r#"{}\.addHook\s*\(\s*['"]([^'"]+)['"]"#,
        regex::escape(class_name)
    );
    if let Ok(re) = Regex::new(&hook_pattern) {
        for cap in re.captures_iter(source) {
            hooks.push(Value::String(cap[1].to_string()));
        }
    }
    hooks
}

fn extract_scopes(source: &str, class_name: &str) -> Vec<Value> {
    let mut scopes = Vec::new();
    if let Some(block) = Regex::new(r"(?s)scopes\s*:\s*\{([\s\S]*?)\}")
        .unwrap()
        .captures(source)
    {
        for cap in Regex::new(r"(\w+)\s*:\s*\{")
            .unwrap()
            .captures_iter(&block[1])
        {
            scopes.push(Value::String(cap[1].to_string()));
        }
    }
    let pattern = format!(
        r#"{}\.addScope\s*\(\s*['"]([^'"]+)['"]"#,
        regex::escape(class_name)
    );
    if let Ok(re) = Regex::new(&pattern) {
        for cap in re.captures_iter(source) {
            scopes.push(Value::String(cap[1].to_string()));
        }
    }
    scopes
}

fn extract_sequelize_model(source: &str) -> Option<SeqResult> {
    // 1. Class-based v6+
    if let Some(class_cap) = Regex::new(r"class\s+(\w+)\s+extends\s+Model\s*\{")
        .unwrap()
        .captures(source)
    {
        let class_name = class_cap[1].to_string();
        let init_pattern = format!(
            r"(?s){}\.init\s*\(\s*\{{([\s\S]*?)\}}\s*,\s*\{{([\s\S]*?)\}}\s*\)",
            regex::escape(&class_name)
        );
        let init_cap = Regex::new(&init_pattern).unwrap().captures(source);
        if init_cap.is_some() || Regex::new(r"\bDataTypes\b").unwrap().is_match(source) {
            let fields = init_cap
                .as_ref()
                .map(|c| parse_sequelize_fields(&c[1]))
                .unwrap_or_default();
            let options = init_cap
                .as_ref()
                .map(|c| parse_sequelize_options(&c[2]))
                .unwrap_or_default();
            let associations = extract_class_associations(source, &class_name);
            let hooks = extract_hooks(source, &class_name);
            let scopes = extract_scopes(source, &class_name);
            let table_name = options
                .get("tableName")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            return Some(SeqResult {
                models: vec![WebOrmModel {
                    name: class_name,
                    orm: "sequelize".into(),
                    collection_or_table: table_name,
                    fields: Some(Value::Array(fields)),
                    options: if options.is_empty() {
                        None
                    } else {
                        Some(Value::Object(options))
                    },
                    metadata: Some(json!({
                        "hooks": hooks,
                        "scopes": scopes,
                        "style": "class-based",
                    })),
                }],
                associations,
            });
        }
    }

    // 2. define()
    let define_re = Regex::new(
        r#"(?s)sequelize\.define\s*\(\s*['"](\w+)['"]\s*,\s*\{([\s\S]*?)\}\s*(?:,\s*\{([\s\S]*?)\})?\s*\)"#,
    )
    .unwrap();
    if let Some(cap) = define_re.captures(source) {
        let model_name = cap[1].to_string();
        let fields = parse_sequelize_fields(&cap[2]);
        let options = cap
            .get(3)
            .map(|m| parse_sequelize_options(m.as_str()))
            .unwrap_or_default();
        let associations = extract_class_associations(source, &model_name);
        return Some(SeqResult {
            models: vec![WebOrmModel {
                name: model_name,
                orm: "sequelize".into(),
                collection_or_table: None,
                fields: Some(Value::Array(fields)),
                options: if options.is_empty() {
                    None
                } else {
                    Some(Value::Object(options))
                },
                metadata: Some(json!({ "style": "define" })),
            }],
            associations,
        });
    }

    // 3. sequelize-typescript decorators
    let decorator_re = Regex::new(
        r"(?s)@Table\s*(?:\(\s*\{([\s\S]*?)\}\s*\))?\s+export\s+class\s+(\w+)\s+extends\s+Model",
    )
    .unwrap();
    if let Some(cap) = decorator_re.captures(source) {
        let options_str = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let class_name = cap[2].to_string();
        let mut fields: Vec<Value> = Vec::new();
        let col_re =
            Regex::new(r"(?s)@Column\s*(?:\(\s*\{([\s\S]*?)\}\s*\))?\s*(\w+)\s*[?!]?\s*:\s*(\w+)")
                .unwrap();
        for col in col_re.captures_iter(source) {
            let col_options = col.get(1).map(|m| m.as_str()).unwrap_or("");
            let mut field = Map::new();
            field.insert("name".into(), json!(&col[2]));
            field.insert("type".into(), json!(&col[3]));
            if let Some(tm) = Regex::new(r"type\s*:\s*DataType\.(\w+)")
                .unwrap()
                .captures(col_options)
            {
                field.insert("dataType".into(), json!(tm[1].to_string()));
            }
            if Regex::new(r"allowNull\s*:\s*false")
                .unwrap()
                .is_match(col_options)
            {
                field.insert("allowNull".into(), json!(false));
            }
            fields.push(Value::Object(field));
        }
        let associations = extract_decorator_associations(source, &class_name);
        let table_name = Regex::new(r#"tableName\s*:\s*['"]([^'"]+)['"]"#)
            .unwrap()
            .captures(options_str)
            .map(|c| c[1].to_string());
        let paranoid = Regex::new(r"paranoid\s*:\s*true")
            .unwrap()
            .is_match(options_str);
        return Some(SeqResult {
            models: vec![WebOrmModel {
                name: class_name,
                orm: "sequelize".into(),
                collection_or_table: table_name,
                fields: Some(Value::Array(fields)),
                options: if paranoid {
                    Some(json!({ "paranoid": true }))
                } else {
                    None
                },
                metadata: Some(json!({ "style": "sequelize-typescript" })),
            }],
            associations,
        });
    }
    None
}

fn parse_column_def(name: &str, body: &str) -> Value {
    let mut field = Map::new();
    field.insert("name".into(), json!(name));
    if let Some(tm) = Regex::new(r"type\s*:\s*(?:Sequelize|DataTypes)\.(\w+)")
        .unwrap()
        .captures(body)
    {
        field.insert("type".into(), json!(tm[1].to_string()));
    }
    if Regex::new(r"primaryKey\s*:\s*true").unwrap().is_match(body) {
        field.insert("primaryKey".into(), json!(true));
    }
    if Regex::new(r"autoIncrement\s*:\s*true")
        .unwrap()
        .is_match(body)
    {
        field.insert("autoIncrement".into(), json!(true));
    }
    if Regex::new(r"allowNull\s*:\s*false").unwrap().is_match(body) {
        field.insert("allowNull".into(), json!(false));
    }
    if let Some(rm) = Regex::new(r#"references\s*:\s*\{\s*model\s*:\s*['"](\w+)['"]"#)
        .unwrap()
        .captures(body)
    {
        field.insert("references".into(), json!(rm[1].to_string()));
    }
    Value::Object(field)
}

fn extract_sequelize_migration(source: &str) -> Vec<WebOrmModel> {
    let mut models = Vec::new();
    let create_re = Regex::new(
        r#"(?s)queryInterface\.createTable\s*\(\s*['"](\w+)['"]\s*,\s*\{([\s\S]*?)\}\s*\)"#,
    )
    .unwrap();
    for cap in create_re.captures_iter(source) {
        let table_name = cap[1].to_string();
        let mut fields = Vec::new();
        let field_re = Regex::new(r"(\w+)\s*:\s*\{([^{}]*(?:\{[^{}]*\}[^{}]*)*)\}").unwrap();
        for f in field_re.captures_iter(&cap[2]) {
            fields.push(parse_column_def(&f[1], &f[2]));
        }
        models.push(WebOrmModel {
            name: table_name.clone(),
            orm: "sequelize".into(),
            collection_or_table: Some(table_name),
            fields: Some(Value::Array(fields)),
            options: None,
            metadata: Some(json!({ "source": "migration", "operation": "createTable" })),
        });
    }
    let add_col_re = Regex::new(
        r#"(?s)queryInterface\.addColumn\s*\(\s*['"](\w+)['"]\s*,\s*['"](\w+)['"]\s*,\s*\{([\s\S]*?)\}\s*\)"#,
    )
    .unwrap();
    for cap in add_col_re.captures_iter(source) {
        let table = cap[1].to_string();
        let column = cap[2].to_string();
        let field = parse_column_def(&column, &cap[3]);
        models.push(WebOrmModel {
            name: table.clone(),
            orm: "sequelize".into(),
            collection_or_table: Some(table),
            fields: Some(Value::Array(vec![field])),
            options: None,
            metadata: Some(json!({ "source": "migration", "operation": "addColumn" })),
        });
    }
    models
}

pub fn extract_sequelize(source: &str, file_path: &str, language: Language) -> FileExtraction {
    if !ts_or_js(language) {
        return FileExtraction::default();
    }
    let mut result = FileExtraction::default();
    if let Some(extracted) = extract_sequelize_model(source) {
        result.orm_models = extracted.models;
        result.orm_associations = extracted.associations;
        result.framework_role = Some("sequelize_model".into());
    }
    let base = file_path.rsplit('/').next().unwrap_or(file_path);
    let is_migration = Regex::new(r"migrations?/").unwrap().is_match(file_path)
        && base.chars().any(|c| c.is_ascii_digit());
    if is_migration {
        let models = extract_sequelize_migration(source);
        if !models.is_empty() {
            result.orm_models = models;
            result.framework_role = Some("sequelize_migration".into());
        }
    }
    result
}

// ─────────────────────────────────────────────────────────────────────────
// Mongoose
// ─────────────────────────────────────────────────────────────────────────

fn parse_mongoose_fields(body: &str) -> Vec<Value> {
    let mut fields = Vec::new();
    let field_re = Regex::new(
        r"(\w+)\s*:\s*(?:\[\s*\{([^{}]*(?:\{[^{}]*\}[^{}]*)*)\}\s*\]|\{([^{}]*(?:\{[^{}]*\}[^{}]*)*)\}|(\w[\w.]*(?:\.\w+)*)(?:\s*,)?)",
    )
    .unwrap();
    for cap in field_re.captures_iter(body) {
        let field_name = &cap[1];
        if [
            "type", "ref", "required", "default", "enum", "unique", "index", "select", "validate",
        ]
        .contains(&field_name)
        {
            continue;
        }
        if let Some(array_body) = cap.get(2) {
            let mut field = Map::new();
            field.insert("name".into(), json!(field_name));
            field.insert("isArray".into(), json!(true));
            let body = array_body.as_str();
            if let Some(m) = Regex::new(r"type\s*:\s*([\w.]+(?:\.\w+)*)")
                .unwrap()
                .captures(body)
            {
                field.insert("type".into(), json!(m[1].to_string()));
            }
            if let Some(m) = Regex::new(r#"ref\s*:\s*['"]([^'"]+)['"]"#)
                .unwrap()
                .captures(body)
            {
                field.insert("ref".into(), json!(m[1].to_string()));
            }
            if Regex::new(r"required\s*:\s*true").unwrap().is_match(body) {
                field.insert("required".into(), json!(true));
            }
            fields.push(Value::Object(field));
        } else if let Some(obj_body) = cap.get(3) {
            let body = obj_body.as_str();
            let mut field = Map::new();
            field.insert("name".into(), json!(field_name));
            if let Some(m) = Regex::new(r"type\s*:\s*([\w.]+(?:\.\w+)*)")
                .unwrap()
                .captures(body)
            {
                field.insert("type".into(), json!(m[1].to_string()));
            }
            if let Some(m) = Regex::new(r#"ref\s*:\s*['"]([^'"]+)['"]"#)
                .unwrap()
                .captures(body)
            {
                field.insert("ref".into(), json!(m[1].to_string()));
            }
            if Regex::new(r"required\s*:\s*true").unwrap().is_match(body) {
                field.insert("required".into(), json!(true));
            }
            if Regex::new(r"unique\s*:\s*true").unwrap().is_match(body) {
                field.insert("unique".into(), json!(true));
            }
            if Regex::new(r"index\s*:\s*true").unwrap().is_match(body) {
                field.insert("index".into(), json!(true));
            }
            if let Some(em) = Regex::new(r"enum\s*:\s*\[([^\]]+)\]")
                .unwrap()
                .captures(body)
            {
                let vals: Vec<Value> = Regex::new(r#"['"]([^'"]+)['"]"#)
                    .unwrap()
                    .captures_iter(&em[1])
                    .map(|c| Value::String(c[1].to_string()))
                    .collect();
                field.insert("enum".into(), Value::Array(vals));
            }
            if let Some(dm) = Regex::new(r#"default\s*:\s*['"]?([^'",}\s]+)['"]?"#)
                .unwrap()
                .captures(body)
            {
                field.insert("default".into(), json!(dm[1].to_string()));
            }
            fields.push(Value::Object(field));
        } else if let Some(short) = cap.get(4) {
            fields.push(json!({ "name": field_name, "type": short.as_str() }));
        }
    }
    fields
}

fn parse_mongoose_options(body: &str) -> Map<String, Value> {
    let mut options = Map::new();
    if Regex::new(r"timestamps\s*:\s*true").unwrap().is_match(body) {
        options.insert("timestamps".into(), json!(true));
    }
    if let Some(m) = Regex::new(r#"collection\s*:\s*['"]([^'"]+)['"]"#)
        .unwrap()
        .captures(body)
    {
        options.insert("collection".into(), json!(m[1].to_string()));
    }
    if Regex::new(r"versionKey\s*:\s*false")
        .unwrap()
        .is_match(body)
    {
        options.insert("versionKey".into(), json!(false));
    }
    if Regex::new(r"strict\s*:\s*false").unwrap().is_match(body) {
        options.insert("strict".into(), json!(false));
    }
    options
}

fn mongoose_refs(fields: &[Value], model_name: &str) -> Vec<WebOrmAssociation> {
    let mut out = Vec::new();
    for field in fields {
        let Some(obj) = field.as_object() else {
            continue;
        };
        if let Some(reference) = obj.get("ref").and_then(|v| v.as_str()) {
            let field_name = obj
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            out.push(WebOrmAssociation {
                source_model_name: model_name.to_string(),
                target_model_name: reference.to_string(),
                kind: "ref".into(),
                options: Some(json!({ "field": field_name })),
                line: None,
            });
        }
    }
    out
}

fn extract_mongoose_plain(source: &str) -> Option<(WebOrmModel, Vec<WebOrmAssociation>)> {
    let schema_re = Regex::new(
        r"(?s)(?:const|let|var)\s+(\w+)\s*=\s*new\s+(?:mongoose\.)?Schema\s*\(\s*\{([\s\S]*?)\}\s*(?:,\s*\{([\s\S]*?)\})?\s*\)",
    )
    .unwrap();
    let cap = schema_re.captures(source)?;
    let schema_var = cap[1].to_string();
    let fields_body = &cap[2];
    let options_body = cap.get(3).map(|m| m.as_str());

    let model_re = Regex::new(&format!(
        r#"(?:mongoose\.)?model\s*\(\s*['"]([^'"]+)['"]\s*,\s*{}\s*\)"#,
        regex::escape(&schema_var)
    ))
    .unwrap();
    let model_name = model_re
        .captures(source)
        .map(|c| c[1].to_string())
        .unwrap_or_else(|| schema_var.trim_end_matches("Schema").to_string());

    let fields = parse_mongoose_fields(fields_body);
    let options = options_body.map(parse_mongoose_options);
    let collection = options_body.and_then(|b| {
        Regex::new(r#"collection\s*:\s*['"]([^'"]+)['"]"#)
            .unwrap()
            .captures(b)
            .map(|c| c[1].to_string())
    });

    let extract_with = |pattern: &str| -> Vec<Value> {
        let Ok(re) = Regex::new(pattern) else {
            return Vec::new();
        };
        re.captures_iter(source)
            .map(|c| Value::String(c[1].to_string()))
            .collect()
    };
    let virtuals = extract_with(&format!(
        r#"{}\.virtual\s*\(\s*['"]([^'"]+)['"]"#,
        regex::escape(&schema_var)
    ));
    let middleware: Vec<Value> = Regex::new(&format!(
        r#"{}\.(pre|post)\s*\(\s*['"]([^'"]+)['"]"#,
        regex::escape(&schema_var)
    ))
    .unwrap()
    .captures_iter(source)
    .map(|c| json!({ "hook": &c[1], "event": &c[2] }))
    .collect();
    let methods = extract_with(&format!(r"{}\.methods\.(\w+)", regex::escape(&schema_var)));
    let statics = extract_with(&format!(r"{}\.statics\.(\w+)", regex::escape(&schema_var)));
    let plugins = extract_with(&format!(
        r"{}\.plugin\s*\(\s*(\w+)",
        regex::escape(&schema_var)
    ));
    let indexes: Vec<Value> = Regex::new(&format!(
        r"{}\.index\s*\(\s*\{{([^}}]+)\}}",
        regex::escape(&schema_var)
    ))
    .unwrap()
    .captures_iter(source)
    .map(|c| Value::String(c[1].trim().to_string()))
    .collect();
    let discriminators = extract_with(&format!(
        r#"{}\.discriminator\s*\(\s*['"]([^'"]+)['"]"#,
        regex::escape(&model_name)
    ));

    let mut metadata = Map::new();
    metadata.insert("schemaVar".into(), json!(schema_var));
    metadata.insert("virtuals".into(), Value::Array(virtuals));
    metadata.insert("middleware".into(), Value::Array(middleware));
    metadata.insert("methods".into(), Value::Array(methods));
    metadata.insert("statics".into(), Value::Array(statics));
    metadata.insert("plugins".into(), Value::Array(plugins));
    metadata.insert("indexes".into(), Value::Array(indexes));
    metadata.insert("discriminators".into(), Value::Array(discriminators));

    let associations = mongoose_refs(&fields, &model_name);
    Some((
        WebOrmModel {
            name: model_name,
            orm: "mongoose".into(),
            collection_or_table: collection,
            fields: Some(Value::Array(fields)),
            options: options.map(Value::Object),
            metadata: Some(Value::Object(metadata)),
        },
        associations,
    ))
}

fn parse_prop_options(body: &str) -> Vec<(String, Value)> {
    let mut result = Vec::new();
    if Regex::new(r"required\s*:\s*true").unwrap().is_match(body) {
        result.push(("required".into(), json!(true)));
    }
    if Regex::new(r"unique\s*:\s*true").unwrap().is_match(body) {
        result.push(("unique".into(), json!(true)));
    }
    if let Some(m) = Regex::new(r#"ref\s*:\s*(?:['"]([^'"]+)['"]|(?:\(\)\s*=>\s*)?(\w+))"#)
        .unwrap()
        .captures(body)
    {
        let name = m
            .get(1)
            .or_else(|| m.get(2))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        result.push(("ref".into(), json!(name)));
    }
    if let Some(m) = Regex::new(r"type\s*:\s*([\w.]+)").unwrap().captures(body) {
        result.push(("mongooseType".into(), json!(m[1].to_string())));
    }
    result
}

fn extract_mongoose_decorated(
    source: &str,
    pattern: &str,
    style: &str,
    prop_pattern: &str,
) -> Option<(WebOrmModel, Vec<WebOrmAssociation>)> {
    let class_re = Regex::new(pattern).ok()?;
    let cap = class_re.captures(source)?;
    let options_str = cap.get(1).map(|m| m.as_str()).unwrap_or("");
    let class_name = cap.get(2)?.as_str().to_string();
    let prop_re = Regex::new(prop_pattern).ok()?;
    let mut fields: Vec<Value> = Vec::new();
    for p in prop_re.captures_iter(source) {
        let prop_options = p.get(1).map(|m| m.as_str()).unwrap_or("");
        let mut map = Map::new();
        map.insert("name".into(), json!(&p[2]));
        map.insert("type".into(), json!(p[3].trim()));
        for (k, v) in parse_prop_options(prop_options) {
            map.insert(k, v);
        }
        fields.push(Value::Object(map));
    }
    let collection = Regex::new(r#"collection\s*:\s*['"]([^'"]+)['"]"#)
        .unwrap()
        .captures(options_str)
        .map(|c| c[1].to_string());
    let associations = mongoose_refs(&fields, &class_name);
    Some((
        WebOrmModel {
            name: class_name,
            orm: "mongoose".into(),
            collection_or_table: collection,
            fields: Some(Value::Array(fields)),
            options: None,
            metadata: Some(json!({ "style": style })),
        },
        associations,
    ))
}

pub fn extract_mongoose(source: &str, language: Language) -> FileExtraction {
    if !ts_or_js(language) {
        return FileExtraction::default();
    }
    let extracted = extract_mongoose_plain(source)
        .or_else(|| {
            // @nestjs/mongoose: @Schema() export class User { @Prop({...}) name: type }
            extract_mongoose_decorated(
                source,
                r"@Schema\s*\(([^)]*)\)\s*export\s+class\s+(\w+)",
                "nestjs-mongoose",
                r"(?s)@Prop\s*\(\s*(?:\{([\s\S]*?)\})?\s*\)\s*(\w+)\s*[?!]?\s*:\s*([^;]+)",
            )
        })
        .or_else(|| {
            // Typegoose: @modelOptions({...}) export class User { @prop({...}) public name!: type }
            extract_mongoose_decorated(
                source,
                r"(?s)@modelOptions\s*\(\s*\{([\s\S]*?)\}\s*\)\s*export\s+class\s+(\w+)",
                "typegoose",
                r"(?s)@prop\s*\(\s*(?:\{([\s\S]*?)\})?\s*\)\s*public\s+(\w+)\s*[?!]?\s*:\s*([^;]+)",
            )
        });
    let Some((model, associations)) = extracted else {
        return FileExtraction::default();
    };
    FileExtraction {
        framework_role: Some("mongoose_model".into()),
        orm_models: vec![model],
        orm_associations: associations,
        ..Default::default()
    }
}

// Keep `opt_obj` used (helper for future refactors) without dead-code warning.
#[allow(dead_code)]
fn _opt_obj() -> Option<Value> {
    opt_obj(vec![])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mongoose_discriminator_matches_dotted_call() {
        let source = "import mongoose from 'mongoose';\n\
const userSchema = new mongoose.Schema({ name: String }, { collection: 'users' });\n\
export const User = mongoose.model('User', userSchema);\n\
export const Admin = User.discriminator('Admin', adminSchema);\n";
        let extraction = extract_mongoose(source, Language::TypeScript);
        assert_eq!(extraction.orm_models.len(), 1);
        let metadata = extraction.orm_models[0].metadata.as_ref().unwrap();
        assert_eq!(metadata["discriminators"], json!(["Admin"]));
    }

    #[test]
    fn sequelize_hook_and_scope_patterns_match_dotted_calls() {
        let source = "class User extends Model {}\n\
User.init({ id: { type: DataTypes.INTEGER } }, { tableName: 'users' });\n\
User.addHook('beforeSave', () => {});\n\
User.addScope('active', { where: { active: true } });\n";
        let extraction = extract_sequelize(source, "models/user.ts", Language::TypeScript);
        assert_eq!(extraction.orm_models.len(), 1);
        let metadata = extraction.orm_models[0].metadata.as_ref().unwrap();
        assert_eq!(metadata["hooks"], json!(["beforeSave"]));
        assert_eq!(metadata["scopes"], json!(["active"]));
    }
}
