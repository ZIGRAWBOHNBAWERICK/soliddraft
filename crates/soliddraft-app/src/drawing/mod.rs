//! Drawings: 2D sheets of the part with views, dimensions and notes, as a document that
//! opens in a tab beside the part. The sheet canvas, the drawing workspaces, the drawing
//! tree, the PropertyManagers and the automatic update live here; the model types come
//! from `soliddraft-drawing`.
//!
//! Hooks into the shell are small: `Tab::Drawing` in `app.rs`, the palette registry,
//! one `AppAction::Drawing` variant and one `DrawingState` field in `state.rs`.

pub mod canvas;
pub mod document;
pub mod part;
pub mod properties_d3;
pub mod properties_drawing;
pub mod reference;
pub mod revision_review;
pub mod sheets;
pub mod tools;
pub mod tree_drawing;

pub use document::DrawingDoc;
use part::PartContext;
pub use reference::{LinkState, ModelLink, RepairDialog};
pub use soliddraft_drawing::SHEET;
use soliddraft_drawing::display::{self, Owner};
use soliddraft_drawing::export;
use soliddraft_drawing::library;
use soliddraft_drawing::measure::{Pick, Proposal};
use soliddraft_drawing::project::{self, Projected};

use crate::app::Tab;
use crate::behind::{Again, Asked, Over, Shown};
use crate::command_line::{Status, StatusNote};
use crate::document::Document;
use crate::state::{AppState, NoteKind};
use egui_dock::DockState;
use soliddraft_document::DocumentId;
use soliddraft_drawing::{
    AccuracyCounts, Anchor, Annotation, AnnotationId, AnnotationKind, AnnotationState, Command, ContentHash, DatumRef,
    DocKind, DocRef, Drawing, DrawingMeta, FoldDirection, GdtCharacteristic, Lay, LinearOrientation, MaterialCondition,
    Projection, Scale, SetKind, StyleOverrides, SurfaceProcess, View, ViewId, ViewKind,
};
use soliddraft_kernel_api::Point2;
use soliddraft_kernel_api::drawing::StandardView;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use web_time::Instant;

/// How long a drawing's message stays on the bottom bar.
const MESSAGE_ON_BAR: std::time::Duration = std::time::Duration::from_secs(8);

/// The drawing's workspaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawingTab {
    Views,
    Annotate,
    Sheet,
    View,
    Assistant,
}

impl DrawingTab {
    pub const EDIT_SUITE: [Self; 4] = [Self::Views, Self::Annotate, Self::Sheet, Self::View];

    pub fn id(self) -> &'static str {
        match self {
            Self::Views => "views",
            Self::Annotate => "annotate",
            Self::Sheet => "sheet",
            Self::View => "view",
            Self::Assistant => "assistant",
        }
    }

    pub const ALL: [DrawingTab; 5] =
        [DrawingTab::Views, DrawingTab::Annotate, DrawingTab::Sheet, DrawingTab::View, DrawingTab::Assistant];

    pub fn label(&self) -> &'static str {
        match self {
            DrawingTab::Views => "Views",
            DrawingTab::Annotate => "Annotate",
            DrawingTab::Sheet => "Sheet",
            DrawingTab::View => "View",
            DrawingTab::Assistant => "Assistant",
        }
    }
}

/// What a new view is placed as.
#[derive(Clone, Debug, PartialEq)]
pub enum PlaceKind {
    /// A base view of a standard orientation.
    Standard(StandardView),
    /// A view folded off a parent; the direction follows the pointer.
    Projected { parent: ViewId },
    /// The flat pattern of a sheet metal part.
    FlatPattern,
}

/// The sheet canvas tools, small state machines driven by clicks.
#[derive(Clone, Debug, PartialEq)]
pub enum DrawingTool {
    Select,
    PlaceView(PlaceKind),
    SmartDimension,
    Note,
    HoleCallout,
    CentreMark,
    /// The bevel and adjacent edge in a profile view, then a placement.
    Chamfer,
    /// Two parallel edges in one view.
    Centreline,
    /// The edge where a fillet weld goes, then a placement.
    Weld,
    /// A view showing the holes face-on, then a table position.
    HoleTable,
    /// A flat pattern view, then a table position.
    BendTable,
    /// Picking a new entity for a lost end of an annotation.
    Reattach {
        annotation: AnnotationId,
        end: usize,
    },
    /// A section view: two clicks draw the cutting line on the parent, a third places
    /// the view. With `replace`, the clicks redraw an existing section's line.
    Section {
        replace: Option<ViewId>,
    },
    /// A detail view: a click for the centre, one for the radius (or several for a
    /// profile), one to place.
    Detail,
    /// A break: two clicks on a view mark the stretch left out.
    Break,
    /// A half section: two clicks on a view mark its symmetry axis.
    HalfSection,
    /// An auxiliary view: click the reference edge, then place.
    Auxiliary,
    /// Crop a view to a rectangle: two corners.
    Crop,
    /// A broken-out section: a click for the centre and one for the radius.
    BrokenOut,
    /// Ordinate, baseline or chain dimensions: pick the points, click to place.
    DimensionSet(SetKind),
    /// A feature control frame: click an edge, then where the frame goes.
    Gdt,
    /// A datum feature symbol: click an edge, then where the letter goes.
    Datum,
    /// A surface finish symbol: click a surface's edge, then where the symbol goes.
    SurfaceFinish,
    /// A revision symbol: click an edge or a place, then where the triangle goes.
    RevisionSymbol,
}

impl DrawingTool {
    pub fn label(&self) -> &'static str {
        match self {
            DrawingTool::Select => "Select",
            DrawingTool::PlaceView(PlaceKind::Standard(_)) => "Model view",
            DrawingTool::PlaceView(PlaceKind::Projected { .. }) => "Projected view",
            DrawingTool::PlaceView(PlaceKind::FlatPattern) => "Flat pattern",
            DrawingTool::SmartDimension => "Smart dimension",
            DrawingTool::Note => "Note",
            DrawingTool::HoleCallout => "Hole callout",
            DrawingTool::CentreMark => "Centre mark",
            DrawingTool::Chamfer => "Chamfer dimension",
            DrawingTool::Centreline => "Centreline",
            DrawingTool::Weld => "Weld symbol",
            DrawingTool::HoleTable => "Hole table",
            DrawingTool::BendTable => "Bend table",
            DrawingTool::Reattach { .. } => "Reattach",
            DrawingTool::Section { replace: None } => "Section view",
            DrawingTool::Section { replace: Some(_) } => "Redraw cutting line",
            DrawingTool::Detail => "Detail view",
            DrawingTool::Break => "Break view",
            DrawingTool::HalfSection => "Half section",
            DrawingTool::Auxiliary => "Auxiliary view",
            DrawingTool::Crop => "Crop view",
            DrawingTool::BrokenOut => "Broken-out section",
            DrawingTool::DimensionSet(SetKind::Ordinate) => "Ordinate dimensions",
            DrawingTool::DimensionSet(SetKind::Baseline) => "Baseline dimensions",
            DrawingTool::DimensionSet(SetKind::Chain) => "Chain dimensions",
            DrawingTool::Gdt => "Geometric tolerance",
            DrawingTool::Datum => "Datum feature",
            DrawingTool::SurfaceFinish => "Surface finish",
            DrawingTool::RevisionSymbol => "Revision symbol",
        }
    }

    /// True for the tools that draw or place something view by view: their prompt
    /// comes from the draft's stage rather than from the pick count.
    pub fn is_derived(&self) -> bool {
        matches!(
            self,
            DrawingTool::Section { .. }
                | DrawingTool::Detail
                | DrawingTool::Auxiliary
                | DrawingTool::Crop
                | DrawingTool::BrokenOut
                | DrawingTool::Break
                | DrawingTool::HalfSection
        )
    }

    /// True for the tools that place a symbol with an anchor and a placement click.
    pub fn is_symbol(&self) -> bool {
        matches!(self, DrawingTool::Gdt | DrawingTool::Datum | DrawingTool::SurfaceFinish | DrawingTool::RevisionSymbol)
    }

    /// True for the tools that place what is typed among their properties: a symbol's values, or
    /// how deep to cut.
    fn takes_values(&self) -> bool {
        self.is_symbol() || *self == DrawingTool::BrokenOut
    }

    /// What the status pill tells the user to do next. `picks` is the number of picks
    /// or clicks made so far; `pending` is true while a derived view waits for its place.
    pub fn prompt(&self, picks: usize) -> String {
        self.prompt_at(picks, false)
    }

    /// See [`prompt`](Self::prompt).
    pub fn prompt_at(&self, picks: usize, pending: bool) -> String {
        match self {
            DrawingTool::Select => String::new(),
            DrawingTool::PlaceView(PlaceKind::Standard(v)) => {
                format!("{}: click to place. Esc cancels.", project::standard_label(*v))
            }
            DrawingTool::PlaceView(PlaceKind::Projected { .. }) => {
                "Click to place. Esc cancels. The view folds off its parent; hold Ctrl to break alignment.".into()
            }
            DrawingTool::PlaceView(PlaceKind::FlatPattern) => {
                "Flat pattern · click to place; in an assembly drawing, click the sheet metal part. Esc cancels.".into()
            }
            DrawingTool::BendTable => {
                if picks > 0 {
                    "Bend table · click to place the table".into()
                } else {
                    "Bend table · click a flat pattern view".into()
                }
            }
            DrawingTool::SmartDimension => match picks {
                0 => "Smart dimension · pick an edge, circle, arc, two edges or two ends".into(),
                _ => "Smart dimension · pick a second item, or click to place".into(),
            },
            DrawingTool::Note => "Note · click an edge for a leader, or anywhere for plain text".into(),
            DrawingTool::HoleCallout => "Hole callout · click a hole circle seen face-on".into(),
            DrawingTool::CentreMark => "Centre mark · click a circle seen face-on".into(),
            DrawingTool::Chamfer => match picks {
                0 => "Chamfer · pick the bevel edge in a profile view".into(),
                1 | 2 => "Chamfer · pick the adjoining edge that defines the angle".into(),
                _ => "Chamfer · click to place the dimension".into(),
            },
            DrawingTool::Centreline => {
                if picks == 0 {
                    "Centreline · pick one of two parallel edges".into()
                } else {
                    "Centreline · pick the other edge in the same view".into()
                }
            }
            DrawingTool::Weld => {
                if picks == 0 {
                    "Weld · pick a joint edge".into()
                } else {
                    "Weld · click to place the fillet weld symbol".into()
                }
            }
            DrawingTool::HoleTable => {
                if picks > 0 {
                    "Hole table · click to place the table".into()
                } else {
                    "Hole table · click a view that shows circular holes face-on".into()
                }
            }
            DrawingTool::Reattach { .. } => "Reattach · click a new edge or point for the lost end marked ×".into(),
            DrawingTool::Section { .. } if pending => {
                "Section · click to place along the alignment. F flips the direction, Ctrl frees the view.".into()
            }
            DrawingTool::Section { .. } => match picks {
                0 => "Section · click where the cutting line starts; circle centres snap".into(),
                _ => "Section · move for a horizontal or vertical line, click to finish it".into(),
            },
            DrawingTool::Break => match picks {
                0 => "Break · click on a view where the stretch to leave out starts".into(),
                _ => "Break · click where it ends; the longer move picks horizontal or vertical".into(),
            },
            DrawingTool::HalfSection => match picks {
                0 => "Half section · click a point on the view's symmetry axis; circle centres snap".into(),
                _ => "Half section · click a second point on the axis".into(),
            },
            DrawingTool::Detail if pending => "Detail · click to place the magnified view".into(),
            DrawingTool::Detail => match picks {
                0 => "Detail · click the centre of the region on a view".into(),
                1 => "Detail · move for the radius, click to finish the circle".into(),
                _ => "Detail · click more corners; click the first corner or press Enter to close".into(),
            },
            DrawingTool::Auxiliary if pending => {
                "Auxiliary · click to place. F looks from the other side of the edge.".into()
            }
            DrawingTool::Auxiliary => "Auxiliary · click the reference edge; the view unfolds square to it".into(),
            DrawingTool::Crop => match picks {
                0 => "Crop · click the first corner of the region to keep".into(),
                _ => "Crop · click the opposite corner".into(),
            },
            DrawingTool::BrokenOut => match picks {
                0 => "Broken-out · click the centre of the region to cut away".into(),
                _ => "Broken-out · move for the radius, click to cut".into(),
            },
            DrawingTool::DimensionSet(_) => match picks {
                0 => "Pick the origin: an edge end, a circle centre or an edge".into(),
                1 => "Pick the points to dimension; click away from the edges to place".into(),
                _ => "Pick more points, or click away from the edges to place".into(),
            },
            DrawingTool::Gdt => match picks {
                0 => "Geometric tolerance · click the toleranced edge, or anywhere for a free frame".into(),
                _ => "Geometric tolerance · click where the frame goes".into(),
            },
            DrawingTool::Datum => match picks {
                0 => "Datum · click the edge of the datum feature".into(),
                _ => "Datum · click where the letter goes".into(),
            },
            DrawingTool::SurfaceFinish => match picks {
                0 => "Surface finish · click the surface's edge".into(),
                _ => "Surface finish · click where the symbol goes".into(),
            },
            DrawingTool::RevisionSymbol => match picks {
                0 => "Revision symbol · click the changed edge, or anywhere for a free symbol".into(),
                _ => "Revision symbol · click where the triangle goes".into(),
            },
        }
    }
}

