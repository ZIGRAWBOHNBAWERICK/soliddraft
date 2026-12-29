//! The 3D viewport: camera input, picking, overlays (heads-up toolbar, view
//! cube, origin axes, plane names, grid readout, hover label) and the hand-off to the wgpu
//! renderer.

mod annotation_drag;
pub mod assembly;
mod assembly_lines;
pub mod camera;
pub mod dimensions;
pub mod environment;
pub mod gpu_preview;
pub mod grid;
pub mod look;
mod navigation_bar;
pub mod offscreen;
pub mod pick;
pub mod planes;
pub mod render;
pub mod scenes;
pub mod threads;

use crate::dimension_edit::DimensionAction;
use crate::document::{AxisKind, DisplayMesh, Document, FeatureId, Reference, Selection};
use crate::icons::{self, Icon};
use crate::navigation::{Action, Motion, NavContext, NavigationSettings, Outcome, Routed, Router, ZoomAnchor};
use crate::settings::ReferenceDisplay;
use crate::sketch::Sketch;
use crate::state::{AppAction, SketchSession};
use crate::theme;
use crate::tree_visibility::Visible;
use camera::{Camera, StandardView};
use egui::{Align2, Color32, CornerRadius, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};
use glam::Vec3;
use grid::{GridFrame, GridPlane, GridStyle, Spacing};
use look::Preset;
use planes::ReferenceScene;
use render::{DisplayMode, FrameInput, PickSample, PickView, Picked, ViewportCallback};
use soliddraft_kernel_api::{BodyId, Plane};
use std::sync::{Arc, Mutex};

/// The reference geometry a viewport click can take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReferencePicks {
    pub planes: bool,
    pub axes: bool,
    pub origin: bool,
}

impl Default for ReferencePicks {
    fn default() -> Self {
        Self { planes: true, axes: true, origin: true }
    }
}

impl ReferencePicks {
    fn permits(self, reference: &Reference) -> bool {
        match reference {
            Reference::Plane(_) => self.planes,
            Reference::Axis(_) => self.axes,
            Reference::Origin => self.origin,
        }
    }
}

/// Entity kinds a free viewport click can select.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PickFilter {
    pub faces: bool,
    /// Edges include their vertices.
    pub edges: bool,
    pub bodies: bool,
}

impl Default for PickFilter {
    fn default() -> Self {
        Self { faces: true, edges: true, bodies: true }
    }
}

impl PickFilter {
    fn permits(self, picked: Picked) -> bool {
        match picked {
            Picked::Face(_) => self.faces || self.bodies,
            Picked::Edge(_) | Picked::Vertex(_) => self.edges || self.bodies,
        }
    }

    pub fn selection(self, selected: Option<Selection>) -> Option<Selection> {
        match selected? {
            selected @ Selection::Face(_) if self.faces => Some(selected),
            selected @ (Selection::Edge(_) | Selection::Vertex(_)) if self.edges => Some(selected),
            Selection::Face(_) | Selection::Edge(_) | Selection::Vertex(_) | Selection::Body => {
                self.bodies.then_some(Selection::Body)
            }
            selected => Some(selected),
        }
    }
}

#[derive(Default)]
pub struct ViewportEvents {
    /// A primary click happened; the payload is what was under the cursor.
    pub clicked: Option<Option<Picked>>,
    /// The viewport response when a right-click is free to open a menu.
    pub context_response: Option<egui::Response>,
    /// The model under a secondary click, independent of primary-click gestures.
    pub secondary_clicked: Option<Option<Picked>>,
    /// With a secondary click on no model: the origin plane or plane feature under it.
    pub secondary_plane: Option<Selection>,
    /// Where a secondary click resolved, including one that waited for a readback.
    pub context_position: Option<Pos2>,
    /// Whether Shift was held at that secondary click, which asks for the ring.
    pub context_ring: bool,
    /// Where the primary click met the model, in the same frame as `clicked`.
    pub clicked_point: Option<Vec3>,
    /// With a click on no model: the reference it found.
    pub clicked_reference: Option<Reference>,
    /// A primary click on a curve of a shown sketch outside sketch editing.
    pub clicked_sketch: Option<FeatureId>,
    pub set_view: Option<StandardView>,
    pub fit: bool,
    pub set_display: Option<DisplayMode>,
    pub toggle_projection: bool,
    /// A click or a drag of the main button ended in the view, whatever it did.
    pub worked: bool,
    /// Actions the sketcher raised.
    pub actions: Vec<AppAction>,
    /// For an assembly: the id-buffer texel under the cursor, from the last readback.
    pub hover_texel: Option<[u32; 2]>,
    /// For an assembly: a primary click happened, with the texel under the cursor.
    pub clicked_texel: Option<Option<[u32; 2]>>,
    /// For an assembly: the texel under a secondary click, when `context_position` is set.
    pub context_texel: Option<[u32; 2]>,
}

/// The sides of a plane's outline in the view.
fn sides(corners: &[Pos2; 4]) -> impl Iterator<Item = (Pos2, Pos2)> + '_ {
    (0..4).map(|i| (corners[i], corners[(i + 1) % 4]))
}

fn on_outline(corners: &[Pos2; 4], at: Pos2) -> bool {
    sides(corners).any(|(a, b)| {
        let d = b - a;
        let t = ((at - a).dot(d) / d.length_sq().max(1e-6)).clamp(0.0, 1.0);
        at.distance(a + d * t) < 6.0
    })
}

fn inside_outline(corners: &[Pos2; 4], at: Pos2) -> bool {
    let turns = || sides(corners).map(|(a, b)| (b - a).rot90().dot(at - a));
    turns().all(|turn| turn > 0.0) || turns().all(|turn| turn < 0.0)
}

/// The part meshes version an assembly frame hands the renderer: none, so the part's
/// are uploaded again when its tab comes back.
const NO_PART: u64 = u64::MAX - 1;

/// What the viewport draws besides the document this frame.
pub struct Overlay<'a> {
    pub pick_filter: PickFilter,
    pub reference_picks: ReferencePicks,
    pub dimensions_on_geometry: bool,
    /// Material a feature adds or removes, with whether it removes.
    pub ghost: Option<(Arc<DisplayMesh>, bool)>,
    /// A body drawn in place of the document's while a feature is previewed.
    pub preview: Option<Arc<DisplayMesh>>,
    /// What stands around the shape being worked on, dimmed: the rest of an assembly while a
    /// part is edited in its context, and the part's own bodies behind a freeform shape.
    pub context: Vec<Arc<DisplayMesh>>,
    /// The open sketch, which takes the pointer.
    pub sketch: Option<&'a mut SketchSession>,
    /// The freeform shape being pulled, which takes the pointer too.
    pub form: Option<&'a mut crate::form::FormEditor>,
    /// Closed sketches to show quietly on their planes, with their features.
    pub passive_sketches: Vec<(FeatureId, Plane, &'a Sketch)>,
    /// The feature value being typed at its dimension.
    pub dimension_edit: Option<&'a mut crate::dimension_edit::DimensionEdit>,
    /// Which of the part's items show.
    pub visible: Visible,
    /// An open Fillet or Chamfer, whose preview the viewport names and marks.
    pub rounding: Option<RoundingOverlay<'a>>,
    /// What explains the open form's preview: copy numbers, a draft's neutral plane and
    /// pull, an extrusion's depth arrow.
    pub guides: Option<crate::document::PreviewGuides>,
    /// An open Hole form without its face: the hole's diameter and blind depth, drawn at
    /// the pointer over a planar face.
    pub hole_ghost: Option<(f64, Option<f64>)>,
    /// The part's manufacturing information to draw beside its faces.
    pub pmi: Option<crate::pmi::overlay::PmiOverlay>,
    /// The part's meshes in the draft check's colours, while that is open.
    pub coloured: Option<crate::plastic::check::ColouredMeshes>,
}

/// What an open Fillet or Chamfer adds to the viewport: a label naming its size and
/// picks, and the picked edges themselves while no rounded body stands for them.
pub struct RoundingOverlay<'a> {
    /// "Fillet preview" or "Chamfer preview": the label's accessible name.
    pub title: &'static str,
    /// The command's icon, beside the label.
    pub icon: Icon,
    /// What the label reads, such as "R 5 mm · 2 edges".
    pub text: String,
    /// Whether a rounded body is shown in place of the part.
    pub shown: bool,
    /// The picked edges on the body being rounded.
    pub edges: &'a [Vec<Vec3>],
}

impl<'a> RoundingOverlay<'a> {
    /// The overlay of an open editor, when it is a Fillet, Chamfer, Edge flange or Thread holding
    /// an edge.
    pub fn of(editor: &'a crate::state::FeatureEditor) -> Option<Self> {
        use crate::state::EditorParams;
        let (title, icon, size) = match &editor.params {
            EditorParams::Fillet(f) => {
                ("Fillet preview", Icon::Fillet, format!("R {} mm", crate::document::fmt_mm(f.radius)))
            }
            EditorParams::Chamfer(c) => {
                ("Chamfer preview", Icon::Chamfer, format!("{} mm", crate::document::fmt_mm(c.distance)))
            }
            EditorParams::EdgeFlange(f) => (
                "Edge flange preview",
                Icon::EdgeFlange,
                format!("{} mm · {}°", crate::document::fmt_mm(f.length), crate::document::fmt_mm(f.angle_deg)),
            ),
            EditorParams::Thread(t) => ("Thread preview", Icon::Thread, t.thread.designation()),
            _ => return None,
        };
        let count = editor.edges().len();
        if count == 0 {
            return None;
        }
        let shown = editor.preview.result.is_some();
        let edges = format!("{count} edge{}", if count == 1 { "" } else { "s" });
        let text = if shown { format!("{size} · {edges}") } else { format!("No preview · {edges}") };
        Some(Self { title, icon, text, shown, edges: &editor.marks })
    }
}

