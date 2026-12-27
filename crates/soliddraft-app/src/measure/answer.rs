//! The answer to one or two picks, in the words and digits the user reads.
//!
//! Every number shown is a [`Number`]: what it is a size of or a distance between, the space it
//! was read in, and how closely it is known. [`Number::said`] turns it into words and is the
//! only place that does, so no number loses its "about" or its space on the way.

use super::thing::{Sizes, Stand, Thing};
use crate::state::DisplayUnit;
use soliddraft_kernel_api::{Certainty, Form, Measurement, PairReading, Trust, Vec3};

/// What a number is a size of, or a distance between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// The shortest distance between two things.
    Distance,
    /// From one centre or axis to the other.
    Centres,
    /// From the one centre there is to the other thing.
    FromCentre,
    /// Between the lines two axes lie on, which are not parallel.
    AxisLines,
    /// Between the lines an axis and a straight edge lie on, which are not parallel.
    AxisToEdge,
    Angle,
    Diameter,
    Radius,
    Length,
    Area,
    /// Where a corner is.
    Point,
    /// Where an edge's middle is.
    Midpoint,
    /// The distance along x, y or z.
    X,
    Y,
    Z,
}

/// The space a number was read in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Space {
    /// The part's or the assembly's own.
    #[default]
    Model,
    /// The flat picture of one drawing view, at the model's size. What runs towards the reader
    /// is left out, so a length there is only as long as it looks.
    View,
}

impl What {
    fn label(self, space: Space) -> &'static str {
        match (space, self) {
            (Space::Model, Self::Distance) => "Distance",
            (Space::Model, Self::Centres) => "Centre to centre",
            (Space::Model, Self::FromCentre) => "From the centre",
            (Space::Model, Self::AxisLines) => "Between the axis lines",
            (Space::Model, Self::AxisToEdge) => "Axis line to edge line",
            (Space::Model, Self::Angle) => "Angle",
            (Space::Model, Self::Diameter) => "Diameter",
            (Space::Model, Self::Radius) => "Radius",
            (Space::Model, Self::Length) => "Length",
            (Space::Model, Self::X) => "X",
            (Space::Model, Self::Y) => "Y",
            (Space::Model, Self::Z) => "Z",
            (_, Self::Area) => "Area",
            (_, Self::Point) => "Point",
            (_, Self::Midpoint) => "Midpoint",
            (Space::View, Self::Distance) => "Distance in this view",
            (Space::View, Self::Centres) => "Centres in this view",
            (Space::View, Self::FromCentre) => "Centre in this view",
            (Space::View, Self::AxisLines) => "Axis lines in this view",
            (Space::View, Self::AxisToEdge) => "Axis to edge in this view",
            (Space::View, Self::Angle) => "Angle in this view",
            (Space::View, Self::Diameter) => "Diameter in this view",
            (Space::View, Self::Radius) => "Radius in this view",
            (Space::View, Self::Length) => "Length in this view",
            (Space::View, Self::X) => "Across the view",
            (Space::View, Self::Y) => "Up the view",
            (Space::View, Self::Z) => "Into the view",
        }
    }

    /// How many of its millimetres, or square ones, make one of the unit it is shown in, the
    /// unit's name and how many places it is shown to. A degree is a degree.
    fn unit(self, unit: DisplayUnit) -> (f64, String, usize) {
        // Three places of a millimetre, and as fine or finer in the larger units.
        let places = match unit {
            DisplayUnit::Mm => 3,
            DisplayUnit::Cm | DisplayUnit::In => 4,
            DisplayUnit::M | DisplayUnit::Ft | DisplayUnit::Yd => 6,
        };
        let size = unit.mm_per_unit();
        match self {
            Self::Angle => (1.0, "°".into(), 3),
            Self::Area => (size * size, format!("{}²", unit.short()), places),
            _ => (size, unit.short().into(), places),
        }
    }
}

/// How far a number that says "about" may be off.
#[derive(Clone, Debug, PartialEq)]
pub enum About {
    /// By this much, in this unit.
    Within(f64, String),
    /// Nothing states it.
    Unknown,
}

/// One number of an answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub what: What,
    pub label: &'static str,
    /// "45 mm", or "about 45.02 mm".
    pub value: String,
    /// Set when the value says "about".
    pub about: Option<About>,
}