/// What is selected on the sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawingSel {
    View(ViewId),
    Annotation(AnnotationId),
    /// The sheet format: border and title block.
    Format,
    /// The current sheet's revision table, made on the first revision.
    Revisions,
    /// The index of a hole table on the current sheet.
    HoleTable(usize),
    /// The model reference: the part the drawing shows.
    Model,
    /// The revision review of the saved drawing and its comment.
    Review,
}

/// A feature control frame being built or edited.
#[derive(Clone, Debug, PartialEq)]
pub struct GdtDraft {
    pub characteristic: GdtCharacteristic,
    pub tolerance: f64,
    pub diameter: bool,
    pub material: MaterialCondition,
    pub datums: Vec<DatumRef>,
}

impl Default for GdtDraft {
    fn default() -> Self {
        GdtDraft {
            characteristic: GdtCharacteristic::Position,
            tolerance: 0.1,
            diameter: true,
            material: MaterialCondition::Regardless,
            datums: vec![DatumRef::new("A")],
        }
    }
}

impl GdtDraft {
    pub fn body(&self) -> AnnotationKind {
        let datums = if self.characteristic.takes_datums() == Some(false) { Vec::new() } else { self.datums.clone() };
        AnnotationKind::Gdt {
            characteristic: self.characteristic,
            tolerance: self.tolerance,
            diameter: self.diameter,
            material: self.material,
            datums,
        }
    }

    pub fn from_body(body: &AnnotationKind) -> Option<GdtDraft> {
        match body {
            AnnotationKind::Gdt { characteristic, tolerance, diameter, material, datums } => Some(GdtDraft {
                characteristic: *characteristic,
                tolerance: *tolerance,
                diameter: *diameter,
                material: *material,
                datums: datums.clone(),
            }),
            _ => None,
        }
    }
}

/// A surface finish symbol being built or edited.
#[derive(Clone, Debug, PartialEq)]
pub struct FinishDraft {
    pub text: String,
    pub process: SurfaceProcess,
    pub method: String,
    pub lay: Option<Lay>,
    pub allowance: String,
    pub all_around: bool,
}

impl Default for FinishDraft {
    fn default() -> Self {
        FinishDraft {
            text: "Ra 1.6".into(),
            process: SurfaceProcess::Removal,
            method: String::new(),
            lay: None,
            allowance: String::new(),
            all_around: false,
        }
    }
}

impl FinishDraft {
    pub fn body(&self) -> AnnotationKind {
        AnnotationKind::SurfaceFinish {
            text: self.text.clone(),
            process: self.process,
            method: self.method.clone(),
            lay: self.lay,
            allowance: self.allowance.clone(),
            all_around: self.all_around,
        }
    }

    pub fn from_body(body: &AnnotationKind) -> Option<FinishDraft> {
        match body {
            AnnotationKind::SurfaceFinish { text, process, method, lay, allowance, all_around } => Some(FinishDraft {
                text: text.clone(),
                process: *process,
                method: method.clone(),
                lay: *lay,
                allowance: allowance.clone(),
                all_around: *all_around,
            }),
            _ => None,
        }
    }
}

/// A revision row being written.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct RevisionDraft {
    pub revision: String,
    pub description: String,
    pub date: String,
    pub approved: String,
}

/// A derived view computed and waiting for its place on the sheet.
#[derive(Clone, Debug)]
pub struct PendingDerived {
    pub view: View,
    pub projected: Projected,
    pub sheet: usize,
}

/// The shape of a section's cutting line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CutMode {
    /// One straight line, horizontal or vertical.
    #[default]
    Straight,
    /// Legs through the clicked centres joined by square jogs, which cut nothing.
    Offset,
    /// Two legs about a pivot: the second is revolved into the plane of the first.
    Aligned,
}

/// What the derived-view and symbol tools hold between clicks, and the settings they
/// keep from one use to the next.
#[derive(Clone, Debug)]
pub struct ToolDraft {
    /// The view the tool works in, chosen by the first click.
    pub view: Option<ViewId>,
    /// Points clicked so far, in that view's millimetres: a cutting line's start, a
    /// circle's centre, a profile's corners, a crop's first corner.
    pub points: Vec<Point2>,
    /// Section and auxiliary: look the other way.
    pub flip: bool,
    /// Section: the cutting line runs horizontally; false for vertically. Follows the
    /// pointer until the line is finished.
    pub horizontal: bool,
    /// Section: the hatch pattern the cut faces get; `None` for the library's first.
    pub hatch: Option<String>,
    /// Whether the section being placed draws only the faces it cuts.
    pub cut_only: bool,
    /// Section: a straight, offset or aligned cutting line.
    pub cut: CutMode,
    /// Detail: magnification relative to the parent.
    pub factor: f64,
    /// Detail: a drawn profile instead of a circle.
    pub profile: bool,
    /// Detail: the sheet the view goes to; `None` for the current one.
    pub target_sheet: Option<usize>,
    /// Broken-out: how deep the cut goes, in model millimetres.
    pub depth: f64,
    /// Dimension sets: the direction measured in.
    pub orientation: LinearOrientation,
    /// Picks so far: dimension set points, or a symbol's anchor.
    pub anchors: Vec<Anchor>,
    /// Chamfer measurement after both profile edges have been picked.
    pub chamfer: Option<soliddraft_drawing::Dimension>,
    /// The feature control frame being built.
    pub gdt: GdtDraft,
    /// The next datum's letter; empty for the drawing's next one.
    pub datum: String,
    /// The surface finish being built.
    pub finish: FinishDraft,
    /// The revision a symbol marks; empty for the drawing's current one.
    pub revision: String,
    /// The revision row being written.
    pub revision_row: RevisionDraft,
    /// A derived view computed and waiting for its place.
    pub pending: Option<PendingDerived>,
}

impl Default for ToolDraft {
    fn default() -> Self {
        ToolDraft {
            view: None,
            points: Vec::new(),
            flip: false,
            horizontal: false,
            hatch: None,
            cut_only: false,
            cut: CutMode::Straight,
            factor: 2.0,
            profile: false,
            target_sheet: None,
            depth: 10.0,
            orientation: LinearOrientation::Horizontal,
            anchors: Vec::new(),
            chamfer: None,
            gdt: GdtDraft::default(),
            datum: String::new(),
            finish: FinishDraft::default(),
            revision: String::new(),
            revision_row: RevisionDraft::default(),
            pending: None,
        }
    }
}

impl ToolDraft {
    fn clear_view_picks(&mut self) {
        self.view = None;
        self.points.clear();
    }

    /// Forgets the clicks of the current use, keeping the settings.
    pub fn reset(&mut self) {
        self.clear_view_picks();
        self.anchors.clear();
        self.chamfer = None;
        self.pending = None;
        self.flip = false;
        self.target_sheet = None;
    }

    /// How many clicks or picks the current use has made.
    pub fn stage(&self) -> usize {
        self.points.len().max(self.anchors.len())
    }
}

/// The New drawing PropertyManager, open on the part.
#[derive(Clone, Debug, PartialEq)]
pub struct NewDrawing {
    pub template: String,
    /// `None` fits the part to the sheet.
    pub scale: Option<Scale>,
    pub projection: Projection,
    pub views: Vec<(StandardView, bool)>,
    pub error: Option<String>,
}

impl NewDrawing {
    pub fn new() -> NewDrawing {
        let t = library::template("iso-a3");
        NewDrawing {
            template: t.id.clone(),
            scale: None,
            projection: t.projection(),
            views: vec![
                (StandardView::Front, true),
                (StandardView::Top, true),
                (StandardView::Left, true),
                (StandardView::Isometric, true),
                (StandardView::Right, false),
                (StandardView::Back, false),
                (StandardView::Bottom, false),
            ],
            error: None,
        }
    }

    pub fn set_template(&mut self, id: &str) {
        let t = library::template(id);
        self.template = t.id.clone();
        self.projection = t.projection();
    }
}

impl Default for NewDrawing {
    fn default() -> Self {
        NewDrawing::new()
    }
}

/// A view being placed: its projection at the pointer.
#[derive(Clone, Debug)]
pub struct PendingView {
    pub view: View,
    pub projected: Projected,
    pub direction: Option<FoldDirection>,
    pub aligned: bool,
}

/// A drag of a view or an annotation on the sheet.
#[derive(Clone, Debug)]
pub struct Drag {
    pub target: DrawingSel,
    pub origin: Point2,
    pub start_pointer: Point2,
    pub moved: bool,
}

/// Inline editing of a note's text.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteEdit {
    pub annotation: AnnotationId,
    pub text: String,
    pub focus: bool,
}

/// The 2D camera of the sheet canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera2 {
    /// Sheet point at the centre of the canvas.
    pub centre: Point2,
    /// Pixels per sheet millimetre.
    pub ppm: f32,
}

impl Default for Camera2 {
    fn default() -> Self {
        Camera2 { centre: Point2::new(210.0, 148.5), ppm: 2.0 }
    }
}

impl Camera2 {
    pub fn to_screen(&self, rect: egui::Rect, p: Point2) -> egui::Pos2 {
        let c = rect.center();
        egui::pos2(c.x + (p.u - self.centre.u) as f32 * self.ppm, c.y - (p.v - self.centre.v) as f32 * self.ppm)
    }

    pub fn to_sheet(&self, rect: egui::Rect, pos: egui::Pos2) -> Point2 {
        let c = rect.center();
        Point2::new(
            self.centre.u + f64::from((pos.x - c.x) / self.ppm),
            self.centre.v - f64::from((pos.y - c.y) / self.ppm),
        )
    }

    /// Fits the paper into the rect with a margin.
    pub fn fit(&mut self, rect: egui::Rect, paper: (f64, f64)) {
        let pad = 28.0;
        let sx = (rect.width() - 2.0 * pad) / paper.0 as f32;
        let sy = (rect.height() - 2.0 * pad) / paper.1 as f32;
        self.ppm = sx.min(sy).max(0.05);
        self.centre = Point2::new(paper.0 / 2.0, paper.1 / 2.0);
    }

    /// Zooms about a screen point.
    pub fn zoom_at(&mut self, rect: egui::Rect, pos: egui::Pos2, factor: f32) {
        let before = self.to_sheet(rect, pos);
        self.ppm = (self.ppm * factor).clamp(0.05, 200.0);
        let after = self.to_sheet(rect, pos);
        self.centre = Point2::new(self.centre.u + before.u - after.u, self.centre.v + before.v - after.v);
    }
}

/// The open drawing with everything the interface keeps beside the document.
pub struct DrawingSession {
    /// Distinguishes a reopened file from the previous session with the same file id.
    pub(crate) instance: DocumentId,
    pub doc: DrawingDoc,
    pub tab: DrawingTab,
    pub tool: DrawingTool,
    pub selection: Option<DrawingSel>,
    pub hover: Option<Owner>,
    pub hover_label: Option<String>,
    pub camera: Camera2,
    pub canvas_rect: egui::Rect,
    pub sheet: usize,
    pub picks: Vec<Pick>,
    pub proposal: Option<Proposal>,
    pub pending: Option<PendingView>,
    /// Projections per fold direction while placing a projected view.
    pub fold_cache: HashMap<(ViewId, FoldDirection), (View, Projected)>,
    pub drag: Option<Drag>,
    pub note_edit: Option<NoteEdit>,
    title_draft: Option<Command>,
    pub cursor: Option<Point2>,
    pub show_grid: bool,
    pub snap: bool,
    pub needs_fit: bool,
    pub message: Option<(String, Instant)>,
    /// A refusal not yet shown where the user is looking.
    pub(crate) answer: Option<(String, crate::state::NoteKind)>,
    /// Where exports go without asking; set by automation.
    pub export_dir: Option<PathBuf>,
    pub last_export: Option<PathBuf>,
    /// The part's mesh version the drawing last looked at.
    pub seen_version: u64,
    /// What bringing in the part's manufacturing information did when the drawing was
    /// made: the items drawn and the ones no view could carry.
    pub requirements: soliddraft_drawing::PmiReport,
    /// Rows expanded in the drawing tree.
    pub expanded: std::collections::HashSet<ViewId>,
    pub annotations_open: bool,
    /// The annotation selected in the Needs attention list.
    pub attention_focus: Option<AnnotationId>,
    /// The derived-view and symbol tools' state.
    pub draft: ToolDraft,
    /// The sheet name being edited in the sheet strip or panel.
    pub sheet_rename: Option<(usize, String)>,
    /// Where the model is and whether it moved on, as last resolved.
    pub link: Option<ModelLink>,
    /// The part document the session has synced with. A part that becomes the model
    /// after the drawing opened (opened from its file) is first contact: the drawing
    /// keeps its pinned views and offers a Rebuild instead of updating by itself.
    pub part_seen: Option<DocumentId>,
    /// How long the views of a drawing of an assembly took to work out last.
    pub(crate) redraw_took: Option<std::time::Duration>,
    /// The saved drawing compared against an earlier revision of its part, with the
    /// review comment being written or read.
    pub review: Option<revision_review::RevisionReview>,
}

