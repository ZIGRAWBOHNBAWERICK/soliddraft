//! Building flanges: the formed solid and the record of its panels and bends.

use std::sync::Arc;

use soliddraft_kernel_api::{
    BodyId, BooleanOp, Extrude, FaceRole, KernelError, KernelResult, Loop, OpResult, OpTag, Origin, Plane, Point2,
    Profile, Segment, Topology, Vec3, drawing::Curve3,
};
use soliddraft_sketch::{EntityId, EntityKind, P2, Sketch};

use super::{
    BaseFlangeFeature, Bend, EdgeFlangeFeature, FlangeInUse, FlangeLength, FlangeSettings, Panel, Relief, SAME, Sheet,
    SheetPart, SheetSettings, automatic_relief, beyond_bend, half_tangent, mm, outside_setback, settled, sin_cos, tidy,
    tidy3,
};
use crate::document::{Document, FeatureStatus};
use crate::evaluate::{Built, feature_error, number};
use crate::feature::{Feature, FeatureId, FeatureKind};
use crate::reference::{EdgeRef, Generator, NamedFace, ReferenceSlot, RepairNeeded};

/// Why a base flange cannot follow another solid in its body.
const NOT_FIRST: &str = "The base flange must be the first solid feature of its body. Move it up, or start a new body.";

/// The length of the straight edge from `a` to `b` that a flange folds from.
fn rim_length(a: Vec3, b: Vec3) -> f64 {
    tidy(a.distance(b))
}

/// What an edge flange needs picked.
const PICK_AN_EDGE: &str = "Pick a straight outside edge of the sheet to fold the flange from.";

/// Why a flange cannot start where another bend ends.
const BESIDE_A_BEND: &str = "This edge ends at another bend. Leave room for a relief between them: give the flange \
                             an offset, or a smaller width.";

const HOLE_CROSSES: &str = "This hole crosses a bend. Keep holes on the flat parts of the sheet.";
const CUT_CROSSES: &str = "This cut crosses a bend. Keep cuts on the flat parts of the sheet.";
const SLOT_CROSSES: &str = "This slot crosses a bend. Keep slots on the flat parts of the sheet.";
const COPY_CROSSES: &str = "One of the copies crosses a bend. Keep the copies on the flat parts of the sheet.";
const CHANGES_BEND: &str = "This feature changes a bend. Keep it on the flat parts of the sheet.";
const IN_A_RELIEF: &str = "This flange runs into another flange's relief. Make it narrower, or start it further \
                           along its edge.";
const INTO_A_BEND: &str = "This flange runs into another bend. Make it narrower, or start it further along its edge.";
const TOO_LITTLE_SHEET: &str = "The sheet behind this edge does not fill all the width and depth the bend takes. Give \
                                the flange an offset, a smaller width or a smaller radius.";
const STAYS_WELDED: &str = "A relief cannot separate this flange from the sheet beside it. Give the flange an \
                            offset, or a smaller width.";
const CUTS_APART: &str = "The relief at the end of this flange cuts the part into pieces. Make the relief less deep \
                          or narrower, or move the flange.";

/// How far past a flange's end to look for sheet it would be welded to, mm.
const PROBE: f64 = 0.01;

/// The least volume that counts as sheet, or as a gap in it, mm³.
const SPECK: f64 = 1e-4;

/// A flange joined to the sheet, with its bend's and its flat piece's faces.
type Joined = (OpResult, [Origin; 2], [Origin; 2]);

/// Why a flange that was built is not added: nothing can be picked on a shape that is not drawn.
const NOT_DRAWN: &str = "The sheet with this flange cannot be displayed, so the flange was not added. Place the ends \
                         of this edge at round numbers, such as 80 mm in place of 80.0061 mm.";

/// A kernel's refusal of a flange, for people.
fn plain(error: KernelError) -> String {
    match error {
        KernelError::QueryFailed { message, .. } if message.starts_with("mesh.") => NOT_DRAWN.into(),
        KernelError::InvalidInput(_) | KernelError::Unsupported(_) => feature_error(error),
        _ => "This flange could not be built with these sizes.".into(),
    }
}

fn p2(p: P2) -> Point2 {
    Point2::new(tidy(p.u), tidy(p.v))
}

fn line(from: P2, to: P2) -> Segment {
    Segment::Line { from: p2(from), to: p2(to) }
}

fn arc(center: P2, from: P2, to: P2, clockwise: bool) -> Segment {
    Segment::Arc { center: p2(center), from: p2(from), to: p2(to), clockwise }
}

/// A drawn profile placed with the short decimals every piece of a sheet has, so that a flange
/// along one of its sides ends exactly where the side does. A curve and the sides that end on it
/// fit each other as drawn, so an outline with curves loses only what binary arithmetic added to
/// its numbers.
fn tidied(mut profile: Profile) -> Profile {
    /// Far more than a sum of coordinates is off by, and far less than a drawn size says.
    const ROUND_OFF: f64 = 1e-12;
    for Loop(pieces) in std::iter::once(&mut profile.outer).chain(&mut profile.holes) {
        let straight = pieces.iter().all(|piece| matches!(piece, Segment::Line { .. }));
        let short = |value: f64| {
            let near = tidy(value);
            if straight || (near - value).abs() <= ROUND_OFF { near } else { value }
        };
        for piece in pieces {
            let points = match piece {
                Segment::Line { from, to } => vec![from, to],
                Segment::Arc { center, from, to, .. } => vec![center, from, to],
                _ => continue,
            };
            for point in points {
                *point = Point2::new(short(point.u), short(point.v));
            }
        }
    }
    profile
}

/// The same pieces walked the other way round.
fn walked_back<T>(pieces: Vec<(Segment, T)>) -> Vec<(Segment, T)> {
    let back = |segment| match segment {
        Segment::Line { from, to } => Segment::Line { from: to, to: from },
        Segment::Arc { center, from, to, clockwise } => {
            Segment::Arc { center, from: to, to: from, clockwise: !clockwise }
        }
        other => other,
    };
    pieces.into_iter().rev().map(|(segment, name)| (back(segment), name)).collect()
}

