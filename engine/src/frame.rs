//! Video frames as cameras and phones store them: BT.709 YUV 4:2:0, 8 or 10 bits, or RGBA.
use crate::color::{split, tables, Px};
use crate::error::{err, Result};
use crate::render::dither;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Rgba8,
    Nv12,
    P010,
}

pub struct View<'a> {
    pub format: Format,
    pub w: usize,
    pub h: usize,
    pub stride: usize,
    pub data: &'a [u8],
    pub uv_stride: usize,
    pub uv: &'a [u8],
    pub full_range: bool,
}

pub struct ViewMut<'a> {
    pub format: Format,
    pub w: usize,
    pub h: usize,
    pub stride: usize,
    pub data: &'a mut [u8],
    pub uv_stride: usize,
    pub uv: &'a mut [u8],
    pub full_range: bool,
}

/// Bytes needed for the two planes.
pub fn sizes(f: Format, h: usize, stride: usize, uv_stride: usize) -> (usize, usize) {
    match f {
        Format::Rgba8 => (stride * h, 0),
        _ => (stride * h, uv_stride * h.div_ceil(2)),
    }
}

fn check(f: Format, w: usize, h: usize, stride: usize, uv_stride: usize, d: usize, uv: usize) -> Result<()> {
    let row = match f {
        Format::Rgba8 => w * 4,
        Format::Nv12 => w,
        Format::P010 => w * 2,
    };
    let uv_row = match f {
        Format::Rgba8 => 0,
        Format::Nv12 => w.div_ceil(2) * 2,
        Format::P010 => w.div_ceil(2) * 4,
    };
    let (a, b) = sizes(f, h, stride, uv_stride);
    if w == 0 || h == 0 || stride < row || uv_stride < uv_row || d < a || uv < b {
        return err("bad_argument", "frame size and stride do not match the data");
    }
    Ok(())
}

/// Offset and scale for luma and chroma, on an 8-bit scale.
fn scale(full: bool) -> (f32, f32, f32) {
    if full { (0.0, 255.0, 255.0) } else { (16.0, 219.0, 224.0) }
}

impl View<'_> {
    pub fn check(&self) -> Result<()> {
        check(self.format, self.w, self.h, self.stride, self.uv_stride, self.data.len(), self.uv.len())
    }

    #[inline(always)]
    fn sample(&self, d: &[u8], i: usize) -> f32 {
        if self.format == Format::P010 {
            u16::from_le_bytes([d[2 * i], d[2 * i + 1]]) as f32 * (1.0 / 256.0)
        } else {
            d[i] as f32
        }
    }

    /// One pixel with plain chroma, for measuring.
    #[inline(always)]
    pub fn pixel(&self, x: usize, y: usize) -> Px {
        let t = tables();
        let row = &self.data[y * self.stride..];
        if self.format == Format::Rgba8 {
            return [0, 1, 2].map(|c| t.lin8[row[4 * x + c] as usize]);
        }
        let (off, ys, cs) = scale(self.full_range);
        let c = &self.uv[(y / 2) * self.uv_stride..];
        let k = x / 2 * 2;
        let (u, v) = ((self.sample(c, k) - 128.0) / cs, (self.sample(c, k + 1) - 128.0) / cs);
        to_rgb((self.sample(row, x) - off) / ys, u, v).map(|v| t.linear(v))
    }

    /// Rows from `y0` on, encoded 0..1. The frame must have passed `check`.
    pub fn read_rows(&self, y0: usize, out: &mut [Px]) {
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") {
            #[target_feature(enable = "avx2")]
            unsafe fn wide(f: &View, y0: usize, out: &mut [Px]) {
                f.read_plain(y0, out)
            }
            return unsafe { wide(self, y0, out) };
        }
        self.read_plain(y0, out)
    }

    #[inline(always)]
    fn read_plain(&self, y0: usize, out: &mut [Px]) {
        if self.format == Format::Rgba8 {
            for (i, o) in out.chunks_exact_mut(self.w).enumerate() {
                for (o, p) in o.iter_mut().zip(self.data[(y0 + i) * self.stride..].chunks_exact(4)) {
                    *o = [0, 1, 2].map(|c| p[c] as f32 * (1.0 / 255.0));
                }
            }
            return;
        }
        let (off, ys, cs) = scale(self.full_range);
        let (cw, ch) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let mut line = vec![[0f32; 2]; cw + 1];
        for (i, o) in out.chunks_exact_mut(self.w).enumerate() {
            // Chroma sits level with even columns and halfway between rows.
            let y = y0 + i;
            let near = y / 2;
            let far = if y % 2 == 0 { near.saturating_sub(1) } else { (near + 1).min(ch - 1) };
            let (a, b) = (&self.uv[near * self.uv_stride..], &self.uv[far * self.uv_stride..]);
            for (x, l) in line[..cw].iter_mut().enumerate() {
                for k in 0..2 {
                    l[k] = (0.75 * self.sample(a, 2 * x + k) + 0.25 * self.sample(b, 2 * x + k) - 128.0) / cs;
                }
            }
            line[cw] = line[cw - 1];
            let row = &self.data[y * self.stride..];
            for (x, o) in o.iter_mut().enumerate() {
                let (c, n) = (line[x / 2], line[x.div_ceil(2)]);
                *o = to_rgb((self.sample(row, x) - off) / ys, 0.5 * (c[0] + n[0]), 0.5 * (c[1] + n[1]));
            }
        }
    }
}

