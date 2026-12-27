//! Standard screws put into picked holes, in the window and for agents. Which screw goes in a
//! hole and where it stands is worked out by `soliddraft_assembly::fasteners`; the parts are
//! made by the scripts of [`crate::generators`], whose tables say how large they are. The
//! panel and the tool both end in [`put_in`].

pub mod panel;
pub(crate) mod registry;
pub(crate) mod tools;

use std::collections::VecDeque;

use glam::DVec3;
use soliddraft_assembly::fasteners::{
    Catalogue, HeadSize, Hold, Layer, Offer, Piece, PlacedScrew, ScrewIn, ScrewKind, WasherSize,
};
use soliddraft_document::{DocRef, DocumentId};

use crate::document::{Document, fmt_mm};
use crate::generators::{self, Generator, Into, Placing, sizes::with_sizes};
use crate::mates::MatePick;
use crate::script::job::{self, Task, Whose};
use crate::state::{AppState, NoteKind};

pub use panel::Draft;

/// The generators that make screws, in the order they are offered.
const SCREWS: [&str; 2] = ["bolt", "cap_screw"];

/// What the panel, the ribbon and the view ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum ScrewAction {
    /// Opens the panel, or closes it.
    Open,
    Close,
    /// A click in the view while the panel is open: what lies under it, the likeliest first, and
    /// the way the view looks.
    Take(Vec<MatePick>, [f64; 3]),
    /// Puts the screws in as the panel says.
    Place,
}

pub fn apply(state: &mut AppState, action: ScrewAction) {
    match action {
        ScrewAction::Open => panel::open(state),
        ScrewAction::Close => panel::close(state),
        ScrewAction::Take(offered, look) => panel::take(state, &offered, DVec3::from_array(look)),
        ScrewAction::Place => {
            let offers = panel::offers(state);
            let started = begin(state, offers);
            state.assembly.screws.failed = started.err();
        }
    }
}

/// The rows of a generator's table: a size and the numbers beside it.
fn rows(id: &str) -> Vec<(f64, Vec<f64>)> {
    let source = generators::get(id).map_or("", |generator| generator.source);
    let row = |line: &str| {
        let (size, numbers) = line.trim().strip_suffix("],")?.split_once(": [")?;
        let numbers = numbers.split(", ").map(|n| n.parse().ok()).collect::<Option<Vec<f64>>>()?;
        Some((size.parse().ok()?, numbers))
    };
    source.lines().filter_map(row).collect()
}

/// The standard screws, nuts and washers, as large as their scripts make them.
pub(crate) fn catalogue() -> Catalogue {
    let corners = 2.0 / 3f64.sqrt();
    let hexagon = |bears: f64| {
        move |(size, n): (f64, Vec<f64>)| HeadSize { size, across: n[0] * corners, bearing: n[0] * bears, height: n[1] }
    };
    let round = |(size, n): (f64, Vec<f64>)| HeadSize { size, across: n[0], bearing: n[0], height: n[1] };
    let screws = SCREWS.iter().filter_map(|id| {
        let title = generators::get(id)?.title.to_owned();
        let heads = rows(id).into_iter();
        let heads = if *id == "bolt" { heads.map(hexagon(1.0)).collect() } else { heads.map(round).collect() };
        Some(ScrewKind { id: (*id).to_owned(), title, heads })
    });
    Catalogue {
        screws: screws.collect(),
        // Its chamfer takes the corners off the face it stands on.
        nuts: rows("nut").into_iter().map(hexagon(0.95)).collect(),
        washers: rows("washer")
            .into_iter()
            .map(|(size, n)| WasherSize { size, outside: n[1], thickness: n[2] })
            .collect(),
    }
}

