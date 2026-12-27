//! Drawings of saved assemblies through the tools, as an agent or the CLI drives them:
//! opening one beside unsaved work, views at the revision the drawing shows, the bill of
//! materials of placements in one configuration, and the ids the configuration tools take.

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::command_tools::board_bracket;
use soliddraft_app::drawing::LinkState;
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;
use std::path::PathBuf;

struct Session {
    state: AppState,
    dir: PathBuf,
}

impl Session {
    fn new(name: &str) -> Session {
        let dir = std::env::temp_dir().join(format!("soliddraft-assembly-drawing-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Session { state: AppState::new(board_bracket()), dir }
    }

    fn try_call(&mut self, name: &str, input: Value) -> Result<Value, String> {
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state: &mut self.state }, name, input, &caller);
        if out.is_error { Err(out.content) } else { Ok(serde_json::from_str(&out.content).unwrap()) }
    }

    fn call(&mut self, name: &str, input: Value) -> Value {
        self.try_call(name, input.clone()).unwrap_or_else(|e| panic!("{name} {input}: {e}"))
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    /// A new part: a block `w` x 20 x 10, saved as `name` and left open.
    fn block(&mut self, name: &str, w: f64) -> String {
        self.call("assembly_show_part", json!({}));
        self.call("new_part", json!({}));
        let rectangle = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": w, "height": 20 });
        self.call("sketch", json!({ "plane": "top", "shapes": [rectangle] }));
        self.call("extrude", json!({ "sketch": "Sketch1", "depth": 10, "flip": false }));
        let path = self.path(name);
        self.call("save", json!({ "path": path }));
        path
    }

    fn assembly(&self) -> &soliddraft_assembly::AssemblyDocument {
        &self.state.assembly.session.as_ref().expect("an assembly is open").doc
    }

    fn link(&mut self) -> LinkState {
        soliddraft_app::drawing::reference::refresh(&mut self.state);
        self.state.drawing.session.as_ref().expect("a drawing is open").link_state()
    }
}

/// A saved assembly of one block, `name`.dwasm, with its saved drawing `name`.dwdrw open.
fn drawn(s: &mut Session, name: &str) -> Value {
    s.block(&format!("{name}.dwprt"), 40.0);
    s.call("make_assembly", json!({}));
    s.call("assembly_save", json!({ "path": s.path(&format!("{name}.dwasm")) }));
    let drawn = s.call("assembly_make_drawing", json!({}));
    // Its hidden lines can be dashed or removed, with no part to open.
    s.call("drawing_hidden_lines", json!({ "view": 2, "shown": true }));
    s.call("drawing_save", json!({ "path": s.path(&format!("{name}.dwdrw")) }));
    drawn
}

#[test]
fn opening_a_drawing_never_discards_unsaved_edits_to_another_assembly() {
    let mut s = Session::new("unsaved");
    drawn(&mut s, "a");
    let a = s.assembly().id();
    s.call("drawing_close", json!({}));

    // A second assembly, with an edit not saved yet.
    s.block("b.dwprt", 20.0);
    s.call("make_assembly", json!({}));
    s.call("assembly_save", json!({ "path": s.path("b.dwasm") }));
    s.call("assembly_set_value", json!({ "name": "gap", "expression": "5 mm" }));
    let b = s.assembly().id();
    assert_ne!(a, b);
    assert!(s.assembly().is_dirty());

    // Opening A's drawing does not open A over B's edit, and says why.
    let refused = s.try_call("open", json!({ "path": s.path("a.dwdrw") })).unwrap_err();
    assert!(refused.contains("unsaved"), "{refused}");
    assert_eq!(s.assembly().id(), b, "B stays open");
    assert!(s.assembly().is_dirty(), "with its edit");
    assert!(s.assembly().assembly().values.id_of("gap").is_some());
    // Rebuild, which opens the drawing's assembly first, holds back the same way.
    let refused = s.try_call("drawing_rebuild", json!({})).unwrap_err();
    assert!(refused.contains("unsaved"), "{refused}");
    assert_eq!(s.assembly().id(), b);
    assert!(s.assembly().is_dirty());

    // Once B is saved, Rebuild opens A and brings the drawing to it.
    s.call("assembly_save", json!({ "path": s.path("b.dwasm") }));
    s.call("drawing_rebuild", json!({}));
    assert_eq!(s.assembly().id(), a);
}

#[test]
fn a_drawing_of_an_assembly_that_shows_a_mesh_is_refused() {
    let mut s = Session::new("mesh");
    let block = s.block("block.dwprt", 40.0);
    let stl = concat!(env!("CARGO_MANIFEST_DIR"), "/../../ci/fixtures/scene-import/sand3d-bracket/bracket.stl");
    s.call("import_scene", json!({ "path": stl, "out": s.path("scene.dwasm") }));
    s.call("insert_component", json!({ "paths": [block] }));
    s.call("assembly_save", json!({ "path": s.path("scene.dwasm") }));
    let refused = s.try_call("assembly_make_drawing", json!({})).unwrap_err();
    assert!(refused.contains("mesh"), "{refused}");
    assert!(s.state.drawing.session.is_none(), "no drawing leaves the mesh out");
}

#[test]
fn derived_views_wait_for_a_rebuild_when_the_assembly_moved_on() {
    let mut s = Session::new("revision");
    let made = drawn(&mut s, "rig");
    let front = made["drawing"]["sheets"][0]["views"][1]["id"].clone();
    assert_eq!(s.link(), LinkState::Current);

    // Another configuration, made active: the drawing still shows the first revision.
    s.call("show_assembly", json!({}));
    s.call("assembly_add_configuration", json!({ "name": "Wide" }));
    s.call("assembly_activate_configuration", json!({ "name": "Wide" }));
    let refused = s.try_call("drawing_projected", json!({ "view": front, "direction": "right" })).unwrap_err();
    assert!(refused.contains("Rebuild"), "{refused}");
    let at = s.call("model_summary", json!({}))["assembly"]["components"][0]["translation"].clone();
    let refused = s.try_call("drawing_detail", json!({ "view": front, "center": at, "radius": 10, "factor": 2 }));
    assert!(refused.unwrap_err().contains("Rebuild"));

    // Rebuild takes the open assembly as it is, saved or not, and a save after it changes nothing.
    assert!(matches!(s.link(), LinkState::Newer { .. }), "the open revision is newer than the drawing's");
    s.call("drawing_rebuild", json!({}));
    assert!(s.assembly().is_dirty(), "Rebuild saves nothing");
    assert_eq!(s.link(), LinkState::Current);
    s.call("assembly_save", json!({ "path": s.path("rig.dwasm") }));
    assert_eq!(s.link(), LinkState::Current);
    let placed = s.call("drawing_projected", json!({ "view": front, "direction": "right" }));
    assert!(placed["placed"].is_string(), "{placed}");
}

#[test]
fn placements_in_the_same_configuration_share_a_bom_row() {
    let mut s = Session::new("bom");
    let block = s.block("a.dwprt", 40.0);
    s.call("make_assembly", json!({}));
    let placement = json!({ "translation": [60, 0, 0], "rotation": [0, 0, 0, 1] });
    let placed = s.call("insert_component", json!({ "paths": [block], "placement": placement }));
    let second: u64 = placed["inserted"].as_str().unwrap().parse().unwrap();
    // The second placement names Default, the configuration the first shows as saved.
    s.call("assembly_component_configuration", json!({ "component": second, "configuration": "Default" }));
    s.call("assembly_save", json!({ "path": s.path("rig.dwasm") }));
    let drawn = s.call("assembly_make_drawing", json!({}));
    let bom = &drawn["drawing"]["sheets"][0]["tables"][0]["bom"];
    assert_eq!(bom.as_array().map(Vec::len), Some(1), "{bom}");
    assert_eq!(bom[0]["quantity"], 2, "{bom}");
}

#[test]
fn configuration_tools_refuse_ids_past_the_largest() {
    let mut s = Session::new("ids");
    s.block("a.dwprt", 40.0);
    s.call("make_assembly", json!({}));
    let added = s.call("assembly_explode_step", json!({ "paths": ["2"], "direction": [0, 0, 1], "distance": 30 }));
    let step = added["added"].as_u64().unwrap();
    let wrapped = step + (1u64 << 32);
    assert!(s.try_call("assembly_edit_explode_step", json!({ "step": wrapped, "distance": 40 })).is_err());
    assert!(s.try_call("assembly_delete_explode_step", json!({ "step": wrapped })).is_err());
    let explode = &s.assembly().assembly().explode;
    assert_eq!((explode.len(), explode[0].distance), (1, 30.0), "step {step} is untouched");
    let component = 2u64 + (1u64 << 32);
    let refused =
        s.try_call("assembly_component_configuration", json!({ "component": component, "configuration": "Default" }));
    assert!(refused.is_err());
    assert!(s.assembly().assembly().sources.iter().all(|x| x.document.configuration.is_none()));
}

#[test]
fn kernel_body_and_placed_bodies_adapters_match_on_catallax_view_section_and_rebuild() {
    use soliddraft_drawing::assembly::{
        AssemblyModel, BomRow, NewAssemblyDrawing, make_assembly_drawing, new_assembly_section, update_assembly_drawing,
    };
    use soliddraft_drawing::display::layout_sheet;
    use soliddraft_drawing::placed::PlacedPart;
    use soliddraft_drawing::{
        AnnotationKind, AnnotationState, Command, ContentHash, DocKind, DocRef, DocumentId, DrawingMeta, HiddenLines,
        KernelBody, NewDrawing, PART_VISIBILITY, Part, PartIndex, Rigid, Scale, Template, apply, derived, export,
        make_drawing, update_from_model,
    };
    use soliddraft_kernel_api::Vec3;
    use soliddraft_kernel_api::drawing::{StandardView, ViewSpec};
    use soliddraft_kernel_catallax::CatallaxKernel;
    use soliddraft_model::sketch::{P2, Sketch, solve::solve};
    use soliddraft_model::{
        Command as ModelCommand, DatumPlane, Document as PartDoc, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind,
        ProfileSource, SketchFeature, SketchPlane,
    };
    use std::sync::Arc;

    let build_box = |kernel: &Arc<CatallaxKernel>, w: f64, d: f64, h: f64| {
        let mut doc = PartDoc::new("Box", kernel.clone());
        let mut sketch = Sketch::new();
        sketch.rectangle(P2::new(0.0, 0.0), w, d).unwrap();
        solve(&mut sketch, None, true);
        let s = doc
            .execute(ModelCommand::AddFeature {
                kind: FeatureKind::Sketch(SketchFeature {
                    plane: SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 },
                    sketch,
                }),
                name: None,
                position: None,
                via_assistant: false,
            })
            .unwrap()
            .created
            .unwrap();
        doc.execute(ModelCommand::AddFeature {
            kind: FeatureKind::Extrude(ExtrudeFeature {
                profile: ProfileSource::Sketch { feature: s },
                operation: ExtrudeOp::Boss,
                end: EndCondition::Blind { depth: h },
                reverse: false,
                options: Default::default(),
            }),
            name: None,
            position: None,
            via_assistant: false,
        })
        .unwrap();
        doc
    };