impl DrawingSession {
    pub fn new(doc: DrawingDoc) -> DrawingSession {
        DrawingSession {
            instance: DocumentId::new(),
            doc,
            tab: DrawingTab::Views,
            tool: DrawingTool::Select,
            selection: None,
            hover: None,
            hover_label: None,
            camera: Camera2::default(),
            canvas_rect: egui::Rect::NOTHING,
            sheet: 0,
            picks: Vec::new(),
            proposal: None,
            pending: None,
            fold_cache: HashMap::new(),
            drag: None,
            note_edit: None,
            title_draft: None,
            cursor: None,
            show_grid: false,
            snap: true,
            needs_fit: true,
            message: None,
            answer: None,
            export_dir: None,
            last_export: None,
            seen_version: 0,
            requirements: Default::default(),
            expanded: std::collections::HashSet::new(),
            annotations_open: true,
            attention_focus: None,
            draft: ToolDraft::default(),
            sheet_rename: None,
            link: None,
            part_seen: None,
            redraw_took: None,
            review: None,
        }
    }

    /// What the drawing is called: as its file, and until it has one as its model's file,
    /// which is the name the save dialog proposes. A save keeps the name unless the user
    /// types another.
    pub fn title(&self) -> String {
        self.doc.name().unwrap_or_else(|| "Drawing1".into())
    }

    /// Shows `text` as it is: what was done, or what to do next.
    pub fn say(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), Instant::now()));
    }

    /// Shows why something was refused, or what to do first, in the user's words: on the
    /// status bar, and where the user is looking.
    pub fn refuse(&mut self, why: impl AsRef<str>) {
        let why = crate::geometry_message::for_user(why.as_ref());
        self.answer = Some((why.clone(), crate::state::NoteKind::Refused));
        self.say(why);
    }

    fn commit_title_draft(&mut self) -> Result<(), String> {
        if let Some(command) = self.title_draft.take() {
            self.doc.apply(command, None)?;
        }
        Ok(())
    }

    fn show_sheet(&mut self, sheet: usize) {
        if sheet < self.doc.drawing.sheets.len() && sheet != self.sheet {
            self.sheet = sheet;
            self.needs_fit = true;
            self.selection = None;
            self.note_edit = None;
            self.title_draft = None;
            self.sheet_rename = None;
        }
    }

    pub fn set_tool(&mut self, tool: DrawingTool) {
        self.tool = tool;
        self.picks.clear();
        self.proposal = None;
        self.pending = None;
        self.fold_cache.clear();
        self.draft.reset();
        if let DrawingTool::Section { replace: Some(id) } = self.tool
            && let Some(section) = self.doc.drawing.view(id)
            && let ViewKind::Section { parent, flip, hatch, .. } = &section.kind
        {
            self.draft.cut_only = section.display.cut_only;
            self.draft.flip = *flip;
            self.draft.hatch.clone_from(hatch);
            if let Some(sheet) = project::sheet_of(&self.doc.drawing, *parent) {
                self.show_sheet(sheet);
            }
        }
    }

    /// Lets go of what the current tool has picked. The tool stays.
    pub(crate) fn release_picks(&mut self) {
        if self.tool != DrawingTool::Select {
            self.set_tool(self.tool.clone());
        }
    }

    /// The prompt of the current tool at its current stage.
    pub fn tool_prompt(&self) -> String {
        if matches!(self.tool, DrawingTool::HoleTable | DrawingTool::BendTable) {
            self.tool.prompt(usize::from(self.draft.view.is_some()))
        } else if self.tool.is_derived()
            || self.tool.is_symbol()
            || matches!(
                self.tool,
                DrawingTool::DimensionSet(_) | DrawingTool::Chamfer | DrawingTool::Centreline | DrawingTool::Weld
            )
        {
            self.tool.prompt_at(self.draft.stage(), self.draft.pending.is_some())
        } else {
            self.tool.prompt(self.picks.len())
        }
    }

    /// The current sheet's revision table, if it has one, as its index among the
    /// sheet's tables.
    pub fn revision_table_index(&self) -> Option<usize> {
        self.sheet().tables.iter().position(|t| t.kind == soliddraft_drawing::TableKind::Revision)
    }

    pub fn sheet(&self) -> &soliddraft_drawing::Sheet {
        &self.doc.drawing.sheets[self.sheet.min(self.doc.drawing.sheets.len() - 1)]
    }

    pub fn selected_annotation(&self) -> Option<&Annotation> {
        match self.selection {
            Some(DrawingSel::Annotation(id)) => self.doc.drawing.annotation(id),
            _ => None,
        }
    }

    pub fn selected_view(&self) -> Option<&View> {
        match self.selection {
            Some(DrawingSel::View(id)) => self.doc.drawing.view(id),
            _ => None,
        }
    }

    /// Sheet position of a model point in a view, for automation and the hover label.
    pub fn sheet_point(&self, view: ViewId, model: soliddraft_kernel_api::Vec3) -> Option<Point2> {
        let v = self.doc.drawing.view(view)?;
        let xf = self.doc.transforms.get(&view).copied().or(v.geometry.transform)?;
        let p = xf.point(model);
        Some(Point2::new(p.u + v.position.u, p.v + v.position.v))
    }

    /// Screen position of a sheet point, for automation.
    pub fn screen_of(&self, sheet: Point2) -> egui::Pos2 {
        self.camera.to_screen(self.canvas_rect, sheet)
    }

    /// Screen position of a model point seen in a view.
    pub fn screen_of_model(&self, view: ViewId, model: soliddraft_kernel_api::Vec3) -> Option<egui::Pos2> {
        self.sheet_point(view, model).map(|p| self.screen_of(p))
    }

    /// True while the drawing has stale views or annotations needing attention: the
    /// dot on the document tab.
    pub fn has_issues(&self) -> bool {
        !self.is_up_to_date() || self.doc.attention_count() > 0 || self.link_state() == LinkState::Missing
    }

    pub fn is_up_to_date(&self) -> bool {
        !self.doc.is_stale()
            && self.doc.drawing.sheets.iter().flat_map(|sheet| &sheet.views).all(|v| self.doc.view_is_up_to_date(v))
    }
}

/// The drawing side of the application state.
#[derive(Default)]
pub struct DrawingState {
    /// A per-document choice; the Edit Suite tree starts open.
    pub tree_hidden: bool,
    pub session: Option<DrawingSession>,
    pub new: Option<NewDrawing>,
    /// The open repair (or Replace model) dialog.
    pub repair: Option<RepairDialog>,
    /// True while the drawing tab is the active document: the ribbon, tree, property
    /// panel and status bar show the drawing.
    pub active: bool,
    /// A drawing waiting for the open one, which has unsaved changes and is being asked about.
    pub(crate) waiting: Option<Arrival>,
}

/// What puts a drawing that was opened or made in the open drawing's place.
pub(crate) type Arrival = Box<dyn FnOnce(&mut AppState)>;

/// Runs `arrive`, which replaces the open drawing. One with unsaved changes is asked about first,
/// and `arrive` waits for the answer. Every way the window gets a drawing comes through here.
pub(crate) fn take_place(state: &mut AppState, arrive: impl FnOnce(&mut AppState) + 'static) {
    state.drawing.waiting = Some(Box::new(arrive));
    admit(state);
}

/// Lets the waiting drawing in once nothing unsaved stands in its way. While a question is up,
/// that one or another, it keeps waiting.
fn admit(state: &mut AppState) {
    use crate::top_bar::{After, CloseTarget, ask_before_closing};
    if state.drawing.waiting.is_none()
        || state.closing.is_some()
        || ask_before_closing(state, CloseTarget::Drawing, After::Open)
    {
        return;
    }
    if let Some(arrive) = state.drawing.waiting.take() {
        arrive(state);
    }
}

impl DrawingState {
    pub fn is_active(&self) -> bool {
        self.active && self.session.is_some()
    }
}

/// Actions the drawing panels push.
#[derive(Clone, Debug, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum DrawingAction {
    /// Open the New drawing PropertyManager on the part.
    MakeDrawing,
    CancelNewDrawing,
    CreateDrawing,
    /// Opens the active sheet's properties in the current frame.
    SheetProperties,
    CloseDrawing,
    Command(Command),
    Undo,
    Redo,
    SetTab(DrawingTab),
    SetTool(DrawingTool),
    Select(Option<DrawingSel>),
    /// Selects, for a command, what has its form among the properties, and brings that into view.
    ShowForm(DrawingSel),
    ZoomFit,
    ZoomIn,
    ZoomOut,
    ToggleGrid,
    ToggleSnap,
    /// Rebuild: bring the drawing to the current revision of its part. Opens the
    /// part from its file first when it is not the open part.
    Rebuild,
    DismissBanner,
    /// Review the update: open the Needs attention list.
    Review,
    Export {
        format: export::Format,
        path: Option<PathBuf>,
    },
    Save(Option<PathBuf>),
    ModelItems,
    /// Place the flat pattern of the sheet metal part at occurrence `component` of the
    /// assembly, at the free place nearest `at`.
    PlaceFlatPattern {
        component: String,
        at: Point2,
    },
    AutoCentreMarks,
    StartReattach {
        annotation: AnnotationId,
        end: usize,
    },
    DeleteSelection,
    /// Puts the keyboard in a note's text.
    EditNote(AnnotationId),
    ToggleAutomaticUpdate,
    AcceptChange(AnnotationId),
    SetSheet(usize),
    /// Add a sheet after the last one, made from the first sheet's template, and show it.
    AddSheet,
    /// Delete a sheet; the first remaining one is shown.
    DeleteSheet(usize),
    /// Move a sheet to another place in the order and follow it.
    MoveSheet {
        sheet: usize,
        to: usize,
    },
    /// Flip the direction of the section or auxiliary view being placed.
    FlipPending,
    /// Close the profile of the detail being drawn and compute the view.
    CloseProfile,
    /// Move the selected view to another sheet, at a free place.
    MoveViewToSheet {
        view: ViewId,
        sheet: usize,
    },
    /// Bring the part tab forward.
    ShowPart,
    /// Bring the drawing tab forward.
    ShowDrawing,
    /// Show or hide one side area.
    TogglePanel(crate::panels::Side),
    /// Open a drawing file in the drawing tab, and its part in the part tab when the
    /// part is found and the part tab has nothing unsaved.
    OpenFile(PathBuf),
    /// Open the drawing's part, found by the resolver, in the part tab.
    OpenModel,
    /// Open the repair dialog; with `replace`, the Replace model dialog.
    ShowRepair {
        replace: bool,
    },
    CloseRepair,
    /// Point the model reference at `path`; `replace` accepts a different document.
    RepairModel {
        path: PathBuf,
        replace: bool,
    },
    /// Open the File locations page on the search folders.
    ShowLocations,
    /// Compare the saved drawing's part with an earlier saved revision of it, picked
    /// when `None`, and review the drawing.
    ReviewRevisions(Option<PathBuf>),
    /// Save the review comment as a new file beside the sources, picked when `None`.
    SaveMarkup(Option<PathBuf>),
    /// Open a review comment, picked when `None`, on this revision of the drawing.
    OpenMarkup(Option<PathBuf>),
    /// Show the review comment's annotation on its sheet.
    ShowMarkup,
    /// Finish the offset cutting line being drawn and compute the section.
    FinishCut,
}

/// The part context for the current part, if it has a body.
pub fn part_context(state: &AppState) -> Option<PartContext<'_>> {
    PartContext::new(&state.doc)
}

