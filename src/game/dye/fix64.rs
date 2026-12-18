//! The client's fixed-point numbers, `Inutan.Fix64`: FixedMath.Net's Fix64 (32.32 bits in an
//! i64, saturating operators, table sine) with an `E` constant added. The client works out a
//! random dye's colours with them (swirl.rs), so the server does the same arithmetic, bit for
//! bit: every operator below follows the client's code.

use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Fix64(pub i64);

pub const ONE: Fix64 = Fix64(1 << 32);
pub const ZERO: Fix64 = Fix64(0);
const MAX: i64 = i64::MAX;
const MIN: i64 = i64::MIN;
const PI: i64 = 0x3_243F_6A88;
const PI_OVER_2: i64 = 0x1_921F_B544;
const PI_TIMES_2: i64 = 0x6_487E_D511;
/// e (the client's addition to FixedMath.Net).
pub const E: Fix64 = Fix64(0x2_B7E1_5162);
const LN2: i64 = 0xB172_17F7;
const LOG2_MAX: i64 = 0x1F_0000_0000;
const LOG2_MIN: i64 = -0x20_0000_0000;
/// Sine table entries over [0, pi/2].
const LUT_SIZE: usize = (PI_OVER_2 >> 15) as usize;

impl Fix64 {
    pub fn from_int(n: i32) -> Self {
        Fix64(i64::from(n) << 32)
    }

    /// `(Fix64)(long)(value * 2^32)`, as the client converts a double.
    pub fn from_f64(value: f64) -> Self {
        Fix64((value * 4294967296.0) as i64)
    }

    /// The client's `(long)(value * 2^32f)` of a float (cvttss2si).
    pub fn from_f32(value: f32) -> Self {
        Fix64((value * 4294967296.0f32) as i64)
    }

    /// The whole part, rounded down (`(int)` of a Fix64).
    pub fn int(self) -> i64 {
        self.0 >> 32
    }

    pub fn sign(self) -> i32 {
        self.0.signum() as i32
    }

    fn floor(self) -> Self {
        Fix64(self.0 & !0xFFFF_FFFF)
    }

    /// The fractional part, in [0, 1) (SwirlNoiseGenHelperFixed::RepeatedUV).
    pub fn fract(self) -> Self {
        let f = self - self.floor();
        if f < ZERO { f + ONE } else { f }
    }

    fn round(self) -> Self {
        let frac = self.0 & 0xFFFF_FFFF;
        let whole = self.floor();
        match frac.cmp(&0x8000_0000) {
            std::cmp::Ordering::Less => whole,
            std::cmp::Ordering::Greater => whole + ONE,
            std::cmp::Ordering::Equal if whole.0 & ONE.0 == 0 => whole,
            std::cmp::Ordering::Equal => whole + ONE,
        }
    }

    pub fn abs(self) -> Self {
        Fix64(if self.0 == MIN { MAX } else { self.0.abs() })
    }

    /// Multiplication without the overflow checks (FastMul).
    fn fast_mul(self, o: Self) -> Self {
        let (x, y) = (self.0, o.0);
        let (xlo, xhi) = (x & 0xFFFF_FFFF, x >> 32);
        let (ylo, yhi) = (y & 0xFFFF_FFFF, y >> 32);
        let lolo = (xlo as u64).wrapping_mul(ylo as u64);
        Fix64(
            ((lolo >> 32) as i64)
                .wrapping_add(xlo.wrapping_mul(yhi))
                .wrapping_add(xhi.wrapping_mul(ylo))
                .wrapping_add(xhi.wrapping_mul(yhi).wrapping_shl(32)),
        )
    }

    /// Division; None for a zero divisor (the client throws DivideByZeroException).
    pub fn checked_div(self, o: Self) -> Option<Self> {
        let (x, y) = (self.0, o.0);
        if y == 0 {
            return None;
        }
        let mut rem = x.unsigned_abs();
        let mut divider = y.unsigned_abs();
        let mut quotient = 0u64;
        let mut bit_pos: i32 = 64 / 2 + 1;
        while divider & 0xF == 0 && bit_pos >= 4 {
            divider >>= 4;
            bit_pos -= 4;
        }
        while rem != 0 && bit_pos >= 0 {
            let shift = (rem.leading_zeros() as i32).min(bit_pos);
            rem <<= shift;
            bit_pos -= shift;
            let d = rem / divider;
            rem %= divider;
            quotient = quotient.wrapping_add(d << bit_pos);
            if d & !(u64::MAX >> bit_pos) != 0 {
                return Some(Fix64(if (x ^ y) >= 0 { MAX } else { MIN }));
            }
            rem <<= 1;
            bit_pos -= 1;
        }
        quotient = quotient.wrapping_add(1);
        let result = (quotient >> 1) as i64;
        Some(Fix64(if (x ^ y) < 0 { -result } else { result }))
    }

