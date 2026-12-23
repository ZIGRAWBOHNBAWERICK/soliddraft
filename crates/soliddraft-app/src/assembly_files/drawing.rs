//! Drawings of the open assembly: the assembly as `soliddraft-drawing` reads it, making a
//! drawing of it with a BOM and balloons, and bringing one up to date. From the window,
//! the views are worked out off the interface thread and can be cancelled.

use crate::drawing::{DrawingDoc, DrawingSession};
use crate::state::AppState;
use soliddraft_assembly::{AssemblyDocument, BomView, KernelSource, OccurrencePath, Placement};
use soliddraft_document::{DocKind, DocRef};
use soliddraft_drawing::assembly::{self, AssemblyModel, BomRow, NewAssemblyDrawing};
use soliddraft_drawing::placed::{PlacedPart, Rigid};
use soliddraft_drawing::{Command, Drawing, DrawingError, DrawingMeta, FoldDirection, View, ViewId, library, project};
use soliddraft_kernel_api::drawing::StandardView;
use soliddraft_kernel_api::{BodyId, Kernel, Vec3};
use soliddraft_model::Document as PartDocument;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// One shown part occurrence with its exact body.
struct ExactPart {
    kernel: Arc<dyn Kernel>,
    body: BodyId,
    placement: Rigid,
    exploded: Rigid,
    path: String,
    label: String,
    item: u32,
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
    _documents: Vec<Arc<Mutex<PartDocument>>>,
}

