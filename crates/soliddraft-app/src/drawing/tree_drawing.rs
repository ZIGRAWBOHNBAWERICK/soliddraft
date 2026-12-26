//! The drawing tree: document, sheets with their size, scale and projection, the sheet
//! format, each view with its model reference and its children indented under it,
//! annotations under their views, and tables. Status dots: green up to date, amber
//! changed, red dangling.

use super::{DrawingAction, DrawingSel, DrawingTool, LinkState, PlaceKind, SHEET};
use crate::icons::{self, Icon};
use crate::menu::{self, Row};
use crate::state::{AppAction, AppState};
use crate::theme;
use egui::{Align2, Color32, CornerRadius, Rect, Sense, Stroke, pos2, vec2};
use soliddraft_drawing::display::annotation_name;
use soliddraft_drawing::display::scale_text;
use soliddraft_drawing::project::view_label_in;
use soliddraft_drawing::project::{effective_scale, view_scale};
use soliddraft_drawing::{AnnotationKind, AnnotationState, Command, Projection, ViewId, ViewKind, ViewScale};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Dot {
    None,
    Ok,
    Warn,
    Error,
}

struct RowSpec<'a> {
    indent: u8,
    chevron: Option<bool>,
    icon: Icon,
    name: &'a str,
    sub: &'a str,
    selected: bool,
    dim: bool,
    dot: Dot,
    tip: Option<&'a str>,
}

fn row(ui: &mut egui::Ui, spec: RowSpec<'_>) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), theme::ROW_HEIGHT), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, spec.selected, spec.name));
    if !ui.is_rect_visible(rect) {
        return resp;
    }
    let painter = ui.painter();
    let inner = Rect::from_min_max(pos2(rect.left() + 4.0, rect.top()), pos2(rect.right() - 4.0, rect.bottom()));
    if spec.selected {
        painter.rect_filled(inner, CornerRadius::same(5), theme::selection_bg());
    } else if resp.hovered() {
        painter.rect_filled(inner, CornerRadius::same(5), theme::hover());
    }
    let x0 = rect.left() + 10.0 + spec.indent as f32 * 18.0;
    let ink = if spec.selected {
        theme::selection_ink()
    } else if spec.dim {
        theme::muted()
    } else {
        theme::ink()
    };
    if let Some(open) = spec.chevron {
        let icon = if open { Icon::ChevronDown } else { Icon::ChevronRight };
        icons::paint(
            painter,
            icon,
            Rect::from_center_size(pos2(x0 + 4.0, rect.center().y), vec2(11.0, 11.0)),
            theme::muted(),
        );
    }
    icons::paint(painter, spec.icon, Rect::from_center_size(pos2(x0 + 20.0, rect.center().y), vec2(15.0, 15.0)), ink);
    let name_x = x0 + 32.0;
    let galley = painter.layout_no_wrap(spec.name.to_owned(), theme::font(12.5), ink);
    painter.galley(pos2(name_x, rect.center().y - galley.size().y / 2.0), galley.clone(), ink);
    if !spec.sub.is_empty() {
        painter.text(
            pos2(name_x + galley.size().x + 8.0, rect.center().y),
            Align2::LEFT_CENTER,
            spec.sub,
            theme::font(11.0),
            theme::muted(),
        );
    }
    let dot_colour = match spec.dot {
        Dot::None => None,
        Dot::Ok => Some(theme::ok()),
        Dot::Warn => Some(theme::warn()),
        Dot::Error => Some(theme::error()),
    };
    if let Some(c) = dot_colour {
        painter.circle_filled(pos2(rect.right() - 14.0, rect.center().y), 3.5, c);
    }
    match spec.tip {
        Some(t) => resp.on_hover_text(t),
        None => resp,
    }
}

fn view_dot<'a>(
    view: &soliddraft_drawing::View,
    update_reason: Option<&str>,
    annotations: impl Iterator<Item = &'a soliddraft_drawing::Annotation>,
) -> Dot {
    if update_reason.is_some() {
        return Dot::Warn;
    }
    if !view.is_printed() {
        return Dot::None;
    }
    let worst = annotations
        .map(|a| match a.state {
            AnnotationState::Ok => 0,
            AnnotationState::Changed { .. } => 1,
            AnnotationState::Dangling { .. } => 2,
        })
        .max()
        .unwrap_or(0);
    match worst {
        2 => Dot::Error,
        1 => Dot::Warn,
        _ => Dot::Ok,
    }
}

