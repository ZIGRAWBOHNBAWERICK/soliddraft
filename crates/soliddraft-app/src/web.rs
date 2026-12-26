//! The browser application uses Catallax in its own WebAssembly module.
//! Assistant requests still use the server and stream in the background.

use std::cell::RefCell;
use std::sync::Arc;

use serde::Deserialize;
use soliddraft_assistant::relay::{LineReader, RelayLine};
use soliddraft_assistant::wire::ChatRequest;
use soliddraft_assistant::{Delivery, Provider, ProviderError, ProviderResponse, StreamEvent};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

thread_local! {
    /// The browser's time stamp of the last pointer press or release, and the frame time
    /// the app last ran at.
    static POINTER_CLOCK: RefCell<(Option<f64>, f64, bool)> = const { RefCell::new((None, 0.0, false)) };
    static CONTEXT: RefCell<Option<egui::Context>> = const { RefCell::new(None) };
    static UPLOAD: RefCell<Option<crate::platform::Uploaded>> = const { RefCell::new(None) };
    static FEEDBACK_DOCUMENT: RefCell<Option<(&'static str, usize)>> = const { RefCell::new(None) };
}

/// Sends only allowlisted diagnostic metadata to the page, never authored content.
pub fn feedback_event(value: serde_json::Value) {
    let init = web_sys::CustomEventInit::new();
    init.set_detail(&JsValue::from_str(&value.to_string()));
    if let Ok(event) = web_sys::CustomEvent::new_with_event_init_dict("soliddraft-feedback", &init)
        && let Some(document) = window().document()
    {
        let _ = document.dispatch_event(&event);
    }
}

/// Has the browser ask before the page closes or loads again while something would be `lost`.
pub(crate) fn ask_before_leaving(lost: bool) {
    thread_local! {
        static ASKS: RefCell<Option<Closure<dyn FnMut(web_sys::Event)>>> = const { RefCell::new(None) };
    }
    ASKS.with_borrow_mut(|asks| {
        if asks.is_some() == lost {
            return;
        }
        *asks = lost.then(|| Closure::new(|event: web_sys::Event| event.prevent_default()));
        window().set_onbeforeunload(asks.as_ref().map(|asks| asks.as_ref().unchecked_ref()));
    });
}

/// Opens the page's feedback form, which the Help menu and the title bar offer.
pub fn open_feedback() {
    if let Ok(event) = web_sys::CustomEvent::new("soliddraft-feedback-open")
        && let Some(document) = window().document()
    {
        let _ = document.dispatch_event(&event);
    }
}

/// Publishes the active document's extension and item count, not its data or name.
pub fn feedback_document(state: &crate::state::AppState) {
    let summary = if state.start.is_some() {
        ("none", 0)
    } else if state.drawing.is_active() {
        let count =
            state.drawing.session.as_ref().map_or(0, |s| {
                s.doc.drawing.sheets.iter().map(|sheet| sheet.views.len() + sheet.annotations.len()).sum()
            });
        (".dwdrw", count)
    } else if state.assembly.is_active() {
        (".dwasm", state.assembly.session.as_ref().map_or(0, |s| s.doc.table().len()))
    } else {
        (".dwprt", state.doc.features.len())
    };
    FEEDBACK_DOCUMENT.with(|last| {
        if *last.borrow() != Some(summary) {
            *last.borrow_mut() = Some(summary);
            feedback_event(serde_json::json!({"type": "document", "extension": summary.0, "count": summary.1}));
        }
    });
}

/// The interface's context, set when the app starts, for work that wakes it later.
pub(crate) fn context() -> Option<egui::Context> {
    CONTEXT.with(|c| c.borrow().clone())
}

/// Lets background work (an upload, an assistant reply) wake the interface.
pub fn set_context(ctx: &egui::Context) {
    CONTEXT.with(|c| *c.borrow_mut() = Some(ctx.clone()));
    watch_pointer_times();
}

/// Records when the browser saw each pointer press and release. The app reads a click's
/// time from its frame, which on a busy machine runs well after the press: the two clicks
/// of a double-click then read as two single clicks.
fn watch_pointer_times() {
    let watching = POINTER_CLOCK.with(|c| std::mem::replace(&mut c.borrow_mut().2, true));
    if watching {
        return;
    }
    for kind in ["pointerdown", "pointerup"] {
        let listener = Closure::<dyn FnMut(web_sys::Event)>::new(|event: web_sys::Event| {
            let at = event.time_stamp() / 1000.0;
            POINTER_CLOCK.with(|c| c.borrow_mut().0 = Some(at));
        });
        // Capturing on the window, so the stamp is kept before the app's own handler runs.
        let _ = window().add_event_listener_with_callback_and_bool(kind, listener.as_ref().unchecked_ref(), true);
        listener.forget();
    }
}

/// Gives a frame that holds a pointer press or release the time the browser saw it, so
/// clicks and double-clicks are timed as they happened rather than as frames ran.
pub fn stamp_pointer_time(raw: &mut egui::RawInput) {
    let pressed = raw.events.iter().any(|e| matches!(e, egui::Event::PointerButton { .. }));
    POINTER_CLOCK.with(|c| {
        let mut clock = c.borrow_mut();
        let seen = clock.0.take();
        if let (true, Some(at), Some(frame)) = (pressed, seen, raw.time) {
            raw.time = Some(crate::state::pointer_time(frame, clock.1, at));
        }
        if let Some(time) = raw.time {
            clock.1 = time;
        }
    });
}

/// Draws a frame soon, for work that finished in the background.
pub fn wake() {
    repaint();
}

fn repaint() {
    CONTEXT.with(|c| {
        if let Some(ctx) = c.borrow().as_ref() {
            ctx.request_repaint();
        }
    });
}

fn window() -> web_sys::Window {
    web_sys::window().expect("running in a browser window")
}

fn js_error(value: JsValue) -> String {
    value.as_string().or_else(|| js_sys::JSON::stringify(&value).ok().and_then(|s| s.as_string())).unwrap_or_default()
}

/// The server's answer to a failed request, in a line. A page from something that is not
/// the SolidDraft server, such as a proxy's error page, is left out.
fn refusal(status: u16, body: &str) -> String {
    let line = body.lines().next().unwrap_or("").trim();
    if line.is_empty() || line.starts_with('<') {
        format!("the SolidDraft server answered {status}")
    } else {
        format!("the SolidDraft server answered {status}: {}", line.chars().take(200).collect::<String>())
    }
}

/// One synchronous request to the server. Returns the status and the body.
fn request(method: &str, url: &str, body: Option<&str>) -> Result<(u16, String), String> {
    let xhr = web_sys::XmlHttpRequest::new().map_err(js_error)?;
    xhr.open_with_async(method, url, false).map_err(js_error)?;
    if body.is_some() {
        xhr.set_request_header("content-type", "application/json").map_err(js_error)?;
    }
    xhr.send_with_opt_str(body).map_err(|e| format!("cannot reach the SolidDraft server: {}", js_error(e)))?;
    let status = xhr.status().map_err(js_error)?;
    let text = xhr.response_text().map_err(js_error)?.unwrap_or_default();
    Ok((status, text))
}

/// What the server says about itself.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ServerInfo {
    /// The assistant, if the server has a provider for it.
    pub assistant: AssistantInfo,
}

