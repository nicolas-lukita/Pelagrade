//! Apply edits to pixels. The order of steps is fixed and never depends on which slider
//! moved last: noise, haze, red, white balance, tone, color, definition, sharpness, vignette.
use crate::analyze::{recover_red, remove_haze, weights, Measured, Weights};
use crate::color::{between, from_oklab, luma, smoothstep, split, tables, to_oklab, Px, Tables, LUMA};
use crate::edits::Values;
use crate::plane::{gauss, gauss_here, sample, Plane, Rgb};
use crate::tuning;
use rayon::prelude::*;

const TONE_N: usize = 4096;
const TONE_MAX: f32 = 1.5;

/// Maps an output pixel to a place in the source picture, 0..1 each way.
#[derive(Clone, Copy, Debug)]
pub struct Place {
    pub u: [f64; 3],
    pub v: [f64; 3],
}

impl Place {
    /// Output covers the whole source.
    pub fn whole(w: usize, h: usize) -> Place {
        let (dx, dy) = (1.0 / w as f64, 1.0 / h as f64);
        Place { u: [dx, 0.0, 0.5 * dx], v: [0.0, dy, 0.5 * dy] }
    }
    /// The same map, counted from a later row.
    pub fn from_row(&self, y: usize) -> Place {
        let mut p = *self;
        p.u[2] += p.u[1] * y as f64;
        p.v[2] += p.v[1] * y as f64;
        p
    }
    #[inline(always)]
    fn at(&self, x: usize, y: usize) -> (f32, f32) {
        let (x, y) = (x as f64, y as f64);
        (
            (self.u[0] * x + self.u[1] * y + self.u[2]) as f32,
            (self.v[0] * x + self.v[1] * y + self.v[2]) as f32,
        )
    }
}

pub struct Renderer {
    v: Values,
    veil: Px,
    red: f32,
    blue: f32,
    gains: Px,
    tone: Vec<f32>,
    maps: Option<Weights>,
    /// Blurred brightness of the corrected picture, for brilliance and definition.
    local: Option<Plane>,
    color: ColorStep,
    neutral: bool,
}

struct ColorStep {
    sat: f32,
    vib: f32,
    warm: f32,
    tint: f32,
    reds: f32,
    water: f32,
    on: bool,
}

/// One curve does levels, exposure, shadows, highlights, contrast and brightness.
fn tone_curve(v: &Values, m: &Measured, peak: f32) -> Vec<f32> {
    let n = v.levels / 100.0;
    let bp = v.black_point / 100.0;
    let lo = n * m.black.min(0.20) * 0.9 + 0.15 * bp.max(0.0);
    let hi = 1.0 + n * (m.white.max(0.55) - 1.0) * 0.9;
    let gamma = 2f32.powf(-v.exposure / 60.0);
    // Highlights roll off so that the brightest value lands on white. With nothing
    // stretched this is an exact identity.
    let top = ((peak - lo) / (hi - lo)).max(1.0);
    let m1 = (top - 0.9) / 0.1;
    let (sh, hl, c, br) = (v.shadows / 100.0, v.highlights / 100.0, v.contrast / 100.0, v.brightness / 100.0);
    (0..=TONE_N + 1)
        .map(|i| {
            let x = i as f32 / TONE_N as f32 * TONE_MAX;
            let mut t = ((x - lo) / (hi - lo)).max(0.0);
            if t > 0.9 {
                let k = (t - 0.9) / 0.1;
                t = 0.9 + 0.1 * k * (1.0 + k / (m1 * m1)) / (1.0 + k);
            }
            t = t.min(1.0).powf(gamma);
            t += sh * 0.6 * t * (1.0 - t).powi(3);
            t += hl * 0.6 * t.powi(3) * (1.0 - t);
            t += c * (smoothstep(0.0, 1.0, t) - t);
            t += br * 0.5 * t * (1.0 - t);
            t += 0.12 * (-bp).max(0.0) * (1.0 - t);
            t.clamp(0.0, 1.0)
        })
        .collect()
}

