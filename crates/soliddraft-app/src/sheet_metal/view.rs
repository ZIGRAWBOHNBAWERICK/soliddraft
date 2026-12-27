//! Flatten: the flat pattern to look at before it is exported. It draws what Export DXF
//! writes: the outline, the holes and every bend line, with the size.

use crate::state::{AppAction, AppState};
use crate::theme;
use egui::{Align2, Color32, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};
use soliddraft_document::DocumentId;
use soliddraft_kernel_api::Vec3;
use soliddraft_kernel_api::drawing::Curve3;
use soliddraft_model::sheet_metal::{FlatCurve, FlatPattern};
use soliddraft_model::sketch::P2;

/// The open view, with the pattern of the part as it was last read.
pub struct FlatView {
    /// The part and revision the pattern was read from.
    of: (DocumentId, u64),
    pattern: Result<FlatPattern, String>,
}

impl FlatView {
    fn read(state: &AppState) -> Self {
        let model = state.doc.model();
        let pattern = match model.flat_pattern() {
            Some(pattern) => pattern.map_err(|why| crate::geometry_message::for_user(&why.to_string())),
            None => Err("This part has no base flange, so there is nothing to unfold.".into()),
        };
        Self { of: (model.id(), state.doc.revision()), pattern }
    }
}

/// Opens the view, or closes it when it is open.
pub(crate) fn toggle(state: &mut AppState) {
    state.flat_view = match state.flat_view {
        Some(_) => None,
        None => Some(FlatView::read(state)),
    };
}

/// Draws the view while it is open.
pub(crate) fn show(ctx: &egui::Context, state: &mut AppState) {
    let Some(view) = &state.flat_view else { return };
    if state.assembly.is_active() || state.drawing.is_active() {
        return;
    }
    if view.of != (state.doc.model().id(), state.doc.revision()) {
        state.flat_view = Some(FlatView::read(state));
    }
    let Some(view) = &state.flat_view else { return };
    let screen = ctx.input(|i| i.content_rect());
    let canvas =
        vec2((screen.width() - 120.0).min(720.0), (screen.height() - 240.0).min(440.0)).max(vec2(240.0, 160.0));
    let (mut open, mut close, mut export) = (true, false, false);
    egui::Window::new("Flat pattern")
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .open(&mut open)
        .show(ctx, |ui| {
            ui.set_width(canvas.x);
            match &view.pattern {
                Ok(pattern) => {
                    let text = format!(
                        "{} · sheet {} mm",
                        super::tools::size_text(pattern.size),
                        soliddraft_model::sketch::fmt_value(pattern.thickness)
                    );
                    ui.label(egui::RichText::new(text).family(theme::semibold()));
                    let (rect, response) = ui.allocate_exact_size(canvas, Sense::hover());
                    let summary = format!(
                        "Flat pattern, {}, {} holes, {} bends",
                        super::tools::size_text(pattern.size),
                        pattern.holes.len(),
                        pattern.bends.len()
                    );
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, &summary));
                    paint(&ui.painter().with_clip_rect(rect), rect, pattern);
                }
                Err(why) => {
                    ui.add(egui::Label::new(egui::RichText::new(why).color(theme::warn())).wrap());
                }
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let button = ui.add_enabled(view.pattern.is_ok(), egui::Button::new("Export DXF…"));
                #[cfg(target_arch = "wasm32")]
                crate::web::show_control("Flat pattern export", button.rect);
                export = button.clicked();
                close = ui.button("Close").clicked();
            });
        });
    if export {
        state.push(AppAction::ExportFlatDxf { path: None });
    }
    if close || export || !open {
        state.flat_view = None;
    }
}

