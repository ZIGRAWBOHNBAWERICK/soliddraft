//! The pointer on an open form: hover, picks, pulls and the loop about to be added, and what is
//! drawn over the body.

use egui::{Align2, Color32, CornerRadius, CursorIcon, Modifiers, PointerButton, Pos2, Rect, Sense, Shape, Stroke};
use egui::{StrokeKind, Ui, pos2, vec2};
use soliddraft_form::{Axis, Cage, Edit, Num};

use super::pick::Seen;
use super::{Drag, FormEditor, FormTool, Item, Picks, Typed, View, Way};
use crate::document::AxisKind;
use crate::handle::{Arm, Handle};
use crate::number_field::{Heard, NumberField, Typing};
use crate::theme;
use crate::viewport::camera::Camera;

/// One frame of the editor over the viewport `response`. `moving` says the pointer is moving the
/// camera.
pub(crate) fn run(
    ui: &mut Ui,
    form: &mut FormEditor,
    camera: &Camera,
    rect: Rect,
    response: &egui::Response,
    moving: bool,
    dark: bool,
) {
    let modifiers = ui.input(|i| i.modifiers);
    if moving && matches!(form.drag, Some(Drag::Box { .. })) {
        form.drag = None;
    }
    let seen = Seen::new(form, camera, rect);
    let handle = form.stand().and_then(|stand| Handle::new(&stand, &form.arms(), camera, rect));
    let pointer = response.hover_pos().filter(|_| !moving);
    let resting = pointer.filter(|_| form.drag.is_none());
    let hot = resting.and_then(|at| handle.as_ref()?.arm_at(at));
    let adding = form.tool == FormTool::AddLoop;
    let hover = resting.filter(|_| hot.is_none() && !adding).and_then(|at| seen.item_at(form, at));
    let split = resting.filter(|_| adding).and_then(|at| loop_at(form, &seen, at));

    let press = ui.input(|i| i.pointer.press_origin());
    if response.drag_started_by(PointerButton::Primary)
        && !moving
        && !adding
        && let Some(press) = press
    {
        begin_drag(form, &seen, handle.as_ref(), press, modifiers);
    }
    if let (Some(Drag::Pull { press }), Some(at)) = (form.drag, response.interact_pointer_pos()) {
        pull(form, camera, rect, press, at, modifiers);
        ui.ctx().request_repaint();
    }
    // Escape stops egui's own drag with the button still down. That is not letting go: the drag
    // stays for the Escape command to take back.
    let down = ui.input(|i| i.pointer.primary_down());
    if form.drag.is_some() && !down && !response.drag_stopped() {
        form.cancel_drag();
    }
    if response.drag_stopped() && !down {
        // The next frame draws the shape as it rests.
        ui.ctx().request_repaint();
        match form.drag.take() {
            Some(Drag::Pull { .. }) => form.keep(),
            Some(Drag::Box { from, adds }) => {
                if let Some(to) = response.interact_pointer_pos() {
                    let items = seen.inside(form, Rect::from_two_pos(from, to));
                    form.pick(items, adds);
                }
            }
            None => {}
        }
    }
    if response.clicked() && !moving {
        let at = response.interact_pointer_pos();
        let item = at.and_then(|at| seen.item_at(form, at));
        // The first click of two brings the handle up under the pointer, so the second still
        // means the edge.
        let twice = response.double_clicked() && matches!(item, Some(Item::Edge(_)));
        let arm = at.filter(|_| !twice).and_then(|at| handle.as_ref()?.arm_at(at));
        if adding {
            if let Some((edit, _)) = at.and_then(|at| loop_at(form, &seen, at)) {
                form.edit(&edit);
            }
        } else if let Some(arm) = arm {
            form.begin(Way::Arm(arm), grows(modifiers));
            if let Some(step) = form.step.as_mut() {
                step.focus = true;
            }
        } else {
            let adds = modifiers.shift || modifiers.command;
            match item {
                Some(Item::Edge(ends)) if response.double_clicked() => {
                    let around = form.cage.edge_loop(ends).into_iter().map(|[a, b]| super::edge(a, b));
                    let around: Vec<Item> = around.collect();
                    form.picks.retain(|item| !around.contains(item));
                    form.pick(around, adds);
                }
                Some(item) if response.double_clicked() && adds => {
                    form.picks.insert(item);
                }
                Some(item) => form.pick([item], adds),
                None if !adds => form.pick([], false),
                None => {}
            }
        }
    }

    if form.drag.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if hot.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    } else if hover.is_some() || split.is_some() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    // What changed above shows in this frame.
    let seen = Seen::new(form, camera, rect);
    let painter = ui.painter().with_clip_rect(rect);
    paint_mirrors(form, camera, rect, &painter);
    paint_cage(form, &seen, &painter, hover, dark);
    if let Some((_, after)) = &split {
        paint_loop(form, after, camera, rect, &painter);
    }
    if let (Some(Drag::Box { from, .. }), Some(to)) = (form.drag, ui.input(|i| i.pointer.latest_pos())) {
        let line = Stroke::new(1.0, theme::highlight());
        let fill = theme::highlight().gamma_multiply(0.12);
        painter.rect(Rect::from_two_pos(from, to), CornerRadius::ZERO, fill, line, StrokeKind::Inside);
    }
    paint_handle(form, camera, rect, &painter, hot);
    views(ui, form, rect);
    hint(form, &painter, rect, split.is_some());
    #[cfg(target_arch = "wasm32")]
    for (point, at) in seen.points.iter().enumerate() {
        if let Some(at) = at.filter(|_| seen.front_points[point]) {
            let name = format!("Point {}", form.cage.point_ids()[point]);
            crate::web::show_control(name, Rect::from_center_size(at, vec2(2.0, 2.0)));
        }
    }
}

