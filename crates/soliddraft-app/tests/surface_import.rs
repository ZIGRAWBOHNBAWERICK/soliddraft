//! A STEP file that holds open faces rather than a closed solid opens as a surface body,
//! named and described as one, and refuses what needs volume in plain words.

use soliddraft_app::document::{Document, FeatureStatus, Selection};
use soliddraft_app::import::report::{Tier, rows};
use soliddraft_app::import::{Preview, commit, commit_in};
use soliddraft_app::state::AppState;
use soliddraft_kernel_api::BodyKind;

/// A 2 x 3 mm planar face in a SHELL_BASED_SURFACE_MODEL, from Catallax's import tests.
const SURFACE: &[u8] = include_bytes!("data/surface-square.step");

#[test]
fn a_step_surface_model_opens_as_a_marked_surface_body() {
    let mut doc = Document::new("Surface", soliddraft_app::startup::kernel());
    let preview = Preview::from_bytes(&doc, "surface-square.step", SURFACE.to_vec()).unwrap();
    commit(&mut doc, &preview).unwrap();
    assert!(doc.features.iter().all(|f| f.status == FeatureStatus::Ok));

    let body = doc.model().body().unwrap();
    let kernel = doc.model().kernel().clone();
    assert_eq!(kernel.topology(body).unwrap().kind, BodyKind::Sheet);
    assert_eq!(kernel.validate(body).unwrap().kind, BodyKind::Sheet);

    assert_eq!(doc.body_name(0), "Surface body");
    doc.selection = Some(Selection::Body);
    let info = doc.describe(Selection::Body).unwrap();
    assert_eq!(info.title, "Surface body");
    assert!(info.details.iter().any(|(name, value)| name == "Kind" && value.starts_with("Surface")));

    let refusal = kernel.mass_properties(body).unwrap_err().to_string();
    assert!(refusal.contains("surface body encloses no volume"), "{refusal}");
}

/// A surface whose one face runs out along a line and back has no triangles to show. The line
/// draws it, so it imports.
#[test]
fn a_surface_whose_only_face_is_drawn_by_an_edge_is_imported() {
    let text = std::str::from_utf8(SURFACE).unwrap();
    let thin = text.replace(
        "#28=EDGE_LOOP('',(#24,#25,#26,#27));",
        "#28=EDGE_LOOP('',(#24,#36));\n#36=ORIENTED_EDGE('',*,*,#20,.F.);",
    );
    assert_ne!(thin, text);
    let mut doc = Document::new("Thin", soliddraft_app::startup::kernel());
    let preview = Preview::from_bytes(&doc, "thin.step", thin.into_bytes()).unwrap();
    commit(&mut doc, &preview).unwrap();
    let body = doc.model().body().unwrap();
    let topology = doc.model().kernel().topology(body).unwrap();
    assert_eq!(topology.kind, BodyKind::Sheet);
    assert!(!topology.edges.is_empty());
}

/// A file whose solid is known only within a tolerance is read by the reader that opens every
/// file. A surface beside that solid opens too, is drawn, saved and written back, and is told of
/// as a surface.
#[test]
fn a_surface_beside_a_solid_within_a_tolerance_opens_draws_and_is_kept() {
    let solid = std::str::from_utf8(include_bytes!("data/native-tolerant-vertex.step")).unwrap();
    let end = "ENDSEC;\nEND-ISO-10303-21;";
    let source = solid.replace(end, &format!("{}{end}", second_copy()));
    assert_ne!(source, solid);
    let mut state = AppState::new(Document::new("Both", soliddraft_app::startup::kernel()));
    let preview = Preview::from_bytes(&state.doc, "both.step", source.into_bytes()).unwrap();
    commit_in(&mut state, &preview).map_err(String::from).unwrap();
    assert!(state.import_refusals.is_empty(), "{}", state.import_refusals[0].reason);
    let tiers: Vec<_> = rows(&state.doc, &[]).into_iter().map(|row| row.tier).collect();
    assert_eq!(tiers, [Tier::Close, Tier::Surface]);

    let bytes = state.doc.model().to_bytes().unwrap();
    let again =
        soliddraft_app::file::open_bytes("both.dwprt", &bytes, soliddraft_app::startup::kernel(), None).unwrap();
    for doc in [&state.doc, &again] {
        let kernel = doc.model().kernel();
        let bodies = doc.model().live_bodies();
        let kinds: Vec<_> = bodies.iter().map(|(_, body)| kernel.body_kind(*body).unwrap()).collect();
        assert_eq!(kinds, [BodyKind::Solid, BodyKind::Sheet]);
        let surface = bodies[1].1;
        let topology = kernel.topology(surface).unwrap();
        assert_eq!((topology.kind, topology.faces.len(), topology.edges.len()), (BodyKind::Sheet, 1, 4));
        assert!((topology.faces[0].area - 6.0).abs() < 1e-6 && kernel.undrawn_faces(surface).unwrap().is_empty());
        assert!(doc.meshes[&surface].triangle_count() > 0);
        let refusal = kernel.mass_properties(surface).unwrap_err().to_string();
        assert!(refusal.contains("surface body encloses no volume"), "{refusal}");
    }
    let step = state.doc.model().export(soliddraft_exchange::Format::Step).unwrap().bytes;
    let step = String::from_utf8(step).unwrap();
    assert!(step.contains("MANIFOLD_SOLID_BREP(") && step.contains("SHELL_BASED_SURFACE_MODEL("), "{step}");
}

/// `SURFACE`'s entities renumbered past its own, so both copies fit in one file.
pub(crate) fn second_copy() -> String {
    let text = std::str::from_utf8(SURFACE).unwrap();
    text.split("DATA;\n").nth(1).unwrap().split("ENDSEC;").next().unwrap().replace('#', "#900")
}

/// A file of two surface models imports both, each a surface body; one with a solid and
/// a surface model keeps both, the solid as a solid.
#[test]
fn every_surface_model_of_a_step_file_opens_as_its_own_surface_body() {
    let surface = std::str::from_utf8(SURFACE).unwrap();
    let block = std::str::from_utf8(include_bytes!("../../../ci/fixtures/import/block-seam-4um.step")).unwrap();
    for (name, base, kinds) in [
        ("two-surfaces.step", surface, vec![BodyKind::Sheet, BodyKind::Sheet]),
        ("block-and-surface.step", block, vec![BodyKind::Solid, BodyKind::Sheet]),
    ] {
        let source =
            base.replace("ENDSEC;\nEND-ISO-10303-21;", &format!("{}ENDSEC;\nEND-ISO-10303-21;", second_copy()));
        assert_ne!(source, base, "{name}: the second model was not added");
        let mut doc = Document::new("Surfaces", soliddraft_app::startup::kernel());
        let preview = Preview::from_bytes(&doc, name, source.into_bytes()).unwrap();
        commit(&mut doc, &preview).unwrap();
        assert!(doc.features.iter().all(|f| f.status == FeatureStatus::Ok), "{name}");
        let kernel = doc.model().kernel().clone();
        let bodies: Vec<_> =
            doc.model().live_bodies().into_iter().map(|(_, body)| kernel.topology(body).unwrap().kind).collect();
        assert_eq!(bodies, kinds, "{name}");
        assert_eq!(doc.body_name(1), "Surface body 2", "{name}");
    }
}