/// Today's date as the title block writes it, or the date of `SOURCE_DATE_EPOCH` when
/// that is set, so runs that must give the same answer, such as a reproducible build or
/// two application revisions compared across midnight, can fix the date.
pub fn today() -> String {
    let secs =
        std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|s| s.trim().parse::<i64>().ok()).unwrap_or_else(|| {
            web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
        });
    let (y, m, d) = civil_from_days(secs.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Proleptic Gregorian date of a day count from 1970-01-01 (Howard Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Makes the drawing the New drawing PropertyManager describes.
pub fn create_drawing(state: &AppState, new: &NewDrawing) -> Result<DrawingSession, String> {
    create_drawing_for_part(&state.doc, new)
}

pub(crate) fn create_drawing_for_part(part_doc: &Document, new: &NewDrawing) -> Result<DrawingSession, String> {
    if part_doc.model().live_bodies().len() > 1 {
        return Err(soliddraft_model::one_body("drawn", "combine them first"));
    }
    let ctx = PartContext::new(part_doc).ok_or("The part has no body yet; extrude something first")?;
    let template = library::template(&new.template);
    let model_template = template.template();
    // The drawing is not saved yet, so the path is the part's file name; saving the
    // drawing makes it relative to where the drawing goes.
    let path = part_doc
        .path
        .as_ref()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| format!("{}.{}", part_doc.file_name(), crate::file::EXTENSION));
    let model = DocRef::new(ctx.id, DocKind::Part, path, ctx.digest.clone());
    let mut drawing = Drawing::new(model, &model_template);
    drawing.meta = DrawingMeta {
        title: part_doc.name.clone(),
        number: "SD-0001".into(),
        revision: "A".into(),
        designer: std::env::var("USER").map(|u| u.chars().take(24).collect()).unwrap_or_default(),
        date: today(),
        units: Default::default(),
    };
    drawing.sheets[0].projection = new.projection;
    drawing.sheets[0].format_overrides.insert("status".into(), "In work".into());
    drawing.sheets[0].format_overrides.insert("owner".into(), "SolidDraft workshop".into());

    // Project the ticked views, choose the scale and place them, with centre marks on
    // the orthographic views.
    let wanted: Vec<StandardView> = new.views.iter().filter(|(_, on)| *on).map(|(v, _)| *v).collect();
    if wanted.is_empty() {
        return Err("Tick at least one view to place".into());
    }
    let mut model_template = model_template;
    model_template.projection = new.projection;
    let request = soliddraft_drawing::NewDrawing {
        template: model_template,
        views: wanted,
        model: drawing.model.clone(),
        meta: drawing.meta.clone(),
        hidden: soliddraft_drawing::HiddenLines::Visible,
        model_items: false,
        centre_marks: true,
        requirements: false,
        scale: new.scale,
    };
    let part = ctx.part();
    // A part that states manufacturing information gets a drawing of it: every item
    // once, and the part's notes in place of the template's.
    let stated = !part.requirements.rows.is_empty() || !part.requirements.notes.is_empty();
    let request = soliddraft_drawing::NewDrawing { requirements: stated, ..request };
    let made = soliddraft_drawing::make_drawing(&part, &request).map_err(|e| e.to_string())?;
    let overrides = std::mem::take(&mut drawing.sheets[0].format_overrides);
    drawing = made.drawing;
    drawing.sheets[0].format_overrides = overrides;
    let mut annotation_id = drawing.next_annotation_id().0;
    let mut doc = DrawingDoc::new(drawing);
    for (id, p) in &made.projections {
        doc.remember(*id, p);
    }
    // The template's general notes, editable like any note, at the bottom-left of the
    // drawing area, clear of the views.
    if let Some(notes) = &template.notes
        && !notes.lines.is_empty()
        && !stated
    {
        let [l, b, _, _] = template.drawing_area();
        let lines = notes.lines.len() as f64 + 1.0;
        let t = b + notes.offset[1] + lines * notes.height * 1.7;
        let text =
            std::iter::once(notes.heading.clone()).chain(notes.lines.iter().cloned()).collect::<Vec<_>>().join("\n");
        doc.drawing.sheets[0].annotations.push(Annotation {
            id: AnnotationId({
                annotation_id += 1;
                annotation_id - 1
            }),
            view: SHEET,
            body: AnnotationKind::Note { text, leader: Vec::new() },
            anchors: Vec::new(),
            placement: Point2::new(l + notes.offset[0], t - notes.offset[1]),
            style: StyleOverrides { text_height: Some(notes.height), ..Default::default() },
            state: AnnotationState::Ok,
            source: None,
        });
    }
    doc.named_after(&part_doc.file_name());
    doc.touch();
    let mut session = DrawingSession::new(doc);
    session.seen_version = part_doc.mesh_version;
    session.part_seen = Some(part_doc.model().id());
    session.doc.seen_digest = ctx.digest.clone();
    session.doc.log_mark = part_doc.command_log().len();
    session.requirements = made.requirements;
    Ok(session)
}

/// Opens the drawing tab beside the part and makes it the active document.
pub(crate) fn show_drawing_tab(dock: &mut DockState<Tab>) {
    if let Some(path) = dock.find_tab(&Tab::Drawing) {
        let _ = dock.set_active_tab(path);
        dock.set_focused_node_and_surface(egui_dock::NodePath { surface: path.surface, node: path.node });
        return;
    }
    if let Some(path) = dock.find_tab(&Tab::Viewport) {
        dock.set_focused_node_and_surface(egui_dock::NodePath { surface: path.surface, node: path.node });
    }
    dock.push_to_focused_leaf(Tab::Drawing);
}

pub(crate) fn show_part_tab(dock: &mut DockState<Tab>) {
    if let Some(path) = dock.find_tab(&Tab::Viewport) {
        let _ = dock.set_active_tab(path);
        dock.set_focused_node_and_surface(egui_dock::NodePath { surface: path.surface, node: path.node });
    }
}

/// Runs once per frame before the panels: tracks which document is active, keeps the
/// model reference resolved, and when the part changed, re-resolves the drawing
/// (automatic update) or marks it stale. A part that becomes the model after the
/// drawing opened, such as the part loaded from the drawing's reference, is first
/// contact: the drawing keeps its pinned views and offers a Rebuild.
pub fn frame(state: &mut AppState, dock: &mut DockState<Tab>) {
    admit(state);
    if let Some((_, tab)) = dock.find_active_focused() {
        match tab {
            Tab::Viewport => state.drawing.active = false,
            Tab::Drawing => state.drawing.active = true,
            _ => {}
        }
    }
    if dock.find_tab(&Tab::Drawing).is_none() && state.drawing.session.is_some() && state.drawing.active {
        state.drawing.active = false;
    }
    follow_part(state);
}

fn part_wait_reason(state: &AppState) -> Option<&'static str> {
    if state.drag_preview.is_some() {
        return Some("Finish or cancel the dimension edit before rebuilding; the drawing keeps its last views.");
    }
    if state.editor.is_some() || state.doc.rollback.is_some() {
        return Some("Finish the feature edit or leave rollback before rebuilding; the drawing keeps its last views.");
    }
    let proof = state.doc.proof_state();
    if proof.failed {
        Some("The part edit failed; fix or undo it before rebuilding. The drawing keeps its last views.")
    } else if !proof.current_proved_model() {
        Some("The part has not finished building; the drawing keeps its last views.")
    } else {
        None
    }
}

/// Keeps the model reference resolved and, when the part changed, re-resolves the
/// drawing (automatic update) or marks it stale: [`frame`] without the window. The
/// agent tools run it after every call.
pub fn follow_part(state: &mut AppState) {
    if state.drawing.session.is_none() {
        return;
    }
    follow_views(state);
    follow_name(state);
}

fn follow_views(state: &mut AppState) {
    // The views are compared with the part as it is, built or not, except while an edit has it
    // half way.
    let stands = state.part_tab_stands();
    let part_moves = part_is_model(state);
    if part_moves && state.drag_preview.is_none() && state.editor.is_none() && state.doc.rollback.is_none() {
        let now = part::digest(&state.doc);
        if let Some(session) = state.drawing.session.as_mut().filter(|s| s.doc.seen_digest != now) {
            session.doc.seen_digest = now;
        }
    }
    if part_moves && let Some(reason) = part_wait_reason(state) {
        if let Some(session) = state.drawing.session.as_mut()
            && session.message.as_ref().is_none_or(|(message, _)| message != reason)
        {
            session.say(reason);
        }
        return;
    }
    reference::refresh(state);
    let Some(session) = state.drawing.session.as_mut() else { return };
    if session.seen_version == state.doc.mesh_version {
        return;
    }
    // A feature being edited rolls the part back; wait for the editor to close.
    if state.editor.is_some() || state.doc.rollback.is_some() {
        return;
    }
    session.seen_version = state.doc.mesh_version;
    // Only the part the drawing references moves it.
    let part = state.doc.model().id();
    if !session.model_is(part) || !stands {
        return;
    }
    let first_contact = session.part_seen != Some(part);
    session.part_seen = Some(part);
    let digest = part::digest(&state.doc);
    session.doc.seen_digest = digest.clone();
    if digest == session.doc.drawing.model.pinned {
        return;
    }
    if first_contact {
        session.say("Newer version of the part: Rebuild (Ctrl+B) when ready");
        return;
    }
    if session.doc.drawing.settings.automatic_update {
        crate::behind::bring_by_itself(state, crate::behind::Shown::Drawing);
    } else {
        session.say("The part changed. Rebuild when ready.");
    }
}

/// The drawing's title follows its model's name when the model has another and the views
/// are of the model as it is: a save under a new file name changes nothing else, while a
/// change the views have not taken waits for Rebuild, so title and views change together.
/// A drawing with no file is also called after its model's file.
fn follow_name(state: &mut AppState) {
    let part = part_is_model(state);
    let Some(session) = state.drawing.session.as_mut() else { return };
    let model = session.doc.drawing.model.id;
    let pinned = &session.doc.drawing.model.pinned;
    let (title, file, current) = if part {
        let own = state.doc.model().resolved_properties().remove(soliddraft_drawing::PART_NAME);
        let title = own.unwrap_or_else(|| state.doc.name.clone());
        let seen = session.seen_version == state.doc.mesh_version;
        (title, state.doc.file_name(), seen && session.doc.seen_digest == *pinned)
    } else {
        match state.assembly.session.as_ref().filter(|a| model == Some(a.doc.id())) {
            Some(assembly) => {
                let name = assembly.doc.name().to_owned();
                (name.clone(), name, assembly.doc.revision() == *pinned)
            }
            None => return,
        }
    };
    if !current {
        return;
    }
    if session.doc.path.is_none() {
        session.doc.named_after(&file);
    }
    if session.doc.drawing.follow_model_name(&title) {
        session.doc.touch();
    }
}

/// True when the open part is the one the drawing references, as it is now: an older copy in
/// front of a newer one is not.
pub(crate) fn part_is_model(state: &AppState) -> bool {
    state.drawing.session.as_ref().is_some_and(|s| s.model_is(state.doc.model().id())) && state.part_tab_stands()
}

/// Where the drawing's model is and whether it moved on from the revision the drawing
/// is pinned at: the open parts first, then the drawing's stored path, then the
/// drawing's folder and the File locations search folders. `None` without a drawing.
/// The "newer version available" marker and the missing-reference repair read this.
pub fn resolve_model(state: &AppState) -> Option<soliddraft_document::Resolution> {
    let session = state.drawing.session.as_ref()?;
    let assembly = state.assembly.session.as_ref().map(|a| a.doc.as_open());
    let resolver = soliddraft_document::Resolver::new(session.doc.path.as_deref())
        .with_open(state.open_parts().into_iter().map(|part| part.document).chain(assembly))
        .with_search_folders(crate::settings::file_locations().search_folders());
    Some(resolver.resolve(&session.doc.drawing.model))
}

