//! A clip made by this system's own encoder; on Linux by Cisco's binary, downloaded from
//! Cisco as the app downloads it, and decoded again with it.

#![cfg(any(target_os = "linux", target_os = "macos", windows))]

use soliddraft_video::{Settings, Video};

const SIZE: Settings = Settings { width: 320, height: 180, fps: 30 };

/// Red on the left of the middle, blue on the right, with a white bar that moves.
fn picture(number: u32) -> Vec<u8> {
    let bar = number * 8;
    (0..SIZE.width * SIZE.height)
        .flat_map(|at| {
            let x = at % SIZE.width;
            let colour = match x {
                x if x >= bar && x < bar + 8 => [255, 255, 255],
                x if x < SIZE.width / 2 => [200, 30, 40],
                _ => [20, 60, 180],
            };
            [colour[0], colour[1], colour[2], 255]
        })
        .collect()
}

fn made(mut video: Video) -> Vec<u8> {
    for number in 0..30 {
        video.push(&picture(number)).unwrap();
    }
    video.finish().expect("a native encoder is done at once").unwrap()
}

/// The 32 bit number `after` bytes past the box called `name`'s name.
fn read(file: &[u8], name: &[u8; 4], after: usize) -> u32 {
    let at = file.windows(4).position(|w| w == name).unwrap_or_else(|| panic!("no box {name:?}"));
    u32::from_be_bytes(file[at + 4 + after..at + 8 + after].try_into().unwrap())
}

/// An MP4 of one H.264 track with the thirty pictures.
fn check(file: &[u8]) {
    assert_eq!(&file[4..8], b"ftyp");
    assert!(file.windows(4).any(|w| w == b"avcC"), "not an H.264 track");
    // Version and flags, the size every sample has or none, then their number.
    assert_eq!(read(file, b"stsz", 8), 30);
}

#[cfg(not(target_os = "linux"))]
#[test]
fn a_clip_is_an_mp4_of_its_pictures() {
    check(&made(Video::new(SIZE).unwrap()));
}

#[cfg(target_os = "linux")]
#[test]
fn a_clip_is_an_mp4_of_its_pictures() {
    use openh264::decoder::{Decoder, DecoderConfig};
    use openh264::formats::YUVSource;
    use soliddraft_video::{Status, cisco::Store};

    let folder = std::env::temp_dir().join(format!("soliddraft-video-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    let store = Store { folder: folder.clone() };
    assert_eq!(store.status(), Status::Missing);
    assert!(Video::with_store(SIZE, &store).is_err(), "nothing is downloaded unasked");
    store.install().unwrap();
    store.set_on(false).unwrap();
    assert_eq!(store.status(), Status::Off);
    assert!(Video::with_store(SIZE, &store).is_err(), "turned off, it is not used");
    store.set_on(true).unwrap();
    let file = made(Video::with_store(SIZE, &store).unwrap());
    check(&file);

    // The pictures as the file's index finds them, each NAL unit with its start marked, led
    // by the parameter sets of its description.
    let library = std::fs::read_dir(&folder).unwrap().next().unwrap().unwrap().path();
    let api = openh264::OpenH264API::from_blob_path(library).unwrap();
    let mut decoder = Decoder::with_api_config(api, DecoderConfig::new()).unwrap();
    let marked = |unit: &[u8]| [&[0, 0, 0, 1], unit].concat();
    let record = file.windows(4).position(|w| w == b"avcC").unwrap() + 4;
    let sets = &file[record..];
    let sps = usize::from(u16::from_be_bytes([sets[6], sets[7]]));
    let pps = usize::from(u16::from_be_bytes([sets[9 + sps], sets[10 + sps]]));
    let mut stream = [marked(&sets[8..8 + sps]), marked(&sets[11 + sps..11 + sps + pps])].concat();
    let mut at = read(&file, b"stco", 8) as usize;
    let sizes = file.windows(4).position(|w| w == b"stsz").unwrap() + 16;
    let (mut decoded, mut last) = (0, Vec::new());
    for n in 0..30 {
        let size = u32::from_be_bytes(file[sizes + 4 * n..sizes + 4 * n + 4].try_into().unwrap()) as usize;
        let mut units = &file[at..at + size];
        at += size;
        while !units.is_empty() {
            let length = u32::from_be_bytes(units[..4].try_into().unwrap()) as usize;
            stream.extend(marked(&units[4..4 + length]));
            units = &units[4 + length..];
        }
        if let Some(found) = decoder.decode(&stream).unwrap() {
            assert_eq!(found.dimensions(), (320, 180));
            let mut rgb = vec![0; 320 * 180 * 3];
            found.write_rgb8(&mut rgb);
            (decoded, last) = (decoded + 1, rgb);
        }
        stream.clear();
    }
    assert!(decoded >= 29, "{decoded} pictures came back");
    // The decoder reads the colours as BT.601 whatever the file says, so only their kind is
    // checked: red stays red, blue blue and the bar white.
    let colour = |x: usize| <[u8; 3]>::try_from(&last[(90 * 320 + x) * 3..][..3]).unwrap();
    let [red, blue, bar] = [colour(40), colour(280), colour(29 * 8 + 4)];
    assert!(red[0] > 150 && red[2] < 90, "{red:?}");
    assert!(blue[2] > 130 && blue[0] < 70, "{blue:?}");
    assert!(bar.iter().all(|&c| c > 220), "{bar:?}");
    store.remove().unwrap();
    assert_eq!(store.status(), Status::Missing);
    std::fs::remove_dir_all(&folder).unwrap();
}
