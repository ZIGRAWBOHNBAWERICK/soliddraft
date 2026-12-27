//! The handle Move puts on a part: an arrow along each axis of the assembly that holds it and an
//! arc about each, to drag, and a field that says how far and takes a number instead.

use super::{AssemblyAction, AssemblySession};
use crate::document::AxisKind;
use crate::state::AppAction;
use crate::theme;
use egui::{Align2, Color32, CornerRadius, Pos2, Stroke, Ui, vec2};
use glam::{DQuat, DVec3};
use soliddraft_assembly::{AssemblyDocument, MateRefusal, OccurrenceIndex, OccurrencePath, Placement, Pull};

/// How long an arrow is, and how far out an arc is, in points.
const ARROW: f32 = 76.0;
const ARC: f32 = 50.0;
/// How near the pointer has to be.
const REACH: f32 = 7.0;
/// An arrow that points at the viewer is too short to take hold of.
const SHORTEST: f32 = 14.0;

/// One way the handle moves the part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Arm {
    axis: AxisKind,
    turns: bool,
}

impl Arm {
    const ALL: [Arm; 6] = {
        let [x, y, z] = AxisKind::ALL;
        [
            Arm { axis: x, turns: false },
            Arm { axis: y, turns: false },
            Arm { axis: z, turns: false },
            Arm { axis: x, turns: true },
            Arm { axis: y, turns: true },
            Arm { axis: z, turns: true },
        ]
    };

    fn along(self) -> DVec3 {
        self.axis.direction().as_dvec3()
    }

    fn name(self) -> String {
        let axis = &self.axis.label()[..1];
        if self.turns { format!("Turn about {axis}") } else { format!("Move along {axis}") }
    }

    fn unit(self) -> &'static str {
        if self.turns { "°" } else { "mm" }
    }
}

pub(crate) struct Handle {
    pub(super) path: OccurrencePath,
    /// The part's middle, in its own frame.
    middle: DVec3,
    /// Where the part was, in what holds it, when the arm was chosen, and where it is now.
    base: Placement,
    now: Placement,
    arm: Option<Arm>,
    /// How far it is from `base` along the arm, and what its field says.
    value: f64,
    typed: f64,
    /// The field takes the keyboard when it next shows.
    focus: bool,
    /// The part was let go: where it came is read once that is solved.
    settling: bool,
}

impl Handle {
    pub(super) fn new(doc: &AssemblyDocument, path: OccurrencePath) -> Option<Handle> {
        let row = doc.table().find(&path)?;
        let bounds = doc.table().bounds(row);
        let world = doc.table().world(row);
        let middle = if bounds.is_empty() { DVec3::ZERO } else { world.inverse().apply(bounds.center()) };
        let base = doc.placed_local(row);
        let (value, typed) = (0.0, 0.0);
        Some(Handle { path, middle, base, now: base, arm: None, value, typed, focus: false, settling: false })
    }

    pub(super) fn settle(&mut self) {
        self.settling = true;
    }

    /// Where the part's middle is in the assembly's frame.
    pub(super) fn middle(&self, doc: &AssemblyDocument) -> Option<DVec3> {
        Some(doc.table().world(doc.table().find(&self.path)?).apply(self.middle))
    }

    /// `base` moved by `value` along `arm`.
    fn placed(&self, arm: Arm, value: f64) -> Placement {
        let along = arm.along();
        if !arm.turns {
            return Placement { translation: self.base.translation + along * value, ..self.base };
        }
        let turn = DQuat::from_axis_angle(along, value.to_radians());
        let middle = self.base.apply(self.middle);
        Placement::new(turn * self.base.rotation, middle + turn * (self.base.translation - middle))
    }

    /// What brings the part from `base` by `value` along `arm`: its middle to a point, or a turn about
    /// it. No more than that is asked, so a crank turns about its own pin.
    fn pull(&self, doc: &AssemblyDocument, arm: Arm, value: f64) -> Option<Pull> {
        let table = doc.table();
        let parent = table.parent(table.find(&self.path)?).unwrap_or(OccurrenceIndex::ROOT);
        let to = table.world(parent).compose(&self.placed(arm, value));
        Some(if arm.turns {
            Pull::turn(self.middle, to.rotation)
        } else {
            Pull::point(self.middle, to.apply(self.middle))
        })
    }

