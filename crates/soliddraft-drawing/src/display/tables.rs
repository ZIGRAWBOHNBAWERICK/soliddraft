//! Tables on a sheet. The revision table lists the drawing's revisions, oldest first,
//! with the zones their revision symbols are in.

use soliddraft_kernel_api::Point2;

use super::{Context, DisplayList, Item, Owner, PathItem, Role, TextItem, VAlign, line, rect, to_sheet, zone_at};
use crate::Drawing;
use crate::annotation::AnnotationKind;
use crate::assembly::bom_filename;
use crate::library::{self, Align, Weight};
use crate::sheet::{Sheet, Table, TableKind};

/// The revision table's columns: heading and width in millimetres.
pub const REVISION_COLUMNS: [(&str, f64); 5] =
    [("ZONE", 16.0), ("REV", 12.0), ("DESCRIPTION", 70.0), ("DATE", 24.0), ("APPROVED", 24.0)];

const HOLE_COLUMNS: [(&str, f64); 4] = [("ID", 12.0), ("X (mm)", 19.0), ("Y (mm)", 19.0), ("DIA (mm)", 23.0)];

const BEND_COLUMNS: [(&str, f64); 5] =
    [("ID", 12.0), ("DIRECTION", 22.0), ("ANGLE", 18.0), ("RADIUS (mm)", 24.0), ("ALLOWANCE (mm)", 30.0)];

/// Height of each row of a table, in millimetres.
const ROW: f64 = 7.0;

/// Width and height of a revision table with `rows` revisions: a title row, a heading
/// row and one row per revision.
pub fn revision_table_size(rows: usize) -> (f64, f64) {
    (REVISION_COLUMNS.iter().map(|(_, w)| w).sum(), ROW * (rows as f64 + 2.0))
}

/// Width and height of a hole table with `rows` holes: a title row, a heading row and one
/// row per hole.
pub fn hole_table_size(rows: usize) -> (f64, f64) {
    (HOLE_COLUMNS.iter().map(|(_, w)| w).sum(), ROW * (rows as f64 + 2.0))
}

/// Width and height of a bend table with `rows` bends: a title row, a heading row and
/// one row per bend.
pub fn bend_table_size(rows: usize) -> (f64, f64) {
    (BEND_COLUMNS.iter().map(|(_, w)| w).sum(), ROW * (rows as f64 + 2.0))
}

/// Where a sheet's revision table goes when it is made: its top-left corner in the
/// top-right corner of the drawing area, or, when views are there, just above the
/// title block, or in the top-left corner; the first that covers no view and no table.
pub fn revision_table_home(sheet: &Sheet) -> Point2 {
    let f = library::template(sheet.template.as_str());
    let [l, _, r, t] = f.frame();
    let band = f.zones.band;
    let (w, h) = revision_table_size(0);
    let o = f.title_block_origin();
    let candidates = [
        Point2::new(r - band - w, t - band),
        Point2::new(r - band - w, o.v + f.title_block.height + GAP + h),
        Point2::new(l + band, t - band),
    ];
    let clear =
        |p: &Point2| {
            let rect = [p.u, p.v - h, p.u + w, p.v];
            sheet.views.iter().map(crate::project::view_bounds).chain(table_bounds(sheet)).all(|[a, b, c, d]| {
                rect[2] <= a - GAP || c + GAP <= rect[0] || rect[3] <= b - GAP || d + GAP <= rect[1]
            })
        };
    candidates.iter().copied().find(clear).unwrap_or(candidates[0])
}

/// Whether a table of `size` with its top-left corner at `at` is inside the drawing area of a
/// sheet with `template` and off its title block.
pub(crate) fn fits_sheet(template: &str, at: Point2, (w, h): (f64, f64)) -> bool {
    let f = library::template(template);
    let [l, b, r, t] = f.frame();
    let band = f.zones.band;
    let (o, e) = (f.title_block_origin(), 1e-9);
    let inside = at.u >= l + band - e && at.u + w <= r - band + e && at.v <= t - band + e && at.v - h >= b + band - e;
    let clear = at.u >= o.u + f.title_block.width - e
        || at.u + w <= o.u + e
        || at.v - h >= o.v + f.title_block.height - e
        || at.v <= o.v + e;
    inside && clear
}

/// Room kept between a table and the views or title block around it.
const GAP: f64 = 3.0;

