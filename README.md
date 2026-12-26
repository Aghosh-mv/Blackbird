<p align="center">
  <img src="docs/assets/blackbird_vangogh_banner.jpg" alt="Project Blackbird — Van Gogh inspired aerodynamic streamlines flowing past a swept-wing jet silhouette" width="100%" />
</p>

<h1 align="center">Project Blackbird</h1>

<p align="center">
  <strong>Headless-first multiphysics &amp; aerodynamics simulation engine in Rust — built for engineers and AI agents.</strong>
</p>

<p align="center">
  <img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-blue.svg" />
  <img alt="Rust 1.98.1" src="https://img.shields.io/badge/rust-1.98.1-orange.svg" />
  <img alt="Workspace: 21 crates" src="https://img.shields.io/badge/crates-21-2f81f7.svg" />
  <img alt="Strict breadth: 74.4%" src="https://img.shields.io/badge/strict%20breadth-74.4%25%20(58%2F78)-2ea44f.svg" />
  <img alt="Weighted breadth: 81.4%" src="https://img.shields.io/badge/weighted%20breadth-81.4%25%20(63.5%2F78)-1f6feb.svg" />
  <img alt="Platforms: Windows & Linux" src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-555555.svg" />
</p>

---

## What We Are Doing — and How

**Project Blackbird** is an open-source, headless-first physics simulation engine written in **Rust**. It performs the real numerical maths — panel methods, vortex lattice, finite-volume RANS, lattice-Boltzmann fluid dynamics, finite-element structures, rigid-body contact dynamics, MNA circuits, electromagnetics, and multi-objective optimization — and emits **deterministic JSON results with SHA-256 provenance receipts**. The desktop 3D GUI is optional.

### Core Engineering Principles
- **Clean-room, literature-backed solvers:** Algorithms are implemented from open published papers (Drela 1989, Lehmann 2022, Ginzburg et al., Guo et al., Smagorinsky 1963 / Lilly 1967, Roache GCI) — never copied from GPL or non-commercial projects.
- **Strict oracle boundary:** External GPL/LGPL tools (**Gmsh**, **FreeCAD**, **CalculiX**, **SU2**, **OpenFOAM**, **XFOIL**, **AVL**) run solely as separate child processes communicating via files. None are linked or vendored.
- **Fail loudly, never guess:** Unknown units, non-watertight meshes, out-of-range Mach numbers, missing provenance, or unphysical inputs return structured errors naming the offending field.
- **Built for modest hardware:** Runs on discrete GPUs (RTX 3050 6 GB baseline with a 5,000 MB hard VRAM ceiling), integrated graphics, or CPU-only headless CI machines.
- **Agent-native & scriptable:** Every solver is reachable through one Rust library API, a JSON CLI (`blackbird`), an MCP server (`blackbird-mcp`), a persistent daemon (`blackbird-d`), and a sandboxed Rune scripting runtime.

> **New here?** Start with the 5-minute quickstart: [`docs/ALPHA_QUICKSTART.md`](docs/ALPHA_QUICKSTART.md) (Windows zip via `scripts\package-alpha.ps1`, Linux tarball via `scripts/package-alpha.sh`).

---

## Repository Statistics at a Glance

_Measured directly from `main` (`c2b82b0`) and [`docs/MODULE_MAP.md`](docs/MODULE_MAP.md):_

| Metric | Value | Source |
|---|---:|---|
| Workspace crates | **21** | `crates/` |
| Commits on `main` | **1,761** | `git rev-list --count HEAD` |
| Rust source files | **260** | `git ls-files -- '*.rs'` |
| Lines of Rust | **275,001** | tracked `.rs` files |
| WGSL compute & render shaders | **6** (**2,354 lines**) | `git ls-files -- '*.wgsl'` |
| Code files passing Apache-2.0 header check | **284 / 284** | `scripts/apply_license_headers.py --check` |
| Tracked breadth modules | **78** | [`docs/MODULE_MAP.md`](docs/MODULE_MAP.md) |
| Modules `DONE` / `PARTIAL` / `MISSING` | **58 / 11 / 9** | [`docs/MODULE_MAP.md`](docs/MODULE_MAP.md) |

