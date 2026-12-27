//! Sweep path controls and edits that keep saved path identities.

use soliddraft_kernel_api::{ArcTurn, PathOffset, PathSegment, Sweep, SweepOrientation, cannot};

use crate::theme;

const STEP_MM: f64 = 10.0;

/// A label an accessibility tree can tell apart, keeping "sweep end Z" for the first piece.
/// `name` tells the sweep's path ("sweep") from its guide ("guide").
fn field(name: &str, index: usize, what: &str) -> String {
    if index == 0 { format!("{name} {what}") } else { format!("{name} {} {what}", index + 1) }
}

fn coords(
    ui: &mut egui::Ui,
    id: &str,
    title: &str,
    value: &mut [f64; 3],
    coord: impl Fn(&mut egui::Ui, &str, &str, &mut f64),
) {
    theme::section_label(ui, title);
    ui.horizontal(|ui| {
        for (i, label) in ["X", "Y", "Z"].iter().enumerate() {
            coord(ui, &format!("{id} {label}"), label, &mut value[i]);
        }
    });
}

/// Keeps a typed coordinate exact: display math must not add binary noise to a saved
/// value, because the path's joins and arcs are compared exactly.
fn clean(value: [f64; 3]) -> [f64; 3] {
    value.map(|v| (v * 1e6).round() / 1e6 + 0.0)
}

