//! The tools. Each one is an [`Edit`], and [`Cage::apply`] returns the changed cage.
//!
//! **Mirrors.** An edit is applied to what is selected and to its images. A selected point
//! whose image across a mirror is selected too can only make the part of the motion both
//! can make: it stays on its side of that plane's distance, neither crossing nor, for a
//! point on the plane, leaving it. The same rule drops the parts of a pivot and a typed
//! position that a mirror would undo, and of a turn, which a mirror reflects its own way:
//! it keeps only the turn about its axis, and two mirrors together keep the turn about the
//! third axis.

use std::collections::{BTreeMap, BTreeSet};

use crate::cage::{Axis, Cage, Mirror, Point, Refusal, reflect};
use crate::number::{Num, SCALE};
use crate::offset::norm;

/// Points, edges and faces of a cage, by id. An edge is its two points.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Selection {
    /// Point ids.
    pub points: Vec<u32>,
    /// Edges, each as two point ids.
    pub edges: Vec<[u32; 2]>,
    /// Face ids.
    pub faces: Vec<u32>,
}

/// Where a pulled-out face goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pull {
    /// This far along the faces' own direction; negative goes into the body.
    Along(Num),
    /// By this much.
    By([Num; 3]),
}

/// One change to a cage.
#[derive(Clone, PartialEq, Debug)]
pub enum Edit {
    /// Moves what is selected.
    Move {
        /// What moves.
        select: Selection,
        /// How far.
        by: [Num; 3],
    },
    /// Turns what is selected about a line.
    Turn {
        /// What turns.
        select: Selection,
        /// The direction of the line.
        axis: [Num; 3],
        /// The angle, counter-clockwise looking against `axis`.
        degrees: Num,
        /// A point on the line; the middle of the selection when not given.
        about: Option<[Num; 3]>,
    },
    /// Stretches what is selected along the part's axes. A factor of zero flattens it.
    Scale {
        /// What is stretched.
        select: Selection,
        /// One factor per axis, none negative.
        factors: [Num; 3],
        /// The point that stays; the middle of the selection when not given.
        about: Option<[Num; 3]>,
    },
    /// Puts one point at a typed position.
    Place {
        /// The point's id.
        point: u32,
        /// Where it goes.
        at: [Num; 3],
    },
    /// Pulls faces out of the body, adding a wall around them.
    PullOut {
        /// Face ids.
        faces: Vec<u32>,
        /// Where they go.
        by: Pull,
    },
    /// Moves each face along its own normal, adding none: faces that point opposite ways
    /// move apart.
    PushOut {
        /// Face ids.
        faces: Vec<u32>,
        /// How far.
        by: Num,
    },
    /// Adds a loop of edges across the strip of faces an edge starts.
    AddLoop {
        /// The edge the loop crosses, as two point ids.
        edge: [u32; 2],
        /// Where it crosses, from the first point (0) to the second (1).
        at: Num,
    },
    /// Starts or stops keeping a mirror. Starting needs the two sides to match already.
    Mirror {
        /// The mirror.
        axis: Axis,
        /// Whether to keep it.
        on: bool,
    },
    /// Sets the overall size of the smooth body.
    Resize {
        /// The body's lowest and highest value on each axis, as its surface gives them.
        body: [[f64; 2]; 3],
        /// The size wanted on each axis; an axis without one keeps its size.
        to: [Option<Num>; 3],
    },
}