/// The face an extrusion sweeps from segment `segment` of its outline.
fn side(tag: &OpTag, segment: usize) -> Origin {
    Origin { tag: tag.clone(), role: FaceRole::Side { loop_index: 0, segment: segment as u32, path: None } }
}

fn cap(tag: &OpTag, role: FaceRole) -> Origin {
    Origin { tag: tag.clone(), role }
}

/// Why a feature of this kind may not reach into a bend.
fn crossing(kind: &FeatureKind) -> &'static str {
    match kind {
        FeatureKind::Hole(_) => HOLE_CROSSES,
        FeatureKind::Extrude(e) if e.operation == crate::ExtrudeOp::Cut => CUT_CROSSES,
        FeatureKind::Revolve(r) if r.operation == crate::ExtrudeOp::Cut => CUT_CROSSES,
        FeatureKind::Slot(_) => SLOT_CROSSES,
        FeatureKind::Pattern(_) => COPY_CROSSES,
        _ => CHANGES_BEND,
    }
}

/// The section of a bent strip, drawn in its sketch, and how it is put together.
struct Strip {
    pieces: Vec<(Segment, StripFace)>,
    /// Straight length of each flat piece.
    lengths: Vec<f64>,
    /// Where the first flat piece starts and which way it runs.
    start: P2,
    direction: P2,
    /// Each bend's angle and whether it folds towards the drawn side.
    bends: Vec<(f64, bool)>,
}

/// A face of a bent strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StripFace {
    /// A flat piece's face on the drawn lines, or on the other side of the sheet.
    Flat { piece: usize, drawn: bool, line: EntityId },
    /// A bend's face on the drawn side, or on the other.
    Bend { bend: usize, drawn: bool, inside: bool },
    /// A cut end of the strip.
    End { line: EntityId, last: bool },
}

impl StripFace {
    fn generator(self) -> Generator {
        match self {
            StripFace::Flat { line, drawn: true, .. } => Generator::Side { entity: line, path: None },
            StripFace::Flat { line, drawn: false, .. } => Generator::ThinWall { entity: line, second: false },
            StripFace::Bend { bend, inside, .. } => Generator::Sheet {
                part: if inside { SheetPart::BendInside } else { SheetPart::BendOutside },
                index: bend as u32,
            },
            StripFace::End { line, last } => Generator::ThinEnd { entity: line, last },
        }
    }
}

/// The open chain of lines in `sketch`: each line's id, and the corners in order. The
/// chain runs the way its first drawn line runs.
fn open_chain(sketch: &Sketch) -> Result<(Vec<EntityId>, Vec<P2>), String> {
    let mut lines = Vec::new();
    for entity in sketch.drawn().filter(|e| !e.construction) {
        match entity.kind {
            EntityKind::Point { .. } => {}
            EntityKind::Line { .. } => lines.push(entity.id),
            _ => {
                return Err("Draw an open base flange with straight lines only. Its corners become the bends.".into());
            }
        }
    }
    let first = *lines.iter().min().ok_or("The base flange's sketch has no lines.")?;
    let mut chain = sketch
        .offset_chain_from(first)
        .map_err(|_| String::from("The base flange's lines must follow on from each other, with no branches."))?;
    if chain.len() != lines.len() {
        return Err("The base flange takes one chain of lines. Put the others in a sketch of their own.".into());
    }
    if chain.iter().any(|(id, reverse)| *id == first && *reverse) {
        chain = chain.into_iter().rev().map(|(id, reverse)| (id, !reverse)).collect();
    }
    let mut corners = Vec::with_capacity(chain.len() + 1);
    for (id, reverse) in &chain {
        let Some(EntityKind::Line { a, b }) = sketch.entity(*id).map(|e| e.kind.clone()) else {
            return Err("The base flange's sketch has no lines.".into());
        };
        let (from, to) = if *reverse { (b, a) } else { (a, b) };
        if corners.is_empty() {
            corners.push(P2::new(tidy(from.u), tidy(from.v)));
        }
        corners.push(P2::new(tidy(to.u), tidy(to.v)));
    }
    Ok((chain.into_iter().map(|(id, _)| id).collect(), corners))
}

/// How far a strip turns between two directions, in degrees.
fn turned(from: P2, to: P2) -> f64 {
    let across = from.dot(to);
    if across.abs() < 1e-12 { 90.0 } else { tidy(from.cross(to).abs().atan2(across).to_degrees()) }
}

/// The section of a strip whose sheet lies on the left of the drawn lines, or on the
/// right when `flip` is set.
fn strip(lines: &[EntityId], corners: &[P2], sheet: &SheetSettings, flip: bool) -> Result<Strip, String> {
    let (t, r) = (sheet.thickness, sheet.radius);
    let sense = if flip { -1.0 } else { 1.0 };
    let directions: Vec<P2> = corners.windows(2).map(|w| (w[1] - w[0]).normalized()).collect();
    // Towards the material from each line.
    let inward: Vec<P2> = directions.iter().map(|d| d.perp().scale(sense)).collect();
    let mut bends = Vec::new();
    let mut setbacks = vec![0.0];
    for pair in directions.windows(2) {
        let turn = pair[0].cross(pair[1]);
        let angle = turned(pair[0], pair[1]);
        if angle < 0.1 {
            return Err("Two lines of the base flange run straight on. Draw them as one line.".into());
        }
        if angle > 179.0 {
            return Err("The base flange doubles back on itself. Leave at least 1° between two lines.".into());
        }
        let up = turn * sense < 0.0;
        bends.push((angle, up));
        setbacks.push(if up { r } else { r + t } * half_tangent(angle));
    }
    setbacks.push(0.0);
    let mut lengths = Vec::new();
    let mut ends = Vec::new();
    for (i, d) in directions.iter().enumerate() {
        let drawn = corners[i].dist(corners[i + 1]);
        let taken = setbacks[i] + setbacks[i + 1];
        if drawn - taken <= SAME {
            return Err(format!(
                "A {} mm line of the base flange is too short for its bends, which take {} mm of it.",
                mm(drawn),
                mm(taken)
            ));
        }
        lengths.push(tidy(drawn - taken));
        ends.push((corners[i] + d.scale(setbacks[i]), corners[i + 1] - d.scale(setbacks[i + 1])));
    }
    let other = |p: P2, i: usize| p + inward[i].scale(t);
    let count = lines.len();
    let mut pieces = Vec::new();
    let mut back = Vec::new();
    for i in 0..count {
        let (from, to) = ends[i];
        pieces.push((line(from, to), StripFace::Flat { piece: i, drawn: true, line: lines[i] }));
        back.push((line(other(from, i), other(to, i)), StripFace::Flat { piece: i, drawn: false, line: lines[i] }));
        if let Some((_, up)) = bends.get(i) {
            // The bend's centre is on the open side of a bend towards the drawn face, and
            // past the sheet on one away from it.
            let center = to + inward[i].scale(if *up { -r } else { r + t });
            let clockwise = directions[i].cross(directions[i + 1]) < 0.0;
            let next = ends[i + 1].0;
            pieces.push((arc(center, to, next, clockwise), StripFace::Bend { bend: i, drawn: true, inside: *up }));
            back.push((
                arc(center, other(to, i), other(next, i + 1), clockwise),
                StripFace::Bend { bend: i, drawn: false, inside: !up },
            ));
        }
    }
    let (start, end) = (ends[0].0, ends[count - 1].1);
    pieces.push((line(end, other(end, count - 1)), StripFace::End { line: lines[count - 1], last: true }));
    pieces.extend(walked_back(back));
    pieces.push((line(other(start, 0), start), StripFace::End { line: lines[0], last: false }));
    if flip {
        pieces = walked_back(pieces);
    }
    Ok(Strip { pieces, lengths, start, direction: directions[0], bends })
}

