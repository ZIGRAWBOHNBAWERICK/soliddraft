//! What the viewer shows of a material: a texture by its average colour, or value.

use std::collections::HashMap;

use crate::{Channel, Material, Scene, Slot, Texture, srgb};

/// The mean of an image: its colour in linear light, and each channel as stored.
#[derive(Clone, Copy)]
struct Mean {
    linear: [f64; 3],
    raw: [f64; 4],
}

/// An sRGB channel in linear light.
pub(crate) fn linear(c: f64) -> f64 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// The mean of a PNG or JPEG; `None` for another type or a damaged one.
fn mean(data: &[u8]) -> Option<Mean> {
    let image = image::load_from_memory(data).ok()?.into_rgba8();
    let table: [f64; 256] = std::array::from_fn(|i| linear(i as f64 / 255.0));
    let (mut sum_linear, mut sum_raw) = ([0.0; 3], [0.0; 4]);
    for pixel in image.pixels() {
        for (sum, v) in sum_raw.iter_mut().zip(pixel.0) {
            *sum += f64::from(v) / 255.0;
        }
        for (sum, v) in sum_linear.iter_mut().zip(pixel.0) {
            *sum += table[usize::from(v)];
        }
    }
    let count = f64::from(image.width()) * f64::from(image.height());
    (count > 0.0).then(|| Mean { linear: sum_linear.map(|v| v / count), raw: sum_raw.map(|v| v / count) })
}

/// Every material with each texture that can be read folded into its factor.
pub(crate) fn shown(scene: &Scene) -> Vec<Material> {
    let mut means: HashMap<u32, Option<Mean>> = HashMap::new();
    scene
        .materials
        .iter()
        .map(|m| {
            let mut out = m.clone();
            for t in &m.textures {
                let found = *means
                    .entry(t.image)
                    .or_insert_with(|| scene.images.get(t.image as usize).and_then(|i| mean(&i.data)));
                if let Some(found) = found {
                    fold(&mut out, t, &found);
                }
            }
            out
        })
        .collect()
}

fn fold(m: &mut Material, t: &Texture, mean: &Mean) {
    let one = mean.raw[match t.channel {
        Some(Channel::G) => 1,
        Some(Channel::B) => 2,
        Some(Channel::A) => 3,
        _ => 0,
    }];
    let colour = |c: &mut f64, k: usize| *c = srgb(linear(*c) * mean.linear[k]);
    match t.slot {
        Slot::BaseColor => (0..3).for_each(|k| colour(&mut m.base_color[k], k)),
        Slot::Emissive => (0..3).for_each(|k| colour(&mut m.emissive[k], k)),
        Slot::Metallic => m.metallic *= one,
        Slot::Roughness => m.roughness *= one,
        // Opacity is the constant factor: a map's average is not how a cut-out or a
        // decal looks.
        Slot::Opacity | Slot::Normal | Slot::Occlusion => {}
    }
}
