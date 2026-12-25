//! The Pack and Go and export tools.

use crate::assembly::tools::summary;
use crate::state::AppState;
use serde_json::{Value, json};
use soliddraft_assembly::{OccurrencePath, PackRequest};
use soliddraft_scene::export::{Format, collision};
use std::path::PathBuf;

fn text<'a>(input: &'a Value, key: &str) -> Result<&'a str, String> {
    input[key].as_str().filter(|t| !t.trim().is_empty()).ok_or_else(|| format!("{key} is required"))
}

/// Runs the tools. `None` hands the call on.
pub(crate) fn run(state: &mut AppState, name: &str, input: &Value) -> Option<Result<Value, String>> {
    Some(match name {
        "assembly_pack_and_go" => (|| {
            let (into, zip) = match (input["folder"].as_str(), input["zip"].as_str()) {
                (Some(folder), None) if !folder.trim().is_empty() => (folder, false),
                (None, Some(zip)) if !zip.trim().is_empty() => (zip, true),
                _ => return Err("give folder or zip, one of them".into()),
            };
            let request = PackRequest {
                into: PathBuf::from(into),
                prefix: input["prefix"].as_str().unwrap_or_default().to_owned(),
                suffix: input["suffix"].as_str().unwrap_or_default().to_owned(),
                flatten: input["flatten"].as_bool().unwrap_or(false),
                ..PackRequest::default()
            };
            let drawings = input["drawings"].as_bool().unwrap_or(false);
            let report = super::pack(state, request, drawings, zip)?;
            Ok(json!({ "packed": report, "assembly": summary(state) }))
        })(),
        "assembly_make_drawing" => (|| {
            let mut request = super::drawing::AssemblyDrawingRequest::default();
            if let Some(t) = input["template"].as_str() {
                request.template = t.to_owned();
            }
            request.exploded = input["exploded"].as_bool();
            if let Some(name) = input["bom"].as_str() {
                request.bom = soliddraft_assembly::BomView::from_name(name)
                    .ok_or_else(|| format!("the bill is parts, top or all, not `{name}`"))?;
            }
            if let Some(list) = input["views"].as_array() {
                let views = list
                    .iter()
                    .map(|v| {
                        let name = v.as_str().unwrap_or_default();
                        soliddraft_kernel_api::drawing::StandardView::from_name(name)
                            .ok_or_else(|| format!("{name} is not a standard view"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                request.views = Some(views);
            }
            let said = super::drawing::make_drawing(state, &request)?;
            let d = state.drawing.session.as_ref().ok_or("no drawing")?;
            Ok(json!({ "done": said, "drawing": &d.doc.drawing }))
        })(),
        "assembly_export_step" => (|| {
            let path = PathBuf::from(text(input, "path")?);
            if !crate::step_assembly::is_step(&path) {
                return Err("the path must end in .step or .stp".into());
            }
            let written = crate::step_assembly::export(state, &path)?;
            Ok(json!({
                "done": crate::step_assembly::exported(&written),
                "parts": written.parts,
                "occurrences": written.occurrences,
                "problems": written.notes.iter().map(|(name, why)| format!("{name}: {why}")).collect::<Vec<_>>(),
                "assembly": summary(state),
            }))
        })(),
        "assembly_robot" => (|| Ok(json!({ "robot": super::robot::model(state)?, "assembly": summary(state) })))(),
        "assembly_set_collision" => (|| {
            let part = text(input, "part")?.parse::<OccurrencePath>().map_err(|e| e.to_string())?;
            let shape = collision::choice(text(input, "shape")?)?;
            let s = state.assembly.session.as_mut().ok_or("no assembly is open")?;
            s.doc.set_collision_shape(&part, shape).map_err(|e| e.to_string())?;
            Ok(json!({ "assembly": summary(state) }))
        })(),
        "assembly_export_urdf" | "assembly_export_mjcf" | "assembly_export_sdf" | "assembly_export_usd" => (|| {
            let path = PathBuf::from(text(input, "path")?);
            let want = match name {
                "assembly_export_urdf" => Format::Urdf,
                "assembly_export_mjcf" => Format::Mjcf,
                "assembly_export_sdf" => Format::Sdf,
                _ => Format::Usd,
            };
            if Format::of_path(&path) != Some(want) {
                return Err(format!("the path must end in .{}", want.extension()));
            }
            let (articulation, files) = super::robot::write(state, &path)?;
            Ok(json!({ "exported": articulation, "files": files, "assembly": summary(state) }))
        })(),
        "assembly_export_glb" => (|| {
            let path = PathBuf::from(text(input, "path")?);
            let (made, said) = super::export_glb(state, &path)?;
            Ok(json!({
                "done": said,
                "file": path,
                "parts": made.parts,
                "seconds": made.length,
                "camera": made.camera,
                "problems": made.notes,
                "assembly": summary(state),
            }))
        })(),
        _ => return None,
    })
}
