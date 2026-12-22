//! Pictures players put on the Photo Wall, checked before anyone sees them (`check`).
//!
//! The game sends a WebP from its own encoder: lossy, quality 50 (PhotoWall_Photo_Pattern), 16:9,
//! the rows from the bottom up, now and then with an alpha plane. A file is taken when
//! - it is such a WebP and nothing else: no other chunk, nothing after it, sizes that agree
//! - its frame header has the settings of the game's encoder (`Header::is_the_games`), which a
//!   picture from elsewhere has only when it was made to look like one
//! - it decodes whole, in code without `unsafe`, its size known before any memory is taken
//!
//! What is kept is built anew: the picture's own data in a new file, and a small version of the
//! decoded picture for the lists.

use std::io::Cursor;

use image_webp::{ColorType, EncoderParams, WebPDecoder, WebPEncoder};

/// The largest file taken.
pub const MAX_BYTES: usize = 700_000;
/// The largest and the smallest picture, width and height.
const LARGEST: (u32, u32) = (3840, 2160);
const SMALLEST: (u32, u32) = (320, 180);
/// The small version (PhotoWall_Photo_Pattern), and its quality.
pub const SMALL: (u32, u32) = (320, 180);
const SMALL_QUALITY: u8 = 75;
/// The quantizer the game's quality gives; busy pictures get a little less.
const QUANTIZER: std::ops::RangeInclusive<u32> = 46..=53;

/// A picture as it is kept: both WebP files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Photo {
    pub picture: Vec<u8>,
    pub small: Vec<u8>,
}

/// The picture in an uploaded file, or why it is not taken. Takes a while for a large one: not
/// for the game task.
pub fn check(file: &[u8]) -> Result<Photo, String> {
    if file.len() > MAX_BYTES {
        return Err(format!("{} bytes (at most {MAX_BYTES})", file.len()));
    }
    let frame = frame_of(file)?;
    let header = Header::read(frame).ok_or("no VP8 key frame")?;
    let (width, height) = (header.width, header.height);
    if width > LARGEST.0 || height > LARGEST.1 || width < SMALLEST.0 || height < SMALLEST.1 {
        return Err(format!("{width}x{height}"));
    }
    if (width * 9).abs_diff(height * 16) > 16 {
        return Err(format!("{width}x{height} is not 16:9"));
    }
    if !header.is_the_games() {
        return Err(format!("not from the game's encoder: {header:?}"));
    }
    let picture = webp(frame);
    let rgb = decode(&picture, width, height)?;
    let small = encode(&shrink(&rgb, width as usize, height as usize))?;
    Ok(Photo { picture, small })
}

/// The one VP8 frame of a WebP file that holds nothing else but an alpha plane.
fn frame_of(file: &[u8]) -> Result<&[u8], String> {
    let (head, mut rest) = file.split_at_checked(12).ok_or("too short")?;
    if &head[..4] != b"RIFF" || &head[8..] != b"WEBP" {
        return Err("no WebP".into());
    }
    if le32(&head[4..]) as usize + 8 != file.len() {
        return Err("a file of another length than it says".into());
    }
    let mut chunks = vec![];
    while !rest.is_empty() {
        let (head, body) = rest.split_at_checked(8).ok_or("a broken chunk")?;
        let size = le32(&head[4..]) as usize;
        let (body, after) = body.split_at_checked(size).ok_or("a broken chunk")?;
        rest = match (size % 2, after) {
            (0, after) => after,
            (_, [0, after @ ..]) => after,
            _ => return Err("a chunk without its padding".into()),
        };
        chunks.push((&head[..4], body));
        if chunks.len() > 3 {
            return Err("too many chunks".into());
        }
    }
    match chunks[..] {
        [(b"VP8 ", frame)] | [(b"VP8X", [0x10, ..]), (b"ALPH", _), (b"VP8 ", frame)] => Ok(frame),
        _ => {
            let names = chunks.iter().map(|(name, _)| name.escape_ascii());
            let names: Vec<String> = names.map(|n| n.to_string()).collect();
            Err(format!("chunks {names:?}"))
        }
    }
}

/// A WebP file of one lossy frame.
fn webp(frame: &[u8]) -> Vec<u8> {
    let padding = frame.len() % 2;
    let size = (4 + 8 + frame.len() + padding) as u32;
    let mut out = Vec::with_capacity(size as usize + 8);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(b"WEBPVP8 ");
    out.extend_from_slice(&(frame.len() as u32).to_le_bytes());
    out.extend_from_slice(frame);
    out.resize(out.len() + padding, 0);
    out
}

fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

/// The settings an encoder leaves at the start of a VP8 frame (RFC 6386, 9.1 to 9.6).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Header {
    width: u32,
    height: u32,
    /// Profile, scaling, colour space and clamping: all 0.
    plain: bool,
    /// Four segments of its own, each with its quantizer.
    segments: Option<[i32; 4]>,
    /// The normal loop filter, without sharpness or adjustments.
    filter: bool,
    /// One partition.
    single: bool,
    quantizer: u32,
    /// The luma's and the second-order luma's quantizers are the frame's.
    even: bool,
}

