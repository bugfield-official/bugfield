//! The check of uploaded pictures (bugfield::photo): the game's own are kept as they are, and
//! everything else about a file is refused or left out. The pictures in tests/files are made up,
//! written by the encoder the game uses at its quality.

use bugfield::photo::{MAX_BYTES, Photo, SMALL, check};
use image_webp::{ColorType, EncoderParams, WebPDecoder, WebPEncoder};

const PHOTO: &[u8] = include_bytes!("../files/photo.webp");
const WITH_ALPHA: &[u8] = include_bytes!("../files/photo-alpha.webp");

fn chunk(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = name.to_vec();
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body);
    out.resize(out.len() + body.len() % 2, 0);
    out
}

fn webp(chunks: &[Vec<u8>]) -> Vec<u8> {
    let body = chunks.concat();
    let mut out = b"RIFF".to_vec();
    out.extend((body.len() as u32 + 4).to_le_bytes());
    out.extend(b"WEBP");
    out.extend(body);
    out
}

/// The chunks of a file: name and content.
fn chunks(file: &[u8]) -> Vec<([u8; 4], Vec<u8>)> {
    let (mut at, mut out) = (12, vec![]);
    while at < file.len() {
        let size = u32::from_le_bytes(file[at + 4..at + 8].try_into().unwrap()) as usize;
        let name = file[at..at + 4].try_into().unwrap();
        out.push((name, file[at + 8..at + 8 + size].to_vec()));
        at += 8 + size + size % 2;
    }
    out
}

fn frame() -> Vec<u8> {
    chunks(PHOTO)[0].1.clone()
}

fn pixels(file: &[u8]) -> ((u32, u32), Vec<u8>) {
    let mut decoder = WebPDecoder::new(std::io::Cursor::new(file)).unwrap();
    let mut out = vec![0; decoder.output_buffer_size().unwrap()];
    decoder.read_image(&mut out).unwrap();
    (decoder.dimensions(), out)
}

fn refused(file: &[u8], why: &str) {
    let said = check(file).expect_err(why);
    assert!(said.contains(why), "{said:?} is not about {why:?}");
}

/// The game's picture is kept byte for byte, with a small version that shows the same, the same
/// way up.
#[test]
fn a_picture_of_the_game_is_kept_with_a_small_version() {
    let Photo { picture, small } = check(PHOTO).unwrap();
    assert_eq!(picture, PHOTO);
    let ((w, h), full) = pixels(&picture);
    let (size, tiny) = pixels(&small);
    assert_eq!(size, SMALL);
    assert!(small.len() < 20_000, "{} bytes", small.len());
    let (across, down) = (w / size.0, h / size.1);
    assert_eq!((across, down), (2, 2));
    let mut off = 0u64;
    for y in 0..size.1 {
        for x in 0..size.0 {
            let mean: u32 = (0..down)
                .flat_map(|dy| (0..across).map(move |dx| (dx, dy)))
                .map(|(dx, dy)| {
                    u32::from(full[(((y * down + dy) * w + x * across + dx) * 3) as usize])
                })
                .sum::<u32>()
                / (across * down);
            off += u64::from(mean.abs_diff(tiny[((y * size.0 + x) * 3) as usize].into()));
        }
    }
    let mean_off = off / u64::from(size.0 * size.1);
    assert!(mean_off < 8, "{mean_off} off on average");
}

/// An alpha plane is left out; the picture itself stays the same.
#[test]
fn an_alpha_plane_is_left_out() {
    let theirs = chunks(WITH_ALPHA);
    let names: Vec<_> = theirs.iter().map(|(name, _)| name).collect();
    assert_eq!(names, [b"VP8X", b"ALPH", b"VP8 "]);
    let kept = check(WITH_ALPHA).unwrap().picture;
    assert_eq!(chunks(&kept), [(*b"VP8 ", theirs[2].1.clone())]);
}

