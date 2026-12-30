//! What a right-click in an assembly is for. It selects the part under the pointer, unless
//! the click is on something chosen already, and the shared menu ([`crate::context_menu`])
//! then acts on what is chosen. The view and the tree open the same menu.
//!
//! One rule says what a row of that menu acts on: everything chosen, and for a row that
//! needs a part, the one under the pointer inside the sub-assembly chosen. [`fits`] holds
//! it for every command: a row that cannot take what is chosen is not in the menu.

use super::{AssemblyAction, AssemblySession};
use crate::icons::Icon;
use crate::menu::{self, Row};
use crate::state::{AppAction, AppState};
use soliddraft_assembly::{
    ComponentId, Flags, LoadState, OccurrenceIndex, OccurrencePath, Selection, ShownConfiguration,
};
use soliddraft_document::DocKind;
use soliddraft_tessellation::mesh::{DisplayMesh, MeshFace};
use std::sync::Arc;

impl AssemblySession {
    /// Takes a right-click in the view, which met `picked`. One on anything inside a chosen
    /// sub-assembly is on the sub-assembly, as a click selects it whole.
    pub(crate) fn aim_in_view(&mut self, picked: Option<Selection>) {
        let on = picked.as_ref().map(|p| {
            let around = self.chosen.iter().filter(|chosen| p.path.starts_with(chosen));
            around.max_by_key(|chosen| chosen.steps().len()).unwrap_or(&p.path).clone()
        });
        self.aim(on, picked);
    }

    /// Takes a right-click on the row at `path`, or on the assembly's own.
    pub(crate) fn aim_at_row(&mut self, path: Option<OccurrencePath>) {
        self.aim(path.clone(), path.map(|path| Selection { path, face: None }));
    }

    fn aim(&mut self, on: Option<OccurrencePath>, picked: Option<Selection>) {
        match on {
            // The menu is for all that is chosen when the click is on one of them.
            Some(path) if self.chosen.contains(&path) => self.selected = Some(path),
            on => self.select(on),
        }
        self.picked = picked;
        self.choices = self.selected_row().and_then(|row| {
            let component = super::root_component(self.selected.as_ref()?)?;
            let definition = self.doc.table().definition(row);
            Some((component, self.doc.shown_configuration(definition)?))
        });
    }

    /// Lets go of the face the last click met, as of every pick ([`crate::picks`]). The part
    /// stays selected.
    pub(crate) fn release_face(&mut self) {
        if let Some(picked) = self.picked.as_mut() {
            picked.face = None;
        }
    }
}

/// The part or sub-assembly the menu is for: the one selected.
pub(crate) fn aimed(state: &AppState) -> Option<&OccurrencePath> {
    state.assembly.session.as_ref()?.selected.as_ref()
}

/// [`aimed`], when it is all that is chosen.
pub(crate) fn aimed_alone(state: &AppState) -> Option<&OccurrencePath> {
    aimed(state).filter(|_| super::picked(state).len() == 1)
}

/// The part Edit part, Open part and Start sketch are for: the one selected, or the one
/// the click met inside the sub-assembly selected.
pub(crate) fn aimed_part(state: &AppState) -> Option<OccurrencePath> {
    aimed_alone(state)?;
    let s = state.assembly.session.as_ref()?;
    let path = super::edit_target(s)?;
    let row = s.doc.table().find(&path)?;
    (s.doc.store().get(s.doc.table().definition(row)).kind == DocKind::Part).then_some(path)
}

/// The part the click met inside the sub-assembly selected, with its name.
pub(crate) fn part_inside(state: &AppState) -> Option<(OccurrencePath, String)> {
    let part = aimed_part(state).filter(|part| aimed(state) != Some(part))?;
    let s = state.assembly.session.as_ref()?;
    let name = s.doc.listed_label(s.doc.table().find(&part)?);
    Some((part, name))
}

