// Copyright (c) 2026 Kalpajit Bepary — Project Blackbird (Vayu Dynamics).
// Licensed under the Apache License, Version 2.0 (LICENSE); retain this notice
// and the NOTICE attribution in modified copies.
// SPDX-License-Identifier: Apache-2.0

//! PLAN_12H §13 numerical-verification checks that were genuinely missing.
//!
//! Audit of the §13 checklist against the code at the time of writing
//! (existing coverage is not duplicated here):
//!
//! - Constant-strain response: covered by `verify::verify_solid_patch_test`
//!   (perturbed-interior Hex8 patch + Tet4 patch, `1e-10` relative), run by
//!   the `phase0_and_phase1_gates_pass` test in `verify.rs`.
//! - Rigid-body modes: only *restraint* was checked (preflight rank test,
//!   workflow mode naming). Zero strain energy / zero stress of the six
//!   unconstrained modes was not. Added below.
//! - Element Jacobian validity: mesh-quality counting of inverted /
//!   degenerate Tet4 existed (`mesh.rs` quality tests), but the element
//!   formulations' own refusals — including a locally inverted Hex8 whose
//!   summed volume is still positive — were untested, and assembly did not
//!   name the offending element. Added below (plus the naming fix in
//!   `assemble.rs`).
//! - Symmetry: the symmetry *constraint preset* and a quarter-symmetry
//!   plate-with-hole model existed, but no check that a symmetric model
//!   produces a symmetric response. Added below.
//! - Reaction equilibrium: covered by `cantilever_benchmark.rs`, the
//!   `recover::validate_struct_results` gate and
//!   `workflow::EquilibriumReport`. Not duplicated.
//! - Surface traction integration: the workflow surface integrator is
//!   covered in `step_mesh.rs` (`uniform_pressure_*`,
//!   `surface_traction_equals_traction_times_area_and_conserves_moment`).
//!   In assembly, the shared Tri3 pressure helper's resultant was asserted
//!   only via the aero-field entry on a planar triangle
//!   (`aero_pressure_maps_to_p_times_area_on_the_shell`); the
//!   `FacePressureLoad` entry, a tilted normal, the moment and the winding
//!   sign were unasserted. Added below.
//! - Simple cantilever: covered by `cantilever_benchmark.rs` (with the
//!   Euler–Bernoulli limitations documented there).
//! - Result field mapping: covered by `postprocess.rs`
//!   (`element_binding_is_exact_under_both_policies`,
//!   `shuffled_results_and_isolated_node_are_accepted`), the workflow
//!   tampered-results tests and `validate_struct_results`. Not duplicated.
//!
//! External comparison (CalculiX C3D8) already has a fixture in
//! `calculix_hex8.rs`; it skips explicitly when no `ccx` is installed and
//! was not run for this slice. Nothing here invokes an external tool.

use std::path::PathBuf;

use blackbird_core::scene::CURRENT_SCHEMA_VERSION;
use blackbird_structures::assemble::{
    assemble_static_system, AssembleError, ConstraintPreset, FacePressureLoad, PointLoad,
    SectionConfig,
};
use blackbird_structures::element::{
    hex8_recover_center_stress, hex8_stiffness_3d, tet4_recover_stress, tet4_stiffness_and_b,
    ElementError,
};
use blackbird_structures::material::load_material;
use blackbird_structures::mesh::{generate_hex8_box, ElementKind, ElementRecord, StructMesh};
use blackbird_structures::recover::{run_struct_scene, StructAnalysisKind, StructScene};

const E_PA: f64 = 200.0e9;
const NU: f64 = 0.3;

fn materials_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../materials")
}

/// A distorted (non-axis-aligned, non-regular) Tet4 with positive volume.
fn tet_pts() -> [[f64; 3]; 4] {
    [
        [0.0, 0.0, 0.0],
        [1.0, 0.1, 0.0],
        [0.2, 1.0, 0.1],
        [0.1, 0.2, 1.0],
    ]
}

/// A distorted Hex8: unit-cube bottom face, shrunk/shifted top face, in
/// `generate_hex8_box` node order. All Gauss-point Jacobians are positive.
fn hex_pts() -> [[f64; 3]; 8] {
    [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.1, 0.05, 1.0],
        [0.9, 0.1, 1.0],
        [0.85, 0.9, 1.0],
        [0.05, 0.95, 1.0],
    ]
}

