//! What a part keeps of its imported bodies, and what it does with it when it opens.
//!
//! An imported body is always built from the file the part holds, by the reader this
//! version has. What the part keeps is only enough to notice, and to say, that a reader
//! from another version made something else of the file: who read it, how large the body
//! was and how closely it is known. It never stops a part from opening.
//!
//! Parts saved before `soliddraft-part/17` kept everything the reader had measured and
//! were refused when one digit differed. Such a record is read for which reader made the
//! body and how that reader numbered its faces; the rest is ignored.

use std::collections::BTreeMap;

use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::{
    BodyId, BodyKind, EarlierFace, EarlierNumbering, FaceInfo, FaceRole, ImportRoute, Kernel, RepairRecord,
    TessellationParams, Topology,
};

use crate::feature::{ImportStepFeature, InheritedName};
use crate::reference::{FaceRef, Generator};

/// What a part keeps of one imported body. The hash of its file is the feature's own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedImport {
    /// The body's name in the file.
    pub body: String,
    /// The version of the reader that made it. Parts saved before it was kept take it
    /// from the kernel their file names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reader: Option<String>,
    /// Which of the readers made it.
    pub route: ImportRoute,
    /// How large it came out. Absent when it could not be measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<Measured>,
    /// The face names of a part from before every face took its number from the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faces: Option<EarlierFaces>,
}

/// The size of an imported body.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measured {
    /// The volume it encloses. Zero for a sheet.
    pub volume_mm3: f64,
    /// Its bounding box: the smallest corner, then the largest.
    pub bounds_mm: [[f64; 3]; 2],
    /// Its largest tolerance. Absent for an exact body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance_mm: Option<f64>,
    /// How far the measured surface may lie from the body's own.
    pub measured_within_mm: f64,
}

/// Face names carried over from an earlier part.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EarlierFaces {
    /// Still to be worked out, from the order the file lists the faces in.
    Order(EarlierNumbering),
    /// Worked out.
    Names(KeptNames),
}

/// The names some of a file's faces keep, by their numbers in the file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct KeptNames {
    /// The names.
    pub names: BTreeMap<String, InheritedName>,
    /// The first ordinal free for a face without one: past every ordinal the part has
    /// used, so none takes the number of a face a reference may still mean.
    pub next: u32,
}

/// What a rebuild made of an import.
#[derive(Clone, Debug)]
pub(crate) struct Imported {
    /// What the reader did to the file.
    pub record: RepairRecord,
    /// What the part keeps of the body. `None` when none was made.
    pub saved: Option<SavedImport>,
    /// The faces in the order an earlier part numbered them.
    pub earlier: Vec<EarlierFace>,
    /// The body's largest tolerance. `None` for an exact body.
    pub tolerance_mm: Option<f64>,
    /// What the user should know of a body another reader made.
    pub note: Option<ImportNote>,
}

/// What to tell the user of an import that another version of the app saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportNote {
    /// The note, in full sentences.
    pub message: String,
    /// Whether the body differs from the saved one by more than both are known to.
    pub changed: bool,
}

/// How closely an imported body is measured, in millimetres.
pub(crate) const MEASURED_WITHIN: f64 = 0.01;

impl Measured {
    /// Measures an imported body and its surface area.
    pub(crate) fn of(kernel: &dyn Kernel, body: BodyId, tolerance_mm: Option<f64>) -> Option<(Measured, f64)> {
        let topology = kernel.topology(body).ok()?;
        let volume_mm3 = if topology.kind == BodyKind::Sheet {
            0.0
        } else {
            let params = TessellationParams {
                chord_height: MEASURED_WITHIN,
                curve_angle_deg: 0.0,
                surface_angle_deg: 0.0,
                max_edge_length: 0.0,
                max_aspect_ratio: 0.0,
            };
            let mesh = kernel.preview(body, &params).ok()?;
            let point = |index: u32| mesh.positions[index as usize].map(f64::from);
            // Measured from a corner of the body, so a part far from the origin loses no digits.
            let from = topology.bbox.min;
            let corner = |index: u32| {
                let [x, y, z] = point(index);
                [x - from.x, y - from.y, z - from.z]
            };
            let sixfold: f64 = mesh
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .map(|triangle| {
                    let [a, b, c] = [corner(triangle[0]), corner(triangle[1]), corner(triangle[2])];
                    a[0] * (b[1] * c[2] - b[2] * c[1])
                        + a[1] * (b[2] * c[0] - b[0] * c[2])
                        + a[2] * (b[0] * c[1] - b[1] * c[0])
                })
                .sum();
            sixfold / 6.0
        };
        let (min, max) = (topology.bbox.min, topology.bbox.max);
        let measured = Measured {
            volume_mm3,
            bounds_mm: [[min.x, min.y, min.z], [max.x, max.y, max.z]],
            tolerance_mm,
            measured_within_mm: topology.display_chord_height.unwrap_or(0.0).max(MEASURED_WITHIN),
        };
        let area = topology.faces.iter().map(|face| face.area).sum();
        let finite = volume_mm3.is_finite() && measured.bounds_mm.iter().flatten().all(|v| v.is_finite());
        finite.then_some((measured, area))
    }

