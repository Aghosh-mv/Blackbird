// Copyright (c) 2026 Kalpajit Bepary — Project Blackbird (Vayu Dynamics).
// Licensed under the Apache License, Version 2.0 (LICENSE); retain this notice
// and the NOTICE attribution in modified copies.
// SPDX-License-Identifier: Apache-2.0

//! Tet10 (order-2 quadratic tetrahedron) formulation, surface-load weight,
//! and CalculiX C3D10 parity verification tests.

use std::path::PathBuf;
use std::process::Command;

use blackbird_structures::assemble::{ConstraintPreset, PointLoad, SectionConfig};
use blackbird_structures::calculix::render_calculix_deck;
use blackbird_structures::element::{
    isotropic_d_matrix_3d, tet10_recover_gauss_stresses, tet10_stiffness_3d,
    tri6_consistent_nodal_weights,
};
use blackbird_structures::material::{IsotropicElastic, MaterialRecord};
use blackbird_structures::mesh::{ElementKind, ElementRecord, StructMesh};
use blackbird_structures::recover::{
    run_struct_scene_with_material, StructAnalysisKind, StructScene,
};

fn mid(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        0.5 * (a[0] + b[0]),
        0.5 * (a[1] + b[1]),
        0.5 * (a[2] + b[2]),
    ]
}

fn gmsh_tet10_nodes(c0: [f64; 3], c1: [f64; 3], c2: [f64; 3], c3: [f64; 3]) -> [[f64; 3]; 10] {
    [
        c0,
        c1,
        c2,
        c3,
        mid(c0, c1), // 4: (0,1)
        mid(c1, c2), // 5: (1,2)
        mid(c2, c0), // 6: (2,0)
        mid(c0, c3), // 7: (0,3)
        mid(c2, c3), // 8: (2,3) [Gmsh etype=11]
        mid(c1, c3), // 9: (1,3) [Gmsh etype=11]
    ]
}

fn test_steel() -> MaterialRecord {
    MaterialRecord {
        schema_version: "0.1.0".into(),
        name: "steel_parity".into(),
        category: "metal".into(),
        source: "unit test".into(),
        rho_kg_m3: 7850.0,
        elastic: Some(IsotropicElastic {
            e_pa: 200.0e9,
            nu: 0.30,
        }),
        orthotropic_elastic: None,
        strength: None,
        orthotropic_strength: None,
        thermal: None,
        references_k: Some(293.15),
        sn_curve: None,
        weakness: None,
        appearance: None,
    }
}

#[test]
fn tet10_uniform_strain_patch_test() {
    let pts = gmsh_tet10_nodes(
        [0.0, 0.0, 0.0],
        [0.12, 0.01, 0.0],
        [0.02, 0.09, 0.01],
        [0.01, 0.02, 0.08],
    );
    let e_pa = 200.0e9;
    let nu = 0.30;

    let (ke, vol) = tet10_stiffness_3d(pts, e_pa, nu).expect("valid Tet10");
    assert!(vol > 0.0);
    for i in 0..30 {
        for j in 0..30 {
            let scale = ke[i][i].abs().max(ke[j][j].abs()).max(1.0);
            assert!(
                (ke[i][j] - ke[j][i]).abs() / scale < 1e-12,
                "ke[{i}][{j}] asymmetry"
            );
        }
    }

    let eps = [1.2e-4, -0.4e-4, 0.7e-4, 0.5e-4, -0.3e-4, 0.8e-4];
    let mut u30 = [0.0_f64; 30];
    for (a, p) in pts.iter().enumerate() {
        let [x, y, z] = *p;
        u30[a * 3] = eps[0] * x + 0.5 * eps[3] * y + 0.5 * eps[5] * z;
        u30[a * 3 + 1] = 0.5 * eps[3] * x + eps[1] * y + 0.5 * eps[4] * z;
        u30[a * 3 + 2] = 0.5 * eps[5] * x + 0.5 * eps[4] * y + eps[2] * z;
    }

    let d = isotropic_d_matrix_3d(e_pa, nu);
    let mut expected = [0.0_f64; 6];
    for r in 0..6 {
        for c in 0..6 {
            expected[r] += d[r][c] * eps[c];
        }
    }

    let gp_stresses = tet10_recover_gauss_stresses(pts, u30, e_pa, nu).expect("recover");
    for (gp, got) in gp_stresses.iter().enumerate() {
        for k in 0..6 {
            let denom = expected[k].abs().max(1.0);
            let rel = (got[k] - expected[k]).abs() / denom;
            assert!(
                rel < 1e-12,
                "gp {gp} comp {k}: got {} expected {} rel={rel:.3e}",
                got[k],
                expected[k]
            );
        }
    }
}

