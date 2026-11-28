//! Saved views of the part's manufacturing information: a named camera and the items it
//! shows. A view names its items by their own names. An item the part no longer has stays
//! named in the view and shows nothing: it is never given to another item.

use std::collections::BTreeSet;

use glam::Vec3;
use serde_json::{Value, json};
use soliddraft_model::file::saved_view::{SavedCamera, SavedView};

use crate::state::AppState;
use crate::viewport::camera::Camera;

/// The camera as a saved view keeps it.
pub fn capture(camera: &Camera) -> SavedCamera {
    SavedCamera {
        target: camera.target.to_array(),
        distance: camera.distance,
        yaw: camera.yaw,
        pitch: camera.pitch,
        fov_y: camera.fov_y,
        orthographic: camera.orthographic,
    }
}

/// Puts the camera where a saved view keeps it, at once.
pub fn restore(camera: &mut Camera, saved: &SavedCamera) {
    camera.set_pose("Saved view", Vec3::from_array(saved.target), saved.distance, saved.yaw, saved.pitch);
    camera.fov_y = saved.fov_y;
    camera.orthographic = saved.orthographic;
}

/// Every item the part lists, by name, in its order.
pub fn listed(state: &AppState) -> Vec<String> {
    state.doc.model().pmi_rows().into_iter().map(|row| row.item.id).collect()
}

/// The items a view names that the part does not have.
pub fn missing(view: &SavedView, listed: &[String]) -> Vec<String> {
    view.visible_pmi_ids.iter().filter(|id| !listed.contains(id)).cloned().collect()
}

pub(crate) fn visible(state: &AppState, item: &str) -> bool {
    let view =
        state.pmi.active_view.as_ref().and_then(|name| state.doc.saved_views().iter().find(|view| &view.name == name));
    view.map_or_else(|| !state.pmi.hidden.contains(item), |view| view.visible_pmi_ids.contains(item))
}

pub(crate) fn hidden<'a>(state: &AppState, items: impl Iterator<Item = &'a str>) -> BTreeSet<String> {
    items.filter(|id| !visible(state, id)).map(str::to_owned).collect()
}

fn activate(state: &mut AppState, name: String, camera: &SavedCamera) {
    restore(&mut state.viewport.camera, camera);
    state.pmi.hidden.clear();
    state.pmi.overlay = true;
    state.pmi.active_view = Some(name);
}

/// Saves the viewport as it is under `name`: its camera and the items in view, or
/// `items` when given. A view of that name is replaced.
pub fn save(state: &mut AppState, name: &str, items: Option<BTreeSet<String>>) -> Result<(), String> {
    save_at(state, name, items, None)
}

fn save_at(
    state: &mut AppState,
    name: &str,
    items: Option<BTreeSet<String>>,
    camera: Option<SavedCamera>,
) -> Result<(), String> {
    state.pmi.use_part(state.doc.instance());
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the view a name.".into());
    }
    let listed = listed(state);
    let visible_pmi_ids = match items {
        Some(items) => {
            if let Some(unknown) = items.iter().find(|id| !listed.contains(id)) {
                return Err(format!("The part has no item named `{unknown}`."));
            }
            items
        }
        None => listed.into_iter().filter(|id| visible(state, id)).collect(),
    };
    let camera = camera.unwrap_or_else(|| capture(&state.viewport.camera));
    activate(state, name.to_owned(), &camera);
    let view = SavedView { name: name.to_owned(), camera: capture(&state.viewport.camera), visible_pmi_ids };
    let mut views = state.doc.saved_views().to_vec();
    match views.iter_mut().find(|old| old.name == name) {
        Some(old) => *old = view,
        None => views.push(view),
    }
    state.doc.set_saved_views(views);
    Ok(())
}

/// Shows a saved view: the camera goes where the view keeps it, and the viewport shows
/// the view's items and no others. Returns the items the view names that the part does
/// not have.
pub fn show(state: &mut AppState, name: &str) -> Result<Vec<String>, String> {
    state.pmi.use_part(state.doc.instance());
    let view = state
        .doc
        .saved_views()
        .iter()
        .find(|view| view.name == name)
        .cloned()
        .ok_or_else(|| format!("The part has no view named `{name}`."))?;
    let listed = listed(state);
    let missing = missing(&view, &listed);
    activate(state, view.name, &view.camera);
    Ok(missing)
}

/// Removes a saved view.
pub fn remove(state: &mut AppState, name: &str) -> Result<(), String> {
    state.pmi.use_part(state.doc.instance());
    let mut views = state.doc.saved_views().to_vec();
    let before = views.len();
    views.retain(|view| view.name != name);
    if views.len() == before {
        return Err(format!("The part has no view named `{name}`."));
    }
    if state.pmi.active_view.as_deref() == Some(name) {
        state.pmi.hidden = hidden(state, listed(state).iter().map(String::as_str));
        state.pmi.active_view = None;
    }
    state.doc.set_saved_views(views);
    Ok(())
}

fn listing(state: &mut AppState) -> Value {
    state.pmi.use_part(state.doc.instance());
    let listed = listed(state);
    let views: Vec<Value> = state
        .doc
        .saved_views()
        .iter()
        .map(|view| {
            json!({
                "name": view.name,
                "camera": view.camera,
                "items": view.visible_pmi_ids,
                "missing": missing(view, &listed),
            })
        })
        .collect();
    let in_view: Vec<&String> = listed.iter().filter(|id| visible(state, id)).collect();
    json!({
        "views": views,
        "shown": state.pmi.active_view,
        "in_viewport": state.pmi.overlay,
        "in_view": in_view,
    })
}

/// Runs `pmi_views`. `None` hands any other call on.
pub(crate) fn run(state: &mut AppState, tool: &str, input: &Value) -> Option<Result<Value, String>> {
    if tool != "pmi_views" {
        return None;
    }
    Some((|| {
        let name = || input["name"].as_str().map(str::trim).filter(|name| !name.is_empty()).ok_or("name is required");
        match input["action"].as_str().unwrap_or("list") {
            "list" => {}
            "save" => {
                let name = name()?.to_owned();
                let camera = if let Some(camera) = input.get("camera").filter(|camera| !camera.is_null()) {
                    let camera: SavedCamera = serde_json::from_value(camera.clone()).map_err(|error| {
                        format!("camera is target, distance, yaw, pitch, fov_y and orthographic: {error}")
                    })?;
                    let numbers =
                        camera.target.into_iter().chain([camera.distance, camera.yaw, camera.pitch, camera.fov_y]);
                    if !numbers.clone().all(f32::is_finite) || camera.distance <= 0.0 || camera.fov_y <= 0.0 {
                        return Err("camera needs finite numbers, a distance and a field of view above zero".into());
                    }
                    Some(camera)
                } else {
                    None
                };
                let items = match input.get("items").filter(|items| !items.is_null()) {
                    None => None,
                    Some(items) => Some(
                        items
                            .as_array()
                            .ok_or("items is a list of item names")?
                            .iter()
                            .map(|item| item.as_str().map(str::to_owned).ok_or("items is a list of item names"))
                            .collect::<Result<BTreeSet<_>, _>>()?,
                    ),
                };
                save_at(state, &name, items, camera)?;
            }
            "show" => {
                show(state, name()?)?;
            }
            "remove" => remove(state, name()?)?,
            other => return Err(format!("action `{other}` is not list, save, show or remove")),
        }
        Ok(listing(state))
    })())
}