pub fn show(ui: &mut egui::Ui, state: &mut AppState) {
    let below = crate::behind::below(state);
    let Some(s) = state.drawing.session.as_mut() else { return };
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let title = if s.doc.dirty { format!("{} •", s.title()) } else { s.title() };
    let dangling = s.doc.dangling_count();
    let changed = s.doc.attention_count() - dangling;
    let refused = s.doc.refused_views().count();
    let (status, colour) = if refused > 0 {
        (format!("{refused} refused"), theme::error())
    } else if let Some(marker) = s.marker() {
        marker
    } else if dangling > 0 {
        (format!("{dangling} dangling"), theme::error())
    } else if changed > 0 {
        (format!("{changed} changed"), theme::warn())
    } else if let Some(changed) = &below {
        (changed.clone(), theme::warn())
    } else {
        (format!("Up to date · rev {}", s.doc.drawing.model.pinned.short()), theme::ok())
    };
    let status = ui.painter().layout_no_wrap(status, theme::font_medium(11.0), colour);
    let status_left = head.right() - 12.0 - status.size().x;
    ui.painter().galley(pos2(status_left, head.center().y - status.size().y / 2.0), status, colour);
    // The title keeps to the room left of the status: in a narrow side column a long
    // name is cut there instead of running under it.
    let room = egui::Rect::from_min_max(head.min, pos2((status_left - 8.0).max(head.left()), head.bottom()));
    ui.painter().with_clip_rect(room).text(
        pos2(head.left() + 12.0, head.center().y),
        Align2::LEFT_CENTER,
        title,
        theme::font_semibold(12.5),
        theme::ink(),
    );
    ui.painter().hline(head.x_range(), head.bottom() - 0.5, Stroke::new(1.0, theme::line()));

    let mut actions: Vec<DrawingAction> = Vec::new();
    let selection = s.selection;
    egui::ScrollArea::vertical().id_salt("drawing_tree").auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(4.0);
        let doc_name = s.title();
        if row(
            ui,
            RowSpec {
                indent: 0,
                chevron: None,
                icon: Icon::Open,
                name: &doc_name,
                sub: "",
                selected: false,
                dim: false,
                dot: Dot::None,
                tip: Some("The drawing document"),
            },
        )
        .clicked()
        {
            actions.push(DrawingAction::Select(None));
        }
        // The model reference: the part the drawing shows, with the SolidWorks
        // out-of-date glyph when a newer version is available or the part is missing.
        {
            let model = &s.doc.drawing.model;
            let file = model.path.rsplit('/').next().unwrap_or(&model.path).to_owned();
            let sub = format!("rev {}", model.pinned.short());
            let state = s.link_state();
            let (dot, tip) = match (&state, s.doc.rebuild_guidance()) {
                (LinkState::Missing, _) => (Dot::Error, "Not found: select for the repair".to_owned()),
                (_, Some(guidance)) => (Dot::Warn, guidance.into()),
                (LinkState::Newer { now }, _) => (
                    Dot::Warn,
                    format!("Newer version available (rev {}): Rebuild brings the views to it", now.short()),
                ),
                _ if s.doc.is_stale() => (Dot::Warn, "The open part moved on: Rebuild brings the views to it".into()),
                _ if !s.is_up_to_date() => (Dot::Warn, "Some views need a rebuild".into()),
                (LinkState::Current, _) if below.is_some() => (Dot::Warn, below.clone().unwrap_or_default()),
                (LinkState::Current, _) => (Dot::Ok, format!("Up to date · {}", s.found_words())),
                (LinkState::Unverified, _) => (Dot::None, "Not a SolidDraft document; no revision to compare".into()),
                (LinkState::Unknown, _) => (Dot::None, "Not resolved yet".into()),
            };
            let r = row(
                ui,
                RowSpec {
                    indent: 1,
                    chevron: None,
                    icon: Icon::Extrude,
                    name: &file,
                    sub: &sub,
                    selected: selection == Some(DrawingSel::Model),
                    dim: false,
                    dot,
                    tip: Some(&tip),
                },
            );
            if let Some(colour) = match &state {
                LinkState::Missing => Some(theme::error()),
                LinkState::Newer { .. } => Some(theme::warn()),
                _ if !s.is_up_to_date() => Some(theme::warn()),
                _ => None,
            } {
                let glyph = Rect::from_center_size(pos2(r.rect.right() - 34.0, r.rect.center().y), vec2(14.0, 14.0));
                super::reference::glyph(ui.painter(), glyph, colour);
            }
            if r.clicked() {
                actions.push(DrawingAction::Select(Some(DrawingSel::Model)));
            }
            menu::context(&r, &file, |ui| {
                let guidance = s.doc.rebuild_guidance();
                let rebuild = Row::new(Icon::Redo, "Rebuild");
                if rebuild.enabled(guidance.is_none(), guidance.unwrap_or_default()).show(ui) {
                    actions.push(DrawingAction::Rebuild);
                }
                if state == LinkState::Missing && Row::new(Icon::Repair, "Repair reference…").show(ui) {
                    actions.push(DrawingAction::ShowRepair { replace: false });
                }
                if Row::new(Icon::Import, "Replace model…").show(ui) {
                    actions.push(DrawingAction::ShowRepair { replace: true });
                }
            });
        }
        for (si, sheet) in s.doc.drawing.sheets.iter().enumerate() {
            let projection = match sheet.projection {
                Projection::FirstAngle => "first angle",
                Projection::ThirdAngle => "third angle",
            };
            let sub = format!("({} · {} · {projection})", sheet.size.name, sheet.scale);
            let sheet_name = sheet.name.replace("Sheet", "Sheet ");
            let r = row(
                ui,
                RowSpec {
                    indent: 1,
                    chevron: Some(true),
                    icon: Icon::Rectangle,
                    name: &sheet_name,
                    sub: &sub,
                    selected: selection.is_none() && si == s.sheet,
                    dim: false,
                    dot: Dot::None,
                    tip: Some("Sheet properties are in the property panel"),
                },
            );
            if r.clicked() {
                actions.push(DrawingAction::SetSheet(si));
                actions.push(DrawingAction::Select(None));
            }
            let sheet_count = s.doc.drawing.sheets.len();
            let blocker = super::sheets::delete_blocker(&s.doc.drawing, si);
            menu::context(&r, &sheet_name, |ui| {
                if Row::new(Icon::Text, "Rename…").show(ui) {
                    actions.push(DrawingAction::SetSheet(si));
                    actions.push(DrawingAction::Select(None));
                    s.sheet_rename = Some((si, sheet.name.clone()));
                }
                if Row::new(Icon::Plus, "Add sheet").show(ui) {
                    actions.push(DrawingAction::AddSheet);
                }
                if si > 0 && Row::new(Icon::ChevronUp, "Move up").show(ui) {
                    actions.push(DrawingAction::MoveSheet { sheet: si, to: si - 1 });
                }
                if si + 1 < sheet_count && Row::new(Icon::ChevronDown, "Move down").show(ui) {
                    actions.push(DrawingAction::MoveSheet { sheet: si, to: si + 1 });
                }
                menu::line(ui);
                let delete = Row::new(Icon::Trash, "Delete sheet").danger(true);
                if delete.enabled(blocker.is_none(), blocker.clone().unwrap_or_default()).show(ui) {
                    actions.push(DrawingAction::DeleteSheet(si));
                }
            });
            let format = soliddraft_drawing::library::template(s.doc.drawing.sheets[si].template.as_str());
            let format_name = format!("Sheet format {}", format.name.split(" ·").next().unwrap_or("").trim());
            let r = row(
                ui,
                RowSpec {
                    indent: 2,
                    chevron: None,
                    icon: Icon::Props,
                    name: &format_name,
                    sub: "",
                    selected: selection == Some(DrawingSel::Format),
                    dim: false,
                    dot: Dot::None,
                    tip: Some("Border, zones and title block, from the template"),
                },
            );
            if r.clicked() {
                actions.push(DrawingAction::Select(Some(DrawingSel::Format)));
            }
            // Views: parents first, children indented under them.
            let model = &s.doc.drawing.meta.title;
            // Each view right after its parent, children in sheet order.
            fn descend(sheet: &soliddraft_drawing::Sheet, parent: ViewId, depth: u8, order: &mut Vec<(ViewId, u8)>) {
                for c in sheet.views.iter().filter(|c| c.parent() == Some(parent)) {
                    order.push((c.id, depth));
                    if depth < 12 {
                        descend(sheet, c.id, depth + 1, order);
                    }
                }
            }
            let mut order: Vec<(ViewId, u8)> = Vec::new();
            for v in sheet.views.iter().filter(|v| v.parent().is_none() || sheet.view(v.parent().unwrap()).is_none()) {
                order.push((v.id, 2));
                descend(sheet, v.id, 3, &mut order);
            }
            for (id, depth) in order {
                let v = sheet.view(id).unwrap();
                let name = view_label_in(&s.doc.drawing, sheet, v);
                let update_reason = s.doc.view_update_reason(v);
                // A derived view's scale and its location on another sheet.
                let mut sub = String::new();
                let own = view_scale(&s.doc.drawing, v.id).unwrap_or_else(|_| effective_scale(sheet, v));
                if matches!(v.kind, ViewKind::Detail { .. })
                    || (v.scale != ViewScale::Sheet && (own - sheet.scale.factor()).abs() > 1e-9)
                {
                    sub = format!("({})", scale_text(own));
                }
                if let Some(p) = v.parent()
                    && sheet.view(p).is_none()
                    && let Some(ps) = s.doc.drawing.sheets.iter().position(|sh| sh.view(p).is_some())
                {
                    sub = format!("{sub} from Sheet {}", ps + 1).trim().to_owned();
                }
                let icon = match v.kind {
                    ViewKind::Section { .. } => Icon::Section,
                    ViewKind::Detail { .. } => Icon::Search,
                    ViewKind::Auxiliary { .. } => Icon::Plane,
                    ViewKind::Flat { .. } => Icon::BaseFlange,
                    _ => Icon::Display,
                };
                let dot = view_dot(v, update_reason, sheet.annotations_of(id));
                let open = s.expanded.contains(&id) || depth == 2;
                let r = row(
                    ui,
                    RowSpec {
                        indent: depth,
                        chevron: Some(open),
                        icon,
                        name: &name,
                        sub: &sub,
                        selected: selection == Some(DrawingSel::View(id)),
                        dim: v.excluded_from_update,
                        dot,
                        tip: Some(update_reason.unwrap_or("Click to select; double-click to fold a view off it")),
                    },
                );
                if r.clicked() {
                    if r.interact_pointer_pos().is_some_and(|p| p.x < r.rect.left() + 14.0 + depth as f32 * 18.0) {
                        if s.expanded.contains(&id) {
                            s.expanded.remove(&id);
                        } else {
                            s.expanded.insert(id);
                        }
                    } else {
                        actions.push(DrawingAction::Select(Some(DrawingSel::View(id))));
                    }
                }
                if r.double_clicked() {
                    actions.push(DrawingAction::SetTool(DrawingTool::PlaceView(PlaceKind::Projected { parent: id })));
                }
                let id_copy = id;
                let excluded = v.excluded_from_update;
                let aligned = v.alignment.is_some();
                menu::context(&r, &name, |ui| {
                    if Row::new(Icon::Views, "Projected view from here").show(ui) {
                        actions.push(DrawingAction::SetTool(DrawingTool::PlaceView(PlaceKind::Projected {
                            parent: id_copy,
                        })));
                    }
                    if aligned && Row::new(Icon::Construction, "Break alignment").show(ui) {
                        actions.push(DrawingAction::Command(soliddraft_drawing::Command::BreakAlignment {
                            view: id_copy,
                        }));
                    }
                    if Row::new(Icon::Redo, "Update automatically").selected(!excluded).show(ui) {
                        actions.push(DrawingAction::Command(Command::SetViewExcluded {
                            view: id_copy,
                            excluded: !excluded,
                        }));
                    }
                    menu::line(ui);
                    if Row::new(Icon::Trash, "Delete view").danger(true).show(ui) {
                        actions.push(DrawingAction::Select(Some(DrawingSel::View(id_copy))));
                        actions.push(DrawingAction::DeleteSelection);
                    }
                });
                if open && depth == 2 {
                    let reference = format!("{model} rev {}", super::document::DrawingDoc::view_revision(v));
                    let tip = update_reason.unwrap_or("The part revision this view shows");
                    row(
                        ui,
                        RowSpec {
                            indent: depth + 1,
                            chevron: None,
                            icon: Icon::Extrude,
                            name: &reference,
                            sub: "",
                            selected: false,
                            dim: true,
                            dot: Dot::None,
                            tip: Some(tip),
                        },
                    );
                }
            }
            // Annotations.
            let n = sheet.annotations.len();
            let attention = sheet.annotations.iter().filter(|a| a.needs_attention()).count();
            let dangling_here =
                sheet.annotations.iter().filter(|a| matches!(a.state, AnnotationState::Dangling { .. })).count();
            let label = if dangling_here > 0 {
                format!("Annotations ({n} · {dangling_here} dangling)")
            } else if attention > 0 {
                format!("Annotations ({n} · {attention} changed)")
            } else {
                format!("Annotations ({n})")
            };
            let r = row(
                ui,
                RowSpec {
                    indent: 2,
                    chevron: Some(s.annotations_open),
                    icon: Icon::SmartDim,
                    name: &label,
                    sub: "",
                    selected: false,
                    dim: false,
                    dot: Dot::None,
                    tip: None,
                },
            );
            if r.clicked() {
                s.annotations_open = !s.annotations_open;
            }
            if s.annotations_open {
                let style = super::document::DrawingDoc::style(sheet);
                for a in &sheet.annotations {
                    let name = annotation_name(a, style);
                    let view_name = if a.view == SHEET {
                        "sheet".to_owned()
                    } else {
                        sheet.view(a.view).map(|v| view_label_in(&s.doc.drawing, sheet, v)).unwrap_or_default()
                    };
                    let (dot, sub) = match &a.state {
                        AnnotationState::Ok => (Dot::Ok, view_name.clone()),
                        AnnotationState::Changed { previous } => (Dot::Warn, format!("was {previous} · {view_name}")),
                        AnnotationState::Dangling { .. } => (Dot::Error, format!("dangling · {view_name}")),
                    };
                    let icon = match &a.body {
                        AnnotationKind::Dimension(_) | AnnotationKind::DimensionSet(_) => Icon::SmartDim,
                        AnnotationKind::Note { .. } => Icon::Chat,
                        AnnotationKind::HoleCallout { .. } => Icon::Hole,
                        AnnotationKind::CentreMark | AnnotationKind::Centreline => Icon::Point,
                        AnnotationKind::Gdt { .. } | AnnotationKind::PositionFrame { .. } => Icon::Rectangle,
                        AnnotationKind::Datum { .. } | AnnotationKind::DatumTarget { .. } => Icon::Plane,
                        AnnotationKind::RevisionSymbol { .. } => Icon::Rollback,
                        _ => Icon::Material,
                    };
                    let r = row(
                        ui,
                        RowSpec {
                            indent: 3,
                            chevron: None,
                            icon,
                            name: &name,
                            sub: &sub,
                            selected: selection == Some(DrawingSel::Annotation(a.id)),
                            dim: false,
                            dot,
                            tip: None,
                        },
                    );
                    if r.clicked() {
                        actions.push(DrawingAction::Select(Some(DrawingSel::Annotation(a.id))));
                    }
                    let id = a.id;
                    menu::context(&r, &name, |ui| {
                        if Row::new(Icon::Trash, "Delete").danger(true).show(ui) {
                            actions.push(DrawingAction::Select(Some(DrawingSel::Annotation(id))));
                            actions.push(DrawingAction::DeleteSelection);
                        }
                    });
                }
            }
            use soliddraft_drawing::TableKind;
            let listings = sheet.tables.iter().enumerate();
            for (i, table) in listings.filter(|(_, t)| t.kind.lists_a_view()) {
                let (icon, kind) = match table.kind {
                    TableKind::Bend => (Icon::BaseFlange, "Bend table"),
                    _ => (Icon::Hole, "Hole table"),
                };
                let name = table
                    .hole_view
                    .and_then(|id| sheet.view(id))
                    .map(|v| view_label_in(&s.doc.drawing, sheet, v))
                    .unwrap_or_default();
                let r = row(
                    ui,
                    RowSpec {
                        indent: 2,
                        chevron: None,
                        icon,
                        name: kind,
                        sub: &name,
                        selected: selection == Some(DrawingSel::HoleTable(i)) && si == s.sheet,
                        dim: false,
                        dot: Dot::None,
                        tip: None,
                    },
                );
                if r.clicked() {
                    actions.push(DrawingAction::SetSheet(si));
                    actions.push(DrawingAction::Select(Some(DrawingSel::HoleTable(i))));
                }
            }
            let revisions = sheet.revision_table().map(|t| t.revisions.len());
            let rev_sub = match revisions {
                Some(n) => format!("({n} row{})", if n == 1 { "" } else { "s" }),
                None => "(none yet)".to_owned(),
            };
            let r = row(
                ui,
                RowSpec {
                    indent: 2,
                    chevron: None,
                    icon: Icon::Tree,
                    name: "Revision table",
                    sub: &rev_sub,
                    selected: selection == Some(DrawingSel::Revisions) && si == s.sheet,
                    dim: revisions.is_none(),
                    dot: Dot::None,
                    tip: Some("The sheet's revisions; the first row makes the table"),
                },
            );
            if r.clicked() {
                actions.push(DrawingAction::SetSheet(si));
                actions.push(DrawingAction::Select(Some(DrawingSel::Revisions)));
            }
        }
        ui.add_space(8.0);
        let _ = Color32::WHITE;
    });
    for a in actions {
        state.push(AppAction::Drawing(a));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fallback_view_has_no_status_dot() {
        let drawing = soliddraft_drawing::fixture::bracket_a3();
        let sheet = &drawing.sheets[0];
        let mut view = sheet.views[0].clone();
        assert!(view_dot(&view, None, std::iter::empty()) == Dot::Ok);
        view.geometry.display_only = true;
        assert!(view_dot(&view, None, sheet.annotations_of(view.id)) == Dot::None);
    }
}
