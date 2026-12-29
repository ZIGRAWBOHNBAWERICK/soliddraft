//! What opening a file gives on the real adapter, and that it is the same when a part opens again.

use soliddraft_kernel_api::{BodyAccuracy, BodyId, ImportFormat, ImportStepRequest, Kernel, KernelResult, OpTag};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::ImportStepFeature;

const BLOCK: &[u8] = include_bytes!("../../../ci/fixtures/import/block-seam-4um.step");
const WIDE: &[u8] = include_bytes!("../../../ci/fixtures/import/block-seam-20um.step");
const TWO: &[u8] = include_bytes!("../../../ci/fixtures/import/two-blocks-5um.step");

/// Opens the one body of a file. `was_exact` is what a saved part had it as.
fn opened(kernel: &CatallaxKernel, source: &[u8], was_exact: Option<bool>) -> KernelResult<BodyId> {
    let feature = ImportStepFeature::new("part.step", source.to_vec());
    let request = ImportStepRequest {
        source_solid: None,
        name: &feature.source_name,
        source,
        sha256: &feature.sha256,
        was_exact,
        prove: false,
        numbering: None,
        pose: None,
    };
    Ok(kernel.import_step(&OpTag::new("part"), &request)?.bodies[0].result.body)
}

#[test]
fn a_solid_whose_flats_were_rounded_opens_exact_and_reopens_the_same() {
    // A side of the block leans off its corners by a third of a millionth of a micrometre.
    let source = include_str!("fixtures/planar-source-incidence.step").replace("(0.000001,0,1)", "(0.00000000001,0,1)");
    let kernel = CatallaxKernel::new();
    for was_exact in [None, Some(true)] {
        let body = opened(&kernel, source.as_bytes(), was_exact).unwrap();
        assert_eq!(kernel.body_accuracy(body).unwrap(), BodyAccuracy::Exact);
    }
}

/// Faces that miss each other by more than rounding are read as they are, whatever the width of
/// the seam, and nobody is asked. The gap is told with the body, which weighs what it should.
#[test]
fn a_solid_with_an_open_seam_opens_with_its_gap_told() {
    for (source, gap, volume) in [(BLOCK, 0.004, 10_004.0), (WIDE, 0.02, 10_020.0)] {
        let kernel = CatallaxKernel::new();
        let body = opened(&kernel, source, None).unwrap();
        assert_eq!(kernel.body_accuracy(body).unwrap(), BodyAccuracy::Tolerant);
        let topology = kernel.topology(body).unwrap();
        assert_eq!((topology.faces.len(), topology.edges.len()), (6, 12));
        let mass = kernel.mass_properties(body).unwrap();
        assert!((mass.volume - volume).abs() < 10.0, "{mass:?}");
        let told = kernel.body_fit(body).unwrap().unwrap().gap_mm.unwrap();
        assert!(told > gap / 4.0 && told < 1.1 * gap, "{told}");
    }
    let refused = opened(&CatallaxKernel::new(), TWO, None).unwrap_err().to_string();
    assert!(refused.contains("Choose one source solid for each imported body."), "{refused}");
}

fn exported_source(mut step: serde_json::Value) -> Vec<u8> {
    step["id"] = serde_json::json!("source");
    step["pose"] = serde_json::json!({"rotation":["1","0","0","0"],"translation":["0","0","0"]});
    let recipe = catallax_recipe::Recipe::parse(
        &serde_json::json!({"format":catallax_recipe::FORMAT_V5,"name":"Import test","steps":[step],"result":"source"})
            .to_string(),
    )
    .unwrap();
    let app = catallax_app::build_incremental_with_files(
        &recipe,
        None,
        &Default::default(),
        &catallax_mesh::MeshOptions::default(),
        &mut catallax_numbers::Decider::default(),
    )
    .unwrap();
    let built = app.checkpoint.built();
    let mut bytes = Vec::new();
    catallax_step::write_step(
        &built.model,
        &[built.result],
        &Default::default(),
        &mut catallax_numbers::Decider::default(),
        &mut bytes,
    )
    .unwrap();
    bytes
}

