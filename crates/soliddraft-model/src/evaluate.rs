//! Feature evaluation and rebuild scheduling.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use soliddraft_kernel_api::{
    Aabb, BodyId, BooleanOp, Draft, EdgeId, Extrude, ExtrudeLimit, FaceEdit, FaceId, FaceInfo, FacePoint, FaceRole,
    FaceSupport, FilletStyle, Gyroid, HistoryRecord, Hole, HoleDepth, HoleHead, HolePlacement, HoleTip, ImportFormat,
    ImportOptions, ImportRoute, ImportStepRequest, ImportStepResult, ImportedBody, KernelError, KernelResult, Lattice,
    Mirror, OpResult, OpTag, Origin, PatternLayout, Plane, Point2, Profile, ShapeEdit, Topology, Vec3, as_meant,
    cannot, drawing::Curve3, scan::ScanDeviation,
};

use crate::derived::{self, Sources};
use crate::feature::{
    BlendFeature, Contour, DirectFaceFeature, DirectFaceOperation, DraftFeature, EndCondition, ExtrudeFeature,
    ExtrudeOp, ExtrudeStart, Feature, FeatureId, FeatureKind, GyroidFeature, HoleFeature, ImportStepFeature,
    LatticeFeature, MirrorFeature, PatternFeature, PatternSpec, PlaneRef, ProfileSource, PullRef, RevolveFeature,
    SketchFeature, SketchPlane,
};
use crate::import_record::{ImportNote, Imported, Measured, Reading};
use crate::rebuild::BuildCache;
use crate::reference::{self, Before, Generator, NamedFace, Names, ReferenceSlot, RepairNeeded, RepairReason, View};
use soliddraft_sketch::{EntityId, Region};

use crate::document::{AT_LIMIT_FACE, AT_START_FACE, BuiltSketch, Document, FeatureStatus};

/// How far one direction of an extrusion goes.
#[derive(Clone, Debug)]
enum Extent {
    /// A length along the direction.
    Length(f64),
    /// To a face the kernel finds on a body: the extrusion's own, or the other body the
    /// limit face lies on.
    Limit(ExtrudeLimit, BodyId),
}

/// Where a hole drilled to a curved or tilted surface ends.
#[derive(Clone, Copy, Debug)]
enum HoleLimit {
    /// Where each hole's sweep first meets this face of the body.
    Face(FaceId),
    /// On a plane, keeping the side `toward` points to, where the holes start.
    Plane {
        /// A point on the plane.
        origin: Vec3,
        /// The plane's unit normal, toward the holes' start.
        toward: Vec3,
    },
}

/// A stepped hole ends only on a plane square to it.
fn stepped_on_a_slope() -> String {
    cannot("A stepped hole cannot end on a curved or tilted face", "give it a depth or end it on a flat face")
}

/// A hole up to the next face has one plain diameter.
fn next_needs_plain_hole() -> String {
    cannot(
        "A hole with a counterbore, a countersink or a drill point cannot go up to the next face",
        "give it a depth or use Through all",
    )
}

/// Which caps of one sweep of an extrusion keep their names.
#[derive(Clone, Copy, Debug)]
enum Caps {
    /// The only sweep: both caps.
    Both,
    /// The first of two sweeps from the start: its far cap only.
    End,
    /// The second of two sweeps from the start: its far cap, named the start cap.
    Second,
}

/// How far from parallel a start plane may be, as the sine of the angle between normals.
const PARALLEL: f64 = 1e-9;

/// Why an extrusion from a curved face cannot stop at a face or the next face: a sweep
/// from a curved start ends only at that face moved along the direction.
const CURVED_START_LIMIT: &str = "Up to next and Up to face cannot start on a curved face, so choose Blind or \
     Through all.";

/// Why an extrusion from a tilted start cannot end at a face that crosses the start.
const LIMIT_CROSSES_START: &str = "the face the extrusion ends at crosses the start, so part of the profile \
     would begin past that face and not be extruded. Choose a face that lies beyond the whole start, or a \
     start parallel to the sketch";

/// Why an extrusion cannot start on a plane that holds its direction.
const START_HOLDS_DIRECTION: &str =
    "the start plane contains the extrusion direction, so the extrusion would never leave it";

/// One feature's rebuild result.
#[derive(Clone, Debug)]
pub(crate) struct Built {
    /// Body membership of this retained build, including while definitions are dirty.
    pub body_key: u32,
    pub consumed_tool: Option<u32>,
    pub status: FeatureStatus,
    /// The part body after this feature.
    pub output: Option<BodyId>,
    /// The body this feature made. The rebuild cache owns it and releases it.
    pub owned: Option<BodyId>,
    /// The names of the faces this feature generated, with the origins they stand for.
    pub names: Names,
    pub sketch: Option<BuiltSketch>,
    pub plane: Option<Plane>,
    /// Which kept build this is, so a feature that reads it can key on it. Zero for a
    /// result the cache does not keep.
    pub version: u64,
    /// Work used for the retained build, also retained across cache reuse.
    pub work_used: Option<u64>,
    /// The build ran out of the work it was given, so the same feature may still build
    /// where a longer build is allowed.
    pub unfinished: bool,
    /// The formed sheet as a base or edge flange leaves it.
    pub sheet: Option<Arc<crate::sheet_metal::Sheet>>,
    pub import_record: Option<Imported>,
}

impl Built {
    fn in_body(mut self, feature: &Feature) -> Self {
        self.body_key = feature.body;
        self.consumed_tool = match feature.kind {
            FeatureKind::Combine { tool, .. } if self.status.is_ok() => Some(tool),
            _ => None,
        };
        self
    }

    pub(crate) fn pass(status: FeatureStatus, current: Option<BodyId>) -> Built {
        Built {
            body_key: 0,
            consumed_tool: None,
            status,
            output: current,
            owned: None,
            names: Names::default(),
            sketch: None,
            plane: None,
            version: 0,
            work_used: None,
            unfinished: false,
            sheet: None,
            import_record: None,
        }
    }

    pub(crate) fn failed(current: Option<BodyId>, message: impl Into<String>) -> Built {
        Built::pass(FeatureStatus::Failed(message.into()), current)
    }
}

/// Marks a failed join or cut of a sweep that stopped on a chosen face with
/// [`AT_LIMIT_FACE`], or started on a curved face with [`AT_START_FACE`]: the sweep built,
/// and only combining it with the body failed.
fn along_face(error: KernelError, reach: &Extent, curved_start: bool) -> KernelError {
    match (error, reach) {
        (KernelError::Failed { op, code, message }, Extent::Limit(ExtrudeLimit::UpToFace { .. }, _)) => {
            KernelError::Failed { op, code, message: format!("{message}{AT_LIMIT_FACE}") }
        }
        (KernelError::Failed { op, code, message }, _) if curved_start => {
            KernelError::Failed { op, code, message: format!("{message}{AT_START_FACE}") }
        }
        (error, _) => error,
    }
}

pub(crate) fn feature_error(error: KernelError) -> String {
    error.to_string()
}

impl Document {
    /// A copy of the part that shares this one's feature builds and bodies, so the copy
    /// builds only what changes in it. It has the same id, features and settings, and
    /// an empty undo history, as a part reopened from its file has. For dry runs, such
    /// as an assistant proposal tried before it is applied.
    pub fn fork(&self) -> Document {
        Document {
            id: self.id,
            name: self.name.clone(),
            features: self.features.clone(),
            values: self.values.clone(),
            observations: self.observations.clone(),
            configurations: self.configurations.clone(),
            properties: self.properties.clone(),
            table_edits: self.table_edits,
            datum_names: self.datum_names.clone(),
            rollback: self.rollback,
            held_rollback: self.held_rollback,
            next_id: self.next_id,
            next_body: self.next_body,
            materials: self.materials.clone(),
            pmi: self.pmi.clone(),
            opposite_of: self.opposite_of.clone(),
            stated_revision: self.stated_revision.clone(),
            called: self.called.clone(),
            readings: self.readings.clone(),
            settings: self.settings.clone(),
            view: self.view.clone(),
            kernel: self.kernel.clone(),
            built: self.built.clone(),
            dirty: self.dirty,
            cache: self.cache.clone(),
            as_opened: self.as_opened,
            undo: Vec::new(),
            redo: Vec::new(),
            cleared_redo: None,
            steps_back: self.steps_back,
            log: Vec::new(),
            last_solve: None,
            journal: None,
            script: self.script.clone(),
            planned: self.planned.clone(),
        }
    }

    /// Reuses a fork's successful builds on this kernel without changing the document.
    /// Exact input keys decide reuse even if the document changed after the dry run. The next
    /// rebuild trims them to the budget, once it has taken those it uses: a body larger than the
    /// budget would otherwise be let go here and built again.
    pub fn reuse_builds_from(&mut self, source: &Document) {
        // Exact input keys decide, whichever part the build was made in.
        if Arc::ptr_eq(&self.kernel, &source.kernel) {
            self.cache.import(&source.cache);
        }
    }

    /// Adopts a completed fork of the current definitions without evaluating them again.
    /// The caller must also reject completions for an obsolete application revision.
    /// History, identity and authored settings stay on this document. Imported bodies
    /// become live before trimming, so a small budget cannot evict them during adoption.
    pub fn rebuild_reusing(&mut self, source: &Document) -> Result<(), String> {
        if self.id != source.id || !Arc::ptr_eq(&self.kernel, &source.kernel) {
            return Err("the completed build belongs to another part".into());
        }
        if source.is_dirty() {
            return Err("the completed build still has unbuilt definitions".into());
        }
        // The source wrote where its rebuild placed projected curves; this part has yet to.
        let definition = |d: &Document| {
            crate::exact::bytes(&(crate::sketch_links::without_positions(&d.features).as_ref(), d.rollback))
        };
        let mine = definition(self);
        if mine.is_none() || mine != definition(source) {
            return Err("the completed build does not match the current feature definitions".into());
        }
        let versions = self.cache.import(&source.cache);
        if source.built.iter().any(|built| built.version != 0 && !versions.contains_key(&built.version)) {
            self.cache.trim(&self.built);
            return Err("the completed build does not share this document's retained inputs".into());
        }
        let journal = self.journal_command(|| serde_json::json!({"op":"rebuild"}));
        journal.finish({
            self.built = source
                .built
                .iter()
                .map(|built| {
                    let mut built = built.clone();
                    if built.version != 0 {
                        built.version = versions[&built.version];
                    }
                    built
                })
                .collect();
            self.readings.adopt(&source.readings);
            self.dirty = self.built.len();
            self.settle_links(Self::rebuild_inner);
            self.cache.trim(&self.built);
            self.refresh_tracked();
            Ok(())
        })
    }

    /// True while the document keeps `body`: a feature build it holds made it. A body
    /// no document keeps is released and does not come back.
    pub fn keeps(&self, body: BodyId) -> bool {
        self.cache.holds(body)
    }

    /// The bytes the kept feature builds retain, and the budget they are trimmed to.
    pub fn rebuild_cache_usage(&self) -> (u64, u64) {
        (self.cache.retained(), self.cache.budget())
    }

    /// Sets how many bytes of feature builds the document keeps for reuse. The builds of
    /// the current tree are always kept. A smaller budget applies at once.
    pub fn set_rebuild_budget(&mut self, bytes: u64) {
        self.cache.set_budget(bytes);
        self.cache.trim(&self.built);
    }

    /// True when the current definitions have not been rebuilt.
    pub fn is_dirty(&self) -> bool {
        self.dirty < self.features.len() || self.built.len() != self.features.len()
    }

    /// Whether a feature still to build is one that makes or changes a body.
    pub fn owes_a_body(&self) -> bool {
        let flat = |f: &Feature| matches!(f.kind, FeatureKind::Sketch(_)) || f.kind.is_plane();
        self.is_dirty() && !self.features[self.dirty.min(self.features.len())..].iter().all(flat)
    }

    /// Rebuilds from the first stale feature to the end of the tree, reusing every
    /// feature build whose exact inputs the cache holds.
    pub fn rebuild(&mut self) {
        let journal = self.journal_command(|| serde_json::json!({"op":"rebuild"}));
        let _ = journal.finish({
            self.rebuild_inner();
            self.settle_links(Self::rebuild_inner);
            self.refresh_tracked();
            Ok::<_, String>(())
        });
    }

    fn rebuild_inner(&mut self) {
        let start = self.dirty.min(self.built.len());
        // The cache keeps these bodies alive until the rebuild finishes.
        let retained: Vec<_> =
            self.built.drain(start..).map(|built| built.owned.map(|body| (built.body_key, body))).collect();
        let active = self.active_count();
        let mut cache = std::mem::take(&mut self.cache);

        for i in start..self.features.len() {
            let f = self.features[i].clone();
            let current = self.body_at(f.body, i);
            let mut built = if i >= active {
                Built::pass(FeatureStatus::RolledBack, current)
            } else if f.suppressed {
                Built::pass(FeatureStatus::Suppressed, current)
            } else {
                let source =
                    retained.get(i - start).copied().flatten().and_then(|(key, body)| (key == f.body).then_some(body));
                self.build_or_keep(&f, current, &mut cache, None, source)
            }
            .in_body(&f);
            self.settle_reading(&f, &mut built);
            self.built.push(built);
        }
        cache.trim(&self.built);
        self.cache = cache;
        self.dirty = self.built.len();
    }

    /// Marks every feature from `index` down as stale.
    pub(crate) fn touch(&mut self, index: usize) {
        self.dirty = self.dirty.min(index);
        self.stale_tracked("the part is still building");
    }

    /// Marks the first feature whose build ran out of work, and all below it, as still to
    /// build, for a caller that can build them where the user can stop it. An edit made
    /// there has no work limit, so a part saved after one can hold a feature that a plain
    /// rebuild cannot finish. True when there was one.
    pub fn defer_unfinished(&mut self) -> bool {
        let Some(index) = self.built.iter().position(|built| built.unfinished) else { return false };
        self.touch(index);
        true
    }

    pub(crate) fn is_unfinished(&self, id: crate::FeatureId) -> bool {
        self.built_index(id).is_some_and(|i| self.built[i].unfinished)
    }

    /// Refreshes name-dependent checks without retrying refused geometry or dirtying proof.
    pub(crate) fn refresh_names(&mut self) {
        let mut cache = std::mem::take(&mut self.cache);
        for i in 0..self.dirty.min(self.built.len()) {
            if i < self.active_count() && !self.features[i].suppressed {
                let current = self.body_at(self.features[i].body, i);
                self.built[i] = self.build_or_keep(&self.features[i], current, &mut cache, Some(&self.built[i]), None);
            }
        }
        self.cache = cache;
        self.refresh_tracked();
    }

    /// A feature's build: the kept one when the cache has its exact inputs, else a new
    /// one, kept. Checks whose messages name another feature run every time and are not
    /// kept, so a rename shows in them without building anything.
    fn build_or_keep(
        &self,
        f: &Feature,
        current: Option<BodyId>,
        cache: &mut BuildCache,
        kept: Option<&Built>,
        source: Option<BodyId>,
    ) -> Built {
        let mut reads = match self.resolve_reads(f, current) {
            Ok(reads) => reads,
            Err(stopped) => return *stopped,
        };
        if let Some(kept) = kept {
            return kept.clone();
        }
        let versions = std::mem::take(&mut reads.versions);
        let mut key = cache.key(f, current, versions.clone());
        if let Some(built) = cache.get(&key) {
            return built;
        }
        // Read an imported STEP file before the feature's allowance starts, as the import
        // dialog does, so an approximate part that opened once opens again.
        if let FeatureKind::ImportStep(import) = &f.kind
            && import.format == ImportFormat::Step
            && self.readings.reading(f.id, &f.kind).is_none_or(|saved| saved.route == ImportRoute::Tolerant)
        {
            // A file that cannot be read says so when the feature builds.
            let _ = self.kernel.read_import(import.format, &self.import_request(f, import, &[]));
        }
        let mut result = None;
        let mut evaluate = || {
            result = Some(match &f.kind {
                // A filled path is a sheet in a body of its own.
                FeatureKind::Shape(soliddraft_kernel_api::ShapeEdit::Fill { path }) => match current {
                    Some(_) => Built::failed(current, "Fill a path in a body of its own"),
                    None => {
                        let result = self.kernel.fill(&OpTag::new(format!("{}.fill", f.id)), path);
                        self.finish(result, current, |_| Vec::new())
                    }
                },
                FeatureKind::Shape(edit) => match current {
                    None => Built::failed(current, "Select a body to edit"),
                    Some(body) => match self.shape_faces(edit, body) {
                        Err(lost) => {
                            let repairs = lost
                                .into_iter()
                                .map(|(i, repair)| RepairNeeded {
                                    slot: ReferenceSlot::Face { index: i as u32 },
                                    ..repair
                                })
                                .collect();
                            Built::pass(FeatureStatus::RepairNeeded(repairs), current)
                        }
                        Ok(edit) => match edit.resolve(|key| reads.tool.filter(|_| key != f.body)) {
                            None => Built::failed(current, "Choose a different body to imprint"),
                            Some(edit) => {
                                let tag = OpTag::new(format!("{}.{}", f.id, edit.kind().name()));
                                let result = self.kernel.edit_shape(&tag, body, edit);
                                // A split names the faces it leaves on its plane or sheet.
                                self.finish(result, current, |r| {
                                    let cut = r.record.face_roles.iter().any(|o| o.role == FaceRole::Cut);
                                    let origin = Origin { tag: r.record.tag.clone(), role: FaceRole::Cut };
                                    cut.then(|| NamedFace::new(origin, Generator::Cut, 0)).into_iter().collect()
                                })
                            }
                        },
                    },
                },
                FeatureKind::Combine { operation, tool } => match (current, reads.tool) {
                    _ if f.body == *tool => Built::failed(current, "Choose two different bodies to combine."),
                    (Some(target), Some(tool)) => {
                        let result = self.kernel.boolean(&OpTag::new(format!("{}.combine", f.id)), *operation, target, tool).map_err(|error| {
                                let message = match error {
                                    KernelError::InvalidInput(message) => message,
                                    KernelError::Unsupported(message) if message == soliddraft_kernel_api::NOTHING_LEFT => "This combine would leave no solid body.".into(),
                                    KernelError::Unsupported(message) => message,
                                    _ => "These bodies cannot be combined with this operation. Check that their boundaries are closed and overlap.".into(),
                                };
                                KernelError::InvalidInput(message)
                            });
                        self.finish(result, current, |_| Vec::new())
                    }
                    _ => Built::failed(current, "Combine needs two available solid bodies."),
                },
                // Only a sketch takes a face of another component (see Command::check_kind);
                // a file that says otherwise builds no plane.
                FeatureKind::ReferencePlane(SketchPlane::Context { .. }) => {
                    Built::failed(current, "a reference plane cannot take its plane from another component")
                }
                FeatureKind::ReferencePlane(p) => match self.sketch_plane_of(p, current) {
                    Ok((plane, _)) => {
                        let mut built = Built::pass(FeatureStatus::Ok, current);
                        built.plane = Some(plane);
                        built
                    }
                    Err(mut built) => {
                        if let FeatureStatus::RepairNeeded(items) = &mut built.status {
                            for item in items {
                                item.slot = ReferenceSlot::Plane;
                            }
                        }
                        *built
                    }
                },
                FeatureKind::Parting(p) => match self.sketch_plane_of(&p.plane, current) {
                    _ if p.problem().is_some() => Built::failed(current, p.problem().unwrap_or_default()),
                    Ok((plane, _)) => {
                        let mut built = Built::pass(FeatureStatus::Ok, current);
                        built.plane = Some(p.tilted(plane));
                        built
                    }
                    Err(mut built) => {
                        if let FeatureStatus::RepairNeeded(items) = &mut built.status {
                            items.iter_mut().for_each(|item| item.slot = ReferenceSlot::Plane);
                        }
                        *built
                    }
                },
                FeatureKind::Rib(r) => self.build_rib(f, r, current),
                FeatureKind::Boss(b) => self.build_boss(f, b, current),
                FeatureKind::Lip(l) => self.build_lip(f, l, current),
                FeatureKind::Snap(s) => self.build_snap(f, s, current),
                FeatureKind::Sketch(s) => self.build_sketch(f, s, current),
                FeatureKind::Extrude(e) => self.build_extrude(f, e, current, reads.start, reads.limits),
                FeatureKind::Revolve(r) => self.build_revolve(f, r, current),
                FeatureKind::Sweep(s) => self.build_profile_tool(f, s.sketch, current, |tag, profile| {
                    self.kernel.guided_sweep(tag, profile, &s.path, s.guide.as_ref(), s.twist_deg)
                }),
                FeatureKind::Loft(l) => self.build_loft(f, l, current),
                FeatureKind::Fillet(b) => self.build_blend(f, b, false, current),
                FeatureKind::Chamfer(b) => self.build_blend(f, b, true, current),
                FeatureKind::Hole(h) => self.build_hole(f, h, current),
                FeatureKind::Thread(t) => self.build_thread(t, current),
                FeatureKind::Slot(s) => self.build_slot(f, s, current),
                FeatureKind::BaseFlange(b) => self.build_base_flange(f, b, current),
                FeatureKind::EdgeFlange(e) => self.build_edge_flange(f, e, current),
                FeatureKind::Pattern(p) => self.build_pattern(f, p, current),
                FeatureKind::Mirror(m) => self.build_mirror(f, m, current),
                FeatureKind::Draft(d) => self.build_draft(f, d, current),
                FeatureKind::DirectFace(d) => self.build_direct_face(f, d, current),
                FeatureKind::Offset(o) => self.build_offset(f, o, current),
                FeatureKind::Thicken(t) => self.build_thicken(f, t, current),
                FeatureKind::Wrap(w) => self.build_wrap(f, w, current),
                FeatureKind::Shell(s) => self.build_shell(f, s, current),
                FeatureKind::ImportStep(i) => self.build_import(f, i, current),
                FeatureKind::Scan(scan) => {
                    if crate::sha256_hex(&scan.source.bytes) != scan.source.sha256 {
                        Built::failed(current, "The saved scan does not match its original file.")
                    } else if let (Some(fit), Some(fingerprint)) = (&scan.fit, scan.fit_fingerprint()) {
                        if current.is_some() {
                            Built::failed(current, "A fitted scan must come before the part's solid features.")
                        } else {
                            let fingerprint = fingerprint.into_boxed_str();
                            self.finish(
                                self.kernel.build_scan_fit(&OpTag::new(format!("{}.scan", f.id)), &scan.source, fit),
                                current,
                                |r| {
                                    r.record
                                        .face_roles
                                        .iter()
                                        .enumerate()
                                        .map(|(i, o)| {
                                            let origin = Origin { tag: r.record.tag.clone(), role: o.role.clone() };
                                            let generator = Generator::Imported { sha256: fingerprint.clone() };
                                            NamedFace::new(origin, generator, i as u32)
                                        })
                                        .collect()
                                },
                            )
                        }
                    } else {
                        match self.kernel.scan_reference(&scan.source) {
                            Ok(_) => Built::pass(FeatureStatus::Ok, current),
                            Err(e) => Built::failed(current, feature_error(e)),
                        }
                    }
                }
                FeatureKind::Lattice(l) => self.build_lattice(f, l, current),
                FeatureKind::Gyroid(g) => self.build_gyroid(f, g, current),
                FeatureKind::Form(form) => self.build_form(f, form, current),
            });
        };
        let work_used = if let Some(source) = source {
            let mut work = None;
            self.kernel
                .with_rebuild_source(source, current, &mut || work = Some(self.kernel.measure_work(&mut evaluate)));
            work.expect("the checkpoint scope runs the build")
        } else {
            self.kernel.measure_work(&mut evaluate)
        };
        let mut built = result.expect("work observation runs the build");
        match work_used {
            Ok(work) => built.work_used = work,
            Err(error) if built.status.is_ok() => {
                if let Some(body) = built.owned {
                    let _ = self.kernel.release(body);
                }
                built = Built { unfinished: true, ..Built::failed(current, feature_error(error)) };
            }
            Err(_) => built.unfinished = true,
        }
        if built.unfinished {
            // Not kept, or a build with more work to spend would be answered with this one.
            return built;
        }
        if let Some(refusal) = self.crossed_bend(f, &built) {
            if let Some(body) = built.owned {
                let _ = self.kernel.release(body);
            }
            built = Built::failed(current, refusal);
        }
        self.measure_import(f, &mut built);
        // Where projected curves land is part of the definition from here on, so the build is
        // kept under that definition: the next rebuild starts from it.
        if let FeatureKind::Sketch(s) = &f.kind
            && let Some(placed) = built.sketch.as_ref().and_then(|b| b.placed.as_ref())
            && placed.entities != s.sketch.entities
        {
            let kind = FeatureKind::Sketch(SketchFeature { plane: s.plane.clone(), sketch: placed.clone() });
            key = cache.key(&Feature { kind, ..f.clone() }, current, versions);
            if let Some(built) = cache.get(&key) {
                return built;
            }
        }
        cache.insert(key, built.in_body(f), &self.kernel)
    }