/// Rebuild: brings the drawing to the current revision of its part, the open part's
/// unsaved edits included, as one undo step, and binds the reference to where the
/// part was found. When the part is not open but its file is, the file is opened in
/// the part tab first and the rebuild follows; a missing part asks for a repair. `false` when
/// it goes on after this and says then how it came out ([`crate::behind::brought`]).
pub(crate) fn rebuild(state: &mut AppState, asked: Asked) -> Result<bool, String> {
    if crate::assembly_files::drawing::drawing_is_of_assembly(state) {
        return rebuild_assembly(state, asked);
    }
    let again = match asked {
        Asked::ByUser => crate::state::AppAction::BringUpToDate(Shown::Drawing),
        Asked::ByNobody => crate::state::AppAction::UpdateByItself(Shown::Drawing),
    };
    if !part_is_model(state) {
        let wanted = state.drawing.session.as_ref().and_then(|s| s.doc.drawing.model.id);
        let here = state.doc.instance();
        let mut open = state.open_parts().into_iter().filter(|p| Some(p.document.id) == wanted && p.instance != here);
        if let Some(part) = open.next() {
            state.push(crate::state::AppAction::BringPartForward(part.instance));
            state.push(again);
            return Ok(false);
        }
        if let Some(path) = state.drawing.session.as_ref().and_then(DrawingSession::model_file) {
            if state.doc.dirty {
                return Err(format!("Save or close {} first: the drawing's part opens in its tab", state.doc.name));
            }
            if let Some(s) = state.drawing.session.as_mut() {
                s.say(format!("Opening {}", path.display()));
            }
            state.push(crate::state::AppAction::Open(Some(path)));
            state.push(again);
            return Ok(false);
        }
        let missing = state.drawing.session.as_ref().is_some_and(|s| s.link_state() == LinkState::Missing);
        if missing && state.drawing.repair.is_none() {
            state.drawing.repair = RepairDialog::new(state, false);
        }
        return Err("The part could not be found; repair the reference first".into());
    }
    let said = update_views(state)?;
    if let Some(s) = state.drawing.session.as_mut() {
        s.say(said);
    }
    Ok(true)
}

/// Rebuild for a drawing of an assembly: brings it to the open assembly, or opens the
/// drawing's assembly first and goes on once it shows.
fn rebuild_assembly(state: &mut AppState, asked: Asked) -> Result<bool, String> {
    let wanted = state.drawing.session.as_ref().and_then(|s| s.doc.drawing.model.id);
    let open = state.assembly.session.as_ref().map(|a| a.doc.id());
    if open.is_none() || open != wanted {
        let path = model_to_open(state)?.ok_or("The drawing's assembly could not be found")?;
        if let Some(s) = state.drawing.session.as_mut() {
            s.say(format!("Opening {}", path.display()));
        }
        state.push(crate::state::AppAction::Assembly(crate::assembly::AssemblyAction::Open(path)));
        crate::behind::wait_for_assembly(state, asked);
        return Ok(false);
    }
    crate::assembly_files::drawing::start_update(state, asked)
}

/// The Rebuild itself, once the open part is the drawing's model: one undo step that
/// brings the views to the part's revision. Says what it did.
pub(crate) fn update_views(state: &mut AppState) -> Result<String, String> {
    if crate::assembly_files::drawing::drawing_is_of_assembly(state) {
        return crate::assembly_files::drawing::update(state);
    }
    if let Some(reason) = part_wait_reason(state) {
        return Err(reason.into());
    }
    let ctx = PartContext::new(&state.doc).ok_or("The part has no body; the drawing keeps its last views")?;
    let session = state.drawing.session.as_mut().ok_or("No drawing is open")?;
    session.doc.apply(Command::UpdateFromModel, Some(&ctx)).map_err(|e| format!("Rebuild failed: {e}"))?;
    if let Some(t) = session.model_target().cloned() {
        soliddraft_document::resolve::rebind(&mut session.doc.drawing.model, &t);
    }
    let mut text = format!("Rebuilt to {}", ctx.name);
    if let Some(r) = session.doc.last_update.clone() {
        text = format!(
            "Rebuilt to {} · {} view{} · {} changed · {} dangling",
            ctx.name,
            r.views,
            if r.views == 1 { "" } else { "s" },
            r.changed.len(),
            r.dangling.len()
        );
        if !r.dangling.is_empty() {
            session.attention_focus = r.dangling.first().copied();
        }
        for item in r.unplaced_pmi {
            text.push_str(&format!(" · {}: {}", item.name, item.reason));
        }
    }
    for refusal in session.doc.view_refusal_messages() {
        text.push_str(&format!(" · {refusal}"));
    }
    session.fold_cache.clear();
    session.pending = None;
    Ok(text)
}

/// Opens a drawing file in the drawing tab. The drawing shows the part revision it is
/// pinned at. Its part is opened in the part tab when the reference resolves to a
/// file and the part tab holds nothing unsaved; a missing part opens the repair dialog.
fn open_file(state: &mut AppState, path: PathBuf) {
    let doc = match DrawingDoc::open(&path) {
        Ok(doc) => doc,
        Err(e) => {
            state.note(e, NoteKind::Error);
            return;
        }
    };
    crate::file::remember(&path);
    state.recent = crate::file::recent();
    take_place(state, move |state| show_opened(state, doc, "Opened"));
}

/// Shows a drawing restored from a recovery copy, as an opened one is shown.
pub fn restore(state: &mut AppState, doc: DrawingDoc) {
    take_place(state, move |state| show_opened(state, doc, "Restored"));
}

/// Shows a drawing read from the bytes of the file `name`, which the page has no path for.
pub(crate) fn open_read(state: &mut AppState, doc: DrawingDoc, name: String) {
    take_place(state, move |state| {
        show_opened(state, doc, "Opened");
        state.note(format!("Opened {name}"), NoteKind::Ok);
    });
}

fn show_opened(state: &mut AppState, doc: DrawingDoc, verb: &str) {
    let said = put_opened(state, doc);
    state.tool_document = Some(Tab::Drawing);
    state.note(format!("{verb} {said}"), NoteKind::Ok);
    let Some(session) = state.drawing.session.as_ref() else { return };
    let part_open = session.model_is(state.doc.model().id());
    if session.link_state() == LinkState::Missing {
        state.drawing.repair = RepairDialog::new(state, false);
    } else if !part_open {
        open_model(state);
    }
}

/// Makes an opened drawing the session's drawing and the active document, and
/// resolves its part. Returns the drawing's title, view count and how it stands
/// against its part.
pub(crate) fn put_opened(state: &mut AppState, doc: DrawingDoc) -> String {
    let mut session = DrawingSession::new(doc);
    // Let the frame hook see the open part as first contact.
    session.seen_version = u64::MAX;
    let views = session.doc.drawing.sheets.iter().flat_map(|s| &s.views).filter(|v| v.is_printed()).count();
    let title = session.title();
    state.drawing.tree_hidden = false;
    state.drawing.session = Some(session);
    state.drawing.repair = None;
    state.drawing.active = true;
    reference::refresh(state);
    let opened = state.drawing.session.as_ref().expect("drawing just opened");
    let words = match (opened.link_state(), opened.doc.rebuild_guidance()) {
        (LinkState::Missing, _) => "the part was not found",
        (_, Some(guidance)) => guidance,
        (LinkState::Newer { .. }, _) => "a newer version of the part is available",
        (LinkState::Current, _) if !opened.is_up_to_date() => "the drawing needs a rebuild",
        (LinkState::Current, _) => "up to date with the part",
        (LinkState::Unverified, _) => "the source is not a SolidDraft document",
        (LinkState::Unknown, _) => "the part is not resolved",
    };
    format!("{title} · {views} view{} · {words}", if views == 1 { "" } else { "s" })
}

impl DrawingSession {
    fn check_review_revision(&self, drawing: &crate::review::SavedDrawing) -> Result<(), &'static str> {
        if self.doc.dirty || self.doc.path.is_none() || self.drag.as_ref().is_some_and(|drag| drag.moved) {
            return Err("Save the drawing before reviewing it.");
        }
        if self.doc.id != drawing.pin().document || self.doc.saved_revision.as_ref() != Some(&drawing.pin().revision) {
            return Err("The drawing changed. Start a review of the saved revision.");
        }
        Ok(())
    }

    fn review_ready(&self) -> Result<(), &'static str> {
        let drawing = self.review.as_ref().and_then(|r| r.drawing()).ok_or("Open a drawing revision review first.")?;
        self.check_review_revision(drawing)
    }
}

/// Opens the review of the saved drawing: its part's file is the candidate, `baseline` the
/// earlier revision. Nothing is written to either part or the drawing.
fn review_revisions(state: &mut AppState, baseline: Option<PathBuf>) {
    if cfg!(target_arch = "wasm32") {
        return;
    }
    use crate::review::{SavedDrawing, SavedRevision};
    let Some(s) = state.drawing.session.as_mut() else { return };
    let Some(drawing_path) = s.doc.path.clone().filter(|_| !s.doc.dirty) else {
        s.refuse("Save the drawing first: the review reads the saved drawing");
        return;
    };
    // The candidate is the saved revision the drawing shows, not a live part with its id.
    let Some(candidate_path) = s.saved_model_file() else {
        s.refuse("The saved part revision this drawing shows was not found, so there is no candidate to review");
        return;
    };
    let baseline =
        baseline.or_else(|| crate::platform::open_path("Compare with a saved revision", "SolidDraft part", &["dwprt"]));
    let Some(baseline) = baseline else { return };
    let kernel = state.doc.model().kernel().clone();
    let review = (|| -> Result<revision_review::RevisionReview, String> {
        let baseline = SavedRevision::open(&baseline, kernel.clone()).map_err(|e| e.to_string())?;
        let candidate = SavedRevision::open(&candidate_path, kernel).map_err(|e| e.to_string())?;
        let drawing = SavedDrawing::open(&drawing_path).map_err(|e| e.to_string())?;
        s.check_review_revision(&drawing)?;
        revision_review::RevisionReview::new(baseline, candidate).with_drawing(drawing).map_err(|e| e.to_string())
    })();
    match review {
        Ok(review) => {
            s.review = Some(review);
            s.selection = Some(DrawingSel::Review);
            s.set_tool(DrawingTool::Select);
            state.options_details = true;
        }
        Err(e) => state.note(format!("The revisions could not be compared: {e}"), NoteKind::Error),
    }
}

/// Goes to the review comment's sheet and keeps the review open beside it.
fn show_markup(s: &mut DrawingSession) {
    if let Err(error) = s.review_ready() {
        s.refuse(error);
        return;
    }
    let Some(place) = s.review.as_ref().and_then(|r| r.place()).copied() else { return };
    if place.sheet < s.doc.drawing.sheets.len() && place.sheet != s.sheet {
        s.sheet = place.sheet;
        s.note_edit = None;
        s.sheet_rename = None;
    }
    s.camera.centre = place.at;
    s.needs_fit = false;
    s.selection = Some(DrawingSel::Review);
}

/// Which right-click menu the selection has, on the sheet and in the tree alike.
pub(crate) fn menu_target(s: &DrawingSession) -> crate::context_menu::Target {
    use crate::context_menu::Target;
    match s.selection {
        Some(DrawingSel::View(_)) => Target::SheetView,
        Some(DrawingSel::Annotation(_)) => Target::SheetNote,
        Some(DrawingSel::HoleTable(_)) => Target::SheetTable,
        _ => Target::Sheet,
    }
}

/// The name of what that menu is for.
pub(crate) fn aimed_at(state: &AppState) -> String {
    let Some(s) = state.drawing.session.as_ref() else { return String::new() };
    let drawing = &s.doc.drawing;
    let named = match s.selection {
        Some(DrawingSel::View(id)) => {
            s.sheet().view(id).map(|v| soliddraft_drawing::project::view_label_in(drawing, s.sheet(), v))
        }
        Some(DrawingSel::Annotation(id)) => {
            drawing.annotation(id).zip(drawing.sheet_of_annotation(id)).map(|(annotation, sheet)| {
                soliddraft_drawing::display::annotation_name(annotation, document::DrawingDoc::style(sheet))
            })
        }
        Some(DrawingSel::HoleTable(i)) => s.sheet().tables.get(i).map(|table| {
            let bends = table.kind == soliddraft_drawing::TableKind::Bend;
            if bends { "Bend table" } else { "Hole table" }.to_owned()
        }),
        _ => None,
    };
    named.unwrap_or_else(|| s.sheet().name.replace("Sheet", "Sheet "))
}

/// Opens the drawing's part in the part tab when that tab holds nothing unsaved.
fn open_model(state: &mut AppState) {
    use crate::state::AppAction;
    // A part that waits in a tab comes forward as it is, unsaved changes and all, unless the
    // tab in front holds it already.
    let part = state.drawing.session.as_ref().filter(|s| s.doc.drawing.model.kind != DocKind::Assembly);
    let wanted = part.and_then(|s| s.doc.drawing.model.id).filter(|id| *id != state.doc.model().id());
    if let Some(open) = state.parked.iter().find(|open| Some(open.document.id) == wanted) {
        return state.push(AppAction::BringPartForward(open.instance));
    }
    match model_to_open(state) {
        Ok(Some(file)) if DocKind::of_path(&file) == Some(DocKind::Assembly) => state.push(AppAction::Open(Some(file))),
        // The part takes its own tab, so nothing open stands in its way.
        Ok(Some(file)) => state.push(AppAction::LoadModel(file)),
        Ok(None) => {}
        Err(e) => {
            if let Some(s) = state.drawing.session.as_mut() {
                s.refuse(e);
            }
        }
    }
}