/// An edge flange's section where its bend starts: x away from the sheet and y along the
/// sheet's upper normal, with the upper face at zero.
fn flange_section(
    angle_deg: f64,
    radius: f64,
    thickness: f64,
    flat: f64,
    up: bool,
) -> Vec<(Segment, Option<SheetPart>)> {
    let (sin, cos) = sin_cos(angle_deg);
    // As it folds up; one that folds down is its mirror image about the sheet's middle.
    let place = |p: P2| if up { p } else { P2::new(p.u, -thickness - p.v) };
    let on = |r: f64, along: f64| place(P2::new(r * sin + along * cos, radius - r * cos + along * sin));
    let center = place(P2::new(0.0, radius));
    let outer = radius + thickness;
    let (inside, outside) = (place(P2::ZERO), place(P2::new(0.0, -thickness)));
    let pieces = vec![
        (arc(center, outside, on(outer, 0.0), !up), Some(SheetPart::BendOutside)),
        (line(on(outer, 0.0), on(outer, flat)), Some(SheetPart::OutsideFace)),
        (line(on(outer, flat), on(radius, flat)), Some(SheetPart::Tip)),
        (line(on(radius, flat), on(radius, 0.0)), Some(SheetPart::InsideFace)),
        (arc(center, on(radius, 0.0), inside, up), Some(SheetPart::BendInside)),
        (line(inside, outside), None),
    ];
    if up { pieces } else { walked_back(pieces) }
}

/// One relief notch: where it stops along the edge, how far it reaches in from the edge
/// and how far out past it.
#[derive(Clone, Copy)]
struct Notch {
    end: f64,
    depth: f64,
    out: f64,
}

/// The outlines to take off the sheet for a flange from `from` to `to` along an edge: the
/// strip its bend replaces and the relief notches. Coordinates run along the edge and
/// away from the sheet, with the edge at zero.
fn notches(from: f64, to: f64, setback: f64, left: Option<Notch>, right: Option<Notch>) -> Vec<Vec<P2>> {
    let at = P2::new;
    let mut outline = Vec::new();
    if let Some(n) = left {
        outline.extend([at(n.end, n.out), at(n.end, -n.depth), at(from, -n.depth)]);
    } else {
        outline.push(at(from, 0.0));
    }
    if setback <= SAME {
        // The bend starts on the edge, so each notch stands alone.
        let mut all = Vec::new();
        if let Some(n) = left {
            outline.push(at(from, n.out));
            all.push(outline);
        }
        if let Some(n) = right {
            all.push(vec![at(to, n.out), at(to, -n.depth), at(n.end, -n.depth), at(n.end, n.out)]);
        }
        return all;
    }
    outline.extend([at(from, -setback), at(to, -setback)]);
    if let Some(n) = right {
        outline.extend([at(to, -n.depth), at(n.end, -n.depth), at(n.end, n.out)]);
        if n.out > SAME {
            outline.extend([at(to, n.out), at(to, 0.0)]);
        }
    } else {
        outline.push(at(to, 0.0));
    }
    if left.is_some_and(|n| n.out > SAME) {
        outline.extend([at(from, 0.0), at(from, left.map_or(0.0, |n| n.out))]);
    }
    vec![outline]
}

/// How far past the edge it starts from a flange lies within the sheet's own thickness,
/// where it can touch sheet beyond its ends. A relief reaching out there goes a little
/// further, to the next tenth of a millimetre but one, so the two never just touch.
fn reach(angle_deg: f64, radius: f64, thickness: f64, flat: f64, setback: f64) -> f64 {
    let outer = radius + thickness;
    // Where the outside of the bend leaves the thickness of the sheet it started on.
    let leaves = (radius / outer).acos();
    let angle = angle_deg.to_radians();
    let along = if angle >= leaves {
        outer * leaves.sin()
    } else {
        let (sin, cos) = angle.sin_cos();
        outer * sin + ((outer * cos - radius) / sin).min(flat) * cos
    };
    let past = along - setback;
    if past <= SAME { 0.0 } else { tidy(((past * 10.0).ceil() + 1.0) / 10.0) }
}