fn unit(v: [f64; 3]) -> Option<[f64; 3]> {
    let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (length > 0.0).then(|| v.map(|x| x / length))
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// A direction square to `tangent`, along a model axis where one is.
fn square_to(tangent: [f64; 3]) -> [f64; 3] {
    let axes = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let square = |axis: &[f64; 3]| axis.iter().zip(&tangent).map(|(a, t)| a * t).sum::<f64>() == 0.0;
    axes.into_iter().find(square).unwrap_or_else(|| {
        let least = (0..3).min_by(|a, b| tangent[*a].abs().total_cmp(&tangent[*b].abs())).unwrap_or(0);
        clean(cross(tangent, axes[least]))
    })
}

/// Appends a line carrying on in the direction the path ends in.
pub fn add_line(path: &mut Sweep) {
    let direction = path.end_tangent().and_then(unit).unwrap_or([0.0, 0.0, 1.0]);
    let end = path.end();
    let to = clean(std::array::from_fn(|i| end[i] + direction[i] * STEP_MM));
    path.segments.push(PathSegment::Line { id: path.next_segment_id(), to, corner_axis: None });
    keep_valid(path);
}

/// Appends a quarter arc tangent to the path's end. Its centre is `radius` from the path,
/// so a profile within that distance of the path stays on one side of the arc's axis.
pub fn add_arc(path: &mut Sweep, radius: f64) {
    let direction = path.end_tangent().and_then(unit).unwrap_or([0.0, 0.0, 1.0]);
    let axis = square_to(direction);
    let toward = cross(direction, unit(axis).unwrap_or(axis));
    let end = path.end();
    let centre = clean(std::array::from_fn(|i| end[i] - toward[i] * radius));
    path.segments.push(PathSegment::Arc {
        id: path.next_segment_id(),
        centre,
        axis,
        turn: ArcTurn::Quarter,
        corner_axis: None,
    });
    // Only a profile that turns can follow a circle.
    path.orientation = SweepOrientation::FollowPath;
    keep_valid(path);
}

/// Replaces the path with a cubic spline, keeping its first segment identity.
pub fn use_spline(path: &mut Sweep) {
    let start = path.start;
    let id = path.segments.first().map(|s| s.id().to_owned()).unwrap_or_else(|| path.next_segment_id());
    let direction = path.end_tangent().and_then(unit).unwrap_or([0.0, 0.0, 1.0]);
    let across = unit(square_to(direction)).unwrap_or([1.0, 0.0, 0.0]);
    let sideways = cross(direction, across);
    let control_points = [[0.0, 0.0, 0.0], [2.0, 0.0, 10.0], [2.0, 2.0, 20.0], [0.0, 2.0, 30.0]]
        .map(|p| clean(std::array::from_fn(|i| start[i] + across[i] * p[0] + sideways[i] * p[1] + direction[i] * p[2])))
        .to_vec();
    path.segments = vec![PathSegment::Spline {
        id,
        degree: 3,
        control_points,
        weights: vec![1.0; 4],
        knots: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
    }];
    path.orientation = SweepOrientation::Fixed;
}

/// Removes a piece. A path keeps at least one.
pub fn remove(path: &mut Sweep, index: usize) {
    if path.segments.len() > 1 && index < path.segments.len() {
        path.segments.remove(index);
        keep_valid(path);
    }
}

/// A turn axis belongs exactly at the joins where a turning profile doubles back.
pub fn keep_valid(path: &mut Sweep) {
    let turning = path.orientation == SweepOrientation::FollowPath;
    for index in 0..path.segments.len() {
        if turning && path.reverses_at(index) {
            if path.segments[index].corner_axis().is_none() {
                let axis = path.start_tangent(index).map(square_to);
                path.segments[index].set_corner_axis(axis);
            }
        } else {
            path.segments[index].set_corner_axis(None);
        }
    }
}

/// Profile directions supported by the saved path.
pub fn orientation(ui: &mut egui::Ui, path: &mut Sweep) {
    if path.orientation == SweepOrientation::Screw {
        ui.label("Rotate about the helix axis");
        return;
    }
    let spline = path.segments.iter().any(|s| matches!(s, PathSegment::Spline { .. }));
    let arcs = path.segments.iter().any(|s| matches!(s, PathSegment::Arc { .. }));
    if arcs {
        ui.add_enabled(false, crate::look::choice_box(false, "Keep direction")).on_disabled_hover_text(cannot(
            "A path with an arc turns its profile",
            "use lines or a spline to keep the direction",
        ));
    } else {
        crate::look::choice(ui, &mut path.orientation, SweepOrientation::Fixed, "Keep direction");
    }
    if spline {
        ui.add_enabled(false, crate::look::choice_box(false, "Turn with the path")).on_disabled_hover_text(cannot(
            "A profile cannot turn along a spline",
            "use lines and arcs, or keep the direction",
        ));
    } else {
        crate::look::choice(ui, &mut path.orientation, SweepOrientation::FollowPath, "Turn with the path");
    }
}

/// What a path of several pieces says of a guide and a twist.
pub const ONE_PIECE_PATH: &str = "A guide or a twist needs a path of one piece, so use a single line, arc or spline.";

/// Whether a guide or a twist can turn the profile along `path`: one line, arc or spline.
pub fn turnable(path: &Sweep) -> bool {
    matches!(path.segments.as_slice(), [segment] if !matches!(segment, PathSegment::Helix { .. }))
}

/// A guide beside `path`: a copy of it moved `radius` to one side, so the profile does
/// not turn until the guide is edited.
pub fn guide_beside(path: &Sweep, radius: f64) -> Sweep {
    let direction = path.start_tangent(0).and_then(unit).unwrap_or([0.0, 0.0, 1.0]);
    let side = unit(square_to(direction)).unwrap_or([1.0, 0.0, 0.0]);
    let shift = |p: [f64; 3]| clean(std::array::from_fn(|i| p[i] + side[i] * radius));
    let mut guide = path.clone();
    guide.start = shift(guide.start);
    guide.orientation = SweepOrientation::Fixed;
    guide.offset = None;
    for segment in &mut guide.segments {
        match segment {
            PathSegment::Line { id, to, corner_axis } => {
                *id = "guide".into();
                *to = shift(*to);
                *corner_axis = None;
            }
            PathSegment::Arc { id, centre, corner_axis, .. } => {
                *id = "guide".into();
                *centre = shift(*centre);
                *corner_axis = None;
            }
            PathSegment::Spline { id, control_points, .. } => {
                *id = "guide".into();
                for point in control_points.iter_mut() {
                    *point = shift(*point);
                }
            }
            PathSegment::Helix { id, centre, .. } => {
                *id = "guide".into();
                *centre = shift(*centre);
            }
        }
    }
    guide
}

/// A sweep's guide: a button that adds one beside `path`, or its controls and a button
/// that removes it. Along a path of several pieces it says what to change.
pub(crate) fn guide(
    ui: &mut egui::Ui,
    guide: &mut Option<Sweep>,
    path: &Sweep,
    radius: f64,
    coord: impl Fn(&mut egui::Ui, &str, &str, &mut f64) + Copy,
) {
    let Some(saved) = guide else {
        if turnable(path) {
            if ui.button("Add guide").clicked() {
                *guide = Some(guide_beside(path, radius));
            }
        } else {
            ui.add_enabled(false, egui::Button::new("Add guide")).on_disabled_hover_text(ONE_PIECE_PATH);
        }
        return;
    };
    let mut remove = false;
    ui.push_id("sweep guide", |ui| {
        remove = ui.small_button("Remove guide").clicked();
        named_page(ui, saved, radius, PathRole::Guide, "guide", coord);
    });
    if remove {
        *guide = None;
    }
}

/// What a path is for, which decides the controls it offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathRole {
    /// A sweep's path: lines, arcs, a spline or a helix, and how the profile turns.
    Sweep,
    /// A guide that a loft's sides or a sweep's profile follows: one line, arc or spline.
    Guide,
    /// A path that sweeps a sheet or marks cuts: lines, arcs or a spline.
    Sheet,
}