    let kernel = Arc::new(CatallaxKernel::new());
    let base_v1 = build_box(&kernel, 80.0, 40.0, 10.0);
    let base_v2 = build_box(&kernel, 100.0, 40.0, 10.0);
    let post = build_box(&kernel, 16.0, 16.0, 30.0);

    // 1. KernelBody adapter: proved view, section, preview refusal on export, and rebuild.
    let part_v1 = Part {
        geometry: Box::new(KernelBody::new(kernel.as_ref(), base_v1.body().unwrap())),
        digest: base_v1.semantic_hash(),
        dimensions: Vec::new(),
        namer: None,
        preview: false,
        source: Default::default(),
        requirements: Default::default(),
    };
    let mut part_drawing = make_drawing(
        &part_v1,
        &NewDrawing {
            model: DocRef::new(base_v1.id(), DocKind::Part, "base.dwprt", part_v1.digest.clone()),
            template: Template::by_id("iso-a3").unwrap(),
            meta: DrawingMeta { title: "Base".into(), ..DrawingMeta::default() },
            views: vec![StandardView::Front],
            scale: Some(Scale::FULL),
            hidden: HiddenLines::Visible,
            model_items: false,
            centre_marks: false,
            requirements: false,
        },
    )
    .unwrap()
    .drawing;
    let part_front = part_drawing.sheets[0].views[0].id;
    let index = PartIndex::build(&part_v1).unwrap();
    let line =
        derived::cutting_line(&part_drawing, &part_v1, &index, part_front, Vec3::new(0.0, 0.0, 5.0), false).unwrap();
    let (part_sec, _) =
        derived::new_section(&part_drawing, &part_v1, &index, 0, part_front, line, false, None).unwrap();
    assert_eq!(part_sec.geometry.hatch.len(), 1);
    assert!(!part_sec.geometry.unproved && part_sec.geometry.catallax);
    apply(&mut part_drawing, &Command::PlaceView { sheet: 0, view: part_sec }).unwrap();

