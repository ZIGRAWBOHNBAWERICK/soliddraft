//! The current proved part as a `soliddraft-drawing` [`Part`], named through its
//! persistent references, with the interface's entity names, hole callouts and
//! feature dimensions.

use crate::document::{ChamferParams, Document, EndKind, FeatureKind, FilletParams};
use soliddraft_drawing::library::{self, Symbols};
use soliddraft_drawing::measure::format_value;
use soliddraft_drawing::project::{CircleInfo, Projected};
use soliddraft_drawing::{ContentHash, DocumentId};
use soliddraft_drawing::{
    DrawingGeometry, Entity, EntityKind, EntityRef, KernelBody, ModelDimension, ModelEntity, ModelMeasure, Namer, Part,
    PartBodies, PartSource, Resolution, feature_name, merged_topology,
};
use soliddraft_kernel_api::drawing::Curve3;
use soliddraft_kernel_api::{BodyId, BodyKind, EdgeId, FaceId, Kernel, KernelResult, Point2, Topology, Vec3};
use soliddraft_model::sheet_metal::{FlatNames, FlatPattern};
use std::collections::HashMap;
use std::sync::Arc;

/// The current proved bodies and the definitions that produced them.
pub struct PartContext<'a> {
    pub doc: &'a Document,
    pub kernel: Arc<dyn Kernel>,
    /// The first of `bodies`.
    pub body: BodyId,
    /// Every body the drawing shows.
    pub bodies: Vec<BodyId>,
    /// Which body each edge is on, where there are several.
    edge_bodies: HashMap<EdgeId, BodyId>,
    /// Of all the bodies together.
    pub topology: Topology,
    /// The part's id.
    pub id: DocumentId,
    /// The part's revision now, unsaved edits included.
    pub digest: ContentHash,
    pub name: String,
}

impl<'a> PartContext<'a> {
    /// The current proved part, or `None` while its revision is unproved or without a body.
    pub fn new(doc: &'a Document) -> Option<PartContext<'a>> {
        if !doc.proof_state().current_proved_model() {
            return None;
        }
        let bodies: Vec<BodyId> = match doc.model().live_bodies() {
            live if live.len() > 1 => live.into_iter().map(|(_, body)| body).collect(),
            _ => vec![doc.model().body()?],
        };
        let body = *bodies.first()?;
        let kernel = doc.kernel().clone();
        let topology = merged_topology(kernel.as_ref(), &bodies).ok()?;
        let mut edge_bodies = HashMap::new();
        if bodies.len() > 1 {
            for &one in &bodies {
                edge_bodies.extend(kernel.topology(one).ok()?.edges.iter().map(|edge| (edge.id, one)));
            }
        }
        Some(PartContext {
            doc,
            kernel,
            body,
            bodies,
            edge_bodies,
            topology,
            id: doc.model().id(),
            digest: digest(doc),
            name: doc.name.clone(),
        })
    }

    /// The part as `soliddraft-drawing` takes it for Catallax line work.
    pub fn part(&self) -> Part<'_> {
        let mut properties = self.doc.model().resolved_properties();
        properties.entry(soliddraft_drawing::PART_NAME.to_owned()).or_insert_with(|| self.name.clone());
        let surface = || self.kernel.body_kind(self.body).is_ok_and(|kind| kind == BodyKind::Sheet);
        let geometry: Box<dyn DrawingGeometry + '_> = if self.bodies.len() == 1 && !surface() {
            Box::new(KernelBody::new(self.kernel.as_ref(), self.body))
        } else {
            let named = self.doc.model().live_bodies().into_iter().enumerate().map(|(index, (key, body))| {
                let own = self.doc.model().visibility().body_name(key).map(str::to_owned);
                (body, own.unwrap_or_else(|| format!("Body {}", index + 1)))
            });
            Box::new(PartBodies::new(self.kernel.as_ref(), named.collect()))
        };
        Part {
            geometry,
            digest: self.digest.clone(),
            dimensions: feature_dimensions(self),
            namer: Some(self),
            preview: false,
            source: PartSource { configuration: self.doc.model().active_configuration().cloned(), properties },
            requirements: soliddraft_drawing::Requirements {
                rows: self.doc.model().pmi_rows(),
                notes: self.doc.model().part_notes(),
            },
        }
    }

    /// What `of` finds on the first body that has it.
    fn on_bodies<T, E>(&self, of: impl Fn(BodyId) -> Result<T, E>) -> Result<T, E> {
        self.bodies[1..].iter().fold(of(self.body), |found, &body| found.or_else(|_| of(body)))
    }

    fn edge_curve(&self, edge: EdgeId) -> KernelResult<Curve3> {
        let body = self.edge_bodies.get(&edge).copied().unwrap_or(self.body);
        self.kernel.edge_curve(body, edge)
    }

    fn feature_name(&self, id: u64) -> String {
        self.doc.feature(id).map(|f| f.name.clone()).unwrap_or_else(|| format!("Feature {id}"))
    }

    /// The feature an entity came from: its id, its name, and whether it is still there
    /// and not suppressed. A feature that is gone is named by what the reference
    /// remembered of it.
    pub fn feature_of(&self, entity: &EntityRef) -> Option<(u64, String, bool)> {
        let id = entity.feature.strip_prefix('f').and_then(|id| id.parse::<u64>().ok()).filter(|id| *id != 0).or_else(
            || match &entity.model {
                Some(ModelEntity::Edge(e)) => Some(u64::from(e.faces[0].feature.0)),
                Some(ModelEntity::Face(f)) => Some(u64::from(f.feature.0)),
                Some(ModelEntity::MadeEdge(_) | ModelEntity::MadeFace(_)) | None => {
                    soliddraft_model::feature_of_tag(&entity.feature).map(|f| u64::from(f.0))
                }
            },
        )?;
        match self.doc.feature(id) {
            Some(f) if !f.suppressed => Some((id, f.name.clone(), true)),
            _ => Some((id, feature_name(entity), false)),
        }
    }

    /// The feature a hole callout on a circle reads, and for a hole feature which of its
    /// holes the circle is on. A circle between a face of a hole and a face of another
    /// feature, such as the rim a later cut left on a countersink, belongs to the hole.
    fn callout_feature(&self, circle: &CircleInfo) -> Option<(u64, Option<usize>)> {
        if let Some(ModelEntity::Edge(edge)) = &circle.entity.model {
            let hole = edge.faces.iter().find_map(|face| match face.generator {
                soliddraft_model::Generator::Hole { placement, .. }
                | soliddraft_model::Generator::HoleStage { placement, .. } => {
                    let id = u64::from(face.feature.0);
                    self.doc
                        .feature(id)
                        .is_some_and(|f| !f.suppressed && matches!(f.kind, FeatureKind::Hole(_)))
                        .then_some((id, Some(placement as usize)))
                }
                _ => None,
            });
            if hole.is_some() {
                return hole;
            }
            // A copy of a hole made by a pattern or mirror belongs to the hole, at its
            // copy's instance, so the callout counts it and names its size and depth.
            if let Some((instance, start)) = edge.faces.iter().find_map(|face| match face.generator {
                soliddraft_model::Generator::Copy { instance } => Some((instance, u64::from(face.feature.0))),
                _ => None,
            }) {
                let mut id = start;
                for _ in 0..16 {
                    match self.doc.feature(id).map(|f| (&f.kind, !f.suppressed)) {
                        Some((FeatureKind::Hole(_), true)) => return Some((id, Some(1000 + instance as usize))),
                        Some((FeatureKind::Pattern(p), true)) => match p.source {
                            Some(source) => id = source.0 as u64,
                            None => break,
                        },
                        Some((FeatureKind::Mirror(m), true)) => {
                            let Some(source) = m.sources.iter().find(|source| self.feature_is_hole(source.0 as u64))
                            else {
                                break;
                            };
                            id = source.0 as u64;
                        }
                        _ => break,
                    }
                }
            }
        }
        self.feature_of(&circle.entity).map(|(id, _, _)| (id, None))
    }

    fn feature_is_hole(&self, id: u64) -> bool {
        let mut current = id;
        for _ in 0..16 {
            let Some(f) = self.doc.feature(current).filter(|f| !f.suppressed) else { return false };
            match &f.kind {
                FeatureKind::Cut(_) | FeatureKind::Hole(_) => return true,
                FeatureKind::Pattern(p) => match p.source {
                    Some(source) => current = source.0 as u64,
                    None => return false,
                },
                _ => return false,
            }
        }
        false
    }
}

