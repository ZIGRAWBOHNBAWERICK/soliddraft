//! STEP files: every body is read once, and is exact where that takes little or was asked for.

use catallax_import::tolerant::opened::{self, OpenedStep, Tier};
use catallax_import::tolerant::{Change, ToleranceOptions};

use super::*;

const FORMAT: &str = "soliddraft-tolerant-import/1";

/// The widest gap between faces that a read closes where its usual limit leaves a solid open, in
/// millimetres: the most that Catallax takes.
const WIDEST_GAP_MM: &str = "0.1";

/// Whether a body of a read is as its file states it, known exactly.
fn exact(opened: &OpenedStep, index: usize) -> bool {
    let body = &opened.bodies()[index];
    // The exact build takes the file at its word. A closed shell that the file does not call a
    // solid is one only as it was read.
    let as_declared = body.tier() == Tier::SurfaceBody || opened.source().bodies()[index].declared_solid();
    opened.exact(index).is_some() && as_declared && (!body.approximate() || as_written(opened, index))
}

/// Whether opening a body left it where its file has it. Faces a file writes on the same edge
/// twice are joined there, and nothing moves.
fn as_written(opened: &OpenedStep, index: usize) -> bool {
    let body = &opened.bodies()[index];
    body.moved().is_empty() && body.changes().iter().all(moved_nothing)
}

/// Whether the body is wanted exact, whatever that takes.
fn wanted_exact(request: &ImportStepRequest<'_>) -> bool {
    request.prove || request.was_exact == Some(true)
}

/// What a read is kept under: the file, and where its import puts the bodies.
fn reading_key(sha256: &str, pose: Option<&ImportPose>) -> String {
    pose.map_or_else(|| sha256.to_owned(), |pose| format!("{sha256} at {}", json!(pose)))
}

fn admission_error(error: catallax_import::tolerant::Error) -> KernelError {
    match error {
        catallax_import::tolerant::Error::Source(error) => super::step_refusal(error),
        catallax_import::tolerant::Error::Numerical(error) => {
            let message = if error.code.contains("budget") || error.code.contains("deadline") {
                TOO_COMPLEX
            } else if error.code.contains("unit") {
                "This STEP file's units could not be read consistently."
            } else if error.code.contains("resolution") || error.code.contains("precision") {
                "This STEP body could not be fitted to the required precision."
            } else {
                "This STEP file could not be opened as a closed solid. Check its faces and edges, or export it again."
            };
            KernelError::InvalidInput(message.into())
        }
    }
}

fn body_refusal(opened: &OpenedStep, index: usize) -> KernelError {
    let body = &opened.bodies()[index];
    if body.refusal().is_some() {
        return body.refusal().cloned().map(admission_error).unwrap_or_else(|| {
            KernelError::InvalidInput("This STEP body is open surfaces, not a closed solid.".into())
        });
    }
    let message = match body.first_blocker() {
        Some(catallax_import::tolerant::Stage::RequestLimit) => TOO_COMPLEX,
        Some(catallax_import::tolerant::Stage::BodyBuild) => {
            "This STEP body's surfaces or curves could not be read. Export it again as a STEP solid."
        }
        Some(catallax_import::tolerant::Stage::WireConnection) => {
            "This STEP body's boundary edges could not be connected within the allowed gap."
        }
        Some(catallax_import::tolerant::Stage::Sewing) => {
            "This STEP body's faces could not be joined within the allowed gap."
        }
        Some(
            catallax_import::tolerant::Stage::ShellIncidence | catallax_import::tolerant::Stage::ManifoldIncidence,
        ) => "This STEP body's faces do not form a consistently closed solid.",
        Some(catallax_import::tolerant::Stage::CurveFit) => {
            "This STEP body's edges do not fit their curves within the allowed tolerance."
        }
        Some(catallax_import::tolerant::Stage::SurfaceFit) => {
            "This STEP body's edges could not be fitted to its faces within the allowed tolerance."
        }
        Some(catallax_import::tolerant::Stage::ToleranceGrowth) => {
            "This STEP body needs a repair larger than the allowed tolerance."
        }
        None => {
            return body.checked_refusal().cloned().map(admission_error).unwrap_or_else(|| {
                KernelError::InvalidInput("This STEP body is open surfaces, not a closed solid.".into())
            });
        }
    };
    KernelError::InvalidInput(message.into())
}

/// Whether what opening a file changed in a body left every point of it where the file has it.
fn moved_nothing(change: &Change) -> bool {
    let still = |mm: &String| Rational::parse(mm).is_ok_and(|mm| mm.is_zero());
    match change {
        Change::EdgesSewn { endpoint_distance_upper_mm, .. } => endpoint_distance_upper_mm.iter().all(still),
        Change::VerticesJoined { distance_upper_mm, .. } | Change::CornerPlaced { distance_upper_mm, .. } => {
            still(distance_upper_mm)
        }
        Change::WireReordered { .. }
        | Change::BoundaryReversed { .. }
        | Change::FaceReversed { .. }
        | Change::ShellsSewn { .. }
        | Change::ShellsSeparated { .. } => true,
        _ => false,
    }
}

/// How many solids of the file stayed open because their faces are further apart than the read
/// closes.
fn left_open(opened: &OpenedStep) -> usize {
    let apart = |index: &usize| {
        let blocker = opened.bodies()[*index].first_blocker();
        !held(opened, *index)
            && matches!(
                blocker,
                Some(
                    catallax_import::tolerant::Stage::Sewing
                        | catallax_import::tolerant::Stage::WireConnection
                        | catallax_import::tolerant::Stage::ShellIncidence
                )
            )
    };
    shapes(opened).iter().filter(|index| apart(index)).count()
}

/// Whether the read has geometry for a body: a solid, or surfaces that close nothing. Of the
/// others it only keeps what the file says.
fn held(opened: &OpenedStep, index: usize) -> bool {
    opened.bodies().get(index).is_some_and(|body| !body.is_loose())
}

