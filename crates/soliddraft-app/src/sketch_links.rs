//! Convert entities and Silhouette edges: edges of the part and outlines of its curved
//! faces projected onto the open sketch. Each projection is linked to its source by
//! persistent name, so it follows the part on every rebuild (see
//! [`soliddraft_model::LinkSource`]).

use crate::document::{Command, Document, Selection, model_id};
use crate::sketch::solve;
use crate::state::{AppAction, AppState, SketchSel, Tool};
use soliddraft_model::LinkSource;
use soliddraft_sketch::{ModelLink, ModelLinkKind};

/// What a pick of the part stands for with the active tool: an edge, a face's edges, or
/// a curved face's outline.
fn sources(doc: &Document, tool: Tool, pick: Selection) -> Result<Vec<LinkSource>, &'static str> {
    const UNNAMED: &str = "That cannot be linked until the part finishes building";
    match (tool, pick) {
        (Tool::Convert, Selection::Edge(edge)) => doc.edge_ref(edge).map(|r| vec![LinkSource::Edge(r)]).ok_or(UNNAMED),
        (Tool::Convert, Selection::Face(face)) => {
            doc.face_edge_refs(face).map(|refs| refs.into_iter().map(LinkSource::Edge).collect()).ok_or(UNNAMED)
        }
        (Tool::Silhouette, Selection::Face(face)) if doc.face_plane(face).is_some() => {
            Err("A flat face has no outline of its own; Convert entities projects its edges")
        }
        (Tool::Silhouette, Selection::Face(face)) => {
            doc.any_face_ref(face).map(|r| vec![LinkSource::Silhouette(r)]).ok_or(UNNAMED)
        }
        (Tool::Silhouette, _) => Err("Pick a curved face of the part"),
        _ => Err("Pick an edge or a face of the part"),
    }
}

/// Projects what `pick` stands for onto the open sketch and links it to its source.
/// Returns the sketch edit to commit, or none when nothing was added; the sketch says why.
pub(crate) fn pick(state: &mut AppState, pick: Selection) -> Option<AppAction> {
    let doc = &state.doc;
    let s = state.sketch.as_mut()?;
    let found = match sources(doc, s.tool, pick) {
        Ok(found) => found,
        Err(why) => {
            s.say(why);
            return None;
        }
    };
    let (mut added, mut refused) = (0, None);
    for source in found {
        let named = source.link(Vec::new());
        let same = |l: &&mut ModelLink| l.kind == named.kind && l.reference == named.reference;
        if let Some(link) = s.sketch.links.iter_mut().find(same) {
            if link.attachment {
                // A relation names the edge already; from here on the sketch draws it too.
                link.attachment = false;
                let ids = link.entities.clone();
                s.sketch.entities.iter_mut().filter(|e| ids.contains(&e.id)).for_each(|e| e.construction = false);
                added += 1;
                continue;
            }
            refused = Some("That is already projected onto this sketch".to_owned());
            continue;
        }
        match doc.model().link_curves(model_id(s.feature), &source) {
            Ok(kinds) => {
                let ids = kinds.into_iter().map(|kind| s.sketch.add(kind, false)).collect();
                s.sketch.links.push(source.link(ids));
                added += 1;
            }
            Err(why) => refused = Some(why),
        }
    }
    if added == 0 {
        s.say(refused.unwrap_or_else(|| "Nothing to project".to_owned()));
        return None;
    }
    solve::solve(&mut s.sketch, None, true);
    s.say(if added == 1 {
        "Projected; it follows the part".to_owned()
    } else {
        format!("{added} projected; they follow the part")
    });
    Some(AppAction::Command(Command::EditSketch { id: s.feature, sketch: s.sketch.clone() }))
}

/// What a sketch says of an edge or corner its relations name and the part has lost.
pub(crate) fn gone(link: &ModelLink) -> String {
    let what = if link.kind == ModelLinkKind::Corner { "A corner" } else { "An edge" };
    format!("{what} of the part this sketch was attached to is gone.")
}

/// The warning a sketch puts on its tree row when the part has lost what it follows.
pub(crate) fn lost(kind: &crate::document::FeatureKind) -> Option<String> {
    let crate::document::FeatureKind::Sketch(s) = kind else { return None };
    let link = s.sketch.missing_links().find(|l| l.context.is_none())?;
    Some(if link.attachment {
        format!(
            "{} It stays where it was. Open it, then drag the point onto another one or delete the red mark.",
            gone(link)
        )
    } else {
        "An edge projected into this sketch is gone from the part. The curve stays where it was. Open the sketch, \
         then delete the curve or unlink it."
            .to_owned()
    })
}

/// Makes the selected projected curves ordinary sketch geometry where they lie now.
pub(crate) fn unlink(state: &mut AppState) -> Option<AppAction> {
    let s = state.sketch.as_mut()?;
    let ids: Vec<_> = s
        .selection
        .iter()
        .filter_map(|sel| match sel {
            SketchSel::Entity(id) => Some(*id),
            SketchSel::Point(p) => Some(p.entity),
            SketchSel::Constraint(_) => None,
        })
        .filter(|id| s.sketch.is_linked(*id))
        .collect();
    if ids.is_empty() {
        s.say("Select a projected curve to unlink");
        return None;
    }
    let shown = s.sketch.clone();
    s.sketch.release(&shown, |sketch| ids.into_iter().for_each(|id| sketch.unlink(id)));
    Some(AppAction::Command(Command::EditSketch { id: s.feature, sketch: s.sketch.clone() }))
}

/// True when the open sketch has a projected curve selected.
pub(crate) fn linked_selected(state: &AppState) -> bool {
    state.sketch.as_ref().is_some_and(|s| {
        s.selection.iter().any(|sel| match sel {
            SketchSel::Entity(id) => s.sketch.is_linked(*id),
            SketchSel::Point(p) => s.sketch.is_linked(p.entity),
            SketchSel::Constraint(_) => false,
        })
    })
}
