//! The Screws panel, in the assembly's property area: the holes picked, and for those that are
//! alike the screw offered, which the user can change.

use egui::{ComboBox, RichText};
use glam::DVec3;
use soliddraft_assembly::fasteners::{Catalogue, Given, Hold, HolePick, Offer, ScrewLine, Wishes, arrange};
use soliddraft_assembly::{AssemblyDocument, EndpointSelector};

use super::{Making, ScrewAction, called, catalogue, held_by, remarks};
use crate::assembly::{AssemblyAction, AssemblySession};
use crate::document::fmt_mm;
use crate::mates::MatePick;
use crate::state::{AppAction, AppState, NoteKind};
use crate::theme;

/// The panel's fields.
pub struct Draft {
    pub open: bool,
    holes: Vec<Picked>,
    /// Whether a pick takes the holes that go with it too.
    whole_pattern: bool,
    washer: bool,
    nut_washer: bool,
    other_side: bool,
    rows: Vec<Row>,
    /// Whether `rows` is worked out for the fields as they are.
    ready: bool,
    /// The assembly as the lines of holes were read from it.
    read: u64,
    pub(super) making: Option<Making>,
    pub(super) failed: Option<String>,
    catalogue: Catalogue,
}

impl Default for Draft {
    fn default() -> Draft {
        Draft {
            open: false,
            holes: Vec::new(),
            whole_pattern: true,
            washer: false,
            nut_washer: false,
            other_side: false,
            rows: Vec::new(),
            ready: false,
            read: 0,
            making: None,
            failed: None,
            catalogue: Catalogue::default(),
        }
    }
}

struct Picked {
    pick: HolePick,
    line: Result<ScrewLine, String>,
    /// What the user chose for it. The switches for every hole are not in it.
    wishes: Wishes,
}

/// Holes that look the same and get the same screw.
struct Row {
    looks: String,
    /// Which holes, by their place among the picked ones.
    holes: Vec<usize>,
    /// The screw of each, or why they get none.
    offers: Result<Vec<Offer>, String>,
    kinds: Vec<String>,
    sizes: Vec<f64>,
    holds: Vec<Hold>,
}

/// What a line of holes looks like, with the faces a head could sit on: lines that look the same
/// are changed together.
fn looks(line: &Result<ScrewLine, String>) -> String {
    let line = match line {
        Ok(line) => line,
        Err(why) => return why.clone(),
    };
    let start = line.layers.first().map_or(0.0, |l| l.from);
    line.layers.iter().map(|l| l.looks(start)).collect::<Vec<_>>().join("; ")
}

impl Draft {
    /// Lets go of the picks: their holes are those of the parts as they were.
    pub(crate) fn release_picks(&mut self) {
        self.holes.clear();
        self.ready = false;
    }

    /// The wishes for a hole, with the switches for all of them.
    fn wishes(&self, hole: &Picked) -> Wishes {
        Wishes { washer: self.washer, nut_washer: self.nut_washer, other_side: self.other_side, ..hole.wishes.clone() }
    }

    fn choose(&mut self, row: usize, change: impl Fn(&mut Wishes)) {
        for hole in &self.rows[row].holes {
            change(&mut self.holes[*hole].wishes);
        }
        self.ready = false;
    }

    /// Reads the lines of holes again when a part shown has moved, changed, come or gone.
    fn reread(&mut self, doc: &mut AssemblyDocument) {
        let now = doc.shown_stamp();
        if std::mem::replace(&mut self.read, now) == now {
            return;
        }
        for hole in &mut self.holes {
            hole.line = doc.screw_line(&hole.pick);
        }
        self.ready = false;
    }

