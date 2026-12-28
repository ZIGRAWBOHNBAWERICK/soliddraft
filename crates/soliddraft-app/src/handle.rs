//! The handle that moves, turns and scales whatever it stands on: an arrow along each axis, an
//! arc about each, a small square on each arrow that scales along it and one on the free side
//! that scales evenly. Its middle belongs to the caller, for a pull of the thing itself.
//!
//! It knows nothing of what it moves. A caller says where it stands and which parts of it to
//! offer, asks what is under the pointer and how far a pull went, and applies the number
//! itself. Every number can be typed in the field beside it instead.

use crate::document::AxisKind;
use crate::theme;
use crate::viewport::camera::Camera;
use egui::{Align2, Color32, CornerRadius, Pos2, Rect, Shape, Stroke, StrokeKind, Ui, Vec2, vec2};
use glam::DVec3;

/// How long an arrow is, how far out an arc is and where on its arrow a square sits, in points.
const ARROW: f32 = 84.0;
const ARC: f32 = 58.0;
const SQUARE: f32 = 38.0;
/// How far from the middle the square that scales evenly is.
const EVEN: f32 = 32.0;
/// Where an arrow starts, as a share of its length: clear of the middle.
const FROM: f64 = 0.18;
/// How far past the tip of its arrow a letter stands.
const LETTER: f32 = 14.0;
/// How near the pointer has to be.
const REACH: f32 = 7.0;
/// An arrow that points at the viewer is too short to take hold of.
const SHORTEST: f32 = 14.0;

/// One way the handle changes what it stands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Arm {
    Move(AxisKind),
    Turn(AxisKind),
    Scale(AxisKind),
    /// Scales every way at once.
    Even,
}

impl Arm {
    /// What a rigid thing can do.
    pub(crate) const RIGID: [Arm; 6] = {
        let [x, y, z] = AxisKind::ALL;
        [Arm::Move(x), Arm::Move(y), Arm::Move(z), Arm::Turn(x), Arm::Turn(y), Arm::Turn(z)]
    };
    /// What stretches a thing along the handle's own axes.
    pub(crate) const STRETCH: [Arm; 3] = {
        let [x, y, z] = AxisKind::ALL;
        [Arm::Scale(x), Arm::Scale(y), Arm::Scale(z)]
    };

    fn axis(self) -> Option<AxisKind> {
        match self {
            Arm::Move(axis) | Arm::Turn(axis) | Arm::Scale(axis) => Some(axis),
            Arm::Even => None,
        }
    }

    pub(crate) fn name(self) -> String {
        let letter = self.axis().map_or("", |axis| &axis.label()[..1]);
        match self {
            Arm::Move(_) => format!("Move along {letter}"),
            Arm::Turn(_) => format!("Turn about {letter}"),
            Arm::Scale(_) => format!("Scale along {letter}"),
            Arm::Even => "Scale evenly".to_owned(),
        }
    }

    /// The unit its number is in. A scale is in percent.
    pub(crate) fn unit(self) -> &'static str {
        match self {
            Arm::Move(_) => " mm",
            Arm::Turn(_) => "°",
            Arm::Scale(_) | Arm::Even => " %",
        }
    }

    /// The number that changes nothing.
    pub(crate) fn rest(self) -> f64 {
        match self {
            Arm::Move(_) | Arm::Turn(_) => 0.0,
            Arm::Scale(_) | Arm::Even => 100.0,
        }
    }

    fn color(self) -> Color32 {
        self.axis().map_or_else(theme::ink, theme::axis_color)
    }
}

/// Where the handle stands: a point and three square axes of length one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Stand {
    pub(crate) middle: DVec3,
    pub(crate) axes: [DVec3; 3],
}

impl Stand {
    pub(crate) fn axis(&self, axis: AxisKind) -> DVec3 {
        self.axes[axis as usize]
    }
}

/// The handle as this view shows it.
pub(crate) struct Handle {
    middle: Pos2,
    arms: Vec<(Arm, Vec<Pos2>)>,
    /// Points of the screen for a millimetre at the middle.
    scale: f32,
    /// How far each axis points away from the viewer.
    away: [f64; 3],
}