/// The sub-assembly to open for what is chosen, and its name: the one chosen, else the one
/// that holds the part chosen. The browser has no files to open it from.
pub(crate) fn sub_to_open(state: &AppState) -> Option<(OccurrencePath, String)> {
    let path = aimed_alone(state).filter(|_| !cfg!(target_arch = "wasm32"))?.clone();
    let s = state.assembly.session.as_ref()?;
    let table = s.doc.table();
    let chosen = table.find(&path)?;
    let sub = if table.flags(chosen).has(Flags::ASSEMBLY) { path } else { path.parent()? };
    let row = table.find(&sub).filter(|_| !sub.is_root())?;
    Some((sub, s.doc.listed_label(row)))
}

/// Why what is chosen cannot be replaced, fixed or deleted in this assembly: some of it is a
/// pattern's copy, or placed by a sub-assembly's own file.
pub(crate) fn changed_elsewhere(state: &AppState) -> Option<String> {
    let s = state.assembly.session.as_ref()?;
    let table = s.doc.table();
    super::picked(state).iter().find_map(|path| {
        if path.steps().iter().any(|step| step.member.is_some()) {
            return Some("A pattern's copies follow their original: change the original".to_owned());
        }
        let parent = path.parent().filter(|parent| !parent.is_root())?;
        let name = |p: &OccurrencePath| table.find(p).map(|row| s.doc.listed_label(row));
        let (part, sub) = (name(path)?, name(&parent)?);
        Some(format!("{part} is part of {sub}: open {sub} to change its parts"))
    })
}

/// Whether the command `id` can act on what is chosen. One that is not about components
/// can.
pub(crate) fn fits(state: &AppState, id: &str) -> bool {
    let chosen = super::picked(state);
    let own = || chosen.iter().all(|path| path.steps().len() == 1);
    match id {
        "assembly_sketch" => flat_face(state).is_some(),
        "assembly_edit_part" | "assembly_open_part" => aimed_part(state).is_some(),
        "assembly_move" => chosen.len() == 1 && any_drawn(state),
        "assembly_hide" | "assembly_isolate" | "assembly_mate" => any_drawn(state),
        "assembly_set_flexible" => chosen.len() == 1,
        // A part inside a sub-assembly is replaced, repeated, fixed and deleted in that file.
        // Replace, Fix and Delete stay in the menu all the same, greyed with that said
        // ([`changed_elsewhere`]).
        "assembly_replace" => chosen.len() == 1,
        "assembly_mirror" | "assembly_pattern" => own(),
        "assembly_form_subassembly" => chosen.iter().all(super::fixable),
        "assembly_to_solid" => aims_at_mesh(state),
        _ => true,
    }
}

/// Whether anything chosen has a part to draw: one that is suppressed or not loaded has
/// nothing to hide, move or show alone.
pub(crate) fn any_drawn(state: &AppState) -> bool {
    let Some(s) = state.assembly.session.as_ref() else { return false };
    let table = s.doc.table();
    let drawn = |r: OccurrenceIndex| {
        let gone = [Flags::REMOVED, Flags::SUPPRESSED, Flags::ASSEMBLY].iter().any(|flag| table.flags(r).has(*flag));
        !gone && s.doc.store().get(table.definition(r)).state != LoadState::Failed
    };
    super::picked(state).iter().filter_map(|path| table.find(path)).any(|row| table.subtree(row).into_iter().any(drawn))
}

fn row(state: &AppState) -> Option<(&AssemblySession, OccurrenceIndex)> {
    let s = state.assembly.session.as_ref()?;
    Some((s, s.selected_row()?))
}

/// Its name, or how many there are.
pub(crate) fn aimed_at(state: &AppState) -> String {
    let Some(s) = state.assembly.session.as_ref() else { return String::new() };
    match (s.chosen.len(), s.selected_row()) {
        (0 | 1, Some(row)) => s.doc.listed_label(row),
        (0 | 1, None) => s.doc.name().to_owned(),
        (n, _) => format!("{n} parts"),
    }
}

