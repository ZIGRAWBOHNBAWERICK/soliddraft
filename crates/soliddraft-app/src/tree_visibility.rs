//! Showing and hiding from the tree. Every feature, reference plane and origin axis row
//! ends in an eye: one click on it shows or hides the item and does nothing else, and a
//! hidden row and its eye turn grey. A click on the row's name still selects. The choice
//! is the part's, saved in its file (see [`Document::set_view_choice`]), never a change
//! to the model.
//!
//! An item the user has not chosen for follows the defaults: the body shows, a plane
//! at the origin follows the Show origin planes setting and shows while selected.
//! Reusable planes show until hidden. The axes show
//! while a reference is selected, while a Revolve or Pattern editor is open or when the
//! user keeps them on, and a sketch shows quietly while it is selected. A choice wins
//! over its default, so selecting the origin cannot bring back an axis the user hid.
//!
//! A solid feature's eye controls its result body. Sketches and references have
//! their own visibility.

use crate::document::{AxisKind, Document, Feature, FeatureId, FeatureKind, PlaneKind, Reference, Selection, ViewItem};
use crate::state::{AppState, EditorParams};
use crate::theme;
use egui::{Rect, Sense, Stroke, pos2, vec2};
use soliddraft_kernel_api::BodyId;
use std::collections::HashSet;

pub(crate) fn active_body_shown(doc: &Document) -> bool {
    body_shown(doc) && doc.display_state().is_none_or(|state| !state.view.hidden.contains(&doc.active_body))
}

/// What the viewport draws of the part's items this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visible {
    /// Whether the active body's overlays show.
    pub body: bool,
    pub hidden_bodies: HashSet<BodyId>,
    /// In [`PlaneKind::ALL`] order.
    pub planes: [bool; 3],
    /// In [`AxisKind::ALL`] order.
    pub axes: [bool; 3],
    /// The sketches drawn on their planes.
    pub sketches: Vec<FeatureId>,
}

impl Visible {
    /// The part's bodies that are drawn: those neither their own view choice nor the active
    /// display state hides.
    pub fn meshes<'a>(
        &'a self,
        doc: &'a crate::document::Document,
    ) -> impl Iterator<Item = (BodyId, &'a std::sync::Arc<crate::document::DisplayMesh>)> {
        let hidden = doc.hidden_display_bodies();
        let shows = move |id: &BodyId| !self.hidden_bodies.contains(id) && !hidden.contains(id);
        doc.meshes.iter().filter(move |(id, _)| shows(id)).map(|(id, mesh)| (*id, mesh))
    }
}

/// Whether `item` shows in the viewport now.
pub fn shown(state: &AppState, item: ViewItem) -> bool {
    let doc = &state.doc;
    let choice = doc.view_choice(item);
    let references = &state.viewport.references;
    match item {
        ViewItem::Body(key) => body_shown_at(doc, key),
        ViewItem::Plane(plane) => {
            // A form that takes a plane shows the ones there are to pick.
            state.editor.as_ref().is_some_and(|editor| editor.takes_planes())
                || choice.unwrap_or(
                    origin_planes_shown(state) || doc.selection == Some(Selection::Reference(Reference::Plane(plane))),
                )
        }
        ViewItem::Axis(_) => choice.unwrap_or(
            references.always_show_origin_axes
                || matches!(doc.selection, Some(Selection::Reference(_)))
                || tool_wants_an_axis(state),
        ),
        ViewItem::Feature(id) => match doc.feature(id) {
            Some(f) if f.kind.is_plane() => choice.unwrap_or(true),
            Some(f) if matches!(&f.kind, crate::document::FeatureKind::Scan(s) if s.fit.is_none()) => {
                choice.unwrap_or(true)
            }
            // A feature asking for its sketch shows the ones it could use.
            Some(f) if f.is_sketch() => choice.unwrap_or(
                // Measure's own answer stands beside a clicked face or edge, not its sketch.
                state.selected_sketch() == Some(id)
                    && (!state.measure.open || matches!(doc.selection, Some(Selection::Feature(_))))
                    || state.editor.as_ref().is_some_and(|e| matches!(e.params, EditorParams::PickSketch(_)))
                        && doc.consumer_of(id).is_none(),
            ),
            Some(f) => body_shown_at(doc, f.body_key),
            None => false,
        },
    }
}

/// Whether the origin planes show without being asked: while the part has no body to sketch
/// on, or always where the user keeps them.
pub fn origin_planes_shown(state: &AppState) -> bool {
    let references = &state.viewport.references;
    references.show_origin_planes && (references.keep_origin_planes || state.doc.display_bodies().is_empty())
}

/// An axis is one of the open editor's inputs, so it has to be there to pick.
fn tool_wants_an_axis(state: &AppState) -> bool {
    state.editor.as_ref().is_some_and(|e| matches!(e.params, EditorParams::Revolve(_) | EditorParams::Pattern(_)))
}

/// Whether the active body shows.
pub(crate) fn body_shown(doc: &Document) -> bool {
    body_shown_at(doc, doc.active_body)
}

fn changes_body(f: &Feature) -> bool {
    !f.is_sketch() && !f.kind.is_plane() && !matches!(&f.kind, FeatureKind::Scan(s) if s.fit.is_none())
}

pub(crate) fn body_shown_at(doc: &Document, key: u32) -> bool {
    doc.view_choice(ViewItem::Body(key)).unwrap_or_else(|| {
        // Older parts stored a solid body's visibility on one of its feature rows.
        !doc.features
            .iter()
            .any(|f| f.body_key == key && changes_body(f) && doc.view_choice(ViewItem::Feature(f.id)) == Some(false))
    })
}