    /// Works out the rows and their screws when a field changed.
    fn follow(&mut self) {
        if std::mem::replace(&mut self.ready, true) {
            return;
        }
        if self.catalogue.screws.is_empty() {
            self.catalogue = catalogue();
        }
        let holes = self.holes.iter().map(|h| (&h.pick, &h.line, self.wishes(h)));
        let given = arrange(holes, &self.catalogue);
        let mut rows: Vec<Row> = Vec::new();
        for (i, (hole, own)) in self.holes.iter().zip(&given).enumerate() {
            let offer = match own {
                Given::Screw(offer) => Ok((**offer).clone()),
                Given::Same => continue,
                Given::None(why) => Err(crate::geometry_message::for_user(why)),
            };
            let looks = looks(&hole.line);
            let same = |row: &&mut Row| {
                row.looks == looks
                    && match (&row.offers, &offer) {
                        (Ok(there), Ok(offer)) => (called(&there[0]), there[0].hold) == (called(offer), offer.hold),
                        (Err(there), Err(why)) => there == why,
                        _ => false,
                    }
            };
            if let Some(row) = rows.iter_mut().find(same) {
                row.holes.push(i);
                if let (Ok(there), Ok(offer)) = (&mut row.offers, offer) {
                    there.push(offer);
                }
                continue;
            }
            let (mut kinds, mut sizes, mut holds) = (Vec::new(), Vec::new(), Vec::new());
            if let Ok(line) = &hole.line {
                // What else goes there, beside the screws of the other holes.
                let others = given_beside(&given, i);
                let (line, wishes) = (line.among(&others), self.wishes(hole));
                (kinds, sizes) = line.choices(&self.catalogue, &Wishes { kind: None, ..wishes.clone() });
                holds = [Hold::Thread, Hold::Nut].to_vec();
                holds.retain(|hold| {
                    let other = Wishes { hold: Some(*hold), size: None, length: None, kind: None, ..wishes.clone() };
                    line.offer(&self.catalogue, &other).is_ok()
                });
            }
            rows.push(Row { looks, holes: vec![i], offers: offer.map(|o| vec![o]), kinds, sizes, holds });
        }
        self.rows = rows;
    }

    /// Every screw the panel would put in.
    fn offers(&self) -> impl Iterator<Item = &Offer> {
        self.rows.iter().flat_map(|row| row.offers.iter().flatten())
    }
}

/// The screws of every hole but one.
fn given_beside(given: &[Given], hole: usize) -> Vec<&Offer> {
    given.iter().enumerate().filter(|(i, _)| *i != hole).filter_map(|(_, given)| given.screw()).collect()
}

/// The panel's fields, worked out for the assembly as it is shown now.
fn current(state: &mut AppState) -> Option<&mut Draft> {
    let (Some(s), draft) = (state.assembly.session.as_mut(), &mut state.assembly.screws) else { return None };
    draft.reread(&mut s.doc);
    draft.follow();
    Some(draft)
}

/// Every screw the panel would put in.
pub(super) fn offers(state: &mut AppState) -> Vec<Offer> {
    current(state).map_or_else(Vec::new, |draft| draft.offers().cloned().collect())
}

/// Opens the panel, and closes every other one of the assembly.
pub(super) fn open(state: &mut AppState) {
    if state.assembly.screws.open {
        return close(state);
    }
    if state.assembly.session.is_none() {
        return;
    }
    state.assembly.mate.open = false;
    state.assembly.interference.open = false;
    state.assembly.configure.open = false;
    state.assembly.form.open = false;
    state.assembly.report.open = None;
    state.assembly.part_ops = Default::default();
    state.assembly.cuts = Default::default();
    state.assembly.screws = Draft { open: true, ..Draft::default() };
    // Where the property area is a sheet, as in the browser, the panel opens it.
    state.options_details = true;
}

pub(super) fn close(state: &mut AppState) {
    state.assembly.screws = Draft::default();
    state.options_details = false;
}

/// Takes the hole under a click with those that go with it, or takes it out again.
pub(super) fn take(state: &mut AppState, offered: &[MatePick], look: DVec3) {
    let picks: Vec<_> = offered.iter().map(MatePick::selector).collect();
    pick(state, &picks, look);
}