#[test]
fn tri6_consistent_nodal_weights_preserve_force_and_moment() {
    let p0 = [0.02, 0.01, 0.0];
    let p1 = [0.10, 0.01, 0.0];
    let p2 = [0.04, 0.07, 0.0];
    let nodes = [p0, p1, p2, mid(p0, p1), mid(p1, p2), mid(p2, p0)];

    let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
    let e2 = [p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]];
    let cx = e1[1] * e2[2] - e1[2] * e2[1];
    let cy = e1[2] * e2[0] - e1[0] * e2[2];
    let cz = e1[0] * e2[1] - e1[1] * e2[0];
    let area = 0.5 * (cx * cx + cy * cy + cz * cz).sqrt();
    let traction = 2500.0;

    let weights = tri6_consistent_nodal_weights(area);
    assert_eq!(weights[0], 0.0);
    assert_eq!(weights[1], 0.0);
    assert_eq!(weights[2], 0.0);

    let total_fz: f64 = weights.iter().map(|w| w * traction).sum();
    let expected_fz = area * traction;
    assert!((total_fz - expected_fz).abs() / expected_fz < 1e-14);

    let x_c = (p0[0] + p1[0] + p2[0]) / 3.0;
    let y_c = (p0[1] + p1[1] + p2[1]) / 3.0;
    let mx: f64 = nodes
        .iter()
        .zip(weights.iter())
        .map(|(p, w)| p[1] * (w * traction))
        .sum();
    let my: f64 = nodes
        .iter()
        .zip(weights.iter())
        .map(|(p, w)| -p[0] * (w * traction))
        .sum();
    let exp_mx = y_c * expected_fz;
    let exp_my = -x_c * expected_fz;
    assert!((mx - exp_mx).abs() / exp_mx.abs() < 1e-14);
    assert!((my - exp_my).abs() / exp_my.abs() < 1e-14);
}