impl Renderer {
    pub fn new(v: Values, m: Measured, small: &Rgb) -> Renderer {
        let g = m.gains.map(|g| g.powf(v.cast / 100.0));
        let peak = tables().encoded(luma(g)).max(1.0);
        let water_steps = v.cast != 0.0 || v.red != 0.0 || v.haze != 0.0;
        let mut r = Renderer {
            veil: m.veil.map(|x| x * v.haze / 100.0),
            red: v.red / 100.0 * m.red_gap.max(0.0),
            blue: v.red / 100.0 * m.blue_gap.max(0.0),
            gains: g,
            tone: tone_curve(&v, &m, if water_steps { peak } else { 1.0 }),
            maps: water_steps
                .then(|| weights(small, m.water_ref, tuning::get().protect_water, v.flash_protect / 100.0)),
            local: None,
            color: ColorStep {
                sat: v.saturation / 100.0,
                vib: v.vibrance / 100.0,
                warm: v.warmth / 100.0,
                tint: v.tint / 100.0,
                reds: v.reds / 100.0,
                water: v.water / 100.0,
                on: v.saturation != 0.0 || v.vibrance != 0.0 || v.warmth != 0.0 || v.tint != 0.0 || v.reds != 0.0 || v.water != 0.0,
            },
            neutral: false,
            v,
        };
        r.neutral = v == Values { flash_protect: v.flash_protect, ..Values::default() };
        if v.definition != 0.0 || v.brilliance != 0.0 {
            let mut d = small.d.clone();
            r.pixels(&mut d, small.w, &Place::whole(small.w, small.h));
            let t = tables();
            let y = Plane::new(small.w, small.h, d.iter().map(|&p| t.encoded(luma(p))).collect());
            r.local = Some(gauss(&y, small.w.max(small.h) as f32 / 200.0));
        }
        r
    }

    /// `long` is the long side of the whole picture at the scale of `px`, so blur sizes
    /// follow the picture and previews match exports.
    pub fn run(&self, px: &mut [Px], w: usize, place: &Place, long: f32) {
        if self.neutral {
            return;
        }
        if self.v.noise > 0.0 {
            denoise_red(px, w, long, self.v.noise / 100.0);
        }
        self.pixels(px, w, place);
        if self.v.sharpness > 0.0 {
            sharpen(px, w, long, self.v.sharpness / 100.0, false);
        }
    }

    /// Rows needed above and below a band so that its result equals the whole picture's.
    pub fn margin(&self, long: f32) -> usize {
        let noise = if self.v.noise > 0.0 { 2 * (long / 1000.0).round() as usize } else { 0 };
        let sharp = if self.v.sharpness > 0.0 { (sharp_sigma(long) * 4.0).round() as usize } else { 0 };
        noise + sharp
    }

    /// Render the rows in `want` on the current thread. `px` also holds up to `margin` rows
    /// before and after them, which are left unfinished. `place` belongs to its first row.
    /// Pixels come in encoded, as video stores them, and leave as linear light.
    pub fn run_band(&self, px: &mut [Px], w: usize, place: &Place, long: f32, want: std::ops::Range<usize>) {
        let t = tables();
        let rows = px.len() / w;
        let r = (long / 1000.0).round() as usize;
        let sharp = if self.v.sharpness > 0.0 { (sharp_sigma(long) * 4.0).round() as usize } else { 0 };
        let (from, to) = (want.start.saturating_sub(sharp), (want.end + sharp).min(rows));
        if self.v.noise > 0.0 && r > 0 {
            RG.with_borrow_mut(|rg| {
                rg.clear();
                rg.extend(px.iter().map(|p| [p[0], p[1]]));
                guided_red(rg, from, &mut px[from * w..to * w], w, r, self.v.noise / 100.0);
            });
        }
        for p in &mut px[from * w..to * w] {
            *p = p.map(|v| t.linear(v));
        }
        if self.neutral {
            return;
        }
        for y in from..to {
            self.one_row(&mut px[y * w..(y + 1) * w], y, place);
        }
        if sharp > 0 {
            sharpen(&mut px[from * w..to * w], w, long, self.v.sharpness / 100.0, true);
        }
    }

    fn pixels(&self, px: &mut [Px], w: usize, place: &Place) {
        px.par_chunks_mut(w).enumerate().for_each(|(y, row)| self.one_row(row, y, place));
    }

