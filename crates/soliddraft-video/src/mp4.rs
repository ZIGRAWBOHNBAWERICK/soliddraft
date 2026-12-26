//! The MP4 file around an H.264 track (ISO 14496-12 and -15): one video track, its
//! pictures in the order they are shown, the index ahead of the pictures so a player can
//! start before it has them all.

use crate::Settings;

/// One encoded picture: its NAL units, each after its length in four bytes.
pub(crate) struct Sample {
    pub data: Vec<u8>,
    /// Whether it can be decoded by itself.
    pub key: bool,
}

/// Ticks of the file's clock for one picture.
const TICKS: u32 = 1000;

/// The file holding `samples`, decoded with `avcc` (the AVC decoder configuration record).
pub(crate) fn write(settings: &Settings, avcc: &[u8], samples: &[Sample]) -> Result<Vec<u8>, String> {
    if samples.is_empty() || avcc.is_empty() {
        return Err("the video encoder gave no pictures".into());
    }
    let data: usize = samples.iter().map(|s| s.data.len()).sum();
    let too_long = || "the video is too large for its file".to_string();
    let media = u32::try_from(data + 8).map_err(|_| too_long())?;
    let ftyp = boxed(b"ftyp", &[b"isom", &0x200u32.to_be_bytes(), b"isom", b"iso2", b"avc1", b"mp41"]);
    // The index says where the pictures start, which is after it: its length does not
    // depend on the number, so it is made once to measure.
    let first = ftyp.len() + movie(settings, avcc, samples, 0).len() + 8;
    let moov = movie(settings, avcc, samples, u32::try_from(first).map_err(|_| too_long())?);
    let mut file = Vec::with_capacity(first + data);
    file.extend(ftyp);
    file.extend(moov);
    file.extend(media.to_be_bytes());
    file.extend(b"mdat");
    for sample in samples {
        file.extend(&sample.data);
    }
    Ok(file)
}

/// The decoder configuration record of a stream with one sequence and one picture
/// parameter set.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn avcc(sps: &[u8], pps: &[u8]) -> Result<Vec<u8>, String> {
    let (Some(&[profile, compatibility, level]), Ok(sps_len), Ok(pps_len)) =
        (sps.get(1..4).and_then(|s| <&[u8; 3]>::try_from(s).ok()), u16::try_from(sps.len()), u16::try_from(pps.len()))
    else {
        return Err("the video encoder gave no usable description of the video".into());
    };
    // Version 1, four bytes of length before each NAL unit, one set of each kind.
    let mut record = vec![1, profile, compatibility, level, 0xff, 0xe1];
    record.extend(sps_len.to_be_bytes());
    record.extend(sps);
    record.push(1);
    record.extend(pps_len.to_be_bytes());
    record.extend(pps);
    // The High profiles also name the colour sampling, 4:2:0 in 8 bits.
    if !matches!(profile, 66 | 77 | 88) {
        record.extend([0xfd, 0xf8, 0xf8, 0]);
    }
    Ok(record)
}

fn boxed(name: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let length = 8 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut out = Vec::with_capacity(length);
    out.extend((length as u32).to_be_bytes());
    out.extend(name);
    for part in parts {
        out.extend_from_slice(part);
    }
    out
}

