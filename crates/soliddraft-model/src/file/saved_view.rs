//! Named 3D PMI views stored with a native part.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use soliddraft_kernel_api::pmi::StepCamera;

use super::FileError;

pub(super) const ENTRY: &str = "saved-views.json";

/// A named camera pose and the exact set of PMI items shown in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedView {
    /// The user-facing name of the view.
    pub name: String,
    /// The camera to restore when activating the view.
    pub camera: SavedCamera,
    /// Native PMI item IDs, not positions in the item list or STEP entity numbers.
    /// A missing item keeps its ID here so the reference is never rebound by position.
    pub visible_pmi_ids: BTreeSet<String>,
}

/// Orbit camera data, independent of the viewport and its transient state.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedCamera {
    /// Orbit centre in model coordinates, in millimetres.
    pub target: [f32; 3],
    /// Distance from the orbit centre in millimetres.
    pub distance: f32,
    /// Azimuth in radians from +X towards +Y.
    pub yaw: f32,
    /// Elevation in radians above the XY plane.
    pub pitch: f32,
    /// Vertical field of view in radians.
    pub fov_y: f32,
    /// Orthographic rather than perspective projection.
    pub orthographic: bool,
}

impl SavedCamera {
    /// The camera as a STEP file states one: the eye, the direction of view, the up
    /// direction, the distance to the view plane through the orbit centre and a square
    /// window on that plane as tall as the view.
    pub fn to_step(&self) -> StepCamera {
        let (yaw, pitch) = (f64::from(self.yaw), f64::from(self.pitch));
        let distance = f64::from(self.distance);
        let target = self.target.map(f64::from);
        // From the orbit centre towards the eye.
        let out = [pitch.cos() * yaw.cos(), pitch.cos() * yaw.sin(), pitch.sin()];
        let side = 2.0 * distance * (f64::from(self.fov_y) / 2.0).tan();
        StepCamera {
            eye: [0, 1, 2].map(|i| target[i] + out[i] * distance),
            direction: out.map(|along| -along),
            up: [-pitch.sin() * yaw.cos(), -pitch.sin() * yaw.sin(), pitch.cos()],
            distance,
            window: [side, side],
            perspective: !self.orthographic,
        }
    }

    /// The orbit camera for a camera a STEP file states. The orbit camera keeps the
    /// horizon level, so a view rolled about its line of sight comes back level. The
    /// field of view is the one that shows the window's height at the view plane.
    /// `None` when the file's camera has no direction, distance or window height.
    pub fn from_step(camera: &StepCamera) -> Option<SavedCamera> {
        let length = camera.direction.iter().map(|along| along * along).sum::<f64>().sqrt();
        let (distance, height) = (camera.distance, camera.window[1]);
        let usable = |value: f64| value.is_finite() && value > 0.0;
        if !usable(length) || !usable(distance) || !usable(height) || !camera.eye.iter().all(|at| at.is_finite()) {
            return None;
        }
        let direction = camera.direction.map(|along| along / length);
        let pitch = (-direction[2]).clamp(-1.0, 1.0).asin();
        // Both the direction of view and the up direction turn with the yaw. Looking
        // level, only the direction says which way; looking straight down or up, only
        // the up direction does. The one that leans further from the vertical is read.
        let up_length = camera.up.iter().map(|along| along * along).sum::<f64>().sqrt();
        let level = direction[0].hypot(direction[1]);
        let yaw = if usable(up_length) && camera.up[0].hypot(camera.up[1]) / up_length > level {
            let sign = pitch.signum();
            (-camera.up[1] * sign).atan2(-camera.up[0] * sign)
        } else {
            (-direction[1]).atan2(-direction[0])
        };
        let saved = SavedCamera {
            target: [0, 1, 2].map(|i| (camera.eye[i] + direction[i] * distance) as f32),
            distance: distance as f32,
            yaw: yaw as f32,
            pitch: pitch as f32,
            fov_y: (2.0 * (height / (2.0 * distance)).atan()) as f32,
            orthographic: !camera.perspective,
        };
        let SavedCamera { target, distance, yaw, pitch, fov_y, .. } = saved;
        target.into_iter().chain([distance, yaw, pitch, fov_y]).all(f32::is_finite).then_some(saved)
    }
}

