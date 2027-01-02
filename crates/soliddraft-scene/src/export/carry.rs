//! Which stored value each format has a place for: the one table the writers, the notes and
//! the reader go by. A joint's values are of its turn, or of its slide when it only slides,
//! so a file joint takes them where it has that freedom and the format's readers use them.

use Quantity::{Damping, Effort, Friction, Velocity};

use super::values::{joint_at, joint_count};
use super::{Articulation, Format, JointMotion, Quantity};

/// One joint a file has for a joint of the robot.
#[derive(Clone, Copy)]
pub(super) struct Place {
    /// The end of its name.
    pub(super) suffix: &'static str,
    /// The stored values it takes.
    pub(super) holds: &'static [Quantity],
}

const ALL: Place = Place { suffix: "", holds: &Quantity::ALL };
const NONE: Place = Place { suffix: "", holds: &[] };
const SLIDE: Place = Place { suffix: "_slide", holds: &[] };
const ADVANCE: Place = Place { suffix: "_advance", holds: &[] };
const Y: Place = Place { suffix: "_y", holds: &[] };
const Z: Place = Place { suffix: "_z", holds: &[] };
/// A universal joint's second turn. The speed, which MuJoCo itself has no limit for, is
/// written once a joint.
const SECOND: Place = Place { suffix: "_second", holds: &[Effort, Damping, Friction] };
/// MuJoCo limits the force of hinges and slides only.
const BALL: Place = Place { suffix: "", holds: &[Velocity, Damping, Friction] };
/// PhysX takes joint friction and speed limits only inside an articulation, which a joint
/// that closes a loop is not part of; its drive works there too.
const DRIVE: Place = Place { suffix: "", holds: &[Effort, Damping] };

/// The joints a file of `format` has for a joint of `motion`, the first one first; none
/// when the file leaves it out or, in MJCF, has a constraint or nothing in its place.
pub(super) fn places(format: Format, motion: JointMotion, closes: bool) -> &'static [Place] {
    use JointMotion::{Ball, Cylindrical, Fixed, Planar, Prismatic, Revolute, Screw, Universal, Unnamed};
    match (format, motion) {
        (Format::Urdf | Format::Mjcf, _) if closes => &[],
        (Format::Sdf, Planar | Unnamed { .. }) if closes => &[],
        (Format::Usd, Unnamed { .. }) if closes => &[],
        (Format::Mjcf, Fixed | Unnamed { .. }) => &[],
        (Format::Mjcf, Revolute | Prismatic) => &[ALL],
        (Format::Mjcf, Cylindrical) => &[ALL, SLIDE],
        (Format::Mjcf, Screw { .. }) => &[ALL, ADVANCE],
        (Format::Mjcf, Planar) => &[ALL, Y, Z],
        (Format::Mjcf, Universal { .. }) => &[ALL, SECOND],
        (Format::Mjcf, Ball) => &[BALL],
        (Format::Usd, Revolute | Prismatic | Cylindrical | Screw { .. }) if closes => &[DRIVE],
        (_, Revolute | Prismatic | Cylindrical | Screw { .. }) => &[ALL],
        // SDF's universal joint has an axis for each turn. URDF writes the joint fixed, and
        // OpenUSD as a joint no drive turns.
        (Format::Sdf, Universal { .. }) => &[ALL],
        // URDF's limit and dynamics of a planar joint are of its slides.
        (_, Fixed | Planar | Universal { .. } | Ball | Unnamed { .. }) => &[NONE],
    }
}

/// [`places`] of joint `k`, counting the tree's joints before those that close loops.
pub(super) fn places_of(a: &Articulation, format: Format, k: usize) -> &'static [Place] {
    places(format, joint_at(a, k).motion, k >= a.joints.len())
}

/// Whether a file of `format` takes value `which` of joint `k`.
pub(super) fn holds(a: &Articulation, format: Format, k: usize, which: Quantity) -> bool {
    places_of(a, format, k).iter().any(|p| p.holds.contains(&which))
}

/// How many of link `i`'s frictions a file of `format` takes: sliding, torsional, rolling.
pub(super) fn frictions(a: &Articulation, format: Format, i: usize) -> usize {
    let shaped = i > 0 && a.links[i].parts.iter().any(|p| !p.collision.shapes.is_empty());
    match format {
        Format::Urdf => 1,
        // The others give friction to collision shapes, and have no base link.
        Format::Mjcf if shaped => 3,
        Format::Sdf | Format::Usd if shaped => 1,
        _ => 0,
    }
}

/// A few of `lines`, and how many more there are.
pub(super) fn listed(mut lines: Vec<String>) -> String {
    const MOST: usize = 6;
    let more = lines.len().saturating_sub(MOST);
    lines.truncate(MOST);
    let and = if more > 0 { format!(" and {more} more") } else { String::new() };
    format!("{}{and}", lines.join("; "))
}

/// What a read says of the values of a file it could not read.
pub(super) fn unreadable(found: Vec<String>) -> String {
    format!("these values in the file could not be read, so what is stored was kept: {}", listed(found))
}

/// The stored values a file of `format` leaves out.
pub(super) fn notes(a: &Articulation, format: Format) -> Option<String> {
    let mut lines = Vec::new();
    for k in 0..joint_count(a) {
        let j = joint_at(a, k);
        let lost: Vec<&str> = Quantity::ALL
            .into_iter()
            .filter(|&q| j.values.get(q).is_some() && !holds(a, format, k, q))
            .map(Quantity::name)
            .collect();
        if !lost.is_empty() {
            lines.push(format!("{} of {}", lost.join(", "), j.name));
        }
    }
    for (i, l) in a.links.iter().enumerate() {
        let lost: Vec<&str> = ["friction", "torsional friction", "rolling friction"]
            .into_iter()
            .take(l.values.friction.len())
            .skip(frictions(a, format, i))
            .collect();
        if !lost.is_empty() {
            lines.push(format!("{} of {}", lost.join(", "), l.name));
        }
    }
    let left = "has no place for these stored values, so they are left out:";
    (!lines.is_empty()).then(|| format!("{} {left} {}", format.words(), listed(lines)))
}

/// Whether some joint a file of `format` drives has no stored value for one of `what`, so
/// the file has a placeholder there.
pub(super) fn missing(a: &Articulation, format: Format, what: &[Quantity]) -> bool {
    let lacks = |k: usize, q: Quantity| holds(a, format, k, q) && joint_at(a, k).values.get(q).is_none();
    (0..joint_count(a)).any(|k| what.iter().any(|&q| lacks(k, q)))
}
