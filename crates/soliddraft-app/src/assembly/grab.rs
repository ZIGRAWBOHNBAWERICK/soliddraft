//! Moving parts with the pointer in the assembly's view.
//!
//! Pressing on a part and moving past a click's distance takes hold of the point under the
//! pointer. That point then stays under the pointer, in the plane that faces the viewer, as near
//! as the part's mates allow ([`soliddraft_assembly::Pull`]). With Alt held at the press
//! the part turns instead, about its middle. Letting go keeps where the parts are as one undo
//! step, and Escape puts them back.
//!
//! The view's own mouse buttons come first. Where the user's navigation settings turn or move
//! the view by dragging with the same button, only the part already selected is taken, so a drag
//! that starts anywhere else still moves the view. A press that does not move stays a click.

use super::handle::Arm;
use super::{AssemblySession, Checks};
use crate::navigation::{self, NAV_DRAG_THRESHOLD};
use crate::state::NoteKind;
use egui::{Key, PointerButton, Pos2, Response, Ui};
use glam::{DQuat, DVec3, Vec3};
use soliddraft_assembly::{OccurrenceIndex, OccurrencePath, Pull};
use std::time::Duration;

/// How far a part turns for each point the pointer moves, in radians.
const TURN_PER_POINT: f64 = 0.01;
/// The longest a step of a drag may take on the window's thread before the rest is solved beside
/// it: most of a frame at sixty a second.
const FRAME: Duration = Duration::from_millis(10);

/// A primary button held down in the view.
pub(super) enum Grab {
    /// Not moved far enough yet to be a drag, or waiting for the view to say what is there.
    Pressed(Press),
    Held(Held),
    /// Over before the button is up: nothing follows until then.
    Spent,
    /// Let go, with the last step still being solved beside the window.
    Leaving(Leaving),
}

pub(super) struct Leaving {
    name: String,
    /// Whether it was asked to go some way along an axis, which its mates may not have.
    asked: bool,
    /// The undo steps there were before.
    depth: usize,
}

pub(super) struct Press {
    at: Pos2,
    turn: bool,
    /// The same drag moves the view.
    navigates: bool,
    /// The arm of the handle it is on.
    arm: Option<Arm>,
}

pub(super) struct Held {
    name: String,
    /// The point taken hold of, in the part's frame.
    grip: DVec3,
    hand: Hand,
    /// Where the pointer and the eye were at the last step.
    last: Option<(Pos2, Vec3)>,
}

enum Hand {
    Point,
    /// About the grip, from this rotation in the assembly's frame.
    Turn {
        press: Pos2,
        start: DQuat,
    },
    /// Along an arm of the handle, from how far it had taken the part before.
    Arm {
        arm: Arm,
        press: Pos2,
        began: f64,
    },
}

/// What the rest of the window asks of a drag.
pub(super) struct Rules {
    /// Whether a press may take a part: not while a panel takes the clicks.
    pub allowed: bool,
    pub checks: Checks,
}

impl AssemblySession {
    /// Whether the pointer holds a part, so Escape is its own.
    pub(crate) fn holding(&self) -> bool {
        matches!(self.grab, Some(Grab::Held(_)))
    }