    /// The built sketch an extrusion sweeps, or the extrusion's result when that sketch
    /// is missing, not built or has no closed region.
    fn profile_input(&self, sketch: FeatureId, current: Option<BodyId>) -> Result<&Built, Box<Built>> {
        self.sketch_input(sketch, current, false)
    }

    /// The built sketch a feature reads, with or without closed regions: a thin
    /// extrusion follows open chains as well (`open`).
    pub(crate) fn sketch_input(
        &self,
        sketch: FeatureId,
        current: Option<BodyId>,
        open: bool,
    ) -> Result<&Built, Box<Built>> {
        let sketch_name = || self.feature(sketch).map(|s| s.name.clone()).unwrap_or_else(|| sketch.to_string());
        let failed = |message: String| Err(Box::new(Built::failed(current, message)));
        let Some(input) = self.built_index(sketch).map(|i| &self.built[i]) else {
            return failed(format!("its sketch {} is missing", sketch_name()));
        };
        let Some(sk) = input.sketch.as_ref() else {
            if input.status.is_ok() {
                return failed(format!("{} is not a sketch", sketch_name()));
            }
            return Err(Box::new(Built::pass(FeatureStatus::Blocked(sketch), current)));
        };
        match &sk.regions {
            _ if open => Ok(input),
            Ok(r) if !r.is_empty() => Ok(input),
            Ok(_) => failed(format!("{} has no closed region", sketch_name())),
            Err(err) => failed(format!("{} has no closed region: {err}", sketch_name())),
        }
    }

    pub(crate) fn sketch_plane_of(
        &self,
        source: &SketchPlane,
        current: Option<BodyId>,
    ) -> Result<(Plane, Option<FaceSupport>), Box<Built>> {
        if !source.offset().is_finite() {
            return Err(Box::new(Built::failed(current, "plane offset must be finite")));
        }
        let plane = match source {
            SketchPlane::Feature { feature, offset } => {
                let plane = self.reference_plane(*feature).ok_or_else(|| {
                    Box::new(Built::pass(
                        FeatureStatus::RepairNeeded(vec![self.missing_plane(*feature, ReferenceSlot::SketchPlane)]),
                        current,
                    ))
                })?;
                (plane.with_origin(plane.origin + plane.normal * *offset), None)
            }
            SketchPlane::Datum { datum, offset } => {
                let p = datum.plane();
                (p.with_origin(p.origin + p.normal * *offset), None)
            }
            SketchPlane::Context { context, offset } => {
                let p = context.plane().map_err(|why| {
                    Box::new(Built::failed(
                        current,
                        format!("the plane taken from {} is unusable: {why}", context.label()),
                    ))
                })?;
                (p.with_origin(p.origin + p.normal * *offset), None)
            }
            SketchPlane::Face { face } | SketchPlane::FaceOffset { face, .. } => {
                let offset = source.offset();
                let repair = |reason, message: String, candidates| {
                    let r = RepairNeeded { slot: ReferenceSlot::SketchPlane, reason, message, candidates };
                    Err(Box::new(Built::pass(FeatureStatus::RepairNeeded(vec![r]), current)))
                };
                let source_body = self
                    .feature(face.feature)
                    .and_then(|feature| self.body_at(feature.body, self.built.len()))
                    .or(current);
                let Some(body) = source_body else {
                    return repair(RepairReason::Missing, "there is no part body to sketch on".into(), vec![]);
                };
                // A sketch plane needs no mesh of the body before it unless this cannot answer.
                if let Ok(carriers) = self.kernel.face_carriers(body)
                    && let Some((face, normal, point)) = reference::carrier_plane(face, &carriers, &self.name_map())
                {
                    let p = plane_on_face(normal, point);
                    return Ok((p.with_origin(p.origin + p.normal * offset), Some(FaceSupport { body, face, offset })));
                }
                let t = match self.view_of(body) {
                    Ok(v) => v,
                    Err(e) => return Err(Box::new(Built::failed(current, e.to_string()))),
                };
                let view = View::new(&t);
                let id = match reference::resolve_plane(face, &view, &self.name_map()) {
                    Ok(id) => id,
                    Err(u) => {
                        return Err(Box::new(Built::pass(
                            FeatureStatus::RepairNeeded(vec![u.into_repair(ReferenceSlot::SketchPlane, &view)]),
                            current,
                        )));
                    }
                };
                let info = t.face(id).expect("resolved faces are in the topology");
                let Some(normal) = info.normal else {
                    let detail = "the face is not planar".to_string();
                    return repair(RepairReason::Mismatch { detail: detail.clone() }, detail, vec![]);
                };
                let p = plane_on_face(normal, info.centroid);
                (p.with_origin(p.origin + p.normal * offset), Some(FaceSupport { body, face: id, offset }))
            }
        };
        Ok(plane)
    }

    pub(crate) fn missing_plane(&self, feature: FeatureId, slot: ReferenceSlot) -> RepairNeeded {
        let name = self.feature(feature).map(|f| f.name.as_str()).unwrap_or("the selected plane");
        RepairNeeded {
            slot,
            reason: RepairReason::Missing,
            message: format!("{name} is missing or unavailable; choose a reference plane"),
            candidates: vec![],
        }
    }

    fn build_sketch(&self, f: &Feature, s: &SketchFeature, current: Option<BodyId>) -> Built {
        let (plane, support) = match self.sketch_plane_of(&s.plane, current) {
            Ok(plane) => plane,
            Err(built) => return *built,
        };
        // Curves projected from the part move to where the part is now.
        let (placed, linked) = (!s.sketch.links.is_empty())
            .then(|| self.place_links(&s.sketch, plane, self.index_of(f.id).unwrap_or(self.built.len())))
            .unzip();
        let regions = linked.as_ref().unwrap_or(&s.sketch).regions().map_err(|e| e.to_string());
        Built {
            body_key: 0,
            consumed_tool: None,
            status: FeatureStatus::Ok,
            output: current,
            owned: None,
            names: Names::default(),
            sketch: Some(BuiltSketch {
                plane,
                on_face: support.is_some_and(|s| s.offset == 0.0),
                support,
                regions,
                linked,
                placed,
            }),
            plane: None,
            version: 0,
            work_used: None,
            unfinished: false,
            sheet: None,
            import_record: None,
        }
    }

    fn build_revolve(&self, f: &Feature, r: &RevolveFeature, current: Option<BodyId>) -> Built {
        // A whole turn worked out as 360.00000000000006 degrees is still a whole turn.
        let angle_deg = as_meant(r.angle_deg);
        if !angle_deg.is_finite()
            || angle_deg <= 0.0
            || angle_deg > 360.0
            || !r.axis_origin.iter().chain(&r.axis_direction).all(|v| v.is_finite())
            || r.axis_direction.iter().all(|v| *v == 0.0)
        {
            return Built::failed(current, "revolve needs a finite axis, nonzero direction and angle in (0, 360]");
        }
        self.build_profile_tool(f, r.sketch, current, |tag, profile| {
            self.kernel.revolve(
                tag,
                profile,
                &soliddraft_kernel_api::Revolve {
                    axis_origin: r.axis_origin.into(),
                    axis_direction: r.axis_direction.into(),
                    angle_deg,
                },
            )
        })
    }

    fn build_profile_tool(
        &self,
        f: &Feature,
        sketch: FeatureId,
        current: Option<BodyId>,
        tool: impl Fn(&OpTag, BodyId) -> KernelResult<soliddraft_kernel_api::OpResult>,
    ) -> Built {
        let input = match self.profile_input(sketch, current) {
            Ok(input) => input,
            Err(refused) => return *refused,
        };
        let sk = input.sketch.as_ref().expect("a profile input is a built sketch");
        let regions = match &sk.regions {
            Ok(regions) if !regions.is_empty() => regions,
            _ => return Built::failed(current, "Select a closed sketch region"),
        };
        let chain = matches!(&f.kind, FeatureKind::Sweep(s) if s.path.segments.len() > 1);
        let operation = match &f.kind {
            FeatureKind::Revolve(r) => r.operation,
            _ => ExtrudeOp::Boss,
        };
        let mut mine = None;
        let mut faces = Vec::new();
        let mut run = || -> KernelResult<Option<BodyId>> {
            let k = &self.kernel;
            let mut body = current;
            for (i, region) in regions.iter().enumerate() {
                let tag = |step: &str| OpTag::new(format!("{}.r{i}.{step}", f.id));
                let sheet = k.create_body_from_profile(&tag("profile"), &region.to_profile(sk.plane))?;
                let tool = tool(&tag("sweep"), sheet.body);
                let _ = k.release(sheet.body);
                let tool = tool?;
                for origin in &tool.record.face_roles {
                    let generator = match &origin.role {
                        FaceRole::StartCap => Some(Generator::StartCap),
                        FaceRole::EndCap => Some(Generator::EndCap),
                        FaceRole::Side { loop_index, segment, path } => {
                            // A one-piece path's faces keep the names saved before chains.
                            let path = path.as_deref().filter(|_| chain).map(Box::from);
                            region
                                .entity(*loop_index as usize, *segment as usize)
                                .map(|entity| Generator::Side { entity, path })
                        }
                        FaceRole::Envelope { path } => Some(Generator::PathJoin { path: path.as_str().into() }),
                        _ => None,
                    };
                    if let Some(generator) = generator {
                        faces.push((Origin { tag: tool.record.tag.clone(), role: origin.role.clone() }, generator, i));
                    }
                }
                let next = self.join_tool(operation, body, tool.body, &tag)?;
                if let Some(previous) = mine.replace(next) {
                    let _ = k.release(previous);
                }
                body = Some(next);
            }
            Ok(body)
        };
        match run() {
            Ok(output) => Built {
                body_key: 0,
                consumed_tool: None,
                status: FeatureStatus::Ok,
                output,
                owned: mine,
                names: number(faces).into(),
                sketch: None,
                plane: None,
                version: 0,
                work_used: None,
                unfinished: false,
                sheet: None,
                import_record: None,
            },
            Err(error) => {
                if let Some(body) = mine {
                    let _ = self.kernel.release(body);
                }
                let message = if matches!(f.kind, FeatureKind::Sweep(_)) {
                    match error {
                        soliddraft_kernel_api::KernelError::InvalidInput(message)
                        | soliddraft_kernel_api::KernelError::Unsupported(message) => message,
                        soliddraft_kernel_api::KernelError::Profile(error) => error.to_string(),
                        _ => "This sweep could not be built from this profile and path".into(),
                    }
                } else {
                    feature_error(error)
                };
                Built::failed(current, message)
            }
        }
    }

    fn build_loft(&self, f: &Feature, loft: &crate::LoftFeature, current: Option<BodyId>) -> Built {
        if loft.profiles.len() < 2 {
            return Built::failed(current, "Loft needs at least two profiles in order");
        }
        let mut made = Vec::new();
        let mut names = Vec::new();
        let run = (|| -> KernelResult<OpResult> {
            for (index, source) in loft.profiles.iter().enumerate() {
                let tag = OpTag::new(format!("{}.profile{index}", f.id));
                let profile = match source {
                    crate::LoftProfile::Sketch { feature } => {
                        let input = self.profile_input(*feature, current).map_err(|_| {
                            KernelError::InvalidInput("Each loft sketch needs one closed region".into())
                        })?;
                        let sk = input.sketch.as_ref().expect("profile input");
                        let regions = sk.regions.as_ref().expect("checked profile");
                        if regions.len() != 1 {
                            return Err(KernelError::InvalidInput("Each loft sketch needs one closed region".into()));
                        }
                        self.kernel.create_body_from_profile(&tag, &regions[0].to_profile(sk.plane))?
                    }
                    crate::LoftProfile::Face { face } => {
                        let body = current
                            .ok_or_else(|| KernelError::InvalidInput("Select a planar face of the part".into()))?;
                        let selected = self.resolve_face(face, body).map_err(|_| {
                            KernelError::InvalidInput("A loft face is missing or split. Select it again".into())
                        })?;
                        self.kernel.create_profile_from_face(&tag, body, selected)?
                    }
                };
                made.push(profile.body);
            }
            let tool =
                self.kernel.guided_loft(&OpTag::new(format!("{}.loft", f.id)), &made, loft.shape, &loft.rails)?;
            names = number(
                tool.record
                    .face_roles
                    .iter()
                    .enumerate()
                    .map(|(i, face)| {
                        let generator = match face.role {
                            FaceRole::StartCap => Generator::StartCap,
                            FaceRole::EndCap => Generator::EndCap,
                            _ => Generator::Other,
                        };
                        (Origin { tag: tool.record.tag.clone(), role: face.role.clone() }, generator, i)
                    })
                    .collect(),
            );
            if let Some(body) = current {
                made.push(tool.body);
                self.kernel.boolean(&OpTag::new(format!("{}.union", f.id)), BooleanOp::Union, body, tool.body)
            } else {
                Ok(tool)
            }
        })();
        for body in made {
            let _ = self.kernel.release(body);
        }
        match run {
            Ok(result) => self.finish(Ok(result), current, |_| names),
            Err(error) => Built::failed(
                current,
                match error {
                    KernelError::InvalidInput(message) | KernelError::Unsupported(message) => message,
                    _ => {
                        "Loft could not join these profiles to the part. Try simpler profiles that meet the part".into()
                    }
                },
            ),
        }
    }

