# AnalysisRecord input binding

The persisted `engineering.last_analysis` record now carries an additive
`binding` (slice 07 §5.2, slice 14 I4/I5): `document_hash` (document with
`last_analysis` cleared — the single normalisation in
`AnalysisRecord::document_hash_for`, which the structures provenance
writer now delegates to), `body_hash`, `part_id`,
`engineering_setup_hash`, `solver_scene_hash` (input hash), and a
duplicated `results_hash` so hand-editing either copy is detectable.

Freshness without loading results: `CadDocument::analysis_freshness()`
returns `NoAnalysis` (no record), `Current` (live document re-hashes to
the bound value), `Stale { reasons }` (document moved, axis named; a
deleted part moves the document hash), or `Unverified { missing }` (legacy
record without binding, empty hashes, or binding/record results-hash
disagreement — fail closed, never current). Legacy documents parse
unchanged; `binding` is omitted when absent, so old bytes/hashes do not
move. `EngineeringModel::validate` refuses empty binding hashes and a
binding/record results-hash mismatch by field name.

The structural workflow writes the binding from the same provenance it
saves in `results.json`; `record_binding_matches_provenance` cross-checks
record↔provenance identity (legacy unbound records never match). The CAD
panel's `open_document` reconstructs its badge from the binding alone.

Accept-or-fix: `body_hash`/`engineering_setup_hash` are recorded but not
recomputed at freshness time (no kernel/materials access in the cad
crate); the document hash already covers geometry+setup edits, and the
setup hash remains available for the CLI/results cross-check. CLI
`document freshness`/`document results` now consult the record
(`record_freshness`) and cross-check binding against results
provenance field by field; a legacy unbound record reads
`unknown` there even when provenance matches (fail closed).
