//! The Screws panel, in the assembly's property area: the holes picked, and for those that are
//! alike the screw offered, which the user can change.

use egui::{ComboBox, RichText};
use glam::DVec3;
use soliddraft_assembly::AssemblyDocument;
use soliddraft_assembly::fasteners::{Catalogue, Hold, HolePick, Offer, ScrewLine, Wishes};

use super::{Making, ScrewAction, called, catalogue, held_by};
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
    /// What the user chose, by what the holes look like.
    chosen: Vec<(String, Wishes)>,
    groups: Vec<Group>,
    /// Whether `groups` is worked out for the fields as they are.
    ready: bool,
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
            chosen: Vec::new(),
            groups: Vec::new(),
            ready: false,
            making: None,
            failed: None,
            catalogue: Catalogue::default(),
        }
    }
}

struct Picked {
    pick: HolePick,
    line: Result<ScrewLine, String>,
}

/// Holes that look the same, which get the same screw.
struct Group {
    looks: String,
    picks: Vec<HolePick>,
    offers: Vec<Offer>,
    /// Why they get none, or why some of them do not.
    why: Option<String>,
    kinds: Vec<String>,
    sizes: Vec<f64>,
    holds: Vec<Hold>,
}

/// What a line of holes looks like: lines that look the same get the same screw.
fn looks(line: &Result<ScrewLine, String>) -> String {
    let line = match line {
        Ok(line) => line,
        Err(why) => return why.clone(),
    };
    let start = line.layers.first().map_or(0.0, |l| l.from);
    let layers = line.layers.iter().map(|l| {
        let thread = l.thread.map(|t| (t.size, t.pitch, format!("{:.3}", t.to - t.from)));
        format!("{:.3} {:.3} {:.3} {:?} {thread:?}", l.from - start, l.to - start, l.diameter, l.open)
    });
    layers.collect::<Vec<_>>().join("; ")
}

impl Draft {
    /// Lets go of the picks: their holes are those of the parts as they were.
    pub(crate) fn release_picks(&mut self) {
        self.holes.clear();
        self.ready = false;
    }

    /// The wishes for the holes that look so.
    fn wishes(&self, looks: &str) -> Wishes {
        let chosen = self.chosen.iter().find(|(there, _)| there == looks).map(|(_, wishes)| wishes.clone());
        Wishes {
            washer: self.washer,
            nut_washer: self.nut_washer,
            other_side: self.other_side,
            ..chosen.unwrap_or_default()
        }
    }

    fn choose(&mut self, looks: &str, change: impl FnOnce(&mut Wishes)) {
        let at = self.chosen.iter().position(|(there, _)| there == looks).unwrap_or_else(|| {
            self.chosen.push((looks.to_owned(), Wishes::default()));
            self.chosen.len() - 1
        });
        change(&mut self.chosen[at].1);
        self.ready = false;
    }

    /// Works out the groups and their screws when a field changed.
    fn follow(&mut self, doc: &AssemblyDocument) {
        if std::mem::replace(&mut self.ready, true) {
            return;
        }
        if self.catalogue.screws.is_empty() {
            self.catalogue = catalogue();
        }
        let mut groups: Vec<(String, Vec<&Picked>)> = Vec::new();
        for hole in &self.holes {
            let looks = looks(&hole.line);
            match groups.iter_mut().find(|(there, _)| *there == looks) {
                Some((_, holes)) => holes.push(hole),
                None => groups.push((looks, vec![hole])),
            }
        }
        let grouped = groups.into_iter().map(|(looks, holes)| {
            let picks = holes.iter().map(|h| h.pick.clone()).collect();
            let wishes = self.wishes(&looks);
            let offers: Result<Vec<Offer>, String> =
                holes.iter().map(|h| h.line.as_ref().map_err(Clone::clone)?.offer(&self.catalogue, &wishes)).collect();
            let (mut kinds, mut sizes, mut holds) = (Vec::new(), Vec::new(), Vec::new());
            if let Ok(line) = &holes[0].line {
                (kinds, sizes) = line.choices(&self.catalogue, &Wishes { kind: None, ..wishes.clone() });
                holds = [Hold::Thread, Hold::Nut].to_vec();
                holds.retain(|hold| {
                    let other = Wishes { hold: Some(*hold), size: None, length: None, kind: None, ..wishes.clone() };
                    line.offer(&self.catalogue, &other).is_ok()
                });
            }
            let (mut offers, mut why) = match offers {
                Ok(offers) => (offers, None),
                Err(why) => (Vec::new(), Some(crate::geometry_message::for_user(&why))),
            };
            // Alike in their holes, they may still differ in what stands beside them.
            offers.retain(|offer| match doc.screw_room(offer, &self.catalogue) {
                Some(taken) => {
                    why = Some(taken);
                    false
                }
                None => true,
            });
            Group { looks, picks, offers, why, kinds, sizes, holds }
        });
        self.groups = grouped.collect();
    }
}