    fn one_row(&self, row: &mut [Px], y: usize, place: &Place) {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            // Same code and same results, only compiled for wider registers.
            return unsafe { self.row_avx2(row, y, place) };
        }
        self.row(row, y, place);
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn row_avx2(&self, row: &mut [Px], y: usize, place: &Place) {
        self.row(row, y, place);
    }

    #[inline(always)]
    fn row(&self, row: &mut [Px], y: usize, place: &Place) {
        let t = tables();
        for (i, chunk) in row.chunks_mut(L).enumerate() {
            let mut c = [[0f32; L]; 3];
            let (mut u, mut v) = ([0f32; L], [0f32; L]);
            for (j, p) in chunk.iter().enumerate() {
                (c[0][j], c[1][j], c[2][j]) = (p[0], p[1], p[2]);
            }
            for j in 0..L {
                (u[j], v[j]) = place.at(i * L + j, y);
            }
            self.block(t, &mut c, &u, &v);
            for (j, p) in chunk.iter_mut().enumerate() {
                *p = [c[0][j], c[1][j], c[2][j]];
            }
        }
    }

    /// All per-pixel steps for L pixels at once, written as plain loops over small arrays
    /// so the compiler can use vector instructions.
    #[inline(always)]
    fn block(&self, t: &Tables, p: &mut [[f32; L]; 3], u: &[f32; L], v: &[f32; L]) {
        let y_of = |p: &[[f32; L]; 3]| -> [f32; L] {
            std::array::from_fn(|i| p[0][i] * LUMA[0] + p[1][i] * LUMA[1] + p[2][i] * LUMA[2])
        };
        if let Some(m) = &self.maps {
            let y = y_of(p);
            let e = encode(t, &y);
            let (a, b) = sample2(&m.a, &m.b, u, v);
            for i in 0..L {
                let k = (a[i] * e[i] + b[i]).clamp(0.0, 1.0);
                let f = recover_red(remove_haze([p[0][i], p[1][i], p[2][i]], self.veil), self.red, self.blue);
                for c in 0..3 {
                    p[c][i] += k * (f[c] * self.gains[c] - p[c][i]);
                }
            }
        }

        // Tone, on brightness only.
        let y = y_of(p);
        let enc = encode(t, &y);
        let mut e: [f32; L] = std::array::from_fn(|i| {
            between(&self.tone, enc[i] * (TONE_N as f32 / TONE_MAX), TONE_N)
        });
        if let Some(l) = &self.local {
            let (b, d) = (self.v.brilliance / 100.0, self.v.definition / 100.0 * 0.5);
            for i in 0..L {
                let around = sample(l, u[i], v[i]);
                // Open dark areas, hold back bright ones.
                e[i] += b * e[i] * (1.0 - e[i]) * (0.9 * (1.0 - around).powi(2) - 0.5 * around * around);
                e[i] += d * (e[i] - around);
            }
        }
        let want: [f32; L] = std::array::from_fn(|i| t.linear(e[i]));
        for i in 0..L {
            let mut ratio = want[i] / y[i].max(1e-4);
            // Vivid colors run out of room before white does. Brighten them less, so orange
            // stays orange instead of washing out to pink.
            let room = (1.0 / p[0][i].max(p[1][i]).max(p[2][i]).max(1e-4)).max(1.0001) - 1.0;
            let soft = 1.0 + room * (1.0 - exp_neg((ratio - 1.0).max(0.0) / room));
            ratio = if ratio > 1.0 { soft } else { ratio }.min(8.0);
            for c in 0..3 {
                p[c][i] *= ratio;
            }
        }

        if self.color.on {
            for i in 0..L {
                let q = self.color.apply([p[0][i], p[1][i], p[2][i]]);
                (p[0][i], p[1][i], p[2][i]) = (q[0], q[1], q[2]);
            }
        }
        if self.v.vignette != 0.0 {
            let k = self.v.vignette / 100.0 * if self.v.vignette > 0.0 { 0.8 } else { 1.0 };
            for i in 0..L {
                let (dx, dy) = (u[i] - 0.5, v[i] - 0.5);
                let f = 1.0 - k * smoothstep(0.15, 0.75, (dx * dx + dy * dy).sqrt());
                (0..3).for_each(|c| p[c][i] *= f);
            }
        }
        for i in 0..L {
            let q = fit_gamut([p[0][i], p[1][i], p[2][i]]);
            (p[0][i], p[1][i], p[2][i]) = (q[0], q[1], q[2]);
        }
    }
}