/// The generator of a piece and its script at the piece's sizes.
fn script_of(piece: &Piece) -> Result<(&'static Generator, String), String> {
    let (id, diameter, length) = match piece {
        Piece::Screw { kind, size, length } => (kind.as_str(), *size, Some(*length)),
        Piece::Washer { size } => ("washer", *size, None),
        Piece::Nut { size } => ("nut", *size, None),
    };
    let generator = generators::get(id).ok_or("There is no such screw.")?;
    let mut sizes = generator.sizes();
    for size in &mut sizes {
        match (size.name.as_str(), length) {
            ("diameter", _) => size.value = diameter,
            ("length", Some(length)) => size.value = length,
            _ => {}
        }
    }
    Ok((generator, with_sizes(generator.source, &sizes)?))
}

/// The screws on their way into an assembly while their parts are made.
pub(crate) struct Making {
    assembly: DocumentId,
    /// The assembly as the offers were worked out for it.
    shown: u64,
    offers: Vec<Offer>,
    /// What is still to be made, the first of them now.
    left: VecDeque<(Piece, &'static Generator, String)>,
    parts: Vec<(Piece, DocRef)>,
}

/// Every different part the offers take. One the assembly has already is not made again.
fn wanted(state: &AppState, offers: Vec<Offer>) -> Result<Making, String> {
    if offers.is_empty() {
        return Err("Click the wall or the rim of a hole first.".into());
    }
    let s = state.assembly.session.as_ref().ok_or("no assembly is open")?;
    let mut making =
        Making { assembly: s.doc.id(), shown: s.doc.shown_stamp(), offers, left: VecDeque::new(), parts: Vec::new() };
    for piece in making.offers.iter().flat_map(Offer::pieces).collect::<Vec<_>>() {
        if making.parts.iter().map(|p| &p.0).chain(making.left.iter().map(|p| &p.0)).any(|there| *there == piece) {
            continue;
        }
        let (generator, source) = script_of(&piece)?;
        match s.doc.part_made_by(&source) {
            Some((document, _)) => making.parts.push((piece, document)),
            None => making.left.push_back((piece, generator, source)),
        }
    }
    Ok(making)
}

/// Starts making the parts the offers take; the last of them puts all the screws in.
fn begin(state: &mut AppState, offers: Vec<Offer>) -> Result<(), String> {
    crate::assembly::refresh(state);
    let making = wanted(state, offers)?;
    go_on(state, making)
}

/// Makes the next part, or puts the screws in when all are there.
fn go_on(state: &mut AppState, making: Making) -> Result<(), String> {
    let Some((_, generator, source)) = making.left.front() else {
        let (words, _) = put_in(state, &making)?;
        panel::close(state);
        state.note(words, NoteKind::Ok);
        return Ok(());
    };
    let placing = Placing { generator, into: Into::Holes(making.assembly) };
    job::start(state, Task::Place { source: source.clone() }, Whose::Place(Box::new(placing)))?;
    state.assembly.screws.making = Some(making);
    Ok(())
}

/// Takes a part that was made for the screws, or why it was not.
pub(crate) fn made(state: &mut AppState, assembly: DocumentId, part: Result<Document, String>) {
    // The panel was closed, or another assembly was opened: nobody waits for it.
    let Some(mut making) = state.assembly.screws.making.take().filter(|m| m.assembly == assembly) else { return };
    let done = part.and_then(|part| {
        let (document, _) = generators::keep(state, assembly, &part)?;
        if let Some((piece, _, _)) = making.left.pop_front() {
            making.parts.push((piece, document));
        }
        go_on(state, making)
    });
    if let Err(why) = done {
        state.note(why.clone(), NoteKind::Error);
        state.assembly.screws.failed = Some(why);
    }
}

/// Puts the screws in, mated, as one undo step, and says so.
fn put_in(state: &mut AppState, making: &Making) -> Result<(String, Vec<PlacedScrew>), String> {
    crate::assembly::refresh(state);
    let s = state.assembly.session.as_mut().filter(|s| s.doc.id() == making.assembly);
    let s = s.ok_or("Its assembly was closed before the screws were made, so none was placed.")?;
    if s.doc.shown_stamp() != making.shown {
        return Err("The assembly changed while the screws were made. Look at them and place them again.".into());
    }
    let screws: Vec<ScrewIn> = making.offers.iter().cloned().map(ScrewIn).collect();
    let placed = s.doc.place_screws(&screws, &making.parts).map_err(crate::part_ops::refusal_words)?;
    s.doc.finish_loading();
    s.select(placed.first().map(|p| p.screw.clone()));
    let mut kinds: Vec<(String, usize)> = Vec::new();
    for offer in &making.offers {
        let said = called(offer);
        match kinds.iter_mut().find(|(there, _)| *there == said) {
            Some((_, n)) => *n += 1,
            None => kinds.push((said, 1)),
        }
    }
    let said: Vec<String> = kinds.into_iter().map(|(said, n)| format!("{n} x {said}")).collect();
    Ok((format!("Placed {}", said.join(", ")), placed))
}

/// Makes the parts and puts the screws in before returning, for a tool call.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn make_and_put_in(state: &mut AppState, offers: Vec<Offer>) -> Result<Vec<PlacedScrew>, String> {
    crate::assembly::refresh(state);
    let mut making = wanted(state, offers)?;
    while let Some((piece, generator, source)) = making.left.pop_front() {
        let part = generators::make_now(state, generator, &source)?;
        let (document, _) = generators::keep(state, making.assembly, &part)?;
        making.parts.push((piece, document));
    }
    Ok(put_in(state, &making)?.1)
}

