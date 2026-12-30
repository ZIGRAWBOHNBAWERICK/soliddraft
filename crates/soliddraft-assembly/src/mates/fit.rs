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
use super::given::Enclosed;
use super::solver::{nearest, rational};
use super::{Alignment, EndpointSelector, Entity, FaceEndpoint, Mate, MateRefusal, RefusalCode, StoredSupport};
use crate::document::AssemblyDocument;
use crate::placement::Placement;

/// What an end of a mate is, as far as any mate asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    Plane,
    /// A centre line or a straight edge; `curved` when it is a cylinder's, `cone` a cone's.
    Axis {
        curved: bool,
        cone: bool,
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
            Local::Axis(_) => Form::Axis { curved, cone: read.slope.is_some() },
            Local::Point(_) => Form::Point { curved },
            Local::Profile(_) => Form::Profile,
            Local::Slot(_) | Local::ArcSlot(_) => Form::Slot,
            Local::Outline(_) => Form::Outline,
            Local::Native(support) => Form::enclosed(support),
        }
    }

    fn enclosed(support: &Enclosed) -> Form {
        match support {
            Enclosed::Plane { .. } => Form::Plane,
            Enclosed::Axis { radius_squared, outward, slope, .. } => {
                Form::Axis { curved: radius_squared.is_some() && outward.is_some(), cone: slope.is_some() }
            }
            Enclosed::Point { radius_squared, outward, .. } => {
                Form::Point { curved: radius_squared.is_some() && outward.is_some() }
            }
        }
    }

    fn directed(self) -> bool {
        matches!(self, Form::Plane | Form::Axis { .. })
    }

    fn curved(self) -> bool {
        matches!(self, Form::Axis { curved: true, .. } | Form::Point { curved: true })
    }
}

