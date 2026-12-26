// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Per-project `.config.json` section generation mirroring
//! `generateConfig(detectProject(root))` from `src/init/config-generator.ts`.
//!
//! TypeScript `setupProject()` saves only `{root, include, exclude}` under
//! `projects[<abs root>]`. When no framework or language preset matches it
//! falls back to the schema default include/exclude lists from
//! `TraceMcpConfigSchema` (`src/config.ts`).

use std::fs;
use std::path::Path;

use serde_json::{Map, Value};

const BASE_EXCLUDE: &[&str] = &[
    "node_modules/**",
    ".git/**",
    "**/.env",
    "**/.env.*",
    "**/vendor/**",
    "**/dist/**",
    "**/build/**",
    "**/out/**",
    "**/storage/**",
    "**/bootstrap/cache/**",
    "**/.nuxt/**",
    "**/.output/**",
    "**/.next/**",
    "**/.venv/**",
    "**/venv/**",
    "**/site-packages/**",
    "**/__pycache__/**",
    "**/Cache_Data/**",
    "**/Code Cache/**",
    "**/GPUCache/**",
    "**/GPUPersistentCache/**",
    "**/DawnGraphiteCache/**",
    "**/DawnWebGPUCache/**",
    "**/GraphiteDawnCache/**",
    "**/ShaderCache/**",
    "**/GrShaderCache/**",
    "**/Service Worker/CacheStorage/**",
    "**/Service Worker/ScriptCache/**",
    "**/cache2/**",
    "**/startupCache/**",
    "**/jumpListCache/**",
    "**/WebKitCache/**",
];

const DEFAULT_INCLUDE_GLOB: &str = "**/*.{ada,adb,ads,ah2,ahk,al,apex,asd,asdf,asm,astro,bash,blade.php,c,cbl,cc,cjs,cl,clj,cljc,cljs,cls,cmake,cob,cobol,comp,cpp,cpy,cs,css,cts,cu,cuh,cxx,d,dart,di,dockerfile,dpk,dpr,edn,ejs,el,elc,elm,erl,ex,exs,f,f03,f08,f90,f95,fnc,for,fpp,frag,frm,fs,fsi,fsx,gd,geom,gleam,glsl,go,gql,gradle,graphql,groovy,gvy,h,h++,hcl,hh,hpp,hrl,hs,htm,html,hxx,inc,ino,itcl,itk,java,jl,js,jsx,kt,kts,lean,less,lhs,lisp,lpr,lsp,lua,luau,m,mag,magma,markdown,mat,md,mdx,mjs,mk,ml,mli,mlx,mm,mt,mts,nb,nim,nimble,nims,nix,pas,pck,pde,php,pkb,pks,pl,plb,pls,plsql,pm,pp,prc,prisma,proto,ps1,psd1,psm1,py,pyi,qmd,r,R,rake,rb,Rmd,rs,s,S,sass,sc,scala,scss,sh,sol,sql,styl,stylus,sv,svelte,svh,swift,t,tcl,tesc,tese,tf,tfvars,tk,tm,toml,trg,trigger,ts,tsx,typ,v,verse,vert,vh,vhd,vhdl,vho,vhs,vim,vimrc,vue,wl,wls,yaml,yml,zig,zon,zsh}";

const DEFAULT_INCLUDE: &[&str] = &[
    DEFAULT_INCLUDE_GLOB,
    "**/CMakeLists.txt",
    "**/Dockerfile",
    "**/GNUmakefile",
    "**/Makefile",
    "**/makefile",
    "**/meson.build",
    "**/meson_options.txt",
    "**/composer.json",
];