impl Cage {
    /// The cage after an edit. This one stays as it was.
    pub fn apply(&self, edit: &Edit) -> Result<Cage, Refusal> {
        match edit {
            Edit::Move { select, by } => self.transform(&self.selected(select)?, |point, locked, _| {
                let mut new = point;
                for axis in (0..3).filter(|axis| locked & 1 << axis == 0) {
                    new[axis] = Num::from_units(point[axis].units() + by[axis].units())?;
                }
                Some(new)
            }),
            Edit::Turn { select, axis, degrees, about } => self.turn(&self.selected(select)?, *axis, *degrees, *about),
            Edit::Scale { select, factors, about } => {
                let selected = self.selected(select)?;
                if factors.iter().any(|&factor| factor < Num::ZERO) {
                    return Err(Refusal::edit("A scale cannot be negative."));
                }
                let middle = self.doubled_middle(&selected, *about);
                self.transform(&selected, |point, locked, _| {
                    let mut new = point;
                    for axis in (0..3).filter(|&axis| factors[axis] != Num::ONE) {
                        let pivot = if locked & 1 << axis == 0 { middle[axis] } else { 0 };
                        let from_pivot = 2 * i128::from(point[axis].units()) - pivot;
                        new[axis] = Num::from_ratio(
                            pivot * i128::from(SCALE) + i128::from(factors[axis].units()) * from_pivot,
                            2 * i128::from(SCALE),
                        )?;
                    }
                    Some(new)
                })
            }
            Edit::Place { point, at } => {
                let selected = self.selected(&Selection { points: vec![*point], ..Selection::default() })?;
                self.transform(&selected, |_, locked, _| {
                    Some(std::array::from_fn(|axis| if locked & 1 << axis == 0 { at[axis] } else { Num::ZERO }))
                })
            }
            Edit::PullOut { faces, by } => self.pull_out(faces, *by, true),
            Edit::PushOut { faces, by } => self.pull_out(faces, Pull::Along(*by), false),
            Edit::AddLoop { edge, at } => self.add_loop(*edge, *at),
            Edit::Mirror { axis, on: true } => self.keep_mirror(*axis),
            Edit::Mirror { axis, on: false } => {
                let mut cage = self.clone();
                cage.mirrors.retain(|mirror| mirror.axis != *axis);
                Ok(cage)
            }
            Edit::Resize { body, to } => self.resize(*body, *to),
        }
    }

    /// The positions of everything selected.
    fn selected(&self, select: &Selection) -> Result<BTreeSet<usize>, Refusal> {
        let point = |id: u32| self.point_index(id).ok_or_else(|| Refusal::edit(format!("The cage has no point {id}.")));
        let mut selected = BTreeSet::new();
        for &id in &select.points {
            selected.insert(point(id)?);
        }
        for &[a, b] in &select.edges {
            let (i, j) = (point(a)? as u32, point(b)? as u32);
            let joined = self.faces.iter().any(|face| {
                (0..4).any(|k| {
                    let ends = (face[k], face[(k + 1) % 4]);
                    ends == (i, j) || ends == (j, i)
                })
            });
            if !joined {
                return Err(Refusal::edit(format!("Points {a} and {b} have no edge between them.")));
            }
            selected.extend([i as usize, j as usize]);
        }
        for &id in &select.faces {
            let face = self.face_position(id)?;
            selected.extend(self.faces[face].map(|corner| corner as usize));
        }
        if selected.is_empty() {
            return Err(Refusal::edit("Nothing is selected."));
        }
        Ok(selected)
    }

    pub(crate) fn face_position(&self, id: u32) -> Result<usize, Refusal> {
        self.face_index(id).ok_or_else(|| Refusal::edit(format!("The cage has no face {id}.")))
    }

    /// Moves the selected points and their mirror images. `motion` gets one point of each
    /// set of images, the axes it must not move across and the axes it may turn about, as
    /// bits.
    fn transform(
        &self,
        selected: &BTreeSet<usize>,
        motion: impl Fn(Point, u8, u8) -> Option<Point>,
    ) -> Result<Cage, Refusal> {
        let group = self.mirror_group();
        let mut cage = self.clone();
        let mut done = vec![false; self.points.len()];
        for &point in selected {
            if done[point] {
                continue;
            }
            let (locked, turnable) = group
                .iter()
                .filter(|(_, image)| selected.contains(&(image[point] as usize)))
                .fold((0, 7), |(locked, turnable), &(flips, _)| (locked | flips, turnable & turns_kept(flips)));
            let new = motion(self.points[point], locked, turnable).ok_or_else(Refusal::out_of_range)?;
            for (flips, image) in &group {
                let other = image[point] as usize;
                cage.points[other] = reflect(*flips, new);
                done[other] = true;
            }
        }
        Cage::checked(cage)
    }

    /// Twice the middle of the selection's box, in units, or twice the point given.
    fn doubled_middle(&self, selected: &BTreeSet<usize>, about: Option<Point>) -> [i128; 3] {
        std::array::from_fn(|axis| {
            if let Some(about) = about {
                return 2 * i128::from(about[axis].units());
            }
            let values = selected.iter().map(|&p| self.points[p][axis].units());
            let low = values.clone().min().unwrap_or(0);
            i128::from(low) + i128::from(values.max().unwrap_or(0))
        })
    }

