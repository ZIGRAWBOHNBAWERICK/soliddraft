//! MP4 (H.264) files from pictures, for the clips the app renders.
//!
//! The pictures are encoded by the system's own encoder: Media Foundation on Windows,
//! VideoToolbox on macOS and WebCodecs in a browser. Linux has none, so there the user's
//! computer downloads Cisco's OpenH264 binary, when the user asks for it ([`cisco`]).
//! SolidDraft ships no encoder.
//!
//! [`Video`] takes pictures one at a time and gives the file's bytes once the last is in.
//! Where the encoder runs on its own (a browser), [`Video::busy`] and [`Video::finish`] say
//! when to come back.

#[cfg(target_os = "linux")]
pub mod cisco;
#[cfg(any(target_os = "linux", target_os = "macos", target_arch = "wasm32"))]
mod mp4;
mod yuv;

#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(target_arch = "wasm32", path = "web.rs")]
#[cfg_attr(not(any(target_os = "linux", target_os = "macos", windows, target_arch = "wasm32")), path = "none.rs")]
mod system;

pub use yuv::I420;

/// How long a side of a video may be, in pixels, and how long the other may then be: the
/// most H.264 level 5.2 encoders take.
const LARGEST: [u32; 2] = [3840, 2160];
/// The shortest a side may be.
const SMALLEST: u32 = 64;

/// What a video is: its pictures' size and how many there are in a second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Width in pixels, even.
    pub width: u32,
    /// Height in pixels, even.
    pub height: u32,
    /// Pictures a second.
    pub fps: u32,
}

impl Settings {
    /// Why a video cannot be made at this size, if it cannot.
    pub fn check(&self) -> Result<(), String> {
        let (long, short) = (self.width.max(self.height), self.width.min(self.height));
        if !self.width.is_multiple_of(2) || !self.height.is_multiple_of(2) {
            return Err(format!("a video needs an even width and height, not {} x {}", self.width, self.height));
        }
        if short < SMALLEST || long > LARGEST[0] || short > LARGEST[1] {
            return Err(format!(
                "a video is from {SMALLEST} x {SMALLEST} to {} x {} pixels, not {} x {}",
                LARGEST[0], LARGEST[1], self.width, self.height
            ));
        }
        if self.fps == 0 || self.fps > 120 {
            return Err("a video has 1 to 120 pictures a second".into());
        }
        Ok(())
    }

    /// Bits a second: 8 million for 1920 x 1080 at 30 pictures a second, and in proportion,
    /// enough for the flat shading and sharp edges of a model.
    pub fn bitrate(&self) -> u32 {
        let pixels = u64::from(self.width) * u64::from(self.height) * u64::from(self.fps);
        (pixels * 8_000_000 / (1920 * 1080 * 30)).clamp(1_000_000, 60_000_000) as u32
    }
}

/// Whether videos can be made here now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// They can.
    Ready,
    /// Linux: Cisco's encoder has not been downloaded.
    Missing,
    /// Linux: the user has turned Cisco's encoder off.
    Off,
    /// They cannot, and why.
    Unavailable(String),
}

/// Whether videos can be made here now.
pub fn status() -> Status {
    system::status()
}

/// A video being made.
pub struct Video {
    settings: Settings,
    pictures: u32,
    encoder: system::Encoder,
}

impl Video {
    /// Starts a video, or says why it cannot be made here.
    pub fn new(settings: Settings) -> Result<Video, String> {
        settings.check()?;
        Ok(Video { settings, pictures: 0, encoder: system::Encoder::new(&settings)? })
    }

    /// Starts a video with the Cisco encoder kept in `store`.
    #[cfg(target_os = "linux")]
    pub fn with_store(settings: Settings, store: &cisco::Store) -> Result<Video, String> {
        settings.check()?;
        Ok(Video { settings, pictures: 0, encoder: system::Encoder::from_store(&settings, store)? })
    }

    /// Adds the next picture: RGBA, row by row from the top.
    pub fn push(&mut self, rgba: &[u8]) -> Result<(), String> {
        let Settings { width, height, .. } = self.settings;
        if rgba.len() != width as usize * height as usize * 4 {
            return Err("a picture of another size than the video".into());
        }
        let picture = I420::from_rgba(rgba, width, height);
        self.encoder.push(&picture, self.pictures)?;
        self.pictures += 1;
        Ok(())
    }

    /// Whether the encoder has more pictures waiting than it should be given.
    pub fn busy(&self) -> bool {
        self.encoder.busy()
    }

    /// Ends the video and gives its file, or `None` when the encoder is still at work and is
    /// to be asked again.
    pub fn finish(&mut self) -> Option<Result<Vec<u8>, String>> {
        self.encoder.finish()
    }
}