const DEFAULT_EXCLUDE: &[&str] = &[
    "**/vendor/**",
    "**/node_modules/**",
    "**/.git/**",
    "**/dist/**",
    "**/build/**",
    "**/out/**",
    "**/storage/**",
    "**/bootstrap/cache/**",
    "**/.nuxt/**",
    "**/.output/**",
    "**/.next/**",
    "**/.env",
    "**/.env.*",
    "**/.venv/**",
    "**/venv/**",
    "**/.virtualenv/**",
    "**/site-packages/**",
    "**/__pycache__/**",
    "**/.tox/**",
    "**/.nox/**",
    "**/.mypy_cache/**",
    "**/.pytest_cache/**",
    "**/.ruff_cache/**",
    "**/.eggs/**",
    "**/*.egg-info/**",
    "**/obj/**",
    "**/bin/Debug/**",
    "**/bin/Release/**",
    "**/target/debug/**",
    "**/target/release/**",
    "**/Pods/**",
    "**/coverage/**",
    "**/*.min.js",
    "**/*.min.css",
    "**/.zig-cache/**",
    "**/*.tar.gz",
    "**/*.tgz",
    "**/*.bin",
    "**/*.pt",
    "**/*.pth",
    "**/*.safetensors",
    "**/*.onnx",
    "**/*.log",
    "**/Cache_Data/**",
    "**/Code Cache/**",
    "**/GPUCache/**",
    "**/GPUPersistentCache/**",
    "**/DawnGraphiteCache/**",
    "**/DawnWebGPUCache/**",
    "**/GraphiteDawnCache/**",
    "**/ShaderCache/**",
    "**/GrShaderCache/**",
    "**/Service Worker/CacheStorage/**",
    "**/Service Worker/ScriptCache/**",
    "**/cache2/**",
    "**/startupCache/**",
    "**/jumpListCache/**",
    "**/WebKitCache/**",
];

type Preset = (&'static [&'static str], &'static [&'static str]);

pub fn framework_preset(name: &str) -> Option<Preset> {
    match name {
        "laravel" => Some((
            &[
                "app/**/*.php",
                "routes/**/*.php",
                "database/migrations/**/*.php",
                "config/**/*.php",
                "tests/**/*.php",
            ],
            &["vendor/**", "storage/**", "bootstrap/cache/**"],
        )),
        "django" => Some((
            &["**/*.py", "**/templates/**/*.html"],
            &[
                "venv/**",
                ".venv/**",
                "__pycache__/**",
                "staticfiles/**",
                "media/**",
            ],
        )),
        "fastapi" => Some((&["**/*.py"], &["venv/**", ".venv/**", "__pycache__/**"])),
        "flask" => Some((
            &["**/*.py", "**/templates/**/*.html"],
            &["venv/**", ".venv/**", "__pycache__/**"],
        )),
        "express" => Some((
            &[
                "src/**/*.{ts,tsx,js,jsx}",
                "routes/**/*.{ts,js}",
                "middleware/**/*.{ts,js}",
            ],
            &["dist/**", "build/**"],
        )),
        "nestjs" => Some((&["src/**/*.ts", "test/**/*.ts"], &["dist/**"])),
        "fastify" => Some((
            &[
                "src/**/*.{ts,js}",
                "routes/**/*.{ts,js}",
                "plugins/**/*.{ts,js}",
            ],
            &["dist/**", "build/**"],
        )),
        "hono" => Some((&["src/**/*.{ts,tsx,js,jsx}"], &["dist/**"])),
        "nextjs" => Some((
            &[
                "src/**/*.{ts,tsx,js,jsx}",
                "app/**/*.{ts,tsx,js,jsx}",
                "pages/**/*.{ts,tsx,js,jsx}",
                "components/**/*.{ts,tsx,js,jsx}",
                "lib/**/*.{ts,tsx,js,jsx}",
            ],
            &[".next/**", "out/**"],
        )),
        "nuxt" => Some((
            &[
                "app/**/*.{vue,ts}",
                "components/**/*.vue",
                "composables/**/*.ts",
                "layouts/**/*.vue",
                "middleware/**/*.ts",
                "pages/**/*.vue",
                "plugins/**/*.ts",
                "server/**/*.ts",
                "stores/**/*.ts",
            ],
            &[".nuxt/**", ".output/**"],
        )),
        "rails" => Some((
            &[
                "app/**/*.rb",
                "config/**/*.rb",
                "db/migrate/**/*.rb",
                "lib/**/*.rb",
                "test/**/*.rb",
                "spec/**/*.rb",
            ],
            &["tmp/**", "log/**", "public/assets/**"],
        )),
        "spring" => Some((
            &["src/**/*.java", "src/**/*.kt"],
            &["target/**", "build/**", ".gradle/**"],
        )),
        "prisma" => Some((&["prisma/**/*.prisma"], &[])),
        "typeorm" => Some((&["src/**/*.ts"], &["dist/**"])),
        "drizzle" => Some((&["src/**/*.ts", "drizzle/**/*.ts"], &["dist/**"])),
        "sequelize" => Some((
            &[
                "src/**/*.{ts,js}",
                "models/**/*.{ts,js}",
                "migrations/**/*.{ts,js}",
            ],
            &["dist/**"],
        )),
        "mongoose" => Some((&["src/**/*.{ts,js}", "models/**/*.{ts,js}"], &["dist/**"])),
        "sqlalchemy" => Some((&["**/*.py"], &["venv/**", ".venv/**", "__pycache__/**"])),
        "vue" => Some((&["src/**/*.{vue,ts,tsx,js,jsx}"], &[])),
        "react" => Some((&["src/**/*.{ts,tsx,js,jsx}"], &[])),
        "react-native" => Some((
            &["src/**/*.{ts,tsx,js,jsx}", "app/**/*.{ts,tsx,js,jsx}"],
            &["android/**", "ios/**"],
        )),
        "inertia" => Some((&["resources/js/**/*.{vue,ts,tsx,js,jsx}"], &[])),
        "blade" => Some((&["resources/views/**/*.blade.php"], &[])),
        "graphql" => Some((&["src/**/*.{ts,js,graphql,gql}"], &[])),
        "trpc" => Some((&["src/**/*.ts"], &["dist/**"])),
        "drf" => Some((&["**/*.py"], &["venv/**", ".venv/**", "__pycache__/**"])),
        "socketio" => Some((&["src/**/*.{ts,js}"], &["dist/**"])),
        "celery" => Some((&["**/*.py"], &["venv/**", ".venv/**", "__pycache__/**"])),
        "n8n" => Some((&["**/*.json"], &[])),
        _ => None,
    }
}

