// Copyright (c) 2026 Kalpajit Bepary — Project Blackbird (Vayu Dynamics).
// Licensed under the Apache License, Version 2.0 (LICENSE); retain this notice
// and the NOTICE attribution in modified copies.
// SPDX-License-Identifier: Apache-2.0

//! Pure row models for CAD topology blockers and result
//! equilibrium/provenance/mesh-provenance/mesh-quality/stress-singularity
//! display (PLAN_55 rank 3, PLAN_12H §10.1, §10.2, §10.5).
//!
//! Rendering lives in `cad_panel`; everything here is headless-testable
//! string building. Nothing is invented: a missing equilibrium report or
//! provenance block renders as UNKNOWN/UNVERIFIED, never as passing, a
//! missing mesh-provenance record or CAD-face association renders as
//! UNAVAILABLE, a missing mesh-quality report or metric renders as
//! unavailable, and a missing or refused stress-singularity summary
//! never guesses a peak.

use blackbird_structures::mesh_provenance::CadFaceAssociation;
use blackbird_structures::workflow::{AnalysisProvenance, EquilibriumReport};
use blackbird_structures::{
    AveragingPolicy, LabelledStressPeak, MeshQualityReport, StressSingularitySummary,
    MESH_PROVENANCE_SCHEMA,
};

use crate::cad_workspace::{PersistentSelection, SelectionResolveStatus};

/// Severity of one display row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowTone {
    Ok,
    Warning,
    Error,
    Neutral,
}

/// One label/value display row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayRow {
    pub label: String,
    pub value: String,
    pub tone: RowTone,
}

fn row(label: impl Into<String>, value: impl Into<String>, tone: RowTone) -> DisplayRow {
    DisplayRow {
        label: label.into(),
        value: value.into(),
        tone,
    }
}

/// Why one named selection blocks analysis, or `None` when it resolves.
/// Shown beside the selection in the topology tab, not only in Setup.
pub fn selection_blocker(sel: &PersistentSelection) -> Option<String> {
    match sel.status {
        SelectionResolveStatus::Resolved if sel.kernel_id.is_some() => None,
        SelectionResolveStatus::Resolved => Some(format!(
            "'{}' is marked Resolved but carries no kernel id; re-pick the face after exact recompute.",
            sel.name
        )),
        SelectionResolveStatus::Ambiguous => Some(format!(
            "'{}' is Ambiguous after recompute; it blocks analysis until re-picked — no face is guessed.",
            sel.name
        )),
        SelectionResolveStatus::Lost => Some(format!(
            "'{}' is Lost after recompute; it blocks analysis until re-picked on the current body.",
            sel.name
        )),
    }
}

/// Topology-tab blocker rows: per-selection blockers first (beside the
/// topology they belong to), then every preflight issue verbatim. An empty
/// result means no known blocker; callers must not render that as a
/// guarantee the solve will succeed.
pub fn topology_blocker_rows(
    selections: &[PersistentSelection],
    preflight_issues: &[String],
) -> Vec<DisplayRow> {
    let mut rows: Vec<DisplayRow> = selections
        .iter()
        .filter_map(|sel| {
            selection_blocker(sel)
                .map(|why| row(format!("Blocker · {}", sel.name), why, RowTone::Error))
        })
        .collect();
    for issue in preflight_issues {
        // Per-selection blockers already name their selection; avoid
        // duplicating a preflight line that repeats one verbatim.
        if !rows.iter().any(|r| r.value == *issue) {
            rows.push(row("Preflight", issue.clone(), RowTone::Warning));
        }
    }
    rows
}

fn short_hash(hash: &str) -> String {
    if hash.chars().count() > 16 {
        format!("{}…", hash.chars().take(16).collect::<String>())
    } else {
        hash.to_string()
    }
}

/// Equilibrium rows with an explicit verdict against the scale-aware
/// tolerance the workflow gated on. `None` (legacy results file) is
/// UNKNOWN, never passing; non-finite normalised residuals FAIL.
pub fn equilibrium_rows(report: Option<&EquilibriumReport>) -> Vec<DisplayRow> {
    let Some(eq) = report else {
        return vec![row(
            "Equilibrium",
            "UNKNOWN — results file carries no equilibrium report (legacy); not assumed passing.",
            RowTone::Warning,
        )];
    };
    let verdict = |passed: bool, normalised: f64| {
        if passed && normalised.is_finite() {
            ("PASS", RowTone::Ok)
        } else {
            ("FAIL", RowTone::Error)
        }
    };
    let (force_word, force_tone) = verdict(eq.force_passed, eq.normalised_force_residual);
    let (moment_word, moment_tone) = verdict(eq.moment_passed, eq.normalised_moment_residual);
    let overall_passed = eq.passed
        && eq.normalised_force_residual.is_finite()
        && eq.normalised_moment_residual.is_finite();
    vec![
        row(
            "Equilibrium",
            if overall_passed {
                "PASS — reactions cancel applied loads within tolerance.".to_string()
            } else {
                "FAIL — reactions do not cancel applied loads within tolerance.".to_string()
            },
            if overall_passed {
                RowTone::Ok
            } else {
                RowTone::Error
            },
        ),
        row(
            "Force residual",
            format!(
                "{force_word} · normalised {:.3e} (tol {:.1e}), |ΣF| tol {:.3e} N",
                eq.normalised_force_residual,
                blackbird_structures::workflow::EQUILIBRIUM_REL_TOL,
                eq.force_tolerance_n
            ),
            force_tone,
        ),
        row(
            "Moment residual",
            format!(
                "{moment_word} · normalised {:.3e} (tol {:.1e}), |ΣM| tol {:.3e} N·m",
                eq.normalised_moment_residual,
                blackbird_structures::workflow::EQUILIBRIUM_REL_TOL,
                eq.moment_tolerance_nm
            ),
            moment_tone,
        ),
    ]
}