    /// Builds an extrusion on `current`. `start` is the other body its start face or vertex
    /// lies on, and `limits` the other bodies its two directions end on, when they lie on
    /// one (see [`crate::inputs`]).
    fn build_extrude(
        &self,
        f: &Feature,
        e: &ExtrudeFeature,
        current: Option<BodyId>,
        start: Option<BodyId>,
        limits: [Option<BodyId>; 2],
    ) -> Built {
        if let Some(angle) = e.options.taper {
            if !angle.is_finite() || angle.abs() >= 90.0 {
                return Built::failed(current, "Choose a taper angle between -90° and 90°");
            }
            // Each direction tapers from the start over a length, set or through all.
            let length = |end: &EndCondition| matches!(end, EndCondition::Blind { .. } | EndCondition::ThroughAll);
            if !length(&e.end) || e.options.direction2.as_ref().is_some_and(|end| !length(end)) {
                return Built::failed(
                    current,
                    cannot("A sharp taper needs a set depth", "choose Blind or Through all, or use Draft instead"),
                );
            }
            if e.options.thin.is_some() {
                return Built::failed(
                    current,
                    cannot("A thin feature cannot take a sharp taper", "turn one of them off"),
                );
            }
        }
        if let Some(angle) = e.options.draft {
            if !(angle.is_finite() && angle != 0.0 && angle.abs() < 90.0) {
                return Built::failed(current, "Choose a draft angle above 0° and below 90°");
            }
            if e.options.taper.is_some() {
                return Built::failed(
                    current,
                    cannot("An extrusion takes either a draft or a sharp taper", "turn one of them off"),
                );
            }
            if e.options.thin.is_some() {
                return Built::failed(current, cannot("A thin feature cannot take a draft", "turn one of them off"));
            }
        }
        let shape_sketch;
        let sk = match &e.profile {
            ProfileSource::Sketch { feature } => match self.sketch_input(*feature, current, e.options.thin.is_some()) {
                Ok(input) => input.sketch.as_ref().expect("a profile input is a built sketch"),
                Err(refused) => return *refused,
            },
            ProfileSource::Shape { datum, shape } => {
                let regions = shape.sketch().and_then(|s| s.regions().map_err(|e| e.to_string()));
                shape_sketch = BuiltSketch {
                    plane: datum.plane(),
                    on_face: false,
                    support: None,
                    regions,
                    linked: None,
                    placed: None,
                };
                &shape_sketch
            }
        };
        // A thin wall follows the sketch's curves, so it needs no closed region.
        let no_regions = Vec::new();
        let regions = match &sk.regions {
            _ if e.options.thin.is_some() => sk.regions.as_ref().unwrap_or(&no_regions),
            Ok(r) if !r.is_empty() => r,
            Ok(_) => return Built::failed(current, "the built-in profile has no closed region"),
            Err(err) => return Built::failed(current, format!("the built-in profile has no closed region: {err}")),
        };
        if e.options.thin.is_none()
            && let ProfileSource::Sketch { feature } = &e.profile
            && let Some(source) = self.placed_sketch(*feature)
            && let Some(message) = source.text_extrusion_notice(regions.len())
        {
            return Built::failed(current, message);
        }
        let sketch_name = || match &e.profile {
            ProfileSource::Sketch { feature } => {
                self.feature(*feature).map_or_else(|| feature.to_string(), |f| f.name.clone())
            }
            ProfileSource::Shape { .. } => "the built-in profile".to_string(),
        };
        // The regions to sweep, each with the names its curves give the faces it makes.
        let tools: Vec<(Region, HashMap<EntityId, Generator>)> = match (&e.options.thin, e.options.contours.is_empty())
        {
            (Some(_), false) => {
                return Built::failed(current, "choose either a thin feature or selected contours, not both");
            }
            (Some(thin), true) => {
                let source = match &e.profile {
                    ProfileSource::Sketch { feature } => self
                        .placed_sketch(*feature)
                        .cloned()
                        .ok_or_else(|| format!("its sketch {} is missing", sketch_name())),
                    ProfileSource::Shape { shape, .. } => shape.sketch(),
                };
                match source.and_then(|s| crate::thin::walls(&s, thin)) {
                    Ok(walls) => walls,
                    Err(message) => return Built::failed(current, message),
                }
            }
            (None, true) => regions.iter().map(|r| (r.clone(), HashMap::new())).collect(),
            (None, false) => {
                let mut chosen = Vec::new();
                for contour in &e.options.contours {
                    match regions.iter().find(|r| Contour::of(r) == *contour) {
                        Some(r) => chosen.push((r.clone(), HashMap::new())),
                        None => {
                            return Built::failed(
                                current,
                                format!(
                                    "a selected contour is no longer in {}; choose the contours again",
                                    sketch_name()
                                ),
                            );
                        }
                    }
                }
                chosen
            }
        };
        let normal = sk.plane.normal;
        let sense = if e.reverse { -1.0 } else { 1.0 };
        let dir = normal * sense;
        // A start plane that is not parallel to the sketch. The extrusion starts on it
        // over the whole profile, and `shift` stays at the sketch plane.
        let mut tilted: Option<Plane> = None;
        // The body the start face or vertex lies on, which may be another body when
        // Merge result is off.
        let start_body = start.or(current);
        // A curved start face: each sweep starts where its lines along the first direction
        // first cross the face, and ends at the face moved along that direction.
        let curved = self.curved_start(e.options.from.as_ref(), start_body);
        // Where the extrusion starts, along the sketch normal from the sketch plane.
        let shift = match &e.options.from {
            None => 0.0,
            Some(ExtrudeStart::Surface { .. }) if curved.is_some() => 0.0,
            Some(ExtrudeStart::Offset { distance, reverse }) => {
                if !(distance.is_finite() && *distance > 0.0 && *distance <= 100_000.0) {
                    return Built::failed(current, "the start offset must be a positive length");
                }
                if *reverse { -distance * sense } else { distance * sense }
            }
            Some(ExtrudeStart::Surface { plane }) => {
                let resolved = match (plane, start_body) {
                    (_, Some(body)) => self.plane_of(plane, body),
                    (PlaneRef::Datum { datum, offset }, None) => {
                        let p = datum.plane();
                        Ok(p.with_origin(p.origin + p.normal * *offset))
                    }
                    (PlaneRef::Feature { feature }, None) => self
                        .reference_plane(*feature)
                        .ok_or_else(|| Box::new(self.missing_plane(*feature, ReferenceSlot::Start))),
                    (PlaneRef::Face { .. }, None) => {
                        return Built::failed(current, "starting on a face needs a body");
                    }
                };
                let p = match resolved {
                    Ok(p) => p,
                    Err(r) => {
                        let r = RepairNeeded { slot: ReferenceSlot::Start, ..*r };
                        return Built::pass(FeatureStatus::RepairNeeded(vec![r]), current);
                    }
                };
                if p.normal.cross(normal).length() > PARALLEL {
                    if p.normal.dot(normal).abs() <= PARALLEL {
                        return Built::failed(current, START_HOLDS_DIRECTION);
                    }
                    tilted = Some(p);
                    0.0
                } else {
                    (p.origin - sk.plane.origin).dot(normal)
                }
            }
            Some(ExtrudeStart::Vertex { vertex }) => {
                let Some(body) = start_body else {
                    return Built::failed(current, "starting at a vertex needs a body");
                };
                let position = self
                    .resolve_vertex(vertex, body)
                    .map_err(|r| RepairNeeded { slot: ReferenceSlot::Start, ..r })
                    .and_then(|v| {
                        self.kernel.shared_topology(body).ok().and_then(|t| t.vertex(v).map(|v| v.position)).ok_or_else(
                            || {
                                kernel_repair(
                                    ReferenceSlot::Start,
                                    KernelError::InvalidInput("the vertex is missing".into()),
                                )
                            },
                        )
                    });
                match position {
                    Ok(p) => (p - sk.plane.origin).dot(normal),
                    Err(r) => return Built::pass(FeatureStatus::RepairNeeded(vec![r]), current),
                }
            }
        };
        if e.options.taper.is_some() && (tilted.is_some() || curved.is_some()) {
            return Built::failed(
                current,
                cannot("A sharp taper cannot start from a tilted or curved face", "start it from the sketch plane"),
            );
        }
        if e.options.draft.is_some() && curved.is_some() {
            return Built::failed(
                current,
                cannot("A draft cannot start from a curved face", "start it from the sketch plane or an offset"),
            );
        }
        let start = sk.plane.with_origin(sk.plane.origin + normal * shift);
        // The box of the body a curved start face lies on: no point of the face lies
        // behind it.
        let start_box = curved.and_then(|(body, _)| self.kernel.shared_topology(body).ok()).map(|t| t.bbox);
        // How far a point lies ahead of the start along a direction.
        let ahead = |point: Vec3, along: Vec3| match (tilted, start_box) {
            (Some(p), _) => (point - p.origin).dot(p.normal) / along.dot(p.normal),
            (None, Some(b)) => {
                let behind = (0..8)
                    .map(|c| {
                        let corner = Vec3::new(
                            if c & 1 == 0 { b.min.x } else { b.max.x },
                            if c & 2 == 0 { b.min.y } else { b.max.y },
                            if c & 4 == 0 { b.min.z } else { b.max.z },
                        );
                        corner.dot(along)
                    })
                    .fold(f64::INFINITY, f64::min);
                point.dot(along) - behind
            }
            (None, None) => (point - start.origin).dot(along),
        };
        // How far each direction goes: a length, or a limit the kernel finds on the body.
        let extent = |end: &EndCondition,
                      along: Vec3,
                      slot: ReferenceSlot,
                      other: Option<BodyId>|
         -> Result<Extent, Box<Built>> {
            let failed = |message: String| Err(Box::new(Built::failed(current, message)));
            match end {
                EndCondition::Blind { depth } if depth.is_finite() && *depth > 0.0 => Ok(Extent::Length(*depth)),
                EndCondition::Blind { depth } => failed(format!("depth must be positive, got {depth}")),
                EndCondition::ThroughAll => {
                    let Some(body) = current else {
                        return failed("through all needs a body to go through".into());
                    };
                    let bbox = match self.kernel.shared_topology(body) {
                        Ok(t) => t.bbox,
                        Err(err) => return failed(feature_error(err)),
                    };
                    let (lo, hi) = (bbox.min, bbox.max);
                    let reach = (0..8)
                        .map(|c| {
                            let corner = Vec3::new(
                                if c & 1 == 0 { lo.x } else { hi.x },
                                if c & 2 == 0 { lo.y } else { hi.y },
                                if c & 4 == 0 { lo.z } else { hi.z },
                            );
                            ahead(corner, along)
                        })
                        .fold(f64::NEG_INFINITY, f64::max);
                    if reach <= 1e-9 {
                        // Nothing lies this way; the other direction may still reach the body.
                        return Ok(Extent::Length(0.0));
                    }
                    Ok(Extent::Length(reach + 1.0 + 0.01 * bbox.diagonal()))
                }
                EndCondition::UpToNext | EndCondition::UpToFace { .. } if curved.is_some() => {
                    failed(CURVED_START_LIMIT.into())
                }
                EndCondition::UpToNext if tilted.is_some() => failed(cannot(
                    "Up to next cannot start on a plane or face that is not parallel to the sketch",
                    "choose Up to face, Blind or Through all",
                )),
                EndCondition::UpToNext => match current {
                    Some(body) => Ok(Extent::Limit(ExtrudeLimit::UpToNext, body)),
                    None => failed("an extrusion up to the next face needs a body".into()),
                },
                EndCondition::UpToFace { face } => {
                    // The face may lie on another body, as when Merge result is off.
                    let Some(body) = other.or(current) else {
                        return failed("an extrusion up to a face needs a body".into());
                    };
                    match self.resolve_face(face, body) {
                        Ok(face) => Ok(Extent::Limit(ExtrudeLimit::UpToFace { face }, body)),
                        Err(r) => {
                            let r = RepairNeeded { slot, ..r };
                            Err(Box::new(Built::pass(FeatureStatus::RepairNeeded(vec![r]), current)))
                        }
                    }
                }
            }
        };
        let first = match extent(&e.end, dir, ReferenceSlot::Limit, limits[0]) {
            Ok(x) => x,
            Err(refused) => return *refused,
        };
        let second =
            match e.options.direction2.as_ref().map(|end| extent(end, -dir, ReferenceSlot::SecondLimit, limits[1])) {
                None => None,
                Some(Ok(x)) => Some(x),
                Some(Err(refused)) => return *refused,
            };
        // Through all that finds no body on its side is refused alone and skipped beside
        // Direction 2.
        let empty = |x: &Extent| matches!(x, Extent::Length(d) if *d <= 0.0);
        if empty(&first) && second.as_ref().is_none_or(empty) {
            return Built::failed(current, "the body lies entirely behind the sketch plane");
        }
        // The sweeps for each region: one from the start, or one through the start when
        // both directions have a length, or one each way when either stops at a limit.
        // Each is (start offset along the normal, direction sense, extent, which names).
        let sweeps: Vec<(f64, f64, Extent, Caps)> = match (&first, &second) {
            (_, None) => vec![(shift, sense, first.clone(), Caps::Both)],
            // From a curved start each direction is its own sweep from the face, and a taper or
            // a draft narrows each direction from the start.
            (Extent::Length(d1), Some(Extent::Length(d2)))
                if curved.is_none() && e.options.taper.is_none() && e.options.draft.is_none() =>
            {
                vec![(shift - d2 * sense, sense, Extent::Length(d1 + d2), Caps::Both)]
            }
            (_, Some(other)) => {
                [(shift, sense, first.clone(), Caps::End), (shift, -sense, other.clone(), Caps::Second)]
                    .into_iter()
                    .filter(|(_, _, x, _)| !empty(x))
                    .collect()
            }
        };
        let mut mine: Option<BodyId> = None;
        let mut faces: Vec<(Origin, Generator, usize)> = Vec::new();
        let mut run = |mine: &mut Option<BodyId>| -> KernelResult<Option<BodyId>> {
            let k = &self.kernel;
            let mut body = current;
            for (i, (region, names)) in tools.iter().enumerate() {
                for (j, (offset, way, reach, caps)) in sweeps.iter().enumerate() {
                    let tag = |step: &str| {
                        if sweeps.len() == 1 {
                            OpTag::new(format!("{}.r{i}.{step}", f.id))
                        } else {
                            OpTag::new(format!("{}.r{i}.d{}.{step}", f.id, j + 1))
                        }
                    };
                    let along = normal * *way;
                    if let Some(p) = tilted {
                        let start = p.with_origin(p.origin + normal * *offset);
                        let (tool, named) =
                            self.tilted_sweep(&tag, region, names, sk.plane, start, along, reach, *caps)?;
                        let tool = match e.options.draft {
                            Some(angle) => {
                                let own = named.iter().map(|(origin, _)| origin.clone()).collect();
                                self.sloped(&tag("draft"), tool, own, &start, along, angle)?
                            }
                            None => tool,
                        };
                        faces.extend(named.into_iter().map(|(origin, generator)| (origin, generator, i)));
                        let next = self
                            .join_tool(e.operation, body, tool, &tag)
                            .map_err(|error| along_face(error, reach, curved.is_some()))?;
                        if let Some(old) = mine.replace(next) {
                            let _ = k.release(old);
                        }
                        body = Some(next);
                        continue;
                    }
                    let plane = sk.plane.with_origin(sk.plane.origin + normal * *offset);
                    let profile = self.on_sheet(f, region.to_profile(plane));
                    let tool = match (reach, sk.support) {
                        (Extent::Length(distance), _) if e.options.taper.is_some() => {
                            let sheet = k.create_body_from_profile(&tag("profile"), &profile)?;
                            let tool =
                                k.extrude_tapered(&tag("sweep"), sheet.body, distance * way, e.options.taper.unwrap());
                            let _ = k.release(sheet.body);
                            tool?
                        }
                        (Extent::Length(distance), _) if curved.is_some() => {
                            let Some((start_body, face)) = curved else { unreachable!("checked by the guard") };
                            // Both directions sweep along the first one from the same crossing
                            // of the face; the second goes a negative distance.
                            let sheet = k.create_body_from_profile(&tag("profile"), &region.to_profile(sk.plane))?;
                            let tool = k.extrude_from(
                                &tag("sweep"),
                                sheet.body,
                                start_body,
                                Some(dir),
                                face,
                                distance * way * sense,
                            );
                            let _ = k.release(sheet.body);
                            tool?
                        }
                        (Extent::Length(distance), Some(support)) => {
                            let support = FaceSupport { offset: support.offset + offset, ..support };
                            k.extrude_on_face(&tag("sweep"), &profile, support, distance * way)?
                        }
                        (Extent::Length(distance), None) => {
                            let sheet = k.create_body_from_profile(&tag("profile"), &profile)?;
                            let tool = k.extrude(
                                &tag("sweep"),
                                sheet.body,
                                &Extrude { distance: *distance, direction: Some(along) },
                            );
                            let _ = k.release(sheet.body);
                            tool?
                        }
                        (Extent::Limit(limit, target), _) => {
                            let sheet = k.create_body_from_profile(&tag("profile"), &profile)?;
                            let tool = k.extrude_to(&tag("sweep"), sheet.body, *target, Some(along), limit);
                            let _ = k.release(sheet.body);
                            tool?
                        }
                    };
                    for o in &tool.record.face_roles {
                        let generator = match (&o.role, caps) {
                            (FaceRole::StartCap, Caps::Both) => Some(Generator::StartCap),
                            (FaceRole::EndCap, Caps::Both | Caps::End) => Some(Generator::EndCap),
                            // The far cap of the second direction is the extrusion's start cap,
                            // as it is when one sweep goes through the start.
                            (FaceRole::EndCap, Caps::Second) => Some(Generator::StartCap),
                            (FaceRole::StartCap, _) => None,
                            (FaceRole::Side { loop_index, segment, .. }, _) => {
                                region.entity(*loop_index as usize, *segment as usize).map(|entity| {
                                    names.get(&entity).cloned().unwrap_or(Generator::Side { entity, path: None })
                                })
                            }
                            _ => None,
                        };
                        if let Some(generator) = generator {
                            faces.push((Origin { tag: tool.record.tag.clone(), role: o.role.clone() }, generator, i));
                        }
                    }
                    // The walls slope before the shape meets the part: the join would swallow
                    // the face they slope from, and split the walls themselves.
                    let shape = match e.options.draft {
                        Some(angle) => {
                            let origin = |role: &FaceRole| Origin { tag: tool.record.tag.clone(), role: role.clone() };
                            let own = tool.record.face_roles.iter().map(|o| origin(&o.role)).collect();
                            self.sloped(&tag("draft"), tool.body, own, &start, along, angle)?
                        }
                        None => tool.body,
                    };
                    let next = self
                        .join_tool(e.operation, body, shape, &tag)
                        .map_err(|error| along_face(error, reach, curved.is_some()))?;
                    if let Some(old) = mine.replace(next) {
                        let _ = k.release(old);
                    }
                    body = Some(next);
                }
            }
            Ok(body)
        };
        match run(&mut mine) {
            Ok(output) => Built {
                body_key: 0,
                consumed_tool: None,
                status: FeatureStatus::Ok,
                output,
                owned: mine,
                names: number(faces).into(),
                sketch: None,
                plane: None,
                version: 0,
                work_used: None,
                unfinished: false,
                sheet: None,
                import_record: None,
            },
            Err(err) => {
                if let Some(body) = mine {
                    let _ = self.kernel.release(body);
                }
                Built::failed(current, feature_error(err))
            }
        }
    }

    fn build_blend(&self, f: &Feature, b: &BlendFeature, chamfer: bool, current: Option<BodyId>) -> Built {
        let what = if chamfer { "chamfer" } else { "fillet" };
        let Some(body) = current else {
            return Built::failed(current, format!("there is no body to {what}"));
        };
        if b.edges.is_empty() {
            return Built::failed(current, format!("the {what} has no edges"));
        }
        let t = match self.view_of(body) {
            Ok(v) => v,
            Err(err) => return Built::failed(current, feature_error(err)),
        };
        let names = self.name_map();
        let view = View::new(&t);
        // Each edge with the place in the feature's list of the reference that picked it: one
        // reference picks several where loops have cut a freeform face since it was made.
        let mut picked: Vec<(EdgeId, usize)> = Vec::new();
        let mut repairs = Vec::new();
        for (i, r) in b.edges.iter().enumerate() {
            match reference::resolve_picked_edges(r, &view, &names) {
                Ok(found) => picked.extend(found.into_iter().map(|id| (id, i))),
                Err(u) => repairs.push(u.into_repair(ReferenceSlot::Edge { index: i as u32 }, &view)),
            }
        }
        if !repairs.is_empty() {
            return Built::pass(FeatureStatus::RepairNeeded(repairs), current);
        }
        for (n, (id, i)) in picked.iter().enumerate() {
            if let Some((_, j)) = picked[..n].iter().find(|(x, _)| x == id) {
                return Built::failed(current, format!("edges {} and {} name the same edge", j + 1, i + 1));
            }
        }
        let ids: Vec<EdgeId> = picked.iter().map(|(id, _)| *id).collect();
        let tag = OpTag::new(format!("{}.blend", f.id));
        let result = if chamfer {
            self.kernel.chamfer_distances(&tag, body, &ids, b.size, b.other_distance)
        } else {
            self.kernel.fillet_with_style(&tag, body, &ids, b.size, b.fillet_style)
        };
        let result = match result {
            Ok(r) => r,
            Err(err) => {
                let message = self.fillet_reaches(&err, body).unwrap_or_else(|| feature_error(err.clone()));
                let message = self.with_what_blocks(message, body, &ids, b, chamfer);
                return Built::failed(current, message);
            }
        };
        let faces = result
            .record
            .face_roles
            .iter()
            .filter_map(|o| match o.role {
                FaceRole::Blend { edge } => picked.iter().find(|(x, _)| *x == edge).map(|&(_, i)| {
                    (
                        Origin { tag: result.record.tag.clone(), role: o.role.clone() },
                        Generator::Blend { edge: i as u32 },
                        0,
                    )
                }),
                // Ranked by where its edges sit in the feature's list, which survives a
                // rebuild where a vertex id may not.
                FaceRole::Corner { vertex } => {
                    let meets = |edge: &EdgeId| t.edge(*edge).is_some_and(|e| e.vertices.contains(&vertex));
                    let mut places: Vec<usize> =
                        picked.iter().filter(|(edge, _)| meets(edge)).map(|&(_, i)| i).collect();
                    places.dedup();
                    let rank = places.into_iter().fold(0, |rank, i| rank * (b.edges.len() + 1) + i + 1);
                    Some((Origin { tag: result.record.tag.clone(), role: o.role.clone() }, Generator::Other, rank))
                }
                _ => None,
            })
            .collect();
        Built {
            body_key: 0,
            consumed_tool: None,
            status: FeatureStatus::Ok,
            output: Some(result.body),
            owned: Some(result.body),
            names: number(faces).into(),
            sketch: None,
            plane: None,
            version: 0,
            work_used: None,
            unfinished: false,
            sheet: None,
            import_record: None,
        }
    }