#[inline(always)]
fn to_rgb(l: f32, u: f32, v: f32) -> Px {
    [l + 1.5748 * v, l - 0.187324 * u - 0.468124 * v, l + 1.8556 * u].map(|v| v.max(0.0).min(1.0))
}

/// Read a frame as linear light.
pub fn read(f: &View) -> Result<Vec<Px>> {
    f.check()?;
    let mut out = vec![[0f32; 3]; f.w * f.h];
    out.par_chunks_mut(f.w * BAND).enumerate().for_each(|(i, o)| {
        let t = tables();
        f.read_rows(i * BAND, o);
        o.iter_mut().for_each(|p| *p = p.map(|v| t.linear(v)));
    });
    Ok(out)
}

/// Rows handled together. Even, because two rows share their chroma.
pub const BAND: usize = 48;

/// Write a frame band by band. `fill` gives the linear pixels of the rows from `y0` on.
pub fn write_bands(f: &mut ViewMut, fill: impl Fn(usize, &mut [Px]) + Sync) -> Result<()> {
    check(f.format, f.w, f.h, f.stride, f.uv_stride, f.data.len(), f.uv.len())?;
    let (w, h, format, full) = (f.w, f.h, f.format, f.full_range);
    let (stride, uv_stride) = (f.stride, f.uv_stride);
    let (n, uv_n) = sizes(format, h, stride, uv_stride);
    let band = |(i, (d, uv)): (usize, (&mut [u8], &mut [u8]))| {
        let y0 = i * BAND;
        let rows = BAND.min(h - y0);
        SCRATCH.with_borrow_mut(|px| {
            px.resize(w * rows, [0.0; 3]);
            fill(y0, px);
            #[cfg(target_arch = "x86_64")]
            if std::arch::is_x86_feature_detected!("avx2") {
                #[target_feature(enable = "avx2")]
                #[allow(clippy::too_many_arguments)]
                unsafe fn wide(p: &[Px], w: usize, y0: usize, f: Format, full: bool, d: &mut [u8], s: usize, uv: &mut [u8], us: usize) {
                    write_rows(p, w, y0, f, full, d, s, uv, us)
                }
                return unsafe { wide(px, w, y0, format, full, d, stride, uv, uv_stride) };
            }
            write_rows(px, w, y0, format, full, d, stride, uv, uv_stride)
        });
    };
    if format == Format::Rgba8 {
        f.data[..n].par_chunks_mut(stride * BAND).map(|d| (d, &mut [][..])).enumerate().for_each(band);
    } else {
        f.data[..n].par_chunks_mut(stride * BAND).zip(f.uv[..uv_n].par_chunks_mut(uv_stride * BAND / 2)).enumerate().for_each(band);
    }
    Ok(())
}