fn mat_vec<const N: usize>(ke: &[[f64; N]; N], u: &[f64; N]) -> [f64; N] {
    let mut f = [0.0_f64; N];
    for (i, row) in ke.iter().enumerate() {
        f[i] = row.iter().zip(u.iter()).map(|(k, x)| k * x).sum();
    }
    f
}

/// The six infinitesimal rigid-body modes as nodal displacement vectors:
/// three translations (`1e-3` m along each axis) and three rotations
/// (`u = omega x (x - centroid)`, `|omega| = 1e-3` rad). In linear
/// kinematics these have exactly zero strain; a *finite* rotation would
/// not, which is why the rotation is kept infinitesimal.
fn rigid_modes<const N: usize>(pts: &[[f64; 3]]) -> Vec<[f64; N]> {
    let n = pts.len();
    assert_eq!(N, 3 * n);
    let mut centroid = [0.0_f64; 3];
    for p in pts {
        for d in 0..3 {
            centroid[d] += p[d] / n as f64;
        }
    }
    let mut modes = Vec::new();
    for axis in 0..3 {
        let mut u = [0.0_f64; N];
        for a in 0..n {
            u[a * 3 + axis] = 1.0e-3;
        }
        modes.push(u);
    }
    for axis in 0..3 {
        let mut omega = [0.0_f64; 3];
        omega[axis] = 1.0e-3;
        let mut u = [0.0_f64; N];
        for (a, p) in pts.iter().enumerate() {
            let r = [p[0] - centroid[0], p[1] - centroid[1], p[2] - centroid[2]];
            // omega x r
            u[a * 3] = omega[1] * r[2] - omega[2] * r[1];
            u[a * 3 + 1] = omega[2] * r[0] - omega[0] * r[2];
            u[a * 3 + 2] = omega[0] * r[1] - omega[1] * r[0];
        }
        modes.push(u);
    }
    modes
}

fn check_rigid_modes<const N: usize>(
    label: &str,
    ke: &[[f64; N]; N],
    pts: &[[f64; 3]],
    stress: impl Fn([f64; N]) -> [f64; 6],
) {
    // Tolerance justification: `B u = 0` is an exact identity for these
    // modes, so the only error source is floating-point roundoff in the
    // stiffness build and the matrix-vector product, of order
    // `N * eps * (row scale)` with `eps ~ 2.2e-16`. A `1e-10` relative
    // bound is ~4 orders above that roundoff floor and ~10 orders below
    // any physical (straining) response, so it cannot pass by accident
    // and cannot fail on roundoff.
    for (mode_idx, u) in rigid_modes::<N>(pts).iter().enumerate() {
        let f = mat_vec(ke, u);
        let row_scale = ke
            .iter()
            .map(|row| {
                row.iter()
                    .zip(u.iter())
                    .map(|(k, x)| k.abs() * x.abs())
                    .sum::<f64>()
            })
            .fold(0.0_f64, f64::max);
        let f_max = f.iter().map(|x| x.abs()).fold(0.0_f64, f64::max);
        assert!(
            f_max <= 1.0e-10 * row_scale,
            "{label} rigid mode {mode_idx}: |K u|_inf = {f_max:.3e} N vs row scale \
             {row_scale:.3e} N (ratio {:.3e})",
            f_max / row_scale
        );
        // Zero strain energy, bounded by the same roundoff argument via
        // |u^T f| <= sum |u_i| |f_i|.
        let energy: f64 = u.iter().zip(f.iter()).map(|(x, y)| x * y).sum();
        let u_abs_sum: f64 = u.iter().map(|x| x.abs()).sum();
        assert!(
            energy.abs() <= 1.0e-10 * row_scale * u_abs_sum,
            "{label} rigid mode {mode_idx}: strain energy {energy:.3e} J is not ~0"
        );
        // Recovered stress: strain scale of the modes is ~1e-3, so a
        // straining response would be ~E * 1e-3; require 1e-10 of that.
        let s = stress(*u);
        let s_max = s.iter().map(|x| x.abs()).fold(0.0_f64, f64::max);
        assert!(
            s_max <= 1.0e-10 * E_PA * 1.0e-3,
            "{label} rigid mode {mode_idx}: recovered stress {s_max:.3e} Pa is not ~0"
        );
    }

    // Positive control: a genuine straining mode (uniaxial strain
    // eps_xx = 1e-3) must produce a large force, energy and stress, so
    // the zeros above cannot be a trivially zero stiffness.
    let mut u = [0.0_f64; N];
    for (a, p) in pts.iter().enumerate() {
        u[a * 3] = 1.0e-3 * p[0];
    }
    let f = mat_vec(ke, &u);
    let f_max = f.iter().map(|x| x.abs()).fold(0.0_f64, f64::max);
    let energy: f64 = u.iter().zip(f.iter()).map(|(x, y)| x * y).sum();
    let s = stress(u);
    assert!(
        f_max > 1.0e5 && energy > 0.0,
        "{label} straining control too weak: |K u|_inf = {f_max:.3e} N, energy {energy:.3e} J"
    );
    assert!(
        s[0] > 0.5 * E_PA * 1.0e-3,
        "{label} straining control sigma_xx = {:.3e} Pa, expected ~E * 1e-3",
        s[0]
    );
}