impl Namer for PartContext<'_> {
    /// The model's persistent name for the edge, with the words the interface uses
    /// ("Plate · Edge 3"), so a reference can still be described after its feature is
    /// gone.
    fn edge_ref(&self, id: EdgeId) -> Option<EntityRef> {
        let e = self.topology.edges.iter().find(|e| e.id == id)?;
        // Without a persistent name, let the drawing index use its fingerprint name.
        let model = self.doc.model().edge_ref(id).ok()?;
        let named = self.doc.named_edge(id);
        let feature = named.map(|n| n.feature).unwrap_or(u64::from(model.faces[0].feature.0));
        let label = named.map(|n| n.label.clone()).unwrap_or_else(|| "Edge".into());
        let role = format!("{} · {label}", self.feature_name(feature));
        let mut r = EntityRef::new(EntityKind::Edge, &format!("f{feature}"), &role, 0, e.midpoint, e.length);
        r.model = Some(ModelEntity::Edge(model));
        Some(r)
    }

    fn face_ref(&self, id: FaceId) -> Option<EntityRef> {
        let f = self.topology.faces.iter().find(|f| f.id == id)?;
        let model = self.doc.model().face_ref(id).ok()?;
        let named = self.doc.named_face(id);
        let feature = named.map(|n| n.feature).unwrap_or(u64::from(model.feature.0));
        let label = named.map(|n| n.label.clone()).unwrap_or_else(|| "Face".into());
        let role = format!("{} · {label}", self.feature_name(feature));
        let ordinal = model.ordinal;
        let mut r = EntityRef::new(EntityKind::Face, &format!("f{feature}"), &role, ordinal, f.centroid, f.area);
        r.model = Some(ModelEntity::Face(model));
        Some(r)
    }

    /// Resolves through the model's persistent naming: the feature and generator of the
    /// faces, checked by fingerprint. A reference whose feature is gone or suppressed is
    /// lost with that reason.
    fn resolve(&self, r: &EntityRef) -> Option<Resolution> {
        let what = match r.kind {
            EntityKind::Edge => "edge",
            EntityKind::Face => "face",
            EntityKind::Vertex => "vertex",
        };
        if let Some((_, name, false)) = self.feature_of(r) {
            return Some(Resolution::Lost(format!("the {what} came from {name}, which no longer exists")));
        }
        let found = match r.model.as_ref()? {
            ModelEntity::Edge(e) => self.on_bodies(|body| self.doc.model().resolve_edge(e, body)).map(Entity::Edge),
            ModelEntity::Face(f) => self.on_bodies(|body| self.doc.model().resolve_face(f, body)).map(Entity::Face),
            ModelEntity::MadeEdge(_) | ModelEntity::MadeFace(_) => return None,
        };
        Some(match found {
            Ok(e) => Resolution::Found(e),
            Err(repair) => Resolution::Lost(repair.message),
        })
    }

    /// The model's own flat pattern, the one the DXF export writes.
    fn flat_pattern(&self, component: &str) -> Option<Result<(FlatPattern, FlatNames), String>> {
        component.is_empty().then(|| self.doc.model().flat_pattern_named()).flatten()
    }

    fn is_hole(&self, circle: &CircleInfo) -> bool {
        self.callout_feature(circle).is_some_and(|(id, _)| self.feature_is_hole(id))
    }

    /// "4× Ø9 THRU", "Ø12 DEEP 20" or "Ø24": holes of the same cut and size are counted
    /// by centre, since the far end of a hole lies under its near end face-on. A
    /// threaded hole is called out by its thread, then by its drill where the drill goes
    /// further: "4× M6x1-6H THRU", "M8x1-6H DEEP 12" over "Ø7 DEEP 16". A hole with a
    /// counterbore or a countersink gets the head on a line of its own, whichever of the
    /// hole's circles is picked: "⌴ Ø10 ↧ 3", "⌵ Ø12 × 90°". Depths count from where the
    /// hole starts now, and a thread is called out as far as the wall still has it.
    fn hole_callout(&self, circle: &CircleInfo, projected: &Projected, symbols: &Symbols) -> Option<String> {
        if projected.geometry.source_digest != self.digest.as_str() {
            return None;
        }
        let diameter = trim(format_value(circle.model_radius * 2.0, 2));
        let found = self.callout_feature(circle);
        let feature = found.and_then(|(id, _)| self.doc.feature(id));
        if let (Some((id, placement)), Some(FeatureKind::Hole(hole))) = (found, feature.map(|f| &f.kind)) {
            let feature = soliddraft_model::FeatureId(id as u32);
            let model = self.doc.model();
            let extents = model.hole_extents(feature);
            let walls = model.threaded_walls();
            let callout = |placement: usize| {
                let base = if placement >= 1000 { 0 } else { placement };
                let extent = extents.get(base).copied().flatten();
                let wall = walls.iter().find(|wall| wall.feature == feature && wall.placement == base).cloned();
                let top = extent.map_or_else(|| wall.as_ref().map_or(0.0, |wall| wall.top), |extent| extent.top);
                format_built_hole_callout(
                    hole,
                    "",
                    symbols,
                    Some(&BuiltHole { top, depth: extent.map(|extent| extent.depth), wall }),
                )
            };
            let text = callout(placement.unwrap_or(0));
            let placements: std::collections::BTreeSet<_> = projected
                .circles
                .iter()
                .filter_map(|circle| match self.callout_feature(circle) {
                    Some((owner, Some(placement))) if owner == id => Some(placement),
                    _ => None,
                })
                .collect();
            let count = placements.into_iter().filter(|&placement| callout(placement) == text).count();
            return Some(if count > 1 { format!("{count}{} {text}", symbols.times) } else { text });
        }
        let same = |c: &CircleInfo| match found {
            Some((id, _)) => self.callout_feature(c).is_some_and(|(other, _)| other == id),
            None => c.entity.feature == circle.entity.feature,
        };
        let mut centres: Vec<Point2> = Vec::new();
        for c in projected.circles.iter().filter(|c| same(c) && (c.model_radius - circle.model_radius).abs() < 1e-6) {
            if !centres.iter().any(|k| (k.u - c.centre.u).abs() < 1e-3 && (k.v - c.centre.v).abs() < 1e-3) {
                centres.push(c.centre);
            }
        }
        let count = if centres.len() > 1 { format!("{}{} ", centres.len(), symbols.times) } else { String::new() };
        Some(match feature.map(|f| &f.kind) {
            Some(FeatureKind::Cut(p)) if p.through_all => {
                format!("{count}{}{diameter} {}", symbols.diameter, symbols.through)
            }
            Some(FeatureKind::Cut(p)) => {
                format!("{count}{}{diameter} {} {}", symbols.diameter, symbols.depth, trim(format_value(p.depth, 2)))
            }
            _ => format!("{count}{}{diameter}", symbols.diameter),
        })
    }
}

