# PLAN_55 rank 3 — CAD blockers beside topology + equilibrium/provenance rows

Stacked on Phase H (`batman/phase-h-jobs`); land Phase H first.

- Topology tab: each unresolved/ambiguous/lost named selection shows its
  blocker beside the selection, plus a BLOCKERS section listing every
  per-selection blocker and preflight issue verbatim. Previously blockers
  only appeared in Sim Setup.
- Results tab: equilibrium PASS/FAIL/UNKNOWN rows against the scale-aware
  1e-6 tolerance (legacy file without a report = UNKNOWN, never passing;
  non-finite normalised residual = FAIL), then provenance rows (document/
  body/setup/results/scene hashes, part, material, mesh, fixed/load faces,
  solver, units, convergence, run warnings). No provenance = UNVERIFIED.
- Row models are pure functions in `crates/blackbird-ui/src/cad_rows.rs`,
  unit-tested headlessly. No pixel/GUI claim.