---

## Progress Counter — How Much Is Done vs. Left

_Source of truth: [`docs/MODULE_MAP.md`](docs/MODULE_MAP.md) (reproducible via §4 PowerShell snippet). "DONE" measures gated breadth, **not** accuracy parity with ANSYS or CATIA._

```text
Strict Breadth   (DONE / 78)               [███████████████░░░░░]  74.4%  (58 / 78)
Weighted Breadth ((DONE + 0.5×PARTIAL)/78) [████████████████░░░░]  81.4%  (63.5 / 78)
In Progress      (PARTIAL / 78)            [███░░░░░░░░░░░░░░░░░]  14.1%  (11 / 78)
Still Left       (MISSING / 78)            [██░░░░░░░░░░░░░░░░░░]  11.5%  (9 / 78)
```

### Honest Accuracy Gate Status

Red gates are **never** hidden or widened to look green:

| Tier / Gate | Status | Evidence & Notes |
|---|---|---|
| Tier 0 — 2D panel + IBL (`panel_2d`) | **GREEN** | NACA 0012/2412 `Cl` ≤ 3%, `Cd` ≤ 10% vs XFoil ref, sweep < 5 s (attached flow only) |
| Tier 1 — 3D horseshoe VLM, propwash, unsteady | **GREEN** | Induced drag ≤ 5%, slipstream ≤ 5%, unsteady peak `Cl` ≤ 12%. AVL numeric parity **deferred** |
| Tier 2 — CPU/GPU D3Q19 LBM canonical | **GREEN** | Poiseuille & canonical proofs pass |
| **S4** — GPU external-flow LBM cylinder drag | **RED** | Finest `Cd = 1.0954` (−8.7% vs 1.2), window drift 7.3% (resolution limit ~8,333 cells/D) |
| **S2** — Unstructured RANS Ladson drag | **RED** | +45.6 counts vs 5-count gate at 112,640 cells (~17 h full run not started) |
| **S3** — Unstructured RANS grid study | **RED** | 14.86% → 10.80% vs < 3% target (S1 `.msh` v2 import letter met) |
| Structures & rigid-body dynamics | **GREEN** | `structures` + `rigid` verify groups; `cantilever_benchmark` equilibrium & monotonic convergence |
| VTK / VTU external export (`B5`) | **GREEN** | Verified externally with VTK 9.7.3 + meshio 5.3.5 (`scripts/verify_vtk_external.py`) |

Full measured numbers live in [`docs/VALIDATION_GATES.md`](docs/VALIDATION_GATES.md).

---

## Architecture

Blackbird enforces a strict **library-first, thin-adapter** dependency direction: all simulation logic lives inside the core, CAD, solver, and GPU crates; scripts orchestrate solves above solvers; CLI, daemon, MCP, and GUI remain thin clients calling the same library APIs.