thread_local! {
    /// Kept between frames, because asking for fresh memory every time is slow.
    static SCRATCH: std::cell::RefCell<Vec<Px>> = const { std::cell::RefCell::new(vec![]) };
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn write_rows(px: &[Px], w: usize, y0: usize, format: Format, full: bool, d: &mut [u8], stride: usize, uv: &mut [u8], uv_stride: usize) {
    let t = tables();
    if format == Format::Rgba8 {
        for (i, (o, p)) in d.chunks_mut(stride).zip(px.chunks_exact(w)).enumerate() {
            for (x, (o, p)) in o.chunks_exact_mut(4).zip(p).enumerate() {
                for c in 0..3 {
                    o[c] = (t.encoded(p[c].min(1.0)) * 255.0 + 0.5 + dither(x, y0 + i, c)).clamp(0.0, 255.0) as u8;
                }
                o[3] = 255;
            }
        }
        return;
    }
    let deep = format == Format::P010;
    let (off, ys, cs) = scale(full);
    let put = |d: &mut [u8], i: usize, v: f32, n: f32| {
        if deep {
            let q = (split(v * 4.0 + 0.5 + n, 1023.0).0 as u16) << 6;
            d[2 * i..2 * i + 2].copy_from_slice(&q.to_le_bytes());
        } else {
            d[i] = split(v + 0.5 + n, 255.0).0 as u8;
        }
    };
    let mut c = vec![[0f32; 2]; w];
    for (k, ((yo, uvo), p)) in d.chunks_mut(stride * 2).zip(uv.chunks_mut(uv_stride)).zip(px.chunks(w * 2)).enumerate() {
        let rows = p.len() / w;
        let y = y0 + 2 * k;
        c.fill([0.0; 2]);
        for r in 0..rows {
            let line = &mut yo[r * stride..];
            for (x, (q, c)) in p[r * w..(r + 1) * w].iter().zip(&mut c).enumerate() {
                let [r8, g8, b8] = q.map(|v| t.encoded(v.min(1.0)));
                let l = 0.2126 * r8 + 0.7152 * g8 + 0.0722 * b8;
                c[0] += (b8 - l) / 1.8556 / rows as f32;
                c[1] += (r8 - l) / 1.5748 / rows as f32;
                put(line, x, l * ys + off, dither(x, y + r, 0));
            }
        }
        for x in 0..w.div_ceil(2) {
            let (m, a, b) = (c[2 * x], c[(2 * x).saturating_sub(1)], c[(2 * x + 1).min(w - 1)]);
            for i in 0..2 {
                let v = 0.5 * m[i] + 0.25 * (a[i] + b[i]);
                put(uvo, 2 * x + i, v * cs + 128.0, dither(x, y / 2, i + 1));
            }
        }
    }
}

/// Write linear light into a frame.
pub fn write(px: &[Px], f: &mut ViewMut) -> Result<()> {
    if px.len() != f.w * f.h {
        return err("bad_argument", "input and output frames must have the same size");
    }
    let w = f.w;
    write_bands(f, |y0, o| o.copy_from_slice(&px[y0 * w..y0 * w + o.len()]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_survive_a_round_trip() {
        let (w, h) = (66, 38);
        let t = tables();
        let px: Vec<Px> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
                [0.2 + 0.5 * x, 0.3 + 0.4 * y, 0.6 - 0.3 * x].map(|v| t.linear(v))
            })
            .collect();
        for (format, bytes, tol) in [(Format::Rgba8, 4, 1.1), (Format::Nv12, 1, 4.0), (Format::P010, 2, 2.0)] {
            for full_range in [false, true] {
                let stride = w * bytes + 10;
                let uv_stride = if format == Format::Rgba8 { 0 } else { stride };
                let (a, b) = sizes(format, h, stride, uv_stride);
                let (mut data, mut uv) = (vec![0u8; a], vec![0u8; b]);
                write(&px, &mut ViewMut { format, w, h, stride, data: &mut data, uv_stride, uv: &mut uv, full_range }).unwrap();
                let back = read(&View { format, w, h, stride, data: &data, uv_stride, uv: &uv, full_range }).unwrap();
                for (i, (p, q)) in px.iter().zip(&back).enumerate() {
                    if i % w < 2 || i % w > w - 3 {
                        continue; // half-size chroma cannot follow a gradient past the edge
                    }
                    for c in 0..3 {
                        let d = (t.encoded(p[c]) - t.encoded(q[c])).abs() * 255.0;
                        assert!(d < tol, "{format:?} {full_range} {d}");
                    }
                }
            }
        }
    }

    #[test]
    fn short_buffers_are_refused() {
        let d = vec![0u8; 100];
        let v = View { format: Format::Nv12, w: 64, h: 64, stride: 64, data: &d, uv_stride: 64, uv: &d, full_range: false };
        assert!(read(&v).is_err());
    }
}