    /// The body and face an extrusion starts on when its From face is curved.
    fn curved_start(&self, from: Option<&ExtrudeStart>, body: Option<BodyId>) -> Option<(BodyId, FaceId)> {
        let (Some(ExtrudeStart::Surface { plane: PlaneRef::Face { face } }), Some(body)) = (from, body) else {
            return None;
        };
        let id = self.resolve_face(face, body).ok()?;
        let curved = self.kernel.shared_topology(body).ok()?.face(id).is_some_and(|f| f.normal.is_none());
        curved.then_some((body, id))
    }

    /// Joins an extrusion's or a revolve's tool to `body` or cuts it away, or makes it the body when
    /// there is none yet. Releases the tool.
    fn join_tool(
        &self,
        operation: ExtrudeOp,
        body: Option<BodyId>,
        tool: BodyId,
        tag: &dyn Fn(&str) -> OpTag,
    ) -> KernelResult<BodyId> {
        let k = &self.kernel;
        match (operation, body) {
            (ExtrudeOp::Boss, None) => Ok(tool),
            (ExtrudeOp::Cut, None) => {
                let _ = k.release(tool);
                Err(KernelError::InvalidInput("there is no body to cut".into()))
            }
            (op, Some(b)) => {
                let (kind, step) =
                    if op == ExtrudeOp::Boss { (BooleanOp::Union, "union") } else { (BooleanOp::Subtract, "cut") };
                let joined = k.boolean(&tag(step), kind, b, tool);
                let _ = k.release(tool);
                Ok(joined?.body)
            }
        }
    }

    /// The body `tool`, whose faces are `named`, with its sides turned by `angle` degrees about
    /// where they meet `start`: a positive angle narrows it along `along`. It takes the place of
    /// `tool`. One whose sides meet before its end is refused: it would stop short of the depth.
    fn sloped(
        &self,
        tag: &OpTag,
        tool: BodyId,
        named: Vec<Origin>,
        start: &Plane,
        along: Vec3,
        angle: f64,
    ) -> KernelResult<BodyId> {
        let k = &self.kernel;
        let params =
            Draft { pull: along, neutral_origin: start.origin, neutral_normal: start.normal, angle_deg: angle };
        let of = |body: BodyId, role: fn(&FaceRole) -> bool| -> KernelResult<Vec<FaceId>> {
            let t = k.shared_topology(body)?;
            let is = |o: &Origin| role(&o.role) && named.contains(o);
            Ok(t.faces.iter().filter(|face| face.origins.iter().any(is)).map(|face| face.id).collect())
        };
        let drafted = of(tool, |role| matches!(role, FaceRole::Side { .. }))
            .and_then(|sides| Ok(k.draft(tag, tool, &sides, &params)?.body));
        let _ = k.release(tool);
        let closed = || {
            KernelError::InvalidInput(
                "The draft closes the shape before its end. Use a smaller angle or a shorter depth".into(),
            )
        };
        let body = drafted.map_err(|error| match error {
            KernelError::Unsupported(why) if why == soliddraft_kernel_api::NOTHING_LEFT => closed(),
            error => error,
        })?;
        match of(body, |role| matches!(role, FaceRole::EndCap)) {
            Ok(ends) if !ends.is_empty() => Ok(body),
            found => {
                let _ = k.release(body);
                Err(found.err().unwrap_or_else(closed))
            }
        }
    }

    /// One sweep of an extrusion that starts on `start`, a plane not parallel to its
    /// sketch: a prism of the region along `along`, clipped by a slab, a rectangle on
    /// the start plane swept the same way as far as `reach` says. Returns the tool
    /// and the names of its faces.
    #[allow(clippy::too_many_arguments)]
    fn tilted_sweep(
        &self,
        tag: &dyn Fn(&str) -> OpTag,
        region: &Region,
        names: &HashMap<EntityId, Generator>,
        sketch: Plane,
        start: Plane,
        along: Vec3,
        reach: &Extent,
        caps: Caps,
    ) -> KernelResult<(BodyId, Vec<(Origin, Generator)>)> {
        let k = &self.kernel;
        let Some(span) = crate::tilted_start::span(&region.to_profile(sketch), &start, along) else {
            return Err(KernelError::InvalidInput(START_HOLDS_DIRECTION.into()));
        };
        if let Extent::Limit(ExtrudeLimit::UpToFace { face }, body) = reach
            && !self.limit_clears_start(*body, *face, &region.to_profile(sketch), &start, along, &span)?
        {
            return Err(KernelError::InvalidInput(LIMIT_CROSSES_START.into()));
        }
        let margin = crate::tilted_start::margin(&span);
        // How far the slab goes from the start: the length, or past the body for a limit.
        let length = match reach {
            Extent::Length(d) => *d,
            Extent::Limit(_, body) => {
                let bbox = k.shared_topology(*body)?.bbox;
                let (lo, hi) = (bbox.min, bbox.max);
                let rate = along.dot(start.normal);
                let past = (0..8)
                    .map(|c| {
                        let corner = Vec3::new(
                            if c & 1 == 0 { lo.x } else { hi.x },
                            if c & 2 == 0 { lo.y } else { hi.y },
                            if c & 4 == 0 { lo.z } else { hi.z },
                        );
                        (corner - start.origin).dot(start.normal) / rate
                    })
                    .fold(f64::NEG_INFINITY, f64::max);
                past.max(span.far - span.near) + margin + 0.01 * bbox.diagonal()
            }
        };
        if !(length.is_finite() && length > 0.0) {
            return Err(KernelError::InvalidInput("the body lies entirely behind the start plane".into()));
        }
        // The prism starts behind the nearest point of the start plane over the profile.
        let base = sketch.with_origin(sketch.origin + along * (span.near - margin));
        let sheet = k.create_body_from_profile(&tag("profile"), &region.to_profile(base))?;
        let prism = match reach {
            Extent::Length(d) => k.extrude(
                &tag("sweep"),
                sheet.body,
                &Extrude { distance: span.far - span.near + d + 2.0 * margin, direction: Some(along) },
            ),
            Extent::Limit(limit, body) => k.extrude_to(&tag("sweep"), sheet.body, *body, Some(along), limit),
        };
        let _ = k.release(sheet.body);
        let prism = prism?;
        let rectangle = Profile::rectangle(span.slab, Point2::new(0.0, 0.0), span.width, span.height);
        let slab = k.create_body_from_profile(&tag("start"), &rectangle).and_then(|sheet| {
            let slab = k.extrude(&tag("slab"), sheet.body, &Extrude { distance: length, direction: Some(along) });
            let _ = k.release(sheet.body);
            slab
        });
        let slab = match slab {
            Ok(slab) => slab,
            Err(err) => {
                let _ = k.release(prism.body);
                return Err(err);
            }
        };
        let clipped = k.boolean(&tag("clip"), BooleanOp::Intersect, prism.body, slab.body);
        let _ = k.release(prism.body);
        let _ = k.release(slab.body);
        let clipped = clipped?;
        // The sides come from the prism. The start cap is the slab's near face; the end
        // cap is the slab's far face, or the prism's for a limit.
        let limited = matches!(reach, Extent::Limit(..));
        let mut named = Vec::new();
        for o in &prism.record.face_roles {
            let generator = match (&o.role, caps) {
                (FaceRole::Side { loop_index, segment, .. }, _) => region
                    .entity(*loop_index as usize, *segment as usize)
                    .map(|entity| names.get(&entity).cloned().unwrap_or(Generator::Side { entity, path: None })),
                (FaceRole::EndCap, Caps::Both | Caps::End) if limited => Some(Generator::EndCap),
                (FaceRole::EndCap, Caps::Second) if limited => Some(Generator::StartCap),
                _ => None,
            };
            if let Some(generator) = generator {
                named.push((Origin { tag: prism.record.tag.clone(), role: o.role.clone() }, generator));
            }
        }
        for o in &slab.record.face_roles {
            let generator = match (&o.role, caps) {
                (FaceRole::StartCap, Caps::Both) => Some(Generator::StartCap),
                (FaceRole::EndCap, Caps::Both | Caps::End) if !limited => Some(Generator::EndCap),
                (FaceRole::EndCap, Caps::Second) if !limited => Some(Generator::StartCap),
                _ => None,
            };
            if let Some(generator) = generator {
                named.push((Origin { tag: slab.record.tag.clone(), role: o.role.clone() }, generator));
            }
        }
        Ok((clipped.body, named))
    }

    /// Whether the face an extrusion ends at lies ahead of a tilted start over the whole
    /// profile, so the sweep from every point of the start reaches it. A planar face is
    /// checked at the corners of the profile's bounding box, where the gap between the
    /// two planes is least. A curved face must lie wholly beyond the start's farthest
    /// point. A face parallel to the direction is left to the kernel to refuse.
    fn limit_clears_start(
        &self,
        body: BodyId,
        face: FaceId,
        profile: &Profile,
        start: &Plane,
        along: Vec3,
        span: &crate::tilted_start::Span,
    ) -> KernelResult<bool> {
        let t = self.kernel.shared_topology(body)?;
        let Some(limit) = t.face(face) else {
            return Err(KernelError::InvalidInput("the face the extrusion ends at is missing".into()));
        };
        let Some((lo, hi)) = crate::tilted_start::bounds(profile) else {
            return Ok(false);
        };
        let corners = [(lo.u, lo.v), (hi.u, lo.v), (lo.u, hi.v), (hi.u, hi.v)]
            .map(|(u, v)| profile.plane.to_world(Point2::new(u, v)));
        // How far along the direction a point of the sketch plane meets a plane.
        let reach = |on: Vec3, normal: Vec3, from: Vec3| (on - from).dot(normal) / along.dot(normal);
        match limit.normal {
            Some(n) if along.dot(n).abs() > PARALLEL => {
                Ok(corners.iter().all(|c| reach(limit.centroid, n, *c) > reach(start.origin, start.normal, *c)))
            }
            Some(_) => Ok(true),
            None => {
                let (lo, hi) = (limit.bbox.min, limit.bbox.max);
                let nearest = (0..8)
                    .map(|c| {
                        let corner = Vec3::new(
                            if c & 1 == 0 { lo.x } else { hi.x },
                            if c & 2 == 0 { lo.y } else { hi.y },
                            if c & 4 == 0 { lo.z } else { hi.z },
                        );
                        (corner - profile.plane.origin).dot(along)
                    })
                    .fold(f64::INFINITY, f64::min);
                Ok(nearest > span.far)
            }
        }
    }

    /// Resolves a feature's plane: a reference plane, or a planar face of `body` with
    /// its outward normal.
    pub fn plane_of(&self, r: &PlaneRef, body: BodyId) -> Result<Plane, Box<RepairNeeded>> {
        match r {
            PlaneRef::Feature { feature } => self
                .reference_plane(*feature)
                .ok_or_else(|| Box::new(self.missing_plane(*feature, ReferenceSlot::Plane))),
            PlaneRef::Datum { datum, offset } => {
                let p = datum.plane();
                Ok(p.with_origin(p.origin + p.normal * *offset))
            }
            PlaneRef::Face { face } => {
                let id = self
                    .resolve_plane_face(face, body)
                    .map_err(|r| Box::new(RepairNeeded { slot: ReferenceSlot::Plane, ..r }))?;
                let info = self.kernel.shared_topology(body).ok().and_then(|t| t.face(id).cloned());
                match info.and_then(|f| f.normal.map(|n| (n, f.centroid))) {
                    Some((normal, centroid)) => Ok(plane_on_face(normal, centroid)),
                    None => {
                        let detail = "the face is not planar".to_string();
                        Err(Box::new(RepairNeeded {
                            slot: ReferenceSlot::Plane,
                            reason: RepairReason::Mismatch { detail: detail.clone() },
                            message: detail,
                            candidates: vec![],
                        }))
                    }
                }
            }
        }
    }

    /// Resolves a draft's pull direction: an origin axis, a straight edge's direction or
    /// a circular edge's axis, or a planar face's outward normal.
    pub fn pull_of(&self, r: &PullRef, body: BodyId) -> Result<Vec3, Box<RepairNeeded>> {
        let mismatch = |detail: &str| {
            Box::new(RepairNeeded {
                slot: ReferenceSlot::Pull,
                reason: RepairReason::Mismatch { detail: detail.into() },
                message: detail.into(),
                candidates: vec![],
            })
        };
        match r {
            PullRef::Axis { axis } => Ok(axis.direction()),
            PullRef::Edge { edge } => {
                let id = self
                    .resolve_edge(edge, body)
                    .map_err(|r| Box::new(RepairNeeded { slot: ReferenceSlot::Pull, ..r }))?;
                match self.kernel.edge_curve(body, id) {
                    Ok(Curve3::Line { a, b }) => (b - a).normalized().ok_or_else(|| mismatch("the edge has no length")),
                    Ok(Curve3::Circle { normal, .. }) => Ok(normal),
                    Ok(_) => Err(mismatch("the edge is neither straight nor circular")),
                    Err(e) => Err(Box::new(kernel_repair(ReferenceSlot::Pull, e))),
                }
            }
            PullRef::Face { face } => {
                let id = self
                    .resolve_face(face, body)
                    .map_err(|r| Box::new(RepairNeeded { slot: ReferenceSlot::Pull, ..r }))?;
                let info = self.kernel.shared_topology(body).ok().and_then(|t| t.face(id).cloned());
                info.and_then(|f| f.normal).ok_or_else(|| mismatch("the face is not planar"))
            }
        }
    }

    /// The result of an operation that makes a new body from the part's body, with
    /// the faces it made named.
    pub(crate) fn finish(
        &self,
        result: KernelResult<OpResult>,
        current: Option<BodyId>,
        name: impl FnOnce(&OpResult) -> Vec<NamedFace>,
    ) -> Built {
        match result {
            Ok(r) => Built {
                body_key: 0,
                consumed_tool: None,
                status: FeatureStatus::Ok,
                output: Some(r.body),
                owned: Some(r.body),
                names: name(&r).into(),
                sketch: None,
                plane: None,
                version: 0,
                work_used: None,
                unfinished: false,
                sheet: None,
                import_record: None,
            },
            Err(err) => Built::failed(current, feature_error(err)),
        }
    }

    /// Resolves the 2D placement points of a hole feature: from its position sketch's
    /// non-construction `Point` entities when `h.sketch` is set, else from `h.points`.
    pub fn hole_points(&self, h: &HoleFeature) -> Result<Vec<soliddraft_sketch::P2>, String> {
        Ok(self.hole_marks(h)?.into_iter().map(|(_, p)| p).collect())
    }

    /// The same points, each with its entity's id when a position sketch has it.
    pub(crate) fn hole_marks(
        &self,
        h: &HoleFeature,
    ) -> Result<Vec<(Option<soliddraft_sketch::EntityId>, soliddraft_sketch::P2)>, String> {
        if let Some(sketch_id) = h.sketch {
            let Some(feature) = self.feature(sketch_id) else {
                return Err(format!("the hole position sketch {sketch_id} is missing"));
            };
            let Some(sketch) = self.placed_sketch(sketch_id) else {
                return Err(format!("{} is not a sketch", feature.name));
            };
            let pts: Vec<_> = sketch
                .entities
                .iter()
                .filter(|e| e.id != soliddraft_sketch::ORIGIN && !e.construction)
                .filter_map(|e| match e.kind {
                    soliddraft_sketch::EntityKind::Point { p } => Some((Some(e.id), p)),
                    _ => None,
                })
                .collect();
            if pts.is_empty() {
                return Err("the hole position sketch has no points".into());
            }
            Ok(pts)
        } else if h.points.is_empty() {
            Err("the hole has no points".into())
        } else {
            Ok(h.points.iter().map(|p| (None, *p)).collect())
        }
    }