```mermaid
flowchart TB
  subgraph Foundation["Foundation & ABI"]
    ext_abi["blackbird-ext-abi"]
    core["blackbird-core"]
    cad["blackbird-cad"]
    circuit["blackbird-circuit"]
  end

  subgraph Physics["Physics, Meshing & Compute"]
    solvers["blackbird-solvers"]
    gpu["blackbird-gpu"]
    structures["blackbird-structures"]
    rigid["blackbird-rigid"]
    emag["blackbird-emag"]
    opt["blackbird-opt"]
    data["blackbird-data"]
    cluster["blackbird-cluster"]
  end

  subgraph Runtime["Runtime & Orchestration"]
    live["blackbird-live"]
    daemon["blackbird-daemon"]
    script["blackbird-script"]
    ext_host["blackbird-ext-host"]
    vcs["blackbird-vcs"]
    remote["blackbird-remote"]
  end

  subgraph Adapters["Thin User & Agent Adapters"]
    cli["blackbird-cli (blackbird)"]
    mcp["blackbird-mcp (blackbird-mcp)"]
    ui["blackbird-ui (blackbird-ui)"]
  end

  ext_abi --> core
  core --> solvers
  core --> gpu
  core --> structures
  core --> rigid
  core --> emag
  core --> opt
  core --> data
  core --> cluster
  cad --> structures
  cad --> rigid
  solvers --> live
  solvers --> daemon
  solvers --> script
  solvers --> ext_host
  gpu --> live
  gpu --> daemon
  gpu --> ext_host
  structures --> live
  live --> ext_host
  script --> ext_host
  ext_host --> cli
  ext_host --> mcp
  ext_host --> ui
  daemon --> cli
  daemon --> mcp
  vcs --> cli
  remote --> cli
```

### Workspace Crates (21)

| Crate | Purpose |
|---|---|
| `blackbird-ext-abi` | Frozen extension ABI: manifest/capability schemas, C vtables, bulk slices, `UiSpec` |
| `blackbird-core` | Scene JSON (`0.1.0`), SHA-256 receipts, ISA + ΔISA atmosphere, airfoils, VRAM governor, wind, ground, suspension, 6-DoF flight, design studies |
| `blackbird-cad` | Parametric bodies, STL/PLY/OBJ/3MF/glTF/GLB/STEP intake, validation/repair, 2D sketcher, feature tree, mates, plane frames, provenance-backed face picking |
| `blackbird-solvers` | Panel 2D, NeuralFoil-style cross-check, VLM + AVL `.avl` import, propwash, unsteady/dynamic stall, CPU LBM, structured + Gmsh RANS, CHT, acoustics, 1D compressible |
| `blackbird-gpu` | `wgpu` adapter ranking, governor-checked compute kernels, D3Q19 FP32/FP16 LBM, external-flow LBM + GPU voxelizer, mod kernel dispatch |
| `blackbird-structures` | FEA (`Bar2`/`Beam2`/`Tri3`/`Tet4`/`Hex8`), modal, thermal, buckling, fatigue, fracture, composites, nonlinear, explicit, SIMP topology, CalculiX bridge, mesh study |
| `blackbird-rigid` | Rigid-body dynamics: GJK/EPA, BVH, XPBD joints, CCD, islands/sleep, terrain/mesh colliders, live stepper |
| `blackbird-circuit` | SPICE-style MNA: DC, transient, AC sweep, diode/BJT/MOSFET/op-amp/logic gates |
| `blackbird-emag` | 2D/3D magnetostatics FEM, Lorentz force, eddy-current skin depth and loss |
| `blackbird-opt` | Latin hypercube sampling, RBF surrogate, NSGA-II multi-objective optimizer |
| `blackbird-cluster` | RCB/slab partitioning, thread ranks, SU2 case export |
| `blackbird-live` | Real-time steppers (Poiseuille, cylinder LBM, UVLM, Newmark, crack, fatigue, POD-ROM) and typical-section FSI/flutter |
| `blackbird-data` | Frozen-provenance weather import (Open-Meteo, METAR) |
| `blackbird-script` | Sandboxed Rune `0.14.2` scripting layer with execution budgets |
| `blackbird-ext-host` | Extension discovery, registry, 56 first-party slots, declarative/Rune/WASM/native/process backends, hot reload |
| `blackbird-daemon` | Persistent job queue with bounded GPU concurrency & cooperative cancellation (`blackbird-d`) |
| `blackbird-vcs` | Local content-addressed versioning: objects, branches, diff, merge, fsck |
| `blackbird-remote` | Remote compute worker/client with verified receipts and Colab notebook generator |
| `blackbird-cli` | Headless CLI (`blackbird`); JSON on stdout, logs on stderr |
| `blackbird-mcp` | Hand-written MCP JSON-RPC server (stdio and HTTP) |
| `blackbird-ui` | Optional `eframe`/`egui-wgpu` 3D viewport, CAD/CAE Bracket Workbench, undo/redo, live mode |

