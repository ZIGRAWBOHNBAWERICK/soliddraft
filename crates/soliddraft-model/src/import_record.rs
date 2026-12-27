//! What a part keeps of the bodies it reads from files, beside the features that read them.
//!
//! An imported body is always built from the file the part holds, by the reader this
//! version has. What a reader made of the file belongs to that reading and not to the
//! part: who read it, how large the body came out, how closely it is known. It is kept
//! only to notice, and to say, that another version read the file differently, and it
//! never stops a part from opening. A fitted scan's sampled distances are kept here too.
//!
//! The one thing here that references rely on is which name each face of the file has. A
//! name is given to a face's own number in the file the first time a reader shows that
//! face, and never to another one, so a reader that finds more faces, or fewer, moves none.
//!
//! A record is found by its feature and that feature's definition. Undo and
//! configurations put definitions back, and each finds its own record again. None of it is
//! in a definition, so no hash, comparison, undo step or rebuild key holds any.
//!
//! What a part last read from another part of an assembly is no such record. The part holds
//! nothing to read it from again, and it decides the shape, so it is an input like a typed
//! dimension and stays in the sketch that uses it (see [`crate::context`]).
//!
//! Parts saved before `soliddraft-part/17` kept everything the reader had measured inside
//! the feature. That is read for which reader made the body and how it numbered the
//! faces; the rest is ignored.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use soliddraft_kernel_api::scan::ScanDeviation;
use soliddraft_kernel_api::{
    Amount, Approval, BodyId, BodyKind, EarlierFace, EarlierNumbering, FaceInfo, FaceRole, ImportFormat, ImportRoute,
    Kernel, MassEstimate, RepairRecord, SurfaceKind, TessellationParams, Topology,
};

use crate::feature::{Feature, FeatureId, FeatureKind, ImportStepFeature, InheritedName};
use crate::reference::{FaceRef, Generator, NamedFace};

/// What one reader made of an import. The hash of its file is the feature's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    /// The body's name in the file.
    pub body: String,
    /// The version of the reader that made it. Parts saved before it was kept take it
    /// from the kernel their file names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reader: Option<String>,
    /// Which of the readers made it.
    pub route: ImportRoute,
    /// How large it came out. Absent in parts saved before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<Measured>,
}

impl Reading {
    /// Whether the same reader made both. Two readers of one version read a file each in
    /// their own way, so the version alone does not say so.
    fn same_reader(&self, other: &Reading) -> bool {
        self.reader.is_some() && self.reader == other.reader && self.route == other.route
    }

    /// Whether the body was known exactly.
    pub(crate) fn exact(&self) -> bool {
        self.measured.is_some_and(|measured| measured.tolerance_mm.is_none())
    }

    /// The size measured of this body, when `now` is the same one read again.
    pub(crate) fn size_for(&self, now: &Reading) -> Option<Measured> {
        self.measured.filter(|_| self.same_reader(now) && self.has_volume())
    }

    fn has_volume(&self) -> bool {
        self.measured.is_some_and(|measured| measured.volume_mm3.is_some())
    }
}

/// The size of an imported body.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measured {
    /// The volume it encloses. Zero for a sheet, and absent when it could not be measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_mm3: Option<f64>,
    /// Its bounding box: the smallest corner, then the largest.
    pub bounds_mm: [[f64; 3]; 2],
    /// Its largest tolerance. Absent for an exact body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance_mm: Option<f64>,
    /// How far the measured surface may lie from the body's own.
    pub measured_within_mm: f64,
    /// Its surface area, known only where the body was measured.
    #[serde(skip)]
    pub(crate) area_mm2: f64,
}

/// The name a part gives one face of a file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FaceName {
    /// The feature's own, by its ordinal.
    Own(u32),
    /// Kept from the file this one replaced.
    Kept(InheritedName),
}

impl FaceName {
    /// The generator and ordinal references know the face by. `own` generates the faces
    /// the feature names itself.
    fn full(&self, own: &Generator) -> (Generator, u32) {
        match self {
            FaceName::Own(ordinal) => (own.clone(), *ordinal),
            FaceName::Kept(kept) => (kept.generator.clone(), kept.ordinal),
        }
    }
}

/// The names of a file's faces by their numbers in the file. A face keeps its name for
/// good, also while a reader does not show it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FaceNames {
    /// The names given so far.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    names: BTreeMap<String, FaceName>,
    /// The first ordinal free for a face without one: past every ordinal the part has
    /// used, so none takes the number of a face a reference may still mean.
    #[serde(default)]
    next: u32,
    /// Whether a part saved with these names was then read by another reader. A reference
    /// may be older than that, and hold no kind for a face whose surface that reader had no
    /// name for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    reread: bool,
    /// How an earlier part numbered the faces, until its names are worked out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    earlier: Option<EarlierNames>,
}

/// How a part that kept no names numbered the faces of a file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct EarlierNames {
    order: EarlierOrder,
    /// The reader whose faces were numbered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reader: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<ImportRoute>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EarlierOrder {
    /// By their numbers in the file.
    Numbered,
    /// In the file's order.
    Listed,
    /// By place in the file's order, sorted as text.
    Text,
}

/// What a rebuild made of an import.
#[derive(Clone, Debug)]
pub(crate) struct Imported {
    /// What the reader did to the file.
    pub record: RepairRecord,
    /// What the part keeps of it. `None` when no body was made.
    pub reading: Option<Reading>,
    /// The faces in the order an earlier part numbered them.
    pub earlier: Vec<EarlierFace>,
    /// The body's largest tolerance. `None` for an exact body.
    pub tolerance_mm: Option<f64>,
}

/// What to tell the user of an import that another reader made when the part was saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportNote {
    /// The note, in full sentences.
    pub message: String,
    /// Whether the body differs from the saved one by more than both are known to, or
    /// can no longer be told not to.
    pub changed: bool,
}

/// A reading, with the repair answers it was made with.
#[derive(Clone, Debug, PartialEq)]
struct Answered {
    answers: BTreeMap<String, String>,
    reading: Reading,
}

