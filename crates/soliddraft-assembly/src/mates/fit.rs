//! Which mates two picks can take, decided in one place.
//!
//! What a mate accepts depends only on what its ends are: a plane, a centre line or a point,
//! and whether the line or point belongs to a curved face. [`takes`] says it once. The solver
//! refuses by it and the window offers by it, so nothing is offered that would be refused for
//! its kind. [`mates_for`] ranks the pairwise mates two picks can take, the likely one first,
//! and [`nearest_alignment`] keeps a part as near its present turn as the mate allows.

use glam::DVec3;
use soliddraft_kernel_api::{EnclosedSupport, SupportBounds};

use super::bodies::{Rule, Scope};
use super::command::{Local, Read};
use super::solver::{nearest, rational};
use super::{Alignment, EndpointSelector, Entity, FaceEndpoint, Mate, MateRefusal, RefusalCode, StoredSupport};
use crate::document::AssemblyDocument;
use crate::placement::Placement;

/// What an end of a mate is, as far as any mate asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    Plane,
    /// A centre line or a straight edge; `curved` when it is a curved face's.
    Axis {
        curved: bool,
    },
    /// A corner or a centre; `curved` when it is a ball's.
    Point {
        curved: bool,
    },
    Profile,
    Slot,
    Outline,
}

impl Form {
    pub(crate) fn of(read: &Read) -> Form {
        let curved = read.radius.as_ref().is_some_and(|r| r.outward.is_some());
        match &read.local {
            Local::Plane(_) => Form::Plane,
            Local::Axis(_) => Form::Axis { curved },
            Local::Point(_) => Form::Point { curved },
            Local::Profile(_) => Form::Profile,
            Local::Slot(_) | Local::ArcSlot(_) => Form::Slot,
            Local::Outline(_) => Form::Outline,
            Local::Native(support) => Form::enclosed(support),
        }
    }

    fn enclosed(support: &EnclosedSupport) -> Form {
        match support {
            EnclosedSupport::Plane { .. } => Form::Plane,
            EnclosedSupport::Axis { radius_squared, outward, .. } => {
                Form::Axis { curved: radius_squared.is_some() && outward.is_some() }
            }
            EnclosedSupport::Point { radius_squared, outward, .. } => {
                Form::Point { curved: radius_squared.is_some() && outward.is_some() }
            }
        }
    }

    fn directed(self) -> bool {
        matches!(self, Form::Plane | Form::Axis { .. })
    }

    fn curved(self) -> bool {
        matches!(self, Form::Axis { curved: true } | Form::Point { curved: true })
    }
}

/// Whether `rule` takes ends of these forms, in this order. Which parts they are on, and
/// whether the parts can get there, is for the solve.
pub(crate) fn takes(rule: &Rule, ends: &[Form]) -> bool {
    use super::Mechanism as M;
    use Form::{Axis, Outline, Plane, Point, Profile, Slot};
    match (rule, ends) {
        (Rule::Mechanical { mechanism, .. }, ends) => match (mechanism, ends) {
            (M::Gear, [Axis { .. }, Axis { .. }, Axis { .. }, Axis { .. }]) => true,
            (M::Screw | M::UniversalJoint, [Axis { .. }, Axis { .. }]) => true,
            (M::RackAndPinion, [Axis { .. }, Axis { .. }, along]) => along.directed(),
            _ => false,
        },
        (Rule::Angle { .. }, [a, b, about]) => a.directed() && b.directed() && about.directed(),
        (Rule::Parallel { distance: None, .. } | Rule::Perpendicular, ends) => {
            matches!(ends, [Plane, Plane] | [Axis { .. }, Axis { .. }])
        }
        (Rule::Parallel { coincident, .. }, ends) => match ends {
            [Axis { .. }, Point { .. }] | [Point { .. }, Axis { .. }] => *coincident,
            [Plane | Axis { .. } | Point { .. }, Plane | Axis { .. } | Point { .. }] => true,
            _ => false,
        },
        (Rule::Concentric { .. }, ends) => {
            matches!(ends, [Axis { .. } | Point { .. }, Axis { .. } | Point { .. }])
        }
        (Rule::Tangent { .. }, [a, b]) => (*a == Plane || a.curved()) && b.curved(),
        (Rule::Hinge { .. }, ends) => matches!(ends, [Axis { .. }, Axis { .. }, Plane, Plane]),
        (Rule::Symmetric { .. }, ends) => {
            matches!(
                ends,
                [Plane, Plane, Plane] | [Axis { .. }, Axis { .. }, Plane] | [Point { .. }, Point { .. }, Plane]
            )
        }
        (Rule::Coupler { .. }, [a, b]) => a.directed() && b.directed(),
        (Rule::Limit { .. }, ends) => {
            matches!(ends, [Plane, Plane | Axis { .. } | Point { .. }] | [Axis { .. } | Point { .. }, Plane])
        }
        (Rule::Width { .. }, ends) => *ends == [Plane; 4],
        (Rule::Profile { .. }, ends) => *ends == [Profile; 2],
        (Rule::Slot { .. }, ends) => matches!(ends, [Slot, Axis { .. }]),
        (Rule::Path { .. }, [Outline, Point { .. }, steered @ ..]) => steered.iter().all(|e| e.directed()),
        (Rule::Cam { .. }, [Outline, follower]) => follower.curved() || matches!(follower, Point { .. }),
        _ => false,
    }
}

