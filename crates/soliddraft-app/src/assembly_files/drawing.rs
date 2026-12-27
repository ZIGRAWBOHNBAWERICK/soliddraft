//! Drawings of the open assembly: the assembly as `soliddraft-drawing` reads it, making a
//! drawing of it with a BOM and balloons, and bringing one up to date. From the window,
//! the views are worked out off the interface thread and can be cancelled.

use crate::drawing::{DrawingDoc, DrawingSession};
use crate::state::AppState;
use soliddraft_assembly::{
    AssemblyDocument, BomView, DefinitionIndex, ExactInput, KernelSource, OccurrencePath, Placement,
};
use soliddraft_document::{DocKind, DocRef};
use soliddraft_drawing::assembly::{self, AssemblyModel, BomRow, NewAssemblyDrawing};
use soliddraft_drawing::placed::{PlacedPart, Rigid};
use soliddraft_drawing::{
    Command, Drawing, DrawingError, DrawingMeta, Entity, EntityKind, EntityRef, FoldDirection, ModelEntity, Namer,
    Resolution, View, ViewId, library, project,
};
use soliddraft_kernel_api::drawing::StandardView;
use soliddraft_kernel_api::{BodyId, EdgeId, FaceId, Kernel, Point2, Topology, Vec3};
use soliddraft_model::Document as PartDocument;
use soliddraft_model::sheet_metal::{FlatNames, FlatPattern};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// One shown part occurrence.
#[derive(Clone)]
struct ShownPart {
    definition: DefinitionIndex,
    placement: Rigid,
    exploded: Rigid,
    path: String,
    label: String,
    item: u32,
}

/// The open assembly's shown parts as its document has them, with what each part is
/// rebuilt from: read where the document is, rebuilt anywhere.
struct Gathered {
    reference: DocRef,
    parts: Vec<ShownPart>,
    /// One per definition the parts show.
    inputs: Vec<(DefinitionIndex, ExactInput)>,
    exploded: bool,
    bom: Vec<BomRow>,
    view: BomView,
}

/// One shown part occurrence with its exact bodies.
struct ExactPart {
    kernel: Arc<dyn Kernel>,
    bodies: Vec<BodyId>,
    shown: ShownPart,
}

/// A rebuilt part's persistent names for its edges and faces, as parts' own drawings use
/// them: a note on the assembly's drawing stays on its edge while the part changes.
struct PartNames {
    document: Arc<Mutex<PartDocument>>,
    /// Of each of its bodies.
    topologies: Vec<Topology>,
}