fn numbers(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// The identity, as movie and track headers hold their transform.
const UNTURNED: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

fn movie(settings: &Settings, avcc: &[u8], samples: &[Sample], first: u32) -> Vec<u8> {
    let count = samples.len() as u32;
    let scale = settings.fps * TICKS;
    let length = count * TICKS;
    let [width, height] = [settings.width, settings.height];
    let size = [(width as u16).to_be_bytes(), (height as u16).to_be_bytes()].concat();

    // Created, changed, clock, length, speed 1, volume 1, the transform and the next track.
    let mut header = numbers(&[0, 0, 0, scale, length, 0x0001_0000]);
    header.extend([1, 0]);
    header.extend([0; 10]);
    header.extend(numbers(&UNTURNED));
    header.extend([0; 24]);
    header.extend(numbers(&[2]));
    let mvhd = boxed(b"mvhd", &[&header]);

    // Enabled and shown; track 1.
    let mut track = numbers(&[7, 0, 0, 1, 0, length, 0, 0, 0, 0]);
    track.extend(numbers(&UNTURNED));
    track.extend(numbers(&[width << 16, height << 16]));
    let tkhd = boxed(b"tkhd", &[&track]);

    // The language is "undetermined".
    let mdhd = boxed(b"mdhd", &[&numbers(&[0, 0, 0, scale, length]), &[0x55, 0xc4, 0, 0]]);
    let hdlr = boxed(b"hdlr", &[&numbers(&[0, 0]), b"vide", &numbers(&[0, 0, 0]), b"VideoHandler\0"]);

    // The description of the pictures: their size at 72 dots an inch, one to a sample, in
    // 24 bit colour.
    let mut entry = vec![0, 0, 0, 0, 0, 0, 0, 1];
    entry.extend([0; 16]);
    entry.extend(&size);
    entry.extend(numbers(&[0x0048_0000, 0x0048_0000, 0]));
    entry.extend([0, 1]);
    entry.extend([0; 32]);
    entry.extend([0, 0x18, 0xff, 0xff]);
    // BT.709 primaries, curve and matrix, limited range.
    let colr = boxed(b"colr", &[b"nclx", &[0, 1, 0, 1, 0, 1, 0]]);
    let avc1 = boxed(b"avc1", &[&entry, &boxed(b"avcC", &[avcc]), &colr]);
    let stsd = boxed(b"stsd", &[&numbers(&[0, 1]), &avc1]);
    let stts = boxed(b"stts", &[&numbers(&[0, 1, count, TICKS])]);
    let keys: Vec<u32> = samples.iter().zip(1..).filter(|(s, _)| s.key).map(|(_, n)| n).collect();
    let stss = boxed(b"stss", &[&numbers(&[0, keys.len() as u32]), &numbers(&keys)]);
    // All the pictures are in one chunk.
    let stsc = boxed(b"stsc", &[&numbers(&[0, 1, 1, count, 1])]);
    let sizes: Vec<u32> = samples.iter().map(|s| s.data.len() as u32).collect();
    let stsz = boxed(b"stsz", &[&numbers(&[0, 0, count]), &numbers(&sizes)]);
    let stco = boxed(b"stco", &[&numbers(&[0, 1, first])]);
    let stbl = boxed(b"stbl", &[&stsd, &stts, &stss, &stsc, &stsz, &stco]);

    let vmhd = boxed(b"vmhd", &[&numbers(&[1, 0, 0])]);
    // The pictures are in this file.
    let url = boxed(b"url ", &[&numbers(&[1])]);
    let dinf = boxed(b"dinf", &[&boxed(b"dref", &[&numbers(&[0, 1]), &url])]);
    let minf = boxed(b"minf", &[&vmhd, &dinf, &stbl]);
    let mdia = boxed(b"mdia", &[&mdhd, &hdlr, &minf]);
    let trak = boxed(b"trak", &[&tkhd, &mdia]);
    boxed(b"moov", &[&mvhd, &trak])
}

/// The NAL units of a stream that marks their starts (Annex B).
#[cfg(target_os = "linux")]
pub(crate) fn annex_b(stream: &[u8]) -> Vec<&[u8]> {
    let starts: Vec<usize> =
        stream.windows(3).enumerate().filter(|(_, w)| *w == [0, 0, 1]).map(|(at, _)| at + 3).collect();
    let ends = starts.iter().skip(1).map(|&next| next - 3).chain(std::iter::once(stream.len()));
    starts
        .iter()
        .zip(ends)
        .map(|(&from, mut to)| {
            // A four byte start code's first zero ends the unit before it.
            while to > from && stream[to - 1] == 0 {
                to -= 1;
            }
            &stream[from..to]
        })
        .filter(|unit| !unit.is_empty())
        .collect()
}

/// A NAL unit's kind: 5 is a picture decoded by itself, 7 and 8 the parameter sets.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn kind(unit: &[u8]) -> u8 {
    unit.first().map_or(0, |b| b & 0x1f)
}

/// Whether units written after their lengths hold a picture decoded by itself.
#[cfg(target_os = "macos")]
pub(crate) fn holds_key(mut units: &[u8]) -> bool {
    while let Some((length, rest)) = units.split_first_chunk::<4>() {
        let length = u32::from_be_bytes(*length) as usize;
        let Some(unit) = rest.get(..length) else { return false };
        if kind(unit) == 5 {
            return true;
        }
        units = &rest[length..];
    }
    false
}
