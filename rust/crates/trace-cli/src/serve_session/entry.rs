// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Fast entry for the stdio proxy path (`trace` with no args / `trace serve`
//! without `--http`). MCP clients spawn one of these per session; parsing the
//! full CLI command tree (dozens of subcommands) just to reach stdio mode
//! allocates several hundred KB transiently. Anything non-trivial falls back
//! to Clap in `app::run_main` so help/errors stay identical.

use std::ffi::OsString;
use std::path::PathBuf;

use crate::commands;

pub fn try_run_stdio() -> Option<trace_core::Result<i32>> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        return Some(commands::run_serve_stdio(None, None, None));
    }
    if args[0] != "serve" {
        return None;
    }
    if args.len() == 1 {
        return Some(commands::run_serve_stdio(None, None, None));
    }

    let mut root: Option<PathBuf> = None;
    let mut db: Option<PathBuf> = None;
    let mut preset: Option<String> = None;
    let mut seen_stdio = false;
    let mut index = 1;
    while index < args.len() {
        let arg = args[index].to_str()?;
        match arg {
            "--stdio" => {
                if seen_stdio {
                    return None;
                }
                seen_stdio = true;
                index += 1;
            }
            "--http" | "--help" | "-h" | "--version" | "-V" => return None,
            "--root" | "--db" | "--preset" => {
                let value = args.get(index + 1)?;
                if value.to_str().is_some_and(|text| text.starts_with('-')) {
                    return None;
                }
                if !set_value(arg, value, &mut root, &mut db, &mut preset) {
                    return None;
                }
                index += 2;
            }
            _ => {
                let (flag, value) = arg.split_once('=')?;
                if !set_value(
                    flag,
                    &OsString::from(value),
                    &mut root,
                    &mut db,
                    &mut preset,
                ) {
                    return None;
                }
                index += 1;
            }
        }
    }
    Some(commands::run_serve_stdio(root, db, preset))
}

fn set_value(
    flag: &str,
    value: &OsString,
    root: &mut Option<PathBuf>,
    db: &mut Option<PathBuf>,
    preset: &mut Option<String>,
) -> bool {
    match flag {
        "--root" if root.is_none() => {
            *root = Some(PathBuf::from(value));
            true
        }
        "--db" if db.is_none() => {
            *db = Some(PathBuf::from(value));
            true
        }
        "--preset" if preset.is_none() => match value.to_str() {
            Some(text) => {
                *preset = Some(text.to_string());
                true
            }
            None => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_value_rejects_duplicates_and_unknown_flags() {
        let mut root = None;
        let mut db = None;
        let mut preset = None;
        assert!(set_value(
            "--root",
            &OsString::from("/a"),
            &mut root,
            &mut db,
            &mut preset
        ));
        assert_eq!(root.as_deref(), Some(std::path::Path::new("/a")));
        assert!(!set_value(
            "--root",
            &OsString::from("/b"),
            &mut root,
            &mut db,
            &mut preset
        ));
        assert!(!set_value(
            "--http",
            &OsString::from("x"),
            &mut root,
            &mut db,
            &mut preset
        ));
        assert!(set_value(
            "--preset",
            &OsString::from("minimal"),
            &mut root,
            &mut db,
            &mut preset
        ));
        assert_eq!(preset.as_deref(), Some("minimal"));
    }
}
