//! Feature recognition through Catallax, on the app's face ids.

mod analytic;

use std::collections::{BTreeMap, BTreeSet};

use catallax_app::recognition as cx;
use catallax_numbers::{Decider, Refusal};
use soliddraft_kernel_api::recognition::{Boss, Hole, Recognised, Slot};
use soliddraft_kernel_api::{FaceId, KernelError, KernelResult};

use crate::numerical;

type Ids = BTreeMap<catallax_topology::FaceId, FaceId>;

/// The features of a body of `model`, whose faces have `ids`.
pub(super) fn recognise(
    model: &catallax_topology::Model,
    body: catallax_topology::BodyId,
    ids: &Ids,
) -> KernelResult<Recognised> {
    let found = found(|dec| cx::recognise(model, body, dec), |face| ids.get(face).copied())?;
    Ok(joined(found, cuts(model, ids)?))
}

/// The holes, hole patterns, bosses and slots `read` finds, by the interface's ids of the faces
/// the body names its own way.
pub(super) fn found<F>(
    read: impl FnOnce(&mut Decider) -> Result<cx::Recognised<F>, Refusal>,
    id: impl Fn(&F) -> Option<FaceId>,
) -> KernelResult<Recognised> {
    let found = numerical("recognise", |dec| Ok(catallax_numbers::Answer::exact(read(dec)?)))
        .map_err(|refusal| crate::query_error("recognise", refusal))?
        .value;
    let face = |own: &F| {
        id(own)
            .ok_or_else(|| KernelError::Unavailable("a recognised feature is on a face the body does not list".into()))
    };
    let faces = |own: &[F]| own.iter().map(face).collect::<KernelResult<Vec<FaceId>>>();
    let hole = |hole: &cx::Hole<F>| {
        Ok(Hole {
            faces: faces(&hole.faces)?,
            diameter: hole.diameter,
            tapered: hole.tapered,
            through: hole.through,
            depth: hole.depth,
            opens_onto: faces(&hole.opens_onto)?,
            bottoms: faces(&hole.bottoms)?,
        })
    };
    let boss = |boss: &cx::Boss<F>| {
        Ok(Boss {
            faces: faces(&boss.faces)?,
            diameter: boss.diameter,
            height: boss.height,
            base: face(&boss.base)?,
            top: face(&boss.top)?,
        })
    };
    let slot = |slot: &cx::Slot<F>| {
        Ok(Slot {
            flats: [face(&slot.flats[0])?, face(&slot.flats[1])?],
            ends: [faces(&slot.ends[0])?, faces(&slot.ends[1])?],
            width: slot.width,
            length: slot.length,
            through: slot.through,
        })
    };
    Ok(Recognised {
        holes: found.holes.iter().map(hole).collect::<KernelResult<_>>()?,
        hole_patterns: found.hole_patterns.clone(),
        bosses: found.bosses.iter().map(boss).collect::<KernelResult<_>>()?,
        slots: found.slots.iter().map(slot).collect::<KernelResult<_>>()?,
        unread: faces(&found.unread)?,
        ..Recognised::default()
    })
}

/// The holes with heads, the recesses, the channels and the edge treatments of `model`.
pub(super) fn cuts(model: &catallax_topology::Model, ids: &Ids) -> KernelResult<Recognised> {
    numerical("recognise", |dec| Ok(catallax_numbers::Answer::exact(analytic::recognise(model, ids, dec))))
        .map(|answer| answer.value)
        .map_err(|refusal| crate::query_error("recognise", refusal))
}

