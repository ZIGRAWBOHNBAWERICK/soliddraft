//! `export_render`, as scripts and MCP clients call it: the file is written before the
//! answer.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::{Kind, Shot, View};
use crate::state::AppState;

/// Runs the tools. `None` hands the call on.
pub(crate) fn run(state: &mut AppState, name: &str, input: &Value) -> Option<Result<Value, String>> {
    (name == "export_render").then(|| export(state, input))
}

fn export(state: &mut AppState, input: &Value) -> Result<Value, String> {
    let path = input["path"].as_str().filter(|p| !p.trim().is_empty()).ok_or("path is required")?;
    let path = PathBuf::from(path);
    let shot = shot(input)?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        use super::FPS;
        let made = super::export(state, &shot, &path).map_err(|e| crate::geometry_message::for_user(&e))?;
        let mut answer = json!({
            "file": made.path,
            "width": shot.size[0],
            "height": shot.size[1],
            "pictures": made.pictures,
        });
        if shot.kind != Kind::Picture {
            answer["seconds"] = json!(made.pictures as f64 / f64::from(FPS));
        }
        Ok(answer)
    }
    #[cfg(target_arch = "wasm32")]
    {
        super::begin(state, &shot, path)?;
        Ok(json!({ "started": true }))
    }
}

fn shot(input: &Value) -> Result<Shot, String> {
    let kind = match input["kind"].as_str() {
        None | Some("picture") => Kind::Picture,
        Some("turntable") => Kind::Turntable,
        Some("clip") => Kind::Clip,
        Some(other) => return Err(format!("kind is picture, turntable or clip, not `{other}`")),
    };
    let mut shot = Shot { kind, ..Shot::default() };
    for (side, key) in shot.size.iter_mut().zip(["width", "height"]) {
        if !input[key].is_null() {
            *side = input[key].as_u64().and_then(|n| u32::try_from(n).ok()).ok_or(format!("{key} is in pixels"))?;
        }
    }
    if let Some(seconds) = input["seconds"].as_f64() {
        shot.seconds = seconds;
    }
    shot.time = input["time"].as_f64();
    let camera = &input["camera"];
    if !camera.is_null() {
        let value = |v: &Value, what: &str| v.as_f64().ok_or_else(|| format!("camera.{what} is a number"));
        let target = camera["target"].as_array().filter(|t| t.len() == 3).ok_or("camera.target is [x, y, z]")?;
        shot.view = Some(View {
            target: [value(&target[0], "target")?, value(&target[1], "target")?, value(&target[2], "target")?],
            distance: value(&camera["distance"], "distance")?,
            yaw: value(&camera["yaw"], "yaw")?,
            pitch: value(&camera["pitch"], "pitch")?,
            orthographic: camera["orthographic"].as_bool().unwrap_or(false),
        });
    }
    shot.fit = input["fit"].as_bool().unwrap_or(shot.view.is_none());
    Ok(shot)
}
