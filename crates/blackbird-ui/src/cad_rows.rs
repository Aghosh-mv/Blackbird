// Copyright (c) 2026 Kalpajit Bepary — Project Blackbird (Vayu Dynamics).
// Licensed under the Apache License, Version 2.0 (LICENSE); retain this notice
// and the NOTICE attribution in modified copies.
// SPDX-License-Identifier: Apache-2.0

//! Pure row models for CAD topology blockers and result
//! equilibrium/provenance/mesh-quality display (PLAN_55 rank 3,
//! PLAN_12H §10.2).
//!
//! Rendering lives in `cad_panel`; everything here is headless-testable
//! string building. Nothing is invented: a missing equilibrium report or
//! provenance block renders as UNKNOWN/UNVERIFIED, never as passing, and
//! a missing mesh-quality report or metric renders as unavailable.

use blackbird_structures::workflow::{AnalysisProvenance, EquilibriumReport};
use blackbird_structures::MeshQualityReport;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cad_workspace::TopologyEntityKind;
    use blackbird_structures::workflow::{ConvergenceState, MaterialProvenance};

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
}