    fn turn(
        &self,
        selected: &BTreeSet<usize>,
        axis: [Num; 3],
        degrees: Num,
        about: Option<Point>,
    ) -> Result<Cage, Refusal> {
        let direction = axis.map(Num::to_f64);
        let length = norm(direction);
        if length == 0.0 {
            return Err(Refusal::edit("A turn needs a direction to turn about."));
        }
        let angle = degrees.to_f64().to_radians();
        let turn = direction.map(|v| v / length * angle);
        let middle = self.doubled_middle(selected, about).map(|v| v as f64 / (2.0 * SCALE as f64));
        self.transform(selected, |point, locked, turnable| {
            let (mut turn, mut middle) = (turn, middle);
            for (axis, (middle, turn)) in middle.iter_mut().zip(&mut turn).enumerate() {
                if locked & 1 << axis != 0 {
                    *middle = 0.0;
                }
                if turnable & 1 << axis == 0 {
                    *turn = 0.0;
                }
            }
            let angle = norm(turn);
            if angle == 0.0 {
                return Some(point);
            }
            let k = turn.map(|v| v / angle);
            let v: [f64; 3] = std::array::from_fn(|i| point[i].to_f64() - middle[i]);
            let dot = k[0] * v[0] + k[1] * v[1] + k[2] * v[2];
            let cross = [k[1] * v[2] - k[2] * v[1], k[2] * v[0] - k[0] * v[2], k[0] * v[1] - k[1] * v[0]];
            let (sin, cos) = angle.sin_cos();
            let mut new = point;
            for (i, value) in new.iter_mut().enumerate() {
                *value = Num::round(middle[i] + v[i] * cos + cross[i] * sin + k[i] * dot * (1.0 - cos))?;
            }
            Some(new)
        })
    }

    fn keep_mirror(&self, axis: Axis) -> Result<Cage, Refusal> {
        if self.mirrors.iter().any(|mirror| mirror.axis == axis) {
            return Ok(self.clone());
        }
        let mut at = BTreeMap::new();
        for (position, &point) in self.points.iter().enumerate() {
            if at.insert(point, position as u32).is_some() {
                return Err(Refusal::edit("Two points sit in the same place. Move them apart first."));
            }
        }
        let image: Vec<Option<u32>> =
            self.points.iter().map(|&point| at.get(&reflect(1 << axis.index(), point)).copied()).collect();
        let unmatched: Vec<u32> =
            image.iter().zip(&self.point_ids).filter_map(|(image, &id)| image.is_none().then_some(id)).collect();
        if !unmatched.is_empty() {
            return Err(Refusal::Mirror { points: unmatched });
        }
        let mut cage = self.clone();
        cage.mirrors.push(Mirror { axis, image: image.into_iter().flatten().collect() });
        cage.mirrors.sort_by_key(|mirror| mirror.axis);
        Cage::checked(cage)
    }

    /// Stretches the whole cage. The smooth body is a weighted average of the points, so it
    /// stretches by the same factors.
    fn resize(&self, body: [[f64; 2]; 3], to: [Option<Num>; 3]) -> Result<Cage, Refusal> {
        let mut cage = self.clone();
        for (axis, wanted) in to.into_iter().enumerate() {
            let Some(wanted) = wanted else { continue };
            let [low, high] = body[axis];
            if wanted <= Num::ZERO || high <= low {
                return Err(Refusal::edit("A size must be more than zero."));
            }
            // A mirrored body stays about its mirror.
            let mirrored = self.mirrors.iter().any(|m| m.axis.index() == axis);
            // Bounds read off a surface carry noise in their last places. On the grid the
            // middle of a body that is the same on both sides is zero again.
            let middle = if mirrored {
                0.0
            } else {
                Num::nearest((low + high) / 2.0).ok_or_else(Refusal::out_of_range)?.to_f64()
            };
            let factor = wanted.to_f64() / (high - low);
            for point in &mut cage.points {
                point[axis] =
                    Num::round(middle + (point[axis].to_f64() - middle) * factor).ok_or_else(Refusal::out_of_range)?;
            }
        }
        if !cage.closed_edges().is_subset(&self.closed_edges()) {
            return Err(Refusal::edit("That size is too small: points would fall together."));
        }
        Cage::checked(cage)
    }
}

/// The axes a turn can still be about when it has to look the same through the mirror that
/// negates the axes in `flips`. A turn's direction reflects as a move does, and once more
/// for each odd number of mirrors.
fn turns_kept(flips: u8) -> u8 {
    if flips.count_ones() % 2 == 1 { flips } else { !flips & 7 }
}