/// The refusal of ends `rule` does not take, saying what it does take.
pub(crate) fn refusal(mate: &str, rule: &Rule) -> MateRefusal {
    use super::Mechanism as M;
    let mut code = RefusalCode::UnsupportedReference;
    let takes = match rule {
        Rule::Mechanical { mechanism: M::Gear, .. } => "a gear pair takes two round joints",
        Rule::Mechanical { mechanism: M::Screw, .. } => "a screw takes one round joint",
        Rule::Mechanical { mechanism: M::RackAndPinion, .. } => {
            "a rack and pinion takes a round joint and a flat face or straight edge the rack slides along"
        }
        Rule::Mechanical { mechanism: M::UniversalJoint, .. } => "a universal joint takes two round shafts",
        Rule::Angle { .. } => "an angle is between flat faces, straight edges or round faces",
        Rule::Parallel { coincident: true, .. } => "these two cannot be made to coincide",
        Rule::Parallel { distance: Some(_), .. } => {
            "a distance is between two flat faces, two centre lines, two points, or a flat face and any of them"
        }
        Rule::Parallel { .. } => "only two flat faces or two centre lines can be made parallel",
        Rule::Perpendicular => "only two flat faces or two centre lines can be set at right angles",
        Rule::Width { .. } => {
            code = RefusalCode::UnsupportedPlane;
            "a width takes four flat faces"
        }
        Rule::Concentric { .. } => "concentric takes round faces, edges and points, not flat faces",
        Rule::Tangent { .. } => "tangent takes a round face or ball against a flat face or another round face",
        Rule::Hinge { .. } => "a hinge takes two round faces, then two flat faces",
        Rule::Symmetric { .. } => "symmetric takes two of one kind, then the flat face or plane between them",
        Rule::Coupler { .. } => "a coupler takes flat faces or centre lines, which say the way each part slides",
        Rule::Limit { .. } => "a limited distance is measured from a flat face",
        Rule::Profile { .. } => "profile center takes two flat faces or two round edges",
        Rule::Slot { .. } => "a slot takes a wall of the slot, then the pin's round face",
        Rule::Path { .. } => "a path takes a flat face whose outline is the path, then a ball or a corner",
        Rule::Cam { .. } => "a cam takes the cam's flat end face, then a roller, a ball or a corner",
    };
    MateRefusal { mates: vec![mate.to_owned()], ..MateRefusal::new(code, format!("{mate}: {takes}")) }
}

/// What a pick is, for people and for choosing a mate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    /// A flat face or a reference plane.
    Plane,
    /// The wall of a hole or a shaft.
    Cylinder,
    /// A tapered round face.
    Cone,
    /// A ball.
    Sphere,
    /// A round edge.
    Circle,
    /// A straight edge.
    Line,
    /// A corner.
    Point,
}

