//! The Precision window, and the mark on the model where the part is off most.

use super::{CANCELLED, Measured, Run, State, Subject, poll, start, words};
use crate::state::AppState;
use crate::theme;
use egui::{Align2, Color32, Pos2, Rect, Stroke, vec2};
use glam::DVec3;

const WIDTH: f32 = 330.0;

pub(crate) fn window(ctx: &egui::Context, state: &mut AppState) {
    if !state.precision.open {
        return;
    }
    poll(&mut state.precision, ctx);
    let subject = Subject::of(state);
    // A window about the part goes with the part tab, and an assembly's with its own.
    let same_kind =
        state.precision.subject.as_ref().map(std::mem::discriminant) == Some(std::mem::discriminant(&subject));
    if !same_kind || state.drawing.is_active() {
        return;
    }
    let stale = state.precision.subject.as_ref() != Some(&subject);
    let view = view(state);
    let (mut open, mut again, mut cancel, mut show) = (true, false, false, false);
    egui::Window::new("Precision")
        .id(egui::Id::new("precision window"))
        .collapsible(false)
        .resizable(false)
        .default_width(WIDTH)
        .default_pos(Pos2::new((view.right() - WIDTH - 130.0).max(view.left()), view.top() + 12.0))
        .open(&mut open)
        .show(ctx, |ui| {
            ui.set_width(WIDTH);
            let p = &state.precision;
            if let Some(run) = p.run.as_ref().filter(|run| !run.on_steps) {
                progress(ui, run, p.measured.len());
                cancel = ui.button("Cancel").clicked();
                return;
            }
            if let Some(message) = &p.message {
                ui.label(message);
            }
            if stale {
                let what = if matches!(subject, Subject::Part { .. }) { "part" } else { "assembly" };
                ui.colored_label(theme::warn(), format!("The {what} changed since this was measured."));
            }
            if let Some(sentence) = p.headline() {
                ui.label(egui::RichText::new(sentence).font(theme::font_semibold(13.5)));
                show = answer(ui, p, stale);
            }
            if stale || p.message.is_some() {
                again = ui.button("Measure again").clicked();
            }
        });
    #[cfg(target_arch = "wasm32")]
    crate::web::show_precision(shown(&state.precision, stale));
    if cancel {
        state.precision.run = None;
        state.precision.measured.clear();
        state.precision.message = Some(CANCELLED.into());
    }
    if again {
        start(state, ctx);
    }
    if show {
        look_at(state);
    }
    if !open {
        state.precision = State::default();
    }
}

/// What the window says, for browser checks.
#[cfg(target_arch = "wasm32")]
fn shown(p: &State, stale: bool) -> serde_json::Value {
    let steps = p.steps.as_ref().and_then(|s| s.as_ref().ok());
    serde_json::json!({
        "measuring": p.running(), "stale": stale, "sentence": p.headline(), "message": p.message,
        "error": p.steps.as_ref().and_then(|s| s.as_ref().err()),
        "solid": steps.map(|s| s.solid), "confirmed": steps.map(|s| s.confirmed),
    })
}

fn progress(ui: &mut egui::Ui, run: &Run, done: usize) {
    let total = run.pieces.len();
    let name = run.pieces.get(done).map_or("", |(name, ..)| name.as_str());
    if total > 1 {
        ui.label(format!("Measuring {name}, part {} of {total}", (done + 1).min(total)));
        ui.add(egui::ProgressBar::new(done as f32 / total as f32).desired_height(8.0).fill(theme::accent()));
    } else {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Measuring how well its faces meet, its volume and its area");
        });
    }
    ui.label(egui::RichText::new("You can keep working.").color(theme::muted()));
}

/// The numbers under the sentence. Answers whether Show was pressed.
fn answer(ui: &mut egui::Ui, p: &State, stale: bool) -> bool {
    let mut show = false;
    if let Some((measured, place)) = p.worst() {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let of = if measured.path.is_some() { format!(" of {}", measured.name) } else { String::new() };
            ui.label(format!("Worst place: {}{of}, {}", lower(&place.name), words::length(place.mm)));
        });
        let button = ui.add_enabled(!stale, egui::Button::new("Show")).on_hover_text("Look at the worst place");
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control("Show worst place", button.rect);
        show = button.clicked();
    }
    ui.add_space(4.0);
    match p.size() {
        Some(Ok(size)) => words::size(&size).into_iter().for_each(|line| {
            ui.label(line);
        }),
        Some(Err(why)) => {
            ui.label(format!("Volume and area: {why}"));
        }
        None => {}
    }
    ui.add_space(4.0);
    ui.collapsing("Details", |ui| {
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            p.measured.iter().for_each(|one| details(ui, one, p.measured.len() > 1));
            second_method(ui, p);
        });
    });
    show
}

fn lower(name: &str) -> String {
    let rest = name.strip_prefix("The edge").map(|rest| format!("the edge{rest}"));
    rest.or_else(|| name.strip_prefix("An edge").map(|rest| format!("an edge{rest}")))
        .unwrap_or_else(|| name.to_owned())
}