    let preview_v2 = Part {
        geometry: Box::new(KernelBody::new(kernel.as_ref(), base_v2.body().unwrap())),
        digest: base_v2.semantic_hash(),
        dimensions: Vec::new(),
        namer: None,
        preview: true,
        source: Default::default(),
        requirements: Default::default(),
    };
    update_from_model(&mut part_drawing, &preview_v2).unwrap();
    assert!(part_drawing.sheets[0].views.iter().all(|v| v.geometry.unproved && v.geometry.coarse));
    let preview_list = layout_sheet(&part_drawing, 0);
    assert!(preview_list.unproved);
    assert!(export::bytes(&preview_list, export::Format::Svg, "Base").is_err(), "unproved preview must not export");
    let part_v2 = Part {
        geometry: Box::new(KernelBody::new(kernel.as_ref(), base_v2.body().unwrap())),
        digest: base_v2.semantic_hash(),
        dimensions: Vec::new(),
        namer: None,
        preview: false,
        source: Default::default(),
        requirements: Default::default(),
    };
    update_from_model(&mut part_drawing, &part_v2).unwrap();
    assert!(part_drawing.sheets[0].views.iter().all(|v| !v.geometry.unproved && v.geometry.catallax));
    export::bytes(&layout_sheet(&part_drawing, 0), export::Format::Svg, "Base").unwrap();

