//! Arrows on the chosen parts while the exploded view is being made: pulling one moves them
//! along that axis by as far as it is pulled, as an explode step. Pulling again the parts the
//! last step moved, along its axis, lengthens or shortens that step.

use egui::{Sense, Stroke, vec2};
use glam::{DVec3, Vec3};
use soliddraft_assembly::OccurrencePath;

use crate::state::{AppAction, AppState};
use crate::theme;

/// How long an arrow is on the screen, in points.
const REACH: f32 = 70.0;
/// The part of an arrow's tip that takes the pointer.
const GRIP: f32 = 18.0;

/// The arrows, over the view. They stand only while the exploded view's panel is open, on
/// what is chosen, and no other tool is taking the view's clicks.
pub(crate) fn show(ui: &mut egui::Ui, state: &mut AppState) {
    let busy = state.measure.open || state.assembly.mate.open || state.assembly.cuts.open.is_some();
    if !state.assembly.configure.open || busy {
        return;
    }
    let chosen = crate::assembly::picked(state);
    let Some(s) = state.assembly.session.as_ref() else { return };
    let table = s.doc.table();
    let mut bounds = soliddraft_assembly::Aabb::EMPTY;
    let shown = |row: &_| !table.flags(*row).has(soliddraft_assembly::Flags::SUPPRESSED);
    for row in chosen.iter().filter_map(|path| table.find(path)).filter(shown) {
        bounds.add(&table.bounds(row));
    }
    if bounds.is_empty() {
        return;
    }
    let (camera, rect) = (&s.viewport.camera, s.viewport.rect);
    let centre = bounds.center().as_vec3();
    let Some(at) = camera.project(centre, rect) else { return };
    let length = REACH * camera.mm_per_point(rect.height());
    let painter = ui.painter().with_clip_rect(rect);
    let axes = [("X", Vec3::X, theme::axis_x()), ("Y", Vec3::Y, theme::axis_y()), ("Z", Vec3::Z, theme::axis_z())];
    let mut pulled = None;
    for (name, axis, colour) in axes {
        let Some(end) = camera.project(centre + axis * length, rect) else { continue };
        let along = end - at;
        // An axis seen end on has no length to pull along.
        if along.length() < GRIP {
            continue;
        }
        let grip = egui::Rect::from_center_size(end, vec2(GRIP, GRIP));
        let resp = ui.interact(grip, ui.id().with(("explode arrow", name)), Sense::drag());
        let label = format!("Explode along {name}");
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
        let width = if resp.hovered() || resp.dragged() { 3.5 } else { 2.0 };
        painter.arrow(at, along, Stroke::new(width, colour));
        // The pointer's own record of the press is gone on the frame it lets go.
        let held = resp.id.with("pressed");
        if resp.drag_started()
            && let Some(from) = ui.input(|i| i.pointer.press_origin())
        {
            ui.data_mut(|d| d.insert_temp(held, from));
        }
        let from = ui.data(|d| d.get_temp::<egui::Pos2>(held));
        let to = resp.interact_pointer_pos();
        if let Some((from, to)) = from.zip(to).filter(|_| resp.dragged() || resp.drag_stopped()) {
            // Along the arrow on the screen, turned into millimetres along the axis, to the half.
            let points = (to - from).dot(along.normalized());
            let millimetres = f64::from((points / along.length() * length * 2.0).round() / 2.0);
            if resp.drag_stopped() {
                pulled = Some((axis.as_dvec3(), millimetres));
            } else {
                let ahead = end + along.normalized() * points;
                painter.line_segment([end, ahead], Stroke::new(1.0, colour));
                let text = format!("{millimetres} mm");
                let font = theme::font_medium(theme::text::LABEL);
                painter.text(ahead + vec2(10.0, 0.0), egui::Align2::LEFT_CENTER, text, font, theme::ink());
            }
        }
    }
    if let Some((axis, millimetres)) = pulled.filter(|(_, mm)| *mm != 0.0) {
        let action = super::ConfigureAction::Pull(axis, millimetres);
        state.push(AppAction::Assembly(crate::assembly::AssemblyAction::Configure(action)));
    }
}

/// The step a pull changes, and how far it then moves: the last step, when it moved just
/// these parts along this axis.
pub(super) fn lengthened(
    steps: &[soliddraft_assembly::ExplodeStep],
    chosen: &[OccurrencePath],
    axis: DVec3,
    millimetres: f64,
) -> Option<(u32, DVec3, f64)> {
    let step = steps.last().filter(|step| step.occurrences == chosen)?;
    let direction = DVec3::from_array(step.direction);
    let way = direction.dot(axis);
    if way.abs() < 1.0 - 1e-9 {
        return None;
    }
    let total = step.distance * way.signum() + millimetres;
    Some((step.id, axis * total.signum(), total.abs()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_assembly::ExplodeStep;

    #[test]
    fn a_second_pull_along_the_same_axis_changes_the_same_step() {
        let parts: Vec<OccurrencePath> = vec!["4".parse().unwrap()];
        let step = ExplodeStep { id: 7, occurrences: parts.clone(), direction: [0.0, 0.0, 1.0], distance: 30.0 };
        let steps = [step];
        assert_eq!(lengthened(&steps, &parts, DVec3::Z, 12.0), Some((7, DVec3::Z, 42.0)));
        // Pulled back past where it started, it goes the other way.
        assert_eq!(lengthened(&steps, &parts, DVec3::Z, -45.0), Some((7, DVec3::NEG_Z, 15.0)));
        assert_eq!(lengthened(&steps, &parts, DVec3::X, 12.0), None);
        assert_eq!(lengthened(&steps, &["5".parse().unwrap()], DVec3::Z, 12.0), None);
    }
}