/// Provenance rows: what produced the result. `None` is UNVERIFIED.
pub fn provenance_rows(provenance: Option<&AnalysisProvenance>) -> Vec<DisplayRow> {
    let Some(p) = provenance else {
        return vec![row(
            "Provenance",
            "UNVERIFIED — results file carries no provenance; freshness cannot be checked.",
            RowTone::Warning,
        )];
    };
    let mut rows = vec![
        row(
            "Document hash",
            short_hash(&p.document_hash),
            RowTone::Neutral,
        ),
        row(
            "Body hash",
            p.body_hash
                .as_deref()
                .map(short_hash)
                .unwrap_or_else(|| "none reported by kernel".into()),
            RowTone::Neutral,
        ),
        row(
            "Setup hash",
            p.engineering_setup_hash
                .as_deref()
                .map(short_hash)
                .unwrap_or_else(|| "unavailable (serialisation failed at run time)".into()),
            RowTone::Neutral,
        ),
        row(
            "Results hash",
            short_hash(&p.results_hash),
            RowTone::Neutral,
        ),
        row(
            "Solver scene hash",
            short_hash(&p.solver_scene_hash),
            RowTone::Neutral,
        ),
        row("Part", p.part_id.clone(), RowTone::Neutral),
        row("Material", p.material.name.clone(), RowTone::Neutral),
        row(
            "Mesh",
            format!(
                "{} nodes, {} elements ({}, global size {:.4} m)",
                p.mesh_node_count,
                p.mesh_element_count,
                p.mesh_element_family,
                p.mesh_global_size_m
            ),
            RowTone::Neutral,
        ),
        row(
            "Fixed faces",
            if p.fixed_face_names.is_empty() {
                "none recorded".to_string()
            } else {
                format!(
                    "{} ({} nodes)",
                    p.fixed_face_names.join(", "),
                    p.fixed_node_count
                )
            },
            RowTone::Neutral,
        ),
        row(
            "Load faces",
            if p.load_face_names.is_empty() {
                format!("none recorded ({} point loads)", p.point_load_count)
            } else {
                format!(
                    "{} ({} point loads)",
                    p.load_face_names.join(", "),
                    p.point_load_count
                )
            },
            RowTone::Neutral,
        ),
        row(
            "Solver",
            format!("{} {}", p.solver, p.solver_version),
            RowTone::Neutral,
        ),
        row("Units", p.units.clone(), RowTone::Neutral),
        row(
            "Convergence",
            format!(
                "{:?} — a single run claims no refinement convergence",
                p.convergence_state
            ),
            RowTone::Neutral,
        ),
    ];
    for warning in &p.warnings {
        rows.push(row("Run warning", warning.clone(), RowTone::Warning));
    }
    rows
}

/// Hash shortened for display, saying so when it is shortened; the
/// full hash stays in the record itself.
fn display_hash(hash: &str) -> String {
    if hash.chars().count() > 16 {
        format!("{} (truncated for display)", short_hash(hash))
    } else {
        hash.to_string()
    }
}

/// Caller-supplied identity field, or explicit UNAVAILABLE when the
/// record carries none; identity is never invented for display.
fn identity_text(value: Option<&str>) -> String {
    value
        .map(str::to_string)
        .unwrap_or_else(|| "UNAVAILABLE — not recorded; not invented".to_string())
}