/// Both readings of one body. A wall of a hole with a head is no hole of its own.
pub(super) fn joined(found: Recognised, cuts: Recognised) -> Recognised {
    let mut headed: BTreeSet<_> =
        cuts.compound_holes.iter().flat_map(|hole| hole.pilot_faces.iter().chain(&hole.head_faces).copied()).collect();
    for hole in &cuts.stepped_holes {
        headed.extend(hole.core_faces.iter().copied());
        headed.extend(hole.ends.iter().flat_map(|end| &end.stages).flat_map(|stage| stage.faces.iter().copied()));
    }
    let mut holes = Vec::new();
    let mut places = Vec::with_capacity(found.holes.len());
    for hole in found.holes {
        let plain = !hole.faces.iter().any(|face| headed.contains(face));
        places.push(plain.then_some(holes.len()));
        holes.extend(plain.then_some(hole));
    }
    let hole_patterns = found
        .hole_patterns
        .iter()
        .map(|pattern| pattern.iter().filter_map(|&hole| places[hole]).collect::<Vec<_>>())
        .filter(|members| members.len() > 1)
        .collect();
    Recognised { holes, hole_patterns, bosses: found.bosses, slots: found.slots, unread: found.unread, ..cuts }
}

#[cfg(test)]
mod tests {
    use catallax_shapes::Surface;
    use soliddraft_kernel_api::recognition::ChannelSection;
    use soliddraft_kernel_api::*;

    use crate::CatallaxKernel;

    fn block(k: &CatallaxKernel, tag: &str, from: Vec3, width: f64, height: f64, depth: f64) -> BodyId {
        let plane = Plane::XY.with_origin(from);
        let profile = Profile::rectangle(plane, Point2::new(0.0, 0.0), width, height);
        let sheet = k.create_body_from_profile(&OpTag::new(tag), &profile).unwrap().body;
        k.extrude(&OpTag::new(tag), sheet, &Extrude { distance: depth, direction: None }).unwrap().body
    }

    fn hole(
        k: &CatallaxKernel,
        body: BodyId,
        x: f64,
        y: f64,
        diameter: f64,
        depth: HoleDepth,
        head: Option<HoleHead>,
    ) -> BodyId {
        k.hole(
            &OpTag::new("drilled"),
            body,
            &Hole {
                placements: vec![HolePlacement { point: Vec3::new(x, y, 10.0), direction: -Vec3::Z, on_face: None }],
                diameter,
                depth,
                tip: HoleTip::Flat,
                head,
            },
        )
        .unwrap()
        .body
    }

    fn bare_step(k: &CatallaxKernel, body: BodyId) -> (CatallaxKernel, BodyId) {
        // Only STEP geometry crosses to the new kernel; no recipe or PMI is supplied.
        let step = k.export_step(body, &StepOptions::default()).unwrap();
        let source = step.text.as_bytes();
        let imported = CatallaxKernel::new();
        let result = imported
            .import_step(
                &OpTag::new("bare"),
                &ImportStepRequest {
                    source_solid: None,
                    name: "bare.step",
                    source,
                    sha256: &catallax_import::sha256_hex(source),
                    options: &ImportOptions::default(),
                    decisions: &[],
                    route: None,
                    was_exact: false,
                    numbering: None,
                    pose: None,
                },
            )
            .unwrap();
        let body = result.bodies[0].result.body;
        assert_eq!(imported.body_accuracy(body).unwrap(), BodyAccuracy::Exact);
        (imported, body)
    }