/// What the viewport draws this frame.
pub fn visible(state: &AppState) -> Visible {
    Visible {
        body: body_shown(&state.doc),
        hidden_bodies: state
            .doc
            .display_bodies()
            .into_iter()
            .filter_map(|(key, body)| (!body_shown_at(&state.doc, key)).then_some(body))
            .collect(),
        planes: PlaneKind::ALL.map(|p| shown(state, ViewItem::Plane(p))),
        axes: AxisKind::ALL.map(|a| shown(state, ViewItem::Axis(a))),
        sketches: state
            .doc
            .features
            .iter()
            .filter(|f| f.is_sketch() && shown(state, ViewItem::Feature(f.id)))
            .map(|f| f.id)
            .collect(),
    }
}

/// Whether the active body is the only one of several that shows.
pub(crate) fn isolated(doc: &Document) -> bool {
    let bodies = doc.display_bodies();
    let shown =
        |key: u32| body_shown_at(doc, key) && doc.display_state().is_none_or(|state| !state.view.hidden.contains(&key));
    bodies.len() > 1 && bodies.iter().all(|(key, _)| shown(*key) == (*key == doc.active_body))
}

/// Whether some body of the part is hidden.
pub(crate) fn any_body_hidden(doc: &Document) -> bool {
    let state = doc.display_state();
    doc.display_bodies()
        .into_iter()
        .any(|(key, _)| !body_shown_at(doc, key) || state.is_some_and(|state| state.view.hidden.contains(&key)))
}

/// The selected plane or sketch, which its right-click menu shows and hides.
pub(crate) fn selected_item(state: &AppState) -> Option<ViewItem> {
    let selection = state.doc.selection?;
    state.doc.plane_item(selection).or(match selection {
        Selection::Feature(id) if state.doc.feature(id)?.is_sketch() => Some(ViewItem::Feature(id)),
        _ => None,
    })
}

/// Whether the selected plane or sketch stays in view once it is no longer selected. A
/// hidden one shows while it is selected, so [`shown`] cannot say which to offer.
pub(crate) fn stays_shown(state: &AppState) -> Option<bool> {
    let item = selected_item(state)?;
    Some(state.doc.view_choice(item).unwrap_or(match item {
        ViewItem::Plane(_) => origin_planes_shown(state),
        _ => state.doc.plane_item(state.doc.selection?).is_some(),
    }))
}

/// Shows `item` when hidden and hides it when shown.
pub fn toggle(state: &mut AppState, item: ViewItem) {
    let show = !shown(state, item);
    let doc = &mut state.doc;
    if let ViewItem::Feature(id) = item
        && let Some(key) = doc.feature(id).filter(|f| changes_body(f)).map(|f| f.body_key)
    {
        doc.set_view_choice(ViewItem::Body(key), None);
        if show {
            let hidden: Vec<_> = doc
                .features
                .iter()
                .filter(|f| {
                    f.body_key == key && changes_body(f) && doc.view_choice(ViewItem::Feature(f.id)) == Some(false)
                })
                .map(|f| f.id)
                .collect();
            for feature in hidden {
                doc.set_view_choice(ViewItem::Feature(feature), None);
            }
        }
    }
    doc.set_view_choice(item, Some(show));
}

/// The width a row keeps free at its right end for the eye.
pub const EYE_WIDTH: f32 = 24.0;

/// The eye at the right end of `row`, the row of `item` called `name`: open while the
/// item shows, grey and struck through while it is hidden. One click shows or hides the
/// item; it selects, renames, edits and discloses nothing.
pub fn eye(ui: &mut egui::Ui, state: &mut AppState, row: Rect, item: ViewItem, name: &str) {
    let shown = shown(state, item);
    let rect = Rect::from_center_size(
        pos2(row.right() - 4.0 - EYE_WIDTH / 2.0, row.center().y),
        vec2(EYE_WIDTH - 4.0, row.height() - 6.0),
    );
    let resp = ui.interact(rect, ui.id().with(("eye", format!("{item:?}"))), Sense::click());
    let action = format!("{} {name}", if shown { "Hide" } else { "Show" });
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &action));
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control(&action, resp.rect);
    ui.ctx().accesskit_node_builder(resp.id, |node| {
        node.set_state_description(if shown { "Shown" } else { "Hidden" });
    });
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        if resp.hovered() {
            painter.rect_filled(rect, egui::CornerRadius::same(4), theme::hover());
        }
        let color = if shown { theme::ink() } else { theme::muted() };
        let c = rect.center();
        // A lens of two arcs around a pupil.
        let lid = |sign: f32| -> Vec<egui::Pos2> {
            (0..=12)
                .map(|i| {
                    let u = i as f32 / 6.0 - 1.0;
                    pos2(c.x + 6.5 * u, c.y + sign * 4.0 * (1.0 - u * u))
                })
                .collect()
        };
        let stroke = Stroke::new(1.2, color);
        painter.add(egui::Shape::line(lid(-1.0), stroke));
        painter.add(egui::Shape::line(lid(1.0), stroke));
        if shown {
            painter.circle_filled(c, 2.0, color);
        } else {
            painter.circle_stroke(c, 1.8, stroke);
            painter.line_segment([c + vec2(-6.0, 5.0), c + vec2(6.0, -5.0)], stroke);
        }
    }
    let clicked = resp.clicked();
    resp.on_hover_text(action);
    if clicked {
        toggle(state, item);
    }
}