thread_local! {
    /// Kept between frames, because asking for fresh memory every time is slow.
    static RG: std::cell::RefCell<Vec<[f32; 2]>> = const { std::cell::RefCell::new(vec![]) };
}

/// Pixels handled together.
const L: usize = 16;

#[inline(always)]
fn encode(t: &Tables, y: &[f32; L]) -> [f32; L] {
    std::array::from_fn(|i| t.encoded(y[i]))
}

/// e^-x for x >= 0, good to about 0.0002.
#[inline(always)]
fn exp_neg(x: f32) -> f32 {
    let x = (x * std::f32::consts::LOG2_E).max(0.0).min(30.0);
    // Safe: x is between 0 and 30.
    let whole = unsafe { x.to_int_unchecked::<i32>() };
    let f = -(x - whole as f32) * std::f32::consts::LN_2;
    let e = 1.0 + f * (1.0 + f * (0.5 + f * (0.16666667 + f * (0.041666667 + f * 0.008333333))));
    e * f32::from_bits(((127 - whole) as u32) << 23)
}

#[inline(always)]
fn sample2(a: &Plane, b: &Plane, u: &[f32; L], v: &[f32; L]) -> ([f32; L], [f32; L]) {
    let (mw, mh) = ((a.w - 1) as f32, (a.h - 1) as f32);
    let (mut ra, mut rb) = ([0f32; L], [0f32; L]);
    for i in 0..L {
        let (x0, fx) = split(u[i] * a.w as f32 - 0.5, mw);
        let (y0, fy) = split(v[i] * a.h as f32 - 0.5, mh);
        let (x1, y1) = ((x0 + 1).min(a.w - 1), (y0 + 1).min(a.h - 1));
        let k = [(1.0 - fx) * (1.0 - fy), fx * (1.0 - fy), (1.0 - fx) * fy, fx * fy];
        let at = [y0 * a.w + x0, y0 * a.w + x1, y1 * a.w + x0, y1 * a.w + x1];
        ra[i] = (0..4).map(|j| a.d[at[j]] * k[j]).sum();
        rb[i] = (0..4).map(|j| b.d[at[j]] * k[j]).sum();
    }
    (ra, rb)
}

impl ColorStep {
    #[inline(always)]
    fn apply(&self, p: Px) -> Px {
        let [mut l, mut a, mut b] = to_oklab(p.map(|c| c.max(0.0)));
        a += self.tint * 0.08 * l;
        b += self.warm * 0.08 * l;
        let chroma = (a * a + b * b).sqrt();
        // Weak colors move more than strong ones, so nothing turns neon.
        let mut k = 1.0 + self.sat * (1.4 - (chroma / 0.25).min(1.0));
        if self.sat < 0.0 {
            k = 1.0 + self.sat;
        }
        k *= 1.0 + self.vib * (1.0 - (chroma / 0.2).min(1.0));
        if self.reds != 0.0 || self.water != 0.0 {
            let n = 1.0 / chroma.max(1e-5);
            let near = |c: f32, s: f32, w: f32| smoothstep(w, 1.0, (a * c + b * s) * n);
            // Around 35 degrees (red to orange) and 240 degrees (blue to cyan).
            k *= 1.0 + self.reds * near(0.81915, 0.57358, 0.5);
            let blue = near(-0.5, -0.86603, 0.34202) * smoothstep(0.02, 0.08, chroma);
            k *= 1.0 + self.water * 0.5 * blue;
            l *= 1.0 - self.water * 0.35 * blue;
        }
        // Colors near the edge of what a screen can show have no room left. Pushing them
        // further would turn strong orange into pink.
        if k > 1.0 {
            k = 1.0 + (k - 1.0) * (1.0 - 0.85 * smoothstep(0.12, 0.20, chroma));
        }
        from_oklab([l, a * k.max(0.0), b * k.max(0.0)])
    }
}