/// Whether `rule` takes ends of these forms, in this order. Which parts they are on, and
/// whether the parts can get there, is for the solve.
pub(crate) fn takes(rule: &Rule, ends: &[Form]) -> bool {
    use super::Mechanism as M;
    use Form::{Axis, Outline, Plane, Point, Profile, Slot};
    match (rule, ends) {
        // A wall or a ball meets a flat face by touching it, which is a Tangent. A cone leans, so
        // it is no one distance from one either.
        (Rule::Picked(inner), [Plane, b] | [b, Plane]) if b.curved() && is_coincident(inner) => false,
        (Rule::Picked(inner), [Plane, Axis { cone: true, .. }] | [Axis { cone: true, .. }, Plane]) => {
            matches!(**inner, Rule::Tangent { .. }) && takes(inner, ends)
        }
        (Rule::Picked(inner), ends) => takes(inner, ends),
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
        (Rule::Tangent { .. }, [Plane, Axis { cone: true, .. }]) => true,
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

fn is_coincident(rule: &Rule) -> bool {
    matches!(rule, Rule::Parallel { coincident: true, .. })
}

/// The radius of a round edge, a wall or a ball, and whether it is the edge.
fn round(read: &Read) -> Option<(f64, bool)> {
    let root = |squared: f64| squared.sqrt();
    match (&read.local, &read.radius) {
        (Local::Native(support), _) => match support.as_ref() {
            Enclosed::Axis { radius_squared: Some(r), outward, .. }
            | Enclosed::Point { radius_squared: Some(r), outward, .. } => Some((root(r.near), outward.is_none())),
            _ => None,
        },
        (_, Some(r)) => Some((
            match &r.value {
                Ok(r) => nearest(r),
                Err(squared) => root(nearest(squared)),
            },
            r.outward.is_none(),
        )),
        _ => None,
    }
}

/// Whether a Coincident or Distance of `rule` between these ends says something else of what
/// was picked than of its centre: a flat face and a round edge, or for a Coincident a wall or
/// ball and what can lie on it.
fn on_itself(rule: &Rule, a: &Read, b: &Read) -> bool {
    let circle = |r: &Read| round(r).is_some_and(|(_, edge)| edge);
    let one = |a: &Read, b: &Read| match (Form::of(a), Form::of(b)) {
        (Form::Plane, _) if circle(b) => true,
        (Form::Plane, Form::Axis { cone: true, .. }) => true,
        (Form::Plane, b) => is_coincident(rule) && b.curved(),
        (
            Form::Axis { curved: true, .. },
            Form::Axis { curved: false, cone: false } | Form::Point { curved: false },
        ) => is_coincident(rule),
        (Form::Point { curved: true }, Form::Point { curved: false }) => is_coincident(rule),
        _ => false,
    };
    one(a, b) || one(b, a)
}

/// The ends of a new Coincident or Distance in the order it is stored, a flat face first, and
/// whether it holds what was picked itself. One that means the same either way says nothing.
pub(super) fn stored_as_picked(
    a: FaceEndpoint,
    b: FaceEndpoint,
    coincident: bool,
) -> (FaceEndpoint, FaceEndpoint, bool) {
    let read = |e: &FaceEndpoint| super::command::read_stored_support(&e.path, &e.entity, e.support.as_ref());
    let rule = Rule::Parallel { sign: 1, distance: Some(0.0), coincident };
    let picked = read(&a).zip(read(&b)).is_some_and(|(a, b)| on_itself(&rule, &a, &b));
    if picked && kind_of(&b) == PickKind::Plane { (b, a, true) } else { (a, b, picked) }
}

/// What an end of a mate is for people.
fn kind_of(end: &FaceEndpoint) -> PickKind {
    let edge = matches!(end.entity, Entity::Edge(_));
    let kind = |radius: bool, point: bool| match (point, radius, edge) {
        (true, true, _) => PickKind::Sphere,
        (true, false, _) => PickKind::Point,
        (false, true, false) => PickKind::Cylinder,
        (false, false, false) => PickKind::Cone,
        (false, true, true) => PickKind::Circle,
        (false, false, true) => PickKind::Line,
    };
    match &end.support {
        Some(StoredSupport::Axis { radius, .. }) => kind(radius.is_some(), false),
        Some(StoredSupport::Point { radius, .. }) => kind(radius.is_some(), true),
        Some(StoredSupport::Enclosed { support }) => match support.as_ref() {
            EnclosedSupport::Plane { .. } => PickKind::Plane,
            EnclosedSupport::Axis { radius_squared, .. } => kind(radius_squared.is_some(), false),
            EnclosedSupport::Point { radius_squared, .. } => kind(radius_squared.is_some(), true),
        },
        _ => PickKind::Plane,
    }
}

/// The plain rule and ends that hold what was picked itself. The circle of a round edge lies in
/// its plane, so a flat face meets that plane; a point or a line on a wall is one radius from
/// its centre, and so is a point on a ball; a round edge lies on a wall of its own size when
/// the two share a centre line.
pub(crate) fn as_picked(mate: &str, rule: &Rule, mut reads: Vec<Read>) -> Result<(Rule, Vec<Read>), MateRefusal> {
    if !on_itself(rule, &reads[0], &reads[1]) {
        return Ok((rule.clone(), reads));
    }
    if reads.iter().any(|r| Form::of(r) == Form::Plane) {
        for read in &mut reads {
            read.local = match std::mem::replace(&mut read.local, Local::Point(Default::default())) {
                Local::Axis(axis) => Local::Plane(super::command::plane_across(&axis)),
                Local::Native(support) => match *support {
                    Enclosed::Axis { direction, through, .. } => {
                        Local::Native(Box::new(Enclosed::Plane { normal: direction, through }))
                    }
                    other => Local::Native(Box::new(other)),
                },
                other => other,
            };
            read.radius = None;
        }
        return Ok((rule.clone(), reads));
    }
    let Rule::Parallel { sign, .. } = rule else { return Ok((rule.clone(), reads)) };
    let rounds = [round(&reads[0]), round(&reads[1])];
    if let [Some((a, _)), Some((b, _))] = rounds {
        // A bound this fine is well under what any solve resolves.
        if (a - b).abs() > 1e-9 * a.max(b) {
            let message =
                format!("{mate}: the round edge and the round face are different sizes, so the edge cannot lie on it");
            return Err(MateRefusal {
                mates: vec![mate.to_owned()],
                ..MateRefusal::new(RefusalCode::UnsupportedReference, message)
            });
        }
        return Ok((rule.clone(), reads));
    }
    let radius = rounds.into_iter().flatten().map(|(r, _)| r).next().expect("one is a wall or a ball");
    Ok((Rule::Parallel { sign: *sign, distance: Some(radius), coincident: false }, reads))
}

/// The refusal of ends `rule` does not take, saying what it does take.
pub(crate) fn refusal(mate: &str, rule: &Rule) -> MateRefusal {
    use super::Mechanism as M;
    let mut code = RefusalCode::UnsupportedReference;
    let takes = match rule {
        Rule::Picked(inner) if !is_coincident(inner) => return refusal(mate, inner),
        Rule::Picked(_) => "a flat face and a round one touch rather than coincide; use Tangent",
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
        Rule::Tangent { .. } => "tangent takes a round face, a ball or a cone against a flat face, or two round faces",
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
            PickKind::Cylinder => Form::Axis { curved: true, cone: false },
            PickKind::Cone => Form::Axis { curved: false, cone: true },
            PickKind::Circle | PickKind::Line => Form::Axis { curved: false, cone: false },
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
        let rule = Rule::Picked(Box::new(self.rule()));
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
    // Lying on a wall or a ball is another matter, for what can.
    let lies = |on: PickKind, x: PickKind| match on {
        PickKind::Cylinder => matches!(x, PickKind::Circle | PickKind::Line | PickKind::Point),
        PickKind::Sphere => x == PickKind::Point,
        _ => false,
    };
    let twice = match centred {
        true if lies(a, b) || lies(b, a) => None,
        true => Some(PairMate::Coincident),
        false => Some(PairMate::Concentric),
    };
    let rest = PairMate::ALL.into_iter().filter(|m| *m != likely && Some(*m) != twice && m.takes(a, b));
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
    /// A flat face of a part, with its material behind it. A reference plane has none.
    pub face: bool,
    /// Whether a round face looks away from its centre, as a shaft's does and a bore's does not.
    pub outward: Option<bool>,
}

impl Reference {
    /// It as `plane` mirrors it.
    pub fn mirrored(&self, plane: &Reference) -> Reference {
        let Some(n) = plane.direction else { return *self };
        let across = |v: DVec3| v - n * (2.0 * v.dot(n));
        Reference { direction: self.direction.map(across), at: plane.at + across(self.at - plane.at), ..*self }
    }

    /// How far apart the two are now, as a Distance between them measures it: from a flat face
    /// along its normal, or straight between two lines or points. Nothing when they do not lie
    /// so that they have one distance.
    pub fn apart(&self, other: &Reference) -> Option<f64> {
        let (flat, across) = (self.kind == PickKind::Plane, other.at - self.at);
        if !flat && other.kind == PickKind::Plane {
            return other.apart(self);
        }
        // A round edge is as far from a flat face as its own plane.
        let across_edge = flat && other.kind == PickKind::Circle;
        match (self.direction, other.direction) {
            (Some(n), Some(d)) => {
                let along = n.dot(d).abs();
                let parallel = along > 1.0 - 1e-9;
                match (flat, other.kind == PickKind::Plane || across_edge) {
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

/// Whether `mate` between these two has two answers, the one the other turned over, or on the
/// other side: whether the mate reads which way both of them point. A corner points no way, and
/// a line in a flat face lies in it either way round.
pub fn flips(mate: PairMate, a: PickKind, b: PickKind) -> bool {
    use PickKind::{Circle, Plane, Point, Sphere};
    let flat = [a, b].into_iter().filter(|k| *k == Plane).count();
    let points = |k: PickKind| !matches!(k, Point | Sphere);
    match mate {
        PairMate::Tangent => true,
        PairMate::Perpendicular => false,
        _ => points(a) && points(b) && (flat != 1 || a == Circle || b == Circle),
    }
}

/// Whether a distance between these two is measured to one side of a flat face, so that it has
/// another answer on the other side.
pub fn sided(mate: PairMate, a: PickKind, b: PickKind) -> bool {
    matches!(mate, PairMate::Distance | PairMate::LimitDistance) && [a, b].contains(&PickKind::Plane)
}

impl Mate {
    /// Whether its distance has another answer on the other side of a flat face.
    pub fn sided(&self) -> bool {
        match self {
            Mate::Distance { a, b, .. } => sided(PairMate::Distance, kind_of(a), kind_of(b)),
            Mate::LimitDistance { a, b, .. } => sided(PairMate::LimitDistance, kind_of(a), kind_of(b)),
            Mate::ProfileCenter { .. } => true,
            _ => false,
        }
    }

    /// Leaves a cone's slope out of what is stored where the mate does not read it: only a Tangent
    /// does. A release from before cones could touch a face still reads the others then.
    pub(super) fn store_what_it_reads(&mut self) {
        if matches!(self, Mate::Tangent { .. }) {
            return;
        }
        for end in self.faces_mut() {
            match &mut end.support {
                Some(StoredSupport::Axis { radius: None, outward, slope, .. }) => (*outward, *slope) = (None, None),
                Some(StoredSupport::Enclosed { support }) => {
                    if let EnclosedSupport::Axis { slope, .. } = support.as_mut() {
                        *slope = None;
                    }
                }
                _ => {}
            }
        }
    }

    /// Whether turning its alignment over gives another answer.
    pub fn flips(&self) -> bool {
        let (mate, a, b, itself) = match self {
            Mate::Coincident { a, b, picked, .. } => (PairMate::Coincident, a, b, *picked),
            Mate::Distance { a, b, picked, .. } => (PairMate::Distance, a, b, *picked),
            Mate::LimitDistance { a, b, picked, .. } => (PairMate::LimitDistance, a, b, *picked),
            _ => return self.alignment().is_some(),
        };
        // Without its own plane a round edge is a line.
        let kind = |end| match kind_of(end) {
            PickKind::Circle if !itself => PickKind::Line,
            kind => kind,
        };
        flips(mate, kind(a), kind(b))
    }
}

/// The alignment that turns a part least from where it is. Where neither turns it less the two
/// faces meet, as two parts put together do. What touches a face lies on the outside of it, and
/// what touches a reference plane stays on the side it is on.
pub fn nearest_alignment(mate: PairMate, a: &Reference, b: &Reference) -> Alignment {
    if mate == PairMate::Tangent {
        let (plane, round) = if a.kind == PickKind::Plane { (a, b) } else { (b, a) };
        let behind = plane.direction.is_some_and(|n| (round.at - plane.at).dot(n) < -1e-9);
        // A shaft opposed to the plane is in front of it, and so is a bore aligned with it.
        let front = if round.outward == Some(false) { Alignment::Aligned } else { Alignment::Opposed };
        return match (plane.kind == PickKind::Plane && !plane.face, behind, front) {
            (true, false, front) => front,
            (true, true, Alignment::Opposed) => Alignment::Aligned,
            _ => Alignment::Opposed,
        };
    }
    match (a.direction, b.direction) {
        (Some(p), Some(q)) if p.dot(q) > 1e-6 => Alignment::Aligned,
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
        let kind = kind_of(&end);
        let (direction, at) = lies(&end);
        // A plane stores its normal alone; a point on it comes from the plane itself.
        let at = match at {
            Some(at) => world.apply(at),
            None => self.face_plane(selector)?.0,
        };
        let outward = match &end.support {
            Some(StoredSupport::Axis { outward, .. } | StoredSupport::Point { outward, .. }) => *outward,
            Some(StoredSupport::Enclosed { support }) => match support.as_ref() {
                EnclosedSupport::Axis { outward, .. } | EnclosedSupport::Point { outward, .. } => *outward,
                EnclosedSupport::Plane { .. } => None,
            },
            _ => None,
        };
        let face = kind == PickKind::Plane && matches!(end.entity, Entity::Face(_));
        Ok(Reference { kind, direction: direction.map(|d| world.rotate(d)), at, face, outward })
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
        // An edge and a corner have no wall a flat face can touch along.
        assert_eq!(first(Plane, Cone), PairMate::Tangent);
        for other in [Circle, Line, Point] {
            assert_eq!(first(Plane, other), PairMate::Coincident, "{other:?}");
        }
        assert_eq!(first(Line, Line), PairMate::Coincident);
        assert_eq!(first(Point, Point), PairMate::Coincident);
        assert_eq!(first(Line, Point), PairMate::Coincident);
    }

    /// A round face meets a flat one only by touching it, and Coincident is offered between a
    /// wall or a ball and what can lie on it.
    #[test]
    fn coincident_is_offered_where_the_picks_themselves_can_meet() {
        let offered = |a, b| mates_for(a, b).contains(&PairMate::Coincident);
        for round in [Cylinder, Cone, Sphere] {
            assert!(!offered(Plane, round), "{round:?}");
            assert!(!offered(round, round), "{round:?}");
        }
        for on in [Circle, Line, Point] {
            assert!(offered(Cylinder, on), "{on:?}");
        }
        assert!(offered(Sphere, Point) && !offered(Sphere, Line));
        assert_eq!(mates_for(Plane, Cone), [PairMate::Tangent]);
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
            face: true,
            outward: None,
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
        let r = |kind, d: [f64; 3]| Reference {
            kind,
            direction: Some(DVec3::from_array(d)),
            at: DVec3::ZERO,
            face: true,
            outward: Some(true),
        };
        let up = r(Plane, [0.0, 0.0, 1.0]);
        let near = |b| nearest_alignment(PairMate::Coincident, &up, &b);
        assert_eq!(near(r(Plane, [0.0, 0.6, 0.8])), Alignment::Aligned);
        assert_eq!(near(r(Plane, [0.0, 0.6, -0.8])), Alignment::Opposed);
        assert_eq!(near(r(Plane, [1.0, 0.0, 0.0])), Alignment::Opposed);
        let shaft = r(Cylinder, [0.0, 0.0, 1.0]);
        assert_eq!(nearest_alignment(PairMate::Tangent, &up, &shaft), Alignment::Opposed);
        assert_eq!(nearest_alignment(PairMate::Concentric, &shaft, &shaft), Alignment::Aligned);

        // Below a face it is laid on the face; below a reference plane it stays below.
        let below = Reference { at: -DVec3::Z, ..shaft };
        let datum = Reference { face: false, ..up };
        let touch = |plane: &Reference, round: &Reference| {
            let way = nearest_alignment(PairMate::Tangent, plane, round);
            assert_eq!(way, nearest_alignment(PairMate::Tangent, round, plane));
            way
        };
        assert_eq!(touch(&up, &below), Alignment::Opposed);
        assert_eq!((touch(&datum, &shaft), touch(&datum, &below)), (Alignment::Opposed, Alignment::Aligned));
        let bore = |r: Reference| Reference { outward: Some(false), ..r };
        assert_eq!(touch(&datum, &bore(shaft)), Alignment::Aligned);
        assert_eq!(touch(&datum, &bore(below)), Alignment::Opposed);

        // Two faces that are mirror images already are aligned across the plane between them.
        let right = Reference { at: DVec3::X * 5.0, ..r(Plane, [1.0, 0.0, 0.0]) };
        let left = Reference { at: DVec3::X * -5.0, ..r(Plane, [-1.0, 0.0, 0.0]) };
        let middle = Reference { face: false, ..r(Plane, [1.0, 0.0, 0.0]) };
        assert_eq!(right.mirrored(&middle), left);
        assert_eq!(nearest_alignment(PairMate::Coincident, &right.mirrored(&middle), &left), Alignment::Aligned);
    }

    /// Flip is for two that both point somewhere the mate reads.
    #[test]
    fn a_mate_flips_only_where_it_has_two_answers() {
        let has = |mate, a, b| {
            assert_eq!(flips(mate, a, b), flips(mate, b, a));
            flips(mate, a, b)
        };
        use PairMate::*;
        for (mate, a, b) in [
            (Coincident, Plane, Plane),
            (Coincident, Plane, Circle),
            (Distance, Plane, Circle),
            (Concentric, Circle, Cylinder),
            (Coincident, Line, Line),
            (Tangent, Plane, Sphere),
        ] {
            assert!(has(mate, a, b), "{mate:?} of {a:?} and {b:?}");
        }
        for (mate, a, b) in [
            (Coincident, Plane, Point),
            (Coincident, Plane, Line),
            (Distance, Plane, Cylinder),
            (Concentric, Point, Circle),
            (Coincident, Point, Point),
            (Perpendicular, Plane, Plane),
        ] {
            assert!(!has(mate, a, b), "{mate:?} of {a:?} and {b:?}");
        }
    }
}