    fn build_hole(&self, f: &Feature, h: &HoleFeature, current: Option<BodyId>) -> Built {
        use crate::hole_wizard::HoleEndCondition;
        let Some(body) = current else { return Built::failed(current, "there is no body to drill") };
        let points = match self.hole_points(h) {
            Ok(pts) => pts,
            Err(why) => return Built::failed(current, why),
        };
        let face_id = match self.resolve_face(&h.face, body) {
            Ok(id) => id,
            Err(r) => {
                let r = RepairNeeded { slot: ReferenceSlot::Plane, ..r };
                return Built::pass(FeatureStatus::RepairNeeded(vec![r]), current);
            }
        };
        let topology = match self.view_of(body) {
            Ok(t) => t,
            Err(err) => return Built::failed(current, feature_error(err)),
        };
        let Some(face_info) = topology.face(face_id) else {
            return Built::failed(current, "the selected hole face is no longer in the body");
        };
        let Some(normal) = face_info.normal else {
            let label = if h.face.label.is_empty() { "selected face" } else { h.face.label.as_str() };
            return Built::failed(
                current,
                format!("Holes can only be placed on a planar face; {label} is not planar."),
            );
        };
        let plane = plane_on_face(normal, face_info.centroid);
        let flip = h.wizard.as_ref().is_some_and(|w| w.flip_direction);
        let drill_dir = if flip { plane.normal } else { -plane.normal };

        enum ResolvedEnd {
            Blind(f64),
            Through,
            UpToNext,
        }

        // A hole with stages ends on a plane square to it. Ending on a curved or tilted face
        // is refused for it.
        let staged = !h.stack().is_plain();
        let resolved_end = if let Some(wizard) = &h.wizard {
            match &wizard.end_condition {
                HoleEndCondition::Blind { depth } => {
                    if !(depth.is_finite() && *depth > 0.0) {
                        return Built::failed(current, format!("hole depth must be positive, got {depth}"));
                    }
                    ResolvedEnd::Blind(*depth)
                }
                HoleEndCondition::ThroughAll => ResolvedEnd::Through,
                HoleEndCondition::UpToNext => {
                    let profiles = points.iter().map(|pt| {
                        if wizard.hole_type.is_slot() {
                            let length =
                                wizard.slot_length.unwrap_or_else(|| wizard.size_row().default_slot_length_mm());
                            stadium_profile(plane, pt.u, pt.v, h.diameter, length, wizard.slot_angle_deg)
                        } else {
                            Profile::circle(plane, Point2::new(pt.u, pt.v), h.diameter / 2.0)
                        }
                    });
                    let reach = through_reach(&topology.bbox, plane.origin, drill_dir);
                    self.next_parallel_hole_depth(f.id, body, drill_dir, reach, profiles)
                        .map_or(ResolvedEnd::UpToNext, ResolvedEnd::Blind)
                }
                HoleEndCondition::UpToVertex { vertex } => {
                    let vid = match self.resolve_vertex(vertex, body) {
                        Ok(v) => v,
                        Err(r) => {
                            let r = RepairNeeded { slot: ReferenceSlot::Limit, ..r };
                            return Built::pass(FeatureStatus::RepairNeeded(vec![r]), current);
                        }
                    };
                    let Some(vinfo) = topology.vertex(vid) else {
                        return Built::failed(current, "the target vertex is no longer in the body");
                    };
                    let depth = (vinfo.position - plane.origin).dot(drill_dir);
                    if !(depth.is_finite() && depth > 1e-6) {
                        return Built::failed(
                            current,
                            "The target vertex does not lie ahead of the hole's start face.",
                        );
                    }
                    ResolvedEnd::Blind(depth)
                }
                HoleEndCondition::UpToSurface { face: target } => {
                    let tid = match self.resolve_face(target, body) {
                        Ok(id) => id,
                        Err(r) => {
                            let r = RepairNeeded { slot: ReferenceSlot::Limit, ..r };
                            return Built::pass(FeatureStatus::RepairNeeded(vec![r]), current);
                        }
                    };
                    let Some(tinfo) = topology.face(tid) else {
                        return Built::failed(current, "the target surface is no longer in the body");
                    };
                    // A curved or tilted face: the kernel finds where each sweep meets it.
                    if tinfo.normal.is_none_or(|n| n.dot(plane.normal).abs() < 1.0 - 1e-6) {
                        if staged {
                            return Built::failed(current, stepped_on_a_slope());
                        }
                        return self.build_holes_to_limit(
                            f,
                            h,
                            body,
                            face_id,
                            plane,
                            drill_dir,
                            flip,
                            &points,
                            HoleLimit::Face(tid),
                        );
                    }
                    let depth = (tinfo.centroid - plane.origin).dot(drill_dir);
                    if !(depth.is_finite() && depth > 1e-6) {
                        return Built::failed(
                            current,
                            "The target surface does not lie ahead of the hole's start face.",
                        );
                    }
                    ResolvedEnd::Blind(depth)
                }
                HoleEndCondition::OffsetFromSurface { face: target, offset, reverse_offset } => {
                    if !offset.is_finite() {
                        return Built::failed(current, "surface offset must be finite");
                    }
                    let tid = match self.resolve_face(target, body) {
                        Ok(id) => id,
                        Err(r) => {
                            let r = RepairNeeded { slot: ReferenceSlot::Limit, ..r };
                            return Built::pass(FeatureStatus::RepairNeeded(vec![r]), current);
                        }
                    };
                    let Some(tinfo) = topology.face(tid) else {
                        return Built::failed(current, "the target surface is no longer in the body");
                    };
                    let Some(tnormal) = tinfo.normal else {
                        return Built::failed(
                            current,
                            cannot(
                                "A hole cannot end at an offset from a curved face",
                                "end it on the face itself or give it a depth",
                            ),
                        );
                    };
                    if tnormal.dot(plane.normal).abs() < 1.0 - 1e-6 {
                        if staged {
                            return Built::failed(current, stepped_on_a_slope());
                        }
                        // A tilted plane: the hole ends on the face's plane moved the offset
                        // along its normal, short of the face or, reversed, past it.
                        let toward =
                            if (plane.origin - tinfo.centroid).dot(tnormal) >= 0.0 { tnormal } else { -tnormal };
                        let shift = if *reverse_offset { -*offset } else { *offset };
                        let limit = HoleLimit::Plane { origin: tinfo.centroid + toward * shift, toward };
                        return self.build_holes_to_limit(f, h, body, face_id, plane, drill_dir, flip, &points, limit);
                    }
                    let dist = (tinfo.centroid - plane.origin).dot(drill_dir);
                    let signed = if *reverse_offset { *offset } else { -*offset };
                    let depth = dist + signed;
                    if !(depth.is_finite() && depth > 1e-6) {
                        return Built::failed(current, "The offset from surface leaves no positive hole depth.");
                    }
                    ResolvedEnd::Blind(depth)
                }
            }
        } else {
            match h.depth {
                HoleDepth::Blind { depth } => ResolvedEnd::Blind(depth),
                HoleDepth::Through => ResolvedEnd::Through,
            }
        };

        let effective_head = h.effective_head();
        let stack = h.stack();
        if staged
            && (h.wizard.as_ref().is_some_and(|w| w.hole_type.is_slot())
                || matches!(resolved_end, ResolvedEnd::UpToNext))
        {
            return Built::failed(
                current,
                cannot(
                    "A slot, or a hole up to the next face, cannot have steps",
                    "remove the steps or give the hole a depth",
                ),
            );
        }

        // Slot and CounterboreSlot build via exact stadium profile extrusion + boolean subtraction.
        if let Some(wizard) = &h.wizard
            && wizard.hole_type.is_slot()
        {
            let length = wizard.slot_length.unwrap_or_else(|| wizard.size_row().default_slot_length_mm());
            if !(length.is_finite() && length > 0.0) {
                return Built::failed(current, "slot length must be positive and finite");
            }
            let (through_depth, up_to_next) = match resolved_end {
                ResolvedEnd::Blind(d) => (d, false),
                ResolvedEnd::Through => {
                    let reach = through_reach(&topology.bbox, plane.origin, drill_dir);
                    if reach <= 1e-9 {
                        return Built::failed(current, "the body lies entirely behind the hole's start face");
                    }
                    (reach, false)
                }
                ResolvedEnd::UpToNext => {
                    if effective_head.is_some() {
                        return Built::failed(current, next_needs_plain_hole());
                    }
                    (0.0, true)
                }
            };
            let cbore = match effective_head {
                Some(HoleHead::Counterbore { diameter, depth }) => Some((diameter, depth)),
                // Left out, the slot would look finished without it.
                Some(HoleHead::Countersink { .. }) => {
                    return Built::failed(
                        current,
                        cannot(
                            "A slot cannot take a countersink",
                            "use a counterbore slot or turn the countersink off",
                        ),
                    );
                }
                None => None,
            };
            return self.build_slot_cuts(
                f,
                body,
                face_id,
                plane,
                drill_dir,
                flip,
                &points,
                h.diameter,
                length,
                wizard.slot_angle_deg,
                through_depth,
                up_to_next,
                cbore,
            );
        }

        // Circular UpToNext: supported for plain flat holes via Catallax's exact ExtrudeNext.
        if matches!(resolved_end, ResolvedEnd::UpToNext) {
            if effective_head.is_some() || !matches!(h.tip, HoleTip::Flat) {
                return Built::failed(current, next_needs_plain_hole());
            }
            if let Some(thread) = &h.thread
                && let Some(problem) = thread.problem(h.diameter, &HoleDepth::Through, None)
            {
                return Built::failed(current, problem);
            }
            return self.build_circular_up_to_next(f, body, plane, drill_dir, &points, h.diameter);
        }

        let depth = match resolved_end {
            ResolvedEnd::Blind(depth) => HoleDepth::Blind { depth },
            ResolvedEnd::Through | ResolvedEnd::UpToNext => HoleDepth::Through,
        };
        if let Some(thread) = &h.thread
            && let Some(problem) = thread.problem(h.diameter, &depth, effective_head.as_ref())
        {
            return Built::failed(current, problem);
        }
        if !stack.is_plain() {
            if let Some(problem) = stack.problem(h.diameter, &depth) {
                return Built::failed(current, problem);
            }
            let drilled = Drilling { body, face: face_id, plane, direction: drill_dir, flip, points: &points };
            return self.build_stepped_hole(f, h, &drilled, depth, &stack);
        }
        let placements = points
            .iter()
            .map(|p| HolePlacement {
                point: plane.origin + plane.x_dir * p.u + plane.y_dir() * p.v,
                direction: drill_dir,
                on_face: (!flip).then_some(FacePoint::new(face_id, p.u, p.v)),
            })
            .collect();
        let params = Hole { placements, diameter: h.diameter, depth, tip: h.tip, head: effective_head };
        let result = self.kernel.hole(&OpTag::new(format!("{}.hole", f.id)), body, &params);
        self.finish(result, current, |r| {
            let faces = r
                .record
                .face_roles
                .iter()
                .filter_map(|o| match o.role {
                    FaceRole::Hole { placement, part } => Some((
                        Origin { tag: r.record.tag.clone(), role: o.role.clone() },
                        Generator::Hole { placement, part },
                        0,
                    )),
                    _ => None,
                })
                .collect();
            number(faces)
        })
    }

    /// Let the kernel find the first trimmed surface over each cutting profile. A shared
    /// parallel end lets the native hole operation retain the drill and head's face names.
    fn next_parallel_hole_depth(
        &self,
        id: FeatureId,
        target: BodyId,
        direction: Vec3,
        reach: f64,
        profiles: impl Iterator<Item = Profile>,
    ) -> Option<f64> {
        let mut common: Option<f64> = None;
        for (i, profile) in profiles.enumerate() {
            let origin = profile.plane.origin;
            let tag = |step: &str| OpTag::new(format!("{id}.hole_limit{i}.{step}"));
            let sheet = self.kernel.create_body_from_profile(&tag("profile"), &profile).ok()?;
            let limit =
                self.kernel.extrude_to(&tag("sweep"), sheet.body, target, Some(direction), &ExtrudeLimit::UpToNext);
            let clipped = limit.is_err();
            let tool = limit.or_else(|_| {
                self.kernel.extrude(&tag("probe"), sheet.body, &Extrude { distance: reach, direction: Some(direction) })
            });
            let _ = self.kernel.release(sheet.body);
            let tool = tool.ok()?;
            let topology = if clipped {
                // A curved carrier can overlap the sweep's bounding box without reaching
                // the tool. Check that the actual intersection is a single whole prism.
                let overlap = self.kernel.boolean(&tag("clip"), BooleanOp::Intersect, target, tool.body);
                let _ = self.kernel.release(tool.body);
                let overlap = overlap.ok()?;
                let topology = self.view_of(overlap.body);
                let _ = self.kernel.release(overlap.body);
                let topology = topology.ok()?;
                let parallel = |face: &soliddraft_kernel_api::FaceInfo| {
                    face.normal.is_some_and(|normal| normal.dot(direction).abs() >= 1.0 - 1e-6)
                };
                let caps = topology.faces.iter().filter(|face| parallel(face)).count();
                let has_entry = topology.faces.iter().any(|face| {
                    face.normal.is_some_and(|normal| normal.dot(direction) <= -1.0 + 1e-6)
                        && (face.centroid - origin).dot(direction).abs() <= 1e-6
                });
                let only_tool_sides = topology.faces.iter().all(|face| {
                    parallel(face)
                        || face
                            .origins
                            .iter()
                            .any(|origin| origin.tag == tool.record.tag && matches!(origin.role, FaceRole::Side { .. }))
                });
                if caps != 2 || !has_entry || !only_tool_sides {
                    return None;
                }
                topology
            } else {
                let topology = self.view_of(tool.body);
                let _ = self.kernel.release(tool.body);
                topology.ok()?
            };
            let mut ends = topology.faces.iter().filter_map(|face| {
                let outward = face.normal?;
                (outward.dot(direction) >= 1.0 - 1e-6).then(|| (face.centroid - origin).dot(direction))
            });
            let depth = ends.next().filter(|depth| depth.is_finite() && *depth > 1e-6)?;
            if ends.next().is_some() || common.is_some_and(|prior| (depth - prior).abs() > 1e-5) {
                return None;
            }
            common = Some(depth);
        }
        common
    }

    /// A slot: its tool swept down from above the plane for a flat floor, or its section
    /// swept along the run for a shaped one, then taken from the body. Every face the
    /// tool leaves is named by the part of the slot it is, so a depth or an end that moves
    /// keeps the names.
    fn build_slot(&self, f: &Feature, s: &crate::slot::SlotFeature, current: Option<BodyId>) -> Built {
        use crate::slot::{SlotPart, SlotSection};
        let Some(body) = current else { return Built::failed(current, "there is no body to cut") };
        if let Some(problem) = s.problem() {
            return Built::failed(current, problem);
        }
        let plane = match self.plane_of(&s.plane, body) {
            Ok(plane) => plane,
            Err(r) => return Built::pass(FeatureStatus::RepairNeeded(vec![*r]), current),
        };
        let topology = match self.view_of(body) {
            Ok(topology) => topology,
            Err(err) => return Built::failed(current, feature_error(err)),
        };
        let down = if s.flip { plane.normal } else { -plane.normal };
        let start = plane.origin + plane.x_dir * s.start.u + plane.y_dir() * s.start.v;
        // The tool reaches above the plane, so nothing of it lies in the plane.
        let lift = s.width.max(1.0);
        let depth = match s.depth {
            HoleDepth::Blind { depth } => depth,
            HoleDepth::Through => {
                let reach = through_reach(&topology.bbox, start, down);
                if reach <= 1e-9 {
                    return Built::failed(current, "The part lies entirely on the other side of the slot's plane.");
                }
                reach
            }
        };
        let k = &self.kernel;
        let tag = |step: &str| OpTag::new(format!("{}.slot.{step}", f.id));
        let run = (|| -> KernelResult<(OpResult, Vec<Option<SlotPart>>, bool)> {
            let flat = matches!(s.section, SlotSection::Flat);
            let (tool, parts) = if flat {
                // Seen from above, swept down past the floor. The plane keeps its own
                // frame, where the slot's ends are given.
                let above = Plane { origin: plane.origin - down * lift, ..plane };
                let (profile, parts) = s.plan(&above, 0.0);
                let sheet = k.create_body_from_profile(&tag("profile"), &profile)?;
                let tool =
                    k.extrude(&tag("sweep"), sheet.body, &Extrude { distance: lift + depth, direction: Some(down) });
                let _ = k.release(sheet.body);
                (tool?, parts)
            } else {
                let (profile, parts) = s.section(&plane, down, lift, depth);
                let run = profile.plane.normal;
                let sheet = k.create_body_from_profile(&tag("profile"), &profile)?;
                let tool =
                    k.extrude(&tag("sweep"), sheet.body, &Extrude { distance: s.length(), direction: Some(run) });
                let _ = k.release(sheet.body);
                (tool?, parts)
            };
            Ok((tool, parts, flat))
        })();
        let (tool, parts, flat) = match run {
            Ok(made) => made,
            Err(err) => return Built::failed(current, feature_error(err)),
        };
        let mut faces = Vec::new();
        for o in &tool.record.face_roles {
            let part = match (&o.role, flat) {
                (FaceRole::Side { loop_index: 0, segment, .. }, _) => parts.get(*segment as usize).copied().flatten(),
                (FaceRole::EndCap, true) => Some(SlotPart::Floor),
                (FaceRole::StartCap, false) => Some(SlotPart::StartEnd),
                (FaceRole::EndCap, false) => Some(SlotPart::FarEnd),
                _ => None,
            };
            if let Some(part) = part {
                faces.push((
                    Origin { tag: tool.record.tag.clone(), role: o.role.clone() },
                    Generator::Slot { part },
                    0,
                ));
            }
        }
        let cut = k.boolean(&tag("cut"), BooleanOp::Subtract, body, tool.body);
        let _ = k.release(tool.body);
        match cut {
            Ok(result) => Built {
                body_key: 0,
                consumed_tool: None,
                status: FeatureStatus::Ok,
                output: Some(result.body),
                owned: Some(result.body),
                names: number(faces).into(),
                sketch: None,
                plane: None,
                version: 0,
                work_used: None,
                unfinished: false,
                sheet: None,
                import_record: None,
            },
            Err(err) => Built::failed(current, feature_error(err)),
        }
    }

    /// A hole with stages: its core and head as one cut, then each stage as a cut of its
    /// own on the same exact axis, the near stages from the mouth inward and the far ones
    /// from where the core comes out. Every stage's faces are named by the stage.
    fn build_stepped_hole(
        &self,
        f: &Feature,
        h: &HoleFeature,
        drilled: &Drilling<'_>,
        depth: HoleDepth,
        stack: &crate::hole_stack::HoleStack,
    ) -> Built {
        use crate::hole_stack::{StackStage, StageId};
        let current = Some(drilled.body);
        let k = &self.kernel;
        let mut names = Vec::new();
        let mut made: Vec<BodyId> = Vec::new();
        let run = (|| -> Result<BodyId, String> {
            let core_start = stack.core_start();
            let core_depth = match depth {
                HoleDepth::Blind { depth } => HoleDepth::Blind { depth: depth - core_start },
                HoleDepth::Through => HoleDepth::Through,
            };
            let core = Hole {
                placements: drilled.points.iter().map(|p| drilled.near(p, core_start)).collect(),
                diameter: h.diameter,
                depth: core_depth,
                tip: h.tip,
                head: stack.head,
            };
            let first = k.hole(&OpTag::new(format!("{}.hole", f.id)), drilled.body, &core).map_err(feature_error)?;
            names.extend(hole_faces(&first, |placement, part| Generator::Hole { placement, part }));
            made.push(first.body);
            // Where each centre's core comes out, for far stages and cones on the core.
            let exits = match depth {
                HoleDepth::Through => Some(self.hole_exits(&first, drilled)?),
                HoleDepth::Blind { .. } => None,
            };
            let thickness =
                exits.as_ref().map(|exits| exits.iter().map(|exit| exit.depth).fold(f64::INFINITY, f64::min));
            if let Some(thickness) = thickness
                && core_start + stack.far_length() >= thickness
            {
                return Err("The stages from both ends of the hole meet. Make them shallower.".into());
            }
            // How far the void past a stage's start reaches along the core.
            let core_reach = |from: f64| match depth {
                HoleDepth::Blind { depth } => depth - from,
                HoleDepth::Through => thickness.unwrap_or(f64::INFINITY) - from,
            };
            let mut cut = |stage: StackStage,
                           placements: Vec<HolePlacement>,
                           inner: crate::hole_stack::Inner,
                           reach: f64,
                           at: &mut BodyId|
             -> Result<(), String> {
                let params = stage_hole(stage, placements, inner.diameter, inner.length.unwrap_or(reach))?;
                let tag = match stage.id {
                    StageId::Listed(index) => format!("{}.hole.stage{index}", f.id),
                    StageId::NearCountersink => format!("{}.hole.near_csk", f.id),
                    StageId::UnderHead => format!("{}.hole.under_csk", f.id),
                    StageId::FarCountersink => format!("{}.hole.far_csk", f.id),
                };
                let r = k.hole(&OpTag::new(tag), *at, &params).map_err(feature_error)?;
                names.extend(hole_faces(&r, |placement, part| Generator::HoleStage {
                    placement,
                    stage: stage.id,
                    part,
                }));
                made.push(r.body);
                *at = r.body;
                Ok(())
            };
            let mut at = first.body;
            for (stage, start, inner) in stack.near_stages(h.diameter) {
                let placements = drilled.points.iter().map(|p| drilled.near(p, start)).collect();
                cut(stage, placements, inner, core_reach(start), &mut at)?;
            }
            if let Some((stage, start)) = stack.under_head_stage() {
                let placements = drilled.points.iter().map(|p| drilled.near(p, start)).collect();
                let inner = crate::hole_stack::Inner { diameter: h.diameter, length: None, cone: false };
                cut(stage, placements, inner, core_reach(start), &mut at)?;
            }
            if let Some(exits) = &exits {
                for (stage, start, inner) in stack.far_stages(h.diameter) {
                    let placements = exits.iter().map(|exit| exit.far(first.body, drilled, start)).collect();
                    let reach = thickness.unwrap_or(f64::INFINITY) - start;
                    cut(stage, placements, inner, reach, &mut at)?;
                }
            }
            Ok(at)
        })();
        match run {
            Ok(body) => {
                for earlier in made.iter().filter(|b| **b != body) {
                    let _ = self.kernel.release(*earlier);
                }
                Built {
                    body_key: 0,
                    consumed_tool: None,
                    status: FeatureStatus::Ok,
                    output: Some(body),
                    owned: Some(body),
                    names: number(names).into(),
                    sketch: None,
                    plane: None,
                    version: 0,
                    work_used: None,
                    unfinished: false,
                    sheet: None,
                    import_record: None,
                }
            }
            Err(message) => {
                for b in made {
                    let _ = self.kernel.release(b);
                }
                Built::failed(current, message)
            }
        }
    }