#[test]
fn rigid_body_modes_are_zero_energy_for_tet4_and_hex8() {
    let tet = tet_pts();
    let (ke_tet, _b, vol_tet) = tet4_stiffness_and_b(tet, E_PA, NU).unwrap();
    assert!(vol_tet > 0.0);
    check_rigid_modes("Tet4", &ke_tet, &tet, |u| {
        tet4_recover_stress(tet, u, E_PA, NU).unwrap()
    });

    let hex = hex_pts();
    let (ke_hex, vol_hex) = hex8_stiffness_3d(hex, E_PA, NU).unwrap();
    assert!(vol_hex > 0.0);
    check_rigid_modes("Hex8", &ke_hex, &hex, |u| {
        hex8_recover_center_stress(hex, u, E_PA, NU).unwrap()
    });
}

#[test]
fn solid_stiffness_is_symmetric_and_positive_on_straining_modes() {
    // §13 "symmetry" at the operator level (the model-level response
    // symmetry is checked separately below): K = K^T to roundoff, and
    // u^T K u >= 0 for a deterministic non-rigid displacement, with
    // strict positivity once the rigid part is irrelevant (any
    // straining component stores energy).
    fn check<const N: usize>(label: &str, ke: &[[f64; N]; N]) {
        let k_max = ke
            .iter()
            .flat_map(|row| row.iter())
            .map(|k| k.abs())
            .fold(0.0_f64, f64::max);
        let mut asym = 0.0_f64;
        for (i, row) in ke.iter().enumerate() {
            for (j, kij) in row.iter().enumerate() {
                asym = asym.max((kij - ke[j][i]).abs());
            }
        }
        assert!(
            asym <= 1.0e-12 * k_max,
            "{label} stiffness asymmetry {asym:.3e} vs |K|_max {k_max:.3e}"
        );
        // Deterministic pseudo-random displacement (fixed formula, no RNG).
        let mut u = [0.0_f64; N];
        for (i, x) in u.iter_mut().enumerate() {
            *x = 1.0e-3 * ((i as f64 * 2.399_963).sin() + 0.5 * (i as f64 * 0.917).cos());
        }
        let f = mat_vec(ke, &u);
        let energy: f64 = u.iter().zip(f.iter()).map(|(x, y)| x * y).sum();
        assert!(
            energy > 0.0,
            "{label} strain energy of a straining mode must be positive, got {energy:.3e} J"
        );
    }
    let (ke_tet, _, _) = tet4_stiffness_and_b(tet_pts(), E_PA, NU).unwrap();
    check("Tet4", &ke_tet);
    let (ke_hex, _) = hex8_stiffness_3d(hex_pts(), E_PA, NU).unwrap();
    check("Hex8", &ke_hex);
}