/// The solids and surfaces of a file, by their place in its read. The curves drawn for its notes,
/// and any other loose set of curves or points, are no bodies.
pub(super) fn shapes(opened: &OpenedStep) -> Vec<usize> {
    let loose = |name: &str| {
        let id = name.strip_prefix('#').and_then(|id| id.parse().ok());
        let kinds = id.and_then(|id| opened.parsed_source().entity_types(id).ok());
        kinds.is_some_and(|kinds| kinds.iter().any(|kind| matches!(*kind, "GEOMETRIC_SET" | "GEOMETRIC_CURVE_SET")))
    };
    let bodies = opened.source().bodies().iter().enumerate();
    bodies.filter(|(_, body)| !loose(body.name())).map(|(index, _)| index).collect()
}

/// The body of a file that has one.
pub(super) fn only_shape(opened: &OpenedStep) -> Option<usize> {
    let shapes = shapes(opened);
    (shapes.len() == 1).then(|| shapes[0])
}

/// [`shapes`], of which the read holds at least one.
pub(super) fn required_shapes(opened: &OpenedStep) -> KernelResult<Vec<usize>> {
    let shapes = shapes(opened);
    let Some(first) = shapes.first() else {
        return Err(KernelError::InvalidInput("This STEP file contains no supported bodies.".into()));
    };
    if !shapes.iter().any(|index| held(opened, *index)) {
        return Err(body_refusal(opened, *first));
    }
    Ok(shapes)
}

/// Whether every body of the file is known exactly, which no further work can better.
fn all_exact(opened: &OpenedStep) -> bool {
    shapes(opened).into_iter().all(|index| exact(opened, index))
}

impl CatallaxKernel {
    /// [`placed_step`](Self::placed_step) with the bodies where the file has them.
    pub(crate) fn opened_step(&self, source: &[u8]) -> KernelResult<Arc<OpenedStep>> {
        self.placed_step(source, None)
    }

