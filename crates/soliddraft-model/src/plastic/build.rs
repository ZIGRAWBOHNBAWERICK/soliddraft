//! Builds the plastic features: each is one or more tapered extrusions from its start,
//! joined to the part or cut from it.
//!
//! The sizes a user types hold at the foot, on the start's plane, and every tool narrows
//! from there by the draft. A tool that joins starts on the exact plane of the face it
//! stands on, so the two meet without a gap at any tilt. A tool that cuts starts a little
//! above and is that much wider there, so no face of it lies in a face of the part.
//!
//! Every tool meets the part under one rule, in [`Work::join`] and [`Work::cut`]: neither may
//! leave a piece apart from the rest, and a cut takes material away and is open where it says.

use soliddraft_kernel_api::{
    BodyId, BooleanOp, Extrude, FaceId, FaceRole, KernelError, KernelResult, Loop, NOTHING_LEFT, OpResult, OpTag,
    Origin, Plane, Point2, Profile, ProfilePlace, Segment, Vec3,
};

use super::outline::{Outline, tidy, tidy_point};
use super::{
    BossFeature, LipFeature, PlasticPart, PlasticStart, RibEnds, RibFeature, SnapFeature, draft_problem, lean,
};
use crate::document::{Document, FeatureStatus};
use crate::evaluate::{Built, feature_error, number};
use crate::feature::{Feature, FeatureId, FeatureKind, SketchPlane};
use crate::reference::{Generator, ReferenceSlot};

/// How far above its start a cutting tool begins, in millimetres.
const LIFT: f64 = 1.0;
/// The least wall a rib's end is put in, in millimetres.
const LEAST_WALL: f64 = 0.02;
/// Two normals are parallel below this sine.
const SQUARE: f64 = 1e-9;

/// Where a feature stands, with the numbers it takes from the parting plane.
///
/// Everything is drawn in the parting plane's own frame, whatever way the sketch frame of the
/// face it stands on is turned. A size drawn on the parting plane and one drawn here then share
/// their numbers, and those are short. In a frame turned by an odd angle every corner is
/// rounded, and joining a rounded outline to a part took the kernel many times the work, up to
/// all it may spend.
struct Site {
    /// The parting plane's frame, looking the way the start looks.
    frame: Plane,
    /// The same frame moved to the start.
    plane: Plane,
    /// The face it stands on.
    face: Option<(BodyId, FaceId)>,
    /// The start's sketch frame, which places are given in.
    own: Plane,
    /// 1 when the feature rises along the frame's normal, -1 against it.
    sense: f64,
    /// Draft in degrees.
    draft: f64,
    /// The part's wall, mm.
    wall: f64,
}

impl Site {
    /// The way the feature rises.
    fn up(&self) -> Vec3 {
        self.plane.normal * self.sense
    }

    /// A model direction along the start, in its frame.
    fn along(&self, d: Vec3) -> Point2 {
        tidy_point(Point2::new(d.dot(self.plane.x_dir), d.dot(self.plane.y_dir())))
    }

    /// A place given in the start's sketch frame.
    fn place(&self, p: soliddraft_sketch::P2) -> Point2 {
        self.along(self.own.to_world(Point2::new(p.u, p.v)) - self.plane.origin)
    }

    /// The unit direction at an angle given in the start's sketch frame, exact along an axis.
    fn heading(&self, degrees: f64) -> Point2 {
        let own = heading(degrees);
        let d = self.along(self.own.x_dir * own.u + self.own.y_dir() * own.v);
        let near = |a: f64| a.abs() <= 1e-9;
        match (near(d.u), near(d.v)) {
            (true, _) => Point2::new(0.0, d.v.signum()),
            (_, true) => Point2::new(d.u.signum(), 0.0),
            _ => d,
        }
    }

    /// The model point over a frame point, `z` above the start.
    fn at(&self, p: Point2, z: f64) -> Vec3 {
        self.plane.to_world(p) + self.up() * z
    }

    /// The model direction of a frame direction.
    fn direction(&self, d: Point2) -> Vec3 {
        self.plane.x_dir * d.u + self.plane.y_dir() * d.v
    }
}

/// The part as the feature builds it up: its latest body and the names of the faces made.
struct Work<'a> {
    doc: &'a Document,
    feature: FeatureId,
    body: BodyId,
    mine: Option<BodyId>,
    faces: Vec<(Origin, Generator, usize)>,
    /// Tools made and not yet used, to release when a later step refuses.
    tools: Vec<BodyId>,
}

