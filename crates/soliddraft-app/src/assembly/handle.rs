//! The handle Move puts on a part: an arrow along each axis of the assembly that holds it and an
//! arc about each, to drag. The bar's number box says how far and takes a number instead.

use super::{AssemblyAction, AssemblySession};
use crate::document::AxisKind;
use crate::state::{AppAction, NoteKind};
use crate::theme;
use egui::{Align2, Pos2, Stroke, Ui};
use glam::{DQuat, DVec3};
use soliddraft_assembly::{Aim, MateRefusal, OccurrenceIndex, OccurrencePath, Placement, Pull};

/// How long an arrow is, and how far out an arc is, in points.
const ARROW: f32 = 76.0;
const ARC: f32 = 50.0;
/// How near the pointer has to be.
const REACH: f32 = 7.0;
/// An arrow that points at the viewer is too short to take hold of.
const SHORTEST: f32 = 14.0;
/// The field shows four decimals: a number typed within half the last is the one it had.
const SHOWN: f64 = 5e-5;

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

/// The handle on the selected part. It moves what a drag of that part takes: the part itself, or
/// the rigid sub-assembly it is in.
pub(crate) struct Handle {
    /// The part selected, and what moves.
    path: OccurrencePath,
    moves: OccurrencePath,
    /// The selected part's middle, in the frame of what moves.
    middle: DVec3,
    /// Where that was, in what holds it, when the arm was chosen: the number counts from there.
    base: Placement,
    arm: Option<Arm>,
    /// Where the handle left it, and its number there. The turn it says may be more than one round,
    /// which the pose alone does not tell.
    left: Option<(Placement, f64)>,
    /// What the field says, and whether it is being typed in.
    typed: f64,
    editing: bool,
    /// Where the part stood when the field was last given its number. Once it stands elsewhere,
    /// after an undo say, that number is old, typed in or not.
    stood: Placement,
    /// The field takes the keyboard when it next shows.
    focus: bool,
}

/// A move along an arm, with everything it is measured by as it was at the press: the drag moves
/// the part and what holds it.
#[derive(Clone, Copy)]
pub(super) struct Along {
    arm: Arm,
    /// The part's middle in its own frame, and it and the axis in the assembly's.
    grip: DVec3,
    centre: DVec3,
    axis: DVec3,
    /// The number where it began.
    began: f64,
    /// For a turn, the rotation the number counts from.
    from: DQuat,
    /// Of an arrow, how far along the pointer was. Of an arc, how far round it has come since.
    pointer: f64,
    /// Points of the screen for a millimetre there.
    scale: f32,
}

impl Along {
    pub(super) fn turns(&self) -> bool {
        self.arm.turns
    }

    /// The pull that takes the part to where the number is `value`.
    fn pull(&self, value: f64) -> Pull {
        if self.arm.turns {
            let turn = |degrees: f64| [self.axis * degrees.to_radians(), DVec3::ZERO];
            Pull::turn(self.grip, self.from, turn(self.began), turn(value))
        } else {
            Pull::point(self.grip, self.centre + self.axis * (value - self.began))
        }
    }
}

/// Where the handle is drawn.
struct Drawn {
    middle: Pos2,
    /// The points of each arm in [`Arm::ALL`]'s order; none for one that cannot be taken.
    arms: [Vec<Pos2>; 6],
}

fn says(arm: Option<Arm>, value: f64) -> String {
    let Some(arm) = arm else { return "Drag an arrow or an arc".to_owned() };
    let gap = if arm.turns { "" } else { " " };
    format!("{} {}{gap}{}", arm.name(), crate::document::fmt_mm(value), arm.unit())
}

impl AssemblySession {
    /// Puts the handle on the selected part, or takes it away. `push` is whether a drag pushes.
    pub(super) fn show_handle(&mut self, on: bool, push: bool) {
        self.handle = self.selected.clone().filter(|_| on).and_then(|path| self.new_handle(path, push));
    }