/// The server's assistant.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct AssistantInfo {
    /// Whether the server can reach a model.
    pub on: bool,
    /// The provider's name.
    #[serde(default)]
    pub provider: String,
    /// The model.
    #[serde(default)]
    pub model: String,
    /// Why it is off.
    #[serde(default)]
    pub reason: String,
}

/// Asks the server about itself.
pub fn server_info() -> Result<ServerInfo, String> {
    match request("GET", "api/info", None)? {
        (200, text) => serde_json::from_str(&text).map_err(|e| format!("bad reply from the server: {e}")),
        (status, text) => Err(refusal(status, &text)),
    }
}

/// The assistant through the server, or why the server has none.
pub fn assistant() -> Result<(Arc<dyn Provider>, &'static str), String> {
    let info = server_info().map_err(|e| format!("The assistant is off: {e}"))?;
    if info.assistant.on {
        Ok((Arc::new(RelayProvider::new(&info.assistant)), "through the SolidDraft server"))
    } else {
        Err(info.assistant.reason)
    }
}

/// The assistant's model, reached through the server's relay. The server holds the key.
pub struct RelayProvider {
    name: String,
    model: String,
}

impl RelayProvider {
    /// The provider the server says it runs.
    pub fn new(info: &AssistantInfo) -> Self {
        RelayProvider { name: info.provider.clone(), model: info.model.clone() }
    }
}