/// What Measure says about the picks.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    /// The number that leads, then the others.
    pub lines: Vec<Line>,
    /// The distance along x, y and z, when two things were picked.
    pub along: Vec<Line>,
    /// How it was measured, where the numbers alone would mislead.
    pub remark: Option<String>,
    /// The two points the distance was read between, in `space`.
    pub ends: Option<[Vec3; 2]>,
    pub space: Space,
    /// Both picks are points, which show X, Y and Z unasked.
    pub points: bool,
}

/// A number with all it takes to believe it. Its size is in millimetres, square ones or
/// degrees, whatever unit it is shown in.
#[derive(Clone, Copy, Debug)]
struct Number {
    what: What,
    space: Space,
    size: Measurement,
}

impl Number {
    fn said(self, unit: DisplayUnit) -> Line {
        let Self { what, space, size } = self;
        let (scale, name, places) = what.unit(unit);
        let about = about(&size, scale, &name, places);
        let prefix = if about.is_some() { "about " } else { "" };
        let gap = if what == What::Angle { "" } else { " " };
        let value = format!("{prefix}{}{gap}{name}", digits(size.value / scale, about.as_ref(), places));
        Line { what, label: what.label(space), value, about }
    }
}

/// How far a number may be off in the unit it is shown in, when the number shown may not be
/// the true one: it is an estimate, or it is off by more than half its last place.
fn about(m: &Measurement, scale: f64, unit: &str, places: usize) -> Option<About> {
    let error = (m.hi - m.value).max(m.value - m.lo).max(0.0) / scale;
    match m.certainty {
        // An estimate between equal ends is one whose error nobody knows.
        Certainty::Approximate if error == 0.0 => Some(About::Unknown),
        Certainty::Approximate => Some(About::Within(error, unit.into())),
        _ => (error > last(places) / 2.0).then(|| About::Within(error, unit.into())),
    }
}

/// One in the last of `places`.
fn last(places: usize) -> f64 {
    10_f64.powi(-(places as i32))
}

/// A number with the digits that mean something: `most` places, or fewer when the number is
/// not known that closely.
fn digits(value: f64, about: Option<&About>, most: usize) -> String {
    let places = match about {
        Some(About::Unknown) => most - 1,
        Some(About::Within(error, _)) if *error > last(most) / 2.0 => (-error.log10()).ceil().max(0.0) as usize,
        _ => most,
    }
    .min(most);
    let text = format!("{value:.places$}");
    // Only zeros that are true are dropped: 12.0004 stays 12.000.
    let round = places < most || text.parse::<f64>().is_ok_and(|shown| (shown - value).abs() < last(most) * 1e-3);
    let text = if round && text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    if text == "-0" { "0".into() } else { text.replace('-', "−") }
}

/// An error to two digits, never less than it is.
fn rounded_up(error: f64) -> String {
    let error = error.max(1e-7);
    let places = (1.0 - error.log10().floor()).clamp(0.0, 7.0) as usize;
    let step = 10_f64.powi(places as i32);
    // Less than a billionth of a step over is the last bit of the double, not an error.
    let text = format!("{:.places$}", (error * step - 1e-9).ceil() / step);
    if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').into() } else { text }
}

/// How close the numbers that say "about" are: the largest error of each unit, which holds for
/// every one of them.
fn how_close<'a>(lines: impl Iterator<Item = &'a Line>) -> Option<String> {
    let (mut within, mut unknown): (Vec<(&str, f64)>, Vec<&str>) = Default::default();
    for line in lines {
        match &line.about {
            None => {}
            Some(About::Unknown) => unknown.push(line.label),
            Some(About::Within(error, unit)) => match within.iter_mut().find(|(known, _)| *known == unit.as_str()) {
                Some((_, widest)) => *widest = widest.max(*error),
                None => within.push((unit.as_str(), *error)),
            },
        }
    }
    const NOT_EXACT: &str = "read from a shape that is not exact";
    let close: Vec<_> = within
        .iter()
        .map(|(unit, error)| format!("{}{}{unit}", rounded_up(*error), if *unit == "°" { "" } else { " " }))
        .collect();
    match (close.is_empty(), unknown.is_empty()) {
        (true, true) => None,
        (true, false) => Some(format!("About: {NOT_EXACT}")),
        (false, true) => Some(format!("About: within {}", close.join(" and "))),
        (false, false) => Some(format!("About: within {}. {} {NOT_EXACT}", close.join(" and "), unknown.join(", "))),
    }
}

fn twice(m: Measurement) -> Measurement {
    Measurement { value: m.value * 2.0, lo: m.lo * 2.0, hi: m.hi * 2.0, ..m }
}

