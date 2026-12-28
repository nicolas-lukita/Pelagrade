//! Read a small copy of the picture and measure what the water did to it.
//!
//! Everything here comes from the 512 px copy, so previews, zoomed views and exports of
//! the same picture always use identical numbers and masks.
use crate::color::{luma, smoothstep, tables, Px, LUMA};
use crate::plane::{boxed, gauss, gauss_rgb, percentile, zip, Plane, Rgb};
use crate::tuning::Tuning;
use serde::{Deserialize, Serialize};

pub const SMALL: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Measured {
    /// Open water: hue, brightness, scene red ratio, presence.
    pub water_ref: [f32; 4],
    /// Haze color, linear.
    pub veil: Px,
    pub red_gap: f32,
    pub blue_gap: f32,
    /// White balance gains, linear.
    pub gains: Px,
    pub black: f32,
    pub white: f32,
    pub mid: f32,
    pub water_share: f32,
    pub flash_share: f32,
    pub backlit: f32,
    pub confidence: f32,
    pub open_water_only: f32,
}

impl Default for Measured {
    /// A picture that needs nothing.
    fn default() -> Self {
        Measured {
            water_ref: [0.0; 4],
            veil: [0.0; 3],
            red_gap: 0.0,
            blue_gap: 0.0,
            gains: [1.0; 3],
            black: 0.0,
            white: 1.0,
            mid: 0.42,
            water_share: 0.0,
            flash_share: 0.0,
            backlit: 0.0,
            confidence: 1.0,
            open_water_only: 0.0,
        }
    }
}

pub const FIELDS: usize = 21;

impl Measured {
    pub fn pack(&self) -> [f32; FIELDS] {
        let (r, v, g) = (self.water_ref, self.veil, self.gains);
        [
            r[0], r[1], r[2], r[3], v[0], v[1], v[2], self.red_gap, self.blue_gap, g[0], g[1], g[2],
            self.black, self.white, self.mid, self.water_share, self.flash_share, self.backlit,
            self.confidence, self.open_water_only, 0.0,
        ]
    }
    pub fn unpack(a: &[f32; FIELDS]) -> Self {
        Measured {
            water_ref: [a[0], a[1], a[2], a[3]],
            veil: [a[4], a[5], a[6]],
            red_gap: a[7],
            blue_gap: a[8],
            gains: [a[9], a[10], a[11]],
            black: a[12],
            white: a[13],
            mid: a[14],
            water_share: a[15],
            flash_share: a[16],
            backlit: a[17],
            confidence: a[18],
            open_water_only: a[19],
        }
    }
    pub fn reasons(&self) -> Vec<String> {
        let mut r = vec![];
        if self.open_water_only > 0.5 {
            r.push("mostly open water, nothing neutral to measure".to_string());
        }
        if self.confidence < 0.5 && self.open_water_only <= 0.5 {
            r.push("almost no red left".to_string());
        }
        r
    }
}

fn red_ratio(small: &Rgb) -> Plane {
    gauss_rgb(small, 2.0).map(|p| p[0] / (p[1].max(p[2]) + 0.004))
}

fn enc_luma(a: &Rgb) -> Plane {
    let t = tables();
    a.map(|p| t.encoded(luma(p)))
}

struct WaterColors {
    blue: Plane,
    hue: Plane,
    bright: Plane,
}

fn water_colors(small: &Rgb) -> WaterColors {
    let px = gauss_rgb(small, 1.0);
    WaterColors {
        blue: px.map(|p| p[2]),
        hue: px.map(|p| ((p[1] + 0.004) / (p[2] + 0.004)).ln()),
        bright: enc_luma(&px),
    }
}

#[inline]
fn low_red(rr: f32, scene: f32) -> f32 {
    1.0 - smoothstep(0.45, 0.85, rr / (scene + 1e-4))
}