impl Provider for RelayProvider {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn model(&self) -> String {
        self.model.clone()
    }

    fn send(
        &self,
        _request: &ChatRequest,
        _on_event: &mut dyn FnMut(StreamEvent) -> bool,
    ) -> Result<ProviderResponse, ProviderError> {
        Err(ProviderError::Protocol("the browser cannot wait for a reply; use start".into()))
    }

    fn start(self: Arc<Self>, request: ChatRequest, delivery: Delivery) {
        wasm_bindgen_futures::spawn_local(async move {
            let Delivery { mut on_event, on_done } = delivery;
            let result = relay(&request, &mut *on_event).await;
            on_done(result);
            repaint();
        });
    }
}

async fn relay(
    request: &ChatRequest,
    on_event: &mut dyn FnMut(StreamEvent) -> bool,
) -> Result<ProviderResponse, ProviderError> {
    let network = |e: JsValue| ProviderError::Network(js_error(e));
    let body = serde_json::to_string(request).map_err(|e| ProviderError::Protocol(e.to_string()))?;
    let abort = web_sys::AbortController::new().map_err(network)?;
    let headers = web_sys::Headers::new().map_err(network)?;
    headers.set("content-type", "application/json").map_err(network)?;
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_headers(&headers);
    init.set_body(&JsValue::from_str(&body));
    init.set_signal(Some(&abort.signal()));
    let response: web_sys::Response = JsFuture::from(window().fetch_with_str_and_init("api/assistant", &init))
        .await
        .map_err(network)?
        .unchecked_into();
    if !response.ok() {
        let text = match response.text() {
            Ok(p) => JsFuture::from(p).await.ok().and_then(|t| t.as_string()).unwrap_or_default(),
            Err(_) => String::new(),
        };
        return Err(ProviderError::Api { status: response.status(), kind: "relay_error".into(), message: text });
    }
    let stream = response.body().ok_or_else(|| ProviderError::Protocol("the relay sent no body".into()))?;
    let reader: web_sys::ReadableStreamDefaultReader = stream.get_reader().unchecked_into();
    let mut lines = LineReader::default();
    loop {
        let chunk = JsFuture::from(reader.read()).await.map_err(network)?;
        let done = js_sys::Reflect::get(&chunk, &"done".into()).ok().and_then(|d| d.as_bool()).unwrap_or(true);
        if done {
            return Err(ProviderError::Network("the relay ended before the reply did".into()));
        }
        let value: js_sys::Uint8Array =
            js_sys::Reflect::get(&chunk, &"value".into()).map_err(network)?.unchecked_into();
        for line in lines.push(&value.to_vec()) {
            match line? {
                RelayLine::Event(e) => {
                    if !on_event(e) {
                        abort.abort();
                        return Err(ProviderError::Cancelled);
                    }
                }
                RelayLine::Done(response) => return Ok(response),
                RelayLine::Error(e) => return Err(e),
            }
        }
    }
}

/// Downloads `bytes` as a file called `name`.
pub fn download(name: &str, bytes: &[u8]) -> Result<(), String> {
    let document = window().document().ok_or("no document")?;
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
    let blob = web_sys::Blob::new_with_u8_array_sequence(&parts).map_err(js_error)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob).map_err(js_error)?;
    let link: web_sys::HtmlAnchorElement = document.create_element("a").map_err(js_error)?.unchecked_into();
    link.set_href(&url);
    link.set_download(name);
    link.click();
    // Revoking at once can cancel the download in some browsers.
    let revoke = Closure::once(move || {
        let _ = web_sys::Url::revoke_object_url(&url);
    });
    let _ = window().set_timeout_with_callback_and_timeout_and_arguments_0(revoke.as_ref().unchecked_ref(), 60_000);
    revoke.forget();
    Ok(())
}

/// Opens the browser's file picker for files with one of `extensions`, several when
/// `multiple` is set. The files arrive together through [`take_upload`], marked with
/// `purpose`.
pub fn upload(extensions: &[&str], multiple: bool, purpose: crate::platform::Purpose) {
    let Some(document) = window().document() else { return };
    let Ok(input) = document.create_element("input") else { return };
    let input: web_sys::HtmlInputElement = input.unchecked_into();
    input.set_type("file");
    input.set_multiple(multiple);
    input.set_accept(&extensions.iter().map(|e| format!(".{e}")).collect::<Vec<_>>().join(","));
    let picked = input.clone();
    let on_change = Closure::once(move || {
        let Some(list) = picked.files() else { return };
        read((0..list.length()).filter_map(|i| list.get(i)).collect(), purpose);
    });
    input.set_onchange(Some(on_change.as_ref().unchecked_ref()));
    on_change.forget();
    input.click();
}