#[test]
fn inverted_and_degenerate_solid_elements_are_refused_by_name() {
    // Valid controls with exact volumes.
    let unit_tet = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
    ];
    let (_ke, _b, vol) = tet4_stiffness_and_b(unit_tet, E_PA, NU).unwrap();
    assert!((vol - 1.0 / 6.0).abs() < 1.0e-15, "unit Tet4 volume {vol}");

    let unit_hex = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        [0.0, 1.0, 1.0],
    ];
    let (_ke, vol) = hex8_stiffness_3d(unit_hex, E_PA, NU).unwrap();
    assert!((vol - 1.0).abs() < 1.0e-12, "unit Hex8 volume {vol}");

    // Inverted Tet4 (two corners swapped: signed volume -1/6).
    let inverted_tet = [unit_tet[0], unit_tet[2], unit_tet[1], unit_tet[3]];
    let err = tet4_stiffness_and_b(inverted_tet, E_PA, NU).unwrap_err();
    assert!(
        matches!(err, ElementError::DegenerateGeometry(_)),
        "{err:?}"
    );
    assert!(
        err.to_string().contains("Tet4 volume must be positive"),
        "{err}"
    );

    // Degenerate (coplanar) Tet4: signed volume exactly 0.
    let flat_tet = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [1.0, 1.0, 0.0],
    ];
    let err = tet4_stiffness_and_b(flat_tet, E_PA, NU).unwrap_err();
    assert!(
        err.to_string().contains("Tet4 volume must be positive"),
        "{err}"
    );

    // Mirrored Hex8 (x -> 1 - x flips the orientation everywhere).
    let mut mirrored_hex = unit_hex;
    for p in &mut mirrored_hex {
        p[0] = 1.0 - p[0];
    }
    let err = hex8_stiffness_3d(mirrored_hex, E_PA, NU).unwrap_err();
    assert!(
        matches!(err, ElementError::DegenerateGeometry(_)),
        "{err:?}"
    );
    assert!(
        err.to_string()
            .contains("Hex8 Jacobian determinant must be positive"),
        "{err}"
    );

    // Collapsed Hex8 (top face pulled into the bottom plane).
    let mut collapsed_hex = unit_hex;
    for p in &mut collapsed_hex[4..] {
        p[2] = 0.0;
    }
    let err = hex8_stiffness_3d(collapsed_hex, E_PA, NU).unwrap_err();
    assert!(
        err.to_string()
            .contains("Hex8 Jacobian determinant must be positive"),
        "{err}"
    );

    // Locally inverted Hex8: node 6 pulled to (0, 0, 1). The Jacobian
    // determinant at the (+,+,+) Gauss point is negative (~-3.05e-2)
    // while the summed Gauss volume is still positive (~+0.5), so a
    // signed-volume-only check (e.g. `StructMesh::validate`'s 5-tet
    // approximate measure, +1/3 here) does not catch it. The element
    // formulation must refuse it, and assembly must name the element.
    let mut local_hex = unit_hex;
    local_hex[6] = [0.0, 0.0, 1.0];
    let err = hex8_stiffness_3d(local_hex, E_PA, NU).unwrap_err();
    assert!(
        err.to_string()
            .contains("Hex8 Jacobian determinant must be positive"),
        "{err}"
    );

    // Assembly names the offending element id for both solid kinds.
    let mat = load_material("Steel 4340", Some(&materials_dir())).unwrap();
    let hex_mesh = StructMesh {
        nodes: local_hex.to_vec(),
        elements: vec![ElementRecord {
            id: 42,
            kind: ElementKind::Hex8,
            nodes: (0..8).collect(),
            physical_tag: None,
        }],
        node_sets: Default::default(),
        element_sets: Default::default(),
    };
    let err = assemble_static_system(
        &hex_mesh,
        &mat,
        &SectionConfig::default(),
        &[],
        &[],
        &[],
        &[],
        &[],
        None,
        None,
        None,
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            AssembleError::ElementGeometry {
                element_id: 42,
                kind: ElementKind::Hex8,
                ..
            }
        ),
        "{err:?}"
    );
    let msg = err.to_string();
    assert!(
        msg.contains("element 42") && msg.contains("Hex8 Jacobian"),
        "{msg}"
    );

    let tet_mesh = StructMesh {
        nodes: inverted_tet.to_vec(),
        elements: vec![ElementRecord {
            id: 7,
            kind: ElementKind::Tet4,
            nodes: vec![0, 1, 2, 3],
            physical_tag: None,
        }],
        node_sets: Default::default(),
        element_sets: Default::default(),
    };
    let err = assemble_static_system(
        &tet_mesh,
        &mat,
        &SectionConfig::default(),
        &[],
        &[],
        &[],
        &[],
        &[],
        None,
        None,
        None,
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            AssembleError::ElementGeometry {
                element_id: 7,
                kind: ElementKind::Tet4,
                ..
            }
        ),
        "{err:?}"
    );
    let msg = err.to_string();
    assert!(
        msg.contains("element 7") && msg.contains("Tet4 volume"),
        "{msg}"
    );
}