/// The path controls. `radius` is the default for a new arc.
pub fn page(
    ui: &mut egui::Ui,
    path: &mut Sweep,
    radius: f64,
    role: PathRole,
    coord: impl Fn(&mut egui::Ui, &str, &str, &mut f64) + Copy,
) {
    named_page(ui, path, radius, role, "sweep", coord);
}

/// As [`page`], with the field labels starting `name`.
fn named_page(
    ui: &mut egui::Ui,
    path: &mut Sweep,
    radius: f64,
    role: PathRole,
    name: &str,
    coord: impl Fn(&mut egui::Ui, &str, &str, &mut f64) + Copy,
) {
    let guide = role == PathRole::Guide;
    let spline = path.segments.iter().any(|s| matches!(s, PathSegment::Spline { .. }));
    let helix = path.orientation == SweepOrientation::Screw;
    if role == PathRole::Sweep {
        theme::section_label(ui, "Profile orientation");
        orientation(ui, path);
    }
    coords(ui, &format!("{name} start"), if guide { "Guide start" } else { "Path start" }, &mut path.start, coord);
    let mut removed = None;
    let many = path.segments.len() > 1;
    let ends = path.ends();
    let reversals: Vec<bool> = (0..path.segments.len()).map(|i| path.reverses_at(i)).collect();
    let turning = path.orientation == SweepOrientation::FollowPath;
    for (index, segment) in path.segments.iter_mut().enumerate() {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let kind = match segment {
                PathSegment::Line { .. } => "line",
                PathSegment::Arc { .. } => "arc",
                PathSegment::Spline { .. } => "spline",
                PathSegment::Helix { .. } => "helix",
            };
            ui.label(egui::RichText::new(format!("Segment {}: {kind}", index + 1)).size(theme::text::LABEL));
            if many && ui.small_button(format!("Remove segment {}", index + 1)).clicked() {
                removed = Some(index);
            }
        });
        match segment {
            PathSegment::Line { to, .. } => coords(ui, &field(name, index, "end"), "End", to, coord),
            PathSegment::Helix { centre, axis, angle, rise, .. } => {
                coords(ui, "helix centre", "Axis point", centre, coord);
                coords(ui, "helix axis", "Axis direction", axis, coord);
                theme::section_label(ui, "Total rotation and rise");
                coord(ui, "helix angle", "Degrees", angle);
                coord(ui, "helix rise", "Rise (mm)", rise);
            }
            PathSegment::Spline { control_points, weights, .. } => {
                if let Some(first) = control_points.first_mut() {
                    *first = path.start;
                }
                for (i, point) in control_points.iter_mut().enumerate().skip(1) {
                    coords(
                        ui,
                        &field(name, index, &format!("control {}", i + 1)),
                        &format!("Control point {}", i + 1),
                        point,
                        coord,
                    );
                }
                for (i, weight) in weights.iter_mut().enumerate() {
                    coord(ui, &field(name, index, &format!("weight {}", i + 1)), &format!("Weight {}", i + 1), weight);
                }
            }
            PathSegment::Arc { centre, axis, turn, .. } => {
                coords(ui, &field(name, index, "centre"), "Centre", centre, coord);
                coords(ui, &field(name, index, "axis"), "Axis", axis, coord);
                theme::section_label(ui, "Turn");
                ui.horizontal(|ui| {
                    ui.selectable_value(turn, ArcTurn::Quarter, "Quarter");
                    ui.selectable_value(turn, ArcTurn::Half, "Half");
                    ui.selectable_value(turn, ArcTurn::ThreeQuarter, "Three quarters");
                });
                let [x, y, z] = ends[index].map(crate::document::fmt_mm);
                ui.label(
                    egui::RichText::new(format!("Ends at {x}, {y}, {z} mm"))
                        .size(theme::text::SMALL)
                        .color(theme::muted()),
                );
            }
        }
        if turning && reversals[index] {
            let mut axis = segment.corner_axis().unwrap_or([1.0, 0.0, 0.0]);
            coords(ui, &field(name, index, "turn axis"), "Turn axis where the path doubles back", &mut axis, coord);
            segment.set_corner_axis(Some(axis));
        }
    }
    if let Some(index) = removed {
        remove(path, index);
    }
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        if !guide && ui.add_enabled(!spline && !helix, egui::Button::new("Add line")).clicked() {
            add_line(path);
        }
        if !guide && ui.add_enabled(!spline && !helix, egui::Button::new("Add arc")).clicked() {
            add_arc(path, radius);
        }
        if guide && ui.button("Use arc").clicked() {
            path.segments.clear();
            add_arc(path, radius);
        }
        if !spline && ui.button("Use spline path").clicked() {
            use_spline(path);
        }
        if (guide || spline || helix) && ui.button("Use line path").clicked() {
            let id = path.segments[0].id().to_owned();
            *path = Sweep::line(path.start, path.end(), id);
        }
        if role == PathRole::Sweep && !helix && ui.button("Use helix").clicked() {
            let [x, y, z] = path.start;
            path.segments = vec![PathSegment::Helix {
                id: path.segments[0].id().to_owned(),
                centre: [x - radius, y, z],
                axis: [0.0, 0.0, 1.0],
                angle: 360.0,
                rise: STEP_MM,
            }];
            path.orientation = SweepOrientation::Screw;
        }
    });
    keep_valid(path);
}