/// What a part keeps of one definition of a feature that reads a file.
#[derive(Clone, Debug, Default)]
struct Record {
    /// The reading the part's file held when it was opened.
    opened: Option<Answered>,
    /// The last reading of this session.
    now: Option<Answered>,
    /// How far a fitted scan lies from its part.
    deviation: Option<Arc<ScanDeviation>>,
    faces: FaceNames,
}

impl Record {
    /// The reading made with `answers` that describes the body best. A body whose volume
    /// cannot be measured now does not replace one whose volume is known.
    fn reading(&self, answers: &BTreeMap<String, String>) -> Option<&Reading> {
        let with = |answered: &'_ Option<Answered>| answered.as_ref().is_some_and(|a| a.answers == *answers);
        let now = self.now.as_ref().filter(|_| with(&self.now)).map(|a| &a.reading);
        let opened = self.opened.as_ref().filter(|_| with(&self.opened)).map(|a| &a.reading);
        match (now, opened) {
            (Some(now), Some(opened)) if opened.has_volume() && !now.has_volume() => Some(opened),
            (now, opened) => now.or(opened),
        }
    }
}

/// One feature's entry in the part file.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct SavedRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    import: Option<Reading>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    deviation: Option<ScanDeviation>,
    faces: FaceNames,
}

/// The names a definition gives the faces of its file, before any reading.
struct FileFaces<'a> {
    /// What the faces it names itself are generated by.
    own: Generator,
    /// The names faces keep from the file this one replaced.
    kept: Option<&'a BTreeMap<String, InheritedName>>,
    /// The first ordinal for the others.
    from: u32,
    /// Tells this definition from any other the feature has had, repair answers aside.
    definition: String,
}

impl<'a> FileFaces<'a> {
    /// `None` for a feature that reads no body from a file.
    fn of(kind: &'a FeatureKind) -> Option<FileFaces<'a>> {
        match kind {
            FeatureKind::ImportStep(import) => {
                let definition = (
                    (&import.sha256, &import.source_solid, import.source_bound_names),
                    (&import.face_names, import.new_ordinals_from),
                );
                Some(FileFaces {
                    own: own_generator(import),
                    kept: Some(&import.face_names),
                    from: import.new_ordinals_from,
                    definition: crate::sha256_hex(&serde_json::to_vec(&definition).expect("names serialise")),
                })
            }
            FeatureKind::Scan(scan) => {
                let recipe = scan.fit_fingerprint()?;
                let own = Generator::Imported { sha256: recipe.clone().into_boxed_str() };
                Some(FileFaces { own, kept: None, from: 0, definition: recipe })
            }
            _ => None,
        }
    }
}

/// What a part keeps of every body it reads from a file, by feature and definition.
#[derive(Clone, Debug, Default)]
pub(crate) struct Readings(BTreeMap<(FeatureId, String), Arc<Record>>);

/// Whether a part with these features keeps readings of files.
pub(crate) fn reads_files(features: &[Feature]) -> bool {
    features.iter().any(|f| match &f.kind {
        FeatureKind::ImportStep(_) => true,
        FeatureKind::Scan(scan) => scan.fit.is_some(),
        _ => false,
    })
}

impl Readings {
    fn record(&self, id: FeatureId, kind: &FeatureKind) -> Option<&Record> {
        self.0.get(&(id, FileFaces::of(kind)?.definition)).map(Arc::as_ref)
    }

    /// The last reading of import `id` with the answers it has now.
    pub(crate) fn reading(&self, id: FeatureId, kind: &FeatureKind) -> Option<&Reading> {
        let FeatureKind::ImportStep(import) = kind else { return None };
        self.record(id, kind)?.reading(&import.decisions)
    }

    /// How the saved part numbered the faces, when a reader has to say what order that is.
    pub(crate) fn numbering(&self, id: FeatureId, kind: &FeatureKind) -> Option<EarlierNumbering> {
        match self.record(id, kind)?.faces.earlier.as_ref()?.order {
            EarlierOrder::Numbered => None,
            EarlierOrder::Listed => Some(EarlierNumbering::Listed),
            EarlierOrder::Text => Some(EarlierNumbering::Text),
        }
    }

    /// The first ordinal no face of `id` has had.
    pub(crate) fn next_face(&self, id: FeatureId, kind: &FeatureKind) -> u32 {
        self.record(id, kind).map_or(0, |record| record.faces.next)
    }

    /// What to say of import `id` now that it is built.
    pub(crate) fn note(&self, id: FeatureId, kind: &FeatureKind) -> Option<ImportNote> {
        let FeatureKind::ImportStep(import) = kind else { return None };
        let record = self.record(id, kind)?;
        let (opened, now) = (record.opened.as_ref()?, record.now.as_ref()?);
        (opened.answers == import.decisions && now.answers == import.decisions)
            .then(|| note(&import.source_name, &opened.reading, &now.reading))
            .flatten()
    }

    pub(crate) fn deviation(&self, id: FeatureId, kind: &FeatureKind) -> Option<&ScanDeviation> {
        self.record(id, kind)?.deviation.as_deref()
    }

    /// Keeps how far the fitted scan `id` lies from its part.
    pub(crate) fn keep_deviation(&mut self, id: FeatureId, kind: &FeatureKind, deviation: ScanDeviation) -> bool {
        let Some(faces) = FileFaces::of(kind).filter(|_| matches!(kind, FeatureKind::Scan(_))) else { return false };
        let record = Arc::make_mut(self.0.entry((id, faces.definition)).or_default());
        record.deviation = Some(Arc::new(deviation));
        true
    }

    /// Takes over what a fork that built the same definitions has read.
    pub(crate) fn adopt(&mut self, fork: &Readings) {
        self.0.extend(fork.0.iter().map(|(key, record)| (key.clone(), record.clone())));
    }