    /// Follows the primary button in the view, before the view reads it. Returns whether the
    /// button is this gesture's and not the view's, and what there is to say.
    pub(super) fn follow_pointer(
        &mut self,
        ui: &Ui,
        response: &Response,
        rules: &Rules,
    ) -> (bool, Option<(String, NoteKind)>) {
        let (pressed, down, others, pointer, modifiers) = ui.input(|i| {
            (
                i.pointer.button_pressed(PointerButton::Primary),
                i.pointer.primary_down(),
                i.pointer.secondary_down() || i.pointer.middle_down(),
                i.pointer.latest_pos(),
                i.modifiers,
            )
        });
        self.viewport.press_pick = None;
        if pressed
            && !others
            && self.grab.is_none()
            && !self.doc.dragging()
            && response.is_pointer_button_down_on()
            && let Some(at) = ui.input(|i| i.pointer.press_origin())
        {
            let arm = self.handle_arm(at);
            let plain = !modifiers.shift && !modifiers.ctrl && !modifiers.command;
            let view = self.viewport.router.drag_with(navigation::Button::Left, modifiers);
            // A key held to turn or move the view leaves no doubt what is meant.
            let asked = view.is_some_and(|row| !row.held_keys.is_empty() || row.required != navigation::Mods::NONE);
            if arm.is_some() || rules.allowed && plain && !asked {
                let navigates = view.is_some();
                self.grab = Some(Grab::Pressed(Press { at, turn: modifiers.alt, navigates, arm }));
            }
        }
        let Some(grab) = self.grab.take() else { return (false, None) };
        let (next, ours, said) = match grab {
            Grab::Pressed(press) if down => self.pressed(ui, press, pointer, rules),
            // A click: the view's, unless it was on the handle.
            Grab::Pressed(press) => {
                if let Some(arm) = press.arm {
                    self.choose_arm(arm, true);
                }
                (None, press.arm.is_some(), None)
            }
            Grab::Held(held) => self.held(ui, held, pointer, down),
            Grab::Spent => (down.then_some(Grab::Spent), true, None),
            Grab::Leaving(left) => {
                let (next, said) = self.left(left);
                (next, false, said)
            }
        };
        self.grab = next;
        if ours || self.grab.is_some() {
            ui.ctx().request_repaint();
        }
        (ours, said)
    }

    fn pressed(
        &mut self,
        ui: &Ui,
        press: Press,
        pointer: Option<Pos2>,
        rules: &Rules,
    ) -> (Option<Grab>, bool, Option<(String, NoteKind)>) {
        let on_handle = press.arm.is_some();
        // Asked for from the press on, so that the answer is there when the pointer moves.
        self.viewport.press_pick = Some(press.at);
        if pointer.is_none_or(|p| p.distance(press.at) <= NAV_DRAG_THRESHOLD) {
            return (Some(Grab::Pressed(press)), on_handle, None);
        }
        let begun = if let Some(arm) = press.arm {
            self.hold_arm(arm, press.at, rules)
        } else {
            let Some(met) = self.viewport.texel_at(press.at, ui.ctx().pixels_per_point()) else {
                return (Some(Grab::Pressed(press)), true, None);
            };
            let met = met.and_then(|t| self.scene.lock().expect("the scene lock").decode(t)).map(|p| p.occurrence);
            let Some(row) = met else { return (None, false, None) };
            if press.navigates && !self.chosen.iter().any(|chosen| self.doc.table().path(row).starts_with(chosen)) {
                return (None, false, None);
            }
            self.hold(row, &press, rules)
        };
        match begun {
            Ok(held) => self.held(ui, held, pointer, true),
            // A part that stays leaves the drag to the view, where the view has one.
            Err(why) if press.navigates && !on_handle => (None, false, Some((why, NoteKind::Info))),
            Err(why) => (Some(Grab::Spent), true, Some((why, NoteKind::Info))),
        }
    }

