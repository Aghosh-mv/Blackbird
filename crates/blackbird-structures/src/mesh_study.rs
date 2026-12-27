// Copyright (c) 2026 Kalpajit Bepary — Project Blackbird (Vayu Dynamics).
// Licensed under the Apache License, Version 2.0 (LICENSE); retain this notice
// and the NOTICE attribution in modified copies.
// SPDX-License-Identifier: Apache-2.0

/*
    Technical Specification — Multi-Level Mesh Refinement & Convergence Orchestration.

    Numerical contract:
    - Evaluates each refinement level independently through `run_structural_workflow`
      and restores the caller's `EngineeringModel` on both success and failure.
    - Computes Roache Grid Convergence Index (GCI, Fs = 1.25) and Richardson extrapolation
      only for monotonic sequences with finite, plausible apparent order (`0 < p <= 10.0`).
    - Flags effective isotropic ratio `r = (N_fine / N_mid)^(1/3)` assumptions and omits
      GCI whenever non-monotonicity or corner stress singularities invalidate extrapolation.
      When the last three levels carry a measured characteristic size `h` (§10.4), the
      ratio is `r = h_medium / h_fine` instead and `ratio_basis` records which was used;
      a non-decreasing `h` sequence omits Richardson/GCI rather than falling back silently.
*/

//! Automated multi-level mesh refinement and convergence orchestration (Milestone 40% Phase 5).
//!
//! Wraps [`crate::convergence::assess_convergence`] and
//! [`crate::workflow::run_structural_workflow`] to execute a validated
//! sequence of independently meshed structural solves, record exact run
//! provenance, compute Richardson extrapolation / GCI only when monotonic
//! asymptotic assumptions hold, and detect stale results after geometry or
//! boundary-condition changes.

use std::path::{Path, PathBuf};

use blackbird_cad::document::CadDocument;
use blackbird_cad::kernel::GeometryKernel;
use blackbird_core::cancel::CancelToken;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::convergence::{
    assess_convergence, ConvergenceError, ConvergenceReport, ConvergenceSample, ConvergenceStatus,
};
use crate::mesh::{MeshQualityReport, DEFAULT_MAX_MESH_ELEMENTS, DEFAULT_MAX_MESH_NODES};
use crate::mesh_provenance::{MeshProvenance, MESH_PROVENANCE_SCHEMA};
use crate::workflow::{run_structural_workflow, WorkflowError};

pub const MESH_STUDY_SCHEMA: &str = "bb-mesh-study/1";

/// §10.6 cap on refinement levels in one study. Each level is a full
/// Gmsh mesh plus solve; eight levels at the default 1.5 refinement
/// factor already span a 17x size range, and an unbounded level count
/// could keep a study (and its finest mesh) growing without limit.
pub const MAX_MESH_STUDY_LEVELS: usize = 8;

#[derive(Debug, Error)]
pub enum MeshStudyError {
    #[error("invalid mesh study configuration field '{field}': {reason}")]
    InvalidConfig { field: &'static str, reason: String },
    #[error("invalid mesh study level '{label}': {reason}")]
    InvalidLevel { label: String, reason: String },
    #[error(transparent)]
    Convergence(#[from] ConvergenceError),
    #[error(transparent)]
    Workflow(#[from] WorkflowError),
    #[error("mesh study cancelled before level {level}")]
    Cancelled { level: usize },
    #[error("mesh study level {level} exceeded max_elements ({actual} > {limit})")]
    ElementBudgetExceeded {
        level: usize,
        actual: usize,
        limit: usize,
    },
    #[error("mesh study level {level} exceeded max_nodes ({actual} > {limit})")]
    NodeBudgetExceeded {
        level: usize,
        actual: usize,
        limit: usize,
    },
    #[error("I/O error writing mesh study report '{path}': {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// Validated configuration for an automated multi-level mesh study.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MeshStudyConfig {
    /// Coarsest global element size (m).
    pub initial_size_m: f64,
    /// Size divisor per refinement step (e.g. `1.5` or `2.0`). Must be `> 1.0`.
    pub refinement_factor: f64,
    /// Number of refinement levels. Must be `>= 3` for observed order /
    /// GCI and `<= MAX_MESH_STUDY_LEVELS` (§10.6 resource cap).
    pub levels: usize,
    pub min_size_m: f64,
    pub max_size_m: f64,
    /// Volume element family; currently only `"tet4"` is supported.
    pub element_family: String,
    /// Hard safety ceiling on element count per level.
    pub max_elements: usize,
    /// Hard safety ceiling on node count per level (§10.6). Additive:
    /// configs/reports written before Phase F2 load with the default
    /// node budget, and the default value is not serialized, so a
    /// default config stays byte-clean against the old form.
    #[serde(
        default = "default_max_nodes",
        skip_serializing_if = "is_default_max_nodes"
    )]
    pub max_nodes: usize,
    pub displacement_tol_percent: f64,
    pub stress_tol_percent: f64,
}

fn default_max_nodes() -> usize {
    DEFAULT_MAX_MESH_NODES
}

fn is_default_max_nodes(value: &usize) -> bool {
    *value == DEFAULT_MAX_MESH_NODES
}

impl Default for MeshStudyConfig {
    fn default() -> Self {
        Self {
            initial_size_m: 0.006,
            refinement_factor: 1.5,
            levels: 3,
            min_size_m: 0.001,
            max_size_m: 0.02,
            element_family: "tet4".into(),
            max_elements: DEFAULT_MAX_MESH_ELEMENTS,
            max_nodes: DEFAULT_MAX_MESH_NODES,
            displacement_tol_percent: 2.0,
            stress_tol_percent: 5.0,
        }
    }
}

impl MeshStudyConfig {
    pub fn validate(&self) -> Result<(), MeshStudyError> {
        if !self.initial_size_m.is_finite() || self.initial_size_m <= 0.0 {
            return Err(MeshStudyError::InvalidConfig {
                field: "initial_size_m",
                reason: format!("must be finite and positive, got {}", self.initial_size_m),
            });
        }
        if !self.refinement_factor.is_finite() || self.refinement_factor <= 1.0 {
            return Err(MeshStudyError::InvalidConfig {
                field: "refinement_factor",
                reason: format!("must be finite and > 1.0, got {}", self.refinement_factor),
            });
        }
        if self.levels < 3 {
            return Err(MeshStudyError::InvalidConfig {
                field: "levels",
                reason: format!("must be >= 3, got {}", self.levels),
            });
        }
        if self.levels > MAX_MESH_STUDY_LEVELS {
            return Err(MeshStudyError::InvalidConfig {
                field: "levels",
                reason: format!(
                    "must be <= {MAX_MESH_STUDY_LEVELS} (max refinement levels), got {}",
                    self.levels
                ),
            });
        }
        if !self.min_size_m.is_finite() || self.min_size_m <= 0.0 {
            return Err(MeshStudyError::InvalidConfig {
                field: "min_size_m",
                reason: format!("must be finite and positive, got {}", self.min_size_m),
            });
        }
        if !self.max_size_m.is_finite() || self.max_size_m < self.min_size_m {
            return Err(MeshStudyError::InvalidConfig {
                field: "max_size_m",
                reason: format!("must be finite and >= min_size_m ({})", self.min_size_m),
            });
        }
        if self.initial_size_m > self.max_size_m {
            return Err(MeshStudyError::InvalidConfig {
                field: "initial_size_m",
                reason: format!(
                    "{} exceeds max_size_m {}",
                    self.initial_size_m, self.max_size_m
                ),
            });
        }
        if self.element_family != "tet4" {
            return Err(MeshStudyError::InvalidConfig {
                field: "element_family",
                reason: format!(
                    "unsupported family '{}'; only 'tet4' is supported",
                    self.element_family
                ),
            });
        }
        if self.max_elements == 0 {
            return Err(MeshStudyError::InvalidConfig {
                field: "max_elements",
                reason: "must be > 0".into(),
            });
        }
        if self.max_nodes == 0 {
            return Err(MeshStudyError::InvalidConfig {
                field: "max_nodes",
                reason: "must be > 0".into(),
            });
        }
        if !self.displacement_tol_percent.is_finite() || self.displacement_tol_percent <= 0.0 {
            return Err(MeshStudyError::InvalidConfig {
                field: "displacement_tol_percent",
                reason: format!(
                    "must be finite and positive, got {}",
                    self.displacement_tol_percent
                ),
            });
        }
        if !self.stress_tol_percent.is_finite() || self.stress_tol_percent <= 0.0 {
            return Err(MeshStudyError::InvalidConfig {
                field: "stress_tol_percent",
                reason: format!(
                    "must be finite and positive, got {}",
                    self.stress_tol_percent
                ),
            });
        }
        for i in 0..self.levels {
            let h = self.level_mesh_size_m(i);
            if h < self.min_size_m {
                return Err(MeshStudyError::InvalidConfig {
                    field: "min_size_m",
                    reason: format!(
                        "level {i} size {h:.6} m falls below min_size_m {:.6} m",
                        self.min_size_m
                    ),
                });
            }
        }
        Ok(())
    }

