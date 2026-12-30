//! Application actions and editor sessions.

mod body;
mod editor;
mod hole;
mod profile;
mod selection;

pub use body::BodyAction;
pub use editor::EditorAction;
pub use hole::HoleAction;
pub use profile::ProfileAction;

use crate::document::{Command, Document, FeatureKind, Reference, Selection, SketchPlane};
use crate::file;
use crate::panels::{Layout, Side};
use crate::state::{AppAction, EditorParams, FeatureEditor, LeftSketch, NoteKind, ProfileFeature, SketchSession};
use crate::theme;
use crate::viewport::dimensions::DimensionTarget;
use crate::viewport::render::{DisplayMode, Picked};

use super::Tab;
use super::presentation::docks::center_dock;
use super::workspace::SolidDraftApp;

fn order_sheet_title_edits(actions: &mut Vec<AppAction>) {
    use crate::drawing::DrawingAction;
    use soliddraft_drawing::Command as DrawCommand;

    let Some(change) = actions.iter().position(|action| {
        matches!(
            action,
            AppAction::Drawing(
                DrawingAction::MoveSheet { .. }
                    | DrawingAction::DeleteSheet(_)
                    | DrawingAction::Save(_)
                    | DrawingAction::Export { .. }
            )
        )
    }) else {
        return;
    };
    let deleted: Vec<_> = actions
        .iter()
        .filter_map(|action| match action {
            AppAction::Drawing(DrawingAction::DeleteSheet(sheet)) => Some(*sheet),
            _ => None,
        })
        .collect();
    let title_sheet = |action: &AppAction| match action {
        AppAction::Drawing(DrawingAction::Command(DrawCommand::SetMeta { .. })) => Some(None),
        AppAction::Drawing(DrawingAction::Command(command)) => crate::drawing::title_edit_sheet(command).map(Some),
        _ => None,
    };
    let (edits, rest): (Vec<_>, Vec<_>) =
        actions.split_off(change).into_iter().partition(|action| title_sheet(action).is_some());
    actions.extend(edits);
    actions.retain(|action| title_sheet(action).flatten().is_none_or(|sheet| !deleted.contains(&sheet)));
    actions.extend(rest);
}

/// A form OK closed, with what it takes to open it again as it was.
struct Reopen {
    target: Option<crate::document::FeatureId>,
    params: EditorParams,
    then_feature: Option<ProfileFeature>,
    left_sketch: Option<LeftSketch>,
    /// What the form said before the user did anything in it.
    opened: Option<(EditorParams, bool)>,
}

impl SolidDraftApp {
    pub(super) fn apply_actions(&mut self, ctx: &egui::Context) {
        let mut actions = self.state.take_actions();
        order_sheet_title_edits(&mut actions);
        for action in actions {
            // In the browser a command that needs exact geometry the page has not read yet
            // waits, with the actions after it, until the page has read it.
            #[cfg(target_arch = "wasm32")]
            {
                if let Some(reading) = &mut self.reading {
                    reading.held.push(action);
                    continue;
                }
                if self.needs_exact(&action) && self.unread_body().is_some() {
                    self.reading = Some(super::workspace::Reading { held: vec![action], drawn: false });
                    ctx.request_repaint();
                    continue;
                }
            }
            self.apply_one(ctx, action);
            self.state.doc.check_digests_again();
        }
    }

    /// Applies one action the user asked for, and takes the form it opened as the user finds it.
    pub(super) fn apply_one(&mut self, ctx: &egui::Context, action: AppAction) {
        let answers = matches!(action, AppAction::Leave(_));
        self.apply(ctx, action);
        if let Some(form) = self.state.editor.as_mut() {
            form.settle();
            // Given up for this command only: one that left the form open left its work too.
            form.given_up &= answers;
        }
    }

    /// Whether an action reads the part's exact geometry: checks, exports, sections,
    /// measurements, an open sketch, which snaps to the part's edges, and any command built on
    /// the page rather than in the kernel worker.
    #[cfg(target_arch = "wasm32")]
    fn needs_exact(&self, action: &AppAction) -> bool {
        match action {
            AppAction::DraftCheck
            | AppAction::Export { .. }
            | AppAction::ExportFlatDxf { .. }
            | AppAction::ManufacturingPackage
            | AppAction::ToggleSection
            | AppAction::MeasureEntity
            | AppAction::Editor(EditorAction::ApplySuggestedFilletRadius(_))
            | AppAction::ShowManufacturingInformation => true,
            AppAction::StartSketch
            | AppAction::StartSketchOn(_)
            | AppAction::EditSketch(_)
            | AppAction::UseInSketch
            | AppAction::Hole(HoleAction::OpenPositionSketch) => true,
            AppAction::SketchTool(_) => !self.state.in_sketch(),
            AppAction::Command(command) => !self.state.doc.edits_scalar(command),
            _ => false,
        }
    }

    /// Closes the open editor, restoring the display the editor rolled back.
    pub(super) fn close_editor(&mut self) -> Option<FeatureEditor> {
        if let Some(session) = self.state.sketch.take_if(|s| s.feature == crate::hole_form::INLINE_POSITION_SKETCH_ID) {
            self.state.viewport.camera.orthographic = session.was_orthographic;
            self.state.ribbon_tab = crate::state::RibbonTab::Solid;
        }
        let e = self.state.editor.take()?;
        if e.target.is_some() {
            if self.state.sketch.as_ref().is_none_or(|s| s.restore_rollback.is_none()) {
                // The bar goes back where the user left it, a drag in the editor included.
                self.state.doc.end_rollback_view();
            } else if self.state.doc.rollback != e.saved_rollback {
                // Inside an early sketch's view the bar goes back to that view.
                self.state.doc.rollback = e.saved_rollback;
                let _ = self.state.doc.rebuild();
            }
        }
        Some(e)
    }

    /// Closes the open form without applying it. The sketch that was left for it opens again.
    /// Returns whether a form was open.
    pub(super) fn leave_editor(&mut self) -> bool {
        let Some(editor) = self.close_editor() else { return false };
        if let Some(left) = editor.left_sketch {
            self.reopen_sketch(left);
        }
        true
    }

    /// Opens an editor; an existing feature is shown as the body before it. A form opened in
    /// place of another one takes over the sketch that was left for it.
    pub(super) fn open_editor(&mut self, target: Option<crate::document::FeatureId>, params: EditorParams) {
        let left_sketch = self.close_editor().and_then(|e| e.left_sketch);
        self.state.chat.preview = None;
        let saved = self.state.doc.rollback;
        if let Some(id) = target
            && let Some(i) = self.state.doc.index_of(id)
            && self.state.doc.rollback.is_none_or(|r| r > i)
        {
            // Saving while the editor is open keeps the bar where the user left it.
            self.state.doc.hold_rollback();
            self.state.doc.rollback = Some(i);
            let _ = self.state.doc.rebuild();
        }
        let mut editor = FeatureEditor::new(target, params, saved);
        editor.left_sketch = left_sketch;
        self.state.editor = Some(editor);
        self.state.ribbon_tab = crate::state::RibbonTab::Solid;
    }

    /// Puts back the rollback an early sketch's session set when it opened.
    fn restore_rollback(&mut self, session: &SketchSession) {
        if let Some(rollback) = session.restore_rollback {
            if self.state.editor.as_ref().is_none_or(|e| e.target.is_none()) {
                self.state.doc.end_rollback_view();
            } else {
                self.state.doc.rollback = rollback.filter(|r| *r < self.state.doc.features.len());
                let _ = self.state.doc.rebuild();
            }
        }
    }

    /// Opens the form OK closed again, with the values it had and why they were refused.
    /// The reason shows in the form's message area, not the status bar, and is no
    /// diagnostic: the shape is unsupported, nothing went wrong.
    fn refuse(&mut self, Reopen { target, params, then_feature, left_sketch, opened }: Reopen, why: String) {
        self.open_editor(target, params);
        if let Some(editor) = self.state.editor.as_mut() {
            (editor.opened, editor.opening) = (opened, false);
            editor.then_feature = then_feature;
            editor.left_sketch = left_sketch;
            editor.refuse(why);
        }
    }

    /// Opens a form that was kept with a part's recovery copy, with its work in it.
    pub(super) fn reopen_kept(&mut self, kept: crate::leaving::KeptForm) {
        self.open_editor(kept.target, kept.params);
        if let Some(editor) = self.state.editor.as_mut() {
            editor.merge = kept.merge;
            (editor.opened, editor.opening) = (None, false);
        }
    }

