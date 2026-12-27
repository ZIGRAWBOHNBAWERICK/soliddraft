//! What a check of an assembly comes to, in a line, for every check there is.
//!
//! A check says something of the parts it compared and nothing of those it left out. So its line
//! counts both, and only one that left out nothing and found nothing reads as good news.

use crate::state::NoteKind;
use crate::theme;
use soliddraft_assembly::{CheckReport, HoleAlignmentReport, MotionClashes, SkippedPart, left_out};

/// A check's line, and how it is shown.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Verdict {
    pub text: String,
    pub kind: NoteKind,
}

impl Verdict {
    /// `found` is what the `compared` parts came to, and `clean` that all of it is as it should
    /// be. The `skipped` ones took no part.
    fn new(found: String, clean: bool, compared: usize, skipped: &[SkippedPart]) -> Self {
        let out = left_out(skipped);
        let (text, kind) = match (compared, skipped) {
            (_, []) => (found, if clean { NoteKind::Ok } else { NoteKind::Warn }),
            (0 | 1, _) => (format!("Nothing could be compared: {out} left out"), NoteKind::Warn),
            // First, so a short line never cuts it off.
            _ => (format!("{out} left out. {found}"), NoteKind::Warn),
        };
        Verdict { text, kind }
    }

    pub fn colour(&self) -> egui::Color32 {
        if self.kind == NoteKind::Ok { theme::ok() } else { theme::warn() }
    }
}

pub(crate) fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// An interference or a clearance check.
pub(crate) fn of_check(r: &CheckReport) -> Verdict {
    let pairs = plural(r.pairs, "pair", "pairs");
    let (found, clean) = match (r.below, r.met, r.undecided) {
        (Some(below), Some(met), Some(undecided)) => (
            format!("{pairs}: {below} at or under the clearance, {undecided} undecided, {met} clear of it"),
            below == 0 && undecided == 0,
        ),
        _ => (
            format!(
                "{pairs}: {} interfering, {} touching, {} undecided, {} clear",
                r.interferes, r.touching, r.touching_or_undecided, r.clear
            ),
            r.interferes == 0 && r.touching_or_undecided == 0,
        ),
    };
    Verdict::new(found, clean, r.parts.len(), &r.skipped)
}

/// A hole alignment check.
pub(crate) fn of_holes(r: &HoleAlignmentReport) -> Verdict {
    let found = format!("{} aligned, {} misaligned within {} mm", r.aligned, r.misaligned, r.max_deviation_mm);
    Verdict::new(found, r.misaligned == 0, r.parts, &r.skipped)
}

/// The clashes of a motion, which may stop before its end.
pub(crate) fn of_motion(r: &MotionClashes) -> Verdict {
    let found = match r.clashes.len() {
        0 => "No clashes".to_owned(),
        n => plural(n, "clash", "clashes"),
    };
    Verdict::new(found, r.clashes.is_empty() && r.stops.is_none(), r.parts, &r.skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use soliddraft_assembly::{CheckCode, OccurrencePath};

    /// `parts` and `assemblies` that a check left out.
    fn skipped(parts: usize, assemblies: usize) -> Vec<SkippedPart> {
        let one = |i: usize| SkippedPart {
            path: OccurrencePath::root(),
            label: format!("bolt_{i}"),
            code: CheckCode::UnsupportedBody,
            message: String::new(),
            assembly: i >= parts,
        };
        (0..parts + assemblies).map(one).collect()
    }

    fn motion(parts: usize, left_out: usize) -> Verdict {
        let skipped = skipped(left_out, 0);
        of_motion(&MotionClashes { clashes: Vec::new(), until: 1.0, stops: None, parts, skipped })
    }

    fn holes(parts: usize, skipped: Vec<SkippedPart>) -> Verdict {
        of_holes(&HoleAlignmentReport {
            kind: "hole_alignment".into(),
            tier: "exact_axes".into(),
            max_deviation_mm: 0.5,
            parts,
            holes: Vec::new(),
            complete: skipped.is_empty(),
            skipped,
            results: Vec::new(),
            aligned: 0,
            misaligned: 0,
            nonparallel: 0,
            beyond: 0,
        })
    }

    #[test]
    fn only_a_check_of_every_part_reads_as_good_news() {
        let line = |v: Verdict| (v.text, v.kind);
        assert_eq!(line(motion(3, 0)), ("No clashes".into(), NoteKind::Ok));
        assert_eq!(line(motion(3, 1)), ("1 part left out. No clashes".into(), NoteKind::Warn));
        assert_eq!(line(motion(0, 18)), ("Nothing could be compared: 18 parts left out".into(), NoteKind::Warn));
        assert_eq!(line(motion(1, 2)), ("Nothing could be compared: 2 parts left out".into(), NoteKind::Warn));
        // Holes are compared between parts, so one part alone compares nothing either.
        assert_eq!(
            line(holes(1, skipped(17, 0))),
            ("Nothing could be compared: 17 parts left out".into(), NoteKind::Warn)
        );
        // How many parts an unread sub-assembly holds is not known.
        let found = "0 aligned, 0 misaligned within 0.5 mm";
        assert_eq!(
            line(holes(2, skipped(2, 1))),
            (format!("2 parts and 1 sub-assembly left out. {found}"), NoteKind::Warn)
        );
        assert_eq!(line(holes(2, skipped(0, 1))), (format!("1 sub-assembly left out. {found}"), NoteKind::Warn));
    }
}
