//! In a browser: WebCodecs encodes, on its own time, and the file is written here.

use js_sys::{Array, Boolean, Uint8Array};
use wasm_bindgen::prelude::*;

use crate::{I420, Settings, Status, mp4};

#[wasm_bindgen(module = "/src/webcodecs.js")]
extern "C" {
    /// An encoder of the browser's, with what it has given so far.
    type Session;

    fn supported() -> bool;

    #[wasm_bindgen(catch)]
    fn open(width: u32, height: u32, fps: u32, bitrate: u32, codec: &str) -> Result<Session, JsValue>;

    #[wasm_bindgen(method, catch)]
    fn push(this: &Session, y: &[u8], u: &[u8], v: &[u8], number: u32) -> Result<(), JsValue>;

    #[wasm_bindgen(method)]
    fn queued(this: &Session) -> u32;

    /// `null` while the encoder works; then the description, the pictures and which of them
    /// stand alone.
    #[wasm_bindgen(method, catch)]
    fn end(this: &Session) -> Result<Option<Array>, JsValue>;

    #[wasm_bindgen(method)]
    fn close(this: &Session);
}

/// The most pictures given to the encoder and not yet back.
const WAITING: u32 = 4;

pub(crate) fn status() -> Status {
    if supported() { Status::Ready } else { Status::Unavailable("this browser cannot make videos".into()) }
}

pub(crate) struct Encoder {
    session: Session,
    settings: Settings,
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.session.close();
    }
}

fn failed(e: JsValue) -> String {
    let message = js_sys::Reflect::get(&e, &"message".into()).ok().and_then(|m| m.as_string());
    let message = message.or_else(|| e.as_string()).unwrap_or_else(|| "no reason given".into());
    format!("the browser's video encoder failed: {message}")
}

/// The codec's name: the High profile at the lowest H.264 level that holds the video.
fn codec(settings: &Settings) -> String {
    let blocks = settings.width.div_ceil(16) * settings.height.div_ceil(16);
    let rate = u64::from(blocks) * u64::from(settings.fps);
    // Level times ten, the most blocks in a picture and in a second.
    let levels = [(31u32, 3600, 108_000), (40, 8192, 245_760), (50, 22_080, 589_824), (51, 36_864, 983_040)];
    let level = levels.iter().find(|(_, picture, second)| blocks <= *picture && rate <= *second).map_or(52, |l| l.0);
    format!("avc1.6400{level:02x}")
}

impl Encoder {
    pub fn new(settings: &Settings) -> Result<Encoder, String> {
        if !supported() {
            return Err("this browser cannot make videos".into());
        }
        let Settings { width, height, fps } = *settings;
        let session = open(width, height, fps, settings.bitrate(), &codec(settings)).map_err(failed)?;
        Ok(Encoder { session, settings: *settings })
    }

    pub fn push(&mut self, picture: &I420, number: u32) -> Result<(), String> {
        self.session.push(&picture.y, &picture.u, &picture.v, number).map_err(failed)
    }

    pub fn busy(&self) -> bool {
        self.session.queued() >= WAITING
    }

    pub fn finish(&mut self) -> Option<Result<Vec<u8>, String>> {
        match self.session.end() {
            Ok(None) => None,
            Ok(Some(made)) => Some(self.file(&made)),
            Err(e) => Some(Err(failed(e))),
        }
    }

    fn file(&self, made: &Array) -> Result<Vec<u8>, String> {
        let description = Uint8Array::new(&made.get(0)).to_vec();
        let (pictures, keys) = (Array::from(&made.get(1)), Array::from(&made.get(2)));
        let samples: Vec<mp4::Sample> = pictures
            .iter()
            .zip(keys.iter())
            .map(|(data, key)| mp4::Sample {
                data: Uint8Array::new(&data).to_vec(),
                key: Boolean::from(key).value_of(),
            })
            .collect();
        mp4::write(&self.settings, &description, &samples)
    }
}