    /// Goes on with what waited for the answer about the open form, or not.
    fn answer_leaving(&mut self, ctx: &egui::Context, answer: crate::leaving::Answer) {
        use crate::leaving::Answer;
        let Some(leaving) = self.state.leaving.take() else { return };
        match answer {
            Answer::Finish => {
                self.dispatch_editor(ctx, EditorAction::Commit);
                if self.state.form_holds_work() {
                    // It could not be finished, and says why. Nothing else happens.
                    return self.forget_opened();
                }
                if let Some(then) = leaving.after_finish() {
                    self.state.push(then);
                }
                return;
            }
            Answer::Without => {
                if let Some(form) = self.state.editor.as_mut() {
                    form.given_up = true;
                }
            }
            Answer::Keep => return self.forget_opened(),
        }
        self.state.push(leaving.then);
    }

    /// Opens the plane picker for a new sketch. `then` starts on the sketch when it closes.
    fn ask_plane(&mut self, then: Option<ProfileFeature>) {
        self.open_editor(None, EditorParams::PickPlane);
        if let Some(editor) = self.state.editor.as_mut() {
            editor.then_feature = then;
        }
        self.state.origin_open = true;
        self.state.ribbon_tab = crate::state::RibbonTab::Sketch;
        self.state.note("Choose an origin plane or click a flat face", NoteKind::Info);
    }

    /// The selected sketch `feature` can be built from. With none, or one another feature
    /// already uses, the feature's panel opens asking for its sketch instead.
    fn sketch_for(&mut self, feature: ProfileFeature) -> Option<crate::document::FeatureId> {
        let selected = self.state.selected_sketch();
        if let Some(id) = selected
            && self.state.doc.consumer_of(id).is_none()
        {
            return Some(id);
        }
        let used = selected.and_then(|id| sketch_in_use(&self.state.doc, id));
        self.open_editor(None, EditorParams::PickSketch(feature));
        if let Some(editor) = self.state.editor.as_mut() {
            editor.error = used;
        }
        self.state.doc.selection = None;
        None
    }

    /// A new extrusion or cut grows along its sketch's normal. Seen straight down that
    /// normal, as the view is left when the sketch closes, its preview is a flat tint
    /// with no depth to judge. The view turns to isometric, where the depth shows, or,
    /// for a sketch whose normal lies near the isometric line of sight, to a view tilted
    /// off its own normal.
    fn show_depth_of(&mut self, sketch: crate::document::FeatureId) {
        use crate::viewport::camera::{Camera, DepthView, StandardView};
        let Some(plane) = self.state.doc.feature(sketch).and_then(|f| f.plane) else { return };
        let v = |p: soliddraft_kernel_api::Vec3| glam::Vec3::new(p.x as f32, p.y as f32, p.z as f32);
        let camera = &mut self.state.viewport.camera;
        match Camera::depth_view(camera.heading(), v(plane.normal), v(plane.x_dir)) {
            Some(DepthView::Isometric) => camera.set_view(StandardView::Isometric),
            Some(DepthView::Oblique(from)) => camera.look_from("Oblique", from),
            None => {}
        }
    }

    /// Closes the open sketch and selects it, so a feature started next takes it.
    fn close_sketch(&mut self) -> Option<SketchSession> {
        let session = self.state.sketch.take()?;
        self.restore_rollback(&session);
        self.state.viewport.camera.orthographic = session.was_orthographic;
        self.state.ribbon_tab = crate::state::RibbonTab::Solid;
        self.state.doc.selection = Some(Selection::Feature(session.feature));
        Some(session)
    }

    /// Starts a feature that is built from a sketch. An open sketch closes first and the
    /// feature starts on it; Cancel on the feature's form opens the sketch again.
    fn start_from_sketch(&mut self, action: ProfileAction) {
        if self.state.in_sketch() && crate::commands::no_profile(&self.state).is_some() {
            return;
        }
        let camera = self.state.viewport.camera.clone();
        let left = self.close_sketch().map(|session| LeftSketch { session, camera });
        self.dispatch_profile(action);
        if let (Some(left), Some(editor)) = (left, self.state.editor.as_mut()) {
            editor.left_sketch = Some(left);
        }
    }

    /// Opens the sketch that was left for a form again: the same tool, view and half-drawn shape.
    pub(super) fn reopen_sketch(&mut self, left: LeftSketch) {
        let LeftSketch { mut session, camera } = left;
        self.open_sketch(session.feature);
        let Some(opened) = self.state.sketch.take() else { return };
        session.plane = opened.plane;
        session.was_orthographic = opened.was_orthographic;
        session.restore_rollback = opened.restore_rollback;
        self.state.sketch = Some(session);
        self.state.viewport.camera = camera;
        self.sync_sketch_session();
    }

    pub(super) fn open_sketch(&mut self, id: crate::document::FeatureId) {
        self.close_editor();
        let Some(f) = self.state.doc.feature(id) else { return };
        let (Some(plane), Some(sk)) = (f.plane, f.sketch()) else {
            self.state.note("The sketch plane could not be resolved; repair it first", NoteKind::Error);
            return;
        };
        let was_orthographic = self.state.viewport.camera.orthographic;
        let mut session = SketchSession::new(id, plane, sk.sketch.clone(), was_orthographic);
        // An early sketch opens on the part as it was then, as a feature's editor does:
        // later features are rolled back until the sketch closes.
        if let Some(index) = self.state.doc.index_of(id)
            && index + 1 < self.state.doc.features.len()
            && self.state.doc.rollback.is_none_or(|r| r > index + 1)
        {
            session.restore_rollback = Some(self.state.doc.rollback);
            // Saving while the sketch is open keeps the bar where the user left it.
            self.state.doc.hold_rollback();
            self.state.doc.rollback = Some(index + 1);
            let _ = self.state.doc.rebuild();
        }
        self.state.sketch = Some(session);
        self.state.doc.selection = Some(Selection::Feature(id));
        self.state.ribbon_tab = crate::state::RibbonTab::Sketch;
        self.state.viewport.camera.orthographic = true;
        self.state.viewport.camera.look_along(glam::Vec3::new(
            plane.normal.x as f32,
            plane.normal.y as f32,
            plane.normal.z as f32,
        ));
        self.state.viewport.camera.fit_framed(self.fit_bounds());
    }

    /// What "zoom to fit" frames: the body, the open sketch, or with nothing
    /// built yet a 200 mm workspace around the sketch origin.
    pub(super) fn fit_bounds(&self) -> Option<(glam::Vec3, glam::Vec3)> {
        let mut acc = crate::scan::document_bounds(&self.state.doc);
        if let Some(s) = &self.state.sketch {
            let f = crate::sketcher::Frame {
                plane: s.plane,
                camera: &self.state.viewport.camera,
                rect: self.state.viewport.rect,
            };
            let (lo, hi) = s
                .sketch
                .bounds()
                .unwrap_or((crate::sketch::P2::new(-100.0, -100.0), crate::sketch::P2::new(100.0, 100.0)));
            let corners = [
                f.world(lo),
                f.world(hi),
                f.world(crate::sketch::P2::new(lo.u, hi.v)),
                f.world(crate::sketch::P2::new(hi.u, lo.v)),
            ];
            for c in corners {
                acc = Some(match acc {
                    Some((a, b)) => (a.min(c), b.max(c)),
                    None => (c, c),
                });
            }
        }
        acc
    }

    /// Shows or hides `bodies`. A display state keeps its own hidden bodies, and changing it is
    /// one change of the part, so one undo takes it back whole. Without one each body's own view
    /// choice decides. Show clears both: a body the base view hides stays hidden under every
    /// display state until its own choice shows it again.
    fn set_bodies_visible(&mut self, bodies: &[(u32, bool)]) {
        let shown = |doc: &crate::document::Document, key| crate::tree_visibility::body_shown_at(doc, key);
        let state = self.state.doc.display_state().cloned();
        let in_state = state.is_some();
        if let Some(mut display) = state {
            let before = display.view.hidden.clone();
            for (key, show) in bodies {
                if *show {
                    display.view.hidden.remove(key);
                } else {
                    display.view.hidden.insert(*key);
                }
            }
            if display.view.hidden != before {
                let mut states = self.state.doc.display_states().clone();
                let result = states.put(display).and_then(|_| self.state.doc.change_display_states(states));
                if let Err(error) = result {
                    self.state.note(error, NoteKind::Error);
                }
            }
        }
        for &(key, show) in bodies {
            // A display state hides a body itself, and only lets one show that the view shows.
            if (show || !in_state) && shown(&self.state.doc, key) != show {
                self.state.doc.set_view_choice(crate::document::ViewItem::Body(key), Some(show));
            }
        }
    }

    /// Applies one action, unless it would leave behind what the open form holds: then the user
    /// is asked first.
    pub(super) fn apply(&mut self, ctx: &egui::Context, action: AppAction) {
        if !crate::leaving::asks(&mut self.state, &action) {
            self.run(ctx, action);
        }
    }

