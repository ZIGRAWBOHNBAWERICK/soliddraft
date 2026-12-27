//! The cages a form starts from.
//!
//! Sizes are of the cage. The smooth body lies inside it, so a tool that has the body's
//! surface sets the body's size afterwards with [`Edit::Resize`](crate::Edit::Resize).

use std::collections::BTreeMap;

use crate::cage::{Cage, MAX_FACES, Point, Refusal};
use crate::number::Num;

/// The `index`th of `parts` equal steps across `size`, centred on zero.
fn across(size: Num, index: u32, parts: u32) -> Result<Num, Refusal> {
    let numerator = i128::from(size.units()) * (2 * i128::from(index) - i128::from(parts));
    Num::from_ratio(numerator, 2 * i128::from(parts)).ok_or_else(Refusal::out_of_range)
}

fn sizes_above_zero(sizes: &[Num]) -> Result<(), Refusal> {
    if sizes.iter().any(|&size| size <= Num::ZERO) {
        return Err(Refusal::edit("A size must be more than zero."));
    }
    Ok(())
}

impl Cage {
    fn new_body(points: Vec<Point>, faces: Vec<[u32; 4]>) -> Result<Cage, Refusal> {
        let (count, sides) = (points.len() as u32, faces.len() as u32);
        let cage = Cage::checked(Cage {
            points,
            point_ids: (1..=count).collect(),
            faces,
            face_ids: (1..=sides).collect(),
            next_id: count.max(sides) + 1,
            mirrors: Vec::new(),
            split_from: Vec::new(),
        })?;
        // A size under the grid rounds to nothing, whatever it was before.
        if !cage.closed_edges().is_empty() {
            return Err(Refusal::edit("A size is too small: points would fall together."));
        }
        Ok(cage)
    }

    /// A box centred on the origin, with `divisions` faces along x, y and z.
    pub fn box_cage(size: [Num; 3], divisions: [u32; 3]) -> Result<Cage, Refusal> {
        sizes_above_zero(&size)?;
        if divisions.contains(&0) {
            return Err(Refusal::edit("A box needs at least one face along each side."));
        }
        let sides = (0..3).try_fold(0usize, |sum, a| {
            (divisions[a] as usize).checked_mul(divisions[(a + 1) % 3] as usize)?.checked_mul(2)?.checked_add(sum)
        });
        if sides.is_none_or(|sides| sides > MAX_FACES) {
            return Err(Refusal::too_large());
        }
        let mut points = Vec::new();
        let mut at = BTreeMap::new();
        let mut faces = Vec::new();
        for (normal, &steps) in divisions.iter().enumerate() {
            let (u, v) = ((normal + 1) % 3, (normal + 2) % 3);
            for high in [false, true] {
                for i in 0..divisions[u] {
                    for j in 0..divisions[v] {
                        let mut corners = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)];
                        if !high {
                            corners.reverse();
                        }
                        let mut face = [0; 4];
                        for (slot, (i, j)) in face.iter_mut().zip(corners) {
                            let mut index = [0; 3];
                            index[normal] = if high { steps } else { 0 };
                            index[u] = i;
                            index[v] = j;
                            *slot = match at.get(&index) {
                                Some(&point) => point,
                                None => {
                                    let mut point = [Num::ZERO; 3];
                                    for (a, value) in point.iter_mut().enumerate() {
                                        *value = across(size[a], index[a], divisions[a])?;
                                    }
                                    points.push(point);
                                    at.insert(index, points.len() as u32 - 1);
                                    points.len() as u32 - 1
                                }
                            };
                        }
                        faces.push(face);
                    }
                }
            }
        }
        Cage::new_body(points, faces)
    }

    /// A ring about the z axis, centred on the origin. `diameter` is measured through the
    /// middle of its section, which is `width` across and `height` high. `around` is the
    /// number of steps round the ring and `section` the faces across the width and height.
    pub fn ring(diameter: Num, width: Num, height: Num, around: u32, section: [u32; 2]) -> Result<Cage, Refusal> {
        sizes_above_zero(&[diameter, width, height])?;
        if diameter <= width {
            return Err(Refusal::edit("A ring's width must be less than its diameter."));
        }
        if around < 3 || section.contains(&0) {
            return Err(Refusal::edit("A ring needs at least three steps around."));
        }
        let [wide, high] = section;
        let rim = wide
            .checked_add(high)
            .and_then(|sum| sum.checked_mul(2))
            .filter(|&rim| (rim as usize).checked_mul(around as usize).is_some_and(|sides| sides <= MAX_FACES))
            .ok_or_else(Refusal::too_large)?;
        // The section's points as (out from the middle, up), counter-clockwise.
        let mut profile = Vec::with_capacity(rim as usize);
        for i in 0..wide {
            profile.push((across(width, i, wide)?, across(height, 0, high)?));
        }
        for i in 0..high {
            profile.push((across(width, wide, wide)?, across(height, i, high)?));
        }
        for i in 0..wide {
            profile.push((across(width, wide - i, wide)?, across(height, high, high)?));
        }
        for i in 0..high {
            profile.push((across(width, 0, wide)?, across(height, high - i, high)?));
        }
        let middle = diameter.to_f64() / 2.0;
        let mut points = Vec::with_capacity((around * rim) as usize);
        for step in 0..around {
            let (cos, sin) = direction(step, around);
            for &(out, up) in &profile {
                let radius = middle + out.to_f64();
                let x = Num::round(radius * cos).ok_or_else(Refusal::out_of_range)?;
                let y = Num::round(radius * sin).ok_or_else(Refusal::out_of_range)?;
                points.push([x, y, up]);
            }
        }
        let mut faces = Vec::with_capacity(points.len());
        for step in 0..around {
            let on = (step + 1) % around;
            for i in 0..rim {
                let up = (i + 1) % rim;
                faces.push([step * rim + i, on * rim + i, on * rim + up, step * rim + up]);
            }
        }
        Cage::new_body(points, faces)
    }
}

/// The cosine and sine of `step / of` of a turn, worked from the first quarter so that
/// steps mirrored across x or y give mirrored values to the last bit.
fn direction(step: u32, of: u32) -> (f64, f64) {
    let (half, below) = (step.min(of - step), 2 * step > of);
    let (from_axis, behind) = ((2 * half).min(of.abs_diff(2 * half)), 4 * u64::from(half) > u64::from(of));
    let (sin, cos) = (std::f64::consts::PI * f64::from(from_axis) / f64::from(of)).sin_cos();
    (if behind { -cos } else { cos }, if below { -sin } else { sin })
}