/// Whether a pull adds faces: Alt, or Ctrl where the window manager keeps Alt-drag for itself.
fn grows(modifiers: Modifiers) -> bool {
    modifiers.alt || modifiers.command
}

/// The handle's arm, or what is under the press, which is picked if it was not; else a box.
fn begin_drag(form: &mut FormEditor, seen: &Seen, handle: Option<&Handle>, press: Pos2, modifiers: Modifiers) {
    let adds = modifiers.shift;
    form.before_press = form.picks.clone();
    if let Some(arm) = handle.and_then(|handle| handle.arm_at(press)) {
        form.begin(Way::Arm(arm), grows(modifiers));
        form.drag = Some(Drag::Pull { press });
        return;
    }
    let item = seen.item_at(form, press);
    // The middle pulls all that is picked, even where only empty space is behind it.
    let middle = handle.is_some_and(|handle| handle.at_middle(press));
    if middle || item.is_some() {
        if let Some(item) = item.filter(|item| !middle && !form.picks.contains(item)) {
            form.pick([item], adds);
        }
        let held = item.filter(|item| form.picks.contains(item));
        if let Some(way) = form.out(held) {
            form.begin(way, grows(modifiers));
            form.drag = Some(Drag::Pull { press });
        } else {
            form.refusal = Some("This has no way out of the shape to pull it. Use the handle".to_owned());
        }
    } else {
        form.drag = Some(Drag::Box { from: press, adds });
    }
}

/// Takes the shape as far as the pointer went. The handle is taken where it stood at the press,
/// so it does not run away from the pointer.
fn pull(form: &mut FormEditor, camera: &Camera, rect: Rect, press: Pos2, at: Pos2, modifiers: Modifiers) {
    let arms = form.arms();
    let faces = !form.picked_faces().is_empty();
    let Some(step) = form.step.as_mut() else { return };
    // The key counts whenever it goes down during the pull.
    let grew = step.grows;
    step.grows |= grows(modifiers) && faces;
    let grew = step.grows != grew;
    let value = match step.way {
        Way::Out { along, .. } => Handle::straight(step.stand.middle, along, camera, rect, press, at),
        Way::Arm(arm) => {
            let Some(handle) = Handle::new(&step.stand, &arms, camera, rect) else { return };
            handle.pulled(arm, press, at)
        }
    };
    if value != step.value || grew {
        form.pull_to(value, false);
    }
}

/// The loop a click at `at` adds, and the cage with it.
fn loop_at(form: &FormEditor, seen: &Seen, at: Pos2) -> Option<(Edit, Cage)> {
    let (edge, t) = seen.edge_at(form, at)?;
    let ends = edge.ends.map(|p| form.cage.point_ids()[p as usize]);
    // In hundredths, and the middle when it is near.
    let t = (f64::from(t) * 100.0).round() / 100.0;
    let t = if (t - 0.5).abs() < 0.04 { 0.5 } else { t.clamp(0.02, 0.98) };
    let edit = Edit::AddLoop { edge: ends, at: Num::round(t)? };
    let after = form.cage.apply(&edit).ok()?;
    Some((edit, after))
}

