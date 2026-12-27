//! Split by a sheet and imprint by a path through the kernel interface the application
//! uses: Catallax's agreed surface tool examples (ROADMAP 6.10, P19).

use soliddraft_kernel_api::*;
use soliddraft_kernel_catallax::CatallaxKernel;

/// A 20 by 20 by 10 block with a corner at the origin.
fn block(k: &CatallaxKernel) -> BodyId {
    let plane = Plane::XY;
    let profile = Profile::rectangle(plane, Point2::new(10.0, 10.0), 20.0, 20.0);
    let sheet = k.create_body_from_profile(&OpTag::new("block"), &profile).unwrap().body;
    let body = k.extrude(&OpTag::new("block"), sheet, &Extrude { distance: 10.0, direction: None }).unwrap().body;
    k.release(sheet).unwrap();
    body
}

fn volume(k: &CatallaxKernel, body: BodyId) -> f64 {
    k.mass_properties(body).unwrap().volume.without_mark()
}

fn faces(k: &CatallaxKernel, body: BodyId) -> usize {
    k.topology(body).unwrap().faces.len()
}

/// C1's path: a half arc of radius 15 about (10, -5, 5), clockwise seen from above.
fn half_arc(centre_y: f64) -> Sweep {
    Sweep {
        start: [-5.0, centre_y, 5.0],
        segments: vec![PathSegment::Arc {
            id: "a".into(),
            centre: [10.0, centre_y, 5.0],
            axis: [0.0, 0.0, -1.0],
            turn: ArcTurn::Half,
            corner_axis: None,
        }],
        orientation: SweepOrientation::Fixed,
        offset: None,
    }
}

#[test]
fn a_block_splits_by_an_arc_sheet_into_two_sides() {
    let k = CatallaxKernel::new();
    let b = block(&k);
    let mut sides = Vec::new();
    for keep_above in [true, false] {
        let edit = ShapeEdit::SplitBySheet { path: half_arc(-5.0), direction: [0.0, 0.0, 1.0], keep_above };
        let side = k.edit_shape(&OpTag::new("split"), b, edit);
        let side = side.unwrap_or_else(|e| panic!("keep_above {keep_above}: {e:?}")).body;
        assert_eq!(faces(&k, side), 6);
        assert!(k.validate(side).unwrap().valid);
        sides.push(volume(&k, side));
    }
    let inside = 10.0 * (10.0 * 125.0_f64.sqrt() + 225.0 * (2.0_f64 / 3.0).asin() - 100.0);
    assert!((sides[0] - inside).abs() < 1e-6, "{} != {inside}", sides[0]);
    assert!((sides[0] + sides[1] - 4000.0).abs() < 1e-6);
}

#[test]
fn a_path_imprints_where_it_lies_or_projected_onto_chosen_faces() {
    let k = CatallaxKernel::new();
    let b = block(&k);
    let line = |from: [f64; 3], to: [f64; 3]| Sweep::line(from, to, String::from("l"));
    let on_top =
        ShapeEdit::ImprintPath { path: line([5.0, 0.0, 10.0], [5.0, 20.0, 10.0]), direction: None, faces: vec![] };
    let marked = k.edit_shape(&OpTag::new("a1"), b, on_top).unwrap_or_else(|e| panic!("{e:?}")).body;
    assert_eq!(faces(&k, marked), 7);
    assert!((volume(&k, marked) - 4000.0).abs() < 1e-6);
    let across = line([-5.0, 5.0, 20.0], [25.0, 5.0, 20.0]);
    let every = ShapeEdit::ImprintPath { path: across.clone(), direction: Some([0.0, 0.0, -1.0]), faces: vec![] };
    let marked = k.edit_shape(&OpTag::new("every"), b, every).unwrap_or_else(|e| panic!("{e:?}")).body;
    assert_eq!(faces(&k, marked), 10);
    let top = k
        .topology(b)
        .unwrap()
        .faces
        .iter()
        .find(|f| f.normal.is_some_and(|n| n.z > 0.5))
        .map(|f| f.id)
        .expect("the top");
    let chosen = ShapeEdit::ImprintPath { path: across, direction: Some([0.0, 0.0, -1.0]), faces: vec![top] };
    let marked = k.edit_shape(&OpTag::new("top"), b, chosen).unwrap_or_else(|e| panic!("{e:?}")).body;
    assert_eq!(faces(&k, marked), 7);
}
