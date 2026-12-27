# Shell job registry admission (PR-36b)

Patch-first; only Kalpajit's side pushes main. CI last.

One `JobRegistry` lives in the shell (`SharedJobRegistry`, owned by
`BlackbirdApp`) and is injected into every heavy-job owner. There is no
per-panel admission authority any more: a slot taken by one owner queues
work from every other owner of the same class.

## Owners and classes

| Owner | Job kinds | Class |
| --- | --- | --- |
| CAD panel | analysis, mesh study, exact recompute | HeavyExternal |
| Shell | scene solve, demo suite, verify groups | HeavyCpu |
| Workbench Studio | all 12 heavy runs | HeavyCpu |
| Extensions Manager | extension build (cargo child) | HeavyCpu |

Policy defaults are unchanged from Phase H (`docs/PHASE_H_JOBS.md`):
1 HeavyExternal + 1 HeavyCpu concurrently, FIFO queue cap 8, named
queue-full refusal, bounded history cap 20. These values remain
recommendations pending the DEC-07-jobs answer (accept-or-fix), not a
ratified default.

## Semantics

- **Admit** returns Running / Queued{position} / Refused{reason}.
  Duplicate admission of one job id refuses by name; finishing an
  unknown id frees nothing and promotes nothing.
- **Queued** jobs carry their submit-time payload (CAD document clone +
  snapshot, scene + base dir, verify selection + root, workbench input
  snapshot + fingerprint, extension dir), show their queue position,
  and can be cancelled while queued without ever spawning.
- **Promotion** is state, not a callback: when any owner finishes, the
  registry promotes the next queued job of that class to Running, and
  the owning panel/shell spawns it on its next poll. The shell polls
  CAD, workbench, extensions, solve, demo and verify every frame
  regardless of dialog visibility (poll-while-closed), so slots free
  and queues move without reopening a window.
- **Cancel** keeps each owner's typed semantics: CAD/workbench/
  extension/solve Cancelling states, verify skips remaining groups,
  demo and workbench are honest finish-then-discard (their bodies take
  no token, stated in the UI). Ok-after-cancel is discarded everywhere.
- **History**: every admitted job lands exactly once in the bounded
  registry history (completed / completed_stale / failed / cancelled /
  refused). The CAD panel additionally keeps its own bounded history
  with snapshot hashes. Failures never overwrite freshness state.
- **Exact recompute** is synchronous HeavyExternal work, so it cannot
  queue honestly: a busy slot refuses by name instead of running a
  second external kernel beside an analysis/mesh study.
- **Status bar** derives from the registry: SOLVING/CANCELLING/QUEUED
  for the shell solve, RUNNING when any owner holds a slot, QUEUED
  when work waits, IDLE only when the registry is empty.
- A second build of the same extension directory refuses while one is
  running or queued (two cargos writing the same artefact/pins).
- One job per shell kind (solve/demo/verify) at a time; a duplicate
  submit refuses by name. Workbench/extension/CAD submits may queue
  multiple jobs FIFO.

## Named remainders

- Bracket refresh/build admission (`bracket_results.rs`, G lane) is not
  under the registry yet; it remains a detached worker.
- Remote jobs (`remote_panel.rs`) execute on a remote worker, not
  local heavy CPU/external slots; they are not admitted here.
- Bounded shutdown (cancel-all + bounded join on close) and per-job
  directory retention pruning remain follow-ups; drop/cancel semantics
  of each owner are unchanged.
- JobLimits pre-spawn caps still apply to mesh study (Phase H);
  element/node admission for analysis (PR-37) is not in this slice.