fn paint_cage(form: &FormEditor, seen: &Seen, painter: &egui::Painter, hover: Option<Item>, dark: bool) {
    let highlight = theme::highlight();
    let images = form.images();
    let level = |item: &Item| {
        if form.picks.contains(item) {
            Some(1.0)
        } else if images.contains(item) {
            Some(0.45)
        } else {
            (hover == Some(*item)).then_some(0.6)
        }
    };
    let cage = &form.cage;
    for (f, face) in cage.faces().iter().enumerate() {
        let id = cage.face_ids()[f];
        let crosses = form.crossing().contains(&id);
        if let Some(level) = level(&Item::Face(id)).or(crosses.then_some(1.0))
            && let Some(corners) = face.iter().map(|p| seen.points[*p as usize]).collect::<Option<Vec<Pos2>>>()
        {
            let highlight = if crosses { theme::error() } else { highlight };
            let level = if seen.front_faces[f] || crosses { level } else { level * 0.3 };
            let mut mesh = egui::Mesh::default();
            for corner in &corners {
                mesh.colored_vertex(*corner, highlight.gamma_multiply(0.38 * level));
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(Shape::mesh(mesh));
            painter.add(Shape::closed_line(corners, Stroke::new(2.5, highlight.gamma_multiply(level))));
        }
    }
    let boxed = form.view != View::Smooth;
    let ink = if dark { theme::scene_ink(true) } else { theme::accent() };
    let faint = |front: bool, color: Color32| if front { color } else { color.gamma_multiply(0.25) };
    for edge in &seen.edges {
        let Some(line) = seen.line(edge.ends) else { continue };
        if let Some(level) = level(&edge.item) {
            painter.line_segment(line, Stroke::new(3.5, faint(edge.front, highlight.gamma_multiply(level))));
        } else if boxed {
            painter.line_segment(line, Stroke::new(1.4, faint(edge.front, ink)));
        }
    }
    let picked = form.picked_points();
    for (p, at) in seen.points.iter().enumerate() {
        let Some(at) = at else { continue };
        let front = seen.front_points[p];
        let own = level(&Item::Point(cage.point_ids()[p]));
        if !boxed && own.is_none() {
            continue;
        }
        let lit = own.or_else(|| picked.contains(&(p as u32)).then_some(1.0));
        let fill = lit.map_or(theme::panel(), |level| highlight.gamma_multiply(level.max(0.6)));
        let size = if own.is_some() { 5.5 } else { 3.5 };
        painter.circle(*at, size, faint(front, fill), Stroke::new(1.4, faint(front, ink)));
    }
}

/// The planes of the mirrors the shape keeps, a little larger than the shape.
fn paint_mirrors(form: &FormEditor, camera: &Camera, rect: Rect, painter: &egui::Painter) {
    let places = || (0..form.cage.points().len()).map(|p| form.place(p as u32));
    let Some(first) = places().next() else { return };
    let (low, high) = places().fold((first, first), |(low, high), p| (low.min(p), high.max(p)));
    let room = (high - low) * 0.08;
    let (low, high) = (low - room, high + room);
    for mirror in form.cage.mirrors() {
        let across = axis_of(mirror.axis()) as usize;
        let (u, v) = ((across + 1) % 3, (across + 2) % 3);
        let corners = [(low[u], low[v]), (high[u], low[v]), (high[u], high[v]), (low[u], high[v])];
        let corners: Option<Vec<Pos2>> = corners
            .into_iter()
            .map(|(a, b)| {
                let mut at = glam::DVec3::ZERO;
                (at[u], at[v]) = (a, b);
                camera.project(at.as_vec3(), rect)
            })
            .collect();
        if let Some(corners) = corners {
            let color = theme::reference_plane();
            let line = Stroke::new(1.0, color.gamma_multiply(0.5));
            painter.add(Shape::convex_polygon(corners, color.gamma_multiply(0.07), line));
        }
    }
}

pub(super) fn axis_of(axis: Axis) -> AxisKind {
    match axis {
        Axis::X => AxisKind::X,
        Axis::Y => AxisKind::Y,
        Axis::Z => AxisKind::Z,
    }
}

/// The new edges of the cage a loop would make.
fn paint_loop(form: &FormEditor, after: &Cage, camera: &Camera, rect: Rect, painter: &egui::Painter) {
    let new = |p: u32| after.point_ids()[p as usize] >= form.cage.next_id();
    let at = |p: u32| {
        let place = after.points()[p as usize].map(|v| v.to_f64() as f32);
        camera.project(place.into(), rect)
    };
    for face in after.faces() {
        for k in 0..4 {
            let (a, b) = (face[k], face[(k + 1) % 4]);
            if a < b
                && new(a)
                && new(b)
                && let (Some(from), Some(to)) = (at(a), at(b))
            {
                painter.line_segment([from, to], Stroke::new(4.0, theme::hud_bg()));
                painter.extend(Shape::dashed_line(&[from, to], Stroke::new(2.5, theme::highlight()), 6.0, 4.0));
            }
        }
    }
}

fn paint_handle(form: &FormEditor, camera: &Camera, rect: Rect, painter: &egui::Painter, hot: Option<Arm>) {
    if at_other_work(form) {
        return;
    }
    let Some(stand) = form.stand() else { return };
    let Some(handle) = Handle::new(&stand, &form.arms(), camera, rect) else { return };
    let chosen = if let Some(Way::Arm(arm)) = form.step.as_ref().map(|step| step.way) { Some(arm) } else { None };
    handle.paint(painter, hot, chosen);
}

/// Whether the hand adds a loop or draws a box, and pulls nothing.
fn at_other_work(form: &FormEditor) -> bool {
    form.tool == FormTool::AddLoop || matches!(form.drag, Some(Drag::Box { .. }))
}

/// The bar's number box while there is a pull: what it does and by how far. Its number counts
/// once the field lets go of it or something else takes the place of the pull, and Escape lets go
/// of it without one.
pub(crate) fn number_box(ui: &mut Ui, form: &mut FormEditor) {
    if at_other_work(form) {
        return;
    }
    let idle = form.drag.is_none();
    let Some(step) = form.step.as_mut() else { return };
    let (caption, unit) = match step.way {
        Way::Arm(arm) => (arm.name(), arm.unit()),
        Way::Out { .. } => ("Pull".to_owned(), " mm"),
    };
    let name = if step.grows { format!("{caption}, adding faces by") } else { format!("{caption} by") };
    let focus = idle && std::mem::take(&mut step.focus);
    let (before, heard) = (step.typed, Heard::default());
    let field = NumberField::new(&mut step.typed).holds("pull").speed(1.0).max_decimals(4).suffix(unit).hears(&heard);
    let field = crate::form_bar::number_box(ui, &caption, focus, |ui| ui.add_enabled(idle, field));
    field.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::DragValue, idle, &name));
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control(name, field.rect);
    let typing = field.has_focus() || focus;
    let (typed, value) = (step.typed, step.value);
    match heard.take() {
        Some(Typing::Number(number)) => form.typed = (number != value).then_some(Typed::Pull(number)),
        Some(Typing::Unread(why)) => form.typed = Some(Typed::Unread(why)),
        Some(Typing::GivenUp) => form.typed = None,
        // The arrow keys and a drag of the field change its number with nothing typed.
        None if typed != before => form.typed = (typed != value).then_some(Typed::Pull(typed)),
        None => {}
    }
    if idle && !field.dragged() && !typing {
        if matches!(form.typed, Some(Typed::Pull(_))) {
            form.take_typed();
            ui.ctx().request_repaint();
        }
        // Text that is no number leaves the pull's own, and the box says why.
        if let Some(step) = form.step.as_mut() {
            step.typed = step.value;
        }
    }
    form.typing |= typing;
}

