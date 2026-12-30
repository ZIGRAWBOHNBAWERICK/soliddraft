//! The imported-body feature: source bytes in the model, save and reopen,
//! and how the backend's answer becomes the part's body or a refusal.

use std::sync::Arc;

use soliddraft_kernel_api::{
    BackendInfo, BodyId, BooleanOp, Draft, EdgeId, EdgePolyline, Extrude, FaceId, HistoryRecord, Hole,
    ImportStepRequest, ImportStepResult, ImportedBody, Kernel, KernelResult, MassProperties, Mesh, OpResult, OpTag,
    PatternLayout, Plane, Point2, Profile, RepairDerivative, RepairRecord, RepairSource, Revolve, TessellationParams,
    Topology, Validation,
};
use soliddraft_kernel_catallax::CatallaxKernel;
use soliddraft_model::{
    BuiltinShape, Command, DatumPlane, Document, EndCondition, ExtrudeFeature, ExtrudeOp, FeatureId, FeatureKind,
    FeatureStatus, ImportStepFeature, ProfileSource, sha256_hex,
};

const STEP: &[u8] = b"ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n";

/// A backend that answers `import_step` with a given number of solids. Everything else is Catallax's.
struct Importer {
    inner: CatallaxKernel,
    solids: usize,
    curved: bool,
    unsupported: bool,
    /// How many times a body was weighed.
    weighs: std::sync::atomic::AtomicUsize,
}

impl Importer {
    fn new(solids: usize) -> Arc<Importer> {
        let inner = CatallaxKernel::new();
        Arc::new(Importer { inner, solids, curved: false, unsupported: false, weighs: Default::default() })
    }
}