/// The drawing's model file to open: `None` when it is the open part or assembly or was
/// not found, and an error when the assembly it would replace has unsaved changes.
pub(crate) fn model_to_open(state: &AppState) -> Result<Option<PathBuf>, String> {
    let Some(session) = state.drawing.session.as_ref() else { return Ok(None) };
    let Some(file) = session.model_file() else { return Ok(None) };
    if session.model_is(state.doc.model().id()) {
        return Ok(None);
    }
    // An assembly opens in its own tab, in place of the open assembly: the open part does
    // not matter, but unsaved edits to the open assembly hold it back.
    if session.doc.drawing.model.kind == DocKind::Assembly {
        let Some(open) = state.assembly.session.as_ref() else { return Ok(Some(file)) };
        if Some(open.doc.id()) == session.doc.drawing.model.id {
            return Ok(None);
        }
        if open.doc.is_dirty() {
            return Err(format!("{} has unsaved changes; the drawing's assembly was not opened", open.doc.name()));
        }
    }
    Ok(Some(file))
}

/// Points the model reference at `path`, as the repair dialog asked.
fn repair_model(state: &mut AppState, path: PathBuf, replace: bool) {
    match repoint_model(state, &path, replace) {
        Ok(said) => {
            state.drawing.repair = None;
            state.note(said, NoteKind::Ok);
            open_model(state);
        }
        Err(e) => {
            if let Some(d) = state.drawing.repair.as_mut() {
                d.error = Some(e);
            }
        }
    }
}

/// Points the model reference at `path`; `replace` accepts a different document.
/// Returns what changed. The drawing's own file must be saved first, so the
/// reference has a folder to be relative to.
pub(crate) fn repoint_model(state: &mut AppState, path: &Path, replace: bool) -> Result<String, String> {
    let session = state.drawing.session.as_mut().ok_or("No drawing is open")?;
    let drawing_path =
        session.doc.path.clone().ok_or("Save the drawing first, so the reference has a folder to be relative to")?;
    let was = session.doc.drawing.model.id;
    let identity = soliddraft_document::resolve::repair(&mut session.doc.drawing.model, &drawing_path, path, replace)
        .map_err(|e| e.to_string())?;
    session.doc.touch();
    session.link = None;
    let what = if was.is_some_and(|w| w != identity.id) { "Model replaced" } else { "Reference repaired" };
    let said = format!("{what}: {}", session.doc.drawing.model.path);
    session.say(said.clone());
    reference::refresh(state);
    Ok(said)
}

/// Applies one drawing action. Called from the app's action loop.
pub fn apply(state: &mut AppState, dock: &mut DockState<Tab>, ctx: &egui::Context, action: DrawingAction) {
    let _ = ctx;
    match action {
        DrawingAction::MakeDrawing => {
            if state.doc.display_body().is_none() {
                state.note("Make drawing needs a body; extrude something first", NoteKind::Refused);
                return;
            }
            state.editor = None;
            state.drawing.new = Some(NewDrawing::new());
            // The choice is in the options sheet, so it opens with the question.
            state.options_details = true;
            state.note("Choose the template and the views, then Create drawing", NoteKind::Info);
        }
        DrawingAction::CancelNewDrawing => (state.drawing.new, state.options_details) = (None, false),
        DrawingAction::CreateDrawing => {
            let Some(new) = state.drawing.new.clone() else { return };
            match create_drawing(state, &new) {
                // The form stays until the drawing is in, so Cancel at the question keeps it.
                Ok(session) => take_place(state, move |state| {
                    state.options_details = false;
                    let n = session.doc.drawing.sheets[0].views.iter().filter(|v| v.is_printed()).count();
                    state.drawing.tree_hidden = false;
                    state.drawing.session = Some(session);
                    state.drawing.new = None;
                    state.drawing.active = true;
                    state.tool_document = Some(Tab::Drawing);
                    state.note(
                        format!("Drawing created · {n} view{} on {}", if n == 1 { "" } else { "s" }, new.template),
                        NoteKind::Ok,
                    );
                }),
                Err(e) => {
                    if let Some(n) = state.drawing.new.as_mut() {
                        n.error = Some(e.clone());
                    }
                    state.note(e, NoteKind::Error);
                }
            }
        }
        DrawingAction::CloseDrawing => {
            state.drawing.session = None;
            state.drawing.active = false;
            if let Some(path) = dock.find_tab(&Tab::Drawing) {
                dock.remove_tab(path);
            }
            show_part_tab(dock);
        }
        DrawingAction::ShowPart => {
            show_part_tab(dock);
            state.drawing.active = false;
        }
        DrawingAction::TogglePanel(_) => {
            let shown = state.tree_shown();
            state.show_tree(!shown);
        }
        DrawingAction::ShowDrawing => {
            if state.drawing.session.is_some() {
                show_drawing_tab(dock);
                state.drawing.active = true;
            }
        }
        DrawingAction::Command(cmd) => {
            let repair = match &cmd {
                Command::Reattach { annotation, end, .. } => Some((*annotation, *end)),
                _ => None,
            };
            let redraw = match &cmd {
                Command::RedrawSection { view, .. } => Some(*view),
                _ => None,
            };
            let result = run_command(state, cmd);
            if let Some(s) = state.drawing.session.as_mut() {
                let redraw = redraw.filter(|id| s.tool == (DrawingTool::Section { replace: Some(*id) }));
                match (result, redraw) {
                    (Err(e), redraw) => {
                        if redraw.is_some() {
                            s.draft.clear_view_picks();
                        }
                        s.refuse(e);
                    }
                    (Ok(()), Some(id)) => {
                        if let Some(sheet) = project::sheet_of(&s.doc.drawing, id) {
                            s.show_sheet(sheet);
                        }
                        s.set_tool(DrawingTool::Select);
                        s.selection = Some(DrawingSel::View(id));
                        s.say("Cutting line redrawn");
                    }
                    (Ok(()), None) => {
                        if let Some((annotation, end)) = repair
                            && s.tool == (DrawingTool::Reattach { annotation, end })
                        {
                            let next = s.doc.drawing.annotation(annotation).and_then(|a| match &a.state {
                                soliddraft_drawing::AnnotationState::Dangling { lost, .. } => lost.first().copied(),
                                _ => None,
                            });
                            if let Some(next) = next {
                                s.set_tool(DrawingTool::Reattach { annotation, end: next });
                                s.say(format!("Reattached end {} · now pick for end {}", end + 1, next + 1));
                            } else {
                                s.set_tool(DrawingTool::Select);
                                s.say("Reattached; the dimension is measured again");
                                state.push(crate::state::AppAction::Drawing(DrawingAction::Select(Some(
                                    DrawingSel::Annotation(annotation),
                                ))));
                            }
                        }
                    }
                }
            }
        }
        DrawingAction::Undo => {
            if let Some(s) = state.drawing.session.as_mut() {
                match undo(s) {
                    Some(l) => s.say(format!("Undid {l}")),
                    None => s.refuse("Nothing to undo"),
                }
            }
        }
        DrawingAction::Redo => {
            if let Some(s) = state.drawing.session.as_mut() {
                match redo(s) {
                    Some(l) => s.say(format!("Redid {l}")),
                    None => s.refuse("Nothing to redo"),
                }
            }
        }
        DrawingAction::SheetProperties => {
            if let Some(session) = state.drawing.session.as_mut() {
                session.selection = None;
                session.set_tool(DrawingTool::Select);
            }

            state.show_properties();
        }
        DrawingAction::PlaceFlatPattern { component, at } => {
            let placed = crate::assembly_files::drawing::flat_pattern(state, Some(&component), Some(at));
            if let Some(s) = state.drawing.session.as_mut() {
                s.set_tool(DrawingTool::Select);
                match placed {
                    Ok((label, id, _)) => {
                        s.selection = Some(DrawingSel::View(ViewId(id)));
                        s.say(format!("{label} view placed"));
                    }
                    Err(error) => s.refuse(error),
                }
            }
        }
        DrawingAction::SetTab(t) => {
            if let Some(s) = state.drawing.session.as_mut() {
                s.tab = t;
            }
        }
        DrawingAction::SetTool(t) => {
            if let Some(s) = state.drawing.session.as_mut() {
                if let DrawingTool::PlaceView(PlaceKind::Projected { parent }) = &t
                    && s.doc.drawing.view(*parent).is_none()
                {
                    s.refuse("Select the view to fold the new view off first");
                    return;
                }
                let prompt = t.prompt(0);
                let values = t.takes_values();
                s.set_tool(t);
                if !prompt.is_empty() {
                    s.say(prompt);
                }
                if values {
                    state.show_properties();
                }
            }
        }
        DrawingAction::ShowForm(form) => {
            if let Some(s) = state.drawing.session.as_mut() {
                // A tool's own properties would stand in its place.
                s.set_tool(DrawingTool::Select);
                (s.selection, s.note_edit) = (Some(form), None);
                state.show_properties();
            }
        }
        DrawingAction::Select(sel) => {
            if let Some(s) = state.drawing.session.as_mut() {
                s.selection = sel;
                s.note_edit = None;
                if let Some(DrawingSel::Annotation(id)) = sel
                    && let Some(AnnotationKind::Note { text, .. }) = s.doc.drawing.annotation(id).map(|a| &a.body)
                {
                    s.note_edit = Some(NoteEdit { annotation: id, text: text.clone(), focus: false });
                }
            }
        }
        DrawingAction::EditNote(id) => {
            let Some(s) = state.drawing.session.as_mut() else { return };
            if let Some(AnnotationKind::Note { text, .. }) = s.doc.drawing.annotation(id).map(|a| &a.body) {
                s.selection = Some(DrawingSel::Annotation(id));
                s.note_edit = Some(NoteEdit { annotation: id, text: text.clone(), focus: true });
                state.show_properties();
            }
        }
        DrawingAction::ZoomFit => {
            if let Some(s) = state.drawing.session.as_mut() {
                s.needs_fit = true;
            }
        }
        DrawingAction::ZoomIn | DrawingAction::ZoomOut => {
            if let Some(s) = state.drawing.session.as_mut() {
                let f = if action == DrawingAction::ZoomIn { 1.25 } else { 0.8 };
                let c = s.canvas_rect.center();
                s.camera.zoom_at(s.canvas_rect, c, f);
            }
        }
        DrawingAction::ToggleGrid => {
            if let Some(s) = state.drawing.session.as_mut() {
                s.show_grid = !s.show_grid;
            }
        }
        DrawingAction::ToggleSnap => {
            if let Some(s) = state.drawing.session.as_mut() {
                s.snap = !s.snap;
            }
        }
        DrawingAction::Rebuild => crate::behind::bring(state, crate::behind::Shown::Drawing),
        DrawingAction::OpenFile(path) => open_file(state, path),
        DrawingAction::OpenModel => open_model(state),
        DrawingAction::ShowRepair { replace } => {
            state.drawing.repair = RepairDialog::new(state, replace);
        }
        DrawingAction::CloseRepair => state.drawing.repair = None,
        DrawingAction::RepairModel { path, replace } => repair_model(state, path, replace),
        DrawingAction::ShowLocations => {
            state.locations_dialog = Some(crate::locations::LocationsDialog::new(Some(
                soliddraft_document::LocationKind::ReferencedDocuments,
            )));
        }
        DrawingAction::DismissBanner => {
            if let Some(s) = state.drawing.session.as_mut()
                && let Some(r) = s.doc.last_update.as_mut()
            {
                r.dismissed = true;
            }
        }
        DrawingAction::Review => {
            if let Some(s) = state.drawing.session.as_mut() {
                let first = s.doc.drawing.annotations_needing_attention().next().map(|a| a.id);
                s.attention_focus = first;
                s.selection = first.map(DrawingSel::Annotation);
                if let Some(r) = s.doc.last_update.as_mut() {
                    r.dismissed = true;
                }
            }
        }
        DrawingAction::ReviewRevisions(path) => review_revisions(state, path),
        DrawingAction::SaveMarkup(path) => {
            if cfg!(target_arch = "wasm32") {
                return;
            }
            let Some(s) = state.drawing.session.as_mut() else { return };
            if let Err(error) = s.review_ready() {
                s.refuse(error);
                return;
            }
            let Some(review) = s.review.as_ref() else { return };
            let path =
                path.or_else(|| crate::platform::save_path("Save markup", "Review markup", "json", "review.json"));
            let Some(path) = path else { return };
            match review.save_markup(&path) {
                Ok(()) => state.note(format!("Saved {}", path.display()), NoteKind::Answer),
                Err(e) => state.note(format!("The markup was not saved: {e}"), NoteKind::Error),
            }
        }
        DrawingAction::OpenMarkup(path) => {
            if cfg!(target_arch = "wasm32") {
                return;
            }
            let Some(s) = state.drawing.session.as_mut() else { return };
            if let Err(error) = s.review_ready() {
                s.refuse(error);
                return;
            }
            let Some(review) = s.review.as_mut() else { return };
            let path = path.or_else(|| crate::platform::open_path("Open markup", "Review markup", &["json"]));
            let Some(path) = path else { return };
            match review.open_markup(&path) {
                Ok(()) => {
                    show_markup(s);
                    state.options_details = true;
                }
                Err(e) => state.note(format!("The markup was not opened: {e}"), NoteKind::Error),
            }
        }
        DrawingAction::ShowMarkup => {
            if let Some(s) = state.drawing.session.as_mut() {
                show_markup(s);
                state.options_details = true;
            }
        }
        DrawingAction::Export { format, path } => export_sheet(state, format, path, &Over::named()),
        DrawingAction::Save(path) => save_drawing(state, path),
        DrawingAction::ModelItems => {
            if PartContext::new(&state.doc).is_none() {
                return;
            }
            let said = import_model_items(state);
            if let Some(s) = state.drawing.session.as_mut() {
                match said {
                    Ok(said) => s.say(said),
                    Err(why) => s.refuse(why),
                }
            }
        }
        DrawingAction::AutoCentreMarks => {
            let Some(s) = state.drawing.session.as_mut() else { return };
            let views: Vec<ViewId> = match s.selection {
                Some(DrawingSel::View(id)) => vec![id],
                _ => s.sheet().views.iter().map(|v| v.id).collect(),
            };
            let added = add_centre_marks(s, &state.doc, &views);
            s.say(format!("{added} centre mark{} added", if added == 1 { "" } else { "s" }));
        }
        DrawingAction::StartReattach { annotation, end } => {
            if let Some(s) = state.drawing.session.as_mut() {
                s.selection = Some(DrawingSel::Annotation(annotation));
                s.attention_focus = Some(annotation);
                let prompt = DrawingTool::Reattach { annotation, end }.prompt(0);
                s.set_tool(DrawingTool::Reattach { annotation, end });
                s.say(prompt);
            }
        }
        DrawingAction::DeleteSelection => {
            let Some(s) = state.drawing.session.as_mut() else { return };
            match s.selection {
                Some(DrawingSel::Annotation(id)) => {
                    let _ = s.doc.apply(Command::DeleteAnnotation { annotation: id }, None);
                    s.selection = None;
                }
                Some(DrawingSel::HoleTable(table)) => {
                    if s.sheet().tables.get(table).is_some_and(|t| t.kind.lists_a_view()) {
                        let _ = s.doc.apply(Command::DeleteTable { sheet: s.sheet, table }, None);
                    }
                    s.selection = None;
                }
                Some(DrawingSel::View(id)) => match s.doc.apply(Command::DeleteView { view: id }, None) {
                    Ok(()) => s.selection = None,
                    Err(e) => s.refuse(e),
                },
                _ => {}
            }
        }
        DrawingAction::ToggleAutomaticUpdate => {
            let Some(s) = state.drawing.session.as_mut() else { return };
            let on = !s.doc.drawing.settings.automatic_update;
            if set_automatic_update(s, on).is_ok_and(|stale| stale) {
                crate::behind::bring_by_itself(state, crate::behind::Shown::Drawing);
            }
        }
        DrawingAction::AcceptChange(id) => {
            if let Some(s) = state.drawing.session.as_mut() {
                let _ = s.doc.apply(Command::AcceptChange { annotation: id }, None);
            }
        }
        DrawingAction::SetSheet(i) => {
            if let Some(s) = state.drawing.session.as_mut() {
                s.show_sheet(i);
            }
        }
        DrawingAction::AddSheet => {
            let Some(s) = state.drawing.session.as_mut() else { return };
            match add_sheet(s) {
                Ok(name) => s.say(format!("{name} added")),
                Err(e) => s.refuse(e),
            }
        }
        DrawingAction::DeleteSheet(i) => {
            let Some(s) = state.drawing.session.as_mut() else { return };
            if s.title_draft.as_ref().and_then(title_edit_sheet) == Some(i) {
                s.title_draft = None;
            }
            if let Err(error) = s.commit_title_draft() {
                s.refuse(error);
                return;
            }
            let name = s.doc.drawing.sheets.get(i).map(|sh| sh.name.clone()).unwrap_or_default();
            match s.doc.apply(Command::DeleteSheet { sheet: i }, None) {
                Ok(()) => {
                    s.sheet = s.sheet.min(s.doc.drawing.sheets.len() - 1);
                    if s.sheet >= i && s.sheet > 0 {
                        s.sheet -= 1;
                    }
                    s.needs_fit = true;
                    s.selection = None;
                    s.say(format!("{name} deleted"));
                }
                Err(e) => s.refuse(e),
            }
        }
        DrawingAction::MoveSheet { sheet, to } => {
            let Some(s) = state.drawing.session.as_mut() else { return };
            if let Err(error) = s.commit_title_draft() {
                s.refuse(error);
                return;
            }
            match s.doc.apply(Command::MoveSheet { sheet, to }, None) {
                Ok(()) => {
                    if s.sheet == sheet {
                        s.sheet = to;
                    } else if sheet < s.sheet && to >= s.sheet {
                        s.sheet -= 1;
                    } else if sheet > s.sheet && to <= s.sheet {
                        s.sheet += 1;
                    }
                }
                Err(e) => s.refuse(e),
            }
        }
        DrawingAction::FlipPending => tools::flip_pending(state),
        DrawingAction::CloseProfile => tools::close_profile(state),
        DrawingAction::FinishCut => tools::finish_cut_action(state),
        DrawingAction::MoveViewToSheet { view, sheet } => {
            let Some(s) = state.drawing.session.as_mut() else { return };
            let Some(v) = s.doc.drawing.view(view).cloned() else { return };
            if sheet >= s.doc.drawing.sheets.len() {
                return;
            }
            let format = library::template(s.doc.drawing.sheets[sheet].template.as_str());
            let [l, b, r, t] = format.drawing_area();
            let centre = Point2::new((l + r) / 2.0, (b + t) / 2.0);
            let to = soliddraft_drawing::derived::free_spot(&s.doc.drawing, sheet, &v, centre, None).unwrap_or(centre);
            match s.doc.apply(Command::MoveViewToSheet { view, sheet, to }, None) {
                Ok(()) => {
                    let name = s.doc.drawing.sheets[sheet].name.clone();
                    s.sheet = sheet;
                    s.needs_fit = true;
                    s.selection = Some(DrawingSel::View(view));
                    s.say(format!("Moved to {name}; location labels point both ways"));
                }
                Err(e) => s.refuse(e),
            }
        }
    }
}