/// Anything beside the picture in the file refuses it: metadata, a second picture, bytes after
/// the end, sizes that do not agree.
#[test]
fn nothing_else_may_be_in_the_file() {
    let picture = chunk(b"VP8 ", &frame());
    let extended = |flags: u8| {
        let mut head = vec![flags, 0, 0, 0];
        head.extend([0x7f, 2, 0, 0x67, 1, 0]);
        chunk(b"VP8X", &head)
    };
    let alpha = chunk(b"ALPH", &chunks(WITH_ALPHA)[1].1);
    for (file, why) in [
        (
            webp(&[picture.clone(), chunk(b"EXIF", b"where it was taken")]),
            "EXIF",
        ),
        (
            webp(&[extended(0x08), picture.clone(), chunk(b"EXIF", b"x")]),
            "EXIF",
        ),
        (
            webp(&[extended(0x04), picture.clone(), chunk(b"XMP ", b"who")]),
            "XMP",
        ),
        (
            webp(&[extended(0x20), chunk(b"ICCP", b"x"), picture.clone()]),
            "ICCP",
        ),
        (webp(&[picture.clone(), picture.clone()]), "VP8"),
        (webp(&[extended(0x10), picture.clone()]), "VP8X"),
        (
            webp(&[extended(0x12), alpha.clone(), picture.clone()]),
            "ALPH",
        ),
        (webp(&[picture.clone(), chunk(b"ABCD", b"")]), "ABCD"),
        (
            webp(&[extended(0x10), alpha, picture.clone(), chunk(b"EXIF", b"x")]),
            "too many chunks",
        ),
        (webp(&[]), "chunks []"),
        ([PHOTO, b"more"].concat(), "another length"),
        (PHOTO[..PHOTO.len() - 2].to_vec(), "another length"),
        (
            webp(&[picture[..picture.len() - 2].to_vec()]),
            "a broken chunk",
        ),
        (webp(&[picture.clone(), b"ABC".to_vec()]), "a broken chunk"),
        (
            webp(&[picture, chunk(b"ABCD", b"x")[..9].to_vec()]),
            "padding",
        ),
    ] {
        refused(&file, why);
    }
}

/// Other formats, whatever they are called.
#[test]
fn other_files_are_refused() {
    let mut avi = PHOTO.to_vec();
    avi[8..12].copy_from_slice(b"AVI ");
    for file in [
        &b"\x89PNG\r\n\x1a\n0000000000000000"[..],
        b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00",
        b"GIF89a\x01\x00\x01\x00\x00\x00\x00",
        b"<svg xmlns='http://www.w3.org/2000/svg'><script/></svg>",
        b"MZ\x90\x00\x03\x00\x00\x00\x04\x00\x00\x00\xff\xff",
        &avi,
    ] {
        refused(file, "no WebP");
    }
    refused(b"", "too short");
    refused(b"RIFF", "too short");
    refused(&vec![0; MAX_BYTES + 1], "bytes (at most");
}

/// A picture of the right size from another encoder, or from the game's at another quality.
#[test]
fn pictures_from_elsewhere_are_refused() {
    let (w, h) = (640, 360);
    let rgb: Vec<u8> = (0..w * h * 3).map(|i| (i / 7 % 251) as u8).collect();
    let write = |params: EncoderParams| {
        let mut out = vec![];
        let mut encoder = WebPEncoder::new(&mut out);
        encoder.set_params(params);
        encoder.encode(&rgb, w, h, ColorType::Rgb8).unwrap();
        out
    };
    refused(&write(EncoderParams::default()), "VP8L");
    for quality in [10, 50, 75, 100] {
        let mut params = EncoderParams::default();
        (params.use_lossy, params.lossy_quality) = (true, quality);
        refused(&write(params), "not from the game's encoder");
    }
    for other in [
        &include_bytes!("../files/photo-q30.webp")[..],
        include_bytes!("../files/photo-q80.webp"),
    ] {
        refused(other, "not from the game's encoder");
    }
}

/// The size in the frame decides before anything is decoded.
#[test]
fn the_size_is_checked_first() {
    let sized = |w: u16, h: u16| {
        let mut frame = frame();
        frame[6..8].copy_from_slice(&w.to_le_bytes());
        frame[8..10].copy_from_slice(&h.to_le_bytes());
        webp(&[chunk(b"VP8 ", &frame)])
    };
    refused(&sized(16_383, 9_215), "16383x9215");
    refused(&sized(3_842, 2_161), "3842x2161");
    refused(&sized(304, 171), "304x171");
    refused(&sized(0, 0), "0x0");
    for (w, h) in [
        (640, 480),
        (360, 640),
        (1080, 1080),
        (2560, 1080),
        (640, 363),
    ] {
        refused(&sized(w, h), "is not 16:9");
    }
    // Scaling asked of the viewer.
    refused(&sized(640 | 1 << 14, 360), "not from the game's encoder");
}

/// Damaged data is refused or decodes to some picture; it never ends the check.
#[test]
fn damaged_pictures_never_break_the_check() {
    let whole = frame();
    let mut hidden = whole.clone();
    hidden[0] &= !0x10; // Not to be shown
    refused(&webp(&[chunk(b"VP8 ", &hidden)]), "no VP8 key frame");
    let mut between = whole.clone();
    between[0] |= 1; // Not a key frame
    refused(&webp(&[chunk(b"VP8 ", &between)]), "no VP8 key frame");
    for length in [0, 1, 9, 10, 11, 40, whole.len() / 4] {
        let cut = webp(&[chunk(b"VP8 ", &whole[..length])]);
        assert!(check(&cut).is_err(), "cut to {length} bytes");
    }
    for at in (0..whole.len()).step_by(23) {
        let mut damaged = whole.clone();
        damaged[at] ^= 0x5a;
        let file = webp(&[chunk(b"VP8 ", &damaged)]);
        if let Ok(kept) = check(&file) {
            assert_eq!(pixels(&kept.small).0, SMALL);
        }
    }
}