    fn run(&mut self, ctx: &egui::Context, action: AppAction) {
        match action {
            AppAction::Leave(answer) => self.answer_leaving(ctx, answer),
            AppAction::ShowPart(instance) => self.open_parts.show(instance, &mut self.state, &mut self.dock),
            AppAction::NewPartTab => self.open_parts.open_new_part(&mut self.state, &mut self.dock),
            AppAction::ShowOpened => self.show_waiting(),
            AppAction::Command(mut cmd) => {
                // An edge a tool picked and then did not use stays out of the part.
                if let Command::EditSketch { sketch, .. } = &mut cmd {
                    sketch.drop_unused_attachments();
                }
                if let Command::EditSketch { id, sketch } = &cmd
                    && *id == crate::hole_form::INLINE_POSITION_SKETCH_ID
                {
                    if let Some(editor) = self.state.editor.as_mut()
                        && let EditorParams::Hole(h) = &mut editor.params
                    {
                        h.position_sketch = Some(sketch.clone());
                        h.sync_points_from_sketch();
                        editor.refresh(&self.state.doc);
                    }
                    return;
                }
                if let Some(drag) = self.state.drag_preview.take() {
                    drag.cancel(&mut self.state.doc);
                }
                // A sketch edit from the sketcher must not close the editor state.
                let is_sketch_edit = matches!(cmd, Command::EditSketch { .. });
                match self.state.doc.apply_interactive(cmd) {
                    Ok(Some(id)) => {
                        self.state.doc.selection = Some(Selection::Feature(id));
                        self.state.note("Feature added", NoteKind::Ok);
                    }
                    Ok(None) => {
                        if !is_sketch_edit {
                            if self.state.doc.proof_pending() {
                                self.state.note("Edit requested", NoteKind::Info);
                            } else {
                                self.state.note("Rebuilt", NoteKind::Ok);
                            }
                        }
                    }
                    Err(e) => self.state.note(e, NoteKind::Error),
                }
                self.sync_sketch_session();
            }
            AppAction::Undo if self.state.drawing.is_active() => {
                self.apply(ctx, AppAction::Drawing(crate::drawing::DrawingAction::Undo));
            }
            AppAction::Redo if self.state.drawing.is_active() => {
                self.apply(ctx, AppAction::Drawing(crate::drawing::DrawingAction::Redo));
            }
            AppAction::Undo if self.state.assembly.is_active() => {
                self.apply(ctx, AppAction::Assembly(crate::assembly::AssemblyAction::Undo));
            }
            AppAction::Redo if self.state.assembly.is_active() => {
                self.apply(ctx, AppAction::Assembly(crate::assembly::AssemblyAction::Redo));
            }
            AppAction::Drawing(a) => crate::drawing::apply(&mut self.state, &mut self.dock, ctx, a),
            // The open assembly gives way to these: one that would lose something is asked about.
            AppAction::Assembly(
                a @ (crate::assembly::AssemblyAction::New | crate::assembly::AssemblyAction::FromPart),
            ) if crate::top_bar::ask_before_closing(
                &mut self.state,
                crate::top_bar::CloseTarget::Assembly,
                crate::top_bar::After::Run(Box::new(AppAction::Assembly(a.clone()))),
            ) => {}
            AppAction::BringUpToDate(shown) => crate::behind::bring(&mut self.state, shown),
            AppAction::UpdateByItself(shown) => crate::behind::bring_by_itself(&mut self.state, shown),
            AppAction::WriteOver(shown) => crate::behind::write_over(&mut self.state, shown),
            AppAction::BringPartForward(id) => self.open_parts.bring_forward(id, &mut self.state),
            AppAction::SavePart(id) => {
                self.open_parts.bring_forward(id, &mut self.state);
                self.apply(ctx, AppAction::Save);
            }
            AppAction::OpenSubassembly(shown, path) => crate::behind::open_subassembly(&mut self.state, shown, &path),
            AppAction::UndoUpdate(shown) => crate::behind::undo_update(&mut self.state, shown),
            AppAction::CloseNotice(shown) => crate::behind::close(&mut self.state, shown),
            AppAction::Assembly(crate::assembly::AssemblyAction::FromPart) => {
                // The assembly references the part's file, so the part is saved first.
                if self.state.doc.dirty || self.state.doc.path.is_none() {
                    self.apply(ctx, AppAction::Save);
                }
                crate::assembly::apply(&mut self.state, &mut self.dock, crate::assembly::AssemblyAction::FromPart);
            }
            AppAction::Assembly(crate::assembly::AssemblyAction::EditPartInContext(path)) => {
                use crate::assembly::{AssemblyAction, ComponentPart};
                let path = path.or_else(|| self.state.assembly.session.as_ref().and_then(crate::assembly::edit_target));
                let Some(path) = path else {
                    return self.state.note("Select a component to edit its part in context", NoteKind::Info);
                };
                // What an earlier request still waited for goes with it.
                (self.state.assembly.entering, self.state.assembly.sketch_on) = (None, None);
                self.apply(ctx, AppAction::OpenComponentPart(path.clone()));
                match crate::assembly::component_part(&self.state, &path) {
                    Ok(ComponentPart::Current) => {
                        if let Err(e) = crate::in_context::enter(&mut self.state, &path) {
                            self.state.note(e, NoteKind::Error);
                            self.apply(ctx, AppAction::Assembly(AssemblyAction::Show));
                        }
                    }
                    // The page opens the part's bytes a frame or more later.
                    Ok(_) if cfg!(target_arch = "wasm32") => self.state.assembly.entering = Some(path),
                    // It did not open, with the reason said.
                    _ => {}
                }
            }
            AppAction::Assembly(crate::assembly::AssemblyAction::Sketch) => {
                let Some((path, face)) = crate::assembly::flat_face(&self.state) else {
                    return self.state.note("Click a flat face of a part first", NoteKind::Info);
                };
                let edit = crate::assembly::AssemblyAction::EditPartInContext(Some(path.clone()));
                self.apply(ctx, AppAction::Assembly(edit));
                // Refused, with the reason said: no sketch waits for the part.
                let assembly = &mut self.state.assembly;
                let edited = assembly.in_context.as_ref().map(|c| &c.path).or(assembly.entering.as_ref());
                assembly.sketch_on = (edited == Some(&path)).then_some((path, face));
            }
            #[cfg(not(target_arch = "wasm32"))]
            AppAction::Assembly(crate::assembly::AssemblyAction::Files(
                crate::assembly_files::FilesAction::ExportStep,
            )) => crate::step_assembly::export_in_window(ctx, &mut self.state),
            AppAction::Assembly(a) => crate::assembly::apply(&mut self.state, &mut self.dock, a),
            AppAction::OpenComponentPart(path) => {
                use crate::assembly::{AssemblyAction, ComponentPart};
                // A part that already waits in a tab comes forward as it is. One the tab in front
                // holds stays there, though another tab holds it too.
                if let Some(id) = crate::assembly::component_document(&self.state, &path)
                    && id != self.state.doc.model().id()
                {
                    self.open_parts.bring_forward(id, &mut self.state);
                }
                match crate::assembly::component_part(&self.state, &path) {
                    Ok(ComponentPart::Current) => self.apply(ctx, AppAction::Assembly(AssemblyAction::ShowPart)),
                    #[cfg(not(target_arch = "wasm32"))]
                    Ok(ComponentPart::File(path)) => {
                        let opened =
                            file::open_in_window(&path, self.state.doc.kernel().clone(), Some(self.state.doc.model()));
                        if opened.is_ok() {
                            self.apply(ctx, AppAction::Assembly(AssemblyAction::ShowPart));
                        }
                        self.opened(opened);
                    }
                    Ok(ComponentPart::Held(name, bytes)) => {
                        self.apply(ctx, AppAction::Assembly(AssemblyAction::ShowPart));
                        self.open_bytes(&name, &bytes);
                    }
                    Err(why) => self.state.note(why, NoteKind::Info),
                }
            }
            AppAction::CancelBuild => {
                if let Some(drag) = self.state.drag_preview.take() {
                    drag.cancel(&mut self.state.doc);
                }
                match self.state.doc.cancel_build() {
                    Ok(()) => self.state.note("Cancelled the change still building", NoteKind::Info),
                    Err(e) => {
                        // Nothing was cancelled, so the build goes on and Cancel stays
                        // offered; the page must not keep saying Cancelling.
                        self.state.cancelling = false;
                        self.state.note(e, NoteKind::Error)
                    }
                }
                self.sync_sketch_session();
            }
            AppAction::Undo if self.state.form().is_some() => {
                if !self.state.form().is_some_and(crate::form::FormEditor::undo) {
                    self.state.note("Nothing to undo in the shape. Cancel leaves the part as it was", NoteKind::Info);
                }
            }
            AppAction::Redo if self.state.form().is_some() => {
                if let Some(form) = self.state.form() {
                    form.redo();
                }
            }
            AppAction::Undo => {
                if let Some(s) = self.state.sketch.as_mut()
                    && let Some(drag) = s.trim_drag.as_mut()
                {
                    if drag.extend.is_some() {
                        s.sketch = drag.before.clone();
                    } else if let Some(cut) = drag.checkpoints.pop() {
                        cut.restore(&mut s.sketch);
                    }
                    return;
                }
                if let Some(drag) = self.state.drag_preview.take() {
                    drag.cancel(&mut self.state.doc);
                }
                // An open form was begun last, so it is all that is taken back. The step before
                // it can be a stroke of the sketch it was started from, which nobody sees go.
                if self.leave_editor() {
                    return;
                }
                match self.state.doc.undo_interactive() {
                    Ok(l) => self.state.note(format!("Undid {l}"), NoteKind::Info),
                    Err(e) => self.state.note(e, NoteKind::Error),
                }
                self.sync_sketch_session();
            }
            AppAction::Redo => {
                if let Some(s) = self.state.sketch.as_mut()
                    && s.trim_drag.is_some()
                {
                    s.say("Finish or cancel the trim drag before redoing");
                    return;
                }
                if let Some(drag) = self.state.drag_preview.take() {
                    drag.cancel(&mut self.state.doc);
                }
                self.leave_editor();
                match self.state.doc.redo_interactive() {
                    Ok(l) => self.state.note(format!("Redid {l}"), NoteKind::Info),
                    Err(e) => self.state.note(e, NoteKind::Error),
                }
                self.sync_sketch_session();
            }
            AppAction::StartSketch => {
                if self.state.in_sketch() {
                    return;
                }
                let plane = match self.state.doc.selection {
                    // A suppressed or rolled-back plane has nothing to draw on, so it falls
                    // through to the plane picker.
                    Some(selection @ Selection::Feature(id)) if self.state.doc.selection_plane(selection).is_some() => {
                        Some(SketchPlane::Feature { feature: id, offset: 0.0 })
                    }
                    Some(Selection::Face(f)) => self.state.doc.face_ref(f).map(|face| SketchPlane::Face { face }),
                    Some(Selection::Reference(Reference::Plane(plane))) => {
                        Some(SketchPlane::Reference { plane, offset: 0.0 })
                    }
                    // Editing in context, a face of another component picked in the view.
                    None => match crate::in_context::picked_plane(&mut self.state) {
                        Some(Ok(plane)) => Some(plane),
                        Some(Err(why)) => return self.state.note(why, NoteKind::Error),
                        None => None,
                    },
                    _ => None,
                };
                match plane {
                    Some(plane) => self.apply(ctx, AppAction::StartSketchOn(plane)),
                    // A feature waiting for its sketch keeps waiting through the new picker,
                    // as when a sketch tool is chosen before the plane.
                    None => {
                        let then = self.state.editor.as_ref().and_then(FeatureEditor::feature_after_sketch);
                        self.ask_plane(then);
                    }
                }
            }
            AppAction::NewSketchFor(feature) => {
                if !self.state.in_sketch() {
                    self.ask_plane(Some(feature));
                }
            }
            AppAction::StartSketchOn(plane) => {
                let closed = self.close_editor();
                let tool = closed.as_ref().and_then(|editor| editor.pending_sketch_tool);
                let then = closed.as_ref().and_then(FeatureEditor::feature_after_sketch);
                match self.state.doc.apply(Command::AddSketch { plane }) {
                    Ok(Some(id)) => {
                        self.open_sketch(id);
                        if let Some(session) = &mut self.state.sketch {
                            if let Some(tool) = tool {
                                session.set_tool(tool);
                            }
                            if let Some(feature) = then {
                                session.then_feature = Some(feature);
                                session.say(format!(
                                    "Draw the profile, then exit the sketch to continue the {}",
                                    feature.title()
                                ));
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        if let Some(left) = closed.and_then(|editor| editor.left_sketch) {
                            self.reopen_sketch(left);
                        }
                        self.state.note(e, NoteKind::Error);
                    }
                }
            }
            AppAction::EditSketch(id) => {
                if self.state.sketch.as_ref().is_some_and(|s| s.feature == id) {
                    return;
                }
                self.apply(ctx, AppAction::ExitSketch);
                self.open_sketch(id);
            }
            AppAction::ExitSketch => {
                if self.state.sketch.as_ref().is_some_and(|s| s.feature == crate::hole_form::INLINE_POSITION_SKETCH_ID)
                {
                    self.dispatch_hole(HoleAction::ClosePositionSketch);
                    return;
                }
                let Some(session) = self.close_sketch() else { return };
                let id = session.feature;
                let empty = self.state.doc.feature(id).and_then(|f| f.sketch()).is_some_and(|s| s.sketch.is_empty());
                if empty && self.state.doc.consumer_of(id).is_none() {
                    // An empty new sketch leaves nothing behind.
                    let _ = self.state.doc.apply(Command::DeleteFeature(id));
                    self.state.doc.selection = None;
                    // The feature it was drawn for asks for a sketch again.
                    if let Some(feature) = session.then_feature {
                        self.open_editor(None, EditorParams::PickSketch(feature));
                    }
                    return;
                }
                if let Some(feature) = session.then_feature {
                    self.apply(ctx, feature.start());
                }
            }
            AppAction::Profile(action) => self.start_from_sketch(action),
            AppAction::Body(action) => self.dispatch_body(action),
            AppAction::Hole(action) => self.dispatch_hole(action),
            AppAction::Editor(action) => self.dispatch_editor(ctx, action),
            AppAction::ExportRender => crate::renders::open(&mut self.state),
            AppAction::GiveFeedback => {
                #[cfg(target_arch = "wasm32")]
                crate::web::open_feedback();
            }
            AppAction::DragDimension(step) => self.state.drag_dimension(step),
            AppAction::EditDimension(target) => match target {
                DimensionTarget::Feature(id) => self.dispatch_editor(ctx, EditorAction::EditFeature(id)),
                DimensionTarget::Sketch { sketch, constraint } => {
                    let measured = self
                        .state
                        .doc
                        .feature(sketch)
                        .and_then(|f| f.sketch())
                        .is_some_and(|s| s.sketch.constraint(constraint).is_some_and(|c| c.is_reference()));
                    if measured {
                        return self.state.note("A measured dimension: change a driving one", NoteKind::Info);
                    }
                    self.apply(ctx, AppAction::EditSketch(sketch));
                    if crate::sketch_values::links(self.state.doc.model(), sketch).contains_key(&constraint) {
                        if let Some(s) = self.state.sketch.as_mut() {
                            s.selection = vec![crate::state::SketchSel::Constraint(constraint)];
                        }
                        crate::sketch_values::open(&mut self.state);
                        return;
                    }
                    // The sketch opens with the value editor on the dimension, as a
                    // double-click on it inside the sketch does.
                    if let Some(s) = self.state.sketch.as_mut().filter(|s| s.feature == sketch)
                        && let Some(value) = s.sketch.constraint(constraint).and_then(|c| c.value())
                    {
                        s.dim_edit = Some(crate::state::DimEdit::new(constraint, value));
                    } else if let Some(s) = self.state.sketch.as_mut().filter(|s| s.feature == sketch)
                        && s.sketch.constraint(constraint).is_some_and(|c| c.is_reference())
                    {
                        s.selection = vec![crate::state::SketchSel::Constraint(constraint)];
                        s.say("Reference dimensions are read-only; change to driving to edit");
                    }
                }
            },
            AppAction::Dimension(action) => self.state.dimension(action),
            AppAction::Select(sel) => self.select(ctx, sel),
            AppAction::MeasureEntity => {
                self.state.measure.toggle();
                if let Some(drawing) = self.state.drawing.session.as_mut().filter(|_| self.state.measure.open) {
                    drawing.set_tool(crate::drawing::DrawingTool::Select);
                }
            }
            AppAction::ShowManufacturingInformation => {
                self.state.show_pane(crate::panels::Pane::Pmi);
                self.state.pmi.open = crate::pmi::panel::pane_open(&self.state);
            }
            AppAction::ManufacturingPackage => {
                let name = format!("{}.step", self.state.doc.name);
                let Some(path) = crate::platform::save_path("Drawing and files", "STEP", "step", &name) else {
                    return;
                };
                match crate::pmi::ribbon_package(&mut self.state, &path) {
                    Ok(text) => self.state.note(text, NoteKind::Info),
                    Err(error) => self.state.note(error, NoteKind::Error),
                }
            }
            AppAction::ToggleSection => self.state.section.toggle(&self.state.doc),
            AppAction::ShowMaterial => {
                self.state.doc.selection = Some(Selection::Body);
                self.state.options_details = true;
            }
            AppAction::ShowMaterialLibrary => {
                self.state.material_dialog = Some(crate::material_dialog::Dialog::new(&self.state.doc, None));
            }
            AppAction::ShowBodyMaterial => {
                let body = self.state.doc.active_body;
                self.state.material_dialog = Some(crate::material_dialog::Dialog::new(&self.state.doc, Some(body)));
            }
            AppAction::ShowPartAppearance => {
                self.state.appearance_editor =
                    Some((self.state.doc.instance(), soliddraft_model::AppearanceTarget::Part));
            }
            AppAction::ShowBodyAppearance => {
                let target = soliddraft_model::AppearanceTarget::Body { body: self.state.doc.active_body };
                self.state.appearance_editor = Some((self.state.doc.instance(), target));
            }
            AppAction::ShowAppearance => {
                if !matches!(self.state.doc.selection, Some(Selection::Face(_))) {
                    self.state.doc.selection = Some(Selection::Body);
                }
                self.state.options_details = true;
            }
            AppAction::MeasureMassProperties => {
                let Some((selected, feature)) = crate::measure::mass::target(&self.state.doc) else {
                    self.state.note("The part has no body to measure yet", NoteKind::Error);
                    return;
                };
                // The answer goes to the properties of what is selected, so they have to show.
                if crate::feature_panel::shown(&self.state) {
                    self.state.note("Finish or cancel the open feature to see the mass properties", NoteKind::Error);
                    return;
                }
                self.state.doc.selection = Some(selected);
                if !self.state.options_details {
                    self.state.show_pane(crate::panels::Pane::Props);
                }
                if let Err(message) = self.state.mass.ask(&self.state.doc, feature, ctx) {
                    self.state.note(message, NoteKind::Error);
                }
            }
            AppAction::FinishSpline => {
                let mut actions = Vec::new();
                if let Some(s) = self.state.sketch.as_mut() {
                    crate::sketcher::finish_spline(s, &mut actions);
                }
                for action in actions {
                    self.apply(ctx, action);
                }
            }
            AppAction::SketchTool(tool) => {
                if !self.state.in_sketch() && crate::commands::Context::of(&self.state).part() {
                    self.apply(ctx, AppAction::StartSketch);
                    if let Some(editor) = &mut self.state.editor
                        && matches!(editor.params, EditorParams::PickPlane)
                    {
                        editor.pending_sketch_tool = Some(tool);
                    }
                }
                if let Some(s) = self.state.sketch.as_mut() {
                    s.set_tool(tool);
                }
            }
            AppAction::UseInSketch => {
                let flat = match self.state.doc.selection {
                    Some(Selection::Face(face)) => self.state.doc.face_ref(face).map(|r| (face, r)),
                    _ => None,
                };
                // An edge or a curved face waits for a plane, then for its pick with
                // Convert entities armed.
                let Some((face, r)) = flat else {
                    return self.apply(ctx, AppAction::SketchTool(crate::state::Tool::Convert));
                };
                let plane = SketchPlane::Face { face: r };
                self.apply(ctx, AppAction::StartSketchOn(plane));
                let Some(s) = self.state.sketch.as_mut() else { return };
                s.set_tool(crate::state::Tool::Convert);
                let edit = crate::sketch_links::pick(&mut self.state, Selection::Face(face));
                if let Some(s) = self.state.sketch.as_mut() {
                    s.set_tool(crate::state::Tool::Select);
                }
                if let Some(edit) = edit {
                    self.apply(ctx, edit);
                }
            }
            AppAction::UnlinkSketchCurves => {
                if let Some(edit) = crate::sketch_links::unlink(&mut self.state) {
                    self.apply(ctx, edit);
                }
            }
            AppAction::SketchEscape => {
                if let Some(s) = self.state.sketch.as_mut() {
                    if s.tool != crate::state::Tool::Select {
                        s.set_tool(crate::state::Tool::Select);
                    } else {
                        s.selection.clear();
                    }
                }
            }
            AppAction::SketchRelations(open) => {
                if let Some(s) = self.state.sketch.as_mut() {
                    s.relations_open = open;
                    if open {
                        self.state.ribbon_tab = crate::state::RibbonTab::Sketch;
                    }
                }
            }
            AppAction::SketchShading(show) => {
                if let Some(s) = self.state.sketch.as_mut() {
                    s.show_regions = show;
                }
            }
            AppAction::SketchDimensions(show) => {
                if let Some(s) = self.state.sketch.as_mut() {
                    s.show_dimensions = show;
                    if !show {
                        s.selection.retain(|sel| {
                            !matches!(sel, crate::state::SketchSel::Constraint(id)
                            if s.sketch.constraint(*id).is_some_and(|c| c.is_dimension()))
                        });
                        if matches!(s.drag, Some(crate::state::SketchDrag::Label { .. })) {
                            s.drag = None;
                        }
                        s.dim_edit = None;
                    }
                }
            }
            AppAction::SketchGridSnap(on) => {
                if let Some(s) = self.state.sketch.as_mut() {
                    s.grid_snap = on;
                }
            }
            AppAction::SketchDiagnostics(open) => {
                if let Some(s) = self.state.sketch.as_mut() {
                    if open {
                        s.set_tool(crate::state::Tool::Select);
                        s.selection.clear();
                        s.diagnostics = Some(crate::sketch_diagnostics::Inspection::new(&s.sketch));
                        self.state.ribbon_tab = crate::state::RibbonTab::Sketch;
                        self.state.show_properties();
                    } else {
                        s.diagnostics = None;
                    }
                }
            }
            AppAction::CheckSketchFeature => {
                self.apply(ctx, AppAction::SketchDiagnostics(true));
                if let Some(report) = self.state.sketch.as_mut().and_then(|s| s.diagnostics.as_mut()) {
                    report.usage = crate::sketch_diagnostics::Usage::Boss;
                }
            }
            AppAction::LocateSketchDiagnostic => {
                let bounds = self.state.sketch.as_ref().and_then(|s| {
                    let issue = crate::sketch_diagnostics::selected(s)?;
                    let frame = crate::sketcher::Frame {
                        plane: s.plane,
                        camera: &self.state.viewport.camera,
                        rect: self.state.viewport.rect,
                    };
                    let owners = issue
                        .relation
                        .into_iter()
                        .flat_map(|_| issue.entities.iter())
                        .filter_map(|id| s.sketch.entity(*id))
                        .flat_map(|e| e.polyline(8));
                    let mut points =
                        issue.locations.iter().copied().chain(owners).map(|p| frame.world(p)).filter(|p| p.is_finite());
                    let first = points.next()?;
                    Some(points.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p))))
                });
                if let Some((lo, hi)) =
                    bounds.filter(|(lo, hi)| (*lo + *hi).is_finite() && (*hi - *lo).length().is_finite())
                {
                    self.state.viewport.camera.fit_framed(Some((lo, hi)));
                } else if let Some(s) = self.state.sketch.as_mut() {
                    s.say("Fault coordinates cannot be displayed at this scale");
                }
            }
            AppAction::ToggleConstruction => {
                if let Some(s) = self.state.sketch.as_mut() {
                    let ids = s.selected_entities();
                    if ids.is_empty() {
                        s.say("Select entities to toggle construction");
                        return;
                    }
                    let all = ids.iter().all(|e| s.sketch.entity(*e).is_some_and(|e| e.construction));
                    for id in ids {
                        if let Some(e) = s.sketch.entity_mut(id) {
                            e.construction = !all;
                        }
                    }
                    crate::sketch::solve::solve(&mut s.sketch, None, true);
                    let cmd = Command::EditSketch { id: s.feature, sketch: s.sketch.clone() };
                    self.apply(ctx, AppAction::Command(cmd));
                }
            }
            AppAction::SketchSelectAll => {
                if let Some(s) = self.state.sketch.as_mut() {
                    s.select_all();
                }
            }
            AppAction::Flatten => crate::sheet_metal::view::toggle(&mut self.state),
            AppAction::JoinUndo(depth) => self.state.doc.group_undo(depth, "Edit sketch".into()),
            AppAction::DeleteSelection => {
                if let Some(s) = self.state.sketch.as_mut() {
                    if s.tool.spline_mode().is_some() && !s.pending.is_empty() {
                        s.pending.pop();
                        s.snaps.clear();
                        return;
                    }
                    if s.selection.is_empty() {
                        return;
                    }
                    for sel in s.selection.clone() {
                        match sel {
                            crate::state::SketchSel::Entity(e) => s.sketch.remove_entity(e),
                            crate::state::SketchSel::Constraint(c) => s.sketch.remove_constraint(c),
                            // A point drawn as such goes. The end of a line stays with its line.
                            crate::state::SketchSel::Point(p) => {
                                let kind = s.sketch.entity(p.entity).map(|e| &e.kind);
                                if matches!(kind, Some(crate::sketch::EntityKind::Point { .. })) {
                                    s.sketch.remove_entity(p.entity);
                                }
                            }
                        }
                    }
                    s.selection.clear();
                    crate::sketch::solve::solve(&mut s.sketch, None, true);
                    let cmd = Command::EditSketch { id: s.feature, sketch: s.sketch.clone() };
                    self.apply(ctx, AppAction::Command(cmd));
                } else if self.state.editor.is_none()
                    && let Some(id) = self.state.selected_feature()
                {
                    self.apply(ctx, AppAction::Command(Command::DeleteFeature(id)));
                }
            }
            AppAction::RenameSelected => {
                if !self.state.in_sketch()
                    && self.state.doc.selection == Some(Selection::Body)
                    && self.state.doc.display_body().is_some()
                {
                    crate::tree::rename_body(&mut self.state);
                } else if let Some(id) = self.state.selected_feature()
                    && let Some(f) = self.state.doc.feature(id)
                {
                    self.state.rename = Some(crate::state::Rename { feature: id, text: f.name.clone(), focus: true });
                    // The name is typed in its tree row, so the tree comes forward.
                    if !self.state.pane_shown(crate::panels::Pane::Tree) {
                        self.state.show_pane(crate::panels::Pane::Tree);
                    }
                }
            }
            AppAction::SetView(v) => self.state.active_viewport_mut().camera.set_view(v),
            AppAction::NormalTo => {
                let normal = match (&self.state.sketch, self.state.doc.selection) {
                    (Some(s), _) => Some(s.plane.normal),
                    (None, Some(Selection::Face(f))) => self.state.doc.face_plane(f).map(|p| p.normal),
                    (None, selection) => selection
                        .and_then(|selection| self.state.doc.selection_plane(selection))
                        .or_else(|| self.state.doc.feature(self.state.selected_sketch()?)?.plane)
                        .map(|p| p.normal),
                };
                match normal {
                    Some(n) => {
                        self.state.viewport.camera.look_along(glam::Vec3::new(n.x as f32, n.y as f32, n.z as f32))
                    }
                    None => self.state.note("Select a planar face, a plane or a sketch first", NoteKind::Info),
                }
            }
            AppAction::ZoomFit => {
                let bounds = self.fit_bounds();
                self.state.viewport.camera.fit_framed(bounds);
            }
            AppAction::SetDisplay(d) => {
                if let Err(error) = self.state.set_display_mode(d) {
                    self.state.note(error, NoteKind::Error);
                }
            }
            AppAction::SetCurrentView(view) => self.state.set_current_view(view),
            AppAction::SetPreset(p) => {
                let viewport = self.state.active_viewport_mut();
                // Realistic leaves edges off; switching to or from it moves the shaded
                // modes along; a wireframe and hidden edges stay as they are.
                if p.shows_edges() != viewport.preset.shows_edges()
                    && !matches!(viewport.display, DisplayMode::Wireframe | DisplayMode::HiddenEdges)
                {
                    viewport.display = if p.shows_edges() { DisplayMode::ShadedWithEdges } else { DisplayMode::Shaded };
                }
                viewport.preset = p;
            }
            AppAction::SetBodyVisible(show) => self.set_bodies_visible(&[(self.state.doc.active_body, show)]),
            AppAction::IsolateBody => {
                let kept = self.state.doc.active_body;
                let bodies: Vec<_> =
                    self.state.doc.display_bodies().into_iter().map(|(key, _)| (key, key == kept)).collect();
                self.set_bodies_visible(&bodies);
            }
            AppAction::SetShown(item, show) => self.state.doc.set_view_choice(item, Some(show)),
            AppAction::ShowAllBodies => {
                let doc = &self.state.doc;
                let hidden = doc.display_state().map(|state| state.view.hidden.clone()).unwrap_or_default();
                let bodies: Vec<_> =
                    doc.display_bodies().into_iter().map(|(key, _)| key).chain(hidden).map(|key| (key, true)).collect();
                self.set_bodies_visible(&bodies);
            }
            AppAction::SetReferenceDisplay(display) => {
                let _ = self.state.set_reference_display(display);
            }
            AppAction::SketchRelationSet(kinds) => {
                if let Some(sketch) = self.state.sketch.as_mut() {
                    let action = crate::sketcher::add_relations(sketch, &kinds);
                    self.apply(ctx, action);
                }
            }
            AppAction::SetScene(scene) => {
                self.state.viewport.scene = Some(scene);
                if let Some(session) = self.state.assembly.session.as_mut() {
                    session.viewport.scene = Some(scene);
                }
                let saved = self.state.change_saved_appearance(ctx, Some(scene), |appearance| {
                    appearance.background = theme::Background::Scene;
                });
                if let Err(e) = saved {
                    self.state.note(format!("Scene changed, but could not be saved: {e}"), NoteKind::Error);
                }
            }
            AppAction::SetTheme(mode) => {
                let saved = self.state.change_saved_appearance(ctx, None, |appearance| {
                    appearance.selected = theme::Selection::BuiltIn(theme::BuiltIn::for_mode(mode));
                });
                if let Err(e) = saved {
                    self.state.note(format!("Appearance not saved: {e}"), NoteKind::Error);
                }
            }
            AppAction::ToggleProjection => {
                let camera = &mut self.state.active_viewport_mut().camera;
                camera.orthographic = !camera.orthographic;
            }
            AppAction::PreviewProposal(id) => {
                self.leave_editor();
                self.state.preview_proposal(&id);
            }
            AppAction::ApplyProposal(id) => {
                self.leave_editor();
                self.state.apply_proposal(&id);
            }
            AppAction::UndoProposal(id) => {
                self.leave_editor();
                self.state.undo_proposal(&id);
                self.sync_sketch_session();
            }
            AppAction::DiscardProposal(id) => self.state.discard_proposal(&id),
            AppAction::FocusChat => self.state.command_line.open_session(),
            AppAction::ToggleSession => self.state.command_line.toggle_session(),
            AppAction::SendChat => self.state.send_chat(),
            AppAction::StopChat => self.state.stop_chat(),
            AppAction::Ask(text) => {
                self.state.command_line.open_session();
                self.state.chat.draft = text;
                self.state.send_chat();
            }
            AppAction::ToggleAutoApply => self.state.toggle_auto_apply(),
            AppAction::Values(action) => crate::values_tab::apply(&mut self.state, action),
            AppAction::SketchValues(crate::sketch_values::Action::Open) => crate::sketch_values::open(&mut self.state),
            AppAction::SketchValues(crate::sketch_values::Action::Cancel) => {
                crate::sketch_values::cancel(&mut self.state)
            }
            AppAction::SketchValues(crate::sketch_values::Action::Apply { unlink }) => {
                if crate::sketch_values::apply(&mut self.state, unlink) {
                    self.sync_sketch_session();
                }
            }
            AppAction::ShowProviderSettings => {
                // The panel lies over the window's lower half.
                self.state.command_line.close_session();
                self.open_preferences().open_page(crate::preferences::AI);
            }
            AppAction::RunScript => crate::script::choose(&mut self.state),
            AppAction::PartScript => self.state.script.panel.open = !self.state.script.panel.open,
            AppAction::StandardPart => self.state.generators.panel.show(),
            AppAction::SaveAsScript => crate::script::panel::save_as_script(&mut self.state),
            AppAction::NewPart => {
                self.state.start = None;
                self.state.drawing_after_open = false;
                self.state.chat.preview = None;
                self.state.import_dialog = None;
                self.state.scan = Default::default();
                self.open_parts.new_part(&mut self.state, &mut self.dock);
            }
            AppAction::ImportStep(path) => {
                // In the browser the file arrives as an upload, frames after the request.
                self.state.step_upload = path.is_none() && cfg!(target_arch = "wasm32");
                let path = path.or_else(|| crate::platform::open_path("Import STEP", "STEP", &["step", "stp"]));
                if let Some(path) = path {
                    #[cfg(not(target_arch = "wasm32"))]
                    crate::import::start_step_open(ctx, &mut self.state, path, false);
                    #[cfg(target_arch = "wasm32")]
                    match crate::import::Preview::read(&self.state.doc, &path) {
                        Ok(preview) => self.state.import_dialog = Some(preview),
                        Err(message) => crate::import::report::refused(
                            &mut self.state,
                            &path,
                            soliddraft_kernel_api::ImportFormat::Step,
                            message,
                        ),
                    }
                }
            }
            AppAction::ImportIges(path) => {
                if self.state.in_sketch() || self.state.doc.proof_pending() {
                    return;
                }
                let path = path.or_else(|| crate::platform::open_path("Import IGES", "IGES", &["iges", "igs"]));
                if let Some(path) = path {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        self.state.step_open = None;
                    }
                    match crate::import::Preview::read_source(
                        &self.state.doc,
                        &path,
                        soliddraft_kernel_api::ImportFormat::Iges,
                    ) {
                        Ok(preview) => self.state.import_dialog = Some(preview),
                        Err(message) => crate::import::report::refused(
                            &mut self.state,
                            &path,
                            soliddraft_kernel_api::ImportFormat::Iges,
                            message,
                        ),
                    }
                }
            }
            AppAction::ShowImportReport => self.state.import_report = true,
            AppAction::ShowScan => {
                if crate::scan::part_active(&self.state) {
                    self.state.scan.open = true;
                }
            }
            AppAction::FitScan => crate::scan::start_fit(&mut self.state),
            AppAction::ImportScan(path) => {
                if !crate::scan::can_import(&self.state) {
                    return;
                }
                let path =
                    path.or_else(|| crate::platform::open_path("Import scan reference", "STL or OBJ", &["stl", "obj"]));
                if let Some(path) = path {
                    let result = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|bytes| {
                        crate::scan::review(
                            &mut self.state,
                            path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                            bytes,
                        )
                    });
                    if let Err(e) = result {
                        self.state.note(e, NoteKind::Error);
                    }
                }
            }
            AppAction::ImportMesh(path) => {
                if self.state.in_sketch() || self.state.doc.proof_pending() {
                    return;
                }
                let path =
                    path.or_else(|| crate::platform::open_path("Import mesh solid", "STL or OBJ", &["stl", "obj"]));
                if let Some(path) = path {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        self.state.step_open = None;
                    }
                    match crate::import::Preview::read_source(
                        &self.state.doc,
                        &path,
                        soliddraft_kernel_api::ImportFormat::Mesh,
                    ) {
                        Ok(preview) => self.state.import_dialog = Some(preview),
                        Err(message) => crate::import::report::refused(
                            &mut self.state,
                            &path,
                            soliddraft_kernel_api::ImportFormat::Mesh,
                            message,
                        ),
                    }
                }
            }
            AppAction::ReplaceImport { feature, path } => {
                if self.state.in_sketch() || self.state.doc.proof_pending() {
                    return;
                }
                let Some(FeatureKind::ImportStep(import)) = self.state.doc.feature(feature).map(|f| &f.kind) else {
                    return;
                };
                let format = import.format;
                let extensions: &[&str] = match format {
                    soliddraft_kernel_api::ImportFormat::Step => &["step", "stp"],
                    soliddraft_kernel_api::ImportFormat::Iges => &["iges", "igs"],
                    soliddraft_kernel_api::ImportFormat::Mesh => &["stl", "obj"],
                };
                let path =
                    path.or_else(|| crate::platform::open_path("Replace imported file", format.label(), extensions));
                if let Some(path) = path {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        self.state.step_open = None;
                    }
                    match crate::import::Preview::read_source(&self.state.doc, &path, format)
                        .and_then(|preview| preview.replacing(&self.state.doc, feature))
                    {
                        Ok(preview) => self.state.import_dialog = Some(preview),
                        Err(message) => self.state.note(message, NoteKind::Error),
                    }
                }
            }
            AppAction::MakeExact(feature) => {
                if !self.state.in_sketch() && !self.state.doc.proof_pending() {
                    crate::import::make_exact(ctx, &mut self.state, feature);
                }
            }
            AppAction::ImportScene(path) => {
                let path = path.or_else(|| {
                    crate::platform::open_path(
                        "Import scene",
                        "OpenUSD, glTF, URDF, OBJ and STL",
                        crate::scene_import::EXTENSIONS,
                    )
                });
                let Some(path) = path else { return };
                #[cfg(not(target_arch = "wasm32"))]
                crate::step_assembly::import_scene(ctx, &mut self.state, path);
                #[cfg(target_arch = "wasm32")]
                let _ = path;
            }
            AppAction::Open(path) => {
                let path = path
                    .or_else(|| crate::platform::open_document("Open", "SolidDraft documents", &file::OPEN_EXTENSIONS));
                // The browser's upload arrives later; on the desktop nothing was chosen.
                let Some(path) = path else { return };
                match soliddraft_document::DocKind::of_path(&path) {
                    Some(soliddraft_document::DocKind::Drawing) => {
                        self.apply(ctx, AppAction::Drawing(crate::drawing::DrawingAction::OpenFile(path)));
                    }
                    Some(soliddraft_document::DocKind::Assembly) => {
                        self.apply(ctx, AppAction::Assembly(crate::assembly::AssemblyAction::Open(path)));
                    }
                    // A STEP file shows at once: a part in the empty part, an assembly as
                    // one. A part with work in it is not added to without a review.
                    None if crate::step_assembly::is_step(&path) => {
                        crate::drawing::show_part_tab(&mut self.dock);
                        self.state.drawing.active = false;
                        self.state.assembly.active = false;
                        #[cfg(not(target_arch = "wasm32"))]
                        crate::import::start_step_open(ctx, &mut self.state, path, true);
                        #[cfg(target_arch = "wasm32")]
                        self.apply(ctx, AppAction::ImportStep(Some(path)));
                    }
                    _ => {
                        self.show_part_workspace();
                        self.open_parts.bring_file_forward(&path, &mut self.state);
                        self.open_part_file(&path);
                    }
                }
            }
            AppAction::LoadModel(path) => self.open_part_file(&path),
            AppAction::NewDrawing => {
                if self.state.doc.display_body().is_some() {
                    self.apply(ctx, AppAction::Drawing(crate::drawing::DrawingAction::MakeDrawing));
                    return;
                }
                // A drawing shows a part: ask for one, and start the drawing once it opens.
                self.state.drawing_after_open = true;
                let parts = [file::EXTENSION, file::LEGACY_EXTENSION];
                match crate::platform::open_path("Open the part to draw", "SolidDraft part", &parts) {
                    Some(path) => self.apply(ctx, AppAction::Open(Some(path))),
                    // The browser's upload arrives later; on the desktop nothing was chosen.
                    None => self.state.drawing_after_open = cfg!(target_arch = "wasm32"),
                }
            }
            AppAction::OpenBytes { name, bytes } => self.open_bytes(&name, &bytes),
            AppAction::ShowStartPage => {
                let ctx = ctx.clone();
                self.state.start = Some(crate::start_page::StartPage::new(&self.state, move || ctx.request_repaint()));
            }
            AppAction::Save => match self.state.doc.path.clone() {
                Some(p) => self.apply(ctx, AppAction::SaveAs(Some(p))),
                // A part of an assembly that is in no file yet gets its file with the
                // assembly's: one folder is asked for, once.
                None if !cfg!(target_arch = "wasm32")
                    && crate::assembly::members::open_part_is_unsaved(&self.state) =>
                {
                    self.apply(ctx, AppAction::Assembly(crate::assembly::AssemblyAction::SaveAs));
                    // That wrote the part as it was last saved in the assembly.
                    if let Some(path) = self.state.doc.path.clone().filter(|_| self.state.doc.dirty) {
                        self.apply(ctx, AppAction::SaveAs(Some(path)));
                    }
                }
                None => self.apply(ctx, AppAction::SaveAs(None)),
            },
            AppAction::SaveAs(path) => {
                let path = path.or_else(|| {
                    let name = format!("{}.{}", self.state.doc.file_name(), file::EXTENSION);
                    crate::platform::save_path("Save part", "SolidDraft part", file::EXTENSION, &name)
                });
                let Some(path) = path else { return };
                let path = file::with_extension(&path);
                let thumbnail = self.thumbnail();
                let saved = if self.state.assembly.in_context.is_some() {
                    // Editing in context: the part, then the assemblies that show it.
                    crate::in_context::save(&mut self.state, &path, thumbnail.as_deref())
                } else {
                    let extras = file::Extras { thumbnail: thumbnail.as_deref(), ..Default::default() };
                    self.state.save_part(&path, &extras).map(|warning| {
                        self.state.remember_revision();
                        self.state.recent = file::recent();
                        match warning {
                            Some(w) => (format!("Saved {} · {w}", path.display()), NoteKind::Error),
                            None => (format!("Saved {}", path.display()), NoteKind::Ok),
                        }
                    })
                };
                match saved {
                    Ok((text, kind)) => {
                        #[cfg(target_arch = "wasm32")]
                        {
                            let id = self.state.doc.model().id();
                            let key = crate::documents_browser::key(id, soliddraft_document::DocKind::Part);
                            if crate::in_context::screen_shows_part_alone(&self.state) {
                                self.picture_for_recent(ctx, key);
                            } else if let Some(png) = &thumbnail {
                                // The screen holds the dimmed assembly too: the part's own
                                // picture goes to the recent list instead.
                                crate::documents_browser::set_thumbnail(&key, png);
                            }
                        }
                        self.state.note(text, kind);
                    }
                    Err(e) => self.state.note(e, NoteKind::Error),
                }
            }
            AppAction::Precision => crate::precision::toggle(&mut self.state, ctx),
            AppAction::DraftCheck => crate::plastic::check::toggle(&mut self.state),
            AppAction::ExportFlatDxf { path } => {
                let path = path.or_else(|| {
                    let name = format!("{}-flat.dxf", self.state.doc.name);
                    crate::platform::save_path("Export flat DXF", "DXF", "dxf", &name)
                });
                let Some(path) = path else { return };
                let written = crate::sheet_metal::tools::flat_dxf(&self.state).and_then(|(bytes, size)| {
                    crate::platform::write_export(&path, vec![(path.clone(), bytes)]).map(|()| size)
                });
                match written {
                    Ok(size) => {
                        let text = crate::sheet_metal::tools::size_text(size);
                        self.state.note(format!("Exported {} · {text}", path.display()), NoteKind::Ok);
                    }
                    Err(e) => {
                        self.state.note(format!("Export: {}", crate::geometry_message::for_user(&e)), NoteKind::Error)
                    }
                }
            }
            AppAction::Export { format, path } => {
                let path = path.or_else(|| {
                    let name = format!("{}.{}", self.state.doc.name, format.extension());
                    let title = format!("Export {}", format.name());
                    crate::platform::save_path(&title, format.name(), format.extension(), &name)
                });
                let Some(path) = path else { return };
                if crate::print_check::is_mesh(format) {
                    crate::print_check::start(&mut self.state, format, path, ctx);
                    return;
                }
                #[cfg(not(target_arch = "wasm32"))]
                crate::step_assembly::export_part_in_window(ctx, &mut self.state, format, path);
                #[cfg(target_arch = "wasm32")]
                {
                    let written = self.state.export_part(format).and_then(|out| {
                        let mut files = Vec::new();
                        out.write_with(&path, |file, bytes| {
                            files.push((file.to_owned(), bytes.to_vec()));
                            Ok(())
                        })?;
                        crate::platform::write_export(&path, files).map(|()| out.report)
                    });
                    crate::step_assembly::part_export_note(&mut self.state, &path, written);
                }
            }
            AppAction::ClearRecent => {
                file::forget_all();
                #[cfg(target_arch = "wasm32")]
                crate::documents_browser::forget_recent();
                self.state.recent.clear();
                if let Some(page) = self.state.start.as_mut() {
                    page.docs = Some(Vec::new());
                }
            }
            AppAction::ResetLayout => {
                let drawing_open = self.dock.find_tab(&Tab::Drawing).is_some();
                let assembly_open = self.dock.find_tab(&Tab::Assembly).is_some();
                self.dock = center_dock();
                if drawing_open {
                    self.dock.push_to_focused_leaf(Tab::Drawing);
                }
                if assembly_open {
                    self.dock.push_to_focused_leaf(Tab::Assembly);
                }
                self.state.layout = Layout::default();
                self.state.assembly.tree_hidden = false;
                self.state.drawing.tree_hidden = false;
                self.state.command_line.settings.session_height = crate::command_line::SESSION_DEFAULT_HEIGHT;
                // Forget the sizes egui kept, so the defaults apply again.
                ctx.data_mut(|d| {
                    for side in Side::ALL {
                        d.remove::<egui::PanelState>(side.panel_id());
                    }
                    d.remove::<egui::PanelState>(crate::command_line::session_id());
                });
            }
            AppAction::TogglePanel(_) => {
                let shown = self.state.tree_shown();
                self.state.show_tree(!shown);
            }
            AppAction::ShowFileLocations(kind) => {
                self.state.locations_dialog = Some(crate::locations::LocationsDialog::new(kind));
            }
            AppAction::ShowPreferences => {
                self.open_preferences();
            }
            AppAction::ShowMouseButtons => {
                self.apply(ctx, AppAction::ShowPreferences);
                if let Some(preferences) = self.preferences.as_mut() {
                    preferences.page = crate::preferences::MOUSE;
                }
            }
            AppAction::ShowShortcuts => self.state.show_shortcuts = true,
            AppAction::TogglePalette => crate::palette::toggle(&mut self.state),
            AppAction::ToggleShortcutMenu => crate::shortcut_menu::toggle(ctx, &mut self.state),
            AppAction::ShowAbout => self.state.show_about = true,
            AppAction::ShowRecovery => {
                if let Some(r) = self.state.recovery.as_mut() {
                    r.show = true;
                    r.asked = true;
                }
                #[cfg(target_arch = "wasm32")]
                crate::journal_browser::show();
            }
            // One drawing is open at a time: one with unsaved changes is asked about before it goes.
            AppAction::RestoreRecovery(file)
                if self.state.recovery.as_ref().is_some_and(|r| r.offers_drawing(&file))
                    && crate::top_bar::ask_before_closing(
                        &mut self.state,
                        crate::top_bar::CloseTarget::Drawing,
                        crate::top_bar::After::Run(Box::new(AppAction::RestoreRecovery(file.clone()))),
                    ) => {}
            AppAction::RestoreRecovery(file) => {
                self.restore(&file);
                self.close_recovery_when_done();
            }
            AppAction::DiscardRecovery(file) => {
                if let Some(Err(e)) = self.state.recovery.as_mut().map(|r| r.discard(&file)) {
                    self.state.note(e, NoteKind::Error);
                }
                self.close_recovery_when_done();
            }
            AppAction::ExportCrashJournal(source) => {
                if let Some(path) = crate::platform::save_path(
                    "Save crash report journal",
                    "Command journal",
                    "jsonl",
                    "crash-report.jsonl",
                ) {
                    match soliddraft_document::journal::export(&source, &path) {
                        Ok(()) => self.state.note(
                            "Crash report journal saved with personal paths replaced. Review it before sharing.",
                            NoteKind::Ok,
                        ),
                        Err(e) => self.state.note(format!("Cannot save crash report journal: {e}"), NoteKind::Error),
                    }
                }
            }
            AppAction::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        }
    }

    /// The Preferences window, opened if it was not.
    fn open_preferences(&mut self) -> &mut crate::preferences::Preferences {
        self.preferences.get_or_insert_with(|| {
            crate::preferences::Preferences::new(
                &self.state.navigation,
                self.state.viewport.references,
                self.state.viewport.grid_style,
            )
            .with_appearance(self.state.saved_appearance.clone())
            .with_shortcuts(&self.state.shortcuts)
            .with_autosave(self.state.autosave_policy())
        })
    }

    /// After the document changed under an open sketch (undo, redo, a command),
    /// the session takes the document's copy so both agree.
    pub(super) fn sync_sketch_session(&mut self) {
        let Some(s) = self.state.sketch.as_mut() else { return };
        if s.feature == crate::hole_form::INLINE_POSITION_SKETCH_ID {
            return;
        }
        s.cancel_trim();
        if s.corner_first.take().is_some() {
            s.selection.clear();
        }
        match self.state.doc.feature(s.feature).and_then(|f| f.sketch()) {
            Some(sk) => {
                if sk.sketch != s.sketch {
                    s.link_values = None;
                    s.text_edit = None;
                    if !s.trim_bounds.is_empty() {
                        s.trim_bounds.clear();
                        s.selection.clear();
                        s.preview = None;
                    }
                    s.sketch = sk.sketch.clone();
                    s.selection.retain(|sel| match sel {
                        crate::state::SketchSel::Entity(e) => s.sketch.entity(*e).is_some(),
                        crate::state::SketchSel::Point(p) => s.sketch.point(*p).is_some(),
                        crate::state::SketchSel::Constraint(c) => s.sketch.constraint(*c).is_some(),
                    });
                }
                if let Some(plane) = self.state.doc.feature(s.feature).and_then(|f| f.plane) {
                    s.plane = plane;
                }
            }
            None => {
                // The sketch is gone (undone past its creation).
                if let Some(session) = self.state.sketch.take() {
                    self.restore_rollback(&session);
                }
                self.state.ribbon_tab = crate::state::RibbonTab::Solid;
            }
        }
    }
}

/// Maps an id-buffer pick to the document entity it stands for.
pub(super) fn selection_of(doc: &Document, picked: Picked) -> Option<Selection> {
    crate::viewport::pick::selection(doc, picked)
}

/// Why sketch `id` cannot start another feature: the feature that already uses it.
pub(crate) fn sketch_in_use(doc: &Document, id: crate::document::FeatureId) -> Option<String> {
    let user = doc.feature(doc.consumer_of(id)?)?;
    let sketch = doc.feature(id).map_or("The sketch", |f| f.name.as_str());
    Some(format!("{sketch} is already used by {}; pick another sketch or draw a new one", user.name))
}