    /// Keeps what a build of `feature` read, and gives its faces, `names`, the names the
    /// part has for them. `refs` are the part's references to these faces, which say what
    /// an earlier part meant by its names.
    pub(crate) fn settle(
        &mut self,
        feature: &Feature,
        imported: Option<&Imported>,
        names: &mut [NamedFace],
        reader: &str,
        topology: impl FnOnce() -> Option<Arc<Topology>>,
        refs: impl FnOnce() -> Vec<FaceRef>,
    ) {
        let Some(file) = FileFaces::of(&feature.kind) else { return };
        let key = (feature.id, file.definition.clone());
        let mut record = self.0.get(&key).map(|record| (**record).clone()).unwrap_or_default();
        if let FeatureKind::ImportStep(import) = &feature.kind
            && let Some(reading) = imported.and_then(|imported| imported.reading.clone())
        {
            // A file that replaced another keeps the references to the faces they share.
            let replaced = || self.0.iter().any(|((id, _), record)| *id == feature.id && record.faces.reread);
            record.faces.reread |=
                record.opened.as_ref().is_some_and(|opened| !opened.reading.same_reader(&reading)) || replaced();
            record.now = Some(Answered { answers: import.decisions.clone(), reading });
        }
        let reread = record.faces.reread;
        let topology = (reread || record.faces.earlier.is_some()).then(topology).flatten();
        if let Some(topology) = topology.as_ref().filter(|_| reread) {
            let faces = topology.faces.iter().filter(|face| face.surface != SurfaceKind::Other);
            let stated: BTreeMap<&str, SurfaceKind> =
                faces.filter_map(|face| Some((source_number(face)?, face.surface))).collect();
            for name in names.iter_mut() {
                name.stated = imported_key(&name.origin.role).and_then(|key| stated.get(key)).copied();
            }
        }
        if let Some(earlier) = &record.faces.earlier {
            let Some(topology) = topology else { return };
            let tolerance = imported.and_then(|imported| imported.tolerance_mm).unwrap_or(0.0);
            let route = imported.and_then(|imported| Some(imported.reading.as_ref()?.route));
            let order: Vec<EarlierFace> = match earlier.order {
                EarlierOrder::Numbered => names
                    .iter()
                    .filter_map(|face| imported_key(&face.origin.role))
                    .map(|key| EarlierFace { key: Some(key.to_owned()), source: key.to_owned() })
                    .collect(),
                _ => imported.map(|imported| imported.earlier.clone()).unwrap_or_default(),
            };
            // The reader that numbered the faces shows the same ones again.
            let certain = earlier.order == EarlierOrder::Numbered
                && earlier.reader.as_deref() == Some(reader)
                && earlier.route == route;
            let within = 2.0 * (tolerance + MEASURED_WITHIN);
            let kept = keep_names(&file, &order, &refs(), &topology, (!certain).then_some(within));
            record.faces = FaceNames { reread, ..kept };
        }
        record.faces.give(&file, names);
        self.0.insert(key, Arc::new(record));
    }

    fn saved(&self, features: &[Feature]) -> BTreeMap<FeatureId, SavedRecord> {
        let saved = |f: &Feature| {
            let record = self.record(f.id, &f.kind)?;
            let import = self.reading(f.id, &f.kind).cloned();
            let deviation = record.deviation.as_deref().cloned();
            Some((f.id, SavedRecord { import, deviation, faces: record.faces.clone() }))
        };
        features.iter().filter_map(saved).collect()
    }

    /// What the part file keeps, for the definitions the part has now. `None` when that is
    /// nothing.
    pub(crate) fn to_value(&self, features: &[Feature]) -> Option<Value> {
        let saved = self.saved(features);
        (!saved.is_empty()).then(|| serde_json::to_value(saved).expect("readings always serialise"))
    }

    /// Reads back [`Readings::to_value`] for the features saved with it.
    pub(crate) fn from_value(value: Value, features: &[Feature]) -> Result<Readings, serde_json::Error> {
        let mut saved: BTreeMap<FeatureId, SavedRecord> = serde_json::from_value(value)?;
        let mut readings = Readings::default();
        for f in features {
            let Some(file) = FileFaces::of(&f.kind) else { continue };
            let Some(saved) = saved.remove(&f.id) else { continue };
            let record = Record {
                opened: answered(&f.kind, saved.import),
                now: None,
                deviation: saved.deviation.map(Arc::new),
                faces: saved.faces,
            };
            readings.0.insert((f.id, file.definition), Arc::new(record));
        }
        Ok(readings)
    }

