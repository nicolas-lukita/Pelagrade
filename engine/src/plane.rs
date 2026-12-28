//! Small image helpers used on the 512 px analysis copy.
use crate::color::{split, Px};
use rayon::prelude::*;

#[derive(Clone, Debug, Default)]
pub struct Img<T> {
    pub w: usize,
    pub h: usize,
    pub d: Vec<T>,
}

pub type Plane = Img<f32>;
pub type Rgb = Img<Px>;

impl<T: Copy + Send + Sync> Img<T> {
    pub fn new(w: usize, h: usize, d: Vec<T>) -> Self {
        assert_eq!(w * h, d.len());
        Img { w, h, d }
    }
    pub fn map<U: Copy + Send + Sync>(&self, f: impl Fn(T) -> U + Sync + Send) -> Img<U> {
        Img { w: self.w, h: self.h, d: self.d.iter().map(|&x| f(x)).collect() }
    }
}

pub fn zip(a: &Plane, b: &Plane, f: impl Fn(f32, f32) -> f32) -> Plane {
    Plane::new(a.w, a.h, a.d.iter().zip(&b.d).map(|(&x, &y)| f(x, y)).collect())
}

/// Mirror without repeating the edge pixel (OpenCV's default border).
#[inline]
fn mirror(i: isize, n: usize) -> usize {
    if n == 1 {
        return 0;
    }
    let p = 2 * (n as isize - 1);
    let i = i.rem_euclid(p);
    (if i >= n as isize { p - i } else { i }) as usize
}

fn across(row: &[f32], k: &[f32], o: &mut [f32]) {
    let r = (k.len() / 2) as isize;
    let w = row.len();
    for (x, v) in o.iter_mut().enumerate() {
        let x = x as isize;
        *v = if x >= r && x + r < w as isize {
            row[(x - r) as usize..=(x + r) as usize].iter().zip(k).map(|(a, b)| a * b).sum()
        } else {
            k.iter().enumerate().map(|(i, c)| c * row[mirror(x + i as isize - r, w)]).sum()
        };
    }
}

fn down(src: &[f32], w: usize, h: usize, y: usize, k: &[f32], o: &mut [f32]) {
    let r = (k.len() / 2) as isize;
    for (i, c) in k.iter().enumerate() {
        let s = mirror(y as isize + i as isize - r, h) * w;
        for (v, t) in o.iter_mut().zip(&src[s..s + w]) {
            *v += c * t;
        }
    }
}

fn separable(a: &Plane, k: &[f32]) -> Plane {
    let (w, h) = (a.w, a.h);
    let (mut tmp, mut out) = (vec![0f32; w * h], vec![0f32; w * h]);
    tmp.par_chunks_mut(w).zip(a.d.par_chunks(w)).for_each(|(o, row)| across(row, k, o));
    out.par_chunks_mut(w).enumerate().for_each(|(y, o)| down(&tmp, w, h, y, k, o));
    Plane::new(w, h, out)
}

fn kernel(sigma: f32) -> Vec<f32> {
    let r = (sigma * 4.0).round().max(1.0) as isize;
    let k: Vec<f32> = (-r..=r).map(|i| (-0.5 * (i as f32 / sigma).powi(2)).exp()).collect();
    let s: f32 = k.iter().sum();
    k.iter().map(|v| v / s).collect()
}

pub fn gauss(a: &Plane, sigma: f32) -> Plane {
    separable(a, &kernel(sigma))
}

/// `gauss` without starting parallel work.
pub fn gauss_here(a: &Plane, sigma: f32) -> Plane {
    let (w, h, k) = (a.w, a.h, kernel(sigma));
    let (mut tmp, mut out) = (vec![0f32; w * h], vec![0f32; w * h]);
    tmp.chunks_mut(w).zip(a.d.chunks(w)).for_each(|(o, row)| across(row, &k, o));
    out.chunks_mut(w).enumerate().for_each(|(y, o)| down(&tmp, w, h, y, &k, o));
    Plane::new(w, h, out)
}

pub fn gauss_rgb(a: &Rgb, sigma: f32) -> Rgb {
    let c: Vec<Plane> = (0..3).map(|i| gauss(&a.map(|p| p[i]), sigma)).collect();
    Rgb::new(a.w, a.h, (0..a.d.len()).map(|i| [c[0].d[i], c[1].d[i], c[2].d[i]]).collect())
}