    // 2. PlacedBodies adapter backed by KernelBody via PlacedPart::from_kernel: same view,
    //    section, inter-part visibility evidence, rebuild and balloon attachment.
    let asm_id = DocumentId::new();
    let make_model = |rev: &[u8], base_doc: &PartDoc, post_x: f64| AssemblyModel {
        reference: Some(DocRef::new(asm_id, DocKind::Assembly, "rig.dwasm", ContentHash::of_bytes(rev))),
        parts: vec![
            PlacedPart::from_kernel(kernel.as_ref(), base_doc.body().unwrap(), Rigid::IDENTITY, "2", "Base<1>"),
            PlacedPart::from_kernel(
                kernel.as_ref(),
                post.body().unwrap(),
                Rigid { translation: Vec3::new(post_x, -25.0, -5.0), ..Rigid::IDENTITY },
                "3",
                "Post<1>",
            ),
        ],
        items: vec![1, 2],
        exploded: Vec::new(),
        bom: vec![
            BomRow { item: 1, name: "Base".into(), file: "base.dwprt".into(), quantity: 1, ..Default::default() },
            BomRow { item: 2, name: "Post".into(), file: "post.dwprt".into(), quantity: 1, ..Default::default() },
        ],
        views: Default::default(),
        bom_view: String::new(),
    };
    let asm_v1 = make_model(b"v1", &base_v1, 0.0);
    let bodies = asm_v1.bodies(false).unwrap();
    let front_curves =
        soliddraft_drawing::DrawingGeometry::view_curves(&bodies, &ViewSpec::standard(StandardView::Front)).unwrap();
    assert!(!front_curves.unproved && front_curves.catallax);
    // The kernel views both parts together, so no mesh decides what hides what.
    assert!(!front_curves.approximate.contains(&PART_VISIBILITY.to_owned()), "{:?}", front_curves.approximate);

    let mut asm_drawing = make_assembly_drawing(
        &asm_v1,
        &NewAssemblyDrawing {
            template: Template::by_id("iso-a3").unwrap(),
            meta: DrawingMeta { title: "Rig".into(), ..DrawingMeta::default() },
            views: vec![StandardView::Front],
            scale: Some(Scale::FULL),
            balloons: true,
            exploded: false,
        },
    )
    .unwrap();
    let asm_front = asm_drawing.sheets[0].views[0].id;
    let asm_sec =
        new_assembly_section(&asm_drawing, &asm_v1, 0, asm_front, Vec3::new(0.0, 0.0, 5.0), false, false).unwrap();
    assert_eq!(asm_sec.geometry.hatch.len(), 2);
    apply(&mut asm_drawing, &Command::PlaceView { sheet: 0, view: asm_sec }).unwrap();
    export::bytes(&layout_sheet(&asm_drawing, 0), export::Format::Svg, "Rig").unwrap();

    let asm_v2 = make_model(b"v2", &base_v2, 20.0);
    let updated = update_assembly_drawing(&asm_drawing, &asm_v2).unwrap();
    apply(&mut asm_drawing, &Command::UpdateFromAssembly { drawing: Box::new(updated) }).unwrap();
    assert!(asm_drawing.views_match_pin());
    let balloons: Vec<_> =
        asm_drawing.sheets[0].annotations.iter().filter(|a| matches!(a.body, AnnotationKind::Balloon { .. })).collect();
    assert_eq!(balloons.len(), 2);
    assert!(balloons.iter().all(|b| b.state == AnnotationState::Ok));
}

/// A `w` x 20 x 100 plate with a corner on the origin and a hole of each diameter at each x,
/// all in one sketch: made at `path`, or the plate already there redrawn, its sketch entities
/// and features kept.
fn save_plate(path: &std::path::Path, w: f64, holes: [(f64, f64); 2]) {
    use soliddraft_model::sketch::{P2, Sketch, solve::solve};
    use soliddraft_model::{
        Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureKind, ProfileSource,
        SketchFeature, SketchPlane,
    };
    let kernel = std::sync::Arc::new(soliddraft_kernel_catallax::CatallaxKernel::new());
    let mut sketch = Sketch::new();
    sketch.rectangle(P2::new(w / 2.0, 10.0), w, 20.0).unwrap();
    for (x, diameter) in holes {
        sketch.circle_at(P2::new(x, 10.0), diameter).unwrap();
    }
    solve(&mut sketch, None, true);
    let plane = SketchPlane::Datum { datum: DatumPlane::Top, offset: 0.0 };
    let drawn = FeatureKind::Sketch(SketchFeature { plane, sketch });
    if path.exists() {
        let mut doc = Document::open(path, kernel).unwrap();
        let id = doc.features()[0].id;
        doc.execute(Command::EditFeature { id, kind: drawn }).unwrap();
        doc.save(path).unwrap();
        return;
    }
    let mut doc = Document::new("Plate", kernel);
    let add = |doc: &mut Document, kind| {
        doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
            .unwrap()
            .created
            .unwrap()
    };
    let feature = add(&mut doc, drawn);
    let extrude = ExtrudeFeature {
        profile: ProfileSource::Sketch { feature },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: 100.0 },
        reverse: false,
        options: Default::default(),
    };
    add(&mut doc, FeatureKind::Extrude(extrude));
    doc.save(path).unwrap();
}