    /// What a part from before `soliddraft-part/17` says of its files, inside the feature
    /// definitions of `truth`, its recipe. `reader` is the kernel that saved it.
    pub(crate) fn from_earlier(truth: &Value, features: &[Feature], reader: Option<&str>) -> Result<Readings, String> {
        let evidence = &truth["import_evidence"];
        // A part with configurations holds each definition twice, and versions differed in
        // which of the two they wrote the record to.
        let copies = [&truth["features"], &truth["configurations"]["base"]];
        let mut readings = Readings::default();
        for f in features {
            let Some(file) = FileFaces::of(&f.kind) else { continue };
            let definitions = copies.iter().filter_map(|copy| copy.as_array()).flatten();
            let mut definitions =
                definitions.filter(|saved| saved["id"].as_u64() == Some(u64::from(f.id.0))).map(|saved| &saved["kind"]);
            let mut record = Record::default();
            let mut earlier = EarlierNames { order: EarlierOrder::Numbered, reader: None, route: None };
            match &f.kind {
                FeatureKind::ImportStep(import) => {
                    if let Some(saved) = definitions.map(|kind| &kind["record"]).find(|saved| saved.is_object()) {
                        let (reading, order) = earlier_record(saved, evidence, import)?;
                        earlier.order = order;
                        earlier.route = reading.as_ref().map(|reading| reading.route);
                        record.opened = answered(
                            &f.kind,
                            reading.map(|reading| Reading { reader: reader.map(str::to_owned), ..reading }),
                        );
                    }
                }
                _ => {
                    record.deviation =
                        definitions.find_map(|kind| ScanDeviation::deserialize(&kind["fit"]).ok()).map(Arc::new);
                }
            }
            earlier.reader = reader.map(str::to_owned);
            // The faces of a mesh had no names of their own then.
            let mesh = matches!(&f.kind, FeatureKind::ImportStep(import) if import.format == ImportFormat::Mesh);
            record.faces.earlier = (!mesh).then_some(earlier);
            readings.0.insert((f.id, file.definition), Arc::new(record));
        }
        Ok(readings)
    }
}

fn answered(kind: &FeatureKind, reading: Option<Reading>) -> Option<Answered> {
    let FeatureKind::ImportStep(import) = kind else { return None };
    Some(Answered { answers: import.decisions.clone(), reading: reading? })
}

/// How closely an imported body is measured, in millimetres.
pub(crate) const MEASURED_WITHIN: f64 = 0.01;

impl Measured {
    /// Measures an imported body. `None` when it has no extent to measure.
    pub(crate) fn of(kernel: &dyn Kernel, body: BodyId, tolerance_mm: Option<f64>) -> Option<Measured> {
        let topology = kernel.shared_topology(body).ok()?;
        let (min, max) = (topology.bbox.min, topology.bbox.max);
        let bounds_mm = [[min.x, min.y, min.z], [max.x, max.y, max.z]];
        bounds_mm.iter().flatten().all(|v| v.is_finite()).then(|| Measured {
            volume_mm3: volume(kernel, body, &topology).filter(|volume| volume.is_finite()),
            bounds_mm,
            tolerance_mm,
            measured_within_mm: topology.display_chord_height.unwrap_or(0.0).max(MEASURED_WITHIN),
            area_mm2: topology.faces.iter().map(|face| face.area).sum(),
        })
    }

    /// How far a body of surface `area` may lie from the true one. A tolerance that could
    /// take up the whole body, one with no less volume than the area times the tolerance,
    /// says nothing of where the body is, so it allows nothing.
    fn known_within(&self, area: f64) -> f64 {
        let holds = |t: &f64| self.volume_mm3.is_none_or(|volume| volume == 0.0 || volume > t * area);
        self.tolerance_mm.filter(holds).unwrap_or(0.0) + self.measured_within_mm
    }

    /// How `now` differs from this by more than `within`, the sum of what the two are known
    /// to. An extent may move by that sum, and a volume by the sum over the whole area.
    fn differences(&self, now: &Measured, within: f64) -> Vec<String> {
        let mut out = Vec::new();
        match (self.volume_mm3, now.volume_mm3) {
            (Some(was), Some(is)) if (is - was).abs() > within * now.area_mm2 => {
                out.push(format!("its volume was {} and is now {}", measured_volume(was), measured_volume(is)));
            }
            (Some(was), None) => {
                out.push(format!("its volume was {} and could not be measured now", measured_volume(was)));
            }
            _ => {}
        }
        for (axis, name) in ["X", "Y", "Z"].iter().enumerate() {
            let [was, is] = [self, now].map(|m| [m.bounds_mm[0][axis], m.bounds_mm[1][axis]]);
            if (0..2).any(|end| (is[end] - was[end]).abs() > within) {
                out.push(format!(
                    "along {name} it reached from {} to {} mm and now reaches from {} to {} mm",
                    shown(was[0]),
                    shown(was[1]),
                    shown(is[0]),
                    shown(is[1])
                ));
            }
        }
        if self.tolerance_mm.is_none()
            && let Some(tolerance) = now.tolerance_mm
        {
            out.push(format!("it was exact and is now known to {} mm", shown(tolerance)));
        }
        out
    }
}

/// The volume a body encloses, zero for a sheet, or `None` when it cannot be drawn.
fn volume(kernel: &dyn Kernel, body: BodyId, topology: &Topology) -> Option<f64> {
    if topology.kind == BodyKind::Sheet {
        return Some(0.0);
    }
    let params = TessellationParams {
        chord_height: MEASURED_WITHIN,
        curve_angle_deg: 0.0,
        surface_angle_deg: 0.0,
        max_edge_length: 0.0,
        max_aspect_ratio: 0.0,
    };
    let mesh = kernel.preview(body, &params).ok()?;
    // Measured from a corner of the body, so a part far from the origin loses no digits.
    let from = topology.bbox.min;
    let corner = |index: u32| {
        let [x, y, z] = mesh.positions[index as usize].map(f64::from);
        [x - from.x, y - from.y, z - from.z]
    };
    let sixfold: f64 = mesh
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|triangle| {
            let [a, b, c] = triangle.map(corner);
            a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])
        })
        .sum();
    Some(sixfold / 6.0)
}

/// A length or volume to six significant digits.
/// A volume measured on a mesh, which is an estimate.
fn measured_volume(mm3: f64) -> String {
    let volume = Amount::from(mm3).marked(MassEstimate::default());
    format!("{} mm³{}", shown(mm3), volume.mark())
}

fn shown(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let digits = (5 - value.abs().log10().floor() as i32).clamp(0, 9) as usize;
    let text = format!("{value:.digits$}");
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_owned() } else { text }
}

/// What to say of an import of `file` that `opened` describes and `now` replaces.
fn note(file: &str, opened: &Reading, now: &Reading) -> Option<ImportNote> {
    if opened.same_reader(now) {
        return None;
    }
    let read = if opened.reader == now.reader {
        format!("{file} could not be read the way it was when the part was saved, so it was read another way.")
    } else {
        format!("{file} was saved by another version of SolidDraft, so it was read again.")
    };
    let Some(was) = &opened.measured else {
        return Some(ImportNote {
            message: format!("{read} The part was saved without the body's size, so the two could not be compared."),
            changed: false,
        });
    };
    let Some(is) = &now.measured else {
        return Some(ImportNote {
            message: format!(
                "{read} The body could not be measured, so it was not compared with the saved one. Check the features that use it."
            ),
            changed: true,
        });
    };
    let within = was.known_within(is.area_mm2) + is.known_within(is.area_mm2);
    let differences = was.differences(is, within);
    if !differences.is_empty() {
        return Some(ImportNote {
            message: format!(
                "{read} The body is not quite the saved one: {}. Check the features that use it.",
                differences.join("; ")
            ),
            changed: true,
        });
    }
    let volume =
        if was.volume_mm3.is_none() { " Its volume was not saved, so only its extent was compared." } else { "" };
    Some(ImportNote {
        message: format!("{read} The body matches the saved one to within {} mm.{volume}", shown(within)),
        changed: false,
    })
}