#[test]
fn symmetric_cantilever_response_is_symmetric_about_the_load_plane() {
    // Full (not quarter) Hex8 cantilever, symmetric about the z = lz/2
    // plane: geometry, fixed face and the -y tip load all lie in / are
    // invariant under that reflection, so ux and uy must be even in z,
    // uz odd, and element von Mises stress even. Dimensions and
    // divisions are dyadic, so mirrored node coordinates match exactly;
    // mirrored loads are the identical f64. The only asymmetry source is
    // assembly/solve roundoff, hence a 1e-9 relative bound: far above
    // direct-solver roundoff for this small system, far below the O(1)
    // relative asymmetry a mapping/indexing bug would produce.
    let (lx, ly, lz) = (1.0_f64, 0.25_f64, 0.25_f64);
    let mesh = generate_hex8_box(lx, ly, lz, 8, 2, 4).unwrap();
    let fixed: Vec<usize> = mesh
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, p)| p[0].abs() <= 1.0e-12)
        .map(|(i, _)| i)
        .collect();
    let tip: Vec<usize> = mesh
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, p)| (p[0] - lx).abs() <= 1.0e-12)
        .map(|(i, _)| i)
        .collect();
    let per_node_fy = -1000.0 / tip.len() as f64;
    let scene = StructScene {
        schema_version: CURRENT_SCHEMA_VERSION.into(),
        case_name: "section13-symmetry".into(),
        seed: 0,
        analysis: StructAnalysisKind::LinearStatic,
        material: "Steel 4340".into(),
        bar_area_m2: 1.0e-4,
        sections: SectionConfig::default(),
        mesh: mesh.clone(),
        dirichlet_bcs: Vec::new(),
        constraint_presets: vec![ConstraintPreset::Fixed { nodes: fixed }],
        point_loads: tip
            .iter()
            .map(|&node| PointLoad {
                node,
                force: [0.0, per_node_fy, 0.0],
                moment: [0.0; 3],
            })
            .collect(),
        beam_loads: Vec::new(),
        face_pressures: Vec::new(),
        aero_field: None,
        gravity_mps2: None,
        centrifugal: None,
    };
    let out = run_struct_scene(&scene, Some(&materials_dir())).unwrap();
    let u = &out.results.nodal_displacements_m;
    assert_eq!(u.len(), mesh.nodes.len());
    let u_max = u
        .iter()
        .flat_map(|v| v.iter())
        .map(|x| x.abs())
        .fold(0.0_f64, f64::max);
    assert!(u_max > 0.0, "cantilever must actually deflect");
    // Tip deflects in -y (load direction), a sign control.
    let tip_uy = tip.iter().map(|&i| u[i][1]).fold(0.0_f64, f64::min);
    assert!(tip_uy < 0.0, "tip uy {tip_uy:.3e} m must be negative");

    let tol = 1.0e-9 * u_max;
    for (i, p) in mesh.nodes.iter().enumerate() {
        let mirror = [p[0], p[1], lz - p[2]];
        let j = mesh
            .nodes
            .iter()
            .position(|q| *q == mirror)
            .expect("every node has an exact mirror node");
        assert!(
            (u[i][0] - u[j][0]).abs() <= tol,
            "ux asymmetry at node {i} vs mirror {j}: {} vs {}",
            u[i][0],
            u[j][0]
        );
        assert!(
            (u[i][1] - u[j][1]).abs() <= tol,
            "uy asymmetry at node {i} vs mirror {j}: {} vs {}",
            u[i][1],
            u[j][1]
        );
        assert!(
            (u[i][2] + u[j][2]).abs() <= tol,
            "uz must be odd about z = lz/2 at node {i} vs mirror {j}: {} vs {}",
            u[i][2],
            u[j][2]
        );
    }

    // Element von Mises stress is even under the same reflection.
    let vm_by_id: std::collections::HashMap<usize, f64> = out
        .results
        .element_stresses
        .iter()
        .map(|e| (e.element_id, e.von_mises_pa))
        .collect();
    assert_eq!(vm_by_id.len(), mesh.elements.len());
    let vm_max = vm_by_id.values().copied().fold(0.0_f64, f64::max);
    assert!(vm_max > 0.0);
    let centroid = |elem: &ElementRecord| {
        let mut c = [0.0_f64; 3];
        for &nid in &elem.nodes {
            for (d, cd) in c.iter_mut().enumerate() {
                *cd += mesh.nodes[nid][d] / elem.nodes.len() as f64;
            }
        }
        c
    };
    for elem in &mesh.elements {
        let c = centroid(elem);
        let mirror_c = [c[0], c[1], lz - c[2]];
        let mirror_elem = mesh
            .elements
            .iter()
            .find(|e| centroid(e) == mirror_c)
            .expect("every element has an exact mirror element");
        let (a, b) = (vm_by_id[&elem.id], vm_by_id[&mirror_elem.id]);
        assert!(
            (a - b).abs() <= 1.0e-9 * vm_max,
            "von Mises asymmetry element {} vs mirror {}: {a:.6e} vs {b:.6e} Pa",
            elem.id,
            mirror_elem.id
        );
    }
}