fn trim(s: String) -> String {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_owned() } else { s }
}

/// What a hole is like in the part as built: a callout states the hole as it is now.
pub struct BuiltHole {
    /// Where the hole starts now: zero, or deeper where a later cut took material off the
    /// face it was drilled from.
    pub top: f64,
    /// The surviving bore's termination, measured from the original opening.
    pub depth: Option<soliddraft_kernel_api::HoleDepth>,
    /// The hole's threaded wall as the body has it, or `None` when a later cut took the
    /// thread away (or the hole has none).
    pub wall: Option<soliddraft_model::thread::ThreadedWall>,
}

/// Formats a drawing hole callout from a [`soliddraft_model::HoleFeature`], including
/// Hole Wizard counterbore, countersink, slot, thread, end-condition, and callout
/// tolerance/precision data, as the feature states it.
pub fn format_hole_callout(h: &soliddraft_model::HoleFeature, count: &str, symbols: &Symbols) -> String {
    format_built_hole_callout(h, count, symbols, None)
}

/// The hole callout of [`format_hole_callout`], stated as `built` has the hole when given:
/// a cut off the top makes a blind hole and a counterbore shallower and a countersink
/// narrower, one that went deeper takes the head away, and the thread is the one the
/// wall still has.
pub fn format_built_hole_callout(
    h: &soliddraft_model::HoleFeature,
    count: &str,
    symbols: &Symbols,
    built: Option<&BuiltHole>,
) -> String {
    use soliddraft_kernel_api::{HoleDepth, HoleHead};
    use soliddraft_model::hole_stack::StageShape;
    use soliddraft_model::hole_wizard::{CalloutParam, HoleEndCondition};

    let fmt = |param: CalloutParam, value: f64| -> String {
        if let Some(tol) = h.wizard.as_ref().and_then(|w| w.tolerance_for(param)) {
            tol.format_value(value)
        } else {
            trim(format_value(value, 2))
        }
    };
    let top = built.map_or(0.0, |b| b.top);

    let fixed_depth = |depth| match depth {
        HoleDepth::Through => symbols.through.clone(),
        HoleDepth::Blind { depth } => format!("{} {}", symbols.depth, fmt(CalloutParam::Depth, depth - top)),
    };
    let built_depth = built.and_then(|b| b.depth);
    let depth_text = if let Some(depth) = built_depth {
        fixed_depth(depth)
    } else {
        match h.wizard.as_ref().map(|w| &w.end_condition) {
            Some(HoleEndCondition::ThroughAll) => symbols.through.clone(),
            Some(HoleEndCondition::Blind { depth }) => {
                format!("{} {}", symbols.depth, fmt(CalloutParam::Depth, *depth - top))
            }
            Some(HoleEndCondition::UpToNext) => "UP TO NEXT".to_owned(),
            Some(HoleEndCondition::UpToVertex { .. }) => "UP TO VERTEX".to_owned(),
            Some(HoleEndCondition::UpToSurface { .. }) => "UP TO SURFACE".to_owned(),
            Some(HoleEndCondition::OffsetFromSurface { offset, .. }) => {
                format!("OFFSET {}", fmt(CalloutParam::Depth, *offset))
            }
            None => fixed_depth(h.depth),
        }
    };

    let effective_depth = built_depth.or_else(|| h.specified_depth());
    let is_slot = h.wizard.as_ref().is_some_and(|w| w.hole_type.is_slot());
    let drilled = format!("{}{} {depth_text}", symbols.diameter, fmt(CalloutParam::Diameter, h.diameter));

    let mut lines = Vec::new();
    match (&h.thread, built) {
        // As built: the thread the wall still has, and the drill under it when the hole
        // goes deeper than the thread.
        (Some(thread), Some(built)) => match &built.wall {
            Some(wall) => {
                lines.push(match wall.depth() {
                    None => format!("{count}{} {}", thread.designation(), symbols.through),
                    Some(depth) => format!(
                        "{count}{} {} {}",
                        thread.designation(),
                        symbols.depth,
                        fmt(CalloutParam::ThreadDepth, depth)
                    ),
                });
                let deeper = match effective_depth {
                    Some(HoleDepth::Blind { depth }) => depth > wall.end() + 1e-9,
                    _ => !wall.through,
                };
                if deeper {
                    lines.push(drilled);
                }
            }
            // A later cut took the thread away: the hole is a plain one now.
            None => lines.push(format!("{count}{drilled}")),
        },
        (Some(thread), None) => match (thread.length, effective_depth) {
            (None, _) => lines.push(format!("{count}{} {depth_text}", thread.designation())),
            (Some(length), depth) => {
                lines.push(format!(
                    "{count}{} {} {}",
                    thread.designation(),
                    symbols.depth,
                    fmt(CalloutParam::ThreadDepth, length)
                ));
                let deeper = match depth {
                    Some(HoleDepth::Blind { depth }) => depth > length + 1e-9,
                    _ => true,
                };
                if deeper {
                    lines.push(drilled);
                }
            }
        },
        (None, _) if is_slot => {
            let slot_len = h
                .wizard
                .as_ref()
                .and_then(|w| w.slot_length.or_else(|| Some(w.size_row().default_slot_length_mm())))
                .unwrap_or(h.diameter * 2.0);
            lines.push(format!(
                "{count}{}{} {} {} SLOT {depth_text}",
                symbols.diameter,
                fmt(CalloutParam::Diameter, h.diameter),
                symbols.times,
                fmt(CalloutParam::SlotLength, slot_len)
            ));
        }
        (None, _) => lines.push(format!("{count}{drilled}")),
    }

    // The stack as it is now, from the near mouth inward, then the far end's stages: a
    // cut off the top takes away a stage above it, makes the bore it stops in shallower
    // and the countersink it stops in narrower.
    let stage_line = |shape: StageShape, start: f64, cut: f64| -> Option<String> {
        let past = (cut - start).max(0.0);
        let bore = |symbol: &str, diameter: f64, depth: f64| {
            (depth > past + 1e-9).then(|| {
                format!(
                    "{symbol} {}{} {} {}",
                    symbols.diameter,
                    fmt(CalloutParam::CounterboreDiameter, diameter),
                    symbols.depth,
                    fmt(CalloutParam::CounterboreDepth, depth - past)
                )
            })
        };
        match shape {
            StageShape::Bore { diameter, depth } => bore(&symbols.counterbore, diameter, depth),
            StageShape::Spotface { diameter, depth } => bore(&symbols.spotface, diameter, depth),
            StageShape::Cone { diameter, angle_deg } => {
                let now = diameter - 2.0 * past * (angle_deg.to_radians() / 2.0).tan();
                (now > h.diameter + 1e-9).then(|| {
                    format!(
                        "{} {}{} {} {}{}",
                        symbols.countersink,
                        symbols.diameter,
                        fmt(CalloutParam::CountersinkDiameter, now),
                        symbols.times,
                        fmt(CalloutParam::CountersinkAngle, angle_deg),
                        symbols.degree
                    )
                })
            }
        }
    };
    let stack = h.stack();
    for (stage, start, _) in stack.near_stages(h.diameter) {
        lines.extend(stage_line(stage.shape, start, top));
    }
    let head_start = stack.head_start();
    match stack.head {
        Some(HoleHead::Counterbore { diameter, depth }) => {
            lines.extend(stage_line(StageShape::Bore { diameter, depth }, head_start, top));
        }
        Some(HoleHead::Countersink { diameter, angle_deg }) => {
            lines.extend(stage_line(StageShape::Cone { diameter, angle_deg }, head_start + stack.clearance, top));
        }
        None => {}
    }
    if let Some((stage, start)) = stack.under_head_stage() {
        lines.extend(stage_line(stage.shape, start, top));
    }
    for (stage, start, _) in stack.far_stages(h.diameter) {
        lines.extend(stage_line(stage.shape, start, 0.0).map(|line| format!("{} {line}", symbols.far_side)));
    }

    lines.join("\n")
}