/// A plate's width between its left and right edges, the same from a point along the right
/// edge, the distance between its two like holes and the second hole's diameter, as the
/// plate is resized, its holes pass each other and another part replaces it.
#[test]
fn dimensions_stay_on_their_own_edges_when_the_part_changes() {
    use soliddraft_drawing::{
        Anchor, Annotation, AnnotationKind, AnnotationState, Attach, Command, DimValue, Dimension, DimensionKind,
        LinearOrientation,
    };
    use soliddraft_kernel_api::Vec3;
    let mut s = Session::new("resized");
    let (part, other, assembly) = (s.path("plate.dwprt"), s.path("other.dwprt"), s.path("rig.dwasm"));
    save_plate(part.as_ref(), 40.0, [(10.0, 2.0), (30.0, 2.0)]);
    save_plate(other.as_ref(), 120.0, [(10.0, 2.0), (30.0, 2.0)]);
    s.call("open", json!({ "path": part }));
    let made = s.call("make_assembly", json!({}));
    let component = made["assembly"]["components"][0]["path"].clone();
    s.call("assembly_save", json!({ "path": assembly }));
    s.call("assembly_make_drawing", json!({ "views": ["top"] }));

    let doc = &mut s.state.drawing.session.as_mut().unwrap().doc;
    let view = doc.drawing.sheets[0].views[0].clone();
    // The edge of the top face whose middle is `reach` from the point at `x`: a side of the
    // plate, or a hole's rim by its radius.
    let anchor = |x: f64, reach: f64, attach: Attach| {
        let point = Vec3::new(x, 10.0, 100.0);
        let curve = view.geometry.curves.iter().find(|c| {
            let middle = c.source.fingerprint.point;
            (middle.z - 100.0).abs() < 1e-6 && (middle.distance(point) - reach).abs() < 1e-6
        });
        let entity = curve.unwrap_or_else(|| panic!("no edge at {point:?}")).source.clone();
        Anchor { entity, attach, cached: Default::default() }
    };
    let level = DimensionKind::Linear { orientation: LinearOrientation::Horizontal };
    let left = anchor(0.0, 0.0, Attach::Mid);
    let free = Attach::Point { at: Vec3::new(40.0, 5.0, 100.0) };
    for (kind, value, anchors) in [
        (level, 40.0, vec![left.clone(), anchor(40.0, 0.0, Attach::Mid)]),
        (level, 40.0, vec![left, anchor(40.0, 0.0, free)]),
        (level, 20.0, vec![anchor(10.0, 1.0, Attach::Centre), anchor(30.0, 1.0, Attach::Centre)]),
        (DimensionKind::Diameter, 2.0, vec![anchor(30.0, 1.0, Attach::Centre)]),
    ] {
        let annotation = Annotation {
            id: doc.drawing.next_annotation_id(),
            view: view.id,
            body: AnnotationKind::Dimension(Dimension::measured(kind, value, 2)),
            anchors,
            placement: Default::default(),
            style: Default::default(),
            state: AnnotationState::Ok,
            source: None,
        };
        doc.apply(Command::AddAnnotation { annotation }, None).unwrap();
    }

    // Each change of the part, and then what the width, the holes' distance and the
    // diameter read.
    type Plate = (f64, [(f64, f64); 2]);
    let changes: [(Option<Plate>, [f64; 3]); 3] = [
        (Some((200.0, [(34.0, 2.0), (30.0, 2.0)])), [200.0, 4.0, 2.0]),
        (Some((45.0, [(36.0, 2.0), (30.0, 6.0)])), [45.0, 6.0, 6.0]),
        (None, [120.0, 20.0, 2.0]),
    ];
    for (resized, [width, apart, diameter]) in changes {
        if let Some((w, holes)) = resized {
            s.call("assembly_show_part", json!({}));
            s.call("new_part", json!({}));
            save_plate(part.as_ref(), w, holes);
            s.call("show_assembly", json!({}));
            s.call("assembly_update", json!({}));
        } else {
            s.call("show_assembly", json!({}));
            s.call("assembly_replace", json!({ "path": component, "with": other }));
        }
        s.call("assembly_save", json!({ "path": assembly }));
        s.call("drawing_rebuild", json!({}));
        let drawing = &s.state.drawing.session.as_ref().unwrap().doc.drawing;
        let read: Vec<_> = drawing.sheets[0]
            .annotations
            .iter()
            .filter_map(|a| match &a.body {
                AnnotationKind::Dimension(Dimension { value: DimValue::Measured { value }, .. }) => {
                    Some((*value, matches!(a.state, AnnotationState::Dangling { .. })))
                }
                _ => None,
            })
            .collect();
        // The point the second width is taken from goes with its edge.
        let expected = [(width, false), (width, false), (apart, false), (diameter, false)];
        assert_eq!(read, expected, "width {width}");
    }
}