/// Sample open water. Texture is only used here, to find the sample. `masks` then compares
/// colors, so the mask follows a subject's outline without a halo and stays steady in video.
fn find_water(small: &Rgb) -> [f32; 4] {
    let rr = red_ratio(small);
    let enc = enc_luma(small);
    let mean = gauss(&enc, 4.0);
    let sq = gauss(&enc.map(|v| v * v), 4.0);
    let tex = zip(&sq, &mean, |s, m| (s - m * m).max(0.0).sqrt() / (m + 0.05));
    let cut = percentile(&tex.d, 60.0);
    let textured: Vec<f32> = rr.d.iter().zip(&tex.d).filter(|x| *x.1 > cut).map(|x| *x.0).collect();
    let scene = if textured.is_empty() { percentile(&rr.d, 50.0) } else { percentile(&textured, 60.0) };
    let c = water_colors(small);
    let smooth = percentile(&tex.d, 35.0);
    let pick: Vec<usize> = (0..rr.d.len())
        .filter(|&i| tex.d[i] <= smooth && tex.d[i] < 0.05 && low_red(rr.d[i], scene) > 0.5 && mean.d[i] > 0.05)
        .collect();
    if pick.is_empty() {
        return [0.0, 0.0, scene, 0.0];
    }
    let take = |p: &Plane| pick.iter().map(|&i| p.d[i]).collect::<Vec<_>>();
    [
        percentile(&take(&c.hue), 50.0),
        percentile(&take(&c.bright), 75.0),
        scene,
        smoothstep(0.005, 0.02, pick.len() as f32 / rr.d.len() as f32),
    ]
}

/// Soft masks, 0..1, for open water and for strobe-lit areas.
fn masks(small: &Rgb, water_ref: [f32; 4]) -> (Plane, Plane) {
    let [hue, bright, scene, presence] = water_ref;
    let rr = red_ratio(small);
    let c = water_colors(small);
    let water = (0..rr.d.len())
        .map(|i| {
            // A clipped blue channel makes bright water look greener than it is.
            let off = (c.hue.d[i] - hue).abs() * (1.0 - smoothstep(0.85, 0.97, c.blue.d[i]));
            presence
                * low_red(rr.d[i], scene)
                * (1.0 - smoothstep(0.12, 0.40, off))
                * (1.0 - smoothstep(0.06, 0.18, c.bright.d[i] - bright))
        })
        .collect();
    let water = gauss(&Plane::new(rr.w, rr.h, water), 1.0);
    // Fully neutral or warm pixels in an underwater photo were lit from close by.
    (water, rr.map(|v| smoothstep(0.55, 0.95, v)))
}

#[inline(always)]
pub fn remove_haze(p: Px, veil: Px) -> Px {
    let f = |i: usize| ((p[i] - veil[i]) / (1.0 - veil[i])).max(0.0);
    [f(0), f(1), f(2)]
}

/// Ancuti et al. channel compensation. Also lifts blue in green water.
#[inline(always)]
pub fn recover_red(p: Px, red: f32, blue: f32) -> Px {
    [
        p[0] + red * (1.0 - p[0].clamp(0.0, 1.0)) * p[1],
        p[1],
        p[2] + blue * (1.0 - p[2].clamp(0.0, 1.0)) * p[1],
    ]
}

fn weighted(img: &Rgb, w: &[f32]) -> Px {
    let mut s = [0f64; 3];
    let mut t = 0f64;
    for (p, &w) in img.d.iter().zip(w) {
        for c in 0..3 {
            s[c] += (p[c] * w) as f64;
        }
        t += w as f64;
    }
    let t = t.max(1e-6);
    [(s[0] / t) as f32, (s[1] / t) as f32, (s[2] / t) as f32]
}

fn mean(v: &[f32]) -> f32 {
    (v.iter().map(|&x| x as f64).sum::<f64>() / v.len().max(1) as f64) as f32
}