impl PartNames {
    fn document(&self) -> MutexGuard<'_, PartDocument> {
        self.document.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Namer for PartNames {
    fn edge_ref(&self, id: EdgeId) -> Option<EntityRef> {
        let edge = self.topologies.iter().flat_map(|t| &t.edges).find(|e| e.id == id)?;
        let document = self.document();
        let name = document.edge_ref(id).ok()?;
        let feature = name.faces[0].feature;
        let role = format!("{} · Edge", document.feature(feature)?.name);
        let tag = format!("f{}", feature.0);
        let mut r = EntityRef::new(EntityKind::Edge, &tag, &role, 0, edge.midpoint, edge.length);
        r.model = Some(ModelEntity::Edge(name));
        Some(r)
    }

    fn face_ref(&self, id: FaceId) -> Option<EntityRef> {
        let face = self.topologies.iter().flat_map(|t| &t.faces).find(|f| f.id == id)?;
        let document = self.document();
        let name = document.face_ref(id).ok()?;
        let role = format!("{} · {}", document.feature(name.feature)?.name, name.generator);
        let tag = format!("f{}", name.feature.0);
        let mut r = EntityRef::new(EntityKind::Face, &tag, &role, name.ordinal, face.centroid, face.area);
        r.model = Some(ModelEntity::Face(name));
        Some(r)
    }

    fn flat_pattern(&self, component: &str) -> Option<Result<(FlatPattern, FlatNames), String>> {
        component.is_empty().then(|| self.document().flat_pattern_named()).flatten()
    }

    fn resolve(&self, r: &EntityRef) -> Option<Resolution> {
        let document = self.document();
        let found = match r.model.as_ref()? {
            ModelEntity::Edge(e) => document.find_edge(e).map(|(_, edge)| Entity::Edge(edge)),
            ModelEntity::Face(f) => document.find_face(f).map(|(_, face)| Entity::Face(face)),
            ModelEntity::MadeEdge(_) | ModelEntity::MadeFace(_) => return None,
        };
        Some(found.map_or_else(|repair| Resolution::Lost(repair.message), Resolution::Found))
    }
}

/// The open assembly's shown parts rebuilt on the kernel, as a drawing reads them: kept
/// alive while [`ExactParts::model`] lends them out.
pub struct ExactParts {
    reference: DocRef,
    parts: Vec<ExactPart>,
    exploded: bool,
    bom: Vec<BomRow>,
    view: BomView,
    /// The part documents that own the bodies.
    documents: Vec<(DefinitionIndex, Arc<Mutex<PartDocument>>)>,
}

impl ExactParts {
    /// The assembly as `soliddraft-drawing` reads it.
    pub fn model(&self) -> AssemblyModel<'_> {
        // Copies of one part share its names.
        let names: HashMap<DefinitionIndex, Arc<PartNames>> = self
            .documents
            .iter()
            .filter_map(|(definition, document)| {
                let part = self.parts.iter().find(|p| p.shown.definition == *definition)?;
                let topologies =
                    part.bodies.iter().map(|body| part.kernel.topology(*body).ok()).collect::<Option<_>>()?;
                let names = PartNames { document: document.clone(), topologies };
                Some((*definition, Arc::new(names)))
            })
            .collect();
        // Every body of a part is drawn as that part: at its path and place, under its item.
        let bodies: Vec<(&ExactPart, BodyId)> =
            self.parts.iter().flat_map(|part| part.bodies.iter().map(move |body| (part, *body))).collect();
        AssemblyModel {
            reference: Some(self.reference.clone()),
            parts: bodies
                .iter()
                .map(|(p, body)| {
                    let s = &p.shown;
                    let (path, label) = (s.path.clone(), s.label.clone());
                    let part = PlacedPart::from_kernel(p.kernel.as_ref(), *body, s.placement, path, label);
                    match names.get(&s.definition) {
                        Some(names) => part.named_by(names.clone()),
                        None => part,
                    }
                })
                .collect(),
            items: bodies.iter().map(|(p, _)| p.shown.item).collect(),
            exploded: if self.exploded { bodies.iter().map(|(p, _)| p.shown.exploded).collect() } else { Vec::new() },
            bom: self.bom.clone(),
            views: Default::default(),
            bom_view: recorded(self.view).to_owned(),
        }
    }

    /// Gives the rebuilt parts back to the document they were read from, unchanged since,
    /// so it does not rebuild them again.
    fn keep(&self, doc: &mut AssemblyDocument) {
        let source = KernelSource::new(crate::startup::kernel());
        for (definition, part) in &self.documents {
            doc.keep_exact(*definition, part.clone(), &source);
        }
    }
}

/// How a drawing records its bill's view: nothing for parts only.
fn recorded(view: BomView) -> &'static str {
    if view == BomView::Parts { "" } else { view.name() }
}

/// The view of a drawing's bill of materials; parts only when it has none.
pub fn drawn_view(drawing: &Drawing) -> BomView {
    let mut tables = drawing.sheets.iter().flat_map(|s| &s.tables);
    tables.find_map(|t| BomView::from_name(&t.bom_view)).unwrap_or_default()
}

fn rigid(p: Placement) -> Rigid {
    Rigid { rotation: p.rotation.to_array(), translation: Vec3::new(p.translation.x, p.translation.y, p.translation.z) }
}

/// The open assembly's shown parts with their exact bodies, each rebuilt on the kernel at
/// the revision the assembly pins, placed where the assembly puts it and where its
/// exploded view does, and the bill of materials in `view`. A part with no exact body,
/// such as a mesh reference, refuses the drawing by name.
pub fn exact_parts(doc: &mut AssemblyDocument, view: BomView) -> Result<ExactParts, String> {
    exact_parts_for(doc, view, None)
}

fn exact_parts_for(doc: &mut AssemblyDocument, view: BomView, drawn: Option<&DocRef>) -> Result<ExactParts, String> {
    let exact = gather(doc, view, drawn)?.build()?;
    exact.keep(doc);
    Ok(exact)
}