    /// Where the core of each hole comes out of the body: the flat face its wall meets at
    /// the far end, square to the hole.
    fn hole_exits(&self, first: &OpResult, drilled: &Drilling<'_>) -> Result<Vec<Exit>, String> {
        let topology = self.view_of(first.body).map_err(feature_error)?;
        let walls = |placement: u32| {
            first.record.face_roles.iter().filter_map(move |o| match o.role {
                FaceRole::Hole { placement: p, part: soliddraft_kernel_api::HolePart::Wall } if p == placement => {
                    Some(o.face)
                }
                _ => None,
            })
        };
        drilled
            .points
            .iter()
            .enumerate()
            .map(|(placement, p)| {
                let mouth = drilled.plane.origin + drilled.plane.x_dir * p.u + drilled.plane.y_dir() * p.v;
                let mut best: Option<(f64, &soliddraft_kernel_api::FaceInfo, Vec3)> = None;
                for wall in walls(placement as u32) {
                    let Some(wall) = topology.face(wall) else { continue };
                    for edge in wall.edges.iter().filter_map(|e| topology.edge(*e)) {
                        for other in edge.faces.iter().filter(|f| **f != wall.id).filter_map(|f| topology.face(*f)) {
                            let Some(normal) = other.normal else { continue };
                            let facing = normal.dot(drilled.direction);
                            if facing <= 1e-9 {
                                continue;
                            }
                            let along = (other.centroid - mouth).dot(normal) / facing;
                            if best.as_ref().is_none_or(|(d, ..)| along > *d) {
                                best = Some((along, other, normal));
                            }
                        }
                    }
                }
                let Some((depth, face, normal)) = best else {
                    return Err("The far end of this hole could not be found.".to_owned());
                };
                if normal.dot(drilled.direction) < 1.0 - 1e-9 {
                    return Err(cannot(
                        "The far end of this hole comes out of a tilted face and cannot be stepped",
                        "step the near end only",
                    ));
                }
                let frame = plane_on_face(normal, face.centroid);
                let out = mouth + drilled.direction * depth - frame.origin;
                Ok(Exit {
                    face: face.id,
                    u: out.dot(frame.x_dir),
                    v: out.dot(frame.y_dir()),
                    point: mouth + drilled.direction * depth,
                    depth,
                })
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn build_slot_cuts(
        &self,
        f: &Feature,
        target: BodyId,
        face_id: FaceId,
        plane: Plane,
        drill_dir: Vec3,
        flip: bool,
        points: &[soliddraft_sketch::P2],
        width: f64,
        length: f64,
        angle_deg: f64,
        depth: f64,
        up_to_next: bool,
        cbore: Option<(f64, f64)>,
    ) -> Built {
        let mut mine: Option<BodyId> = None;
        let run = (|| -> KernelResult<BodyId> {
            let k = &self.kernel;
            let mut body = target;
            for (i, pt) in points.iter().enumerate() {
                let profile = stadium_profile(plane, pt.u, pt.v, width, length, angle_deg);
                let tag = |step: &str| OpTag::new(format!("{}.slot{i}.{step}", f.id));
                let tool = if up_to_next {
                    let sheet = k.create_body_from_profile(&tag("profile"), &profile)?;
                    let swept = k.extrude_to(&tag("sweep"), sheet.body, body, Some(drill_dir), &ExtrudeLimit::UpToNext);
                    let _ = k.release(sheet.body);
                    swept?
                } else if !flip {
                    let support = FaceSupport { body: target, face: face_id, offset: 0.0 };
                    k.extrude_on_face(&tag("sweep"), &profile, support, -depth)?
                } else {
                    let sheet = k.create_body_from_profile(&tag("profile"), &profile)?;
                    let swept =
                        k.extrude(&tag("sweep"), sheet.body, &Extrude { distance: depth, direction: Some(drill_dir) });
                    let _ = k.release(sheet.body);
                    swept?
                };
                let cut = k.boolean(&tag("cut"), BooleanOp::Subtract, body, tool.body);
                let _ = k.release(tool.body);
                let next = cut?.body;
                if let Some(prev) = mine.replace(next) {
                    let _ = k.release(prev);
                }
                body = next;

                if let Some((cb_width, cb_depth)) = cbore {
                    let cb_profile = stadium_profile(plane, pt.u, pt.v, cb_width, length, angle_deg);
                    let cb_tag = |step: &str| OpTag::new(format!("{}.slot{i}.cb.{step}", f.id));
                    let cb_tool = if !flip {
                        let support = FaceSupport { body: target, face: face_id, offset: 0.0 };
                        k.extrude_on_face(&cb_tag("sweep"), &cb_profile, support, -cb_depth)?
                    } else {
                        let sheet = k.create_body_from_profile(&cb_tag("profile"), &cb_profile)?;
                        let swept = k.extrude(
                            &cb_tag("sweep"),
                            sheet.body,
                            &Extrude { distance: cb_depth, direction: Some(drill_dir) },
                        );
                        let _ = k.release(sheet.body);
                        swept?
                    };
                    let cut = k.boolean(&cb_tag("cut"), BooleanOp::Subtract, body, cb_tool.body);
                    let _ = k.release(cb_tool.body);
                    let next = cut?.body;
                    if let Some(prev) = mine.replace(next) {
                        let _ = k.release(prev);
                    }
                    body = next;
                }
            }
            Ok(body)
        })();
        match run {
            Ok(body) => Built {
                body_key: 0,
                consumed_tool: None,
                status: FeatureStatus::Ok,
                output: Some(body),
                owned: mine,
                names: Names::default(),
                sketch: None,
                plane: None,
                version: 0,
                work_used: None,
                unfinished: false,
                sheet: None,
                import_record: None,
            },
            Err(err) => {
                if let Some(b) = mine {
                    let _ = self.kernel.release(b);
                }
                Built::failed(Some(target), feature_error(err))
            }
        }
    }

    fn build_circular_up_to_next(
        &self,
        f: &Feature,
        target: BodyId,
        plane: Plane,
        drill_dir: Vec3,
        points: &[soliddraft_sketch::P2],
        diameter: f64,
    ) -> Built {
        let mut mine: Option<BodyId> = None;
        let run = (|| -> KernelResult<BodyId> {
            let k = &self.kernel;
            let mut body = target;
            for (i, pt) in points.iter().enumerate() {
                let profile = Profile {
                    plane,
                    outer: soliddraft_kernel_api::Loop(vec![soliddraft_kernel_api::Segment::Circle {
                        center: Point2::new(pt.u, pt.v),
                        radius: diameter / 2.0,
                    }]),
                    holes: Vec::new(),
                };
                let tag = |step: &str| OpTag::new(format!("{}.h{i}.{step}", f.id));
                let sheet = k.create_body_from_profile(&tag("profile"), &profile)?;
                let swept = k.extrude_to(&tag("sweep"), sheet.body, body, Some(drill_dir), &ExtrudeLimit::UpToNext);
                let _ = k.release(sheet.body);
                let tool = swept?;
                let cut = k.boolean(&tag("cut"), BooleanOp::Subtract, body, tool.body);
                let _ = k.release(tool.body);
                let next = cut?.body;
                if let Some(prev) = mine.replace(next) {
                    let _ = k.release(prev);
                }
                body = next;
            }
            Ok(body)
        })();
        match run {
            Ok(body) => Built {
                body_key: 0,
                consumed_tool: None,
                status: FeatureStatus::Ok,
                output: Some(body),
                owned: mine,
                names: Names::default(),
                sketch: None,
                plane: None,
                version: 0,
                work_used: None,
                unfinished: false,
                sheet: None,
                import_record: None,
            },
            Err(err) => {
                if let Some(b) = mine {
                    let _ = self.kernel.release(b);
                }
                Built::failed(Some(target), feature_error(err))
            }
        }
    }

    /// Drills each hole of `h` from its placement to `limit`: a curved or tilted face, or a
    /// plane offset from one. Each hole's profile, a circle or a slot, is swept to the limit
    /// and cut away, then a counterbore is cut to its depth from the start.
    #[allow(clippy::too_many_arguments)]
    fn build_holes_to_limit(
        &self,
        f: &Feature,
        h: &HoleFeature,
        target: BodyId,
        face_id: FaceId,
        plane: Plane,
        drill_dir: Vec3,
        flip: bool,
        points: &[soliddraft_sketch::P2],
        limit: HoleLimit,
    ) -> Built {
        let current = Some(target);
        let head = h.effective_head();
        if matches!(head, Some(HoleHead::Countersink { .. })) || !matches!(h.tip, HoleTip::Flat) {
            return Built::failed(
                current,
                cannot(
                    "A hole with a countersink or a drill point cannot end on a curved or tilted face",
                    "give it a flat bottom or a depth",
                ),
            );
        }
        if let Some(thread) = &h.thread
            && let Some(problem) = thread.problem(h.diameter, &HoleDepth::Through, head.as_ref())
        {
            return Built::failed(current, problem);
        }
        let slot = h
            .wizard
            .as_ref()
            .filter(|w| w.hole_type.is_slot())
            .map(|w| (w.slot_length.unwrap_or_else(|| w.size_row().default_slot_length_mm()), w.slot_angle_deg));
        if let Some((length, _)) = slot
            && !(length.is_finite() && length > 0.0)
        {
            return Built::failed(current, "slot length must be positive and finite");
        }
        let profile = |u: f64, v: f64, width: f64| match slot {
            Some((length, angle)) => stadium_profile(plane, u, v, width, length, angle),
            None => Profile::circle(plane, Point2::new(u, v), width / 2.0),
        };
        let topology = match self.view_of(target) {
            Ok(t) => t,
            Err(err) => return Built::failed(current, feature_error(err)),
        };
        let reach = through_reach(&topology.bbox, plane.origin, drill_dir);
        // A plane limit must lie ahead of every placement's start, or part of a hole would
        // end before it begins.
        if let HoleLimit::Plane { origin, toward } = limit {
            let rate = -drill_dir.dot(toward);
            if rate <= 1e-9 {
                return Built::failed(current, "The holes run along the offset surface and never reach it.");
            }
            // The profile's nearest point to the plane lies its radius from the centre,
            // across the start plane in the direction the limit plane leans.
            let radius = slot.map_or(h.diameter / 2.0, |(length, _)| (h.diameter + length) / 2.0);
            let lean = (1.0 - rate * rate).max(0.0).sqrt();
            let behind = points.iter().any(|p| {
                let centre = plane.origin + plane.x_dir * p.u + plane.y_dir() * p.v;
                (centre - origin).dot(toward) - radius * lean <= 1e-6
            });
            if behind {
                return Built::failed(current, "The offset surface does not lie ahead of the hole's start face.");
            }
        }
        let mut mine: Option<BodyId> = None;
        let run = (|| -> KernelResult<BodyId> {
            let k = &self.kernel;
            let mut body = target;
            let mut cut = |tool: BodyId, tag: &dyn Fn(&str) -> OpTag, body: &mut BodyId| -> KernelResult<()> {
                let joined = k.boolean(&tag("cut"), BooleanOp::Subtract, *body, tool);
                let _ = k.release(tool);
                let next = joined?.body;
                if let Some(prev) = mine.replace(next) {
                    let _ = k.release(prev);
                }
                *body = next;
                Ok(())
            };
            for (i, pt) in points.iter().enumerate() {
                let tag = |step: &str| OpTag::new(format!("{}.h{i}.{step}", f.id));
                let sheet = k.create_body_from_profile(&tag("profile"), &profile(pt.u, pt.v, h.diameter))?;
                let tool = match limit {
                    HoleLimit::Face(face) => k.extrude_to(
                        &tag("sweep"),
                        sheet.body,
                        target,
                        Some(drill_dir),
                        &ExtrudeLimit::UpToFace { face },
                    ),
                    HoleLimit::Plane { origin, toward } => {
                        let long = k.extrude(
                            &tag("sweep"),
                            sheet.body,
                            &Extrude { distance: reach, direction: Some(drill_dir) },
                        );
                        long.and_then(|long| {
                            let split =
                                ShapeEdit::Split { point: origin.into(), normal: toward.into(), keep_above: true };
                            let ended = k.edit_shape(&tag("end"), long.body, split);
                            let _ = k.release(long.body);
                            ended
                        })
                    }
                };
                let _ = k.release(sheet.body);
                cut(tool?.body, &tag, &mut body)?;
                if let Some(HoleHead::Counterbore { diameter, depth }) = head {
                    let tag = |step: &str| OpTag::new(format!("{}.h{i}.cb.{step}", f.id));
                    let bore = profile(pt.u, pt.v, diameter);
                    let tool = if !flip {
                        let support = FaceSupport { body: target, face: face_id, offset: 0.0 };
                        k.extrude_on_face(&tag("sweep"), &bore, support, -depth)?
                    } else {
                        let sheet = k.create_body_from_profile(&tag("profile"), &bore)?;
                        let swept = k.extrude(
                            &tag("sweep"),
                            sheet.body,
                            &Extrude { distance: depth, direction: Some(drill_dir) },
                        );
                        let _ = k.release(sheet.body);
                        swept?
                    };
                    cut(tool.body, &tag, &mut body)?;
                }
            }
            Ok(body)
        })();
        match run {
            Ok(body) => Built {
                body_key: 0,
                consumed_tool: None,
                status: FeatureStatus::Ok,
                output: Some(body),
                owned: mine,
                names: Names::default(),
                sketch: None,
                plane: None,
                version: 0,
                work_used: None,
                unfinished: false,
                sheet: None,
                import_record: None,
            },
            Err(err) => {
                if let Some(b) = mine {
                    let _ = self.kernel.release(b);
                }
                Built::failed(current, feature_error(err))
            }
        }
    }

    fn build_pattern(&self, f: &Feature, p: &PatternFeature, current: Option<BodyId>) -> Built {
        let Some(body) = current else { return Built::failed(current, "there is no body to pattern") };
        let layout = match p.layout {
            PatternSpec::Linear { direction, spacing, count, second } => {
                let Some(unit) = direction.normalized() else {
                    return Built::failed(current, "the pattern direction is zero");
                };
                // One row is no second direction.
                let second = second.filter(|row| row.count != 1);
                if second.is_none() && p.skipped.is_empty() {
                    PatternLayout::Linear { step: unit * spacing, count }
                } else {
                    let row = second.unwrap_or(crate::PatternRow { direction: Vec3::Z, spacing: 0.0, count: 1 });
                    let Some(across) = row.direction.normalized() else {
                        return Built::failed(current, "the second pattern direction is zero");
                    };
                    if p.skips([0, 0]) {
                        return Built::failed(current, "The original cannot be left out of its pattern");
                    }
                    if row.count > 1 && unit.cross(across).length() < 1e-9 {
                        return Built::failed(current, "Choose a second direction across the first");
                    }
                    // Cells outside the grid stay saved, so a larger grid leaves them out again.
                    let skipped = p.skipped.iter().copied().filter(|[i, j]| *i < count && *j < row.count).collect();
                    PatternLayout::Grid {
                        step: unit * spacing,
                        count,
                        second_step: across * row.spacing,
                        second_count: row.count,
                        skipped,
                    }
                }
            }
            PatternSpec::Circular { axis_origin, axis_direction, count, angle } => {
                PatternLayout::Circular { axis_origin, axis_direction, count, angle_deg: angle }
            }
        };
        let tag = OpTag::new(format!("{}.pattern", f.id));
        let result = if let Some(source) = p.source {
            match self.copied_feature(source, "pattern") {
                Ok(found) => self.kernel.pattern_feature(&tag, body, found.result, found.before, &layout),
                Err(why) => return Built::failed(current, why),
            }
        } else {
            self.kernel.pattern(&tag, body, &layout)
        };
        self.finish(result, current, |r| self.copies(r, body))
    }

    /// A feature as a pattern or a mirror copies it, or why the `copier` cannot.
    fn copied_feature(&self, source: FeatureId, copier: &str) -> Result<Copied, String> {
        let Some(index) = self.built_index(source) else {
            return Err(format!("The {copier} source feature is missing"));
        };
        let feature = &self.features[index];
        if feature.suppressed || !feature.kind.can_pattern_feature() {
            return Err(format!("Select an unsuppressed boss, cut, hole or local treatment to {copier}"));
        }
        let Some(result) = self.built[index].output.filter(|_| self.built[index].status.is_ok()) else {
            return Err(format!("The {copier} source feature has not built"));
        };
        let before = index.checked_sub(1).and_then(|i| self.built[i].output);
        Ok(Copied { index, result, before })
    }

    fn build_mirror(&self, f: &Feature, m: &MirrorFeature, current: Option<BodyId>) -> Built {
        let Some(body) = current else { return Built::failed(current, "there is no body to mirror") };
        let plane = match self.plane_of(&m.plane, body) {
            Ok(p) => p,
            Err(r) => return Built::pass(FeatureStatus::RepairNeeded(vec![*r]), current),
        };
        if !m.sources.is_empty() {
            return self.mirror_features(f, &m.sources, &plane, body);
        }
        let params = Mirror { plane_origin: plane.origin, plane_normal: plane.normal, keep_original: m.keep_original };
        let result = self.kernel.mirror(&OpTag::new(format!("{}.mirror", f.id)), body, &params);
        if let Ok(made) = &result
            && m.keep_original
            && let Some(filled) = self.filled_cut(body, made.body, &plane)
        {
            let _ = self.kernel.release(made.body);
            return Built::failed(
                current,
                cannot(
                    format!("The mirror image of the part fills {filled}"),
                    format!("choose another plane, or choose {filled} as the source to mirror only it"),
                ),
            );
        }
        // A sheet metal part mirrored whole is a sheet still, with its flanges mirrored.
        let sheet = match &result {
            Ok(made) if !m.keep_original => self.mirrored_sheet(f, body, &plane, &made.record),
            _ => None,
        };
        let mut built = self.finish(result, current, |r| self.copies(r, body));
        built.sheet = sheet.filter(|_| built.status.is_ok()).map(Arc::new);
        built
    }

    /// Reflects what the features `sources` did, one after another in tree order, so that a
    /// chamfer or a round finds the mirror image of the hole or boss it is on.
    fn mirror_features(&self, f: &Feature, sources: &[FeatureId], plane: &Plane, body: BodyId) -> Built {
        let current = Some(body);
        let mut copied = Vec::new();
        for source in sources {
            match self.copied_feature(*source, "mirror") {
                Ok(found) => copied.push(found),
                Err(why) => return Built::failed(current, why),
            }
        }
        copied.sort_by_key(|found| found.index);
        copied.dedup_by_key(|found| found.index);
        let mut made = None;
        let mut faces = Vec::new();
        for (place, found) in copied.iter().enumerate() {
            let tag = OpTag::new(match place {
                0 => format!("{}.mirror", f.id),
                _ => format!("{}.mirror{place}", f.id),
            });
            match self.mirror_feature(&tag, found, plane, made.unwrap_or(body)) {
                Ok(step) => {
                    let mut roles: Vec<FaceRole> = step
                        .record
                        .face_roles
                        .iter()
                        .filter(|o| {
                            matches!(
                                o.role,
                                FaceRole::FeatureCopy { .. } | FaceRole::Blend { .. } | FaceRole::Corner { .. }
                            )
                        })
                        .map(|o| o.role.clone())
                        .collect();
                    roles.sort();
                    roles.dedup();
                    faces.extend(roles.into_iter().map(|role| {
                        (Origin { tag: step.record.tag.clone(), role }, Generator::Copy { instance: 1 }, place)
                    }));
                    if let Some(previous) = made.replace(step.body) {
                        let _ = self.kernel.release(previous);
                    }
                }
                Err(why) => {
                    if let Some(previous) = made {
                        let _ = self.kernel.release(previous);
                    }
                    return Built::failed(current, why);
                }
            }
        }
        Built {
            body_key: 0,
            consumed_tool: None,
            status: FeatureStatus::Ok,
            output: made,
            owned: made,
            names: number(faces).into(),
            sketch: None,
            plane: None,
            version: 0,
            work_used: None,
            unfinished: false,
            sheet: None,
            import_record: None,
        }
    }

    /// Adds to `body` the mirror image of what one feature did.
    fn mirror_feature(&self, tag: &OpTag, found: &Copied, plane: &Plane, body: BodyId) -> Result<OpResult, String> {
        let feature = &self.features[found.index];
        let name = &feature.name;
        match (&feature.kind, found.before) {
            (FeatureKind::Fillet(b), Some(before)) => self.mirrored_blend(tag, name, b, false, before, plane, body),
            (FeatureKind::Chamfer(b), Some(before)) => self.mirrored_blend(tag, name, b, true, before, plane, body),
            (FeatureKind::Draft(_), _) => {
                Err(cannot("A draft cannot be mirrored", "add it to the mirrored faces as well"))
            }
            _ => {
                let layout = PatternLayout::Mirror { plane_origin: plane.origin, plane_normal: plane.normal };
                let made = self
                    .kernel
                    .pattern_feature(tag, body, found.result, found.before, &layout)
                    .map_err(feature_error)?;
                match self.useless_image(feature, body, &made, plane) {
                    Some(why) => {
                        let _ = self.kernel.release(made.body);
                        Err(why)
                    }
                    None => Ok(made),
                }
            }
        }
    }

    /// Rounds or bevels the edges of `body` that are the images of the edges the feature
    /// `name` picked on the body `before` it.
    #[allow(clippy::too_many_arguments)]
    fn mirrored_blend(
        &self,
        tag: &OpTag,
        name: &str,
        b: &BlendFeature,
        chamfer: bool,
        before: BodyId,
        plane: &Plane,
        body: BodyId,
    ) -> Result<OpResult, String> {
        // Which end or face takes which size does not follow from the image of an edge.
        if b.other_distance.is_some() || matches!(b.fillet_style, FilletStyle::Variable { .. }) {
            return Err(cannot(
                format!("{name} has two sizes, which cannot be mirrored"),
                "add it to the mirrored edge as well",
            ));
        }
        let t = self.view_of(before).map_err(feature_error)?;
        let names = self.name_map();
        let view = View::new(&t);
        let mut edges = Vec::new();
        for picked in &b.edges {
            let found = reference::resolve_picked_edges(picked, &view, &names)
                .map_err(|_| format!("The edges of {name} could not be found"))?;
            for edge in found {
                let Some(image) = self.image_of_edge(before, edge, body, plane) else {
                    return Err(cannot(
                        format!("There is no edge where {name} would be mirrored to"),
                        "choose the feature that makes that edge as well",
                    ));
                };
                edges.push(image);
            }
        }
        let made = if chamfer {
            self.kernel.chamfer_distances(tag, body, &edges, b.size, None)
        } else {
            self.kernel.fillet_with_style(tag, body, &edges, b.size, b.fillet_style)
        };
        made.map_err(feature_error)
    }

    /// The one edge of `body` that is the mirror image in `plane` of the edge `edge` of `of`.
    fn image_of_edge(&self, of: BodyId, edge: EdgeId, body: BodyId, plane: &Plane) -> Option<EdgeId> {
        let reflect = |p: Vec3| p - plane.normal * (2.0 * (p - plane.origin).dot(plane.normal));
        let wanted: Vec<Vec3> = landmarks(&self.kernel.edge_curve(of, edge).ok()?)?.into_iter().map(reflect).collect();
        let kind = self.view_of(of).ok()?.edge(edge)?.curve;
        let t = self.view_of(body).ok()?;
        let mut found = t.edges.iter().filter(|e| {
            e.curve == kind
                && self.kernel.edge_curve(body, e.id).ok().and_then(|c| landmarks(&c)).is_some_and(|points| {
                    points.len() == wanted.len() && wanted.iter().all(|w| points.iter().any(|p| w.distance(*p) < 1e-6))
                })
        });
        let image = found.next()?.id;
        found.next().is_none().then_some(image)
    }

    /// Why the mirror image of `feature` is not what was asked for, though it built: it
    /// changes nothing, or its added material touches no part of the body or goes into a
    /// hole.
    fn useless_image(&self, feature: &Feature, body: BodyId, made: &OpResult, plane: &Plane) -> Option<String> {
        let name = &feature.name;
        if !made.record.face_roles.iter().any(|o| matches!(o.role, FaceRole::FeatureCopy { .. })) {
            return Some(cannot(
                format!("The mirror image of {name} changes nothing: it misses the part"),
                "choose another plane",
            ));
        }
        if !feature.kind.adds_material() {
            return None;
        }
        let groups = |body: BodyId| self.view_of(body).map(|t| t.face_groups()).ok();
        if groups(made.body)? > groups(body)? {
            return Some(cannot(format!("The mirror image of {name} does not touch the part"), "choose another plane"));
        }
        let filled = self.filled_cut(body, made.body, plane)?;
        Some(cannot(format!("The mirror image of {name} fills {filled}"), "choose another plane"))
    }

    /// The name of a hole or cut that has less of some face in `made` than it had in
    /// `body`: material has gone into it. A face in the mirror plane joins its own image.
    fn filled_cut(&self, body: BodyId, made: BodyId, plane: &Plane) -> Option<String> {
        let (before, after) = (self.view_of(body).ok()?, self.view_of(made).ok()?);
        let cut_by = |tag: &OpTag| {
            self.features.iter().find(|f| f.kind.removes_material() && tag.0.starts_with(&format!("{}.", f.id)))
        };
        before.faces.iter().find_map(|face| {
            let in_plane = face.normal.is_some_and(|n| {
                n.cross(plane.normal).length() < 1e-9 && (face.centroid - plane.origin).dot(plane.normal).abs() < 1e-6
            });
            if in_plane {
                return None;
            }
            // A face the cut made, not one it only opened, such as the face a hole starts on.
            let made_by: Option<Vec<&Feature>> = face.origins.iter().map(|origin| cut_by(&origin.tag)).collect();
            let feature = *made_by?.first()?;
            let same = |other: &&FaceInfo| other.origins.iter().any(|origin| face.origins.contains(origin));
            let area = |t: &Topology| t.faces.iter().filter(same).map(|f| f.area).sum::<f64>();
            (area(&after) < area(&before) * (1.0 - 1e-6)).then(|| feature.name.clone())
        })
    }

    /// The sheet `f` works on as its mirror across `plane` leaves it.
    fn mirrored_sheet(
        &self,
        f: &Feature,
        body: BodyId,
        plane: &soliddraft_kernel_api::Plane,
        record: &soliddraft_kernel_api::HistoryRecord,
    ) -> Option<crate::sheet_metal::Sheet> {
        let sheet = self.sheet_before(f)?;
        let carriers = self.kernel.face_carriers(body).ok()?;
        let copied = |skin: &Origin| {
            let source = carriers.iter().filter(|c| c.origins.contains(skin)).min_by_key(|c| c.id)?;
            let place = source.origins.iter().position(|origin| origin == skin)?;
            let copy = |role: &FaceRole| matches!(role, FaceRole::Copy { face, origin, .. } if *face == source.id && *origin as usize == place);
            let role = record.face_roles.iter().map(|o| &o.role).find(|role| copy(role))?;
            Some(Origin { tag: record.tag.clone(), role: role.clone() })
        };
        sheet.mirrored(plane.origin, plane.normal, &copied)
    }

    /// Names a pattern's or mirror's copies by the names of the faces of `source` they copy, so
    /// the names follow origins, not positions.
    fn copies(&self, r: &OpResult, source: BodyId) -> Vec<NamedFace> {
        let view = self.view_of(source).ok();
        let mut out =
            derived::copies(&r.record, &Sources::new(view.as_deref(), &self.name_map()), || self.view_of(r.body).ok());
        let mut feature_faces = r
            .record
            .face_roles
            .iter()
            .filter_map(|o| match &o.role {
                FaceRole::FeatureCopy { instance, source } => Some((*instance, source, o.role.clone())),
                _ => None,
            })
            .collect::<Vec<_>>();
        feature_faces.sort();
        feature_faces.dedup();
        let mut counts = HashMap::<u32, u32>::new();
        for (instance, _, role) in feature_faces {
            let count = counts.entry(instance).or_default();
            let origin = Origin { tag: r.record.tag.clone(), role };
            out.push(NamedFace::new(origin, Generator::Copy { instance }, *count));
            *count += 1;
        }
        out
    }

    fn build_shell(&self, f: &Feature, s: &crate::ShellFeature, current: Option<BodyId>) -> Built {
        let Some(body) = current else { return Built::failed(current, "there is no body to shell") };
        if let Err(error) = s.check_thickness() {
            return Built::failed(current, error);
        }
        if s.open_faces.is_all() {
            let thickness = s.thickness.constant().expect("validated all-faces thickness");
            return match self.kernel.shell_all_faces(body, thickness) {
                Ok(()) => Built::pass(FeatureStatus::Ok, None),
                Err(error) => Built::failed(current, feature_error(error)),
            };
        }
        let mut repairs = Vec::new();
        let mut faces = Vec::new();
        for (i, reference) in s.open_faces.picked().iter().enumerate() {
            match self.resolve_picked_faces(reference, body) {
                Ok(found) => add_new(&mut faces, found),
                Err(repair) => repairs.push(RepairNeeded { slot: ReferenceSlot::Face { index: i as u32 }, ..repair }),
            }
        }
        if !repairs.is_empty() {
            return Built::pass(FeatureStatus::RepairNeeded(repairs), current);
        }
        let Some(thickness) = s.thickness.faceless() else {
            return Built::failed(current, "Wall thickness is a constant or a linear grade.");
        };
        let result = self.kernel.shell_with_grade(&OpTag::new(format!("{}.shell", f.id)), body, &faces, thickness);
        if let Ok(r) = &result
            && let Some(refusal) = shell_refusal(r)
        {
            let _ = self.kernel.release(r.body);
            return Built::failed(current, refusal);
        }
        self.finish(result, current, |r| self.distance_names(r, body, true))
    }

    fn build_offset(&self, f: &Feature, o: &crate::OffsetFeature, current: Option<BodyId>) -> Built {
        let Some(body) = current else { return Built::failed(current, "There is no body to offset") };
        let result = self.kernel.offset(&OpTag::new(format!("{}.offset", f.id)), body, o.distance);
        self.finish(result, current, |r| self.distance_names(r, body, false))
    }

    /// Lays the sketch's closed region onto the picked face. The kernel takes one region,
    /// with its holes.
    fn build_wrap(&self, f: &Feature, w: &crate::WrapFeature, current: Option<BodyId>) -> Built {
        let Some(body) = current else { return Built::failed(current, "Wrap needs a body to wrap onto") };
        let Some(face) = &w.face else { return Built::failed(current, "Pick the face to wrap onto") };
        let face = match self.resolve_face(face, body) {
            Ok(face) => face,
            Err(repair) => {
                let repair = RepairNeeded { slot: ReferenceSlot::Face { index: 0 }, ..repair };
                return Built::pass(FeatureStatus::RepairNeeded(vec![repair]), current);
            }
        };
        let input = match self.profile_input(w.sketch, current) {
            Ok(input) => input,
            Err(refused) => return *refused,
        };
        let sk = input.sketch.as_ref().expect("a profile input is a built sketch");
        let region = match &sk.regions {
            Ok(regions) if regions.len() == 1 => &regions[0],
            _ => return Built::failed(current, "Wrap one closed region. Put each other region in a sketch of its own"),
        };
        let params = soliddraft_kernel_api::Wrap { mode: w.mode, height: w.height };
        let tag = |step: &str| OpTag::new(format!("{}.{step}", f.id));
        let result =
            self.kernel.create_body_from_profile(&tag("profile"), &region.to_profile(sk.plane)).and_then(|sheet| {
                let wrapped = self.kernel.wrap(&tag("wrap"), body, sheet.body, face, &params);
                let _ = self.kernel.release(sheet.body);
                wrapped
            });
        self.finish(result, current, |_| Vec::new())
    }

    fn build_thicken(&self, f: &Feature, t: &crate::ThickenFeature, current: Option<BodyId>) -> Built {
        let Some(body) = current else { return Built::failed(current, "There is no body with faces to thicken") };
        let mut faces = Vec::new();
        let mut repairs = Vec::new();
        for (i, face) in t.faces.iter().enumerate() {
            match self.resolve_picked_faces(face, body) {
                Ok(found) => add_new(&mut faces, found),
                Err(repair) => repairs.push(RepairNeeded { slot: ReferenceSlot::Face { index: i as u32 }, ..repair }),
            }
        }
        if !repairs.is_empty() {
            return Built::pass(FeatureStatus::RepairNeeded(repairs), current);
        }
        if let Err(error) = t.thickness.check_thickness() {
            return Built::failed(current, error);
        }
        let Some(thickness) = t.thickness.faceless() else {
            return Built::failed(current, "Wall thickness is a constant or a linear grade.");
        };
        let result =
            self.kernel.thicken_with_grade(&OpTag::new(format!("{}.thicken", f.id)), body, faces, thickness, t.side);
        self.finish(result, current, |r| self.distance_names(r, body, false))
    }

    fn distance_names(&self, r: &OpResult, body: BodyId, shell: bool) -> Vec<NamedFace> {
        let view = self.view_of(body).ok();
        derived::at_distance(
            &r.record,
            &Sources::new(view.as_deref(), &self.name_map()),
            || self.view_of(r.body).ok(),
            shell,
        )
    }

    fn build_lattice(&self, f: &Feature, l: &LatticeFeature, current: Option<BodyId>) -> Built {
        let Some(body) = current else { return Built::failed(current, "there is no body to lattice") };
        let (Some(cell), Some(cell_size_mm), Some(radius_mm)) = (l.cell, l.cell_size_mm, &l.radius_mm) else {
            return Built::failed(current, "lattice is missing cell size and density; configure the cell");
        };
        let radius_mm = match self.resolve_grade(radius_mm, body) {
            Ok(grade) => grade,
            Err(repairs) => return Built::pass(FeatureStatus::RepairNeeded(repairs), current),
        };
        let params = Lattice {
            cell,
            cell_size_mm,
            radius_mm,
            frame: l.frame,
            accuracy_mm: l.accuracy_mm,
            min_detail_mm: l.min_detail_mm,
        };
        let result = self.kernel.lattice(&OpTag::new(format!("{}.lattice", f.id)), body, &params);
        self.finish_field(result, current)
    }

    fn build_gyroid(&self, f: &Feature, g: &GyroidFeature, current: Option<BodyId>) -> Built {
        let Some(body) = current else { return Built::failed(current, "there is no body for the gyroid") };
        let level = match self.resolve_grade(&g.level, body) {
            Ok(grade) => grade,
            Err(repairs) => return Built::pass(FeatureStatus::RepairNeeded(repairs), current),
        };
        let params = Gyroid {
            kind: g.kind,
            period_mm: g.period_mm,
            level,
            frame: g.frame,
            accuracy_mm: g.accuracy_mm,
            min_detail_mm: g.min_detail_mm,
        };
        let result = self.kernel.gyroid(&OpTag::new(format!("{}.gyroid", f.id)), body, &params);
        self.finish_field(result, current)
    }

    /// A field grade with its picked faces resolved on `body`, or a repair for each face
    /// that no longer resolves.
    fn resolve_grade(
        &self,
        grade: &crate::FieldGrade,
        body: BodyId,
    ) -> Result<soliddraft_kernel_api::Grade, Vec<RepairNeeded>> {
        let mut ids = Vec::new();
        let mut repairs = Vec::new();
        for (i, face) in grade.picked_faces().iter().enumerate() {
            match self.resolve_face(face, body) {
                Ok(id) => ids.push(id),
                Err(repair) => repairs.push(RepairNeeded { slot: ReferenceSlot::Face { index: i as u32 }, ..repair }),
            }
        }
        if !repairs.is_empty() {
            return Err(repairs);
        }
        Ok(grade.try_map_faces(|i, _| Ok::<_, std::convert::Infallible>(ids[i])).unwrap_or_else(|never| match never {}))
    }

    /// The faces a body edit picks, found in `body`. A projected imprint divides every
    /// piece of each face picked for it, as Catallax's face patterns do, so a face an
    /// earlier imprint divided takes the next one whole. Any other pick names one face.
    fn shape_faces(
        &self,
        edit: &crate::ShapeEdit,
        body: BodyId,
    ) -> Result<ShapeEdit<u32, FaceId>, Vec<(usize, RepairNeeded)>> {
        let ShapeEdit::ImprintPath { path, direction, faces } = edit else {
            return edit.clone().try_map_faces(|face| self.resolve_face(&face, body));
        };
        let mut found = Vec::new();
        let mut lost = Vec::new();
        for (index, face) in faces.iter().enumerate() {
            match self.resolve_face_pieces(face, body) {
                Ok(pieces) => {
                    found.extend(pieces.into_iter().filter(|piece| !found.contains(piece)).collect::<Vec<_>>())
                }
                Err(repair) => lost.push((index, repair)),
            }
        }
        if !lost.is_empty() {
            return Err(lost);
        }
        Ok(ShapeEdit::ImprintPath { path: path.clone(), direction: *direction, faces: found })
    }

    /// A terminal field names one display region and no analytic face.
    fn finish_field(&self, result: KernelResult<OpResult>, current: Option<BodyId>) -> Built {
        self.finish(result, current, |r| {
            let origin = Origin { tag: r.record.tag.clone(), role: FaceRole::Other };
            vec![NamedFace::new(origin, Generator::Other, 0)]
        })
    }

    /// The last rebuild's repair record, including a declined import with no body.
    pub fn import_record(&self, id: FeatureId) -> Option<&soliddraft_kernel_api::RepairRecord> {
        Some(&self.imported(id)?.record)
    }

    pub(crate) fn imported(&self, id: FeatureId) -> Option<&Imported> {
        self.built.get(self.built_index(id)?)?.import_record.as_ref()
    }

    /// What to tell the user of the imports another reader made when the part was saved,
    /// once each is built, in tree order.
    pub fn import_notes(&self) -> Vec<(FeatureId, ImportNote)> {
        let built = self.features.iter().filter(|f| self.imported(f.id).is_some());
        built.filter_map(|f| Some((f.id, self.readings.note(f.id, &f.kind)?))).collect()
    }

    /// The first ordinal free for a face of import `id`: past every one a face of its file
    /// has had, shown now or not.
    pub fn next_import_face(&self, id: FeatureId) -> u32 {
        self.feature(id).map_or(0, |f| self.readings.next_face(id, &f.kind))
    }

    /// How far the fitted scan `id` lies from its part, as the fit measured it.
    pub fn scan_deviation(&self, id: FeatureId) -> Option<&ScanDeviation> {
        self.readings.deviation(id, &self.feature(id)?.kind)
    }

    /// Keeps how far the fitted scan `id` lies from the part its feature now holds. Not an
    /// undoable command: the distances describe the fit and change nothing in the part.
    pub fn keep_scan_deviation(&mut self, id: FeatureId, deviation: ScanDeviation) -> Result<(), String> {
        let journal =
            self.journal_command(|| serde_json::json!({"op":"keep_scan_deviation", "id":id, "deviation":deviation}));
        journal.finish((|| {
            let kind = &self.features.iter().find(|f| f.id == id).ok_or("the scan is gone")?.kind;
            let kept = self.readings.keep_deviation(id, kind, deviation);
            kept.then_some(()).ok_or_else(|| "the scan has no fitted part".to_owned())
        })())
    }

    /// Measures a newly built import, outside the work its build may do. The reader that
    /// made the saved body makes the same one again, so its size still holds.
    fn measure_import(&self, f: &Feature, built: &mut Built) {
        let (Some(body), Some(imported)) = (built.owned, &mut built.import_record) else { return };
        let Some(now) = &mut imported.reading else { return };
        let saved = self.readings.reading(f.id, &f.kind);
        now.measured = saved
            .and_then(|saved| saved.size_for(now))
            .or_else(|| Measured::of(self.kernel.as_ref(), body, imported.tolerance_mm));
    }

    /// Keeps what the build of a feature that reads a file says of it, and gives the faces
    /// the names the part has for them.
    fn settle_reading(&mut self, f: &Feature, built: &mut Built) {
        let Some(body) = built.owned.filter(|_| crate::import_record::reads_files(std::slice::from_ref(f))) else {
            return;
        };
        let mut readings = std::mem::take(&mut self.readings);
        readings.settle(
            f,
            built.import_record.as_ref(),
            &mut built.names,
            &self.kernel.backend().version,
            || self.kernel.shared_topology(body).ok(),
            || self.stored_face_refs().into_iter().map(|(_, r)| r).filter(|r| r.feature == f.id).collect(),
        );
        self.readings = readings;
    }

    fn import_request<'a>(
        &self,
        f: &Feature,
        i: &'a ImportStepFeature,
        decisions: &'a [soliddraft_kernel_api::Decision],
    ) -> ImportStepRequest<'a> {
        static OPTIONS: LazyLock<ImportOptions> = LazyLock::new(ImportOptions::default);
        let saved = self.readings.reading(f.id, &f.kind);
        ImportStepRequest {
            source_solid: i.source_solid.as_deref(),
            name: &i.source_name,
            source: &i.source,
            sha256: &i.sha256,
            options: &OPTIONS,
            decisions,
            route: saved.map(|saved| saved.route),
            was_exact: saved.is_some_and(Reading::exact),
            numbering: self.readings.numbering(f.id, &f.kind),
            pose: i.pose.as_ref(),
        }
    }

    fn build_import(&self, f: &Feature, i: &ImportStepFeature, current: Option<BodyId>) -> Built {
        if current.is_some() {
            return Built::failed(current, "an imported body must come first in the part");
        }
        if !i.hash_matches() {
            return Built::failed(current, "the imported file does not match its sha256");
        }
        let decisions = match i.kernel_decisions() {
            Ok(d) => d,
            Err(message) => return Built::failed(current, message),
        };
        let request = self.import_request(f, i, &decisions);
        match self.kernel.import_source(i.format, &OpTag::new(format!("{}.import", f.id)), &request) {
            Ok(mut r) => {
                let release = |r: &ImportStepResult| {
                    for b in &r.bodies {
                        let _ = self.kernel.release(b.result.body);
                    }
                };
                if !r.left_open.is_empty() {
                    release(&r);
                    // A solid the file leaves unnamed is known by its entity number, such as
                    // #178, which means nothing in the tree.
                    let numbered = |name: &String| {
                        name.strip_prefix('#').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    };
                    let names = match r.left_open.as_slice() {
                        [one] if numbered(one) => "The solid is".to_owned(),
                        all if all.iter().all(numbered) => "The solids are".to_owned(),
                        all => all.join(", "),
                    };
                    let mut built = Built::failed(
                        current,
                        format!(
                            "{names} not imported until the gap is resolved: a declined or unanswered repair leaves the solid open and unbuilt. The original file was never changed"
                        ),
                    );
                    built.import_record =
                        Some(Imported { record: r.record, reading: None, earlier: Vec::new(), tolerance_mm: None });
                    return built;
                }
                if r.bodies.len() != 1 {
                    release(&r);
                    return Built::failed(current, "Choose one source solid for each imported body.");
                }
                let ImportedBody { name, result, tolerance_mm, earlier_faces } = r.bodies.remove(0);
                let body = result.body;
                let reading = Reading {
                    body: name,
                    reader: Some(self.kernel.backend().version),
                    route: r.record.route(),
                    measured: None,
                };
                Built {
                    body_key: 0,
                    consumed_tool: None,
                    status: FeatureStatus::Ok,
                    output: Some(body),
                    owned: Some(body),
                    names: imported_names(&result.record).into(),
                    sketch: None,
                    plane: None,
                    version: 0,
                    work_used: None,
                    unfinished: false,
                    sheet: None,
                    import_record: Some(Imported {
                        record: r.record,
                        reading: Some(reading),
                        earlier: earlier_faces,
                        tolerance_mm,
                    }),
                }
            }
            Err(err) => Built::failed(current, feature_error(err)),
        }
    }

    fn build_direct_face(&self, f: &Feature, params: &DirectFaceFeature, current: Option<BodyId>) -> Built {
        let Some(body) = current else { return Built::failed(current, "Pick a face on an imported STEP body") };
        let Some(face) = &params.face else { return Built::failed(current, "Pick a face to edit") };
        let repair = |r, index| {
            Built::pass(
                FeatureStatus::RepairNeeded(vec![RepairNeeded { slot: ReferenceSlot::Face { index }, ..r }]),
                current,
            )
        };
        let face = match self.resolve_face(face, body) {
            Ok(face) => face,
            Err(r) => return repair(r, 0),
        };
        let edit = match &params.edit {
            DirectFaceOperation::Delete => FaceEdit::Delete,
            DirectFaceOperation::DeleteRound => FaceEdit::DeleteRound,
            DirectFaceOperation::DeleteHole => FaceEdit::DeleteHole,
            DirectFaceOperation::Move { translation, turn } => {
                FaceEdit::Move { translation: *translation, turn: *turn }
            }
            DirectFaceOperation::Offset { distance } => FaceEdit::Offset { distance: *distance },
            DirectFaceOperation::Replace { plane: Some(plane), .. } => match self.plane_of(plane, body) {
                Ok(plane) => FaceEdit::ReplacePlane { origin: plane.origin, normal: plane.normal },
                Err(r) => return Built::pass(FeatureStatus::RepairNeeded(vec![*r]), current),
            },
            DirectFaceOperation::Replace { support, plane: None } => {
                let Some(support) = support else {
                    return Built::failed(current, "Pick the replacement face or plane");
                };
                let support = match self.resolve_face(support, body) {
                    Ok(support) => support,
                    Err(r) => return repair(r, 1),
                };
                if face == support {
                    return Built::failed(current, "Pick a different face as the replacement");
                }
                FaceEdit::Replace { support }
            }
        };
        let result = self.kernel.edit_imported_face(&OpTag::new(format!("{}.direct_face", f.id)), body, face, edit);
        self.finish(result, current, |_| Vec::new())
    }

    fn build_draft(&self, f: &Feature, d: &DraftFeature, current: Option<BodyId>) -> Built {
        let Some(body) = current else { return Built::failed(current, "there is no body to draft") };
        if d.faces.is_empty() {
            return Built::failed(current, "the draft has no faces");
        }
        let mut repairs = Vec::new();
        let mut faces = Vec::new();
        for (i, r) in d.faces.iter().enumerate() {
            match self.resolve_picked_faces(r, body) {
                Ok(found) => add_new(&mut faces, found),
                Err(r) => repairs.push(RepairNeeded { slot: ReferenceSlot::Face { index: i as u32 }, ..r }),
            }
        }
        let neutral = match self.plane_of(&d.neutral, body) {
            Ok(p) => Some(p),
            Err(r) => {
                repairs.push(*r);
                None
            }
        };
        let chosen = match d.pull.as_ref().map(|r| self.pull_of(r, body)).transpose() {
            Ok(direction) => Some(direction),
            Err(r) => {
                repairs.push(*r);
                None
            }
        };
        let (neutral, chosen) = match (neutral, chosen) {
            (Some(neutral), Some(chosen)) if repairs.is_empty() => (neutral, chosen),
            _ => return Built::pass(FeatureStatus::RepairNeeded(repairs), current),
        };
        let pull = chosen.unwrap_or(neutral.normal);
        let pull = if d.reverse { -pull } else { pull };
        let params = Draft { pull, neutral_origin: neutral.origin, neutral_normal: neutral.normal, angle_deg: d.angle };
        let result = self.kernel.draft(&OpTag::new(format!("{}.draft", f.id)), body, &faces, &params);
        self.finish(result, current, |_| Vec::new())
    }
}

/// A feature a pattern or a mirror copies: its place in the tree, the body it left and the
/// body it worked on, none for the feature that began the part.
struct Copied {
    index: usize,
    result: BodyId,
    before: Option<BodyId>,
}

/// The points that fix an edge's curve, run either way. A polyline is a sample, not a curve.
fn landmarks(curve: &Curve3) -> Option<Vec<Vec3>> {
    Some(match curve {
        Curve3::Line { a, b } => vec![*a, *b],
        Curve3::Circle { center, normal, radius } => {
            vec![*center, *center + *normal * *radius, *center - *normal * *radius]
        }
        Curve3::Arc { center, normal, x_axis, radius, start_deg, end_deg } => {
            let at = |degrees: f64| {
                let (sin, cos) = degrees.to_radians().sin_cos();
                *center + (*x_axis * cos + normal.cross(*x_axis) * sin) * *radius
            };
            vec![*center, at(*start_deg), at(f64::midpoint(*start_deg, *end_deg)), at(*end_deg)]
        }
        Curve3::Nurbs { points, .. } => points.clone(),
        Curve3::Polyline { .. } => return None,
    })
}

/// Adds the faces of `found` that `faces` does not have yet.
fn add_new(faces: &mut Vec<FaceId>, found: Vec<FaceId>) {
    for face in found {
        if !faces.contains(&face) {
            faces.push(face);
        }
    }
}

pub(crate) fn kernel_repair(slot: ReferenceSlot, e: KernelError) -> RepairNeeded {
    RepairNeeded { slot, reason: RepairReason::Missing, message: e.to_string(), candidates: Vec::new() }
}

/// Ordinals: faces with the same generator are ranked by the region that made them. A
/// region makes each generator once, so the rank never depends on geometry.
/// The face and frame a hole is drilled from, for the cuts of a stepped hole.
struct Drilling<'a> {
    body: BodyId,
    face: FaceId,
    plane: Plane,
    direction: Vec3,
    flip: bool,
    points: &'a [soliddraft_sketch::P2],
}

