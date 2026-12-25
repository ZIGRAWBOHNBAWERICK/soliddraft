//! Windows: Media Foundation's sink writer encodes and writes the file, through a temporary
//! one.

#![allow(unsafe_code)]

use std::path::PathBuf;

use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSinkWriter, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION,
    MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_VERSION, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFCreateSinkWriterFromURL, MFMediaType_Video, MFNominalRange_16_235,
    MFSTARTUP_FULL, MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
    MFVideoPrimaries_BT709, MFVideoTransFunc_709, MFVideoTransferMatrix_BT709, eAVEncH264VProfile_High,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{GUID, HSTRING};

use crate::{I420, Settings, Status};

/// Whether this Windows has Media Foundation: the N editions have it only with the Media
/// Feature Pack.
pub(crate) fn status() -> Status {
    match Platform::start() {
        Ok(_) => Status::Ready,
        Err(why) => Status::Unavailable(why),
    }
}

/// Media Foundation, running while this is held.
struct Platform;

impl Platform {
    fn start() -> Result<Platform, String> {
        // A thread already set up for COM in another way serves as well.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
            .map_err(|e| format!("Windows' video encoder could not start: {}", e.message()))?;
        Ok(Platform)
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        let _ = unsafe { MFShutdown() };
    }
}

pub(crate) struct Encoder {
    // Released before Media Foundation shuts down.
    writer: Option<IMFSinkWriter>,
    stream: u32,
    settings: Settings,
    file: PathBuf,
    _platform: Platform,
}

// Safety: Media Foundation's objects are free threaded, and the encoder is used by one
// thread at a time.
unsafe impl Send for Encoder {}

impl Encoder {
    pub fn new(settings: &Settings) -> Result<Encoder, String> {
        static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let platform = Platform::start()?;
        let number = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let file = std::env::temp_dir().join(format!("soliddraft-video-{}-{number}.mp4", std::process::id()));
        let (writer, stream) = open(settings, &file).map_err(failed)?;
        Ok(Encoder { writer: Some(writer), stream, settings: *settings, file, _platform: platform })
    }

    pub fn push(&mut self, picture: &I420, number: u32) -> Result<(), String> {
        let writer = self.writer.as_ref().ok_or("the video has ended")?;
        let colour = picture.interleaved_colour();
        write(writer, self.stream, &[&picture.y, &colour], number, self.settings.fps).map_err(failed)
    }

    pub fn busy(&self) -> bool {
        false
    }

    pub fn finish(&mut self) -> Option<Result<Vec<u8>, String>> {
        let Some(writer) = self.writer.take() else { return Some(Err("the video has ended".into())) };
        let done = unsafe { writer.Finalize() }.map_err(failed);
        drop(writer);
        Some(done.and_then(|()| std::fs::read(&self.file).map_err(|e| format!("cannot read the video: {e}"))))
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        self.writer = None;
        let _ = std::fs::remove_file(&self.file);
    }
}

fn failed(e: windows::core::Error) -> String {
    format!("Windows' video encoder failed: {}", e.message())
}

/// A video type of `subtype` pictures of the video's size, rate and colours.
fn media_type(settings: &Settings, subtype: &GUID) -> windows::core::Result<IMFMediaType> {
    let pair = |high: u32, low: u32| (u64::from(high) << 32) | u64::from(low);
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        kind.SetUINT64(&MF_MT_FRAME_SIZE, pair(settings.width, settings.height))?;
        kind.SetUINT64(&MF_MT_FRAME_RATE, pair(settings.fps, 1))?;
        kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        kind.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        kind.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(kind)
    }
}

fn open(settings: &Settings, file: &std::path::Path) -> windows::core::Result<(IMFSinkWriter, u32)> {
    let output = media_type(settings, &MFVideoFormat_H264)?;
    let input = media_type(settings, &MFVideoFormat_NV12)?;
    unsafe {
        output.SetUINT32(&MF_MT_AVG_BITRATE, settings.bitrate())?;
        output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        let writer = MFCreateSinkWriterFromURL(&HSTRING::from(file.as_os_str()), None, None)?;
        let stream = writer.AddStream(&output)?;
        writer.SetInputMediaType(stream, &input, None)?;
        writer.BeginWriting()?;
        Ok((writer, stream))
    }
}

fn write(writer: &IMFSinkWriter, stream: u32, planes: &[&[u8]], number: u32, fps: u32) -> windows::core::Result<()> {
    let length: usize = planes.iter().map(|p| p.len()).sum();
    // Times are in units of 100 ns.
    let time = |n: u32| i64::from(n) * 10_000_000 / i64::from(fps);
    unsafe {
        let buffer = MFCreateMemoryBuffer(length as u32)?;
        let mut to = std::ptr::null_mut();
        buffer.Lock(&mut to, None, None)?;
        // The buffer is `length` bytes long, and the planes fill it one after another.
        let mut at = 0;
        for plane in planes {
            std::ptr::copy_nonoverlapping(plane.as_ptr(), to.add(at), plane.len());
            at += plane.len();
        }
        buffer.Unlock()?;
        buffer.SetCurrentLength(length as u32)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(time(number))?;
        sample.SetSampleDuration(time(number + 1) - time(number))?;
        writer.WriteSample(stream, &sample)
    }
}
