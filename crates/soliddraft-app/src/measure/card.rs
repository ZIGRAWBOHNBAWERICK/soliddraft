//! The answer beside the pointer: the number that leads, the others under it, X, Y and Z on a
//! switch, and a copy of any of them. The things measured are lit in the view, with the line
//! the distance was read along.

use super::answer::Space;
use super::session::{Spot, WORKING};
use super::thing::Stand;
use crate::document::AxisKind;
use crate::state::{AppState, NoteKind};
use crate::theme;
use egui::{Color32, Key, Modifiers, Pos2, Rect, Sense, Shape, Stroke, vec2};
use soliddraft_drawing::display::{PAPER, Role};
use soliddraft_kernel_api::{MeasuredShape, Vec3};

/// Between the pointer and the card, so the card does not hide what was clicked.
const ASIDE: egui::Vec2 = vec2(18.0, 18.0);
const WIDTH: f32 = 200.0;

fn single(p: Vec3) -> glam::Vec3 {
    glam::Vec3::new(p.x as f32, p.y as f32, p.z as f32)
}

/// Takes Escape and Copy while Measure is open: Escape drops the answer, then closes
/// Measure; Copy copies what is shown.
pub(crate) fn keys(ctx: &egui::Context, state: &mut AppState) {
    if !super::session::takes_clicks(state) {
        return;
    }
    let (escape, copy) = ctx.input_mut(|i| {
        let copy = state.measure.answer().is_some() && i.events.iter().any(|e| matches!(e, egui::Event::Copy));
        if copy {
            i.events.retain(|e| !matches!(e, egui::Event::Copy));
        }
        (i.consume_key(Modifiers::NONE, Key::Escape), copy)
    });
    if copy && let Some(text) = state.measure.answer().map(|a| a.text(state.measure.shows_along())) {
        ctx.copy_text(text);
        state.note("Copied the measurement", NoteKind::Answer);
    }
    if escape {
        if state.measure.picks.is_empty() {
            state.measure.toggle();
        } else {
            state.measure.clear();
            state.doc.selection = None;
        }
    }
}

/// Lights what is under the pointer in an assembly.
pub(super) fn glow(
    ui: &egui::Ui,
    rect: Rect,
    samples: &[[Vec3; 3]],
    spot: Spot,
    stand: Stand,
    project: impl Fn(glam::Vec3) -> Option<Pos2>,
) {
    let shape = MeasuredShape { samples: samples.to_vec(), ..MeasuredShape::point(Vec3::ZERO) };
    let placed = shape.placed(stand.rotation, stand.translation).samples;
    let painter = ui.painter().with_clip_rect(rect);
    let colour = theme::highlight();
    match spot {
        Spot::Corner { at, .. } => {
            let at = MeasuredShape::point(at).placed(stand.rotation, stand.translation).samples[0][0];
            if let Some(p) = project(single(at)) {
                painter.circle(p, 5.0, theme::hud_bg(), Stroke::new(2.0, colour));
            }
        }
        Spot::Edge(_) => {
            for [a, b, _] in placed {
                if let (Some(a), Some(b)) = (project(single(a)), project(single(b))) {
                    painter.line_segment([a, b], Stroke::new(3.0, colour));
                }
            }
        }
        Spot::Face(_) => {
            let mut mesh = egui::Mesh::default();
            let fill = colour.gamma_multiply(0.35);
            for t in placed {
                let [Some(a), Some(b), Some(c)] = t.map(|p| project(single(p))) else { continue };
                let from = mesh.vertices.len() as u32;
                for p in [a, b, c] {
                    mesh.colored_vertex(p, fill);
                }
                mesh.add_triangle(from, from + 1, from + 2);
            }
            painter.add(Shape::mesh(mesh));
        }
    }
}

/// The answer in a view of the model.
pub(super) fn show(ui: &mut egui::Ui, state: &mut AppState, rect: Rect, project: impl Fn(glam::Vec3) -> Option<Pos2>) {
    show_each(ui, state, rect, |_, _, p| project(single(p)));
}

