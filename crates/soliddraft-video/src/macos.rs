//! macOS: VideoToolbox encodes, and the file is written here.

#![allow(unsafe_code)]

use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use objc2_core_foundation::{CFBoolean, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetH264ParameterSetAtIndex, kCMTimeInvalid, kCMVideoCodecType_H264,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVImageBufferColorPrimaries_ITU_R_709_2, kCVImageBufferTransferFunction_ITU_R_709_2,
    kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSessionSetProperty, kVTCompressionPropertyKey_AllowFrameReordering,
    kVTCompressionPropertyKey_AverageBitRate, kVTCompressionPropertyKey_ColorPrimaries,
    kVTCompressionPropertyKey_ExpectedFrameRate, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_ProfileLevel, kVTCompressionPropertyKey_TransferFunction,
    kVTCompressionPropertyKey_YCbCrMatrix, kVTProfileLevel_H264_High_AutoLevel,
};

use crate::{I420, Settings, Status, mp4};

pub(crate) fn status() -> Status {
    Status::Ready
}

/// What the encoder has handed back.
#[derive(Default)]
struct Encoded {
    sets: [Vec<u8>; 2],
    samples: Vec<mp4::Sample>,
    failed: Option<i32>,
}

pub(crate) struct Encoder {
    session: CFRetained<VTCompressionSession>,
    settings: Settings,
    encoded: Arc<Mutex<Encoded>>,
}

// Safety: a compression session may be used from any thread, one at a time, and what its
// callback writes is behind a lock.
unsafe impl Send for Encoder {}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe { self.session.invalidate() };
    }
}

fn failed(status: i32) -> String {
    format!("macOS's video encoder failed with error {status}")
}

fn ok(status: i32) -> Result<(), String> {
    if status == 0 { Ok(()) } else { Err(failed(status)) }
}

impl Encoder {
    pub fn new(settings: &Settings) -> Result<Encoder, String> {
        let mut made = std::ptr::null_mut();
        let status = unsafe {
            VTCompressionSession::create(
                None,
                settings.width as i32,
                settings.height as i32,
                kCMVideoCodecType_H264,
                None,
                None,
                None,
                None,
                std::ptr::null_mut(),
                NonNull::from(&mut made),
            )
        };
        ok(status)?;
        let made = NonNull::new(made).ok_or("macOS's video encoder could not start")?;
        // Safety: a created session is returned retained.
        let session = unsafe { CFRetained::from_raw(made) };
        let encoder = Encoder { session, settings: *settings, encoded: Arc::default() };
        let number = |n: u32| CFNumber::new_i64(i64::from(n));
        unsafe {
            encoder.set(kVTCompressionPropertyKey_ProfileLevel, kVTProfileLevel_H264_High_AutoLevel)?;
            encoder.set(kVTCompressionPropertyKey_AverageBitRate, &number(settings.bitrate()))?;
            encoder.set(kVTCompressionPropertyKey_ExpectedFrameRate, &number(settings.fps))?;
            encoder.set(kVTCompressionPropertyKey_MaxKeyFrameInterval, &number(settings.fps * 2))?;
            // Pictures come out in the order they are shown, as the file holds them.
            encoder.set(kVTCompressionPropertyKey_AllowFrameReordering, CFBoolean::new(false))?;
            encoder.set(kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2)?;
            encoder.set(kVTCompressionPropertyKey_TransferFunction, kCVImageBufferTransferFunction_ITU_R_709_2)?;
            encoder.set(kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2)?;
        }
        Ok(encoder)
    }

    fn set(&self, key: &CFString, value: &CFType) -> Result<(), String> {
        // Safety: each property is given the type its documentation names.
        ok(unsafe { VTSessionSetProperty(&self.session, key, Some(value)) })
    }