#[test]
fn tri3_face_pressure_resultant_and_moment_are_exact() {
    // Assembly-path surface traction (distinct from the workflow surface
    // integrator in step_mesh.rs): a uniform FacePressureLoad on one
    // tilted Tri3. Nodes (0,0,0), (1,0,0), (0,1,1): edge cross product
    // (1,0,0) x (0,1,1) = (0,-1,1), so area = sqrt(2)/2 and the unit
    // normal is (0,-1,1)/sqrt(2). Per the FacePressureLoad contract a
    // positive pressure acts along that (winding-defined) normal, so at
    // p = 2000 Pa the resultant is exactly p * A * n = (0,-1000,1000) N,
    // split in equal thirds, with moment centroid x resultant about the
    // origin. Arithmetic is exact apart from the division by 3, hence
    // the 1e-9 relative tolerance.
    let mat = load_material("Steel 4340", Some(&materials_dir())).unwrap();
    let sections = SectionConfig {
        shell_thickness_m: Some(0.01),
        ..Default::default()
    };
    let build = |nodes: Vec<[f64; 3]>| {
        let mesh = StructMesh {
            nodes,
            elements: vec![ElementRecord {
                id: 5,
                kind: ElementKind::Tri3,
                nodes: vec![0, 1, 2],
                physical_tag: None,
            }],
            node_sets: Default::default(),
            element_sets: Default::default(),
        };
        assemble_static_system(
            &mesh,
            &mat,
            &sections,
            &[],
            &[],
            &[],
            &[],
            &[FacePressureLoad {
                element_id: 5,
                pressure_pa: 2000.0,
            }],
            None,
            None,
            None,
        )
        .unwrap()
    };

    let nodes = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 1.0]];
    let sys = build(nodes.clone());
    assert_eq!(sys.dof_per_node, 6, "Tri3 mesh carries rotational DOFs");
    let expected_resultant = [0.0, -1000.0, 1000.0];
    let mut resultant = [0.0_f64; 3];
    let mut moment = [0.0_f64; 3];
    for (i, p) in nodes.iter().enumerate() {
        let f = [
            sys.f_global[i * 6],
            sys.f_global[i * 6 + 1],
            sys.f_global[i * 6 + 2],
        ];
        for d in 0..3 {
            resultant[d] += f[d];
            assert!(
                (f[d] - expected_resultant[d] / 3.0).abs() <= 1.0e-9 * 1000.0,
                "node {i} force component {d}: {} vs {}",
                f[d],
                expected_resultant[d] / 3.0
            );
        }
        // Rotational DOFs carry no pressure load.
        for d in 3..6 {
            assert_eq!(sys.f_global[i * 6 + d], 0.0, "node {i} rotational DOF {d}");
        }
        moment[0] += p[1] * f[2] - p[2] * f[1];
        moment[1] += p[2] * f[0] - p[0] * f[2];
        moment[2] += p[0] * f[1] - p[1] * f[0];
    }
    for d in 0..3 {
        assert!(
            (resultant[d] - expected_resultant[d]).abs() <= 1.0e-9 * 1000.0,
            "resultant[{d}] {} vs {}",
            resultant[d],
            expected_resultant[d]
        );
    }
    // Centroid (1/3,1/3,1/3) x (0,-1000,1000) = (2000/3, -1000/3, -1000/3).
    let expected_moment = [2000.0 / 3.0, -1000.0 / 3.0, -1000.0 / 3.0];
    for d in 0..3 {
        assert!(
            (moment[d] - expected_moment[d]).abs() <= 1.0e-9 * 1000.0,
            "moment[{d}] {} vs {}",
            moment[d],
            expected_moment[d]
        );
    }

    // Reversed winding flips the normal and therefore the resultant:
    // the sign convention is pinned, not accidental.
    let reversed = build(vec![nodes[0], nodes[2], nodes[1]]);
    for (d, expected) in expected_resultant.iter().enumerate() {
        let sum: f64 = (0..3).map(|i| reversed.f_global[i * 6 + d]).sum();
        assert!(
            (sum + expected).abs() <= 1.0e-9 * 1000.0,
            "reversed-winding resultant[{d}] {sum} vs {}",
            -expected
        );
    }
}