/// The pattern, fitted into `rect`, seen from the base flange's upper side.
fn paint(painter: &egui::Painter, rect: Rect, pattern: &FlatPattern) {
    painter.rect_filled(rect, theme::RADIUS, theme::field_bg());
    let [across, up] = pattern.size;
    let size = |v: f64| format!("{} mm", soliddraft_model::sketch::fmt_value((v * 1000.0).round() / 1000.0));
    // The height is written beside the pattern, so the left margin is as wide as it is.
    let height = painter.layout_no_wrap(size(up), theme::font(theme::text::SMALL), theme::muted()).size().x;
    let left = (height + 16.0).max(36.0);
    let inner = Rect::from_min_max(rect.min + vec2(left, 36.0), rect.max - vec2(36.0, 36.0));
    let scale = (f64::from(inner.width()) / across).min(f64::from(inner.height()) / up);
    if !(scale.is_finite() && scale > 0.0) {
        return;
    }
    let (w, h) = ((across * scale) as f32, (up * scale) as f32);
    let corner = pos2(inner.center().x - w / 2.0, inner.center().y + h / 2.0);
    // The pattern's coordinates run from its lower left corner.
    let at = |u: f64, v: f64| corner + vec2((u * scale) as f32, -(v * scale) as f32);
    let cut = Stroke::new(1.6, theme::ink());
    for chain in std::iter::once(&pattern.outline).chain(&pattern.holes) {
        for curve in chain {
            painter.add(Shape::line(points(curve, &at), cut));
        }
    }
    let bend = Stroke::new(1.2, theme::accent());
    for line in &pattern.bends {
        let run = [at(line.from.u, line.from.v), at(line.to.u, line.to.v)];
        // A fold up is a chain line and one down a phantom line, as on a drawing.
        let (dash, gap) = if line.up { (10.0, 4.0) } else { (4.0, 4.0) };
        painter.extend(Shape::dashed_line(&run, bend, dash, gap));
        let note = format!(
            "{} {}° R{}",
            if line.up { "UP" } else { "DOWN" },
            soliddraft_model::sketch::fmt_value(line.angle_deg),
            soliddraft_model::sketch::fmt_value(line.radius)
        );
        label(painter, run[0].lerp(run[1], 0.5), Align2::CENTER_CENTER, &note, theme::accent());
    }
    label(painter, pos2(inner.center().x, corner.y + 14.0), Align2::CENTER_CENTER, &size(across), theme::muted());
    label(painter, pos2(corner.x - 8.0, inner.center().y), Align2::RIGHT_CENTER, &size(up), theme::muted());
}

fn label(painter: &egui::Painter, at: Pos2, align: Align2, text: &str, color: Color32) {
    let galley = painter.layout_no_wrap(text.to_owned(), theme::font(theme::text::SMALL), color);
    let rect = align.anchor_size(at, galley.size());
    painter.rect_filled(rect.expand(2.0), theme::RADIUS, theme::field_bg());
    painter.galley(rect.min, galley, color);
}

/// A piece of a chain as screen points.
fn points(curve: &FlatCurve, at: &impl Fn(f64, f64) -> Pos2) -> Vec<Pos2> {
    let turn = std::f64::consts::TAU;
    let round = |center: P2, radius: f64, start: f64, sweep: f64| {
        let steps = (sweep.abs() / turn * 96.0).ceil().max(2.0);
        (0..=steps as usize)
            .map(|i| {
                let a = start + sweep * i as f64 / steps;
                at(center.u + radius * a.cos(), center.v + radius * a.sin())
            })
            .collect()
    };
    match curve {
        FlatCurve::Line { from, to } => vec![at(from.u, from.v), at(to.u, to.v)],
        &FlatCurve::Arc { center, radius, from, to, clockwise } => {
            let angle = |p: P2| (p.v - center.v).atan2(p.u - center.u);
            let start = angle(from);
            let sweep = (angle(to) - start).rem_euclid(turn);
            round(center, radius, start, if clockwise { sweep - turn } else { sweep })
        }
        &FlatCurve::Circle { center, radius } => round(center, radius, 0.0, turn),
        FlatCurve::Spline { degree, knots, points, weights } => {
            let points = points.iter().map(|p| Vec3::new(p.u, p.v, 0.0)).collect();
            let spline = Curve3::Nurbs { degree: *degree, knots: knots.clone(), points, weights: weights.clone() };
            spline.sample(0.01).into_iter().map(|p| at(p.x, p.y)).collect()
        }
    }
}
