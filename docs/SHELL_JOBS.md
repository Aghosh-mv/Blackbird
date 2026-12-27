# Shell solve jobs
Spawn snapshot (scene canonical hash) judged at ingest: edit/open during solve => STALE retained, current scene/run untouched. Cancel: Cancelling until worker returns, outcome discarded (long solvers poll CancelToken via run_scene_cancellable; short solvers finish-then-discard). Worker panic/disconnect => FAILED. Badge shows SOLVING/CANCELLING, never IDLE while active.
