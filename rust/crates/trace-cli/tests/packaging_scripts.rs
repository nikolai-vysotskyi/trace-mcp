// Copyright (c) 2026 Nikolai Vysotskyi. MIT licensed; see LICENSE.

//! Integration tests for the WP-K packaging scripts (`scripts/stage-npm-publish.mjs`,
//! `verify-npm-stage.mjs`, `verify-binary-arch.mjs`, `sign-rust.mjs`) using
//! synthetic Mach-O/ELF/PE headers — no real Rust release build needed.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use sha2::{Digest, Sha256};
use trace_testkit::{workspace_root, TempDir};

const VERSION: &str = "3.48.1";

#[allow(clippy::type_complexity)]
const TARGETS: [(&str, &str, &str, &str, Option<&str>, bool); 7] = [
    // label, binaryFormat, arch, pkg, libc, exe
    (
        "darwin-arm64",
        "macho",
        "arm64",
        "@trace-mcp/cli-darwin-arm64",
        None,
        false,
    ),
    (
        "darwin-x64",
        "macho",
        "x64",
        "@trace-mcp/cli-darwin-x64",
        None,
        false,
    ),
    (
        "linux-x64-gnu",
        "elf",
        "x64",
        "@trace-mcp/cli-linux-x64-gnu",
        Some("glibc"),
        false,
    ),
    (
        "linux-arm64-gnu",
        "elf",
        "arm64",
        "@trace-mcp/cli-linux-arm64-gnu",
        Some("glibc"),
        false,
    ),
    (
        "linux-x64-musl",
        "elf",
        "x64",
        "@trace-mcp/cli-linux-x64-musl",
        Some("musl"),
        false,
    ),
    (
        "linux-arm64-musl",
        "elf",
        "arm64",
        "@trace-mcp/cli-linux-arm64-musl",
        Some("musl"),
        false,
    ),
    (
        "win32-x64",
        "pe",
        "x64",
        "@trace-mcp/cli-win32-x64",
        None,
        true,
    ),
];

fn repo_root() -> PathBuf {
    workspace_root()
        .parent()
        .expect("workspace root has repo parent")
        .to_path_buf()
}

fn node_available() -> bool {
    Command::new("node")
        .arg("--version")
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false)
}

fn macho(arch: &str) -> Vec<u8> {
    let mut buf = vec![0u8; 64];
    buf[0..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]); // MH_MAGIC_64 LE
    let cputype: u32 = match arch {
        "x64" => 0x0100_0007,
        "arm64" => 0x0100_000c,
        other => panic!("unsupported macho arch {other}"),
    };
    buf[4..8].copy_from_slice(&cputype.to_le_bytes());
    buf[32..].copy_from_slice(&[0xAA; 32]); // payload
    buf
}

fn fat_macho(arches: &[&str]) -> Vec<u8> {
    let mut buf = vec![0u8; 8 + arches.len() * 20];
    buf[0..4].copy_from_slice(&[0xca, 0xfe, 0xba, 0xbe]);
    buf[4..8].copy_from_slice(&(arches.len() as u32).to_be_bytes());
    for (idx, arch) in arches.iter().enumerate() {
        let cputype: u32 = match *arch {
            "x64" => 0x0100_0007,
            "arm64" => 0x0100_000c,
            other => panic!("unsupported fat arch {other}"),
        };
        let off = 8 + idx * 20;
        buf[off..off + 4].copy_from_slice(&cputype.to_be_bytes());
    }
    buf
}

fn elf(arch: &str) -> Vec<u8> {
    let mut buf = vec![0u8; 64];
    buf[0..4].copy_from_slice(&[0x7f, b'E', b'L', b'F']);
    buf[4] = 2; // 64-bit
    buf[5] = 1; // little-endian
    let machine: u16 = match arch {
        "x64" => 62,
        "arm64" => 183,
        other => panic!("unsupported elf arch {other}"),
    };
    buf[18..20].copy_from_slice(&machine.to_le_bytes());
    buf[32..].copy_from_slice(&[0xBB; 32]);
    buf
}