pub fn language_preset(name: &str) -> Option<Preset> {
    match name.to_ascii_lowercase().as_str() {
        "typescript" => Some((
            &[
                "src/**/*.{ts,tsx}",
                "lib/**/*.{ts,tsx}",
                "test/**/*.{ts,tsx}",
                "tests/**/*.{ts,tsx}",
            ],
            &["dist/**", "build/**"],
        )),
        "javascript" => Some((
            &[
                "src/**/*.{js,jsx}",
                "lib/**/*.{js,jsx}",
                "test/**/*.{js,jsx}",
            ],
            &["dist/**", "build/**"],
        )),
        "php" => Some((
            &[
                "app/**/*.php",
                "src/**/*.php",
                "routes/**/*.php",
                "resources/**/*.php",
                "tests/**/*.php",
            ],
            &["vendor/**"],
        )),
        "python" => Some((&["**/*.py"], &["venv/**", ".venv/**", "__pycache__/**"])),
        "go" => Some((&["**/*.go"], &[])),
        "rust" => Some((&["**/*.rs"], &["target/**"])),
        "ruby" => Some((
            &["app/**/*.rb", "lib/**/*.rb", "spec/**/*.rb", "test/**/*.rb"],
            &[],
        )),
        "java" => Some((
            &["src/**/*.java", "src/**/*.kt"],
            &["target/**", "build/**", ".gradle/**"],
        )),
        "kotlin" => Some((
            &["src/**/*.kt", "src/**/*.kts"],
            &["build/**", ".gradle/**"],
        )),
        _ => None,
    }
}

fn schema_default_section() -> Map<String, Value> {
    let mut section = Map::new();
    section.insert("root".into(), Value::String(".".into()));
    section.insert(
        "include".into(),
        Value::Array(
            DEFAULT_INCLUDE
                .iter()
                .map(|s| Value::String((*s).into()))
                .collect(),
        ),
    );
    section.insert(
        "exclude".into(),
        Value::Array(
            DEFAULT_EXCLUDE
                .iter()
                .map(|s| Value::String((*s).into()))
                .collect(),
        ),
    );
    section
}