/// Reads `files`, such as files dropped on the page, and hands them over together through
/// [`take_upload`], marked with `purpose`.
pub fn read(files: Vec<web_sys::File>, purpose: crate::platform::Purpose) {
    if files.is_empty() {
        return;
    }
    wasm_bindgen_futures::spawn_local(async move {
        let mut read = Vec::with_capacity(files.len());
        let mut error = None;
        for file in files {
            let name = file.name();
            if let Some(limit) = purpose.appearance_limit()
                && file.size() > limit as f64
            {
                let limit = if limit == crate::theme::THEME_LIMIT { "64 KB" } else { "16 MB" };
                error = Some(format!("{name} exceeds the {limit} file limit."));
                break;
            }
            match JsFuture::from(file.array_buffer()).await {
                Ok(buffer) => read.push((name, js_sys::Uint8Array::new(&buffer).to_vec())),
                Err(e) if purpose.appearance_limit().is_some() => {
                    error = Some(format!("Cannot read {name}: {}", js_error(e)));
                }
                Err(e) => log::error!("reading {name}: {}", js_error(e)),
            }
        }
        if !read.is_empty() || error.is_some() {
            UPLOAD.with(|u| *u.borrow_mut() = Some(crate::platform::Uploaded { purpose, files: read, error }));
            repaint();
        }
    });
}

/// The files last uploaded, once.
pub fn take_upload() -> Option<crate::platform::Uploaded> {
    UPLOAD.with(|u| u.borrow_mut().take())
}

thread_local! {
    static SHOWN_SCRIPT: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_PART_SCRIPT: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_DETAILS: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_NOTES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    static SHOWN_FEATURE_PANEL: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_PRECISION: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_DRAFT_CHECK: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_OPTIONS: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_FEATURE_REFUSAL: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_BUILD: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_PMI: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_ASSEMBLY: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_VIEWPORT: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static FIRST_PART_FRAME: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_PRINT_CHECK: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
    static SHOWN_MARKS: std::cell::RefCell<Vec<serde_json::Value>> = const { std::cell::RefCell::new(Vec::new()) };
    static SHOWN_CONTROLS: std::cell::RefCell<std::collections::BTreeMap<String, egui::Pos2>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
    static SHOWN_ASSEMBLY_VIEW: std::cell::RefCell<Option<(crate::viewport::camera::Camera, egui::Rect)>> =
        const { std::cell::RefCell::new(None) };
    static SHOWN_PART_VIEW: std::cell::RefCell<Option<(crate::viewport::camera::Camera, egui::Rect, usize)>> =
        const { std::cell::RefCell::new(None) };
}

/// Notes the camera and the rectangle the part viewport drew with, and how many line
/// segments of thread marks it drew, for [`part_screen_point`] and [`shown_threads`].
pub(crate) fn show_part_view(camera: &crate::viewport::camera::Camera, rect: egui::Rect, threads: usize) {
    SHOWN_PART_VIEW.with_borrow_mut(|view| *view = Some((camera.clone(), rect, threads)));
}

/// Where the point `(x, y, z)` of the open part, in millimetres, was drawn in the last
/// frame, as `[x, y]` in the page's pixels, or nothing when it is behind the camera or no
/// part was drawn. Read only, for browser checks that click on a face.
#[wasm_bindgen]
pub fn part_screen_point(x: f32, y: f32, z: f32) -> Option<Vec<f32>> {
    SHOWN_PART_VIEW.with_borrow(|view| {
        let (camera, rect, _) = view.as_ref()?;
        let at = camera.project(glam::Vec3::new(x, y, z), *rect)?;
        Some(vec![at.x, at.y])
    })
}

/// How many line segments of cosmetic thread marks the part viewport drew in the last
/// frame. Read only, for browser checks.
#[wasm_bindgen]
pub fn shown_threads() -> usize {
    SHOWN_PART_VIEW.with_borrow(|view| view.as_ref().map_or(0, |(_, _, threads)| *threads))
}