/// How many separate solids a body's faces make.
fn pieces(topology: &Topology) -> usize {
    let mut joined: Vec<usize> = (0..topology.faces.len()).collect();
    fn root(joined: &mut [usize], mut i: usize) -> usize {
        while joined[i] != i {
            joined[i] = joined[joined[i]];
            i = joined[i];
        }
        i
    }
    let index: std::collections::HashMap<_, _> = topology.faces.iter().enumerate().map(|(i, f)| (f.id, i)).collect();
    for edge in &topology.edges {
        let mut faces = edge.faces.iter().filter_map(|id| index.get(id).copied());
        let Some(first) = faces.next() else { continue };
        for other in faces {
            let (a, b) = (root(&mut joined, first), root(&mut joined, other));
            joined[a] = b;
        }
    }
    (0..joined.len()).filter(|i| root(&mut joined, *i) == *i).count()
}

impl Document {
    /// The sheet `f` works on: what the last flange above it in its body left.
    pub(crate) fn sheet_before(&self, f: &Feature) -> Option<Arc<Sheet>> {
        let end = self.index_of(f.id).unwrap_or(self.built.len()).min(self.built.len());
        self.sheet_in(f.body, end)
    }

    /// The sheet of a body as the feature before `end` left it.
    pub(super) fn sheet_in(&self, body: u32, end: usize) -> Option<Arc<Sheet>> {
        self.built[..end].iter().rev().filter(|b| b.body_key == body).find_map(|b| b.sheet.clone())
    }

    /// The profile of `f`, placed as the sheet is where `f` works on one: an edge that a cut
    /// leaves can take a flange later.
    pub(crate) fn on_sheet(&self, f: &Feature, profile: Profile) -> Profile {
        if self.sheet_before(f).is_some() { tidied(profile) } else { profile }
    }

    /// The outline swept a set way, with its profile let go.
    fn swept(
        &self,
        id: FeatureId,
        step: &str,
        profile: &Profile,
        distance: f64,
        direction: Vec3,
    ) -> KernelResult<OpResult> {
        let tag = |part: &str| OpTag::new(format!("{id}.{step}.{part}"));
        let sheet = self.kernel.create_body_from_profile(&tag("profile"), profile)?;
        let swept = self.kernel.extrude(&tag("sweep"), sheet.body, &Extrude { distance, direction: Some(direction) });
        let _ = self.kernel.release(sheet.body);
        swept
    }

    /// The volume two bodies share.
    fn shared(&self, tag: &OpTag, target: BodyId, tool: BodyId) -> KernelResult<f64> {
        let both = match self.kernel.boolean(tag, BooleanOp::Intersect, target, tool) {
            // The kernel's way of saying they share nothing.
            Err(KernelError::Unsupported(message)) if message == soliddraft_kernel_api::NOTHING_LEFT => {
                return Ok(0.0);
            }
            both => both?,
        };
        // The volume is compared with another to find what is missing, and not shown.
        let volume = self.kernel.mass_properties(both.body).map(|m| m.volume.without_mark());
        let _ = self.kernel.release(both.body);
        volume
    }