/// [`exact_parts`] up to the rebuild itself. A drawing already made of the assembly, `drawn`,
/// says where the assembly's file is while the open one has none.
fn gather(doc: &mut AssemblyDocument, view: BomView, drawn: Option<&DocRef>) -> Result<Gathered, String> {
    doc.finish_loading();
    let exploded: HashMap<OccurrencePath, Placement> =
        if doc.assembly().explode.is_empty() { HashMap::new() } else { doc.exploded_worlds().into_iter().collect() };
    let occurrences = doc.placed_occurrences();
    let name = match (doc.path(), drawn) {
        (Some(path), _) => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        (None, Some(drawn)) => drawn.path.clone(),
        (None, None) => return Err("A drawing needs the assembly's file, so save the assembly first.".into()),
    };
    let reference = DocRef::new(doc.id(), DocKind::Assembly, name, doc.revision());
    let bill = doc.bom(view);
    // Which row each part occurrence is counted in: its own, or its sub-assembly's.
    let mut row_of: HashMap<OccurrencePath, u32> = HashMap::new();
    for line in &bill.lines {
        row_of.extend(line.occurrences.iter().map(|p| (p.clone(), line.row)));
    }
    let item = |path: &OccurrencePath| {
        let steps = path.steps();
        (1..=steps.len()).rev().find_map(|n| {
            let mut prefix = OccurrencePath::root();
            for step in &steps[..n] {
                prefix = prefix.child(*step);
            }
            row_of.get(&prefix).copied()
        })
    };
    let mut parts = Vec::new();
    let mut inputs: Vec<(DefinitionIndex, ExactInput)> = Vec::new();
    for occ in occurrences {
        // Hidden parts count in the BOM; only shown ones are drawn.
        if !occ.is_active_leaf() || occ.is_hidden() {
            continue;
        }
        if occ.kind != DocKind::Part {
            // Only a part has an exact body. A shown mesh reference refuses the drawing by
            // name rather than leaving a hole where it stands.
            let what = if occ.kind == DocKind::Mesh { "a mesh reference" } else { "not a part" };
            return Err(format!(
                "{} is {what} with no exact body to draw; hide it or take it out of the assembly to draw the rest",
                occ.label
            ));
        }
        if !inputs.iter().any(|(definition, _)| *definition == occ.definition) {
            let input = doc.exact_input(occ.definition).map_err(|e| format!("{}: {e}", occ.label))?;
            inputs.push((occ.definition, input));
        }
        parts.push(ShownPart {
            definition: occ.definition,
            placement: rigid(occ.placement),
            exploded: rigid(exploded.get(&occ.path).copied().unwrap_or(occ.placement)),
            item: item(&occ.path).ok_or_else(|| format!("{}: the bill of materials does not list it", occ.label))?,
            path: occ.path.to_string(),
            label: occ.label,
        });
    }
    let rows = bill.lines.into_iter().map(|line| BomRow {
        item: line.row,
        // Parts only and top level number their rows 1, 2, 3, with gaps after a delete.
        number: if line.item == line.row.to_string() { String::new() } else { line.item },
        part_number: line.part_number,
        name: line.name,
        file: line.file,
        quantity: line.quantity,
    });
    Ok(Gathered { reference, parts, inputs, exploded: !exploded.is_empty(), bom: rows.collect(), view })
}

impl Gathered {
    /// The parts rebuilt on the kernel: the slow step of a drawing, which the thread's
    /// interrupt stops.
    fn build(&self) -> Result<ExactParts, String> {
        let source = KernelSource::new(crate::startup::kernel());
        let mut built = HashMap::new();
        let mut documents = Vec::new();
        let mut parts = Vec::new();
        for shown in &self.parts {
            let failed = |e: &str| format!("{}: {e}", shown.label);
            let (kernel, bodies): (Arc<dyn Kernel>, Vec<BodyId>) = match built.get(&shown.definition) {
                Some(known) => Clone::clone(known),
                None => {
                    let input = self.inputs.iter().find(|(definition, _)| *definition == shown.definition);
                    let (_, input) = input.ok_or_else(|| failed("the part is unavailable"))?;
                    let exact = input.build(&source).map_err(|e| failed(&e))?;
                    let found = {
                        let part = exact.lock().map_err(|_| failed("the part is unavailable"))?;
                        let bodies = part.solid_bodies();
                        if bodies.is_empty() {
                            return Err(failed("the part has no body"));
                        }
                        (part.kernel().clone(), bodies)
                    };
                    documents.push((shown.definition, exact));
                    built.insert(shown.definition, found.clone());
                    found
                }
            };
            parts.push(ExactPart { kernel, bodies, shown: shown.clone() });
        }
        Ok(ExactParts {
            reference: self.reference.clone(),
            parts,
            exploded: self.exploded,
            bom: self.bom.clone(),
            view: self.view,
            documents,
        })
    }
}