impl Kernel for Importer {
    fn backend(&self) -> BackendInfo {
        self.inner.backend()
    }
    fn create_body_from_profile(&self, tag: &OpTag, profile: &Profile) -> KernelResult<OpResult> {
        self.inner.create_body_from_profile(tag, profile)
    }
    fn extrude(&self, tag: &OpTag, profile: BodyId, params: &Extrude) -> KernelResult<OpResult> {
        self.inner.extrude(tag, profile, params)
    }
    fn revolve(&self, tag: &OpTag, profile: BodyId, params: &Revolve) -> KernelResult<OpResult> {
        self.inner.revolve(tag, profile, params)
    }
    fn boolean(&self, tag: &OpTag, op: BooleanOp, target: BodyId, tool: BodyId) -> KernelResult<OpResult> {
        self.inner.boolean(tag, op, target, tool)
    }
    fn fillet(&self, tag: &OpTag, body: BodyId, edges: &[EdgeId], radius: f64) -> KernelResult<OpResult> {
        self.inner.fillet(tag, body, edges, radius)
    }
    fn chamfer(&self, tag: &OpTag, body: BodyId, edges: &[EdgeId], distance: f64) -> KernelResult<OpResult> {
        self.inner.chamfer(tag, body, edges, distance)
    }
    fn shell(&self, tag: &OpTag, body: BodyId, open_faces: &[FaceId], thickness: f64) -> KernelResult<OpResult> {
        self.inner.shell(tag, body, open_faces, thickness)
    }
    fn hole(&self, tag: &OpTag, body: BodyId, params: &Hole) -> KernelResult<OpResult> {
        self.inner.hole(tag, body, params)
    }
    fn pattern(&self, tag: &OpTag, body: BodyId, layout: &PatternLayout) -> KernelResult<OpResult> {
        self.inner.pattern(tag, body, layout)
    }
    fn draft(&self, tag: &OpTag, body: BodyId, faces: &[FaceId], params: &Draft) -> KernelResult<OpResult> {
        self.inner.draft(tag, body, faces, params)
    }
    fn tessellate(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Mesh> {
        self.inner.tessellate(body, params)
    }
    fn tessellate_edges(&self, body: BodyId, params: &TessellationParams) -> KernelResult<Vec<EdgePolyline>> {
        self.inner.tessellate_edges(body, params)
    }
    fn mass_properties(&self, body: BodyId) -> KernelResult<MassProperties> {
        self.weighs.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.inner.mass_properties(body)
    }
    fn cached_mass_properties(&self, body: BodyId) -> Option<MassProperties> {
        self.inner.cached_mass_properties(body)
    }
    fn validate(&self, body: BodyId) -> KernelResult<Validation> {
        self.inner.validate(body)
    }
    fn topology(&self, body: BodyId) -> KernelResult<Topology> {
        self.inner.topology(body)
    }
    fn history(&self, body: BodyId) -> KernelResult<Vec<HistoryRecord>> {
        self.inner.history(body)
    }
    fn release(&self, body: BodyId) -> KernelResult<()> {
        self.inner.release(body)
    }

    fn import_step(&self, tag: &OpTag, request: &ImportStepRequest<'_>) -> KernelResult<ImportStepResult> {
        if self.unsupported {
            return Err(soliddraft_kernel_api::KernelError::cannot("This file cannot be read here", "open another"));
        }
        let mut bodies = Vec::new();
        for i in 0..self.solids {
            let centre = Point2 { u: 0.0, v: 0.0 };
            let profile = if self.curved {
                Profile::circle(Plane::XY, centre, 5.0)
            } else {
                Profile::rectangle(Plane::XY, centre, 10.0, 10.0)
            };
            let sheet =
                self.inner.create_body_from_profile(&OpTag::new(format!("{}.{i}.p", tag.as_str())), &profile)?;
            let solid = self.inner.extrude(
                &OpTag::new(format!("{}.{i}.e", tag.as_str())),
                sheet.body,
                &Extrude { distance: 5.0, direction: None },
            );
            let _ = self.inner.release(sheet.body);
            bodies.push(ImportedBody {
                name: format!("solid{i}"),
                result: solid?,
                tolerance_mm: None,
                proof_left: false,
                earlier_faces: Vec::new(),
            });
        }
        Ok(ImportStepResult {
            bodies,
            record: RepairRecord {
                format: "test/1".into(),
                source: RepairSource { name: request.name.into(), sha256: request.sha256.into() },
                derivative: Some(RepairDerivative { sha256: "00".repeat(32) }),
                face_tolerances: Vec::new(),
                tolerant: None,
            },
        })
    }
}

fn add(doc: &mut Document, kind: FeatureKind) -> Result<FeatureId, soliddraft_model::CommandError> {
    doc.execute(Command::AddFeature { kind, name: None, position: None, via_assistant: false })
        .map(|o| o.created.unwrap())
}

fn status(doc: &Document, id: FeatureId) -> FeatureStatus {
    doc.status(id).unwrap().clone()
}

fn failure(doc: &Document, id: FeatureId) -> String {
    match status(doc, id) {
        FeatureStatus::Failed(m) => m,
        other => panic!("expected a failure, got {other:?}"),
    }
}

fn import() -> ImportStepFeature {
    ImportStepFeature::new("bracket.step", STEP.to_vec())
}

/// An import with a pose puts its solid there, exactly, and only then needs format 18. A file of
/// an older format that holds one is refused, and an assembly's STEP export does not take the
/// imported file, which has the solid elsewhere, for the part.
#[test]
fn an_import_puts_its_solid_where_its_pose_says() {
    use soliddraft_model::file::IMPORT_POSE_FORMAT;
    let source = include_bytes!("../../../ci/fixtures/import/block-closed.step");
    let kernel = || -> Arc<dyn Kernel> { Arc::new(CatallaxKernel::new()) };
    let centre = |doc: &Document| doc.kernel().mass_properties(doc.body().unwrap()).unwrap().centroid;
    let mut plain = Document::new("Block", kernel());
    let block = ImportStepFeature::new("block.step", source.to_vec());
    add(&mut plain, FeatureKind::ImportStep(block.clone())).unwrap();
    assert_eq!(plain.truth()["format"], "soliddraft-part/17");

    // A quarter turn about Z, by a quaternion of any length, then a move.
    let pose = soliddraft_kernel_api::ImportPose {
        rotation: ["2", "0", "0", "2"].map(str::to_owned),
        translation: ["1/3", "0", "100"].map(str::to_owned),
    };
    let mut doc = Document::new("Block", kernel());
    add(&mut doc, FeatureKind::ImportStep(ImportStepFeature { pose: Some(pose), ..block })).unwrap();
    let (was, now) = (centre(&plain), centre(&doc));
    let expected = soliddraft_kernel_api::Vec3::new(1.0 / 3.0 - was.y, was.x, was.z + 100.0);
    assert!(now.distance(expected) < 1e-9, "{now:?} for {expected:?}");
    assert_eq!(doc.truth()["format"], IMPORT_POSE_FORMAT);
    assert_ne!(doc.geometry_hash(), plain.geometry_hash());
    let bytes = doc.to_bytes().unwrap();
    let back = Document::from_bytes(&bytes, kernel()).unwrap();
    assert_eq!((back.part_json(), centre(&back)), (doc.part_json(), now));
    let older = doc.part_json().replace(IMPORT_POSE_FORMAT, "soliddraft-part/17");
    let Err(refused) = Document::from_part_json(&older, kernel()) else { panic!("format 17 opened with a pose") };
    assert!(refused.to_string().contains("requires soliddraft-part/18"), "{refused}");
    let file = |doc: &Document| Document::read_step_head(&doc.to_bytes().unwrap(), None, kernel()).unwrap().step_file;
    assert!(file(&plain).is_some() && file(&doc).is_none());
}

#[test]
fn the_import_hashes_its_bytes_and_keeps_them_unchanged() {
    let i = import();
    assert_eq!(i.sha256, sha256_hex(STEP));
    assert_eq!(i.sha256.len(), 64);
    assert_eq!(*i.source, *STEP);
    assert!(i.hash_matches());
}

#[test]
fn without_a_backend_reader_the_import_fails_in_words_and_keeps_the_source() {
    let mut kernel = Importer::new(1);
    Arc::get_mut(&mut kernel).unwrap().unsupported = true;
    let mut doc = Document::new("Part1", kernel);
    let id = add(&mut doc, FeatureKind::ImportStep(import())).unwrap();
    let message = failure(&doc, id);
    assert_eq!(message, "This file cannot be read here, so open another.");
    let Some(FeatureKind::ImportStep(kept)) = doc.feature(id).map(|f| f.kind.clone()) else { panic!() };
    assert_eq!(*kept.source, *STEP);
}

#[test]
fn a_hash_that_does_not_match_the_bytes_is_refused() {
    let mut doc = Document::new("Part1", Arc::new(CatallaxKernel::new()));
    let mut bad = import();
    bad.sha256 = sha256_hex(b"other");
    assert!(add(&mut doc, FeatureKind::ImportStep(bad)).is_err());
    let mut empty = import();
    empty.source = Vec::new().into();
    empty.sha256 = sha256_hex(b"");
    assert!(add(&mut doc, FeatureKind::ImportStep(empty)).is_err());
    assert!(doc.features().is_empty());
}

#[test]
fn one_built_solid_is_the_part_body() {
    let mut doc = Document::new("Part1", Importer::new(1));
    let id = add(&mut doc, FeatureKind::ImportStep(import())).unwrap();
    assert_eq!(status(&doc, id), FeatureStatus::Ok);
    assert!(doc.body().is_some());
}

#[test]
fn separate_solids_are_never_merged_into_one_body() {
    let mut doc = Document::new("Part1", Importer::new(2));
    let id = add(&mut doc, FeatureKind::ImportStep(import())).unwrap();
    let message = failure(&doc, id);
    assert_eq!(message, "Choose one source solid for each imported body.");
    assert!(doc.body().is_none());
}

#[test]
fn an_import_after_another_body_is_refused_and_keeps_that_body() {
    let mut doc = Document::new("Part1", Importer::new(1));
    let boss = FeatureKind::Extrude(ExtrudeFeature {
        profile: ProfileSource::Shape {
            datum: DatumPlane::Top,
            shape: BuiltinShape::Rectangle { width: 10.0, height: 10.0 },
        },
        operation: ExtrudeOp::Boss,
        end: EndCondition::Blind { depth: 5.0 },
        reverse: false,
        options: Default::default(),
    });
    let boss = add(&mut doc, boss).unwrap();
    let body = doc.body();
    let id = add(&mut doc, FeatureKind::ImportStep(import())).unwrap();
    assert_eq!(status(&doc, boss), FeatureStatus::Ok);
    assert!(failure(&doc, id).contains("must come first"));
    assert_eq!(doc.body(), body);
}

#[test]
fn source_bytes_reopen_identically() {
    let kernel = Importer::new(1);
    let mut doc = Document::new("Part1", kernel.clone());
    let source: Vec<u8> = (0..=255u8).chain(STEP.iter().copied()).collect();
    let i = ImportStepFeature::new("odd name \"x\".step", source.clone());
    let id = add(&mut doc, FeatureKind::ImportStep(i.clone())).unwrap();
    let bytes = doc.to_bytes().unwrap();
    assert_eq!(bytes, doc.to_bytes().unwrap(), "saving is deterministic");

    let reopened = Document::from_bytes(&bytes, kernel.clone()).unwrap();
    let Some(FeatureKind::ImportStep(back)) = reopened.feature(id).map(|f| f.kind.clone()) else { panic!() };
    assert_eq!(back, i);
    assert_eq!(*back.source, *source);
    assert_eq!(reopened.to_bytes().unwrap(), bytes, "saving an opened file reproduces it");
    assert_eq!(status(&reopened, id), FeatureStatus::Ok);
}

/// A file of many bodies is one feature each. They share one copy of the file in memory, and the
/// part file and the journal hold it once, so neither grows by the file for every body.
#[test]
fn the_bodies_of_one_file_hold_it_once() {
    use std::io::Write;
    /// A journal kept in memory.
    #[derive(Clone, Default)]
    struct Kept(Arc<std::sync::Mutex<Vec<u8>>>);
    impl Write for Kept {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let source: &[u8] = include_bytes!("../../../ci/fixtures/import/two-blocks-5um.step");
    let hex: String = source.iter().map(|b| format!("{b:02x}")).collect();
    let kernel: Arc<dyn Kernel> = Arc::new(CatallaxKernel::new());
    let shared = |doc: &Document| {
        let files: Vec<_> = doc
            .features()
            .iter()
            .filter_map(|f| match &f.kind {
                FeatureKind::ImportStep(import) => Some(import.source.as_ptr()),
                _ => None,
            })
            .collect();
        files.len() == 2 && files[0] == files[1]
    };
    let once = |text: &str| text.matches(&hex).count() == 1;

    let journal = Kept::default();
    let session =
        soliddraft_document::journal::Session::start_external("kept".into(), journal.clone(), |_| {}).unwrap();
    let mut doc = Document::new("Two blocks", kernel.clone());
    let file = ImportStepFeature::new("two-blocks.step", source.to_vec());
    let solids = doc.kernel().source_solids(file.format, &file.source).unwrap();
    let body = |solid| Command::AddFeature {
        kind: FeatureKind::ImportStep(ImportStepFeature { source_solid: Some(solid), ..file.clone() }),
        name: None,
        position: None,
        via_assistant: false,
    };
    let commands = solids.into_iter().map(body).collect();
    doc.execute(Command::Batch { label: "Import".into(), commands }).unwrap();
    assert!(shared(&doc));
    let recorded = String::from_utf8(journal.0.lock().unwrap().clone()).unwrap();
    session.close();
    let command = recorded.lines().find(|line| line.contains("\"batch\"")).expect("the import is recorded");
    assert!(once(command));
    let command: serde_json::Value = serde_json::from_str(command).unwrap();
    let mut replayed = Document::new("Two blocks", kernel.clone());
    replayed.run_journal_command(command["command"].clone()).unwrap();
    assert!(shared(&replayed));
    assert_eq!(replayed.geometry_hash(), doc.geometry_hash());

    let text = doc.part_json();
    assert!(once(&text));
    assert!(!doc.truth().to_string().contains(&hex), "what is hashed names the file and leaves it out");
    let bytes = doc.to_bytes().unwrap();
    let back = Document::from_bytes(&bytes, kernel.clone()).unwrap();
    assert!(shared(&back));
    assert_eq!((back.part_json(), back.semantic_hash()), (text, doc.semantic_hash()));
    assert_eq!(back.to_bytes().unwrap(), bytes, "saving an opened file reproduces it");

    // With the command undone the file is in the history only, once, and comes back shared.
    doc.undo().unwrap();
    let state = doc.journal_state();
    assert!(once(&state.to_string()));
    let mut restored = Document::from_journal_state(&state, kernel).unwrap();
    restored.redo().unwrap();
    assert!(shared(&restored));
}

#[test]
fn a_file_whose_source_bytes_were_altered_is_refused_on_open() {
    let kernel = Importer::new(1);
    let mut doc = Document::new("Part1", kernel.clone());
    add(&mut doc, FeatureKind::ImportStep(import())).unwrap();
    let json = doc.part_json();
    let hex: String = STEP.iter().map(|b| format!("{b:02x}")).collect();
    assert!(json.contains(&hex));
    let mut flipped = hex.clone();
    flipped.replace_range(0..2, "00");
    let altered = json.replace(&hex, &flipped);
    assert!(Document::from_part_json(&altered, kernel.clone()).is_err());
    assert!(Document::from_part_json(&json, kernel).is_ok());
}

fn curved_importer() -> Arc<Importer> {
    let mut k = Importer::new(1);
    Arc::get_mut(&mut k).unwrap().curved = true;
    k
}

#[test]
fn a_curved_body_imports() {
    let mut doc = Document::new("Part1", curved_importer());
    let id = add(&mut doc, FeatureKind::ImportStep(import())).unwrap();
    assert_eq!(status(&doc, id), FeatureStatus::Ok);
}

/// Adding a configuration copies the features. What a reader made of the file is in
/// neither copy, so the part saves and opens in both orders, active or not, and a
/// configured part holds one record and not two.
#[test]
fn a_configured_import_saves_before_and_after_it_is_reopened() {
    let configure = |doc: &mut Document, name: &str| {
        doc.execute(Command::AddConfiguration { name: name.into() }).unwrap();
        doc.execute(Command::ActivateConfiguration { name: name.into() }).unwrap();
    };
    let kernel = Importer::new(1);
    let mut doc = Document::new("Part1", kernel.clone());
    let id = add(&mut doc, FeatureKind::ImportStep(import())).unwrap();
    // Opening does not wait for the weight: the part is there and saves before anyone asks.
    let measured = |doc: &Document| {
        let bytes = doc.to_bytes().unwrap();
        let text = soliddraft_document::manifest::Package::from_bytes(&bytes).unwrap().read_text("readings.json");
        serde_json::from_str::<serde_json::Value>(&text.unwrap().unwrap()).unwrap()["1"]["import"]["measured"].clone()
    };
    assert!(measured(&doc)["volume_mm3"].is_null(), "{}", measured(&doc));
    assert_eq!(kernel.weighs.load(std::sync::atomic::Ordering::Relaxed), 0);
    // Once it has been weighed, the saved part records the volume.
    doc.kernel().mass_properties(doc.body().unwrap()).unwrap();
    configure(&mut doc, "First");
    let revision = doc.semantic_hash();
    let mut doc = Document::from_bytes(&doc.to_bytes().unwrap(), kernel.clone()).unwrap();
    assert_eq!(doc.semantic_hash(), revision);
    configure(&mut doc, "Second");
    let bytes = doc.to_bytes().unwrap();
    let mut doc = Document::from_bytes(&bytes, kernel.clone()).unwrap();
    assert_eq!((status(&doc, id), doc.configuration_names().len()), (FeatureStatus::Ok, 3));
    assert_eq!(doc.to_bytes().unwrap(), bytes, "saving an opened file reproduces it");
    assert!(!doc.part_json().contains("measured"));
    let readings = |bytes: &[u8]| {
        let text = soliddraft_document::manifest::Package::from_bytes(bytes).unwrap().read_text("readings.json");
        serde_json::from_str::<serde_json::Value>(&text.unwrap().unwrap()).unwrap()
    };
    let kept = &readings(&bytes)["1"]["import"];
    assert_eq!((kept["body"].as_str(), kept["reader"].as_str()), (Some("solid0"), Some(&*kernel.backend().version)));
    assert!((kept["measured"]["volume_mm3"].as_f64().unwrap() - 500.0).abs() < 1e-3, "{kept}");

    // The import comes back from undo with its record, and one that is gone leaves none.
    doc.execute(Command::DeleteFeature { id }).unwrap();
    let without = doc.to_bytes().unwrap();
    assert!(
        !soliddraft_document::manifest::Package::from_bytes(&without)
            .unwrap()
            .names()
            .contains(&"readings.json".into())
    );
    doc.undo().unwrap();
    assert_eq!(readings(&doc.to_bytes().unwrap()), readings(&bytes));
}