/// Takes the first of `offered` that is a hole, seen along `look`. Also for the tests.
pub fn pick(state: &mut AppState, offered: &[EndpointSelector], look: DVec3) {
    if current(state).is_none() {
        return;
    }
    let (Some(s), draft) = (state.assembly.session.as_mut(), &mut state.assembly.screws) else { return };
    let mut why = None;
    let mut found = None;
    for pick in offered {
        match s.doc.screw_hole(pick, Some(look)) {
            Ok(hole) => {
                found = Some(hole);
                break;
            }
            Err(refused) => _ = why.get_or_insert(refused),
        }
    }
    let Some(hole) = found else {
        let why = why.unwrap_or_else(|| "Click the wall or the rim of a round hole.".into());
        return state.note(crate::geometry_message::for_user(&why), NoteKind::Info);
    };
    draft.failed = None;
    if draft.holes.iter().any(|h| h.pick.same_hole(&hole)) {
        draft.holes.retain(|h| !h.pick.same_hole(&hole));
        draft.ready = false;
        return;
    }
    let holes = if draft.whole_pattern { s.doc.holes_like(&hole) } else { Ok(vec![hole.clone()]) };
    let mut taken = false;
    for pick in holes.unwrap_or_else(|_| vec![hole]) {
        // The next part's hole on the same line has its screw with the first one's.
        if draft.holes.iter().any(|h| h.pick.same_hole(&pick)) || draft.offers().any(|o| o.goes_through(&pick)) {
            continue;
        }
        let line = s.doc.screw_line(&pick);
        // A hole like one that is there gets what was chosen for that.
        let seen = looks(&line);
        let alike = draft.holes.iter().find(|h| looks(&h.line) == seen);
        let wishes = alike.map_or_else(Wishes::default, |h| h.wishes.clone());
        draft.holes.push(Picked { pick, line, wishes });
        taken = true;
    }
    draft.ready = false;
    if !taken {
        state.note("A screw goes through that hole already", NoteKind::Info);
    }
}

fn note(ui: &mut egui::Ui, words: impl Into<String>) {
    ui.label(RichText::new(words).size(theme::text::SMALL).color(theme::muted()));
}

fn holes(n: usize) -> String {
    if n == 1 { "1 hole".into() } else { format!("{n} holes") }
}

/// A list to choose from. Answers what was picked.
fn list<T: Clone + PartialEq>(
    ui: &mut egui::Ui,
    label: &str,
    now: Option<&T>,
    all: &[T],
    said: impl Fn(&T) -> String,
) -> Option<T> {
    let mut picked = None;
    let chosen = now.map_or_else(|| "Choose".to_owned(), &said);
    let shown = ComboBox::from_label(label).selected_text(chosen).show_ui(ui, |ui| {
        for one in all {
            let row = ui.selectable_label(Some(one) == now, said(one));
            #[cfg(target_arch = "wasm32")]
            crate::web::show_control(format!("{label} {}", said(one)), row.rect);
            if row.clicked() {
                picked = Some(one.clone());
            }
        }
    });
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control(label.to_owned(), shown.response.rect);
    #[cfg(not(target_arch = "wasm32"))]
    let _ = shown;
    picked
}

/// The screw of one row, with what can be changed about it, or why there is none and what else
/// goes there.
fn row(ui: &mut egui::Ui, draft: &mut Draft, at: usize) {
    let row = &draft.rows[at];
    let count = holes(row.holes.len());
    let offer = match &row.offers {
        Ok(offers) => Some(offers[0].clone()),
        Err(why) => {
            ui.label(&count);
            crate::look::warning(ui, why.as_str());
            None
        }
    };
    if let Some(offer) = &offer {
        let end = if offer.hold == Hold::Thread { "the thread" } else { "the nut" };
        ui.label(format!("{count}, {} mm to {end}", fmt_mm(offer.grip)));
    }
    let (kinds, sizes, holds) = (row.kinds.clone(), row.sizes.clone(), row.holds.clone());
    let title = |id: &String| crate::generators::get(id).map_or_else(String::new, |g| g.title.to_owned());
    if !kinds.is_empty()
        && let Some(kind) = list(ui, "Screw", offer.as_ref().map(|o| &o.kind), &kinds, title)
    {
        draft.choose(at, |w| (w.kind, w.length) = (Some(kind.clone()), None));
    }
    if !sizes.is_empty()
        && let Some(size) = list(ui, "Size", offer.as_ref().map(|o| &o.size), &sizes, |s| format!("M{}", fmt_mm(*s)))
    {
        // Another size may be held another way.
        draft.choose(at, |w| (w.size, w.length, w.hold) = (Some(size), None, None));
    }
    let Some(offer) = offer else {
        let chosen = draft.rows[at].holes.iter().any(|i| draft.holes[*i].wishes != Wishes::default());
        if chosen && ui.button("Offer a screw again").clicked() {
            draft.choose(at, |w| *w = Wishes::default());
        }
        return;
    };
    if let Some(hold) = list(ui, "Held by", Some(&offer.hold), &holds, |h| held_by(*h).to_owned()) {
        draft.choose(at, |w| (w.hold, w.length, w.size) = (Some(hold), None, None));
    }
    if let Some(length) = list(ui, "Length", Some(&offer.length), &offer.lengths, |l| format!("{} mm", fmt_mm(*l))) {
        draft.choose(at, |w| w.length = Some(length));
    }
    if let Some(engaged) = offer.engaged.filter(|e| *e >= offer.size - 1e-6) {
        note(ui, format!("{} mm in the thread", fmt_mm(engaged)));
    }
    for remark in remarks(&offer) {
        crate::look::warning(ui, remark);
    }
}