    pub fn push(&mut self, picture: &I420, number: u32) -> Result<(), String> {
        let pixels = pixels(picture)?;
        let encoded = self.encoded.clone();
        let handler = RcBlock::new(move |status: i32, _: VTEncodeInfoFlags, sample: *mut CMSampleBuffer| {
            let mut encoded = encoded.lock().unwrap_or_else(|e| e.into_inner());
            // Safety: the sample, when there is one, lives for this call.
            let taken = match unsafe { sample.as_ref() } {
                Some(sample) if status == 0 => take(sample, &mut encoded),
                _ => Err(status),
            };
            if let Err(status) = taken {
                encoded.failed.get_or_insert(status);
            }
        });
        let at = |n: u32| unsafe { CMTime::new(i64::from(n), self.settings.fps as i32) };
        ok(unsafe {
            self.session.encode_frame_with_output_handler(
                &pixels,
                at(number),
                at(1),
                None,
                std::ptr::null_mut(),
                RcBlock::as_ptr(&handler),
            )
        })?;
        self.check()
    }

    fn check(&self) -> Result<(), String> {
        self.encoded.lock().unwrap_or_else(|e| e.into_inner()).failed.map_or(Ok(()), |status| Err(failed(status)))
    }

    pub fn busy(&self) -> bool {
        false
    }

    pub fn finish(&mut self) -> Option<Result<Vec<u8>, String>> {
        // Waits until every picture has come out.
        let done = ok(unsafe { self.session.complete_frames(kCMTimeInvalid) }).and_then(|()| self.check());
        Some(done.and_then(|()| {
            let encoded = self.encoded.lock().unwrap_or_else(|e| e.into_inner());
            let [sps, pps] = &encoded.sets;
            mp4::avcc(sps, pps).and_then(|avcc| mp4::write(&self.settings, &avcc, &encoded.samples))
        }))
    }
}

/// `picture` in a pixel buffer of its own.
fn pixels(picture: &I420) -> Result<CFRetained<CVPixelBuffer>, String> {
    let (width, height) = (picture.width as usize, picture.height as usize);
    let mut made = std::ptr::null_mut();
    ok(unsafe {
        CVPixelBufferCreate(
            None,
            width,
            height,
            kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
            None,
            NonNull::from(&mut made),
        )
    })?;
    let made = NonNull::new(made).ok_or("macOS could not make a picture for the video")?;
    // Safety: a created pixel buffer is returned retained.
    let pixels = unsafe { CFRetained::from_raw(made) };
    ok(unsafe { CVPixelBufferLockBaseAddress(&pixels, CVPixelBufferLockFlags(0)) })?;
    let colour = picture.interleaved_colour();
    for (plane, from, rows) in [(0, &picture.y, height), (1, &colour, height / 2)] {
        let to = CVPixelBufferGetBaseAddressOfPlane(&pixels, plane).cast::<u8>();
        let stride = CVPixelBufferGetBytesPerRowOfPlane(&pixels, plane);
        for (row, line) in from.chunks_exact(width).take(rows).enumerate() {
            // Safety: the locked plane has `rows` rows of `stride` bytes, at least `width`.
            unsafe { std::ptr::copy_nonoverlapping(line.as_ptr(), to.add(row * stride), width) };
        }
    }
    ok(unsafe { CVPixelBufferUnlockBaseAddress(&pixels, CVPixelBufferLockFlags(0)) })?;
    Ok(pixels)
}

/// Keeps what one encoded picture holds.
fn take(sample: &CMSampleBuffer, encoded: &mut Encoded) -> Result<(), i32> {
    const NOTHING: i32 = -1;
    if encoded.sets[0].is_empty() {
        let format = unsafe { sample.format_description() }.ok_or(NOTHING)?;
        for (index, set) in encoded.sets.iter_mut().enumerate() {
            let (mut at, mut length) = (std::ptr::null(), 0);
            let status = unsafe {
                CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    &format,
                    index,
                    &mut at,
                    &mut length,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status != 0 || at.is_null() {
                return Err(status);
            }
            // Safety: the description holds the set for as long as it lives.
            *set = unsafe { std::slice::from_raw_parts(at, length) }.to_vec();
        }
    }
    let block = unsafe { sample.data_buffer() }.ok_or(NOTHING)?;
    let mut data = vec![0u8; unsafe { block.data_length() }];
    let to = NonNull::new(data.as_mut_ptr().cast()).ok_or(NOTHING)?;
    let status = unsafe { block.copy_data_bytes(0, data.len(), to) };
    if status != 0 {
        return Err(status);
    }
    let key = mp4::holds_key(&data);
    encoded.samples.push(mp4::Sample { data, key });
    Ok(())
}