    /// The read an import is built from, the body it takes and where that read has it. An exact
    /// body is read where the file has it: a turned one has corners no file can write. Any other is
    /// read where the part has it, so that all it answers is of that place.
    pub(in crate::import) fn settled_read<'a>(
        &self,
        request: &ImportStepRequest<'a>,
    ) -> KernelResult<(Arc<OpenedStep>, usize, Option<&'a ImportPose>)> {
        let as_read = request.was_exact == Some(false) && !request.prove;
        let mut pose = request.pose.filter(|_| as_read);
        let mut opened = self.placed_step(request.source, pose)?;
        let index = match request.source_solid {
            Some(key) => opened.source().bodies().iter().position(|body| body.name() == key).ok_or_else(|| {
                KernelError::InvalidInput("The selected body is missing from the original STEP file.".into())
            })?,
            None => only_shape(&opened)
                .ok_or_else(|| KernelError::InvalidInput("Choose one source solid for each imported body.".into()))?,
        };
        if pose.is_none() && request.pose.is_some() && !exact(&opened, index) && !wanted_exact(request) {
            pose = request.pose;
            opened = self.placed_step(request.source, pose)?;
        }
        Ok((opened, index, pose))
    }

    /// The file's read with its bodies moved by `pose`, made once for each. A read that ran out
    /// leaves a body as its solid, so it answers everyone who has no more to give it than it had,
    /// and one with every body exact answers everyone. Only a caller who could learn more reads the
    /// file again.
    fn placed_step(&self, source: &[u8], pose: Option<&ImportPose>) -> KernelResult<Arc<OpenedStep>> {
        let sha256 = catallax_import::sha256_hex(source);
        let key = reading_key(&sha256, pose);
        let pose: catallax_recipe::Pose = pose.map_or_else(|| Ok(catallax_recipe::Pose::identity()), wire)?;
        let share = crate::request::share_of(READ_WORK);
        if let Some((opened, answers)) = self.state()?.tolerant_imports.get(&key)
            && share <= *answers
        {
            return Ok(opened.clone());
        }
        let read = |options| {
            crate::request::within_share(READ_WORK, || {
                let step = catallax_recipe::StepId::new("import_source").expect("constant step id");
                opened::open_step_placed(source, &sha256, &step, options, &pose, &mut Decider::default())
            })
        };
        let (opened, share) = read(ToleranceOptions::default());
        // Out of work before every body had its solid, or stopped by the user.
        let opened = opened.ok_or_else(|| KernelError::InvalidInput(TOO_COMPLEX.into()))?;
        let mut opened = opened.map_err(admission_error)?;
        let open = left_open(&opened);
        if open > 0 {
            // Its gaps are told with the body, however wide.
            let maximum_mm = Rational::parse(WIDEST_GAP_MM).expect("constant");
            let (wide, _) = read(ToleranceOptions { maximum_mm, ..Default::default() });
            if let Some(Ok(wide)) = wide
                && left_open(&wide) < open
            {
                opened = wide;
            }
        }
        let opened = Arc::new(opened);
        let answers = if all_exact(&opened) { u64::MAX } else { share };
        self.state()?.tolerant_imports.insert(key, (opened.clone(), answers));
        Ok(opened)
    }

    /// What the read kept under `sha256` recorded of the bodies it holds.
    pub(crate) fn admission_evidence(&self, sha256: &str, pose: Option<&ImportPose>) -> Option<serde_json::Value> {
        let key = reading_key(sha256, pose);
        let opened = self.state().ok()?.tolerant_imports.get(&key)?.0.clone();
        let bodies: Vec<_> = opened.bodies().iter().map(|body| json!({"tier": body.tier()})).collect();
        Some(json!({"controls": opened.saved_controls(), "bodies": bodies}))
    }

    /// What the read kept under `key` recorded, the same for every body of the file.
    fn evidence(&self, key: String, opened: &Arc<OpenedStep>) -> KernelResult<SharedJson> {
        if let Some((read, evidence)) = self.state()?.tolerant_evidence.get(&key)
            && Arc::ptr_eq(read, opened)
        {
            return Ok(evidence.clone());
        }
        let bodies =
            opened.bodies().iter().enumerate().map(
                |(index, body)| json!({"source_solid": opened.source().bodies()[index].name(), "tier": body.tier()}),
            );
        let bodies: Vec<_> = bodies.collect();
        let evidence = SharedJson::from(json!({"controls": opened.saved_controls(), "bodies": bodies}));
        self.state()?.tolerant_evidence.insert(key, (opened.clone(), evidence.clone()));
        Ok(evidence)
    }

    /// The body as an exact checkpoint of its own, with a display that is a proven mesh. `None`
    /// where it is not known to be exact and nobody wants it whatever that takes.
    fn exact_body(
        &self,
        tag: &OpTag,
        request: &ImportStepRequest<'_>,
        opened: &Arc<OpenedStep>,
        index: usize,
    ) -> KernelResult<Option<ImportStepResult>> {
        const KEEP: &str = "keep it as it was read. It can be weighed, drawn, edited and exported like that";
        let not_exact = || KernelError::cannot("This body could not be made exact", KEEP);
        let wanted = wanted_exact(request);
        let build = || {
            let mut proven = opened.clone();
            if !exact(opened, index) {
                if !wanted {
                    return Ok(None);
                }
                let mut own = OpenedStep::clone(opened);
                own.prove(index, &mut Decider::default()).map_err(|error| {
                    log::info!("{}: not exact: {error:?}", request.name);
                    not_exact()
                })?;
                if !exact(&own, index) {
                    return Err(not_exact());
                }
                proven = Arc::new(own);
            }
            // The build reads the file again, and need not prove again what the opening did.
            let _known = proven.known();
            let name = opened.source().bodies()[index].name();
            // What the read measured says nothing of an exact body.
            let record = RepairRecord { tolerant: None, ..self.read_record(request, None, opened)? };
            self.build_imported_body(OpKind::ImportStep, tag, request, record, name, None).map(Some)
        };
        let share = if wanted { ASKED_EXACT_WORK } else { BUILD_WORK };
        let taken_too_long = || KernelError::cannot("Making this body exact takes too much work", KEEP);
        crate::request::within_share(share, build).0.unwrap_or_else(|| Err(taken_too_long()))
    }

    fn read_record(
        &self,
        request: &ImportStepRequest<'_>,
        pose: Option<&ImportPose>,
        opened: &Arc<OpenedStep>,
    ) -> KernelResult<RepairRecord> {
        Ok(RepairRecord {
            format: FORMAT.into(),
            source: RepairSource { name: request.name.into(), sha256: request.sha256.into() },
            derivative: None,
            face_tolerances: Vec::new(),
            tolerant: Some(self.evidence(reading_key(request.sha256, pose), opened)?),
            iges_repair: None,
        })
    }

    /// The body: exact where it is known exactly or was asked for, and otherwise as it was read. A
    /// saved body stays what it was: one kept as it was read does not try the exact build again.
    pub(in crate::import) fn import_step_body(
        &self,
        tag: &OpTag,
        request: &ImportStepRequest<'_>,
    ) -> KernelResult<ImportStepResult> {
        let (mut opened, index, mut pose) = self.settled_read(request)?;
        if !held(&opened, index) {
            return Err(body_refusal(&opened, index));
        }
        if pose.is_none() && (request.was_exact != Some(false) || request.prove) {
            // Exact is more than opening asks for. A body that cannot be built exactly is still the
            // solid that was read, and is kept as that.
            match self.exact_body(tag, request, &opened, index) {
                Ok(Some(built)) => return Ok(built),
                Ok(None) => {}
                Err(refused) if request.prove && request.was_exact.is_none() => return Err(refused),
                Err(refused) => log::warn!("{}: kept as it was read: {refused}", request.name),
            }
            if request.pose.is_some() {
                pose = request.pose;
                opened = self.placed_step(request.source, pose)?;
            }
        }
        let name = opened.source().bodies()[index].name();
        let record = self.read_record(request, pose, &opened)?;
        let mut state = self.state()?;
        let seq = state.id();
        let result = format!("op_{seq}");
        let approximate = crate::approximate::Approximate::imported(opened.clone(), index, tag, &mut state.next)?;
        drop(state);
        // A readable source is not a usable app body until every face displays.
        approximate.topology().map_err(|error| {
            let reason = if error.to_string().contains("numbers.operation-budget") {
                "This STEP body opened, but could not be displayed within the available work limit."
            } else {
                "This STEP body opened, but its surfaces could not be displayed. Try exporting it again."
            };
            KernelError::InvalidInput(reason.into())
        })?;
        let mut state = self.state()?;
        let history = approximate.record(seq, tag, OpKind::ImportStep, &[], None);
        let body = BodyId::from_raw(state.id());
        let mut step = json!({"id": result, "op": "import_step", "file": {"name": request.name, "sha256": request.sha256},
            "pose": super::pose(request)});
        if let Some(entity) = request.source_solid {
            step["source_solid"] = json!(entity);
        }
        state.files.entry(request.sha256.to_owned()).or_insert_with(|| request.source.into());
        state.bodies.insert(
            body,
            Stored {
                steps: BTreeMap::from([(seq, step)]),
                result,
                history: vec![history.clone()],
                solid: None,
                approximate: Some(Arc::new(approximate)),
            },
        );
        Ok(ImportStepResult {
            bodies: vec![ImportedBody {
                name: name.to_owned(),
                result: OpResult { body, record: history },
                tolerance_mm: Some(crate::approximate::imported_tolerance(&opened, index)),
                proof_left: opened.bodies()[index].proof_left() && as_written(&opened, index),
            }],
            record,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_kernel_api::{BodyAccuracy, Kernel, StepOptions};

    const CLOSED: &str = include_str!("../../../../ci/fixtures/import/block-closed.step");
    const TOLERANT: &str = include_str!("../../../soliddraft-app/tests/data/native-tolerant-vertex.step");

    fn mixed(first: &str, second: &str) -> Vec<u8> {
        let data = second.split_once("DATA;").unwrap().1.split_once("ENDSEC;").unwrap().0;
        let mut renamed = String::new();
        let mut chars = data.chars().peekable();
        while let Some(character) = chars.next() {
            renamed.push(character);
            if character == '#' {
                let number: String = std::iter::from_fn(|| chars.next_if(char::is_ascii_digit)).collect();
                renamed.push_str(&(number.parse::<u64>().unwrap() + 1000).to_string());
            }
        }
        let (prefix, suffix) = first.rsplit_once("ENDSEC;").unwrap();
        format!("{prefix}{renamed}ENDSEC;{suffix}").into_bytes()
    }

    #[test]
    fn healed_checked_storage_beside_a_tolerant_body_stays_tolerant() {
        let source: &[u8] = include_bytes!("../../../../ci/fixtures/import/healed-and-tolerant.step");
        let kernel = CatallaxKernel::new();
        let opened = kernel.opened_step(source).unwrap();
        assert_eq!(opened.bodies().len(), 2);
        let index = opened.source().bodies().iter().position(|body| body.name() == "#178").unwrap();
        assert_eq!(opened.bodies()[index].tier(), Tier::RepairedSolid);
        assert!(opened.bodies()[index].approximate());
        assert!(opened.exact(index).is_some());
        assert!(opened.exact(1 - index).is_none());
        let sha256 = catallax_import::sha256_hex(source);
        let request = ImportStepRequest {
            source_solid: Some(opened.source().bodies()[index].name()),
            name: "mixed.step",
            source,
            sha256: &sha256,
            was_exact: None,
            prove: false,
            pose: None,
        };
        let imported = kernel.import_step(&OpTag::new("healed"), &request).unwrap();
        let body = imported.bodies[0].result.body;
        assert_eq!(kernel.body_accuracy(body).unwrap(), BodyAccuracy::Tolerant);
        assert!(imported.record.derivative.is_none());
        assert_eq!(kernel.topology(body).unwrap().faces.len(), 6);
        assert!(!kernel.tessellate(body, &Default::default()).unwrap().indices.is_empty());
        assert!((kernel.mass_properties(body).unwrap().volume - 10004.0).abs() < 0.001);
        let exported = kernel.export_step(body, &StepOptions::default()).unwrap();
        assert!(exported.report.tolerant);
        assert!(!exported.report.within_tolerance);
        let replay = kernel
            .import_step(&OpTag::new("healed_replay"), &ImportStepRequest { was_exact: Some(false), ..request })
            .unwrap();
        assert_eq!(kernel.body_accuracy(replay.bodies[0].result.body).unwrap(), BodyAccuracy::Tolerant);
    }

    /// A caller with little left still gets every body, as a solid. One with less than the
    /// solids take is told so. Neither answers the next caller with a whole share.
    #[test]
    fn a_read_short_of_work_keeps_every_solid() {
        let source = mixed(CLOSED, TOLERANT);
        let fresh = CatallaxKernel::new();
        let measured = fresh.opened_step(&source).unwrap();
        assert!(measured.native_admission_work_used() > 0);
        let solids = measured.read_work_used() + measured.native_admission_work_used() + 100;
        let kernel = CatallaxKernel::new();
        let short = |work| crate::with_request_allowance(work, || kernel.opened_step(&source));
        for work in [solids / 2, solids / 8] {
            let refused = short(work).0.and_then(|opened| required_shapes(&opened));
            assert!(matches!(refused, Err(KernelError::InvalidInput(reason)) if reason == TOO_COMPLEX));
        }
        let (partial, work) = short(2 * solids);
        assert!(!work.exhausted && work.used <= solids, "half is left for drawing: {work:?}");
        assert!(partial.unwrap().bodies().iter().all(|body| body.tier() != Tier::SurfaceBody));
        let retried = kernel.opened_step(&source).unwrap();
        assert!(retried.exact(0).is_some());
        assert!(retried.exact(1).is_none());
        let sha256 = catallax_import::sha256_hex(&source);
        let request = ImportStepRequest {
            source_solid: Some(retried.source().bodies()[1].name()),
            name: "mixed.step",
            source: &source,
            sha256: &sha256,
            was_exact: None,
            prove: false,
            pose: None,
        };
        let import = |kernel: &CatallaxKernel| {
            let imported = kernel.import_step(&OpTag::new("mixed"), &request).unwrap();
            let body = imported.bodies[0].result.body;
            assert_eq!(kernel.body_accuracy(body).unwrap(), BodyAccuracy::Tolerant);
            let topology = kernel.topology(body).unwrap();
            let mesh = kernel.tessellate(body, &Default::default()).unwrap();
            assert!(!mesh.indices.is_empty());
            (imported, topology, mesh)
        };
        assert_eq!(import(&kernel), import(&fresh));
    }

    /// STEP text of boxes, one statement a line. With `sheets`, each face is written as a spline
    /// sheet and not as a plane.
    #[derive(Default)]
    struct Text {
        lines: Vec<String>,
        sheets: bool,
        spanned: bool,
    }

    impl Text {
        fn add(&mut self, statement: String) -> usize {
            self.lines.push(statement);
            self.lines.len()
        }

        fn list(ids: &[usize]) -> String {
            ids.iter().map(|id| format!("#{id}")).collect::<Vec<_>>().join(",")
        }

        fn triple(&mut self, kind: &str, [x, y, z]: [f64; 3]) -> usize {
            self.add(format!("{kind}('',({x:?},{y:?},{z:?}))"))
        }

        fn edge(&mut self, ends: [(usize, [f64; 3]); 2]) -> usize {
            let [(start, a), (end, b)] = ends;
            let run: [f64; 3] = std::array::from_fn(|k| b[k] - a[k]);
            let (point, run) = (self.triple("CARTESIAN_POINT", a), self.triple("DIRECTION", run));
            let vector = self.add(format!("VECTOR('',#{run},1.)"));
            let line = self.add(format!("LINE('',#{point},#{vector})"));
            self.add(format!("EDGE_CURVE('',#{start},#{end},#{line},.T.)"))
        }

        /// The plane through `at`, as a plane or as a spline sheet that reaches well past the box.
        /// The sheet's u runs `across` and its v a quarter turn on, so both look along `normal`.
        fn surface(&mut self, at: [f64; 3], normal: [f64; 3], across: [f64; 3]) -> usize {
            if self.sheets {
                let ([a, b, c], [x, y, z]) = (normal, across);
                let on = [b * z - c * y, c * x - a * z, a * y - b * x];
                let columns: &[f64] = if self.spanned { &[-100.0, 0.0, 100.0] } else { &[-100.0, 100.0] };
                let rows = [-100.0, 100.0].map(|u| {
                    let row: Vec<_> = columns
                        .iter()
                        .map(|v| {
                            self.triple("CARTESIAN_POINT", std::array::from_fn(|k| at[k] + u * across[k] + v * on[k]))
                        })
                        .collect();
                    format!("({})", Self::list(&row))
                });
                let (multiplicities, knots) = if self.spanned {
                    ("(2,2),(2,1,2)", "(0.,1.),(-1.,0.,1.)")
                } else {
                    ("(2,2),(2,2)", "(0.,1.),(0.,1.)")
                };
                return self.add(format!(
                    "B_SPLINE_SURFACE_WITH_KNOTS('',1,1,({}),.PLANE_SURF.,.F.,.F.,.F.,{multiplicities},\
                     {knots},.UNSPECIFIED.)",
                    rows.join(",")
                ));
            }
            let (at, normal) = (self.triple("CARTESIAN_POINT", at), self.triple("DIRECTION", normal));
            let across = self.triple("DIRECTION", across);
            let placed = self.add(format!("AXIS2_PLACEMENT_3D('',#{at},#{normal},#{across})"));
            self.add(format!("PLANE('',#{placed})"))
        }

        fn face(&mut self, at: [f64; 3], normal: [f64; 3], across: [f64; 3], edges: &[(usize, bool)]) -> usize {
            let surface = self.surface(at, normal, across);
            let uses: Vec<usize> = edges
                .iter()
                .map(|(edge, along)| {
                    self.add(format!("ORIENTED_EDGE('',*,*,#{edge},{})", if *along { ".T." } else { ".F." }))
                })
                .collect();
            let around = self.add(format!("EDGE_LOOP('',({}))", Self::list(&uses)));
            let bound = self.add(format!("FACE_OUTER_BOUND('',#{around},.T.)"));
            self.add(format!("ADVANCED_FACE('',(#{bound}),#{surface},.T.)"))
        }

        /// The closed shell of a box. Its corners are written `off` to one side of its planes
        /// and lines. With `sliver`, one edge is two, 1.5 um apart, and a face between them.
        fn shell(&mut self, low: [f64; 3], high: [f64; 3], off: f64, sliver: bool) -> usize {
            let corner =
                |i: usize| -> [f64; 3] { std::array::from_fn(|k| if i >> k & 1 == 1 { high[k] } else { low[k] }) };
            let vertices: Vec<usize> = (0..8)
                .map(|i| {
                    let point = self.triple("CARTESIAN_POINT", corner(i).map(|v| v + off));
                    self.add(format!("VERTEX_POINT('',#{point})"))
                })
                .collect();
            let mut edges = BTreeMap::new();
            for a in 0..8usize {
                for k in 0..3 {
                    let b = a | 1 << k;
                    if b != a {
                        edges.insert((a, b), self.edge([(vertices[a], corner(a)), (vertices[b], corner(b))]));
                    }
                }
            }
            let mut faces = Vec::new();
            let mut beside = None;
            if sliver {
                let shift = |p: [f64; 3]| [p[0], p[1] + 0.0015, p[2]];
                let second = self.edge([(vertices[0], shift(corner(0))), (vertices[1], shift(corner(1)))]);
                faces.push(self.face(low, [0., 0., -1.], [1., 0., 0.], &[(edges[&(0, 1)], false), (second, true)]));
                beside = Some(second);
            }
            for k in 0..3 {
                let (u, v) = ((k + 1) % 3, (k + 2) % 3);
                for side in [0usize, 1] {
                    let base = side << k;
                    let mut round = [base, base | 1 << u, base | 1 << u | 1 << v, base | 1 << v];
                    if side == 0 {
                        round.reverse();
                    }
                    let uses: Vec<(usize, bool)> = (0..4)
                        .map(|i| {
                            let (a, b) = (round[i], round[(i + 1) % 4]);
                            let key = (a.min(b), a.max(b));
                            let edge = match beside {
                                Some(second) if k == 2 && key == (0, 1) => second,
                                _ => edges[&key],
                            };
                            (edge, a < b)
                        })
                        .collect();
                    let mut normal = [0.0; 3];
                    normal[k] = if side == 1 { 1.0 } else { -1.0 };
                    let mut across = [0.0; 3];
                    across[u] = 1.0;
                    faces.push(self.face(corner(base), normal, across, &uses));
                }
            }
            self.add(format!("CLOSED_SHELL('',({}))", Self::list(&faces)))
        }

        /// `count` boxes side by side, every corner written `off` to one side of its planes.
        fn boxes(count: usize, off: f64) -> Vec<u8> {
            let mut text = Self::default();
            let solids: Vec<usize> = (0..count)
                .map(|i| {
                    let from = 30.0 * i as f64;
                    let shell = text.shell([from, 0., 0.], [from + 20., 16., 12.], off, false);
                    text.add(format!("MANIFOLD_SOLID_BREP('',#{shell})"))
                })
                .collect();
            text.files(&solids)
        }

        fn file(self, solid: usize) -> Vec<u8> {
            self.files(&[solid])
        }

        fn files(mut self, solids: &[usize]) -> Vec<u8> {
            let length = self.add("( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) )".into());
            let angle = self.add("( NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.) )".into());
            let context = self.add(format!(
                "( GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNIT_ASSIGNED_CONTEXT((#{length},#{angle})) \
                 REPRESENTATION_CONTEXT('','') )"
            ));
            self.add(format!("ADVANCED_BREP_SHAPE_REPRESENTATION('',({}),#{context})", Self::list(solids)));
            let data: String = self.lines.iter().enumerate().map(|(i, text)| format!("#{}={text};\n", i + 1)).collect();
            format!(
                "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('','',(''),(''),'','','');\n\
                 FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));\nENDSEC;\nDATA;\n{data}ENDSEC;\nEND-ISO-10303-21;\n"
            )
            .into_bytes()
        }
    }

    /// Imports the file's bodies one by one, as opening a part does.
    fn import_each(kernel: &CatallaxKernel, source: &[u8]) -> Vec<KernelResult<ImportStepResult>> {
        let names = super::super::source_solid_names(kernel, ImportFormat::Step, source).unwrap();
        let sha256 = catallax_import::sha256_hex(source);
        let import = |(i, name): (usize, &String)| {
            let request = ImportStepRequest {
                source_solid: Some(name),
                name: "boxes.step",
                source,
                sha256: &sha256,
                was_exact: Some(true),
                prove: false,
                pose: None,
            };
            kernel.import_step(&OpTag::new(format!("box{i}")), &request)
        };
        names.iter().enumerate().map(import).collect()
    }

    /// A cylinder whose flat ends are written as radii turned about its axis, and whose side as
    /// a circle swept along it. Its faces are what they are, and the ends face out of it.
    #[test]
    fn a_flat_end_written_as_a_turned_line_is_a_plane_facing_out() {
        let kernel = CatallaxKernel::new();
        let body = imported(&kernel, include_bytes!("../../../soliddraft-app/tests/data/turned-disc.step"));
        let faces = kernel.topology(body).unwrap().faces;
        assert_eq!(faces.iter().filter(|face| face.surface == SurfaceKind::Cylinder).count(), 1);
        for (height, out) in [(0.0, -Vec3::Z), (6.0, Vec3::Z)] {
            let end = faces.iter().find(|face| face.centroid.distance(Vec3::new(0.0, 0.0, height)) < 0.01).unwrap();
            assert_eq!((end.surface, end.normal), (SurfaceKind::Plane, Some(out)));
        }
    }

    /// A rebuild shares one allowance. An exact construction that would take all of it leaves
    /// enough to drill the body of a file as it stands.
    #[test]
    fn an_exact_construction_without_end_leaves_work_for_the_body_as_it_stands() {
        let kernel = CatallaxKernel::new();
        let body = read_at(&kernel, CLOSED.as_bytes(), None);
        assert_eq!(kernel.body_accuracy(body).unwrap(), BodyAccuracy::Exact);
        let face = kernel.topology(body).unwrap().faces.swap_remove(0);
        let hole = Hole {
            placements: vec![HolePlacement { point: face.centroid, direction: -face.normal.unwrap(), on_face: None }],
            diameter: 1.0,
            depth: HoleDepth::Blind { depth: 1.0 },
            tip: HoleTip::Flat,
            head: None,
        };
        let solid = kernel.solid(body).unwrap();
        let step = kernel.state().unwrap().step(body).unwrap();
        let drilled = crate::native::Drilled::Exact(&solid);
        let native = crate::native::hole(step, drilled, &BTreeMap::new(), body, &hole).unwrap();
        let mut made = None;
        let work = kernel.measure_work(&mut || {
            made = Some(kernel.either_way(&[body], false, |way| {
                if way == crate::Way::Recipe {
                    while catallax_numbers::OperationAllowance::reserve(1_000_000).is_ok() {}
                    return Err(KernelError::Unavailable("no work left".into()));
                }
                let (tag, state) = (OpTag::new("hole"), kernel.state()?);
                kernel.native(state, &tag, OpKind::Hole, body, &[body], native.clone(), None, &[], way)
            }));
        });
        let volume = |body| kernel.mass_properties(body).unwrap().volume.without_mark();
        let taken = volume(body) - volume(made.unwrap().unwrap().body);
        assert!((taken - std::f64::consts::PI / 4.0).abs() < 0.001, "{taken}");
        assert!(work.unwrap().unwrap() < crate::EDIT_STOPGAP_WORK / 2);
    }

    /// A corner written off its planes moves none of them, so the weight is the box's own. What is
    /// stated for it is at most what its faces could enclose if they were off by as much.
    #[test]
    fn a_box_with_corners_off_its_planes_states_a_small_error() {
        let mut text = Text::default();
        let shell = text.shell([0.; 3], [20., 16., 12.], 0.02, false);
        let solid = text.add(format!("MANIFOLD_SOLID_BREP('',#{shell})"));
        let kernel = CatallaxKernel::new();
        let body = imported(&kernel, &text.file(solid));
        let mass = kernel.mass_properties(body).unwrap();
        let stated = mass.estimate().unwrap().volume_error.unwrap();
        let could = 0.02 * 1504.0 / 3840.0;
        assert!((mass.volume - 3840.0).abs() < 1e-6 && stated > 0.0 && stated < 2.0 * could, "{mass:?}");
    }

    /// The bodies of a saved part are asked for one by one, each with less of the caller's
    /// allowance left than the one before. The file is read for the first and not again.
    #[test]
    fn every_body_of_a_file_comes_from_one_read_whatever_the_caller_has_left() {
        const BODIES: usize = 12;
        for off in [0.0, 0.02] {
            let source = Text::boxes(BODIES, off);
            let (alone, whole) =
                crate::with_request_allowance(1 << 40, || import_each(&CatallaxKernel::new(), &source));
            assert!(alone.iter().all(Result::is_ok), "{off}: {alone:?}");
            // One far more than it takes, and one whose half barely holds two reads.
            for allowance in [100_000_000, 4 * whole.used] {
                let kernel = CatallaxKernel::new();
                let (opened, work) = crate::with_request_allowance(allowance, || import_each(&kernel, &source));
                assert!(opened.iter().all(Result::is_ok), "{off}: {opened:?}");
                assert!(work.used <= whole.used + whole.used / 10, "{off}: {work:?} where one read takes {whole:?}");
            }
        }
    }

    /// Who has more to spend than a read had may learn more from the file, unless every body
    /// is proven already.
    #[test]
    fn a_read_answers_whoever_has_no_more_to_give_it() {
        let same = |source: &[u8]| {
            let kernel = CatallaxKernel::new();
            let read = |work| crate::with_request_allowance(work, || kernel.opened_step(source).unwrap()).0;
            let first = read(100_000_000);
            assert!(Arc::ptr_eq(&first, &read(100_000_000)) && Arc::ptr_eq(&first, &read(1_000)));
            let more = kernel.opened_step(source).unwrap();
            assert!(Arc::ptr_eq(&more, &read(100_000_000)));
            Arc::ptr_eq(&first, &more)
        };
        assert!(same(CLOSED.as_bytes()), "a proven file is read once");
        assert!(!same(TOLERANT.as_bytes()), "a proof may need more than the first caller had");
    }

    fn imported(kernel: &CatallaxKernel, source: &[u8]) -> BodyId {
        imported_at(kernel, source, None)
    }

    fn read_at(kernel: &CatallaxKernel, source: &[u8], pose: Option<&ImportPose>) -> BodyId {
        let sha256 = catallax_import::sha256_hex(source);
        let request = ImportStepRequest {
            source_solid: None,
            name: "box.step",
            source,
            sha256: &sha256,
            was_exact: None,
            prove: false,
            pose,
        };
        kernel.import_step(&OpTag::new("box"), &request).unwrap().bodies[0].result.body
    }

    fn imported_at(kernel: &CatallaxKernel, source: &[u8], pose: Option<&ImportPose>) -> BodyId {
        let body = read_at(kernel, source, pose);
        assert_eq!(kernel.body_accuracy(body).unwrap(), BodyAccuracy::Tolerant);
        body
    }

    /// A body that is not exact stands where its import puts it, in all it answers and in the
    /// file it is written to, with the faces it has where the file has it. Both places of one
    /// file can be open at once.
    #[test]
    fn a_body_that_is_not_exact_stands_where_its_import_puts_it() {
        let mut text = Text::default();
        let shell = text.shell([0.; 3], [20., 16., 12.], 0.02, false);
        let solid = text.add(format!("MANIFOLD_SOLID_BREP('',#{shell})"));
        let source = text.file(solid);
        let kernel = CatallaxKernel::new();
        let still = imported(&kernel, &source);
        let pose = ImportPose {
            rotation: ["5", "1", "2", "3"].map(str::to_owned),
            translation: ["1/3", "-20", "7.5"].map(str::to_owned),
        };
        let moved = imported_at(&kernel, &source, Some(&pose));
        // The turn (5, 1, 2, 3) as a matrix, over 39.
        let there = |p: Vec3| {
            Vec3::new(
                (13.0 * p.x - 26.0 * p.y + 26.0 * p.z) / 39.0 + 1.0 / 3.0,
                (34.0 * p.x + 19.0 * p.y + 2.0 * p.z) / 39.0 - 20.0,
                (-14.0 * p.x + 22.0 * p.y + 29.0 * p.z) / 39.0 + 7.5,
            )
        };
        let mass = |body| kernel.mass_properties(body).unwrap();
        let (before, after) = (mass(still), mass(moved));
        assert!((after.volume / before.volume - 1.0).abs() < 1e-3, "{before:?} {after:?}");
        assert!(after.centroid.distance(there(before.centroid)) < 0.01, "{before:?} {after:?}");
        let faces = |body| kernel.topology(body).unwrap().faces;
        for face in faces(still) {
            let now = faces(moved).into_iter().find(|now| now.origins == face.origins).expect("the same face");
            assert!(now.centroid.distance(there(face.centroid)) < 0.05, "{face:?} {now:?}");
        }
        // The file is read once for each place: reading it ahead of a build is the build's read.
        let ahead = CatallaxKernel::new();
        let request = ImportStepRequest {
            source_solid: None,
            name: "box.step",
            source: &source,
            sha256: &catallax_import::sha256_hex(&source),
            was_exact: Some(false),
            prove: false,
            pose: Some(&pose),
        };
        ahead.read_import(ImportFormat::Step, &request).unwrap();
        let reads =
            || ahead.state().unwrap().tolerant_imports.values().map(|(read, _)| read.clone()).collect::<Vec<_>>();
        let [first] = reads().try_into().unwrap();
        ahead.import_step(&OpTag::new("box"), &request).unwrap();
        let [only] = reads().try_into().unwrap();
        assert!(Arc::ptr_eq(&first, &only));

        let written = kernel.export_step(moved, &StepOptions::default()).unwrap().text;
        let again = CatallaxKernel::new();
        let read = again.import_step(
            &OpTag::new("again"),
            &ImportStepRequest {
                source_solid: None,
                name: "again.step",
                source: written.as_bytes(),
                sha256: &catallax_import::sha256_hex(written.as_bytes()),
                was_exact: None,
                prove: false,
                pose: None,
            },
        );
        let read = again.mass_properties(read.unwrap().bodies[0].result.body).unwrap();
        assert!(read.centroid.distance(after.centroid) < 0.01, "{read:?} {after:?}");
    }

    /// Opening asks for a solid and not for an exact one. When the exact build of a body that is
    /// known exactly fails, the body is kept as it was read: whole, where the part puts it, and
    /// good for a STEP file.
    #[test]
    fn a_body_whose_exact_build_fails_opens_as_it_was_read() {
        let source = Text::boxes(1, 0.0);
        let pose = ImportPose {
            rotation: ["1", "0", "0", "0"].map(str::to_owned),
            translation: ["100", "0", "0"].map(str::to_owned),
        };
        NO_EXACT_BUILD.set(true);
        for (pose, x) in [(None, 10.0), (Some(&pose), 110.0)] {
            let kernel = CatallaxKernel::new();
            let body = imported_at(&kernel, &source, pose);
            let mass = kernel.mass_properties(body).unwrap();
            assert!((mass.volume.without_mark() / 3840.0 - 1.0).abs() < 1e-6, "{mass:?}");
            assert!(mass.centroid.distance(Vec3::new(x, 8.0, 6.0)) < 1e-6, "{mass:?}");
            assert_eq!(kernel.topology(body).unwrap().faces.len(), 6);
            assert!(kernel.undrawn_faces(body).unwrap().is_empty());
            assert!(kernel.export_step(body, &StepOptions::default()).unwrap().text.contains("MANIFOLD_SOLID_BREP"));
        }
        // Saved and opened again it is the same body with the same face names, though the exact
        // build would work now. One that was exact is exact again.
        let sha256 = catallax_import::sha256_hex(&source);
        let mut request = ImportStepRequest {
            source_solid: None,
            name: "box.step",
            source: &source,
            sha256: &sha256,
            was_exact: None,
            prove: false,
            pose: None,
        };
        // A face's name is its key in the file. Its number is the session's own.
        let told = |kernel: &CatallaxKernel, read: &ImportStepResult| {
            let made = &read.bodies[0].result;
            let topology = kernel.topology(made.body).unwrap();
            let place = |id| topology.face(id).map(|face| format!("{:?}", face.centroid)).expect("a face of the body");
            let faces = made.record.face_roles.iter().map(|origin| (format!("{:?}", origin.role), place(origin.face)));
            (kernel.body_accuracy(made.body).unwrap(), faces.collect::<BTreeMap<_, _>>())
        };
        for exact in [false, true] {
            request.was_exact = exact.then_some(true);
            NO_EXACT_BUILD.set(!exact);
            let kernel = CatallaxKernel::new();
            let first = kernel.import_step(&OpTag::new("box"), &request).unwrap();
            NO_EXACT_BUILD.set(false);
            assert_eq!(kernel.body_accuracy(first.bodies[0].result.body).unwrap() == BodyAccuracy::Exact, exact);
            request.was_exact = Some(exact);
            let fresh = CatallaxKernel::new();
            let again = fresh.import_step(&OpTag::new("box"), &request).unwrap();
            assert_eq!(told(&kernel, &first), told(&fresh, &again));
        }
    }

    /// Exporters write flat faces as spline sheets too. Read exactly or within a tolerance, such a
    /// face is a plane that looks out of the body, to draw on and to drill.
    #[test]
    fn a_box_of_flat_spline_sheets_has_six_flat_faces() {
        for off in [0.0, 0.02] {
            let mut text = Text { sheets: true, ..Text::default() };
            let shell = text.shell([0.; 3], [20., 16., 12.], off, false);
            let solid = text.add(format!("MANIFOLD_SOLID_BREP('',#{shell})"));
            let kernel = CatallaxKernel::new();
            let body = imported(&kernel, &text.file(solid));
            let topology = kernel.topology(body).unwrap();
            let centre = Vec3::new(10.0, 8.0, 6.0);
            let mut ways: Vec<[i8; 3]> = topology
                .faces
                .iter()
                .map(|face| {
                    assert_eq!(face.surface, SurfaceKind::Plane, "off by {off}");
                    let normal = face.normal.unwrap();
                    assert!(normal.dot(face.centroid - centre) > 0.0, "off by {off}: {normal:?} looks in");
                    [normal.x, normal.y, normal.z].map(|part| part.round() as i8)
                })
                .collect();
            ways.sort_unstable();
            ways.dedup();
            assert_eq!(ways.len(), 6, "off by {off}: {ways:?}");
        }
    }

    /// Flat faces written as spline sheets with more than one span in a knot direction are planes
    /// too, as a file from another exporter gives them.
    #[test]
    fn a_box_of_spanned_flat_spline_sheets_has_six_flat_faces() {
        for off in [0.0, 0.02] {
            let mut text = Text { sheets: true, spanned: true, ..Text::default() };
            let shell = text.shell([0.; 3], [20., 16., 12.], off, false);
            let solid = text.add(format!("MANIFOLD_SOLID_BREP('',#{shell})"));
            let kernel = CatallaxKernel::new();
            let body = imported(&kernel, &text.file(solid));
            let topology = kernel.topology(body).unwrap();
            let centre = Vec3::new(10.0, 8.0, 6.0);
            let mut ways: Vec<[i8; 3]> = topology
                .faces
                .iter()
                .map(|face| {
                    assert_eq!(face.surface, SurfaceKind::Plane, "off by {off}");
                    let normal = face.normal.unwrap();
                    assert!(normal.dot(face.centroid - centre) > 0.0, "off by {off}: {normal:?} looks in");
                    [normal.x, normal.y, normal.z].map(|part| part.round() as i8)
                })
                .collect();
            ways.sort_unstable();
            ways.dedup();
            assert_eq!(ways.len(), 6, "off by {off}: {ways:?}");
        }
    }

    /// A body is open once it draws. What its faces are is read from the file, so a hollow
    /// has flat faces to work on as the outside does, facing out of the material.
    #[test]
    fn a_tolerant_part_with_a_hollow_opens_with_every_face_known() {
        let mut text = Text::default();
        let outer = text.shell([0.; 3], [20., 16., 12.], 0.02, false);
        let inner = text.shell([5.; 3], [9., 8., 7.], 0.0, false);
        let turned = text.add(format!("ORIENTED_CLOSED_SHELL('',*,#{inner},.F.)"));
        let solid = text.add(format!("BREP_WITH_VOIDS('',#{outer},(#{turned}))"));
        let kernel = CatallaxKernel::new();
        let body = imported(&kernel, &text.file(solid));
        let topology = kernel.topology(body).unwrap();
        assert_eq!(topology.faces.len(), 12);
        assert!(topology.faces.iter().all(|face| face.surface == SurfaceKind::Plane && face.normal.is_some()));
        assert!(kernel.undrawn_faces(body).unwrap().is_empty());
        let volume = kernel.mass_properties(body).unwrap().volume;
        assert!((volume - (3840.0 - 24.0)).abs() < 20.0, "{volume}");
    }

    /// Two edges 1.5 um apart end at the same corners, so the face between them closes to nothing. The
    /// part draws whole, with no face called missing, and weighs what it should.
    #[test]
    fn a_face_hardly_wider_than_a_micrometre_leaves_nothing_undrawn() {
        let mut text = Text::default();
        let shell = text.shell([0.; 3], [20., 16., 12.], 0.0, true);
        let solid = text.add(format!("MANIFOLD_SOLID_BREP('',#{shell})"));
        let kernel = CatallaxKernel::new();
        let body = imported(&kernel, &text.file(solid));
        let topology = kernel.topology(body).unwrap();
        assert_eq!(topology.faces.len(), 7);
        assert_eq!(kernel.undrawn_faces(body).unwrap(), []);
        let closed: Vec<_> = topology.faces.iter().filter(|face| face.area == 0.0).collect();
        let [thin] = closed[..] else { panic!("one face: {closed:?}") };
        assert!(thin.centroid.distance(soliddraft_kernel_api::Vec3::new(10., 0., 0.)) < 0.01, "{thin:?}");
        assert!((kernel.mass_properties(body).unwrap().volume - 3840.0).abs() < 1.0);
    }

    /// The user asks for a body to be exact. One that can be is, and stays exact when its part is
    /// opened again. One that cannot be says so and what to do, and keeps its part open.
    #[test]
    fn a_body_is_made_exact_when_asked_or_says_why_not() {
        let ask = |source: &[u8], was_exact, prove| {
            let kernel = CatallaxKernel::new();
            let request = ImportStepRequest {
                source_solid: None,
                name: "part.step",
                source,
                sha256: &catallax_import::sha256_hex(source),
                was_exact,
                prove,
                pose: None,
            };
            let read = kernel.import_step(&OpTag::new("part"), &request)?;
            Ok::<_, KernelError>(kernel.body_accuracy(read.bodies[0].result.body).unwrap())
        };
        assert_eq!(ask(CLOSED.as_bytes(), None, true).unwrap(), BodyAccuracy::Exact);
        let refused = ask(TOLERANT.as_bytes(), None, true).unwrap_err().to_string();
        assert!(refused.contains("could not be made exact, so keep it as it was read"), "{refused}");
        assert_eq!(ask(TOLERANT.as_bytes(), Some(false), true).unwrap(), BodyAccuracy::Tolerant);
    }
}