#[derive(Clone, Copy)]
struct ContextPick {
    at: Pos2,
    /// Shift as it was at the click: the readback can land after it is let go.
    ring: bool,
    rect: Rect,
    view: PickView,
    revision: Option<render::PickRevision>,
}

pub struct ViewportState {
    pub camera: Camera,
    pub display: DisplayMode,
    pub section_active: bool,
    pub(crate) section_plane: Option<soliddraft_kernel_api::Plane>,
    /// The section shown is a display-only cap, which nothing in it may be picked from.
    pub(crate) section_unpickable: bool,
    pub preset: Preset,
    pub lighting: crate::graphics::Lighting,
    pub(crate) graphics: crate::graphics::Graphics,
    pub(crate) graphics_tier: look::Tier,
    pub(crate) frame_ms: f32,
    still_view: Option<(PickView, f64)>,
    pub(crate) appearance: Arc<theme::Appearance>,
    /// The last named background chosen in the view bar.
    pub scene: Option<scenes::Scene>,
    pub(crate) context_menus: bool,
    context_pick: Option<ContextPick>,
    /// A press in an assembly's view that asks what is under it until the pointer moves away.
    pub(crate) press_pick: Option<Pos2>,
    /// The last frame of an assembly had a component under the pointer.
    pub(crate) on_something: bool,
    /// What the viewport shows of the part's reference geometry without being asked.
    pub references: ReferenceDisplay,
    /// How the grid looks, as the user chose.
    pub grid_style: GridStyle,
    pub hover: Option<Picked>,
    /// The last frame drawn asked for the pick under the pointer, which reads the id
    /// buffer back from the GPU.
    pub picking: bool,
    /// The reference under the pointer, when no model is.
    pub hover_reference: Option<Reference>,
    /// The shown sketch whose curve is under the pointer, outside sketch editing.
    pub hover_sketch: Option<FeatureId>,
    pub hover_point: Option<Vec3>,
    /// Where the pointer is over an assembly's view, while it can pick there.
    pub pointer: Option<Pos2>,
    pub rect: Rect,
    /// The dimensions a selected body showed last frame.
    pub dimensions: Vec<dimensions::ShownDimension>,
    /// The manufacturing information callouts drawn last frame.
    pub pmi_callouts: Vec<crate::pmi::overlay::ShownCallout>,
    annotation_drag: Option<annotation_drag::AnnotationDrag>,
    /// Turns the pointer, the wheel and held keys into camera moves, by the user's preset.
    pub router: Router,
    /// Two fingers have moved the view. Until all of them let go, none pulls, draws or picks.
    fingers: bool,
    pick: Arc<Mutex<PickSample>>,
    cube_hover: Option<StandardView>,
    navigation_bar: navigation_bar::NavigationBar,
    /// The height the options bar covers at the viewport's top while it floats there.
    /// The view cube sits below it.
    pub top_inset: f32,
    /// Shows feature dimensions without selecting the body.
    pub all_dimensions: bool,
    /// The feature a double-click chose: while it stays selected, the viewport shows its
    /// own dimensions and its sketch's, and no others.
    pub dimensions_of: Option<FeatureId>,
    /// A depth arrow drag: where the pointer pressed and the depth then.
    arrow_drag: Option<(Pos2, f32)>,
    /// The thread marks drawn last, with the part, display and revision they were made
    /// for.
    threads: Option<(ThreadsKey, Option<Arc<DisplayMesh>>)>,
    /// The body's triangles round the pointer, which hide shown sketches behind it.
    over: crate::sketcher::part::Over,
}

/// What thread marks are made for: the part, its display version and its revision.
type ThreadsKey = (soliddraft_document::DocumentId, u64, u64);

impl Default for ViewportState {
    fn default() -> Self {
        Self {
            camera: Camera::default(),
            display: DisplayMode::default(),
            section_active: false,
            section_plane: None,
            section_unpickable: false,
            preset: Preset::default(),
            lighting: Default::default(),
            graphics: Default::default(),
            graphics_tier: look::Tier::Basic,
            frame_ms: 0.0,
            still_view: None,
            appearance: {
                let mut appearance = theme::Appearance::default();
                appearance.background = theme::Background::Scene;
                Arc::new(appearance)
            },
            scene: None,
            context_menus: false,
            context_pick: None,
            press_pick: None,
            on_something: false,
            references: ReferenceDisplay::default(),
            grid_style: GridStyle::default(),
            hover: None,
            picking: false,
            hover_reference: None,
            hover_sketch: None,
            hover_point: None,
            pointer: None,
            rect: Rect::NOTHING,
            dimensions: Vec::new(),
            pmi_callouts: Vec::new(),
            annotation_drag: None,
            router: Router::new(&NavigationSettings::new(crate::settings::InstallKind::Existing), false),
            fingers: false,
            pick: Arc::new(Mutex::new(PickSample::default())),
            cube_hover: None,
            over: Default::default(),
            navigation_bar: navigation_bar::NavigationBar::default(),
            top_inset: 0.0,
            all_dimensions: false,
            dimensions_of: None,
            threads: None,
            arrow_drag: None,
        }
    }
}

/// The band at the viewport's bottom that the heads-up pills and the navigation bar take.
pub(crate) const HUD_BAND: f32 = 84.0;
/// The options bar, which floats over a view's top whenever something is selected or a form is
/// open.
const OPTIONS_BAND: f32 = crate::options_bar::HEIGHT + 8.0;
/// The band at the viewport's top that an open sketch's status takes.
const SKETCH_STATUS_BAND: f32 = 60.0;

/// The zoom of one point of a drag-zoom: the natural log of its factor.
const DRAG_ZOOM: f32 = 0.005;

/// Moves `camera` as one routed navigation event says, scaled by the user's camera
/// settings. `pointer` anchors a cursor zoom. Returns whether the event asked to fit the
/// view, which the caller does with the document's bounds.
pub fn apply_navigation(
    camera: &mut Camera,
    r: &Routed,
    router: &Router,
    nav: &NavigationSettings,
    rect: Rect,
    pointer: Option<Pos2>,
) -> bool {
    let aspect = rect.width() / rect.height().max(1.0);
    let ndc =
        |p: Pos2| ((p.x - rect.left()) / rect.width() * 2.0 - 1.0, 1.0 - (p.y - rect.top()) / rect.height() * 2.0);
    let Outcome::Action(action) = r.outcome else { return false };
    match (action, r.motion) {
        (Action::Orbit, Motion::Drag { delta, .. }) => {
            let k = nav.camera.orbit_sensitivity;
            camera.orbit(delta.x * k, delta.y * k);
        }
        (Action::Pan, Motion::Drag { delta, .. }) => {
            let k = nav.camera.pan_sensitivity;
            camera.pan(delta.x * k, delta.y * k, rect.height());
        }
        (Action::DragZoom, Motion::Drag { delta, origin }) => {
            let anchor = r.binding.and_then(|id| router.binding(id)).map(|b| b.anchor);
            let at = (anchor == Some(ZoomAnchor::Cursor)).then(|| ndc(origin));
            // Dragging up zooms in.
            camera.zoom((-delta.y * DRAG_ZOOM).exp(), at, aspect);
        }
        (Action::WheelZoom, Motion::Zoom { factor }) => {
            let at = match nav.camera.zoom_anchor {
                ZoomAnchor::Cursor => pointer.filter(|p| rect.contains(*p)).map(ndc),
                ZoomAnchor::Center => None,
            };
            camera.zoom(factor, at, aspect);
        }
        (Action::Fit, _) => return true,
        _ => {}
    }
    false
}

/// A projected view-cube face: view, normal, label, screen polygon, depth, facing.
type CubeFace<'a> = (StandardView, Vec3, &'a str, Vec<Pos2>, f32, f32);

const CUBE_FACES: [(StandardView, Vec3, &str); 6] = [
    (StandardView::Front, Vec3::NEG_Y, "FRONT"),
    (StandardView::Back, Vec3::Y, "BACK"),
    (StandardView::Right, Vec3::X, "RIGHT"),
    (StandardView::Left, Vec3::NEG_X, "LEFT"),
    (StandardView::Top, Vec3::Z, "TOP"),
    (StandardView::Bottom, Vec3::NEG_Z, "BOTTOM"),
];

impl ViewportState {
    /// An annotation owns the pointer until its primary-button gesture ends.
    pub(crate) fn moving_dimension(&self) -> bool {
        self.annotation_drag.is_some()
    }