/// Whether anything chosen is a mesh of an imported scene, or a sub-assembly that places one.
fn aims_at_mesh(state: &AppState) -> bool {
    let Some(s) = state.assembly.session.as_ref() else { return false };
    let table = s.doc.table();
    let live = |r: &OccurrenceIndex| !table.flags(*r).has(Flags::REMOVED);
    let mesh = |r: OccurrenceIndex| s.doc.store().get(table.definition(r)).kind == DocKind::Mesh;
    let holds = |row| {
        mesh(row) || table.flags(row).has(Flags::ASSEMBLY) && table.subtree(row).into_iter().filter(live).any(mesh)
    };
    super::picked(state).iter().filter_map(|path| table.find(path)).any(holds)
}

/// Whether everything chosen is hidden, so the switch shows it.
pub(crate) fn all_hidden(state: &AppState) -> bool {
    let picked = super::picked(state);
    let hidden = state.assembly.session.as_ref().map(|s| s.doc.hidden()).unwrap_or_default();
    !picked.is_empty() && picked.iter().all(|path| hidden.contains(path))
}

/// Whether everything chosen is suppressed by its own choice, so the command brings it back.
pub(crate) fn all_suppressed(state: &AppState) -> bool {
    let picked = super::picked(state);
    let suppressed = state.assembly.session.as_ref().map(|s| s.doc.suppressed()).unwrap_or_default();
    !picked.is_empty() && picked.iter().all(|path| suppressed.contains(path))
}

/// Why what is chosen cannot be suppressed or brought back, if it cannot.
pub(crate) fn not_suppressible(state: &AppState) -> Option<String> {
    let picked = super::picked(state);
    if picked.is_empty() {
        return Some("Select a component".to_owned());
    }
    let s = state.assembly.session.as_ref()?;
    let table = s.doc.table();
    picked.iter().find_map(|path| {
        let row = table.find(&path.parent().filter(|parent| !parent.is_root())?)?;
        let name = table.flags(row).has(Flags::SUPPRESSED).then(|| s.doc.listed_label(row))?;
        Some(format!("{name} is suppressed, and its parts with it. Unsuppress {name} first"))
    })
}

/// Why what is chosen cannot be moved, if it cannot.
pub(crate) fn held(state: &AppState) -> Option<String> {
    let chosen = super::picked(state);
    let [path] = chosen.as_slice() else {
        return Some(if chosen.is_empty() { "Select a part" } else { "Select one part" }.to_owned());
    };
    let s = state.assembly.session.as_ref()?;
    let mover = s.doc.mover(path);
    if !s.doc.is_fixed(&mover) {
        return None;
    }
    if mover == *path {
        let why =
            if super::fixable(path) { "It is fixed. Choose Float first" } else { "It is fixed as its original is" };
        return Some(why.to_owned());
    }
    let name = s.doc.table().find(&mover).map(|row| s.doc.listed_label(row))?;
    Some(format!("{name} is fixed and holds it. Select {name}, then choose Float"))
}

/// The configurations it can show, with the one it shows.
pub(crate) fn configurations(state: &AppState) -> Option<&(ComponentId, Arc<ShownConfiguration>)> {
    aimed_alone(state)?;
    state.assembly.session.as_ref()?.choices.as_ref()
}

pub(crate) fn configuration_panel(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<AppAction>) {
    let Some((component, shown)) = configurations(state) else { return };
    for name in &shown.choices {
        if Row::marked(menu::Mark::None, name).selected(*name == shown.name).show(ui) {
            actions.push(AppAction::Assembly(AssemblyAction::SetConfiguration(*component, name.clone())));
        }
    }
}