pub fn analyze(small: &Rgb, tune: &Tuning) -> Measured {
    let t = tables();
    let n = small.d.len();
    let water_ref = find_water(small);
    let (water, flash) = masks(small, water_ref);
    let y = small.map(luma);

    let dark = percentile(&y.d, 1.0);
    let dark_w: Vec<f32> = y.d.iter().map(|&v| (v <= dark) as u8 as f32).collect();
    let veil = weighted(small, &dark_w).map(|v| v.min(0.25));

    let usable: Vec<f32> =
        small.d.iter().zip(&y.d).map(|(p, &y)| (y > 0.004 && p[0].max(p[1]).max(p[2]) < 0.97) as u8 as f32).collect();
    let mut ambient: Vec<f32> = (0..n).map(|i| usable[i] * (1.0 - water.d[i]) * (1.0 - flash.d[i])).collect();
    let mut open_water_only = 0.0;
    if mean(&ambient) < 0.03 {
        ambient = (0..n).map(|i| usable[i] * (1.0 - water.d[i])).collect();
        if mean(&ambient) < 0.03 {
            ambient = usable.iter().map(|u| u + 1e-3).collect();
            open_water_only = 1.0;
        }
    }

    let haze = veil.map(|v| v * tune.haze / 100.0);
    let clear = small.map(|p| remove_haze(p, haze));
    let m = weighted(&clear, &ambient);
    let (red_gap, blue_gap) = (m[1] - m[0], m[1] - m[2]);
    let k = tune.red / 100.0;
    let fixed = clear.map(|p| recover_red(p, k * red_gap.max(0.0), k * blue_gap.max(0.0)));

    let m = weighted(&fixed, &ambient).map(|v| v.max(1e-4));
    let mut gains = [
        (m[1] / m[0]).clamp(0.6, tune.max_red_gain),
        1.0,
        (m[1] / m[2]).clamp(tune.min_blue_gain, tune.max_blue_gain),
    ];
    let keep = luma(m) / (0..3).map(|i| m[i] * gains[i] * LUMA[i]).sum::<f32>();
    gains = gains.map(|g| g * keep); // same brightness

    // How trustworthy is the red signal in the area we have to fix?
    let raw = weighted(small, &ambient).map(|v| v.max(1e-5));
    let left = raw[0] / raw[1].max(raw[2]);
    let (mut dead, mut total) = (0f64, 0f64);
    for (p, &a) in small.d.iter().zip(&ambient) {
        total += a as f64;
        if t.encoded(p[0]) * 255.0 < 4.0 {
            dead += a as f64;
        }
    }
    let dead = (dead / total.max(1e-6)) as f32;
    let mut confidence = smoothstep(0.01, 0.10, left) * (1.0 - 0.7 * smoothstep(0.3, 0.8, dead));
    if open_water_only > 0.0 {
        confidence = confidence.min(0.4);
    }

    // Against bright water the subject is a silhouette with no usable color, and the blue
    // is the photo. Correcting it would only turn the water green.
    let ey = y.map(|v| t.encoded(v));
    let avg = |w: &dyn Fn(usize) -> f32| {
        let (mut s, mut k) = (0f64, 1e-9f64);
        for i in 0..n {
            s += (ey.d[i] * w(i)) as f64;
            k += w(i) as f64;
        }
        (s / k) as f32
    };
    let gap = avg(&|i| water.d[i] + 1e-6) - avg(&|i| ambient[i]);
    let water_share = mean(&water.d);
    let backlit = smoothstep(0.10, 0.28, gap) * smoothstep(0.05, 0.15, water_share);

    let done: Vec<f32> = (0..n)
        .map(|i| {
            let w = weight(water.d[i], flash.d[i], tune.protect_water, 1.0);
            let (s, f) = (small.d[i], fixed.d[i]);
            let c = |c: usize| s[c] * (1.0 - w) + f[c] * gains[c] * w;
            t.encoded(luma([c(0), c(1), c(2)]))
        })
        .collect();
    Measured {
        water_ref,
        veil,
        red_gap,
        blue_gap,
        gains,
        black: percentile(&done, 0.5),
        white: percentile(&done, 99.5),
        mid: percentile(&done, 50.0),
        water_share,
        flash_share: mean(&flash.d),
        backlit,
        confidence,
        open_water_only,
    }
}

/// How much of the cast correction an area receives.
#[inline(always)]
fn weight(water: f32, flash: f32, protect_water: f32, protect_flash: f32) -> f32 {
    1.0 - (water * protect_water).max(flash * protect_flash)
}

/// Weight map as a fast guided filter: weight = a * brightness + b, so it can be
/// evaluated at any size and still follows edges.
pub struct Weights {
    pub a: Plane,
    pub b: Plane,
}

pub fn weights(small: &Rgb, water_ref: [f32; 4], protect_water: f32, protect_flash: f32) -> Weights {
    let guide = enc_luma(small);
    let (water, flash) = masks(small, water_ref);
    let p = zip(&water, &flash, |w, f| weight(w, f, protect_water, protect_flash));
    let r = 4;
    let (mg, mp) = (boxed(&guide, r), boxed(&p, r));
    let gp = boxed(&zip(&guide, &p, |x, y| x * y), r);
    let gg = boxed(&guide.map(|v| v * v), r);
    let n = guide.d.len();
    let a: Vec<f32> = (0..n)
        .map(|i| (gp.d[i] - mg.d[i] * mp.d[i]) / (gg.d[i] - mg.d[i] * mg.d[i] + 1e-3))
        .collect();
    let b: Vec<f32> = (0..n).map(|i| mp.d[i] - a[i] * mg.d[i]).collect();
    Weights {
        a: boxed(&Plane::new(guide.w, guide.h, a), r),
        b: boxed(&Plane::new(guide.w, guide.h, b), r),
    }
}