/// Notes the camera and the rectangle the assembly viewport drew with, for
/// [`assembly_screen_point`].
pub(crate) fn show_assembly_view(camera: &crate::viewport::camera::Camera, rect: egui::Rect) {
    SHOWN_ASSEMBLY_VIEW.with_borrow_mut(|view| *view = Some((camera.clone(), rect)));
}

/// Where the point `(x, y, z)` of the open assembly, in millimetres, was drawn in the last
/// frame, as `[x, y]` in the page's pixels, or nothing when it is behind the camera or no
/// assembly was drawn. Read only, for browser checks that click on a face.
#[wasm_bindgen]
pub fn assembly_screen_point(x: f32, y: f32, z: f32) -> Option<Vec<f32>> {
    SHOWN_ASSEMBLY_VIEW.with_borrow(|view| {
        let (camera, rect) = view.as_ref()?;
        let at = camera.project(glam::Vec3::new(x, y, z), *rect)?;
        Some(vec![at.x, at.y])
    })
}

struct DrawingFrame {
    camera: crate::drawing::Camera2,
    rect: egui::Rect,
    views: Vec<(String, soliddraft_drawing::project::ViewTransform, soliddraft_kernel_api::Point2)>,
    shown: serde_json::Value,
}

thread_local! {
    static DRAWING_FRAME: RefCell<Option<DrawingFrame>> = const { RefCell::new(None) };
}

pub(crate) fn show_drawing(s: &crate::drawing::DrawingSession) {
    use soliddraft_drawing::project::view_label_in;
    let sheet = s.sheet();
    let views = sheet
        .views
        .iter()
        .filter_map(|view| {
            let transform = *s.doc.transforms.get(&view.id)?;
            Some((view_label_in(&s.doc.drawing, sheet, view), transform, view.position))
        })
        .collect();
    let shown = serde_json::json!({
        "tool": s.tool.label(),
        "prompt": s.tool_prompt(),
        "annotations": sheet.annotations.len(),
        "tables": sheet.tables.len(),
        "dangling": s.doc.dangling_count(),
        "up_to_date": s.is_up_to_date(),
    });
    DRAWING_FRAME.with_borrow_mut(|current| {
        *current = Some(DrawingFrame { camera: s.camera, rect: s.canvas_rect, views, shown });
    });
}

/// The last drawn sheet's tool and item counts, for browser checks.
#[wasm_bindgen]
pub fn shown_drawing() -> String {
    DRAWING_FRAME.with_borrow(|frame| frame.as_ref().map_or_else(|| "null".into(), |f| f.shown.to_string()))
}

/// Where a model point appears in a named view of the last drawn sheet, in page pixels.
#[wasm_bindgen]
pub fn drawing_screen_point(view: &str, x: f64, y: f64, z: f64) -> Option<Vec<f32>> {
    use soliddraft_kernel_api::{Point2, Vec3};
    DRAWING_FRAME.with_borrow(|frame| {
        let frame = frame.as_ref()?;
        let (_, xf, position) = frame.views.iter().find(|(name, _, _)| name == view)?;
        let p = xf.point(Vec3::new(x, y, z));
        let at = frame.camera.to_screen(frame.rect, Point2::new(p.u + position.u, p.v + position.v));
        Some(vec![at.x, at.y])
    })
}

/// Notes the assembly the last frame showed, for [`shown_assembly`].
pub(crate) fn show_assembly(shown: serde_json::Value) {
    SHOWN_ASSEMBLY.with_borrow_mut(|assembly| *assembly = shown.to_string());
}

/// The open assembly as the last frame showed it, as JSON (see `assembly::shown`): its
/// name, whether it is active, unsaved, opening or loading, its components with their
/// placements and how each part was found, the selection, its mates, and the files handed
/// to the page. Read only, for browser checks.
#[wasm_bindgen]
pub fn shown_assembly() -> String {
    SHOWN_ASSEMBLY.with_borrow(|assembly| assembly.clone())
}

/// Notes the items the Manufacturing information panel is drawing, for
/// [`shown_manufacturing_information`].
pub(crate) fn show_manufacturing_information(shown: &str) {
    SHOWN_PMI.with_borrow_mut(|pmi| shown.clone_into(pmi));
}

