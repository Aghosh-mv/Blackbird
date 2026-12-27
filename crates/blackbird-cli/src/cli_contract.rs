// Copyright (c) 2026 Kalpajit Bepary — Project Blackbird (Vayu Dynamics).
// Licensed under the Apache License, Version 2.0 (LICENSE); retain this notice
// and the NOTICE attribution in modified copies.
// SPDX-License-Identifier: Apache-2.0

//! CLI contract (slice 09 §5.3–5.5, packet PR-22): exit-code taxonomy,
//! typed errors, `--error-format`, and the `bb-cli/1` envelope used by
//! new read-only commands. Existing commands keep their stdout shapes;
//! only their exit codes are classified where unambiguous.
//!
//! Exit taxonomy (never renumbered):
//! `0` success/verdict pass, `1` validation or verdict failure (report
//! printed on stdout first), `2` usage error (clap), `3` input
//! unreadable/unparseable/wrong schema, `4` external tool
//! unavailable/failed, `5` conflict/refusal to overwrite (reserved for
//! write-safety), `6` resource-budget refusal, `101` panic.

use std::fmt;
use std::path::{Path, PathBuf};

use clap::ValueEnum;

/// How the final error is rendered on stderr.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Default)]
pub enum ErrorFormat {
    /// Today's anyhow chain: `Error: <context>: <cause>`.
    #[default]
    Text,
    /// Exactly one stderr line: `bb-cli-error/1` JSON.
    Json,
}

/// A classified CLI failure. `code` is a stable machine-readable name
/// (listed for adoption into the shared diagnostic registry); `exit`
/// is from the taxonomy above.
#[derive(Debug)]
pub struct CliError {
    pub code: &'static str,
    pub exit: u8,
    pub message: String,
    pub path: Option<PathBuf>,
}