/// A panel stands behind a low block and two copies of a pin, all in front of its foot.
/// Seen from the front, the block hides the panel's bottom edges from x 10 to 30 and the
/// pins, of radius 3 at x 5 and 35, from 2 to 8 and from 32 to 38: of each 40 mm edge,
/// 32 mm is hidden and 8 mm is visible, exactly and with no mesh in the view. The block
/// is of another kernel session, and a cancel ends the view.
#[test]
fn parts_of_an_assembly_hide_each_other_exactly() {
    use soliddraft_drawing::placed::{PlacedBodies, PlacedPart};
    use soliddraft_drawing::{DrawingGeometry, Rigid};
    use soliddraft_kernel_api::drawing::{Curve3, StandardView, ViewSpec};
    use soliddraft_kernel_api::{Extrude, Interrupt, Kernel, OpTag, Plane, Point2, Profile, Vec3};
    use soliddraft_kernel_catallax::CatallaxKernel;

    let solid = |k: &CatallaxKernel, profile: Profile, depth: f64| {
        let base = k.create_body_from_profile(&OpTag::new("profile"), &profile).unwrap();
        k.extrude(&OpTag::new("body"), base.body, &Extrude { distance: depth, direction: None }).unwrap().body
    };
    let (one, two) = (CatallaxKernel::new(), CatallaxKernel::new());
    let panel = solid(&one, Profile::rectangle(Plane::XY, Point2::new(20.0, 25.0), 40.0, 10.0), 30.0);
    let pin = solid(&one, Profile::circle(Plane::XY, Point2::new(0.0, 0.0), 3.0), 17.0);
    let block = solid(&two, Profile::rectangle(Plane::XY, Point2::new(20.0, 5.0), 20.0, 10.0), 10.0);
    let at = |x, y, z| Rigid { translation: Vec3::new(x, y, z), ..Rigid::IDENTITY };
    let parts = || {
        PlacedBodies::new(vec![
            PlacedPart::from_kernel(&one, panel, Rigid::IDENTITY, "1", "Panel<1>"),
            PlacedPart::from_kernel(&two, block, at(0.0, 0.0, -5.0), "2", "Block<1>"),
            PlacedPart::from_kernel(&one, pin, at(5.0, 5.0, -5.0), "3", "Pin<1>"),
            PlacedPart::from_kernel(&one, pin, at(35.0, 5.0, -5.0), "4", "Pin<2>"),
        ])
        .unwrap()
    };
    let front = ViewSpec::standard(StandardView::Front);
    let view = parts().view_curves(&front).unwrap();
    assert!(view.approximate.is_empty() && view.catallax && !view.unproved, "{:?}", view.approximate);
    let panel_faces = parts().topology().unwrap();
    let owner = |curve: &soliddraft_kernel_api::drawing::ViewCurve| {
        let soliddraft_kernel_api::drawing::CurveSource::Edge(edge) = curve.source else { return None };
        let edge = panel_faces.edges.iter().find(|e| e.id == edge)?;
        let face = panel_faces.faces.iter().find(|f| f.edges.contains(&edge.id))?;
        face.origins.first().and_then(|o| o.tag.0.split_once('/')).map(|(component, _)| component.to_owned())
    };
    let (mut visible, mut hidden) = (0.0, 0.0);
    for curve in &view.curves {
        assert!(!curve.approximate && !curve.uncertain, "{curve:?}");
        let Curve3::Line { a, b } = curve.curve else { continue };
        if a.z.abs() < 1e-9 && b.z.abs() < 1e-9 && a.y == b.y && owner(curve).as_deref() == Some("1") {
            *(if curve.visible { &mut visible } else { &mut hidden }) += (b.x - a.x).abs();
        }
    }
    assert!((visible - 16.0).abs() < 1e-9 && (hidden - 64.0).abs() < 1e-9, "{visible} visible, {hidden} hidden");

    let stop = Interrupt::new();
    stop.stop();
    assert!(stop.run(|| parts().view_curves(&front)).is_err(), "a cancel ends the view");
}

