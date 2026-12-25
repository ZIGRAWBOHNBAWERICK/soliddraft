//! The Draft check window: the faces of the part coloured by whether they lean enough from the
//! pull, and a list of those that do not. It asks the same question as the `draft_check` tool.

use std::collections::BTreeMap;
use std::sync::Arc;

use soliddraft_kernel_api::{BodyId, FaceId};
use soliddraft_materials::Shading;
use soliddraft_model::plastic::{DraftCheck, Verdict};

use crate::document::{DisplayMesh, Document, PickEntry, Selection};
use crate::state::AppState;
use crate::theme;

/// What one answer holds for: the part, its revision and the angle asked for.
type Asked = (soliddraft_document::DocumentId, u64, u64);

/// The open check.
#[derive(Default)]
pub struct Panel {
    pub open: bool,
    /// The angle to check, in degrees. None checks the part's own draft.
    pub angle: Option<f64>,
    asked: Option<Asked>,
    answer: Option<Result<DraftCheck, String>>,
    coloured: Option<Coloured>,
}

/// The display meshes with the check's colours, and what they were made from.
struct Coloured {
    from: (u64, Asked),
    version: u64,
    meshes: BTreeMap<BodyId, Arc<DisplayMesh>>,
}

/// Meshes to draw instead of the part's own, by body, and their version.
pub(crate) type ColouredMeshes = (u64, BTreeMap<BodyId, Arc<DisplayMesh>>);

/// Versions of coloured meshes count from here, clear of the document's own.
const COLOURED: u64 = 1 << 40;

impl Panel {
    /// The last answer, while the window is open.
    pub fn answer(&self) -> Option<&Result<DraftCheck, String>> {
        self.answer.as_ref().filter(|_| self.open)
    }

    /// Asks again when the part or the angle changed since the last answer.
    fn refresh(&mut self, doc: &Document) {
        let angle = self.angle.map_or(u64::MAX, f64::to_bits);
        let asked = (doc.instance(), doc.revision(), angle);
        if self.asked.as_ref() == Some(&asked) || doc.model().is_dirty() {
            return;
        }
        self.answer = Some(doc.model().check_draft(self.angle));
        self.asked = Some(asked);
    }

    /// The part's meshes in the check's colours, with a version of their own. None while the
    /// window is closed or has no answer for the part as it is.
    pub(crate) fn colour(&mut self, doc: &Document) -> Option<ColouredMeshes> {
        let asked = self
            .asked
            .clone()
            .filter(|(id, revision, _)| self.open && *id == doc.instance() && *revision == doc.revision())?;
        let Some(Ok(check)) = &self.answer else { return None };
        let from = (doc.mesh_version, asked);
        if self.coloured.as_ref().is_none_or(|kept| kept.from != from) {
            let verdicts: BTreeMap<FaceId, (Verdict, bool)> =
                check.faces.iter().map(|f| (f.face, (f.verdict, f.square))).collect();
            let of_pick = |pick: u32| match doc.pick_entry(pick) {
                Some(PickEntry::Face(_, face)) => verdicts.get(&face).map_or(0, |v| colour_of(*v)),
                _ => 0,
            };
            let version = self.coloured.as_ref().map_or(COLOURED, |kept| kept.version + 1);
            let meshes = doc.meshes.iter().map(|(id, mesh)| (*id, Arc::new(coloured(mesh, &of_pick)))).collect();
            self.coloured = Some(Coloured { from, version, meshes });
        }
        self.coloured.as_ref().map(|kept| (kept.version, kept.meshes.clone()))
    }
}

/// A face's place in the colour table.
fn colour_of((verdict, square): (Verdict, bool)) -> u32 {
    match verdict {
        Verdict::Passes if square => 0,
        Verdict::Passes => 1,
        Verdict::TooSteep => 2,
        Verdict::Catch => 3,
    }
}

fn table() -> [egui::Color32; 4] {
    [egui::Color32::from_gray(150), theme::ok(), theme::error(), theme::warn()]
}

fn coloured(mesh: &DisplayMesh, of_pick: &impl Fn(u32) -> u32) -> DisplayMesh {
    let mut out = mesh.clone();
    out.appearances = table()
        .map(|colour| Shading {
            base_color: egui::Rgba::from(colour).to_array(),
            emissive: [0.0; 3],
            metallic: 0.0,
            roughness: 0.6,
        })
        .to_vec();
    out.face_appearances = mesh.face_picks.iter().map(|pick| of_pick(*pick)).collect();
    if let Some(gpu) = &mut out.gpu {
        for face in &mut gpu.faces {
            face.appearance = of_pick(face.pick);
        }
    }
    out
}

pub fn toggle(state: &mut AppState) {
    state.draft_check.open = !state.draft_check.open;
}

pub fn window(ctx: &egui::Context, state: &mut AppState) {
    if !state.draft_check.open {
        return;
    }
    let mut panel = std::mem::take(&mut state.draft_check);
    panel.refresh(&state.doc);
    let own = state.doc.model().parting().map(|(_, parting)| parting.draft_deg);
    let mut open = true;
    let mut picked = None;
    // It opens over the view, clear of the ribbon and the tree.
    let corner = state.viewport.rect.left_top() + egui::vec2(12.0, 12.0);
    egui::Window::new("Draft check").open(&mut open).default_pos(corner).default_width(360.0).show(ctx, |ui| {
        let Some(own) = own else {
            ui.label("Add a parting plane first. It says which way the mould opens.");
            return;
        };
        ui.horizontal(|ui| {
            ui.label("Least draft");
            let mut angle = panel.angle.unwrap_or(own);
            let field = crate::number_field::NumberField::new(&mut angle).speed(0.1).range(0.0..=89.0).max_decimals(3);
            let response = ui.add_sized([72.0, 22.0], field);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, true, "Least draft value"));
            if response.changed() {
                panel.angle = (angle != own).then_some(angle);
            }
            ui.label("°");
            if panel.angle.is_some() && ui.button("Use the part's").clicked() {
                panel.angle = None;
            }
        });
        match &panel.answer {
            None => {
                ui.spinner();
            }
            Some(Err(why)) => {
                ui.label(crate::geometry_message::for_user(why));
            }
            Some(Ok(check)) => {
                #[cfg(target_arch = "wasm32")]
                crate::web::show_draft_check(check);
                ui.label(check.summary());
                ui.horizontal(|ui| {
                    for (colour, what) in
                        table().into_iter().zip(["Square to the pull", "Enough", "Too little", "Catch"])
                    {
                        ui.label(egui::RichText::new("■").color(colour));
                        ui.label(egui::RichText::new(what).size(11.0));
                    }
                });
                egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for face in check.listed() {
                        let text =
                            format!("{}: {}, {}", face.name, super::tools::angle_text(face), super::tools::why(face));
                        if ui.selectable_label(state.doc.selection == Some(Selection::Face(face.face)), text).clicked()
                        {
                            picked = Some(Selection::Face(face.face));
                        }
                    }
                });
                ui.label(
                    egui::RichText::new(
                        "It reads how far each face leans. It does not look for places the mould cannot reach.",
                    )
                    .size(11.0)
                    .color(theme::muted()),
                );
            }
        }
    });
    if picked.is_some() {
        state.doc.selection = picked;
    }
    panel.open = open;
    state.draft_check = panel;
}