---

## Current Modules vs. What Is Planned

### Domain Summary (78 Modules Tracked in [`docs/MODULE_MAP.md`](docs/MODULE_MAP.md))

| Domain | Done | Partial | Missing | Highlights |
|---|---:|---:|---:|---|
| **A. CAD & Geometry** | 10 | 2 | 1 | Parametric bodies, STL/PLY/OBJ/3MF/glTF/GLB, repair, 2D sketcher, feature tree, mates, vehicle builder, 3-view SVG; STEP (`A4`) & B-rep edits (`A5`) partial |
| **B. Meshing & Exchange** | 5 | 1 | 1 | Structured meshes, external Gmsh + `MeshReceipt`, VTK/VTU verified externally (`B5`), units contract, named selections |
| **C. Aero & Fluids** | 13 | 4 | 4 | Panel 2D, VLM + AVL import, viscous VLM, BEMT propwash, unsteady stall, Dryden gust, GPU LBM proofs, 1D compressible, CHT, acoustics, FSI |
| **D. Structures & Dynamics** | 12 | 0 | 1 | Linear static FEA, modal, thermal, buckling, fatigue, fracture, nonlinear, explicit, composites, SIMP topology, rigid bodies, suspension, terrain |
| **E. Electromagnetics & Circuits** | 4 | 0 | 1 | 2D/3D magnetostatics, eddy currents, SPICE-style MNA circuits |
| **F. Optimization & Design** | 3 | 0 | 1 | Design studies (wing + non-wing), LHS/RBF/NSGA-II |
| **G. Platform, Workflow & UX** | 11 | 4 | 0 | CLI (~40 subcommands), Rune sandbox, MCP server, daemon, extensions (5 backends), local VCS, materials, weather, live steppers |
| **Total** | **58** | **11** | **9** | **74.4% strict · 81.4% weighted** |

### Planned / Not Yet Implemented (9 `MISSING` Modules)

| ID | Module | Domain | Current State |
|---|---|---|---|
| `A13` | Interactive CAD modelling UI (full sketch/edit workspace) | CAD | Partial bracket workbench exists; full CAD editor not built |
| `B4` | Conforming CGNS / HDF5 import & export | Meshing | Deferred (`hdf5` banned by policy) |
| `C14` | 2D/3D compressible shock-capturing CFD | Fluids | 1D Euler library + CLI seam exists (`C13`) |
| `C19` | Mesh-coupled aeroelasticity / loads transfer | Fluids | Typical-section FSI only (`C17`) |
| `C20` | Scale-resolving RANS (LES / DES on RANS meshes) | Fluids | Smagorinsky LES exists in GPU LBM only |
| `C21` | Multiphase / free-surface flow (VOF / SPH) | Fluids | Tracers only |
| `D13` | Crash / impact simulation (material failure + contact) | Structures | Explicit Taylor/Hertz exist (`D7`) |
| `E5` | Full-wave / antenna electromagnetics | EMAG | Static & eddy current only |
| `F3` | Adjoint / gradient-based shape optimization | Optimization | Derivative-free NSGA-II/RBF exists (`F2`) |

### Near-Term Priorities
1. **Resolve red accuracy decisions:** Close or re-scope **S2** (Ladson RANS drag), **S3** (RANS grid study), and **S4** (GPU-LBM cylinder drag).
2. **Fixed-wing workflow polish:** External AVL numeric parity dataset (`C4`) and end-to-end trainer study → polar → report pipeline.
3. **Drone / mechatronics learning path:** Add CLI subcommand for `blackbird-circuit` (`E4`) plus a guided motor/ESC scenario.
4. **Teammate alpha verification (`G15`):** Independent human run of the Windows zip or Linux tarball from [`docs/ALPHA_QUICKSTART.md`](docs/ALPHA_QUICKSTART.md).