    fn new_handle(&self, path: OccurrencePath, push: bool) -> Option<Handle> {
        let table = self.doc.table();
        let row = table.find(&path)?;
        let moves = self.doc.mover(&self.taken(row, push).0);
        let moved = table.find(&moves)?;
        let bounds = table.bounds(row);
        let world = table.world(moved);
        let centre = if bounds.is_empty() { table.world(row).translation } else { bounds.center() };
        let (middle, base) = (world.inverse().apply(centre), self.doc.placed_local(moved));
        Some(Handle {
            path,
            moves,
            middle,
            base,
            arm: None,
            left: None,
            typed: 0.0,
            editing: false,
            stood: base,
            focus: false,
        })
    }

    /// Keeps the handle on its part and goes with the selection.
    fn follow_handle(&mut self, push: bool) {
        let Some(mut handle) = self.handle.take() else { return };
        if self.selected.as_ref() != Some(&handle.path) || self.doc.is_exploded() || self.doc.is_posed() {
            return;
        }
        let row = self.doc.table().find(&handle.path);
        let Some(moves) = row.map(|row| self.doc.mover(&self.taken(row, push).0)) else { return };
        if moves != handle.moves {
            self.handle = self.new_handle(handle.path, push);
            return;
        }
        let stands = self.doc.table().find(&handle.moves).map_or(handle.stood, |row| self.doc.placed_local(row));
        if (!handle.editing || stands != handle.stood) && !self.doc.drag_released() {
            (handle.typed, handle.stood) = (self.number(&handle), stands);
        }
        self.handle = Some(handle);
    }

    /// How far what `handle` moves is along `arm` from where the number counts. A drag by the handle
    /// was followed to `followed`.
    fn reached(&self, handle: &Handle, arm: Arm, followed: Option<f64>) -> f64 {
        let Some(row) = self.doc.table().find(&handle.moves) else { return 0.0 };
        let (now, base, along) = (self.doc.placed_local(row), &handle.base, arm.along());
        let far = if arm.turns {
            // As far round as the drag was followed, else as the handle left it.
            let near = match (followed, handle.left) {
                (Some(followed), _) => followed,
                (None, Some((left, value))) if left == now => return value,
                (None, _) => 0.0,
            };
            let q = now.rotation * base.rotation.inverse();
            let turn = (2.0 * q.xyz().dot(along).atan2(q.w)).to_degrees();
            turn + ((near - turn) / 360.0).round() * 360.0
        } else {
            (now.apply(handle.middle) - base.apply(handle.middle)).dot(along)
        };
        // Rounding is not something the part did.
        let tidy = (far * 1e6).round() / 1e6;
        if (far - tidy).abs() < 1e-7 { tidy } else { far }
    }

    /// The number a drag along `along` was followed to.
    fn followed(&self, along: &Along) -> f64 {
        match self.doc.pulls().asked.map(|pull| pull.to) {
            Some(Aim::Turn { by: [by, _], .. }) => DVec3::from_array(by).dot(along.axis).to_degrees(),
            _ => along.began,
        }
    }

    fn number(&self, handle: &Handle) -> f64 {
        let followed = self.along().map(|along| self.followed(along));
        handle.arm.map_or(0.0, |arm| self.reached(handle, arm, followed))
    }

    /// Remembers where the drag along `along` left the part.
    pub(super) fn leave_handle(&mut self, along: &Along) {
        let Some(mut handle) = self.handle.take() else { return };
        if handle.arm == Some(along.arm)
            && let Some(row) = self.doc.table().find(&handle.moves)
        {
            let value = self.reached(&handle, along.arm, Some(self.followed(along)));
            handle.left = Some((self.doc.placed_local(row), value));
        }
        self.handle = Some(handle);
    }

    pub(super) fn handle_says(&self) -> Option<String> {
        let handle = self.handle.as_ref()?;
        Some(says(handle.arm, self.number(handle)))
    }

