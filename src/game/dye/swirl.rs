//! A random dye's colours, worked out as the client does: SwirlNoiseGenHelperFixed (CalcColor,
//! GetSwirledUV, Swirl, ColorPower) and UIFashionSystem::GetRandomColors.
//!
//! The server picks 64 numbers and a palette picture (OutfitDyeParam); the client turns them
//! into 16 swirls `[centre x, centre y, strength, radius]` that twist the picture, and offers
//! the colours at `CANDIDATES` points across the row the player chose (uvy). The colour the
//! server answers must be one of those, so this follows the client's fixed-point code exactly
//! (fix64.rs): a candidate, rounded from the float colour times 255.

use super::fix64::{E, Fix64};
use crate::gamedata::dye::Palette;

/// Colours offered per row (ClientConstConfigAsset.SwirlCount, 5 in the shipped client).
pub const CANDIDATES: u32 = 5;
/// Numbers per swirl, and swirls.
const PER_SWIRL: usize = 4;
pub const PARAMS: usize = 64;
/// The helper's strength and radius scales (its constructor: 5.0 and 0.5).
const ROTATE: Fix64 = Fix64(5 << 32);
const RADIUS: Fix64 = Fix64(0x8000_0000);

type Uv = (Fix64, Fix64);

#[derive(Debug, Clone, Copy)]
struct Swirl {
    centre: Uv,
    strength: Fix64,
    radius: Fix64,
    sign: i32,
}

fn swirls(params: &[f64]) -> Option<Vec<Swirl>> {
    if params.len() != PARAMS {
        return None;
    }
    Some(
        params
            .chunks(PER_SWIRL)
            .map(|p| {
                let [x, y, s, r] = [p[0], p[1], p[2], p[3]].map(Fix64::from_f64);
                Swirl {
                    centre: (x, y),
                    strength: ROTATE * s.abs(),
                    radius: RADIUS * r,
                    sign: s.sign(),
                }
            })
            .collect(),
    )
}

/// One swirl's twist of a point; None where the client divides by zero (a radius of 0).
fn twist(uv: Uv, s: &Swirl) -> Option<Uv> {
    let d = (uv.0 - s.centre.0, uv.1 - s.centre.1);
    let dist = (d.0 * d.0 + d.1 * d.1).sqrt();
    let falloff = (-dist).checked_div(s.radius)?.pow_of(E)?;
    let strength = s.strength * falloff;
    let near = dist.min(s.radius).checked_div(s.radius)?;
    let angle = -strength * near + strength;
    let angle = angle * Fix64::from_int(s.sign);
    let (cos, sin) = (angle.cos(), angle.sin());
    let turned = (cos * d.0 + -sin * d.1, sin * d.0 + cos * d.1);
    Some((turned.0 + s.centre.0, turned.1 + s.centre.1))
}

/// The colour at `uv`, as floats in [0, 1] (CalcColor).
fn colour(swirls: &[Swirl], palette: &Palette, uv: Uv) -> Option<[f32; 3]> {
    let mut at = uv;
    for s in swirls {
        at = twist(at, s)?;
    }
    let pixel = |v: Fix64, size: u32| {
        (v.fract() * Fix64::from_int(size as i32))
            .int()
            .clamp(0, i64::from(size) - 1) as u32
    };
    let rgb = palette.pixel(pixel(at.0, palette.width), pixel(at.1, palette.height));
    // ColorPower: each channel to the power 1.5 - 1.3 y (y the row, before the swirls).
    let y = (uv.1.0 as f32) * 2.328_306_4e-10_f32;
    let power = y.clamp(0.0, 1.0) * -1.3 + 1.5;
    Some(rgb.map(|c| (f32::from(c) / 255.0).powf(power)))
}

/// The colours the client offers for row `uvy`, as the 0-255 values the server answers. None
/// when the numbers are not 64 or would make the client divide by zero.
pub fn candidates(params: &[f64], palette: &Palette, uvy: f32) -> Option<Vec<[u8; 3]>> {
    let swirls = swirls(params)?;
    let y = Fix64::from_f32(uvy);
    (0..CANDIDATES)
        .map(|i| {
            let x = Fix64::from_f32((i + 1) as f32 / (CANDIDATES + 1) as f32);
            let c = colour(&swirls, palette, (x, y))?;
            Some(c.map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8))
        })
        .collect()
}

/// Whether the client can use these numbers: 64 of them, and no swirl with a zero radius.
pub fn usable(params: &[f64]) -> bool {
    swirls(params).is_some_and(|s| s.iter().all(|w| w.radius != Fix64(0)))
}