impl Handle {
    /// The handle with the arms in `offered`; none when its place is not in front of the camera.
    pub(crate) fn new(stand: &Stand, offered: &[Arm], camera: &Camera, rect: Rect) -> Option<Handle> {
        let screen = |p: DVec3| camera.project(p.as_vec3(), rect);
        let middle = screen(stand.middle)?;
        let scale = screen(stand.middle + camera.right().as_dvec3())?.distance(middle);
        if !(scale > 0.0 && scale.is_finite()) {
            return None;
        }
        let size = |points: f32| f64::from(points / scale);
        let along = |axis: AxisKind, points: f32| screen(stand.middle + stand.axis(axis) * size(points));
        let line = |arm: Arm| -> Option<Vec<Pos2>> {
            match arm {
                Arm::Move(axis) => {
                    let ends = [along(axis, ARROW * FROM as f32)?, along(axis, ARROW)?];
                    (ends[0].distance(ends[1]) >= SHORTEST).then(|| ends.to_vec())
                }
                Arm::Turn(axis) => {
                    let i = axis as usize;
                    let (u, v) = (stand.axes[(i + 1) % 3], stand.axes[(i + 2) % 3]);
                    (0..=16)
                        .map(|k| {
                            let (sin, cos) = (12.0 + 66.0 * f64::from(k) / 16.0).to_radians().sin_cos();
                            screen(stand.middle + (u * cos + v * sin) * size(ARC))
                        })
                        .collect()
                }
                Arm::Scale(axis) => {
                    let at = along(axis, SQUARE)?;
                    (at.distance(middle) >= SHORTEST).then(|| vec![at])
                }
                Arm::Even => {
                    // Across from the arrows, where nothing else is.
                    let arrows = AxisKind::ALL.iter().filter_map(|axis| Some(along(*axis, ARROW)? - middle));
                    let across = -arrows.fold(Vec2::ZERO, |sum, arrow| sum + arrow);
                    let across = if across.length() < SHORTEST { vec2(-1.0, 1.0) } else { across };
                    Some(vec![middle + across.normalized() * EVEN])
                }
            }
        };
        let arms = offered.iter().filter_map(|arm| Some((*arm, line(*arm)?))).collect();
        let facing = camera.forward().as_dvec3();
        Some(Handle { middle, arms, scale, away: stand.axes.map(|axis| axis.dot(facing)) })
    }

    fn line(&self, arm: Arm) -> Option<&[Pos2]> {
        self.arms.iter().find(|(own, _)| *own == arm).map(|(_, line)| line.as_slice())
    }

    /// Whether `at` is on the handle's middle.
    pub(crate) fn at_middle(&self, at: Pos2) -> bool {
        at.distance(self.middle) <= REACH
    }

    /// The arm at `at`. The squares lie over the arrows and win.
    pub(crate) fn arm_at(&self, at: Pos2) -> Option<Arm> {
        let off = |line: &[Pos2]| match line {
            [only] => at.distance(*only),
            _ => line.windows(2).map(|pair| off_line(at, pair[0], pair[1])).fold(f32::INFINITY, f32::min),
        };
        let nearest = |small: bool| {
            let arms = self.arms.iter().filter(|(_, line)| (line.len() == 1) == small);
            let near = arms.map(|(arm, line)| (off(line), *arm)).filter(|(off, _)| *off <= REACH + f32::from(small));
            near.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, arm)| arm)
        };
        nearest(true).or_else(|| nearest(false))
    }

    /// The number of `arm` once the pointer has gone from `press` to `pointer`, in steps a little
    /// finer than the screen shows.
    pub(crate) fn pulled(&self, arm: Arm, press: Pos2, pointer: Pos2) -> f64 {
        let by = pointer - press;
        match arm {
            Arm::Move(_) => {
                let Some([from, to]) = self.line(arm) else { return arm.rest() };
                self.along(*to - *from, f64::from(ARROW / self.scale) * (1.0 - FROM), by)
            }
            Arm::Turn(axis) => {
                let (a, b) = (press - self.middle, pointer - self.middle);
                let turned = f64::from((a.x * b.y - a.y * b.x).atan2(a.dot(b)).to_degrees());
                // The screen's y runs down, so a turn clockwise there is one about the line of
                // sight.
                (turned * if self.away[axis as usize] >= 0.0 { 1.0 } else { -1.0 }).round()
            }
            Arm::Scale(_) | Arm::Even => {
                let Some([at]) = self.line(arm) else { return arm.rest() };
                self.stretched((*at - self.middle).normalized(), by)
            }
        }
    }

    fn stretched(&self, along: Vec2, by: Vec2) -> f64 {
        f64::from((100.0 * (1.0 + by.dot(along) / ARROW)).round().max(0.0))
    }

    /// How many millimetres a pull `by` goes along something that is `line` on the screen and
    /// `long` millimetres in space.
    fn along(&self, line: Vec2, long: f64, by: Vec2) -> f64 {
        stepped(f64::from(by.dot(line) / line.length_sq()) * long, self.scale)
    }

    /// How far a pull goes along `direction`, which need not be one of the axes. A direction that
    /// points at the viewer follows the pointer up and down.
    pub(crate) fn straight(
        stand: DVec3,
        direction: DVec3,
        camera: &Camera,
        rect: Rect,
        press: Pos2,
        pointer: Pos2,
    ) -> f64 {
        let one = camera.right().as_dvec3();
        let screen = |p: DVec3| camera.project(p.as_vec3(), rect);
        let (Some(middle), Some(side), Some(tip)) = (screen(stand), screen(stand + one), screen(stand + direction))
        else {
            return 0.0;
        };
        let scale = middle.distance(side);
        let (line, by) = (tip - middle, pointer - press);
        if scale.is_nan() || scale <= 0.0 {
            return 0.0;
        }
        if line.length() < 0.2 * scale {
            return stepped(f64::from(-by.y / scale), scale);
        }
        stepped(f64::from(by.dot(line) / line.length_sq()), scale)
    }

    /// Draws the handle. `hot` is under the pointer and `chosen` has the field.
    pub(crate) fn paint(&self, painter: &egui::Painter, hot: Option<Arm>, chosen: Option<Arm>) {
        let halo = theme::hud_bg();
        let lines = self.arms.iter().filter(|(_, line)| line.len() > 1);
        let marks = self.arms.iter().filter(|(_, line)| line.len() == 1);
        for (arm, line) in lines.chain(marks) {
            let lit = hot == Some(*arm) || chosen == Some(*arm);
            let color = if lit { theme::highlight() } else { arm.color() };
            let width = if lit { 4.0 } else { 3.0 };
            if line.len() > 1 {
                painter.add(Shape::line(line.clone(), Stroke::new(width + 3.0, halo)));
                painter.add(Shape::line(line.clone(), Stroke::new(width, color)));
            }
            match (*arm, line.as_slice()) {
                (Arm::Move(axis), [first, tip]) => {
                    let along = (*tip - *first).normalized();
                    crate::sketcher::arrow(painter, *tip + along * 4.0, along, color);
                    let (at, letter) = (*tip + along * LETTER, &axis.label()[..1]);
                    painter.text(at, Align2::CENTER_CENTER, letter, theme::font_semibold(11.0), color);
                }
                (Arm::Turn(_), line) => {
                    painter.circle(line[line.len() / 2], width + 1.0, color, Stroke::new(1.5, halo));
                }
                (_, [at]) => {
                    if *arm == Arm::Even {
                        painter.line_segment([self.middle, *at], Stroke::new(1.5, color));
                    }
                    let square = Rect::from_center_size(*at, Vec2::splat(if lit { 12.0 } else { 10.0 }));
                    painter.rect(square, CornerRadius::same(2), color, Stroke::new(1.5, halo), StrokeKind::Outside);
                }
                _ => {}
            }
        }
        painter.circle(self.middle, 4.5, halo, Stroke::new(2.0, theme::highlight()));
        #[cfg(target_arch = "wasm32")]
        for (arm, line) in &self.arms {
            let at = if matches!(arm, Arm::Turn(_)) { line.get(line.len() / 2) } else { line.last() };
            if let Some(at) = at {
                crate::web::show_control(arm.name(), Rect::from_center_size(*at, vec2(2.0, 2.0)));
            }
        }
    }

    /// Where the field goes: beside the whole handle, clear of its letters.
    pub(crate) fn beside(&self) -> Pos2 {
        let right = self.arms.iter().flat_map(|(_, line)| line).map(|p| p.x).fold(self.middle.x, f32::max);
        Pos2::new(right + LETTER + 16.0, self.middle.y - 17.0)
    }
}

