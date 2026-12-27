# Phase H — workbench jobs contract

Status: built (headless tests); real OCCT/Gmsh end-to-end job runs NOT RUN
on the implementing host. Patch-first slice on `5faf413`; only Kalpajit's
side pushes main.

## What changed

- **Job identity + spawn snapshot** (`crates/blackbird-ui/src/cad_jobs.rs`):
  monotonic `JobId`, `JobKind`/`JobClass`, immutable `JobSnapshot`
  (part, geometry/setup/config hashes, basis label, per-job
  `<base>/jobs/<id>/` output dir, start time). Output carries its snapshot.
- **Ingest-as-Stale** (`cad_panel.rs`): completion is judged against the
  spawn snapshot, never poll-time hashes. Moved geometry/setup/config
  ingests retained results as `Stale` naming the axis; no edit ingests
  `Current` stamped from the snapshot. Opening a document bumps a
  generation in the hash basis and clears prior results/study, so a job
  from a previous document can never ingest Current under the new one.
- **Loaded results freshness**: provenance matching the current document
  is `Current`, a mismatch is `Stale`, legacy files without provenance are
  `Unverified` (`AnalysisStatus::Unverified`) — never Current by default.
- **Cancelling state**: cancel sets the token and shows `Cancelling`
  until the worker checkpoint. Outcome is classified by cause: typed
  cancellation → `Cancelled{stage_reached}`; any other error → `Failed`
  even if cancellation was requested; `Ok` after cancel → `Cancelled`,
  output discarded, never ingested.
- **Panic safety**: worker panics become `Failed` with payload + stage.
- **Registry + queue**: `JobRegistry` admission state machine
  (1 HeavyExternal + 1 HeavyCpu by default, FIFO queue, named queue-full
  refusal, cancel-queued never spawns, FIFO promotion on finish). The CAD
  panel submits analysis/mesh-study through it; other heavy workers
  (bracket/exact/workbench) moving under it is the PR-36b follow-up.
- **Resource caps**: `JobLimits` pre-spawn validation for mesh studies
  (levels, hard element ceiling), reusing the mesh crate's existing
  250k-element / 150k-node budgets. Out-of-bounds configs refuse by name;
  never clamped.
- **Ledger**: bounded `job_history` (default cap 20) records
  completed/failed/cancelled/refused with snapshot hash prefixes;
  failures/cancels never overwrite retained freshness.

## Decisions — recommendations implemented, accept-or-fix

These values were **not** decided by Kalpajit (DEC-07-jobs/cancel pending);
they are the slice-08 proposals, parameterised in
`AdmissionPolicy`/`JobLimits`:

1. Queue (cap 8) rather than refuse when the heavy slot is busy;
   1 HeavyExternal + 1 HeavyCpu concurrently.
2. Hard element ceiling 1,000,000; history cap 20.
3. Ok-after-cancel output discarded (not retained as a stale artifact).
4. `open_document` clears prior results/study (not retain-labelled).
5. Snapshot hash basis is the interim panel basis (parts + sketch profile /
   engineering), basis-labelled in every snapshot. DEC-02 hash authority
   still pending; do not pin these hash values. Material-file changes are
   not in the setup axis yet (provenance `engineering_setup_hash` covers
   that on load; spawn snapshot does not).

## Not in this slice

- Workflow stage sink / true stage ledger from `blackbird-structures`
  (PR-33c): stages remain kernel/workflow/study granularity, honestly
  labelled; failure records carry the job stage reached, not the workflow
  ledger.
- Kernel-discovery probe timeout/kill (discovery is still blocking;
  cancellation is checked before/after it).
- Partial mesh-study retention, per-job dir retention/pruning, bounded
  shutdown, poll-while-closed, 9-step state rail (PR-33c/34/36b/37b).
- S2/S3/S4 accuracy gates unchanged (RED); no thresholds touched.
