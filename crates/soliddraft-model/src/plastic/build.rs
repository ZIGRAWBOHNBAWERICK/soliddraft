//! Builds the plastic features: each is one or more tapered extrusions from its start,
//! joined to the part or cut from it.
//!
//! The sizes a user types hold at the foot, on the start's plane, and every tool narrows
//! from there by the draft. A tool that joins starts on the exact plane of the face it
//! stands on, so the two meet without a gap at any tilt. A tool that cuts starts a little
//! above and is that much wider there, so no face of it lies in a face of the part.

use soliddraft_kernel_api::{
    BodyId, BooleanOp, Extrude, FaceRole, FaceSupport, KernelError, KernelResult, Loop, OpResult, OpTag, Origin, Plane,
    Point2, Profile, Segment, TessellationParams, Vec3,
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
/// Two normals are parallel below this sine.
const SQUARE: f64 = 1e-9;

/// Where a feature stands, with the numbers it takes from the parting plane.
struct Site {
    /// The start's sketch frame.
    plane: Plane,
    /// The face the plane is taken from.
    support: Option<FaceSupport>,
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

    /// Joins a tool to the part or cuts it away, and releases the tool.
    fn apply(&mut self, op: BooleanOp, tool: BodyId, step: &str) -> KernelResult<()> {
        let made = self.doc.kernel.boolean(&self.tag(step), op, self.body, tool);
        self.used(tool);
        self.body = made?.body;
        if let Some(old) = self.mine.replace(self.body) {
            let _ = self.doc.kernel.release(old);
        }
        Ok(())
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
        outer: Loop,
        holes: Vec<Loop>,
        (from, height): (f64, f64),
        step: &str,
    ) -> KernelResult<OpResult> {
        let k = &self.doc.kernel;
        let plane = site.plane.with_origin(site.plane.origin + site.up() * from);
        let profile = Profile { plane, outer, holes };
        let tag = self.tag(&format!("{step}.profile"));
        let sheet = match site.support {
            Some(support) => {
                let support = FaceSupport { offset: support.offset + from * site.sense, ..support };
                k.create_profile_on_face(&tag, &profile, support)?
            }
            None => k.create_body_from_profile(&tag, &profile)?,
        };
        let made = k.extrude_tapered(&self.tag(step), sheet.body, height * site.sense, site.draft);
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

/// A rectangle in a frame turned to `along`, from `x` and `y` ranges measured from `centre`.
/// Its sides run: right, far, left, near.
fn turned_rectangle(centre: Point2, along: Point2, x: (f64, f64), y: (f64, f64)) -> Loop {
    let at = |x: f64, y: f64| {
        tidy_point(Point2::new(centre.u + along.u * x - along.v * y, centre.v + along.v * x + along.u * y))
    };
    polygon(&[at(x.0, y.0), at(x.1, y.0), at(x.1, y.1), at(x.0, y.1)])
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

fn point(p: soliddraft_sketch::P2) -> Point2 {
    Point2::new(p.u, p.v)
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
        let (plane, support, sense) = match start {
            PlasticStart::Parting { flip } => (pull, None, if *flip { -1.0 } else { 1.0 }),
            PlasticStart::Face { face } => {
                let source = SketchPlane::Face { face: face.clone() };
                let (plane, support) = self.sketch_plane_of(&source, current).map_err(|mut built| {
                    if let FeatureStatus::RepairNeeded(items) = &mut built.status {
                        items.iter_mut().for_each(|item| item.slot = ReferenceSlot::Start);
                    }
                    built
                })?;
                if plane.normal.cross(pull.normal).length() > SQUARE {
                    return Err(failed("Coming soon"));
                }
                (plane, support, 1.0)
            }
        };
        Ok(Site { plane, support, sense, draft, wall })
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
                built.names = number(work.faces);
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
            let (from, to) = (point(rib.from), point(rib.to));
            let length = (to.u - from.u).hypot(to.v - from.v);
            let along = Point2::new((to.u - from.u) / length, (to.v - from.v) / length);
            let (mut start, mut end) = (0.0, length);
            if rib.ends == RibEnds::IntoWalls {
                let line = RibLine { from, along, length, foot, height: rib.height };
                (start, end) = self.reach_to_walls(site, work.body, &line)?;
            }
            let outline = turned_rectangle(from, along, (start, end), (-foot / 2.0, foot / 2.0));
            let made = work.taper(site, outline, Vec::new(), (0.0, rib.height), "rib")?;
            work.name(&made, 0, |role| match (role, side(role)) {
                (_, Some(0)) => Some(PlasticPart::RibRight),
                (_, Some(1)) => Some(PlasticPart::RibEnd),
                (_, Some(2)) => Some(PlasticPart::RibLeft),
                (_, Some(3)) => Some(PlasticPart::RibStart),
                (FaceRole::EndCap, _) => Some(PlasticPart::Top),
                _ => None,
            });
            work.apply(BooleanOp::Union, made.body, "join")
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
            for (i, centre) in boss.points.iter().map(|p| point(*p)).enumerate() {
                let index = i as u32;
                let post =
                    work.taper(site, circle(centre, radius), Vec::new(), (0.0, boss.height), &format!("b{i}.post"))?;
                work.name(&post, index, |role| match role {
                    FaceRole::Side { .. } => Some(PlasticPart::BossWall),
                    FaceRole::EndCap => Some(PlasticPart::Top),
                    _ => None,
                });
                let Some(hole) = boss.hole else {
                    work.apply(BooleanOp::Union, post.body, &format!("b{i}.join"))?;
                    continue;
                };
                let mouth = circle(centre, hole.diameter / 2.0 + lean(site.draft, LIFT));
                let drill = work.taper(
                    site,
                    mouth,
                    Vec::new(),
                    (boss.height + LIFT, -(hole.depth + LIFT)),
                    &format!("b{i}.hole"),
                )?;
                work.name(&drill, index, |role| match role {
                    FaceRole::Side { .. } => Some(PlasticPart::BossHole),
                    FaceRole::EndCap => Some(PlasticPart::BossHoleFloor),
                    _ => None,
                });
                // A hole that stays in the boss is cut while the boss stands alone, which
                // spares the whole part a cut.
                if hole.depth < boss.height {
                    let post = work.combine(BooleanOp::Subtract, post.body, drill.body, &format!("b{i}.cored"))?;
                    work.apply(BooleanOp::Union, post, &format!("b{i}.join"))?;
                } else {
                    work.apply(BooleanOp::Union, post.body, &format!("b{i}.join"))?;
                    work.apply(BooleanOp::Subtract, drill.body, &format!("b{i}.cut"))?;
                }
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
            let support = site.support.ok_or_else(|| KernelError::InvalidInput("Pick a face for the lip.".into()))?;
            let loops = self.kernel.face_loops(support.body, support.face)?;
            let Some(outline) = Outline::of(&loops, &site.plane) else { return refuse("Coming soon") };
            // A groove takes the lip with room all round, and starts above the face.
            let room = if lip.groove { lip.clearance + lean(site.draft, LIFT) } else { 0.0 };
            let (from, height) =
                if lip.groove { (LIFT, -(lip.height + lip.clearance + LIFT)) } else { (0.0, lip.height) };
            if lip.width + 2.0 * room <= 2.0 * lean(site.draft, height.abs()) {
                return refuse("The draft closes the lip before its end. Make it wider or lower.");
            }
            let inset = lip.inset_for(site.wall);
            let (Some(outer), Some(inner)) = (outline.inset(inset - room), outline.inset(inset + lip.width + room))
            else {
                return refuse("The lip does not fit inside this face. Use a smaller inset or width.");
            };
            let made = work.taper(site, outer.to_loop(false), vec![inner.to_loop(true)], (from, height), "lip")?;
            for (i, face) in made.record.face_roles.iter().enumerate() {
                let (part, index) = match &face.role {
                    FaceRole::Side { loop_index: 0, segment, .. } => (PlasticPart::LipOutside, *segment),
                    FaceRole::Side { segment, .. } => (PlasticPart::LipInside, *segment),
                    FaceRole::EndCap if lip.groove => (PlasticPart::GrooveFloor, 0),
                    FaceRole::EndCap => (PlasticPart::Top, 0),
                    _ => continue,
                };
                let origin = Origin { tag: made.record.tag.clone(), role: face.role.clone() };
                work.faces.push((origin, Generator::Plastic { part, index }, i));
            }
            let op = if lip.groove { BooleanOp::Subtract } else { BooleanOp::Union };
            work.apply(op, made.body, if lip.groove { "cut" } else { "join" })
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

    /// Where a rib's ends go, measured along its line from its first point: into the first
    /// wall each way, or as drawn where there is no wall.
    ///
    /// The rib's tool may end anywhere inside the wall, since the join swallows its end. So
    /// the wall is looked for on the display, and the end goes midway between where the whole
    /// end face is in and where any of it comes out again.
    fn reach_to_walls(&self, site: &Site, body: BodyId, line: &RibLine) -> KernelResult<(f64, f64)> {
        let mesh = self.kernel.rendering(body, &TessellationParams::default())?;
        let corner = |i: u32| {
            let [x, y, z] = mesh.positions[i as usize].map(f64::from);
            Vec3::new(x, y, z)
        };
        let triangles: Vec<[Vec3; 3]> = mesh.indices.as_chunks::<3>().0.iter().map(|t| t.map(corner)).collect();
        let run = site.direction(line.along);
        let across = Point2::new(-line.along.v, line.along.u);
        let middle = line.length / 2.0;
        let mut reach = [middle, middle];
        for (way, out) in [-1.0, 1.0].into_iter().zip(&mut reach) {
            // The end face leans back by the draft, so a point high on it lies nearer the
            // middle than its foot does.
            let (mut inside, mut outside) = (0.0_f64, f64::INFINITY);
            let mut open = false;
            for height in [0.02, 0.5, 0.98].map(|share| share * line.height) {
                let back = lean(site.draft, height);
                for side in [-0.5, 0.0, 0.5].map(|share| share * line.foot) {
                    let p = Point2::new(
                        line.from.u + line.along.u * middle + across.u * side,
                        line.from.v + line.along.v * middle + across.v * side,
                    );
                    let Some((enter, leave)) = first_wall(&triangles, site.at(p, height), run * way) else {
                        open = true;
                        continue;
                    };
                    inside = inside.max(enter + back);
                    outside = outside.min(leave + back);
                }
            }
            if open {
                continue;
            }
            let room = outside - inside;
            if room <= 0.02 {
                return refuse("The rib does not end inside one wall. Move it, or let it end as drawn.");
            }
            *out = ((inside + (room / 2.0).min(site.wall / 2.0)) * 100.0).round() / 100.0;
        }
        Ok((tidy(middle - reach[0]), tidy(middle + reach[1])))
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

/// Where a ray first goes into material and where it comes out again. A ray that starts in
/// material is in at once.
fn first_wall(triangles: &[[Vec3; 3]], origin: Vec3, direction: Vec3) -> Option<(f64, f64)> {
    let mut hits: Vec<(f64, bool)> = triangles
        .iter()
        .filter_map(|[a, b, c]| {
            let normal = (*b - *a).cross(*c - *a);
            let rate = normal.dot(direction);
            if rate.abs() <= 1e-9 * normal.length() {
                return None;
            }
            let t = (*a - origin).dot(normal) / rate;
            let p = origin + direction * t;
            let within = [(a, b), (b, c), (c, a)]
                .iter()
                .all(|(p0, p1)| (**p1 - **p0).cross(p - **p0).dot(normal) >= -1e-9 * normal.dot(normal));
            (t > 1e-6 && within).then_some((t, rate < 0.0))
        })
        .collect();
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    let first = hits.first()?;
    let enter = if first.1 { first.0 } else { 0.0 };
    let leave = hits.iter().find(|(t, entering)| !entering && *t > enter)?.0;
    Some((enter, leave))
}

/// One hook: a drafted beam, and at its end a wedge drafted on the same two sides.
fn add_hook(site: &Site, work: &mut Work<'_>, snap: &SnapFeature, i: usize) -> KernelResult<()> {
    let k = &{ work.doc }.kernel;
    let place = snap.places[i];
    let (foot, out, index) = (point(place.point), heading(place.angle_deg), i as u32);
    let (half, wide) = (snap.thickness / 2.0, (-snap.width / 2.0, snap.width / 2.0));
    let top = snap.length + snap.head(site.draft);
    let beam = work.taper(
        site,
        turned_rectangle(foot, out, (-half, half), wide),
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
    // The same two sides as the beam's, so the wedge's lie in them.
    let sides = turned_rectangle(foot, out, (0.0, half + snap.catch + 1.0 + lean(site.draft, top)), wide);
    let sides = work.taper(site, sides, Vec::new(), (0.0, top), &format!("s{i}.sides"))?;
    let wedge = work.combine(BooleanOp::Intersect, sides.body, wedge.body, &format!("s{i}.catch"))?;
    let hook = work.combine(BooleanOp::Union, beam.body, wedge, &format!("s{i}.hook"))?;
    work.apply(BooleanOp::Union, hook, &format!("s{i}.join"))
}

/// One window: an opening through the wall the hook's catch faces, with drafted sides.
fn cut_window(site: &Site, work: &mut Work<'_>, snap: &SnapFeature, i: usize) -> KernelResult<()> {
    let k = &{ work.doc }.kernel;
    let place = snap.places[i];
    let (foot, out, index) = (point(place.point), heading(place.angle_deg), i as u32);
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
    work.apply(BooleanOp::Subtract, made.body, &format!("s{i}.cut"))
}