/// A shaft with 40 fins and a plate with 15 x 15 holes cost about half of what a part's
/// own drawing may spend. In an assembly, once or twice seen from two sides, each keeps
/// its hidden lines, has no undecided line and is not named as incomplete.
#[test]
fn costly_parts_keep_their_hidden_lines_in_an_assembly_view() {
    use soliddraft_drawing::placed::{PlacedBodies, PlacedPart, ViewCache};
    use soliddraft_drawing::{DrawingGeometry, Rigid};
    use soliddraft_kernel_api::drawing::{CurveSource, SectionSpec, StandardView, ViewSpec};
    use soliddraft_kernel_api::{
        BodyId, Extrude, Kernel, Loop, OpTag, PlacedSolid, Plane, Point2, Profile, Revolve, Segment, Vec3,
    };
    use soliddraft_kernel_catallax::CatallaxKernel;

    let k = CatallaxKernel::new();
    let tag = OpTag::new;

    let mut outline = vec![(0.0, 0.0), (10.0, 0.0)];
    for i in 0..40 {
        let z = f64::from(4 * i);
        outline.extend([(10.0, z + 1.0), (30.0, z + 1.0), (30.0, z + 3.0), (10.0, z + 3.0)]);
    }
    outline.extend([(10.0, 160.0), (0.0, 160.0)]);
    // The outline is in (radius, height); the ZX plane counts height first.
    let at = |i: usize| Point2::new(outline[i % outline.len()].1, outline[i % outline.len()].0);
    let lines = (0..outline.len()).map(|i| Segment::Line { from: at(i), to: at(i + 1) }).collect();
    let section = Profile { plane: Plane::ZX, outer: Loop(lines), holes: Vec::new() };
    let section = k.create_body_from_profile(&tag("section"), &section).unwrap();
    let turn = Revolve { axis_origin: Vec3::ZERO, axis_direction: Vec3::Z, angle_deg: 360.0 };
    let shaft = k.revolve(&tag("shaft"), section.body, &turn).unwrap().body;

    let h = std::f64::consts::FRAC_1_SQRT_2;
    let check = |what: &str, body: BodyId, gap: f64| {
        let turned = Rigid { rotation: [h, 0.0, 0.0, h], translation: Vec3::new(gap, 0.0, 0.0) };
        for copies in 1..=2 {
            let parts = [Rigid::IDENTITY, turned].into_iter().take(copies).enumerate();
            let parts = parts.map(|(i, place)| {
                PlacedPart::from_kernel(&k, body, place, format!("{}", i + 2), format!("{what}<{}>", i + 1))
            });
            let named = ViewCache::default();
            let bodies = PlacedBodies::new(parts.collect()).unwrap().cached_in(named.clone());
            let view = bodies.view_curves(&ViewSpec::standard(StandardView::Isometric)).unwrap();
            assert_eq!(named.incomplete(), Vec::<String>::new(), "{what} x{copies}");
            let undecided = view.curves.iter().filter(|c| c.uncertain).count();
            assert_eq!(undecided, 0, "{what} x{copies}: undecided lines");
            for copy in 0..copies {
                let hidden = view.curves.iter().filter(|c| {
                    let CurveSource::Edge(edge) = c.source else { return false };
                    !c.visible && bodies.edge_of(edge).is_some_and(|(part, _)| part == copy)
                });
                assert!(hidden.count() > 100, "{what} x{copies}: copy {copy} shows see-through");
            }
        }
    };
    check("Shaft", shaft, 90.0);

    // Behind a section that cuts only a block beside it, the turned shaft is drawn by its own
    // view, which sees it as exactly as the view of all the parts does.
    let section =
        k.create_body_from_profile(&tag("square"), &Profile::rectangle(Plane::XY, Point2::new(0.0, 0.0), 20.0, 20.0));
    let block = k.extrude(&tag("block"), section.unwrap().body, &Extrude { distance: 20.0, direction: None }).unwrap();
    let centre = Vec3::new(400.0, 200.0, 100.0);
    let named = ViewCache::default();
    let bodies = PlacedBodies::new(vec![
        PlacedPart::from_kernel(&k, block.body, Rigid { translation: centre, ..Rigid::IDENTITY }, "2", "Block<1>"),
        PlacedPart::from_kernel(
            &k,
            shaft,
            Rigid { rotation: [h, 0.0, 0.0, h], translation: Vec3::new(0.0, 160.0, 0.0) },
            "3",
            "Shaft<1>",
        ),
    ]);
    let bodies = bodies.unwrap().cached_in(named.clone());
    let view = ViewSpec::standard(StandardView::Isometric);
    let origin = centre + Vec3::new(0.0, 0.0, 10.0);
    let cut = bodies.section_view(&SectionSpec { view, origin, along: None }).unwrap();
    assert_eq!((cut.regions.len(), named.incomplete()), (1, Vec::new()));
    let shaft_lines = cut.curves.curves.iter().filter(|c| {
        let CurveSource::Edge(edge) = c.source else { return false };
        bodies.edge_of(edge).is_some_and(|(part, _)| part == 1)
    });
    let (visible, hidden): (Vec<_>, Vec<_>) = shaft_lines.partition(|c| c.visible);
    assert!(!visible.is_empty() && hidden.len() > 100, "{} visible, {} hidden", visible.len(), hidden.len());
    assert!(visible.iter().chain(&hidden).all(|c| !c.approximate), "a turned part behind a section is exact");

    // The plate's face list alone is past what a rebuild may spend, so no drawing can
    // hold it: it is checked on the kernel's view of the placed solids.
    let mut face = Profile::rectangle(Plane::XY, Point2::new(0.0, 0.0), 155.0, 155.0);
    for i in 0..225 {
        let centre = Point2::new(f64::from(10 * (i % 15) - 70), f64::from(10 * (i / 15) - 70));
        face.holes.push(Profile::circle(Plane::XY, centre, 2.5).outer);
    }
    let face = k.create_body_from_profile(&tag("face"), &face).unwrap();
    let plate = k.extrude(&tag("plate"), face.body, &Extrude { distance: 8.0, direction: None }).unwrap().body;
    let solid = k.view_solid(plate).unwrap().expect("an exact solid");
    let placed = [([0.0; 3], [0.0, 0.0, 0.0, 1.0]), ([190.0, 0.0, 0.0], [h, 0.0, 0.0, h])]
        .map(|(translation, rotation)| PlacedSolid { solid: solid.clone(), translation, rotation });
    for copies in 1..=2 {
        let view = k.assembly_view(&placed[..copies], &ViewSpec::standard(StandardView::Isometric)).unwrap();
        for (copy, instance) in view.instances.into_iter().enumerate() {
            let curves = instance.curves.expect("the view's own curves");
            assert!(curves.iter().all(|c| !c.uncertain), "plate x{copies}: copy {copy} has undecided lines");
            assert!(curves.iter().filter(|c| !c.visible).count() > 100, "plate x{copies}: copy {copy} see-through");
        }
    }
}