impl Work<'_> {
    fn tag(&self, step: &str) -> OpTag {
        OpTag::new(format!("{}.plastic.{step}", self.feature))
    }

    /// Keeps a tool until a later step uses it.
    fn keep(&mut self, tool: KernelResult<OpResult>) -> KernelResult<OpResult> {
        self.tools.extend(tool.as_ref().map(|made| made.body).ok());
        tool
    }

    /// Releases a used tool.
    fn used(&mut self, tool: BodyId) {
        self.tools.retain(|kept| *kept != tool);
        let _ = self.doc.kernel.release(tool);
    }

    /// Joins a tool to the part and releases the tool. Refuses one that stands apart.
    fn join(&mut self, tool: BodyId, step: &str) -> KernelResult<()> {
        if self.apply(BooleanOp::Union, tool, step)? {
            return refuse("This would stand apart from the part. Move it to where it meets the part.");
        }
        Ok(())
    }

    /// Cuts a tool from the part and releases the tool. `made` are the operations that made
    /// the tool. Refuses a cut that takes nothing away or parts the body, and one that is
    /// closed at an end in `open`, each with the reason to give.
    fn cut(&mut self, tool: BodyId, made: &[&OpResult], open: &[(FaceRole, &str)], step: &str) -> KernelResult<()> {
        if self.apply(BooleanOp::Subtract, tool, step)? {
            return refuse("This would cut the part in two. Make it smaller or move it.");
        }
        let left = self.faces_from(made)?;
        if left.is_empty() {
            return refuse("This takes nothing away from the part. Move it to where there is material.");
        }
        match open.iter().find(|(end, _)| left.contains(end)) {
            Some((_, why)) => refuse(*why),
            None => Ok(()),
        }
    }

    /// Joins or cuts, releases the tool and says whether the body has more pieces than before.
    fn apply(&mut self, op: BooleanOp, tool: BodyId, step: &str) -> KernelResult<bool> {
        let k = &self.doc.kernel;
        let before = k.pieces(self.body);
        let made = k.boolean(&self.tag(step), op, self.body, tool);
        self.used(tool);
        self.body = made?.body;
        if let Some(old) = self.mine.replace(self.body) {
            let _ = self.doc.kernel.release(old);
        }
        Ok(self.doc.kernel.pieces(self.body)? > before?)
    }

    /// Which faces that these operations made are in the part now.
    fn faces_from(&self, made: &[&OpResult]) -> KernelResult<Vec<FaceRole>> {
        let k = &self.doc.kernel;
        let origins: Vec<Vec<Origin>> = match k.face_carriers(self.body) {
            Ok(faces) => faces.into_iter().map(|face| face.origins).collect(),
            Err(_) => k.topology(self.body)?.faces.into_iter().map(|face| face.origins).collect(),
        };
        let from = |origin: &Origin| made.iter().any(|made| made.record.tag == origin.tag);
        Ok(origins.into_iter().flatten().filter(from).map(|origin| origin.role).collect())
    }

    /// Combines two tools into one and releases both.
    fn combine(&mut self, op: BooleanOp, target: BodyId, tool: BodyId, step: &str) -> KernelResult<BodyId> {
        let made = self.doc.kernel.boolean(&self.tag(step), op, target, tool);
        self.used(target);
        self.used(tool);
        Ok(self.keep(made)?.body)
    }

    /// Names the faces an operation made.
    fn name(&mut self, made: &OpResult, index: u32, part: impl Fn(&FaceRole) -> Option<PlasticPart>) {
        for (i, face) in made.record.face_roles.iter().enumerate() {
            if let Some(part) = part(&face.role) {
                let origin = Origin { tag: made.record.tag.clone(), role: face.role.clone() };
                self.faces.push((origin, Generator::Plastic { part, index }, i));
            }
        }
    }

    /// An extrusion from `from` above the start, by `height` upwards or downwards when
    /// negative, that narrows by the draft as it goes.
    fn taper(
        &mut self,
        site: &Site,
        spot: Spot,
        outer: Loop,
        holes: Vec<Loop>,
        span: (f64, f64),
        step: &str,
    ) -> KernelResult<OpResult> {
        self.leaning(site, spot, (outer, holes), span, site.draft, step)
    }

    /// The same at another angle: a negative one widens it as it goes.
    fn leaning(
        &mut self,
        site: &Site,
        spot: Spot,
        (outer, holes): (Loop, Vec<Loop>),
        (from, height): (f64, f64),
        draft: f64,
        step: &str,
    ) -> KernelResult<OpResult> {
        let k = &self.doc.kernel;
        let profile = Profile { plane: site.frame, outer, holes };
        let tag = self.tag(&format!("{step}.profile"));
        let place = ProfilePlace { face: site.face, offset: from * site.sense, at: spot.at, turn: spot.turn };
        let sheet = k.create_profile_moved(&tag, &profile, &place)?;
        let made = k.extrude_tapered(&self.tag(step), sheet.body, height * site.sense, draft);
        let _ = k.release(sheet.body);
        self.keep(made)
    }
}