impl CliError {
    pub fn new(code: &'static str, exit: u8, message: impl Into<String>) -> Self {
        Self {
            code,
            exit,
            message: message.into(),
            path: None,
        }
    }
    /// Exit 1: validation/verdict failure; report already on stdout.
    pub fn verdict(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(code, 1, message)
    }
    /// Exit 3: input unreadable, unparseable, or wrong schema.
    pub fn input(code: &'static str, message: impl Into<String>, path: &Path) -> Self {
        Self {
            code,
            exit: 3,
            message: message.into(),
            path: Some(path.to_path_buf()),
        }
    }
    /// Exit 4: external tool unavailable or failed.
    pub fn external(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(code, 4, message)
    }
    /// Exit 5: conflict / refusal to overwrite (reserved, write-safety).
    #[allow(dead_code)]
    pub fn conflict(code: &'static str, message: impl Into<String>, path: &Path) -> Self {
        Self {
            code,
            exit: 5,
            message: message.into(),
            path: Some(path.to_path_buf()),
        }
    }
    /// Exit 6: resource-budget refusal, named before work starts.
    pub fn budget(code: &'static str, message: impl Into<String>) -> Self {
        Self::new(code, 6, message)
    }
    pub fn with_path(mut self, path: &Path) -> Self {
        self.path = Some(path.to_path_buf());
        self
    }
    /// One-line `bb-cli-error/1` rendering for `--error-format json`.
    pub fn to_json_line(&self) -> String {
        serde_json::json!({
            "schema": "bb-cli-error/1",
            "code": self.code,
            "message": self.message,
            "path": self.path.as_ref().map(|p| p.display().to_string()),
            "exit_code": self.exit,
        })
        .to_string()
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for CliError {}

/// Classify an error at the process boundary. A `CliError` anywhere in
/// the anyhow chain wins; anything else is the migration shim:
/// exit 1, code `internal`, message = the anyhow chain (today's text).
pub fn classify(err: &anyhow::Error) -> CliError {
    for cause in err.chain() {
        if let Some(cli) = cause.downcast_ref::<CliError>() {
            return CliError {
                code: cli.code,
                exit: cli.exit,
                message: cli.message.clone(),
                path: cli.path.clone(),
            };
        }
    }
    CliError::new("internal", 1, format!("{err:#}"))
}

/// Render the final error on stderr in the requested format. Text mode
/// is byte-compatible with anyhow's `Error: <chain>` termination.
pub fn render_error(err: &anyhow::Error, format: ErrorFormat) -> (String, u8) {
    let cli = classify(err);
    let text = match format {
        ErrorFormat::Text => format!("Error: {}\n", cli.message),
        ErrorFormat::Json => format!("{}\n", cli.to_json_line()),
    };
    (text, cli.exit)
}

/// Input identity block of the envelope. Hashes are of the exact file
/// bytes read; `document_hash` is the library document hash when the
/// input is a CAD document, else `null` — never fabricated.
pub struct EnvelopeInput<'a> {
    pub path: &'a Path,
    pub sha256: String,
    pub kind: &'static str,
    pub schema_version: Option<String>,
    pub document_hash: Option<String>,
}

/// Build (not print) one `bb-cli/1` envelope. `commit` is the build-time
/// `BLACKBIRD_COMMIT` stamp or `null`, never invented. Volatile fields
/// (absolute paths) live only in `input.path`/`provenance` and are
/// excluded from every hash.
pub fn envelope(
    command: &str,
    ok: bool,
    input: &EnvelopeInput<'_>,
    data: serde_json::Value,
    diagnostics: Vec<serde_json::Value>,
    materials_dir: Option<&Path>,
) -> serde_json::Value {
    serde_json::json!({
        "schema": "bb-cli/1",
        "command": command,
        "ok": ok,
        "input": {
            "path": input.path.display().to_string(),
            "sha256": input.sha256,
            "kind": input.kind,
            "schema_version": input.schema_version,
            "document_hash": input.document_hash,
        },
        "data": data,
        "diagnostics": diagnostics,
        "provenance": {
            "blackbird_version": env!("CARGO_PKG_VERSION"),
            "commit": option_env!("BLACKBIRD_COMMIT"),
            "materials_dir": materials_dir.map(|p| p.display().to_string()),
            "external_tools": [],
        },
    })
}

/// One diagnostic entry `{code, severity, message, path}`.
pub fn diagnostic(
    code: &str,
    severity: &str,
    message: impl Into<String>,
    path: Option<&str>,
) -> serde_json::Value {
    serde_json::json!({
        "code": code,
        "severity": severity,
        "message": message.into(),
        "path": path,
    })
}

/// Derive an additive `verdict` for proof reports from boolean fields
/// already computed in the report — no new physics, no invented
/// thresholds. A check is a top-level (or one level nested) boolean
/// whose key is `passed`, `ok`, or ends `_passed`/`_ok`/`_all_ok`,
/// excluding `_report_only` rows and the `quick` mode label. With no
/// such field the verdict is `passed: null` (not assessed), stated in
/// the output; `passed` otherwise ranges over the checks found.
pub fn derive_verdict(report: &serde_json::Value) -> serde_json::Value {
    fn is_check_key(key: &str) -> bool {
        !key.contains("_report_only")
            && (key == "passed" || key == "ok" || key.ends_with("_passed") || key.ends_with("_ok"))
    }
    let mut checks = Vec::new();
    if let Some(map) = report.as_object() {
        for (key, value) in map {
            if key == "verdict" {
                continue;
            }
            match value {
                serde_json::Value::Bool(b) if is_check_key(key) => {
                    checks.push(serde_json::json!({
                        "name": key, "passed": b, "detail": null,
                    }));
                }
                serde_json::Value::Object(inner) => {
                    for (k2, v2) in inner {
                        if let serde_json::Value::Bool(b) = v2 {
                            if is_check_key(k2) {
                                checks.push(serde_json::json!({
                                    "name": format!("{key}.{k2}"),
                                    "passed": b,
                                    "detail": null,
                                }));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let passed = if checks.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::json!(checks
            .iter()
            .all(|c| c["passed"].as_bool().unwrap_or(false)))
    };
    serde_json::json!({ "passed": passed, "checks": checks })
}

/// Insert the derived verdict into a proof report object and return
/// whether it failed (`passed == false`). `null` never bails.
pub fn attach_verdict(report: &mut serde_json::Value) -> bool {
    let verdict = derive_verdict(report);
    let failed = verdict["passed"].as_bool() == Some(false);
    if let Some(map) = report.as_object_mut() {
        map.insert("verdict".to_string(), verdict);
    }
    failed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taxonomy_constructors_carry_exit_codes() {
        assert_eq!(CliError::verdict("v", "m").exit, 1);
        assert_eq!(CliError::input("i", "m", Path::new("x")).exit, 3);
        assert_eq!(CliError::external("e", "m").exit, 4);
        assert_eq!(CliError::conflict("c", "m", Path::new("x")).exit, 5);
        assert_eq!(CliError::budget("b", "m").exit, 6);
    }

    #[test]
    fn classify_prefers_cli_error_in_chain() {
        let err = anyhow::Error::new(CliError::budget("modes_budget", "too many")).context("modal");
        let cli = classify(&err);
        assert_eq!((cli.code, cli.exit), ("modes_budget", 6));
        let plain = classify(&anyhow::anyhow!("boom").context("ctx"));
        assert_eq!((plain.code, plain.exit), ("internal", 1));
        assert_eq!(plain.message, "ctx: boom");
    }

    #[test]
    fn error_format_json_is_one_line() {
        let err = anyhow::Error::new(CliError::input(
            "input_unreadable",
            "reading scene x: no such file",
            Path::new("x.json"),
        ));
        let (text, exit) = render_error(&err, ErrorFormat::Json);
        assert_eq!(exit, 3);
        assert_eq!(text.matches('\n').count(), 1);
        let v: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
        assert_eq!(v["schema"], "bb-cli-error/1");
        assert_eq!(v["exit_code"], 3);
        assert_eq!(v["path"], "x.json");
        let (text, _) = render_error(&err, ErrorFormat::Text);
        assert_eq!(text, "Error: reading scene x: no such file\n");
    }

    #[test]
    fn envelope_shape_and_null_commit() {
        let input = EnvelopeInput {
            path: Path::new("doc.bbdoc.json"),
            sha256: "abc".into(),
            kind: "cad_document",
            schema_version: Some("0.1.0".into()),
            document_hash: Some("def".into()),
        };
        let env = envelope(
            "document validate",
            true,
            &input,
            serde_json::json!({"valid": true}),
            vec![],
            None,
        );
        assert_eq!(env["schema"], "bb-cli/1");
        assert_eq!(env["command"], "document validate");
        assert_eq!(env["ok"], true);
        assert_eq!(env["input"]["sha256"], "abc");
        assert!(env["provenance"]["commit"].is_null() || env["provenance"]["commit"].is_string());
        assert!(env["provenance"]["materials_dir"].is_null());
    }

    #[test]
    fn verdict_derivation_null_pass_and_fail() {
        let mut none = serde_json::json!({"rel_err": 0.01, "quick": true});
        assert!(!attach_verdict(&mut none));
        assert!(none["verdict"]["passed"].is_null());

        let mut pass = serde_json::json!({"gates_all_ok": true, "x": {"passed": true}});
        assert!(!attach_verdict(&mut pass));
        assert_eq!(pass["verdict"]["passed"], true);
        assert_eq!(pass["verdict"]["checks"].as_array().unwrap().len(), 2);

        let mut fail = serde_json::json!({"passed": false, "note_report_only_ok": false});
        assert!(attach_verdict(&mut fail));
        assert_eq!(fail["verdict"]["passed"], false);
    }
}