impl Drilling<'_> {
    /// A placement `depth` below this centre's mouth, on the exact axis of the face it
    /// was drawn on.
    fn near(&self, p: &soliddraft_sketch::P2, depth: f64) -> HolePlacement {
        let mouth = self.plane.origin + self.plane.x_dir * p.u + self.plane.y_dir() * p.v;
        HolePlacement {
            point: mouth + self.direction * depth,
            direction: self.direction,
            on_face: (!self.flip).then_some(FacePoint { face: self.face, u: p.u, v: p.v, depth, of: Some(self.body) }),
        }
    }
}

/// Where one hole's core comes out of the body.
struct Exit {
    face: FaceId,
    u: f64,
    v: f64,
    point: Vec3,
    /// From the near mouth, along the hole.
    depth: f64,
}

impl Exit {
    /// A far stage's placement `depth` in from this exit, drilled back toward the near end.
    fn far(&self, cored: BodyId, drilled: &Drilling<'_>, depth: f64) -> HolePlacement {
        HolePlacement {
            point: self.point - drilled.direction * depth,
            direction: -drilled.direction,
            on_face: (!drilled.flip).then_some(FacePoint {
                face: self.face,
                u: self.u,
                v: self.v,
                depth,
                of: Some(cored),
            }),
        }
    }
}