/// Box, Both and Smooth, over the top of the view.
fn views(ui: &mut Ui, form: &mut FormEditor, rect: Rect) {
    let size = vec2(72.0, 26.0);
    let whole = Rect::from_center_size(
        pos2(rect.center().x, rect.top() + crate::options_bar::HEIGHT + 26.0),
        vec2(size.x * 3.0 + 6.0, size.y + 6.0),
    );
    let round = CornerRadius::same(theme::clear_bench::RADII.pill);
    ui.painter().rect_filled(whole, round, theme::hud_bg());
    for (k, view) in View::ALL.into_iter().enumerate() {
        let min = whole.min + vec2(3.0 + size.x * k as f32, 3.0);
        let area = Rect::from_min_size(min, size);
        let response = ui.interact(area, ui.id().with(("form view", k)), Sense::click());
        let (on, name) = (form.view == view, view.label());
        response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, on, name));
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control(format!("View {name}"), area);
        let ink = if on { theme::on_accent() } else { theme::ink() };
        if on || response.hovered() {
            ui.painter().rect_filled(area, round, if on { theme::accent() } else { theme::hover() });
        }
        ui.painter().text(area.center(), Align2::CENTER_CENTER, name, theme::font_medium(theme::text::LABEL), ink);
        if response.clicked() {
            form.view = view;
        }
    }
}