/// Pull out-of-range colors towards gray at the same brightness.
#[inline(always)]
fn fit_gamut(p: Px) -> Px {
    let hi = p[0].max(p[1]).max(p[2]);
    let lo = p[0].min(p[1]).min(p[2]);
    let y = luma(p).clamp(0.0, 1.0);
    let a = if hi > 1.0 { (1.0 - y) / (hi - y).max(1e-6) } else { 1.0 };
    let b = if lo < 0.0 { y / (y - lo).max(1e-6) } else { 1.0 };
    let k = a.min(b);
    p.map(|c| (y + (c - y) * k).clamp(0.0, 1.0))
}

/// Smooth red where green has no matching detail, because red is what gets amplified.
/// A guided filter. Works on bands of rows small enough to stay in the processor cache.
fn denoise_red(px: &mut [Px], w: usize, long: f32, amount: f32) {
    let r = (long / 1000.0).round() as usize;
    if r < 1 || px.is_empty() {
        return;
    }
    let h = px.len() / w;
    let band = 48.max(4 * r);
    // Bands read each other's edge rows, so take red and green out first.
    let mut rg = vec![[0f32; 2]; px.len()];
    rg.par_chunks_mut(w).zip(px.par_chunks(w)).for_each(|(o, p)| red_green(p, o));
    px.par_chunks_mut(w * band).enumerate().for_each(|(k, out)| {
        let y0 = k * band;
        let (from, to) = (y0.saturating_sub(2 * r), (y0 + out.len() / w + 2 * r).min(h));
        guided_red(&rg[from * w..to * w], y0 - from, out, w, r, amount);
        let t = tables();
        out.iter_mut().for_each(|p| p[0] = t.linear(p[0]));
    });
}

fn red_green(p: &[Px], o: &mut [[f32; 2]]) {
    let t = tables();
    for (o, p) in o.iter_mut().zip(p) {
        *o = [t.encoded(p[0]), t.encoded(p[1])];
    }
}

/// `src` holds encoded red and green for the rows of `out`, `skip` rows before them, and
/// any rows after. Writes encoded red. Goes row by row, so only a few rows are in use at a time.
fn guided_red(src: &[[f32; 2]], skip: usize, out: &mut [Px], w: usize, r: usize, amount: f32) {
    let n = src.len() / w;
    let mut raw = vec![[0f32; 4]; w];
    let mut means = RowBox::<4>::new(w, r, n);
    let mut fits = RowBox::<2>::new(w, r, n);
    let mut fit = vec![[0f32; 2]; w];
    for y in 0..skip + out.len() / w {
        fits.advance(|_, row| {
            means.advance(|k, row| {
                for (o, &[q, g]) in raw.iter_mut().zip(&src[k * w..(k + 1) * w]) {
                    *o = [g, q, g * q, g * g];
                }
                box_line(&raw, row, r);
            });
            for (o, s) in fit.iter_mut().zip(&means.sum) {
                let [g, q, gq, gg] = s.map(|v| v * means.scale);
                let a = (gq - g * q) / (gg - g * g + 2e-4);
                *o = [a, q - a * g];
            }
            box_line(&fit, row, r);
        });
        if y < skip {
            continue;
        }
        let from = (y - skip) * w;
        for ((p, &[q, g]), s) in out[from..from + w].iter_mut().zip(&src[y * w..]).zip(&fits.sum) {
            let [a, b] = s.map(|v| v * fits.scale);
            p[0] = q + amount * (a * g + b - q);
        }
    }
}

/// Sum over 2r + 1 neighbors in a row. Edges repeat.
#[inline(always)]
fn box_line<const N: usize>(row: &[[f32; N]], out: &mut [[f32; N]], r: usize) {
    let last = row.len() - 1;
    let mut s = [0f32; N];
    for i in 0..=2 * r {
        let v = &row[i.saturating_sub(r).min(last)];
        (0..N).for_each(|c| s[c] += v[c]);
    }
    for (x, o) in out.iter_mut().enumerate() {
        *o = s;
        let (a, b) = (&row[(x + r + 1).min(last)], &row[x.saturating_sub(r)]);
        (0..N).for_each(|c| s[c] += a[c] - b[c]);
    }
}