/// Every screw the panel would put in.
pub(super) fn offers(state: &mut AppState) -> Vec<Offer> {
    let (Some(s), draft) = (state.assembly.session.as_ref(), &mut state.assembly.screws) else { return Vec::new() };
    draft.follow(&s.doc);
    draft.groups.iter().flat_map(|g| g.offers.iter().cloned()).collect()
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
    let (Some(s), draft) = (state.assembly.session.as_mut(), &mut state.assembly.screws) else { return };
    let mut why = None;
    let mut found = None;
    for pick in offered {
        match s.doc.screw_hole(&pick.selector(), Some(look)) {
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
    for pick in holes.unwrap_or_else(|_| vec![hole]) {
        if !draft.holes.iter().any(|h| h.pick.same_hole(&pick)) {
            let line = s.doc.screw_line(&pick);
            draft.holes.push(Picked { pick, line });
        }
    }
    draft.ready = false;
}

fn note(ui: &mut egui::Ui, words: impl Into<String>) {
    ui.label(RichText::new(words).size(11.0).color(theme::muted()));
}

fn holes(n: usize) -> String {
    if n == 1 { "1 hole".into() } else { format!("{n} holes") }
}

/// A list to choose from, or its one entry as text. Answers what was picked.
fn list<T: Clone + PartialEq>(
    ui: &mut egui::Ui,
    label: &str,
    now: &T,
    all: &[T],
    said: impl Fn(&T) -> String,
) -> Option<T> {
    let mut picked = None;
    let shown = ComboBox::from_label(label).selected_text(said(now)).show_ui(ui, |ui| {
        for one in all {
            let row = ui.selectable_label(one == now, said(one));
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

/// The screw of one group, with what can be changed about it.
fn group(ui: &mut egui::Ui, draft: &mut Draft, at: usize) {
    let group = &draft.groups[at];
    let looks = group.looks.clone();
    let count = holes(group.picks.len());
    let Some(offer) = group.offers.first().cloned() else {
        ui.label(count);
        ui.colored_label(theme::warn(), group.why.clone().unwrap_or_default());
        let chosen = draft.chosen.iter().any(|(there, _)| *there == looks);
        if chosen && ui.button("Offer a screw again").clicked() {
            draft.chosen.retain(|(there, _)| *there != looks);
            draft.ready = false;
        }
        return;
    };
    let end = if offer.hold == Hold::Thread { "the thread" } else { "the nut" };
    ui.label(format!("{count}, {} mm to {end}", fmt_mm(offer.grip)));
    let (kinds, sizes, holds) = (group.kinds.clone(), group.sizes.clone(), group.holds.clone());
    let title = |id: &String| crate::generators::get(id).map_or_else(String::new, |g| g.title.to_owned());
    if let Some(kind) = list(ui, "Screw", &offer.kind, &kinds, title) {
        draft.choose(&looks, |w| (w.kind, w.length) = (Some(kind), None));
    }
    if let Some(size) = list(ui, "Size", &offer.size, &sizes, |s| format!("M{}", fmt_mm(*s))) {
        // Another size may be held another way.
        draft.choose(&looks, |w| (w.size, w.length, w.hold) = (Some(size), None, None));
    }
    if let Some(hold) = list(ui, "Held by", &offer.hold, &holds, |h| held_by(*h).to_owned()) {
        draft.choose(&looks, |w| (w.hold, w.length, w.size) = (Some(hold), None, None));
    }
    if let Some(length) = list(ui, "Length", &offer.length, &offer.lengths, |l| format!("{} mm", fmt_mm(*l))) {
        draft.choose(&looks, |w| w.length = Some(length));
    }
    if let Some(engaged) = offer.engaged {
        let said = format!("{} mm in the thread", fmt_mm(engaged));
        if engaged < offer.size - 1e-6 {
            ui.colored_label(theme::warn(), format!("Only {said}, less than its {} mm diameter", fmt_mm(offer.size)));
        } else {
            note(ui, said);
        }
    }
    if let Some(why) = draft.groups[at].why.clone() {
        let left = draft.groups[at].picks.len() - draft.groups[at].offers.len();
        ui.colored_label(theme::warn(), format!("{} left out: {why}", holes(left)));
    }
    for part in &offer.line.unread {
        ui.colored_label(theme::warn(), format!("The holes of {part} can't be read, so the screw does not count them"));
    }
    let off = offer.line.layers.iter().map(|l| l.off).fold(0.0, f64::max);
    if off > 0.02 {
        ui.colored_label(
            theme::warn(),
            format!("The holes are {} mm off one line", fmt_mm((off * 100.0).round() / 100.0)),
        );
    }
}

pub(crate) fn show(ui: &mut egui::Ui, state: &mut AppState) {
    let mut actions = Vec::new();
    let (Some(s), draft) = (state.assembly.session.as_ref(), &mut state.assembly.screws) else { return };
    let doc = &s.doc;
    theme::section_label(ui, "Screws in holes");
    draft.follow(doc);
    if draft.holes.is_empty() {
        ui.label("Click the wall or the rim of a hole in the view");
    } else {
        note(ui, "Click a hole again to take it out.");
    }
    ui.checkbox(&mut draft.whole_pattern, "Take the whole pattern")
        .on_hover_text("Also the holes of the same width on the same face, and those the hole repeats at");
    for at in 0..draft.groups.len() {
        ui.push_id(at, |ui| {
            ui.separator();
            group(ui, draft, at);
        });
    }
    if !draft.holes.is_empty() {
        ui.separator();
        let mut changed = ui.checkbox(&mut draft.washer, "Washer under the head").changed();
        if draft.groups.iter().flat_map(|g| &g.offers).any(|o| o.hold == Hold::Nut) {
            changed |= ui.checkbox(&mut draft.nut_washer, "Washer under the nut").changed();
        }
        changed |= ui.checkbox(&mut draft.other_side, "Head on the other side").changed();
        if changed {
            // A length chosen before may not reach any more.
            draft.chosen.iter_mut().for_each(|(_, wishes)| wishes.length = None);
            draft.ready = false;
        }
    }
    if let Some(why) = &draft.failed {
        ui.colored_label(ui.visuals().error_fg_color, why);
    }
    ui.add_space(6.0);
    draft.follow(doc);
    let screws: usize = draft.groups.iter().map(|g| g.offers.len()).sum();
    let making = draft.making.is_some();
    let words = match screws {
        _ if making => "Making the screws…".to_owned(),
        0 | 1 => "Place the screw".to_owned(),
        n => format!("Place {n} screws"),
    };
    let button = ui.add_enabled(screws > 0 && !making, egui::Button::new(words));
    #[cfg(target_arch = "wasm32")]
    crate::web::show_control("Place screws", button.rect);
    if button.clicked() {
        actions.push(ScrewAction::Place);
    }
    if ui.button("Cancel").clicked() {
        actions.push(ScrewAction::Close);
    }
    for action in actions {
        state.push(AppAction::Assembly(AssemblyAction::Screws(action)));
    }
}

/// Draws the outline of each screw the panel would put in.
pub(crate) fn paint(painter: &egui::Painter, draft: &mut Draft, s: &AssemblySession, rect: egui::Rect) {
    if !draft.open {
        return;
    }
    draft.follow(&s.doc);
    let painter = painter.with_clip_rect(rect);
    let project = s.viewport.camera.projector(rect);
    let stroke = egui::Stroke::new(1.8, theme::highlight());
    for offer in draft.groups.iter().flat_map(|g| &g.offers) {
        for line in offer.outline(&draft.catalogue) {
            let points: Vec<_> = line.iter().filter_map(|p| project(p.as_vec3())).collect();
            painter.add(egui::Shape::line(points, stroke));
        }
    }
}

/// What the panel offers, for the tests and the page: each group's holes, its screw or why none.
pub fn offered(state: &mut AppState) -> Vec<(usize, Result<String, String>)> {
    let (Some(s), draft) = (state.assembly.session.as_ref(), &mut state.assembly.screws) else { return Vec::new() };
    draft.follow(&s.doc);
    let said = |g: &Group| match (g.offers.first(), &g.why) {
        (Some(offer), _) => Ok(called(offer)),
        (None, why) => Err(why.clone().unwrap_or_default()),
    };
    draft.groups.iter().map(|g| (g.picks.len(), said(g))).collect()
}