impl ExactParts {
    /// The assembly as `soliddraft-drawing` reads it.
    pub fn model(&self) -> AssemblyModel<'_> {
        AssemblyModel {
            reference: Some(self.reference.clone()),
            parts: self
                .parts
                .iter()
                .map(|p| {
                    PlacedPart::from_kernel(p.kernel.as_ref(), p.body, p.placement, p.path.clone(), p.label.clone())
                })
                .collect(),
            items: self.parts.iter().map(|p| p.item).collect(),
            exploded: if self.exploded { self.parts.iter().map(|p| p.exploded).collect() } else { Vec::new() },
            bom: self.bom.clone(),
            views: Default::default(),
            bom_view: recorded(self.view).to_owned(),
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
    doc.finish_loading();
    let exploded: HashMap<OccurrencePath, Placement> =
        if doc.assembly().explode.is_empty() { HashMap::new() } else { doc.exploded_worlds().into_iter().collect() };
    let occurrences = doc.placed_occurrences();
    let path = doc.path().ok_or("save the assembly first: its drawing refers to its file")?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let reference = DocRef::new(doc.id(), DocKind::Assembly, name, doc.revision());
    let source = KernelSource::new(crate::startup::kernel());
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
    let mut documents = Vec::new();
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
        let exact = doc.exact(occ.definition, &source).map_err(|e| format!("{}: {e}", occ.label))?;
        let (kernel, body) = {
            let part = exact.lock().map_err(|_| format!("{}: the part is unavailable", occ.label))?;
            let body = part.body().ok_or_else(|| format!("{}: the part has no body", occ.label))?;
            (part.kernel().clone(), body)
        };
        parts.push(ExactPart {
            kernel,
            body,
            placement: rigid(occ.placement),
            exploded: rigid(exploded.get(&occ.path).copied().unwrap_or(occ.placement)),
            item: item(&occ.path).ok_or_else(|| format!("{}: the bill of materials does not list it", occ.label))?,
            path: occ.path.to_string(),
            label: occ.label,
        });
        documents.push(exact);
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
    Ok(ExactParts {
        reference,
        parts,
        exploded: !exploded.is_empty(),
        bom: rows.collect(),
        view,
        _documents: documents,
    })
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
    exact: ExactParts,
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
    let exact = exact_parts(&mut s.doc, request.bom)?;
    if exact.parts.is_empty() {
        return Err("the assembly shows no parts to draw".into());
    }
    let name = s.doc.assembly().name.clone();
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
    Ok(Making { exact, new, name })
}

/// A drawing worked out from the assembly, and the parts whose lines it could not all.
struct Made {
    drawing: Drawing,
    incomplete: Vec<String>,
    rows: usize,
}

fn draw(making: &Making) -> Result<Made, String> {
    let model = making.exact.model();
    let drawing = assembly::make_assembly_drawing(&model, &making.new).map_err(|e| e.to_string())?;
    Ok(Made { drawing, incomplete: model.views.incomplete(), rows: model.bom.len() })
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

/// Makes the worked-out drawing the open drawing.
fn show_made(state: &mut AppState, making: &Making, made: Made) -> String {
    let Made { drawing, incomplete, rows } = made;
    let mut doc = DrawingDoc::new(drawing);
    doc.touch();
    let session = DrawingSession::new(doc);
    state.assembly.active = false;
    state.drawing.tree_hidden = false;
    state.drawing.session = Some(session);
    state.drawing.new = None;
    state.drawing.active = true;
    state.tool_document = Some(crate::app::Tab::Drawing);
    format!(
        "Drawing of {} · {} · {rows} BOM row{}{}",
        making.name,
        if making.new.exploded { "exploded" } else { "assembled" },
        if rows == 1 { "" } else { "s" },
        incomplete_note(&incomplete)
    )
}

/// Makes a drawing of the open assembly, its first view ballooned, and makes it the open
/// drawing, waiting for it. The assembly must be saved: the drawing refers to its file.
pub fn make_drawing(state: &mut AppState, request: &AssemblyDrawingRequest) -> Result<String, String> {
    let making = prepare_drawing(state, request)?;
    let made = draw(&making)?;
    Ok(show_made(state, &making, made))
}

/// [`make_drawing`] for the window: the views are worked out off the interface thread. The
/// browser has one thread and waits.
pub(crate) fn start_drawing(state: &mut AppState, request: &AssemblyDrawingRequest) -> Result<(), String> {
    #[cfg(target_arch = "wasm32")]
    {
        let said = make_drawing(state, request)?;
        state.note(said, crate::state::NoteKind::Ok);
        Ok(())
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let making = prepare_drawing(state, request)?;
        job::start(state, move || {
            let made = draw(&making);
            Box::new(move |state: &mut AppState| made.map(|made| show_made(state, &making, made)))
        })
    }
}

/// True when the open drawing shows an assembly.
pub fn drawing_is_of_assembly(state: &AppState) -> bool {
    state.drawing.session.as_ref().is_some_and(|s| s.doc.drawing.model.kind == DocKind::Assembly)
}

/// The open drawing and the parts of its assembly, gathered to bring it up to date.
struct Updating {
    exact: ExactParts,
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
    if a.doc.is_dirty() {
        return Err("save the assembly first: the drawing pins its saved revision".into());
    }
    Ok(Updating { exact: exact_parts(&mut a.doc, drawn_view(&drawing))?, drawing })
}

fn redraw(updating: &Updating) -> Result<Made, String> {
    let model = updating.exact.model();
    let drawing = assembly::update_assembly_drawing(&updating.drawing, &model).map_err(|e| e.to_string())?;
    Ok(Made { drawing, incomplete: model.views.incomplete(), rows: model.bom.len() })
}

/// Puts the redrawn drawing into the open one, as one undo step.
fn show_update(state: &mut AppState, made: Made) -> Result<String, String> {
    let Made { drawing: next, incomplete, rows } = made;
    let d = state.drawing.session.as_mut().ok_or("no drawing is open")?;
    let dangling = next.annotations_needing_attention().count();
    d.doc.apply(Command::UpdateFromAssembly { drawing: Box::new(next) }, None)?;
    d.doc.seen_digest = d.doc.drawing.model.pinned.clone();
    Ok(format!(
        "Updated from the assembly · {rows} BOM rows · {dangling} balloon{} to check{}",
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

/// [`update`] for the window, off the interface thread outside the browser.
pub(crate) fn start_update(state: &mut AppState) -> Result<String, String> {
    #[cfg(target_arch = "wasm32")]
    {
        update(state)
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
                said
            })
        })?;
        Ok("Rebuilding the assembly drawing…".into())
    }
}

/// Places a view `make` derives from the assembly drawing's view `parent`, every part
/// drawn by its kernel, as one undo step. The drawing's assembly must be the open one, at
/// the revision the drawing shows.
/// Returns the new view's label and id.
fn place_derived(
    state: &mut AppState,
    parent: ViewId,
    what: &str,
    make: impl FnOnce(&Drawing, &AssemblyModel<'_>, usize) -> Result<View, DrawingError>,
) -> Result<(String, u32), String> {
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
    let exact = exact_parts(&mut a.doc, drawn_view(&d.doc.drawing))?;
    let model = exact.model();
    let d = state.drawing.session.as_mut().expect("checked above");
    let drawing = &d.doc.drawing;
    let sheet = project::sheet_of(drawing, parent).ok_or("no such view")?;
    let view = make(drawing, &model, sheet).map_err(|e| format!("{what}: {e}"))?;
    let id = view.id;
    d.doc.apply(Command::PlaceView { sheet, view }, None)?;
    let drawing = &d.doc.drawing;
    let label = drawing
        .sheet_of(id)
        .and_then(|s| s.view(id).map(|v| project::view_label_in(drawing, s, v)))
        .unwrap_or_default();
    Ok((label, id.0))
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
) -> Result<(String, u32), String> {
    place_derived(state, parent, "Section", |drawing, model, sheet| {
        assembly::new_assembly_section(drawing, model, sheet, parent, through, horizontal, flip)
    })
}

/// A view folded off an assembly drawing's view `parent` on `direction`'s side, placed
/// as one undo step. Returns its label and id.
pub fn projected(state: &mut AppState, parent: ViewId, direction: FoldDirection) -> Result<(String, u32), String> {
    place_derived(state, parent, "Projected", |drawing, model, sheet| {
        assembly::new_assembly_projected(drawing, model, sheet, parent, direction)
    })
}

/// A detail of an assembly drawing's view `parent` round the model point `center`,
/// inside a circle of `radius` view millimetres, magnified `factor` times, placed as one
/// undo step. Returns its label and id.
pub fn detail(
    state: &mut AppState,
    parent: ViewId,
    center: Vec3,
    radius: f64,
    factor: f64,
) -> Result<(String, u32), String> {
    place_derived(state, parent, "Detail", |drawing, model, sheet| {
        assembly::new_assembly_detail(drawing, model, sheet, parent, center, radius, factor)
    })
}
