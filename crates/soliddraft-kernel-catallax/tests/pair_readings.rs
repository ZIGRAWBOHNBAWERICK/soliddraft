//! Any two faces, edges or corners read a distance, in one body and across placed ones: the
//! kernel's exact answer where it has one, and never a number that only looks exact.

use soliddraft_kernel_api::*;
use soliddraft_kernel_catallax::CatallaxKernel;

const STILL: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

fn at(body: BodyId, translation: [f64; 3], rotation: [f64; 4]) -> PlacedBody {
    PlacedBody { body, translation, rotation }
}

fn read(k: &CatallaxKernel, a: (PlacedBody, MeasuredEntity), b: (PlacedBody, MeasuredEntity)) -> PairReading {
    let thing = |(at, entity)| MeasuredThing::of(k, PlacedEntity { at, entity }).unwrap();
    read_things(&thing(a), &thing(b)).unwrap()
}

fn is(m: Measurement, value: f64) {
    assert!(m.lo <= value && value <= m.hi && m.hi - m.lo <= 1e-8, "{m:?} is not {value}");
    assert_ne!(m.certainty, Certainty::Approximate);
}

/// A shaft of radius 4 and length 30, standing on the origin.
fn shaft(k: &CatallaxKernel) -> (BodyId, MeasuredEntity) {
    let body = contract::cylinder(k, Vec3::ZERO, 4.0, 30.0);
    let side = k.topology(body).unwrap().faces.iter().find(|f| f.surface == SurfaceKind::Cylinder).unwrap().id;
    (body, MeasuredEntity::Face(side))
}

fn flat(k: &CatallaxKernel, body: BodyId, normal: Vec3) -> MeasuredEntity {
    let t = k.topology(body).unwrap();
    MeasuredEntity::Face(t.faces.iter().find(|f| f.normal == Some(normal)).unwrap().id)
}

#[test]
fn placed_parts_are_read_where_they_stand() {
    let k = CatallaxKernel::new();
    let block = contract::holed_block(&k, 10.0);
    let (pin, side) = shaft(&k);
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let here = at(block, [0.0; 3], STILL);
    // The 40 x 30 x 10 block, and the pin beside it.
    let r = read(&k, (here, flat(&k, block, Vec3::X)), (at(pin, [50.0, 0.0, 0.0], STILL), side));
    is(r.distance, 26.0);
    is(r.centre.unwrap(), 30.0);
    is(r.angle.unwrap(), 0.0);
    assert!((r.along[0].value - 26.0).abs() < 1e-6 && r.along[1].value < 1e-6 && r.along[2].value < 1e-6, "{r:?}");
    // A second copy of the block, turned a quarter about x and set above.
    let turned = at(block, [0.0, 0.0, 40.0], [half, 0.0, 0.0, half]);
    let r = read(&k, (here, flat(&k, block, Vec3::Z)), (turned, flat(&k, block, Vec3::Z)));
    is(r.angle.unwrap(), 90.0);
    // Its nearest corner row is 15 below its axis.
    is(r.distance, 15.0);
    // Corner to corner: 3, 4, 12.
    let t = k.topology(block).unwrap();
    let corner = |p: Vec3| {
        MeasuredEntity::Vertex(t.vertices.iter().find(|v| v.position.distance(p) < 1e-6).expect("a corner").id)
    };
    let r = read(
        &k,
        (here, corner(Vec3::new(20.0, 15.0, 10.0))),
        (at(block, [43.0, 34.0, 12.0], STILL), corner(Vec3::new(-20.0, -15.0, 10.0))),
    );
    is(r.distance, 13.0);
    for (along, expected) in r.along.into_iter().zip([3.0, 4.0, 12.0]) {
        is(along, expected);
    }
    // A corner over a face, and over a bore's rim it stands on.
    let r = read(
        &k,
        (here, flat(&k, block, Vec3::Z)),
        (at(block, [0.0, 0.0, 17.0], STILL), corner(Vec3::new(20.0, 15.0, 0.0))),
    );
    is(r.distance, 7.0);
}

/// The kernel's closed forms list the pairs of points where two surfaces are nearest, and a
/// crossing is not one of them. Its answer must not pass for the distance of crossing parts.
#[test]
fn crossing_parts_are_never_a_false_exact_distance() {
    let k = CatallaxKernel::new();
    let (pin, side) = shaft(&k);
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let crossing = at(pin, [15.0, 1.0, 15.0], [0.0, -half, 0.0, half]);
    let r = read(&k, (at(pin, [0.0; 3], STILL), side), (crossing, side));
    assert!(r.distance.lo == 0.0 && r.distance.value < 0.01, "{:?}", r.distance);
    is(r.centre.unwrap(), 1.0);
    is(r.angle.unwrap(), 90.0);
    // Touching is not crossing: the shared line gives nothing, exactly.
    let r = read(&k, (at(pin, [0.0; 3], STILL), side), (at(pin, [8.0, 0.0, 0.0], STILL), side));
    is(r.distance, 0.0);
}

/// Mates and composed turns leave a quaternion a rounding step off. The kernel's centre query
/// then answers the gap between two endless lines, which is nothing; the shafts are 20 apart.
#[test]
fn shafts_a_rounding_step_off_parallel_keep_their_centre_distance() {
    let k = CatallaxKernel::new();
    let (pin, side) = shaft(&k);
    for turn in [STILL, [1e-16, 0.0, 0.0, 1.0], [0.0, 1e-16, 0.0, 1.0], [0.0, 3e-9, 0.0, 1.0]] {
        let r = read(&k, (at(pin, [0.0; 3], STILL), side), (at(pin, [20.0, 0.0, 0.0], turn), side));
        let centre = r.centre.unwrap();
        assert!((centre.value - 20.0).abs() < 1e-6, "{turn:?}: {centre:?} is not 20");
        assert!((r.distance.value - 12.0).abs() < 1e-6, "{turn:?}: {:?} is not 12", r.distance);
    }
}

/// Two parts of 100 sides each. Asking the kernel about both means a model that holds both,
/// which takes seconds. Their shapes alone settle the pair, so the window never asks.
#[test]
fn the_shapes_of_flat_faces_settle_a_pair_without_the_kernel() {
    let k = CatallaxKernel::new();
    let prism = |radius: f64, name: &str| {
        let at = |i: u32| {
            let turn = f64::from(i % 100) / 100.0 * std::f64::consts::TAU;
            Point2::new(radius * turn.cos(), radius * turn.sin())
        };
        let sides = (0..100).map(|i| Segment::Line { from: at(i), to: at(i + 1) }).collect();
        let profile = Profile { plane: Plane::XY, outer: Loop(sides), holes: Vec::new() };
        let sketch = k.create_body_from_profile(&OpTag::new(format!("{name}_sketch")), &profile).unwrap();
        k.extrude(&OpTag::new(name), sketch.body, &Extrude { distance: 10.0, direction: None }).unwrap().body
    };
    let (a, b) = (prism(20.0, "a"), prism(15.0, "b"));
    let shape = |body, entity, z: f64| k.measured_shape(body, entity, false).unwrap().placed(STILL, [0.0, 0.0, z]);
    let r = read_pair(&shape(a, flat(&k, a, Vec3::Z), 0.0), &shape(b, flat(&k, b, -Vec3::Z), 17.0), None).unwrap();
    is(r.distance, 7.0);
    assert!(!r.is_open(), "{r:?}");
}
