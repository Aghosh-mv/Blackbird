# Workbench Studio jobs + extensions build cancel (PLAN_55 rank 5)

Patch-first; only Kalpajit's side pushes main. CI last.

## Workbench Studio (`crates/blackbird-ui/src/workbench.rs`)

Before: every Workbench Studio run (CAD, assembly, multiphysics,
DOE/NSGA-II, cluster probe, LBM jobs 7–10, Q window, cluster window)
executed synchronously on the UI thread, freezing the window; retained
reports stayed on screen unlabelled after their inputs were edited, so a
stale report read as current; there was no cancel.

Now:

- **Worker thread, one job at a time.** `start_job(kind)` snapshots the
  inputs and runs the existing `run_*` body on a worker. A second submit
  is refused by name. No progress percentage is shown — spinner, kind,
  and job id only.
- **Input fingerprints.** Each report records the exact fingerprint
  (floats by bit pattern) of the inputs that produced it.
  `report_freshness(kind)` is `Current` / `Stale` / `Unknown` /
  `NoReport`; the window labels every retained report. An edit during a
  run ingests the result labelled **STALE** (it describes the spawn
  snapshot); inputs returning to their exact previous values make a
  report current again. Kinds with no panel inputs (shipped LBM/Q
  configurations) fingerprint as constants. STL export refuses a stale
  or unrecorded mesh by name; SVG export refuses a stale drawing.
- **Cancel is finish-then-discard.** The `run_*` bodies take no
  `CancelToken`, so cancelling reads **Cancelling** until the worker
  returns and its result is then discarded; the previous report and its
  freshness are retained. Worker panic and channel disconnect are named
  failures, never a stranded Running.
- Ingest merges only the finished kind's outputs, so edits made during
  a run are never overwritten by the snapshot.

Not claimed: polling happens when the Workbench window draws (a job
that finishes while the window is closed is ingested on reopen, not
lost); no pixel verification (headless); the shell JobRegistry does not
yet admit workbench jobs alongside CAD/shell jobs (PR-36b remainder).

## Extensions build cancel (`extensions_manager.rs`, `builder.rs`)

Before: "Build & Reload" ran `build_extension` on a worker with no way
to stop it; a fresh native/wasm mod meant minutes of cargo with the
only remedy killing the app.

Now:

- `blackbird_ext_host::build_extension_cancellable(dir, opts, cancel)`
  checks the token before work, **kills the cargo child** on cancel
  (reader threads are detached, since grandchildren inherit the pipes
  and joining them would turn the cancel back into a wait), and checks
  again before copying the artefact or rewriting manifest pins — a
  cancelled build leaves `extension.json` and the entry artefact
  untouched. Cancellation is the typed `ExtHostError::Cancelled`.
  `build_extension` is unchanged for CLI/MCP callers (never-cancelled
  token).
- The manager shows Building/Cancelling with a **Cancel build** button.
  A cancelled build is never reloaded, including the race where the
  build finished as the cancel landed (outcome discarded, logged); a
  cancel is never logged as a build failure.

Not claimed: grandchildren cargo spawned (rustc) are cargo's to reap —
killing cargo stops the build producing/copying an artefact, it does
not guarantee every compiler process is gone instantly. Windows
wrapper (`.ps1`/`.cmd`) cancel kills the wrapper process; not run on
Windows here.
