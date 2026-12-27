//! The screws tool. MCP clients and scripts call it by name; the assistant reaches it through
//! `assembly_parts` ([`crate::part_ops::tools`]), which gives the `screws` object here.

use serde::Deserialize;
use serde_json::{Value, json};
use soliddraft_assembly::fasteners::{Given, Hold, HolePick, Offer, Wishes, arrange};
use soliddraft_assistant::tools::schema::{array, boolean, non_empty_array, number, object, one_of, optional, string};

use super::{SCREWS, called, catalogue, held_by, remarks};
use crate::document::fmt_mm;
use crate::part_ops::tools::{Card, label_of};
use crate::state::AppState;

pub(crate) const NAME: &str = "assembly_screws";

pub(crate) fn params() -> Vec<(&'static str, Value)> {
    let hole = object(&[
        ("path", string("The part's path, such as \"2\"")),
        ("face", optional(string("The label of the hole's wall, such as Hole1 · Wall"))),
        ("edge", optional(array(string("A face label"), "Or its rim: the labels of the two faces it lies between"))),
    ]);
    vec![
        ("holes", non_empty_array(hole, "A hole for each screw; a pattern's holes come with one of them")),
        ("alike", optional(boolean("false takes only the holes named; true when left out"))),
        ("screw", optional(one_of(&SCREWS, "bolt: hexagon head; cap_screw: socket head. What fits when left out"))),
        ("size", optional(number("The thread, such as 6 for M6; read from the hole when left out"))),
        ("length", optional(number("mm; the standard length that fits when left out"))),
        ("held_by", optional(one_of(&["thread", "nut"], "Read from the last hole when left out"))),
        ("washer", optional(boolean("A washer under the head"))),
        ("nut_washer", optional(boolean("A washer under the nut"))),
        ("other_side", optional(boolean("The head on the other side"))),
    ]
}

/// The assistant's `screws` object.
pub(crate) fn fields() -> Value {
    object(&params())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Hole {
    path: String,
    #[serde(default)]
    face: Option<String>,
    #[serde(default)]
    edge: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    holes: Vec<Hole>,
    #[serde(default)]
    alike: Option<bool>,
    #[serde(default)]
    screw: Option<String>,
    #[serde(default)]
    size: Option<f64>,
    #[serde(default)]
    length: Option<f64>,
    #[serde(default)]
    held_by: Option<String>,
    #[serde(default)]
    washer: Option<bool>,
    #[serde(default)]
    nut_washer: Option<bool>,
    #[serde(default)]
    other_side: Option<bool>,
}

/// The screw for each hole the call names, and the holes that get none, with why.
type Offered = (Vec<Offer>, Vec<(String, String)>);

fn offered(state: &mut AppState, input: &Value) -> Result<Offered, String> {
    let input: Input = serde_json::from_value(input.clone()).map_err(|e| format!("bad input: {e}"))?;
    let hold = match input.held_by.as_deref() {
        None => None,
        Some("thread") => Some(Hold::Thread),
        Some("nut") => Some(Hold::Nut),
        Some(_) => return Err("held_by is thread or nut".into()),
    };
    let wishes = Wishes {
        kind: input.screw,
        size: input.size,
        hold,
        length: input.length,
        washer: input.washer.unwrap_or_default(),
        nut_washer: input.nut_washer.unwrap_or_default(),
        other_side: input.other_side.unwrap_or_default(),
    };
    crate::assembly::refresh(state);
    let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
    let mut picks: Vec<HolePick> = Vec::new();
    for hole in &input.holes {
        let named = json!({ "component": hole.path, "face": hole.face, "edge": hole.edge });
        let pick = s.doc.screw_hole(&crate::mates::tools::selector(&named)?, None)?;
        let more = if input.alike == Some(false) { vec![pick] } else { s.doc.holes_like(&pick)? };
        for pick in more {
            if !picks.iter().any(|there| there.same_hole(&pick)) {
                picks.push(pick);
            }
        }
    }
    let lines: Vec<_> = picks.iter().map(|pick| s.doc.screw_line(pick)).collect();
    let holes = picks.iter().zip(&lines).map(|(pick, line)| (pick, line, wishes.clone()));
    let (mut offers, mut left) = (Vec::new(), Vec::new());
    for (pick, given) in picks.iter().zip(arrange(holes, &catalogue())) {
        match given {
            Given::Screw(offer) => offers.push(*offer),
            Given::Same => {}
            Given::None(why) => left.push((pick.path.clone(), crate::geometry_message::for_user(&why))),
        }
    }
    let left: Vec<(String, String)> = left.into_iter().map(|(path, why)| (label_of(state, &path), why)).collect();
    match left.first() {
        Some((part, why)) if offers.is_empty() => Err(format!("{part}: {why}")),
        _ => Ok((offers, left)),
    }
}

/// Runs the call when it is this tool's.
pub(crate) fn run(state: &mut AppState, name: &str, input: &Value) -> Option<Result<Value, String>> {
    (name == NAME).then(|| execute(state, input))
}

pub(crate) fn execute(state: &mut AppState, input: &Value) -> Result<Value, String> {
    let (offers, left) = offered(state, input)?;
    let left: Vec<Value> = left.into_iter().map(|(part, why)| json!({ "part": part, "why": why })).collect();
    let said: Vec<Value> = offers
        .iter()
        .map(|o| {
            json!({
                "screw": called(o), "size": o.size, "length": o.length, "held_by": held_by(o.hold).to_lowercase(),
                "grip_mm": o.grip, "in_thread_mm": o.engaged,
                "note": remarks(o).join(". "),
                "through": o.line.layers.iter().map(|l| l.path.to_string()).collect::<Vec<_>>(),
            })
        })
        .collect();
    // A page makes the parts beside itself, and the screws go in when the last is there.
    #[cfg(target_arch = "wasm32")]
    {
        super::begin(state, offers)?;
        Ok(
            json!({ "making": said, "left_out": left, "note": "They go in once their parts are made, in some seconds." }),
        )
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let placed = super::make_and_put_in(state, offers)?;
        let screws: Vec<Value> = said
            .into_iter()
            .zip(placed)
            .map(|(mut said, placed)| {
                said["path"] = placed.screw.to_string().into();
                said["with"] = placed.others.iter().map(ToString::to_string).collect::<Vec<_>>().into();
                said
            })
            .collect();
        let mut answer = json!({ "placed": screws, "left_out": left });
        answer["assembly"] = crate::assembly::tools::summary(state).unwrap_or_default();
        Ok(answer)
    }
}

/// What the assistant's card says the call will do.
pub(crate) fn card(state: &mut AppState, input: &Value) -> Result<Card, String> {
    let (offers, left) = offered(state, input)?;
    let summary =
        if offers.len() == 1 { "Put in a screw".to_owned() } else { format!("Put in {} screws", offers.len()) };
    let mut rows: Vec<(String, String)> = Vec::new();
    for offer in &offers {
        let parts: Vec<&str> = offer.line.layers.iter().map(|l| l.label.as_str()).collect();
        let mut said = format!(
            "through {}, {} mm to the {}",
            parts.join(", "),
            fmt_mm(offer.grip),
            held_by(offer.hold).to_lowercase()
        );
        if offer.washer.is_some() {
            said += ", washer under the head";
        }
        if offer.nut_washer.is_some() {
            said += ", washer under the nut";
        }
        for remark in remarks(offer) {
            said += &format!(". {remark}");
        }
        rows.push((called(offer), said));
    }
    rows.extend(left.into_iter().map(|(part, why)| (format!("{part}, left out"), why)));
    Ok((summary, rows))
}