/// The hole callout of a circle in the drawing's own style.
pub fn hole_callout(ctx: &PartContext<'_>, circle: &CircleInfo, projected: &Projected, template: &str) -> String {
    let symbols = &library::template(template).style_file().symbols;
    ctx.hole_callout(circle, projected, symbols).unwrap_or_default()
}

/// The part's revision, as documents that show it pin it.
pub fn digest(doc: &Document) -> ContentHash {
    doc.digest()
}

fn dim(feature: &str, name: &str, measure: ModelMeasure) -> ModelDimension {
    ModelDimension { feature: feature.to_owned(), name: name.to_owned(), measure, count: 1 }
}

fn belongs(ctx: &PartContext<'_>, face: FaceId, feature: u64) -> bool {
    ctx.doc.named_face(face).is_some_and(|n| n.feature == feature)
}

fn part_size(ctx: &PartContext<'_>) -> f64 {
    ctx.topology.bbox.diagonal().max(1.0)
}

fn bbox_centre(ctx: &PartContext<'_>) -> Option<Vec3> {
    let b = &ctx.topology.bbox;
    Some((b.min + b.max) * 0.5)
}

fn feature_anchor(ctx: &PartContext<'_>, feature: u64) -> Option<Vec3> {
    let mut sum = Vec3::ZERO;
    let mut n = 0.0;
    for face in &ctx.topology.faces {
        if belongs(ctx, face.id, feature) {
            sum = sum + face.centroid * face.area.max(1e-9);
            n += face.area.max(1e-9);
        }
    }
    (n > 0.0).then(|| sum * (1.0 / n))
}

fn hole_geometry(ctx: &PartContext<'_>, h: &soliddraft_model::HoleFeature) -> Option<(Vec<Vec3>, Vec3, f64)> {
    let model = ctx.doc.model();
    let face_id = ctx.on_bodies(|body| model.resolve_face(&h.face, body)).ok()?;
    let face = ctx.topology.faces.iter().find(|f| f.id == face_id)?;
    let normal = face.normal?;
    let plane = soliddraft_model::plane_on_face(normal, face.centroid);
    let points = model.hole_points(h).ok()?;
    let centers = points.iter().map(|p| plane.to_world(Point2::new(p.u, p.v))).collect::<Vec<_>>();
    Some((centers, normal, h.diameter / 2.0))
}

fn sketch_seed(ctx: &PartContext<'_>, sketch: u64) -> Option<Vec3> {
    let f = ctx.doc.feature(sketch)?;
    let (plane, s) = (f.plane?, f.sketch()?);
    let point = s
        .sketch
        .drawn()
        .filter_map(|e| match e.kind {
            crate::sketch::EntityKind::Circle { center, .. } => Some(center),
            crate::sketch::EntityKind::Point { p } => Some(p),
            crate::sketch::EntityKind::Line { a, b } => {
                Some(crate::sketch::P2::new((a.u + b.u) / 2.0, (a.v + b.v) / 2.0))
            }
            crate::sketch::EntityKind::Arc { center, .. } => Some(center),
            crate::sketch::EntityKind::Ellipse { center, .. } => Some(center),
            crate::sketch::EntityKind::EllipticArc { center, .. } => Some(center),
            _ => None,
        })
        .next()?;
    Some(plane.to_world(Point2::new(point.u, point.v)))
}

fn extrude_seed(ctx: &PartContext<'_>, p: &crate::document::ExtrudeParams) -> Option<Vec3> {
    match p.sketch {
        Some(s) => sketch_seed(ctx, s),
        None => Some(p.plane.to_kernel().origin),
    }
}

fn pattern_seed(ctx: &PartContext<'_>, source: Option<soliddraft_model::FeatureId>) -> Option<Vec3> {
    let Some(id) = source else {
        return ctx.topology.vertices.first().map(|v| v.position).or_else(|| bbox_centre(ctx));
    };
    let feature = ctx.doc.feature(id.0 as u64)?;
    match &feature.kind {
        FeatureKind::Hole(h) => hole_geometry(ctx, h).and_then(|(c, ..)| c.first().copied()),
        FeatureKind::Extrude(p) => extrude_seed(ctx, p),
        FeatureKind::Cut(p) => sketch_seed(ctx, p.sketch),
        FeatureKind::Revolve(r) => sketch_seed(ctx, r.sketch.0 as u64),
        FeatureKind::Pattern(p) => pattern_seed(ctx, p.source),
        _ => feature_anchor(ctx, id.0 as u64).or_else(|| bbox_centre(ctx)),
    }
}