    /// How many physical pixels a millimetre covers in the last frame's view, for the
    /// display level choice.
    pub fn projection(&self, pixels_per_point: f32) -> soliddraft_tessellation::Projection {
        let c = &self.camera;
        let height_px = f64::from((self.rect.height() * pixels_per_point).max(1.0));
        let fov_y = f64::from(c.fov_y);
        if c.orthographic {
            let view_height = 2.0 * f64::from(c.distance) * (fov_y / 2.0).tan();
            soliddraft_tessellation::Projection::Orthographic { pixels_per_mm: height_px / view_height.max(1e-9) }
        } else {
            let e = c.eye();
            let eye = soliddraft_kernel_api::Vec3::new(e.x.into(), e.y.into(), e.z.into());
            soliddraft_tessellation::Projection::Perspective { eye, fov_y, height_px }
        }
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        doc: &Document,
        overlay: Overlay<'_>,
        selection: Option<Selection>,
        hover_label: Option<&str>,
        nav: &NavigationSettings,
    ) -> ViewportEvents {
        let Overlay {
            pick_filter,
            reference_picks,
            dimensions_on_geometry,
            ghost,
            preview,
            context,
            sketch,
            form,
            passive_sketches,
            dimension_edit,
            visible,
            rounding,
            guides,
            hole_ghost,
            pmi,
            coloured,
        } = overlay;
        let pick_revision = Some((doc.model().id(), doc.mesh_version, doc.display_body()));
        let provisional = doc.provisional_mesh();
        let is_provisional = |shown: &Arc<DisplayMesh>| provisional.as_ref().is_some_and(|b| Arc::ptr_eq(shown, b));
        // While its proof is pending the provisional body is the part's own, so it hides with
        // the body; an open tool's preview still shows.
        let preview = preview.filter(|shown| visible.body || !is_provisional(shown));
        let preview_pickable = preview.as_ref().is_some_and(is_provisional);
        let sketching = sketch.is_some();
        let forming = form.is_some();
        // Convert entities and Silhouette edges pick edges and faces of the part from
        // inside a sketch.
        let model_pick = sketch.as_ref().is_some_and(|s| s.tool.picks_model());
        let sketch_dimensions = sketch.as_ref().map(|s| s.show_dimensions);
        let menu_ready =
            self.context_menus && !forming && sketch.as_ref().is_none_or(|s| s.tool == crate::state::Tool::Select);
        let mut events = ViewportEvents::default();
        let rect = ui.available_rect_before_wrap();
        self.rect = rect;
        self.frame_fits(if sketching { SKETCH_STATUS_BAND } else { OPTIONS_BAND });
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "3D viewport"));
        events.worked = response.clicked() || response.drag_stopped_by(egui::PointerButton::Primary);
        let ppp = ui.ctx().pixels_per_point();
        let annotation_gesture = if !self.section_active && !sketching && !forming && dimension_edit.is_none() {
            annotation_drag::input(
                &mut self.annotation_drag,
                &self.dimensions,
                &self.camera,
                rect,
                ui,
                doc,
                &mut events,
            )
        } else {
            self.annotation_drag = None;
            false
        };
        if !annotation_gesture {
            // The left button belongs to the shape's own pulls, as it does to a sketch's tools.
            events.fit = self.navigate(ui, &response, rect, sketching || forming, nav, false);
        }
        let scene = ReferenceScene::new(&visible, sketching, doc.bounds(), &self.camera);

        let pick_view = self.pick_view(rect, ppp);
        self.take_context_click(ui, &response, menu_ready && !sketching, pick_view, pick_revision);

        // Hover pick from the last id-buffer readback. The readback lags one
        // frame, so keep repainting briefly while the pointer rests on the view.
        let hover_pos = if response.hovered() && !response.dragged() && !forming && (!sketching || model_pick) {
            response.hover_pos()
        } else {
            None
        };
        let pixel = |p: Pos2| [((p.x - rect.left()) * ppp).max(0.0) as u32, ((p.y - rect.top()) * ppp).max(0.0) as u32];
        let hover_px = hover_pos.map(pixel);
        // Keep requesting the clicked pixel even if the pointer leaves it while the GPU catches up.
        let cursor_px = self.context_pick.map(|pick| pixel(pick.at)).or(hover_px);
        self.picking = cursor_px.is_some();
        self.hover = None;
        self.hover_reference = None;
        self.hover_sketch = None;
        self.hover_point = None;
        let mut can_pick_references = false;
        if let (Some(px), Some(pos)) = (hover_px, hover_pos) {
            let sample = self.pick.lock().unwrap();
            let on_model = sample.at(px[0], px[1]).and_then(Picked::decode).is_some();
            self.hover =
                (sample.revision == pick_revision).then(|| decode_pick(&sample, px[0], px[1], pick_filter)).flatten();
            let current = planes::sample_is_current(&sample, pick_revision, pick_view, px);
            can_pick_references = current;
            drop(sample);
            if let Some(picked) = self.hover {
                let (o, d) = self.camera.ray(pos, rect);
                self.hover_point = pick::hit_point(doc, picked, o, d);
            } else if current && !on_model {
                self.hover_reference = scene.hit(&self.camera, rect, pos).filter(|r| reference_picks.permits(r));
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
        }
        // A shown sketch's curves are drawn over the model, so they take the pick first,
        // except where a body edge is under the pointer: a sketch outline on the body's
        // own edges would otherwise leave those edges unpickable. Where the body covers a
        // curve it is not there to pick, so a click on a face takes the face and not the
        // sketch inside the body.
        let on_edge =
            matches!(self.hover.and_then(|p| pick::selection(doc, p)), Some(Selection::Edge(_) | Selection::Vertex(_)));
        if let Some(pos) = hover_pos.filter(|_| !on_edge && !sketching) {
            let hidden = doc.hidden_display_bodies().into_iter().chain(visible.hidden_bodies.iter().copied()).collect();
            let covers =
                !self.section_active && doc.display_state().map_or(self.display, |s| s.mode) != DisplayMode::Wireframe;
            let over = covers.then_some(&mut self.over);
            self.hover_sketch =
                crate::sketcher::passive_pick(over, doc, &hidden, &self.camera, rect, &passive_sketches, pos);
        }
        if self.hover_sketch.is_some() {
            self.hover = None;
            self.hover_reference = None;
            self.hover_point = None;
        }
        if response.clicked_by(egui::PointerButton::Primary) && !forming && (!sketching || model_pick) {
            if let Some(id) = self.hover_sketch {
                events.clicked_sketch = Some(id);
            } else {
                events.clicked = Some(self.hover);
                events.clicked_point = self.hover_point;
                events.clicked_reference = self.hover_reference;
            }
        }

        if let Some(pick) = self.context_pick {
            let sample = self.pick.lock().unwrap();
            let px = pixel(pick.at);
            if planes::sample_is_current(&sample, pick.revision, pick.view, px) {
                events.secondary_clicked = Some(decode_pick(&sample, px[0], px[1], pick_filter));
                if sample.at(px[0], px[1]).and_then(Picked::decode).is_none() {
                    events.secondary_plane = self.plane_at(doc, &scene, rect, pick.at);
                }
                events.context_position = Some(pick.at);
                events.context_ring = pick.ring;
                self.context_pick = None;
            }
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
        }
        if menu_ready {
            if sketching && response.secondary_clicked() {
                events.context_position = response.interact_pointer_pos();
                events.context_ring = ui.input(|i| i.modifiers.shift);
            }
            events.context_response = Some(response.clone());
        }

        // Hand the frame to the GPU.
        // Sent every frame: egui may discard a pass before its paint callbacks run,
        // so the renderer decides what to upload by comparing versions.
        // A hidden body leaves the scene and the pick pass; the version changed with it.
        // A body is drawn unless its own view choice or the active display state hides it.
        let shown: Vec<_> = visible.meshes(doc).map(|(id, mesh)| (id, mesh.clone())).collect();
        // The shader compares face pick ids; edges and vertices are highlighted by the painter.
        let hover_id = match self.hover {
            Some(Picked::Face(p)) if pick_filter.faces => p,
            _ => 0,
        };
        let selected_id = match selection {
            Some(Selection::Face(f)) => doc.pick_of_face(f).unwrap_or(0),
            _ => 0,
        };
        // A selected feature lights the faces it made; the body is one merged solid now.
        let selected_feature = match selection {
            Some(Selection::Feature(id)) if sketch.is_none() => id as u32,
            _ => 0,
        };
        let mut input = self.frame_input(rect, ppp, cursor_px);
        input.controls.supersample = self.supersample(ui, rect, ppp);
        input.threads = if self.graphics.cosmetic_threads { self.thread_marks(doc, &shown) } else { None };
        input.meshes = match coloured {
            Some((version, meshes)) => {
                (version, shown.into_iter().map(|(id, mesh)| (id, meshes.get(&id).cloned().unwrap_or(mesh))).collect())
            }
            None => (doc.mesh_version, shown),
        };
        let display = doc.display_state().map_or(self.display, |state| state.mode);
        input.display = display;
        input.hover_id = hover_id;
        input.selected_id = selected_id;
        input.selected_feature = selected_feature;
        input.selected_body = match selection {
            Some(Selection::Body) => doc.display_body(),
            _ => None,
        };
        input.ghost = ghost;
        input.context = context;
        input.preview = preview;
        input.preview_pickable = preview_pickable;
        input.pick_revision = pick_revision;
        input.planes = scene.frame(theme::reference_plane(), self.hover_reference, selection);
        if let Some(session) = &sketch {
            input.grid = self.grid(rect, &GridPlane::of_sketch(&session.plane));
        }
        // Browser checks read whether a field sample is on screen; the user sees no label.
        #[cfg(target_arch = "wasm32")]
        {
            let field_preview =
                doc.model().active_field().is_some_and(|f| doc.model().status(f.id).is_some_and(|s| s.is_ok()));
            input.part_probe = Some(render::PartProbe {
                camera: self.camera.clone(),
                field_preview,
                pending: doc.proof_pending(),
                display_state: doc.display_state().map(|state| state.name.clone()),
                display_mode: input.display.label().to_string(),
                visible_meshes: input.meshes.1.len(),
                chord_mm: doc.tess_params.chord_height,
                angle_deg: doc.tess_params.surface_angle_deg,
                standard_chord_mm: doc
                    .display_quality()
                    .levels()
                    .params(soliddraft_tessellation::Level::Standard)
                    .chord_height,
                curves_settled: !doc.display_quality().pending()
                    && doc
                        .display_quality()
                        .shown()
                        .is_some_and(|level| doc.display_quality().levels().params(level) == &doc.tess_params),
            });
        }
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, ViewportCallback(input)));

        let painter = ui.painter().with_clip_rect(rect);
        let curve_halo = self.graphics.sketch_halo.then(|| {
            if self.scene.is_some_and(scenes::Scene::is_dark) {
                Color32::from_black_alpha(210)
            } else {
                Color32::from_white_alpha(220)
            }
        });
        for (id, plane, sk) in passive_sketches {
            let picked = self.hover_sketch == Some(id) || selection == Some(Selection::Feature(id));
            let color =
                if picked { theme::highlight() } else { theme::scene_muted(self.dark_scene()).gamma_multiply(0.9) };
            crate::sketcher::paint_passive(&painter, &self.camera, rect, plane, sk, color, curve_halo);
        }
        if let Some(session) = sketch {
            // A drag the navigation preset claimed (Shift+left pans in the legacy preset)
            // moves the camera and selects nothing.
            if self.moving_view() {
                session.selection_box = None;
            }
            session.part.shown = crate::sketcher::part::Shown {
                part: visible.body,
                hidden: doc.hidden_display_bodies().iter().chain(&visible.hidden_bodies).copied().collect(),
                through: self.section_active || display == DisplayMode::Wireframe,
            };
            let spacing = Spacing::for_scale(self.camera.mm_per_point(rect.height()), &self.grid_style);
            events.actions = crate::sketcher::run(
                ui,
                session,
                doc,
                &self.camera,
                rect,
                &response,
                spacing,
                match self.appearance.background {
                    theme::Background::Scene if self.scene.is_some() => self.scene.is_some_and(scenes::Scene::is_dark),
                    theme::Background::Picture => self.appearance.picture_is_dark(),
                    theme::Background::Color => theme::luminance(self.appearance.background_color.into()) < 0.25,
                    _ => {
                        let [top, bottom] = theme::viewport_backdrop();
                        theme::luminance(top.lerp_to_gamma(bottom, 0.5)) < 0.25
                    }
                },
                curve_halo,
            );
            ui.ctx().request_repaint();
        }
        if let Some(form) = form {
            if self.fingers {
                form.let_go();
            }
            crate::form::run(ui, form, &self.camera, rect, &response, self.moving_view(), self.dark_scene());
        }
        if scene.axes.contains(&true) {
            self.paint_origin_axes(&painter, scene.reach, rect, scene.axes);
        }
        self.paint_plane_names(ui, &scene, rect);
        if !sketching && !forming {
            let can_pick = can_pick_references && reference_picks.planes;
            self.paint_reference_planes(ui, doc, rect, can_pick, &response, &mut events);
        }
        if visible.body && !self.section_active {
            self.paint_highlights(&painter, doc, selection, rect, pick_filter);
        }
        if let Some(rounding) = &rounding {
            self.paint_rounding(ui, &painter, rect, rounding);
        }
        if let Some(guides) = &guides {
            self.paint_guides(ui, &painter, rect, guides, &mut events);
        }
        if let Some((diameter, depth)) = hole_ghost {
            self.paint_hole_ghost(&painter, doc, rect, diameter, depth);
        }
        // Label gestures take precedence over body picking and camera navigation.
        let pointer = ui.input(|i| i.pointer.interact_pos()).filter(|p| rect.contains(*p));
        let only = self.dimensions_of.filter(|id| selection == Some(Selection::Feature(*id)));
        let dark = match self.appearance.background {
            theme::Background::Scene if self.scene.is_some() => self.scene.is_some_and(scenes::Scene::is_dark),
            theme::Background::Picture => self.appearance.picture_is_dark(),
            theme::Background::Color => theme::luminance(self.appearance.background_color.into()) < 0.25,
            _ => {
                let [top, bottom] = theme::viewport_backdrop();
                theme::luminance(top.lerp_to_gamma(bottom, 0.5)) < 0.25
            }
        };
        self.pmi_callouts = match &pmi {
            Some(pmi) if !sketching && !self.section_active && visible.body => {
                crate::pmi::overlay::paint(&painter, &self.camera, rect, doc, pmi, dark)
            }
            _ => Vec::new(),
        };
        let dims = if !sketching && !self.section_active {
            dimensions::paint(
                &painter,
                &self.camera,
                rect,
                doc,
                pointer,
                (self.all_dimensions
                    || only.is_some()
                    || selection == Some(Selection::Body)
                    || dimensions_on_geometry && matches!(selection, Some(Selection::Face(_) | Selection::Edge(_))))
                    && visible.body,
                only.filter(|_| !self.all_dimensions),
                &visible.sketches,
                self.annotation_drag.as_ref().map(|d| (d.key, d.position)),
                dark,
            )
        } else {
            Vec::new()
        };
        if annotation_gesture {
            events.clicked = None;
            events.clicked_reference = None;
            events.clicked_sketch = None;
        }
        if let Some(d) = pointer.and_then(|p| dims.iter().rev().find(|d| d.rect.contains(p))) {
            events.clicked = None;
            events.clicked_sketch = None;
            if self.annotation_drag.is_none() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
            if response.double_clicked_by(egui::PointerButton::Primary) {
                events.actions.push(d.edit_action());
            }
            response.clone().on_hover_text_at_pointer(format!("{} · drag to move · double-click to edit", d.tip));
        } else if response.double_clicked_by(egui::PointerButton::Primary)
            && !sketching
            && pick_filter.bodies
            && self.hover.is_some()
            && doc.display_body().is_some()
        {
            // The feature that made the face or edge, with its own dimensions only, as
            // Instant3D shows them. The body's whole set is on the Solid body row.
            events.clicked = None;
            let picked = self.hover.and_then(|picked| pick::selection(doc, picked));
            match picked.and_then(|selection| doc.selection_feature(selection)) {
                Some(feature) => events.actions.push(AppAction::Dimension(DimensionAction::ShowFeature(feature))),
                None => {
                    if let Some(selection) = picked {
                        events.actions.push(AppAction::Select(Some(selection)));
                    }
                    events.actions.push(AppAction::Select(Some(Selection::Body)));
                }
            }
        }
        for (i, d) in dims.iter().enumerate() {
            d.expose(ui, i);
        }
        if let Some(edit) = dimension_edit {
            // The value goes when its dimension does, or when the part changes under it.
            match dims.iter().find(|d| d.key == edit.key) {
                Some(d) if edit.revision == doc.revision() => dimensions::mark_typed(&painter, d.rect),
                _ => events.actions.push(AppAction::Dimension(DimensionAction::Cancel)),
            }
        }
        self.dimensions = dims;
        let display = doc.display_state().map_or(self.display, |state| state.mode);
        self.paint_hud(ui, rect, &mut events, sketch_dimensions, crate::graphics::ViewTarget::Part, display);
        self.paint_view_cube(ui, rect, &mut events);
        // An open sketch has its own status line; the model hint would be wrong there.
        self.paint_pills(ui, rect, hover_label.or((!sketching).then_some(MODEL_HINT)), display);
        let measurement = if self.graphics.quick_measurement && !sketching && !self.section_active {
            self.hover.and_then(|picked| pick_filter.selection(pick::selection(doc, picked))).and_then(|selection| {
                match selection {
                    Selection::Edge(id) => {
                        doc.edges.iter().find(|e| e.id == id).map(|edge| format!("Length {:.3} mm", edge.length))
                    }
                    Selection::Face(id) => doc.named_face(id).map(|_| match doc.face_numbers(id) {
                        Ok((area, _, estimate)) => {
                            format!("Area {area:.3} mm²{}", if estimate { " (estimate)" } else { "" })
                        }
                        Err(why) => why,
                    }),
                    Selection::Vertex(id) => {
                        doc.vertex_position(id).map(|p| format!("X {:.3} · Y {:.3} · Z {:.3} mm", p.x, p.y, p.z))
                    }
                    _ => None,
                }
            })
        } else {
            None
        };
        self.paint_graphics_details(
            ui,
            rect,
            measurement.as_deref(),
            (self.graphics.show_frame_rate && self.graphics.frame_rate_details).then(|| doc.triangle_count()),
        );
        events
    }

    /// Keeps a secondary click until the id buffer of the view it was made in answers for its
    /// pixel. Another click, Escape or a view that changes meanwhile drops it.
    fn take_context_click(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        ready: bool,
        view: PickView,
        revision: Option<render::PickRevision>,
    ) {
        let rect = self.rect;
        if !ready || response.clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.context_pick = None;
        }
        if ready
            && response.secondary_clicked()
            && let Some(at) = response.interact_pointer_pos()
        {
            let ring = ui.input(|i| i.modifiers.shift);
            self.context_pick = Some(ContextPick { at, ring, rect, view, revision });
        }
        self.context_pick =
            self.context_pick.filter(|pick| pick.rect == rect && pick.view == view && pick.revision == revision);
    }

    /// Tells the camera the room of the view just laid out. A fit frames the model clear of the
    /// heads-up pills and the navigation bar at the bottom, and of `top`, what floats over the
    /// view's top.
    fn frame_fits(&mut self, top: f32) {
        let (height, width) = (self.rect.height(), self.rect.width());
        self.camera.set_framing(camera::Framing { top, bottom: HUD_BAND, height, width });
    }

    /// The room of an assembly's view, before anything is drawn in it.
    pub(crate) fn assembly_area(&mut self, ui: &mut egui::Ui) -> egui::Response {
        self.rect = ui.available_rect_before_wrap();
        self.frame_fits(OPTIONS_BAND);
        let response = ui.allocate_rect(self.rect, Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Assembly viewport"));
        response
    }

    /// What the id buffer has at `at` in the view as it is now: a texel, or nothing there. `None`
    /// while it has not answered.
    pub(crate) fn texel_at(&self, at: Pos2, ppp: f32) -> Option<Option<[u32; 2]>> {
        let rect = self.rect;
        let px = [at.x - rect.left(), at.y - rect.top()].map(|v| (v * ppp).max(0.0) as u32);
        let sample = self.pick.lock().unwrap();
        planes::sample_is_current(&sample, None, self.pick_view(rect, ppp), px)
            .then(|| sample.texel(px[0], px[1]).filter(|t| t[0] != 0))
    }

    /// Shows an assembly with the part's camera controls, heads-up toolbar and view cube:
    /// `frame`'s scene in place of the part's meshes, with the camera filled in here. The
    /// events carry the id-buffer texels under the cursor for `Scene::decode`. `response` is
    /// [`Self::assembly_area`]'s, and `taken` says that its primary button moves a part: it is
    /// then neither a click nor a drag of the view.
    pub fn show_assembly(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        mut frame: assembly::AssemblyFrame,
        hover_label: Option<&str>,
        nav: &NavigationSettings,
        taken: bool,
    ) -> ViewportEvents {
        let worked = response.clicked() || response.drag_stopped_by(egui::PointerButton::Primary);
        let mut events = ViewportEvents { worked, ..Default::default() };
        let rect = self.rect;
        let ppp = ui.ctx().pixels_per_point();
        events.fit = self.navigate(ui, response, rect, false, nav, taken);
        let pick_view = self.pick_view(rect, ppp);
        self.take_context_click(ui, response, self.context_menus, pick_view, None);
        let hover_pos = if response.hovered() && !response.dragged() && !taken { response.hover_pos() } else { None };
        let pixel = |p: Pos2| [((p.x - rect.left()) * ppp).max(0.0) as u32, ((p.y - rect.top()) * ppp).max(0.0) as u32];
        let cursor_px = self.context_pick.map(|pick| pick.at).or(self.press_pick).or(hover_pos).map(pixel);
        self.picking = cursor_px.is_some();
        self.hover = None;
        self.hover_point = None;
        self.pointer = hover_pos;
        if let Some(px) = cursor_px {
            events.hover_texel = self.pick.lock().unwrap().texel(px[0], px[1]).filter(|t| t[0] != 0);
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(16));
        }
        self.on_something = events.hover_texel.is_some();
        if response.clicked_by(egui::PointerButton::Primary) && !taken {
            events.clicked_texel = Some(events.hover_texel);
        }
        if let Some(pick) = self.context_pick {
            let sample = self.pick.lock().unwrap();
            let px = pixel(pick.at);
            if planes::sample_is_current(&sample, pick.revision, pick.view, px) {
                events.context_texel = sample.texel(px[0], px[1]).filter(|t| t[0] != 0);
                events.context_position = Some(pick.at);
                events.context_ring = pick.ring;
                self.context_pick = None;
            }
        }
        if self.context_menus {
            events.context_response = Some(response.clone());
        }
        let aspect = rect.width() / rect.height().max(1.0);
        frame.view_proj = (self.camera.projection(aspect) * self.camera.view()).as_dmat4();
        frame.eye = self.camera.eye().as_dvec3();
        let mut input = self.frame_input(rect, ppp, cursor_px);
        input.controls.supersample = self.supersample(ui, rect, ppp);
        input.display = frame.display;
        let display = frame.display;
        input.assembly = Some(frame);
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(rect, ViewportCallback(input)));
        if self.references.always_show_origin_axes {
            let painter = ui.painter().with_clip_rect(rect);
            self.paint_origin_axes(&painter, self.camera.distance * 0.25, rect, [true; 3]);
        }
        self.paint_hud(ui, rect, &mut events, None, crate::graphics::ViewTarget::Assembly, display);
        self.paint_view_cube(ui, rect, &mut events);
        let label = hover_label.unwrap_or("Hover a component");
        self.paint_pills(ui, rect, Some(label), display);
        self.paint_graphics_details(ui, rect, None, None);
        events
    }

    /// The marks of the part's cosmetic threads, made again only when the part or its
    /// display changes.
    fn thread_marks(&mut self, doc: &Document, shown: &[(BodyId, Arc<DisplayMesh>)]) -> Option<Arc<DisplayMesh>> {
        let key = (doc.model().id(), doc.mesh_version, doc.revision());
        match &self.threads {
            Some((made, marks)) if *made == key => marks.clone(),
            _ => {
                let marks = threads::marks_on(doc, |body| shown.iter().any(|(id, _)| *id == body));
                self.threads = Some((key, marks.clone()));
                marks
            }
        }
    }

    /// The scene behind the model, without its screen grid while the grid is hidden.
    fn backdrop(&self) -> scenes::Backdrop {
        let mut backdrop = match self.appearance.background {
            theme::Background::Scene => {
                self.scene.map_or_else(|| theme::viewport_backdrop().into(), scenes::Scene::backdrop)
            }
            theme::Background::Color => [self.appearance.background_color.into(); 2].into(),
            theme::Background::Gradient | theme::Background::Picture => theme::viewport_backdrop().into(),
        };
        if !self.references.show_grid {
            backdrop.grid = [0.0; 2];
        }
        backdrop
    }

    /// How a picture of the model looks from this viewport: its display, lighting and
    /// section, without the grid, markers and reference lines of a window at work. Its
    /// background too, unless that is a dark one: a picture kept in a file is light.
    pub(crate) fn picture_look(&self) -> offscreen::Look {
        let mut controls = self.render_controls();
        // A picture is drawn once, so it may take twice the samples, except in a browser,
        // where the window never does.
        controls.supersample = !cfg!(target_arch = "wasm32");
        controls.vertex_markers = false;
        controls.xray_references = false;
        controls.hidden_selected_edges = false;
        let (mut backdrop, backdrop_picture) = if self.dark_scene() {
            (offscreen::light_backdrop(), None)
        } else {
            let picture = (self.appearance.background == theme::Background::Picture).then(|| self.appearance.picture());
            (self.backdrop(), picture.flatten())
        };
        backdrop.grid = [0.0; 2];
        offscreen::Look {
            display: self.display,
            preset: self.preset,
            controls,
            backdrop,
            backdrop_picture,
            floor: self.references.show_floor,
        }
    }

    /// The grid's spacing at this frame's zoom, when the grid shows.
    fn grid_spacing(&self, rect: Rect) -> Option<Spacing> {
        Spacing::for_scale(self.camera.mm_per_point(rect.height()), &self.grid_style)
            .filter(|_| self.references.show_grid)
    }

    /// Whether the scene behind the model is a dark one.
    fn dark_scene(&self) -> bool {
        match self.appearance.background {
            theme::Background::Scene if self.scene.is_some() => self.scene.is_some_and(scenes::Scene::is_dark),
            theme::Background::Picture => self.appearance.picture_is_dark(),
            theme::Background::Color => theme::luminance(self.appearance.background_color.into()) < 0.25,
            _ => {
                let [top, bottom] = theme::viewport_backdrop();
                theme::luminance(top.lerp_to_gamma(bottom, 0.5)) < 0.25
            }
        }
    }

    fn grid(&self, rect: Rect, plane: &GridPlane) -> Option<GridFrame> {
        let override_ink = self.appearance.colors.grid.map(Into::into).or(self.grid_style.color);
        let ink = override_ink.unwrap_or_else(|| {
            if self.dark_scene() { theme::scene_ink(true) } else { theme::edit_suite::FULLY_DEFINED }
        });
        let opacity = self.grid_style.opacity_in(self.dark_scene());
        GridFrame::new(plane, self.grid_spacing(rect)?, &self.camera, ink, opacity)
    }

    /// Closes a viewport dialog before the app handles Escape underneath it.
    pub fn overlay_input(&mut self, ctx: &egui::Context) {
        self.navigation_bar.consume_escape(ctx);
    }

    /// A copy of the latest id-buffer sample.
    pub fn pick_sample(&self) -> PickSample {
        self.pick.lock().unwrap().clone()
    }

    /// The camera and render size of a frame of `rect` drawn now.
    pub fn pick_view(&self, rect: Rect, ppp: f32) -> PickView {
        let aspect = rect.width() / rect.height().max(1.0);
        PickView {
            view: self.camera.view(),
            proj: self.camera.projection(aspect),
            size: [(rect.width() * ppp).round().max(1.0) as u32, (rect.height() * ppp).round().max(1.0) as u32],
        }
    }

    fn supersample(&mut self, ui: &egui::Ui, rect: Rect, ppp: f32) -> bool {
        if !self.graphics.still_supersampling
            || cfg!(target_arch = "wasm32")
            || !self.graphics_tier.has_ambient_occlusion()
        {
            self.still_view = None;
            return false;
        }
        let view = self.pick_view(rect, ppp);
        let (now, dragging) = ui.input(|i| (i.time, i.pointer.any_down()));
        let (_, since) = *self.still_view.get_or_insert((view, now));
        if dragging || self.still_view.is_some_and(|(last, _)| last != view) {
            self.still_view = Some((view, now));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            return false;
        }
        let quiet = now - since;
        if quiet < 0.2 {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(0.2 - quiet));
            return false;
        }
        true
    }

    fn render_controls(&self) -> render::Controls {
        render::Controls {
            lighting: self.lighting,
            vertex_markers: self.graphics.show_vertex_markers,
            xray_references: self.graphics.xray_references,
            hidden_selected_edges: self.graphics.hidden_selected_edges,
            tint_preview: self.graphics.tint_preview,
            red_removal: self.graphics.red_removal,
            section: self.section_active.then_some(self.graphics.section_hatch),
            section_plane: self.section_plane,
            section_unpickable: self.section_unpickable,
            edge_color: self.appearance.colors.edges,
            selection_color: self.appearance.colors.selection,
            ..Default::default()
        }
    }

    /// What every frame hands the renderer from the camera and the look, with nothing in
    /// the scene yet. The grid lies on the ground until a sketch moves it.
    fn frame_input(&self, rect: Rect, ppp: f32, cursor_px: Option<[u32; 2]>) -> FrameInput {
        let PickView { view, proj, size: size_px } = self.pick_view(rect, ppp);
        let plane = if self.graphics.view_aligned_grid { GridPlane::facing(&self.camera) } else { GridPlane::GROUND };
        FrameInput {
            view,
            proj,
            eye: self.camera.eye(),
            basis: [self.camera.right(), self.camera.up(), self.camera.direction()],
            orthographic: self.camera.orthographic,
            distance: self.camera.distance,
            size_px,
            pixels_per_point: ppp,
            display: self.display,
            preset: self.preset,
            controls: self.render_controls(),
            backdrop: self.backdrop(),
            backdrop_picture: (self.appearance.background == theme::Background::Picture)
                .then(|| self.appearance.picture())
                .flatten(),
            floor: self.references.show_floor,
            hover_id: 0,
            selected_id: 0,
            selected_feature: 0,
            selected_body: None,
            cursor_px,
            meshes: (NO_PART, Vec::new()),
            ghost: None,
            context: Vec::new(),
            preview: None,
            threads: None,
            preview_pickable: false,
            pick_revision: None,
            pick_out: self.pick.clone(),
            assembly: None,
            grid: self.grid(rect, &plane),
            planes: None,
            #[cfg(target_arch = "wasm32")]
            part_probe: None,
        }
    }

    /// Moves the camera as the user's navigation preset says: the router decides what
    /// the pointer, the wheel and held keys do, and this applies it. A drag captured here
    /// keeps going over panels and overlays until its buttons are up. While the pointer is
    /// `taken` by something else only the wheel, pinches and keys are read. Returns whether a
    /// gesture asked to fit the view.
    fn navigate(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: Rect,
        sketching: bool,
        nav: &NavigationSettings,
        taken: bool,
    ) -> bool {
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        self.camera.transition_seconds = nav.camera.transition_seconds;
        if self.camera.tick(dt) {
            ui.ctx().request_repaint();
        }
        let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
        self.router.configure(nav, mac);
        self.router.context = if sketching { NavContext::Sketch } else { NavContext::Model };
        let hovered = response.hovered();
        let events = if self.move_by_fingers(ui, rect) {
            Vec::new()
        } else {
            ui.input(|i| crate::navigation::gather(&i.events, i.time, |p| hovered && rect.contains(p), hovered))
        };
        let pointer = ui.input(|i| i.pointer.hover_pos());
        use crate::navigation::NavEvent;
        let moves = |e: &NavEvent| matches!(e, NavEvent::Press { .. } | NavEvent::Move(_) | NavEvent::Release { .. });
        let events = events.into_iter().filter(|e| !(taken && moves(e)));
        let mut routed: Vec<_> = events.map(|e| self.router.handle(e)).collect();
        // A release outside the window may never arrive; the buttons egui sees down decide.
        let (time, last) = ui.input(|i| (i.time, i.pointer.latest_pos()));
        for b in self.router.buttons().to_vec() {
            if !ui.input(|i| i.pointer.button_down(crate::navigation::egui_button(b))) {
                let pos = last.unwrap_or(rect.center());
                routed.push(self.router.handle(NavEvent::Release { button: b, pos, time }));
            }
        }
        let mut fit = false;
        for r in routed {
            fit |= apply_navigation(&mut self.camera, &r, &self.router, nav, rect, pointer);
        }
        if self.router.dragging() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            ui.ctx().request_repaint();
        }
        fit
    }

    /// Two fingers zoom about the place between them and carry the view along. Says whether
    /// the fingers down now belong to such a move, the last one to let go included.
    fn move_by_fingers(&mut self, ui: &egui::Ui, rect: Rect) -> bool {
        let (touch, held) =
            ui.input(|i| (i.multi_touch(), i.any_touches() || i.pointer.any_down() || i.pointer.any_released()));
        self.fingers = held && (self.fingers || touch.is_some_and(|touch| rect.contains(touch.center_pos)));
        if let Some(touch) = touch.filter(|_| self.fingers) {
            let at = touch.center_pos;
            let ndc =
                ((at.x - rect.left()) / rect.width() * 2.0 - 1.0, 1.0 - (at.y - rect.top()) / rect.height() * 2.0);
            self.camera.zoom(touch.zoom_delta, Some(ndc), rect.width() / rect.height().max(1.0));
            self.camera.pan(touch.translation_delta.x, touch.translation_delta.y, rect.height());
            ui.ctx().request_repaint();
        }
        self.fingers
    }

    /// Whether the pointer or the fingers are moving the camera, so they mean nothing else.
    fn moving_view(&self) -> bool {
        self.router.dragging() || self.fingers
    }

    /// A Fillet or Chamfer preview's label over the top of the view, and its picked edges
    /// in the accent while no rounded body shows them.
    fn paint_rounding(&self, ui: &egui::Ui, painter: &egui::Painter, rect: Rect, rounding: &RoundingOverlay<'_>) {
        if !rounding.shown {
            for path in rounding.edges {
                let points: Vec<Pos2> = path.iter().filter_map(|p| self.camera.project(*p, rect)).collect();
                if points.len() < 2 {
                    continue;
                }
                painter.add(egui::Shape::line(points.clone(), Stroke::new(5.0, theme::hud_bg())));
                painter.add(egui::Shape::line(points.clone(), Stroke::new(2.5, theme::highlight())));
                for end in [points[0], points[points.len() - 1]] {
                    painter.circle(end, 3.5, theme::highlight(), Stroke::new(1.5, theme::hud_bg()));
                }
            }
        }
        let galley =
            painter.layout_no_wrap(rounding.text.clone(), theme::font_medium(theme::text::LABEL), theme::ink());
        let size = vec2(galley.size().x + 40.0, 28.0);
        // Under the heads-up toolbar, centred like it.
        let pill = Rect::from_center_size(pos2(rect.center().x, rect.top() + 58.0 + size.y / 2.0), size);
        let (fill, edge) =
            if rounding.shown { (theme::hud_bg(), theme::highlight()) } else { (theme::hud_bg(), theme::line()) };
        painter.rect(pill, CornerRadius::same(14), fill, Stroke::new(1.0, edge), StrokeKind::Inside);
        let icon = Rect::from_center_size(pos2(pill.left() + 17.0, pill.center().y), vec2(14.0, 14.0));
        icons::paint(painter, rounding.icon, icon, if rounding.shown { theme::highlight() } else { theme::muted() });
        painter.galley(pos2(icon.right() + 7.0, pill.center().y - galley.size().y / 2.0), galley, theme::ink());
        let response = ui.interact(pill, ui.id().with("rounding preview"), Sense::hover());
        response.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::WidgetType::Other, true, rounding.title);
            info.current_text_value = Some(rounding.text.clone());
            info
        });
    }

    /// Paints a form's preview guides. The depth arrow takes a drag along itself, which
    /// sets the depth, and a double-click on its value, which opens the form's Depth.
    fn paint_guides(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        rect: Rect,
        guides: &crate::document::PreviewGuides,
        events: &mut ViewportEvents,
    ) {
        let ink = theme::edit_suite::PREVIEW_EDGE;
        let outline: Vec<Pos2> = guides.outline.iter().filter_map(|p| self.camera.project(*p, rect)).collect();
        if outline.len() == guides.outline.len() && outline.len() > 2 {
            let mut closed = outline.clone();
            closed.push(outline[0]);
            painter.add(egui::Shape::dashed_line(&closed, Stroke::new(1.5, ink), 6.0, 4.0));
        }
        for (at, text) in &guides.labels {
            if let Some(p) = self.camera.project(*at, rect) {
                crate::sketcher::value_pill(
                    painter,
                    p,
                    text.clone(),
                    theme::scene_ink(self.dark_scene()),
                    Color32::TRANSPARENT,
                    Stroke::new(1.0, ink),
                );
            }
        }
        let Some(arrow) = &guides.arrow else {
            self.arrow_drag = None;
            return;
        };
        let (Some(from), Some(to)) = (self.camera.project(arrow.from, rect), self.camera.project(arrow.to, rect))
        else {
            return;
        };
        let along = to - from;
        let length = (arrow.to - arrow.from).length();
        painter.line_segment([from, to], Stroke::new(4.0, theme::hud_bg()));
        painter.line_segment([from, to], Stroke::new(2.0, ink));
        if along.length() > 4.0 {
            crate::sketcher::arrow(painter, to, along, ink);
        }
        if !arrow.drags {
            if !arrow.text.is_empty() {
                let at = to + along.normalized() * 16.0;
                crate::sketcher::value_pill(
                    painter,
                    at,
                    arrow.text.clone(),
                    theme::scene_ink(self.dark_scene()),
                    Color32::TRANSPARENT,
                    Stroke::new(1.0, ink),
                );
            }
            return;
        }
        // The handle sits on the profile, where the extrusion starts.
        let handle = Rect::from_center_size(from, vec2(22.0, 22.0));
        let response = ui.interact(handle, ui.id().with("depth arrow"), Sense::drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, "Depth arrow"));
        let hot = response.hovered() || response.dragged();
        painter.circle(from, if hot { 7.5 } else { 6.0 }, theme::highlight(), Stroke::new(2.0, theme::hud_bg()));
        if hot {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if response.drag_started() {
            self.arrow_drag = response.interact_pointer_pos().map(|p| (p, length));
        }
        if response.dragged()
            && let (Some((start, depth)), Some(pointer)) = (self.arrow_drag, response.interact_pointer_pos())
            && along.length() > 1.0
            && length > 0.0
        {
            let per_mm = along.length() / length;
            let moved = (pointer - start).dot(along.normalized()) / per_mm;
            let value = ((depth + moved).max(0.1) * 10.0).round() / 10.0;
            if (value - length).abs() > 1e-3 {
                events.actions.push(AppAction::Editor(crate::app::EditorAction::Depth(f64::from(value))));
            }
        }
        if response.drag_stopped() {
            self.arrow_drag = None;
            events.worked = true;
        }
        let label_at = to + along.normalized() * 18.0;
        let label = crate::sketcher::value_pill(
            painter,
            label_at,
            arrow.text.clone(),
            theme::scene_ink(self.dark_scene()),
            Color32::TRANSPARENT,
            Stroke::new(1.0, ink),
        );
        let value = ui.interact(label, ui.id().with("depth value"), Sense::click());
        value.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Depth on the preview");
            info.current_text_value = Some(arrow.text.clone());
            info
        });
        if value.double_clicked() {
            events.actions.push(AppAction::Editor(crate::app::EditorAction::FocusDepth));
        }
        value.on_hover_text("Drag the arrow, or double-click to type the depth");
    }

    /// A hole at the pointer over a planar face, before its first click: its mouth on the
    /// face and its floor at its depth, or a short way in for a hole through the part.
    fn paint_hole_ghost(&self, painter: &egui::Painter, doc: &Document, rect: Rect, diameter: f64, depth: Option<f64>) {
        let (Some(at), Some(Selection::Face(face))) =
            (self.hover_point, self.hover.and_then(|picked| pick::selection(doc, picked)))
        else {
            return;
        };
        let Some(plane) = doc.face_plane(face) else { return };
        let v = |p: soliddraft_kernel_api::Vec3| Vec3::new(p.x as f32, p.y as f32, p.z as f32);
        let (normal, u) = (v(plane.normal).normalize_or_zero(), v(plane.x_dir).normalize_or_zero());
        let w = normal.cross(u);
        let radius = diameter as f32 / 2.0;
        let down = depth.map_or(radius * 2.0, |d| d as f32);
        let ring = |centre: Vec3| -> Vec<Pos2> {
            (0..=48)
                .filter_map(|i| {
                    let a = i as f32 / 48.0 * std::f32::consts::TAU;
                    self.camera.project(centre + (u * a.cos() + w * a.sin()) * radius, rect)
                })
                .collect()
        };
        let red = theme::edit_suite::PREVIEW_REMOVE_EDGE;
        let mouth = ring(at);
        let floor = ring(at - normal * down);
        painter.add(egui::Shape::line(mouth.clone(), Stroke::new(2.0, red)));
        painter.add(egui::Shape::dashed_line(&floor, Stroke::new(1.5, red), 5.0, 4.0));
        for i in [0, 12, 24, 36] {
            if let (Some(a), Some(b)) = (mouth.get(i), floor.get(i)) {
                painter.line_segment([*a, *b], Stroke::new(1.0, red));
            }
        }
        if let Some(centre) = self.camera.project(at, rect) {
            painter.circle_filled(centre, 2.5, red);
        }
    }

    fn paint_highlights(
        &self,
        painter: &egui::Painter,
        doc: &Document,
        selection: Option<Selection>,
        rect: Rect,
        pick_filter: PickFilter,
    ) {
        let draw_edge = |pick: u32, stroke: Stroke| {
            for m in doc.meshes.values() {
                if let Some(e) = m.edges.iter().find(|e| e.pick == pick) {
                    for seg in e.segments.as_chunks::<2>().0 {
                        if let (Some(a), Some(b)) =
                            (self.camera.project(seg[0], rect), self.camera.project(seg[1], rect))
                        {
                            painter.line_segment([a, b], stroke);
                        }
                    }
                }
            }
        };
        let draw_vertex = |pos: Vec3, radius: f32, color: Color32| {
            if let Some(p) = self.camera.project(pos, rect) {
                painter.circle(p, radius, color, Stroke::new(1.5, Color32::WHITE));
            }
        };
        let selected_edge = match selection {
            Some(Selection::Edge(e)) => doc.pick_of_edge(e),
            _ => None,
        };
        let selected_vertex = match selection {
            Some(Selection::Vertex(k)) => doc.vertex_position(k),
            _ => None,
        };
        if let Some(p) = selected_edge {
            draw_edge(p, Stroke::new(2.5, theme::highlight()));
        }
        if let Some(pos) = selected_vertex {
            draw_vertex(pos, 5.0, theme::highlight());
        }
        match self.hover {
            Some(Picked::Edge(p)) if pick_filter.edges && selected_edge != Some(p) => {
                draw_edge(p, Stroke::new(2.0, theme::highlight().gamma_multiply(0.7)))
            }
            Some(Picked::Vertex(p)) if pick_filter.edges => {
                if let Some(pos) = pick::vertex_position(doc, p)
                    && selected_vertex != Some(pos)
                {
                    draw_vertex(pos, 4.5, theme::highlight().gamma_multiply(0.7));
                }
            }
            _ => {}
        }
    }

    /// The origin axes through the part origin that `shown` names, in [`AxisKind::ALL`]
    /// order, `reach` long on both sides. The positive half is solid and labelled; the
    /// negative half is fainter.
    fn paint_origin_axes(&self, painter: &egui::Painter, reach: f32, rect: Rect, shown: [bool; 3]) {
        let Some(o) = self.camera.project(Vec3::ZERO, rect) else { return };
        // Labels stay inside the view, so an axis that runs off the edge is still named.
        let inside = rect.shrink(10.0);
        for (axis, _) in AxisKind::ALL.into_iter().zip(shown).filter(|(_, shown)| *shown) {
            let color = theme::axis_color(axis);
            let dir = axis.direction();
            if let Some(tail) = self.camera.project(-dir * reach, rect) {
                painter.line_segment([tail, o], Stroke::new(1.0, color.gamma_multiply(0.45)));
            }
            let Some(tip) = self.camera.project(dir * reach, rect) else { continue };
            painter.line_segment([o, tip], Stroke::new(1.5, color.gamma_multiply(0.85)));
            // An axis seen end-on projects to a point: no line to label.
            let along = tip - o;
            if along.length() > 12.0 && inside.contains(o) {
                let end = tip + along.normalized() * 8.0;
                let t = last_inside(o, end, inside);
                // At the edge the label moves beside the line instead of covering it.
                let beside = if t < 1.0 { along.normalized().rot90() * 9.0 } else { vec2(0.0, 0.0) };
                painter.text(
                    o + (end - o) * t + beside,
                    Align2::CENTER_CENTER,
                    &axis.label()[..1],
                    theme::font_semibold(theme::text::CAPTION),
                    color,
                );
            }
        }
    }

    /// Where a shown plane feature's outline has its corners in the view.
    fn plane_corners(&self, doc: &Document, feature: &crate::document::Feature, rect: Rect) -> Option<[Pos2; 4]> {
        let item = doc.plane_item(Selection::Feature(feature.id))?;
        if doc.view_choice(item) == Some(false) {
            return None;
        }
        let plane = feature.plane?;
        let v = |p: soliddraft_kernel_api::Vec3| Vec3::new(p.x as f32, p.y as f32, p.z as f32);
        let origin = v(plane.origin);
        let x = v(plane.x_dir);
        let y = v(plane.normal).cross(x);
        // Center the guide over the part without moving the plane's sketch origin.
        let (center, half) = doc.bounds().map_or((origin, 50.0), |(lo, hi)| {
            let relative = (lo + hi) * 0.5 - origin;
            (origin + x * relative.dot(x) + y * relative.dot(y), (hi - lo).length() * 0.625)
        });
        let (u, w) = (x * half, y * half);
        let mut corners = [Pos2::ZERO; 4];
        for (corner, world) in corners.iter_mut().zip([center - u - w, center + u - w, center + u + w, center - u + w])
        {
            *corner = self.camera.project(world, rect)?;
        }
        Some(corners)
    }

    /// The plane a right-click at `at` is for: the plane feature whose outline is there, else
    /// the selected one anywhere on it, else an origin plane.
    fn plane_at(&self, doc: &Document, scene: &ReferenceScene, rect: Rect, at: Pos2) -> Option<Selection> {
        let shown = || doc.features.iter().filter_map(|f| Some((f, self.plane_corners(doc, f, rect)?)));
        let feature = shown()
            .find(|(_, corners)| on_outline(corners, at))
            .or_else(|| {
                shown()
                    .find(|(f, corners)| doc.selection == Some(Selection::Feature(f.id)) && inside_outline(corners, at))
            })
            .map(|(f, _)| f);
        let chosen = match doc.selection {
            Some(Selection::Reference(Reference::Plane(plane))) => Some(plane),
            _ => None,
        };
        feature.map(|f| Selection::Feature(f.id)).or_else(|| {
            scene.plane_at(&self.camera, rect, at, chosen).map(|plane| Selection::Reference(Reference::Plane(plane)))
        })
    }

    fn paint_reference_planes(
        &self,
        ui: &mut egui::Ui,
        doc: &Document,
        rect: Rect,
        can_pick: bool,
        response: &egui::Response,
        events: &mut ViewportEvents,
    ) {
        for f in &doc.features {
            let Some(corners) = self.plane_corners(doc, f, rect) else { continue };
            let ink = theme::highlight().gamma_multiply(if doc.selection == Some(Selection::Feature(f.id)) {
                1.0
            } else {
                0.6
            });
            let painter = ui.painter().with_clip_rect(rect);
            painter.add(egui::Shape::closed_line(corners.to_vec(), egui::Stroke::new(1.25, ink)));
            let label =
                painter.text(corners[2], egui::Align2::LEFT_BOTTOM, &f.name, theme::font(theme::text::SMALL), ink);
            let response_label = ui.interact(label, ui.id().with(("reference plane label", f.id)), Sense::hover());
            response_label.widget_info(|| {
                egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("{} in the view", f.name))
            });
            if can_pick
                && self.hover.is_none()
                && response.clicked_by(egui::PointerButton::Primary)
                && let Some(pos) = response.interact_pointer_pos()
                && on_outline(&corners, pos)
            {
                events.clicked = None;
                events.clicked_reference = None;
                events.actions.push(AppAction::Select(Some(Selection::Feature(f.id))));
                break;
            }
        }
    }

    /// Each visible plane's name, near its far corner. The tree rows hold the plain names,
    /// so what a screen reader finds here says where it is.
    fn paint_plane_names(&self, ui: &mut egui::Ui, scene: &ReferenceScene, rect: Rect) {
        for (plane, at) in scene.labels(&self.camera, rect) {
            let name = plane.label();
            let painter = ui.painter().with_clip_rect(rect);
            let ink = theme::scene_muted(self.dark_scene());
            let shown = painter.text(at, Align2::RIGHT_TOP, name, theme::font(theme::text::SMALL), ink);
            let response = ui.interact(shown, ui.id().with(("plane name", name)), Sense::hover());
            let description = format!("{name} in the view");
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &description));
        }
    }

    fn paint_hud(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        events: &mut ViewportEvents,
        sketch_dimensions: Option<bool>,
        target: crate::graphics::ViewTarget,
        display: DisplayMode,
    ) {
        let current = crate::graphics::CurrentView { display, ..crate::graphics::CurrentView::of(self) };
        self.navigation_bar.show(
            ui,
            rect,
            &mut self.camera,
            current,
            self.preset,
            self.graphics_tier,
            (self.appearance.background, self.scene.unwrap_or_default()),
            &mut self.references,
            &mut self.all_dimensions,
            sketch_dimensions,
            target,
            self.section_active,
            events,
        );
    }

    fn paint_view_cube(&mut self, ui: &mut egui::Ui, rect: Rect, events: &mut ViewportEvents) {
        let size = 84.0;
        let center = pos2(rect.right() - 18.0 - size / 2.0, rect.top() + self.top_inset + 20.0 + size / 2.0);
        let area = Rect::from_center_size(center, Vec2::splat(size + 16.0));
        let resp = ui.interact(area, ui.id().with("view_cube"), Sense::click());
        let view = self.camera.view();
        let half = size * 0.31;
        let project = |p: Vec3| {
            let v = view.transform_vector3(p);
            (center + vec2(v.x, -v.y) * half, v.z)
        };
        let painter = ui.painter();
        let mut faces: Vec<CubeFace<'_>> = Vec::new();
        for (sv, n, label) in CUBE_FACES {
            let u = if n.z.abs() > 0.5 { Vec3::X } else { Vec3::Z.cross(n).normalize() };
            let v = n.cross(u);
            let corners = [n + u + v, n - u + v, n - u - v, n + u - v];
            let projected: Vec<(Pos2, f32)> = corners.iter().map(|c| project(*c)).collect();
            let depth = projected.iter().map(|(_, z)| z).sum::<f32>() / 4.0;
            let facing = view.transform_vector3(n).z;
            faces.push((sv, n, label, projected.iter().map(|(p, _)| *p).collect(), depth, facing));
        }
        faces.sort_by(|a, b| a.4.total_cmp(&b.4));
        let pointer = resp.hover_pos();
        let mut hovered = None;
        for (sv, _, label, poly, _, facing) in &faces {
            if *facing <= 0.02 {
                continue;
            }
            let is_hover = pointer.is_some_and(|p| point_in_convex(p, poly));
            if is_hover {
                hovered = Some(*sv);
            }
            let shade = 0.82 + 0.18 * facing.clamp(0.0, 1.0);
            let base = if is_hover { theme::selection_bg() } else { theme::chip().gamma_multiply(shade) };
            painter.add(egui::Shape::convex_polygon(
                poly.clone(),
                base,
                Stroke::new(1.0, theme::line().gamma_multiply(1.2)),
            ));
            let c = poly.iter().fold(Vec2::ZERO, |a, p| a + p.to_vec2()) / 4.0;
            let alpha = (facing.clamp(0.0, 1.0) * 1.6).min(1.0);
            let col = if is_hover { theme::selection_ink() } else { theme::muted().gamma_multiply(alpha) };
            let font = theme::font_semibold(6.5 + 1.5 * facing.clamp(0.0, 1.0));
            painter.text(c.to_pos2(), Align2::CENTER_CENTER, label, font, col);
        }
        self.cube_hover = hovered;
        if let Some(sv) = hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                events.set_view = Some(sv);
            }
        }
    }

    fn paint_graphics_details(
        &self,
        ui: &mut egui::Ui,
        rect: Rect,
        measurement: Option<&str>,
        triangles: Option<usize>,
    ) {
        let mut details = Vec::new();
        if self.graphics.show_view_angles {
            let yaw = self.camera.yaw.to_degrees();
            let pitch = self.camera.pitch.to_degrees();
            details.push(format!("Yaw {yaw:.1}° · Pitch {pitch:.1}°"));
        }
        if self.graphics.show_frame_rate {
            ui.ctx().request_repaint();
            if self.frame_ms > 0.0 {
                let mut rate = format!("{:.0} FPS", 1000.0 / self.frame_ms);
                if self.graphics.frame_rate_details {
                    rate.push_str(&format!(" · {:.1} ms", self.frame_ms));
                    if let Some(triangles) = triangles {
                        rate.push_str(&format!(" · {triangles} triangles"));
                    }
                }
                details.push(rate);
            }
        }
        if let Some(measurement) = measurement {
            details.push(measurement.to_owned());
        }
        if !details.is_empty() {
            let painter = ui.painter().with_clip_rect(rect);
            let galley = painter.layout_no_wrap(details.join("\n"), theme::font(theme::text::SMALL), theme::ink());
            let size = galley.size() + vec2(16.0, 10.0);
            let r = Rect::from_min_size(rect.right_bottom() - vec2(size.x + 14.0, size.y + HUD_BAND), size);
            painter.rect(
                r,
                CornerRadius::same(theme::RADIUS),
                theme::hud_bg(),
                Stroke::new(1.0, theme::line()),
                StrokeKind::Inside,
            );
            painter.galley(r.min + vec2(8.0, 5.0), galley, theme::ink());
        }
    }

    fn paint_pills(&self, ui: &mut egui::Ui, rect: Rect, hover_label: Option<&str>, display: DisplayMode) {
        let grid_spacing = self.grid_spacing(rect);
        let rect = Rect::from_min_max(rect.min, rect.max - vec2(0.0, 44.0));
        let proj = if self.camera.orthographic { "Orthographic" } else { "Perspective" };
        let text = format!("mm · {} · {} · {} · {}", self.camera.view_name, display.label(), self.preset.label(), proj);
        let painter = ui.painter();
        let galley = painter.layout_no_wrap(text, theme::font(theme::text::SMALL), theme::muted());
        let size = galley.size() + vec2(18.0, 7.0);
        let r = Rect::from_min_size(pos2(rect.left() + 82.0, rect.bottom() - 12.0 - size.y), size);
        painter.rect_filled(r, theme::radii().pill, theme::hud_bg());
        painter.galley(r.center() - galley.size() / 2.0, galley, theme::muted());

        if let Some(spacing) = grid_spacing {
            let galley = painter.layout_no_wrap(spacing.label(), theme::font(theme::text::SMALL), theme::muted());
            let size = galley.size() + vec2(18.0, 7.0);
            let r = Rect::from_min_size(pos2(r.right() + 6.0, r.top()), size);
            painter.rect_filled(r, theme::radii().pill, theme::hud_bg());
            painter.galley(r.center() - galley.size() / 2.0, galley, theme::muted());
            let response = ui.interact(r, ui.id().with("grid readout"), Sense::hover());
            let description = spacing.description();
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &description));
            response.on_hover_text(&description);
        }

        let Some(label) = hover_label else { return };
        let painter = ui.painter();
        let color = if label == MODEL_HINT { theme::muted() } else { theme::ink() };
        let label = label.to_owned();
        let galley = painter.layout_no_wrap(label, theme::font(theme::text::SMALL), color);
        let size = galley.size() + vec2(18.0, 7.0);
        let r = Rect::from_min_size(pos2(rect.right() - 14.0 - size.x, rect.bottom() - 12.0 - size.y), size);
        painter.rect_filled(r, theme::radii().pill, theme::hud_bg());
        painter.galley(r.center() - galley.size() / 2.0, galley, color);
    }
}

