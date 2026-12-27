# Single-record material threading

One resolved `MaterialRecord` is the record preflight checks, the
solver assembles, failure assessment reads, and provenance describes.
Nothing reloads a material by name mid-run, so a materials file edited
during meshing affects the next run, never half of this one.

## Paths

- CAD workflow: `ValidateConfig` resolves the authored name/alias once
  (`load_material`) and validates it with
  `MaterialRecord::validate_for_linear_static_workflow` (isotropic
  elastic + strength + name/source/schema/density — exactly what the
  workflow consumes; orthotropic-only records are refused there with
  the remedy named). That record is threaded through the stages seam
  into `run_struct_scene_with_material`. The seam takes no separate
  name or materials directory, so a name/record disagreement is
  unrepresentable, and it re-validates before creating any output.
- Direct scene: `run_struct_scene` loads once and delegates to
  `run_struct_scene_with_material`. An alias request is canonicalised
  to `record.name` before solving, so the scene hash and receipt name
  the material that ran; exact-name requests are bit-identical.
- Internal seam (`run_struct_scene_with_material`,
  `preflight_struct_scene_with_material`): `scene.material` must equal
  `record.name` exactly, else blocker `material_name_mismatch`.
  Aliases are resolved at the boundary only.
- The authored engineering config keeps the user's alias;
  `AnalysisRecord.material`, the saved scene, and provenance record
  the canonical name.

## Validation scope

Loading a record checks schema version, density, and appearance only.
Property blocks are validated by the analysis that consumes them
(`require_isotropic_elastic`, `require_strength`, `require_thermal`,
`require_sn_curve`, orthotropic pair, profile validators), so an
invalid block an analysis does not consume cannot poison listing or
unrelated analyses. `validate_present_properties` remains as an
explicit catalogue-audit opt-in; it is not called at load.

Preflight codes distinguish the fix: `missing_material` (unknown
name), `invalid_material` (unreadable/invalid record file),
`missing_material_property` (absent block),
`invalid_material_property` (present-but-invalid block),
`material_name_mismatch` (supplied record ≠ scene material).