/// The dimensions the part's features define, for Model items: the driving sizes of
/// every sketch (distances, circles and patterns), extrusion and cut depths, revolve
/// angles, hole callouts and positions, fillet radii, chamfer sizes, shell walls, draft
/// angles and linear and circular patterns.
pub fn feature_dimensions(ctx: &PartContext<'_>) -> Vec<ModelDimension> {
    let doc = ctx.doc;
    let mut out = Vec::new();
    let mut sketches: Vec<u64> = Vec::new();
    for f in doc.features.iter().filter(|f| !f.suppressed) {
        // A sketch two features share is dimensioned once. The 3D view reads the same ones.
        if let Some(used) = f.kind.sketch().filter(|used| !sketches.contains(used)) {
            sketches.push(used);
            out.extend(sketch_distances(doc, used));
            out.extend(sketch_patterns(doc, used));
            if !matches!(f.kind, FeatureKind::Extrude(_) | FeatureKind::Cut(_) | FeatureKind::Hole(_)) {
                out.extend(sketch_diameters(doc, used));
            }
        }
    }
    for f in doc.features.iter().filter(|f| !f.suppressed) {
        match &f.kind {
            FeatureKind::Extrude(p) => {
                let plane = match p.sketch {
                    Some(s) => doc.feature(s).and_then(|sf| sf.plane),
                    None => Some(p.plane.to_kernel()),
                };
                let Some(plane) = plane else { continue };
                let normal = if p.flip { -plane.normal } else { plane.normal };
                if p.end == EndKind::Blind {
                    out.push(dim(
                        &f.name,
                        "depth",
                        ModelMeasure::Distance {
                            axis: normal,
                            from: plane.origin,
                            to: plane.origin + normal * p.depth,
                            sketch_normal: None,
                        },
                    ));
                }
                if let Some(d2) = &p.choices.direction2
                    && d2.end == EndKind::Blind
                {
                    out.push(dim(
                        &f.name,
                        "depth",
                        ModelMeasure::Distance {
                            axis: -normal,
                            from: plane.origin,
                            to: plane.origin - normal * d2.depth,
                            sketch_normal: None,
                        },
                    ));
                }
                let circles = match (p.sketch, &p.profile) {
                    (Some(s), _) => sketch_circles(doc, s),
                    (None, crate::document::ProfileKind::Rectangle { width, height }) => {
                        let (x, y) = (plane.x_dir, plane.y_dir());
                        let c = plane.origin;
                        out.push(dim(
                            &f.name,
                            "width",
                            ModelMeasure::Distance {
                                axis: x,
                                from: c - x * (*width / 2.0),
                                to: c + x * (*width / 2.0),
                                sketch_normal: Some(plane.normal),
                            },
                        ));
                        out.push(dim(
                            &f.name,
                            "height",
                            ModelMeasure::Distance {
                                axis: y,
                                from: c - y * (*height / 2.0),
                                to: c + y * (*height / 2.0),
                                sketch_normal: Some(plane.normal),
                            },
                        ));
                        Vec::new()
                    }
                    (None, crate::document::ProfileKind::Circle { diameter }) => vec![(plane.origin, *diameter / 2.0)],
                };
                for (center, radius) in circles {
                    out.push(dim(&f.name, "diameter", ModelMeasure::Diameter { center, normal: plane.normal, radius }));
                }
            }
            FeatureKind::Cut(p) => {
                let Some(plane) = doc.feature(p.sketch).and_then(|sf| sf.plane) else { continue };
                for (center, radius) in sketch_circles(doc, p.sketch) {
                    out.push(dim(&f.name, "diameter", ModelMeasure::Diameter { center, normal: plane.normal, radius }));
                }
                if p.end() == EndKind::Blind {
                    let normal = if p.flip { plane.normal } else { -plane.normal };
                    out.push(dim(
                        &f.name,
                        "depth",
                        ModelMeasure::Distance {
                            axis: normal,
                            from: plane.origin,
                            to: plane.origin + normal * p.depth,
                            sketch_normal: None,
                        },
                    ));
                }
            }
            FeatureKind::Revolve(r) => {
                if r.angle_deg < 360.0 - 1e-6 {
                    let at = feature_anchor(ctx, f.id).or_else(|| bbox_centre(ctx)).unwrap_or(Vec3::ZERO);
                    out.push(dim(&f.name, "angle", ModelMeasure::Angle { at, value: r.angle_deg }));
                }
            }
            FeatureKind::Hole(h) => {
                if let Some((centers, normal, radius)) = hole_geometry(ctx, h)
                    && let Some(&center) = centers.first()
                {
                    out.push(dim(&f.name, "callout", ModelMeasure::Hole { center, normal, radius }));
                }
            }
            FeatureKind::Fillet(p) => out.extend(fillet_dimensions(ctx, f.id, &f.name, p)),
            FeatureKind::Chamfer(p) => out.extend(chamfer_dimensions(ctx, f.id, &f.name, p)),
            FeatureKind::Shell(s) => out.extend(shell_dimensions(ctx, f.id, &f.name, s)),
            FeatureKind::Draft(d) => {
                let at = draft_anchor(ctx, d).or_else(|| bbox_centre(ctx)).unwrap_or(Vec3::ZERO);
                out.push(dim(&f.name, "angle", ModelMeasure::Angle { at, value: d.angle }));
            }
            FeatureKind::Pattern(p) => out.extend(pattern_dimensions(ctx, &f.name, p)),
            _ => {}
        }
    }
    out
}

fn fillet_dimensions(ctx: &PartContext<'_>, feature: u64, name: &str, p: &FilletParams) -> Vec<ModelDimension> {
    let size = part_size(ctx);
    let mut best: Option<(Vec3, Vec3, f64)> = None;
    let mut face_at: Option<Vec3> = None;
    for face in &ctx.topology.faces {
        if !belongs(ctx, face.id, feature) {
            continue;
        }
        face_at.get_or_insert(face.centroid);
        for eid in &face.edges {
            if let Ok(Curve3::Arc { center, normal, radius, .. }) = ctx.edge_curve(*eid)
                && (radius - p.radius).abs() <= 1e-4 * size.max(1.0)
            {
                best = Some((center, normal, radius));
            }
        }
    }
    if best.is_none() {
        // The blend face keeps another feature's name when it merges; find an arc of this
        // radius near a face the fillet made.
        for e in &ctx.topology.edges {
            if let Ok(Curve3::Arc { center, normal, radius, .. }) = ctx.edge_curve(e.id)
                && (radius - p.radius).abs() <= 1e-4 * size.max(1.0)
            {
                best = Some((center, normal, radius));
                break;
            }
        }
    }
    match best {
        Some((center, normal, radius)) => {
            vec![dim(name, "radius", ModelMeasure::Radius { center, normal, radius })]
        }
        None => {
            let at = face_at.or_else(|| bbox_centre(ctx)).unwrap_or(Vec3::ZERO);
            vec![dim(name, "radius", ModelMeasure::Radius { center: at, normal: Vec3::Z, radius: p.radius })]
        }
    }
}