/// The items the Manufacturing information panel drew in the last frame, as JSON:
/// `{"items": [{"name", "callout", "faces": [[...]], "problem"?}], "notes": {...}}`. Each
/// face reads `<its name> @ <surface> (x, y, z)`, the centroid to a micrometre, so a
/// check can tell that an item is on the same face after a save and a reopen. Empty when
/// that frame drew no panel. Read only, for browser checks.
#[wasm_bindgen]
pub fn shown_manufacturing_information() -> String {
    SHOWN_PMI.with_borrow(|pmi| pmi.clone())
}

/// Notes the selection the options bar drew and where it drew Details, for [`shown_options`].
pub(crate) fn show_options(shown: serde_json::Value) {
    SHOWN_OPTIONS.with_borrow_mut(|options| *options = shown.to_string());
}

/// Notes where the control `name` was drawn in this frame, for [`shown_controls`].
pub(crate) fn show_control(name: impl Into<String>, rect: egui::Rect) {
    SHOWN_CONTROLS.with_borrow_mut(|controls| controls.insert(name.into(), rect.center()));
}

/// Notes a control drawn inside a scroll area only where its centre shows, so a check
/// scrolls to it, as a visitor would, and never clicks what lies under a hidden one.
pub(crate) fn show_visible_control(ui: &egui::Ui, name: impl Into<String>, rect: egui::Rect) {
    if ui.clip_rect().contains(rect.center()) {
        show_control(name, rect);
    }
}

/// The centres of the named controls the last frame drew, in the page's pixels, as JSON:
/// `{"<name>": {"x", "y"}}`. The options bar notes `Assembly options` or `Drawing options`,
/// the Mate panel its type list as `Mate type` and each entry of the open list as
/// `Mate type: <family>`, and the assembly's options the component's placement fields as
/// `Placement X` to `Placement Rotate Z`. Feature forms note `Form OK`, size fields
/// like `Radius value`, and any refusal correction by its button label. The Hole form
/// notes `Hole thread`, `Thread size` and `Thread pitch`, with open entries as
/// `<choice>: <entry>`. The Hole Wizard panel notes its tabs as `Hole Wizard Type tab`
/// and `Hole Wizard Positions tab`, its type tiles as `Hole type: <type>` and its commit
/// button as `Apply Hole Wizard`, and a target still to pick as `Wizard Target`. The
/// top bar notes its document tabs as `Tab <title>` and `Close <title>`, the `New tab`
/// button with its `New part (.dwprt)` and `New drawing (.dwdrw)` entries, and its Save,
/// Undo and Redo as `Quick <label>`; the question a closed unsaved tab asks notes
/// `Close question: Save`, `Close question: Discard` and `Close question: Cancel`. The
/// shortcut menu's editor notes `Export preferences`, and Details its dimension field as
/// `Dimension value`. Read only, for browser checks that
/// click a control the canvas draws.
#[wasm_bindgen]
pub fn shown_controls() -> String {
    SHOWN_CONTROLS.with_borrow(|controls| {
        let shown: serde_json::Map<String, serde_json::Value> =
            controls.iter().map(|(name, at)| (name.clone(), serde_json::json!({ "x": at.x, "y": at.y }))).collect();
        serde_json::Value::Object(shown).to_string()
    })
}

/// What the options bar drew in the last frame, as JSON: the selected entity's title, or
/// null, and the centre of the Details button, or null when it drew none. Empty when that
/// frame drew no options bar. Read only, for browser checks.
#[wasm_bindgen]
pub fn shown_options() -> String {
    SHOWN_OPTIONS.with_borrow(|options| options.clone())
}

pub(crate) fn show_feature_refusal(error: &str) {
    SHOWN_FEATURE_REFUSAL.with_borrow_mut(|shown| error.clone_into(shown));
}

/// The explanation the feature form drew with a proposed correction, or an empty string.
/// Read only, for browser checks.
#[wasm_bindgen]
pub fn shown_feature_refusal() -> String {
    SHOWN_FEATURE_REFUSAL.with_borrow(Clone::clone)
}

/// Notes whether a build is owed and where its Cancel button is, for [`shown_build`].
pub(crate) fn show_build(shown: serde_json::Value) {
    SHOWN_BUILD.with_borrow_mut(|build| *build = shown.to_string());
}