/// The window's Make drawing works the views out on another thread and opens the drawing
/// when they arrive. The parts are rebuilt there too: the document holds no rebuilt part
/// until then. Its Cancel is tested where the job can be held, in `drawing/job.rs`.
#[test]
fn a_drawing_made_from_the_window_is_worked_out_off_the_interface_thread() {
    use egui_dock::DockState;
    use egui_kittest::Harness;
    use soliddraft_app::app::Tab;
    use soliddraft_app::assembly::{self, AssemblyAction};
    use soliddraft_app::assembly_files::{FilesAction, drawing};
    use soliddraft_assembly::ExactInput;

    let mut first = Session::new("cancel");
    first.block("block.dwprt", 40.0);
    first.call("make_assembly", json!({}));
    first.call("assembly_save", json!({ "path": first.path("cancel.dwasm") }));
    // Opened afresh, so that no part of it is rebuilt yet.
    let mut s = Session::new("cancel-window");
    s.call("open", json!({ "path": first.path("cancel.dwasm") }));
    let rebuilt = |state: &AppState| {
        let doc = &state.assembly.session.as_ref().expect("an assembly is open").doc;
        let part = doc.placed_occurrences()[0].definition;
        matches!(doc.exact_input(part), Ok(ExactInput::Built(_)))
    };
    assert!(!rebuilt(&s.state));
    let mut harness = Harness::new_ui_state(|ui, state: &mut AppState| drawing::job::window(ui.ctx(), state), s.state);
    let start = |harness: &mut Harness<'_, AppState>| {
        let mut dock = DockState::new(vec![Tab::Assembly]);
        let make = AssemblyAction::Files(FilesAction::MakeDrawing);
        assembly::apply(harness.state_mut(), &mut dock, make);
        assert!(harness.state().assembly.drawing_job.is_some(), "{:?}", harness.state().note.as_ref().map(|n| &n.text));
        assert!(!rebuilt(harness.state()), "the part was rebuilt on the interface thread");
    };
    start(&mut harness);
    let started = std::time::Instant::now();
    while harness.state().assembly.drawing_job.is_some() {
        assert!(started.elapsed().as_secs() < 600, "the drawing did not arrive");
        std::thread::sleep(std::time::Duration::from_millis(5));
        harness.step();
    }
    let said = harness.state().note.as_ref().map(|n| n.text.clone()).unwrap_or_default();
    assert!(harness.state().drawing.session.is_some() && said.contains("1 BOM row"), "{said}");
    assert!(rebuilt(harness.state()), "the rebuilt part was not kept");
}