impl PickKind {
    /// The kind for people.
    pub fn words(self) -> &'static str {
        match self {
            PickKind::Plane => "flat face",
            PickKind::Cylinder => "round face",
            PickKind::Cone => "cone",
            PickKind::Sphere => "ball",
            PickKind::Circle => "round edge",
            PickKind::Line => "straight edge",
            PickKind::Point => "corner",
        }
    }

    fn form(self) -> Form {
        match self {
            PickKind::Plane => Form::Plane,
            PickKind::Cylinder => Form::Axis { curved: true },
            PickKind::Cone | PickKind::Circle | PickKind::Line => Form::Axis { curved: false },
            PickKind::Sphere => Form::Point { curved: true },
            PickKind::Point => Form::Point { curved: false },
        }
    }

    /// Whether it has a centre someone lines things up on.
    fn round(self) -> bool {
        matches!(self, PickKind::Cylinder | PickKind::Cone | PickKind::Sphere | PickKind::Circle)
    }
}

/// A mate between two picks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairMate {
    /// On one plane, line or point.
    Coincident,
    /// On one centre.
    Concentric,
    /// Touching.
    Tangent,
    /// A set distance apart.
    Distance,
    /// The same way.
    Parallel,
    /// At right angles.
    Perpendicular,
    /// A distance between two limits.
    LimitDistance,
}

impl PairMate {
    const ALL: [PairMate; 7] = [
        PairMate::Coincident,
        PairMate::Concentric,
        PairMate::Tangent,
        PairMate::Distance,
        PairMate::Parallel,
        PairMate::Perpendicular,
        PairMate::LimitDistance,
    ];

    fn rule(self) -> Rule {
        match self {
            PairMate::Coincident => Rule::Parallel { sign: 1, distance: Some(0.0), coincident: true },
            PairMate::Concentric => Rule::Concentric { sign: Some(1), lock: None },
            PairMate::Tangent => Rule::Tangent { sign: -1 },
            PairMate::Distance => Rule::Parallel { sign: 1, distance: Some(1.0), coincident: false },
            PairMate::Parallel => Rule::Parallel { sign: 1, distance: None, coincident: false },
            PairMate::Perpendicular => Rule::Perpendicular,
            PairMate::LimitDistance => Rule::Limit { sign: 1, min: 0.0, max: 1.0 },
        }
    }

    /// Whether it takes these two, whichever was picked first.
    fn takes(self, a: PickKind, b: PickKind) -> bool {
        let rule = self.rule();
        takes(&rule, &[a.form(), b.form()]) || takes(&rule, &[b.form(), a.form()])
    }
}

/// The mates two picks can take, the likely one first: two flat faces lie on each other, two
/// round ones share a centre, a flat and a round one touch, and anything else meets.
pub fn mates_for(a: PickKind, b: PickKind) -> Vec<PairMate> {
    let flat = [a, b].iter().filter(|k| **k == PickKind::Plane).count();
    // On anything but a flat face the two say one thing: the centres or lines are one. It goes
    // by the name that fits what was picked.
    let centred = flat == 0 && (a.round() || b.round());
    let likely = match flat {
        0 if centred => PairMate::Concentric,
        1 if PairMate::Tangent.takes(a, b) => PairMate::Tangent,
        _ => PairMate::Coincident,
    };
    let twice = if centred { PairMate::Coincident } else { PairMate::Concentric };
    let rest = PairMate::ALL.into_iter().filter(|m| *m != likely && *m != twice && m.takes(a, b));
    std::iter::once(likely).chain(rest).collect()
}

/// A pick as it stands in the assembly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reference {
    /// What it is.
    pub kind: PickKind,
    /// A plane's outward normal or a line's direction, in the assembly.
    pub direction: Option<DVec3>,
    /// A point on it, in the assembly.
    pub at: DVec3,
}

impl Reference {
    /// How far apart the two are now, as a Distance between them measures it: from a flat face
    /// along its normal, or straight between two lines or points. Nothing when they do not lie
    /// so that they have one distance.
    pub fn apart(&self, other: &Reference) -> Option<f64> {
        let (flat, across) = (self.kind == PickKind::Plane, other.at - self.at);
        if !flat && other.kind == PickKind::Plane {
            return other.apart(self);
        }
        match (self.direction, other.direction) {
            (Some(n), Some(d)) => {
                let along = n.dot(d).abs();
                let parallel = along > 1.0 - 1e-9;
                match (flat, other.kind == PickKind::Plane) {
                    (true, true) => parallel.then(|| across.dot(n)),
                    (true, false) => (along < 1e-9).then(|| across.dot(n)),
                    _ => parallel.then(|| across.reject_from(n).length()),
                }
            }
            (Some(n), None) if flat => Some(across.dot(n)),
            (None, None) => Some(across.length()),
            _ => None,
        }
    }
}

