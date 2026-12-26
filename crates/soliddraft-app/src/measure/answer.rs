//! The answer to one or two picks, in the words and digits the user reads.

use super::thing::{Sizes, Stand, Thing};
use soliddraft_kernel_api::{Certainty, Form, Measurement, PairReading, Vec3, read_things};

/// Closer than this a number is not worth calling "about": it is past the digits shown.
const SHOWN: f64 = 5e-4;

/// One number of an answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub label: &'static str,
    /// "45 mm", or "about 45.02 mm".
    pub value: String,
}

/// What Measure says about the picks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    /// The number that leads, then the others.
    pub lines: Vec<Line>,
    /// The distance along x, y and z, when two things were picked.
    pub along: Vec<Line>,
    /// How close an "about" number is, and why there is one.
    pub note: Option<String>,
    /// The two points the distance was read between.
    pub ends: Option<[Vec3; 2]>,
    /// Both picks are points, which show X, Y and Z unasked.
    pub points: bool,
}

/// How far a number may be off.
fn error(m: &Measurement) -> f64 {
    (m.hi - m.value).max(m.value - m.lo).max(0.0)
}

/// Whether the number shown may not be the true one.
pub(crate) fn is_about(m: &Measurement) -> bool {
    m.certainty == Certainty::Approximate || error(m) > SHOWN
}

/// A number with the digits that mean something: three places, or fewer when the number is
/// not known that closely.
fn digits(value: f64, error: f64) -> String {
    let places = if error > SHOWN { (-error.log10()).ceil().clamp(0.0, 3.0) as usize } else { 3 };
    let text = format!("{value:.places$}");
    // Only zeros that are true are dropped: 12.0004 stays 12.000.
    let round = text.parse::<f64>().is_ok_and(|shown| (shown - value).abs() < 1e-6 || error > SHOWN);
    let text = if round && text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    if text == "-0" { "0".into() } else { text.replace('-', "−") }
}

pub(crate) fn words(m: &Measurement, unit: &str) -> String {
    let about = if is_about(m) { "about " } else { "" };
    let space = if unit == "°" { "" } else { " " };
    format!("{about}{}{space}{unit}", digits(m.value, error(m)))
}

fn line(label: &'static str, m: &Measurement, unit: &str) -> Line {
    Line { label, value: words(m, unit) }
}

fn twice(m: Measurement) -> Measurement {
    Measurement { value: m.value * 2.0, lo: m.lo * 2.0, hi: m.hi * 2.0, ..m }
}

/// What an "about" stands for, from the numbers that have one.
fn note<'a>(numbers: impl IntoIterator<Item = &'a Measurement>) -> Option<String> {
    let widest = numbers
        .into_iter()
        .filter(|m| is_about(m))
        .map(error)
        .fold(None, |w: Option<f64>, e| Some(w.map_or(e, |w| w.max(e))))?;
    Some(if widest > 0.0 {
        let places = (1.0 - widest.log10()).ceil().clamp(0.0, 6.0) as usize;
        let within = format!("{widest:.places$}");
        let within = if within.contains('.') { within.trim_end_matches('0').trim_end_matches('.') } else { &within };
        format!("About: within {within} mm")
    } else {
        "About: read from a shape that is not exact".into()
    })
}

/// The sizes of one thing. A round thing leads with its diameter.
pub(crate) fn single(thing: &Thing, stand: Stand) -> Answer {
    let Sizes { length, area, radius, point } = &thing.sizes;
    let mut answer = Answer::default();
    if let Some(r) = radius {
        answer.lines.push(line("Diameter", &twice(*r), "mm"));
        answer.lines.push(line("Radius", r, "mm"));
    }
    if let Some(length) = length {
        answer.lines.push(line("Length", length, "mm"));
    }
    if let Some(area) = area {
        answer.lines.push(line("Area", area, "mm²"));
    }
    if point.is_some() {
        let placed = thing.placed(stand, false).shape;
        if let Form::Point(p) = placed.form {
            let at = |value: f64| digits(value, 0.0);
            let label = if length.is_some() { "Midpoint" } else { "Point" };
            answer.lines.push(Line { label, value: format!("{}, {}, {} mm", at(p.x), at(p.y), at(p.z)) });
        }
    }
    answer.note = note(length.iter().chain(area));
    answer
}