/// Whether the last frame drawn owed a build, the centre of the Cancel button it drew,
/// whether it was reading exact geometry a command waits for, whether the viewport's last
/// frame asked for the pick under the pointer, and whether a Cancel is still being carried
/// out, as JSON: `{"pending": bool, "cancel": {"x", "y"} or null, "reading": bool,
/// "picking": bool, "cancelling": bool}`. Read only, for browser checks.
#[wasm_bindgen]
pub fn shown_build() -> String {
    SHOWN_BUILD.with_borrow(|build| build.clone())
}

/// Starts a frame with no Details panel drawn, until [`show_details`] notes one.
pub(crate) fn begin_frame() {
    SHOWN_DETAILS.with_borrow_mut(String::clear);
    SHOWN_NOTES.with_borrow_mut(Vec::clear);
    SHOWN_FEATURE_PANEL.with_borrow_mut(String::clear);
    SHOWN_PRECISION.with_borrow_mut(String::clear);
    SHOWN_DRAFT_CHECK.with_borrow_mut(String::clear);
    SHOWN_OPTIONS.with_borrow_mut(String::clear);
    SHOWN_FEATURE_REFUSAL.with_borrow_mut(String::clear);
    SHOWN_CONTROLS.with_borrow_mut(std::collections::BTreeMap::clear);
    SHOWN_PMI.with_borrow_mut(String::clear);
    DRAWING_FRAME.with_borrow_mut(|frame| *frame = None);
    SHOWN_VIEWPORT.with_borrow_mut(String::clear);
    SHOWN_PART_VIEW.with_borrow_mut(|view| *view = None);
    SHOWN_PRINT_CHECK.with_borrow_mut(String::clear);
    SHOWN_MARKS.with_borrow_mut(Vec::clear);
}

/// Notes what the part viewport drew, for [`shown_viewport`].
pub(crate) fn show_viewport(shown: serde_json::Value) {
    FIRST_PART_FRAME.with_borrow_mut(|first| {
        if first.is_empty() {
            SHOWN_MARKS.with_borrow(|marks| {
                *first = serde_json::json!({ "viewport": shown, "marks": marks }).to_string();
            });
        }
    });
    SHOWN_VIEWPORT.with_borrow_mut(|viewport| *viewport = shown.to_string());
}

/// The part viewport's label, triangle count, pending build state and whether a
/// construction preview took the body's place in the last frame. The label is
/// `"unproved preview"` for a labelled lattice or gyroid and null otherwise.
/// Empty when that frame drew no part viewport. Read only, for browser checks.
#[wasm_bindgen]
pub fn shown_viewport() -> String {
    SHOWN_VIEWPORT.with_borrow(|viewport| viewport.clone())
}

/// The first part viewport frame and the tree marks drawn with it since page load.
/// Empty until that frame. Read only, for browser checks.
#[wasm_bindgen]
pub fn shown_first_part_frame() -> String {
    FIRST_PART_FRAME.with_borrow(|first| first.clone())
}

/// Notes the outcome the Print check window is drawing, for [`shown_print_check`].
pub(crate) fn show_print_check(shown: serde_json::Value) {
    SHOWN_PRINT_CHECK.with_borrow_mut(|check| *check = shown.to_string());
}

/// The Print check window in the last frame, as JSON: `{"format", "route", "requested_mm",
/// "state", "message"}`. The route is `"distance field"` or `"boundary model"`; the state is
/// `"checking"`, `"refused"` with the refusal the window shows as its message, `"checked"`
/// with the report's summary, or `"stale"`. The window's buttons are in [`shown_controls`]
/// as `Save export` and `Print check: Cancel`. Empty when that frame drew no Print
/// check window. Read only, for browser checks.
#[wasm_bindgen]
pub fn shown_print_check() -> String {
    SHOWN_PRINT_CHECK.with_borrow(|check| check.clone())
}

/// Notes a status mark the feature tree drew, for [`shown_marks`].
pub(crate) fn show_mark(feature: &str, mark: &str, reason: &str) {
    SHOWN_MARKS
        .with_borrow_mut(|marks| marks.push(serde_json::json!({ "feature": feature, "mark": mark, "reason": reason })));
}

/// The status marks the feature tree drew in the last frame, as JSON:
/// `[{"feature", "mark", "reason"}]`, with `mark` one of `Working`, `Refused` and
/// `Inactive` and `reason` the words its hover gives. A built feature has no mark. Read
/// only, for browser checks.
#[wasm_bindgen]
pub fn shown_marks() -> String {
    SHOWN_MARKS.with_borrow(|marks| serde_json::Value::Array(marks.clone()).to_string())
}