/// Mesh-provenance rows (PLAN_12H §10.1) from the
/// [`MeshProvenance`](blackbird_structures::mesh_provenance::MeshProvenance)
/// record embedded in loaded workflow results or in a mesh-study level.
/// `None` (nothing loaded, or a legacy report written before mesh
/// provenance was recorded) is a single UNAVAILABLE row, never assumed.
/// Identity fields the record does not carry render UNAVAILABLE, a
/// physical group or boundary element whose CAD-face association is
/// `Unavailable` says so explicitly and is never relabelled with a
/// guessed face, and boundary elements are summarised by count, not
/// listed one by one.
pub fn mesh_provenance_rows(
    provenance: Option<&blackbird_structures::mesh_provenance::MeshProvenance>,
) -> Vec<DisplayRow> {
    let Some(p) = provenance else {
        return vec![row(
            "Mesh provenance",
            "UNAVAILABLE — no mesh-provenance record for this mesh (nothing \
             loaded, or a legacy report written before mesh provenance was \
             recorded); geometry-to-mesh association not assumed.",
            RowTone::Warning,
        )];
    };
    let kinds = if p.element_counts_by_kind.is_empty() {
        "no elements by kind reported".to_string()
    } else {
        p.element_counts_by_kind
            .iter()
            .map(|(kind, count)| format!("{kind}: {count}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let named_sets = |sets: &[blackbird_structures::mesh_provenance::NamedSetProvenance]| {
        if sets.is_empty() {
            "none recorded".to_string()
        } else {
            sets.iter()
                .map(|set| format!("{}: {}", set.name, set.count))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    let mut rows = vec![
        row(
            "Schema",
            if p.schema == MESH_PROVENANCE_SCHEMA {
                p.schema.clone()
            } else {
                format!(
                    "{} (unsupported schema; this build reads {MESH_PROVENANCE_SCHEMA})",
                    p.schema
                )
            },
            if p.schema == MESH_PROVENANCE_SCHEMA {
                RowTone::Neutral
            } else {
                RowTone::Warning
            },
        ),
        row(
            "Source part",
            identity_text(p.source_part_id.as_deref()),
            RowTone::Neutral,
        ),
        row(
            "Geometry revision",
            identity_text(p.geometry_revision.as_deref()),
            RowTone::Neutral,
        ),
        row(
            "Geometry hash",
            p.geometry_hash
                .as_deref()
                .map(display_hash)
                .unwrap_or_else(|| "UNAVAILABLE — not recorded; not invented".to_string()),
            RowTone::Neutral,
        ),
        row(
            "Mesh revision",
            identity_text(p.mesh_revision.as_deref()),
            RowTone::Neutral,
        ),
        row("Mesh hash", display_hash(&p.mesh_hash), RowTone::Neutral),
        row(
            "Mesh",
            format!("{} nodes, {} elements", p.node_count, p.element_count),
            RowTone::Neutral,
        ),
        row("Elements by kind", kinds, RowTone::Neutral),
        row(
            "Physical groups",
            if p.physical_groups.is_empty() {
                "none recorded — no element traces to a physical group or CAD face".to_string()
            } else {
                format!("{} recorded", p.physical_groups.len())
            },
            if p.physical_groups.is_empty() && p.element_count > 0 {
                RowTone::Warning
            } else {
                RowTone::Neutral
            },
        ),
    ];
    for group in &p.physical_groups {
        let (cad_face, tone) = match group.cad_face {
            CadFaceAssociation::Known { kernel_face_id } => (
                format!("CAD face Known, kernel face id {kernel_face_id}"),
                RowTone::Neutral,
            ),
            CadFaceAssociation::Unavailable => (
                "CAD-face association UNAVAILABLE — not recorded, never \
                 relabelled or guessed"
                    .to_string(),
                RowTone::Warning,
            ),
        };
        rows.push(row(
            format!("Physical group · {}", group.name),
            format!(
                "{} elements, {} boundary elements, {cad_face}",
                group.element_count, group.boundary_element_count
            ),
            tone,
        ));
    }
    rows.push(row(
        "Untagged elements",
        format!(
            "{} of {} elements carry no physical tag; they trace to no \
             group and no CAD face",
            p.untagged_element_count, p.element_count
        ),
        if p.untagged_element_count > 0 {
            RowTone::Warning
        } else {
            RowTone::Ok
        },
    ));
    rows.push(row("Node sets", named_sets(&p.node_sets), RowTone::Neutral));
    rows.push(row(
        "Element sets",
        named_sets(&p.element_sets),
        RowTone::Neutral,
    ));
    let boundary_known = p
        .boundary_elements
        .iter()
        .filter(|b| matches!(b.cad_face, CadFaceAssociation::Known { .. }))
        .count();
    let boundary_unavailable = p.boundary_elements.len() - boundary_known;
    rows.push(row(
        "Boundary elements",
        if p.boundary_elements.is_empty() {
            "0 boundary elements recorded; none trace to a CAD face".to_string()
        } else {
            format!(
                "{} boundary elements: {boundary_known} trace to a Known CAD \
                 face, {boundary_unavailable} with CAD-face association \
                 UNAVAILABLE (not relabelled or guessed); individual \
                 boundary elements not listed",
                p.boundary_elements.len()
            )
        },
        if boundary_unavailable > 0 {
            RowTone::Warning
        } else {
            RowTone::Neutral
        },
    ));
    rows
}

/// Mesh-quality rows (PLAN_12H §10.2) from a structures
/// [`MeshQualityReport`] — embedded in a mesh-study level, or computed
/// once from the solved mesh embedded in loaded workflow results.
/// `None` (no report: nothing loaded, or a legacy mesh-study report
/// written before quality was recorded) is UNAVAILABLE, never assumed
/// good. Optional metrics that are `None` in the report are marked
/// unavailable with the reason the report's definitions imply; no
/// number is fabricated. Report warnings pass through verbatim.
pub fn mesh_quality_rows(report: Option<&MeshQualityReport>) -> Vec<DisplayRow> {
    let Some(q) = report else {
        return vec![row(
            "Mesh quality",
            "UNAVAILABLE — no mesh-quality report for this mesh (nothing loaded, \
             or a legacy report written before quality was recorded); not assumed good.",
            RowTone::Warning,
        )];
    };
    let kinds = if q.element_counts_by_kind.is_empty() {
        "no elements by kind reported".to_string()
    } else {
        q.element_counts_by_kind
            .iter()
            .map(|(kind, count)| format!("{kind}: {count}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut rows = vec![row(
        "Mesh",
        format!(
            "{} nodes, {} elements ({kinds})",
            q.node_count, q.element_count
        ),
        RowTone::Neutral,
    )];
    rows.push(match q.characteristic_size_m {
        Some(h) => row(
            "Characteristic size h",
            format!(
                "{:.4} mm ({h:.3e} m) — global isotropic approximation: positive \
                 volume spread evenly over the {} volume elements; says nothing \
                 about local grading, anisotropy, or boundary-layer spacing.",
                h * 1e3,
                q.volume_element_count
            ),
            RowTone::Neutral,
        ),
        None => row(
            "Characteristic size h",
            "unavailable — no positive-volume elements measured.",
            RowTone::Neutral,
        ),
    });
    rows.push(match q.aspect_ratio_max {
        Some(worst) => row(
            "Worst aspect ratio",
            format!(
                "{worst:.2}{} ({} measured, {} above the warn threshold)",
                q.worst_aspect_element_id
                    .map(|id| format!(" on element {id}"))
                    .unwrap_or_else(|| ", element id unavailable".to_string()),
                q.aspect_measured_count,
                q.poor_aspect_count
            ),
            if q.poor_aspect_count > 0 {
                RowTone::Warning
            } else {
                RowTone::Neutral
            },
        ),
        None => row(
            "Worst aspect ratio",
            "unavailable — no elements contributed an aspect ratio.",
            RowTone::Neutral,
        ),
    });
    rows.push(match q.tet_quality_min {
        Some(min_q) => row(
            "Tet4 mean-ratio q",
            format!(
                "min {min_q:.4}{}, mean {} ({} positive-volume tets measured, \
                 {} below the warn threshold; q = 1 is equilateral)",
                q.worst_tet_id
                    .map(|id| format!(" on element {id}"))
                    .unwrap_or_else(|| ", element id unavailable".to_string()),
                q.tet_quality_mean
                    .map(|mean| format!("{mean:.4}"))
                    .unwrap_or_else(|| "unavailable".to_string()),
                q.tet_quality_measured_count,
                q.poor_tet_quality_count
            ),
            if q.poor_tet_quality_count > 0 {
                RowTone::Warning
            } else {
                RowTone::Neutral
            },
        ),
        None => row(
            "Tet4 mean-ratio q",
            "unavailable — no positive-volume Tet4 elements measured.",
            RowTone::Neutral,
        ),
    });
    let health_tone = if q.inverted_count > 0 || q.nonfinite_count > 0 || q.malformed_count > 0 {
        RowTone::Error
    } else if q.degenerate_count > 0 {
        RowTone::Warning
    } else {
        RowTone::Ok
    };
    rows.push(row(
        "Element health",
        format!(
            "{} degenerate, {} inverted, {} nonfinite, {} malformed",
            q.degenerate_count, q.inverted_count, q.nonfinite_count, q.malformed_count
        ),
        health_tone,
    ));
    rows.push(row(
        "Physical groups",
        format!(
            "{} of {} elements tagged, {} untagged; {} node sets, {} element sets",
            q.physical_tagged_element_count,
            q.element_count,
            q.untagged_element_count,
            q.node_set_count,
            q.element_set_count
        ),
        if q.element_count > 0 && q.physical_tagged_element_count == 0 {
            RowTone::Warning
        } else {
            RowTone::Neutral
        },
    ));
    if q.warnings.is_empty() {
        rows.push(row(
            "Mesh warnings",
            "none reported by the quality report",
            RowTone::Ok,
        ));
    } else {
        for warning in &q.warnings {
            rows.push(row("Mesh warning", warning.clone(), RowTone::Warning));
        }
    }
    rows
}

/// One labelled peak as `"<MPa> MPa (<Pa> Pa) on element <id>, ..."`,
/// naming its singular regions, or that it is in no named one.
fn stress_peak_text(peak: &LabelledStressPeak) -> String {
    let regions = if peak.singular_region_labels.is_empty() {
        "in no named singular region".to_string()
    } else {
        format!(
            "in singular region(s): {}",
            peak.singular_region_labels.join(", ")
        )
    };
    format!(
        "{:.3} MPa ({:.3e} Pa) on element {}, {regions}",
        peak.von_mises_pa / 1e6,
        peak.von_mises_pa,
        peak.element_id
    )
}

/// Stress-singularity rows (PLAN_12H §10.5) from a structures
/// [`StressSingularitySummary`] computed once at results ingest.
/// `None` (nothing loaded) is UNAVAILABLE and assumes nothing about
/// the peak; `Some(Err(..))` names the labeller's refusal verbatim
/// and guesses no global maximum. In an `Ok` summary the global
/// maximum, the maximum away from named singular regions, and each
/// region's own peak are labelled separately; when no singular
/// regions are named (the UI names none yet) the away-from-singular
/// maximum is UNAVAILABLE, never the global maximum relabelled, and
/// the global maximum must not be read as converged. The summary's
/// averaging note and note pass through verbatim.
pub fn stress_singularity_rows(
    summary: Option<&Result<StressSingularitySummary, String>>,
) -> Vec<DisplayRow> {
    let Some(summary) = summary else {
        return vec![row(
            "Stress singularity",
            "UNAVAILABLE — no stress-singularity summary (nothing loaded); \
             not assumed converged, singular, or away-from-singular.",
            RowTone::Warning,
        )];
    };
    let s = match summary {
        Ok(s) => s,
        Err(e) => {
            return vec![row(
                "Stress singularity",
                format!(
                    "stress-singularity summary could not be computed: {e}; \
                     global max not guessed."
                ),
                RowTone::Error,
            )];
        }
    };
    let averaging = match s.averaging {
        AveragingPolicy::Elemental => "elemental, unaveraged",
        AveragingPolicy::NodalAveraged => "nodal-averaged",
    };
    let mut rows = vec![
        row(
            "Quantity / averaging",
            format!("{} — {averaging}; {}", s.quantity, s.averaging_note),
            RowTone::Neutral,
        ),
        row(
            "Elements",
            format!(
                "{} elements, {} in named singular regions",
                s.element_count, s.singular_element_count
            ),
            RowTone::Neutral,
        ),
        row(
            "Global max",
            stress_peak_text(&s.global_max),
            if s.global_max.singular_region_labels.is_empty() {
                RowTone::Neutral
            } else {
                RowTone::Warning
            },
        ),
    ];
    rows.push(match &s.max_away_from_singular {
        Some(away) => row(
            "Max away from singular",
            stress_peak_text(away),
            RowTone::Neutral,
        ),
        None if s.singular_regions.is_empty() => row(
            "Max away from singular",
            "UNAVAILABLE — no singular regions are named in the UI yet, so \
             the away-from-singular maximum is not guessed; the global max \
             must not be read as converged or away-from-singular.",
            RowTone::Warning,
        ),
        None => row(
            "Max away from singular",
            "UNAVAILABLE — every element is in a named singular region, so \
             no away-from-singular maximum exists for this mesh; the global \
             max must not be read as converged or away-from-singular.",
            RowTone::Warning,
        ),
    });
    for region in &s.singular_regions {
        rows.push(row(
            format!("Singular region · {}", region.label),
            format!(
                "{} elements, max {}",
                region.element_count,
                stress_peak_text(&region.max)
            ),
            RowTone::Warning,
        ));
    }
    rows.push(row("Note", s.note.clone(), RowTone::Warning));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cad_workspace::TopologyEntityKind;
    use blackbird_structures::workflow::{ConvergenceState, MaterialProvenance};
    use blackbird_structures::SingularRegionPeak;

    fn sel(name: &str, status: SelectionResolveStatus, id: Option<&str>) -> PersistentSelection {
        PersistentSelection {
            name: name.into(),
            kind: TopologyEntityKind::Face,
            kernel_id: id.map(str::to_string),
            status,
        }
    }

    #[test]
    fn blockers_beside_topology_name_each_unresolved_selection() {
        let sels = vec![
            sel(
                "FixedSupport_01",
                SelectionResolveStatus::Resolved,
                Some("Face9"),
            ),
            sel("LoadFace_01", SelectionResolveStatus::Lost, None),
            sel("PressureFace_01", SelectionResolveStatus::Ambiguous, None),
            sel("Ghost_01", SelectionResolveStatus::Resolved, None),
        ];
        let rows = topology_blocker_rows(&sels, &["material missing".to_string()]);
        assert_eq!(rows.len(), 4, "{rows:?}");
        assert!(rows[0].value.contains("LoadFace_01") && rows[0].value.contains("Lost"));
        assert!(rows[1].value.contains("Ambiguous"));
        assert!(rows[2].value.contains("no kernel id"));
        assert_eq!(rows[3].label, "Preflight");
        assert!(topology_blocker_rows(&sels[..1], &[]).is_empty());
    }

    #[test]
    fn equilibrium_missing_is_unknown_and_nonfinite_fails() {
        let rows = equilibrium_rows(None);
        assert!(rows[0].value.contains("UNKNOWN"));
        assert_eq!(rows[0].tone, RowTone::Warning);

        let good =
            EquilibriumReport::new([0.0, -100.0, 0.0], [0.0, 100.0, 0.0], [0.0; 3], [0.0; 3]);
        let rows = equilibrium_rows(Some(&good));
        assert!(rows[0].value.starts_with("PASS"), "{rows:?}");

        let bad = EquilibriumReport::new([0.0, -100.0, 0.0], [0.0, 90.0, 0.0], [0.0; 3], [0.0; 3]);
        let rows = equilibrium_rows(Some(&bad));
        assert!(rows[0].value.starts_with("FAIL"));
        assert_eq!(rows[1].tone, RowTone::Error);

        let mut nan = good.clone();
        nan.normalised_force_residual = f64::NAN;
        let rows = equilibrium_rows(Some(&nan));
        assert!(
            rows[0].value.starts_with("FAIL"),
            "NaN must never render PASS: {rows:?}"
        );
    }

    #[test]
    fn provenance_missing_is_unverified_and_present_rows_are_complete() {
        let rows = provenance_rows(None);
        assert!(rows[0].value.contains("UNVERIFIED"));

        let p = AnalysisProvenance {
            document_hash: "a".repeat(64),
            body_hash: None,
            part_id: "bracket".into(),
            engineering_setup_hash: Some("b".repeat(64)),
            material: MaterialProvenance {
                name: "Al 7075-T6".into(),
                youngs_modulus_pa: None,
                poisson_ratio: None,
                density_kg_m3: 2810.0,
                yield_strength_pa: None,
                ultimate_strength_pa: None,
            },
            mesh_node_count: 10,
            mesh_element_count: 20,
            mesh_global_size_m: 0.005,
            mesh_min_size_m: None,
            mesh_max_size_m: None,
            mesh_element_family: "tet4".into(),
            fixed_face_names: vec!["FixedSupport_01".into()],
            fixed_node_count: 3,
            load_face_names: vec!["LoadFace_01".into()],
            point_load_count: 4,
            solver: "blackbird-structures".into(),
            solver_version: "0.1.0".into(),
            run_id: "run-1".into(),
            results_hash: "c".repeat(64),
            solver_scene_hash: "d".repeat(64),
            units: "SI".into(),
            warnings: vec!["coarse mesh".into()],
            equilibrium: EquilibriumReport::new([0.0; 3], [0.0; 3], [0.0; 3], [0.0; 3]),
            convergence_state: ConvergenceState::NotAssessed,
            recorded_at_unix_seconds: None,
        };
        let rows = provenance_rows(Some(&p));
        let text: Vec<String> = rows
            .iter()
            .map(|r| format!("{}={}", r.label, r.value))
            .collect();
        let joined = text.join("\n");
        for needle in [
            "Document hash=aaaaaaaaaaaaaaaa…",
            "Body hash=none reported",
            "Material=Al 7075-T6",
            "10 nodes, 20 elements",
            "FixedSupport_01 (3 nodes)",
            "LoadFace_01 (4 point loads)",
            "Convergence=NotAssessed",
            "Run warning=coarse mesh",
        ] {
            assert!(joined.contains(needle), "missing {needle} in:\n{joined}");
        }
    }

    fn full_quality_report() -> MeshQualityReport {
        MeshQualityReport {
            node_count: 1234,
            element_count: 567,
            element_counts_by_kind: [("tet4".to_string(), 500), ("tri3".to_string(), 67)]
                .into_iter()
                .collect(),
            volume_element_count: 500,
            aspect_measured_count: 500,
            aspect_ratio_max: Some(12.34),
            worst_aspect_element_id: Some(42),
            poor_aspect_count: 3,
            tet_quality_measured_count: 480,
            tet_quality_min: Some(0.0876),
            tet_quality_mean: Some(0.6543),
            worst_tet_id: Some(7),
            poor_tet_quality_count: 5,
            degenerate_count: 2,
            inverted_count: 1,
            nonfinite_count: 0,
            malformed_count: 1,
            characteristic_size_m: Some(0.0025),
            node_set_count: 2,
            element_set_count: 3,
            physical_tagged_element_count: 67,
            untagged_element_count: 500,
            warnings: vec![
                "3 elements with aspect ratio above 10".to_string(),
                "1 inverted element".to_string(),
            ],
            ..MeshQualityReport::default()
        }
    }

    #[test]
    fn mesh_quality_full_report_rows_are_exact() {
        let rows = mesh_quality_rows(Some(&full_quality_report()));
        let text: Vec<String> = rows
            .iter()
            .map(|r| format!("{}={}", r.label, r.value))
            .collect();
        // BTreeMap kind order is alphabetical: tet4 before tri3.
        assert_eq!(text[0], "Mesh=1234 nodes, 567 elements (tet4: 500, tri3: 67)");
        assert_eq!(
            text[1],
            "Characteristic size h=2.5000 mm (2.500e-3 m) — global isotropic \
             approximation: positive volume spread evenly over the 500 volume \
             elements; says nothing about local grading, anisotropy, or \
             boundary-layer spacing."
        );
        assert_eq!(
            text[2],
            "Worst aspect ratio=12.34 on element 42 (500 measured, 3 above the warn threshold)"
        );
        assert_eq!(rows[2].tone, RowTone::Warning);
        assert_eq!(
            text[3],
            "Tet4 mean-ratio q=min 0.0876 on element 7, mean 0.6543 \
             (480 positive-volume tets measured, 5 below the warn threshold; \
             q = 1 is equilateral)"
        );
        assert_eq!(rows[3].tone, RowTone::Warning);
        assert_eq!(
            text[4],
            "Element health=2 degenerate, 1 inverted, 0 nonfinite, 1 malformed"
        );
        assert_eq!(rows[4].tone, RowTone::Error);
        assert_eq!(
            text[5],
            "Physical groups=67 of 567 elements tagged, 500 untagged; 2 node sets, 3 element sets"
        );
        assert_eq!(rows[5].tone, RowTone::Neutral);
    }

    #[test]
    fn mesh_quality_warnings_pass_through_verbatim() {
        let rows = mesh_quality_rows(Some(&full_quality_report()));
        assert_eq!(rows.len(), 8, "{rows:?}");
        assert_eq!(rows[6].label, "Mesh warning");
        assert_eq!(rows[6].value, "3 elements with aspect ratio above 10");
        assert_eq!(rows[6].tone, RowTone::Warning);
        assert_eq!(rows[7].value, "1 inverted element");

        let mut clean = full_quality_report();
        clean.warnings.clear();
        clean.degenerate_count = 0;
        clean.inverted_count = 0;
        clean.malformed_count = 0;
        let rows = mesh_quality_rows(Some(&clean));
        assert_eq!(rows[4].tone, RowTone::Ok);
        assert_eq!(rows[6].label, "Mesh warnings");
        assert_eq!(rows[6].value, "none reported by the quality report");
        assert_eq!(rows[6].tone, RowTone::Ok);
    }

    #[test]
    fn mesh_quality_missing_metrics_are_unavailable_not_fabricated() {
        // Default report: empty mesh, every optional metric None.
        let rows = mesh_quality_rows(Some(&MeshQualityReport::default()));
        let joined = rows
            .iter()
            .map(|r| format!("{}={}", r.label, r.value))
            .collect::<Vec<_>>()
            .join("\n");
        for needle in [
            "Mesh=0 nodes, 0 elements (no elements by kind reported)",
            "Characteristic size h=unavailable — no positive-volume elements measured.",
            "Worst aspect ratio=unavailable — no elements contributed an aspect ratio.",
            "Tet4 mean-ratio q=unavailable — no positive-volume Tet4 elements measured.",
            "Element health=0 degenerate, 0 inverted, 0 nonfinite, 0 malformed",
            "Physical groups=0 of 0 elements tagged, 0 untagged; 0 node sets, 0 element sets",
        ] {
            assert!(joined.contains(needle), "missing {needle} in:\n{joined}");
        }

        // Present metric without its element id: value shown, id marked
        // unavailable rather than guessed.
        let mut no_id = full_quality_report();
        no_id.worst_aspect_element_id = None;
        no_id.worst_tet_id = None;
        no_id.tet_quality_mean = None;
        let rows = mesh_quality_rows(Some(&no_id));
        assert!(rows[2].value.contains("12.34, element id unavailable"), "{rows:?}");
        assert!(
            rows[3]
                .value
                .contains("min 0.0876, element id unavailable, mean unavailable"),
            "{rows:?}"
        );
    }

    #[test]
    fn mesh_quality_missing_report_is_unavailable_not_good() {
        let rows = mesh_quality_rows(None);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].value.contains("UNAVAILABLE"), "{rows:?}");
        assert!(rows[0].value.contains("not assumed good"), "{rows:?}");
        assert_eq!(rows[0].tone, RowTone::Warning);
    }

    fn stress_summary_with_regions() -> StressSingularitySummary {
        StressSingularitySummary {
            quantity: "elemental_von_mises_pa".to_string(),
            averaging: AveragingPolicy::Elemental,
            averaging_note: "elemental values only; no nodal averaging or \
                             extrapolation is performed here"
                .to_string(),
            element_count: 100,
            singular_element_count: 5,
            global_max: LabelledStressPeak {
                element_id: 42,
                von_mises_pa: 250e6,
                singular_region_labels: vec!["sharp corner".to_string(), "fixed edge".to_string()],
            },
            max_away_from_singular: Some(LabelledStressPeak {
                element_id: 7,
                von_mises_pa: 120e6,
                singular_region_labels: Vec::new(),
            }),
            singular_regions: vec![
                SingularRegionPeak {
                    label: "sharp corner".to_string(),
                    element_count: 3,
                    max: LabelledStressPeak {
                        element_id: 42,
                        von_mises_pa: 250e6,
                        singular_region_labels: vec![
                            "sharp corner".to_string(),
                            "fixed edge".to_string(),
                        ],
                    },
                },
                SingularRegionPeak {
                    label: "fixed edge".to_string(),
                    element_count: 4,
                    max: LabelledStressPeak {
                        element_id: 9,
                        von_mises_pa: 200e6,
                        singular_region_labels: vec!["fixed edge".to_string()],
                    },
                },
            ],
            note: "a peak inside a singular region may grow without bound \
                   under refinement and must not be reported as converged"
                .to_string(),
        }
    }

    #[test]
    fn stress_singularity_none_is_unavailable() {
        let rows = stress_singularity_rows(None);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].value.contains("UNAVAILABLE"), "{rows:?}");
        assert!(rows[0].value.contains("nothing loaded"), "{rows:?}");
        assert!(rows[0].value.contains("not assumed"), "{rows:?}");
        assert_eq!(rows[0].tone, RowTone::Warning);
    }

    #[test]
    fn stress_singularity_error_names_refusal_verbatim() {
        let summary: Result<StressSingularitySummary, String> = Err(
            "field 'element_von_mises_pa': got 3 values for 4 mesh elements; \
             lengths must match exactly"
                .to_string(),
        );
        let rows = stress_singularity_rows(Some(&summary));
        assert_eq!(rows.len(), 1);
        assert!(rows[0].value.contains("could not be computed"), "{rows:?}");
        assert!(
            rows[0].value.contains(
                "field 'element_von_mises_pa': got 3 values for 4 mesh \
                 elements; lengths must match exactly"
            ),
            "{rows:?}"
        );
        assert!(rows[0].value.contains("global max not guessed"), "{rows:?}");
        assert_eq!(rows[0].tone, RowTone::Error);
    }

    #[test]
    fn stress_singularity_with_regions_labels_each_peak() {
        let summary = Ok(stress_summary_with_regions());
        let rows = stress_singularity_rows(Some(&summary));
        let text: Vec<String> = rows
            .iter()
            .map(|r| format!("{}={}", r.label, r.value))
            .collect();
        assert_eq!(rows.len(), 7, "{rows:?}");
        assert_eq!(
            text[0],
            "Quantity / averaging=elemental_von_mises_pa — elemental, \
             unaveraged; elemental values only; no nodal averaging or \
             extrapolation is performed here"
        );
        assert_eq!(
            text[1],
            "Elements=100 elements, 5 in named singular regions"
        );
        assert_eq!(
            text[2],
            "Global max=250.000 MPa (2.500e8 Pa) on element 42, in singular \
             region(s): sharp corner, fixed edge"
        );
        assert_eq!(rows[2].tone, RowTone::Warning);
        assert_eq!(
            text[3],
            "Max away from singular=120.000 MPa (1.200e8 Pa) on element 7, \
             in no named singular region"
        );
        assert_eq!(
            text[4],
            "Singular region · sharp corner=3 elements, max 250.000 MPa \
             (2.500e8 Pa) on element 42, in singular region(s): sharp \
             corner, fixed edge"
        );
        assert_eq!(
            text[5],
            "Singular region · fixed edge=4 elements, max 200.000 MPa \
             (2.000e8 Pa) on element 9, in singular region(s): fixed edge"
        );
        assert_eq!(
            text[6],
            "Note=a peak inside a singular region may grow without bound \
             under refinement and must not be reported as converged"
        );
    }

    #[test]
    fn stress_singularity_without_regions_away_is_unavailable_not_global() {
        let mut summary = stress_summary_with_regions();
        summary.singular_element_count = 0;
        summary.global_max.singular_region_labels.clear();
        summary.max_away_from_singular = None;
        summary.singular_regions.clear();
        summary.note = "no singular regions supplied: the away-from-singular \
                        maximum is unavailable"
            .to_string();
        let summary = Ok(summary);
        let rows = stress_singularity_rows(Some(&summary));
        assert_eq!(rows.len(), 5, "{rows:?}");
        assert_eq!(
            rows[2].value,
            "250.000 MPa (2.500e8 Pa) on element 42, in no named singular region"
        );
        assert_eq!(rows[3].label, "Max away from singular");
        assert!(rows[3].value.contains("UNAVAILABLE"), "{rows:?}");
        assert!(
            rows[3]
                .value
                .contains("no singular regions are named in the UI yet"),
            "{rows:?}"
        );
        assert!(rows[3].value.contains("not guessed"), "{rows:?}");
        assert!(
            rows[3]
                .value
                .contains("must not be read as converged or away-from-singular"),
            "{rows:?}"
        );
        // The unavailable away maximum must not reuse the global value.
        assert!(!rows[3].value.contains("250.000 MPa"), "{rows:?}");
        assert_eq!(rows[3].tone, RowTone::Warning);
        assert_eq!(
            rows[4].value,
            "no singular regions supplied: the away-from-singular maximum \
             is unavailable"
        );
    }

    fn mesh_provenance_fixture() -> blackbird_structures::mesh_provenance::MeshProvenance {
        use blackbird_structures::mesh_provenance::{
            BoundaryElementProvenance, MeshProvenance, NamedSetProvenance, PhysicalGroupProvenance,
        };
        use blackbird_structures::ElementKind;
        let boundary = |element_id: usize, group: &str, cad_face: CadFaceAssociation| {
            BoundaryElementProvenance {
                element_id,
                kind: ElementKind::Tri3,
                physical_group: Some(group.to_string()),
                cad_face,
            }
        };
        MeshProvenance {
            schema: MESH_PROVENANCE_SCHEMA.to_string(),
            source_part_id: Some("bracket".to_string()),
            geometry_revision: None,
            geometry_hash: Some("g".repeat(64)),
            mesh_revision: None,
            mesh_hash: "m".repeat(64),
            node_count: 8,
            element_count: 10,
            element_counts_by_kind: [("tet4".to_string(), 6), ("tri3".to_string(), 4)]
                .into_iter()
                .collect(),
            physical_groups: vec![
                PhysicalGroupProvenance {
                    name: "fixed".to_string(),
                    element_count: 2,
                    boundary_element_count: 2,
                    cad_face: CadFaceAssociation::Known { kernel_face_id: 7 },
                },
                PhysicalGroupProvenance {
                    name: "load".to_string(),
                    element_count: 2,
                    boundary_element_count: 2,
                    cad_face: CadFaceAssociation::Unavailable,
                },
            ],
            untagged_element_count: 6,
            node_sets: vec![NamedSetProvenance {
                name: "fixed_nodes".to_string(),
                count: 3,
            }],
            element_sets: Vec::new(),
            boundary_elements: vec![
                boundary(1, "fixed", CadFaceAssociation::Known { kernel_face_id: 7 }),
                boundary(2, "fixed", CadFaceAssociation::Known { kernel_face_id: 7 }),
                boundary(3, "load", CadFaceAssociation::Unavailable),
                boundary(4, "load", CadFaceAssociation::Unavailable),
            ],
        }
    }

    #[test]
    fn mesh_provenance_none_is_unavailable_not_assumed() {
        let rows = mesh_provenance_rows(None);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(rows[0].label, "Mesh provenance");
        assert!(rows[0].value.contains("UNAVAILABLE"), "{rows:?}");
        assert!(rows[0].value.contains("not assumed"), "{rows:?}");
        assert_eq!(rows[0].tone, RowTone::Warning);
    }

    #[test]
    fn mesh_provenance_rows_name_known_and_unavailable_cad_faces() {
        let rows = mesh_provenance_rows(Some(&mesh_provenance_fixture()));
        let text: Vec<String> = rows
            .iter()
            .map(|r| format!("{}={}", r.label, r.value))
            .collect();
        let joined = text.join("\n");
        for needle in [
            "Schema=blackbird.mesh_provenance.v1",
            "Source part=bracket",
            "Geometry revision=UNAVAILABLE — not recorded; not invented",
            "Geometry hash=gggggggggggggggg… (truncated for display)",
            "Mesh revision=UNAVAILABLE — not recorded; not invented",
            "Mesh hash=mmmmmmmmmmmmmmmm… (truncated for display)",
            "Mesh=8 nodes, 10 elements",
            "Elements by kind=tet4: 6, tri3: 4",
            "Physical groups=2 recorded",
            "Physical group · fixed=2 elements, 2 boundary elements, \
             CAD face Known, kernel face id 7",
            "Physical group · load=2 elements, 2 boundary elements, \
             CAD-face association UNAVAILABLE",
            "Untagged elements=6 of 10 elements carry no physical tag",
            "Node sets=fixed_nodes: 3",
            "Element sets=none recorded",
            "Boundary elements=4 boundary elements: 2 trace to a Known CAD \
             face, 2 with CAD-face association UNAVAILABLE",
        ] {
            assert!(joined.contains(needle), "missing {needle} in:\n{joined}");
        }
        // Boundary elements are summarised, never listed one by one, and
        // the unavailable group is never relabelled with the known face.
        assert!(!joined.contains("element 1"), "{joined}");
        let load = rows
            .iter()
            .find(|r| r.label == "Physical group · load")
            .unwrap();
        assert!(!load.value.contains("kernel face id"), "{load:?}");
        assert_eq!(load.tone, RowTone::Warning);
        let untagged = rows
            .iter()
            .find(|r| r.label == "Untagged elements")
            .unwrap();
        assert_eq!(untagged.tone, RowTone::Warning);
        let boundary = rows
            .iter()
            .find(|r| r.label == "Boundary elements")
            .unwrap();
        assert_eq!(boundary.tone, RowTone::Warning);
    }

    #[test]
    fn mesh_provenance_missing_identity_and_empty_collections_are_explicit() {
        let mut p = mesh_provenance_fixture();
        p.source_part_id = None;
        p.geometry_hash = None;
        p.element_counts_by_kind.clear();
        p.physical_groups.clear();
        p.untagged_element_count = 0;
        p.node_sets.clear();
        p.boundary_elements.clear();
        let rows = mesh_provenance_rows(Some(&p));
        let joined = rows
            .iter()
            .map(|r| format!("{}={}", r.label, r.value))
            .collect::<Vec<_>>()
            .join("\n");
        for needle in [
            "Source part=UNAVAILABLE — not recorded; not invented",
            "Geometry hash=UNAVAILABLE — not recorded; not invented",
            "Elements by kind=no elements by kind reported",
            "Physical groups=none recorded — no element traces to a \
             physical group or CAD face",
            "Untagged elements=0 of 10 elements carry no physical tag",
            "Node sets=none recorded",
            "Boundary elements=0 boundary elements recorded; none trace \
             to a CAD face",
        ] {
            assert!(joined.contains(needle), "missing {needle} in:\n{joined}");
        }
        let untagged = rows
            .iter()
            .find(|r| r.label == "Untagged elements")
            .unwrap();
        assert_eq!(untagged.tone, RowTone::Ok);
    }
}