fn pe(arch: &str) -> Vec<u8> {
    let mut buf = vec![0u8; 0x120];
    buf[0..2].copy_from_slice(b"MZ");
    let pe_off: u32 = 0x80;
    buf[0x3c..0x40].copy_from_slice(&pe_off.to_le_bytes());
    let off = pe_off as usize;
    buf[off..off + 4].copy_from_slice(b"PE\0\0");
    let machine: u16 = match arch {
        "x64" => 0x8664,
        "arm64" => 0xaa64,
        other => panic!("unsupported pe arch {other}"),
    };
    buf[off + 4..off + 6].copy_from_slice(&machine.to_le_bytes());
    buf[0x90..].fill(0xCC);
    buf
}

fn binary_for(format: &str, arch: &str, salt: u8) -> Vec<u8> {
    let mut buf = match format {
        "macho" => macho(arch),
        "elf" => elf(arch),
        "pe" => pe(arch),
        other => panic!("unknown format {other}"),
    };
    buf.push(salt);
    buf
}

fn run_node(repo: &Path, script: &str, args: &[&str]) -> std::process::Output {
    Command::new("node")
        .arg(repo.join("scripts").join(script))
        .args(args)
        .current_dir(repo)
        .output()
        .expect("spawn node")
}

fn seed_binaries(root: &Path) -> PathBuf {
    let bins = root.join("binaries");
    for (idx, (label, format, arch, _pkg, _libc, exe)) in TARGETS.iter().enumerate() {
        let dir = bins.join(label);
        fs::create_dir_all(&dir).unwrap();
        let suffix = if *exe { ".exe" } else { "" };
        fs::write(
            dir.join(format!("trace-mcp{suffix}")),
            binary_for(format, arch, idx as u8),
        )
        .unwrap();
        fs::write(
            dir.join(format!("trace-mcp-launcher{suffix}")),
            binary_for(format, arch, idx as u8 + 100),
        )
        .unwrap();
    }
    bins
}