/// Where the top-left corner of a table of `size` listing `view` goes: below the view,
/// right of it, left of it or in a corner of the drawing area; the first that covers no
/// view, no table and not the title block, or else below the view.
pub fn table_home(sheet: &Sheet, view: &crate::View, (w, h): (f64, f64)) -> Point2 {
    let f = library::template(sheet.template.as_str());
    let [l, b, r, t] = f.drawing_area();
    let o = f.title_block_origin();
    let [x0, y0, x1, y1] = crate::project::view_bounds(view);
    // Clear of the view's caption below it.
    let below = Point2::new(x0, y0 - 16.0);
    let candidates = [
        below,
        Point2::new(x1 + 4.0 * GAP, y1),
        Point2::new(x0 - 4.0 * GAP - w, y1),
        Point2::new(l + GAP, t - GAP),
        Point2::new(l + GAP, b + h + GAP),
        Point2::new(r - w - GAP, t - GAP),
    ];
    let mut blocked: Vec<[f64; 4]> = sheet.views.iter().map(crate::project::view_bounds).collect();
    blocked.extend(table_bounds(sheet));
    blocked.push([o.u, o.v, o.u + f.title_block.width, o.v + f.title_block.height]);
    let clear = |p: &Point2| {
        let [a, c, d, e] = [p.u, p.v - h, p.u + w, p.v];
        a >= l
            && c >= b
            && d <= r
            && e <= t
            && blocked.iter().all(|k| d <= k[0] - GAP || k[2] + GAP <= a || e <= k[1] - GAP || k[3] + GAP <= c)
    };
    candidates.iter().copied().find(clear).unwrap_or(below)
}

/// The place nearest to `at` where a table of `size` is on the paper and off the title block of a
/// sheet with `template`. `None` when there is none.
pub(crate) fn nearest_fit(template: &str, at: Point2, (w, h): (f64, f64)) -> Option<Point2> {
    let f = library::template(template);
    let [l, b, r, t] = f.frame();
    let band = f.zones.band;
    let o = f.title_block_origin();
    let inside = Point2::new(at.u.min(r - band - w).max(l + band), at.v.max(b + band + h).min(t - band));
    let above = Point2::new(inside.u, o.v + f.title_block.height + GAP + h);
    let beside = Point2::new(o.u - GAP - w, inside.v);
    let far = |p: &Point2| (p.u - at.u).hypot(p.v - at.v);
    let fits = [at, inside, above, beside].into_iter().filter(|p| fits_sheet(template, *p, (w, h)));
    fits.min_by(|p, q| far(p).total_cmp(&far(q)))
}

/// Moves a revision table up when its rows would reach into the title block below it.
pub(crate) fn keep_above_title_block(sheet: &mut Sheet) {
    let f = library::template(sheet.template.as_str());
    let o = f.title_block_origin();
    let top = o.v + f.title_block.height + GAP;
    for table in sheet.tables.iter_mut().filter(|t| t.kind == TableKind::Revision) {
        let (w, h) = revision_table_size(table.revisions.len());
        let over = table.position.u < o.u + f.title_block.width && table.position.u + w > o.u;
        if over && table.position.v - h < top && table.position.v > o.v {
            table.position.v = top + h;
        }
    }
}

/// `[left, bottom, right, top]` of every table on a sheet, in sheet millimetres.
pub fn table_bounds(sheet: &Sheet) -> Vec<[f64; 4]> {
    sheet
        .tables
        .iter()
        .map(|t| {
            let (w, h) = t.size();
            [t.position.u, t.position.v - h, t.position.u + w, t.position.v]
        })
        .collect()
}

/// The zones of the revision symbols that carry `revision`, joined.
fn symbol_zones(sheet: &Sheet, revision: &str, ctx: &Context<'_>, printed: bool) -> String {
    let mut zones: Vec<String> = sheet
        .annotations
        .iter()
        .filter(|a| matches!(&a.body, AnnotationKind::RevisionSymbol { revision: r } if r == revision))
        .filter(|a| !printed || a.view == crate::SHEET || sheet.view(a.view).is_some_and(crate::View::is_printed))
        .map(|a| zone_at(ctx.format, to_sheet(sheet, a.view, a.placement)))
        .collect();
    zones.sort();
    zones.dedup();
    zones.join(", ")
}