/// The cut for one stage of a stepped hole. A bore is a blind hole of its own; a cone is
/// a countersink whose shank stays inside the stage it sits on, of `inner` diameter and
/// reaching `length` past the cone's start.
fn stage_hole(
    stage: crate::hole_stack::StackStage,
    placements: Vec<HolePlacement>,
    inner: f64,
    length: f64,
) -> Result<Hole, String> {
    use crate::hole_stack::StageShape;
    Ok(match stage.shape {
        StageShape::Bore { diameter, depth } | StageShape::Spotface { diameter, depth } => {
            Hole { placements, diameter, depth: HoleDepth::Blind { depth }, tip: HoleTip::Flat, head: None }
        }
        StageShape::Cone { diameter, angle_deg } => {
            let cut = crate::hole_stack::cone_cut(diameter, angle_deg, inner, length)?;
            Hole {
                placements,
                diameter: cut.shank,
                depth: HoleDepth::Blind { depth: cut.depth },
                tip: HoleTip::Flat,
                head: Some(HoleHead::Countersink { diameter, angle_deg }),
            }
        }
    })
}

/// The hole faces an operation made, named by `generator`.
fn hole_faces(
    r: &OpResult,
    generator: impl Fn(u32, soliddraft_kernel_api::HolePart) -> Generator,
) -> Vec<(Origin, Generator, usize)> {
    r.record
        .face_roles
        .iter()
        .filter_map(|o| match o.role {
            FaceRole::Hole { placement, part } => {
                Some((Origin { tag: r.record.tag.clone(), role: o.role.clone() }, generator(placement, part), 0))
            }
            _ => None,
        })
        .collect()
}

pub(crate) fn number(mut faces: Vec<(Origin, Generator, usize)>) -> Vec<NamedFace> {
    faces.sort_by_key(|f| (f.1.clone(), f.2));
    let mut counts: HashMap<Generator, u32> = HashMap::new();
    faces
        .into_iter()
        .map(|(origin, generator, _)| {
            let n = counts.entry(generator.clone()).or_default();
            let ordinal = *n;
            *n += 1;
            NamedFace::new(origin, generator, ordinal)
        })
        .collect()
}

/// The faces of an imported body, in the order of their names in the source file: `#17` before
/// `#40` before `#102`, and `t2`, named after a triangle, before `t10`. The first reading of a file gives its faces their
/// names in this order, so they read "Face 1", "Face 2" and so on; what the part keeps of
/// the file holds those names from then on.
fn imported_names(record: &HistoryRecord) -> Vec<NamedFace> {
    let mut faces: Vec<(u64, &str, &FaceRole)> = record
        .face_roles
        .iter()
        .filter_map(|o| match &o.role {
            FaceRole::Imported { key } => {
                // A file face read as several counts them on after its number: `#17/2`.
                let number = key.strip_prefix(['#', 't']).and_then(|n| n.split('/').next()?.parse().ok());
                Some((number.unwrap_or(u64::MAX), key.as_str(), &o.role))
            }
            _ => None,
        })
        .collect();
    faces.sort();
    faces.dedup();
    // Earlier builds had one name for a whole mesh.
    let before = (record.op == soliddraft_kernel_api::OpKind::ImportMesh)
        .then(|| Before { group: Some(derived::MESH.into()), ordinal: None });
    let named = |(rank, (_, _, role)): (usize, (u64, &str, &FaceRole))| NamedFace {
        before: before.clone(),
        ..NamedFace::new(Origin { tag: record.tag.clone(), role: role.clone() }, Generator::Other, rank as u32)
    };
    faces.into_iter().enumerate().map(named).collect()
}

/// Why a shell's result is refused. A wall at least as thick as the part leaves no hollow:
/// the solid comes back as it was, with no inner wall, which is not the shell asked for.
/// The editor's preview and the rebuild refuse it alike.
pub fn shell_refusal(r: &OpResult) -> Option<&'static str> {
    let walls = r.record.face_roles.iter().any(|o| matches!(o.role, FaceRole::Offset { .. }));
    (!walls).then_some("The wall is too thick to hollow this part. Use a thinner wall.")
}

/// Distance along `dir` from `origin` to reach cleanly past `bbox`.
fn through_reach(bbox: &Aabb, origin: Vec3, dir: Vec3) -> f64 {
    let (lo, hi) = (bbox.min, bbox.max);
    let reach = (0..8)
        .map(|c| {
            let corner = Vec3::new(
                if c & 1 == 0 { lo.x } else { hi.x },
                if c & 2 == 0 { lo.y } else { hi.y },
                if c & 4 == 0 { lo.z } else { hi.z },
            );
            (corner - origin).dot(dir)
        })
        .fold(f64::NEG_INFINITY, f64::max);
    if reach <= 1e-9 { 0.0 } else { reach + 1.0 + 0.01 * bbox.diagonal() }
}

/// Exact stadium (oblong slot) closed CCW profile centred at `(cu, cv)` on `plane`,
/// with width `width` (diameter of end semicircles), centre-to-centre `length`, rotated
/// counter-clockwise by `angle_deg` degrees.
fn stadium_profile(plane: Plane, cu: f64, cv: f64, width: f64, length: f64, angle_deg: f64) -> Profile {
    let norm = angle_deg.rem_euclid(360.0);
    let (cos, sin) = if (norm - 0.0).abs() < 1e-12 || (norm - 360.0).abs() < 1e-12 {
        (1.0, 0.0)
    } else if (norm - 90.0).abs() < 1e-12 {
        (0.0, 1.0)
    } else if (norm - 180.0).abs() < 1e-12 {
        (-1.0, 0.0)
    } else if (norm - 270.0).abs() < 1e-12 {
        (0.0, -1.0)
    } else {
        let rad = angle_deg.to_radians();
        (rad.cos(), rad.sin())
    };
    let r = width * 0.5;
    let half = length * 0.5;
    let c1 = Point2::new(cu - cos * half, cv - sin * half);
    let c2 = Point2::new(cu + cos * half, cv + sin * half);
    let perp_u = -sin * r;
    let perp_v = cos * r;
    let p1 = Point2::new(c1.u - perp_u, c1.v - perp_v);
    let p2 = Point2::new(c2.u - perp_u, c2.v - perp_v);
    let p3 = Point2::new(c2.u + perp_u, c2.v + perp_v);
    let p4 = Point2::new(c1.u + perp_u, c1.v + perp_v);
    use soliddraft_kernel_api::{Loop, Segment};
    Profile {
        plane,
        outer: Loop(vec![
            Segment::Line { from: p1, to: p2 },
            Segment::Arc { center: c2, from: p2, to: p3, clockwise: false },
            Segment::Line { from: p3, to: p4 },
            Segment::Arc { center: c1, from: p4, to: p1, clockwise: false },
        ]),
        holes: Vec::new(),
    }
}

/// The sketch plane on a planar face: origin at the world origin projected onto the
/// face, X horizontal for a face that is not horizontal, else the world X axis. The
/// Catallax adapter builds this frame again in exact numbers for hole centres.
pub fn plane_on_face(normal: Vec3, point: Vec3) -> Plane {
    let n = normal;
    let x_dir = if n.z.abs() < 1.0 - 1e-9 {
        Vec3::Z.cross(n).normalized().expect("not parallel to Z")
    } else {
        (Vec3::X - n * Vec3::X.dot(n)).normalized().expect("parallel to Z")
    };
    Plane { origin: n * point.dot(n), normal: n, x_dir }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_planes_have_upright_frames() {
        let p = plane_on_face(-Vec3::Y, Vec3::new(3.0, -45.0, 7.0));
        assert!(p.is_well_formed());
        assert!(p.origin.distance(Vec3::new(0.0, -45.0, 0.0)) < 1e-12);
        assert!(p.x_dir.distance(Vec3::X) < 1e-12 && p.y_dir().distance(Vec3::Z) < 1e-12);
        let top = plane_on_face(Vec3::Z, Vec3::new(5.0, 5.0, 10.0));
        assert!(top.origin.distance(Vec3::new(0.0, 0.0, 10.0)) < 1e-12);
        assert!(top.x_dir.distance(Vec3::X) < 1e-12 && top.y_dir().distance(Vec3::Y) < 1e-12);
        let right = plane_on_face(Vec3::X, Vec3::new(60.0, 1.0, 1.0));
        assert!(right.x_dir.distance(Vec3::Y) < 1e-12 && right.y_dir().distance(Vec3::Z) < 1e-12);
    }
}