impl Header {
    fn read(frame: &[u8]) -> Option<Self> {
        let (head, data) = frame.split_at_checked(10)?;
        let tag = u32::from(head[0]) | u32::from(head[1]) << 8 | u32::from(head[2]) << 16;
        let (key, shown, first) = (tag & 1 == 0, tag >> 4 & 1 == 1, (tag >> 5) as usize);
        if !key || !shown || head[3..6] != [0x9d, 0x01, 0x2a] {
            return None;
        }
        let side = |at: usize| u32::from(u16::from_le_bytes([head[at], head[at + 1]]));
        let (width, height) = (side(6), side(8));
        let mut bits = Bits::new(data.get(..first)?);
        let colours = bits.number(2);
        let mut segments = None;
        if bits.flag() {
            let (map, values) = (bits.flag(), bits.flag());
            if values {
                let absolute = bits.flag();
                let quantizers = std::array::from_fn(|_| bits.optional(7));
                for _ in 0..4 {
                    bits.optional(6);
                }
                segments = (map && absolute).then_some(quantizers);
            }
            if map {
                for _ in 0..3 {
                    if bits.flag() {
                        bits.number(8);
                    }
                }
            }
        }
        let simple = bits.flag();
        bits.number(6); // The filter's level: the picture's own.
        let sharpness = bits.number(3);
        let adjusted = bits.flag();
        if adjusted && bits.flag() {
            for _ in 0..8 {
                bits.optional(6);
            }
        }
        let partitions = bits.number(2);
        let quantizer = bits.number(7);
        let luma: [i32; 3] = std::array::from_fn(|_| bits.optional(4));
        Some(Self {
            width: width & 0x3fff,
            height: height & 0x3fff,
            plain: tag >> 1 & 7 == 0 && (width | height) >> 14 == 0 && colours == 0,
            segments,
            filter: !simple && sharpness == 0 && !adjusted,
            single: partitions == 0,
            quantizer,
            even: luma == [0; 3],
        })
    }

    /// Whether the game's encoder writes such a frame.
    fn is_the_games(&self) -> bool {
        let coarsest = self.segments.and_then(|s| s.into_iter().max());
        self.plain
            && self.filter
            && self.single
            && self.even
            && QUANTIZER.contains(&self.quantizer)
            && coarsest == Some(self.quantizer as i32)
    }
}

/// VP8's arithmetic decoder (RFC 6386, 7.3), for the header's even-odds bits; past the end it
/// reads zeros.
struct Bits<'a> {
    data: std::slice::Iter<'a, u8>,
    value: u32,
    range: u32,
    /// Bits shifted out of the value's low byte.
    used: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        let mut data = data.iter();
        let mut next = || u32::from(data.next().copied().unwrap_or(0));
        let value = next() << 8 | next();
        Self {
            data,
            value,
            range: 255,
            used: 0,
        }
    }

    fn flag(&mut self) -> bool {
        let split = 1 + ((self.range - 1) >> 1);
        let set = self.value >= split << 8;
        if set {
            self.range -= split;
            self.value -= split << 8;
        } else {
            self.range = split;
        }
        while self.range < 128 {
            self.value <<= 1;
            self.range <<= 1;
            self.used += 1;
            if self.used == 8 {
                self.used = 0;
                self.value |= u32::from(self.data.next().copied().unwrap_or(0));
            }
        }
        set
    }

    fn number(&mut self, bits: u32) -> u32 {
        (0..bits).fold(0, |n, _| n << 1 | u32::from(self.flag()))
    }

    /// A signed number behind a flag, 0 without it.
    fn optional(&mut self, bits: u32) -> i32 {
        if !self.flag() {
            return 0;
        }
        let n = self.number(bits) as i32;
        if self.flag() { -n } else { n }
    }
}

fn decode(picture: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut decoder = WebPDecoder::new(Cursor::new(picture)).map_err(|e| e.to_string())?;
    let mut rgb = vec![0; (width * height * 3) as usize];
    decoder.read_image(&mut rgb).map_err(|e| e.to_string())?;
    Ok(rgb)
}

/// The picture at SMALL, each pixel the mean of those it stands for.
fn shrink(rgb: &[u8], width: usize, height: usize) -> Vec<u8> {
    let (w, h) = (SMALL.0 as usize, SMALL.1 as usize);
    let mut out = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        let rows = y * height / h..(y + 1) * height / h;
        for x in 0..w {
            let columns = x * width / w..(x + 1) * width / w;
            let mut sum = [0u32; 3];
            for row in rows.clone() {
                let from = (row * width + columns.start) * 3;
                for pixel in rgb[from..from + columns.len() * 3].as_chunks::<3>().0 {
                    for (s, v) in sum.iter_mut().zip(pixel) {
                        *s += u32::from(*v);
                    }
                }
            }
            let n = (rows.len() * columns.len()) as u32;
            out.extend(sum.map(|s| ((s + n / 2) / n) as u8));
        }
    }
    out
}

fn encode(small: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = vec![];
    let mut encoder = WebPEncoder::new(&mut out);
    let mut params = EncoderParams::default();
    (params.use_lossy, params.lossy_quality) = (true, SMALL_QUALITY);
    encoder.set_params(params);
    encoder
        .encode(small, SMALL.0, SMALL.1, ColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}