---

## Building & Running

### Windows (MSVC)

Always build through the wrapper script (clears global MinGW `CC`/`CXX` and loads VS MSVC):

```powershell
.\scripts\cargo-msvc.ps1 test --workspace --locked
.\scripts\cargo-msvc.ps1 clippy --workspace --all-targets --locked -- -D warnings
.\scripts\cargo-msvc.ps1 run --release --bin blackbird -- verify
.\scripts\cargo-msvc.ps1 run --release --bin blackbird -- polar --airfoil 0012 --alpha-start 0 --alpha-end 8 --alpha-step 2
.\scripts\cargo-msvc.ps1 run --release --bin blackbird -- run scripts/examples/polar_sweep.rn
.\scripts\package-alpha.ps1 -Exe <path-to-release-blackbird.exe>
```

### Linux

```bash
./scripts/build-linux.sh headless   # workspace minus blackbird-ui, release
./scripts/build-linux.sh ui         # GUI only
./scripts/build-linux.sh all        # everything
./scripts/build-linux.sh verify     # test + clippy + blackbird verify
./scripts/package-alpha.sh          # alpha tarball into dist/
```

### Scenes & Design Studies

One scene JSON selects the solver (`panel_2d`, `vlm`, `propwash`, `unsteady`, `rans`, `cht`, `compressible`, `lbm_poiseuille_cpu`, `gpu_lbm_bench`, `structures`, `rigid`):

```powershell
blackbird run cases/wing_vlm_re1e6/scene.json
blackbird study run cases/design_study_trainer/study.json --out report.json
```

---

## Documentation Map

- [`docs/ALPHA_QUICKSTART.md`](docs/ALPHA_QUICKSTART.md) — 5-minute quickstart and crash-log path
- [`docs/MODULE_MAP.md`](docs/MODULE_MAP.md) — 78 modules, DONE/PARTIAL/MISSING counts, 80% roadmap
- [`docs/VALIDATION_GATES.md`](docs/VALIDATION_GATES.md) — pass criteria, measured numbers, and red gates
- [`docs/KERNEL_MODS.md`](docs/KERNEL_MODS.md) — kernel vs. extension split and measured RAM
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) · [`docs/SCRIPTING.md`](docs/SCRIPTING.md) · [`docs/remote-worker.md`](docs/remote-worker.md) · [`docs/HARDWARE_BASELINE.md`](docs/HARDWARE_BASELINE.md)
- [`AGENTS.md`](AGENTS.md) — build rules, crate boundaries, and non-negotiable engineering contracts

---

## License & Attribution

Copyright (c) 2026 **Kalpajit Bepary — Project Blackbird (Vayu Dynamics)**.

Project Blackbird is open source under the **Apache License, Version 2.0** ([LICENSE](LICENSE), SPDX `Apache-2.0`). Everyone may use, copy, modify, and redistribute it — including commercially and in edited versions — under that license.

- **Attribution stays:** retain copyright notices, file headers, `LICENSE`, and [NOTICE](NOTICE) in copies and modified versions, credit **Kalpajit Bepary — Project Blackbird (Vayu Dynamics)** (`https://github.com/Vayu-Dynamics/Blackbird`), and mark modified files as changed per Apache-2.0 §4.
- **No warranty:** provided "AS IS" under Apache-2.0 §§7–8.
- **Prior releases:** copies distributed under earlier terms (`MIT OR Apache-2.0`, then the short-lived proprietary `LICENSE.txt`) remain governed by the terms accompanying those copies.

## Contributing & Community

Contributions are welcome! Please read [CONTRIBUTING.md](CONTRIBUTING.md) for build/test instructions, header checks (`python3 scripts/apply_license_headers.py --check`), and oracle-boundary rules, and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) for community standards.