fn refuse<T>(why: impl Into<String>) -> KernelResult<T> {
    Err(KernelError::InvalidInput(why.into()))
}

fn circle(center: Point2, radius: f64) -> Loop {
    Loop(vec![Segment::Circle { center: tidy_point(center), radius }])
}

fn polygon(corners: &[Point2]) -> Loop {
    let n = corners.len();
    Loop((0..n).map(|i| Segment::Line { from: corners[i], to: corners[(i + 1) % n] }).collect())
}

/// A rectangle from its `x` and `y` ranges. Its sides run: right, far, left, near.
fn rectangle(x: (f64, f64), y: (f64, f64)) -> Loop {
    polygon(&[(x.0, y.0), (x.1, y.0), (x.1, y.1), (x.0, y.1)].map(|(x, y)| tidy_point(Point2::new(x, y))))
}

/// Where a tool's outline is drawn on the start: about a point, turned to a direction. A
/// slanted rectangle drawn straight and turned as a whole has short numbers; drawn slanted,
/// the length of its sides is a root, and so is every number of the walls that rise from them.
#[derive(Clone, Copy, Debug)]
struct Spot {
    at: Point2,
    /// As [`ProfilePlace::turn`].
    turn: (f64, f64),
}

impl Spot {
    const START: Spot = Spot { at: Point2 { u: 0.0, v: 0.0 }, turn: (1.0, 0.0) };

    fn new(at: Point2, along: Point2) -> Spot {
        // The tangent of half the angle, or one over it past a quarter turn.
        let turn = if along.u >= 0.0 {
            (1.0, tidy(along.v / (1.0 + along.u)))
        } else {
            let half = tidy(along.v / (1.0 - along.u));
            (half, 1.0)
        };
        Spot { at: tidy_point(at), turn }
    }
}

/// The unit direction at an angle, exact at the quarter turns.
fn heading(degrees: f64) -> Point2 {
    match degrees.rem_euclid(360.0) {
        0.0 => Point2::new(1.0, 0.0),
        90.0 => Point2::new(0.0, 1.0),
        180.0 => Point2::new(-1.0, 0.0),
        270.0 => Point2::new(0.0, -1.0),
        other => {
            let (s, c) = other.to_radians().sin_cos();
            Point2::new(c, s)
        }
    }
}

/// The side an outer loop's segment made, by its place in the loop.
fn side(role: &FaceRole) -> Option<usize> {
    match role {
        FaceRole::Side { loop_index: 0, segment, .. } => Some(*segment as usize),
        _ => None,
    }
}

impl Document {
    /// The parting plane of the part, if it has one.
    pub fn parting(&self) -> Option<(FeatureId, &super::PartingFeature)> {
        self.features().iter().find_map(|f| match &f.kind {
            FeatureKind::Parting(parting) => Some((f.id, parting)),
            _ => None,
        })
    }

    /// Finds where a feature stands. `draft` is its own, if it states one.
    fn site(
        &self,
        parting: FeatureId,
        start: &PlasticStart,
        draft: Option<f64>,
        current: Option<BodyId>,
    ) -> Result<Site, Box<Built>> {
        let failed = |why: &str| Box::new(Built::failed(current, why));
        let (Some(FeatureKind::Parting(settings)), Some(pull)) =
            (self.feature(parting).map(|f| &f.kind), self.reference_plane(parting))
        else {
            let missing = self.missing_plane(parting, ReferenceSlot::Plane);
            return Err(Box::new(Built::pass(FeatureStatus::RepairNeeded(vec![missing]), current)));
        };
        let (draft, wall) = (draft.unwrap_or(settings.draft_deg), settings.wall);
        if let Some(problem) = draft_problem(draft) {
            return Err(failed(&problem));
        }
        match start {
            PlasticStart::Parting { flip } => {
                let sense = if *flip { -1.0 } else { 1.0 };
                Ok(Site { frame: pull, plane: pull, face: None, own: pull, sense, draft, wall })
            }
            PlasticStart::Face { face } => {
                let source = SketchPlane::Face { face: face.clone() };
                let (own, support) = self.sketch_plane_of(&source, current).map_err(|mut built| {
                    if let FeatureStatus::RepairNeeded(items) = &mut built.status {
                        items.iter_mut().for_each(|item| item.slot = ReferenceSlot::Start);
                    }
                    built
                })?;
                if own.normal.cross(pull.normal).length() > SQUARE {
                    return Err(failed("This face is not parallel to the parting plane, so pick one that is."));
                }
                let frame = Plane { normal: pull.normal * own.normal.dot(pull.normal).signum(), ..pull };
                let up = (own.origin - frame.origin).dot(frame.normal);
                let plane = frame.with_origin(frame.origin + frame.normal * up);
                let face = support.map(|support| (support.body, support.face));
                Ok(Site { frame, plane, face, own, sense: 1.0, draft, wall })
            }
        }
    }