fn round_trip_source(name: &str, source: &[u8], volume: f64) {
    let kernel = CatallaxKernel::new();
    for was_exact in [None, Some(true)] {
        let body = opened(&kernel, source, was_exact).unwrap();
        assert_eq!(kernel.body_accuracy(body).unwrap(), BodyAccuracy::Exact, "{name}");
        assert!((kernel.mass_properties(body).unwrap().volume - volume).abs() < 1e-5, "{name}");
        assert!(!kernel.tessellate(body, &Default::default()).unwrap().indices.is_empty());
    }
}

#[test]
fn spheres_tori_and_non_unit_cones_import_display_and_replay() {
    use serde_json::json;
    let pi = std::f64::consts::PI;
    for (name, step, volume) in [
        ("sphere", json!({"op":"sphere","radius":"2"}), 32.0 * pi / 3.0),
        ("torus", json!({"op":"torus","major":"5","minor":"1"}), 10.0 * pi * pi),
        ("cone", json!({"op":"cone","base_radius":"4","top_radius":"1","height":"5"}), 35.0 * pi),
        ("widening cone", json!({"op":"cone","base_radius":"1","top_radius":"4","height":"5"}), 35.0 * pi),
    ] {
        round_trip_source(name, &exported_source(step), volume);
    }
}

#[test]
fn a_cylinder_whose_corners_are_off_by_rounding_opens_exact_and_replays() {
    let source = exported_source(serde_json::json!({"op":"cylinder","radius":"2","height":"5"}));
    let text = String::from_utf8(source).unwrap();
    let noisy = text
        .replace("(2.,0.,0.)", "(2.,-7.3478807948841188E-16,0.)")
        .replace("(2.,0.,5.)", "(2.,-7.3478807948841188E-16,5.)");
    round_trip_source("noisy.step", noisy.as_bytes(), 20.0 * std::f64::consts::PI);
}

#[test]
fn a_certified_spline_patch_imports_as_a_solid_and_replays() {
    let source = exported_source(serde_json::json!({"op":"block","size":["2","3","4"]}));
    let text = String::from_utf8(source).unwrap();
    let file = catallax_import::read_step(text.as_bytes()).unwrap();
    let face = &file.solids[0].faces[0];
    let mut corners: Vec<_> = face.loops[0]
        .edges
        .iter()
        .map(|edge| if edge.forward { edge.start.point.clone() } else { edge.end.point.clone() })
        .collect();
    if !face.same_sense {
        corners.swap(1, 3);
    }
    let mut points = String::new();
    for (id, point) in [0, 3, 1, 2].map(|i| &corners[i]).into_iter().enumerate() {
        let p = point.clone().map(|x| x.to_decimal_bounds(30).0);
        points.push_str(&format!("#{}=CARTESIAN_POINT('',({},{},{}));\n", 900001 + id, p[0], p[1], p[2]));
    }
    let face_line = text.lines().find(|line| line.starts_with(&format!("{}=", face.name))).unwrap();
    let surface_id = face_line.split(',').nth(2).unwrap();
    let line = text.lines().find(|line| line.starts_with(&format!("{surface_id}="))).unwrap();
    let spline = text.replace(line, &format!("{surface_id}=B_SPLINE_SURFACE_WITH_KNOTS('',1,1,((#900001,#900002),(#900003,#900004)),.UNSPECIFIED.,.F.,.F.,.F.,(2,2),(2,2),(0.,1.),(0.,1.),.UNSPECIFIED.);"))
        .replace("DATA;", &format!("DATA;\n{points}"));
    round_trip_source("spline.step", spline.as_bytes(), 24.0);
}

#[test]
fn bodies_are_listed_without_reading_them_under_the_same_keys() {
    let kernel = CatallaxKernel::new();
    let mixed: &[u8] = include_bytes!("../../../ci/fixtures/import/healed-and-tolerant.step");
    for source in [TWO, BLOCK, mixed] {
        let listed = kernel.source_solid_names(ImportFormat::Step, source).unwrap();
        assert_eq!(listed, kernel.source_solids(ImportFormat::Step, source).unwrap());
        assert!(!listed.is_empty());
    }
}