    /// Why the strip `tool` marks out, `volume` when all of it is sheet, may not be cut
    /// for a bend: something is already missing from it.
    fn strip_gap(
        &self,
        f: &Feature,
        body: BodyId,
        tool: BodyId,
        volume: f64,
        sheet: &Sheet,
    ) -> KernelResult<Option<&'static str>> {
        if volume - self.shared(&OpTag::new(format!("{}.strip.shared", f.id)), body, tool)? <= SPECK {
            return Ok(None);
        }
        // What is missing is bounded by the faces that whatever took it left behind.
        let gap =
            self.kernel.boolean(&OpTag::new(format!("{}.strip.gap", f.id)), BooleanOp::Subtract, tool, body)?.body;
        let topology = self.kernel.shared_topology(gap);
        let _ = self.kernel.release(gap);
        let topology = topology?;
        let origins = || topology.faces.iter().flat_map(|face| &face.origins);
        let made_by = |g: &Feature| {
            let prefix = format!("{}.", g.id);
            origins().filter(move |origin| origin.tag.0.starts_with(&prefix))
        };
        // The strip reaches past its panel into a bend.
        if origins().any(|origin| sheet.bends.iter().any(|bend| bend.skins.contains(origin))) {
            return Ok(Some(INTO_A_BEND));
        }
        let end = self.index_of(f.id).unwrap_or(self.features.len());
        for g in self.features[..end].iter().rev().filter(|g| g.body == f.body) {
            if made_by(g).next().is_none() {
                continue;
            }
            return Ok(Some(match &g.kind {
                FeatureKind::BaseFlange(_) => {
                    // An outline drawn inside the base flange's outline is a hole in it.
                    let inner = |o: &Origin| matches!(o.role, FaceRole::Side { loop_index, .. } if loop_index > 0);
                    if made_by(g).any(inner) { HOLE_CROSSES } else { continue }
                }
                FeatureKind::EdgeFlange(_) => IN_A_RELIEF,
                kind => crossing(kind),
            }));
        }
        Ok(Some(TOO_LITTLE_SHEET))
    }

    pub(crate) fn build_base_flange(&self, f: &Feature, b: &BaseFlangeFeature, current: Option<BodyId>) -> Built {
        if current.is_some() {
            return Built::failed(current, NOT_FIRST);
        }
        if let Some(problem) = b.problem() {
            return Built::failed(current, problem);
        }
        let input = match self.sketch_input(b.sketch, current, true) {
            Ok(input) => input,
            Err(refused) => return *refused,
        };
        let sk = input.sketch.as_ref().expect("a profile input is a built sketch");
        let made = match &sk.regions {
            Ok(regions) if regions.len() > 1 => {
                Err("The base flange takes one closed outline. Put the others in sketches of their own.".into())
            }
            Ok(regions) if !regions.is_empty() => {
                if b.width.is_some() {
                    Err("A closed outline sets the base flange's size. Leave the width out.".into())
                } else {
                    self.flat_base(f, b, &regions[0], sk.plane)
                }
            }
            _ => match (self.placed_sketch(b.sketch), b.width) {
                (None, _) => Err("The base flange's sketch is missing.".into()),
                (_, None) => Err("An open base flange needs a width.".into()),
                (Some(sketch), Some(width)) => self.bent_base(f, b, sketch, sk.plane, width),
            },
        };
        match made {
            Ok((result, names, sheet)) => {
                let mut built = self.finish(Ok(result), current, |_| names);
                built.sheet = Some(Arc::new(sheet));
                built
            }
            Err(message) => Built::failed(current, message),
        }
    }

    /// A closed outline as a flat plate.
    fn flat_base(
        &self,
        f: &Feature,
        b: &BaseFlangeFeature,
        region: &soliddraft_sketch::Region,
        plane: Plane,
    ) -> Result<(OpResult, Vec<NamedFace>, Sheet), String> {
        let t = b.sheet.thickness;
        let direction = if b.flip { -plane.normal } else { plane.normal };
        let result = self.swept(f.id, "base", &tidied(region.to_profile(plane)), t, direction).map_err(plain)?;
        let tag = &result.record.tag;
        let names = result
            .record
            .face_roles
            .iter()
            .filter_map(|face| {
                let generator = match &face.role {
                    FaceRole::StartCap => Generator::StartCap,
                    FaceRole::EndCap => Generator::EndCap,
                    FaceRole::Side { loop_index, segment, .. } => {
                        let entity = region.entity(*loop_index as usize, *segment as usize)?;
                        Generator::Side { entity, path: None }
                    }
                    _ => return None,
                };
                Some((cap(tag, face.role.clone()), generator, 0))
            })
            .collect();
        // The upper face is the one the sketch's normal points out of.
        let (skins, rise) = if b.flip {
            ([FaceRole::StartCap, FaceRole::EndCap], 0.0)
        } else {
            ([FaceRole::EndCap, FaceRole::StartCap], t)
        };
        let panel = Panel {
            origin: plane.origin + plane.normal * rise,
            x: plane.x_dir,
            y: plane.y_dir(),
            normal: plane.normal,
            skins: skins.map(|role| cap(tag, role)),
        };
        Ok((result, number(names), Sheet { thickness: t, panels: vec![panel], bends: Vec::new() }))
    }

    /// An open chain of lines as a strip with a bend at each corner.
    fn bent_base(
        &self,
        f: &Feature,
        b: &BaseFlangeFeature,
        sketch: &Sketch,
        plane: Plane,
        width: f64,
    ) -> Result<(OpResult, Vec<NamedFace>, Sheet), String> {
        let (lines, corners) = open_chain(sketch)?;
        let strip = strip(&lines, &corners, &b.sheet, b.flip)?;
        let (segments, faces): (Vec<_>, Vec<_>) = strip.pieces.into_iter().unzip();
        let profile = Profile { plane, outer: Loop(segments), holes: Vec::new() };
        let result = self.swept(f.id, "base", &profile, width, plane.normal).map_err(plain)?;
        let tag = &result.record.tag;
        let mut names = vec![
            (cap(tag, FaceRole::StartCap), Generator::StartCap, 0),
            (cap(tag, FaceRole::EndCap), Generator::EndCap, 0),
        ];
        names.extend(faces.iter().enumerate().map(|(i, face)| (side(tag, i), face.generator(), 0)));
        let find = |wanted: &dyn Fn(&StripFace) -> bool| {
            side(tag, faces.iter().position(wanted).expect("every piece of the strip has both faces"))
        };
        let flat = |i: usize| {
            [true, false].map(|side| {
                find(&|f| matches!(f, StripFace::Flat { piece, drawn, .. } if *piece == i && *drawn == side))
            })
        };
        let x = plane.x_dir * strip.direction.u + plane.y_dir() * strip.direction.v;
        // Out of the material on the drawn side.
        let across = strip.direction.perp().scale(if b.flip { 1.0 } else { -1.0 });
        let normal = plane.x_dir * across.u + plane.y_dir() * across.v;
        let y = normal.cross(x);
        let left = if y.dot(plane.normal) > 0.0 { width } else { 0.0 };
        let mut sheet = Sheet {
            thickness: b.sheet.thickness,
            panels: vec![Panel { origin: plane.to_world(p2(strip.start)), x, y, normal, skins: flat(0) }],
            bends: Vec::new(),
        };
        for (i, (angle_deg, up)) in strip.bends.iter().enumerate() {
            // The first piece's frame runs along the strip; every other runs along its bend.
            let (at, along, out) = if i == 0 {
                (P2::new(strip.lengths[0], left), P2::new(0.0, -1.0), P2::new(1.0, 0.0))
            } else {
                (P2::new(0.0, strip.lengths[i]), P2::new(1.0, 0.0), P2::new(0.0, 1.0))
            };
            let bend = Bend {
                panels: [i, i + 1],
                at,
                along,
                out,
                width,
                angle_deg: *angle_deg,
                radius: b.sheet.radius,
                up: *up,
                skins: [true, false].map(|side| {
                    find(&|f| matches!(f, StripFace::Bend { bend, drawn, .. } if *bend == i && *drawn == side))
                }),
                feature: f.id,
            };
            sheet.panels.push(beyond_bend(&sheet.panels[i], &bend, sheet.thickness, flat(i + 1)));
            sheet.bends.push(bend);
        }
        Ok((result, number(names), sheet))
    }

    /// Why body `key` takes no base flange now, or `None` while it has no solid.
    pub fn base_flange_refusal(&self, key: u32) -> Option<&'static str> {
        self.live_bodies().iter().any(|(body, _)| *body == key).then_some(NOT_FIRST)
    }

    /// The values an edge flange with `settings` on `edge` is built with: the flange
    /// `editing`, or a new one in body `body` after every feature. `None` while that body
    /// has no base flange.
    pub fn flange_in_use(
        &self,
        settings: &FlangeSettings,
        edge: Option<&EdgeRef>,
        editing: Option<FeatureId>,
        body: u32,
    ) -> Option<FlangeInUse> {
        let body = editing.and_then(|id| self.feature(id)).map_or(body, |f| f.body);
        let end = editing.and_then(|id| self.index_of(id)).unwrap_or(self.built.len()).min(self.built.len());
        let sheet = self.features.iter().find_map(|f| match &f.kind {
            FeatureKind::BaseFlange(b) if f.body == body && !f.suppressed => Some(&b.sheet),
            _ => None,
        })?;
        let length = edge.zip(self.body_at(body, end)).and_then(|(edge, before)| {
            let edge = self.resolve_edge(edge, before).ok()?;
            match self.kernel.edge_curve(before, edge).ok()? {
                Curve3::Line { a, b } => Some(rim_length(a, b)),
                _ => None,
            }
        });
        Some(settings.in_use(sheet.thickness, sheet.radius, length))
    }

    /// Whether a base flange from sketch `sketch` is a strip bent along an open chain of
    /// lines, which needs a width, and not a flat plate from a closed outline.
    /// `None` while the sketch is not built.
    pub fn makes_strip(&self, sketch: FeatureId) -> Option<bool> {
        self.built_sketch(sketch).map(|sk| !matches!(&sk.regions, Ok(regions) if !regions.is_empty()))
    }

    /// The angle and inside radius of every bend the part's flanges make, with `base` as
    /// the base flange, each shape once. Flanges below the rollback bar count too.
    pub fn bend_shapes(&self, base: &BaseFlangeFeature) -> Vec<(f64, f64)> {
        let radius = base.sheet.radius;
        let mut bends = Vec::new();
        if self.makes_strip(base.sketch) == Some(true)
            && let Some(sketch) = self.placed_sketch(base.sketch)
            && let Ok((_, corners)) = open_chain(sketch)
        {
            let along: Vec<P2> = corners.windows(2).map(|w| (w[1] - w[0]).normalized()).collect();
            bends.extend(along.windows(2).map(|pair| (turned(pair[0], pair[1]), radius)));
        }
        bends.extend(self.features().iter().filter(|f| !f.suppressed).filter_map(|f| match &f.kind {
            FeatureKind::EdgeFlange(e) => Some((e.angle_deg, e.radius.unwrap_or(radius))),
            _ => None,
        }));
        let mut shapes: Vec<(f64, f64)> = Vec::new();
        for (angle, radius) in bends {
            if !shapes.iter().any(|(a, r)| (a - angle).abs() <= SAME && (r - radius).abs() <= SAME) {
                shapes.push((angle, radius));
            }
        }
        shapes
    }

    pub(crate) fn build_edge_flange(&self, f: &Feature, e: &EdgeFlangeFeature, current: Option<BodyId>) -> Built {
        let settings = self.features.iter().find_map(|g| match &g.kind {
            FeatureKind::BaseFlange(b) if g.body == f.body && !g.suppressed => Some(&b.sheet),
            _ => None,
        });
        let (Some(body), Some(sheet), Some(settings)) = (current, self.sheet_before(f), settings) else {
            return Built::failed(current, "An edge flange needs a base flange above it in the same body.");
        };
        if let Some(problem) = e.problem() {
            return Built::failed(current, problem);
        }
        let edge = match self.resolve_edge(&e.edge, body) {
            Ok(edge) => edge,
            Err(repair) => {
                let repair = RepairNeeded { slot: ReferenceSlot::Edge { index: 0 }, ..repair };
                return Built::pass(FeatureStatus::RepairNeeded(vec![repair]), current);
            }
        };
        match self.fold_flange(f, e, body, edge, &sheet, settings.radius) {
            Ok((result, names, sheet)) => {
                let mut built = self.finish(Ok(result), current, |_| names);
                built.sheet = Some(Arc::new(sheet));
                built
            }
            Err(message) => Built::failed(current, message),
        }
    }

    fn fold_flange(
        &self,
        f: &Feature,
        e: &EdgeFlangeFeature,
        body: BodyId,
        edge: soliddraft_kernel_api::EdgeId,
        sheet: &Sheet,
        sheet_radius: f64,
    ) -> Result<(OpResult, Vec<NamedFace>, Sheet), String> {
        let topology = self.view_of(body).map_err(plain)?;
        let faces = &topology.edge(edge).ok_or(PICK_AN_EDGE)?.faces;
        // One of the edge's faces is a panel's upper or lower face, the other its rim.
        let skin = faces.iter().find_map(|id| {
            let face = topology.face(*id)?;
            let on = |panel: &Panel| panel.skins.iter().position(|skin| face.origins.contains(skin));
            sheet.panels.iter().enumerate().find_map(|(i, panel)| on(panel).map(|side| (*id, i, side)))
        });
        let (skin, parent, side_of) = skin.ok_or(PICK_AN_EDGE)?;
        // The panel where its faces really lie, so the new pieces meet them exactly.
        let carriers = self.kernel.face_carriers(body).map_err(plain)?;
        let height = |side: usize| {
            let face = carriers.iter().find(|face| face.origins.contains(&sheet.panels[parent].skins[side]))?;
            Some(tidy((face.on_plane? - sheet.panels[parent].origin).dot(sheet.panels[parent].normal)))
        };
        let (upper, lower) = height(0).zip(height(1)).ok_or(PICK_AN_EDGE)?;
        let t = tidy(upper - lower);
        let mut panel = sheet.panels[parent].clone();
        panel.origin = tidy3(panel.origin + panel.normal * upper);
        let rim = faces.iter().find(|id| **id != skin).and_then(|id| topology.face(*id)).and_then(|face| face.normal);
        let rim = rim.filter(|normal| normal.dot(panel.normal).abs() < SAME).ok_or(PICK_AN_EDGE)?;
        let Curve3::Line { a, b } = self.kernel.edge_curve(body, edge).map_err(plain)? else {
            return Err(PICK_AN_EDGE.into());
        };
        let snapped = |v: f64| if v.abs() < 1e-12 { 0.0 } else { v };
        let out = P2::new(snapped(rim.dot(panel.x)), snapped(rim.dot(panel.y))).normalized();
        let along = P2::new(snapped(out.v), snapped(-out.u));
        // Pieces only meet exactly along the model's own directions so far.
        let square = |d: Vec3| {
            let d = settled(d);
            [d.x, d.y, d.z].iter().all(|v| *v == 0.0 || v.abs() == 1.0)
        };
        if ![panel.along(out), panel.along(along), panel.normal].into_iter().all(square) {
            return Err(soliddraft_kernel_api::cannot(
                "A flange needs an edge and a sheet that run along X, Y or Z",
                "pick such an edge or redraw the sheet square to the axes",
            ));
        }
        let place = |p: Vec3| {
            let p = panel.local(p);
            P2::new(tidy(p.u), tidy(p.v))
        };
        let (mut left, mut right) = (place(a), place(b));
        if (right - left).dot(along) < 0.0 {
            std::mem::swap(&mut left, &mut right);
        }
        let edge_length = rim_length(a, b);
        let FlangeInUse { radius, setback, relief, .. } = e.settings().in_use(t, sheet_radius, Some(edge_length));

        let from = e.offset;
        let to = tidy(e.width.map_or(edge_length, |width| from + width));
        if from >= edge_length - SAME || to > edge_length + SAME {
            return Err(format!("The flange reaches past the end of its edge, which is {} mm long.", mm(edge_length)));
        }
        // A flange that ends within rounding of the edge's end ends there.
        let to = if edge_length - to <= SAME { edge_length } else { to };
        let outside = outside_setback(e.angle_deg, radius, t);
        let flat = match e.length_from {
            FlangeLength::Outside => e.length - outside,
            FlangeLength::Flat => e.length,
        };
        if flat <= SAME {
            return Err(format!(
                "The flange is too short: its bend takes {} mm of the length. Make it longer.",
                mm(outside)
            ));
        }
        if e.relief.is_some_and(|relief| relief.depth <= setback + SAME) {
            return Err(format!("The relief must be deeper than {} mm, where the bend starts.", mm(setback)));
        }

        // A bend that ends where this one starts would be welded to it.
        let beside = |end: P2| {
            sheet.bends.iter().any(|bend| {
                let (from, to) = if bend.panels[0] == parent {
                    (bend.at, bend.at + bend.along.scale(bend.width))
                } else if bend.panels[1] == parent {
                    (P2::ZERO, P2::new(bend.width, 0.0))
                } else {
                    return false;
                };
                from.dist(end) + end.dist(to) - from.dist(to) <= SAME
            })
        };
        let meets = (from <= SAME && beside(left)) || (edge_length - to <= SAME && beside(right));
        if meets && setback > SAME {
            return Err(BESIDE_A_BEND.into());
        }

        let up = (side_of == 0) != e.flip;
        let rim_plane = Plane { origin: panel.point(left), normal: panel.normal, x_dir: panel.along(along) };
        let (sides, parts): (Vec<_>, Vec<_>) = flange_section(e.angle_deg, radius, t, flat, up).into_iter().unzip();
        // The flange's section swept `width` along the edge, starting `x` along it.
        let section = |step: &str, x: f64, width: f64| {
            let start = left + along.scale(x) - out.scale(setback);
            let plane = Plane {
                origin: panel.point(P2::new(tidy(start.u), tidy(start.v))),
                normal: panel.along(along),
                x_dir: panel.along(out),
            };
            let profile = Profile { plane, outer: Loop(sides.clone()), holes: Vec::new() };
            self.swept(f.id, step, &profile, tidy(width), plane.normal)
        };
        // Whether `target` has sheet right beside the flange's end at `x`.
        let beside_sheet = |target: BodyId, step: &str, x: f64| -> KernelResult<bool> {
            let probe = section(step, x, PROBE)?.body;
            let shared = self.shared(&OpTag::new(format!("{}.{step}.shared", f.id)), target, probe);
            let _ = self.kernel.release(probe);
            Ok(shared? > SPECK * PROBE)
        };

        if setback > SAME {
            let corners = [P2::new(from, 0.0), P2::new(from, -setback), P2::new(to, -setback), P2::new(to, 0.0)];
            let sides = (0..4).map(|j| line(corners[j], corners[(j + 1) % 4])).collect();
            let profile = Profile { plane: rim_plane, outer: Loop(sides), holes: Vec::new() };
            let strip = self.swept(f.id, "strip", &profile, t, -panel.normal).map_err(plain)?.body;
            let gap = self.strip_gap(f, body, strip, (to - from) * setback * t, sheet);
            let _ = self.kernel.release(strip);
            if let Some(refusal) = gap.map_err(plain)? {
                return Err(refusal.into());
            }
        }

        // Sheet that carries on past an end of the edge would be welded to the flange, so
        // that end needs a relief too.
        let probes = [(from <= SAME, from - PROBE, "left"), (edge_length - to <= SAME, to, "right")];
        let mut welded = [false; 2];
        for (welded, (at_end, x, step)) in welded.iter_mut().zip(probes) {
            *welded = at_end && beside_sheet(body, step, x).map_err(plain)?;
        }
        let past = reach(e.angle_deg, radius, t, flat, setback);
        let spare = relief.unwrap_or_else(|| automatic_relief(setback, t));
        let left_notch = if welded[0] {
            Some(Notch { end: tidy(from - spare.width), depth: spare.depth, out: past })
        } else {
            let end = |r: Relief| tidy((from - r.width).max(0.0));
            relief.filter(|_| from > SAME).map(|r| Notch { end: end(r), depth: r.depth, out: 0.0 })
        };
        let right_notch = if welded[1] {
            Some(Notch { end: tidy(to + spare.width), depth: spare.depth, out: past })
        } else {
            let end = |r: Relief| tidy((to + r.width).min(edge_length));
            relief.filter(|_| edge_length - to > SAME).map(|r| Notch { end: end(r), depth: r.depth, out: 0.0 })
        };

        let mut names = Vec::new();
        let mut made: Vec<BodyId> = Vec::new();
        let run = (|| -> KernelResult<Result<Joined, &'static str>> {
            let k = &self.kernel;
            let mut target = body;
            for (i, outline) in notches(from, to, setback, left_notch, right_notch).into_iter().enumerate() {
                let sides = (0..outline.len()).map(|j| line(outline[j], outline[(j + 1) % outline.len()])).collect();
                let profile = Profile { plane: rim_plane, outer: Loop(sides), holes: Vec::new() };
                let tool = self.swept(f.id, &format!("notch{i}"), &profile, t, -panel.normal)?;
                made.push(tool.body);
                names.extend((0..outline.len()).map(|j| {
                    let relief = Generator::Sheet { part: SheetPart::Relief, index: 0 };
                    (side(&tool.record.tag, j), relief, i * 16 + j)
                }));
                let cut =
                    k.boolean(&OpTag::new(format!("{}.notch{i}.cut", f.id)), BooleanOp::Subtract, target, tool.body)?;
                made.push(cut.body);
                target = cut.body;
            }
            for (welded, (_, x, step)) in welded.into_iter().zip(probes) {
                if welded && beside_sheet(target, &format!("{step}.relieved"), x)? {
                    return Ok(Err(STAYS_WELDED));
                }
            }
            let tool = section("flange", from, to - from)?;
            made.push(tool.body);
            let tag = &tool.record.tag;
            let named = |part| Generator::Sheet { part, index: 0 };
            names.push((cap(tag, FaceRole::StartCap), named(SheetPart::LeftSide), 0));
            names.push((cap(tag, FaceRole::EndCap), named(SheetPart::RightSide), 0));
            names.extend(parts.iter().enumerate().filter_map(|(i, part)| Some((side(tag, i), named((*part)?), 0))));
            let find =
                |part| side(tag, parts.iter().position(|p| *p == Some(part)).expect("a flange section has every part"));
            // The inside of a flange that folds up is on the upper side.
            let pair = |inside, outside| {
                let (inside, outside) = (find(inside), find(outside));
                if up { [inside, outside] } else { [outside, inside] }
            };
            let bend = pair(SheetPart::BendInside, SheetPart::BendOutside);
            let flat = pair(SheetPart::InsideFace, SheetPart::OutsideFace);
            let joined = k.boolean(&OpTag::new(format!("{}.join", f.id)), BooleanOp::Union, target, tool.body)?;
            made.push(joined.body);
            let whole = self.view_of(joined.body)?;
            if pieces(&whole) > pieces(&topology) {
                return Ok(Err(CUTS_APART));
            }
            made.pop();
            Ok(Ok((joined, bend, flat)))
        })();
        for body in made {
            let _ = self.kernel.release(body);
        }
        let (result, bend_skins, flat_skins) = run.map_err(plain)??;
        let start = left + along.scale(from) - out.scale(setback);
        let bend = Bend {
            panels: [parent, sheet.panels.len()],
            at: P2::new(tidy(start.u), tidy(start.v)),
            along,
            out,
            width: tidy(to - from),
            angle_deg: e.angle_deg,
            radius,
            up,
            skins: bend_skins,
            feature: f.id,
        };
        let mut sheet = sheet.clone();
        sheet.panels.push(beyond_bend(&panel, &bend, t, flat_skins));
        sheet.bends.push(bend);
        Ok((result, number(names), sheet))
    }

    /// Why `f` may not leave `built` as the sheet: it cut into a bend. A flat pattern
    /// needs every bend whole.
    pub(crate) fn crossed_bend(&self, f: &Feature, built: &Built) -> Option<&'static str> {
        let body = built.owned.filter(|_| built.status.is_ok())?;
        let sheet = built.sheet.clone().or_else(|| self.sheet_before(f))?;
        if self.bends_whole(body, &sheet)? {
            return None;
        }
        Some(match &f.kind {
            FeatureKind::EdgeFlange(_) => INTO_A_BEND,
            kind => crossing(kind),
        })
    }

    /// Whether every bend still has its full inside and outside face, or `None` when the
    /// body cannot say.
    fn bends_whole(&self, body: BodyId, sheet: &Sheet) -> Option<bool> {
        if sheet.bends.is_empty() {
            return Some(true);
        }
        let carriers = self.kernel.face_carriers(body).ok()?;
        for bend in &sheet.bends {
            for (upper, skin) in [true, false].into_iter().zip(&bend.skins) {
                let mut faces = carriers.iter().filter(|face| face.origins.contains(skin));
                let (Some(face), None) = (faces.next(), faces.next()) else { return Some(false) };
                let loops = self.kernel.face_loops(body, face.id).ok()?;
                let [edges] = loops.as_slice() else { return Some(false) };
                // Two straight edges along the bend and an arc round each end.
                let radius = if bend.up == upper { bend.radius } else { bend.radius + sheet.thickness };
                let (mut straight, mut round) = (0.0, 0.0);
                for edge in edges {
                    match edge {
                        Curve3::Line { a, b } => straight += a.distance(*b),
                        other => round += other.length(),
                    }
                }
                let whole = (straight - 2.0 * bend.width).abs() < 1e-4
                    && (round - 2.0 * radius * bend.angle_deg.to_radians()).abs() < 1e-3;
                if !whole {
                    return Some(false);
                }
            }
        }
        Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flange_that_cannot_be_displayed_does_not_blame_its_sizes() {
        let failed = |message: &str| {
            plain(KernelError::QueryFailed { query: "topology".into(), code: 0, message: message.into() })
        };
        assert_eq!(failed("mesh.precision-or-budget: edge refinement exhausted its limit"), NOT_DRAWN);
        assert_ne!(failed("measure.budget-exhausted: the volume is not known"), NOT_DRAWN);
    }

    #[test]
    fn a_drawn_outline_gets_the_decimals_of_a_sheet() {
        let line =
            |a: [f64; 2], b: [f64; 2]| Segment::Line { from: Point2::new(a[0], a[1]), to: Point2::new(b[0], b[1]) };
        let first = |pieces: Vec<Segment>| {
            let plane = Plane { origin: Vec3::ZERO, normal: Vec3::Z, x_dir: Vec3::X };
            let Loop(placed) = tidied(Profile { plane, outer: Loop(pieces), holes: vec![] }).outer;
            let Segment::Line { from, to } = placed[0] else { panic!("the first piece is straight") };
            [from.u, to.u]
        };
        let (sum, long) = (25.124_378_099_999_998, 60.123_456_789_123);
        let (a, b, c) = ([sum, 0.0], [long, 0.0], [sum, 9.0]);
        assert_eq!(first(vec![line(a, b), line(b, c), line(c, a)]), [25.124_378_1, 60.123_456_789]);
        // A side that ends on a curve stays square to it.
        let [from, to, center] = [b, a, [long, 9.0]].map(|p| Point2::new(p[0], p[1]));
        let arc = Segment::Arc { center, from, to, clockwise: false };
        assert_eq!(first(vec![line(a, b), arc]), [25.124_378_1, long]);
    }
}