    /// Runs one feature's operations and gathers their result.
    fn plastic(
        &self,
        f: &Feature,
        current: Option<BodyId>,
        site: Result<Site, Box<Built>>,
        make: impl FnOnce(&Site, &mut Work<'_>) -> KernelResult<()>,
    ) -> Built {
        let site = match site {
            Ok(site) => site,
            Err(stopped) => return *stopped,
        };
        let Some(body) = current else {
            return Built::failed(current, "Make the part's wall first.");
        };
        let mut work = Work { doc: self, feature: f.id, body, mine: None, faces: Vec::new(), tools: Vec::new() };
        match make(&site, &mut work) {
            Ok(()) => {
                let mut built = Built::pass(FeatureStatus::Ok, Some(work.body));
                built.owned = work.mine;
                built.names = number(work.faces).into();
                built
            }
            Err(error) => {
                for body in work.tools.into_iter().chain(work.mine) {
                    let _ = self.kernel.release(body);
                }
                Built::failed(current, feature_error(error))
            }
        }
    }

    pub(crate) fn build_rib(&self, f: &Feature, rib: &RibFeature, current: Option<BodyId>) -> Built {
        if let Some(problem) = rib.problem() {
            return Built::failed(current, problem);
        }
        self.plastic(f, current, self.site(rib.parting, &rib.start, rib.draft_deg, current), |site, work| {
            let foot = rib.foot(site.wall);
            if foot - 2.0 * lean(site.draft, rib.height) <= 0.0 {
                return refuse("The draft closes the rib before its top. Make it thicker or lower.");
            }
            let (from, to) = (site.place(rib.from), site.place(rib.to));
            let length = (to.u - from.u).hypot(to.v - from.v);
            let along = Point2::new((to.u - from.u) / length, (to.v - from.v) / length);
            let line = RibLine { from, along, length, foot, height: rib.height };
            let ends = match rib.ends {
                RibEnds::IntoWalls => rib_ends(site, work, &line)?,
                RibEnds::AsDrawn => [RibEnd::AsDrawn; 2],
            };
            let outline = line.outline(-ends[0].beyond(), length + ends[1].beyond());
            let made = work.taper(site, line.spot(), outline, Vec::new(), (0.0, rib.height), "rib")?;
            work.name(&made, 0, |role| match (role, side(role)) {
                (_, Some(0)) => Some(PlasticPart::RibRight),
                (_, Some(1)) => Some(PlasticPart::RibEnd),
                (_, Some(2)) => Some(PlasticPart::RibLeft),
                (_, Some(3)) => Some(PlasticPart::RibStart),
                (FaceRole::EndCap, _) => Some(PlasticPart::Top),
                _ => None,
            });
            work.join(made.body, "join")?;
            // An end that a wall takes in leaves no face of its own.
            let left = work.faces_from(&[&made])?;
            let shows = |end: usize| left.iter().any(|role| side(role) == Some([3, 1][end]));
            if (0..2).any(|end| matches!(ends[end], RibEnd::InWall { .. }) && shows(end)) {
                return refuse(IN_PART);
            }
            Ok(())
        })
    }

    pub(crate) fn build_boss(&self, f: &Feature, boss: &BossFeature, current: Option<BodyId>) -> Built {
        if let Some(problem) = boss.problem() {
            return Built::failed(current, problem);
        }
        self.plastic(f, current, self.site(boss.parting, &boss.start, boss.draft_deg, current), |site, work| {
            let radius = boss.diameter / 2.0;
            if radius <= lean(site.draft, boss.height) {
                return refuse("The draft closes the boss before its top. Make it wider or lower.");
            }
            if boss.hole.is_some_and(|hole| hole.diameter / 2.0 <= lean(site.draft, hole.depth)) {
                return refuse("The draft closes the boss's hole before its floor. Make it wider or shallower.");
            }
            if boss.hole.is_some_and(|hole| hole.diameter / 2.0 >= radius - lean(site.draft, boss.height)) {
                return refuse("The hole must be narrower than the top of its boss.");
            }
            for (i, centre) in boss.points.iter().map(|p| site.place(*p)).enumerate() {
                let index = i as u32;
                let post = work.taper(
                    site,
                    Spot::START,
                    circle(centre, radius),
                    Vec::new(),
                    (0.0, boss.height),
                    &format!("b{i}.post"),
                )?;
                work.name(&post, index, |role| match role {
                    FaceRole::Side { .. } => Some(PlasticPart::BossWall),
                    FaceRole::EndCap => Some(PlasticPart::Top),
                    _ => None,
                });
                work.join(post.body, &format!("b{i}.join"))?;
            }
            // Every post stands before the first hole is cut, so no post and nothing a post
            // stands on fills a hole again.
            for (i, centre) in boss.points.iter().map(|p| site.place(*p)).enumerate() {
                let Some(hole) = boss.hole else { break };
                let mouth = circle(centre, hole.diameter / 2.0 + lean(site.draft, LIFT));
                let span = (boss.height + LIFT, -(hole.depth + LIFT));
                let drill = work.taper(site, Spot::START, mouth, Vec::new(), span, &format!("b{i}.hole"))?;
                work.name(&drill, i as u32, |role| match role {
                    FaceRole::Side { .. } => Some(PlasticPart::BossHole),
                    FaceRole::EndCap => Some(PlasticPart::BossHoleFloor),
                    _ => None,
                });
                let covered = "Something stands over the boss's hole. Move the boss or make it taller.";
                work.cut(drill.body, &[&drill], &[(FaceRole::StartCap, covered)], &format!("b{i}.cut"))?;
            }
            Ok(())
        })
    }

    pub(crate) fn build_lip(&self, f: &Feature, lip: &LipFeature, current: Option<BodyId>) -> Built {
        if let Some(problem) = lip.problem() {
            return Built::failed(current, problem);
        }
        let start = PlasticStart::Face { face: lip.face.clone() };
        self.plastic(f, current, self.site(lip.parting, &start, lip.draft_deg, current), |site, work| {
            let (body, face) = site.face.ok_or_else(|| KernelError::InvalidInput("Pick a face for the lip.".into()))?;
            let loops = self.kernel.face_loops(body, face)?;
            let Some((outline, holes)) = Outline::of(&loops, &site.plane) else { return refuse(NO_OUTLINE) };
            // A groove takes the lip with room all round, and starts above the face.
            let room = if lip.groove { lip.clearance + lean(site.draft, LIFT) } else { 0.0 };
            let span = if lip.groove { (LIFT, -(lip.height + lip.clearance + LIFT)) } else { (0.0, lip.height) };
            if lip.width + 2.0 * room <= 2.0 * lean(site.draft, span.1.abs()) {
                return refuse("The draft closes the lip before its end. Make it wider or lower.");
            }
            let inset = lip.inset_for(site.wall);
            let band = Band { near: inset - room, far: inset + lip.width + room, span, groove: lip.groove };
            let (tool, made) = band.build(site, work, &outline, &holes)?;
            let made: Vec<&OpResult> = made.iter().collect();
            if lip.groove {
                let covered = "Something stands on the face in the groove's way. Move it or change the inset.";
                work.cut(tool, &made, &[(FaceRole::StartCap, covered)], "cut")
            } else {
                work.join(tool, "join")
            }
        })
    }

    pub(crate) fn build_snap(&self, f: &Feature, snap: &SnapFeature, current: Option<BodyId>) -> Built {
        if let Some(problem) = snap.problem() {
            return Built::failed(current, problem);
        }
        self.plastic(f, current, self.site(snap.parting, &snap.start, snap.draft_deg, current), |site, work| {
            if let Some(problem) = snap.draft_fits(site.draft) {
                return refuse(problem);
            }
            for i in 0..snap.places.len() {
                if snap.window { cut_window(site, work, snap, i)? } else { add_hook(site, work, snap, i)? }
            }
            Ok(())
        })
    }
}

const NO_OUTLINE: &str =
    "A lip cannot follow the outline of this face, so pick a face with only straight and circular edges.";
const IN_PART: &str = "A wall takes in only a part of the rib's end. Move or lower the rib, or let it end as drawn.";

/// How one end of a rib is made.
#[derive(Clone, Copy, Debug, PartialEq)]
enum RibEnd {
    /// Where it is drawn, in the open.
    AsDrawn,
    /// This far past its drawn point, inside a wall.
    InWall { beyond: f64 },
}

impl RibEnd {
    fn beyond(self) -> f64 {
        match self {
            RibEnd::AsDrawn => 0.0,
            RibEnd::InWall { beyond } => beyond,
        }
    }
}

/// A rib's centre line and size.
struct RibLine {
    from: Point2,
    along: Point2,
    length: f64,
    foot: f64,
    height: f64,
}

impl RibLine {
    /// Its foot between two places along the line, measured from its first point.
    fn outline(&self, start: f64, end: f64) -> Loop {
        rectangle((start, end), (-self.foot / 2.0, self.foot / 2.0))
    }