/// Runs a drawing command as one undo step, with the open part when the command reads
/// it. A command that reads the part refuses when the open part is not the drawing's.
pub(crate) fn run_command(state: &mut AppState, cmd: Command) -> Result<(), String> {
    let needs_part = state.drawing.session.as_ref().is_some_and(|s| cmd.uses_part(&s.doc.drawing));
    if needs_part && !part_is_model(state) {
        return Err("The open part is not the one this drawing shows".into());
    }
    let part = if needs_part { PartContext::new(&state.doc) } else { None };
    let session = state.drawing.session.as_mut().ok_or("No drawing is open")?;
    let label = cmd.name();
    session.doc.apply(cmd, part.as_ref()).map_err(|e| format!("{label}: {e}"))?;
    if label == "Update from model" {
        session.fold_cache.clear();
    }
    Ok(())
}

/// Undoes the drawing's last step, returning its label.
pub(crate) fn undo(s: &mut DrawingSession) -> Option<String> {
    let sheet = s.doc.drawing.sheets.get(s.sheet).map(|sheet| sheet.name.clone());
    let label = s.doc.undo();
    if label.is_some() {
        after_history(s, sheet);
    }
    label
}

/// Redoes the drawing's last undone step, returning its label.
pub(crate) fn redo(s: &mut DrawingSession) -> Option<String> {
    let sheet = s.doc.drawing.sheets.get(s.sheet).map(|sheet| sheet.name.clone());
    let label = s.doc.redo();
    if label.is_some() {
        after_history(s, sheet);
    }
    label
}

fn after_history(s: &mut DrawingSession, sheet: Option<String>) {
    let index = sheet
        .and_then(|name| s.doc.drawing.sheets.iter().position(|sheet| sheet.name == name))
        .unwrap_or_else(|| s.sheet.min(s.doc.drawing.sheets.len() - 1));
    s.needs_fit |= index != s.sheet;
    s.sheet = index;
    s.set_tool(DrawingTool::Select);
    s.selection = None;
    s.hover = None;
    s.hover_label = None;
    s.drag = None;
    s.note_edit = None;
    s.title_draft = None;
    s.sheet_rename = None;
    s.attention_focus = None;
}

/// Model items: imports the part's own dimensions into the current sheet's views, one
/// undo step each. Says how many.
pub(crate) fn import_model_items(state: &mut AppState) -> Result<String, String> {
    let ctx = PartContext::new(&state.doc).ok_or("Model items: the part has no body")?;
    let s = state.drawing.session.as_mut().ok_or("No drawing is open")?;
    if !s.model_is(ctx.id) {
        return Err("The open part is not the one this drawing shows".into());
    }
    let (items, skipped) = model_items(&ctx, &s.doc.drawing, s.sheet).map_err(|e| format!("Model items: {e}"))?;
    if items.is_empty() && skipped.is_empty() {
        return Ok("Model items: every model dimension is already on the sheet".to_owned());
    }
    let total = items.len();
    let (mut added, mut failure) = (0, None);
    for a in items {
        // With the part, so a dimension on a broken view is measured from the model.
        match s.doc.apply(Command::AddAnnotation { annotation: a }, Some(&ctx)) {
            Ok(()) => added += 1,
            Err(e) => {
                failure.get_or_insert(e);
            }
        }
    }
    let mut imported = format!("Model items: {added} dimension{} imported", if added == 1 { "" } else { "s" });
    if !skipped.is_empty() {
        imported.push_str(&format!("; {}", skipped.join("; ")));
    }
    Ok(match failure {
        None => imported,
        Some(e) => format!("{imported}; {} could not be added: {e}", total - added),
    })
}

/// Adds a centre mark to every circle the views show face-on that has none, one undo
/// step each. Returns how many it added.
pub(crate) fn add_centre_marks(s: &mut DrawingSession, doc: &Document, views: &[ViewId]) -> usize {
    let mut added = 0;
    for &id in views {
        tools::cache_picking(s, doc, id);
        let Some(p) = s.doc.projected_of(id) else { continue };
        let marks = project::centre_marks(&p, id, s.doc.next_annotation_id().0);
        for m in marks {
            let dup = s.sheet().annotations.iter().any(|a| {
                a.view == id
                    && matches!(a.body, AnnotationKind::CentreMark)
                    && (a.placement.u - m.placement.u).abs() < 1e-3
                    && (a.placement.v - m.placement.v).abs() < 1e-3
            });
            if !dup {
                let _ = s.doc.apply(Command::AddAnnotation { annotation: m }, None);
                added += 1;
            }
        }
    }
    added
}

/// Turns automatic updates on or off, as one undo step. Returns whether the drawing
/// is older than its part and so wants a Rebuild now.
pub(crate) fn set_automatic_update(s: &mut DrawingSession, on: bool) -> Result<bool, String> {
    s.doc.apply(Command::SetAutomaticUpdate { on }, None)?;
    Ok(on && !s.is_up_to_date())
}

/// Adds a sheet after the last one, from the first sheet's template, and shows it.
/// Returns its name.
pub(crate) fn add_sheet(s: &mut DrawingSession) -> Result<String, String> {
    let n = s.doc.drawing.sheets.len();
    let template = s.doc.drawing.sheets[0].template.clone();
    let name = sheets::fresh_name(&s.doc.drawing);
    s.doc.apply(Command::AddSheet { name: name.clone(), template }, None)?;
    s.sheet = n;
    s.needs_fit = true;
    s.selection = None;
    Ok(name)
}