fn chamfer_dimensions(ctx: &PartContext<'_>, feature: u64, name: &str, p: &ChamferParams) -> Vec<ModelDimension> {
    let size = part_size(ctx);
    let tol = 1e-4 * size.max(1.0);
    let mut face_edges: Vec<EdgeId> = Vec::new();
    let mut face_at = None;
    let mut circles: Vec<(Vec3, Vec3, f64)> = Vec::new();
    for face in &ctx.topology.faces {
        if !belongs(ctx, face.id, feature) {
            continue;
        }
        face_at.get_or_insert(face.centroid);
        for eid in &face.edges {
            if !face_edges.contains(eid) {
                face_edges.push(*eid);
            }
        }
    }
    for eid in &ctx.topology.edges {
        if let Ok(Curve3::Circle { center, normal, radius }) = ctx.edge_curve(eid.id)
            && let Some(face) = &face_at
            && face.distance(center) <= (size + radius).max(1.0) * 4.0
        {
            circles.push((center, normal, radius));
        }
    }
    let line_ends = |eid: EdgeId| -> Option<[Vec3; 2]> {
        match ctx.edge_curve(eid).ok()? {
            Curve3::Line { a, b } => Some([a, b]),
            _ => None,
        }
    };
    let lines: Vec<(EdgeId, [Vec3; 2])> =
        ctx.topology.edges.iter().filter_map(|e| Some((e.id, line_ends(e.id)?))).collect();
    let chamfer_pair = |a: [Vec3; 2], b: [Vec3; 2]| -> Option<(f64, [Vec3; 2], [Vec3; 2])> {
        let shared = |x: Vec3, y: Vec3| x.distance(y) <= 1e-6 * size.max(1.0);
        let joint = [
            (shared(a[0], b[0]), (a[0], a[1], b[1])),
            (shared(a[0], b[1]), (a[0], a[1], b[0])),
            (shared(a[1], b[0]), (a[1], a[0], b[1])),
            (shared(a[1], b[1]), (a[1], a[0], b[0])),
        ]
        .into_iter()
        .find_map(|(ok, pts)| ok.then_some(pts));
        let (from, far_a, far_b) = joint?;
        let bevel = far_a - from;
        let side = far_b - from;
        if side.length() <= 1e-9 || bevel.length() <= 1e-9 {
            return None;
        }
        let normal = bevel.cross(side).length() / side.length();
        let along = bevel.dot(side).abs() / side.length();
        (normal > 1e-6 && along > 1e-6).then_some((normal, a, b))
    };
    let mut chosen = None;
    for bevel in &face_edges {
        let Some(bevel_ends) = line_ends(*bevel) else { continue };
        for (other, other_ends) in &lines {
            if other == bevel {
                continue;
            }
            if let Some((got, a, b)) = chamfer_pair(bevel_ends, *other_ends)
                && (got - p.distance).abs() <= tol
            {
                chosen = Some((a, b));
                break;
            }
        }
        if chosen.is_some() {
            break;
        }
    }
    if let Some((bevel, side)) = chosen {
        return vec![dim(name, "distance", ModelMeasure::Chamfer { a: bevel[0], b: bevel[1], c: side[0], d: side[1] })];
    }
    // A chamfer on a circular edge is a cone: its axial height is the chamfer distance.
    let mut cb: Option<(Vec3, Vec3)> = None;
    for i in 0..circles.len() {
        for j in i + 1..circles.len() {
            let (ca, na, _) = circles[i];
            let (cb_, nb, _) = circles[j];
            if na.cross(nb).length() <= 1e-6 && ca.distance(cb_) > tol {
                let axis = na.normalized().unwrap_or(Vec3::Z);
                let axial = (cb_ - ca).dot(axis).abs();
                if (axial - p.distance).abs() <= tol * 10.0 {
                    cb = Some((axis, if (cb_ - ca).dot(axis) >= 0.0 { ca } else { cb_ }));
                }
            }
        }
    }
    if let Some((axis, from)) = cb {
        let to = from + axis * p.distance;
        return vec![dim(name, "distance", ModelMeasure::Distance { axis, from, to, sketch_normal: None })];
    }
    let at = face_at.or_else(|| bbox_centre(ctx)).unwrap_or(Vec3::ZERO);
    vec![dim(name, "distance", ModelMeasure::Chamfer { a: at, b: at, c: at, d: at })]
}

fn shell_dimensions(
    ctx: &PartContext<'_>,
    _feature: u64,
    name: &str,
    s: &soliddraft_model::ShellFeature,
) -> Vec<ModelDimension> {
    let Some(t) = s.thickness.constant() else { return Vec::new() };
    let planes: Vec<(Vec3, Vec3, f64)> =
        ctx.topology.faces.iter().filter_map(|f| f.normal.map(|n| (n, f.centroid, f.area))).collect();
    let mut best: Option<(f64, Vec3, Vec3, Vec3)> = None;
    for i in 0..planes.len() {
        for j in i + 1..planes.len() {
            let (na, pa, area_a) = planes[i];
            let (nb, pb, area_b) = planes[j];
            if na.dot(nb) > -1.0 + 1e-6 {
                continue;
            }
            let delta = pb - pa;
            let sep = delta.dot(na).abs();
            if (sep - t).abs() > 1e-3 * t.max(1e-6) * 10.0 {
                continue;
            }
            let lateral = delta - na * delta.dot(na);
            if lateral.length() > 1e-3 * (1.0 + pa.length() + pb.length()) {
                continue;
            }
            let horizontal = if na.z.abs() < 0.9 { 1e9 } else { 0.0 };
            let score = area_a + area_b + horizontal;
            if best.as_ref().is_none_or(|(b, ..)| score > *b) {
                best = Some((score, na, pa, pb));
            }
        }
    }
    best.map(|(_, axis, from, to)| {
        vec![dim(name, "thickness", ModelMeasure::Distance { axis, from, to, sketch_normal: None })]
    })
    .unwrap_or_default()
}

fn draft_anchor(ctx: &PartContext<'_>, d: &soliddraft_model::DraftFeature) -> Option<Vec3> {
    for face in &d.faces {
        if let Ok(id) = ctx.on_bodies(|body| ctx.doc.model().resolve_face(face, body))
            && let Some(info) = ctx.topology.faces.iter().find(|f| f.id == id)
        {
            return Some(info.centroid);
        }
    }
    None
}

fn pattern_dimensions(
    ctx: &PartContext<'_>,
    feature: &str,
    p: &soliddraft_model::PatternFeature,
) -> Vec<ModelDimension> {
    let mut out = Vec::new();
    match p.layout {
        soliddraft_model::PatternSpec::Linear { direction, spacing, count, second } => {
            let Some(unit) = direction.normalized() else { return out };
            if count > 1 {
                let seed = pattern_seed(ctx, p.source).or_else(|| bbox_centre(ctx)).unwrap_or(Vec3::ZERO);
                out.push(ModelDimension {
                    feature: feature.to_owned(),
                    name: "spacing".to_owned(),
                    measure: ModelMeasure::PointDistance {
                        axis: unit,
                        from: seed,
                        to: seed + unit * spacing,
                        sketch_normal: None,
                    },
                    count,
                });
            }
            if let Some(row) = second
                && row.count > 1
                && let Some(u2) = row.direction.normalized()
            {
                let seed = pattern_seed(ctx, p.source).or_else(|| bbox_centre(ctx)).unwrap_or(Vec3::ZERO);
                out.push(ModelDimension {
                    feature: feature.to_owned(),
                    name: "spacing".to_owned(),
                    measure: ModelMeasure::PointDistance {
                        axis: u2,
                        from: seed,
                        to: seed + u2 * row.spacing,
                        sketch_normal: None,
                    },
                    count: row.count,
                });
            }
        }
        soliddraft_model::PatternSpec::Circular { axis_origin, axis_direction, count, angle } => {
            let Some(normal) = axis_direction.normalized() else { return out };
            let mut seed = pattern_seed(ctx, p.source).or_else(|| bbox_centre(ctx)).unwrap_or(Vec3::ZERO);
            let off = seed - axis_origin;
            if (off - normal * off.dot(normal)).length() < 1e-6
                && let Some(v) = ctx
                    .topology
                    .vertices
                    .iter()
                    .map(|v| v.position)
                    .max_by(|a, b| off_axis(*a, axis_origin, normal).total_cmp(&off_axis(*b, axis_origin, normal)))
            {
                seed = v;
            }
            out.push(ModelDimension {
                feature: feature.to_owned(),
                name: "pattern".to_owned(),
                measure: ModelMeasure::RoundPattern { center: axis_origin, normal, seed, count, angle },
                count: 1,
            });
        }
    }
    out
}

