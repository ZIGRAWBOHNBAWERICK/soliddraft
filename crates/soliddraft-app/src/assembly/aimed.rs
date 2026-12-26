//! What a right-click in an assembly is for. It selects the part under the pointer, unless
//! that part is among those chosen already, and the shared menu
//! ([`crate::context_menu`]) then acts on the selection. The view and the tree open the
//! same menu.

use super::{AssemblyAction, AssemblySession};
use crate::icons::Icon;
use crate::menu::{self, Row};
use crate::state::{AppAction, AppState};
use soliddraft_assembly::{ComponentId, Flags, OccurrenceIndex, OccurrencePath, Selection, ShownConfiguration};
use soliddraft_document::DocKind;
use soliddraft_tessellation::mesh::{DisplayMesh, MeshFace};
use std::sync::Arc;

impl AssemblySession {
    /// Takes a right-click on `picked`: a part, with the face met in the view, or nothing.
    pub(crate) fn aim(&mut self, picked: Option<Selection>) {
        let path = picked.as_ref().map(|p| p.path.clone());
        match path {
            // The menu is for all that is chosen when the click is on one of them.
            Some(path) if self.chosen.contains(&path) => self.selected = Some(path),
            path => self.select(path),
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

fn row(state: &AppState) -> Option<(&AssemblySession, OccurrenceIndex)> {
    let s = state.assembly.session.as_ref()?;
    Some((s, s.selected_row()?))
}

/// Its name, or how many there are.
pub(crate) fn aimed_at(state: &AppState) -> String {
    let Some(s) = state.assembly.session.as_ref() else { return String::new() };
    match (s.chosen.len(), s.selected_row()) {
        (0 | 1, Some(row)) => s.doc.label(row),
        (0 | 1, None) => s.doc.assembly().name.clone(),
        (n, _) => format!("{n} parts"),
    }
}

pub(crate) fn aimed_kind(state: &AppState) -> Option<DocKind> {
    let (s, row) = row(state)?;
    Some(s.doc.store().get(s.doc.table().definition(row)).kind)
}

/// Whether it is a mesh of an imported scene, or a sub-assembly that places one.
pub(crate) fn aims_at_mesh(state: &AppState) -> bool {
    let Some((s, row)) = row(state) else { return false };
    let table = s.doc.table();
    let live = |r: &OccurrenceIndex| !table.flags(*r).has(Flags::REMOVED);
    let mesh = |r: OccurrenceIndex| s.doc.store().get(table.definition(r)).kind == DocKind::Mesh;
    mesh(row) || table.flags(row).has(Flags::ASSEMBLY) && table.subtree(row).into_iter().filter(live).any(mesh)
}

/// Whether everything chosen is hidden, so the switch shows it.
pub(crate) fn all_hidden(state: &AppState) -> bool {
    let picked = super::picked(state);
    let hidden = state.assembly.session.as_ref().map(|s| s.doc.hidden()).unwrap_or_default();
    !picked.is_empty() && picked.iter().all(|path| hidden.contains(path))
}

/// Whether it can be moved: not fixed, nor in a sub-assembly that is.
pub(crate) fn moves(state: &AppState) -> bool {
    let Some(s) = state.assembly.session.as_ref() else { return false };
    s.selected.as_ref().is_some_and(|path| !s.doc.is_fixed(&s.doc.mover(path)))
}

/// The configurations it can show, with the one it shows.
pub(crate) fn configurations(state: &AppState) -> Option<&(ComponentId, Arc<ShownConfiguration>)> {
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

/// The colour it shows in this assembly, picked in place.
pub(crate) fn colour_panel(ui: &mut egui::Ui, state: &AppState, actions: &mut Vec<AppAction>) {
    use soliddraft_materials::{Appearance, Srgb};
    let Some((s, row)) = row(state) else { return };
    let path = s.doc.table().path(row);
    let assembly = s.doc.assembly();
    let existing = match assembly.viewport_state() {
        Some(display) => display.view.appearances.iter().any(|(p, _)| *p == path),
        None => assembly.appearances.iter().any(|a| a.path == path && a.scope == soliddraft_document::ConfigScope::All),
    };
    let shown = s.doc.table().colour(row).cloned().unwrap_or_else(Appearance::default_part);
    let id = ui.id().with(&path);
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
        actions.push(AppAction::Assembly(AssemblyAction::SetColour(path.clone(), Some(appearance))));
    }
    if existing && Row::new(Icon::Close, "Remove colour").show(ui) {
        ui.data_mut(|d| d.remove::<[u8; 3]>(id));
        actions.push(AppAction::Assembly(AssemblyAction::SetColour(path, None)));
    }
}

/// The face the last click in the view met on what is selected, when it has a lasting name.
pub(crate) fn clicked_face(state: &AppState) -> Option<(OccurrencePath, String)> {
    let s = state.assembly.session.as_ref()?;
    let picked = s.picked.as_ref().filter(|p| s.selected.as_ref().is_some_and(|path| p.path.starts_with(path)))?;
    let name = picked.face.as_ref().filter(|name| serde_json::from_str::<soliddraft_model::FaceRef>(name).is_ok())?;
    Some((picked.path.clone(), name.clone()))
}

/// That face, when it is flat and of a part: where a sketch can start.
pub(crate) fn flat_face(state: &AppState) -> Option<(OccurrencePath, String)> {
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
