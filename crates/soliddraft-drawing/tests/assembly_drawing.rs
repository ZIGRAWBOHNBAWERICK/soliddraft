//! Drawings of assemblies: boxes from a kernel of boxes, placed, drawn with a bill of
//! materials and balloons, saved and read back, exported, and brought up to date after a
//! part moves and another goes; then projected, section and detail views of them.

mod support;

use std::sync::Arc;

use soliddraft_drawing::assembly::{
    AssemblyModel, BomRow, NewAssemblyDrawing, as_part, make_assembly_drawing, new_assembly_detail,
    new_assembly_projected, new_assembly_section, update_assembly_drawing,
};
use soliddraft_drawing::display::{Item, Owner, layout_sheet};
use soliddraft_drawing::file::{FileMeta, from_bytes, to_bytes};
use soliddraft_drawing::placed::{PlacedPart, component_of};
use soliddraft_drawing::project;
use soliddraft_drawing::{
    AlignAxis, Anchor, Annotation, AnnotationKind, AnnotationState, Attach, Boundary, Command, ContentHash, CurveKind,
    DimValue, Dimension, DimensionKind, DocKind, DocRef, DocumentId, Drawing, DrawingMeta, FoldDirection,
    LinearOrientation, PartIndex, Rigid, Scale, TableKind, Template, Units, ViewKind, apply, derived,
};
use soliddraft_kernel_api::Vec3;
use soliddraft_kernel_api::drawing::StandardView;
use support::BoxKernel;

/// A box of `size` with a corner at the origin, placed with that corner at `at`.
fn cuboid<'k>(k: &'k BoxKernel, path: &str, at: Vec3, size: Vec3) -> PlacedPart<'k> {
    let body = k.add("f1", Vec3::ZERO, size);
    PlacedPart::new(
        Arc::new(k.geometry(body)),
        Rigid { translation: at, ..Rigid::IDENTITY },
        path,
        format!("Part<{path}>"),
    )
}

fn model<'k>(revision: &[u8], parts: Vec<(PlacedPart<'k>, u32)>) -> AssemblyModel<'k> {
    let reference = DocRef::new(DocumentId::new(), DocKind::Assembly, "rig.dwasm", ContentHash::of_bytes(revision));
    let mut bom = vec![
        BomRow { item: 1, name: "Base".into(), file: "parts/base.dwprt".into(), quantity: 1, ..Default::default() },
        BomRow { item: 2, name: "Post".into(), file: "parts/post.dwprt".into(), quantity: 0, ..Default::default() },
    ];
    bom[1].quantity = parts.iter().filter(|(_, i)| *i == 2).count() as u32;
    let items = parts.iter().map(|(_, i)| *i).collect();
    AssemblyModel {
        reference: Some(reference),
        parts: parts.into_iter().map(|(p, _)| p).collect(),
        items,
        exploded: Vec::new(),
        bom,
        views: Default::default(),
        bom_view: String::new(),
    }
}

fn base(k: &BoxKernel) -> (PlacedPart<'_>, u32) {
    (cuboid(k, "2", Vec3::ZERO, Vec3::new(100.0, 60.0, 10.0)), 1)
}

fn post<'k>(k: &'k BoxKernel, path: &str, x: f64) -> (PlacedPart<'k>, u32) {
    (cuboid(k, path, Vec3::new(x, 20.0, 10.0), Vec3::new(20.0, 20.0, 60.0)), 2)
}