/// A screw by its kind, size and length.
pub(crate) fn called(offer: &Offer) -> String {
    let title = generators::get(&offer.kind).map_or("Screw", |generator| generator.title);
    format!("{title} M{} x {}", fmt_mm(offer.size), fmt_mm(offer.length))
}

/// What the user should know about a screw before it is put in, for people.
pub(crate) fn remarks(offer: &Offer) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(engaged) = offer.engaged.filter(|e| *e < offer.size - 1e-6) {
        let (engaged, size) = (fmt_mm(engaged), fmt_mm(offer.size));
        out.push(format!("Only {engaged} mm in the thread, less than its {size} mm diameter"));
    }
    if let Some(inch) = offer.or_inch {
        out.push(format!("The hole is taken as tapped M{}; it is as wide as one for {inch}", fmt_mm(offer.size)));
    }
    let unread = offer.line.unread.iter();
    out.extend(unread.map(|part| format!("The holes of {part} can't be read, so the screw does not count them")));
    let off = offer.line.layers.iter().map(Layer::off).fold(0.0, f64::max);
    if off > 0.02 {
        out.push(format!("The holes are {} mm off one line", fmt_mm((off * 100.0).round() / 100.0)));
    }
    out
}

/// What holds it, for people.
pub(crate) fn held_by(hold: Hold) -> &'static str {
    match hold {
        Hold::Thread => "Thread",
        Hold::Nut => "Nut",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The panel sizes the parts by the very tables their scripts have.
    #[test]
    fn the_tables_are_read_from_the_scripts() {
        let all = catalogue();
        assert_eq!(all.screws.iter().map(|k| k.heads.len()).collect::<Vec<_>>(), [13, 13]);
        assert_eq!((all.nuts.len(), all.washers.len()), (13, 13));
        let m8 = |heads: &[HeadSize]| heads.iter().find(|h| h.size == 8.0).copied().unwrap();
        assert_eq!((m8(&all.screws[0].heads).bearing, m8(&all.screws[0].heads).height), (13.0, 5.3));
        assert_eq!((m8(&all.screws[1].heads).across, m8(&all.screws[1].heads).height), (13.0, 8.0));
        assert_eq!(all.washers.iter().find(|w| w.size == 8.0).map(|w| (w.outside, w.thickness)), Some((16.0, 1.6)));
        let (_, source) = script_of(&Piece::Screw { kind: "bolt".into(), size: 6.0, length: 20.0 }).unwrap();
        assert!(source.contains("size(\"diameter\", 6,") && source.contains("size(\"length\", 20,"));
    }
}