    fn close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-8, "{actual} != {expected}");
    }

    fn planar_z(k: &CatallaxKernel, body: BodyId, face: FaceId, expected: f64) {
        let solid = k.solid(body).unwrap();
        let model = &solid.app.checkpoint.built().model;
        let native = solid.ids.faces.iter().find(|(_, id)| **id == face).unwrap().0;
        let Surface::Plane(plane) = model.geom().surface(model.face(*native).surface) else {
            panic!("expected plane on {face:?}");
        };
        close(plane.normal.x.to_f64(), 0.0);
        close(plane.normal.y.to_f64(), 0.0);
        close(plane.origin.z.to_f64(), expected);
    }

    fn round_faces(k: &CatallaxKernel, body: BodyId, x: f64, radius: f64, cone: bool) -> Vec<FaceId> {
        let solid = k.solid(body).unwrap();
        let model = &solid.app.checkpoint.built().model;
        solid
            .ids
            .faces
            .iter()
            .filter_map(|(&native, &id)| {
                let matches = match model.geom().surface(model.face(native).surface) {
                    Surface::Cylinder(c) => {
                        !cone && c.origin.x.to_f64() == x && c.radius_sq.to_f64() == radius * radius
                    }
                    Surface::Cone(c) => cone && c.apex.x.to_f64() == x,
                    _ => false,
                };
                matches.then_some(id)
            })
            .collect()
    }

    /// The bolt holes of a round flange: its faces are bounded by whole circles, which have no
    /// corner to say that they reach beyond a hole.
    #[test]
    fn the_holes_of_a_round_flange_are_found_as_those_of_a_plate_are() {
        let k = CatallaxKernel::new();
        let disc = Profile::circle(Plane::XY, Point2::new(0.0, 0.0), 45.0);
        let sheet = k.create_body_from_profile(&OpTag::new("disc"), &disc).unwrap().body;
        let mut body =
            k.extrude(&OpTag::new("disc"), sheet, &Extrude { distance: 10.0, direction: None }).unwrap().body;
        body = hole(&k, body, 0.0, 0.0, 30.0, HoleDepth::Through, None);
        for (x, y) in [(32.0, 0.0), (0.0, 32.0), (-32.0, 0.0)] {
            body = hole(&k, body, x, y, 9.0, HoleDepth::Through, None);
        }
        body = hole(&k, body, 0.0, -32.0, 9.0, HoleDepth::Blind { depth: 4.0 }, None);
        let found = k.recognise(body).unwrap();
        let mut seen: Vec<_> =
            found.holes.iter().map(|h| (h.diameter.round() as u32, h.through == Some(true), h.depth)).collect();
        seen.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let through = (9, true, Some(10.0));
        assert_eq!(seen, [(9, false, Some(4.0)), through, through, through, (30, true, Some(10.0))]);
    }

    /// A hole for a taper pin is one hole, by the width of its narrow end, and is called tapered.
    #[test]
    fn a_tapered_hole_is_called_tapered() {
        let k = CatallaxKernel::new();
        let plate = block(&k, "plate", Vec3::ZERO, 40.0, 40.0, 10.0);
        // 10 wide at the bottom of the plate and 12 at its top.
        let [a, b, c, d] = [(0.0, -1.0), (4.9, -1.0), (6.1, 11.0), (0.0, 11.0)].map(|(x, z)| Point2::new(x, z));
        let outline = [(a, b), (b, c), (c, d), (d, a)].map(|(from, to)| Segment::Line { from, to }).to_vec();
        let plane = Plane { origin: Vec3::ZERO, normal: -Vec3::Y, x_dir: Vec3::X };
        let profile = Profile { plane, outer: Loop(outline), holes: Vec::new() };
        let sheet = k.create_body_from_profile(&OpTag::new("taper"), &profile).unwrap().body;
        let turn = Revolve { axis_origin: Vec3::ZERO, axis_direction: Vec3::Z, angle_deg: 360.0 };
        let tool = k.revolve(&OpTag::new("taper"), sheet, &turn).unwrap().body;
        let body = k.boolean(&OpTag::new("taper"), BooleanOp::Subtract, plate, tool).unwrap().body;
        let found = k.recognise(body).unwrap();
        let [hole] = &found.holes[..] else { panic!("one hole: {found:#?}") };
        assert_eq!((hole.tapered, hole.through, hole.depth.map(f64::round)), (true, Some(true), Some(10.0)));
        assert!((hole.diameter - 10.0).abs() < 1e-6, "{hole:?}");
    }

    #[test]
    fn bare_step_compound_holes_keep_wall_membership_and_axial_depth() {
        use soliddraft_kernel_api::recognition::CompoundHead;
        let k = CatallaxKernel::new();
        let plate = block(&k, "plate", Vec3::ZERO, 70.0, 40.0, 10.0);
        let body = hole(
            &k,
            plate,
            -22.0,
            0.0,
            4.0,
            HoleDepth::Blind { depth: 7.0 },
            Some(HoleHead::Counterbore { diameter: 10.0, depth: 2.0 }),
        );
        let body = hole(
            &k,
            body,
            22.0,
            0.0,
            4.0,
            HoleDepth::Through,
            Some(HoleHead::Countersink { diameter: 8.0, angle_deg: 90.0 }),
        );
        let body = hole(&k, body, 0.0, -10.0, 4.0, HoleDepth::Through, None);
        let body = hole(&k, body, 0.0, 10.0, 4.0, HoleDepth::Blind { depth: 6.0 }, None);

        let (k, body) = bare_step(&k, body);
        let got = k.recognise(body).unwrap();
        assert_eq!(got.compound_holes.len(), 2, "{got:#?}");
        assert_eq!(got.holes.len(), 2, "{got:#?}");
        assert!(got.holes.iter().any(|h| h.through == Some(true) && h.depth == Some(10.0)));
        assert!(got.holes.iter().any(|h| h.through == Some(false) && h.depth == Some(6.0)));
        for f in &got.compound_holes {
            let x = f.mouth_center.x;
            assert_eq!(f.mouth_center, Vec3::new(x, 0.0, 10.0));
            assert_eq!(f.direction, -Vec3::Z);
            close(f.pilot_diameter, 4.0);
            assert_eq!(f.pilot_faces, round_faces(&k, body, x, 2.0, false));
            assert!(!f.pilot_faces.is_empty());
            planar_z(&k, body, f.entry, 10.0);
            match f.head {
                CompoundHead::Counterbore { shoulder } => {
                    assert_eq!(x, -22.0);
                    assert!(!f.through);
                    close(f.head_diameter, 10.0);
                    close(f.depth, 7.0);
                    planar_z(&k, body, shoulder, 8.0);
                    planar_z(&k, body, f.end, 3.0);
                    assert_eq!(f.head_faces, round_faces(&k, body, x, 5.0, false));
                }
                CompoundHead::Countersink { angle_deg } => {
                    assert_eq!(x, 22.0);
                    assert!(f.through);
                    close(f.head_diameter, 8.0);
                    close(f.depth, 10.0);
                    close(angle_deg, 90.0);
                    planar_z(&k, body, f.end, 0.0);
                    assert_eq!(f.head_faces, round_faces(&k, body, x, 4.0, true));
                }
            }
            assert!(!f.head_faces.is_empty());
            close(f.head_depth, 2.0);
        }
    }

    /// Cuts a channel along X out of `body`: `outline` is its section on the YZ plane at
    /// `x` (u along Y, v along Z), swept `length` along X.
    fn channel(k: &CatallaxKernel, body: BodyId, tag: &str, x: f64, length: f64, outline: Vec<Segment>) -> BodyId {
        let plane = Plane { origin: Vec3::new(x, 0.0, 0.0), normal: Vec3::X, x_dir: Vec3::Y };
        let profile = Profile { plane, outer: Loop(outline), holes: Vec::new() };
        let sheet = k.create_body_from_profile(&OpTag::new(tag), &profile).unwrap().body;
        let tool = k.extrude(&OpTag::new(tag), sheet, &Extrude { distance: length, direction: None }).unwrap().body;
        k.boolean(&OpTag::new(tag), BooleanOp::Subtract, body, tool).unwrap().body
    }

    #[test]
    fn bare_step_reads_rounded_u_and_half_round_channels() {
        let k = CatallaxKernel::new();
        let plate = block(&k, "plate", Vec3::ZERO, 60.0, 30.0, 10.0);
        let p = Point2::new;
        let line = |from, to| Segment::Line { from, to };
        let arc = |center, from, to| Segment::Arc { center, from, to, clockwise: false };
        // 8 wide and 5 deep, with R2 rounds at its floor, from x = -20 to 0.
        let u = vec![
            line(p(-11.0, 12.0), p(-11.0, 7.0)),
            arc(p(-9.0, 7.0), p(-11.0, 7.0), p(-9.0, 5.0)),
            line(p(-9.0, 5.0), p(-5.0, 5.0)),
            arc(p(-5.0, 7.0), p(-5.0, 5.0), p(-3.0, 7.0)),
            line(p(-3.0, 7.0), p(-3.0, 12.0)),
            line(p(-3.0, 12.0), p(-11.0, 12.0)),
        ];
        let body = channel(&k, plate, "rounded", -20.0, 20.0, u);
        // 8 wide and 6 deep with a half-round floor, from x = 5 to 25.
        let half = vec![
            line(p(3.0, 12.0), p(3.0, 8.0)),
            arc(p(7.0, 8.0), p(3.0, 8.0), p(11.0, 8.0)),
            line(p(11.0, 8.0), p(11.0, 12.0)),
            line(p(11.0, 12.0), p(3.0, 12.0)),
        ];
        let body = channel(&k, body, "half", 5.0, 20.0, half);
        let (k, body) = bare_step(&k, body);
        let got = k.recognise(body).unwrap();
        assert!(got.recesses.is_empty() && got.holes.is_empty(), "{got:#?}");
        let [a, b] = got.channels.as_slice() else { panic!("two channels: {got:#?}") };
        let (u, half) = if matches!(a.section, ChannelSection::RoundedU { .. }) { (a, b) } else { (b, a) };
        assert_eq!(u.section, ChannelSection::RoundedU { radius: 2.0 });
        assert_eq!((u.walls.len(), u.ends.len(), u.open_ends), (4, 2, 0));
        close(u.width, 8.0);
        close(u.depth, 5.0);
        close(u.length.unwrap(), 20.0);
        assert_eq!(half.section, ChannelSection::HalfRound { radius: 4.0 });
        assert_eq!((half.walls.len(), half.ends.len(), half.open_ends), (2, 2, 0));
        close(half.width, 8.0);
        close(half.depth, 6.0);
        close(half.length.unwrap(), 20.0);
        for c in [u, half] {
            close(c.run.x.abs(), 1.0);
            assert_eq!(c.opens_onto.len(), 1);
            planar_z(&k, body, c.opens_onto[0], 10.0);
        }
    }

    #[test]
    fn bare_step_open_recess_is_not_also_a_channel() {
        let k = CatallaxKernel::new();
        let plate = block(&k, "plate", Vec3::ZERO, 60.0, 30.0, 10.0);
        let step = block(&k, "step", Vec3::new(26.0, 0.0, 7.0), 16.0, 12.0, 5.0);
        let body = k.boolean(&OpTag::new("step"), BooleanOp::Subtract, plate, step).unwrap().body;
        let (k, body) = bare_step(&k, body);
        let got = k.recognise(body).unwrap();
        assert_eq!(got.recesses.len(), 1, "{got:#?}");
        assert!(got.channels.is_empty(), "{:#?}", got.channels);
    }

    #[test]
    fn a_recess_along_a_round_bar_reads_as_a_channel() {
        // A 30 mm bar up the Z axis with a recess 8 wide and 4 deep from z = 15 to 45.
        let k = CatallaxKernel::new();
        let profile = Profile::circle(Plane::XY, Point2::new(0.0, 0.0), 15.0);
        let sheet = k.create_body_from_profile(&OpTag::new("rod"), &profile).unwrap().body;
        let rod = k.extrude(&OpTag::new("rod"), sheet, &Extrude { distance: 60.0, direction: None }).unwrap().body;
        let plane = Plane { origin: Vec3::new(11.0, 0.0, 30.0), normal: Vec3::X, x_dir: Vec3::Y };
        let profile = Profile::rectangle(plane, Point2::new(0.0, 0.0), 8.0, 30.0);
        let sheet = k.create_body_from_profile(&OpTag::new("recess"), &profile).unwrap().body;
        let tool = k.extrude(&OpTag::new("recess"), sheet, &Extrude { distance: 6.0, direction: None }).unwrap().body;
        let body = k.boolean(&OpTag::new("recess"), BooleanOp::Subtract, rod, tool).unwrap().body;
        let got = k.recognise(body).unwrap();
        assert!(got.recesses.is_empty(), "{got:#?}");
        let [channel] = got.channels.as_slice() else { panic!("one channel: {got:#?}") };
        assert_eq!(channel.section, ChannelSection::Flat);
        assert_eq!((channel.walls.len(), channel.ends.len(), channel.open_ends), (2, 2, 0));
        close(channel.width, 8.0);
        // From the top of the bar over the recess's middle down to its floor.
        close(channel.depth, 4.0);
        close(channel.length.unwrap(), 30.0);
        close(channel.run.z.abs(), 1.0);
        let solid = k.solid(body).unwrap();
        let model = &solid.app.checkpoint.built().model;
        let [bar] = channel.opens_onto.as_slice() else { panic!("one rim face: {channel:?}") };
        let native = *solid.ids.faces.iter().find(|(_, face)| *face == bar).unwrap().0;
        assert!(matches!(model.geom().surface(model.face(native).surface), Surface::Cylinder(_)));
    }

    #[test]
    fn bare_step_distinguishes_closed_pocket_and_open_step() {
        let k = CatallaxKernel::new();
        let plate = block(&k, "plate", Vec3::ZERO, 60.0, 30.0, 10.0);
        let pocket = block(&k, "pocket", Vec3::new(-14.0, 0.0, 8.0), 12.0, 8.0, 4.0);
        let step = block(&k, "step", Vec3::new(26.0, 0.0, 7.0), 16.0, 12.0, 5.0);
        let body = k.boolean(&OpTag::new("pocket"), BooleanOp::Subtract, plate, pocket).unwrap().body;
        let body = k.boolean(&OpTag::new("step"), BooleanOp::Subtract, body, step).unwrap().body;
        let (k, body) = bare_step(&k, body);
        let got = k.recognise(body).unwrap();
        assert_eq!(got.recesses.len(), 2, "{got:#?}");
        assert_eq!(got.recesses.iter().filter(|f| f.open_sided).count(), 1);
        for f in &got.recesses {
            let (depth, walls): (_, &[(u8, f64)]) = if f.open_sided {
                (3.0, &[(0, 18.0), (1, -6.0), (1, 6.0)])
            } else {
                (2.0, &[(0, -20.0), (0, -8.0), (1, -4.0), (1, 4.0)])
            };
            close(f.depth, depth);
            planar_z(&k, body, f.floor, 10.0 - depth);
            assert_eq!(f.opens_onto.len(), 1);
            planar_z(&k, body, f.opens_onto[0], 10.0);
            let solid = k.solid(body).unwrap();
            let model = &solid.app.checkpoint.built().model;
            let mut actual: Vec<(u8, f64)> = f
                .walls
                .iter()
                .map(|id| {
                    let native = *solid.ids.faces.iter().find(|(_, face)| *face == id).unwrap().0;
                    let Surface::Plane(plane) = model.geom().surface(model.face(native).surface) else {
                        panic!("expected wall plane");
                    };
                    close(plane.normal.z.to_f64(), 0.0);
                    if plane.normal.x.to_f64() != 0.0 {
                        (0, plane.origin.x.to_f64())
                    } else {
                        (1, plane.origin.y.to_f64())
                    }
                })
                .collect();
            actual.sort_by(|(axis, at), (other_axis, other_at)| {
                axis.cmp(other_axis).then_with(|| at.total_cmp(other_at))
            });
            assert_eq!(actual, walls);
        }
    }

    fn vertical_edge(k: &CatallaxKernel, body: BodyId, x: f64, y: f64) -> EdgeId {
        let solid = k.solid(body).unwrap();
        let model = &solid.app.checkpoint.built().model;
        solid
            .ids
            .edges
            .iter()
            .find_map(|(&edge, &id)| {
                let store = model.geom();
                let edge = model.edge(edge);
                let point = |v| store.position(model.vertex(v).point);
                let [a, b] = [point(edge.start?), point(edge.end?)];
                (a.x.to_f64() == x
                    && b.x.to_f64() == x
                    && a.y.to_f64() == y
                    && b.y.to_f64() == y
                    && a.z.to_f64() != b.z.to_f64())
                .then_some(id)
            })
            .unwrap()
    }

    #[test]
    fn bare_step_edge_treatments_require_two_proved_supports() {
        use soliddraft_kernel_api::recognition::EdgeTreatmentKind;
        let k = CatallaxKernel::new();
        let plate = block(&k, "plate", Vec3::ZERO, 40.0, 30.0, 10.0);
        let edge = vertical_edge(&k, plate, 20.0, 15.0);
        let body = k.fillet(&OpTag::new("round"), plate, &[edge], 2.0).unwrap().body;
        let edge = vertical_edge(&k, body, -20.0, -15.0);
        let body = k.chamfer(&OpTag::new("bevel"), body, &[edge], 1.0).unwrap().body;
        let edge = vertical_edge(&k, body, -20.0, 15.0);
        let body = k.chamfer_distances(&OpTag::new("unequal"), body, &[edge], 1.0, Some(2.0)).unwrap().body;
        let (k, body) = bare_step(&k, body);
        let got = k.recognise(body).unwrap();
        assert_eq!(got.edge_treatments.len(), 2, "{got:#?}");
        let solid = k.solid(body).unwrap();
        let model = &solid.app.checkpoint.built().model;
        let surface = |face| {
            let native = *solid.ids.faces.iter().find(|(_, id)| **id == face).unwrap().0;
            model.geom().surface(model.face(native).surface)
        };
        for f in &got.edge_treatments {
            let (x, y) = match f.kind {
                EdgeTreatmentKind::Fillet { radius } => {
                    close(radius, 2.0);
                    let Surface::Cylinder(cyl) = surface(f.face) else { panic!("not a cylinder") };
                    close(cyl.origin.x.to_f64(), 18.0);
                    close(cyl.origin.y.to_f64(), 13.0);
                    (20.0, 15.0)
                }
                EdgeTreatmentKind::Chamfer { setback } => {
                    close(setback, 1.0);
                    assert!(matches!(surface(f.face), Surface::Plane(_)));
                    (-20.0, -15.0)
                }
            };
            let mut supports = f.supports.map(|face| {
                let Surface::Plane(plane) = surface(face) else { panic!("not a support plane") };
                if plane.normal.x.to_f64() != 0.0 { (0, plane.origin.x.to_f64()) } else { (1, plane.origin.y.to_f64()) }
            });
            supports.sort_by_key(|p| p.0);
            assert_eq!(supports, [(0, x), (1, y)]);
        }
    }

    #[test]
    fn nontangent_cylinder_is_not_a_fillet() {
        let k = CatallaxKernel::new();
        let plate = block(&k, "plate", Vec3::ZERO, 40.0, 30.0, 10.0);
        let cutter = contract::cylinder(&k, Vec3::new(20.0, -15.0, -1.0), 3.0, 12.0);
        let body = k.boolean(&OpTag::new("corner cut"), BooleanOp::Subtract, plate, cutter).unwrap().body;
        assert!(!round_faces(&k, body, 20.0, 3.0, false).is_empty());
        let got = k.recognise(body).unwrap();
        assert!(got.edge_treatments.is_empty(), "{got:#?}");
    }

    #[test]
    fn bare_step_offset_head_is_not_a_compound_hole() {
        let k = CatallaxKernel::new();
        let plate = block(&k, "plate", Vec3::ZERO, 40.0, 30.0, 10.0);
        let body = hole(&k, plate, 0.0, 0.0, 4.0, HoleDepth::Through, None);
        let body = hole(&k, body, 2.5, 0.0, 10.0, HoleDepth::Blind { depth: 2.0 }, None);
        let (k, body) = bare_step(&k, body);
        let got = k.recognise(body).unwrap();
        assert!(got.compound_holes.is_empty(), "{got:#?}");
        assert!(!round_faces(&k, body, 0.0, 2.0, false).is_empty());
        assert!(!round_faces(&k, body, 2.5, 5.0, false).is_empty());
    }
}