    /// How far a body of surface `area` may lie from the true one. A tolerance that could
    /// take up the whole body, one with no less volume than the area times the tolerance,
    /// says nothing of where the body is, so it allows nothing.
    fn known_within(&self, area: f64) -> f64 {
        let tolerance = self.tolerance_mm.filter(|t| self.volume_mm3 == 0.0 || self.volume_mm3 > t * area);
        tolerance.unwrap_or(0.0) + self.measured_within_mm
    }

    /// How `now`, of surface `area`, differs from this by more than `within`, the sum of
    /// what the two are known to. An extent may move by that sum, and a volume by the sum
    /// over the whole area.
    fn differences(&self, now: &Measured, area: f64, within: f64) -> Vec<String> {
        let mut out = Vec::new();
        if (now.volume_mm3 - self.volume_mm3).abs() > within * area {
            out.push(format!("its volume was {} mm³ and is now {} mm³", shown(self.volume_mm3), shown(now.volume_mm3)));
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

/// A length or volume to six significant digits.
fn shown(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let digits = (5 - value.abs().log10().floor() as i32).clamp(0, 9) as usize;
    let text = format!("{value:.digits$}");
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_owned() } else { text }
}

/// What to say of an import of `file` that `saved` describes and `now` replaces.
pub(crate) fn note(file: &str, saved: &SavedImport, now: &SavedImport, area: f64) -> Option<ImportNote> {
    if saved.reader == now.reader {
        return None;
    }
    let read = format!("{file} was saved by another version of SolidDraft, so it was read again.");
    let (Some(was), Some(is)) = (&saved.measured, &now.measured) else {
        return Some(ImportNote {
            message: format!("{read} The part was saved without the body's size, so the two could not be compared."),
            changed: false,
        });
    };
    let within = was.known_within(area) + is.known_within(area);
    let differences = was.differences(is, area, within);
    Some(if differences.is_empty() {
        let message = format!("{read} The body matches the saved one to within {} mm.", shown(within));
        ImportNote { message, changed: false }
    } else {
        ImportNote {
            message: format!(
                "{read} The body is not quite the saved one: {}. Check the features that use it.",
                differences.join("; ")
            ),
            changed: true,
        }
    })
}

/// The names an earlier part gave the faces of an import, moved to the faces' own numbers.
///
/// Such a part kept a face's place in the order its reader listed the faces, which is the
/// file's order. `earlier` gives that order now, and `refs`, the part's references to these
/// faces, say where the faces they mean lie. When one of them lies on another face than
/// the order gives it, the order is not the saved one, and only the names a reference
/// confirms are kept. A reference to any other face then asks for its face again.
pub(crate) fn keep_names(
    import: &ImportStepFeature,
    earlier: &[EarlierFace],
    refs: &[FaceRef],
    topology: &Topology,
    within: f64,
) -> KeptNames {
    let own = own_generator(import);
    let known = !earlier.is_empty() && (import.face_names.is_empty() || earlier.iter().all(|face| face.key.is_some()));
    let mut names: BTreeMap<String, InheritedName> = BTreeMap::new();
    let mut ordinal = import.new_ordinals_from;
    for face in earlier.iter().filter(|_| known) {
        let inherited = face.key.as_ref().and_then(|key| import.face_names.get(key)).cloned();
        let name = inherited.unwrap_or_else(|| {
            ordinal += 1;
            InheritedName { generator: own.clone(), ordinal: ordinal - 1 }
        });
        names.insert(face.source.clone(), name);
    }
    let faces: Vec<(&str, &FaceInfo)> =
        topology.faces.iter().filter_map(|face| Some((source_number(face)?, face))).collect();
    let mut confirmed: Vec<InheritedName> = Vec::new();
    let mut contradicted = false;
    for r in refs {
        let meant = InheritedName { generator: r.generator.clone(), ordinal: r.ordinal };
        let Some(lies_on) = r.fingerprint.lies_on(&faces, within) else { continue };
        if names.get(lies_on) == Some(&meant) {
            confirmed.push(meant);
        } else {
            contradicted = true;
        }
    }
    if contradicted {
        names.retain(|_, name| confirmed.contains(name));
    }
    let used = refs.iter().map(|r| r.ordinal + 1).chain(import.face_names.values().map(|name| name.ordinal + 1));
    let next = used.fold(ordinal.max(import.new_ordinals_from + topology.faces.len() as u32), u32::max);
    KeptNames { names, next }
}

/// The number an imported face has in its file, such as `#17`.
fn source_number(face: &FaceInfo) -> Option<&str> {
    face.origins.iter().find_map(|origin| match &origin.role {
        FaceRole::Imported { key } => Some(key.as_str()),
        _ => None,
    })
}

/// What the faces an import names itself are generated by.
pub(crate) fn own_generator(import: &ImportStepFeature) -> Generator {
    if import.source_bound_names {
        Generator::Imported { sha256: import.sha256.clone().into_boxed_str() }
    } else {
        Generator::Other
    }
}

/// A saved import's record as any version wrote it.
#[derive(Default, Deserialize)]
#[serde(default)]
pub(crate) struct RecordWire {
    body: Option<String>,
    reader: Option<String>,
    route: Option<ImportRoute>,
    measured: Option<Measured>,
    faces: Option<EarlierFaces>,
    // Before `soliddraft-part/17`.
    format: Option<String>,
    source: Option<SourceWire>,
    derivative: Option<IgnoredAny>,
    tolerant: Option<EvidenceWire>,
}

#[derive(Deserialize)]
struct SourceWire {
    sha256: String,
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

impl RecordWire {
    /// The record of the body `source_solid` names in the file with hash `sha256`.
    pub(crate) fn read(self, source_solid: Option<&str>, sha256: &str) -> Result<SavedImport, String> {
        if self.format.is_none() {
            return Ok(SavedImport {
                body: self.body.unwrap_or_default(),
                reader: self.reader,
                route: self.route.unwrap_or_default(),
                measured: self.measured,
                faces: self.faces,
            });
        }
        if self.source.is_some_and(|source| source.sha256 != sha256) {
            return Err("an imported body's record is of another file".into());
        }
        let numbering = self.tolerant.as_ref().and_then(|evidence| {
            // An exact checkpoint numbered the faces itself, in the file's order.
            if self.derivative.is_some() {
                return Some(EarlierNumbering::Listed);
            }
            let body = match source_solid {
                Some(name) => evidence.bodies.iter().find(|body| body.source_solid == name),
                None => evidence.bodies.first(),
            }?;
            // A healed solid's faces were named by their places. Every other body's faces
            // had their numbers in the file already.
            let healed = body.numerical_record.is_none() && body.tier != "tolerant_solid";
            healed.then_some(EarlierNumbering::Text)
        });
        Ok(SavedImport {
            body: source_solid.unwrap_or_default().to_owned(),
            reader: None,
            route: if self.tolerant.is_some() { ImportRoute::Tolerant } else { ImportRoute::Exact },
            measured: None,
            faces: numbering.map(EarlierFaces::Order),
        })
    }
}

/// Puts what each record needs of the evidence several of them share, which parts of
/// format 14 keep in one table, back into the record.
pub(crate) fn inline_evidence(truth: &mut serde_json::Value) -> Result<(), String> {
    let Some(serde_json::Value::Object(table)) = truth.as_object_mut().and_then(|map| map.remove("import_evidence"))
    else {
        return Ok(());
    };
    let needed: BTreeMap<String, serde_json::Value> = table
        .into_iter()
        .map(|(sha256, evidence)| {
            let bodies = evidence["bodies"].as_array().into_iter().flatten();
            let bodies: Vec<_> = bodies
                .map(|body| {
                    serde_json::json!({
                        "source_solid": body["source_solid"],
                        "tier": body["tier"],
                        "numerical_record": (!body["numerical_record"].is_null()).then_some(true),
                    })
                })
                .collect();
            (sha256, serde_json::json!({ "bodies": bodies }))
        })
        .collect();
    for feature in truth["features"].as_array_mut().into_iter().flatten() {
        let Some(record) = feature.get_mut("kind").and_then(|kind| kind.get_mut("record")) else { continue };
        if record.pointer("/tolerant/in").is_none() {
            continue;
        }
        let evidence = record.pointer("/source/sha256").and_then(|sha256| needed.get(sha256.as_str()?));
        let evidence = evidence.cloned().ok_or("an imported body's evidence is missing")?;
        record["tolerant"] = evidence;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measured(volume_mm3: f64, reach: f64, tolerance_mm: f64) -> Measured {
        let bounds_mm = [[0.0; 3], [reach, 10.0, 10.0]];
        Measured { volume_mm3, bounds_mm, tolerance_mm: Some(tolerance_mm), measured_within_mm: 0.01 }
    }

    fn saved(reader: &str, measured: Measured) -> SavedImport {
        SavedImport {
            body: "#1".into(),
            reader: Some(reader.into()),
            route: ImportRoute::Tolerant,
            measured: Some(measured),
            faces: None,
        }
    }

    /// A 10 mm cube has 600 mm² of surface. Two readings known to 0.01 + 0.01 mm each may
    /// differ by 0.04 mm along an axis and by 24 mm³ in volume.
    #[test]
    fn a_body_is_called_different_only_past_what_both_readings_are_known_to() {
        let was = saved("one", measured(1000.0, 10.0, 0.01));
        assert_eq!(note("a.step", &was, &saved("one", measured(5.0, 1.0, 0.01)), 600.0), None);
        let near = note("a.step", &was, &saved("two", measured(1023.0, 10.03, 0.01)), 600.0).unwrap();
        assert!(!near.changed && near.message.contains("matches the saved one to within 0.04 mm"), "{near:?}");
        let volume = note("a.step", &was, &saved("two", measured(1025.0, 10.0, 0.01)), 600.0).unwrap();
        assert!(volume.changed && volume.message.contains("was 1000 mm³ and is now 1025 mm³"), "{volume:?}");
        let reach = note("a.step", &was, &saved("two", measured(1000.0, 10.05, 0.01)), 600.0).unwrap();
        assert!(reach.changed && reach.message.contains("along X"), "{reach:?}");
        // 2.1 mm over 600 mm² is more than the cube holds, so it does not excuse a third of it.
        let swallowed = saved("one", measured(1000.0, 10.0, 2.1));
        let shrunk = note("a.step", &swallowed, &saved("two", measured(700.0, 10.0, 0.0)), 600.0).unwrap();
        assert!(shrunk.changed && shrunk.message.contains("is now 700 mm³"), "{shrunk:?}");
        let exact = saved("one", Measured { tolerance_mm: None, ..measured(1000.0, 10.0, 0.0) });
        let loose = note("a.step", &exact, &saved("two", measured(1000.0, 10.0, 0.002)), 600.0).unwrap();
        assert!(loose.changed && loose.message.contains("is now known to 0.002 mm"), "{loose:?}");
        let unknown = SavedImport { measured: None, ..was };
        let unknown = note("a.step", &unknown, &saved("two", measured(1000.0, 10.0, 0.01)), 600.0).unwrap();
        assert!(!unknown.changed && unknown.message.contains("could not be compared"), "{unknown:?}");
    }

    /// Three parallel faces, listed as #7, #8 and #9 at heights 0, 10 and 20.
    #[test]
    fn earlier_names_stay_on_their_faces_or_are_given_up() {
        use soliddraft_kernel_api::{Aabb, FaceAccuracy, FaceId, OpTag, Origin, SurfaceKind, Vec3};
        let faces = (0..3).map(|i| FaceInfo {
            id: FaceId::from_raw(i + 1),
            surface: SurfaceKind::Plane,
            normal: Some(Vec3::Z),
            accuracy: FaceAccuracy::Unknown,
            area: 50.0,
            centroid: Vec3::new(0.0, 0.0, 10.0 * i as f64),
            bbox: Aabb { min: Vec3::ZERO, max: Vec3::ZERO },
            edges: Vec::new(),
            origins: vec![Origin {
                tag: OpTag::new("f1.import"),
                role: FaceRole::Imported { key: format!("#{}", 7 + i) },
            }],
        });
        let topology = Topology {
            kind: BodyKind::Solid,
            faces: faces.collect(),
            edges: Vec::new(),
            vertex_count: 0,
            vertices: Vec::new(),
            bbox: Aabb { min: Vec3::ZERO, max: Vec3::ZERO },
            display_chord_height: None,
        };
        let import = ImportStepFeature::new("a.step", b"a".to_vec());
        let listed = |order: [&str; 3]| -> Vec<EarlierFace> {
            order.iter().map(|source| EarlierFace { key: None, source: (*source).into() }).collect()
        };
        // A reference to the face the earlier part called `ordinal`, taken at height `z`.
        let named = |ordinal, z| FaceRef {
            feature: crate::FeatureId(1),
            generator: own_generator(&import),
            ordinal,
            fingerprint: crate::FaceFingerprint {
                surface: SurfaceKind::Plane,
                normal: Some(Vec3::Z),
                centroid: Vec3::new(0.0, 0.0, z),
                area: 50.0,
            },
            label: String::new(),
        };
        let kept = |order, refs: &[FaceRef]| {
            let kept = keep_names(&import, &listed(order), refs, &topology, 0.02);
            let names: Vec<(String, u32)> = kept.names.into_iter().map(|(key, name)| (key, name.ordinal)).collect();
            (names, kept.next)
        };
        let all = |a, b, c| vec![("#7".to_owned(), a), ("#8".to_owned(), b), ("#9".to_owned(), c)];
        let order = ["#7", "#9", "#8"];
        assert_eq!(kept(order, &[named(1, 20.0), named(2, 10.0)]), (all(0, 2, 1), 3));
        // A reference taken after a later feature moved its face lies on none of them, and
        // says nothing against the order.
        assert_eq!(kept(order, &[named(1, 20.0), named(0, 4.0)]).0, all(0, 2, 1));
        // The second face lay at 10 and the order gives 20: only the name of the first,
        // which its reference confirms, is kept.
        assert_eq!(kept(order, &[named(0, 0.0), named(1, 10.0)]), (vec![("#7".to_owned(), 0)], 3));
        assert_eq!(
            keep_names(&import, &[], &[named(4, 0.0)], &topology, 0.02),
            KeptNames { names: BTreeMap::new(), next: 5 }
        );
    }

    #[test]
    fn an_earlier_record_says_how_its_faces_were_numbered() {
        let read = |record: serde_json::Value, solid| {
            serde_json::from_value::<RecordWire>(record)
                .unwrap()
                .read(solid, "abc")
                .map(|saved| (saved.route, saved.faces))
        };
        let bodies = serde_json::json!([
            {"source_solid": "#1", "tier": "repaired_solid", "numerical_record": null},
            {"source_solid": "#2", "tier": "repaired_solid", "numerical_record": {"any": 1}},
            {"source_solid": "#3", "tier": "tolerant_solid", "numerical_record": null},
        ]);
        let source = serde_json::json!({"name": "a.step", "sha256": "abc"});
        let tolerant = serde_json::json!({"format": "t/1", "source": source, "tolerant": {"bodies": bodies}});
        let order = |numbering| Some(EarlierFaces::Order(numbering));
        assert_eq!(read(tolerant.clone(), Some("#1")).unwrap(), (ImportRoute::Tolerant, order(EarlierNumbering::Text)));
        assert_eq!(read(tolerant.clone(), Some("#2")).unwrap(), (ImportRoute::Tolerant, None));
        assert_eq!(read(tolerant.clone(), Some("#3")).unwrap(), (ImportRoute::Tolerant, None));
        let mut checkpoint = tolerant.clone();
        checkpoint["derivative"] = serde_json::json!({"sha256": "d"});
        assert_eq!(read(checkpoint, Some("#1")).unwrap(), (ImportRoute::Tolerant, order(EarlierNumbering::Listed)));
        let exact = serde_json::json!({"format": "r/2", "source": source, "changes": []});
        assert_eq!(read(exact, None).unwrap(), (ImportRoute::Exact, None));
        let mut other = tolerant;
        other["source"]["sha256"] = "def".into();
        assert!(read(other, Some("#1")).is_err());
    }
}