    pub fn level_mesh_size_m(&self, level: usize) -> f64 {
        self.initial_size_m / self.refinement_factor.powi(level as i32)
    }
}

/// Measured result for one refinement level.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MeshStudyLevelResult {
    pub label: String,
    pub mesh_size_m: f64,
    pub node_count: usize,
    pub element_count: usize,
    pub max_displacement_m: f64,
    pub max_von_mises_pa: f64,
    pub force_residual_n: f64,
    pub moment_residual_nm: f64,
    pub run_id: Option<String>,
    pub results_hash: Option<String>,
    pub results_path: Option<String>,
    /// Measured characteristic size `h` of this level's actual mesh
    /// (§10.4, from [`MeshQualityReport::characteristic_size_m`]).
    /// Additive: absent in reports written before Phase F, which still
    /// load with `None` here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub characteristic_size_m: Option<f64>,
    /// Full §10.2 quality report of this level's actual mesh.
    /// Additive like `characteristic_size_m`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<MeshQualityReport>,
    /// Geometry-to-mesh association record of this level's actual
    /// solved mesh (PLAN_55 P1/P3), carried from the level's workflow
    /// run — the same record persisted in its `results.json`.
    /// Additive like `characteristic_size_m`: absent in older reports,
    /// which still load with `None`. `None` on a fresh level only when
    /// building the record failed for a mesh that solved (named in
    /// that level's workflow provenance warnings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh_provenance: Option<MeshProvenance>,
}

/// Richardson extrapolation and GCI uncertainty estimate (Roache, factor of
/// safety `Fs = 1.25` for 3+ monotonic grid levels). Only emitted when the
/// sequence satisfies monotonic convergence assumptions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RichardsonEstimate {
    pub refinement_ratio: f64,
    pub observed_order: f64,
    pub extrapolated_value: f64,
    pub gci_fine_percent: f64,
    pub safety_factor: f64,
    /// Which refinement ratio was used: `"characteristic_size"`
    /// (`r = h_medium / h_fine` from measured §10.4 sizes) or
    /// `"element_count"` (`r = (N_fine / N_medium)^(1/3)`). Additive:
    /// estimates written before Phase F were always count-based, so a
    /// missing field loads as `"element_count"`.
    #[serde(default = "default_ratio_basis")]
    pub ratio_basis: String,
}

fn default_ratio_basis() -> String {
    "element_count".to_string()
}

/// Machine-readable report produced by [`run_mesh_study`] or [`evaluate_mesh_study_samples`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MeshStudyReport {
    pub schema_version: String,
    pub config: MeshStudyConfig,
    pub geometry_hash: String,
    pub bc_hash: String,
    pub material: String,
    pub levels: Vec<MeshStudyLevelResult>,
    pub displacement_convergence: ConvergenceReport,
    pub stress_convergence: ConvergenceReport,
    pub richardson_displacement: Option<RichardsonEstimate>,
    pub richardson_stress: Option<RichardsonEstimate>,
    pub overall_status: ConvergenceStatus,
    pub warnings: Vec<String>,
}

impl MeshStudyReport {
    /// Returns `true` when the saved report no longer matches the current
    /// geometry or boundary-condition hash and must be re-run.
    pub fn is_stale_for(&self, current_geometry_hash: &str, current_bc_hash: &str) -> bool {
        self.geometry_hash != current_geometry_hash || self.bc_hash != current_bc_hash
    }