fn texts(drawing: &soliddraft_drawing::Drawing) -> Vec<String> {
    layout_sheet(drawing, 0)
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Text(t) => Some(t.text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn an_assembly_drawing_has_views_a_bom_and_balloons_that_follow_the_assembly() {
    let template = Template::builtin().remove(0);
    let new = NewAssemblyDrawing {
        template,
        meta: DrawingMeta { title: "Rig".into(), ..DrawingMeta::default() },
        views: vec![StandardView::Isometric, StandardView::Front],
        scale: None,
        balloons: true,
        exploded: false,
    };
    let k = BoxKernel::new();
    let first = model(b"r1", vec![base(&k), post(&k, "3", 10.0), post(&k, "4", 70.0)]);
    let mut drawing = make_assembly_drawing(&first, &new).unwrap();
    assert_eq!(drawing.model.kind, DocKind::Assembly);
    assert!(drawing.views_match_pin());

    // Both views have line work, each curve owned by an occurrence; the posts hide part
    // of the base's far edges in the front view, so some line work is hidden.
    let sheet = &drawing.sheets[0];
    assert_eq!(sheet.views.len(), 2);
    for v in &sheet.views {
        assert!(!v.geometry.curves.is_empty());
        assert!(
            v.geometry
                .curves
                .iter()
                .all(|c| component_of(&c.source.feature).is_some_and(|o| ["2", "3", "4"].contains(&o)))
        );
        assert!(v.geometry.catallax, "every part's line work is its kernel's own");
    }
    let front = &sheet.views[1].geometry;
    assert!(front.curves.iter().any(|c| !c.visible), "the posts hide some of the base");

    // The BOM lists both parts with their quantities, and each row has a balloon.
    let bom = sheet.tables.iter().find(|t| t.kind == TableKind::Bom).unwrap();
    assert_eq!(bom.bom.iter().map(|r| (r.item, r.quantity)).collect::<Vec<_>>(), vec![(1, 1), (2, 2)]);
    assert_eq!(bom.bom.iter().map(|r| r.file.as_str()).collect::<Vec<_>>(), ["base.dwprt", "post.dwprt"]);
    let balloons: Vec<(u32, String)> = sheet
        .annotations
        .iter()
        .filter_map(|a| match &a.body {
            AnnotationKind::Balloon { item, occurrence, .. } => Some((*item, occurrence.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(balloons, vec![(1, "2".to_owned()), (2, "3".to_owned())]);
    let shown = texts(&drawing);
    for t in ["BILL OF MATERIALS", "Base", "Post", "base.dwprt", "1", "2"] {
        assert!(shown.iter().any(|s| s == t), "{t} is on the sheet: {shown:?}");
    }
    // Balloons sit outside the view and clear of each other.
    let iso = &sheet.views[0];
    let ps: Vec<_> = sheet.annotations.iter().filter(|a| a.view == iso.id).map(|a| a.placement).collect();
    let [x0, y0, x1, y1] = iso.geometry.bbox;
    for p in &ps {
        assert!(p.u < x0 || p.u > x1 || p.v < y0 || p.v > y1, "{p:?} outside {:?}", iso.geometry.bbox);
    }
    assert!(((ps[0].u - ps[1].u).powi(2) + (ps[0].v - ps[1].v).powi(2)).sqrt() > 9.0);

    // Saved and read back, the drawing is the same; it exports with its table.
    let meta = FileMeta::new("boxes", Units::Millimetre);
    let bytes = to_bytes(&drawing, &meta).unwrap();
    let (back, _) = from_bytes(&bytes).unwrap();
    assert_eq!(back, drawing);

    let mut older = serde_json::to_value(&drawing).unwrap();
    older["sheets"][0]["tables"][0]["bom"][0]["file"] = serde_json::json!(r"C:\private\base.dwprt");
    let loaded = Drawing::from_json(&older.to_string()).unwrap();
    assert_eq!(loaded.sheets[0].tables[0].bom, bom.bom);

    soliddraft_drawing::export::check_sheet(&back, &back.sheets[0]).expect("the kernels' line work exports");
    let svg = soliddraft_drawing::export::svg::svg(&layout_sheet(&back, 0));
    assert!(svg.contains("BILL OF MATERIALS"));

    // A later change: the second post moves, the first goes, a third part arrives.
    let mut parts = vec![base(&k), post(&k, "4", 40.0)];
    parts.push((cuboid(&k, "5", Vec3::new(0.0, 0.0, 70.0), Vec3::new(100.0, 60.0, 5.0)), 3));
    let mut second = model(b"r2", parts);
    second.reference.as_mut().unwrap().id = first.reference.as_ref().unwrap().id;
    second.bom.push(BomRow {
        item: 3,
        name: "Lid".into(),
        file: "parts/lid.dwprt".into(),
        quantity: 1,
        ..Default::default()
    });
    let updated = update_assembly_drawing(&drawing, &second).unwrap();
    apply(&mut drawing, &Command::UpdateFromAssembly { drawing: Box::new(updated) }).unwrap();
    assert!(drawing.views_match_pin());
    let sheet = &drawing.sheets[0];
    let state_of = |occurrence: &str| {
        sheet
            .annotations
            .iter()
            .find(|a| matches!(&a.body, AnnotationKind::Balloon { occurrence: o, .. } if o == occurrence))
            .map(|a| a.state.clone())
    };
    assert!(matches!(state_of("3"), Some(AnnotationState::Dangling { .. })), "the post it pointed at is gone");
    assert_eq!(state_of("5"), Some(AnnotationState::Ok), "the new part gets a balloon");
    assert_eq!(sheet.tables[0].bom.len(), 3);
    assert_eq!(
        sheet.tables[0].bom.iter().map(|row| row.file.as_str()).collect::<Vec<_>>(),
        ["base.dwprt", "post.dwprt", "lid.dwprt"]
    );
    let (reopened, _) = from_bytes(&to_bytes(&drawing, &meta).unwrap()).unwrap();
    assert_eq!(reopened.sheets[0].tables[0].bom, sheet.tables[0].bom);
    assert!(texts(&drawing).iter().any(|t| t == "Lid"));
}

/// Hatched areas of a view, in view square millimetres, largest first.
fn hatched(view: &soliddraft_drawing::View) -> Vec<f64> {
    let ring = |ps: &[soliddraft_kernel_api::Point2]| {
        let n = ps.len();
        ((0..n).map(|i| ps[i].u * ps[(i + 1) % n].v - ps[(i + 1) % n].u * ps[i].v).sum::<f64>() / 2.0).abs()
    };
    let mut areas: Vec<f64> =
        view.geometry.hatch.iter().map(|h| ring(&h.outer) - h.holes.iter().map(|l| ring(l)).sum::<f64>()).collect();
    areas.sort_by(|a, b| b.total_cmp(a));
    areas
}

fn owners(view: &soliddraft_drawing::View, kind: CurveKind) -> Vec<String> {
    let mut out: Vec<String> = view
        .geometry
        .curves
        .iter()
        .filter(|c| c.kind == kind)
        .filter_map(|c| component_of(&c.source.feature).map(str::to_owned))
        .collect();
    out.sort();
    out.dedup();
    out
}

#[test]
fn assembly_drawings_take_projected_section_and_detail_views_that_follow_the_assembly() {
    let template = Template::builtin().remove(0);
    let new = NewAssemblyDrawing {
        template,
        meta: DrawingMeta { title: "Rig".into(), ..DrawingMeta::default() },
        views: vec![StandardView::Front],
        // Full size leaves room beside the front for the derived views.
        scale: Some(Scale::FULL),
        balloons: true,
        exploded: false,
    };
    let mut k = BoxKernel::new();
    k.sections = true;
    let first = model(b"r1", vec![base(&k), post(&k, "3", 10.0), post(&k, "4", 70.0)]);
    let mut drawing = make_assembly_drawing(&first, &new).unwrap();
    let front = drawing.sheets[0].views[0].id;
    let scale = project::view_scale(&drawing, front).unwrap();

    // A projected view folded to the right of the front, aligned with it.
    let side = new_assembly_projected(&drawing, &first, 0, front, FoldDirection::Right).unwrap();
    assert!(matches!(side.kind, ViewKind::Projected { parent, .. } if parent == front));
    assert_eq!(side.alignment.map(|a| a.axis), Some(AlignAxis::Horizontal));
    assert!(side.position.u > drawing.sheets[0].views[0].position.u);
    assert_eq!(owners(&side, CurveKind::Edge), ["2", "3", "4"]);
    let side_id = side.id;
    apply(&mut drawing, &Command::PlaceView { sheet: 0, view: side }).unwrap();

    // Section A-A: a vertical cut through the first post, at x = 20. It cuts the base
    // (60 by 10) and the post (20 by 60), hatched one region each, and draws their cut
    // outlines; the second post is whole.
    let section = new_assembly_section(&drawing, &first, 0, front, Vec3::new(20.0, 30.0, 40.0), false, false).unwrap();
    assert!(matches!(&section.kind, ViewKind::Section { label, .. } if label == "A"));
    let areas = hatched(&section);
    assert_eq!(areas.len(), 2, "{areas:?}");
    let s2 = scale * scale;
    assert!((areas[0] - 1200.0 * s2).abs() < 1e-6 * areas[0], "{areas:?} at scale {scale}");
    assert!((areas[1] - 600.0 * s2).abs() < 1e-6 * areas[1], "{areas:?}");
    assert_eq!(owners(&section, CurveKind::Section), ["2", "3"]);
    let section_id = section.id;
    apply(&mut drawing, &Command::PlaceView { sheet: 0, view: section }).unwrap();

    // Detail B: the foot of the first post's right side, twice the front's size, inside its circle.
    // The circle reaches 6 model millimetres round a point 4 short of the post's side.
    let reach = 6.0 * scale;
    let detail = new_assembly_detail(&drawing, &first, 0, front, Vec3::new(26.0, 30.0, 10.0), reach, 2.0).unwrap();
    assert!(matches!(&detail.kind, ViewKind::Detail { label, .. } if label == "B"));
    let ratio = project::scale_in(&drawing, 0, &detail) / scale;
    assert!((ratio - 2.0).abs() < 1e-12);
    let Some(Boundary::Circle { center, radius }) = detail.geometry.outline.clone() else { panic!("a circle") };
    assert!(!detail.geometry.curves.is_empty());
    for c in &detail.geometry.curves {
        for el in c.path.elements() {
            if let Some(p) = el.end_point() {
                assert!((p.x - center.u).hypot(p.y - center.v) <= radius + 1e-6, "inside the circle");
            }
        }
    }
    assert_eq!(owners(&detail, CurveKind::Edge), ["2", "3"]);
    let detail_id = detail.id;
    apply(&mut drawing, &Command::PlaceView { sheet: 0, view: detail }).unwrap();

    // A cut that meets no part is refused by name.
    let err = new_assembly_section(&drawing, &first, 0, front, Vec3::new(500.0, 30.0, 40.0), false, false).unwrap_err();
    assert!(err.to_string().contains("no part"), "{err}");

    // Saved and read back, the views are the same.
    let meta = FileMeta::new("boxes", Units::Millimetre);
    let (mut drawing, _) = from_bytes(&to_bytes(&drawing, &meta).unwrap()).unwrap();
    assert_eq!(drawing.sheets[0].views.len(), 4);

    // The first post moves clear of the cut: the section now cuts the base alone, the
    // detail shows the base alone and the projected view follows.
    let mut second = model(b"r2", vec![base(&k), post(&k, "3", 40.0), post(&k, "4", 70.0)]);
    second.reference.as_mut().unwrap().id = first.reference.as_ref().unwrap().id;
    let updated = update_assembly_drawing(&drawing, &second).unwrap();
    apply(&mut drawing, &Command::UpdateFromAssembly { drawing: Box::new(updated) }).unwrap();
    assert!(drawing.views_match_pin());
    let view = |id| drawing.view(id).unwrap().clone();
    assert_eq!(hatched(&view(section_id)).len(), 1);
    assert_eq!(owners(&view(section_id), CurveKind::Section), ["2"]);
    assert_eq!(owners(&view(detail_id), CurveKind::Edge), ["2"]);
    assert_eq!(owners(&view(side_id), CurveKind::Edge), ["2", "3", "4"]);

    // Later work on top: a detail of the section keeps the hatch, clipped to its circle.
    let more = new_assembly_detail(&drawing, &second, 0, section_id, Vec3::new(20.0, 30.0, 5.0), 10.0, 2.0).unwrap();
    assert!(!more.geometry.hatch.is_empty());
    assert!(more.geometry.hatch.iter().all(|h| h.clip.is_some()));
    apply(&mut drawing, &Command::PlaceView { sheet: 0, view: more }).unwrap();
    let svg = soliddraft_drawing::export::svg::svg(&layout_sheet(&drawing, 0));
    assert!(svg.contains("SECTION A-A") || svg.contains("A-A"), "the section is labelled");
}

/// A drawing of `model` on `template` with the views asked for, ballooned.
fn drawing_of(
    model: &AssemblyModel<'_>,
    template: &str,
    views: Vec<StandardView>,
    scale: Option<Scale>,
) -> soliddraft_drawing::Drawing {
    let new = NewAssemblyDrawing {
        template: Template::by_id(template).unwrap(),
        meta: DrawingMeta { title: "Rig".into(), ..DrawingMeta::default() },
        views,
        scale,
        balloons: true,
        exploded: false,
    };
    make_assembly_drawing(model, &new).unwrap()
}

/// The same assembly at a later revision.
fn later<'k>(first: &AssemblyModel<'_>, revision: &[u8], parts: Vec<(PlacedPart<'k>, u32)>) -> AssemblyModel<'k> {
    let mut next = model(revision, parts);
    next.reference.as_mut().unwrap().id = first.reference.as_ref().unwrap().id;
    next
}

#[test]
fn a_derived_view_refuses_an_assembly_revision_its_drawing_does_not_show() {
    let k = BoxKernel::new();
    let first = model(b"r1", vec![base(&k), post(&k, "3", 10.0)]);
    let drawing = drawing_of(&first, "iso-a3", vec![StandardView::Front], Some(Scale::FULL));
    let front = drawing.sheets[0].views[0].id;
    // The assembly changed since the drawing was made: its views still show r1.
    let second = later(&first, b"r2", vec![base(&k), post(&k, "3", 60.0)]);
    let at = Vec3::new(20.0, 30.0, 40.0);
    for refused in [
        new_assembly_projected(&drawing, &second, 0, front, FoldDirection::Right).map(|_| ()),
        new_assembly_section(&drawing, &second, 0, front, at, false, false).map(|_| ()),
        new_assembly_detail(&drawing, &second, 0, front, at, 6.0, 2.0).map(|_| ()),
    ] {
        let err = refused.expect_err("a view of r2 beside views of r1 is refused");
        assert!(err.to_string().contains("Rebuild"), "{err}");
    }
    // At the revision it shows, the same views come.
    new_assembly_projected(&drawing, &first, 0, front, FoldDirection::Right).unwrap();
}

#[test]
fn a_rebuild_leaves_a_view_excluded_from_updates_as_it_was() {
    let mut k = BoxKernel::new();
    k.sections = true;
    let first = model(b"r1", vec![base(&k), post(&k, "3", 10.0), post(&k, "4", 70.0)]);
    let mut drawing = drawing_of(&first, "iso-a3", vec![StandardView::Front], Some(Scale::FULL));
    let front = drawing.sheets[0].views[0].id;
    // A section through the first post, cut from the front: computing it reads the front.
    let at = Vec3::new(20.0, 30.0, 40.0);
    let section = new_assembly_section(&drawing, &first, 0, front, at, false, false).unwrap();
    let section_id = section.id;
    apply(&mut drawing, &Command::PlaceView { sheet: 0, view: section }).unwrap();
    drawing.sheets[0].views[0].excluded_from_update = true;
    let kept = drawing.sheets[0].views[0].clone();
    let balloons: Vec<_> = drawing.sheets[0].annotations.iter().filter(|a| a.view == front).cloned().collect();
    assert!(!balloons.is_empty());

    // The first post moves; the front keeps its line work and its balloons.
    let second = later(&first, b"r2", vec![base(&k), post(&k, "3", 40.0), post(&k, "4", 70.0)]);
    let updated = update_assembly_drawing(&drawing, &second).unwrap();
    assert_eq!(updated.view(front).unwrap(), &kept, "the excluded view is not rewritten");
    let after: Vec<_> = updated.sheets[0].annotations.iter().filter(|a| a.view == front).cloned().collect();
    assert_eq!(after, balloons, "nor are its balloons");
    // The section cut from it follows the assembly; the excluded view keeps the old revision.
    assert_eq!(updated.view(section_id).unwrap().geometry.source_digest, second.digest().as_str());
    assert_eq!(updated.view(front).unwrap().geometry.source_digest, first.digest().as_str());
}

#[test]
fn a_balloon_whose_part_went_claims_no_item_and_the_new_row_gets_its_own() {
    let k = BoxKernel::new();
    let first = model(b"r1", vec![base(&k), post(&k, "3", 10.0)]);
    let mut drawing = drawing_of(&first, "iso-a3", vec![StandardView::Isometric], None);
    let gone = drawing.sheets[0]
        .annotations
        .iter()
        .find(|a| matches!(&a.body, AnnotationKind::Balloon { occurrence, .. } if occurrence == "2"))
        .map(|a| a.id)
        .unwrap();

    // The base goes and a lid takes its place as item 1; the post stays item 2.
    let lid = (cuboid(&k, "5", Vec3::new(0.0, 0.0, 70.0), Vec3::new(100.0, 60.0, 5.0)), 1);
    let mut second = later(&first, b"r2", vec![lid, post(&k, "3", 10.0)]);
    second.bom[0] =
        BomRow { item: 1, name: "Lid".into(), file: "parts/lid.dwprt".into(), quantity: 1, ..Default::default() };
    let updated = update_assembly_drawing(&drawing, &second).unwrap();
    apply(&mut drawing, &Command::UpdateFromAssembly { drawing: Box::new(updated) }).unwrap();
    let sheet = &drawing.sheets[0];
    let lid_balloon = sheet
        .annotations
        .iter()
        .find(|a| matches!(&a.body, AnnotationKind::Balloon { occurrence, .. } if occurrence == "5"));
    let lid_balloon = lid_balloon.expect("the lid's row gets a balloon of its own");
    assert!(matches!(lid_balloon.body, AnnotationKind::Balloon { item: 1, .. }));
    assert_eq!(lid_balloon.state, AnnotationState::Ok);
    let dangling = sheet.annotations.iter().find(|a| a.id == gone).unwrap();
    assert!(matches!(dangling.state, AnnotationState::Dangling { .. }));
    // On the sheet the dangling balloon shows no item number.
    let shown: Vec<String> = layout_sheet(&drawing, 0)
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Text(t) if t.owner == Owner::Annotation(gone) => Some(t.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(shown, ["?"], "the balloon of a part that went claims no BOM item");
}

/// The distance from `p` to the nearest point of `path`.
fn distance_to(path: &kurbo::BezPath, p: soliddraft_kernel_api::Point2) -> f64 {
    use kurbo::ParamCurveNearest;
    path.segments()
        .map(|s| s.nearest(kurbo::Point::new(p.u, p.v), 1e-9).distance_sq.sqrt())
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn a_balloon_leader_lands_on_a_visible_stretch_of_its_edge() {
    let k = BoxKernel::new();
    // A narrow block in front of the base's middle hides the middle of its long front
    // edges in the front view; their ends stay visible.
    let cover = (cuboid(&k, "3", Vec3::new(40.0, -20.0, -5.0), Vec3::new(20.0, 10.0, 20.0)), 2);
    let first = model(b"r1", vec![base(&k), cover]);
    let drawing = drawing_of(&first, "iso-a3", vec![StandardView::Front], Some(Scale::FULL));
    let view = &drawing.sheets[0].views[0];
    assert!(
        view.geometry.curves.iter().any(|c| !c.visible && component_of(&c.source.feature) == Some("2")),
        "the cover hides part of the base"
    );
    let balloon = drawing.sheets[0]
        .annotations
        .iter()
        .find(|a| matches!(&a.body, AnnotationKind::Balloon { occurrence, .. } if occurrence == "2"))
        .unwrap();
    let at = balloon.anchors[0].cached;
    let on_visible = view
        .geometry
        .curves
        .iter()
        .filter(|c| c.visible && component_of(&c.source.feature) == Some("2"))
        .map(|c| distance_to(&c.path, at))
        .fold(f64::INFINITY, f64::min);
    assert!(on_visible < 1e-6, "the leader lands {on_visible} mm from the base's visible line work, at {at:?}");
}

/// A part drawn by its own view, as every box here is, is named when that view left lines
/// undecided. What they hide behind is then measured on meshes, so the part is not drawn
/// see-through.
#[test]
fn a_part_whose_own_view_left_lines_undecided_is_named_and_not_see_through() {
    let mut k = BoxKernel::new();
    k.undecided = true;
    let first = model(b"r1", vec![base(&k)]);
    let drawing = drawing_of(&first, "iso-a3", vec![StandardView::Isometric], None);
    assert_eq!(first.views.incomplete(), ["Part<2>"]);
    // Three edges of a box lie behind it.
    let curves = &drawing.sheets[0].views[0].geometry.curves;
    assert_eq!(curves.iter().filter(|c| !c.visible).count(), 3);
    assert!(curves.iter().all(|c| !c.uncertain && c.accuracy == soliddraft_drawing::Accuracy::Approximate));
}

/// A box's edges along one axis are as long as each other. A balloon stays on whichever of
/// them it is on, so a rebuild with no change to the model moves no balloon.
#[test]
fn a_rebuild_keeps_a_balloon_on_the_edge_it_is_on() {
    let k = BoxKernel::new();
    let first = model(b"r1", vec![base(&k)]);
    let drawing = drawing_of(&first, "iso-a3", vec![StandardView::Isometric], None);
    let next = later(&first, b"r2", vec![base(&k)]);
    let on = |d: &Drawing| {
        let balloon =
            d.sheets[0].annotations.iter().find(|a| matches!(a.body, AnnotationKind::Balloon { .. })).unwrap();
        let Attach::Point { at } = balloon.anchors[0].attach else { panic!("a balloon on a point") };
        at
    };
    assert_eq!(on(&update_assembly_drawing(&drawing, &next).unwrap()), on(&drawing));

    // The middles of the base's four 100 mm edges. Three of them show in this view.
    let mut kept = 0;
    for at in [(0.0, 0.0), (0.0, 10.0), (60.0, 0.0), (60.0, 10.0)].map(|(y, z)| Vec3::new(50.0, y, z)) {
        let mut moved = drawing.clone();
        for a in &mut moved.sheets[0].annotations {
            for anchor in &mut a.anchors {
                anchor.attach = Attach::Point { at };
            }
        }
        kept += u32::from(on(&update_assembly_drawing(&moved, &next).unwrap()) == at);
    }
    assert_eq!(kept, 3);
}

/// The base and a post, with `extra` more rows in the BOM.
fn with_rows<'k>(k: &'k BoxKernel, revision: &[u8], extra: u32) -> AssemblyModel<'k> {
    let mut m = model(revision, vec![base(k), post(k, "3", 10.0)]);
    for item in 3..3 + extra {
        m.bom.push(BomRow {
            item,
            name: format!("Spare {item}"),
            file: format!("parts/s{item}.dwprt"),
            quantity: 1,
            ..Default::default()
        });
    }
    m
}

#[test]
fn a_table_from_before_part_numbers_opens_as_saved_and_widens_to_the_left() {
    let k = BoxKernel::new();
    // Rows with no part number, as they were saved then: four columns, 138 mm.
    let first = model(b"r1", vec![base(&k), post(&k, "3", 10.0)]);
    let saved = drawing_of(&first, "iso-a3", vec![StandardView::Isometric], None);
    let (mut old, _) = from_bytes(&to_bytes(&saved, &FileMeta::new("boxes", Units::Millimetre)).unwrap()).unwrap();
    let table = old.sheets[0].tables[0].clone();
    assert_eq!(table.size().0, 138.0);
    assert!(!texts(&old).iter().any(|t| t == "PART NUMBER"));

    let mut now = model(b"r2", vec![base(&k), post(&k, "3", 10.0)]);
    now.reference.as_mut().unwrap().id = first.reference.as_ref().unwrap().id;
    now.bom[0].part_number = "BA-100".into();
    now.bom[1].part_number = "post".into();
    let updated = update_assembly_drawing(&old, &now).unwrap();
    let wider = &updated.sheets[0].tables[0];
    assert_eq!(wider.size().0, 164.0);
    assert_eq!(wider.position.u + 164.0, table.position.u + 138.0, "the right edge stays");
    apply(&mut old, &Command::UpdateFromAssembly { drawing: Box::new(updated) }).unwrap();
    assert!(texts(&old).iter().any(|t| t == "BA-100"));

    // A table dragged past the right of the frame is refused for its width, not its height.
    old.sheets[0].tables[0].position.u += 50.0;
    let err = update_assembly_drawing(&old, &now).expect_err("the table leaves the frame").to_string();
    assert!(err.contains("164 mm wide"), "{err}");
}

#[test]
fn a_bom_too_tall_for_the_sheet_is_refused() {
    let k = BoxKernel::new();
    // Thirty rows make a 224 mm table; an A4 sheet is 210 mm tall.
    let tall = with_rows(&k, b"r1", 28);
    assert_eq!(tall.bom.len(), 30);
    let new = NewAssemblyDrawing {
        template: Template::by_id("iso-a4").unwrap(),
        meta: DrawingMeta::default(),
        views: vec![StandardView::Isometric],
        scale: None,
        balloons: true,
        exploded: false,
    };
    let err = make_assembly_drawing(&tall, &new).expect_err("the BOM does not fit an A4 sheet");
    assert!(err.to_string().contains("BOM"), "{err}");

    // A rebuild that grows the BOM past the sheet is refused too, and changes nothing.
    let first = with_rows(&k, b"r1", 0);
    let drawing = drawing_of(&first, "iso-a3", vec![StandardView::Isometric], None);
    let mut grown = with_rows(&k, b"r2", 45);
    grown.reference.as_mut().unwrap().id = first.reference.as_ref().unwrap().id;
    let err = update_assembly_drawing(&drawing, &grown).expect_err("47 rows do not fit an A3 sheet");
    assert!(err.to_string().contains("BOM"), "{err}");
}

#[test]
fn part_and_assembly_adapters_share_view_section_rebuild_and_evidence_rules() {
    use soliddraft_drawing::{
        DrawingGeometry, HiddenLines, NewDrawing, PART_VISIBILITY, PartIndex, derived, export, make_drawing,
        update_from_model,
    };
    use soliddraft_kernel_api::drawing::{SectionSpec, ViewSpec};

    // 1. Single-part adapter: view, section, preview vs export, and rebuild.
    let mut part_kernel = BoxKernel::new();
    part_kernel.sections = true;
    let part = support::box_part(&part_kernel, "extrude", Vec3::new(100.0, 60.0, 10.0));
    let front_spec = ViewSpec::standard(StandardView::Front);
    let part_view = project::view_curves(&part, &front_spec).unwrap();
    assert!(!part_view.unproved && part_view.catallax && part_view.approximate.is_empty());

    let mut preview_part = support::box_part(&part_kernel, "extrude", Vec3::new(110.0, 60.0, 10.0));
    preview_part.preview = true;
    let part_preview = project::view_curves(&preview_part, &front_spec).unwrap();
    assert!(part_preview.unproved && !part_preview.catallax);

    let mut part_drawing = make_drawing(
        &part,
        &NewDrawing {
            model: DocRef::new(DocumentId::new(), DocKind::Part, "base.dwprt", part.digest.clone()),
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
    let part_index = PartIndex::build(&part).unwrap();
    let part_line =
        derived::cutting_line(&part_drawing, &part, &part_index, part_front, Vec3::new(20.0, 30.0, 5.0), false)
            .unwrap();
    let (part_section, _) =
        derived::new_section(&part_drawing, &part, &part_index, 0, part_front, part_line, false, None).unwrap();
    assert_eq!(hatched(&part_section).len(), 1);
    assert!(!part_section.geometry.unproved && part_section.geometry.catallax);
    apply(&mut part_drawing, &Command::PlaceView { sheet: 0, view: part_section }).unwrap();
    // Preview drawing must never export; proved rebuild exports cleanly.
    update_from_model(&mut part_drawing, &preview_part).unwrap();
    assert!(part_drawing.sheets[0].views.iter().all(|v| v.geometry.unproved && v.geometry.coarse));
    let preview_list = layout_sheet(&part_drawing, 0);
    assert!(preview_list.unproved);
    assert!(export::bytes(&preview_list, export::Format::Svg, "Base").is_err(), "unproved preview must not export");
    let part_v2 = support::box_part(&part_kernel, "extrude", Vec3::new(120.0, 60.0, 10.0));
    update_from_model(&mut part_drawing, &part_v2).unwrap();
    assert!(part_drawing.sheets[0].views.iter().all(|v| !v.geometry.unproved && v.geometry.catallax));
    export::bytes(&layout_sheet(&part_drawing, 0), export::Format::Svg, "Base").unwrap();

    // 2. Assembly adapter (`PlacedBodies`): same view, section, rebuild, evidence labels,
    //    named refusals, preview-never-exports, and balloon attachment.
    let mut asm_kernel = BoxKernel::new();
    asm_kernel.sections = true;
    let cover = (cuboid(&asm_kernel, "3", Vec3::new(40.0, -20.0, -5.0), Vec3::new(20.0, 10.0, 20.0)), 2);
    let asm_v1 = model(b"r1", vec![base(&asm_kernel), cover]);
    let bodies = asm_v1.bodies(false).unwrap();
    let asm_curves = bodies.view_curves(&front_spec).unwrap();
    assert!(!asm_curves.unproved && asm_curves.catallax);
    assert!(
        asm_curves.approximate.contains(&PART_VISIBILITY.to_owned()),
        "inter-part occlusion carries PART_VISIBILITY evidence: {:?}",
        asm_curves.approximate
    );
    let asm_preview = bodies.view_curves(&ViewSpec { preview: true, ..front_spec }).unwrap();
    assert!(asm_preview.unproved && !asm_preview.catallax);
    let asm_section_raw = bodies
        .section_view(&SectionSpec {
            view: ViewSpec::standard(StandardView::Right),
            origin: Vec3::new(50.0, 0.0, 0.0),
            along: None,
        })
        .unwrap();
    assert_eq!(asm_section_raw.regions.len(), 2);

    let mut asm_drawing = drawing_of(&asm_v1, "iso-a3", vec![StandardView::Front], Some(Scale::FULL));
    let asm_front = asm_drawing.sheets[0].views[0].id;
    let asm_section =
        new_assembly_section(&asm_drawing, &asm_v1, 0, asm_front, Vec3::new(50.0, 0.0, 5.0), false, false).unwrap();
    assert_eq!(hatched(&asm_section).len(), 2);
    assert_eq!(owners(&asm_section, CurveKind::Section), ["2", "3"]);
    apply(&mut asm_drawing, &Command::PlaceView { sheet: 0, view: asm_section }).unwrap();
    export::bytes(&layout_sheet(&asm_drawing, 0), export::Format::Svg, "Rig").unwrap();

    // Rebuild moves the cover; balloons stay attached to visible stretches of each part.
    let cover_moved = (cuboid(&asm_kernel, "3", Vec3::new(70.0, -20.0, -5.0), Vec3::new(20.0, 10.0, 20.0)), 2);
    let asm_v2 = later(&asm_v1, b"r2", vec![base(&asm_kernel), cover_moved]);
    let updated = update_assembly_drawing(&asm_drawing, &asm_v2).unwrap();
    apply(&mut asm_drawing, &Command::UpdateFromAssembly { drawing: Box::new(updated) }).unwrap();
    assert!(asm_drawing.views_match_pin());
    let view = &asm_drawing.sheets[0].views[0];
    for occ in ["2", "3"] {
        let balloon = asm_drawing.sheets[0]
            .annotations
            .iter()
            .find(|a| matches!(&a.body, AnnotationKind::Balloon { occurrence, .. } if occurrence == occ))
            .unwrap();
        assert_eq!(balloon.state, AnnotationState::Ok);
        let at = balloon.anchors[0].cached;
        let dist = view
            .geometry
            .curves
            .iter()
            .filter(|c| c.visible && component_of(&c.source.feature) == Some(occ))
            .map(|c| distance_to(&c.path, at))
            .fold(f64::INFINITY, f64::min);
        assert!(dist < 1e-6, "balloon for {occ} landed {dist} mm from visible edge");
    }

    // Named refusal on unsupported non-preview view; preview falls back but stays unproved.
    let mut refusing = BoxKernel::new();
    refusing.unsupported_view = true;
    let refused_model = model(b"r3", vec![(cuboid(&refusing, "9", Vec3::ZERO, Vec3::new(20.0, 20.0, 10.0)), 1)]);
    let refused_bodies = refused_model.bodies(false).unwrap();
    let err = refused_bodies.view_curves(&front_spec).unwrap_err();
    assert!(err.to_string().contains("Part<9>"), "refusal names the component: {err}");
    let fallback = refused_bodies.view_curves(&ViewSpec { preview: true, ..front_spec }).unwrap();
    assert!(fallback.unproved && !fallback.catallax && !fallback.curves.is_empty());
}

/// The front view's dimension, level across the sheet, from the base's left edge to the
/// post's, as the Dimension tool anchors it.
fn width_between(drawing: &mut Drawing) {
    let view = &drawing.sheets[0].views[0];
    let anchor = |point: Vec3| {
        let curve = view.geometry.curves.iter().find(|c| c.source.fingerprint.point.distance(point) < 1e-6);
        let entity = curve.unwrap_or_else(|| panic!("no edge at {point:?}")).source.clone();
        Anchor { entity, attach: Attach::Mid, cached: Default::default() }
    };
    let kind = DimensionKind::Linear { orientation: LinearOrientation::Horizontal };
    let annotation = Annotation {
        id: drawing.next_annotation_id(),
        view: view.id,
        body: AnnotationKind::Dimension(Dimension::measured(kind, 10.0, 2)),
        anchors: vec![anchor(Vec3::new(0.0, 0.0, 5.0)), anchor(Vec3::new(10.0, 20.0, 40.0))],
        placement: Default::default(),
        style: Default::default(),
        state: AnnotationState::Ok,
        source: None,
    };
    apply(drawing, &Command::AddAnnotation { annotation }).unwrap();
}

/// The dimension's value and whether it is marked, with why.
fn width(drawing: &Drawing) -> (f64, AnnotationState) {
    let dimensions = drawing.sheets[0].annotations.iter().filter_map(|a| match &a.body {
        AnnotationKind::Dimension(Dimension { value: DimValue::Measured { value }, .. }) => {
            Some((*value, a.state.clone()))
        }
        _ => None,
    });
    let mut found: Vec<_> = dimensions.collect();
    assert_eq!(found.len(), 1, "a dimension is never dropped");
    found.remove(0)
}

#[test]
fn an_assembly_drawings_dimension_follows_its_part_and_is_marked_when_its_edge_goes() {
    let k = BoxKernel::new();
    let at = |revision: &[u8], x: f64| model(revision, vec![base(&k), post(&k, "3", x)]);
    let first = at(b"r1", 10.0);
    let mut drawing = drawing_of(&first, "iso-a3", vec![StandardView::Front], None);
    width_between(&mut drawing);
    let rebuild = |drawing: &Drawing, model: &AssemblyModel<'_>| update_assembly_drawing(drawing, model).unwrap();

    // The post goes past the base's edge, farther than its own width: the edge nearest to
    // where the dimension was is its other side.
    let moved = rebuild(&drawing, &at(b"r2", -30.0));
    let (value, state) = width(&moved);
    assert_eq!(value, 30.0);
    assert!(matches!(state, AnnotationState::Changed { .. }), "{state:?}");

    let gone = rebuild(&moved, &model(b"r3", vec![base(&k)]));
    let (value, state) = width(&gone);
    let AnnotationState::Dangling { lost, cause } = state else { panic!("{state:?}") };
    assert_eq!((value, lost, cause.as_str()), (30.0, vec![1], "3 is no longer in the assembly"));
    let back = rebuild(&gone, &at(b"r4", -30.0));
    assert!(!matches!(width(&back).1, AnnotationState::Dangling { .. }), "{:?}", width(&back));

    // Another part stands where the post did: its edge is not the one dimensioned.
    let body = k.add("f2", Vec3::ZERO, Vec3::new(20.0, 20.0, 60.0));
    let place = Rigid { translation: Vec3::new(-30.0, 20.0, 10.0), ..Rigid::IDENTITY };
    let other = PlacedPart::new(Arc::new(k.geometry(body)), place, "3", "Other");
    let replaced = rebuild(&moved, &model(b"r5", vec![base(&k), (other, 2)]));
    let AnnotationState::Dangling { cause, .. } = width(&replaced).1 else { panic!("{:?}", width(&replaced)) };
    assert_eq!(cause, "Other no longer has the edge this was on");

    // The post, which names none of its edges, grows by a millimetre: the edge now nearest
    // is found by place alone and is not read.
    let body = k.add("f1", Vec3::new(-1.0, 0.0, 0.0), Vec3::new(21.0, 20.0, 60.0));
    let place = Rigid { translation: Vec3::new(-30.0, 20.0, 10.0), ..Rigid::IDENTITY };
    let wider = PlacedPart::new(Arc::new(k.geometry(body)), place, "3", "Post");
    let widened = rebuild(&moved, &model(b"r8", vec![base(&k), (wider, 2)]));
    let (value, state) = width(&widened);
    assert!(value == 30.0 && matches!(state, AnnotationState::Dangling { .. }), "{value} {state:?}");

    // A drawing made before views said where their parts stood takes only what has not
    // moved.
    for view in &mut drawing.sheets[0].views {
        view.placed.clear();
    }
    assert!(matches!(width(&rebuild(&drawing, &at(b"r6", 10.0))).1, AnnotationState::Ok));
    assert!(matches!(width(&rebuild(&drawing, &at(b"r7", -30.0))).1, AnnotationState::Dangling { .. }));
}

/// An auxiliary view is square to an edge of a part, which moves with the part though nothing
/// names it. The assembly still updates, each time the part moves.
#[test]
fn an_assembly_drawings_auxiliary_view_follows_the_part_its_edge_is_on() {
    let k = BoxKernel::new();
    let first = model(b"r1", vec![base(&k), post(&k, "3", 10.0)]);
    let mut drawing = drawing_of(&first, "iso-a3", vec![StandardView::Front], None);
    let front = drawing.sheets[0].views[0].clone();
    let side = Vec3::new(10.0, 20.0, 40.0);
    let curve = front.geometry.curves.iter().find(|c| c.source.fingerprint.point.distance(side) < 1e-6);
    let edge = curve.expect("the post's edge").source.clone();
    let bodies = first.bodies(false).unwrap();
    let part = as_part(&first, &bodies);
    let index = PartIndex::build(&part).unwrap();
    let (mut view, _) = derived::new_auxiliary(&drawing, &part, &index, 0, front.id, edge, false, None).unwrap();
    view.placed = front.placed.clone();
    let id = view.id;
    apply(&mut drawing, &Command::PlaceView { sheet: 0, view }).unwrap();
    for (revision, x) in [(b"r2", 45.0), (b"r3", -30.0)] {
        let next = later(&first, revision, vec![base(&k), post(&k, "3", x)]);
        drawing = update_assembly_drawing(&drawing, &next).unwrap();
        let ViewKind::Auxiliary { edge, .. } = &drawing.view(id).unwrap().kind else { unreachable!() };
        assert_eq!(edge.fingerprint.point, Vec3::new(x, 20.0, 40.0));
    }
}