/// The alignment that turns a part least from where it is. Where neither turns it less the two
/// faces meet, as two parts put together do.
pub fn nearest_alignment(mate: PairMate, a: &Reference, b: &Reference) -> Alignment {
    match (a.direction, b.direction) {
        (Some(p), Some(q)) if mate != PairMate::Tangent && p.dot(q) > 1e-6 => Alignment::Aligned,
        _ => Alignment::Opposed,
    }
}

fn middle(b: &SupportBounds) -> f64 {
    let end = |r| rational(r).map_or(f64::NAN, |v| nearest(&v));
    (end(&b.lo) + end(&b.hi)) * 0.5
}

/// The direction and a point of what an endpoint supports, in its part's frame.
fn lies(end: &FaceEndpoint) -> (Option<DVec3>, Option<DVec3>) {
    let signed = |n: [i8; 3]| DVec3::from_array(n.map(f64::from));
    let bounds = |b: &[SupportBounds; 3]| DVec3::from_array(b.each_ref().map(middle));
    match &end.support {
        None => (end.entity.stored_normal().map(signed), None),
        Some(StoredSupport::Axis { direction, through, .. }) => {
            (Some(signed(*direction)), Some(DVec3::from_array(*through)))
        }
        Some(StoredSupport::Point { at, .. }) => (None, Some(DVec3::from_array(*at))),
        Some(StoredSupport::Enclosed { support }) => match support.as_ref() {
            EnclosedSupport::Plane { normal: way, through } | EnclosedSupport::Axis { direction: way, through, .. } => {
                (bounds(way).try_normalize(), Some(bounds(through)))
            }
            EnclosedSupport::Point { at, .. } => (None, Some(bounds(at))),
        },
        Some(StoredSupport::Profile { normal, centre, .. }) => {
            (Some(signed(*normal)), Some(DVec3::from_array(*centre)))
        }
        Some(StoredSupport::Slot { depth, ends, .. }) => (Some(signed(*depth)), Some(DVec3::from_array(ends[0]))),
        Some(StoredSupport::ArcSlot { depth, centre, .. }) => (Some(signed(*depth)), Some(DVec3::from_array(*centre))),
        Some(StoredSupport::Outline { normal, offset, .. }) => (Some(signed(*normal)), Some(signed(*normal) * *offset)),
    }
}

/// The ways `mate` reads its ends pointing, in the frames `world` gives their parts.
pub(super) fn directions(mate: &Mate, world: impl Fn(&crate::OccurrencePath) -> Option<Placement>) -> Vec<DVec3> {
    let faces = mate.faces().into_iter();
    faces.filter_map(|end| Some(world(&end.path)?.rotate(lies(end).0?))).collect()
}