/// Box average with radius r, fast at any radius.
pub fn boxed(a: &Plane, r: usize) -> Plane {
    let (w, h, n) = (a.w, a.h, 1.0 / (2 * r + 1) as f32);
    let ri = r as isize;
    let mut tmp = vec![0f32; a.d.len()];
    tmp.par_chunks_mut(w).zip(a.d.par_chunks(w)).for_each(|(o, row)| {
        let mut s: f32 = (-ri..=ri).map(|i| row[mirror(i, w)]).sum();
        for x in 0..w {
            o[x] = s * n;
            let x = x as isize;
            s += row[mirror(x + ri + 1, w)] - row[mirror(x - ri, w)];
        }
    });
    // Columns: bands of rows, each with its own running sum.
    let mut out = vec![0f32; a.d.len()];
    let band = (h / rayon::current_num_threads().max(1)).max(4 * r + 8);
    out.par_chunks_mut(w * band).enumerate().for_each(|(b, o)| {
        let y0 = (b * band) as isize;
        let mut s = vec![0f32; w];
        for i in -ri..=ri {
            let k = mirror(y0 + i, h) * w;
            s.iter_mut().zip(&tmp[k..k + w]).for_each(|(s, t)| *s += t);
        }
        for (j, row) in o.chunks_mut(w).enumerate() {
            row.iter_mut().zip(&s).for_each(|(o, s)| *o = s * n);
            let y = y0 + j as isize;
            let (p, m) = (mirror(y + ri + 1, h) * w, mirror(y - ri, h) * w);
            for x in 0..w {
                s[x] += tmp[p + x] - tmp[m + x];
            }
        }
    });
    Plane::new(w, h, out)
}

/// Read a plane between its pixels; u and v are 0..1 across the picture.
#[inline(always)]
pub fn sample(a: &Plane, u: f32, v: f32) -> f32 {
    let x = (u * a.w as f32 - 0.5).clamp(0.0, (a.w - 1) as f32);
    let y = (v * a.h as f32 - 0.5).clamp(0.0, (a.h - 1) as f32);
    let ((x0, fx), (y0, fy)) = (split(x, (a.w - 1) as f32), split(y, (a.h - 1) as f32));
    let (x1, y1) = ((x0 + 1).min(a.w - 1), (y0 + 1).min(a.h - 1));
    let t = a.d[y0 * a.w + x0] * (1.0 - fx) + a.d[y0 * a.w + x1] * fx;
    let b = a.d[y1 * a.w + x0] * (1.0 - fx) + a.d[y1 * a.w + x1] * fx;
    t * (1.0 - fy) + b * fy
}

/// Percentile (0..100) with linear interpolation, like numpy.
pub fn percentile(v: &[f32], p: f32) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_unstable_by(f32::total_cmp);
    let x = p / 100.0 * (s.len() - 1) as f32;
    let i = x as usize;
    let j = (i + 1).min(s.len() - 1);
    s[i] + (s[j] - s[i]) * (x - i as f32)
}

/// Shrink by averaging, in linear light. `get` reads a source pixel.
/// `step` > 1 skips source rows and columns, for speed on video frames.
pub fn shrink(w: usize, h: usize, long: usize, step: usize, get: impl Fn(usize, usize) -> Px + Sync) -> Rgb {
    let s = (long as f64 / w.max(h) as f64).min(1.0);
    let ow = ((w as f64 * s).round() as usize).max(1);
    let oh = ((h as f64 * s).round() as usize).max(1);
    let (sx, sy) = (w as f64 / ow as f64, h as f64 / oh as f64);
    let spans = |n: usize, s: f64, max: usize, step: usize| -> Vec<Vec<(usize, f32)>> {
        (0..n)
            .map(|i| {
                let (a, b) = (i as f64 * s, (i + 1) as f64 * s);
                let mut v: Vec<(usize, f32)> = (a as usize..(b.ceil() as usize).min(max))
                    .step_by(step)
                    .map(|k| (k, (b.min(k as f64 + 1.0) - a.max(k as f64)) as f32))
                    .filter(|x| x.1 > 1e-6)
                    .collect();
                let t: f32 = v.iter().map(|x| x.1).sum();
                v.iter_mut().for_each(|x| x.1 /= t);
                v
            })
            .collect()
    };
    let (xs, ys) = (spans(ow, sx, w, step), spans(oh, sy, h, step));
    let mut d = vec![[0f32; 3]; ow * oh];
    d.par_chunks_mut(ow).zip(&ys).for_each(|(o, ys)| {
        for &(y, wy) in ys {
            for (o, xs) in o.iter_mut().zip(&xs) {
                for &(x, wx) in xs {
                    let p = get(x, y);
                    let k = wx * wy;
                    o[0] += p[0] * k;
                    o[1] += p[1] * k;
                    o[2] += p[2] * k;
                }
            }
        }
    });
    Rgb::new(ow, oh, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn box_matches_direct_sum() {
        let a = Plane::new(37, 91, (0..37 * 91).map(|i| ((i * 7919) % 101) as f32).collect());
        for r in [1usize, 4, 9] {
            let k = vec![1.0 / (2 * r + 1) as f32; 2 * r + 1];
            let (x, y) = (boxed(&a, r), separable(&a, &k));
            assert!(x.d.iter().zip(&y.d).all(|(a, b)| (a - b).abs() < 2e-3));
        }
    }

    #[test]
    fn shrink_keeps_the_average() {
        let a = shrink(1000, 700, 512, 1, |x, _| [x as f32, 1.0, 0.0]);
        assert_eq!((a.w, a.h), (512, 358));
        let m: f32 = a.d.iter().map(|p| p[0]).sum::<f32>() / a.d.len() as f32;
        assert!((m - 499.5).abs() < 0.5, "{m}");
        assert!(a.d.iter().all(|p| (p[1] - 1.0).abs() < 1e-4));
    }
}
