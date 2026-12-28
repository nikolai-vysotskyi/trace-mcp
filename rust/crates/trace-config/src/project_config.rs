// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Per-project `.config.json` section generation mirroring
//! `generateConfig(detectProject(root))` from `src/init/config-generator.ts`.
//!
//! TypeScript `setupProject()` saves only `{root, include, exclude}` under
//! `projects[<abs root>]`. They start from the schema default include/exclude
//! lists of `TraceMcpConfigSchema` (`src/config.ts`); detection may only widen
//! them, so a framework dependency never hides source files.

use std::fs;
use std::path::Path;

use serde_json::{Map, Value};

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

fn depends_on_n8n(root: &Path) -> bool {
    let Some(pkg) = fs::read_to_string(root.join("package.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
    else {
        return false;
    };
    ["dependencies", "devDependencies", "peerDependencies"]
        .iter()
        .any(|section| pkg[*section].get("n8n").is_some())
}

/// Build the `projects[<root>]` section TypeScript `setupProject()` writes for
/// `root`: the schema defaults, plus JSON workflows for n8n projects.
pub fn project_config_section(root: &Path) -> Map<String, Value> {
    let mut section = schema_default_section();
    if depends_on_n8n(root) {
        if let Some(Value::Array(include)) = section.get_mut("include") {
            include.push("**/*.json".into());
        }
    }
    section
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
    fn detected_stack_never_narrows_the_defaults() {
        let tmp = trace_testkit::TempDir::new("project-config-stack");
        fs::write(
            tmp.join("package.json"),
            r#"{"engines":{"node":">=20"},"dependencies":{"express":"5","next":"14","react-native":"1"}}"#,
        )
        .unwrap();
        fs::write(tmp.join("requirements.txt"), "django\ncelery\n").unwrap();
        fs::write(tmp.join("Gemfile"), "gem 'rails'\n").unwrap();
        assert_eq!(project_config_section(tmp.path()), schema_default_section());
    }

    #[test]
    fn n8n_adds_json_workflows() {
        let tmp = trace_testkit::TempDir::new("project-config-n8n");
        fs::write(tmp.join("package.json"), r#"{"dependencies":{"n8n":"1"}}"#).unwrap();
        let section = project_config_section(tmp.path());
        let include = section["include"].as_array().unwrap();
        assert_eq!(include.len(), DEFAULT_INCLUDE.len() + 1);
        assert!(include.iter().any(|v| v == "**/*.json"));
    }
}