/// One line on what the hand can do now, or why the last thing was not done.
fn hint(form: &FormEditor, painter: &egui::Painter, rect: Rect, splitting: bool) {
    let grows = form.step.as_ref().is_some_and(|step| step.grows) || form.tool == FormTool::PullOut;
    let faces = !form.picked_faces().is_empty();
    let crosses = match form.crossing() {
        [] => None,
        [_] => Some("The red face folds over itself. Pull it apart before you finish"),
        _ => Some("The red faces pass through each other. Pull them apart before you finish"),
    };
    let wrong = form.refusal.as_deref().or(crosses);
    let text = match (wrong, form.tool, form.drag) {
        (Some(why), ..) => why,
        (_, FormTool::AddLoop, _) if splitting => "Click to add the loop here",
        (_, FormTool::AddLoop, _) => "Point at an edge to add a loop across it. Escape stops",
        (_, _, Some(Drag::Pull { .. })) if grows => "Let go to keep the new faces, Escape to take them back",
        (_, _, Some(Drag::Pull { .. })) if faces => "Hold Alt or Ctrl to add faces. Escape puts it back",
        (_, _, Some(Drag::Pull { .. })) => "Escape puts it back",
        (_, FormTool::PullOut, _) if faces => "Pull the face to add faces behind it",
        (_, FormTool::PullOut, _) => "Pull a face to add faces behind it",
        _ if form.picks.is_empty() => "Drag a point, an edge or a face to pull it. Drag over empty space to pick many",
        _ => "Drag it straight out, or use the handle. Shift-click for more, double-click an edge for its loop",
    };
    // What went wrong has a message's ground and mark, with its words in ink.
    let (fill, ink, mark) = match wrong {
        Some(_) => (theme::error_soft(), theme::ink(), 20.0),
        None => (theme::hud_bg(), theme::muted(), 0.0),
    };
    let galley = painter.layout_no_wrap(text.to_owned(), theme::font(theme::text::LABEL), ink);
    let size = galley.size() + vec2(24.0 + mark, 10.0);
    let bottom = rect.bottom() - crate::viewport::HUD_BAND - 14.0;
    let area = Rect::from_center_size(pos2(rect.center().x, bottom - size.y / 2.0), size);
    painter.rect_filled(area, CornerRadius::same(theme::clear_bench::RADII.pill), fill);
    if wrong.is_some() {
        let at = Rect::from_center_size(pos2(area.left() + 20.0, area.center().y), vec2(14.0, 14.0));
        crate::icons::paint(painter, crate::icons::Icon::Warning, at, theme::error());
    }
    painter.galley(pos2(area.left() + 12.0 + mark, area.center().y - galley.size().y / 2.0), galley, ink);
}

/// How many of each thing is picked, for the panel.
pub(super) fn count(picks: &Picks) -> String {
    let [mut points, mut edges, mut faces] = [0usize; 3];
    for item in picks {
        match item {
            Item::Point(_) => points += 1,
            Item::Edge(_) => edges += 1,
            Item::Face(_) => faces += 1,
        }
    }
    let named = [(points, "point"), (edges, "edge"), (faces, "face")];
    let parts: Vec<String> = named
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, name)| format!("{n} {name}{}", if n == 1 { "" } else { "s" }))
        .collect();
    if parts.is_empty() { "Nothing yet".to_owned() } else { parts.join(", ") }
}