pub(super) fn encode(views: &[SavedView]) -> Result<Vec<u8>, FileError> {
    for view in views {
        let SavedCamera { target, distance, yaw, pitch, fov_y, .. } = view.camera;
        if !target.into_iter().chain([distance, yaw, pitch, fov_y]).all(f32::is_finite) {
            return Err(FileError::Invalid(format!("saved view {:?} has non-finite camera data", view.name)));
        }
    }
    let mut bytes = serde_json::to_vec_pretty(views)?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_camera_goes_into_a_step_file_and_comes_back() {
        let top = SavedCamera {
            target: [30.0, 25.0, 7.5],
            distance: 120.0,
            yaw: -std::f32::consts::FRAC_PI_2,
            pitch: std::f32::consts::FRAC_PI_2,
            fov_y: 0.6632251,
            orthographic: true,
        };
        let close = SavedCamera { distance: 95.0, yaw: -0.9, pitch: 0.62, orthographic: false, ..top };
        for camera in [top, close] {
            let step = camera.to_step();
            // The up direction is square to the direction of view, and both have length one.
            let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
            assert!(dot(step.direction, step.up).abs() < 1e-12);
            assert!((dot(step.direction, step.direction) - 1.0).abs() < 1e-12);
            assert!((dot(step.up, step.up) - 1.0).abs() < 1e-12);
            assert_eq!(step.perspective, !camera.orthographic);
            let back = SavedCamera::from_step(&step).unwrap();
            for (now, then) in [
                (back.distance, camera.distance),
                (back.yaw, camera.yaw),
                (back.pitch, camera.pitch),
                (back.fov_y, camera.fov_y),
            ] {
                assert!((now - then).abs() < 1e-5, "{now} is not {then}");
            }
            for (now, then) in back.target.iter().zip(camera.target) {
                assert!((now - then).abs() < 1e-4, "{now} is not {then}");
            }
            assert_eq!(back.orthographic, camera.orthographic);
        }
        // The top view looks straight down, with the part's +Y up the screen.
        let step = top.to_step();
        assert!((step.direction[2] + 1.0).abs() < 1e-12 && (step.up[1] - 1.0).abs() < 1e-6, "{step:?}");
        // A camera with no direction or no window is not a view.
        assert_eq!(SavedCamera::from_step(&StepCamera { direction: [0.0; 3], ..step }), None);
        assert_eq!(SavedCamera::from_step(&StepCamera { window: [10.0, 0.0], ..step }), None);
    }
    use crate::pmi::PartPmi;
    use crate::{Command, Document};
    use soliddraft_kernel_api::Vec3;
    use soliddraft_kernel_api::pmi::{PmiItem, PmiKind};
    use soliddraft_kernel_catallax::CatallaxKernel;
    use std::path::Path;
    use std::sync::Arc;

    fn put_datum(doc: &mut Document, id: &str, letter: &str, normal: Vec3) {
        let topology = doc.kernel().topology(doc.body().unwrap()).unwrap();
        let face = topology.faces.iter().find(|face| face.normal.is_some_and(|n| n.dot(normal) > 0.999)).unwrap();
        let kind = PmiKind::Datum { letter: letter.into(), feature: doc.pmi_feature(&[face.id]).unwrap() };
        doc.execute(Command::PutPmiItem { item: Box::new(PmiItem { id: id.into(), kind }), replaces: None }).unwrap();
    }

    #[test]
    fn native_saved_views_reopen_in_order_and_keep_item_ids() {
        let kernel = Arc::new(CatallaxKernel::new());
        let old = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ci/fixtures/universal-joint/block.dwprt");
        let mut doc = Document::open(old, kernel.clone()).unwrap();
        assert!(doc.saved_views().is_empty());

        put_datum(&mut doc, "Bottom datum", "A", -Vec3::Z);
        put_datum(&mut doc, "Side datum", "B", Vec3::X);
        let part_pmi: PartPmi = doc.pmi().clone();
        let revision = doc.semantic_hash();
        let geometry = doc.geometry_hash();
        let underside = SavedView {
            name: "Underside".into(),
            camera: SavedCamera {
                target: [0.0, 0.0, 3.0],
                distance: 55.0,
                yaw: 0.0,
                pitch: -std::f32::consts::FRAC_PI_2,
                fov_y: 0.8,
                orthographic: true,
            },
            visible_pmi_ids: ["Bottom datum".into()].into(),
        };
        let oblique = SavedView {
            name: "Oblique".into(),
            camera: SavedCamera {
                target: [1.0, 2.0, 3.0],
                distance: 83.0,
                yaw: 0.7,
                pitch: 0.4,
                fov_y: 0.9,
                orthographic: false,
            },
            visible_pmi_ids: ["Bottom datum".into(), "Side datum".into()].into(),
        };
        doc.saved_views_mut().extend([underside.clone(), oblique.clone()]);
        let path = std::env::temp_dir().join(format!("soliddraft-saved-views-{}.dwprt", std::process::id()));
        doc.save(&path).unwrap();
        let mut doc = Document::open(&path, kernel.clone()).unwrap();
        assert_eq!(doc.saved_views(), &[underside.clone(), oblique.clone()]);
        assert_eq!(doc.pmi(), &part_pmi);
        assert_eq!(doc.semantic_hash(), revision);
        assert_eq!(doc.geometry_hash(), geometry);

        doc.saved_views_mut().swap(0, 1);
        let (_, snapshot) = doc.fork().snapshot().encode().unwrap();
        let mut doc = Document::from_bytes(&snapshot, kernel.clone()).unwrap();
        assert_eq!(doc.saved_views(), &[oblique.clone(), underside]);
        doc.saved_views_mut().remove(1);
        doc.execute(Command::RemovePmiItem { id: "Bottom datum".into() }).unwrap();
        doc.save(&path).unwrap();
        let reopened = Document::open(&path, kernel).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!(reopened.saved_views(), &[oblique]);
        assert_eq!(reopened.pmi().items, part_pmi.items[1..]);
    }
}