/// The sizes of one thing. A round thing leads with its diameter.
pub(crate) fn single(thing: &Thing, stand: Stand, unit: DisplayUnit) -> Answer {
    let Sizes { length, area, radius, point } = &thing.sizes;
    let space = thing.space;
    let mut answer = Answer { space, remark: thing.remark.map(Into::into), ..Answer::default() };
    let mut say = |what, size: Measurement| answer.lines.push(Number { what, space, size }.said(unit));
    if let Some(r) = radius {
        say(What::Diameter, twice(*r));
        say(What::Radius, *r);
    }
    if let Some(length) = length {
        say(What::Length, *length);
    }
    if let Some(area) = area {
        say(What::Area, *area);
    }
    if *point {
        let shape = thing.placed(stand).shape;
        if let Form::Point(p) = shape.form {
            let what = if length.is_some() { What::Midpoint } else { What::Point };
            answer.lines.push(place(what, space, p, (shape.trust, shape.tolerance), unit));
        }
    }
    answer
}

/// Where a point is: three numbers that are as close as one another.
fn place(what: What, space: Space, p: Vec3, (trust, off): (Trust, f64), unit: DisplayUnit) -> Line {
    let (scale, name, places) = what.unit(unit);
    let about = about(&trust.number(p.x, p.x - off, p.x + off), scale, &name, places);
    let [x, y, z] = [p.x, p.y, p.z].map(|value| digits(value / scale, about.as_ref(), places));
    let prefix = if about.is_some() { "about " } else { "" };
    Line { what, label: what.label(space), value: format!("{prefix}{x}, {y}, {z} {name}"), about }
}

/// What lies between two things of one space, as it was read.
pub(crate) fn pair(a: &Thing, b: &Thing, r: &PairReading, unit: DisplayUnit) -> Answer {
    let space = a.space;
    let flat = space == Space::View;
    let say = |what, size: &Measurement| Number { what, space, size: *size }.said(unit);
    let mut lines = vec![say(What::Distance, &r.distance)];
    if let Some(centre) = &r.centre {
        let what = match (r.both_round, r.askew) {
            (true, false) => What::Centres,
            (false, false) => What::FromCentre,
            (true, true) => What::AxisLines,
            (false, true) => What::AxisToEdge,
        };
        lines.push(say(what, centre));
    }
    // In the plane of a view only straight lines have a direction.
    let turned = !flat || [a, b].iter().all(|t| matches!(t.shape.form, Form::Line { .. }));
    if let Some(angle) = r.angle.as_ref().filter(|_| turned) {
        lines.push(say(What::Angle, angle));
    }
    let along = [What::X, What::Y, What::Z].into_iter().zip(&r.along).take(if flat { 2 } else { 3 });
    // An edge clicked at its middle is measured from there, which the number alone hides.
    let middles = [a, b].iter().filter(|t| t.sizes.point && t.sizes.length.is_some()).count();
    let mut answer = Answer {
        lines,
        along: along.map(|(what, m)| say(what, m)).collect(),
        remark: None,
        ends: Some(r.ends),
        space,
        points: [a, b].iter().all(|t| matches!(t.shape.form, Form::Point(_))),
    };
    answer.remark(match middles {
        0 => None,
        1 => Some("From the middle of the edge"),
        _ => Some("Between the middles of two edges"),
    });
    // What each of the two would say alone holds for the pair.
    answer.remark(a.remark);
    answer.remark(b.remark.filter(|remark| a.remark != Some(remark)));
    answer
}

impl Answer {
    /// Adds to how it was measured.
    pub(crate) fn remark(&mut self, more: Option<&str>) {
        let Some(more) = more else { return };
        self.remark = Some(self.remark.take().map_or(more.into(), |said| format!("{said}. {more}")));
    }

    /// The numbers shown.
    fn shown(&self, along: bool) -> impl Iterator<Item = &Line> {
        self.lines.iter().chain(self.along.iter().filter(move |_| along))
    }

    /// How close the numbers shown are, where one says "about", and how they were measured.
    pub fn note(&self, along: bool) -> Option<String> {
        let notes: Vec<_> = how_close(self.shown(along)).into_iter().chain(self.remark.clone()).collect();
        (!notes.is_empty()).then(|| notes.join(". "))
    }

    /// Everything shown, one number to a line, to paste elsewhere.
    pub fn text(&self, along: bool) -> String {
        let lines = self.shown(along).map(|l| format!("{}: {}", l.label, l.value)).chain(self.note(along));
        lines.collect::<Vec<_>>().join("\n")
    }

