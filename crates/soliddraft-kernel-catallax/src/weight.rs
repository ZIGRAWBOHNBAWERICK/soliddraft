//! What a solid weighs, by its real faces. Every kind of solid is weighed the same way: Catallax
//! integrates over each face and its edges and states how far off each number may be.

use catallax_measure::weigh::{Measured, Weight};
use catallax_numbers::Refusal;
use soliddraft_kernel_api::*;

/// The refusal of a body that encloses nothing by what it is.
pub(crate) const NOT_SOLID: &str = "measure.not-solid";

fn point(at: &[Measured; 3]) -> Vec3 {
    Vec3::from(at.each_ref().map(|along| along.value))
}

/// The area and the centre of each face, in the order the solid was weighed in.
pub(crate) fn faces(weight: &Weight) -> impl Iterator<Item = (f64, Vec3)> {
    weight.faces.iter().map(|face| (face.area.value, point(&face.centroid)))
}

/// The mass properties of the solids together, at unit density. The numbers of a body that holds
/// only within a tolerance are estimates, and say how far off they may be.
pub(crate) fn total(parts: &[Weight], estimate: bool) -> MassProperties {
    let volume: f64 = parts.iter().map(|part| part.volume.value).sum();
    let centroid = parts
        .iter()
        .fold(Vec3::ZERO, |sum, part| sum + (point(&part.centroid) - point(&parts[0].centroid)) * part.volume.value)
        * (1.0 / volume)
        + point(&parts[0].centroid);
    let mut inertia = [[0.0; 3]; 3];
    for part in parts {
        // Each solid's own inertia, moved from its centre of mass to the one of them all.
        let by = point(&part.centroid) - centroid;
        let along = [by.x, by.y, by.z];
        for (i, row) in inertia.iter_mut().enumerate() {
            for (j, entry) in row.iter_mut().enumerate() {
                let far = if i == j { by.dot(by) } else { 0.0 };
                *entry += part.inertia[i][j].value + part.volume.value * (far - along[i] * along[j]);
            }
        }
    }
    let error: f64 = parts.iter().map(|part| part.volume.error).sum();
    let estimate = estimate.then(|| MassEstimate { volume_error: Some(error / volume) });
    MassProperties {
        volume: Amount::new(volume, estimate),
        area: parts.iter().map(|part| part.area.value).sum(),
        centroid,
        inertia: Some(inertia),
    }
}

/// Whether the body itself is why it has no weight, so that asking again changes nothing.
pub(crate) fn lasting(refusal: &Refusal) -> bool {
    refusal.code.starts_with("measure.")
}

/// Why a body has no weight, in the user's words. `unsure` is the face of its file that nothing
/// says for sure which side of is material.
pub(crate) fn refused(refusal: Refusal, unsure: Option<&str>) -> KernelError {
    match refusal.code {
        "measure.open-boundary" => KernelError::cannot(
            "The faces of this body do not close and it has no weight",
            "check the body for a missing face",
        ),
        "measure.no-volume" => KernelError::cannot("This body encloses no volume", "it has no weight to give"),
        NOT_SOLID => {
            KernelError::cannot("A surface body encloses no volume and has no weight", "thicken it into a solid first")
        }
        "measure.side-not-sure" => {
            let face = unsure.map_or_else(|| "one of its faces".to_owned(), |face| format!("face {face}"));
            KernelError::cannot(
                format!("The file does not say for sure on which side of {face} the material of this body is"),
                "mark that face and ask for the part to be exported again",
            )
        }
        code if code.starts_with("measure.") => {
            KernelError::cannot("This body could not be weighed", "export it as STEP and open that file to weigh it")
        }
        _ => crate::query_error("mass_properties", refusal),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A box from `low` to `high`, as Catallax weighs one.
    fn block(low: [f64; 3], high: [f64; 3]) -> Weight {
        let exactly = |value| Measured { value, error: 0.0 };
        let size: [f64; 3] = std::array::from_fn(|k| high[k] - low[k]);
        let volume: f64 = size.iter().product();
        let inertia = std::array::from_fn(|i| {
            std::array::from_fn(|j| {
                let (a, b) = (size[(i + 1) % 3], size[(i + 2) % 3]);
                exactly(if i == j { volume * (a * a + b * b) / 12.0 } else { 0.0 })
            })
        });
        Weight {
            volume: Measured { value: volume, error: 0.01 * volume },
            area: exactly(2.0 * (size[0] * size[1] + size[1] * size[2] + size[2] * size[0])),
            centroid: std::array::from_fn(|k| exactly((low[k] + high[k]) / 2.0)),
            inertia,
            faces: Vec::new(),
        }
    }

    /// Two halves of a box weigh what the box does, wherever it stands.
    #[test]
    fn the_pieces_of_a_body_weigh_what_the_whole_does() {
        for far in [0.0, 1e6] {
            let whole = total(&[block([far, 0.0, 0.0], [far + 4.0, 2.0, 3.0])], true);
            let halves =
                [block([far, 0.0, 0.0], [far + 1.0, 2.0, 3.0]), block([far + 1.0, 0.0, 0.0], [far + 4.0, 2.0, 3.0])];
            let halves = total(&halves, true);
            assert!((halves.volume - whole.volume).abs() < 1e-9);
            assert!((halves.estimate().unwrap().volume_error.unwrap() - 0.01).abs() < 1e-12);
            assert!(halves.centroid.distance(whole.centroid) < 1e-9, "{halves:?} {whole:?}");
            for (one, other) in halves.inertia.unwrap().iter().flatten().zip(whole.inertia.unwrap().iter().flatten()) {
                assert!((one - other).abs() < 1e-9, "{halves:?} {whole:?}");
            }
        }
        assert!(total(&[block([0.0; 3], [1.0; 3])], false).estimate().is_none());
    }
}