/// Writes the current sheet as a file, asking for a path unless automation set one.
pub(crate) fn export_sheet(state: &mut AppState, format: export::Format, path: Option<PathBuf>, over: &Over) {
    let Some(s) = state.drawing.session.as_mut() else { return };
    // The PDF carries every sheet as a page; DXF and SVG are one sheet each.
    let name = match format {
        export::Format::Pdf => format!("{}.pdf", s.title()),
        _ => format!("{}-{}.{}", s.title(), s.sheet().name.to_lowercase(), format.extension()),
    };
    let path = path.or_else(|| s.export_dir.as_ref().map(|d| d.join(&name))).or_else(|| {
        let title = format!("Export sheet as {}", format.label());
        crate::platform::save_path(&title, format.label(), format.extension(), &name)
    });
    let Some(path) = path else { return };
    let path = if path.extension().is_none() { path.with_extension(format.extension()) } else { path };
    let written = s.commit_title_draft().and_then(|()| write_sheet(state, format, &path, over));
    let Some(s) = state.drawing.session.as_mut() else { return };
    match written {
        Ok(w) => {
            // The kernel fitted these curves or measured where they cut and hide: Q14
            // shows such results as approximate.
            let approximate = match w.accuracy.approximate {
                0 => String::new(),
                n => format!(" · {n} curve{} approximate", if n == 1 { "" } else { "s" }),
            };
            s.say(format!("Exported {}{approximate}", path.display()));
            state.note(format!("Exported {}", path.display()), NoteKind::Answer);
        }
        Err(e) => {
            s.refuse(&e);
            state.note(e, NoteKind::Error);
        }
    }
}

/// What an export wrote, for the status line and the agent tools.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetExport {
    /// Views printed on the sheets written.
    pub views: usize,
    /// The part revision accepted by the drawing.
    pub pinned_revision: ContentHash,
    /// Distinct part revisions of the printed views.
    pub view_revisions: std::collections::BTreeSet<String>,
    /// How many written curves are exact, mesh polylines or approximate.
    pub accuracy: AccuracyCounts,
}

/// Writes the drawing as `format` at `path`: the current sheet, or every sheet as a
/// page of a PDF.
pub(crate) fn write_sheet(
    state: &mut AppState,
    format: export::Format,
    path: &Path,
    over: &Over,
) -> Result<SheetExport, String> {
    crate::behind::recorded(state, (Shown::Drawing, path, Again::Sheet(format)), over, |state| {
        let s = state.drawing.session.as_mut().ok_or("No drawing is open")?;
        let (bytes, written) = sheet_bytes(s, format)?;
        over.allows([path])?;
        crate::platform::write_file(path, &bytes)?;
        s.last_export = Some(path.to_path_buf());
        Ok((written, vec![path.to_owned()]))
    })
}

/// The drawing as `format`, as [`write_sheet`] writes it, without writing it.
pub(crate) fn sheet_bytes(s: &DrawingSession, format: export::Format) -> Result<(Vec<u8>, SheetExport), String> {
    let prepared = prepare_sheets(s, matches!(format, export::Format::Pdf))?;
    let bytes = prepared.bytes(format)?;
    let mut report = prepared.report;
    if matches!(format, export::Format::Dxf) {
        report.accuracy = prepared.lists[0].dxf_accuracy();
    }
    Ok((bytes, report))
}

pub(crate) struct PreparedSheets {
    lists: Vec<display::DisplayList>,
    info: export::PdfInfo,
    report: SheetExport,
}

impl PreparedSheets {
    pub(crate) fn package_accuracy(&self) -> AccuracyCounts {
        self.lists[0].accuracy_with_dxf()
    }

    pub(crate) fn bytes(&self, format: export::Format) -> Result<Vec<u8>, String> {
        match format {
            export::Format::Pdf => export::pdf(&self.lists, &self.info),
            _ => export::bytes(&self.lists[0], format, &self.info.title),
        }
        .map_err(|e| e.to_string())
    }
}

pub(crate) fn prepare_sheets(s: &DrawingSession, all_sheets: bool) -> Result<PreparedSheets, String> {
    if !all_sheets && s.doc.drawing.sheets.get(s.sheet).is_none() {
        return Err("The current sheet is no longer available; select a sheet before exporting".into());
    }
    let stale = s.doc.stale_views();
    let drawing = &s.doc.drawing;
    let writes_sheet = |i| all_sheets || i == s.sheet;
    let failures: Vec<_> = s
        .doc
        .refused_views()
        .filter(|(i, id, ..)| writes_sheet(*i) && drawing.view(*id).is_some_and(View::is_printed))
        .map(|(_, _, name, cause)| format!("{name}: {cause}"))
        .collect();
    if !failures.is_empty() {
        return Err(failures.join("\n"));
    }
    let mut views = 0;
    let mut view_revisions = std::collections::BTreeSet::new();
    for (_, sheet) in drawing.sheets.iter().enumerate().filter(|(i, _)| writes_sheet(*i)) {
        export::check_sheet(drawing, sheet).map_err(|error| error.to_string())?;
        let printed = sheet.views.iter().filter(|view| view.is_printed());
        views += printed.clone().count();
        view_revisions.extend(printed.map(|view| view.geometry.source_digest.clone()));
    }
    let count = drawing.sheets.len();
    let list_of = |i: usize| {
        let format_file = library::template(drawing.sheets[i].template.as_str());
        let ctx = display::Context {
            format: format_file,
            style: format_file.style_file(),
            stale: &stale,
            sheet_index: i,
            sheet_count: count,
        };
        display::layout(drawing, i, &ctx)
    };
    let lists: Vec<_> = (0..count).filter(|&i| writes_sheet(i)).map(list_of).collect();
    let mut accuracy = AccuracyCounts::default();
    for list in &lists {
        accuracy.add(list.accuracy());
    }
    let info = export::PdfInfo { title: drawing.meta.title.clone(), author: drawing.meta.designer.clone() };
    let report = SheetExport { views, pinned_revision: drawing.model.pinned.clone(), view_revisions, accuracy };
    Ok(PreparedSheets { lists, info, report })
}

fn save_drawing(state: &mut AppState, path: Option<PathBuf>) {
    let Some(s) = state.drawing.session.as_mut() else { return };
    let path = path.or_else(|| s.doc.path.clone()).or_else(|| {
        let extension = soliddraft_drawing::file::EXTENSION;
        let name = format!("{}.{extension}", s.title());
        crate::platform::save_path("Save drawing", "SolidDraft drawing", extension, &name)
    });
    let Some(path) = path else { return };
    let kernel = state.doc.kernel().backend();
    let saved =
        s.commit_title_draft().and_then(|()| save_session(s, &path, &format!("{} {}", kernel.name, kernel.version)));
    match saved {
        Ok((path, warning)) => {
            s.say(format!("Saved {}", path.display()));
            match warning {
                Some(w) => state.note(format!("Saved {} · {w}", path.display()), NoteKind::Error),
                None => state.note(format!("Saved {}", path.display()), NoteKind::Ok),
            }
        }
        Err(e) => state.note(e, NoteKind::Error),
    }
}

/// Saves the drawing at `path`, with the drawing extension, written by `kernel`. The
/// stored path to the part follows where both files are now, and an unbound reference
/// takes the id of the document it resolved to. Returns the path written and a warning
/// when the backup could not be made.
pub(crate) fn save_session(
    s: &mut DrawingSession,
    path: &Path,
    kernel: &str,
) -> Result<(PathBuf, Option<String>), String> {
    let path = soliddraft_document::kind::saved_path(path, DocKind::Drawing);
    let previous_path = s.doc.path.clone();
    let previous_model = s.doc.drawing.model.clone();
    let target = s.model_target();
    let id = target.and_then(|t| t.id());
    let file = s
        .saved_model_file()
        .or_else(|| {
            target
                .filter(|t| previous_model.id.is_none() || t.revision() == Some(&previous_model.pinned))
                .and_then(|t| t.path())
                .map(Path::to_path_buf)
        })
        .or_else(|| (!previous_model.path.is_empty()).then(|| s.model_stored_path()));
    if let Some(file) = file {
        s.doc.drawing.model.set_path(&path, &file);
    }
    if previous_model.id.is_none() {
        s.doc.drawing.model.id = id;
    }
    let warning = match s.doc.save(&path, kernel) {
        Ok(warning) => warning,
        Err(error) => {
            s.doc.drawing.model = previous_model;
            return Err(error);
        }
    };
    s.doc.rebase_history_paths(previous_path.as_deref(), &previous_model);
    Ok((path, warning))
}

pub(crate) fn title_edit_sheet(command: &Command) -> Option<usize> {
    match command {
        Command::SetTitleField { sheet, .. }
        | Command::BindTitleProperty { sheet, .. }
        | Command::SetTitleLayout { sheet, .. } => Some(*sheet),
        _ => None,
    }
}

/// The bottom bar's status while the drawing is active: whether the sheet is up to date
/// with the part, then sheet, size, scale, projection and view count.
pub fn status(state: &AppState) -> Option<Status> {
    use crate::theme;
    let s = state.drawing.session.as_ref()?;
    let sheet = s.sheet();
    let part = &s.doc.drawing.meta.title;
    let dangling = s.doc.dangling_count();
    let changed = s.doc.attention_count() - dangling;
    let refused: Vec<_> = s.doc.view_refusal_messages().collect();
    let headline = if !refused.is_empty() {
        (refused.join(" · "), theme::error())
    } else if s.link_state() == LinkState::Missing {
        (format!("{part} not found · repair the reference"), theme::error())
    } else if let Some(guidance) = s.doc.rebuild_guidance() {
        (guidance.to_owned(), theme::warn())
    } else if s.doc.is_stale() {
        (format!("Newer version of {part} available · Ctrl+B rebuilds"), theme::warn())
    } else if !s.is_up_to_date() {
        ("The drawing needs a rebuild".to_owned(), theme::warn())
    } else if dangling > 0 || changed > 0 {
        let mut parts = Vec::new();
        if dangling > 0 {
            parts.push(format!("{dangling} dangling"));
        }
        if changed > 0 {
            parts.push(format!("{changed} changed"));
        }
        let color = if dangling > 0 { theme::error() } else { theme::warn() };
        (format!("Updated to {part} · {}", parts.join(" · ")), color)
    } else {
        match crate::behind::below(state) {
            Some(changed) => (changed, theme::warn()),
            None => (format!("Up to date with {part}"), theme::ok()),
        }
    };
    let projection = match sheet.projection {
        Projection::FirstAngle => "first angle",
        Projection::ThirdAngle => "third angle",
    };
    let n = sheet.views.iter().filter(|v| v.is_printed()).count();
    let mut details = vec![
        format!("Sheet {} of {}", s.sheet + 1, s.doc.drawing.sheets.len()),
        format!("{} · {} · {projection}", sheet.size.name, sheet.scale),
        format!("{n} view{}", if n == 1 { "" } else { "s" }),
    ];
    if s.tool != DrawingTool::Select {
        details.push(s.tool.label().to_owned());
    }
    details.push(format!("{:.1} ms", state.frame_ms));
    let message = s.message.as_ref().map(|(text, at)| StatusNote {
        text: text.clone(),
        color: theme::muted(),
        fresh: at.elapsed() < MESSAGE_ON_BAR,
        report: false,
        lasts: false,
    });
    let position = match s.cursor {
        Some(c) => format!("x {:.1}   y {:.1} mm", c.u, c.v),
        None => "mm".to_owned(),
    };
    Some(Status {
        headline,
        note: message.filter(|m| m.fresh).or_else(|| state.note.as_ref().map(StatusNote::of)),
        details,
        position,
    })
}

/// The part's dimensions brought into the views of sheet `sheet`, once: those the sheet
/// already shows are left out. The annotations are returned for the caller to add as
/// commands.
fn model_items(
    ctx: &PartContext<'_>,
    drawing: &Drawing,
    sheet: usize,
) -> Result<(Vec<Annotation>, Vec<String>), String> {
    let mut copy = drawing.clone();
    let before = copy.sheets[sheet].annotations.len();
    let report =
        soliddraft_drawing::model_items::import_part(&mut copy, sheet, &ctx.part()).map_err(|e| e.to_string())?;
    let existing = &drawing.sheets[sheet].annotations;
    let same = |a: &Annotation, b: &Annotation| match (&a.body, &b.body) {
        (AnnotationKind::Dimension(x), AnnotationKind::Dimension(y)) => {
            x.kind == y.kind
                && a.anchors.len() == b.anchors.len()
                && a.anchors
                    .iter()
                    .zip(&b.anchors)
                    .all(|(p, q)| p.entity.model == q.entity.model && p.entity.role == q.entity.role)
        }
        _ => false,
    };
    let items = copy.sheets[sheet]
        .annotations
        .split_off(before)
        .into_iter()
        .filter(|a| !existing.iter().any(|e| same(a, e)))
        .collect();
    Ok((items, report.skipped))
}

#[cfg(test)]
mod tests {
    use super::civil_from_days;

    #[test]
    fn dates_from_day_counts() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_740), (2026, 10, 14));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
    }
}