    /// The path a drag by the handle takes.
    pub(super) fn handle_moves(&self) -> Option<OccurrencePath> {
        self.handle.as_ref().map(|handle| handle.moves.clone())
    }

    /// What a move along `arm` is measured by, from where the part is now.
    pub(super) fn measure(&self, arm: Arm, press: Option<Pos2>) -> Option<Along> {
        let handle = self.handle.as_ref()?;
        let (table, view) = (self.doc.table(), &self.viewport);
        let row = table.find(&handle.moves)?;
        let frame = table.world(table.parent(row).unwrap_or(OccurrenceIndex::ROOT));
        let (now, began) = (self.doc.placed_local(row), self.reached(handle, arm, None));
        // Counted from where the number does, so that a round number is a round placement. A part
        // that was moved some other way since goes on from where it is.
        let counted = if arm.turns {
            let turned = DQuat::from_axis_angle(arm.along(), began.to_radians()) * handle.base.rotation;
            if turned.angle_between(now.rotation) < 1e-6 {
                handle.base.rotation
            } else {
                DQuat::from_axis_angle(arm.along(), -began.to_radians()) * now.rotation
            }
        } else {
            now.rotation
        };
        let centre = frame.apply(now.apply(handle.middle));
        let screen = |p: DVec3| view.camera.project(p.as_vec3(), view.rect);
        let scale =
            screen(centre + view.camera.right().as_dvec3()).zip(screen(centre)).map_or(1.0, |(a, b)| a.distance(b));
        let along = Along {
            arm,
            grip: handle.middle,
            centre,
            axis: frame.rotate(arm.along()),
            began,
            from: frame.rotation * counted,
            pointer: 0.0,
            scale,
        };
        let pointer = press.filter(|_| !arm.turns).map_or(0.0, |press| self.on_axis(&along, press).unwrap_or(0.0));
        Some(Along { pointer, ..along })
    }

    /// How far along the axis of `along` is nearest to what is seen at `at`, from its centre.
    fn on_axis(&self, along: &Along, at: Pos2) -> Option<f64> {
        let (eye, sight) = self.viewport.camera.ray(at, self.viewport.rect);
        let (eye, sight) = (eye.as_dvec3(), sight.as_dvec3().normalize());
        let (between, slant) = (along.centre - eye, along.axis.dot(sight));
        let across = 1.0 - slant * slant;
        (across > 1e-4).then(|| (slant * between.dot(sight) - between.dot(along.axis)) / across)
    }

