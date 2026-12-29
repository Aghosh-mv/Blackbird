// Copyright (c) 2026 Kalpajit Bepary — Project Blackbird (Vayu Dynamics).
// Licensed under the Apache License, Version 2.0 (LICENSE); retain this notice
// and the NOTICE attribution in modified copies.
// SPDX-License-Identifier: Apache-2.0

//! Structures preflight checker: stops invalid meshes, unknown materials,
//! missing sections, unsupported elements, contradictory boundary conditions,
//! required support/load surfaces missing from the structure (empty presets,
//! BC or point-load nodes no element references),
//! unconstrained rigid-body modes, and loading that cannot act (cancelling
//! at every node, or applied entirely to constrained DOFs) before any solve
//! runs. This is the gate every direct scene entry point funnels through
//! (`run_struct_scene`, and through it the CLI and the solvers bridge), so
//! the §9.5 meaningful-loading checks apply there exactly as in the CAD
//! workflow, not only in `run_structural_workflow`.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use blackbird_core::{PreflightIssue, PreflightReport};

use crate::assemble::{
    body_force_contributions, element_by_id, expand_constraint_presets, mesh_dof_per_node,
    ConstraintPreset,
};
use crate::material::{load_material, MaterialError, MaterialRecord};
use crate::mesh::ElementKind;
use crate::recover::StructScene;

/// Rank tolerance for the rigid-body-mode matrix (columns are normalised to a
/// peak of 1 first, so this is a relative tolerance).
const RANK_TOL: f64 = 1e-9;

/// Rank of a `rows x 6` matrix by Gaussian elimination with partial pivoting.
fn rigid_mode_rank(rows: &[[f64; 6]]) -> usize {
    let mut m: Vec<[f64; 6]> = rows.to_vec();
    let n_rows = m.len();
    let mut rank = 0;
    for col in 0..6 {
        if rank >= n_rows {
            break;
        }
        let (pivot, best) =
            (rank..n_rows)
                .map(|r| (r, m[r][col].abs()))
                .fold(
                    (rank, 0.0_f64),
                    |acc, item| if item.1 > acc.1 { item } else { acc },
                );
        if best <= RANK_TOL {
            continue;
        }
        m.swap(rank, pivot);
        let pv = m[rank][col];
        let pivot_row = m[rank];
        for row in m.iter_mut().skip(rank + 1) {
            let f = row[col] / pv;
            if f != 0.0 {
                for (dst, src) in row.iter_mut().zip(pivot_row.iter()).skip(col) {
                    *dst -= f * src;
                }
            }
        }
        rank += 1;
    }
    rank
}

/// Nodal values of the six rigid-body modes (three translations, then rotations
/// about x, y and z) about the mesh centroid. A row is one nodal DOF; a column
/// is one rigid-body mode. Collinear or planar meshes make some columns zero,
/// so the number of *representable* rigid modes is `rigid_mode_rank(all_rows)`,
/// not always 6.
fn rigid_mode_matrix(nodes: &[[f64; 3]], dof_per_node: usize) -> Vec<[f64; 6]> {
    let n = nodes.len().max(1) as f64;
    let c = [
        nodes.iter().map(|p| p[0]).sum::<f64>() / n,
        nodes.iter().map(|p| p[1]).sum::<f64>() / n,
        nodes.iter().map(|p| p[2]).sum::<f64>() / n,
    ];
    let mut a = vec![[0.0_f64; 6]; nodes.len() * dof_per_node];
    for (i, node) in nodes.iter().enumerate() {
        let r = [node[0] - c[0], node[1] - c[1], node[2] - c[2]];
        for d in 0..dof_per_node {
            let row = i * dof_per_node + d;
            if d < 3 {
                a[row][d] = 1.0;
                // Rotation about x: e_x x r = (0, -r_z, r_y); about y: (r_z, 0, -r_x);
                // about z: (-r_y, r_x, 0). Column 3+k is rotation about axis k.
                match d {
                    0 => {
                        a[row][4] = r[2];
                        a[row][5] = -r[1];
                    }
                    1 => {
                        a[row][3] = -r[2];
                        a[row][5] = r[0];
                    }
                    _ => {
                        a[row][3] = r[1];
                        a[row][4] = -r[0];
                    }
                }
            } else if d < 6 {
                a[row][d] = 1.0;
            }
        }
    }
    // Normalise each mode so the rank test is independent of mesh size.
    for k in 0..6 {
        let peak = a.iter().map(|row| row[k].abs()).fold(0.0_f64, f64::max);
        if peak > 0.0 {
            for row in &mut a {
                row[k] /= peak;
            }
        }
    }
    a
}

/// Material blockers for one already-resolved record. Missing and
/// invalid are different codes with different fixes: an absent elastic
/// block is `missing_material_property`, a present-but-invalid one is
/// `invalid_material_property` (previously both were coded missing, and
/// the strength branch was unreachable because load validated every
/// block globally — slice 48 §3.3).
fn material_blockers(mat: &MaterialRecord) -> Vec<PreflightIssue> {
    let mut blockers = Vec::new();
    if let Err(err) = mat.require_isotropic_elastic() {
        let (code, remedy) = match err {
            MaterialError::MissingProperty { .. } => (
                "missing_material_property",
                "provide an isotropic elastic material",
            ),
            _ => (
                "invalid_material_property",
                "the linear-static solve needs a valid isotropic elastic block \
                 (elastic.e_pa, elastic.nu)",
            ),
        };
        blockers.push(PreflightIssue {
            code: code.to_string(),
            message: format!("{err}; {remedy}"),
        });
    }
    // Results always carry a yield factor of safety when a strength
    // block is present, so a present-but-invalid block is a blocker
    // here, not a negative FoS after the solve. Absent strength stays
    // absent (FoS reported as None).
    if mat.strength.is_some() {
        if let Err(err) = mat.require_strength() {
            blockers.push(PreflightIssue {
                code: "invalid_material_property".to_string(),
                message: format!(
                    "{err}; strength is present but invalid, so no safety factor \
                     can be reported from it — fix the strength block or remove it"
                ),
            });
        }
    }
    blockers
}

pub fn preflight_struct_scene(
    scene: &StructScene,
    materials_dir: Option<&Path>,
) -> PreflightReport {
    // Alias-tolerant boundary: `scene.material` may be a file stem or
    // normalised alias; the record it resolves to is what is checked.
    let (material_blockers, rho_kg_m3) = match load_material(&scene.material, materials_dir) {
        Ok(mat) => (material_blockers(&mat), Some(mat.rho_kg_m3)),
        // Unknown name and unreadable/invalid file are different
        // problems with different fixes; do not code both missing.
        Err(err @ MaterialError::NotFound { .. }) => (
            vec![PreflightIssue {
                code: "missing_material".to_string(),
                message: format!("{err}; choose a valid material from materials/"),
            }],
            None,
        ),
        Err(err) => (
            vec![PreflightIssue {
                code: "invalid_material".to_string(),
                message: format!(
                    "{err}; fix the material record for '{}' in materials/",
                    scene.material
                ),
            }],
            None,
        ),
    };
    preflight_inner(scene, material_blockers, rho_kg_m3)
}

/// Preflight against a caller-supplied record: the single-record path.
/// No material file is read. The scene must name the record by its
/// canonical name exactly — an alias here would let provenance describe
/// a different record than the solve, so it is refused by name; resolve
/// aliases at the boundary (`load_material`) and construct the scene
/// with `record.name`.
pub fn preflight_struct_scene_with_material(
    scene: &StructScene,
    mat: &MaterialRecord,
) -> PreflightReport {
    let mut blockers = Vec::new();
    if scene.material != mat.name {
        blockers.push(PreflightIssue {
            code: "material_name_mismatch".to_string(),
            message: format!(
                "scene material '{}' does not match supplied material record '{}'; \
                 pass the record resolved for the scene material under its canonical \
                 name, or reload by the scene material name",
                scene.material, mat.name
            ),
        });
    }
    blockers.extend(material_blockers(mat));
    preflight_inner(scene, blockers, Some(mat.rho_kg_m3))
}