    fn spot(&self) -> Spot {
        Spot::new(self.from, self.along)
    }
}

/// Where a rib's ends go: from each drawn point on out, into the first wall that takes in the
/// whole end face, or as drawn where nothing stands in the way.
///
/// The rib is drawn out past the part both ways and the part taken from it. What is left are
/// the gaps between walls. An end face shows wherever a gap reaches, since a gap is in one
/// piece, so the first place from the drawn point on that no gap reaches is inside a wall.
/// Reach is measured square to the end face, which leans by the draft. The join swallows the
/// end, so it may lie anywhere inside.
fn rib_ends(site: &Site, work: &mut Work<'_>, line: &RibLine) -> KernelResult<[RibEnd; 2]> {
    let k = &{ work.doc }.kernel;
    let run = site.direction(line.along);
    let bounds = k.topology(work.body)?.bbox;
    let first = site.at(line.from, 0.0);
    let (mut low, mut high) = (0.0_f64, line.length);
    for i in 0..8 {
        let pick = |bit: usize, a: f64, b: f64| if i >> bit & 1 == 0 { a } else { b };
        let (a, b) = (bounds.min, bounds.max);
        let reach = (Vec3::new(pick(0, a.x, b.x), pick(1, a.y, b.y), pick(2, a.z, b.z)) - first).dot(run);
        (low, high) = (low.min(reach), high.max(reach));
    }
    let past = 10.0 + 2.0 * lean(site.draft, line.height);
    let bar = work.taper(
        site,
        line.spot(),
        line.outline(low - past, high + past),
        Vec::new(),
        (0.0, line.height),
        "rib.reach",
    )?;
    let gaps = k.boolean(&work.tag("rib.gaps"), BooleanOp::Subtract, bar.body, work.body);
    let gaps = work.keep(gaps)?.body;
    let mut ends = [RibEnd::AsDrawn; 2];
    for (way, end) in [-1.0, 1.0].into_iter().zip(&mut ends) {
        let square = run * way + site.up() * lean(site.draft, 1.0);
        let drawn = (first + run * if way > 0.0 { line.length } else { 0.0 }).dot(square);
        let spans = |body: BodyId| -> KernelResult<Vec<(f64, f64)>> {
            let mut spans = k.piece_spans(body, square)?;
            spans.iter_mut().for_each(|(low, high)| (*low, *high) = (*low - drawn, *high - drawn));
            spans.retain(|(_, high)| *high > 0.0);
            spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            Ok(spans)
        };
        let mut inside = 0.0_f64;
        let mut wall = None;
        for (low, high) in spans(gaps)? {
            if low - inside > LEAST_WALL {
                wall = Some(low - inside);
                break;
            }
            inside = inside.max(high);
        }
        if let Some(wall) = wall {
            // An end drawn inside a wall is there already.
            let further = if inside > 0.0 { inside + (wall / 2.0).min(site.wall / 2.0) } else { 0.0 };
            *end = RibEnd::InWall { beyond: (further * 100.0).round() / 100.0 };
            continue;
        }
        // Nothing takes in the whole end. It ends as drawn when nothing is there at all.
        match k.boolean(&work.tag("rib.met"), BooleanOp::Intersect, bar.body, work.body) {
            Err(KernelError::Unsupported(why)) if why == NOTHING_LEFT => {}
            met => {
                let met = work.keep(met)?.body;
                let any = !spans(met)?.is_empty();
                work.used(met);
                if any {
                    return refuse(IN_PART);
                }
            }
        }
    }
    work.used(gaps);
    work.used(bar.body);
    Ok(ends)
}

/// What a lip or groove takes up on its face: the places between `near` and `far` from the
/// face's edge, and from the edge of every hole in its way, so it goes round those holes.
struct Band {
    near: f64,
    far: f64,
    /// Where it starts above the face and how far it goes.
    span: (f64, f64),
    groove: bool,
}

impl Band {
    /// The tool and the operations that made its faces.
    fn build(
        &self,
        site: &Site,
        work: &mut Work<'_>,
        outline: &Outline,
        holes: &[Outline],
    ) -> KernelResult<(BodyId, Vec<OpResult>)> {
        const NO_ROOM: &str = "The lip does not fit inside this face. Use a smaller inset or width.";
        let fits = |outline: Option<Outline>| outline.ok_or_else(|| KernelError::InvalidInput(NO_ROOM.into()));
        let (outer, inner) = (fits(outline.inset(self.near))?, fits(outline.inset(self.far))?);
        let holes: Vec<&Outline> = holes.iter().filter(|hole| hole.takes_from(&outer, &inner)).collect();
        let end = if self.groove { PlasticPart::GrooveFloor } else { PlasticPart::Top };
        if holes.is_empty() {
            let made =
                work.taper(site, Spot::START, outer.to_loop(false), vec![inner.to_loop(true)], self.span, "lip")?;
            for (i, face) in made.record.face_roles.iter().enumerate() {
                let (part, index) = match &face.role {
                    FaceRole::Side { loop_index: 0, segment, .. } => (PlasticPart::LipOutside, *segment),
                    FaceRole::Side { segment, .. } => (PlasticPart::LipInside, *segment),
                    FaceRole::EndCap => (end, 0),
                    _ => continue,
                };
                let origin = Origin { tag: made.record.tag.clone(), role: face.role.clone() };
                work.faces.push((origin, Generator::Plastic { part, index }, i));
            }
            return Ok((made.body, vec![made]));
        }

        // The face without `near` all round, less the face without `far` all round. What is
        // taken away starts and ends past the lip and leans the other way.
        let (from, height) = self.span;
        let way = height.signum();
        let past = |by: f64| (from - way * by, height + 2.0 * way * by);
        let shift = |by: f64| lean(site.draft, by);
        let empty = |error: KernelError| match error {
            KernelError::Unsupported(why) if why == NOTHING_LEFT => KernelError::InvalidInput(NO_ROOM.into()),
            other => other,
        };
        let mut made = vec![work.taper(site, Spot::START, outer.to_loop(false), Vec::new(), self.span, "lip.outer")?];
        let mut sides = [0, 0];
        let mut name = |work: &mut Work<'_>, made: &OpResult, inside: bool| {
            let part = if inside { PlasticPart::LipInside } else { PlasticPart::LipOutside };
            for (i, face) in made.record.face_roles.iter().enumerate() {
                if let FaceRole::Side { .. } = &face.role {
                    let origin = Origin { tag: made.record.tag.clone(), role: face.role.clone() };
                    work.faces.push((origin, Generator::Plastic { part, index: sides[usize::from(inside)] }, i));
                    sides[usize::from(inside)] += 1;
                }
            }
        };
        name(work, &made[0], false);
        work.name(&made[0], 0, |role| (*role == FaceRole::EndCap).then_some(end));
        let mut tool = made[0].body;
        for (i, hole) in holes.iter().enumerate() {
            let round = fits(hole.inset(shift(LIFT) - self.near))?.to_loop(false);
            let away = work.leaning(
                site,
                Spot::START,
                (round, Vec::new()),
                past(LIFT),
                -site.draft,
                &format!("lip.round{i}"),
            )?;
            name(work, &away, false);
            tool = work.combine(BooleanOp::Subtract, tool, away.body, &format!("lip.clear{i}")).map_err(empty)?;
            made.push(away);
        }
        let middle = fits(outline.inset(self.far + shift(LIFT)))?.to_loop(false);
        let middle = work.leaning(site, Spot::START, (middle, Vec::new()), past(LIFT), -site.draft, "lip.inner")?;
        name(work, &middle, true);
        let mut inside = middle.body;
        made.push(middle);
        for (i, hole) in holes.iter().enumerate() {
            let round = fits(hole.inset(-self.far - shift(2.0 * LIFT)))?.to_loop(false);
            let kept = work.taper(site, Spot::START, round, Vec::new(), past(2.0 * LIFT), &format!("lip.behind{i}"))?;
            name(work, &kept, true);
            inside =
                work.combine(BooleanOp::Subtract, inside, kept.body, &format!("lip.behind{i}.cut")).map_err(empty)?;
            made.push(kept);
        }
        let tool = work.combine(BooleanOp::Subtract, tool, inside, "lip.band").map_err(empty)?;
        Ok((tool, made))
    }
}