fn generated_section(languages: &[String], frameworks: &[String]) -> Map<String, Value> {
    let mut include: Vec<String> = Vec::new();
    let mut exclude: Vec<String> = BASE_EXCLUDE.iter().map(|s| (*s).to_string()).collect();
    for fw in frameworks {
        if let Some((inc, exc)) = framework_preset(fw) {
            include.extend(inc.iter().map(|s| (*s).to_string()));
            exclude.extend(exc.iter().map(|s| (*s).to_string()));
        }
    }
    if include.is_empty() {
        for lang in languages {
            if let Some((inc, exc)) = language_preset(lang) {
                include.extend(inc.iter().map(|s| (*s).to_string()));
                exclude.extend(exc.iter().map(|s| (*s).to_string()));
            }
        }
    }
    if include.is_empty() {
        return schema_default_section();
    }
    include.sort();
    include.dedup();
    exclude.sort();
    exclude.dedup();
    let mut section = Map::new();
    section.insert("root".into(), Value::String(".".into()));
    section.insert(
        "include".into(),
        Value::Array(include.into_iter().map(Value::String).collect()),
    );
    section.insert(
        "exclude".into(),
        Value::Array(exclude.into_iter().map(Value::String).collect()),
    );
    section
}

fn read_text(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

fn push_unique(list: &mut Vec<String>, value: impl Into<String>) {
    let value = value.into();
    if !list.iter().any(|item| item == &value) {
        list.push(value);
    }
}

fn detect_languages(root: &Path) -> Vec<String> {
    let mut languages = Vec::new();
    let mut add = |lang: &str| push_unique(&mut languages, lang);

    if let Some(pkg) = read_text(&root.join("package.json"))
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    {
        if pkg
            .get("engines")
            .and_then(|v| v.get("node"))
            .and_then(Value::as_str)
            .is_some()
        {
            add("TypeScript");
        }
    }
    if root.join(".nvmrc").is_file() || root.join(".node-version").is_file() {
        add("TypeScript");
    }
    if let Some(composer) = read_text(&root.join("composer.json"))
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    {
        if composer.get("require").and_then(|v| v.get("php")).is_some() {
            add("PHP");
        }
    }
    if root.join("pyproject.toml").is_file() || root.join(".python-version").is_file() {
        let has_python_version = read_text(&root.join("pyproject.toml"))
            .map(|t| t.contains("requires-python"))
            .unwrap_or(false)
            || root.join(".python-version").is_file();
        if has_python_version {
            add("Python");
        }
    }
    if let Some(go_mod) = read_text(&root.join("go.mod")) {
        if go_mod
            .lines()
            .any(|line| line.trim_start().starts_with("go "))
        {
            add("Go");
        }
    }
    if let Some(cargo) =
        read_text(&root.join("Cargo.toml")).or_else(|| read_text(&root.join("rust/Cargo.toml")))
    {
        if cargo.contains("edition")
            || cargo.contains("rust-version")
            || cargo.contains("[workspace]")
        {
            add("Rust");
        }
    }
    if root.join(".ruby-version").is_file() {
        add("Ruby");
    }
    for file in ["pom.xml", "build.gradle", "build.gradle.kts"] {
        if let Some(text) = read_text(&root.join(file)) {
            if text.contains("maven.compiler.source")
                || text.contains("java.version")
                || text.contains("sourceCompatibility")
                || text.contains("JavaVersion.VERSION_")
                || text.contains("<release>")
            {
                add("Java");
            }
        }
    }
    if let Some(tool_versions) = read_text(&root.join(".tool-versions")) {
        for line in tool_versions.lines() {
            let tool = line.split_whitespace().next().unwrap_or_default();
            if let Some(lang) = match tool {
                "nodejs" | "node" => Some("TypeScript"),
                "php" => Some("PHP"),
                "python" => Some("Python"),
                "ruby" => Some("Ruby"),
                "golang" | "go" => Some("Go"),
                "java" => Some("Java"),
                "rust" => Some("Rust"),
                _ => None,
            } {
                add(lang);
            }
        }
    }
    languages
}

fn detect_frameworks(root: &Path) -> Vec<String> {
    let mut frameworks = Vec::new();
    let mut add = |name: &str| push_unique(&mut frameworks, name);

    if let Some(pkg) = read_text(&root.join("package.json"))
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    {
        for section in ["dependencies", "devDependencies", "peerDependencies"] {
            let Some(deps) = pkg.get(section).and_then(Value::as_object) else {
                continue;
            };
            for dep in deps.keys() {
                match dep.as_str() {
                    "next" => add("nextjs"),
                    "nuxt" => add("nuxt"),
                    "vue" => add("vue"),
                    "react" => add("react"),
                    "react-native" => add("react-native"),
                    "express" => add("express"),
                    "fastify" => add("fastify"),
                    "hono" => add("hono"),
                    "@nestjs/core" => add("nestjs"),
                    "prisma" | "@prisma/client" => add("prisma"),
                    "typeorm" => add("typeorm"),
                    "drizzle-orm" => add("drizzle"),
                    "sequelize" => add("sequelize"),
                    "mongoose" => add("mongoose"),
                    "graphql" => add("graphql"),
                    "@trpc/server" => add("trpc"),
                    "@trpc/client" => add("trpc"),
                    "socket.io" => add("socketio"),
                    "n8n" => add("n8n"),
                    _ => {}
                }
            }
        }
    }
    if let Some(composer) = read_text(&root.join("composer.json"))
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    {
        for section in ["require", "require-dev"] {
            let Some(deps) = composer.get(section).and_then(Value::as_object) else {
                continue;
            };
            for dep in deps.keys() {
                if dep == "laravel/framework" || dep.starts_with("laravel/") {
                    add("laravel");
                }
            }
        }
    }
    let pyproject = read_text(&root.join("pyproject.toml")).unwrap_or_default();
    let requirements = read_text(&root.join("requirements.txt")).unwrap_or_default();
    let python_haystack = format!("{pyproject}\n{requirements}").to_ascii_lowercase();
    if python_haystack.contains("djangorestframework") {
        add("drf");
    }
    if python_haystack.contains("django") {
        add("django");
    }
    if python_haystack.contains("fastapi") {
        add("fastapi");
    }
    if python_haystack.contains("flask") {
        add("flask");
    }
    if python_haystack.contains("sqlalchemy") {
        add("sqlalchemy");
    }
    if python_haystack.contains("celery") {
        add("celery");
    }
    if let Some(gemfile) = read_text(&root.join("Gemfile")) {
        if gemfile.lines().any(|line| {
            let trimmed = line.trim_start();
            trimmed.starts_with("gem 'rails'") || trimmed.starts_with("gem \"rails\"")
        }) {
            add("rails");
        }
    }
    for file in ["pom.xml", "build.gradle", "build.gradle.kts"] {
        if let Some(text) = read_text(&root.join(file)) {
            if text.contains("spring-boot") || text.contains("springframework") {
                add("spring");
            }
        }
    }
    frameworks
}

/// Build the `projects[<root>]` section TypeScript `setupProject()` writes for
/// `root`: detected framework/language preset, or schema defaults when none
/// matched.
pub fn project_config_section(root: &Path) -> Map<String, Value> {
    generated_section(&detect_languages(root), &detect_frameworks(root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_default_section_matches_ts_schema_defaults() {
        let section = schema_default_section();
        assert_eq!(section["root"], ".");
        let include = section["include"].as_array().unwrap();
        assert_eq!(include.len(), DEFAULT_INCLUDE.len());
        assert_eq!(include.len(), 9);
        assert!(include[0].as_str().unwrap().starts_with("**/*.{"));
        let exclude = section["exclude"].as_array().unwrap();
        assert_eq!(exclude.len(), DEFAULT_EXCLUDE.len());
        assert_eq!(exclude.len(), 58);
        assert_eq!(exclude[0], "**/vendor/**");
        assert_eq!(exclude[exclude.len() - 1], "**/WebKitCache/**");
    }

    #[test]
    fn plain_package_json_falls_back_to_schema_defaults() {
        let tmp = trace_testkit::TempDir::new("project-config-defaults");
        fs::write(tmp.join("package.json"), r#"{"name":"fixture"}"#).unwrap();
        let section = project_config_section(tmp.path());
        assert_eq!(
            section["include"].as_array().unwrap().len(),
            DEFAULT_INCLUDE.len()
        );
        assert_eq!(
            section["exclude"].as_array().unwrap().len(),
            DEFAULT_EXCLUDE.len()
        );
    }

    #[test]
    fn detects_language_and_framework_presets() {
        let tmp = trace_testkit::TempDir::new("project-config-preset");
        fs::write(
            tmp.join("package.json"),
            r#"{"engines":{"node":">=20"},"dependencies":{"next":"14"}}"#,
        )
        .unwrap();
        let section = project_config_section(tmp.path());
        let include = section["include"].as_array().unwrap();
        assert!(include.iter().any(|v| v == "pages/**/*.{ts,tsx,js,jsx}"));
        assert!(section["exclude"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == ".next/**"));
    }
}