/// The answer where each pick has its own way onto the screen: thing `i` through
/// `project(i, ..)` from the space its shape is in, and the line between them as the first.
pub(super) fn show_each(
    ui: &mut egui::Ui,
    state: &mut AppState,
    rect: Rect,
    project: impl Fn(usize, Space, Vec3) -> Option<Pos2>,
) {
    if state.measure.picks.is_empty() {
        state.measure.targets.clear();
        return;
    }
    let painter = ui.painter().with_clip_rect(rect);
    let mut colours = theme::palette();
    if state.drawing.is_active() {
        // The sheet is white paper in every theme.
        let rgb = |[r, g, b]: [u8; 3]| Color32::from_rgb(r, g, b);
        (colours.accent, colours.ink, colours.hud_bg) = (theme::paper_accent(), rgb(Role::Visible.ink()), rgb(PAPER));
    }
    let colour = colours.accent;
    for (i, (thing, stand)) in state.measure.things().enumerate() {
        let run = |line: &[Vec3; 2]| {
            let placed = MeasuredShape { samples: vec![[line[0], line[1], line[1]]], ..MeasuredShape::point(line[0]) }
                .placed(stand.rotation, stand.translation);
            let [a, b, _] = placed.samples[0];
            Some([project(i, thing.space, a)?, project(i, thing.space, b)?])
        };
        painter.extend(
            thing.outline.iter().filter_map(run).map(|ends| Shape::line_segment(ends, Stroke::new(2.5, colour))),
        );
        if thing.outline.is_empty() {
            let at = thing.shape.placed(stand.rotation, stand.translation).samples[0][0];
            if let Some(p) = project(i, thing.space, at) {
                painter.circle(p, 4.5, colours.hud_bg, Stroke::new(2.0, colour));
            }
        }
    }
    let along = state.measure.shows_along();
    if let Some((space, ends)) = state.measure.answer().and_then(|a| Some((a.space, a.ends?))) {
        measured_line(&painter, ends, along, &colours, |v| project(0, space, v));
    }
    panel(ui, state, rect, along);
}

/// The line a distance was read along, dashed, and its steps along the axes.
fn measured_line(
    painter: &egui::Painter,
    [p, q]: [Vec3; 2],
    along: bool,
    colours: &theme::Palette,
    project: impl Fn(Vec3) -> Option<Pos2>,
) {
    let (Some(a), Some(b)) = (project(p), project(q)) else { return };
    if along {
        let steps = [p, Vec3::new(q.x, p.y, p.z), Vec3::new(q.x, q.y, p.z), q];
        for (axis, step) in [AxisKind::X, AxisKind::Y, AxisKind::Z].into_iter().zip(steps.windows(2)) {
            if let (Some(from), Some(to)) = (project(step[0]), project(step[1])) {
                painter.line_segment([from, to], Stroke::new(2.0, theme::axis_color(axis)));
            }
        }
    }
    let ink = colours.ink;
    painter.extend(Shape::dashed_line(&[a, b], Stroke::new(2.0, ink), 6.0, 4.0));
    for end in [a, b] {
        painter.circle(end, 3.5, ink, Stroke::new(1.0, colours.hud_bg));
    }
}