/// One hook: a drafted beam, and at its end a wedge drafted on the same two sides.
fn add_hook(site: &Site, work: &mut Work<'_>, snap: &SnapFeature, i: usize) -> KernelResult<()> {
    let k = &{ work.doc }.kernel;
    let place = snap.places[i];
    let (foot, out, index) = (site.place(place.point), site.heading(place.angle_deg), i as u32);
    let (half, wide) = (snap.thickness / 2.0, (-snap.width / 2.0, snap.width / 2.0));
    let top = snap.length + snap.head(site.draft);
    let beam = work.taper(
        site,
        Spot::new(foot, out),
        rectangle((-half, half), wide),
        Vec::new(),
        (0.0, top),
        &format!("s{i}.beam"),
    )?;
    work.name(&beam, index, |role| match (role, side(role)) {
        (_, Some(0)) => Some(PlasticPart::SnapRight),
        (_, Some(1)) => Some(PlasticPart::SnapFront),
        (_, Some(2)) => Some(PlasticPart::SnapLeft),
        (_, Some(3)) => Some(PlasticPart::SnapBack),
        (FaceRole::EndCap, _) => Some(PlasticPart::Top),
        _ => None,
    });
    // The wedge's outline seen from the side: x the way the catch points, y up. It starts
    // inside the beam, and its slope runs back into it.
    let front = |z: f64| half - lean(site.draft, z);
    let inner = (front(top) - snap.thickness / 4.0).max(0.0);
    let tip = front(snap.length) + snap.catch;
    let end = snap.length + (tip - inner) / snap.lead_deg.to_radians().tan();
    let corners = [Point2::new(inner, snap.length), Point2::new(tip, snap.length), Point2::new(inner, end)];
    let across = site.direction(Point2::new(-out.v, out.u)) * -site.sense;
    let reach = snap.width / 2.0 + 1.0;
    let plane = Plane { origin: site.at(foot, 0.0) - across * reach, normal: across, x_dir: site.direction(out) };
    let profile = Profile { plane, outer: polygon(&corners), holes: Vec::new() };
    let sheet = k.create_body_from_profile(&work.tag(&format!("s{i}.wedge.profile")), &profile)?;
    let extrude = Extrude { distance: 2.0 * reach, direction: Some(across) };
    let wedge = k.extrude(&work.tag(&format!("s{i}.wedge")), sheet.body, &extrude);
    let _ = k.release(sheet.body);
    let wedge = work.keep(wedge)?;
    work.name(&wedge, index, |role| match side(role) {
        Some(0) => Some(PlasticPart::Catch),
        Some(1) => Some(PlasticPart::LeadIn),
        _ => None,
    });
    // The same two sides as the beam's, so the wedge's lie in them. Its other sides stay clear
    // of the wedge to the top, however much they lean.
    let clear = 1.0 + lean(site.draft, top);
    let sides = rectangle((-clear, half + snap.catch + clear), wide);
    let sides = work.taper(site, Spot::new(foot, out), sides, Vec::new(), (0.0, top), &format!("s{i}.sides"))?;
    let wedge = work.combine(BooleanOp::Intersect, sides.body, wedge.body, &format!("s{i}.catch"))?;
    let hook = work.combine(BooleanOp::Union, beam.body, wedge, &format!("s{i}.hook"))?;
    work.join(hook, &format!("s{i}.join"))
}