/// Running sum over 2r + 1 rows that are made on demand. Edges repeat.
struct RowBox<const N: usize> {
    w: usize,
    r: usize,
    n: usize,
    ring: Vec<[f32; N]>,
    sum: Vec<[f32; N]>,
    /// Rows made so far, and rows finished so far.
    made: usize,
    y: usize,
    scale: f32,
}

impl<const N: usize> RowBox<N> {
    fn new(w: usize, r: usize, n: usize) -> Self {
        let scale = 1.0 / ((2 * r + 1) * (2 * r + 1)) as f32;
        RowBox { w, r, n, ring: vec![[0.0; N]; w * (2 * r + 2)], sum: vec![[0.0; N]; w], made: 0, y: 0, scale }
    }
    fn at(&self, k: usize) -> std::ops::Range<usize> {
        let i = k % (2 * self.r + 2) * self.w;
        i..i + self.w
    }
    /// Move to the next row; `make` fills row k. Afterwards `sum` belongs to that row.
    #[inline(always)]
    fn advance(&mut self, mut make: impl FnMut(usize, &mut [[f32; N]])) {
        let need = (self.y + self.r).min(self.n - 1);
        while self.made <= need {
            let slot = self.at(self.made);
            make(self.made, &mut self.ring[slot]);
            self.made += 1;
        }
        if self.y == 0 {
            for i in 0..=2 * self.r {
                let slot = self.at(i.saturating_sub(self.r).min(self.n - 1));
                for (s, v) in self.sum.iter_mut().zip(&self.ring[slot]) {
                    (0..N).for_each(|c| s[c] += v[c]);
                }
            }
        } else {
            let (a, b) = (self.at(need), self.at((self.y - 1).saturating_sub(self.r)));
            for ((s, a), b) in self.sum.iter_mut().zip(&self.ring[a]).zip(&self.ring[b]) {
                (0..N).for_each(|c| s[c] += a[c] - b[c]);
            }
        }
        self.y += 1;
    }
}

fn sharp_sigma(long: f32) -> f32 {
    (long / 3500.0).clamp(0.5, 3.0)
}

/// Runs on the current thread when called for a band: bands use per-thread buffers, so
/// they must not start parallel work of their own.
fn sharpen(px: &mut [Px], w: usize, long: f32, amount: f32, band: bool) {
    let h = px.len() / w;
    let t = tables();
    let y = |p: &Px| t.encoded(luma(*p));
    let fix = |p: &mut Px, y: f32, blur: f32| {
        let d = y - blur;
        // Leave tiny differences alone (noise) and limit large ones (halos).
        let d = d.signum() * (d.abs() - 0.004).max(0.0).min(0.12);
        let e = (y + 1.5 * amount * d).clamp(0.0, 1.0);
        let k = t.linear(e) / t.linear(y).max(1e-4);
        *p = fit_gamut(p.map(|c| c * k.min(4.0)));
    };
    let sigma = sharp_sigma(long);
    if band {
        let y = Plane::new(w, h, px.iter().map(y).collect());
        let blur = gauss_here(&y, sigma);
        px.iter_mut().zip(y.d.iter().zip(&blur.d)).for_each(|(p, (y, b))| fix(p, *y, *b));
    } else {
        let y = Plane::new(w, h, px.par_iter().map(y).collect());
        let blur = gauss(&y, sigma);
        px.par_iter_mut().zip(y.d.par_iter().zip(&blur.d)).for_each(|(p, (y, b))| fix(p, *y, *b));
    }
}