/// Every table of a sheet as items.
pub(super) fn table_items(drawing: &Drawing, sheet: &Sheet, ctx: &Context<'_>, list: &mut DisplayList) {
    let items = &mut list.items;
    let has_fallback = sheet.views.iter().any(|view| !view.is_printed());
    let mut next_prefix = "A".to_owned();
    for (i, table) in sheet.tables.iter().enumerate() {
        let owner = Owner::Table(i);
        match table.kind {
            TableKind::Revision => {
                let rows = |printed| {
                    table.revisions.iter().map(move |row| {
                        let zone = if row.zone.is_empty() {
                            symbol_zones(sheet, &row.revision, ctx, printed)
                        } else {
                            row.zone.clone()
                        };
                        [zone, row.revision.clone(), row.description.clone(), row.date.clone(), row.approved.clone()]
                    })
                };
                let header = ("REVISIONS", &REVISION_COLUMNS);
                let first = items.len();
                grid(table, header, rows(false), owner, ctx, items);
                if has_fallback && rows(false).ne(rows(true)) {
                    list.display_only_items.push(first..items.len());
                    grid(table, header, rows(true), owner, ctx, &mut list.print_only_items);
                }
            }
            TableKind::Hole => {
                let Some(view) = table.hole_view.and_then(|id| sheet.view(id)) else { continue };
                let prefix = next_prefix;
                next_prefix = crate::next_letter(&prefix);
                let number = |n| crate::measure::format_value(n, crate::measure::precision_for(n));
                let rows = table.holes.iter().enumerate().map(|(i, h)| {
                    [format!("{prefix}{}", i + 1), number(h.coordinates.u), number(h.coordinates.v), number(h.diameter)]
                });
                grid(table, ("HOLE TABLE · MODEL ORIGIN", &HOLE_COLUMNS), rows, owner, ctx, items);

                // The view's scale follows a parent on any sheet.
                let scale = crate::project::view_scale(drawing, view.id)
                    .unwrap_or_else(|_| crate::project::effective_scale(sheet, view));
                let mut tags = table.holes.iter().enumerate().peekable();
                while let Some((i, h)) = tags.next() {
                    let mut label = format!("{prefix}{}", i + 1);
                    let mut diameter = h.diameter;
                    while tags.peek().is_some_and(|(_, next)| next.coordinates == h.coordinates) {
                        let (j, next) = tags.next().expect("peeked");
                        label.push_str(&format!(", {prefix}{}", j + 1));
                        diameter = next.diameter;
                    }
                    let pos = Point2::new(
                        view.position.u + (h.centre.u + diameter / 2.0) * scale + 1.0,
                        view.position.v + h.centre.v * scale + 1.0,
                    );
                    items.push(Item::Text(TextItem {
                        pos,
                        height: 2.5,
                        angle: 0.0,
                        text: label,
                        halign: Align::Left,
                        valign: VAlign::Bottom,
                        weight: Weight::Medium,
                        role: Role::Text,
                        owner,
                    }));
                }
            }
            TableKind::Bend => {
                let Some(view) = table.hole_view.and_then(|id| sheet.view(id)) else { continue };
                let prefix = next_prefix;
                next_prefix = crate::next_letter(&prefix);
                let number = |n| crate::measure::format_value(n, crate::measure::precision_for(n));
                let rows = table.bends.iter().enumerate().map(|(i, bend)| {
                    let direction = if bend.up { "UP" } else { "DOWN" };
                    [
                        format!("{prefix}{}", i + 1),
                        direction.to_owned(),
                        format!("{}°", crate::flat::number(bend.angle_deg)),
                        crate::flat::number(bend.radius),
                        number(bend.allowance),
                    ]
                });
                grid(table, ("BEND TABLE", &BEND_COLUMNS), rows, owner, ctx, items);

                let scale = crate::project::view_scale(drawing, view.id)
                    .unwrap_or_else(|_| crate::project::effective_scale(sheet, view));
                for (i, bend) in table.bends.iter().enumerate() {
                    // Under its line, clear of the bend note above it.
                    let pos = Point2::new(
                        view.position.u + bend.tag_at.u * scale + 1.0,
                        view.position.v + bend.tag_at.v * scale - 1.0,
                    );
                    items.push(Item::Text(TextItem {
                        pos,
                        height: 2.5,
                        angle: 0.0,
                        text: format!("{prefix}{}", i + 1),
                        halign: Align::Left,
                        valign: VAlign::Top,
                        weight: Weight::Medium,
                        role: Role::Text,
                        owner,
                    }));
                }
            }
            TableKind::Bom => bom_items(table, owner, ctx, items),
        }
    }
}