impl FaceNames {
    /// Gives each of `faces` the name its number has. A number without one takes the name
    /// it keeps from the replaced file, or the next free ordinal.
    fn give(&mut self, file: &FileFaces<'_>, faces: &mut [NamedFace]) {
        for face in faces {
            let Some(key) = imported_key(&face.origin.role) else { continue };
            let name = match self.names.get(key) {
                Some(name) => name.clone(),
                None => {
                    let name = match file.kept.and_then(|kept| kept.get(key)) {
                        Some(kept) => FaceName::Kept(kept.clone()),
                        None => {
                            let ordinal = self.next.max(file.from);
                            self.next = ordinal + 1;
                            FaceName::Own(ordinal)
                        }
                    };
                    self.names.insert(key.to_owned(), name.clone());
                    name
                }
            };
            (face.generator, face.ordinal) = name.full(&file.own);
        }
    }
}

/// The names an earlier part gave the faces of a file, moved to the faces' own numbers.
///
/// Such a part kept a face's rank in some order of the faces its reader showed. `earlier`
/// gives that order now, and `refs`, the part's references to these faces, say where the
/// faces they mean lie. When one of them was taken from another face than the order gives
/// it, by more than `within`, the order is not the saved one, and only the names a
/// reference confirms are kept. A reference to any other face then asks for its face
/// again. Without `within` the order is known to be the saved one.
fn keep_names(
    file: &FileFaces<'_>,
    earlier: &[EarlierFace],
    refs: &[FaceRef],
    topology: &Topology,
    within: Option<f64>,
) -> FaceNames {
    let kept = |key: &String| file.kept.and_then(|kept| kept.get(key)).cloned();
    let known = !earlier.is_empty()
        && (file.kept.is_none_or(BTreeMap::is_empty) || earlier.iter().all(|face| face.key.is_some()));
    let mut names: BTreeMap<String, FaceName> = BTreeMap::new();
    let mut ordinal = file.from;
    for face in earlier.iter().filter(|_| known) {
        let name = face.key.as_ref().and_then(kept).map_or_else(
            || {
                ordinal += 1;
                FaceName::Own(ordinal - 1)
            },
            FaceName::Kept,
        );
        names.insert(face.source.clone(), name);
    }
    if let Some(within) = within {
        let faces: Vec<(&str, &FaceInfo, f64)> = topology
            .faces
            .iter()
            .filter_map(|face| Some((source_number(face)?, face, area_slack(face, topology, within))))
            .collect();
        let mut confirmed: BTreeSet<&str> = BTreeSet::new();
        let mut contradicted = false;
        for r in refs {
            let Some(key) = r.fingerprint.taken_from(&faces, within) else { continue };
            if names.get(key).is_some_and(|name| name.full(&file.own) == (r.generator.clone(), r.ordinal)) {
                confirmed.insert(key);
            } else {
                contradicted = true;
            }
        }
        if contradicted {
            names.retain(|key, _| confirmed.contains(key.as_str()));
        }
    }
    let used = refs.iter().map(|r| r.ordinal + 1);
    let used = used.chain(file.kept.into_iter().flat_map(BTreeMap::values).map(|name| name.ordinal + 1));
    let next = used.fold(ordinal.max(file.from + topology.faces.len() as u32), u32::max);
    FaceNames { names, next, earlier: None, ..FaceNames::default() }
}

/// How much the area of `face` may change when its surface and its boundary move by
/// `within`. A moved boundary sweeps its length times that. A curved surface that moves
/// grows by no more than its own width does, which the square root of its area stands for.
fn area_slack(face: &FaceInfo, topology: &Topology, within: f64) -> f64 {
    let boundary: f64 = face.edges.iter().filter_map(|edge| topology.edge(*edge)).map(|edge| edge.length).sum();
    4.0 * within * (boundary + 2.0 * face.area.abs().sqrt())
}

/// The number a face's role says it has in its file, such as `#17`.
fn imported_key(role: &FaceRole) -> Option<&str> {
    match role {
        FaceRole::Imported { key } => Some(key),
        _ => None,
    }
}

/// The number an imported face has in its file.
fn source_number(face: &FaceInfo) -> Option<&str> {
    face.origins.iter().find_map(|origin| imported_key(&origin.role))
}

/// What the faces an import names itself are generated by.
pub(crate) fn own_generator(import: &ImportStepFeature) -> Generator {
    if import.source_bound_names {
        Generator::Imported { sha256: import.sha256.clone().into_boxed_str() }
    } else {
        Generator::Other
    }
}

/// An import's record as parts before `soliddraft-part/17` kept it.
#[derive(Default, Deserialize)]
#[serde(default)]
struct EarlierRecord {
    source: Option<SourceWire>,
    derivative: Option<IgnoredAny>,
    changes: Vec<ChangeWire>,
}

#[derive(Deserialize)]
struct SourceWire {
    sha256: String,
}

#[derive(Deserialize)]
struct ChangeWire {
    approval: Approval,
}

/// What an earlier part says of how each body of its file was made.
#[derive(Default, Deserialize)]
#[serde(default)]
struct EvidenceWire {
    bodies: Vec<BodyWire>,
}

#[derive(Deserialize)]
struct BodyWire {
    source_solid: String,
    tier: String,
    #[serde(default)]
    numerical_record: Option<IgnoredAny>,
}