/// The colour of everything chosen in this assembly, picked in place.
pub(crate) fn colour_panel(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<AppAction>) {
    use soliddraft_materials::{Appearance, Srgb};
    let Some((s, row)) = row(state) else { return };
    let paths = super::picked(state);
    let assembly = s.doc.assembly();
    let existing = match assembly.viewport_state() {
        Some(display) => display.view.appearances.iter().any(|(p, _)| paths.contains(p)),
        None => {
            let all = soliddraft_document::ConfigScope::All;
            assembly.appearances.iter().any(|a| paths.contains(&a.path) && a.scope == all)
        }
    };
    let shown = s.doc.table().colour(row).cloned().unwrap_or_else(Appearance::default_part);
    let id = ui.id().with(&paths);
    let c = shown.base_color;
    let mut rgb = ui.data_mut(|d| d.get_temp::<[u8; 3]>(id).unwrap_or([c.r, c.g, c.b]));
    // The picker itself: a button that opens it would close the menu it stands in.
    let mut ink = egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
    ui.spacing_mut().slider_width = 200.0;
    if egui::color_picker::color_picker_color32(ui, &mut ink, egui::color_picker::Alpha::Opaque) {
        rgb = [ink.r(), ink.g(), ink.b()];
    }
    ui.data_mut(|d| d.insert_temp(id, rgb));
    menu::line(ui);
    let colour = Srgb::new(rgb[0], rgb[1], rgb[2]);
    if Row::new(Icon::Check, "Apply colour").show(ui) {
        let appearance = crate::properties::painted(&shown, colour, 1.0);
        actions.push(AppAction::Assembly(AssemblyAction::SetColour(paths.clone(), Some(appearance))));
    }
    if existing && Row::new(Icon::Close, "Remove colour").show(ui) {
        ui.data_mut(|d| d.remove::<[u8; 3]>(id));
        actions.push(AppAction::Assembly(AssemblyAction::SetColour(paths, None)));
    }
}

/// The face the last click in the view met on what is selected, when it has a lasting name.
pub(crate) fn clicked_face(state: &AppState) -> Option<(OccurrencePath, String)> {
    let s = state.assembly.session.as_ref()?;
    let picked = s.picked.as_ref().filter(|p| s.selected.as_ref().is_some_and(|path| p.path.starts_with(path)))?;
    let name = picked.face.as_ref().filter(|name| serde_json::from_str::<soliddraft_model::FaceRef>(name).is_ok())?;
    Some((picked.path.clone(), name.clone()))
}

/// That face, when it is flat and of a part, and nothing beside it is chosen: where a
/// sketch can start.
pub(crate) fn flat_face(state: &AppState) -> Option<(OccurrencePath, String)> {
    aimed_alone(state)?;
    let (path, name) = clicked_face(state)?;
    let s = state.assembly.session.as_ref()?;
    let definition = s.doc.store().get(s.doc.table().definition(s.doc.table().find(&path)?));
    let mesh = definition.mesh.as_ref().filter(|_| definition.kind == DocKind::Part)?;
    let face = mesh.faces.iter().find(|face| face.name == name)?;
    is_flat(mesh, face).then_some((path, name))
}

/// Whether the face's triangles lie in one plane. The part's own surface has the last word
/// when the sketch starts.
fn is_flat(mesh: &DisplayMesh, face: &MeshFace) -> bool {
    let corners = &mesh.indices[face.first as usize * 3..(face.first + face.count) as usize * 3];
    let at = |i: &u32| glam::Vec3::from_array(mesh.positions[*i as usize]).as_dvec3();
    let normal = |t: &[u32; 3]| (at(&t[1]) - at(&t[0])).cross(at(&t[2]) - at(&t[0]));
    let Some(widest) =
        corners.as_chunks::<3>().0.iter().max_by(|a, b| normal(a).length().total_cmp(&normal(b).length()))
    else {
        return false;
    };
    let (origin, up) = (at(&widest[0]), normal(widest).normalize_or_zero());
    let (mut size, mut off) = (0.0_f64, 0.0_f64);
    for corner in corners {
        let from = at(corner) - origin;
        size = size.max(from.length());
        off = off.max(from.dot(up).abs());
    }
    // Single-precision corners stray from their plane by a few parts in ten million.
    up != glam::DVec3::ZERO && off <= size.max(mesh_reach(mesh)) * 1e-6
}

/// How far the mesh is from its origin at most, which its corners' rounding grows with.
fn mesh_reach(mesh: &DisplayMesh) -> f64 {
    mesh.positions.iter().flatten().fold(0.0_f32, |reach, v| reach.max(v.abs())).into()
}