fn grid<const N: usize>(
    table: &Table,
    (title, columns): (&str, &[(&str, f64); N]),
    rows: impl ExactSizeIterator<Item = [String; N]>,
    owner: Owner,
    ctx: &Context<'_>,
    items: &mut Vec<Item>,
) {
    let lines = &ctx.format.lines;
    let w: f64 = columns.iter().map(|(_, w)| w).sum();
    let h = ROW * (rows.len() as f64 + 2.0);
    let (x0, top) = (table.position.u, table.position.v);
    let mut path = |p: kurbo::BezPath, width: f64, role: Role| {
        items.push(Item::Path(PathItem { path: p, width, dash: None, role, owner, fill: false, accuracy: None }));
    };
    path(rect(x0, top - h, x0 + w, top), lines.border, Role::Border);
    for r in 1..(rows.len() + 2) {
        let y = top - ROW * r as f64;
        path(line(Point2::new(x0, y), Point2::new(x0 + w, y)), lines.thin, Role::Thin);
    }
    let mut x = x0;
    for (i, (_, cw)) in columns.iter().enumerate() {
        if i > 0 {
            path(line(Point2::new(x, top - ROW), Point2::new(x, top - h)), lines.thin, Role::Thin);
        }
        x += cw;
    }
    let mut text = |pos: Point2, text: String, height: f64, halign: Align, weight: Weight, role: Role| {
        items.push(Item::Text(TextItem {
            pos,
            height,
            angle: 0.0,
            text,
            halign,
            valign: VAlign::Centre,
            weight,
            role,
            owner,
        }));
    };
    text(Point2::new(x0 + w / 2.0, top - ROW / 2.0), title.into(), 2.5, Align::Centre, Weight::Medium, Role::Text);
    let mut x = x0;
    for (heading, cw) in columns {
        text(
            Point2::new(x + cw / 2.0, top - 1.5 * ROW),
            (*heading).into(),
            1.8,
            Align::Centre,
            Weight::Regular,
            Role::Label,
        );
        x += cw;
    }
    for (r, cells) in rows.enumerate() {
        let y = top - ROW * (r as f64 + 2.5);
        let mut x = x0;
        for (cell, (label, cw)) in cells.into_iter().zip(columns) {
            let (pos, align) = if *label == "DESCRIPTION" {
                (Point2::new(x + 1.5, y), Align::Left)
            } else {
                (Point2::new(x + cw / 2.0, y), Align::Centre)
            };
            if !cell.is_empty() {
                text(pos, cell, 2.5, align, Weight::Regular, Role::Text);
            }
            x += cw;
        }
    }
}

/// A bill of materials: a title row, a heading row, then one row per part, item numbers
/// as the balloons carry them.
fn bom_items(table: &Table, owner: Owner, ctx: &Context<'_>, items: &mut Vec<Item>) {
    use crate::assembly::{bom_columns, bom_table_size};
    let lines = &ctx.format.lines;
    let columns = bom_columns(&table.bom);
    let (w, h) = bom_table_size(&table.bom);
    let (x0, top) = (table.position.u, table.position.v);
    let mut path = |p: kurbo::BezPath, width: f64, role: Role| {
        items.push(Item::Path(PathItem { path: p, width, dash: None, role, owner, fill: false, accuracy: None }));
    };
    path(rect(x0, top - h, x0 + w, top), lines.border, Role::Border);
    for r in 1..(table.bom.len() + 2) {
        let y = top - ROW * r as f64;
        path(line(Point2::new(x0, y), Point2::new(x0 + w, y)), lines.thin, Role::Thin);
    }
    let mut x = x0;
    for (i, (_, cw)) in columns.iter().enumerate() {
        if i > 0 {
            path(line(Point2::new(x, top - ROW), Point2::new(x, top - h)), lines.thin, Role::Thin);
        }
        x += cw;
    }
    let mut text = |pos: Point2, t: String, height: f64, align: Align, weight: Weight, role: Role| {
        items.push(Item::Text(TextItem {
            pos,
            height,
            angle: 0.0,
            text: t,
            halign: align,
            valign: VAlign::Centre,
            weight,
            role,
            owner,
        }));
    };
    text(
        Point2::new(x0 + w / 2.0, top - ROW / 2.0),
        "BILL OF MATERIALS".into(),
        2.5,
        Align::Centre,
        Weight::Medium,
        Role::Text,
    );
    let mut x = x0;
    for (heading, cw) in columns {
        text(
            Point2::new(x + cw / 2.0, top - 1.5 * ROW),
            (*heading).into(),
            1.8,
            Align::Centre,
            Weight::Regular,
            Role::Label,
        );
        x += cw;
    }
    for (r, row) in table.bom.iter().enumerate() {
        let y = top - ROW * (r as f64 + 2.5);
        let file = bom_filename(&row.file).to_owned();
        let mut cells =
            vec![row.shown_number(), row.part_number.clone(), row.name.clone(), file, row.quantity.to_string()];
        if columns.len() < cells.len() {
            cells.remove(1);
        }
        let mut x = x0;
        for (i, (cell, (_, cw))) in cells.into_iter().zip(columns).enumerate() {
            // Text reads from the left; the item and the quantity are centred.
            let (pos, align) = if i > 0 && i + 1 < columns.len() {
                (Point2::new(x + 1.5, y), Align::Left)
            } else {
                (Point2::new(x + cw / 2.0, y), Align::Centre)
            };
            text(pos, fitted(&cell, cw - 3.0, 2.5), 2.5, align, Weight::Regular, Role::Text);
            x += cw;
        }
    }
}

/// `text` cut to fit `width` millimetres at `height`, ending in an ellipsis when cut.
fn fitted(text: &str, width: f64, height: f64) -> String {
    if crate::text::text_width(text, height) <= width {
        return text.to_owned();
    }
    let mut out: String = text.to_owned();
    while !out.is_empty() && crate::text::text_width(&format!("{out}…"), height) > width {
        out.pop();
    }
    format!("{out}…")
}