/// The field beside the handle: what `name` is doing and by how much. True when the user has given
/// it a number, which counts once the field lets go of it. Escape lets go of it without one.
pub(crate) fn value_field(
    ui: &Ui,
    rect: Rect,
    at: Pos2,
    (name, unit, color): (&str, &str, Color32),
    (typed, held): (&mut f64, f64),
    idle: bool,
    focus: bool,
) -> (bool, bool) {
    let (mut submit, mut typing) = (false, false);
    egui::Area::new(egui::Id::new("handle value"))
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .constrain_to(rect.shrink(8.0))
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(theme::panel())
                .stroke(Stroke::new(1.0, theme::line()))
                .corner_radius(CornerRadius::same(7))
                .shadow(ui.style().visuals.popup_shadow)
                .inner_margin(egui::Margin::symmetric(8, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(name).size(11.5).color(color));
                        let field = crate::number_field::NumberField::new(typed)
                            .speed(1.0)
                            .max_decimals(4)
                            .suffix(unit)
                            .update_while_editing(false);
                        let field = ui.add_enabled(idle, field);
                        let label = format!("{name} by");
                        field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, idle, &label));
                        #[cfg(target_arch = "wasm32")]
                        crate::web::show_control(label.clone(), field.rect);
                        if idle && focus {
                            field.request_focus();
                        }
                        typing = field.has_focus();
                        submit = idle && !field.dragged() && !typing && *typed != held;
                    });
                });
        });
    (submit, typing)
}

impl Arm {
    /// What `value_field` shows for this arm.
    pub(crate) fn field(self) -> (String, &'static str, Color32) {
        (self.name(), self.unit(), self.color())
    }
}

fn stepped(far: f64, scale: f32) -> f64 {
    let step = 10.0_f64.powf(f64::from(2.0 / scale).log10().floor());
    (far / step).round() * step
}

/// How far `at` is from the line between two points of the screen.
pub(crate) fn off_line(at: Pos2, a: Pos2, b: Pos2) -> f32 {
    let along = b - a;
    let t = ((at - a).dot(along) / along.length_sq().max(1e-6)).clamp(0.0, 1.0);
    at.distance(a + along * t)
}