fn off_axis(p: Vec3, origin: Vec3, axis: Vec3) -> f64 {
    let d = p - origin;
    (d - axis * d.dot(axis)).length()
}

/// The linear and circular patterns inside a sketch, from its retained definitions.
fn sketch_patterns(doc: &Document, sketch: u64) -> Vec<ModelDimension> {
    let Some(f) = doc.feature(sketch) else { return Vec::new() };
    let (Some(plane), Some(s)) = (f.plane, f.sketch()) else { return Vec::new() };
    let name = f.name.clone();
    let mut out = Vec::new();
    for def in &s.sketch.patterns {
        let Some(seed_id) = def.seeds.first().copied() else { continue };
        let Some(seed_p) = s.sketch.entity(seed_id).and_then(|e| seed_point(&e.kind)) else { continue };
        let seed = plane.to_world(Point2::new(seed_p.u, seed_p.v));
        match def.spec {
            crate::sketch::tools::PatternSpec::Linear { step, count, second } => {
                let axis = plane.x_dir * step.u + plane.y_dir() * step.v;
                if count > 1
                    && let Some(unit) = axis.normalized()
                {
                    out.push(ModelDimension {
                        feature: name.clone(),
                        name: "spacing".to_owned(),
                        measure: ModelMeasure::PointDistance {
                            axis: unit,
                            from: seed,
                            to: seed + axis,
                            sketch_normal: Some(plane.normal),
                        },
                        count,
                    });
                }
                if let Some(row) = second
                    && row.count > 1
                {
                    let a2 = plane.x_dir * row.step.u + plane.y_dir() * row.step.v;
                    if let Some(u2) = a2.normalized() {
                        out.push(ModelDimension {
                            feature: name.clone(),
                            name: "spacing".to_owned(),
                            measure: ModelMeasure::PointDistance {
                                axis: u2,
                                from: seed,
                                to: seed + a2,
                                sketch_normal: Some(plane.normal),
                            },
                            count: row.count,
                        });
                    }
                }
            }
            crate::sketch::tools::PatternSpec::Circular { center, angle_degrees, count, total_angle } => {
                if count < 2 {
                    continue;
                }
                let full = total_angle && (angle_degrees.abs() - 360.0).abs() <= 1e-8;
                let angle = if total_angle {
                    angle_degrees / f64::from(if full { count } else { count - 1 })
                } else {
                    angle_degrees
                };
                let c = plane.to_world(Point2::new(center.u, center.v));
                out.push(ModelDimension {
                    feature: name.clone(),
                    name: "pattern".to_owned(),
                    measure: ModelMeasure::RoundPattern { center: c, normal: plane.normal, seed, count, angle },
                    count: 1,
                });
            }
        }
    }
    out
}

fn seed_point(kind: &crate::sketch::EntityKind) -> Option<crate::sketch::P2> {
    use crate::sketch::EntityKind;
    match kind {
        EntityKind::Point { p } => Some(*p),
        EntityKind::Circle { center, .. } => Some(*center),
        EntityKind::Arc { center, .. } => Some(*center),
        EntityKind::Ellipse { center, .. } => Some(*center),
        EntityKind::EllipticArc { center, .. } => Some(*center),
        EntityKind::Line { a, b } => Some(crate::sketch::P2::new((a.u + b.u) / 2.0, (a.v + b.v) / 2.0)),
        _ => None,
    }
}

/// The driving distances of a sketch feature, between their two points on the model: between
/// two points, or from a point square onto a line.
fn sketch_distances(doc: &Document, sketch: u64) -> Vec<ModelDimension> {
    use crate::sketch::{ConstraintKind, DistanceKind, PointRef};
    let Some(f) = doc.feature(sketch) else { return Vec::new() };
    let (Some(plane), Some(s)) = (f.plane, f.sketch()) else { return Vec::new() };
    let world = |p: crate::sketch::P2| plane.to_world(Point2::new(p.u, p.v));
    s.sketch
        .constraints
        .iter()
        .filter_map(|c| {
            let (from, to, axis) = match c.kind {
                ConstraintKind::Distance { a, b, kind, .. } => {
                    let (from, to) = (world(s.sketch.point(a)?), world(s.sketch.point(b)?));
                    let axis = match kind {
                        DistanceKind::Horizontal => plane.x_dir,
                        DistanceKind::Vertical => plane.y_dir(),
                        DistanceKind::Aligned => (to - from).normalized()?,
                    };
                    (from, to, axis)
                }
                ConstraintKind::PointLineDistance { point, line, .. } => {
                    let end = |index| Some(world(s.sketch.point(PointRef::new(line, index))?));
                    let (start, to) = (end(0)?, world(s.sketch.point(point)?));
                    let along = (end(1)? - start).normalized()?;
                    let from = start + along * (to - start).dot(along);
                    (from, to, (to - from).normalized()?)
                }
                _ => return None,
            };
            Some(ModelDimension {
                feature: f.name.clone(),
                name: c.name().to_lowercase(),
                measure: ModelMeasure::Distance { axis, from, to, sketch_normal: Some(plane.normal) },
                count: 1,
            })
        })
        .collect()
}

/// The circles of a sketch feature that carry a driving radius or diameter.
fn sketch_diameters(doc: &Document, sketch: u64) -> Vec<ModelDimension> {
    use crate::sketch::{ConstraintKind, EntityKind};
    let Some(f) = doc.feature(sketch) else { return Vec::new() };
    let (Some(plane), Some(s)) = (f.plane, f.sketch()) else { return Vec::new() };
    s.sketch
        .constraints
        .iter()
        .filter_map(|c| {
            let ConstraintKind::Radius { entity, .. } = c.kind else { return None };
            let EntityKind::Circle { center, radius } = s.sketch.entity(entity)?.kind else { return None };
            let center = plane.to_world(Point2::new(center.u, center.v));
            Some(ModelDimension {
                feature: f.name.clone(),
                name: "diameter".into(),
                measure: ModelMeasure::Diameter { center, normal: plane.normal, radius },
                count: 1,
            })
        })
        .collect()
}