/// One window: an opening through the wall the hook's catch faces, with drafted sides.
fn cut_window(site: &Site, work: &mut Work<'_>, snap: &SnapFeature, i: usize) -> KernelResult<()> {
    let k = &{ work.doc }.kernel;
    let place = snap.places[i];
    let (foot, out, index) = (site.place(place.point), site.heading(place.angle_deg), i as u32);
    let low = snap.length - snap.clearance;
    let high = snap.length + snap.catch / snap.lead_deg.to_radians().tan() + snap.clearance;
    if low <= 0.0 {
        return refuse("The window would open at the foot of the hook. Make the hook longer.");
    }
    let wide = snap.width / 2.0 + snap.clearance;
    let narrow = wide - lean(site.draft, high - low);
    if narrow <= 0.0 {
        return refuse("The draft closes the window. Make the hook wider.");
    }
    let across = site.direction(Point2::new(-out.v, out.u)) * -site.sense;
    // Seen looking out through the wall: x across, y up.
    let corners =
        [Point2::new(-wide, low), Point2::new(wide, low), Point2::new(narrow, high), Point2::new(-narrow, high)];
    let outward = site.direction(out);
    let plane = Plane { origin: site.at(foot, 0.0), normal: outward, x_dir: -across };
    let profile = Profile { plane, outer: polygon(&corners.map(tidy_point)), holes: Vec::new() };
    let sheet = k.create_body_from_profile(&work.tag(&format!("s{i}.window.profile")), &profile)?;
    let distance = tidy(snap.thickness / 2.0 + snap.clearance + site.wall + LIFT);
    let extrude = Extrude { distance, direction: Some(outward) };
    let made = k.extrude(&work.tag(&format!("s{i}.window")), sheet.body, &extrude);
    let _ = k.release(sheet.body);
    let made = work.keep(made)?;
    work.name(&made, index, |role| match side(role) {
        Some(0) => Some(PlasticPart::WindowLedge),
        Some(1) => Some(PlasticPart::WindowRight),
        Some(2) => Some(PlasticPart::WindowTop),
        Some(3) => Some(PlasticPart::WindowLeft),
        _ => None,
    });
    let blind = "The window does not go through the wall. Move it closer to the wall, or check the part's wall \
                 thickness.";
    let open = [(FaceRole::StartCap, blind), (FaceRole::EndCap, blind)];
    work.cut(made.body, &[&made], &open, &format!("s{i}.cut"))
}