#[test]
fn tet10_calculix_c3d10_single_element_parity() {
    let ccx_path = std::env::var("BLACKBIRD_CCX")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("ccx"));
    if Command::new(&ccx_path).arg("-v").output().is_err() {
        eprintln!("skipping tet10_calculix_c3d10_single_element_parity: ccx not available");
        return;
    }

    let pts = gmsh_tet10_nodes(
        [0.0, 0.0, 0.0],
        [0.05, 0.0, 0.0],
        [0.0, 0.04, 0.0],
        [0.0, 0.0, 0.06],
    );
    let mat = test_steel();
    let scene = StructScene {
        schema_version: "0.1.0".into(),
        case_name: "tet10_single_parity".into(),
        seed: 0,
        analysis: StructAnalysisKind::LinearStatic,
        material: mat.name.clone(),
        bar_area_m2: 1.0e-4,
        sections: SectionConfig::default(),
        mesh: StructMesh {
            nodes: pts.to_vec(),
            elements: vec![ElementRecord {
                id: 0,
                kind: ElementKind::Tet10,
                nodes: (0..10).collect(),
                physical_tag: None,
            }],
            node_sets: Default::default(),
            element_sets: Default::default(),
        },
        dirichlet_bcs: Vec::new(),
        constraint_presets: vec![ConstraintPreset::Fixed {
            nodes: vec![0, 1, 2, 4, 5, 6],
        }],
        point_loads: vec![PointLoad {
            node: 3,
            force: [120.0, -80.0, 200.0],
            moment: [0.0, 0.0, 0.0],
        }],
        beam_loads: Vec::new(),
        face_pressures: Vec::new(),
        aero_field: None,
        gravity_mps2: None,
        centrifugal: None,
    };

    let bb = run_struct_scene_with_material(&scene, &mat).expect("Blackbird Tet10 solve");
    let deck = render_calculix_deck(&scene, &mat).expect("CalculiX C3D10 export");
    assert!(deck.contains("*ELEMENT, TYPE=C3D10, ELSET=TET10S"));
    // Verify mid-edges 8 and 9 were swapped for C3D10 (1-indexed: ..., 10, 9)
    assert!(
        deck.contains("1, 1, 2, 3, 4, 5, 6, 7, 8, 10, 9"),
        "expected Gmsh->C3D10 permutation in deck:\n{deck}"
    );

    let dir = std::env::temp_dir().join("bb_tet10_parity");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let inp = dir.join("job.inp");
    std::fs::write(&inp, &deck).unwrap();

    let status = Command::new(&ccx_path)
        .current_dir(&dir)
        .args(["-i", "job"])
        .output()
        .expect("run ccx");
    assert!(
        status.status.success(),
        "ccx failed:\n{}\n{}",
        String::from_utf8_lossy(&status.stdout),
        String::from_utf8_lossy(&status.stderr)
    );

    let dat = std::fs::read_to_string(dir.join("job.dat")).expect("read job.dat");
    let mut in_disp = false;
    let mut ccx_max_u = 0.0_f64;
    let mut ccx_u3 = [0.0_f64; 3];
    for line in dat.lines() {
        let t = line.trim();
        if t.starts_with("displacements") {
            in_disp = true;
            continue;
        }
        if t.is_empty() && in_disp && ccx_max_u > 0.0 {
            break;
        }
        if in_disp {
            let parts: Vec<&str> = t.split_whitespace().collect();
            if parts.len() == 4 {
                if let (Ok(id), Ok(ux), Ok(uy), Ok(uz)) = (
                    parts[0].parse::<usize>(),
                    parts[1].parse::<f64>(),
                    parts[2].parse::<f64>(),
                    parts[3].parse::<f64>(),
                ) {
                    let mag = (ux * ux + uy * uy + uz * uz).sqrt();
                    ccx_max_u = ccx_max_u.max(mag);
                    if id == 4 {
                        ccx_u3 = [ux, uy, uz];
                    }
                }
            }
        }
    }
    let bb_u3 = bb.results.nodal_displacements_m[3];
    let bb_max_u = bb.results.max_displacement_m;
    let rel_max = (bb_max_u - ccx_max_u).abs() / ccx_max_u.max(1e-30);
    let diff3 = ((bb_u3[0] - ccx_u3[0]).powi(2)
        + (bb_u3[1] - ccx_u3[1]).powi(2)
        + (bb_u3[2] - ccx_u3[2]).powi(2))
    .sqrt();
    let mag3 = (ccx_u3[0].powi(2) + ccx_u3[1].powi(2) + ccx_u3[2].powi(2)).sqrt();
    let rel_u3 = diff3 / mag3.max(1e-30);
    println!(
        "Tet10 vs CalculiX C3D10 single-element parity: bb_max_u={bb_max_u:.8e} ccx_max_u={ccx_max_u:.8e} rel_max={rel_max:.3e} rel_u3={rel_u3:.3e}"
    );
    assert!(rel_max < 1e-6, "rel_max={rel_max:.3e}");
    assert!(rel_u3 < 1e-6, "rel_u3={rel_u3:.3e}");
}