/// What the right-hand pill says in a part with nothing under the pointer.
const MODEL_HINT: &str = "Hover a face, edge or vertex";

fn point_in_convex(p: Pos2, poly: &[Pos2]) -> bool {
    let mut sign = 0.0_f32;
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        let cross = (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
        if sign == 0.0 {
            sign = cross;
        } else if sign * cross < 0.0 {
            return false;
        }
    }
    true
}

/// Priority: a vertex within 7 px, then an edge within 5 px, then the face
/// under the cursor.
fn decode_pick(sample: &PickSample, cx: u32, cy: u32, filter: PickFilter) -> Option<Picked> {
    if sample.data.is_empty() {
        return None;
    }
    let mut best_vertex: Option<(i32, u32)> = None;
    let mut best_edge: Option<(i32, u32)> = None;
    let mut best_face: Option<(i32, u32)> = None;
    for dy in -7i32..=7 {
        for dx in -7i32..=7 {
            let (x, y) = (cx as i32 + dx, cy as i32 + dy);
            if x < 0 || y < 0 {
                continue;
            }
            let Some(v) = sample.at(x as u32, y as u32) else { continue };
            let d2 = dx * dx + dy * dy;
            match v >> render::KIND_SHIFT {
                3 if filter.edges && d2 <= 49 && best_vertex.is_none_or(|(bd, _)| d2 < bd) => {
                    best_vertex = Some((d2, v))
                }
                2 if filter.edges && d2 <= 25 && best_edge.is_none_or(|(bd, _)| d2 < bd) => best_edge = Some((d2, v)),
                1 if (filter.faces || filter.bodies) && d2 <= 49 && best_face.is_none_or(|(bd, _)| d2 < bd) => {
                    best_face = Some((d2, v))
                }
                _ => {}
            }
        }
    }
    if let Some((_, v)) = best_vertex {
        return Picked::decode(v);
    }
    if let Some((_, v)) = best_edge {
        return Picked::decode(v);
    }
    if !filter.edges
        && filter.faces
        && let Some((_, v)) = best_face
    {
        return Picked::decode(v);
    }
    sample
        .at(cx, cy)
        .and_then(Picked::decode)
        .filter(|picked| filter.permits(*picked))
        .or_else(|| (!filter.edges).then_some(best_face).flatten().and_then(|(_, v)| Picked::decode(v)))
}

/// How far along the segment from `a`, which is inside `rect`, to `b` it stays inside,
/// from 0 to 1.
fn last_inside(a: Pos2, b: Pos2, rect: Rect) -> f32 {
    let d = b - a;
    let mut t: f32 = 1.0;
    for (start, delta, lo, hi) in [(a.x, d.x, rect.left(), rect.right()), (a.y, d.y, rect.top(), rect.bottom())] {
        if delta > 0.0 {
            t = t.min((hi - start) / delta);
        } else if delta < 0.0 {
            t = t.min((lo - start) / delta);
        }
    }
    t.max(0.0)
}