/// A number that copies itself when clicked. Its place joins `targets`.
fn number(ui: &mut egui::Ui, text: &str, size: f32, colour: Color32, targets: &mut Vec<Rect>) -> bool {
    let shown = egui::RichText::new(text).font(theme::font_semibold(size)).color(colour);
    let response = ui.add(egui::Label::new(shown).sense(Sense::click()).selectable(false));
    targets.push(response.rect);
    response.on_hover_text("Click to copy").on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn panel(ui: &mut egui::Ui, state: &mut AppState, rect: Rect, along: bool) {
    let Some(answer) = state.measure.answer.clone() else { return };
    let at = state.measure.at.unwrap_or(rect.center()) + ASIDE;
    let mut copied: Option<String> = None;
    let mut switched = None;
    let working = state.measure.is_working();
    let mut stopped = false;
    // After one pick the next thing to click may lie under the card, so clicks beside what the
    // card itself offers go through.
    let pointer = ui.input(|i| i.pointer.latest_pos());
    let on_target = pointer.is_some_and(|p| state.measure.targets.iter().any(|target| target.contains(p)));
    let mut targets = Vec::new();
    egui::Area::new(egui::Id::new("measure_answer"))
        .order(egui::Order::Foreground)
        .interactable(state.measure.picks.len() > 1 || on_target)
        .fixed_pos(at)
        .constrain_to(rect.shrink(6.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(theme::panel())
                .stroke(Stroke::new(1.0, theme::line()))
                .corner_radius(theme::RADIUS)
                .inner_margin(egui::Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(WIDTH);
                    ui.spacing_mut().item_spacing = vec2(8.0, 3.0);
                    let mut rows = Vec::new();
                    let answer = match answer {
                        Ok(answer) => answer,
                        Err(why) => {
                            ui.label(egui::RichText::new(why).color(theme::ink()));
                            return;
                        }
                    };
                    let mut row = |ui: &mut egui::Ui, label: &str, value: &str, tint: Color32| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(label).font(theme::font(theme::text::LABEL)).color(tint));
                            let right = egui::Layout::right_to_left(egui::Align::Center);
                            ui.with_layout(right, |ui| number(ui, value, theme::text::BODY, theme::ink(), &mut rows))
                                .inner
                        })
                        .inner
                    };
                    for (i, line) in answer.lines.iter().enumerate() {
                        let clicked = if i == 0 {
                            ui.label(
                                egui::RichText::new(line.label)
                                    .font(theme::font(theme::text::SMALL))
                                    .color(theme::muted()),
                            );
                            number(ui, &line.value, theme::text::HEADING, theme::ink(), &mut targets)
                        } else {
                            row(ui, line.label, &line.value, theme::muted())
                        };
                        if clicked {
                            copied = Some(line.value.clone());
                        }
                    }
                    if along {
                        for (axis, line) in [AxisKind::X, AxisKind::Y, AxisKind::Z].into_iter().zip(&answer.along) {
                            // Nearer the text's colour, so the letter reads on either theme.
                            let tint = theme::axis_color(axis).lerp_to_gamma(theme::ink(), 0.4);
                            if row(ui, line.label, &line.value, tint) {
                                copied = Some(line.value.clone());
                            }
                        }
                    }
                    targets.append(&mut rows);
                    if working {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(theme::text::SMALL));
                            ui.label(
                                egui::RichText::new(WORKING)
                                    .font(theme::font(theme::text::SMALL))
                                    .color(theme::muted()),
                            );
                            let stop = ui.small_button("Stop").on_hover_text("Keep what is shown (Esc clears it)");
                            targets.push(stop.rect);
                            stopped = stop.clicked();
                        });
                    }
                    if let Some(note) = answer.note(along) {
                        ui.label(egui::RichText::new(note).font(theme::font(theme::text::SMALL)).color(theme::muted()));
                    }
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        if !answer.along.is_empty() {
                            let mut on = along;
                            let name = if answer.space == Space::View { "Across and up" } else { "X Y Z" };
                            if crate::look::tick(ui, &mut on, name)
                                .on_hover_text("Show the distance along each axis")
                                .changed()
                            {
                                switched = Some(on);
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let copy = ui.button("Copy").on_hover_text("Copy everything shown (Ctrl+C)");
                            targets.push(copy.rect);
                            if copy.clicked() {
                                copied = Some(answer.text(along));
                            }
                        });
                    });
                });
        });
    state.measure.targets = targets;
    if stopped {
        state.measure.stop();
    }
    if let Some(on) = switched {
        state.measure.along = Some(on);
    }
    if let Some(text) = copied {
        let said = if text.contains('\n') { "Copied the measurement".into() } else { format!("Copied {text}") };
        ui.ctx().copy_text(text);
        state.note(said, NoteKind::Answer);
    }
}
