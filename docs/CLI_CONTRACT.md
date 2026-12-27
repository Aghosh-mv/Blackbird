# CLI contract — exit codes, errors, envelope

Status: built (local tests; see handoff evidence). Design source:
slice 09 §5.3–5.5, packet PR-22. Decisions still open are labelled
accept-or-fix below; nothing here claims DEC-02/03/05/06/13 settled.

## Exit-code taxonomy (never renumbered)

| Code | Meaning |
|---|---|
| 0 | success / verdict pass / report-only query |
| 1 | validation or verdict failure — report printed on stdout first |
| 2 | usage error (clap) |
| 3 | input unreadable, unparseable, or wrong schema/kind |
| 4 | external tool unavailable or failed |
| 5 | conflict / refusal to overwrite (reserved for write-safety) |
| 6 | resource-budget refusal, named before work starts |
| 101 | panic (unchanged) |

Changed exits in this slice: `scenario` gate failure 0→1; proof
reports (`lbm-cases`, `lbm-job4`–`lbm-job9`, `truth`) gain an additive
`verdict:{passed,checks}` derived only from boolean fields already
computed (`passed: null` when none — never bails) and exit 1 on
`passed: false`; `vehicle --step` failure 0→4 (report incl.
`step_error` still printed); `remote cancel` poll error 0→1;
`gpu-info --check-dims` refused 0→6 unless `--demonstrate-refusal`
(DEC-13 recommendation, parameterised); missing/unparseable inputs
to `scene validate`, `struct validate`, `mesh info|validate`,
launcher file 1→3; `struct modal --modes` over budget 1→6;
`mesh validate` empty stays 1, now named `mesh_empty`.
Everything else keeps its exit; unclassified errors remain exit 1
with code `internal`. `study run` refused=0 / failed=1 is unchanged
(the model, not a bug).

## Errors

Global `--error-format text|json` (default `text` = the previous
anyhow `Error: <chain>` on stderr, byte-compatible). `json` prints
exactly one stderr line:
`{"schema":"bb-cli-error/1","code":…,"message":…,"path":…,"exit_code":N}`.
Stdout is one pretty JSON document (exceptions: `live cylinder`
JSON Lines, help/version text). Verdict failures print the report on
stdout first in both modes.

Stable codes introduced (for adoption into the shared diagnostic
registry): `internal`, `input_unreadable`, `input_invalid`,
`input_wrong_kind`, `preflight_blocked`, `proof_verdict_failed`,
`scenario_gates_failed`, `external_tool_failed`,
`remote_cancel_poll_failed`, `vram_budget_refused`, `modes_budget`,
`mesh_empty`, `mesh_quality_violations`, `mesh_element_budget`,
`cad_validation_failed`, `results_not_fresh`, `no_analysis_record`,
plus document-preflight codes in `blackbird-cad::document_preflight`.

## Envelope `bb-cli/1` (new read-only commands only)

`document validate|preflight|freshness|results`, `results summary`,
`mesh quality`, `mesh study-summary` print one envelope:
`{schema, command, ok, input:{path, sha256, kind, schema_version,
document_hash}, data, diagnostics:[{code,severity,message,path}],
provenance:{blackbird_version, commit, materials_dir,
external_tools}}`. `commit` is the build-time `BLACKBIRD_COMMIT`
stamp or `null`, never fabricated. Existing commands keep their
stdout shapes. None of the new commands writes any file, ever;
`cad validate --no-write` is likewise read-only and
`--report-out PATH` chooses the report path (the default sidecar is
kept pending the DEC-13 deprecation decision; the report now names
`report_path`, `null` under `--no-write`).

## Freshness (accept-or-fix, DEC-02 open)

`document freshness` (and the freshness embedded in
`document results`) consults the persisted record first:
`data.record_freshness` is `current|stale|unverified|no_analysis`
from `CadDocument::analysis_freshness()` over the record's
`binding`. It exits 0 (`fresh`) only when the record is `current`,
the results file carries provenance whose `document_hash` matches
the current document (normalised as
`AnalysisProvenance::document_hash_for`) and whose `results_hash`
matches the record, **and** the binding cross-checks against that
provenance field by field (`document_hash`, `part_id`,
`solver_scene_hash`, `results_hash`, `run_id`, `body_hash`,
`engineering_setup_hash`; `data.results_file.binding_matches_provenance`).
Binding/provenance disagreement is `stale`
(`binding_provenance_mismatch`, differing fields named); a stale
record is `stale` (`record_stale`) even if the results file is
missing. A legacy record without a binding is `unknown`
(`legacy_record_no_binding`) even when provenance matches —
fail closed, never fresh; likewise missing results file or legacy
results without provenance is `unknown`; no record is
`no_analysis`. Stale/unknown/no_analysis exit 1
(`--require-fresh` is accepted for explicitness and changes
nothing). Freshness is never inferred from timestamps or counts.
`mesh study-summary --document` reports `stale_for_document: null`
with a `study_staleness_unknown` diagnostic: the report's
geometry/bc hash basis is not recorded, so staleness cannot be
derived honestly yet.

## Mesh quality (accept-or-fix, DEC-05/06 open)

`mesh quality` uses the existing library thresholds (aspect ≤ 5,
scaled Jacobian ≥ 0.2, skewness ≤ 0.85), echoed in
`data.thresholds` with `threshold_source`. There are no CLI
threshold flags in v1. Empty mesh fails (`mesh_empty`, exit 1);
`--max-elements` refuses with exit 6 before assessment;
`--worst N` bounds the worst list; unsupported kinds would be
listed in `skipped_kinds` (all six Gmsh kinds here are supported).
Quality-pass does not imply solver capability.