/// The circles of a sketch feature, as model centre and radius.
fn sketch_circles(doc: &Document, sketch: u64) -> Vec<(Vec3, f64)> {
    let Some(f) = doc.feature(sketch) else { return Vec::new() };
    let (Some(plane), Some(s)) = (f.plane, f.sketch()) else { return Vec::new() };
    s.sketch
        .drawn()
        .filter_map(|e| match e.kind {
            crate::sketch::EntityKind::Circle { center, radius } => {
                Some((plane.to_world(Point2::new(center.u, center.v)), radius))
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod hole_callout_tests {
    use super::*;
    use soliddraft_kernel_api::{HoleDepth, HoleHead, HoleTip, SurfaceKind, Vec3};
    use soliddraft_model::hole_wizard::{
        CalloutParam, CalloutTolerance, HoleStandard, HoleType, HoleWizardSpec, ToleranceMode,
    };
    use soliddraft_model::{FaceFingerprint, FaceRef, FeatureId, Generator, HoleFeature};

    fn dummy_face() -> FaceRef {
        FaceRef {
            feature: FeatureId(1),
            label: "Top".into(),
            generator: Generator::EndCap,
            ordinal: 0,
            of: Default::default(),
            fingerprint: FaceFingerprint {
                surface: SurfaceKind::Plane,
                normal: Some(Vec3::Z),
                centroid: Vec3::ZERO,
                area: 100.0,
            },
        }
    }

    #[test]
    fn counterbore_slot_and_tapped_hole_wizard_callouts_include_head_and_tolerances() {
        let symbols = &library::template("iso-a3").style_file().symbols;
        let mut spec = HoleWizardSpec::new(HoleStandard::Iso, HoleType::Counterbore);
        spec.set_tolerance(CalloutTolerance {
            param: CalloutParam::CounterboreDepth,
            mode: ToleranceMode::Bilateral { upper: 0.1, lower: -0.05 },
            precision: 2,
        });
        let cb = HoleFeature {
            face: dummy_face(),
            points: vec![],
            diameter: 6.6,
            depth: HoleDepth::Through,
            tip: HoleTip::Flat,
            head: Some(HoleHead::Counterbore { diameter: 11.0, depth: 6.4 }),
            thread: None,
            sketch: None,
            wizard: Some(spec),
            stages: Vec::new(),
        };
        let text = format_hole_callout(&cb, "4× ", symbols);
        assert!(text.contains("4× Ø6.6 THRU"), "{text}");
        assert!(text.contains("Ø11") && text.contains("6.40 +0.10/-0.05"), "{text}");

        let tap_spec = HoleWizardSpec::new(HoleStandard::AnsiInch, HoleType::StraightTap);
        let resolved = tap_spec.resolve_defaults();
        let tapped = HoleFeature {
            face: dummy_face(),
            points: vec![],
            diameter: resolved.diameter,
            depth: HoleDepth::Through,
            tip: resolved.tip,
            head: None,
            thread: resolved.thread,
            sketch: None,
            wizard: Some(tap_spec),
            stages: Vec::new(),
        };
        let tap_text = format_hole_callout(&tapped, "2× ", symbols);
        assert_eq!(tap_text, "2× 1/4-20 UNC-2B THRU");
    }
}

#[cfg(test)]
mod model_item_tests {
    use super::*;

    #[test]
    fn model_items_have_the_sketchs_own_sizes() {
        use crate::app_tools::AppTools;
        use soliddraft_assistant::Caller;
        use soliddraft_assistant::tools::call_checked;

        let mut state = crate::state::AppState::new(crate::startup::new_document());
        let square = serde_json::json!({ "shape": "rectangle", "center": [0, 0, 0], "width": 100, "height": 60 });
        for (name, input) in [
            ("sketch", serde_json::json!({ "plane": "top", "shapes": [square] })),
            ("extrude", serde_json::json!({ "sketch": "Sketch1", "depth": 20, "flip": false })),
        ] {
            let caller = Caller::Mcp { client: "test".into() };
            let out = call_checked(&mut AppTools { state: &mut state }, name, input, &caller);
            assert!(!out.is_error, "{name}: {}", out.content);
        }
        let ctx = PartContext::new(&state.doc).expect("the part is proved");
        let mut lengths: Vec<f64> = feature_dimensions(&ctx)
            .into_iter()
            .filter_map(|d| match d.measure {
                ModelMeasure::Distance { axis, from, to, .. } => Some((to - from).dot(axis).abs()),
                _ => None,
            })
            .collect();
        lengths.sort_by(f64::total_cmp);
        assert_eq!(lengths, [20.0, 60.0, 100.0]);
    }

    fn distances(doc: &Document) -> Vec<f64> {
        let ctx = PartContext::new(doc).expect("the part is proved");
        let mut lengths: Vec<f64> = feature_dimensions(&ctx)
            .into_iter()
            .filter_map(|d| match d.measure {
                ModelMeasure::Distance { axis, from, to, .. } => {
                    Some(((to - from).dot(axis).abs() * 1e6).round() / 1e6)
                }
                _ => None,
            })
            .collect();
        lengths.sort_by(f64::total_cmp);
        lengths
    }

    #[test]
    fn model_items_take_distances_to_a_line_and_the_sketches_of_every_feature() {
        use crate::app_tools::AppTools;
        use crate::document::Command;
        use crate::sketch::{ConstraintKind, EntityKind, P2, PointRef, Sketch};
        use soliddraft_assistant::Caller;
        use soliddraft_assistant::tools::call_checked;

        let mut state = crate::state::AppState::new(crate::startup::new_document());
        let tool = |state: &mut crate::state::AppState, name: &str, input: serde_json::Value| {
            let caller = Caller::Mcp { client: "test".into() };
            let out = call_checked(&mut AppTools { state }, name, input, &caller);
            assert!(!out.is_error, "{name}: {}", out.content);
        };
        // A turned ring: its sketch is read though no extrusion uses it.
        let meridian = serde_json::json!({ "shape": "rectangle", "center": [20, 0, 0], "width": 10, "height": 30 });
        tool(&mut state, "sketch", serde_json::json!({ "plane": "front", "shapes": [meridian] }));
        let turn = serde_json::json!({
            "sketch": "Sketch1", "axis_origin": [0, 0, 0], "axis_direction": [0, 0, 1], "angle_deg": 360
        });
        tool(&mut state, "revolve", turn);
        assert_eq!(distances(&state.doc), [10.0, 30.0]);

        // A leg's thickness, as Smart Dimension sets it from a point to a line.
        let mut sketch = Sketch::new();
        let base = sketch.add(EntityKind::Line { a: P2::new(0.0, 0.0), b: P2::new(40.0, 0.0) }, false);
        let end = sketch.add(EntityKind::Line { a: P2::new(40.0, 7.0), b: P2::new(0.0, 7.0) }, false);
        let (point, label) = (PointRef::new(end, 0), P2::new(45.0, 4.0));
        sketch.constrain(ConstraintKind::PointLineDistance { point, line: base, value: 7.0, label });
        let plane = crate::document::SketchPlane::Reference { plane: crate::document::PlaneKind::Top, offset: 0.0 };
        state.doc.apply(Command::AddSketch { plane }).unwrap();
        let id = state.doc.features.last().unwrap().id;
        state.doc.apply(Command::EditSketch { id, sketch }).unwrap();
        let drawn = sketch_distances(&state.doc, id);
        assert_eq!(drawn.len(), 1, "{drawn:?}");
        let ModelMeasure::Distance { axis, from, to, .. } = &drawn[0].measure else { panic!("{drawn:?}") };
        assert!(((*to - *from).dot(*axis).abs() - 7.0).abs() < 1e-6, "{drawn:?}");
    }
}
