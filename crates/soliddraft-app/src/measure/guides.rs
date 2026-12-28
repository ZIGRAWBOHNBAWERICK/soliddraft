//! Auto relations around the sketcher's inference, and drawing new entities as
//! construction geometry.
//!
//! With auto relations on, the sketcher offers its usual inferences in their usual
//! order (points, intersections, midpoints, directions, curves). A click keeps the
//! relation it showed. Auto relations off stops ordinary inference; an explicit quick
//! snap overrides it for one placement. Existing and manual relations still solve.
//! These controls change interaction state without editing the document or its history.

use crate::sketch::P2;
use crate::state::{SketchSession, Snap, SnapFilter, Tool};

/// What the sketcher offers at the cursor, given what it inferred there.
pub fn offered(auto_relations: bool, raw: P2, inferred: (P2, Vec<Snap>)) -> (P2, Vec<Snap>) {
    if auto_relations { inferred } else { (raw, Vec::new()) }
}

/// One of the snap and construction controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Switch {
    Polygon,
    AutoRelations,
    Construction,
    GridSnap,
    QuickSnap,
}

/// The snap and construction controls of the tool, for the options bar beside the sketch's
/// name, so they never cover the sketch. With the Polygon tool active its inscribed or
/// circumscribed circle comes first: it shapes the next polygon.
pub fn switches(s: &SketchSession) -> Vec<Switch> {
    let mut all = vec![Switch::AutoRelations, Switch::Construction, Switch::GridSnap];
    if s.tool == Tool::Polygon {
        all.insert(0, Switch::Polygon);
    }
    if s.tool.places_points() {
        all.push(Switch::QuickSnap);
    }
    all
}

pub fn switch(ui: &mut egui::Ui, s: &mut SketchSession, which: Switch) {
    match which {
        Switch::Polygon => crate::sketch_tools::polygon_options(ui, s),
        Switch::AutoRelations => {
            crate::look::tick(ui, &mut s.auto_relations, "Auto relations");
        }
        Switch::Construction => {
            let centreline = s.tool == Tool::Centreline;
            let mut construction = s.draws_construction();
            ui.add_enabled(!centreline, crate::look::tick_box(&mut construction, "Draw construction"))
                .on_disabled_hover_text(
                    "Centrelines always use construction geometry. Other tools keep their drawing setting.",
                );
            if !centreline {
                s.construction = construction;
            }
        }
        Switch::GridSnap => {
            crate::look::tick(ui, &mut s.grid_snap, "Snap to grid").on_hover_text(
                "Use the current minor grid spacing. Geometry snaps and explicit Quick snap choices take priority.",
            );
        }
        Switch::QuickSnap => quick_snap(ui, s),
    }
}

fn quick_snap(ui: &mut egui::Ui, s: &mut SketchSession) {
    egui::ComboBox::from_id_salt("quick-snap")
        .height(280.0)
        .selected_text(s.quick_snap.map_or("Quick snap", SnapFilter::label))
        .show_ui(ui, |ui| {
            for filter in SnapFilter::ALL {
                let enabled = match filter {
                    SnapFilter::Axes => !s.pending.is_empty(),
                    SnapFilter::Parallel | SnapFilter::Perpendicular | SnapFilter::Tangent => {
                        s.tool.draws_line() && !s.pending.is_empty()
                    }
                    _ => true,
                };
                ui.add_enabled_ui(enabled, |ui| ui.selectable_value(&mut s.quick_snap, Some(filter), filter.label()))
                    .inner
                    .on_disabled_hover_text(
                        "Place a start point first. Parallel, perpendicular and tangent snaps require a line endpoint.",
                    );
            }
        })
        .response
        .on_hover_text("Use this snap class for the next click. Escape or a tool change clears it.");
}