/// What lies between two things. `flat` leaves z out, as on a drawing.
pub(crate) fn pair(a: (&Thing, Stand), b: (&Thing, Stand), exact: bool, flat: bool) -> Option<Answer> {
    let reading = read_things(&a.0.placed(a.1, exact), &b.0.placed(b.1, exact))?;
    let points = [a.0, b.0].iter().all(|t| matches!(t.shape.form, Form::Point(_)));
    let mut answer = told(&reading, points, flat);
    // An edge clicked at its middle is measured from there, which the number alone hides.
    let middles = [a.0, b.0].iter().filter(|t| t.sizes.point.is_some() && t.sizes.length.is_some()).count();
    if middles > 0 {
        let from = if middles == 2 { "Between the middles of two edges" } else { "From the middle of the edge" };
        answer.note = Some(answer.note.map_or(from.into(), |note| format!("{note}. {from}")));
    }
    Some(answer)
}

fn told(r: &PairReading, points: bool, flat: bool) -> Answer {
    let mut lines = vec![line("Distance", &r.distance, "mm")];
    if let Some(centre) = &r.centre {
        lines.push(line(if r.both_round { "Centre to centre" } else { "From the centre" }, centre, "mm"));
    }
    if let Some(angle) = &r.angle {
        lines.push(line("Angle", angle, "°"));
    }
    let along = ["X", "Y", "Z"].into_iter().zip(&r.along).take(if flat { 2 } else { 3 });
    let along = along.map(|(label, m)| line(label, m, "mm")).collect();
    Answer { lines, along, note: note([&r.distance]), ends: Some(r.ends), points }
}

impl Answer {
    /// Everything shown, one number to a line, to paste elsewhere.
    pub fn text(&self, along: bool) -> String {
        let lines = self.lines.iter().chain(self.along.iter().filter(|_| along));
        lines.map(|l| format!("{}: {}", l.label, l.value)).collect::<Vec<_>>().join("\n")
    }

    /// The same on one line, for the bar.
    pub fn bar(&self, along: bool) -> String {
        let lines = self.lines.iter().chain(self.along.iter().filter(|_| along));
        lines.map(|l| format!("{} {}", l.label, l.value)).collect::<Vec<_>>().join("  ·  ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(value: f64, error: f64, certainty: Certainty) -> Measurement {
        Measurement { value, lo: value - error, hi: value + error, certainty }
    }

    #[test]
    fn numbers_say_about_only_when_they_are_and_never_look_rounder_than_they_are() {
        use Certainty::{Approximate, Bounded, Exact};
        for (measured, unit, shown) in [
            (m(45.0, 0.0, Exact), "mm", "45 mm"),
            (m(12.5, 0.0, Exact), "mm", "12.5 mm"),
            (m(31.622_776_6, 1e-10, Bounded), "mm", "31.623 mm"),
            (m(12.000_4, 0.0, Exact), "mm", "12.000 mm"),
            (m(90.0, 0.0, Exact), "°", "90°"),
            (m(6.0, 1e-9, Approximate), "mm", "about 6 mm"),
            (m(17.326_4, 0.02, Bounded), "mm", "about 17.33 mm"),
            (m(17.326_4, 0.4, Approximate), "mm", "about 17.3 mm"),
            (m(-3.25, 0.0, Exact), "mm", "−3.25 mm"),
        ] {
            assert_eq!(words(&measured, unit), shown);
        }
        assert_eq!(note([&m(17.3, 0.02, Bounded)]).unwrap(), "About: within 0.02 mm");
        assert!(note([&m(17.3, 0.0, Exact)]).is_none());
    }
}