    pub fn sqrt(self) -> Self {
        let mut num = self.0.max(0) as u64;
        let mut result = 0u64;
        let mut bit = 1u64 << 62;
        while bit > num {
            bit >>= 2;
        }
        for i in 0..2 {
            while bit != 0 {
                if num >= result + bit {
                    num -= result + bit;
                    result = (result >> 1) + bit;
                } else {
                    result >>= 1;
                }
                bit >>= 2;
            }
            if i == 0 {
                if num > (1u64 << 32) - 1 {
                    num -= result;
                    num = (num << 32).wrapping_sub(0x8000_0000);
                    result = (result << 32).wrapping_add(0x8000_0000);
                } else {
                    num <<= 32;
                    result <<= 32;
                }
                bit = 1u64 << 30;
            }
        }
        if num > result {
            result += 1;
        }
        Fix64(result as i64)
    }

    pub fn sin(self) -> Self {
        let lut = sin_lut();
        let (clamped, flip_h, flip_v) = clamp_sin(self.0);
        let raw_index = Fix64(clamped).fast_mul(lut_interval());
        let rounded = raw_index.round();
        let error = Fix64(raw_index.0.wrapping_sub(rounded.0));
        let i = rounded.int() as usize;
        let step = error.sign();
        let last = (lut.len() - 1) as i64;
        // The entry next to the nearest one, held inside the table at its ends.
        let at = |k: i64| lut[k.clamp(0, last) as usize];
        let (nearest, second) = if flip_h {
            (at(last - i as i64), at(last - i as i64 - i64::from(step)))
        } else {
            (at(i as i64), at(i as i64 + i64::from(step)))
        };
        let delta = error.fast_mul(Fix64((nearest - second).abs())).0;
        let value = nearest + if flip_h { -delta } else { delta };
        Fix64(if flip_v { -value } else { value })
    }

    pub fn cos(self) -> Self {
        let x = self.0;
        Fix64(x + if x > 0 { -PI - PI_OVER_2 } else { PI_OVER_2 }).sin()
    }

    fn log2(self) -> Self {
        let mut b: i64 = 1 << 31;
        let mut y: i64 = 0;
        let mut raw = self.0;
        while raw < ONE.0 {
            raw <<= 1;
            y -= ONE.0;
        }
        while raw >= ONE.0 << 1 {
            raw >>= 1;
            y += ONE.0;
        }
        let mut z = Fix64(raw);
        for _ in 0..32 {
            z = z.fast_mul(z);
            if z.0 >= ONE.0 << 1 {
                z = Fix64(z.0 >> 1);
                y += b;
            }
            b >>= 1;
        }
        Fix64(y)
    }

    fn pow2(self) -> Self {
        let mut x = self;
        if x.0 == 0 {
            return ONE;
        }
        let negative = x.0 < 0;
        if negative {
            x = -x;
        }
        let inverse = |v: Fix64| ONE.checked_div(v).unwrap_or(Fix64(MAX));
        if x == ONE {
            let two = Fix64::from_int(2);
            return if negative { inverse(two) } else { two };
        }
        if x.0 >= LOG2_MAX {
            return if negative {
                inverse(Fix64(MAX))
            } else {
                Fix64(MAX)
            };
        }
        if x.0 <= LOG2_MIN {
            return if negative { Fix64(MAX) } else { ZERO };
        }
        let whole = x.int();
        x = Fix64(x.0 & 0xFFFF_FFFF);
        let (mut result, mut term) = (ONE, ONE);
        let mut i = 1;
        while term.0 != 0 {
            term = x
                .fast_mul(term)
                .fast_mul(Fix64(LN2))
                .checked_div(Fix64::from_int(i))
                .unwrap_or(ZERO);
            result = result + term;
            i += 1;
        }
        result = Fix64(result.0.wrapping_shl(whole as u32));
        if negative { inverse(result) } else { result }
    }

    /// `base` to the power `self`; None where the client throws (0 to a negative power, or a
    /// non-positive base's Log2).
    pub fn pow_of(self, base: Fix64) -> Option<Self> {
        if base == ONE || self.0 == 0 {
            return Some(ONE);
        }
        if base.0 <= 0 {
            return (base.0 == 0 && self.0 >= 0).then_some(ZERO);
        }
        Some((self * base.log2()).pow2())
    }
}

