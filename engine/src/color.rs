//! Color conversions. Pixels are linear light, sRGB primaries, f32, unless a name says "encoded".
use std::sync::OnceLock;

pub type Px = [f32; 3];
pub const LUMA: Px = [0.2126, 0.7152, 0.0722];

#[inline(always)]
pub fn luma(p: Px) -> f32 {
    p[0] * LUMA[0] + p[1] * LUMA[1] + p[2] * LUMA[2]
}

fn exact_linear(v: f32) -> f32 {
    if v <= 0.04045 { v.max(0.0) / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn exact_encoded(v: f32) -> f32 {
    if v <= 0.0031308 { v.max(0.0) * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

const N: usize = 4096;
const ENC_N: usize = 16384;
const ENC_MAX: f32 = 2.0;

pub struct Tables {
    lin: Vec<f32>,
    enc: Vec<f32>,
    pub lin8: Vec<f32>,
    pub lin16: Vec<f32>,
}

pub fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| Tables {
        lin: (0..=N + 1).map(|i| exact_linear(i as f32 / N as f32)).collect(),
        enc: (0..=ENC_N + 1).map(|i| exact_encoded(i as f32 / ENC_N as f32 * ENC_MAX)).collect(),
        lin8: (0..256).map(|i| exact_linear(i as f32 / 255.0)).collect(),
        lin16: (0..65536).map(|i| exact_linear(i as f32 / 65535.0)).collect(),
    })
}

/// Position in a table of `n` steps: whole part and fraction. NaN becomes 0.
/// Skips Rust's checked float conversion, which the compiler cannot vectorize.
#[inline(always)]
#[allow(clippy::manual_clamp)] // clamp() would let NaN through
pub fn split(x: f32, n: f32) -> (usize, f32) {
    let x = x.max(0.0).min(n);
    // Safe: x is between 0 and n, and n is a small table size.
    let i = unsafe { x.to_int_unchecked::<i32>() };
    (i as usize, x - i as f32)
}

/// Read between two table entries. The table has at least n + 2 entries.
#[inline(always)]
pub fn between(table: &[f32], x: f32, n: usize) -> f32 {
    debug_assert!(table.len() >= n + 2);
    let (i, f) = split(x, n as f32);
    // Safe: split limits i to n.
    let (a, b) = unsafe { (*table.get_unchecked(i), *table.get_unchecked(i + 1)) };
    a + (b - a) * f
}

impl Tables {
    /// Encoded 0..1 to linear.
    #[inline(always)]
    pub fn linear(&self, v: f32) -> f32 {
        between(&self.lin, v * N as f32, N)
    }
    /// Linear to encoded. Values above 2 are clamped there.
    #[inline(always)]
    pub fn encoded(&self, v: f32) -> f32 {
        between(&self.enc, v * (ENC_N as f32 / ENC_MAX), ENC_N)
    }
}

#[inline(always)]
pub fn cbrt(x: f32) -> f32 {
    let x = x.max(1e-12);
    let mut y = f32::from_bits(x.to_bits() / 3 + 0x2a51_37a0);
    // Two Halley steps are exact to f32 rounding.
    for _ in 0..2 {
        let y3 = y * y * y;
        y *= (y3 + 2.0 * x) / (2.0 * y3 + x);
    }
    y
}

#[inline(always)]
pub fn to_oklab(p: Px) -> Px {
    let l = cbrt(0.4122214708 * p[0] + 0.5363325363 * p[1] + 0.0514459929 * p[2]);
    let m = cbrt(0.2119034982 * p[0] + 0.6806995451 * p[1] + 0.1073969566 * p[2]);
    let s = cbrt(0.0883024619 * p[0] + 0.2817188376 * p[1] + 0.6299787005 * p[2]);
    [
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    ]
}

#[inline(always)]
pub fn from_oklab(c: Px) -> Px {
    let l = c[0] + 0.3963377774 * c[1] + 0.2158037573 * c[2];
    let m = c[0] - 0.1055613458 * c[1] - 0.0638541728 * c[2];
    let s = c[0] - 0.0894841775 * c[1] - 1.2914855480 * c[2];
    let (l, m, s) = (l * l * l, m * m * m, s * s * s);
    [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    ]
}

#[inline(always)]
pub fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_match_the_exact_curves() {
        let t = tables();
        for i in 0..=65535u32 {
            let v = i as f32 / 65535.0;
            assert!((t.linear(v) - exact_linear(v)).abs() < 1e-6);
            assert!((t.encoded(exact_linear(v)) - v).abs() < 4e-5, "{v}");
        }
    }

    #[test]
    fn oklab_round_trips() {
        for i in 0..1000u32 {
            let f = |k: u32| ((i * k) % 997) as f32 / 996.0;
            let p = [f(17), f(101), f(389)];
            let q = from_oklab(to_oklab(p));
            for c in 0..3 {
                assert!((p[c] - q[c]).abs() < 2e-3, "{p:?} {q:?}");
            }
        }
    }
}