impl AssemblyDocument {
    /// What `selector` names is and where it stands, or why no mate can hold it.
    pub fn pick_reference(&mut self, selector: &EndpointSelector) -> Result<Reference, MateRefusal> {
        self.finish_loading();
        let truth = self.assembly.clone();
        let end = self.endpoint(&truth, selector)?;
        let world = Scope::new(&truth, &self.table, &self.store).world(&end.path);
        let world = world.ok_or_else(|| MateRefusal::invalid(format!("no occurrence at {}", end.path)))?;
        let edge = matches!(end.entity, Entity::Edge(_));
        let kind = |radius: bool, point: bool| match (point, radius, edge) {
            (true, true, _) => PickKind::Sphere,
            (true, false, _) => PickKind::Point,
            (false, true, false) => PickKind::Cylinder,
            (false, false, false) => PickKind::Cone,
            (false, true, true) => PickKind::Circle,
            (false, false, true) => PickKind::Line,
        };
        let kind = match &end.support {
            Some(StoredSupport::Axis { radius, .. }) => kind(radius.is_some(), false),
            Some(StoredSupport::Point { radius, .. }) => kind(radius.is_some(), true),
            Some(StoredSupport::Enclosed { support }) => match support.as_ref() {
                EnclosedSupport::Plane { .. } => PickKind::Plane,
                EnclosedSupport::Axis { radius_squared, .. } => kind(radius_squared.is_some(), false),
                EnclosedSupport::Point { radius_squared, .. } => kind(radius_squared.is_some(), true),
            },
            _ => PickKind::Plane,
        };
        let (direction, at) = lies(&end);
        // A plane stores its normal alone; a point on it comes from the plane itself.
        let at = match at {
            Some(at) => world.apply(at),
            None => self.face_plane(selector)?.0,
        };
        Ok(Reference { kind, direction: direction.map(|d| world.rotate(d)), at })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PickKind::*;

    const KINDS: [PickKind; 7] = [Plane, Cylinder, Cone, Sphere, Circle, Line, Point];

    #[test]
    fn two_picks_choose_their_mate() {
        let first = |a, b| mates_for(a, b)[0];
        assert_eq!(first(Plane, Plane), PairMate::Coincident);
        for round in [Cylinder, Cone, Sphere, Circle] {
            for other in [Cylinder, Cone, Sphere, Circle, Line, Point] {
                assert_eq!(first(round, other), PairMate::Concentric, "{round:?} and {other:?}");
            }
        }
        assert_eq!(first(Plane, Cylinder), PairMate::Tangent);
        assert_eq!(first(Plane, Sphere), PairMate::Tangent);
        // A cone, an edge and a corner have no wall a flat face can touch along.
        for other in [Cone, Circle, Line, Point] {
            assert_eq!(first(Plane, other), PairMate::Coincident, "{other:?}");
        }
        assert_eq!(first(Line, Line), PairMate::Coincident);
        assert_eq!(first(Point, Point), PairMate::Coincident);
        assert_eq!(first(Line, Point), PairMate::Coincident);
    }

    /// Every pair has a mate, the order of the picks does not matter, and nothing is offered
    /// twice or that the solver refuses for its kind.
    #[test]
    fn every_pair_is_offered_what_the_solver_takes() {
        for a in KINDS {
            for b in KINDS {
                let offered = mates_for(a, b);
                assert_eq!(offered, mates_for(b, a), "{a:?} and {b:?}");
                for (i, mate) in offered.iter().enumerate() {
                    assert!(mate.takes(a, b), "{mate:?} for {a:?} and {b:?}");
                    assert!(!offered[..i].contains(mate));
                }
            }
        }
    }

    #[test]
    fn the_distance_now_is_measured_as_the_mate_measures_it() {
        let r = |kind, d: Option<[f64; 3]>, at: [f64; 3]| Reference {
            kind,
            direction: d.map(DVec3::from_array),
            at: DVec3::from_array(at),
        };
        let top = r(Plane, Some([0.0, 0.0, 1.0]), [0.0, 0.0, 10.0]);
        let under = r(Plane, Some([0.0, 0.0, -1.0]), [5.0, 5.0, 25.0]);
        let shaft = r(Cylinder, Some([1.0, 0.0, 0.0]), [0.0, 3.0, 14.0]);
        assert_eq!(top.apart(&under), Some(15.0));
        assert_eq!((top.apart(&shaft), shaft.apart(&top)), (Some(4.0), Some(4.0)));
        assert_eq!(top.apart(&r(Cylinder, Some([0.0, 0.0, 1.0]), [0.0; 3])), None);
        assert_eq!(shaft.apart(&r(Line, Some([-1.0, 0.0, 0.0]), [9.0, 0.0, 10.0])), Some(5.0));
        assert_eq!(r(Point, None, [0.0; 3]).apart(&r(Sphere, None, [0.0, 3.0, 4.0])), Some(5.0));
    }

    #[test]
    fn the_alignment_is_the_nearest_turn_and_faces_meet_when_neither_is_nearer() {
        let r = |kind, d: [f64; 3]| Reference { kind, direction: Some(DVec3::from_array(d)), at: DVec3::ZERO };
        let up = r(Plane, [0.0, 0.0, 1.0]);
        let near = |b| nearest_alignment(PairMate::Coincident, &up, &b);
        assert_eq!(near(r(Plane, [0.0, 0.6, 0.8])), Alignment::Aligned);
        assert_eq!(near(r(Plane, [0.0, 0.6, -0.8])), Alignment::Opposed);
        assert_eq!(near(r(Plane, [1.0, 0.0, 0.0])), Alignment::Opposed);
        let shaft = r(Cylinder, [0.0, 0.0, 1.0]);
        assert_eq!(nearest_alignment(PairMate::Tangent, &up, &shaft), Alignment::Opposed);
        assert_eq!(nearest_alignment(PairMate::Concentric, &shaft, &shaft), Alignment::Aligned);
    }
}