    /// How far `now` is from `base` along `arm`: the turn nearest `value`.
    pub(super) fn reached(&self, arm: Arm) -> f64 {
        let along = arm.along();
        let far = if arm.turns {
            let q = self.now.rotation * self.base.rotation.inverse();
            let turn = (2.0 * q.xyz().dot(along).atan2(q.w)).to_degrees();
            turn + ((self.value - turn) / 360.0).round() * 360.0
        } else {
            (self.now.apply(self.middle) - self.base.apply(self.middle)).dot(along)
        };
        // Rounding is not something the part did.
        let tidy = (far * 1e6).round() / 1e6;
        if (far - tidy).abs() < 1e-9 { tidy } else { far }
    }

    pub(super) fn says(&self) -> String {
        let Some(arm) = self.arm else { return "Drag an arrow or an arc".to_owned() };
        let gap = if arm.turns { "" } else { " " };
        format!("{} {}{gap}{}", arm.name(), crate::document::fmt_mm(self.value), arm.unit())
    }
}

/// Where the handle is drawn.
struct Drawn {
    middle: Pos2,
    /// The points of each arm in [`Arm::ALL`]'s order; none for one that cannot be taken.
    arms: [Vec<Pos2>; 6],
    /// Points of the screen for a millimetre at the middle.
    scale: f32,
}

impl AssemblySession {
    /// Puts the handle on the selected part, or takes it away.
    pub(super) fn show_handle(&mut self, on: bool) {
        self.handle = self.selected.clone().filter(|_| on).and_then(|path| Handle::new(&self.doc, path));
    }

    /// Keeps the handle on its part: it goes with the selection, and an undo or another edit
    /// starts its number again.
    fn follow_handle(&mut self) {
        let Some(mut handle) = self.handle.take() else { return };
        let Some(row) = self.doc.table().find(&handle.path) else { return };
        if self.selected.as_ref() != Some(&handle.path) || self.doc.is_exploded() || self.doc.is_posed() {
            return;
        }
        if !self.doc.dragging() {
            let now = self.doc.placed_local(row);
            if std::mem::take(&mut handle.settling) {
                handle.now = now;
                handle.value = handle.arm.map_or(0.0, |arm| handle.reached(arm));
                handle.typed = handle.value;
            } else if handle.now != now {
                (handle.base, handle.now) = (now, now);
                (handle.value, handle.typed) = (0.0, 0.0);
            }
        }
        self.handle = Some(handle);
    }

    fn drawn_handle(&self) -> Option<Drawn> {
        let handle = self.handle.as_ref()?;
        let (view, table) = (&self.viewport, self.doc.table());
        let parent = table.parent(table.find(&handle.path)?).unwrap_or(OccurrenceIndex::ROOT);
        let frame = table.world(parent);
        let centre = handle.middle(&self.doc)?;
        let screen = |p: DVec3| view.camera.project(p.as_vec3(), view.rect);
        let middle = screen(centre)?;
        let scale = screen(centre + view.camera.right().as_dvec3())?.distance(middle);
        if !(scale > 0.0 && scale.is_finite()) {
            return None;
        }
        let size = |points: f32| f64::from(points / scale);
        let axes = AxisKind::ALL.map(|axis| frame.rotate(axis.direction().as_dvec3()));
        let arms = std::array::from_fn(|i| {
            let points: Option<Vec<Pos2>> = if i < 3 {
                [0.18, 1.0].into_iter().map(|t| screen(centre + axes[i] * size(ARROW) * t)).collect()
            } else {
                let (u, v) = (axes[(i + 1) % 3], axes[(i + 2) % 3]);
                (0..=16)
                    .map(|k| {
                        let (sin, cos) = (12.0 + 66.0 * f64::from(k) / 16.0).to_radians().sin_cos();
                        screen(centre + (u * cos + v * sin) * size(ARC))
                    })
                    .collect()
            };
            let points = points.unwrap_or_default();
            let long = points.first().zip(points.last()).map_or(0.0, |(a, b)| a.distance(*b));
            if i < 3 && long < SHORTEST { Vec::new() } else { points }
        });
        Some(Drawn { middle, arms, scale })
    }