/// Notes what the Precision window is saying, for [`shown_precision`].
pub(crate) fn show_precision(shown: serde_json::Value) {
    SHOWN_PRECISION.with_borrow_mut(|check| *check = shown.to_string());
}

/// What the Precision window said in the last frame, as JSON: whether it is `measuring`,
/// the `sentence`, and the `confirmed` and `solid` step counts once they are in. Empty
/// when that frame drew no such window. Read only, for browser checks.
#[wasm_bindgen]
pub fn shown_precision() -> String {
    SHOWN_PRECISION.with_borrow(|check| check.clone())
}

/// Notes what the Draft check window is drawing, for [`shown_draft_check`].
pub(crate) fn show_draft_check(check: &soliddraft_model::plastic::DraftCheck) {
    let shown = serde_json::json!({
        "angle": check.angle, "sloped": check.sloped().count(), "listed": check.listed().count(),
    });
    SHOWN_DRAFT_CHECK.with_borrow_mut(|held| *held = shown.to_string());
}

/// The answer the Draft check window drew in the last frame, as JSON: the angle, the faces
/// that need draft and the faces listed. Empty when that frame drew none. Read only, for
/// browser checks.
#[wasm_bindgen]
pub fn shown_draft_check() -> String {
    SHOWN_DRAFT_CHECK.with_borrow(|held| held.clone())
}

/// Notes what the feature property panel is drawing, for [`shown_feature_panel`].
pub(crate) fn show_feature_panel(shown: serde_json::Value) {
    SHOWN_FEATURE_PANEL.with_borrow_mut(|panel| *panel = shown.to_string());
}

/// The feature property panel in the last frame drawn, as JSON: `{"title", "sections":
/// [{"title", "open", "on"}]}`, with `on` null for a section without a tick box. Empty
/// when that frame drew no panel. Read only, for browser checks.
#[wasm_bindgen]
pub fn shown_feature_panel() -> String {
    SHOWN_FEATURE_PANEL.with_borrow(|panel| panel.clone())
}

/// Notes how the last script ended, for [`shown_script`].
pub(crate) fn show_script(report: &serde_json::Value) {
    SHOWN_SCRIPT.with_borrow_mut(|script| *script = report.to_string());
}

/// How the last script ended, as JSON: the report the app read its note from, or
/// `{"failed", "line"}`. Empty before the first one. Read only, for browser checks.
#[wasm_bindgen]
pub fn shown_script() -> String {
    SHOWN_SCRIPT.with_borrow(|script| script.clone())
}

/// Notes the script the open part keeps, for [`shown_part_script`].
pub(crate) fn show_part_script(source: &str) {
    SHOWN_PART_SCRIPT.with_borrow_mut(|script| {
        if script != source {
            source.clone_into(script);
        }
    });
}

/// The text of the script the open part keeps, or an empty string when it keeps none. Read
/// only, for browser checks.
#[wasm_bindgen]
pub fn shown_part_script() -> String {
    SHOWN_PART_SCRIPT.with_borrow(|script| script.clone())
}

/// Notes the rows the Details panel is drawing, for [`shown_details`].
pub(crate) fn show_details(info: &crate::document::EntityInfo) {
    let shown = serde_json::json!({ "title": info.title, "rows": info.details }).to_string();
    SHOWN_DETAILS.with_borrow_mut(|details| *details = shown);
}

/// The title and rows of the Details panel in the last frame drawn, as JSON, or an empty
/// string when that frame drew no Details panel. The canvas has no text a browser check
/// can read, so checks read the drawn rows here. Read only.
#[wasm_bindgen]
pub fn shown_details() -> String {
    SHOWN_DETAILS.with_borrow(|details| details.clone())
}

/// Notes a line the Details panel draws under a dimension, for [`shown_notes`].
pub(crate) fn show_note(note: &str) {
    SHOWN_NOTES.with_borrow_mut(|notes| notes.push(note.to_owned()));
}

/// The lines the Details panel drew under its rows in the last frame, as JSON: what a
/// dimension edit or a measurement says, such as why it failed. Read only, for browser
/// checks.
#[wasm_bindgen]
pub fn shown_notes() -> String {
    SHOWN_NOTES.with_borrow(|notes| serde_json::json!(notes).to_string())
}
