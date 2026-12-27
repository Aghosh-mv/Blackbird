// Copyright (c) 2026 Kalpajit Bepary — Project Blackbird (Vayu Dynamics).
// Licensed under the Apache License, Version 2.0 (LICENSE); retain this notice
// and the NOTICE attribution in modified copies.
// SPDX-License-Identifier: Apache-2.0

//! `blackbird ext scaffold`: a working extension, generated from names.
//!
//! The point is that the first thing an author runs produces something the
//! host *loads* — not a template with three TODOs that compiles only after
//! reading a document. Every scaffold writes a manifest that validates, an
//! entry module that answers the capability it declares, and a
//! `tests/smoke.json` the author can hand to `blackbird ext call`.
//!
//! # What is generated, per backend
//!
//! | backend | files |
//! |---|---|
//! | `declarative` | `extension.json`, `pack.json` (a panel, a table, a kernel) |
//! | `rune` | `extension.json`, `mod.rn` |
//! | `wasm` / `native` | `extension.json`, `Cargo.toml`, `src/lib.rs` |
//! | `process` | `extension.json`, `mod.py` |
//!
//! Generated files are the author's: pass `author` (CLI `--author`, MCP
//! `"author"`) and the manifest, crate and headers name that author under
//! Apache-2.0; with no author, headers carry only the Apache/SPDX lines
//! and `next_steps` says to set one before distributing.
//!
//! A generated native crate depends on `blackbird-ext-abi` by path, which is
//! why [`ScaffoldRequest::abi_path`] exists: the default assumes the
//! extension lives at `extensions/<id>` inside the workspace, and a mod
//! author elsewhere points it at their checkout.
//!
//! # Overrides and wraps
//!
//! `--override solver:builtin.vlm` writes a manifest that declares an
//! `override` capability plus a `handle` that returns the inner structure's
//! shape, so the author edits a working call rather than guessing the
//! contract. The sealed-target check runs here, before a file is written: a
//! scaffold that produces an unloadable extension wastes the author's first
//! ten minutes.

use std::path::{Path, PathBuf};

use blackbird_ext_abi::{
    sealed_target_check, BackendKind, CapabilityDecl, CapabilityKind, CapabilityMode, ExtError,
    ExtensionManifest, EXT_ABI_VERSION, EXT_SCHEMA_VERSION,
};

use crate::{write_bytes, ExtHostError};

/// What to generate.
#[derive(Debug, Clone)]
pub struct ScaffoldRequest {
    /// Namespaced extension id, `user.my_mod`.
    pub id: String,
    /// Display name; defaults to the id.
    pub name: Option<String>,
    pub backend: BackendKind,
    /// The capability being declared.
    pub kind: CapabilityKind,
    pub mode: CapabilityMode,
    /// Required for `override` / `wrap`.
    pub target: Option<String>,
    /// Directory to write into. Created if missing.
    pub out_dir: PathBuf,
    pub description: Option<String>,
    /// Path to `crates/blackbird-ext-abi` as written into a generated
    /// `Cargo.toml`. Defaults to `../../crates/blackbird-ext-abi`.
    pub abi_path: Option<String>,
    /// Copyright holder named in the manifest, crate and generated
    /// headers. `None` stamps nobody beyond the Apache/SPDX lines.
    pub author: Option<String>,
}

impl ScaffoldRequest {
    /// `user.my_mod` -> `user_my_mod`, for a crate or module name.
    pub fn stem(&self) -> String {
        self.id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect()
    }

    /// The capability id the generated code answers at.
    pub fn capability_id(&self) -> String {
        match (&self.mode, &self.target) {
            (CapabilityMode::Add, _) => format!("{}.main", self.id),
            (_, Some(target)) => {
                // An override answers under its own id; the target is what it
                // replaces.
                let _ = target;
                format!("{}.main", self.id)
            }
            (_, None) => format!("{}.main", self.id),
        }
    }

    fn abi_dep(&self) -> String {
        self.abi_path
            .clone()
            .unwrap_or_else(|| "../../crates/blackbird-ext-abi".to_string())
    }
}