fn details(ui: &mut egui::Ui, one: &Measured, several: bool) {
    if several {
        let times = if one.count > 1 { format!(" × {}", one.count) } else { String::new() };
        ui.label(egui::RichText::new(format!("{}{times}", one.name)).font(theme::font_semibold(12.0)));
    }
    let report = match &one.report {
        Ok(report) => report,
        Err(why) => {
            ui.label(why);
            return;
        }
    };
    if several {
        ui.label(words::part(report, "It"));
    }
    for (i, body) in report.bodies.iter().enumerate() {
        if report.bodies.len() > 1 {
            ui.label(egui::RichText::new(format!("Body {}", i + 1)).font(theme::font_semibold(12.0)));
        }
        ui.label(words::kinds(body));
        // Every part of an assembly shows its worst place; one part shows its ten worst.
        for place in body.places.iter().take(if several { 1 } else { usize::MAX }) {
            ui.label(egui::RichText::new(format!("{}: {}", place.name, words::length(place.mm))).color(theme::muted()));
        }
        if let Some(density) = body.density_kg_m3
            && let Ok(mass) = &body.mass
        {
            let within = crate::measure::mass::estimate_within(mass.estimate);
            let mass = soliddraft_materials::mass::at_density(mass, density);
            ui.label(format!("Mass {:.6} kg{within}", mass.mass_kg));
        }
    }
    ui.add_space(4.0);
}

/// How many of the part's steps a second method built too.
fn second_method(ui: &mut egui::Ui, p: &State) {
    if p.run.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Building its steps a second way");
        });
        return;
    }
    match &p.steps {
        Some(Ok(steps)) => {
            ui.label(format!("{} of {} steps were built a second way too.", steps.confirmed, steps.solid));
            if !steps.open.is_empty() {
                ui.label(egui::RichText::new(format!("One way only: {}", steps.open.join(", "))).color(theme::muted()));
            }
        }
        Some(Err(why)) => {
            ui.label(format!("Its steps could not be built a second way: {why}"));
        }
        None => {}
    }
}

/// The view the subject is in.
fn view(state: &AppState) -> Rect {
    match state.assembly.session.as_ref().filter(|_| state.assembly.is_active()) {
        Some(s) => s.viewport.rect,
        None => state.viewport.rect,
    }
}

/// The worst place in the view's frame, with what it says, while it is still where it was.
fn place(state: &AppState) -> Option<(DVec3, f64)> {
    let p = &state.precision;
    if !p.open || p.subject.as_ref() != Some(&Subject::of(state)) {
        return None;
    }
    let (measured, place) = p.worst()?;
    let at = DVec3::from_array(place.at);
    match (&measured.path, state.assembly.session.as_ref()) {
        (Some(path), Some(s)) => {
            let row = s.doc.table().find(path)?;
            Some((s.doc.table().world(row).apply(at), place.mm))
        }
        (None, _) => Some((at, place.mm)),
        _ => None,
    }
}

/// Marks the worst place on the model.
pub(crate) fn mark(ui: &egui::Ui, state: &AppState) {
    let Some((at, mm)) = place(state) else { return };
    let viewport = match state.assembly.session.as_ref().filter(|_| state.assembly.is_active()) {
        Some(s) => &s.viewport,
        None => &state.viewport,
    };
    let rect = viewport.rect;
    let Some(point) = viewport.camera.project(at.as_vec3(), rect).filter(|p| rect.contains(*p)) else { return };
    let painter = ui.painter().with_clip_rect(rect);
    let colour = theme::warn();
    painter.circle_stroke(point, 8.0, Stroke::new(4.0, Color32::from_white_alpha(200)));
    painter.circle_stroke(point, 8.0, Stroke::new(2.0, colour));
    painter.circle_filled(point, 2.5, colour);
    let galley = painter.layout_no_wrap(words::length(mm), theme::font_semibold(12.0), theme::ink());
    let label = Rect::from_min_size(point + vec2(16.0, -26.0), galley.size() + vec2(14.0, 8.0));
    painter.line_segment([point + vec2(6.0, -6.0), label.left_bottom()], Stroke::new(1.5, colour));
    painter.rect(label, 6.0, theme::panel(), Stroke::new(1.0, colour), egui::StrokeKind::Inside);
    painter.galley(Align2::CENTER_CENTER.anchor_size(label.center(), galley.size()).min, galley, theme::ink());
}

/// Brings the worst place into view, close enough to see what is around it.
fn look_at(state: &mut AppState) {
    let Some((at, _)) = place(state) else { return };
    let around = |(lo, hi): (glam::Vec3, glam::Vec3)| {
        let reach = glam::Vec3::splat(((hi - lo).length() * 0.12).max(1.0));
        (at.as_vec3() - reach, at.as_vec3() + reach)
    };
    if state.assembly.is_active() {
        if let Some(s) = state.assembly.session.as_mut() {
            let bounds = s.bounds().map(around);
            s.viewport.camera.fit_framed(bounds);
        }
    } else {
        let bounds = state.doc.bounds().map(around);
        state.viewport.camera.fit_framed(bounds);
    }
}
