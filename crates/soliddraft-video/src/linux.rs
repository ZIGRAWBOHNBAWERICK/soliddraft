//! Linux has no video encoder of its own that any computer can be counted on to have, so
//! pictures go to Cisco's OpenH264 binary once the user has downloaded it ([`crate::cisco`]).

use openh264::OpenH264API;
use openh264::encoder::{
    BitRate, Encoder as H264, EncoderConfig, FrameRate, IntraFramePeriod, RateControlMode, UsageType, VuiConfig,
};
use openh264::formats::YUVSlices;

use crate::cisco::Store;
use crate::{I420, Settings, Status, mp4};

pub(crate) fn status() -> Status {
    Store::default().status()
}

pub(crate) struct Encoder {
    settings: Settings,
    h264: H264,
    sets: [Vec<u8>; 2],
    samples: Vec<mp4::Sample>,
}

impl Encoder {
    pub fn new(settings: &Settings) -> Result<Encoder, String> {
        Encoder::from_store(settings, &Store::default())
    }

    pub fn from_store(settings: &Settings, store: &Store) -> Result<Encoder, String> {
        let library = store.library()?;
        // Loads only a file whose checksum is one of Cisco's own binaries.
        let api = OpenH264API::from_blob_path(&library)
            .map_err(|e| format!("Cisco's video encoder could not be loaded: {e}"))?;
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(settings.bitrate()))
            .max_frame_rate(FrameRate::from_hz(settings.fps as f32))
            .rate_control_mode(RateControlMode::Quality)
            // The encoder takes only its two "real time" uses; this is the one for pictures.
            .usage_type(UsageType::CameraVideoRealTime)
            .intra_frame_period(IntraFramePeriod::from_num_frames(settings.fps * 2))
            // Every picture of the motion is kept.
            .skip_frames(false)
            // Both are for camera video: they leave be what looks like unchanging background,
            // which on flat drawn pictures keeps specks of an edge that has moved away.
            .background_detection(false)
            .adaptive_quantization(false)
            .vui(VuiConfig::bt709());
        let h264 = H264::with_api_config(api, config).map_err(failed)?;
        Ok(Encoder { settings: *settings, h264, sets: Default::default(), samples: Vec::new() })
    }

    pub fn push(&mut self, picture: &I420, _number: u32) -> Result<(), String> {
        let (width, height) = (picture.width as usize, picture.height as usize);
        let planes = (&picture.y[..], &picture.u[..], &picture.v[..]);
        let source = YUVSlices::new(planes, (width, height), (width, width / 2, width / 2));
        let stream = self.h264.encode(&source).map_err(failed)?.to_vec();
        let mut data = Vec::with_capacity(stream.len());
        let mut key = false;
        for unit in mp4::annex_b(&stream) {
            match mp4::kind(unit) {
                // The parameter sets go in the file's description, once.
                kind @ (7 | 8) => self.sets[usize::from(kind - 7)] = unit.to_vec(),
                kind => {
                    key |= kind == 5;
                    data.extend((unit.len() as u32).to_be_bytes());
                    data.extend_from_slice(unit);
                }
            }
        }
        if data.is_empty() {
            return Err("the video encoder left a picture out".into());
        }
        self.samples.push(mp4::Sample { data, key });
        Ok(())
    }

    pub fn busy(&self) -> bool {
        false
    }

    pub fn finish(&mut self) -> Option<Result<Vec<u8>, String>> {
        let [sps, pps] = &self.sets;
        Some(mp4::avcc(sps, pps).and_then(|avcc| mp4::write(&self.settings, &avcc, &self.samples)))
    }
}

fn failed(e: openh264::Error) -> String {
    format!("Cisco's video encoder failed: {e}")
}