/// What the record `saved` of an earlier part says of the body `import` reads: its reading,
/// when there was a body, and how its faces were numbered. `shared` is the evidence that
/// parts of format 14 keep once for all the bodies of a file.
fn earlier_record(
    saved: &Value,
    shared: &Value,
    import: &ImportStepFeature,
) -> Result<(Option<Reading>, EarlierOrder), String> {
    let unreadable = |e: serde_json::Error| format!("an imported body's record could not be read: {e}");
    let record = EarlierRecord::deserialize(saved).map_err(unreadable)?;
    if record.source.is_some_and(|source| source.sha256 != import.sha256) {
        return Err("an imported body's record is of another file".into());
    }
    let evidence = match &saved["tolerant"] {
        Value::Null => None,
        own if own.get("in").is_some() => {
            Some(shared.get(&import.sha256).ok_or("an imported body's evidence is missing")?)
        }
        own => Some(own),
    };
    let evidence = evidence.map(EvidenceWire::deserialize).transpose().map_err(unreadable)?;
    // A repair that was declined, or never answered, left the file without a body.
    let made = record.changes.iter().all(|change| change.approval != Approval::Declined);
    let reading = made.then(|| Reading {
        body: import.source_solid.clone().unwrap_or_default(),
        reader: None,
        route: if evidence.is_some() { ImportRoute::Tolerant } else { ImportRoute::Exact },
        measured: None,
    });
    let order = match evidence {
        None => EarlierOrder::Numbered,
        // An exact checkpoint numbered the faces itself, in the file's order.
        Some(_) if record.derivative.is_some() => EarlierOrder::Listed,
        Some(evidence) => {
            let body = match &import.source_solid {
                Some(name) => evidence.bodies.iter().find(|body| body.source_solid == *name),
                None => evidence.bodies.first(),
            };
            // A healed solid's faces were named by their places. Every other body's faces
            // had their numbers in the file already.
            let healed = |body: &BodyWire| body.numerical_record.is_none() && body.tier != "tolerant_solid";
            if body.is_some_and(healed) { EarlierOrder::Text } else { EarlierOrder::Numbered }
        }
    };
    Ok((reading, order))
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_kernel_api::{Aabb, FaceAccuracy, FaceId, OpTag, Origin, Vec3};

    fn measured(volume_mm3: f64, reach: f64, tolerance_mm: f64) -> Measured {
        let bounds_mm = [[0.0; 3], [reach, 10.0, 10.0]];
        let (volume_mm3, tolerance_mm) = (Some(volume_mm3), Some(tolerance_mm));
        Measured { volume_mm3, bounds_mm, tolerance_mm, measured_within_mm: 0.01, area_mm2: 600.0 }
    }

    fn read(reader: &str, measured: Measured) -> Reading {
        let (reader, measured) = (Some(reader.into()), Some(measured));
        Reading { body: "#1".into(), reader, route: ImportRoute::Tolerant, measured }
    }

    /// A 10 mm cube has 600 mm² of surface. Two readings known to 0.01 + 0.01 mm each may
    /// differ by 0.04 mm along an axis and by 24 mm³ in volume.
    #[test]
    fn a_body_is_called_different_only_past_what_both_readings_are_known_to() {
        let was = read("one", measured(1000.0, 10.0, 0.01));
        assert_eq!(note("a.step", &was, &read("one", measured(5.0, 1.0, 0.01))), None);
        let near = note("a.step", &was, &read("two", measured(1023.0, 10.03, 0.01))).unwrap();
        assert!(!near.changed && near.message.contains("matches the saved one to within 0.04 mm"), "{near:?}");
        let volume = note("a.step", &was, &read("two", measured(1025.0, 10.0, 0.01))).unwrap();
        assert!(
            volume.changed && volume.message.contains("was 1000 mm³ (estimate) and is now 1025 mm³ (estimate)"),
            "{volume:?}"
        );
        let reach = note("a.step", &was, &read("two", measured(1000.0, 10.05, 0.01))).unwrap();
        assert!(reach.changed && reach.message.contains("along X"), "{reach:?}");
        // 2.1 mm over 600 mm² is more than the cube holds, so it does not excuse a third of it.
        let swallowed = read("one", measured(1000.0, 10.0, 2.1));
        let shrunk = note("a.step", &swallowed, &read("two", measured(700.0, 10.0, 0.0))).unwrap();
        assert!(shrunk.changed && shrunk.message.contains("is now 700 mm³"), "{shrunk:?}");
        let exact = read("one", Measured { tolerance_mm: None, ..measured(1000.0, 10.0, 0.0) });
        let loose = note("a.step", &exact, &read("two", measured(1000.0, 10.0, 0.002))).unwrap();
        assert!(loose.changed && loose.message.contains("is now known to 0.002 mm"), "{loose:?}");
        let unknown = Reading { measured: None, ..was };
        let unknown = note("a.step", &unknown, &read("two", measured(1000.0, 10.0, 0.01))).unwrap();
        assert!(!unknown.changed && unknown.message.contains("could not be compared"), "{unknown:?}");
    }

    /// One version has two readers. When the other one answers, the body is compared.
    #[test]
    fn the_other_reader_of_the_same_version_is_compared_too() {
        let was = read("one", measured(1000.0, 10.0, 0.01));
        let other = Reading { route: ImportRoute::Exact, ..read("one", measured(700.0, 10.0, 0.0)) };
        let told = note("a.step", &was, &other).unwrap();
        assert!(told.changed && told.message.contains("read another way"), "{told:?}");
        assert!(told.message.contains("is now 700 mm³") && !told.message.contains("another version"), "{told:?}");
    }

    /// A body that cannot be drawn still has its extent, and its good size is not lost.
    #[test]
    fn a_volume_that_cannot_be_measured_is_said_and_keeps_the_saved_one() {
        let was = read("one", measured(1000.0, 10.0, 0.01));
        let blind = |reach| read("two", Measured { volume_mm3: None, ..measured(0.0, reach, 0.01) });
        let told = note("a.step", &was, &blind(12.0)).unwrap();
        assert!(told.changed && told.message.contains("1000 mm³ (estimate) and could not be measured now"), "{told:?}");
        assert!(told.message.contains("along X") && !told.message.contains("saved without"), "{told:?}");
        let answers = BTreeMap::new();
        let held = |reading| Some(Answered { answers: answers.clone(), reading });
        let mut record = Record { opened: held(was.clone()), now: held(blind(10.0)), ..Record::default() };
        assert_eq!(record.reading(&answers), Some(&was));
        record.now = held(read("two", measured(1001.0, 10.0, 0.01)));
        assert_eq!(record.reading(&answers).unwrap().reader.as_deref(), Some("two"));
        assert_eq!(record.reading(&BTreeMap::from([("q".into(), "decline".into())])), None);
    }

    /// Parallel faces with these numbers in the file, at heights 0, 10, 20 and so on.
    fn stack(numbers: &[&str]) -> Topology {
        let faces = numbers.iter().enumerate().map(|(i, number)| FaceInfo {
            id: FaceId::from_raw(i as u64 + 1),
            surface: SurfaceKind::Plane,
            normal: Some(Vec3::Z),
            accuracy: FaceAccuracy::Unknown,
            area: 50.0,
            centroid: Vec3::new(0.0, 0.0, 10.0 * i as f64),
            bbox: Aabb { min: Vec3::ZERO, max: Vec3::ZERO },
            edges: Vec::new(),
            origins: vec![Origin {
                tag: OpTag::new("f1.import"),
                role: FaceRole::Imported { key: (*number).to_owned() },
            }],
        });
        Topology {
            kind: BodyKind::Solid,
            faces: faces.collect(),
            edges: Vec::new(),
            vertex_count: 0,
            vertices: Vec::new(),
            bbox: Aabb { min: Vec3::ZERO, max: Vec3::ZERO },
            display_chord_height: None,
            index: Default::default(),
        }
    }

    fn feature() -> Feature {
        Feature {
            body: 0,
            id: FeatureId(1),
            name: "Import1".into(),
            kind: FeatureKind::ImportStep(ImportStepFeature::new("a.step", b"a".to_vec())),
            suppressed: false,
            via_assistant: false,
        }
    }

    /// A reference to the face the part called `ordinal`, taken at height `z`.
    fn named(ordinal: u32, z: f64) -> FaceRef {
        FaceRef {
            feature: FeatureId(1),
            generator: FileFaces::of(&feature().kind).unwrap().own,
            ordinal,
            of: Default::default(),
            fingerprint: crate::FaceFingerprint {
                surface: SurfaceKind::Plane,
                normal: Some(Vec3::Z),
                centroid: Vec3::new(0.0, 0.0, z),
                area: 50.0,
            },
            label: String::new(),
        }
    }

    /// The ordinals `readings` gives the faces a reader shows, by number.
    fn ordinals(readings: &mut Readings, numbers: &[&str], refs: &[FaceRef]) -> Vec<u32> {
        let topology = stack(numbers);
        let mut names: Vec<NamedFace> =
            topology.faces.iter().map(|face| NamedFace::new(face.origins[0].clone(), Generator::Other, 0)).collect();
        readings.settle(&feature(), None, &mut names, "two", || Some(Arc::new(topology)), || refs.to_vec());
        names.iter().map(|name| name.ordinal).collect()
    }

    /// What a file states of its faces goes with their names only once another reader than the
    /// saved part's has read it, and from then on: the references may be as old as that part.
    #[test]
    fn a_reread_file_says_what_its_faces_are() {
        let record = || RepairRecord {
            format: "t/1".into(),
            source: soliddraft_kernel_api::RepairSource { name: "a.step".into(), sha256: String::new() },
            derivative: None,
            changes: Vec::new(),
            face_tolerances: Vec::new(),
            source_incidence: Vec::new(),
            tolerant: None,
        };
        let stated = |readings: &mut Readings, reader: &str| {
            let mut topology = stack(&["#10", "#20"]);
            topology.faces[0].surface = SurfaceKind::Cylinder;
            // An elliptic wall, which has no name of its own.
            topology.faces[1].surface = SurfaceKind::Other;
            let name = |face: &FaceInfo| NamedFace::new(face.origins[0].clone(), Generator::Other, 0);
            let mut names: Vec<NamedFace> = topology.faces.iter().map(name).collect();
            let reading = Some(read(reader, measured(1000.0, 10.0, 0.01)));
            let imported = Imported { record: record(), reading, earlier: Vec::new(), tolerance_mm: None };
            readings.settle(&feature(), Some(&imported), &mut names, reader, || Some(Arc::new(topology)), Vec::new);
            names.iter().map(|name| name.stated).collect::<Vec<_>>()
        };
        let reopened =
            |readings: &Readings| Readings::from_value(readings.to_value(&[feature()]).unwrap(), &[feature()]).unwrap();
        let mut readings = Readings::default();
        assert_eq!(stated(&mut readings, "one"), [None, None], "a new import");
        let mut readings = reopened(&readings);
        assert_eq!(stated(&mut readings, "one"), [None, None], "the reader that saved it");
        let mut readings = reopened(&readings);
        assert_eq!(stated(&mut readings, "two"), [Some(SurfaceKind::Cylinder), None]);
        let mut readings = reopened(&readings);
        assert_eq!(stated(&mut readings, "two"), [Some(SurfaceKind::Cylinder), None], "saved again");
    }

    #[test]
    fn earlier_names_stay_on_their_faces_or_are_given_up() {
        let feature = feature();
        let file = FileFaces::of(&feature.kind).unwrap();
        let topology = stack(&["#7", "#8", "#9"]);
        let listed = |order: [&str; 3]| -> Vec<EarlierFace> {
            order.iter().map(|source| EarlierFace { key: None, source: (*source).into() }).collect()
        };
        let kept = |order, refs: &[FaceRef]| {
            let kept = keep_names(&file, &listed(order), refs, &topology, Some(0.02));
            (kept.names.into_iter().collect::<Vec<_>>(), kept.next)
        };
        let own = |key: &str, ordinal| (key.to_owned(), FaceName::Own(ordinal));
        let all = |a, b, c| vec![own("#7", a), own("#8", b), own("#9", c)];
        let order = ["#7", "#9", "#8"];
        assert_eq!(kept(order, &[named(1, 20.0), named(2, 10.0)]), (all(0, 2, 1), 3));
        // A reference taken after a later feature moved or cut its face was taken from none
        // of them, and says nothing against the order.
        assert_eq!(kept(order, &[named(1, 20.0), named(0, 4.0)]).0, all(0, 2, 1));
        let mut cut = named(0, 10.0);
        cut.fingerprint.area = 20.0;
        assert_eq!(kept(order, &[named(1, 20.0), cut]).0, all(0, 2, 1));
        // The second face lay at 10 and the order gives 20: only the name of the first,
        // which its reference confirms, is kept.
        assert_eq!(kept(order, &[named(0, 0.0), named(1, 10.0)]), (vec![own("#7", 0)], 3));
        let none = keep_names(&file, &[], &[named(4, 0.0)], &topology, Some(0.02));
        assert_eq!(none, FaceNames { next: 5, ..FaceNames::default() });
    }

    /// The names of the first reading hold for every later one: a face read in two pieces,
    /// a face no longer shown and one shown again leave the others as they were.
    #[test]
    fn a_reader_that_finds_other_faces_moves_no_name() {
        let mut readings = Readings::default();
        assert_eq!(ordinals(&mut readings, &["#10", "#20", "#30"], &[]), [0, 1, 2]);
        let kept = readings.to_value(&[feature()]).unwrap();
        let mut readings = Readings::from_value(kept, &[feature()]).unwrap();
        assert_eq!(ordinals(&mut readings, &["#10", "#10/2", "#20", "#30"], &[]), [0, 3, 1, 2]);
        assert_eq!(ordinals(&mut readings, &["#10", "#30", "#40"], &[]), [0, 2, 4]);
        assert_eq!(ordinals(&mut readings, &["#20", "#40"], &[]), [1, 4]);
    }

    /// An earlier part kept ranks and no numbers. When another reader shows more faces, its
    /// references say that the ranks are not the saved ones, and none moves to another face.
    #[test]
    fn an_earlier_part_never_moves_a_reference_when_the_reader_finds_other_faces() {
        let earlier = |reader: &str| {
            let truth = serde_json::json!({"features": [{"id": 1, "kind": {"type": "import_step"}}]});
            Readings::from_earlier(&truth, &[feature()], Some(reader)).unwrap()
        };
        // Saved with faces at 0 and 20 as the first and second.
        let refs = [named(0, 0.0), named(1, 20.0)];
        assert_eq!(ordinals(&mut earlier("one"), &["#10", "#30"], &[named(0, 0.0)]), [0, 1]);
        assert_eq!(ordinals(&mut earlier("one"), &["#10", "#10/2", "#20"], &refs), [0, 3, 4]);
        // What was worked out once is not worked out again from references picked since.
        let mut readings = earlier("one");
        assert_eq!(ordinals(&mut readings, &["#10", "#20"], &[named(1, 10.0)]), [0, 1]);
        assert_eq!(ordinals(&mut readings, &["#10", "#20"], &[named(0, 10.0)]), [0, 1]);
    }

    #[test]
    fn an_earlier_record_says_how_its_faces_were_numbered() {
        let read = |record: &Value, solid: Option<&str>| {
            let mut import = ImportStepFeature::new("a.step", b"a".to_vec());
            import.source_solid = solid.map(str::to_owned);
            import.sha256 = "abc".into();
            let shared = serde_json::json!({"abc": record["shared"]});
            earlier_record(record, &shared, &import).map(|(reading, order)| (reading.map(|r| r.route), order))
        };
        let bodies = serde_json::json!([
            {"source_solid": "#1", "tier": "repaired_solid", "numerical_record": null},
            {"source_solid": "#2", "tier": "repaired_solid", "numerical_record": {"any": 1}},
            {"source_solid": "#3", "tier": "tolerant_solid", "numerical_record": null},
        ]);
        let source = serde_json::json!({"name": "a.step", "sha256": "abc"});
        let tolerant = serde_json::json!({"format": "t/1", "source": source, "tolerant": {"bodies": bodies}});
        let (exact, healed) = (Some(ImportRoute::Exact), Some(ImportRoute::Tolerant));
        assert_eq!(read(&tolerant, Some("#1")).unwrap(), (healed, EarlierOrder::Text));
        assert_eq!(read(&tolerant, Some("#2")).unwrap(), (healed, EarlierOrder::Numbered));
        assert_eq!(read(&tolerant, Some("#3")).unwrap(), (healed, EarlierOrder::Numbered));
        let shared = serde_json::json!({"format": "t/1", "source": source, "tolerant": {"in": "import_evidence"},
            "shared": {"bodies": bodies}});
        assert_eq!(read(&shared, Some("#1")).unwrap(), (healed, EarlierOrder::Text));
        let mut checkpoint = tolerant.clone();
        checkpoint["derivative"] = serde_json::json!({"sha256": "d"});
        assert_eq!(read(&checkpoint, Some("#1")).unwrap(), (healed, EarlierOrder::Listed));
        let mut plain = serde_json::json!({"format": "r/2", "source": source, "changes": []});
        assert_eq!(read(&plain, None).unwrap(), (exact, EarlierOrder::Numbered));
        // A repair left open made no body, so there is none to bring back another way.
        plain["changes"] = serde_json::json!([{"approval": "declined"}]);
        assert_eq!(read(&plain, None).unwrap(), (None, EarlierOrder::Numbered));
        let mut other = tolerant;
        other["source"]["sha256"] = "def".into();
        assert!(read(&other, Some("#1")).is_err());
    }
}