    /// Why no part can be moved now, when none can.
    fn still(&self) -> Option<&'static str> {
        if self.doc.is_loading() {
            Some("The parts are still loading")
        } else if self.doc.is_exploded() {
            Some("Put the exploded view back together to move a part")
        } else if self.doc.is_posed() || self.animation.is_some() {
            Some("Close the motion to move a part")
        } else {
            None
        }
    }

    /// Takes hold of the part at `row` where the press met it.
    fn hold(&mut self, row: OccurrenceIndex, press: &Press, rules: &Rules) -> Result<Held, String> {
        if let Some(why) = self.still() {
            return Err(why.to_owned());
        }
        let table = self.doc.table();
        let leaf = table.path(row);
        let mut top = row;
        while let Some(parent) = table.parent(top).filter(|p| *p != OccurrenceIndex::ROOT) {
            top = parent;
        }
        let whole = table.path(top);
        // What pushes others is one of the assembly's own components.
        let (path, row) = if rules.checks.push { (whole.clone(), top) } else { (leaf, row) };
        let from = self.met(row, press.at);
        let at = table.world(row);
        let name = self.doc.label(self.doc.table().find(&self.doc.mover(&path)).unwrap_or(row));
        let (grip, hand) = if press.turn {
            let middle = self.doc.table().bounds(row).center();
            (at.inverse().apply(middle), Hand::Turn { press: press.at, start: at.rotation })
        } else {
            (at.inverse().apply(from), Hand::Point)
        };
        // Selected first: what a refusal names is then at hand, to be floated or have its mates seen.
        if !self.chosen.contains(&whole) {
            self.select(Some(whole));
            self.picked = None;
        }
        self.take(path, &rules.checks)?;
        self.draft = None;
        Ok(Held { name, grip, hand, last: None })
    }

    /// Starts moving what is at `path` by one of the handle's arms.
    fn hold_arm(&mut self, arm: Arm, press: Pos2, rules: &Rules) -> Result<Held, String> {
        if let Some(why) = self.still() {
            return Err(why.to_owned());
        }
        self.choose_arm(arm, false);
        let handle = self.handle.as_ref().ok_or("Choose Move again")?;
        let (path, began) = (handle.path.clone(), handle.reached(arm));
        let name = self.selected_row().map(|row| self.doc.label(row)).unwrap_or_default();
        self.take(path, &rules.checks)?;
        self.draft = None;
        let hand = Hand::Arm { arm, press, began };
        Ok(Held { name, grip: DVec3::ZERO, hand, last: None })
    }

    fn take(&mut self, path: OccurrencePath, checks: &Checks) -> Result<(), String> {
        checks.begin(&mut self.doc, path).map_err(|e| e.to_string())?;
        if self.slow || self.doc.solve_reads_parts() {
            self.doc.drag_beside();
        }
        Ok(())
    }

    /// The point of the part at `row` under `at`, in the assembly's frame. Beside its faces, as on
    /// the line of an edge, it is as far as the part's middle.
    fn met(&self, row: OccurrenceIndex, at: Pos2) -> DVec3 {
        let (table, view) = (self.doc.table(), &self.viewport);
        let (origin, along) = view.camera.ray(at, view.rect);
        let (origin, along) = (origin.as_dvec3(), along.as_dvec3());
        let placed = table.world(row);
        let into = placed.inverse();
        let mesh = self.doc.store().get(table.definition(row)).mesh.as_ref();
        let hit = mesh
            .and_then(|mesh| crate::in_context::hit(mesh, into.apply(origin).as_vec3(), into.rotate(along).as_vec3()));
        let middle = table.bounds(row).center();
        origin + along * hit.map_or((middle - origin).dot(along), |(far, _)| f64::from(far))
    }

    fn held(
        &mut self,
        ui: &Ui,
        mut held: Held,
        pointer: Option<Pos2>,
        down: bool,
    ) -> (Option<Grab>, bool, Option<(String, NoteKind)>) {
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
            self.doc.cancel_drag();
        }
        // Undo, or anything else that changes the assembly, ends it too.
        if !self.doc.dragging() {
            self.draft = None;
            self.refresh_scene();
            return (down.then_some(Grab::Spent), true, None);
        }
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        let eye = self.viewport.camera.eye();
        if let Some(pointer) = pointer
            && held.last != Some((pointer, eye))
        {
            held.last = Some((pointer, eye));
            let began = web_time::Instant::now();
            // A place the mates refuse leaves the parts where they were shown.
            let _ = match held.hand {
                Hand::Arm { arm, press, began } => self.pull_arm(arm, press, pointer, began),
                Hand::Turn { press, start } => {
                    let camera = &self.viewport.camera;
                    let by = (pointer - press) * TURN_PER_POINT as f32;
                    let turn = |axis: Vec3, by: f32| DQuat::from_axis_angle(axis.as_dvec3().normalize(), by.into());
                    let turned = turn(camera.up(), by.x) * turn(camera.right(), by.y) * start;
                    self.doc.pull_drag(Pull::turn(held.grip, turned.normalize()))
                }
                Hand::Point => {
                    let (from, along) = self.viewport.camera.ray(pointer, self.viewport.rect);
                    let line = [from, along, self.viewport.camera.forward()].map(|v| v.as_dvec3());
                    self.doc.pull_drag(Pull::line(held.grip, line))
                }
            };
            if !self.slow && began.elapsed() > FRAME {
                self.slow = true;
                self.doc.drag_beside();
            }
        }
        if down {
            self.refresh_scene();
            return (Some(Grab::Held(held)), true, None);
        }
        let asked = match held.hand {
            Hand::Arm { began, .. } => self.arm_value() != began,
            _ => false,
        };
        let (next, said) = self.let_go(held.name, asked);
        self.draft = None;
        self.refresh_scene();
        if let Some(handle) = self.handle.as_mut() {
            handle.settle();
        }
        (next, true, said)
    }

    /// Keeps where the drag of `name` has come, and says so once its last step is solved.
    fn let_go(&mut self, name: String, asked: bool) -> (Option<Grab>, Option<(String, NoteKind)>) {
        let depth = self.doc.undo_depth();
        if let Err(e) = self.doc.commit_drag() {
            self.doc.cancel_drag();
            return (None, Some((e.to_string(), NoteKind::Error)));
        }
        self.left(Leaving { name, asked, depth })
    }

    fn left(&mut self, left: Leaving) -> (Option<Grab>, Option<(String, NoteKind)>) {
        if self.doc.dragging() {
            return (Some(Grab::Leaving(left)), None);
        }
        let Leaving { name, asked, depth } = left;
        let said = if self.doc.drag_is_free() == Some(false) {
            Some((held_still(&name), NoteKind::Info))
        } else if self.doc.undo_depth() > depth {
            Some((format!("Moved {name}"), NoteKind::Ok))
        } else {
            asked.then(|| (format!("{name} cannot move that way: its mates hold it"), NoteKind::Info))
        };
        (None, said)
    }

    /// Moves what is at `path` by `pull`, as one undo step: a number typed at the handle. Returns
    /// what there is to say already.
    pub(super) fn pull_once(
        &mut self,
        path: OccurrencePath,
        pull: Pull,
        checks: &Checks,
    ) -> Option<(String, NoteKind)> {
        let name = self.doc.table().find(&path).map(|row| self.doc.label(row)).unwrap_or_default();
        let pulled = self.take(path, checks);
        if let Err(why) = pulled.and_then(|()| self.doc.pull_drag(pull).map_err(|e| e.to_string())) {
            self.doc.cancel_drag();
            return Some((why, NoteKind::Error));
        }
        let (next, said) = self.let_go(name, true);
        self.grab = next;
        said
    }

    /// Shows the parts where the drag now has them, in this frame.
    fn refresh_scene(&mut self) {
        self.scene.lock().expect("the scene lock").update(&mut self.doc);
    }

    /// What the view says of the part under the pointer, or of the one it holds.
    pub(super) fn pointer_label(&self, ui: &Ui, allowed: bool) -> Option<String> {
        if let Some(Grab::Held(held)) = &self.grab {
            return Some(match held.hand {
                _ if self.doc.drag_is_free() == Some(false) => held_still(&held.name),
                Hand::Point => format!("Moving {}", held.name),
                Hand::Turn { .. } => format!("Turning {}", held.name),
                Hand::Arm { .. } => self.handle.as_ref()?.says(),
            });
        }
        let path = self.shown.1.as_ref()?;
        let label = self.doc.label(self.doc.table().find(path)?);
        let selected = self.selected.as_ref().is_some_and(|s| path.starts_with(s));
        if !allowed || !selected {
            return Some(label);
        }
        if self.doc.is_fixed(&self.doc.mover(path)) {
            return Some(format!("{label} · fixed"));
        }
        let alt = if ui.ctx().os() == egui::os::OperatingSystem::Mac { "Option" } else { "Alt" };
        Some(format!("{label} · drag to move · {alt}+drag to turn"))
    }
}

fn held_still(name: &str) -> String {
    format!("{name} cannot move: its mates hold it")
}