impl std::ops::Add for Fix64 {
    type Output = Self;

    fn add(self, o: Self) -> Self {
        let (x, y) = (self.0, o.0);
        let sum = x.wrapping_add(y);
        if (!(x ^ y) & (x ^ sum)) < 0 {
            return Fix64(if x > 0 { MAX } else { MIN });
        }
        Fix64(sum)
    }
}

impl std::ops::Sub for Fix64 {
    type Output = Self;

    fn sub(self, o: Self) -> Self {
        let (x, y) = (self.0, o.0);
        let diff = x.wrapping_sub(y);
        if ((x ^ y) & (x ^ diff)) < 0 {
            return Fix64(if x < 0 { MIN } else { MAX });
        }
        Fix64(diff)
    }
}

impl std::ops::Neg for Fix64 {
    type Output = Self;

    fn neg(self) -> Self {
        Fix64(if self.0 == MIN { MAX } else { -self.0 })
    }
}

impl std::ops::Mul for Fix64 {
    type Output = Self;

    fn mul(self, o: Self) -> Self {
        let (x, y) = (self.0, o.0);
        let (xlo, xhi) = (x & 0xFFFF_FFFF, x >> 32);
        let (ylo, yhi) = (y & 0xFFFF_FFFF, y >> 32);
        let lolo = (xlo as u64).wrapping_mul(ylo as u64);
        let lohi = xlo.wrapping_mul(yhi);
        let hilo = xhi.wrapping_mul(ylo);
        let hihi = xhi.wrapping_mul(yhi);
        let mut overflow = false;
        let mut add = |a: i64, b: i64| {
            let s = a.wrapping_add(b);
            overflow |= (a ^ b ^ s) < 0;
            s
        };
        let sum = add((lolo >> 32) as i64, lohi);
        let sum = add(sum, hilo);
        let sum = add(sum, hihi.wrapping_shl(32));
        let same_signs = (x ^ y) >= 0;
        if same_signs {
            if sum < 0 || (overflow && x > 0) {
                return Fix64(MAX);
            }
        } else if sum > 0 {
            return Fix64(MIN);
        }
        let top_carry = hihi >> 32;
        if top_carry != 0 && top_carry != -1 {
            return Fix64(if same_signs { MAX } else { MIN });
        }
        if !same_signs {
            let (pos, neg) = if x > y { (x, y) } else { (y, x) };
            if sum > neg && neg < -ONE.0 && pos > ONE.0 {
                return Fix64(MIN);
            }
        }
        Fix64(sum)
    }
}

/// ClampSinValue: the angle in [0, pi/2] and whether it was mirrored horizontally / vertically.
fn clamp_sin(angle: i64) -> (i64, bool, bool) {
    const LARGE_PI: i64 = 0x6487_ED51_10B4_611A;
    let mut c = angle;
    for i in 0..29 {
        c %= LARGE_PI >> i;
    }
    if angle < 0 {
        c += PI_TIMES_2;
    }
    let flip_v = c >= PI;
    let mut clamped_pi = c;
    if clamped_pi >= PI {
        clamped_pi -= (clamped_pi as u64 / PI as u64) as i64 * PI;
    }
    let flip_h = clamped_pi >= PI_OVER_2;
    let clamped = if flip_h {
        clamped_pi - PI_OVER_2
    } else {
        clamped_pi
    };
    (clamped, flip_h, flip_v)
}

/// The client's sine table: `(long)(sin(i * pi/2 / (N-1)) * 2^32)` for i in 0..N, which is
/// what its metadata holds (global-metadata.dat).
fn sin_lut() -> &'static [i64] {
    static LUT: OnceLock<Vec<i64>> = OnceLock::new();
    LUT.get_or_init(|| {
        (0..LUT_SIZE)
            .map(|i| {
                let angle = i as f64 * std::f64::consts::PI * 0.5 / (LUT_SIZE - 1) as f64;
                (angle.sin() * 4294967296.0) as i64
            })
            .collect()
    })
}

/// (N-1) / (pi/2), the table index of an angle.
fn lut_interval() -> Fix64 {
    static I: OnceLock<Fix64> = OnceLock::new();
    *I.get_or_init(|| {
        Fix64::from_int((LUT_SIZE - 1) as i32)
            .checked_div(Fix64(PI_OVER_2))
            .expect("pi/2 is not zero")
    })
}