/// Repeatable noise in -0.5..0.5, to hide banding when bits are dropped.
#[inline(always)]
pub fn dither(x: usize, y: usize, c: usize) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77) ^ (c as u32).wrapping_mul(0xC2B2_AE3D);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    (h ^ (h >> 15)) as f32 * (1.0 / 4294967296.0) - 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize) -> Rgb {
        let d = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
                [x * 0.9, y * 0.8, (x * y).sqrt()]
            })
            .collect();
        Rgb::new(w, h, d)
    }

    #[test]
    fn zero_sliders_change_nothing_even_through_the_full_path() {
        let img = picture(64, 48);
        let mut r = Renderer::new(Values::default(), Measured::default(), &img);
        r.neutral = false;
        let mut out = img.d.clone();
        r.run(&mut out, 64, &Place::whole(64, 48), 64.0);
        let t = tables();
        for (a, b) in img.d.iter().zip(&out) {
            for c in 0..3 {
                assert!((t.encoded(a[c]) - t.encoded(b[c])).abs() < 1.0 / 255.0, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn every_slider_moves_the_picture_and_stays_in_range() {
        let img = picture(256, 192);
        let m = Measured { gains: [1.8, 0.9, 0.8], red_gap: 0.1, veil: [0.0, 0.02, 0.04], black: 0.1, white: 0.9, ..Measured::default() };
        for id in Values::IDS {
            let (lo, hi, base) = crate::edits::range(id).unwrap();
            for x in [lo, hi] {
                if x == base {
                    continue;
                }
                let mut v = Values::default();
                if *id == "flash_protect" {
                    v.cast = 100.0;
                }
                let run = |v: Values| {
                    let r = Renderer::new(v, m, &img);
                    let mut o = img.d.clone();
                    r.run(&mut o, 256, &Place::whole(256, 192), 4000.0);
                    o
                };
                let before = run(v);
                *v.get_mut(id).unwrap() = x;
                let after = run(v);
                assert!(after.iter().flatten().all(|c| c.is_finite() && *c >= 0.0 && *c <= 1.0), "{id} {x}");
                let d: f32 = before.iter().flatten().zip(after.iter().flatten()).map(|(a, b)| (a - b).abs()).sum();
                assert!(d / 147456.0 > 1e-5, "{id} at {x} does nothing");
            }
        }
    }

    #[test]
    fn row_box_averages() {
        let (w, h) = (23, 17);
        let at = |x: usize, y: usize| ((x * 31 + y * 57) % 19) as f32;
        for r in [1usize, 3, 5] {
            let mut b = RowBox::<1>::new(w, r, h);
            for y in 0..h {
                b.advance(|k, o| box_line(&(0..w).map(|x| [at(x, k)]).collect::<Vec<_>>(), o, r));
                for x in 0..w {
                    let mut s = 0.0;
                    for j in 0..=2 * r {
                        for i in 0..=2 * r {
                            s += at((x + i).saturating_sub(r).min(w - 1), (y + j).saturating_sub(r).min(h - 1));
                        }
                    }
                    assert!((b.sum[x][0] - s).abs() < 1e-2, "{r} {x} {y}");
                }
            }
        }
    }

    #[test]
    fn bands_equal_the_whole_picture() {
        let img = picture(300, 200);
        let m = Measured { gains: [1.8, 0.9, 0.8], red_gap: 0.1, ..Measured::default() };
        let v = Values { cast: 80.0, red: 80.0, noise: 60.0, sharpness: 50.0, definition: 30.0, ..Values::default() };
        let r = Renderer::new(v, m, &img);
        let (whole, long) = (Place::whole(300, 200), 3000.0);
        let mut all = img.d.clone();
        r.run(&mut all, 300, &whole, long);
        let k = r.margin(long);
        for (a, b) in [(0usize, 50usize), (50, 120), (120, 200)] {
            let (from, to) = (a.saturating_sub(k), (b + k).min(200));
            let t = tables();
            let mut px: Vec<Px> = img.d[from * 300..to * 300].iter().map(|p| p.map(|v| t.encoded(v))).collect();
            r.run_band(&mut px, 300, &whole.from_row(from), long, a - from..b - from);
            for i in 0..(b - a) * 300 {
                let (p, q) = (px[(a - from) * 300 + i], all[a * 300 + i]);
                assert!((0..3).all(|c| (p[c] - q[c]).abs() < 1e-3), "{a} {i} {p:?} {q:?}");
            }
        }
    }

    #[test]
    fn tone_curve_never_goes_backwards() {
        for id in ["exposure", "highlights", "shadows", "contrast", "brightness", "black_point"] {
            for x in [-100.0, -50.0, 50.0, 100.0] {
                let mut v = Values::default();
                *v.get_mut(id).unwrap() = x;
                let c = tone_curve(&v, &Measured::default(), 1.0);
                assert!(c.windows(2).all(|w| w[1] >= w[0] - 1e-5), "{id} {x}");
            }
        }
    }
}