    pub fn save(&self, path: &Path) -> Result<(), MeshStudyError> {
        let mut text = serde_json::to_string_pretty(self).map_err(|e| MeshStudyError::Io {
            path: path.display().to_string(),
            source: std::io::Error::other(e),
        })?;
        text.push('\n');
        std::fs::write(path, text).map_err(|source| MeshStudyError::Io {
            path: path.display().to_string(),
            source,
        })
    }
}

/// Compute Richardson extrapolation + GCI on the last 3 levels of a monotonic,
/// refining sequence, with the count-based ratio
/// `r = (N_fine / N_medium)^(1/3)`. Returns `None` when asymptotic
/// assumptions are not met.
pub fn compute_richardson(values: &[(usize, f64)]) -> Option<RichardsonEstimate> {
    if values.len() < 3 {
        return None;
    }
    let n = values.len();
    let (_, f3) = values[n - 3];
    let (n2, f2) = values[n - 2];
    let (n1, f1) = values[n - 1];
    if n1 <= n2 || n2 == 0 {
        return None;
    }
    let r = (n1 as f64 / n2 as f64).powf(1.0 / 3.0);
    compute_richardson_with_ratio(f3, f2, f1, r, "element_count")
}

/// H-based Richardson extrapolation + GCI (§10.4): `values` are
/// `(characteristic_size_m, value)` pairs ordered coarse to fine, and
/// the refinement ratio is `r = h_medium / h_fine` from the measured
/// sizes of the last 3 levels. Returns `None` when the last 3 sizes are
/// not finite, positive, and strictly decreasing, or when the value
/// sequence fails the same monotonic asymptotic checks as
/// [`compute_richardson`].
pub fn compute_richardson_from_h(values: &[(f64, f64)]) -> Option<RichardsonEstimate> {
    if values.len() < 3 {
        return None;
    }
    let n = values.len();
    let (h3, f3) = values[n - 3];
    let (h2, f2) = values[n - 2];
    let (h1, f1) = values[n - 1];
    if ![h3, h2, h1].iter().all(|h| h.is_finite() && *h > 0.0) || !(h3 > h2 && h2 > h1) {
        return None;
    }
    compute_richardson_with_ratio(f3, f2, f1, h2 / h1, "characteristic_size")
}

/// Shared Richardson/GCI core for a coarse/medium/fine value triple and
/// an already-derived refinement ratio `r > 1`.
fn compute_richardson_with_ratio(
    f3: f64,
    f2: f64,
    f1: f64,
    r: f64,
    ratio_basis: &str,
) -> Option<RichardsonEstimate> {
    if !f1.is_finite() || !f2.is_finite() || !f3.is_finite() || f1 == 0.0 {
        return None;
    }
    let d0 = f2 - f3;
    let d1 = f1 - f2;
    if d0 == 0.0 || d1 == 0.0 || d0.signum() != d1.signum() || d1.abs() >= d0.abs() {
        return None;
    }
    if !r.is_finite() || r <= 1.0 {
        return None;
    }
    let p = (d0.abs() / d1.abs()).ln() / r.ln();
    // Reject non-finite, non-positive, or implausibly high apparent orders
    // (p > 10 usually indicates pre-asymptotic noise or non-uniform meshing).
    if !p.is_finite() || p <= 0.0 || p > 10.0 {
        return None;
    }
    let rp = r.powf(p);
    if !rp.is_finite() || (rp - 1.0).abs() <= 1e-12 {
        return None;
    }
    let extrapolated = f1 + (f1 - f2) / (rp - 1.0);
    let safety_factor = 1.25;
    let ea = ((f1 - f2).abs() / f1.abs()).abs();
    let gci_fine_percent = safety_factor * ea / (rp - 1.0) * 100.0;
    if !extrapolated.is_finite() || !gci_fine_percent.is_finite() {
        return None;
    }
    Some(RichardsonEstimate {
        refinement_ratio: r,
        observed_order: p,
        extrapolated_value: extrapolated,
        gci_fine_percent,
        safety_factor,
        ratio_basis: ratio_basis.to_string(),
    })
}