#[test]
fn arch_verification_accepts_each_target_and_rejects_mismatch_or_universal() {
    if !node_available() {
        eprintln!("skipping packaging script test: node not available");
        return;
    }
    let repo = repo_root();
    let tmp = TempDir::new("pack-arch");
    let root = tmp.path();
    for (idx, (label, format, arch, _pkg, _libc, _exe)) in TARGETS.iter().enumerate() {
        let file = root.join(format!("bin-{label}"));
        fs::write(&file, binary_for(format, arch, idx as u8)).unwrap();
        let out = run_node(
            &repo,
            "verify-binary-arch.mjs",
            &[
                "--target",
                label,
                "--file",
                file.to_str().unwrap(),
                "--json",
            ],
        );
        assert!(
            out.status.success(),
            "expected {label} to verify: {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        let json: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(json["ok"], true, "{json}");
        assert_eq!(json["results"][0]["info"]["format"], *format);
    }

    // Wrong arch in the right format fails.
    let wrong = root.join("wrong-arch");
    fs::write(&wrong, elf("x64")).unwrap();
    let out = run_node(
        &repo,
        "verify-binary-arch.mjs",
        &[
            "--target",
            "linux-arm64-gnu",
            "--file",
            wrong.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(!out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["ok"], false);
    let problems = json["results"][0]["problems"].to_string();
    assert!(problems.contains("architecture 'x64'"), "{problems}");

    // Wrong format fails.
    let out = run_node(
        &repo,
        "verify-binary-arch.mjs",
        &[
            "--target",
            "darwin-arm64",
            "--file",
            wrong.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(!out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(json["results"][0]["problems"]
        .to_string()
        .contains("binary format"));

    // Universal binary is rejected for an arch-specific slot.
    let universal = root.join("universal");
    fs::write(&universal, fat_macho(&["arm64", "x64"])).unwrap();
    let out = run_node(
        &repo,
        "verify-binary-arch.mjs",
        &[
            "--target",
            "darwin-arm64",
            "--file",
            universal.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(!out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    let problems = json["results"][0]["problems"].to_string();
    assert!(problems.contains("universal binary"), "{problems}");
}

#[test]
fn stage_and_verify_npm_packages_end_to_end() {
    if !node_available() {
        eprintln!("skipping packaging script test: node not available");
        return;
    }
    let repo = repo_root();
    let tmp = TempDir::new("pack-stage");
    let root = tmp.path();
    let bins = seed_binaries(root);
    let stage = root.join("stage");

    let out = run_node(
        &repo,
        "stage-npm-publish.mjs",
        &[
            "--root",
            repo.to_str().unwrap(),
            "--binaries-dir",
            bins.to_str().unwrap(),
            "--out",
            stage.to_str().unwrap(),
            "--version",
            VERSION,
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "stage failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let summary: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(summary["version"], VERSION);
    assert_eq!(summary["targets"].as_array().unwrap().len(), 7);
    // Root manifest pins all seven platform packages at the exact release
    // version while preserving the two pre-existing optional deps.
    let optional = &summary["optionalDependencies"];
    assert_eq!(optional["@huggingface/transformers"], "^4.0.1");
    assert_eq!(optional["sqlite-vec"], "^0.1.9");
    for (_, _, _, pkg, _, _) in TARGETS {
        assert_eq!(optional[pkg], VERSION, "pin for {pkg}");
    }
    assert_eq!(
        summary["targets"][0]["tarball"],
        "trace-mcp-cli-darwin-arm64-3.48.1.tgz"
    );

    // On-disk manifests match spec §3.2.
    for (_, _, _, pkg, libc, exe) in TARGETS {
        let dir_name = pkg.split('/').nth(1).unwrap();
        let pkg_dir = stage.join("packages").join(dir_name);
        let manifest: Value =
            serde_json::from_str(&fs::read_to_string(pkg_dir.join("package.json")).unwrap())
                .unwrap();
        assert_eq!(manifest["name"], pkg);
        assert_eq!(manifest["version"], VERSION);
        assert_eq!(manifest["license"], "MIT");
        assert_eq!(manifest["publishConfig"]["access"], "public");
        assert_eq!(manifest["publishConfig"]["provenance"], true);
        if let Some(libc) = libc {
            assert_eq!(manifest["libc"][0], *libc);
        } else {
            assert!(manifest.get("libc").is_none());
        }
        let suffix = if exe { ".exe" } else { "" };
        for bin in [
            format!("trace-mcp{suffix}"),
            format!("trace-mcp-launcher{suffix}"),
        ] {
            let path = pkg_dir.join("bin").join(&bin);
            assert!(path.is_file(), "missing {}", path.display());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert!(fs::metadata(&path).unwrap().permissions().mode() & 0o111 != 0);
            }
        }
        assert!(pkg_dir.join("LICENSE").is_file());
    }
    // Source package.json and pnpm-lock are untouched by staging.
    let source_pkg: Value =
        serde_json::from_str(&fs::read_to_string(repo.join("package.json")).unwrap()).unwrap();
    assert!(source_pkg["optionalDependencies"]
        .get("@trace-mcp/cli-darwin-arm64")
        .is_none());

    // Positive verify.
    let out = run_node(
        &repo,
        "verify-npm-stage.mjs",
        &[
            "--stage",
            stage.to_str().unwrap(),
            "--version",
            VERSION,
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "verify failed: {}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let verified: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(verified["ok"], true, "{verified}");
    assert_eq!(verified["checked"].as_array().unwrap().len(), 7);

    // Negative: wrong optional pin.
    let root_manifest_path = stage.join("root/package.json");
    let original_root = fs::read_to_string(&root_manifest_path).unwrap();
    let mut mutated: Value = serde_json::from_str(&original_root).unwrap();
    mutated["optionalDependencies"]["@trace-mcp/cli-darwin-arm64"] = serde_json::json!("0.0.1");
    fs::write(
        &root_manifest_path,
        serde_json::to_string_pretty(&mutated).unwrap(),
    )
    .unwrap();
    let out = run_node(
        &repo,
        "verify-npm-stage.mjs",
        &[
            "--stage",
            stage.to_str().unwrap(),
            "--version",
            VERSION,
            "--json",
        ],
    );
    assert!(!out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(json["problems"]
        .to_string()
        .contains("optionalDependencies"));
    fs::write(&root_manifest_path, original_root).unwrap();

    // Negative: missing binary.
    let bin = stage.join("packages/cli-linux-x64-gnu/bin/trace-mcp");
    let saved = fs::read(&bin).unwrap();
    fs::remove_file(&bin).unwrap();
    let out = run_node(
        &repo,
        "verify-npm-stage.mjs",
        &["--stage", stage.to_str().unwrap(), "--json"],
    );
    assert!(!out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(json["problems"].to_string().contains("missing binary"));
    fs::write(&bin, saved).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    }

    // Negative: unexpected unsupported target directory.
    let bogus = stage.join("packages/cli-solaris-sparc/bin");
    fs::create_dir_all(&bogus).unwrap();
    let out = run_node(
        &repo,
        "verify-npm-stage.mjs",
        &["--stage", stage.to_str().unwrap(), "--json"],
    );
    assert!(!out.status.success());
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(json["problems"].to_string().contains("unsupported target"));
    fs::remove_dir_all(stage.join("packages/cli-solaris-sparc")).unwrap();

    // Tarballs check when tar is available.
    if Command::new("tar").arg("--version").output().is_ok() {
        let tarballs = root.join("tarballs");
        fs::create_dir_all(&tarballs).unwrap();
        for (_, _, _, pkg, _, exe) in TARGETS {
            let dir_name = pkg.split('/').nth(1).unwrap();
            let pack_root = root.join("pack").join(dir_name);
            let package_dir = pack_root.join("package");
            fs::create_dir_all(package_dir.join("bin")).unwrap();
            let pkg_dir = stage.join("packages").join(dir_name);
            fs::copy(
                pkg_dir.join("package.json"),
                package_dir.join("package.json"),
            )
            .unwrap();
            fs::copy(pkg_dir.join("LICENSE"), package_dir.join("LICENSE")).unwrap();
            let suffix = if exe { ".exe" } else { "" };
            for bin in [
                format!("trace-mcp{suffix}"),
                format!("trace-mcp-launcher{suffix}"),
            ] {
                fs::copy(
                    pkg_dir.join("bin").join(&bin),
                    package_dir.join("bin").join(&bin),
                )
                .unwrap();
            }
            let tarball = tarballs.join(format!("trace-mcp-{dir_name}-{VERSION}.tgz"));
            let status = Command::new("tar")
                .args([
                    "-czf",
                    tarball.to_str().unwrap(),
                    "-C",
                    pack_root.to_str().unwrap(),
                    "package",
                ])
                .status()
                .expect("run tar");
            assert!(status.success(), "tar creation failed for {dir_name}");
        }
        let out = run_node(
            &repo,
            "verify-npm-stage.mjs",
            &[
                "--stage",
                stage.to_str().unwrap(),
                "--tarballs",
                tarballs.to_str().unwrap(),
                "--json",
            ],
        );
        assert!(
            out.status.success(),
            "tarball verify failed: {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        // Unexpected platform tarball fails.
        fs::write(
            tarballs.join("trace-mcp-cli-solaris-sparc-3.48.1.tgz"),
            b"not-a-tarball",
        )
        .unwrap();
        let out = run_node(
            &repo,
            "verify-npm-stage.mjs",
            &[
                "--stage",
                stage.to_str().unwrap(),
                "--tarballs",
                tarballs.to_str().unwrap(),
                "--json",
            ],
        );
        assert!(!out.status.success());
        let json: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(json["problems"]
            .to_string()
            .contains("Unexpected platform tarball"));
    }
}

#[test]
fn dependency_audit_parsers_and_signing_helpers() {
    if !node_available() {
        eprintln!("skipping packaging script test: node not available");
        return;
    }
    let repo = repo_root();
    let script = r#"
import {
  parseMachO, parseElf, parsePe,
  parseOtoolLibraries, auditMachOLibraries,
  parseReadelfNeeded, auditElfNeeded,
  parsePeDlls, auditPeDlls,
  verifyBinaryArch,
} from './scripts/verify-binary-arch.mjs';
import { buildCodesignArgs, parseTeamIdentifier, signBinary } from './scripts/sign-rust.mjs';
import assert from 'node:assert/strict';

// Parser edge cases.
const macho64 = Buffer.from([0xcf,0xfa,0xed,0xfe,0x0c,0x00,0x00,0x01, 0,0,0,0,0,0,0,0]);
assert.deepEqual(parseMachO(macho64).arches, ['arm64']);
const elf64 = Buffer.alloc(64); elf64.write('\x7fELF', 0, 'binary'); elf64[4]=2; elf64[5]=1; elf64.writeUInt16LE(62, 18);
assert.deepEqual(parseElf(elf64).arches, ['x64']);
const pe = Buffer.alloc(0x100); pe.write('MZ', 0, 'ascii'); pe.writeUInt32LE(0x80, 0x3c); pe.write('PE\0\0', 0x80, 'binary'); pe.writeUInt16LE(0xaa64, 0x84);
assert.deepEqual(parsePe(pe).arches, ['arm64']);

// Mach-O dependency audit.
const otool = `binary:\n\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0)\n\t/usr/local/lib/libsqlite3.0.dylib (compatibility version 1.0.0)\n`;
assert.deepEqual(parseOtoolLibraries(otool), ['/usr/lib/libSystem.B.dylib', '/usr/local/lib/libsqlite3.0.dylib']);
const machoProblems = auditMachOLibraries(parseOtoolLibraries(otool));
assert.ok(machoProblems.some((p) => p.includes('forbidden Mach-O dependency')));
assert.ok(machoProblems.some((p) => p.includes('unexpected non-system')));
assert.deepEqual(auditMachOLibraries(['/usr/lib/libSystem.B.dylib', '/System/Library/Frameworks/Foundation.framework/Foundation']), []);

// ELF dependency audit.
const readelf = ` 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]\n 0x0000000000000001 (NEEDED)             Shared library: [libsqlite3.so.0]\n`;
assert.deepEqual(parseReadelfNeeded(readelf), ['libc.so.6', 'libsqlite3.so.0']);
assert.deepEqual(auditElfNeeded(['libc.so.6'], { musl: false }), []);
assert.ok(auditElfNeeded(['libc.so.6'], { musl: true }).some((p) => p.includes('statically linked')));
assert.ok(auditElfNeeded(['libsqlite3.so.0'], { musl: false }).some((p) => p.includes('forbidden ELF')));
assert.ok(auditElfNeeded(['libcustom.so'], { musl: false }).some((p) => p.includes('unexpected ELF')));

// PE dependency audit.
const peDeps = parsePeDlls('DLL Name: KERNEL32.dll\nDLL Name: sqlite3.dll\n');
assert.deepEqual(peDeps, ['KERNEL32.dll', 'sqlite3.dll']);
assert.ok(auditPeDlls(peDeps).some((p) => p.includes('forbidden PE')));
assert.deepEqual(auditPeDlls(['KERNEL32.dll', 'WS2_32.dll', 'api-ms-win-crt-runtime-l1-1-0.dll']), []);

// Codesign arg construction + TeamIdentifier parsing + mocked signing flow.
const args = buildCodesignArgs('/tmp/bin', { identity: 'Developer ID Application: Test (TEAM1)', keychain: '/tmp/kc' });
for (const required of ['--force', '--options', 'runtime', '--timestamp', '--sign', 'Developer ID Application: Test (TEAM1)', '--keychain', '/tmp/kc', '/tmp/bin']) {
  assert.ok(args.includes(required), 'codesign args missing ' + required);
}
assert.equal(parseTeamIdentifier('Identifier=com.example\nTeamIdentifier=TEAM123\n'), 'TEAM123');
assert.equal(parseTeamIdentifier('TeamIdentifier=not set\n'), null);
assert.equal(parseTeamIdentifier('no team here'), null);
let calls = [];
const fakeRun = (cmd, argv) => {
  calls.push([cmd, ...argv]);
  if (argv.includes('-dv')) return { status: 0, stdout: '', stderr: 'TeamIdentifier=TEAM123\n' };
  return { status: 0, stdout: '', stderr: '' };
};
import fs from 'node:fs';
const fakeFile = '/tmp/fake-sign-note.txt';
fs.writeFileSync(fakeFile, 'x');
const signed = signBinary({ file: fakeFile, identity: 'Dev ID', run: fakeRun });
assert.equal(signed.teamId, 'TEAM123');
assert.equal(calls.length, 3);
fs.rmSync(fakeFile);

// Explicit --audit must fail closed when the audit tool is unavailable.
const auditBin = '/tmp/fake-audit-macho.bin';
fs.writeFileSync(
  auditBin,
  Buffer.from([0xcf,0xfa,0xed,0xfe,0x0c,0x00,0x00,0x01, 0,0,0,0,0,0,0,0, 0x41]),
);
const skipped = verifyBinaryArch({
  file: auditBin,
  target: 'darwin-arm64',
  audit: true,
  auditRunner: () => ({ missing: true }),
});
assert.equal(skipped.ok, false);
assert.ok(skipped.audit.skipped);
assert.ok(skipped.problems.some((p) => p.includes('dependency audit skipped')), JSON.stringify(skipped.problems));
const goodAudit = verifyBinaryArch({
  file: auditBin,
  target: 'darwin-arm64',
  audit: true,
  auditRunner: () => ({ stdout: '/tmp/bin:\n\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0)\n', stderr: '' }),
});
assert.equal(goodAudit.ok, true, JSON.stringify(goodAudit.problems));
const badAudit = verifyBinaryArch({
  file: auditBin,
  target: 'darwin-arm64',
  audit: true,
  auditRunner: () => ({ stdout: '/tmp/bin:\n\t/usr/lib/libsqlite3.0.dylib (compatibility version 1.0.0)\n', stderr: '' }),
});
assert.equal(badAudit.ok, false);
fs.rmSync(auditBin);
console.log('HELPERS_OK');
"#;
    let out = Command::new("node")
        .args(["--input-type=module", "-e", script])
        .current_dir(&repo)
        .output()
        .expect("spawn node helper test");
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("HELPERS_OK"),
        "helper test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[cfg(unix)]
fn host_target_label() -> Option<String> {
    let os = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "windows") {
        "win32"
    } else {
        return None;
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86_64") {
        "x64"
    } else {
        return None;
    };
    if os == "linux" {
        let libc = if Path::new("/etc/alpine-release").exists() {
            "musl"
        } else {
            "gnu"
        };
        Some(format!("linux-{arch}-{libc}"))
    } else if os == "win32" {
        if arch == "x64" {
            Some("win32-x64".to_string())
        } else {
            None
        }
    } else {
        Some(format!("{os}-{arch}"))
    }
}

/// Exercises the engine-aware postinstall hook (packaging spec §4.5) against a
/// fake package tree: default `rust` adds engine + Rust keys when the optional
/// binary is executable, and a verified native launcher is preserved unless the
/// user explicitly rolls back to `ts`.
#[cfg(unix)]
#[test]
fn postinstall_control_plane_is_engine_aware_and_preserves_native_launcher() {
    if !node_available() {
        eprintln!("skipping packaging script test: node not available");
        return;
    }
    let Some(label) = host_target_label() else {
        eprintln!("skipping postinstall test: unsupported host target");
        return;
    };
    let repo = repo_root();
    let base = workspace_root()
        .join("target")
        .join(format!("wpk-postinstall-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let fake_pkg = base.join("node_modules").join("trace-mcp");
    fs::create_dir_all(fake_pkg.join("scripts")).unwrap();
    fs::create_dir_all(fake_pkg.join("hooks")).unwrap();
    fs::create_dir_all(fake_pkg.join("dist")).unwrap();
    for name in ["postinstall-control-plane.mjs", "daemon-attribution.mjs"] {
        fs::copy(
            repo.join("scripts").join(name),
            fake_pkg.join("scripts").join(name),
        )
        .unwrap();
    }
    for name in [
        "trace-mcp-launcher.sh",
        "trace-mcp-launcher.cmd",
        "trace-mcp-launcher.ps1",
    ] {
        fs::copy(
            repo.join("hooks").join(name),
            fake_pkg.join("hooks").join(name),
        )
        .unwrap();
    }
    fs::write(fake_pkg.join("dist").join("cli.js"), "// fake\n").unwrap();
    fs::write(
        fake_pkg.join("package.json"),
        r#"{"name":"trace-mcp","version":"9.9.9-test"}"#,
    )
    .unwrap();
    // Optional platform package with the Rust binary.
    let opt_pkg = base
        .join("node_modules")
        .join("@trace-mcp")
        .join(format!("cli-{label}"));
    fs::create_dir_all(opt_pkg.join("bin")).unwrap();
    let opt_bin = opt_pkg.join("bin").join("trace-mcp");
    fs::write(&opt_bin, b"rust-binary").unwrap();
    // Default rust requires the executable bit on POSIX.
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&opt_bin, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(
        opt_pkg.join("package.json"),
        r#"{"name":"@trace-mcp/cli-test","version":"9.9.9-test"}"#,
    )
    .unwrap();

    let home = base.join("home");
    fs::create_dir_all(&home).unwrap();
    let script = fake_pkg
        .join("scripts")
        .join("postinstall-control-plane.mjs");
    let run = |engine: Option<&str>| {
        let mut cmd = Command::new("node");
        cmd.arg(&script)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("TRACE_MCP_DATA_DIR", &home)
            .env("CI", "true")
            .env_remove("TRACE_MCP_ENGINE")
            .env_remove("TRACE_ENGINE")
            .env_remove("TRACE_MCP_NO_RUST")
            .env_remove("TRACE_MCP_NO_POSTINSTALL")
            .env_remove("TRACE_MCP_MANAGED_BY")
            .env_remove("TRACE_HOME");
        if let Some(engine) = engine {
            cmd.env("TRACE_MCP_ENGINE", engine);
        }
        let out = cmd.output().expect("spawn postinstall");
        assert!(
            out.status.success(),
            "postinstall failed: {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    };

    // Default rust: engine + Rust keys added when the optional binary is executable.
    run(None);
    let env_path = home.join("launcher.env");
    let raw = fs::read_to_string(&env_path).unwrap();
    assert!(raw.contains("TRACE_MCP_NODE=\""), "{raw}");
    assert!(raw.contains("TRACE_MCP_CLI=\""), "{raw}");
    assert!(raw.contains("TRACE_MCP_VERSION=\"9.9.9-test\""), "{raw}");
    assert!(raw.contains("TRACE_MCP_ENGINE=\"rust\""), "{raw}");
    let rust_bin = opt_pkg.join("bin").join("trace-mcp");
    assert!(
        raw.contains(&format!(
            "TRACE_MCP_RUST_CLI=\"{}\"",
            rust_bin.to_string_lossy()
        )),
        "{raw}"
    );
    assert!(
        raw.contains("TRACE_MCP_RUST_VERSION=\"9.9.9-test\""),
        "{raw}"
    );

    // Explicit auto resolves to rust and is written back as canonical rust.
    run(Some("auto"));
    let raw = fs::read_to_string(&env_path).unwrap();
    assert!(raw.contains("TRACE_MCP_ENGINE=\"rust\""), "{raw}");
    assert!(
        raw.contains(&format!(
            "TRACE_MCP_RUST_CLI=\"{}\"",
            rust_bin.to_string_lossy()
        )),
        "{raw}"
    );
    assert!(
        raw.contains("TRACE_MCP_RUST_VERSION=\"9.9.9-test\""),
        "{raw}"
    );

    // Verified native launcher is preserved while engine is auto/rust.
    let shim = home.join("bin").join("trace");
    let native_bytes = b"\x7fELFnative-launcher-payload";
    fs::write(&shim, native_bytes).unwrap();
    let digest = Sha256::digest(native_bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let sidecar = serde_json::json!({
        "schema": 1,
        "kind": "trace-mcp-launcher",
        "version": "0.7.0",
        "target": label,
        "sha256": digest,
        "installedAt": "2026-12-22T00:00:00Z"
    });
    fs::write(
        home.join("bin").join(".trace-mcp-launcher.json"),
        serde_json::to_string_pretty(&sidecar).unwrap(),
    )
    .unwrap();
    run(Some("auto"));
    assert_eq!(fs::read(&shim).unwrap(), native_bytes);

    // Explicit rollback to ts restores the shell shim.
    run(Some("ts"));
    let restored = fs::read(&shim).unwrap();
    assert!(
        String::from_utf8_lossy(&restored).contains("trace-mcp-launcher v"),
        "expected shell shim after ts rollback"
    );
    let raw = fs::read_to_string(&env_path).unwrap();
    assert!(!raw.contains("TRACE_MCP_ENGINE"), "{raw}");

    let _ = fs::remove_dir_all(&base);
}