fn preflight_inner(
    scene: &StructScene,
    material_blockers: Vec<PreflightIssue>,
    rho_kg_m3: Option<f64>,
) -> PreflightReport {
    let mut blockers = Vec::new();
    let warnings = Vec::new();

    let mesh_rep = scene.mesh.validate();
    if !mesh_rep.valid {
        blockers.push(PreflightIssue {
            code: "invalid_mesh".to_string(),
            message: format!(
                "mesh validation failed ({}); fix or regenerate the mesh before running",
                mesh_rep.errors.join("; ")
            ),
        });
    }

    blockers.extend(material_blockers);

    let dof_per_node = mesh_dof_per_node(&scene.mesh);

    if scene
        .mesh
        .elements
        .iter()
        .any(|e| e.kind == ElementKind::Quad4)
    {
        blockers.push(PreflightIssue {
            code: "unsupported_element".to_string(),
            message: "Quad4 elements are not assembled; use Tri3 shells, Tet4 or Hex8 solids"
                .to_string(),
        });
    }

    // PLAN_55_60 §4.3: a required fixed/loaded surface that is missing
    // from the structure is a preflight blocker, not a mesh-quality
    // warning. A node no element references carries no stiffness, so a
    // BC or point load on it constrains/loads nothing — yet three
    // non-collinear isolated fixed nodes span every rigid-body mode on
    // paper and pass the rank check below while the real structure is
    // free. Referenced means named by some element's node list (the
    // quality report's definition); malformed/unsupported elements are
    // already blockers above, so their references need no second code.
    // Merely having unreferenced nodes in the mesh stays warning-only.
    let mut referenced_nodes = vec![false; scene.mesh.nodes.len()];
    for el in &scene.mesh.elements {
        for &nid in &el.nodes {
            if let Some(referenced) = referenced_nodes.get_mut(nid) {
                *referenced = true;
            }
        }
    }
    let node_not_in_structure =
        |node: usize| node < scene.mesh.nodes.len() && !referenced_nodes[node];

    // Boundary-condition indices and preset axes must make sense before assembly.
    for (idx, bc) in scene.dirichlet_bcs.iter().enumerate() {
        if node_not_in_structure(bc.node) {
            blockers.push(PreflightIssue {
                code: "bc_node_not_in_structure".to_string(),
                message: format!(
                    "dirichlet_bcs[{idx}] constrains node {}, which no element references; \
                     the required support surface is missing from the structure — fix the \
                     node index or regenerate the mesh so the support face is meshed",
                    bc.node
                ),
            });
        }
        if bc.node >= scene.mesh.nodes.len() {
            blockers.push(PreflightIssue {
                code: "bc_node_out_of_range".to_string(),
                message: format!(
                    "dirichlet_bcs[{idx}] references node {} but the mesh has {} nodes; fix the node index",
                    bc.node,
                    scene.mesh.nodes.len()
                ),
            });
        } else if bc.dof >= dof_per_node {
            blockers.push(PreflightIssue {
                code: "bc_dof_out_of_range".to_string(),
                message: format!(
                    "dirichlet_bcs[{idx}] uses local DOF {} but this mesh has {dof_per_node} DOFs per node; use 0..={}",
                    bc.dof,
                    dof_per_node - 1
                ),
            });
        }
        if !bc.value.is_finite() {
            blockers.push(PreflightIssue {
                code: "bc_value_not_finite".to_string(),
                message: format!("dirichlet_bcs[{idx}].value = {} is not finite", bc.value),
            });
        }
    }
    for (idx, preset) in scene.constraint_presets.iter().enumerate() {
        // An empty preset is a required support surface that resolved
        // to zero nodes; dropping it silently would solve a different
        // setup than the one specified, even if other constraints
        // restrain every rigid-body mode.
        let (preset_kind, preset_nodes) = match preset {
            ConstraintPreset::Fixed { nodes } => ("fixed", nodes),
            ConstraintPreset::Pinned { nodes } => ("pinned", nodes),
            ConstraintPreset::Symmetry { nodes, .. } => ("symmetry", nodes),
        };
        if preset_nodes.is_empty() {
            blockers.push(PreflightIssue {
                code: "empty_constraint_preset".to_string(),
                message: format!(
                    "constraint_presets[{idx}] ({preset_kind}) names no nodes; the required \
                     support surface is missing — resolve it to meshed surface nodes or \
                     remove the preset"
                ),
            });
        } else if let Some(&bad) = preset_nodes.iter().find(|&&n| node_not_in_structure(n)) {
            blockers.push(PreflightIssue {
                code: "bc_node_not_in_structure".to_string(),
                message: format!(
                    "constraint_presets[{idx}] ({preset_kind}) constrains node {bad}, which \
                     no element references; the required support surface is missing from \
                     the structure — fix the node index or regenerate the mesh so the \
                     support face is meshed"
                ),
            });
        }
        if let ConstraintPreset::Symmetry { nodes, axis } = preset {
            if *axis > 2 {
                blockers.push(PreflightIssue {
                    code: "bad_symmetry_axis".to_string(),
                    message: format!(
                        "constraint_presets[{idx}] symmetry axis = {axis}; use 0 (x), 1 (y) or 2 (z)"
                    ),
                });
            }
            if let Some(&bad) = nodes.iter().find(|&&n| n >= scene.mesh.nodes.len()) {
                blockers.push(PreflightIssue {
                    code: "bc_node_out_of_range".to_string(),
                    message: format!(
                        "constraint_presets[{idx}] references node {bad} but the mesh has {} nodes",
                        scene.mesh.nodes.len()
                    ),
                });
            }
        } else if let ConstraintPreset::Fixed { nodes } | ConstraintPreset::Pinned { nodes } =
            preset
        {
            if let Some(&bad) = nodes.iter().find(|&&n| n >= scene.mesh.nodes.len()) {
                blockers.push(PreflightIssue {
                    code: "bc_node_out_of_range".to_string(),
                    message: format!(
                        "constraint_presets[{idx}] references node {bad} but the mesh has {} nodes",
                        scene.mesh.nodes.len()
                    ),
                });
            }
        }
    }

    let mut all_bcs = scene.dirichlet_bcs.clone();
    // Expand per preset: a bad symmetry axis is already named above as the
    // `bad_symmetry_axis` blocker, so skip just that preset here instead of
    // dropping the valid presets from the checks below (or clamping it).
    for preset in &scene.constraint_presets {
        if let Ok(bcs) = expand_constraint_presets(std::slice::from_ref(preset), dof_per_node) {
            all_bcs.extend(bcs);
        }
    }

    // Two conditions on the same (node, DOF) with different values are
    // contradictory; the solver would apply them in arbitrary order.
    let mut prescribed: HashMap<(usize, usize), f64> = HashMap::new();
    let mut conflict = None;
    for bc in &all_bcs {
        if bc.node >= scene.mesh.nodes.len() || bc.dof >= dof_per_node {
            continue;
        }
        match prescribed.get(&(bc.node, bc.dof)) {
            Some(&prev) if prev != bc.value => {
                conflict = Some((bc.node, bc.dof, prev, bc.value));
                break;
            }
            Some(_) => {}
            None => {
                prescribed.insert((bc.node, bc.dof), bc.value);
            }
        }
    }
    if let Some((node, dof, first, second)) = conflict {
        blockers.push(PreflightIssue {
            code: "conflicting_bc".to_string(),
            message: format!(
                "node {node} DOF {dof} is prescribed both {first} and {second}; keep one value"
            ),
        });
    }

    if all_bcs.is_empty() {
        blockers.push(PreflightIssue {
            code: "unconstrained_structure".to_string(),
            message: "no Dirichlet boundary conditions or constraint presets specified; constrain rigid-body modes before solving".to_string(),
        });
    } else {
        // Rigid-body check: build the six rigid-body mode shapes on the mesh
        // DOFs, project them onto the constrained DOFs, and compare ranks.
        // rank(constrained) == rank(all) means every rigid-body motion the
        // mesh can represent is restrained; a lower constrained rank leaves a
        // free mode.
        let modes = rigid_mode_matrix(&scene.mesh.nodes, dof_per_node);
        let rank_all = rigid_mode_rank(&modes);
        let constrained_rows: Vec<[f64; 6]> = all_bcs
            .iter()
            .filter(|bc| bc.node < scene.mesh.nodes.len() && bc.dof < dof_per_node)
            .map(|bc| modes[bc.node * dof_per_node + bc.dof])
            .collect();
        let rank_constrained = rigid_mode_rank(&constrained_rows);
        if rank_constrained < rank_all {
            blockers.push(PreflightIssue {
                code: "insufficient_constraints".to_string(),
                message: format!(
                    "the constraints restrain {rank_constrained} of the {rank_all} rigid-body \
                     modes this mesh can represent, so a rigid-body motion is still free; \
                     add supports (fixed/pinned) until every translation and rotation is held"
                ),
            });
        }
    }

    // Load targets and values must make sense before assembly, so that
    // `struct validate` and `struct run` agree: every check below mirrors a
    // refusal (or a former silent drop) in assemble_static_system.
    for (idx, load) in scene.point_loads.iter().enumerate() {
        if node_not_in_structure(load.node) {
            blockers.push(PreflightIssue {
                code: "load_node_not_in_structure".to_string(),
                message: format!(
                    "point_loads[{idx}] loads node {}, which no element references; the \
                     required loaded surface is missing from the structure — fix the node \
                     index or regenerate the mesh so the loaded face is meshed",
                    load.node
                ),
            });
        }
        if load.node >= scene.mesh.nodes.len() {
            blockers.push(PreflightIssue {
                code: "load_node_out_of_range".to_string(),
                message: format!(
                    "point_loads[{idx}] references node {} but the mesh has {} nodes; fix the node index",
                    load.node,
                    scene.mesh.nodes.len()
                ),
            });
        }
        if !load
            .force
            .iter()
            .chain(load.moment.iter())
            .all(|v| v.is_finite())
        {
            blockers.push(PreflightIssue {
                code: "load_not_finite".to_string(),
                message: format!(
                    "point_loads[{idx}] force {:?} moment {:?} must be finite",
                    load.force, load.moment
                ),
            });
        }
        if dof_per_node != 6 && load.moment.iter().any(|m| *m != 0.0) {
            blockers.push(PreflightIssue {
                code: "load_moment_without_rotational_dofs".to_string(),
                message: format!(
                    "point_loads[{idx}] carries moment {:?} but this mesh has {dof_per_node} \
                     DOFs per node (no rotational DOFs); use Beam2/Tri3 elements or drop the moment",
                    load.moment
                ),
            });
        }
    }
    for (idx, bl) in scene.beam_loads.iter().enumerate() {
        match element_by_id(&scene.mesh, bl.element_id) {
            Err(_) => blockers.push(PreflightIssue {
                code: "load_element_unknown".to_string(),
                message: format!(
                    "beam_loads[{idx}] names element id {} but no element has that id \
                     (loads name elements by id, not by position)",
                    bl.element_id
                ),
            }),
            Ok(elem) if elem.kind != ElementKind::Beam2 => blockers.push(PreflightIssue {
                code: "load_on_wrong_element".to_string(),
                message: format!(
                    "beam_loads[{idx}] targets element {}, which is {:?}, not a Beam2 element",
                    bl.element_id, elem.kind
                ),
            }),
            Ok(_) => {}
        }
        if !bl.force_per_m.iter().all(|v| v.is_finite()) {
            blockers.push(PreflightIssue {
                code: "load_not_finite".to_string(),
                message: format!(
                    "beam_loads[{idx}].force_per_m {:?} must be finite",
                    bl.force_per_m
                ),
            });
        }
    }
    for (idx, fp) in scene.face_pressures.iter().enumerate() {
        match element_by_id(&scene.mesh, fp.element_id) {
            Err(_) => blockers.push(PreflightIssue {
                code: "load_element_unknown".to_string(),
                message: format!(
                    "face_pressures[{idx}] names element id {} but no element has that id \
                     (loads name elements by id, not by position)",
                    fp.element_id
                ),
            }),
            Ok(elem) if elem.kind != ElementKind::Tri3 => blockers.push(PreflightIssue {
                code: "load_on_wrong_element".to_string(),
                message: format!(
                    "face_pressures[{idx}] targets element {}, which is {:?}, not a Tri3 element; \
                     the pressure would be dropped",
                    fp.element_id, elem.kind
                ),
            }),
            Ok(_) => {}
        }
        if !fp.pressure_pa.is_finite() {
            blockers.push(PreflightIssue {
                code: "load_not_finite".to_string(),
                message: format!(
                    "face_pressures[{idx}].pressure_pa = {} must be finite",
                    fp.pressure_pa
                ),
            });
        }
    }
    if let Some(g) = scene.gravity_mps2 {
        if !g.iter().all(|v| v.is_finite()) {
            blockers.push(PreflightIssue {
                code: "load_not_finite".to_string(),
                message: format!("gravity_mps2 {g:?} must be finite"),
            });
        }
    }
    if let Some(cent) = &scene.centrifugal {
        if !cent
            .omega_rad_s
            .iter()
            .chain(cent.origin_m.iter())
            .all(|v| v.is_finite())
        {
            blockers.push(PreflightIssue {
                code: "load_not_finite".to_string(),
                message: format!(
                    "centrifugal omega_rad_s {:?} origin_m {:?} must be finite",
                    cent.omega_rad_s, cent.origin_m
                ),
            });
        }
    }
    if let Some(aero) = &scene.aero_field {
        if aero.points.is_empty() {
            blockers.push(PreflightIssue {
                code: "aero_field_empty".to_string(),
                message: "aero_field is present but carries no points, so it would apply zero \
                          pressure to every shell; drop the field or supply its mapped pressures"
                    .to_string(),
            });
        } else if let Some(bad) = aero.points.iter().position(|pt| {
            !pt.pressure_pa.is_finite() || !pt.position_m.iter().all(|c| c.is_finite())
        }) {
            blockers.push(PreflightIssue {
                code: "load_not_finite".to_string(),
                message: format!(
                    "aero_field point {bad} is not finite (position {:?}, pressure {} Pa)",
                    aero.points[bad].position_m, aero.points[bad].pressure_pa
                ),
            });
        }
        if !scene
            .mesh
            .elements
            .iter()
            .any(|e| e.kind == ElementKind::Tri3)
        {
            blockers.push(PreflightIssue {
                code: "aero_field_no_shells".to_string(),
                message: format!(
                    "aero_field maps onto Tri3 shell elements, but this mesh has no Tri3 \
                     elements ({} element(s) of other kinds); the pressure would be dropped",
                    scene.mesh.elements.len()
                ),
            });
        }
    }

    // Presence is not a load: a zero force, zero gravity or zero pressure
    // used to satisfy this check and produce a completed all-zero result.
    let has_effective_load = scene
        .point_loads
        .iter()
        .any(|l| l.force.iter().chain(l.moment.iter()).any(|v| *v != 0.0))
        || scene
            .beam_loads
            .iter()
            .any(|l| l.force_per_m.iter().any(|v| *v != 0.0))
        || scene.face_pressures.iter().any(|l| l.pressure_pa != 0.0)
        || scene
            .aero_field
            .as_ref()
            .is_some_and(|a| a.points.iter().any(|pt| pt.pressure_pa != 0.0))
        || scene
            .gravity_mps2
            .is_some_and(|g| g.iter().any(|v| *v != 0.0))
        || scene
            .centrifugal
            .as_ref()
            .is_some_and(|c| c.omega_rad_s.iter().any(|v| *v != 0.0));
    if !has_effective_load && all_bcs.iter().all(|b| b.value == 0.0) {
        blockers.push(PreflightIssue {
            code: "no_loads_or_prescribed_displacements".to_string(),
            message: "scene has no non-zero load and no non-zero prescribed displacement; \
                      add a load or prescribed BC (a zero force/gravity/pressure is not a load)"
                .to_string(),
        });
    }

    // §9.5 meaningful loading, direct-scene form: a non-zero load that
    // cannot act on any free DOF produces a trivial zero field with
    // balanced reactions. That happens when point loads cancel at every
    // DOF (+100 N and -100 N on one node) or when every load component
    // lands on a constrained DOF (load face == fixed face). Partial
    // overlap is legitimate: any aggregated load component on a free DOF
    // can act, and a non-zero prescribed displacement drives a real field
    // even when the loads themselves sit on constrained DOFs.
    // Every load kind is aggregated with the exact equivalent nodal
    // loads assembly applies (body forces through the shared
    // `body_force_contributions` helper), so this gate only refuses
    // what it can prove cannot act; malformed/unknown targets keep the
    // conservative escape.
    if has_effective_load && all_bcs.iter().all(|b| b.value == 0.0) {
        const CANCELLATION_REL_TOL: f64 = 1.0e-9;
        let constrained: HashSet<(usize, usize)> = all_bcs
            .iter()
            .filter(|bc| bc.node < scene.mesh.nodes.len() && bc.dof < dof_per_node)
            .map(|bc| (bc.node, bc.dof))
            .collect();
        let is_free = |node: usize, dof: usize| {
            node < scene.mesh.nodes.len()
                && dof < dof_per_node
                && !constrained.contains(&(node, dof))
        };

        // Point, beam, face, aero and body loads are aggregated per DOF
        // using the exact equivalent nodal loads assembly applies, so
        // direction blindness and cross-kind cancellation are both seen;
        // unknown/malformed targets keep the conservative escape.
        let mut aggregated: HashMap<(usize, usize), f64> = HashMap::new();
        let mut raw = 0.0_f64;
        let mut unknown_can_act = false;
        let mut body_can_act = false;
        let add = |aggregated: &mut HashMap<(usize, usize), f64>,
                   raw: &mut f64,
                   node: usize,
                   dof: usize,
                   value: f64| {
            *raw += value.abs();
            *aggregated.entry((node, dof)).or_insert(0.0) += value;
        };
        for load in &scene.point_loads {
            if load.node >= scene.mesh.nodes.len() {
                if load
                    .force
                    .iter()
                    .chain(load.moment.iter())
                    .any(|v| *v != 0.0)
                {
                    unknown_can_act = true;
                }
                continue;
            }
            for d in 0..3 {
                add(&mut aggregated, &mut raw, load.node, d, load.force[d]);
                if dof_per_node == 6 {
                    add(&mut aggregated, &mut raw, load.node, 3 + d, load.moment[d]);
                }
            }
        }
        let elem_coords = |elem: &crate::mesh::ElementRecord,
                           count: usize|
         -> Option<Vec<[f64; 3]>> {
            if elem.nodes.len() != count || elem.nodes.iter().any(|&n| n >= scene.mesh.nodes.len())
            {
                return None;
            }
            let coords: Vec<[f64; 3]> = elem.nodes.iter().map(|&n| scene.mesh.nodes[n]).collect();
            coords
                .iter()
                .flatten()
                .all(|v| v.is_finite())
                .then_some(coords)
        };
        for bl in &scene.beam_loads {
            if bl.force_per_m.iter().all(|v| *v == 0.0) {
                continue;
            }
            match element_by_id(&scene.mesh, bl.element_id) {
                Ok(elem) if elem.kind == ElementKind::Beam2 => {
                    match elem_coords(elem, 2) {
                        Some(p) => {
                            // Consistent nodal load: q*L/2 per end, end
                            // moments +/-(L/12)(d x q), d = p1 - p0. Axial
                            // q therefore produces no moments.
                            let d = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
                            let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                            let q = bl.force_per_m;
                            let cross = [
                                d[1] * q[2] - d[2] * q[1],
                                d[2] * q[0] - d[0] * q[2],
                                d[0] * q[1] - d[1] * q[0],
                            ];
                            for (i, &node) in elem.nodes.iter().enumerate() {
                                for a in 0..3 {
                                    add(&mut aggregated, &mut raw, node, a, q[a] * len / 2.0);
                                    if dof_per_node == 6 {
                                        let sign = if i == 0 { 1.0 } else { -1.0 };
                                        add(
                                            &mut aggregated,
                                            &mut raw,
                                            node,
                                            3 + a,
                                            sign * len / 12.0 * cross[a],
                                        );
                                    }
                                }
                            }
                        }
                        None => unknown_can_act = true,
                    }
                }
                _ => unknown_can_act = true,
            }
        }
        // Pressure nodal load: p * 0.5 * cross(v01, v02) / 3 per vertex
        // (assemble::apply_tri3_pressure), along the face normal only.
        let add_tri3_pressure = |aggregated: &mut HashMap<(usize, usize), f64>,
                                 raw: &mut f64,
                                 elem: &crate::mesh::ElementRecord,
                                 pressure_pa: f64|
         -> bool {
            let Some(p) = elem_coords(elem, 3) else {
                return false;
            };
            let v01 = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
            let v02 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
            let n = [
                v01[1] * v02[2] - v01[2] * v02[1],
                v01[2] * v02[0] - v01[0] * v02[2],
                v01[0] * v02[1] - v01[1] * v02[0],
            ];
            for &node in &elem.nodes {
                for (a, na) in n.iter().enumerate() {
                    add(aggregated, raw, node, a, pressure_pa * 0.5 * na / 3.0);
                }
            }
            true
        };
        for fp in &scene.face_pressures {
            if fp.pressure_pa == 0.0 {
                continue;
            }
            match element_by_id(&scene.mesh, fp.element_id) {
                Ok(elem) if elem.kind == ElementKind::Tri3 => {
                    if !add_tri3_pressure(&mut aggregated, &mut raw, elem, fp.pressure_pa) {
                        unknown_can_act = true;
                    }
                }
                _ => unknown_can_act = true,
            }
        }
        if let Some(aero) = &scene.aero_field {
            if aero.points.iter().any(|pt| pt.pressure_pa != 0.0) {
                let shells: Vec<&crate::mesh::ElementRecord> = scene
                    .mesh
                    .elements
                    .iter()
                    .filter(|e| e.kind == ElementKind::Tri3)
                    .collect();
                if shells.is_empty() {
                    unknown_can_act = true;
                }
                // Assembly maps each shell to its nearest aero point;
                // mirror that so a zero-pressure shell contributes zero.
                for elem in shells {
                    let Some(p) = elem_coords(elem, 3) else {
                        unknown_can_act = true;
                        continue;
                    };
                    let mut c = [0.0; 3];
                    for point in &p {
                        for (a, ca) in c.iter_mut().enumerate() {
                            *ca += point[a] / 3.0;
                        }
                    }
                    let nearest = aero.points.iter().min_by(|a, b| {
                        let dist = |pt: &crate::assemble::AeroPressurePoint| {
                            (0..3)
                                .map(|a| (pt.position_m[a] - c[a]).powi(2))
                                .sum::<f64>()
                        };
                        dist(a).total_cmp(&dist(b))
                    });
                    if let Some(pt) = nearest {
                        if pt.pressure_pa != 0.0
                            && !add_tri3_pressure(&mut aggregated, &mut raw, elem, pt.pressure_pa)
                        {
                            unknown_can_act = true;
                        }
                    }
                }
            }
        }
        // Body forces: exact per-element-node contributions from the
        // shared assembly helper, aggregated with every other load, so
        // gravity/centrifugal cancelled per node by point/beam/pressure
        // loads refuse instead of passing to a trivial zero field. If
        // the contributions cannot be derived (missing/invalid material,
        // malformed geometry, missing section, unsupported element) the
        // conservative escape stays: that cause is already reported by
        // its own blocker, and this gate must not invent a second one.
        let body_present = scene
            .gravity_mps2
            .is_some_and(|g| g.iter().any(|v| *v != 0.0))
            || scene
                .centrifugal
                .as_ref()
                .is_some_and(|c| c.omega_rad_s.iter().any(|v| *v != 0.0));
        if body_present {
            let contributions = rho_kg_m3.and_then(|rho| {
                body_force_contributions(
                    &scene.mesh,
                    rho,
                    &scene.effective_sections(),
                    scene.gravity_mps2,
                    scene.centrifugal.as_ref(),
                )
                .ok()
            });
            match contributions {
                Some(contributions) => {
                    for (node, force) in contributions {
                        for (d, value) in force.iter().enumerate() {
                            add(&mut aggregated, &mut raw, node, d, *value);
                        }
                    }
                }
                None => body_can_act = true,
            }
        }

        let aggregated_total: f64 = aggregated.values().map(|v| v.abs()).sum();
        let aggregated_free: f64 = aggregated
            .iter()
            .filter(|((node, dof), _)| is_free(*node, *dof))
            .map(|(_, v)| v.abs())
            .sum();
        let can_act = unknown_can_act
            || body_can_act
            || (raw > 0.0 && aggregated_free > CANCELLATION_REL_TOL * raw);
        if !can_act {
            if raw > 0.0 && aggregated_total <= CANCELLATION_REL_TOL * raw {
                blockers.push(PreflightIssue {
                    code: "loads_cancel_at_every_node".to_string(),
                    message: format!(
                        "loads cancel at every DOF: aggregated load \
                         {aggregated_total:.6e} is within {CANCELLATION_REL_TOL:.0e} of \
                         the summed load magnitudes {raw:.6e}, so the solve would be a \
                         trivial zero field; remove the cancelling load or move it to \
                         another node"
                    ),
                });
            } else {
                blockers.push(PreflightIssue {
                    code: "load_on_constrained_dofs".to_string(),
                    message: format!(
                        "no load can act on a free DOF: aggregated free-DOF load \
                         {aggregated_free:.6e} of {raw:.6e} summed magnitudes, and \
                         so the loading is absorbed \
                         by the supports and the displacement/stress field would be zero; \
                         move the load off the constrained nodes/DOFs or release a support \
                         (partial overlap is fine: part of the load on free DOFs can act)"
                    ),
                });
            }
        }
    }

    let sec = scene.effective_sections();
    if scene
        .mesh
        .elements
        .iter()
        .any(|e| e.kind == ElementKind::Bar2)
        && sec
            .bar_area_m2
            .map(|a| !a.is_finite() || a <= 0.0)
            .unwrap_or(true)
    {
        blockers.push(PreflightIssue {
            code: "invalid_section".to_string(),
            message: "bar_area_m2 must be finite and positive for Bar2 elements".to_string(),
        });
    }
    if scene
        .mesh
        .elements
        .iter()
        .any(|e| e.kind == ElementKind::Beam2)
    {
        match &sec.beam_section {
            None => blockers.push(PreflightIssue {
                code: "missing_beam_section".to_string(),
                message: "sections.beam_section must be provided for Beam2 elements".to_string(),
            }),
            // Presence alone used to pass: iy_m4 = 0 validated clean and
            // failed only inside the solve, and cz_m < 0 never failed at
            // all — it silently shrank the reported peak stress.
            Some(beam_section) => {
                if let Err(err) = beam_section.validate() {
                    blockers.push(PreflightIssue {
                        code: "invalid_beam_section".to_string(),
                        message: format!("sections.beam_section: {err}"),
                    });
                }
            }
        }
    }
    if scene
        .mesh
        .elements
        .iter()
        .any(|e| e.kind == ElementKind::Tri3)
        && sec
            .shell_thickness_m
            .map(|t| !t.is_finite() || t <= 0.0)
            .unwrap_or(true)
    {
        blockers.push(PreflightIssue {
            code: "missing_shell_thickness".to_string(),
            message:
                "sections.shell_thickness_m must be finite and positive for Tri3 shell elements"
                    .to_string(),
        });
    }

    let ok = blockers.is_empty();
    let summary = if ok {
        format!("structures scene '{}' passed preflight", scene.case_name)
    } else {
        format!(
            "structures scene '{}' blocked by {} issue(s)",
            scene.case_name,
            blockers.len()
        )
    };

    PreflightReport {
        ok,
        blockers,
        warnings,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assemble::{ConstraintPreset, DirichletBc, SectionConfig};
    use crate::mesh::{ElementRecord, StructMesh};

    fn materials_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("materials")
    }

    fn scene_with(
        nodes: Vec<[f64; 3]>,
        elements: Vec<ElementRecord>,
        bcs: Vec<DirichletBc>,
        presets: Vec<ConstraintPreset>,
        sections: SectionConfig,
    ) -> StructScene {
        StructScene {
            schema_version: blackbird_core::scene::CURRENT_SCHEMA_VERSION.to_string(),
            case_name: "preflight_test".to_string(),
            seed: 0,
            analysis: crate::recover::StructAnalysisKind::LinearStatic,
            material: "Steel 4340".to_string(),
            bar_area_m2: 1.0e-4,
            sections,
            mesh: StructMesh {
                nodes,
                elements,
                node_sets: HashMap::new(),
                element_sets: HashMap::new(),
            },
            dirichlet_bcs: bcs,
            constraint_presets: presets,
            point_loads: vec![crate::assemble::PointLoad {
                node: 1,
                force: [0.0, -1.0, 0.0],
                moment: [0.0; 3],
            }],
            beam_loads: Vec::new(),
            face_pressures: Vec::new(),
            aero_field: None,
            gravity_mps2: None,
            centrifugal: None,
        }
    }

    fn beam_mesh(n: usize) -> (Vec<[f64; 3]>, Vec<ElementRecord>) {
        let nodes = (0..=n).map(|i| [i as f64 / n as f64, 0.0, 0.0]).collect();
        let elements = (0..n)
            .map(|i| ElementRecord {
                id: i,
                kind: ElementKind::Beam2,
                nodes: vec![i, i + 1],
                physical_tag: None,
            })
            .collect();
        (nodes, elements)
    }

    fn beam_sections() -> SectionConfig {
        SectionConfig {
            bar_area_m2: None,
            beam_section: Some(crate::element::BeamSection::rectangular(0.1, 0.1)),
            shell_thickness_m: None,
        }
    }

    fn codes(report: &PreflightReport) -> Vec<&str> {
        report.blockers.iter().map(|b| b.code.as_str()).collect()
    }

    #[test]
    fn full_fix_is_accepted_and_a_single_node_fix_is_rejected() {
        let (nodes, elements) = beam_mesh(4);
        let fixed = scene_with(
            nodes.clone(),
            elements.clone(),
            (0..6)
                .map(|dof| DirichletBc {
                    node: 0,
                    dof,
                    value: 0.0,
                })
                .collect(),
            Vec::new(),
            beam_sections(),
        );
        let report = preflight_struct_scene(&fixed, Some(&materials_dir()));
        assert!(
            report.ok,
            "fully fixed cantilever blocked: {:?}",
            codes(&report)
        );

        // Constraining only one node's three translations leaves free rotations.
        let pinned = scene_with(
            nodes,
            elements,
            (0..3)
                .map(|dof| DirichletBc {
                    node: 0,
                    dof,
                    value: 0.0,
                })
                .collect(),
            Vec::new(),
            beam_sections(),
        );
        let report = preflight_struct_scene(&pinned, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"insufficient_constraints"),
            "{:?}",
            codes(&report)
        );
    }

    #[test]
    fn a_collinear_bar_needs_five_not_six_constraints() {
        // Rotation about the bar axis produces no nodal displacement, so it is
        // not a representable rigid-body mode and must not be demanded.
        let nodes = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]];
        let elements = vec![ElementRecord {
            id: 0,
            kind: ElementKind::Bar2,
            nodes: vec![0, 1],
            physical_tag: None,
        }];
        let bcs = vec![
            DirichletBc {
                node: 0,
                dof: 0,
                value: 0.0,
            },
            DirichletBc {
                node: 0,
                dof: 1,
                value: 0.0,
            },
            DirichletBc {
                node: 0,
                dof: 2,
                value: 0.0,
            },
            DirichletBc {
                node: 1,
                dof: 1,
                value: 0.0,
            },
            DirichletBc {
                node: 1,
                dof: 2,
                value: 0.0,
            },
        ];
        let mut scene = scene_with(nodes, elements, bcs, Vec::new(), SectionConfig::default());
        // Axial load on the free x DOF of node 1 (the default transverse
        // load would sit on a constrained DOF and cannot act).
        scene.point_loads[0].force = [1.0, 0.0, 0.0];
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(report.ok, "free bar blocked: {:?}", codes(&report));
    }

    #[test]
    fn conflicting_and_out_of_range_bcs_are_blocked() {
        let (nodes, elements) = beam_mesh(2);
        let conflicting = scene_with(
            nodes.clone(),
            elements.clone(),
            vec![
                DirichletBc {
                    node: 0,
                    dof: 0,
                    value: 0.0,
                },
                DirichletBc {
                    node: 0,
                    dof: 0,
                    value: 1e-3,
                },
                DirichletBc {
                    node: 0,
                    dof: 1,
                    value: 0.0,
                },
                DirichletBc {
                    node: 0,
                    dof: 2,
                    value: 0.0,
                },
                DirichletBc {
                    node: 0,
                    dof: 3,
                    value: 0.0,
                },
                DirichletBc {
                    node: 0,
                    dof: 4,
                    value: 0.0,
                },
                DirichletBc {
                    node: 0,
                    dof: 5,
                    value: 0.0,
                },
            ],
            Vec::new(),
            beam_sections(),
        );
        let report = preflight_struct_scene(&conflicting, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"conflicting_bc"),
            "{:?}",
            codes(&report)
        );

        let oob = scene_with(
            nodes,
            elements,
            vec![DirichletBc {
                node: 99,
                dof: 0,
                value: 0.0,
            }],
            Vec::new(),
            beam_sections(),
        );
        let report = preflight_struct_scene(&oob, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"bc_node_out_of_range"),
            "{:?}",
            codes(&report)
        );
    }

    #[test]
    fn symmetry_axis_and_quad4_are_blocked() {
        let (nodes, elements) = beam_mesh(2);
        let bad_axis = scene_with(
            nodes.clone(),
            elements.clone(),
            Vec::new(),
            vec![ConstraintPreset::Symmetry {
                nodes: vec![0],
                axis: 7,
            }],
            beam_sections(),
        );
        let report = preflight_struct_scene(&bad_axis, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"bad_symmetry_axis"),
            "{:?}",
            codes(&report)
        );

        let quad = scene_with(
            vec![
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [1.0, 1.0, 0.0],
                [0.0, 1.0, 0.0],
            ],
            vec![ElementRecord {
                id: 0,
                kind: ElementKind::Quad4,
                nodes: vec![0, 1, 2, 3],
                physical_tag: None,
            }],
            Vec::new(),
            Vec::new(),
            SectionConfig::default(),
        );
        let report = preflight_struct_scene(&quad, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"unsupported_element"),
            "{:?}",
            codes(&report)
        );
    }

    #[test]
    fn rank_check_counts_distinct_dofs_not_bc_entries() {
        // Three entries all prescribing the same (node, DOF) restrain one mode,
        // not three; the old entry-count heuristic accepted this.
        let (nodes, elements) = beam_mesh(2);
        let scene = scene_with(
            nodes,
            elements,
            vec![
                DirichletBc {
                    node: 0,
                    dof: 0,
                    value: 0.0,
                },
                DirichletBc {
                    node: 0,
                    dof: 0,
                    value: 0.0,
                },
                DirichletBc {
                    node: 0,
                    dof: 0,
                    value: 0.0,
                },
            ],
            Vec::new(),
            beam_sections(),
        );
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"insufficient_constraints"),
            "{:?}",
            codes(&report)
        );
    }

    fn fixed_cantilever() -> StructScene {
        let (nodes, elements) = beam_mesh(2);
        scene_with(
            nodes,
            elements,
            Vec::new(),
            vec![ConstraintPreset::Fixed { nodes: vec![0] }],
            beam_sections(),
        )
    }

    #[test]
    fn invalid_beam_section_values_are_blocked_by_field_name() {
        // iy_m4 = 0 used to validate clean and fail only inside the solve;
        // cz_m < 0 never failed at all and shrank the reported stress.
        for mutate in [
            (|s: &mut crate::element::BeamSection| s.iy_m4 = 0.0) as fn(&mut _),
            |s: &mut crate::element::BeamSection| s.cz_m = -0.05,
            |s: &mut crate::element::BeamSection| s.area_m2 = f64::NAN,
        ] {
            let mut scene = fixed_cantilever();
            mutate(scene.sections.beam_section.as_mut().unwrap());
            let report = preflight_struct_scene(&scene, Some(&materials_dir()));
            assert!(
                codes(&report).contains(&"invalid_beam_section"),
                "{:?}",
                codes(&report)
            );
        }
        let report = preflight_struct_scene(&fixed_cantilever(), Some(&materials_dir()));
        assert!(report.ok, "valid cantilever blocked: {:?}", codes(&report));
    }

    #[test]
    fn bad_load_targets_are_blocked_before_solving() {
        // Point load on a node that does not exist.
        let mut scene = fixed_cantilever();
        scene.point_loads[0].node = 99;
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_node_out_of_range"),
            "{:?}",
            codes(&report)
        );

        // Face pressure on a Beam2: used to be dropped silently, run
        // completing with an all-zero result.
        let mut scene = fixed_cantilever();
        scene.point_loads.clear();
        scene.face_pressures = vec![crate::assemble::FacePressureLoad {
            element_id: 0,
            pressure_pa: 1000.0,
        }];
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_on_wrong_element"),
            "{:?}",
            codes(&report)
        );

        // Beam load naming an id no element has.
        let mut scene = fixed_cantilever();
        scene.point_loads.clear();
        scene.beam_loads = vec![crate::assemble::DistributedBeamLoad {
            element_id: 105,
            force_per_m: [0.0, 0.0, -100.0],
        }];
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_element_unknown"),
            "{:?}",
            codes(&report)
        );

        // Moment on a translational (Bar2) mesh has no rotational DOF.
        let mut scene = scene_with(
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            vec![ElementRecord {
                id: 0,
                kind: ElementKind::Bar2,
                nodes: vec![0, 1],
                physical_tag: None,
            }],
            vec![
                DirichletBc {
                    node: 0,
                    dof: 0,
                    value: 0.0,
                },
                DirichletBc {
                    node: 0,
                    dof: 1,
                    value: 0.0,
                },
                DirichletBc {
                    node: 0,
                    dof: 2,
                    value: 0.0,
                },
                DirichletBc {
                    node: 1,
                    dof: 1,
                    value: 0.0,
                },
                DirichletBc {
                    node: 1,
                    dof: 2,
                    value: 0.0,
                },
            ],
            Vec::new(),
            SectionConfig::default(),
        );
        scene.point_loads[0].moment = [0.0, 0.0, 10.0];
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_moment_without_rotational_dofs"),
            "{:?}",
            codes(&report)
        );
    }

    #[test]
    fn load_entirely_on_constrained_dofs_is_blocked_partial_overlap_passes() {
        // Default fixture load sits on node 1 (free); node 0 is fully fixed.
        let mut scene = fixed_cantilever();
        scene.point_loads[0].node = 0;
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_on_constrained_dofs"),
            "{:?}",
            codes(&report)
        );

        // Partial overlap: the same fixed-node load plus a free-node load
        // can act and must pass.
        scene.point_loads.push(crate::assemble::PointLoad {
            node: 2,
            force: [0.0, -1.0, 0.0],
            moment: [0.0; 3],
        });
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(report.ok, "partial overlap blocked: {:?}", codes(&report));

        // Component-wise: only uy of node 1 constrained, load along uy
        // cannot act; load along uz (free) can.
        let mut scene = fixed_cantilever();
        scene.dirichlet_bcs.push(DirichletBc {
            node: 1,
            dof: 1,
            value: 0.0,
        });
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_on_constrained_dofs"),
            "{:?}",
            codes(&report)
        );
        scene.point_loads[0].force = [0.0, 0.0, -1.0];
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            !codes(&report).contains(&"load_on_constrained_dofs"),
            "{:?}",
            codes(&report)
        );

        // A non-zero prescribed displacement drives a real field even when
        // the load itself sits on the fixed node.
        let mut scene = fixed_cantilever();
        scene.point_loads[0].node = 0;
        scene.dirichlet_bcs.push(DirichletBc {
            node: 2,
            dof: 1,
            value: 0.001,
        });
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            !codes(&report).contains(&"load_on_constrained_dofs"),
            "{:?}",
            codes(&report)
        );

        // Gravity with every node fixed cannot act either.
        let mut scene = fixed_cantilever();
        scene.point_loads.clear();
        scene.gravity_mps2 = Some([0.0, -9.81, 0.0]);
        scene.constraint_presets = vec![ConstraintPreset::Fixed {
            nodes: vec![0, 1, 2],
        }];
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_on_constrained_dofs"),
            "{:?}",
            codes(&report)
        );
    }

    #[test]
    fn cancelling_point_loads_are_blocked_but_a_couple_passes() {
        // +100 N and -100 N on the same free node: zero field.
        let mut scene = fixed_cantilever();
        scene.point_loads = vec![
            crate::assemble::PointLoad {
                node: 2,
                force: [0.0, -100.0, 0.0],
                moment: [0.0; 3],
            },
            crate::assemble::PointLoad {
                node: 2,
                force: [0.0, 100.0, 0.0],
                moment: [0.0; 3],
            },
        ];
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"loads_cancel_at_every_node"),
            "{:?}",
            codes(&report)
        );

        // A pure couple (opposed forces on different free nodes) is real
        // loading and passes.
        scene.point_loads[1].node = 1;
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(report.ok, "pure couple blocked: {:?}", codes(&report));
    }

    #[test]
    fn a_zero_load_is_not_a_load() {
        // Presence used to satisfy the load check: a zero force (or zero
        // gravity) produced a completed all-zero result.
        let mut scene = fixed_cantilever();
        scene.point_loads[0].force = [0.0; 3];
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"no_loads_or_prescribed_displacements"),
            "{:?}",
            codes(&report)
        );

        let mut scene = fixed_cantilever();
        scene.point_loads.clear();
        scene.gravity_mps2 = Some([0.0, 0.0, 0.0]);
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"no_loads_or_prescribed_displacements"),
            "{:?}",
            codes(&report)
        );
    }

    fn tri3_scene() -> StructScene {
        // Tri3 in the xy plane: pressure acts along z only.
        let nodes = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let elements = vec![ElementRecord {
            id: 0,
            kind: ElementKind::Tri3,
            nodes: vec![0, 1, 2],
            physical_tag: None,
        }];
        let sections = SectionConfig {
            bar_area_m2: None,
            beam_section: None,
            shell_thickness_m: Some(0.01),
        };
        let mut scene = scene_with(nodes, elements, Vec::new(), Vec::new(), sections);
        scene.point_loads.clear();
        scene
    }

    #[test]
    fn distributed_loads_are_judged_by_direction_not_presence() {
        // Face pressure normal (z) constrained at every node, x/y free:
        // presence of free DOFs used to pass this zero-field load.
        let mut scene = tri3_scene();
        scene.face_pressures = vec![crate::assemble::FacePressureLoad {
            element_id: 0,
            pressure_pa: 100.0,
        }];
        scene.dirichlet_bcs = (0..3)
            .map(|node| DirichletBc {
                node,
                dof: 2,
                value: 0.0,
            })
            .collect();
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_on_constrained_dofs"),
            "face pressure along constrained normal passed: {:?}",
            codes(&report)
        );
        scene.dirichlet_bcs.pop();
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            !codes(&report).contains(&"load_on_constrained_dofs"),
            "face pressure with a free normal DOF blocked: {:?}",
            codes(&report)
        );

        // Aero pressure maps onto the same Tri3 normal.
        let mut scene = tri3_scene();
        scene.aero_field = Some(crate::assemble::AeroPressureField {
            points: vec![crate::assemble::AeroPressurePoint {
                position_m: [0.3, 0.3, 0.0],
                pressure_pa: 50.0,
            }],
        });
        scene.dirichlet_bcs = (0..3)
            .map(|node| DirichletBc {
                node,
                dof: 2,
                value: 0.0,
            })
            .collect();
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_on_constrained_dofs"),
            "aero pressure along constrained normal passed: {:?}",
            codes(&report)
        );

        // Gravity reaches only element-connected nodes: a free orphan
        // node receives no body force.
        let mut scene = fixed_cantilever();
        scene.point_loads.clear();
        scene.gravity_mps2 = Some([0.0, -9.81, 0.0]);
        scene.mesh.nodes.push([3.0, 0.0, 0.0]);
        scene.constraint_presets = vec![ConstraintPreset::Fixed {
            nodes: vec![0, 1, 2],
        }];
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_on_constrained_dofs"),
            "gravity with only an orphan free node passed: {:?}",
            codes(&report)
        );

        // Centrifugal load on nodes lying on the rotation axis is zero.
        let mut scene = fixed_cantilever();
        scene.point_loads.clear();
        scene.centrifugal = Some(crate::assemble::CentrifugalLoad {
            omega_rad_s: [10.0, 0.0, 0.0],
            origin_m: [0.0; 3],
        });
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_on_constrained_dofs"),
            "centrifugal load on the axis passed: {:?}",
            codes(&report)
        );
        scene.centrifugal.as_mut().unwrap().omega_rad_s = [0.0, 0.0, 10.0];
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            !codes(&report).contains(&"load_on_constrained_dofs"),
            "off-axis centrifugal load blocked: {:?}",
            codes(&report)
        );

        // Cross-kind cancellation: 300 Pa on the unit Tri3 is 50 N/node
        // in +z; opposing point loads cancel it exactly.
        let mut scene = tri3_scene();
        scene.face_pressures = vec![crate::assemble::FacePressureLoad {
            element_id: 0,
            pressure_pa: 300.0,
        }];
        scene.point_loads = (0..3)
            .map(|node| crate::assemble::PointLoad {
                node,
                force: [0.0, 0.0, -50.0],
                moment: [0.0; 3],
            })
            .collect();
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"loads_cancel_at_every_node"),
            "face pressure cancelled by point loads passed: {:?}",
            codes(&report)
        );

        // Axial beam load with ux constrained at the free end produces
        // no moments; free rotations must not pass it.
        let mut scene = fixed_cantilever();
        scene.point_loads.clear();
        scene.beam_loads = vec![crate::assemble::DistributedBeamLoad {
            element_id: 0,
            force_per_m: [100.0, 0.0, 0.0],
        }];
        scene.dirichlet_bcs.push(DirichletBc {
            node: 1,
            dof: 0,
            value: 0.0,
        });
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_on_constrained_dofs"),
            "axial beam load on constrained ux passed: {:?}",
            codes(&report)
        );
    }

    #[test]
    fn body_forces_cancelled_by_point_loads_are_blocked() {
        // fixed_cantilever: two Beam2 elements, L=0.5 m, section area
        // 0.01 m^2, Steel 4340 rho=7850 kg/m^3. Per element V=0.005 m^3,
        // mass 39.25 kg, lumped share 19.625 kg per node occurrence, so
        // nodal masses are 19.625 / 39.25 / 19.625 kg.
        //
        // Gravity g=[0,-10,0] gives -196.25 / -392.5 / -196.25 N in y;
        // opposing point loads cancel it at every node. The old boolean
        // body-force escape passed this trivial zero field.
        let mut scene = fixed_cantilever();
        scene.gravity_mps2 = Some([0.0, -10.0, 0.0]);
        scene.point_loads = [196.25, 392.5, 196.25]
            .iter()
            .enumerate()
            .map(|(node, &force_y)| crate::assemble::PointLoad {
                node,
                force: [0.0, force_y, 0.0],
                moment: [0.0; 3],
            })
            .collect();
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"loads_cancel_at_every_node"),
            "gravity cancelled by point loads passed: {:?}",
            codes(&report)
        );

        // Perturbing one opposing load by 1 N is real loading again.
        scene.point_loads[2].force[1] += 1.0;
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            !codes(&report).contains(&"loads_cancel_at_every_node")
                && !codes(&report).contains(&"load_on_constrained_dofs"),
            "perturbed gravity cancellation blocked: {:?}",
            codes(&report)
        );

        // Centrifugal omega=[0,0,10] about the origin: a_cent=(100x,0,0),
        // nodal forces 39.25*50=1962.5 N at node 1 (x=0.5) and
        // 19.625*100=1962.5 N at node 2 (x=1); opposing point loads
        // cancel it exactly.
        let mut scene = fixed_cantilever();
        scene.centrifugal = Some(crate::assemble::CentrifugalLoad {
            omega_rad_s: [0.0, 0.0, 10.0],
            origin_m: [0.0; 3],
        });
        scene.point_loads = [1_usize, 2]
            .iter()
            .map(|&node| crate::assemble::PointLoad {
                node,
                force: [-1962.5, 0.0, 0.0],
                moment: [0.0; 3],
            })
            .collect();
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"loads_cancel_at_every_node"),
            "centrifugal load cancelled by point loads passed: {:?}",
            codes(&report)
        );
    }

    #[test]
    fn material_codes_distinguish_missing_invalid_and_mismatch() {
        let (nodes, elements) = beam_mesh(4);
        let scene = scene_with(
            nodes,
            elements,
            (0..6)
                .map(|dof| DirichletBc {
                    node: 0,
                    dof,
                    value: 0.0,
                })
                .collect(),
            Vec::new(),
            beam_sections(),
        );
        let steel = load_material("Steel 4340", Some(&materials_dir())).unwrap();

        // Supplied record for a different scene material: mismatch, by name.
        let mut other = scene.clone();
        other.material = "Al 7075-T6".into();
        let report = preflight_struct_scene_with_material(&other, &steel);
        assert!(
            codes(&report).contains(&"material_name_mismatch"),
            "{:?}",
            codes(&report)
        );

        // Present-but-invalid elastic is invalid, not missing.
        let mut bad = steel.clone();
        bad.elastic.as_mut().unwrap().e_pa = 0.0;
        let report = preflight_struct_scene_with_material(&scene, &bad);
        assert!(
            codes(&report).contains(&"invalid_material_property"),
            "{:?}",
            codes(&report)
        );
        assert!(!codes(&report).contains(&"missing_material_property"));

        // Absent elastic is missing.
        let mut absent = steel.clone();
        absent.elastic = None;
        let report = preflight_struct_scene_with_material(&scene, &absent);
        assert!(
            codes(&report).contains(&"missing_material_property"),
            "{:?}",
            codes(&report)
        );

        // Present-but-invalid strength surfaces (reachable now that load
        // no longer validates every block globally).
        let mut bad_strength = steel.clone();
        bad_strength.strength.as_mut().unwrap().yield_pa = -1.0;
        let report = preflight_struct_scene_with_material(&scene, &bad_strength);
        assert!(
            codes(&report).contains(&"invalid_material_property"),
            "{:?}",
            codes(&report)
        );

        // Unknown material stays missing_material; an unreadable/invalid
        // material file is invalid_material, not "unknown".
        let mut unknown = scene.clone();
        unknown.material = "unobtanium".into();
        let report = preflight_struct_scene(&unknown, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"missing_material"),
            "{:?}",
            codes(&report)
        );

        let dir = std::env::temp_dir().join(format!(
            "blackbird-material-record-preflight-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("broken.json"),
            r#"{"schema_version":"0.1.0","name":"Broken","category":"metal","source":"test","rho_kg_m3":0.0}"#,
        )
        .unwrap();
        let mut broken = scene.clone();
        broken.material = "broken".into();
        let report = preflight_struct_scene(&broken, Some(&dir));
        assert!(
            codes(&report).contains(&"invalid_material"),
            "{:?}",
            codes(&report)
        );
        assert!(!codes(&report).contains(&"missing_material"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// PLAN_55_60 §4.3: a required fixed/loaded surface that is missing
    /// from the structure must be refused by preflight, not pass as a
    /// mesh-quality warning. Nodes 4..=6 exist in the node list but no
    /// element references them, so constraining or loading them holds
    /// and loads nothing.
    fn tet_with_isolated_nodes() -> (Vec<[f64; 3]>, Vec<ElementRecord>) {
        let nodes = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [2.0, 0.0, 0.0],
            [2.0, 1.0, 0.0],
            [2.0, 0.0, 1.0],
        ];
        let elements = vec![ElementRecord {
            id: 0,
            kind: ElementKind::Tet4,
            nodes: vec![0, 1, 2, 3],
            physical_tag: None,
        }];
        (nodes, elements)
    }

    #[test]
    fn bc_and_load_nodes_outside_the_structure_are_blocked() {
        let (nodes, elements) = tet_with_isolated_nodes();

        // Fixing three non-collinear isolated nodes spans all six
        // rigid-body modes on paper, so the rank check alone passes
        // while the tet itself is completely unconstrained.
        let mut scene = scene_with(
            nodes.clone(),
            elements.clone(),
            Vec::new(),
            vec![ConstraintPreset::Fixed {
                nodes: vec![4, 5, 6],
            }],
            SectionConfig::default(),
        );
        scene.point_loads[0].node = 3;
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"bc_node_not_in_structure"),
            "fixed surface on isolated nodes passed: {:?}",
            codes(&report)
        );
        assert!(!report.ok);

        // A single Dirichlet BC on an isolated node is likewise a
        // constraint on nothing, even beside a valid fixed face.
        let mut scene = scene_with(
            nodes.clone(),
            elements.clone(),
            vec![DirichletBc {
                node: 4,
                dof: 0,
                value: 0.0,
            }],
            vec![ConstraintPreset::Fixed {
                nodes: vec![0, 1, 2],
            }],
            SectionConfig::default(),
        );
        scene.point_loads[0].node = 3;
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"bc_node_not_in_structure"),
            "{:?}",
            codes(&report)
        );

        // A point load on an isolated node acts on no element.
        let mut scene = scene_with(
            nodes.clone(),
            elements.clone(),
            Vec::new(),
            vec![ConstraintPreset::Fixed {
                nodes: vec![0, 1, 2],
            }],
            SectionConfig::default(),
        );
        scene.point_loads[0].node = 4;
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(
            codes(&report).contains(&"load_node_not_in_structure"),
            "load on isolated node passed: {:?}",
            codes(&report)
        );
        assert!(!report.ok);

        // Neighbour: the same mesh with the fixed face and load on
        // real tet nodes passes; merely having unused isolated nodes
        // in the mesh is not itself a blocker.
        let mut scene = scene_with(
            nodes,
            elements,
            Vec::new(),
            vec![ConstraintPreset::Fixed {
                nodes: vec![0, 1, 2],
            }],
            SectionConfig::default(),
        );
        scene.point_loads[0].node = 3;
        let report = preflight_struct_scene(&scene, Some(&materials_dir()));
        assert!(report.ok, "valid tet scene blocked: {:?}", codes(&report));
    }

    #[test]
    fn empty_constraint_preset_is_blocked_not_silently_dropped() {
        // A required fixed/pinned/symmetry surface that resolved to
        // zero nodes must fail closed even when other constraints
        // restrain every rigid-body mode.
        let (nodes, elements) = tet_with_isolated_nodes();
        for empty in [
            ConstraintPreset::Fixed { nodes: Vec::new() },
            ConstraintPreset::Pinned { nodes: Vec::new() },
            ConstraintPreset::Symmetry {
                nodes: Vec::new(),
                axis: 0,
            },
        ] {
            let mut scene = scene_with(
                nodes.clone(),
                elements.clone(),
                Vec::new(),
                vec![
                    ConstraintPreset::Fixed {
                        nodes: vec![0, 1, 2],
                    },
                    empty,
                ],
                SectionConfig::default(),
            );
            scene.point_loads[0].node = 3;
            let report = preflight_struct_scene(&scene, Some(&materials_dir()));
            assert!(
                codes(&report).contains(&"empty_constraint_preset"),
                "empty preset passed: {:?}",
                codes(&report)
            );
            assert!(!report.ok);
        }
    }
}
