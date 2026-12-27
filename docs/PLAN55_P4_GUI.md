# PLAN_55 P4 — GUI truthfulness (remote jobs)

- Remote panel never displays a progress percentage: worker progress is a
  coarse stage mapping, not measured completion. Running/queued/cancelling
  shows a spinner + stage label (indeterminate); terminal state is named.
  The wire `progress` field is retained for compatibility/probe only.
- Selecting a different job (grid click or editing the job-id field) clears
  status, verified result, and errors from the previous job.
- Status/cancel updates are bound to the job id captured at request time;
  a late update for another job is logged as ignored-stale, never applied
  to the current selection.
- Status display carries its fetch age; stale progress is labelled, not
  silently current.
- Worker health is green only when the payload status is `ok`.
- Submit preflight lists every blocker and warning beside the submit
  action (previously first blocker only, warnings dropped); warnings on a
  successful submit are logged.

Residual (other lanes / post-Phase-H wiring): CAD panel preflight blockers
beside topology assignments, equilibrium/provenance rows in CAD Results,
shell solve stale-ingest/cancel, remote worker stage-labelled protocol.
No pixel/GUI verification claimed (headless).