    /// The arm of the handle at `at`.
    pub(super) fn handle_arm(&self, at: Pos2) -> Option<Arm> {
        let drawn = self.drawn_handle()?;
        let off = |line: &Vec<Pos2>| {
            let off = |pair: &[Pos2]| {
                let along = pair[1] - pair[0];
                let t = ((at - pair[0]).dot(along) / along.length_sq().max(1e-6)).clamp(0.0, 1.0);
                at.distance(pair[0] + along * t)
            };
            line.windows(2).map(off).fold(f32::INFINITY, f32::min)
        };
        let near = Arm::ALL.into_iter().zip(&drawn.arms).map(|(arm, line)| (off(line), arm));
        near.filter(|(off, _)| *off <= REACH).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, arm)| arm)
    }

    /// Makes `arm` the one the field is for. Its number starts at where the part is. A click asks
    /// for the keyboard; after a drag the shortcuts keep it.
    pub(super) fn choose_arm(&mut self, arm: Arm, focus: bool) {
        let Some(row) = self.selected_row() else { return };
        let now = self.doc.placed_local(row);
        if let Some(handle) = self.handle.as_mut() {
            if handle.arm != Some(arm) {
                (handle.arm, handle.base, handle.now) = (Some(arm), now, now);
                (handle.value, handle.typed) = (0.0, 0.0);
            }
            handle.focus = focus;
        }
    }

    /// Takes the part along `arm` by as much as the pointer went from `press`, in steps a little
    /// finer than the screen shows.
    pub(super) fn pull_arm(&mut self, arm: Arm, press: Pos2, pointer: Pos2, began: f64) -> Result<(), MateRefusal> {
        let Some(drawn) = self.drawn_handle() else { return Ok(()) };
        let facing = self.viewport.camera.forward().as_dvec3();
        let Some(handle) = self.handle.as_mut() else { return Ok(()) };
        let by = if arm.turns {
            let table = self.doc.table();
            let parent = table.find(&handle.path).and_then(|row| table.parent(row)).unwrap_or(OccurrenceIndex::ROOT);
            let axis = table.world(parent).rotate(arm.along());
            let (a, b) = (press - drawn.middle, pointer - drawn.middle);
            let turned = (a.x * b.y - a.y * b.x).atan2(a.dot(b)).to_degrees();
            // The screen's y runs down, so a turn clockwise there is one about the line of sight.
            let turned = f64::from(turned) * if axis.dot(facing) >= 0.0 { 1.0 } else { -1.0 };
            turned.round()
        } else {
            let line = &drawn.arms[Arm::ALL.iter().position(|a| *a == arm).unwrap_or(0)];
            let (Some(from), Some(to)) = (line.first(), line.last()) else { return Ok(()) };
            let along = *to - *from;
            // The arrow is drawn from 0.18 of its length on.
            let long = f64::from(ARROW / drawn.scale) * 0.82;
            let far = f64::from((pointer - press).dot(along) / along.length_sq()) * long;
            let step = 10.0_f64.powf((f64::from(2.0 / drawn.scale)).log10().floor());
            (far / step).round() * step
        };
        handle.value = began + by;
        handle.typed = handle.value;
        let pull = handle.pull(&self.doc, arm, handle.value);
        pull.map_or(Ok(()), |pull| self.doc.pull_drag(pull))
    }

    /// How far the arm in use has taken the part, as its number says.
    pub(super) fn arm_value(&self) -> f64 {
        self.handle.as_ref().map_or(0.0, |handle| handle.value)
    }

    /// Draws the handle and its field.
    pub(super) fn paint_handle(&mut self, ui: &Ui, actions: &mut Vec<AppAction>) {
        self.follow_handle();
        let idle = !self.holding();
        if idle && ui.input(|i| i.key_pressed(egui::Key::Escape)) && ui.memory(|m| m.focused().is_none()) {
            self.handle = None;
        }
        let Some(drawn) = self.drawn_handle() else { return };
        let rect = self.viewport.rect;
        let painter = ui.painter().with_clip_rect(rect);
        let pointer =
            ui.input(|i| i.pointer.hover_pos()).filter(|p| rect.contains(*p) && ui.rect_contains_pointer(rect));
        let hot = pointer.filter(|_| idle).and_then(|at| self.handle_arm(at));
        if hot.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        let Some(handle) = self.handle.as_mut() else { return };
        for (arm, line) in Arm::ALL.into_iter().zip(&drawn.arms) {
            let (Some(first), Some(tip)) = (line.first(), line.last()) else { continue };
            let lit = hot == Some(arm) || handle.arm == Some(arm);
            let color = if lit { theme::highlight() } else { theme::axis_color(arm.axis) };
            let width = if lit { 4.0 } else { 3.0 };
            painter.add(egui::Shape::line(line.clone(), Stroke::new(width + 3.0, theme::hud_bg())));
            painter.add(egui::Shape::line(line.clone(), Stroke::new(width, color)));
            if arm.turns {
                painter.circle(line[line.len() / 2], width + 1.0, color, Stroke::new(1.5, theme::hud_bg()));
            } else {
                let along = (*tip - *first).normalized();
                crate::sketcher::arrow(&painter, *tip + along * 4.0, along, color);
                let at = *tip + along * 14.0;
                painter.text(at, Align2::CENTER_CENTER, &arm.axis.label()[..1], theme::font_semibold(11.0), color);
            }
        }
        painter.circle(drawn.middle, 4.5, theme::hud_bg(), Stroke::new(2.0, theme::highlight()));
        #[cfg(target_arch = "wasm32")]
        for (arm, line) in Arm::ALL.into_iter().zip(&drawn.arms) {
            if let Some(at) = if arm.turns { line.get(line.len() / 2) } else { line.last() } {
                crate::web::show_control(arm.name(), egui::Rect::from_center_size(*at, vec2(2.0, 2.0)));
            }
        }
        let Some(arm) = handle.arm else { return };
        let line = &drawn.arms[Arm::ALL.iter().position(|a| *a == arm).unwrap_or(0)];
        let at = line.last().copied().unwrap_or(drawn.middle) + vec2(18.0, -34.0);
        let mut submit = false;
        egui::Area::new(egui::Id::new("move handle value"))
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
                            let color: Color32 = theme::axis_color(arm.axis);
                            ui.label(egui::RichText::new(arm.name()).size(11.5).color(color));
                            let field = crate::number_field::NumberField::new(&mut handle.typed)
                                .speed(1.0)
                                .max_decimals(4)
                                .suffix(format!(" {}", arm.unit()));
                            let field = ui.add_enabled(idle, field);
                            field.widget_info(|| {
                                egui::WidgetInfo::labeled(
                                    egui::WidgetType::DragValue,
                                    idle,
                                    format!("{} by", arm.name()),
                                )
                            });
                            #[cfg(target_arch = "wasm32")]
                            crate::web::show_control(format!("{} by", arm.name()), field.rect);
                            if idle && std::mem::take(&mut handle.focus) {
                                field.request_focus();
                            }
                            // A number counts once the field lets go of it.
                            submit = idle && !field.dragged() && !field.has_focus() && handle.typed != handle.value;
                        });
                    });
            });
        if submit {
            handle.value = handle.typed;
            handle.settle();
            if let Some(pull) = handle.pull(&self.doc, arm, handle.typed) {
                actions.push(AppAction::Assembly(AssemblyAction::Pull(handle.path.clone(), pull)));
            }
        }
    }
}
