# Topological name rebind — bijection + production caller (PLAN_55 rank 4)

Persistent face/edge/vertex names resolve against a rebuild by geometry
signature, never by list position. This slice closes two gaps: resolution
had no bijection (two names could both resolve onto one rebuilt entity),
and `topological_rebind` had no production caller (anchors never refreshed,
resolution status never reached the UI).

## Bijection (`crates/blackbird-cad/src/document.rs`)

`resolve_topological_names`, `resolve_edge_names` and
`resolve_vertex_names` enforce a 1:1 name↔entity mapping after per-name
scoring: any rebuild id claimed by more than one Resolved name demotes
every claimant to `Ambiguous` (candidates carries the contested id). No
claimant is refreshed or bound; the names appear in the rebind report's
ambiguous lists and block analysis until re-picked. Overlapping selections
on one entity must be modelled as one name until explicit aliasing exists
(accept-or-fix).

A stored anchor whose embedded `name` disagrees with its store key (or is
empty) resolves `Lost` by key name, naming the tampered spelling — a
hand-edited store is never silently trusted.

## Production caller (`document_kernel.rs`, `topological_rebind.rs`)

`CadDocument::rebind_names_from_exact_report(&report)` is the production
entry point. `recompute_exact` stays read-only; whoever installs its
report calls this. Checked **before any anchor mutates**, refusing by name:

- report carries no kernel topology;
- report is for a part not in this document;
- duplicate kernel face ids or duplicate kernel edge ids (corrupt identity).

Resolved anchors refresh geometry and bump `generation`; Ambiguous/Lost
anchors are left unchanged and named in the returned
`RebuildNamingReport` (`blocking_names()`). Vertex anchors are not
assessed — exact-kernel topology reports no vertices — via
`rebind_faces_edges_after_rebuild`, instead of being falsely reported Lost
against an empty vertex list.

## UI wiring (`cad_panel.rs`, `cad_workspace.rs`)

`CadPanelState::install_exact_report` rebinds before installing, applies
the outcome to named selections (Resolved → new kernel id;
Ambiguous/Lost → status set, kernel id cleared, so existing preflight and
the rank-3 topology blocker rows block by name), dirties the document when
an anchor actually rebound, and returns the naming report (`None` plus a
`topological_rebind_refused` error when rebinding refused).
`run_exact_recompute` surfaces blocking names in `last_error`/`last_message`.

Selections with no persisted anchor are untouched by the rebind: UI naming
reaching the anchor store remains a separate gap, and no status is invented
for them.

## Verification

Local only, CI last: new tests failed before (API absent / no bijection),
pass after; cad + UI lib suites, clippy, header checker. Live OCCT/Gmsh
fixture BLOCKED on this host (tools absent); no pixel GUI claim (headless).