/// Pure assessment helper (no external tools) so synthetic and pre-computed
/// refinement sequences share the exact same convergence/GCI pipeline.
pub fn evaluate_mesh_study_samples(
    config: &MeshStudyConfig,
    geometry_hash: impl Into<String>,
    bc_hash: impl Into<String>,
    material: impl Into<String>,
    levels: Vec<MeshStudyLevelResult>,
) -> Result<MeshStudyReport, MeshStudyError> {
    config.validate()?;
    // A level carrying mesh provenance must describe that level's own
    // mesh: schema plus node/element counts bind it here (the mesh
    // itself is not embedded in the study report, so the hash can
    // only be re-derived from the level's `results.json`, where load
    // does exactly that). A mismatch is grafted/stale, refused by name.
    for level in &levels {
        if let Some(mesh_provenance) = &level.mesh_provenance {
            if mesh_provenance.schema != MESH_PROVENANCE_SCHEMA {
                return Err(MeshStudyError::InvalidLevel {
                    label: level.label.clone(),
                    reason: format!(
                        "mesh_provenance schema '{}' is not supported ('{MESH_PROVENANCE_SCHEMA}')",
                        mesh_provenance.schema
                    ),
                });
            }
            if mesh_provenance.node_count != level.node_count
                || mesh_provenance.element_count != level.element_count
            {
                return Err(MeshStudyError::InvalidLevel {
                    label: level.label.clone(),
                    reason: format!(
                        "mesh_provenance node_count/element_count {}/{} do not \
                         match the level's {}/{}",
                        mesh_provenance.node_count,
                        mesh_provenance.element_count,
                        level.node_count,
                        level.element_count
                    ),
                });
            }
        }
    }
    let samples: Vec<ConvergenceSample> = levels
        .iter()
        .map(|l| ConvergenceSample {
            label: l.label.clone(),
            element_count: l.element_count,
            node_count: l.node_count,
            max_displacement_m: l.max_displacement_m,
            max_von_mises_pa: l.max_von_mises_pa,
        })
        .collect();
    let disp_report = assess_convergence(&samples, config.displacement_tol_percent)?;
    let stress_report = assess_convergence(&samples, config.stress_tol_percent)?;

    // Ratio basis (§10.4): when the last 3 levels all carry a measured
    // characteristic size, r = h_medium / h_fine and a non-decreasing h
    // sequence omits Richardson/GCI outright (no silent fallback to the
    // count ratio, which would hide that the meshes did not refine as
    // measured). Partial h coverage falls back to the count ratio with
    // a warning; no h at all keeps the historical count-based path.
    let last_three_h: Vec<Option<f64>> = levels
        .iter()
        .rev()
        .take(3)
        .map(|l| l.characteristic_size_m)
        .collect();
    let h_present = last_three_h.iter().filter(|h| h.is_some()).count();
    let h_basis = levels.len() >= 3 && h_present == 3;
    let h_invalid = h_basis && {
        let hs: Vec<f64> = levels
            .iter()
            .rev()
            .take(3)
            .filter_map(|l| l.characteristic_size_m)
            .collect();
        // hs is fine..coarse; require finite, positive, strictly
        // increasing towards coarse (i.e. h strictly decreasing
        // coarse -> fine).
        !hs.iter().all(|h| h.is_finite() && *h > 0.0) || !(hs[0] < hs[1] && hs[1] < hs[2])
    };

    let richardson_for = |pick: fn(&MeshStudyLevelResult) -> f64| {
        if h_basis {
            let pts: Vec<(f64, f64)> = levels
                .iter()
                .map(|l| (l.characteristic_size_m.unwrap_or(f64::NAN), pick(l)))
                .collect();
            compute_richardson_from_h(&pts)
        } else {
            let pts: Vec<(usize, f64)> =
                levels.iter().map(|l| (l.element_count, pick(l))).collect();
            compute_richardson(&pts)
        }
    };
    let richardson_displacement = richardson_for(|l| l.max_displacement_m);
    let richardson_stress = richardson_for(|l| l.max_von_mises_pa);

    let mut warnings = Vec::new();
    if h_invalid {
        warnings.push(
            "characteristic_size_m of the last 3 levels is not finite, positive, and strictly decreasing coarse-to-fine; Richardson/GCI omitted rather than falling back to the element-count ratio."
                .into(),
        );
    } else if h_present > 0 && !h_basis {
        warnings.push(
            "characteristic_size_m is present on only some of the last 3 levels; Richardson/GCI uses the element-count ratio r = (N_fine / N_mid)^(1/3)."
                .into(),
        );
    }
    if richardson_displacement.is_none() {
        if !h_invalid {
            warnings.push(
                "Displacement sequence did not satisfy monotonic asymptotic assumptions; Richardson/GCI omitted."
                    .into(),
            );
        }
    } else if h_basis {
        warnings.push(
            "Richardson/GCI for displacement uses measured ratio r = h_medium / h_fine from characteristic_size_m."
                .into(),
        );
    } else {
        warnings.push(
            "Richardson/GCI for displacement uses effective ratio r = (N_fine / N_mid)^(1/3), assuming approximately uniform 3D refinement."
                .into(),
        );
    }
    if richardson_stress.is_none() {
        if !h_invalid {
            warnings.push(
                "Peak stress sequence did not satisfy monotonic asymptotic assumptions (possible singularity); Richardson/GCI omitted."
                    .into(),
            );
        }
    } else {
        warnings.push(
            "Peak stress Richardson/GCI assumes smooth stress without re-entrant corner singularities; verify locally before accepting."
                .into(),
        );
    }

    // Per-quantity verdicts at each quantity's own tolerance: the
    // displacement report is assessed at the displacement tolerance, so its
    // coupled `status` would also fail on a stress change that is inside
    // the (looser) stress tolerance. Judge displacement by
    // `displacement_status` and stress by `stress_status` instead.
    let overall_status = if disp_report.displacement_status == ConvergenceStatus::Converged
        && stress_report.stress_status == ConvergenceStatus::Converged
    {
        ConvergenceStatus::Converged
    } else {
        ConvergenceStatus::NotConverged
    };

    Ok(MeshStudyReport {
        schema_version: MESH_STUDY_SCHEMA.into(),
        config: config.clone(),
        geometry_hash: geometry_hash.into(),
        bc_hash: bc_hash.into(),
        material: material.into(),
        levels,
        displacement_convergence: disp_report,
        stress_convergence: stress_report,
        richardson_displacement,
        richardson_stress,
        overall_status,
        warnings,
    })
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    let digest = h.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Runs a real multi-level refinement study through [`run_structural_workflow`].
/// Every level generates an independent Gmsh mesh, solves, checks force &
/// moment equilibrium, and saves its own `results.json`. Fails loudly if any
/// level fails or exceeds `config.max_elements`.
pub fn run_mesh_study(
    doc: &mut CadDocument,
    part_id: &str,
    kernel: &dyn GeometryKernel,
    config: &MeshStudyConfig,
    out_dir: &Path,
    materials_dir: Option<&Path>,
    cancel: &CancelToken,
) -> Result<MeshStudyReport, MeshStudyError> {
    config.validate()?;
    let orig_eng = doc.engineering.clone().ok_or(WorkflowError::MissingConfig(
        "engineering model for mesh study",
    ))?;
    let material = orig_eng
        .material
        .clone()
        .ok_or(WorkflowError::MissingConfig("material for mesh study"))?;
    let bc_json = serde_json::to_vec(&orig_eng.structural).unwrap_or_default();
    let bc_hash = sha256_hex(&bc_json);
    let geom_hash = sha256_hex(&serde_json::to_vec(&doc.parts).unwrap_or_default());

    let outcome: Result<Vec<MeshStudyLevelResult>, MeshStudyError> = (|| {
        let mut level_results = Vec::with_capacity(config.levels);
        for idx in 0..config.levels {
            if cancel.is_cancelled() {
                return Err(MeshStudyError::Cancelled { level: idx });
            }
            let h = config.level_mesh_size_m(idx);
            let label = format!("level_{idx}_{:.2}mm", h * 1000.0);
            let mut eng = orig_eng.clone();
            if let Some(m) = eng.mesh.as_mut() {
                m.global_size_m = h;
                m.min_size_m = Some((h * 0.5).max(config.min_size_m));
                m.max_size_m = Some((h * 1.5).min(config.max_size_m));
                // §10.6: the study budget is the operative per-level cap
                // at mesh time, but a stricter cap persisted in the mesh
                // settings still wins; neither is silently loosened.
                m.max_elements = Some(
                    m.max_elements
                        .map_or(config.max_elements, |cap| cap.min(config.max_elements)),
                );
                m.max_nodes = Some(
                    m.max_nodes
                        .map_or(config.max_nodes, |cap| cap.min(config.max_nodes)),
                );
            }
            doc.set_engineering_model(eng)
                .map_err(WorkflowError::Document)?;
            let level_dir: PathBuf = out_dir.join(&label);
            let rep =
                run_structural_workflow(doc, part_id, kernel, &level_dir, materials_dir, cancel)?;
            let elem_count = rep.mesh.mesh.elements.len();
            if elem_count > config.max_elements {
                return Err(MeshStudyError::ElementBudgetExceeded {
                    level: idx,
                    actual: elem_count,
                    limit: config.max_elements,
                });
            }
            let node_count = rep.mesh.mesh.nodes.len();
            if node_count > config.max_nodes {
                return Err(MeshStudyError::NodeBudgetExceeded {
                    level: idx,
                    actual: node_count,
                    limit: config.max_nodes,
                });
            }
            let force_res = (0..3)
                .map(|k| rep.run.results.reaction_sum_n[k] + rep.run.results.applied_load_sum_n[k])
                .fold(0.0_f64, |acc, v| acc + v * v)
                .sqrt();
            let mom_res = (0..3)
                .map(|k| {
                    rep.run.results.reaction_moment_sum_nm[k]
                        + rep.run.results.applied_load_moment_sum_nm[k]
                })
                .fold(0.0_f64, |acc, v| acc + v * v)
                .sqrt();
            // §10.2/§10.4: quality and characteristic size measured on
            // this level's actual mesh, retained in the report.
            let quality = rep.mesh.mesh.quality_report();
            let characteristic_size_m = quality.characteristic_size_m;
            level_results.push(MeshStudyLevelResult {
                label,
                mesh_size_m: h,
                node_count: rep.mesh.mesh.nodes.len(),
                element_count: elem_count,
                max_displacement_m: rep.run.results.max_displacement_m,
                max_von_mises_pa: rep.run.results.max_von_mises_pa,
                force_residual_n: force_res,
                moment_residual_nm: mom_res,
                run_id: Some(rep.run.receipt.run_id.clone()),
                results_hash: Some(rep.run.receipt.results_hash.clone()),
                results_path: Some(rep.results_path.to_string_lossy().replace('\\', "/")),
                characteristic_size_m,
                quality: Some(quality),
                mesh_provenance: rep.mesh_provenance.clone(),
            });
        }
        Ok(level_results)
    })();
    // Always restore the caller's engineering model, whether the study
    // succeeded or failed on a level; a failed level must not leave its
    // refined mesh size or last AnalysisRecord on the document.
    let restore = doc
        .set_engineering_model(orig_eng)
        .map_err(WorkflowError::Document);
    let level_results = {
        let levels = outcome?;
        restore.map_err(MeshStudyError::Workflow)?;
        levels
    };

    let report = evaluate_mesh_study_samples(config, geom_hash, bc_hash, material, level_results)?;
    std::fs::create_dir_all(out_dir).map_err(|source| MeshStudyError::Io {
        path: out_dir.display().to_string(),
        source,
    })?;
    report.save(&out_dir.join("mesh_study.json"))?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lvl(label: &str, h: f64, elems: usize, u: f64, s: f64) -> MeshStudyLevelResult {
        MeshStudyLevelResult {
            label: label.into(),
            mesh_size_m: h,
            node_count: elems / 4 + 1,
            element_count: elems,
            max_displacement_m: u,
            max_von_mises_pa: s,
            force_residual_n: 0.0,
            moment_residual_nm: 0.0,
            run_id: None,
            results_hash: None,
            results_path: None,
            characteristic_size_m: None,
            quality: None,
            mesh_provenance: None,
        }
    }

    #[test]
    fn config_rejects_invalid_values_by_field() {
        let mut cfg = MeshStudyConfig {
            levels: 2,
            ..Default::default()
        };
        assert!(matches!(
            cfg.validate().unwrap_err(),
            MeshStudyError::InvalidConfig {
                field: "levels",
                ..
            }
        ));
        cfg = MeshStudyConfig {
            refinement_factor: 1.0,
            ..Default::default()
        };
        assert!(matches!(
            cfg.validate().unwrap_err(),
            MeshStudyError::InvalidConfig {
                field: "refinement_factor",
                ..
            }
        ));
        cfg = MeshStudyConfig::default();
        cfg.element_family = "tet10".into();
        assert!(matches!(
            cfg.validate().unwrap_err(),
            MeshStudyError::InvalidConfig {
                field: "element_family",
                ..
            }
        ));
        // §10.6: refinement levels are capped above as well as below.
        cfg = MeshStudyConfig {
            levels: MAX_MESH_STUDY_LEVELS + 1,
            min_size_m: 0.000_01,
            ..Default::default()
        };
        assert!(matches!(
            cfg.validate().unwrap_err(),
            MeshStudyError::InvalidConfig {
                field: "levels",
                ..
            }
        ));
        cfg.levels = MAX_MESH_STUDY_LEVELS;
        cfg.validate().unwrap();
        // §10.6: the node budget must be positive.
        cfg = MeshStudyConfig {
            max_nodes: 0,
            ..Default::default()
        };
        assert!(matches!(
            cfg.validate().unwrap_err(),
            MeshStudyError::InvalidConfig {
                field: "max_nodes",
                ..
            }
        ));
    }

    #[test]
    fn mesh_study_config_old_json_loads_with_default_node_budget() {
        // Pre-Phase-F2 config form: no max_nodes key.
        let old = r#"{"initial_size_m":0.006,"refinement_factor":1.5,"levels":3,
            "min_size_m":0.001,"max_size_m":0.02,"element_family":"tet4",
            "max_elements":250000,"displacement_tol_percent":2.0,
            "stress_tol_percent":5.0}"#;
        let parsed: MeshStudyConfig = serde_json::from_str(old).unwrap();
        assert_eq!(parsed.max_nodes, DEFAULT_MAX_MESH_NODES);
        assert_eq!(parsed, MeshStudyConfig::default());
        parsed.validate().unwrap();
        // The default node budget is not serialized, so a default config
        // stays byte-clean against the old form; a custom budget is.
        let json = serde_json::to_string(&parsed).unwrap();
        assert!(!json.contains("max_nodes"), "{json}");
        let custom = MeshStudyConfig {
            max_nodes: 40_000,
            ..Default::default()
        };
        let json = serde_json::to_string(&custom).unwrap();
        assert!(json.contains("\"max_nodes\":40000"), "{json}");
        let back: MeshStudyConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, custom);
    }

    #[test]
    fn second_order_sequence_computes_richardson_and_gci() {
        let cfg = MeshStudyConfig {
            initial_size_m: 0.008,
            refinement_factor: 2.0,
            levels: 3,
            min_size_m: 0.001,
            max_size_m: 0.02,
            ..Default::default()
        };
        let levels = vec![
            lvl("coarse", 0.008, 1_000, 99.0, 198.0),
            lvl("medium", 0.004, 8_000, 99.75, 199.5),
            lvl("fine", 0.002, 64_000, 99.9375, 199.875),
        ];
        let rep = evaluate_mesh_study_samples(&cfg, "g1", "b1", "Al 7075-T6", levels).unwrap();
        assert_eq!(rep.overall_status, ConvergenceStatus::Converged);
        let rd = rep.richardson_displacement.as_ref().unwrap();
        assert!((rd.observed_order - 2.0).abs() < 1e-6);
        assert!((rd.extrapolated_value - 100.0).abs() < 1e-6);
        assert!(rd.gci_fine_percent > 0.0 && rd.gci_fine_percent < 0.2);
        assert!(!rep.is_stale_for("g1", "b1"));
        assert!(rep.is_stale_for("g2", "b1"));
        assert!(rep.is_stale_for("g1", "b2"));
    }

    #[test]
    fn oscillating_and_divergent_sequences_omit_gci_and_warn() {
        let cfg = MeshStudyConfig {
            displacement_tol_percent: 50.0,
            stress_tol_percent: 50.0,
            ..Default::default()
        };
        let levels = vec![
            lvl("coarse", 0.006, 1_000, 90.0, 100.0),
            lvl("medium", 0.004, 3_000, 99.0, 110.0),
            lvl("fine", 0.0026, 9_000, 98.5, 130.0),
        ];
        let rep = evaluate_mesh_study_samples(&cfg, "g1", "b1", "Al 7075-T6", levels).unwrap();
        assert_eq!(rep.overall_status, ConvergenceStatus::NotConverged);
        assert!(rep.richardson_displacement.is_none());
        assert!(rep.richardson_stress.is_none());
        assert!(!rep.warnings.is_empty());
    }

    #[test]
    fn overall_status_uses_per_quantity_statuses_at_separate_tolerances() {
        // Default tolerances: displacement 2%, stress 5%. Finest-pair
        // changes: displacement 1.69% (inside 2%), stress 4.0% (inside 5%
        // but over the 2% displacement tolerance), both sequences with
        // shrinking increments. The displacement report's coupled `status`
        // fails on the stress change; the overall verdict must not.
        let cfg = MeshStudyConfig::default();
        let levels = vec![
            lvl("coarse", 0.006, 1_000, 94.0, 88.0),
            lvl("medium", 0.004, 3_000, 98.31, 96.0),
            lvl("fine", 0.0026, 9_000, 100.0, 100.0),
        ];
        let rep = evaluate_mesh_study_samples(&cfg, "g1", "b1", "Al 7075-T6", levels).unwrap();
        assert_eq!(
            rep.displacement_convergence.displacement_status,
            ConvergenceStatus::Converged
        );
        assert_eq!(
            rep.displacement_convergence.status,
            ConvergenceStatus::NotConverged,
            "coupled status at the 2% criterion still fails on the 4% stress change"
        );
        assert_eq!(
            rep.stress_convergence.stress_status,
            ConvergenceStatus::Converged
        );
        assert_eq!(rep.overall_status, ConvergenceStatus::Converged);

        // Stress change 8.0% is over its own 5% tolerance: overall fails
        // even though displacement is converged at 2%.
        let levels = vec![
            lvl("coarse", 0.006, 1_000, 94.0, 76.0),
            lvl("medium", 0.004, 3_000, 98.31, 92.0),
            lvl("fine", 0.0026, 9_000, 100.0, 100.0),
        ];
        let rep = evaluate_mesh_study_samples(&cfg, "g1", "b1", "Al 7075-T6", levels).unwrap();
        assert_eq!(
            rep.displacement_convergence.displacement_status,
            ConvergenceStatus::Converged
        );
        assert_eq!(
            rep.stress_convergence.stress_status,
            ConvergenceStatus::NotConverged
        );
        assert_eq!(rep.overall_status, ConvergenceStatus::NotConverged);
    }

    #[test]
    fn failed_level_restores_original_engineering_model_with_mock_kernel() {
        use blackbird_cad::document_kernel::{
            EngineeringModel, MeshSettings, StructuralSetup, ENGINEERING_SCHEMA_VERSION,
        };
        use blackbird_cad::kernel::MockKernel;

        let mut doc = CadDocument::new("restore-on-failure");
        let part_id = doc.add_part("Part");
        let _ = doc.add_feature(
            &part_id,
            "Box",
            blackbird_cad::document::CadOperation::Box {
                width_m: 0.05,
                height_m: 0.02,
                depth_m: 0.02,
            },
            vec![],
        );
        let original_eng = EngineeringModel {
            schema_version: ENGINEERING_SCHEMA_VERSION.into(),
            material: Some("Al 7075-T6".into()),
            mesh: Some(MeshSettings {
                global_size_m: 0.012,
                min_size_m: Some(0.004),
                max_size_m: Some(0.02),
                element_family: "tet4".into(),
                growth_rate: None,
                curvature_refinement: false,
                local_refinements: Vec::new(),
                max_elements: None,
                max_nodes: None,
            }),
            structural: Some(StructuralSetup {
                fixed_face_names: vec!["FixedSupport_01".into()],
                force_face_name: Some("LoadFace_01".into()),
                force_direction: [0.0, -1.0, 0.0],
                force_magnitude_n: 100.0,
                face_loads: Vec::new(),
            }),
            last_analysis: None,
        };
        doc.set_engineering_model(original_eng.clone()).unwrap();

        let cfg = MeshStudyConfig {
            initial_size_m: 0.006,
            refinement_factor: 1.5,
            levels: 3,
            min_size_m: 0.001,
            max_size_m: 0.02,
            ..Default::default()
        };
        let kernel = MockKernel::unsupported("make_box");
        let out_dir = std::env::temp_dir().join("bb_mesh_study_restore_test");
        let err = run_mesh_study(
            &mut doc,
            &part_id,
            &kernel,
            &cfg,
            &out_dir,
            None,
            &CancelToken::new(),
        )
        .unwrap_err();
        assert!(matches!(err, MeshStudyError::Workflow(_)), "got {err:?}");
        assert_eq!(
            doc.engineering.as_ref().unwrap(),
            &original_eng,
            "failed mesh study must restore original EngineeringModel untouched"
        );
    }

    #[test]
    fn insufficient_samples_is_refused_by_named_convergence_error() {
        let cfg = MeshStudyConfig::default();
        let err = evaluate_mesh_study_samples(
            &cfg,
            "g1",
            "b1",
            "Al 7075-T6",
            vec![lvl("coarse", 0.006, 1_000, 99.0, 198.0)],
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                MeshStudyError::Convergence(ConvergenceError::TooFewLevels(1))
            ),
            "{err}"
        );
        // Two levels can be assessed, but observed order and GCI are omitted
        // because three levels are required for asymptotic assumptions.
        let two = evaluate_mesh_study_samples(
            &cfg,
            "g1",
            "b1",
            "Al 7075-T6",
            vec![
                lvl("coarse", 0.006, 1_000, 99.0, 198.0),
                lvl("medium", 0.004, 3_000, 99.5, 199.0),
            ],
        )
        .unwrap();
        assert!(two.richardson_displacement.is_none());
        assert!(two.richardson_stress.is_none());
        assert!(two
            .displacement_convergence
            .observed_order_displacement
            .is_none());
        assert!(two
            .warnings
            .iter()
            .any(|w| w.contains("Richardson/GCI omitted")));
    }

    #[test]
    fn report_is_reproducible_and_round_trips_through_disk() {
        let cfg = MeshStudyConfig {
            initial_size_m: 0.008,
            refinement_factor: 2.0,
            levels: 3,
            min_size_m: 0.001,
            max_size_m: 0.02,
            ..Default::default()
        };
        let make = || {
            evaluate_mesh_study_samples(
                &cfg,
                "g1",
                "b1",
                "Al 7075-T6",
                vec![
                    lvl("level_0", 0.008, 1_000, 99.0, 198.0),
                    lvl("level_1", 0.004, 8_000, 99.75, 199.5),
                    lvl("level_2", 0.002, 64_000, 99.9375, 199.875),
                ],
            )
            .unwrap()
        };
        let a = make();
        let b = make();
        assert_eq!(a, b, "same inputs must produce the identical report");
        assert_eq!(
            serde_json::to_string(&a).unwrap(),
            serde_json::to_string(&b).unwrap()
        );

        let dir =
            std::env::temp_dir().join(format!("bb_mesh_study_roundtrip_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mesh_study.json");
        a.save(&path).unwrap();
        let text1 = std::fs::read_to_string(&path).unwrap();
        assert!(text1.ends_with('\n'), "report file must end with a newline");
        let back: MeshStudyReport = serde_json::from_str(&text1).unwrap();
        assert_eq!(back, a);
        back.save(&path).unwrap();
        let text2 = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            text1, text2,
            "saving a loaded report must be byte-identical"
        );
        let _ = std::fs::remove_dir_all(&dir);

        // Saving into a missing directory is a named I/O error carrying the path.
        let missing = std::env::temp_dir()
            .join(format!("bb_mesh_study_missing_{}", std::process::id()))
            .join("nested")
            .join("mesh_study.json");
        let err = a.save(&missing).unwrap_err();
        assert!(matches!(err, MeshStudyError::Io { .. }), "{err:?}");
        assert!(format!("{err}").contains("mesh_study.json"), "{err}");
    }

    fn lvl_h(
        label: &str,
        elems: usize,
        u: f64,
        s: f64,
        characteristic_size_m: Option<f64>,
    ) -> MeshStudyLevelResult {
        MeshStudyLevelResult {
            characteristic_size_m,
            ..lvl(label, 0.004, elems, u, s)
        }
    }

    #[test]
    fn old_level_and_richardson_json_without_phase_f_fields_still_load() {
        // Exactly the pre-Phase-F field set: no characteristic_size_m,
        // no quality, no ratio_basis.
        let level: MeshStudyLevelResult = serde_json::from_str(
            r#"{"label":"coarse","mesh_size_m":0.008,"node_count":251,
                "element_count":1000,"max_displacement_m":99.0,
                "max_von_mises_pa":198.0,"force_residual_n":0.0,
                "moment_residual_nm":0.0,"run_id":null,
                "results_hash":null,"results_path":null}"#,
        )
        .unwrap();
        assert!(level.characteristic_size_m.is_none());
        assert!(level.quality.is_none());
        assert!(level.mesh_provenance.is_none());
        // Re-serializing an old level does not invent the new fields.
        let text = serde_json::to_string(&level).unwrap();
        assert!(!text.contains("characteristic_size_m"), "{text}");
        assert!(!text.contains("quality"), "{text}");
        assert!(!text.contains("mesh_provenance"), "{text}");

        let estimate: RichardsonEstimate = serde_json::from_str(
            r#"{"refinement_ratio":2.0,"observed_order":2.0,
                "extrapolated_value":100.0,"gci_fine_percent":0.1,
                "safety_factor":1.25}"#,
        )
        .unwrap();
        assert_eq!(
            estimate.ratio_basis, "element_count",
            "pre-Phase-F estimates were always count-based"
        );
    }

    #[test]
    fn level_mesh_provenance_round_trips_and_counts_are_bound() {
        let cfg = MeshStudyConfig {
            initial_size_m: 0.008,
            refinement_factor: 2.0,
            levels: 3,
            min_size_m: 0.001,
            max_size_m: 0.02,
            ..Default::default()
        };
        let provenance_for = |level: &MeshStudyLevelResult| {
            let mut record: crate::mesh_provenance::MeshProvenance =
                serde_json::from_value(serde_json::json!({
                    "mesh_hash": "a".repeat(64),
                    "node_count": level.node_count,
                    "element_count": level.element_count,
                }))
                .unwrap();
            record.source_part_id = Some("part-0001".to_string());
            record
        };
        let mut levels = vec![
            lvl("level_0", 0.008, 1_000, 99.0, 198.0),
            lvl("level_1", 0.004, 8_000, 99.75, 199.5),
            lvl("level_2", 0.002, 64_000, 99.9375, 199.875),
        ];
        for level in &mut levels {
            level.mesh_provenance = Some(provenance_for(level));
        }
        let report =
            evaluate_mesh_study_samples(&cfg, "g1", "b1", "Al 7075-T6", levels.clone()).unwrap();
        assert_eq!(report.levels, levels);
        let back: MeshStudyReport =
            serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
        assert_eq!(back, report);
        assert_eq!(
            back.levels[2]
                .mesh_provenance
                .as_ref()
                .unwrap()
                .element_count,
            64_000
        );

        // A level whose mesh provenance counts disagree with the level
        // itself is grafted/stale and refuses by field name.
        let mut tampered = levels;
        tampered[1].mesh_provenance.as_mut().unwrap().node_count = 999;
        let err = evaluate_mesh_study_samples(&cfg, "g1", "b1", "Al 7075-T6", tampered)
            .expect_err("mismatched mesh_provenance counts must refuse");
        assert!(err.to_string().contains("mesh_provenance"), "{err}");
        assert!(err.to_string().contains("node_count"), "{err}");
    }

    #[test]
    fn h_based_richardson_uses_measured_ratio_not_element_count() {
        // Values are exactly second-order in h (99, 99.75, 99.9375 at
        // h = 8, 4, 2 mm extrapolate to 100 with p = 2 when r = 2).
        // Element counts only double per level, so the count ratio
        // 2^(1/3) would give p = 6 instead; asserting p = 2 and
        // r = 2 proves the measured h ratio was used.
        let cfg = MeshStudyConfig {
            initial_size_m: 0.008,
            refinement_factor: 2.0,
            levels: 3,
            min_size_m: 0.001,
            max_size_m: 0.02,
            ..Default::default()
        };
        let levels = vec![
            lvl_h("coarse", 1_000, 99.0, 198.0, Some(0.008)),
            lvl_h("medium", 2_000, 99.75, 199.5, Some(0.004)),
            lvl_h("fine", 4_000, 99.9375, 199.875, Some(0.002)),
        ];
        let rep = evaluate_mesh_study_samples(&cfg, "g1", "b1", "Al 7075-T6", levels).unwrap();
        let rd = rep.richardson_displacement.as_ref().unwrap();
        assert_eq!(rd.ratio_basis, "characteristic_size");
        assert!((rd.refinement_ratio - 2.0).abs() < 1e-12);
        assert!((rd.observed_order - 2.0).abs() < 1e-6);
        assert!((rd.extrapolated_value - 100.0).abs() < 1e-6);
        assert_eq!(
            rep.richardson_stress.as_ref().unwrap().ratio_basis,
            "characteristic_size"
        );
        assert!(
            rep.warnings.iter().any(|w| w.contains("h_medium / h_fine")),
            "{:?}",
            rep.warnings
        );

        // Direct h-based entry point agrees, and refuses equal sizes.
        let direct =
            compute_richardson_from_h(&[(0.008, 99.0), (0.004, 99.75), (0.002, 99.9375)]).unwrap();
        assert_eq!(direct.ratio_basis, "characteristic_size");
        assert!((direct.observed_order - 2.0).abs() < 1e-6);
        assert!(
            compute_richardson_from_h(&[(0.004, 99.0), (0.004, 99.75), (0.002, 99.9375)]).is_none()
        );
    }

    #[test]
    fn non_decreasing_h_refuses_richardson_with_named_reason() {
        // Same values/counts as the h-based test, but measured h grows
        // coarse-to-fine: the meshes did not refine as measured, so
        // Richardson/GCI must be omitted (not silently count-based,
        // which would have produced an estimate from these counts).
        let cfg = MeshStudyConfig {
            initial_size_m: 0.008,
            refinement_factor: 2.0,
            levels: 3,
            min_size_m: 0.001,
            max_size_m: 0.02,
            ..Default::default()
        };
        let levels = vec![
            lvl_h("coarse", 1_000, 99.0, 198.0, Some(0.002)),
            lvl_h("medium", 8_000, 99.75, 199.5, Some(0.004)),
            lvl_h("fine", 64_000, 99.9375, 199.875, Some(0.008)),
        ];
        let rep = evaluate_mesh_study_samples(&cfg, "g1", "b1", "Al 7075-T6", levels).unwrap();
        assert!(rep.richardson_displacement.is_none());
        assert!(rep.richardson_stress.is_none());
        assert!(
            rep.warnings.iter().any(|w| {
                w.contains("characteristic_size_m") && w.contains("strictly decreasing")
            }),
            "{:?}",
            rep.warnings
        );
    }

    #[test]
    fn count_based_richardson_numbers_unchanged_without_h() {
        // The recorded second-order sequence: r = (64000/8000)^(1/3) = 2,
        // p = 2, extrapolated 100 — identical to the pre-Phase-F path,
        // now labelled with its basis.
        let estimate =
            compute_richardson(&[(1_000, 99.0), (8_000, 99.75), (64_000, 99.9375)]).unwrap();
        assert_eq!(estimate.ratio_basis, "element_count");
        assert!((estimate.refinement_ratio - 2.0).abs() < 1e-12);
        assert!((estimate.observed_order - 2.0).abs() < 1e-6);
        assert!((estimate.extrapolated_value - 100.0).abs() < 1e-6);
    }
}
