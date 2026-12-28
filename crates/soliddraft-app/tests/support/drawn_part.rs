//! A part drawn and changed through the application's tools, as an agent or the command line does.
#![allow(dead_code)]

use serde_json::{Value, json};
use soliddraft_app::app_tools::AppTools;
use soliddraft_app::document::Document;
use soliddraft_app::state::AppState;
use soliddraft_assistant::Caller;
use soliddraft_assistant::tools::call_checked;

pub const TOP: &str = "Boss-Extrude1 · End cap";

pub struct Part(pub AppState);

impl Part {
    pub fn new() -> Part {
        Part(AppState::new(Document::new("Part1", soliddraft_app::startup::kernel())))
    }

    /// A block of `x` by `y` by `z` on the top plane, about the origin.
    pub fn block(x: f64, y: f64, z: f64) -> Part {
        let mut part = Part::new();
        let shape = json!({ "shape": "rectangle", "center": [0, 0, 0], "width": x, "height": y });
        part.call("sketch", json!({ "plane": "top", "shapes": [shape] }));
        part.call("extrude", json!({ "sketch": "Sketch1", "depth": z, "flip": false }));
        part
    }

    pub fn call(&mut self, name: &str, input: Value) -> Value {
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state: &mut self.0 }, name, input, &caller);
        assert!(!out.is_error, "{name}: {}", out.content);
        serde_json::from_str(&out.content).unwrap()
    }

    /// Draws `shape` on `plane`, `offset` along its normal.
    pub fn draw(&mut self, plane: &str, offset: f64, shape: Value) {
        self.call("sketch", json!({ "plane": plane, "offset": offset, "shapes": [shape] }));
    }

    /// What the tool says when it refuses.
    pub fn refused(&mut self, name: &str, input: Value) -> String {
        let caller = Caller::Mcp { client: "test".into() };
        let out = call_checked(&mut AppTools { state: &mut self.0 }, name, input, &caller);
        assert!(out.is_error, "{name}: {}", out.content);
        out.content
    }

    /// The middle of the part's bodies, each weighed by its volume.
    pub fn centre(&self) -> [f64; 3] {
        let model = self.0.doc.model();
        let masses = model.solid_bodies().into_iter().map(|b| model.kernel().mass_properties(b).unwrap());
        let (mut sum, mut volume) = (glam::DVec3::ZERO, 0.0);
        for mass in masses {
            let v = mass.volume.without_mark();
            sum += glam::DVec3::new(mass.centroid.x, mass.centroid.y, mass.centroid.z) * v;
            volume += v;
        }
        (sum / volume).to_array()
    }

    /// The upright edges of the first extrusion, by name.
    pub fn upright(&mut self, height: f64) -> Vec<Value> {
        let feature = self.call("feature", json!({ "name": "Boss-Extrude1" }));
        let edges = feature["edges"].as_array().unwrap().iter();
        edges.filter(|e| e["midpoint"][2] == json!(height / 2.0)).map(|e| e["name"].clone()).collect()
    }

    pub fn volume(&self) -> f64 {
        let model = self.0.doc.model();
        let bodies = model.solid_bodies();
        bodies.iter().map(|b| model.kernel().mass_properties(*b).unwrap().volume.without_mark()).sum()
    }

    pub fn holds(&self, what: &str, expected: f64) {
        let found = self.volume();
        assert!((found - expected).abs() < 1e-6 * expected, "{what}: {found} mm³, the formula says {expected}");
    }
}

/// An empty folder for one test's files.
pub fn folder(name: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("soliddraft-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

pub fn rectangle(x: f64, y: f64, z: f64, width: f64, height: f64) -> Value {
    json!({ "shape": "rectangle", "center": [x, y, z], "width": width, "height": height })
}
