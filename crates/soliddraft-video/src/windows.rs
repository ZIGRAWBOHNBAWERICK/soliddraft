//! Windows: Media Foundation's sink writer encodes and writes the file, through a temporary
//! one.
//!
//! The N editions of Windows come without Media Foundation, so its libraries are loaded when
//! a video is asked for. Linked to the program they would stop it from starting there.

#![allow(unsafe_code)]

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::OnceLock;

use libloading::Library;
use windows::Win32::Media::MediaFoundation::{
    IMFMediaBuffer, IMFMediaType, IMFSample, IMFSinkWriter, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE,
    MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX, MF_VERSION,
    MFMediaType_Video, MFNominalRange_16_235, MFSTARTUP_FULL, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFVideoInterlace_Progressive, MFVideoPrimaries_BT709, MFVideoTransFunc_709, MFVideoTransferMatrix_BT709,
    eAVEncH264VProfile_High,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCWSTR};

use crate::{I420, Settings, Status};

/// The functions of Media Foundation the encoder calls, as `mfapi.h` and `mfreadwrite.h`
/// declare them.
struct Functions {
    startup: unsafe extern "system" fn(u32, u32) -> HRESULT,
    shutdown: unsafe extern "system" fn() -> HRESULT,
    media_type: unsafe extern "system" fn(*mut *mut c_void) -> HRESULT,
    memory_buffer: unsafe extern "system" fn(u32, *mut *mut c_void) -> HRESULT,
    sample: unsafe extern "system" fn(*mut *mut c_void) -> HRESULT,
    sink_writer: unsafe extern "system" fn(PCWSTR, *mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
    _libraries: [Library; 2],
}

fn functions() -> Result<&'static Functions, String> {
    static LOADED: OnceLock<Result<Functions, String>> = OnceLock::new();
    let loaded = LOADED.get_or_init(|| {
        load().map_err(|_| "this Windows has no Media Foundation (install the Media Feature Pack)".to_string())
    });
    loaded.as_ref().map_err(Clone::clone)
}

fn load() -> Result<Functions, libloading::Error> {
    // Safety: the system's own libraries, whose start does nothing that needs care, and
    // each function has the type its header declares.
    unsafe {
        let platform = libloading::os::windows::Library::load_with_flags(
            "mfplat.dll",
            libloading::os::windows::LOAD_LIBRARY_SEARCH_SYSTEM32,
        )?;
        let platform = Library::from(platform);
        let writer = libloading::os::windows::Library::load_with_flags(
            "mfreadwrite.dll",
            libloading::os::windows::LOAD_LIBRARY_SEARCH_SYSTEM32,
        )?;
        let writer = Library::from(writer);
        // Each address is copied out before the libraries move into what keeps them.
        let startup = *platform.get(b"MFStartup\0")?;
        let shutdown = *platform.get(b"MFShutdown\0")?;
        let media_type = *platform.get(b"MFCreateMediaType\0")?;
        let memory_buffer = *platform.get(b"MFCreateMemoryBuffer\0")?;
        let sample = *platform.get(b"MFCreateSample\0")?;
        let sink_writer = *writer.get(b"MFCreateSinkWriterFromURL\0")?;
        let _libraries = [platform, writer];
        Ok(Functions { startup, shutdown, media_type, memory_buffer, sample, sink_writer, _libraries })
    }
}

/// The object `make` writes to the pointer it is given.
///
/// # Safety
///
/// `make` must write a `T` there when it succeeds.
unsafe fn made<T: Interface>(make: impl FnOnce(*mut *mut c_void) -> HRESULT) -> windows::core::Result<T> {
    let mut object = std::ptr::null_mut();
    make(&mut object).ok()?;
    // Safety: the caller says what was written, and it comes with a reference of its own.
    Ok(unsafe { T::from_raw(object) })
}

/// Whether this Windows has Media Foundation: the N editions have it only with the Media
/// Feature Pack.
pub(crate) fn status() -> Status {
    match Platform::start() {
        Ok(_) => Status::Ready,
        Err(why) => Status::Unavailable(why),
    }
}

/// Media Foundation, running while this is held.
struct Platform(&'static Functions);

impl Platform {
    fn start() -> Result<Platform, String> {
        let functions = functions()?;
        // A thread already set up for COM in another way serves as well.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        unsafe { (functions.startup)(MF_VERSION, MFSTARTUP_FULL) }
            .ok()
            .map_err(|e| format!("Windows' video encoder could not start: {}", e.message()))?;
        Ok(Platform(functions))
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        let _ = unsafe { (self.0.shutdown)() };
    }
}

pub(crate) struct Encoder {
    // Released before Media Foundation shuts down.
    writer: Option<IMFSinkWriter>,
    stream: u32,
    settings: Settings,
    file: PathBuf,
    platform: Platform,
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
        let (writer, stream) = open(platform.0, settings, &file).map_err(failed)?;
        Ok(Encoder { writer: Some(writer), stream, settings: *settings, file, platform })
    }

    pub fn push(&mut self, picture: &I420, number: u32) -> Result<(), String> {
        let writer = self.writer.as_ref().ok_or("the video has ended")?;
        let colour = picture.interleaved_colour();
        let planes = [&picture.y[..], &colour[..]];
        write(self.platform.0, writer, self.stream, &planes, number, self.settings.fps).map_err(failed)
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
fn media_type(mf: &Functions, settings: &Settings, subtype: &GUID) -> windows::core::Result<IMFMediaType> {
    let pair = |high: u32, low: u32| (u64::from(high) << 32) | u64::from(low);
    unsafe {
        let kind: IMFMediaType = made(|to| (mf.media_type)(to))?;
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

fn open(mf: &Functions, settings: &Settings, file: &std::path::Path) -> windows::core::Result<(IMFSinkWriter, u32)> {
    let output = media_type(mf, settings, &MFVideoFormat_H264)?;
    let input = media_type(mf, settings, &MFVideoFormat_NV12)?;
    let path = HSTRING::from(file.as_os_str());
    unsafe {
        output.SetUINT32(&MF_MT_AVG_BITRATE, settings.bitrate())?;
        output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        let writer: IMFSinkWriter =
            made(|to| (mf.sink_writer)(PCWSTR(path.as_ptr()), std::ptr::null_mut(), std::ptr::null_mut(), to))?;
        let stream = writer.AddStream(&output)?;
        writer.SetInputMediaType(stream, &input, None)?;
        writer.BeginWriting()?;
        Ok((writer, stream))
    }
}

fn write(
    mf: &Functions,
    writer: &IMFSinkWriter,
    stream: u32,
    planes: &[&[u8]],
    number: u32,
    fps: u32,
) -> windows::core::Result<()> {
    let length: usize = planes.iter().map(|p| p.len()).sum();
    // Times are in units of 100 ns.
    let time = |n: u32| i64::from(n) * 10_000_000 / i64::from(fps);
    unsafe {
        let buffer: IMFMediaBuffer = made(|to| (mf.memory_buffer)(length as u32, to))?;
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
        let sample: IMFSample = made(|to| (mf.sample)(to))?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(time(number))?;
        sample.SetSampleDuration(time(number + 1) - time(number))?;
        writer.WriteSample(stream, &sample)
    }
}