    /// The numbers on one line, for the bar.
    pub fn bar(&self, along: bool) -> String {
        self.shown(along).map(|l| format!("{} {}", l.label, l.value)).collect::<Vec<_>>().join("  ·  ")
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
        for (size, what, shown) in [
            (m(45.0, 0.0, Exact), What::Distance, "45 mm"),
            (m(12.5, 0.0, Exact), What::Distance, "12.5 mm"),
            (m(31.622_776_6, 1e-10, Bounded), What::Distance, "31.623 mm"),
            (m(12.000_4, 0.0, Exact), What::Distance, "12.000 mm"),
            (m(90.0, 0.0, Exact), What::Angle, "90°"),
            (m(6.0, 1e-9, Approximate), What::Distance, "about 6 mm"),
            (m(6.127, 0.0, Approximate), What::Distance, "about 6.13 mm"),
            (m(17.326_4, 0.02, Bounded), What::Distance, "about 17.33 mm"),
            (m(17.326_4, 0.4, Approximate), What::Distance, "about 17.3 mm"),
            (m(-3.25, 0.0, Exact), What::Distance, "−3.25 mm"),
        ] {
            assert_eq!(Number { what, space: Space::Model, size }.said(DisplayUnit::Mm).value, shown);
        }
    }

    #[test]
    fn a_note_covers_every_number_that_says_about() {
        use Certainty::{Approximate, Exact};
        let line = |what, size| Number { what, space: Space::Model, size }.said(DisplayUnit::Mm);
        let note = |lines: &[Line]| how_close(lines.iter());
        let distance = line(What::Distance, m(17.3, 0.02, Approximate));
        assert_eq!(note(std::slice::from_ref(&distance)).unwrap(), "About: within 0.02 mm");
        let centre = line(What::Centres, m(17.3, 0.0312, Approximate));
        let angle = line(What::Angle, m(12.0, 0.1, Approximate));
        assert_eq!(note(&[distance.clone(), centre, angle]).unwrap(), "About: within 0.032 mm and 0.1°");
        assert_eq!(note(&[line(What::Distance, m(6.0, 1e-9, Approximate))]).unwrap(), "About: within 0.0000001 mm");
        let area = line(What::Area, m(6.0, 0.0, Approximate));
        assert_eq!(note(std::slice::from_ref(&area)).unwrap(), "About: read from a shape that is not exact");
        assert_eq!(note(&[distance, area]).unwrap(), "About: within 0.02 mm. Area read from a shape that is not exact");
        assert!(note(&[line(What::Distance, m(17.3, 0.0, Exact))]).is_none());
        for (error, shown) in [(0.0149, "0.015"), (0.02, "0.02"), (5.2e-5, "0.000052"), (12.3, "13"), (0.7, "0.7")] {
            assert_eq!(rounded_up(error), shown);
        }
    }

    /// In the part's own unit, "about" and its error with it. 25.4 mm to the inch.
    #[test]
    fn numbers_are_in_the_parts_own_unit() {
        use Certainty::{Approximate, Exact};
        let said = |what, size| Number { what, space: Space::Model, size }.said(DisplayUnit::In);
        assert_eq!(said(What::Distance, m(38.1, 0.0, Exact)).value, "1.5 in");
        assert_eq!(said(What::Distance, m(10.0, 0.0, Exact)).value, "0.3937 in");
        assert_eq!(said(What::Area, m(645.16, 0.0, Exact)).value, "1 in²");
        assert_eq!(said(What::Angle, m(30.0, 0.0, Exact)).value, "30°");
        // Off by 0.0254 mm is off by a thousandth.
        let close = said(What::Distance, m(38.1, 0.0254, Approximate));
        assert_eq!(close.value, "about 1.5 in");
        assert_eq!(how_close([&close].into_iter()).unwrap(), "About: within 0.001 in");
        let corner = Vec3::new(25.4, 0.0, -12.7);
        let point = place(What::Point, Space::Model, corner, (Trust::Proven, 0.0), DisplayUnit::In);
        assert_eq!(point.value, "1, 0, −0.5 in");
    }

    /// A number read off a view never passes for the part's own.
    #[test]
    fn a_number_of_a_view_says_so() {
        for what in [
            What::Distance,
            What::Centres,
            What::FromCentre,
            What::Angle,
            What::Diameter,
            What::Radius,
            What::Length,
            What::AxisLines,
            What::AxisToEdge,
        ] {
            assert!(what.label(Space::View).ends_with("in this view"), "{what:?}");
            assert_ne!(what.label(Space::View), what.label(Space::Model));
        }
    }
}