    fn drawn_handle(&self) -> Option<Drawn> {
        let handle = self.handle.as_ref()?;
        let (view, table) = (&self.viewport, self.doc.table());
        let row = table.find(&handle.moves)?;
        let frame = table.world(table.parent(row).unwrap_or(OccurrenceIndex::ROOT));
        let centre = table.world(row).apply(handle.middle);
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
        Some(Drawn { middle, arms })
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

    /// Makes `arm` the one the number box is for. Its number starts at where the part is. A click
    /// on the arm hands the box the keyboard at once, and a drag of it when it ends.
    pub(super) fn choose_arm(&mut self, arm: Arm) {
        let Some(row) = self.handle_moves().and_then(|moves| self.doc.table().find(&moves)) else { return };
        let now = self.doc.placed_local(row);
        if let Some(handle) = self.handle.as_mut() {
            if handle.arm != Some(arm) {
                (handle.arm, handle.base, handle.left, handle.typed) = (Some(arm), now, None, 0.0);
            }
            handle.focus = true;
        }
    }

    /// Takes the part along `along` by as much as the pointer went from `press`, in steps a little
    /// finer than the screen shows.
    pub(super) fn pull_arm(&mut self, along: &mut Along, press: Pos2, pointer: Pos2) -> Result<(), MateRefusal> {
        let by = if along.arm.turns {
            let view = &self.viewport;
            let Some(centre) = view.camera.project(along.centre.as_vec3(), view.rect) else { return Ok(()) };
            let (a, b) = (press - centre, pointer - centre);
            let turned = f64::from((a.x * b.y - a.y * b.x).atan2(a.dot(b)).to_degrees());
            // The screen's y runs down, so a turn clockwise there is one about the line of sight.
            let turned = if along.axis.dot(view.camera.forward().as_dvec3()) >= 0.0 { turned } else { -turned };
            // On from where it was, so that it goes round as often as the pointer does.
            along.pointer = turned + ((along.pointer - turned) / 360.0).round() * 360.0;
            along.pointer.round()
        } else {
            let Some(far) = self.on_axis(along, pointer) else { return Ok(()) };
            let step = 10.0_f64.powf((f64::from(2.0 / along.scale)).log10().floor());
            ((far - along.pointer) / step).round() * step
        };
        self.doc.pull_drag(along.pull(along.began + by))
    }

    /// Draws the handle.
    pub(super) fn paint_handle(&mut self, ui: &Ui, push: bool) {
        self.follow_handle(push);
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
                painter.text(
                    at,
                    Align2::CENTER_CENTER,
                    &arm.axis.label()[..1],
                    theme::font_semibold(theme::text::SMALL),
                    color,
                );
            }
        }
        painter.circle(drawn.middle, 4.5, theme::hud_bg(), Stroke::new(2.0, theme::highlight()));
        #[cfg(target_arch = "wasm32")]
        for (arm, line) in Arm::ALL.into_iter().zip(&drawn.arms) {
            if let Some(at) = if arm.turns { line.get(line.len() / 2) } else { line.last() } {
                crate::web::show_control(arm.name(), egui::Rect::from_center_size(*at, egui::vec2(2.0, 2.0)));
            }
        }
    }

    /// The number box of the arm that is chosen. True when its number was given.
    fn arm_box(&mut self, ui: &mut Ui) -> Option<f64> {
        let idle = !self.holding();
        let handle = self.handle.as_mut()?;
        let arm = handle.arm?;
        crate::form_bar::title(ui, crate::icons::Icon::Pan, &arm.name());
        let focus = idle && std::mem::take(&mut handle.focus);
        let caption = if arm.turns { "Angle" } else { "Distance" };
        let field = crate::number_field::NumberField::new(&mut handle.typed)
            .speed(1.0)
            .max_decimals(4)
            .suffix(format!(" {}", arm.unit()));
        let field = crate::form_bar::number_box(ui, caption, focus, |ui| ui.add_enabled(idle, field));
        let name = format!("{} by", arm.name());
        field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, idle, &name));
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control(name, field.rect);
        // A number counts once the field lets go of it, and Escape lets it go unused.
        let busy = field.dragged() || field.has_focus();
        let given = idle && handle.editing && !busy && !ui.input(|i| i.key_pressed(egui::Key::Escape));
        handle.editing = busy;
        let typed = handle.typed;
        let moves = given && self.measure(arm, None).is_some_and(|along| (along.began - typed).abs() > SHOWN);
        moves.then_some(typed)
    }

    /// Takes the part to where the number of the handle's arm is `value`.
    pub(super) fn move_by(&mut self, value: f64, checks: &super::Checks) -> Option<(String, NoteKind)> {
        let arm = self.handle.as_ref()?.arm?;
        let along = self.measure(arm, None)?;
        self.pull_once(self.handle_moves()?, along, along.pull(value), checks)
    }
}

/// The bar's number box while an arm of the move handle is chosen: how far it moved the part,
/// or how far to.
/// `woken` says that a click or a drag in the view has just ended.
pub(crate) fn number_box(ui: &mut Ui, state: &mut crate::state::AppState, woken: bool) {
    let session = state.assembly.session.as_mut().filter(|session| session.handle.is_some());
    let value = session.and_then(|session| {
        if let Some(handle) = session.handle.as_mut() {
            handle.focus |= woken;
        }
        session.arm_box(ui)
    });
    if let Some(value) = value {
        state.push(AppAction::Assembly(AssemblyAction::MoveBy(value)));
    }
}