/// The offset of a split's or an imprint's path: none, or a signed distance measured in
/// the plane square to a normal. Turning it on starts with `normal`, the direction the
/// feature sweeps or projects along.
pub fn offset(
    ui: &mut egui::Ui,
    path: &mut Sweep,
    normal: [f64; 3],
    coord: impl Fn(&mut egui::Ui, &str, &str, &mut f64) + Copy,
) {
    ui.add_space(6.0);
    let mut on = path.offset.is_some();
    if crate::look::tick(ui, &mut on, "Offset the path").changed() {
        path.offset = on.then_some(PathOffset { distance: 1.0, direction: normal });
    }
    if let Some(offset) = &mut path.offset {
        ui.horizontal(|ui| coord(ui, "offset distance", "Distance (mm)", &mut offset.distance));
        coords(ui, "offset normal", "Offset plane normal", &mut offset.direction, coord);
        ui.label(
            egui::RichText::new(
                "A positive distance moves the path to its right, seen from the tip of the normal. \
                 Each point keeps its height along the normal.",
            )
            .size(theme::text::SMALL)
            .color(theme::muted()),
        );
    }
}

/// The most guide rails a loft takes.
pub const MOST_RAILS: usize = 16;

pub(crate) fn rails(
    ui: &mut egui::Ui,
    rails: &mut Vec<Sweep>,
    radius: f64,
    coord: impl Fn(&mut egui::Ui, &str, &str, &mut f64) + Copy,
) {
    let mut remove = None;
    for (index, rail) in rails.iter_mut().enumerate() {
        ui.push_id(("loft rail", index), |ui| {
            if ui.small_button(format!("Remove guide {}", index + 1)).clicked() {
                remove = Some(index);
            }
            page(ui, rail, radius, PathRole::Guide, coord);
        });
    }
    if let Some(index) = remove {
        rails.remove(index);
    }
    if ui.add_enabled(rails.len() < MOST_RAILS, egui::Button::new("Add guide rail")).clicked() {
        rails.push(Sweep::line([0.0; 3], [0.0, 0.0, STEP_MM], "guide"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn straight() -> Sweep {
        Sweep::line([9.0, -2.0, 11.0], [9.0, -2.0, 21.0], "travel")
    }

    #[test]
    fn a_guide_beside_an_offset_path_is_drawn_without_the_offset() {
        let mut path = straight();
        path.offset = Some(PathOffset { distance: 2.0, direction: [1.0, 0.0, 0.0] });
        assert_eq!(guide_beside(&path, 5.0).offset, None);
    }

    #[test]
    fn new_pieces_continue_the_path_and_keep_saved_identities() {
        let mut path = straight();
        add_line(&mut path);
        add_arc(&mut path, 5.0);
        add_line(&mut path);
        let ids: Vec<_> = path.segments.iter().map(PathSegment::id).collect();
        assert_eq!(ids, ["travel", "segment2", "segment3", "segment4"]);
        assert_eq!(path.ends()[1], [9.0, -2.0, 31.0]);
        let PathSegment::Arc { centre, axis, .. } = &path.segments[2] else { panic!("an arc") };
        assert_eq!((*centre, *axis), ([9.0, -7.0, 31.0], [1.0, 0.0, 0.0]));
        assert!(path.ends()[2].iter().zip(&[9.0, -7.0, 36.0]).all(|(a, b)| (a - b).abs() < 1e-9));
        assert_eq!(path.orientation, SweepOrientation::FollowPath);
        remove(&mut path, 1);
        let ids: Vec<_> = path.segments.iter().map(PathSegment::id).collect();
        assert_eq!(ids, ["travel", "segment3", "segment4"]);
    }

    #[test]
    fn the_last_piece_cannot_be_removed() {
        let mut path = straight();
        remove(&mut path, 0);
        assert_eq!(path, straight());
    }

    #[test]
    fn a_turn_axis_appears_at_a_reversal_only_while_the_profile_turns() {
        let mut path = straight();
        path.orientation = SweepOrientation::FollowPath;
        path.segments.push(PathSegment::Line { id: "back".into(), to: [9.0, -2.0, 15.0], corner_axis: None });
        keep_valid(&mut path);
        assert_eq!(path.segments[1].corner_axis(), Some([1.0, 0.0, 0.0]));
        path.segments[1].set_corner_axis(Some([0.0, 1.0, 0.0]));
        keep_valid(&mut path);
        assert_eq!(path.segments[1].corner_axis(), Some([0.0, 1.0, 0.0]), "a chosen axis stays");
        path.orientation = SweepOrientation::Fixed;
        keep_valid(&mut path);
        assert_eq!(path.segments[1].corner_axis(), None);
    }

    #[test]
    fn saved_coordinates_stay_clean_decimals() {
        let mut path = Sweep::line([0.1, 0.2, 0.0], [0.1, 0.2, 0.3], "travel");
        add_line(&mut path);
        assert_eq!(path.ends()[1], [0.1, 0.2, 10.3]);
        assert_eq!(clean([0.1 + 0.2, -0.0, 1.0]), [0.3, 0.0, 1.0]);
    }
}