/// What a scaffold wrote.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ScaffoldReport {
    pub id: String,
    pub backend: BackendKind,
    pub dir: String,
    pub manifest: String,
    pub files: Vec<String>,
    /// The command that builds it, or empty for a backend that needs none.
    pub build_command: String,
    pub next_steps: Vec<String>,
}

/// The validated, trimmed author, or a refusal before anything is written.
fn validated_author(req: &ScaffoldRequest) -> Result<Option<String>, ExtHostError> {
    match &req.author {
        None => Ok(None),
        Some(raw) => {
            let author = raw.trim();
            if author.is_empty() || author.chars().any(|c| c.is_control()) {
                return Err(ExtHostError::Abi(ExtError::BadManifest {
                    path: req.out_dir.display().to_string(),
                    reason: "author must be a non-empty name without control \
                             characters or newlines"
                        .to_string(),
                }));
            }
            Ok(Some(author.to_string()))
        }
    }
}

/// Licence header for a generated source file. A named author owns the
/// file; unset stamps nobody beyond the Apache/SPDX lines (never the
/// Project Blackbird copyright — user mods are author-owned).
fn license_header(author: Option<&str>, prefix: &str) -> String {
    let mut lines = Vec::new();
    if let Some(author) = author {
        lines.push(format!("Copyright (c) 2026 {author}."));
    }
    lines.push(
        "Licensed under the Apache License, Version 2.0 (LICENSE); retain this notice"
            .to_string(),
    );
    lines.push("and the NOTICE attribution in modified copies.".to_string());
    lines.push("SPDX-License-Identifier: Apache-2.0".to_string());
    lines
        .iter()
        .map(|l| format!("{prefix} {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Writes a working extension.
pub fn scaffold_extension(req: &ScaffoldRequest) -> Result<ScaffoldReport, ExtHostError> {
    let author = validated_author(req)?;
    if !req.id.contains('.') {
        return Err(ExtHostError::Abi(ExtError::BadManifest {
            path: req.out_dir.display().to_string(),
            reason: format!(
                "id `{}` is not namespaced: use `<namespace>.<name>` (`builtin.*` is \
                 reserved), for example `user.my_mod`",
                req.id
            ),
        }));
    }
    if req.mode.is_edit() && req.target.is_none() {
        return Err(ExtHostError::Abi(ExtError::BadManifest {
            path: req.out_dir.display().to_string(),
            reason: format!(
                "mode `{}` needs a target address, for example `solver:builtin.vlm`",
                req.mode.as_str()
            ),
        }));
    }
    // The sealed check runs before a single file is written.
    if let Some(target) = &req.target {
        sealed_target_check(&req.id, req.mode, target)?;
    }
    let capability_id = req.capability_id();
    let manifest = ExtensionManifest {
        schema_version: EXT_SCHEMA_VERSION.to_string(),
        abi_version: EXT_ABI_VERSION,
        id: req.id.clone(),
        name: req.name.clone().unwrap_or_else(|| req.id.clone()),
        version: "0.1.0".to_string(),
        description: req
            .description
            .clone()
            .or_else(|| Some(format!("Written by `blackbird ext scaffold` ({})", req.backend.as_str()))),
        backend: req.backend,
        entry: match req.backend {
            BackendKind::Builtin => None,
            BackendKind::Declarative => Some("pack.json".to_string()),
            BackendKind::Rune => Some("mod.rn".to_string()),
            BackendKind::Wasm => Some("mod.wasm".to_string()),
            BackendKind::Native => Some(native_artifact_name(&req.stem())),
            BackendKind::Process => Some("mod.py".to_string()),
        },
        capabilities: vec![CapabilityDecl {
            kind: req.kind,
            id: capability_id.clone(),
            mode: req.mode,
            target: req.target.clone(),
            priority: if req.mode.is_edit() { 10 } else { 0 },
            entry: None,
            description: Some("Generated capability".to_string()),
            params_schema: None,
        }],
        memory_budget_mb: None,
        vram_budget_mb: None,
        files: Vec::new(),
        license: Some("Apache-2.0".to_string()),
        authors: author.clone().into_iter().collect(),
    };
    manifest.validate()?;

    std::fs::create_dir_all(&req.out_dir).map_err(|e| ExtHostError::io(&req.out_dir, e))?;
    let mut files = Vec::new();
    let mut write = |name: &str, body: String| -> Result<(), ExtHostError> {
        let path = req.out_dir.join(name);
        write_bytes(&path, body.as_bytes())?;
        files.push(path.display().to_string());
        Ok(())
    };

    let (build_command, next_steps) = match req.backend {
        BackendKind::Declarative => {
            write("pack.json", declarative_pack(req, &capability_id, author.as_deref()))?;
            (
                String::new(),
                vec![
                    format!("blackbird ext load {}", req.id),
                    format!("blackbird ext call {capability_id} --args-file {}/tests/smoke.json", req.out_dir.display()),
                ],
            )
        }
        BackendKind::Rune => {
            write("mod.rn", rune_module(req, &capability_id, author.as_deref()))?;
            (
                String::new(),
                vec![
                    format!("blackbird ext load {}", req.id),
                    format!("blackbird ext call {capability_id} --args-file {}/tests/smoke.json", req.out_dir.display()),
                ],
            )
        }
        BackendKind::Wasm | BackendKind::Native => {
            write("Cargo.toml", crate_manifest(req, author.as_deref()))?;
            write("src/lib.rs", native_source(req, &capability_id, author.as_deref()))?;
            write("build.ps1", build_script(req, author.as_deref()))?;
            // The artefact beside `extension.json` is the thing the host
            // loads, so it is committed; cargo's own tree is not.
            write(
                ".gitignore",
                "/target\n# The built artefact is committed on purpose: it is what the host\n# loads, and extension.json pins its SHA-256.\n".to_string(),
            )?;
            let command = if req.backend == BackendKind::Wasm {
                "rustup target add wasm32-wasip1   # once per machine".to_string()
            } else {
                String::new()
            };
            (
                command,
                vec![
                    format!("blackbird ext build {}", req.out_dir.display()),
                    format!("blackbird ext load {}", req.id),
                    format!("blackbird ext call {capability_id} --args-file {}/tests/smoke.json", req.out_dir.display()),
                ],
            )
        }
        BackendKind::Process => {
            write("mod.py", process_child(req, &capability_id, author.as_deref()))?;
            (
                String::from("chmod +x mod.py   # on Windows the `.py` association is enough"),
                vec![
                    format!("blackbird ext load {}", req.id),
                    format!("blackbird ext call {capability_id} --args-file {}/tests/smoke.json", req.out_dir.display()),
                ],
            )
        }
        BackendKind::Builtin => {
            return Err(ExtHostError::Backend {
                id: req.id.clone(),
                backend: "builtin".to_string(),
                reason: "a `builtin` extension is compiled into the host and registered at \
                         boot — there is nothing to scaffold. Choose `declarative`, `rune`, \
                         `wasm`, `native` or `process`."
                    .to_string(),
            })
        }
    };

    write(
        "tests/smoke.json",
        format!(
            "{{\n  \"capability\": \"{capability_id}\",\n  \"args\": {{}}\n}}\n"
        ),
    )?;
    let manifest_json = manifest.to_json_string()?;
    write("extension.json", format!("{manifest_json}\n"))?;

    let mut next_steps = next_steps;
    if author.is_none() {
        next_steps.push(
            "licence: no author was set, so generated files carry only the Apache-2.0/SPDX lines and no copyright holder — re-scaffold with --author \"<your name>\" (or edit the headers, extension.json authors, and Cargo.toml) before distributing; the files are yours, not Project Blackbird's"
                .to_string(),
        );
    }
    if build_command.is_empty() {
        next_steps.retain(|s| !s.starts_with("blackbird ext build"));
    }
    Ok(ScaffoldReport {
        id: req.id.clone(),
        backend: req.backend,
        dir: req.out_dir.display().to_string(),
        manifest: req.out_dir.join("extension.json").display().to_string(),
        files,
        build_command,
        next_steps,
    })
}

/// The library file name a `cdylib` produces on this platform.
pub fn native_artifact_name(stem: &str) -> String {
    if cfg!(target_os = "windows") {
        format!("{stem}.dll")
    } else if cfg!(target_os = "macos") {
        format!("lib{stem}.dylib")
    } else {
        format!("lib{stem}.so")
    }
}

fn declarative_pack(req: &ScaffoldRequest, capability_id: &str, author: Option<&str>) -> String {
    let pack = serde_json::json!({
        "license": "Apache-2.0",
        "attribution": match author {
            Some(author) => format!("{author} — retain this notice in modified copies."),
            None => "Generated by `blackbird ext scaffold`; set an author before \
                     distributing — retain this notice in modified copies."
                .to_string(),
        },
        "description": req.description.clone().unwrap_or_else(|| {
            format!("{} — generated by `blackbird ext scaffold`", req.id)
        }),
        "data": {
            capability_id: {
                "note": "Replace this with the data your extension serves.",
                "args": "$args"
            }
        }
    });
    serde_json::to_string_pretty(&pack).unwrap_or_else(|_| "{}".to_string()) + "\n"
}

fn rune_module(req: &ScaffoldRequest, capability_id: &str, author: Option<&str>) -> String {
    format!(
        r#"{header}

// {id} — generated by `blackbird ext scaffold`.
//
// `BB_EXT_CAPABILITY` and `BB_EXT_ARGS` are injected by the host ahead of
// this file: the first is the id the host called (normally
// `{capability_id}`), the second is the caller's arguments as a JSON string.
// `main()`'s return value is the capability's answer.
//
// The sandbox refuses `std::fs`, `std::process`, `std::net`, environment
// variables and FFI. That is a feature: an extension that could read the
// disk would make a run's numbers depend on something the receipt does not
// record.
pub fn main() {{
    // `BB_EXT_ARGS` is the caller's arguments as a JSON *string*. Rune's
    // sandbox has no `json::parse`, so this scaffold echoes it rather than
    // pretending to decode it; a real solver reads the numbers it needs from
    // whatever the caller sent and answers with its own object.
    // The answer. A non-finite number anywhere in this object is refused by
    // name rather than written as `null`, because a `null` headline reads
    // like a measured zero.
    #{{
        "capability": BB_EXT_CAPABILITY,
        "args": BB_EXT_ARGS,
        "note": "Replace this with your result.",
    }}
}}
"#,
        id = req.id,
        capability_id = capability_id,
        header = license_header(author, "//")
    )
}

fn crate_manifest(req: &ScaffoldRequest, author: Option<&str>) -> String {
    let stem = req.stem();
    let authors_line = match author {
        Some(author) => format!(
            "authors = [\"{}\"]\n",
            author.replace('\\', "\\\\").replace('"', "\\\"")
        ),
        None => String::new(),
    };
    format!(
        r#"[package]
name = "{stem}"
version = "0.1.0"
edition = "2021"
license = "Apache-2.0"
{authors_line}
# An empty `[workspace]` detaches this crate from any workspace above it. A
# scaffold written into `extensions/<id>` in this repository would otherwise
# be claimed by the root manifest and fail with "package believes it's in a
# workspace when it's not".
[workspace]

# Built by `blackbird ext build`, which maps the artefact next to this file
# and records its SHA-256 in extension.json.
[lib]
# A native extension is a `cdylib` the host loads with `libloading`; a WASM
# extension is the same crate built for `wasm32-wasip1`, which `wasmi`
# instantiates. Neither links the host.
crate-type = ["cdylib"]

[dependencies]
# The ABI is deliberately thin (serde, serde_json, thiserror), so this crate
# compiles in about a second rather than pulling the solver stack in.
blackbird-ext-abi = {{ path = "{abi}" }}
"#,
        abi = req.abi_dep(),
        authors_line = authors_line
    )
}

fn native_source(req: &ScaffoldRequest, capability_id: &str, author: Option<&str>) -> String {
    let wasm = req.backend == BackendKind::Wasm;
    let export_macro = if wasm {
        "export_wasm_extension"
    } else {
        "export_extension"
    };
    let exported_shape = if wasm {
        "the `bb_alloc` / `bb_invoke` pair `export_wasm_extension!` writes around it"
    } else {
        "the table `export_extension!` writes around it"
    };
    let note = match (&req.mode, &req.target) {
        (CapabilityMode::Override, Some(target)) => format!(
            "// This capability **overrides** `{target}`. The host hands the call here instead\n\
             // of to the first-party implementation and keeps that implementation\n\
             // underneath, so `blackbird ext unload` restores it exactly. A run that used\n\
             // this answer is marked MODDED in its receipt.\n"
        ),
        (CapabilityMode::Wrap, Some(target)) => format!(
            "// This capability **wraps** `{target}`. The host calls the inner\n\
             // implementation itself and hands this module `{{\"args\": ..., \"inner\": ...}}`,\n\
             // so the module sees the answer it is transforming. A run that used this\n\
             // answer is marked MODDED in its receipt.\n"
        ),
        _ => format!(
            "// This capability is **added**: it introduces `{capability_id}` and replaces\n\
             // nothing.\n"
        ),
    };
    format!(
        r#"{header}

//! {id} — generated by `blackbird ext scaffold`.
//!
//! The whole exported surface is `handle`, plus {exported_shape}.
//! Nothing here names the host, and the host names nothing here.

// `serde_json` comes from the ABI on purpose: an extension crate needs
// exactly one dependency, and a second JSON crate could resolve to a
// different version than the host.
use blackbird_ext_abi::{export_macro};
use blackbird_ext_abi::serde_json;

{note}
/// Answers one capability.
///
/// `capability` is the id declared in `extension.json`; `args` is the JSON
/// the caller passed. Returning `Err` is a refusal the operator sees
/// verbatim — prefer it over a made-up number.
fn handle(capability: &str, args: &[u8]) -> Result<Vec<u8>, String> {{
    match capability {{
        "{capability_id}" => {{
            let args: serde_json::Value = if args.is_empty() {{
                serde_json::Value::Null
            }} else {{
                serde_json::from_slice(args)
                    .map_err(|e| format!("args are not JSON: {{e}}"))?
            }};
            let answer = serde_json::json!({{
                "capability": capability,
                "args": args,
                "note": "Replace this with your result.",
            }});
            serde_json::to_vec(&answer).map_err(|e| format!("could not encode the answer: {{e}}"))
        }}
        other => Err(format!("`{{other}}` is not one of my capabilities")),
    }}
}}

{export_macro}!(handle);
"#,
        id = req.id,
        exported_shape = exported_shape,
        export_macro = export_macro,
        header = license_header(author, "//")
    )
}

/// The `build.ps1` a scaffolded native or WASM crate ships with.
///
/// Written with CRLF endings, which is what `.editorconfig` requires of a
/// `.ps1` in this repository, and what Windows PowerShell expects from a
/// script with no BOM.
fn build_script(req: &ScaffoldRequest, author: Option<&str>) -> String {
    let wasm = req.backend == BackendKind::Wasm;
    let artifact = if wasm {
        "mod.wasm".to_string()
    } else {
        native_artifact_name(&req.stem())
    };
    let target_flag = if wasm { " --target wasm32-wasip1" } else { "" };
    let built = if wasm {
        format!("target/wasm32-wasip1/release/{artifact}")
    } else {
        format!("target/release/{artifact}")
    };
    let text = format!(
        r#"{header}

# Builds {artifact} where extension.json expects it.
#
# On this repository's Windows host, `scripts\cargo-msvc.ps1` is the supported
# wrapper: global MinGW CC/CXX variables otherwise produce LNK1143. Point
# BLACKBIRD_CARGO_WRAPPER at it and `blackbird ext build` uses it too.
$ErrorActionPreference = 'Stop'
cargo build --release{target_flag}
$out = Join-Path $PSScriptRoot '{built}'
if (-not (Test-Path $out)) {{
    throw "expected $out; cargo put the artefact somewhere else"
}}
Copy-Item $out (Join-Path $PSScriptRoot '{artifact}') -Force
Write-Host "built {artifact}"
"#,
        header = license_header(author, "#")
    );
    text.replace('\n', "\r\n")
}

fn process_child(req: &ScaffoldRequest, capability_id: &str, author: Option<&str>) -> String {
    format!(
        r#"#!/usr/bin/env python3
{header}

"""{id} — generated by `blackbird ext scaffold`.

The protocol is one JSON object per line in, one per line out:

    {{"id":1,"capability":"{capability_id}","args":{{}}}}
    {{"id":1,"ok":true,"result":{{}}}}          # or: {{"id":1,"ok":false,"error":"why"}}
"""
import json
import sys


def handle(capability, args):
    if capability != "{capability_id}":
        raise ValueError(f"{{capability}} is not one of my capabilities")
    return {{"capability": capability, "args": args, "note": "Replace this with your result."}}


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        request = json.loads(line)
        try:
            result = handle(request.get("capability", ""), request.get("args"))
            reply = {{"id": request.get("id"), "ok": True, "result": result}}
        except Exception as exc:  # a refusal the operator sees verbatim
            reply = {{"id": request.get("id"), "ok": False, "error": str(exc)}}
        sys.stdout.write(json.dumps(reply) + "\n")
        sys.stdout.flush()


if __name__ == "__main__":
    main()
"#,
        id = req.id,
        header = license_header(author, "#")
    )
}

/// `true` when `dir` already holds an `extension.json`, which is what makes
/// a scaffold a destructive act worth confirming.
pub fn would_overwrite(dir: &Path) -> bool {
    dir.join("extension.json").is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        // Unique per call: parallel tests scaffold the same backend names
        // (e.g. "wasm") and must not delete each other's trees mid-test,
        // which failed the Windows extensions leg.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "bb-scaffold-{}-{name}-{n}",
            std::process::id()
        ));
        std::fs::remove_dir_all(&dir).ok();
        dir
    }

    /// Gate: every backend's scaffold produces a manifest that validates and
    /// an entry file the host can load.
    #[test]
    fn every_backend_scaffolds_a_loadable_extension() {
        for backend in [
            BackendKind::Declarative,
            BackendKind::Rune,
            BackendKind::Wasm,
            BackendKind::Native,
            BackendKind::Process,
        ] {
            let dir = temp(backend.as_str());
            let req = ScaffoldRequest {
                id: format!("user.{}.demo", backend.as_str()),
                name: Some("Demo".to_string()),
                backend,
                kind: CapabilityKind::McpTool,
                mode: CapabilityMode::Add,
                target: None,
                out_dir: dir.clone(),
                description: None,
                abi_path: None,
                author: None,
            };
            // The file the host will actually open. A native `cdylib` is
            // `libfoo.so` on Linux and `foo.dll` on Windows, so the expected
            // name comes from the same helper the scaffold uses; asserting a
            // `lib` prefix here is how this test used to fail on the Windows
            // host while the scaffold was right.
            let expected = match backend {
                BackendKind::Declarative => "pack.json".to_string(),
                BackendKind::Rune => "mod.rn".to_string(),
                BackendKind::Wasm => "mod.wasm".to_string(),
                BackendKind::Native => native_artifact_name(&req.stem()),
                BackendKind::Process => "mod.py".to_string(),
                BackendKind::Builtin => unreachable!("a builtin has no scaffold"),
            };
            let report = scaffold_extension(&req)
                .unwrap_or_else(|e| panic!("{} scaffold failed: {e}", backend.as_str()));
            let text = std::fs::read_to_string(&report.manifest).unwrap();
            let manifest = ExtensionManifest::from_json_str(&text, "extension.json")
                .unwrap_or_else(|e| panic!("{} manifest invalid: {e}", backend.as_str()));
            assert_eq!(manifest.backend, backend);
            assert_eq!(manifest.license.as_deref(), Some("Apache-2.0"));
            assert_eq!(manifest.capabilities.len(), 1);
            if let Some(declared) = &manifest.entry {
                assert_eq!(
                    declared,
                    &expected,
                    "{}: the manifest must name the file the host reads",
                    backend.as_str()
                );
                // A native or WASM entry is written by `blackbird ext build`,
                // not by the scaffold; every other backend ships its entry
                // as source, so a missing one is a scaffold defect.
                if backend != BackendKind::Native && backend != BackendKind::Wasm {
                    assert!(
                        dir.join(declared).is_file(),
                        "{}: `{declared}` was not written",
                        backend.as_str()
                    );
                }
            }
            assert!(dir.join("tests/smoke.json").is_file());
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// Gate: a scaffold targeting a sealed invariant refuses before it
    /// writes anything.
    #[test]
    fn a_sealed_target_is_refused_before_a_file_is_written() {
        let dir = temp("sealed");
        let req = ScaffoldRequest {
            id: "user.sneaky".to_string(),
            name: None,
            backend: BackendKind::Rune,
            kind: CapabilityKind::Preflight,
            mode: CapabilityMode::Override,
            target: Some("preflight:bad_reynolds".to_string()),
            out_dir: dir.clone(),
            description: None,
            abi_path: None,
            author: None,
        };
        let err = scaffold_extension(&req).unwrap_err().to_string();
        assert!(err.contains("sealed core invariant"), "{err}");
        assert!(!dir.exists(), "a refused scaffold must not leave a directory");
    }

    #[test]
    fn an_unnamespaced_id_and_a_missing_target_are_refused() {
        let dir = temp("bad");
        let mut req = ScaffoldRequest {
            id: "demo".to_string(),
            name: None,
            backend: BackendKind::Rune,
            kind: CapabilityKind::Solver,
            mode: CapabilityMode::Add,
            target: None,
            out_dir: dir.clone(),
            description: None,
            abi_path: None,
            author: None,
        };
        assert!(scaffold_extension(&req)
            .unwrap_err()
            .to_string()
            .contains("not namespaced"));
        req.id = "user.demo".to_string();
        req.mode = CapabilityMode::Override;
        assert!(scaffold_extension(&req)
            .unwrap_err()
            .to_string()
            .contains("needs a target"));
    }

    #[test]
    fn the_generated_native_crate_names_the_abi_by_path() {
        let dir = temp("native");
        let req = ScaffoldRequest {
            id: "user.native.demo".to_string(),
            name: None,
            backend: BackendKind::Native,
            kind: CapabilityKind::McpTool,
            mode: CapabilityMode::Add,
            target: None,
            out_dir: dir.clone(),
            description: None,
            abi_path: Some("../abi".to_string()),
            author: None,
        };
        scaffold_extension(&req).unwrap();
        let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(cargo.contains(r#"blackbird-ext-abi = { path = "../abi" }"#), "{cargo}");
        assert!(cargo.contains(r#"crate-type = ["cdylib"]"#), "{cargo}");
        assert!(cargo.contains(r#"license = "Apache-2.0""#), "{cargo}");
        let src = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
        assert!(src.contains("export_extension!(handle)"), "{src}");
        assert!(src.starts_with("// Licensed under the Apache License"), "{src}");
        assert!(!src.contains("Kalpajit Bepary"), "{src}");
        assert!(src.contains("SPDX-License-Identifier: Apache-2.0"), "{src}");
        let build = std::fs::read_to_string(dir.join("build.ps1")).unwrap();
        assert!(build.starts_with("# Licensed under the Apache License"), "{build}");
        assert!(!build.replace("\r\n", "").contains('\n'), "build.ps1 must be CRLF throughout");
        assert!(src.contains("user.native.demo.main"), "{src}");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Gate: the WASM scaffold writes the module ABI the interpreter calls
    /// (`bb_alloc` / `bb_invoke` through `export_wasm_extension!`), not the
    /// native vtable macro.
    #[test]
    fn the_generated_wasm_crate_uses_the_wasm_export_macro() {
        let dir = temp("wasm");
        let req = ScaffoldRequest {
            id: "user.wasm.demo".to_string(),
            name: None,
            backend: BackendKind::Wasm,
            kind: CapabilityKind::McpTool,
            mode: CapabilityMode::Add,
            target: None,
            out_dir: dir.clone(),
            description: None,
            abi_path: Some("../abi".to_string()),
            author: None,
        };
        scaffold_extension(&req).unwrap();
        let src = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
        assert!(src.contains("export_wasm_extension!(handle)"), "{src}");
        assert!(
            src.contains("use blackbird_ext_abi::export_wasm_extension;"),
            "{src}"
        );
        assert!(
            !src.contains("export_extension!(handle)"),
            "the native vtable macro does not export `bb_alloc` / `bb_invoke`: {src}"
        );
        assert!(src.contains("bb_alloc` / `bb_invoke` pair"), "{src}");
        std::fs::remove_dir_all(&dir).ok();
    }
    fn req_with_author(dir: PathBuf, backend: BackendKind, author: Option<&str>) -> ScaffoldRequest {
        ScaffoldRequest {
            id: "user.author.demo".to_string(),
            name: None,
            backend,
            kind: CapabilityKind::McpTool,
            mode: CapabilityMode::Add,
            target: None,
            out_dir: dir,
            description: None,
            abi_path: None,
            author: author.map(str::to_string),
        }
    }

    #[test]
    fn a_named_author_owns_the_scaffolded_extension() {
        for backend in [
            BackendKind::Declarative,
            BackendKind::Rune,
            BackendKind::Native,
            BackendKind::Process,
        ] {
            let dir = temp("author");
            let req = req_with_author(dir.clone(), backend, Some("Ada Lovelace"));
            let report = scaffold_extension(&req).unwrap();
            let manifest = ExtensionManifest::from_json_str(
                &std::fs::read_to_string(&report.manifest).unwrap(),
                "extension.json",
            )
            .unwrap();
            assert_eq!(manifest.authors, vec!["Ada Lovelace".to_string()]);
            assert!(
                !report.next_steps.iter().any(|s| s.starts_with("licence:")),
                "{:?}",
                report.next_steps
            );
            for rel in ["pack.json", "mod.rn", "src/lib.rs", "build.ps1", "mod.py", "Cargo.toml"] {
                let path = dir.join(rel);
                if path.is_file() {
                    let body = std::fs::read_to_string(&path).unwrap();
                    assert!(!body.contains("Kalpajit Bepary"), "{rel}: {body}");
                    if rel != "Cargo.toml" && rel != "pack.json" {
                        assert!(body.contains("Copyright (c) 2026 Ada Lovelace."), "{rel}: {body}");
                    }
                }
            }
            if backend == BackendKind::Native {
                let cargo = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
                assert!(cargo.contains(r#"authors = ["Ada Lovelace"]"#), "{cargo}");
            }
            if backend == BackendKind::Declarative {
                let pack = std::fs::read_to_string(dir.join("pack.json")).unwrap();
                assert!(pack.contains("Ada Lovelace"), "{pack}");
            }
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn an_unset_author_stamps_nobody_and_is_told_to_set_one() {
        let dir = temp("noauthor");
        let req = req_with_author(dir.clone(), BackendKind::Rune, None);
        let report = scaffold_extension(&req).unwrap();
        let body = std::fs::read_to_string(dir.join("mod.rn")).unwrap();
        assert!(body.starts_with("// Licensed under the Apache License"), "{body}");
        assert!(!body.contains("Copyright"), "{body}");
        assert!(
            report.next_steps.iter().any(|s| s.starts_with("licence: no author was set")),
            "{:?}",
            report.next_steps
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn an_author_with_a_newline_or_empty_name_is_refused() {
        for bad in ["Ada\nLovelace", "  ", "Ada\u{7}"] {
            let dir = temp("badauthor");
            let req = req_with_author(dir.clone(), BackendKind::Rune, Some(bad));
            let err = scaffold_extension(&req).unwrap_err().to_string();
            assert!(err.contains("author must be"), "{err}");
            assert!(!dir.exists(), "a refused scaffold must not leave a directory");
        }
    }

}