pub(crate) fn show(ui: &mut egui::Ui, state: &mut AppState) {
    crate::form_keys::form(ui, |ui, accept| {
        let mut actions = Vec::new();
        theme::section_label(ui, "Screws in holes");
        let Some(draft) = current(state) else { return };
        if draft.holes.is_empty() {
            ui.label("Click the wall or the rim of a hole in the view");
        } else {
            note(ui, "Click a hole again to take it out.");
        }
        crate::look::tick(ui, &mut draft.whole_pattern, "Take the whole pattern")
            .on_hover_text("Also the holes of the same width on the same face, and those the hole repeats at");
        for at in 0..draft.rows.len() {
            ui.push_id(at, |ui| {
                ui.separator();
                row(ui, draft, at);
            });
        }
        if !draft.holes.is_empty() {
            ui.separator();
            let mut changed = crate::look::tick(ui, &mut draft.washer, "Washer under the head").changed();
            if draft.nut_washer || draft.offers().any(|o| o.hold == Hold::Nut) {
                changed |= crate::look::tick(ui, &mut draft.nut_washer, "Washer under the nut").changed();
            }
            changed |= crate::look::tick(ui, &mut draft.other_side, "Head on the other side").changed();
            if changed {
                // A length chosen before may not reach any more.
                draft.holes.iter_mut().for_each(|hole| hole.wishes.length = None);
                draft.ready = false;
            }
        }
        if let Some(why) = &draft.failed {
            crate::look::error(ui, why.as_str());
        }
        ui.add_space(6.0);
        draft.follow();
        let screws = draft.offers().count();
        let making = draft.making.is_some();
        let words = match screws {
            _ if making => "Making the screws…".to_owned(),
            0 | 1 => "Place the screw".to_owned(),
            n => format!("Place {n} screws"),
        };
        let button = ui.add_enabled(screws > 0 && !making, egui::Button::new(words));
        #[cfg(target_arch = "wasm32")]
        crate::web::show_control("Place screws", button.rect);
        if button.clicked() || (accept && screws > 0 && !making) {
            actions.push(ScrewAction::Place);
        }
        if ui.button("Cancel").clicked() {
            actions.push(ScrewAction::Close);
        }
        for action in actions {
            state.push(AppAction::Assembly(AssemblyAction::Screws(action)));
        }
    });
}

/// Draws the outline of each screw the panel would put in.
pub(crate) fn paint(painter: &egui::Painter, draft: &mut Draft, s: &AssemblySession, rect: egui::Rect) {
    if !draft.open {
        return;
    }
    draft.follow();
    let painter = painter.with_clip_rect(rect);
    let project = s.viewport.camera.projector(rect);
    let stroke = egui::Stroke::new(1.8, theme::highlight());
    for offer in draft.offers() {
        for line in offer.outline(&draft.catalogue) {
            let points: Vec<_> = line.iter().filter_map(|p| project(p.as_vec3())).collect();
            painter.add(egui::Shape::line(points, stroke));
        }
    }
}

/// What the panel offers, for the tests and the page: each row's holes, its screw or why none.
pub fn offered(state: &mut AppState) -> Vec<(usize, Result<String, String>)> {
    let Some(draft) = current(state) else { return Vec::new() };
    let said = |row: &Row| row.offers.as_ref().map(|o| called(&o[0])).map_err(Clone::clone);
    draft.rows.iter().map(|row| (row.holes.len(), said(row))).collect()
}