/// What a new drawing of the assembly shows.
#[derive(Clone, Debug)]
pub struct AssemblyDrawingRequest {
    /// A template id, such as `iso-a3`.
    pub template: String,
    /// The views; `None` for the isometric alone when the assembly has an exploded view,
    /// else the isometric and the front.
    pub views: Option<Vec<StandardView>>,
    /// Show the exploded view; `None` for whenever the assembly has one.
    pub exploded: Option<bool>,
    /// Which bill of materials it lists.
    pub bom: BomView,
}

impl Default for AssemblyDrawingRequest {
    fn default() -> AssemblyDrawingRequest {
        AssemblyDrawingRequest { template: "iso-a3".into(), views: None, exploded: None, bom: BomView::default() }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub mod job;

/// A new drawing's parts and properties, gathered on the interface thread.
struct Making {
    parts: Gathered,
    new: NewAssemblyDrawing,
    name: String,
}

fn prepare_drawing(state: &mut AppState, request: &AssemblyDrawingRequest) -> Result<Making, String> {
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    if s.doc.is_dirty() || s.doc.path().is_none() {
        return Err("save the assembly first: its drawing refers to the saved file".into());
    }
    let templates = &library::library().templates;
    if !templates.iter().any(|t| t.id == request.template) {
        return Err(format!("no template `{}`", request.template));
    }
    let has_explode = !s.doc.assembly().explode.is_empty();
    let exploded = request.exploded.unwrap_or(has_explode);
    if exploded && !has_explode {
        return Err("the assembly has no exploded view; add explode steps or leave exploded off".into());
    }
    let views = request.views.clone().unwrap_or_else(|| {
        if exploded { vec![StandardView::Isometric] } else { vec![StandardView::Isometric, StandardView::Front] }
    });
    let parts = gather(&mut s.doc, request.bom, None)?;
    if parts.parts.is_empty() {
        return Err("the assembly shows no parts to draw".into());
    }
    let name = s.doc.name().to_owned();
    let new = NewAssemblyDrawing {
        template: library::template(&request.template).template(),
        meta: DrawingMeta {
            title: name.clone(),
            number: "SD-0001".into(),
            revision: "A".into(),
            designer: std::env::var("USER").map(|u| u.chars().take(24).collect()).unwrap_or_default(),
            date: crate::drawing::today(),
            units: Default::default(),
        },
        views,
        scale: None,
        balloons: true,
        exploded,
    };
    Ok(Making { parts, new, name })
}

/// A drawing worked out from the assembly, and the parts whose lines it could not all.
struct Made {
    exact: ExactParts,
    drawing: Drawing,
    incomplete: Vec<String>,
    rows: usize,
}

fn draw(making: &Making) -> Result<Made, String> {
    let exact = making.parts.build()?;
    let model = exact.model();
    let mut drawing = assembly::make_assembly_drawing(&model, &making.new).map_err(|e| e.to_string())?;
    // The title follows the assembly's name. One typed over it stays.
    drawing.source_properties.insert(soliddraft_drawing::PART_NAME.to_owned(), making.new.meta.title.clone());
    let (incomplete, rows) = (model.views.incomplete(), model.bom.len());
    drop(model);
    Ok(Made { exact, drawing, incomplete, rows })
}

/// What to add to a status line about parts whose lines could not all be worked out.
pub fn incomplete_note(parts: &[String]) -> String {
    let named = match parts {
        [] => return String::new(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, rest @ ..] => format!("{a}, {b} and {} more", rest.len()),
    };
    format!(" · Some lines of {named} could not be worked out; what is drawn of them is marked approximate")
}

/// The worked-out drawing as a session, and what the status line says of it.
fn made_session(state: &mut AppState, making: &Making, made: Made) -> (DrawingSession, String) {
    let Made { exact, drawing, incomplete, rows } = made;
    if let Some(a) = state.assembly.session.as_mut() {
        exact.keep(&mut a.doc);
    }
    let mut doc = DrawingDoc::new(drawing);
    doc.named_after(&making.name);
    doc.touch();
    let session = DrawingSession::new(doc);
    let said = format!(
        "Drawing of {} · {} · {rows} BOM row{}{}",
        making.name,
        if making.new.exploded { "exploded" } else { "assembled" },
        if rows == 1 { "" } else { "s" },
        incomplete_note(&incomplete)
    );
    (session, said)
}

/// Makes a worked-out drawing the open drawing.
fn put_made(state: &mut AppState, session: DrawingSession) {
    state.assembly.active = false;
    state.drawing.tree_hidden = false;
    state.drawing.session = Some(session);
    state.drawing.new = None;
    state.drawing.active = true;
    state.tool_document = Some(crate::app::Tab::Drawing);
}

/// [`put_made`] for the window, which asks first about unsaved changes in the drawing it replaces:
/// one made before this began, or changed while the views were worked out.
fn arrive_made(state: &mut AppState, making: &Making, made: Made, took: std::time::Duration) {
    let (mut session, said) = made_session(state, making, made);
    session.redraw_took = Some(took);
    crate::drawing::take_place(state, move |state| {
        put_made(state, session);
        state.note(said, crate::state::NoteKind::Ok);
    });
}

/// Makes a drawing of the open assembly, its first view ballooned, and makes it the open
/// drawing, waiting for it. The assembly must be saved: the drawing refers to its file.
pub fn make_drawing(state: &mut AppState, request: &AssemblyDrawingRequest) -> Result<String, String> {
    let making = prepare_drawing(state, request)?;
    let made = draw(&making)?;
    let (session, said) = made_session(state, &making, made);
    put_made(state, session);
    Ok(said)
}

/// [`make_drawing`] for the window: the views are worked out off the interface thread. The
/// browser has one thread and waits.
pub(crate) fn start_drawing(state: &mut AppState, request: &AssemblyDrawingRequest) -> Result<(), String> {
    #[cfg(target_arch = "wasm32")]
    {
        let began = web_time::Instant::now();
        let making = prepare_drawing(state, request)?;
        let made = draw(&making)?;
        arrive_made(state, &making, made, began.elapsed());
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let making = prepare_drawing(state, request)?;
        let began = std::time::Instant::now();
        job::start(state, move || {
            let made = draw(&making);
            // It says what it made itself, once it is in.
            Box::new(move |state: &mut AppState| {
                made.map(|made| {
                    arrive_made(state, &making, made, began.elapsed());
                    None
                })
            })
        })
    }
}

/// True when the open drawing shows an assembly.
pub fn drawing_is_of_assembly(state: &AppState) -> bool {
    state.drawing.session.as_ref().is_some_and(|s| s.doc.drawing.model.kind == DocKind::Assembly)
}

/// The open drawing and the parts of its assembly, gathered to bring it up to date.
struct Updating {
    parts: Gathered,
    drawing: Drawing,
}

fn prepare_update(state: &mut AppState) -> Result<Updating, String> {
    let d = state.drawing.session.as_ref().ok_or("no drawing is open")?;
    let wanted = d.doc.drawing.model.id;
    let drawing = d.doc.drawing.clone();
    let a = state.assembly.session.as_mut().ok_or("open the drawing's assembly first")?;
    if Some(a.doc.id()) != wanted {
        return Err("the open assembly is not the one this drawing shows; open it first".into());
    }
    // As a part's drawing does, it takes the open assembly as it is now, saved or not.
    Ok(Updating { parts: gather(&mut a.doc, drawn_view(&drawing), Some(&drawing.model))?, drawing })
}

fn redraw(updating: &Updating) -> Result<Made, String> {
    let exact = updating.parts.build()?;
    let model = exact.model();
    let drawing = assembly::update_assembly_drawing(&updating.drawing, &model).map_err(|e| e.to_string())?;
    let (incomplete, rows) = (model.views.incomplete(), model.bom.len());
    drop(model);
    Ok(Made { exact, drawing, incomplete, rows })
}

/// Puts the redrawn drawing into the open one, as one undo step.
fn show_update(state: &mut AppState, made: Made) -> Result<String, String> {
    let Made { exact, drawing: next, incomplete, rows } = made;
    if let Some(a) = state.assembly.session.as_mut() {
        exact.keep(&mut a.doc);
    }
    let d = state.drawing.session.as_mut().ok_or("no drawing is open")?;
    let dangling = next.annotations_needing_attention().count();
    d.doc.apply(Command::UpdateFromAssembly { drawing: Box::new(next) }, None)?;
    d.doc.seen_digest = d.doc.drawing.model.pinned.clone();
    let to_look_at = match dangling {
        0 => String::new(),
        1 => "1 annotation needs a look".to_owned(),
        n => format!("{n} annotations need a look"),
    };
    let detail = format!("{to_look_at}{}", incomplete_note(&incomplete));
    crate::behind::drew(state, detail.trim_start_matches(" · ").to_owned());
    Ok(format!(
        "Updated from the assembly · {rows} BOM rows · {dangling} annotation{} to check{}",
        if dangling == 1 { "" } else { "s" },
        incomplete_note(&incomplete)
    ))
}

/// Brings the open drawing of an assembly to the open assembly, waiting for it: views,
/// BOM, balloons and pin as one undo step. The drawing's assembly must be the open one.
pub fn update(state: &mut AppState) -> Result<String, String> {
    let updating = prepare_update(state)?;
    let made = redraw(&updating)?;
    show_update(state, made)
}

/// [`update`] for the window, off the interface thread outside the browser: `false` while it
/// goes on, which then tells [`crate::behind::brought`] how it came out.
pub(crate) fn start_update(state: &mut AppState, asked: crate::behind::Asked) -> Result<bool, String> {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = asked;
        let began = web_time::Instant::now();
        let said = update(state)?;
        if let Some(session) = state.drawing.session.as_mut() {
            session.redraw_took = Some(began.elapsed());
            session.say(said);
        }
        Ok(true)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let updating = prepare_update(state)?;
        job::start(state, move || {
            let made = redraw(&updating);
            Box::new(move |state: &mut AppState| {
                let said = made.and_then(|made| show_update(state, made));
                if let (Ok(said), Some(session)) = (&said, state.drawing.session.as_mut()) {
                    session.say(said.clone());
                }
                crate::behind::brought(state, crate::behind::Shown::Drawing, said.clone().map(drop), asked);
                said.map(Some)
            })
        })?;
        Ok(false)
    }
}

/// A placed derived view: its label, its id and the parts whose lines it could not all
/// work out.
pub type Placed = (String, u32, Vec<String>);

/// Places a view `make` derives from the assembly drawing's view `parent`, every part
/// drawn by its kernel, as one undo step. The drawing's assembly must be the open one, at
/// the revision the drawing shows.
/// Returns the new view's label and id, with the parts it could not finish.
fn place_derived(
    state: &mut AppState,
    parent: ViewId,
    what: &str,
    make: impl FnOnce(&Drawing, &AssemblyModel<'_>, usize) -> Result<View, DrawingError>,
) -> Result<Placed, String> {
    let d = state.drawing.session.as_ref().ok_or("no drawing is open")?;
    let sheet = project::sheet_of(&d.doc.drawing, parent).ok_or("no such view")?;
    place_on(state, sheet, what, |drawing, model| make(drawing, model, sheet))
}

/// Places a view `make` draws from the assembly on sheet `sheet`, as one undo step. The
/// drawing's assembly must be the open one, at the revision the drawing shows.
fn place_on(
    state: &mut AppState,
    sheet: usize,
    what: &str,
    make: impl FnOnce(&Drawing, &AssemblyModel<'_>) -> Result<View, DrawingError>,
) -> Result<Placed, String> {
    let d = state.drawing.session.as_ref().ok_or("no drawing is open")?;
    let wanted = d.doc.drawing.model.id;
    let pinned = d.doc.drawing.model.pinned.clone();
    let a = state.assembly.session.as_mut().ok_or("open the drawing's assembly first")?;
    if Some(a.doc.id()) != wanted {
        return Err("the open assembly is not the one this drawing shows; open it first".into());
    }
    // A view of another revision would sit beside the drawing's views of this one.
    if a.doc.revision() != pinned {
        return Err(format!(
            "{what}: the assembly has changed since the drawing's views were made; Rebuild the drawing first"
        ));
    }
    let exact = exact_parts_for(&mut a.doc, drawn_view(&d.doc.drawing), Some(&d.doc.drawing.model))?;
    let model = exact.model();
    let d = state.drawing.session.as_mut().expect("checked above");
    let view = make(&d.doc.drawing, &model).map_err(|e| format!("{what}: {e}"))?;
    let id = view.id;
    d.doc.apply(Command::PlaceView { sheet, view }, None)?;
    let drawing = &d.doc.drawing;
    let label = drawing
        .sheet_of(id)
        .and_then(|s| s.view(id).map(|v| project::view_label_in(drawing, s, v)))
        .unwrap_or_default();
    let incomplete = model.views.incomplete();
    if !incomplete.is_empty() {
        d.say(format!("{what} view placed{}", incomplete_note(&incomplete)));
    }
    Ok((label, id.0, incomplete))
}

/// Section of an assembly drawing's view `parent` along a horizontal or vertical line
/// through the model point `through`, every part cut by its kernel, placed in line with
/// the view as one undo step. Returns the section's label and id.
pub fn section(
    state: &mut AppState,
    parent: ViewId,
    through: Vec3,
    horizontal: bool,
    flip: bool,
) -> Result<Placed, String> {
    place_derived(state, parent, "Section", |drawing, model, sheet| {
        assembly::new_assembly_section(drawing, model, sheet, parent, through, horizontal, flip)
    })
}

/// A view folded off an assembly drawing's view `parent` on `direction`'s side, placed
/// as one undo step. Returns its label and id.
pub fn projected(state: &mut AppState, parent: ViewId, direction: FoldDirection) -> Result<Placed, String> {
    place_derived(state, parent, "Projected", |drawing, model, sheet| {
        assembly::new_assembly_projected(drawing, model, sheet, parent, direction)
    })
}

/// The flat pattern of a sheet metal part of an assembly drawing's assembly: the part at
/// occurrence `component`, or the only sheet metal part when none is named. Placed on the
/// shown sheet at the free place nearest `near`, as one undo step.
pub fn flat_pattern(state: &mut AppState, component: Option<&str>, near: Option<Point2>) -> Result<Placed, String> {
    let sheet = state.drawing.session.as_ref().ok_or("no drawing is open")?.sheet;
    place_on(state, sheet, "Flat pattern", |drawing, model| {
        let component = match component {
            Some(component) => component.to_owned(),
            None => only_sheet_part(model)?,
        };
        assembly::new_assembly_flat(drawing, model, sheet, &component, near)
    })
}

/// The occurrence to unfold when the assembly has one sheet metal part, in any number.
fn only_sheet_part(model: &AssemblyModel<'_>) -> Result<String, DrawingError> {
    let sheets: Vec<_> = model
        .parts
        .iter()
        .zip(&model.items)
        .filter(|(part, _)| part.namer.as_deref().and_then(|namer| namer.flat_pattern("")).is_some())
        .collect();
    let Some((first, item)) = sheets.first() else {
        return Err(DrawingError::BadRequest("The assembly has no sheet metal part.".into()));
    };
    if sheets.iter().any(|(_, other)| other != item) {
        let names: Vec<String> =
            sheets.iter().map(|(part, _)| format!("{} ({})", part.component, part.label)).collect();
        return Err(DrawingError::BadRequest(format!("Name the sheet metal part to unfold: {}", names.join(", "))));
    }
    Ok(first.component.clone())
}

/// A detail of an assembly drawing's view `parent` round the model point `center`,
/// inside a circle of `radius` view millimetres, magnified `factor` times, placed as one
/// undo step. Returns its label and id.
pub fn detail(state: &mut AppState, parent: ViewId, center: Vec3, radius: f64, factor: f64) -> Result<Placed, String> {
    place_derived(state, parent, "Detail", |drawing, model, sheet| {
        assembly::new_assembly_detail(drawing, model, sheet, parent, center, radius, factor)
    })
}
