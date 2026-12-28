//! Video frames as cameras and phones store them: BT.709 YUV 4:2:0, 8 or 10 bits, or RGBA.
use crate::color::{tables, Px};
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

/// Read a frame as linear light.
pub fn read(f: &View) -> Result<Vec<Px>> {
    check(f.format, f.w, f.h, f.stride, f.uv_stride, f.data.len(), f.uv.len())?;
    let t = tables();
    let mut out = vec![[0f32; 3]; f.w * f.h];
    if f.format == Format::Rgba8 {
        out.par_chunks_mut(f.w).enumerate().for_each(|(y, o)| {
            for (o, p) in o.iter_mut().zip(f.data[y * f.stride..].chunks_exact(4)) {
                *o = [t.lin8[p[0] as usize], t.lin8[p[1] as usize], t.lin8[p[2] as usize]];
            }
        });
        return Ok(out);
    }
    let deep = f.format == Format::P010;
    let get = |d: &[u8], i: usize| -> f32 {
        if deep { u16::from_le_bytes([d[2 * i], d[2 * i + 1]]) as f32 * (1.0 / 256.0) } else { d[i] as f32 }
    };
    let (off, ys, cs) = scale(f.full_range);
    let (cw, ch) = (f.w.div_ceil(2), f.h.div_ceil(2));
    out.par_chunks_mut(f.w).enumerate().for_each(|(y, o)| {
        // Chroma sits level with even columns and halfway between rows.
        let near = y / 2;
        let far = if y % 2 == 0 { near.saturating_sub(1) } else { (near + 1).min(ch - 1) };
        let (a, b) = (&f.uv[near * f.uv_stride..], &f.uv[far * f.uv_stride..]);
        let line: Vec<[f32; 2]> = (0..cw)
            .map(|x| {
                let c = |k: usize| (0.75 * get(a, 2 * x + k) + 0.25 * get(b, 2 * x + k) - 128.0) / cs;
                [c(0), c(1)]
            })
            .collect();
        let row = &f.data[y * f.stride..];
        for (x, o) in o.iter_mut().enumerate() {
            let l = (get(row, x) - off) / ys;
            let c = line[x / 2];
            let n = if x % 2 == 0 { c } else { line[(x / 2 + 1).min(cw - 1)] };
            let (u, v) = (0.5 * (c[0] + n[0]), 0.5 * (c[1] + n[1]));
            *o = [
                t.linear(l + 1.5748 * v),
                t.linear(l - 0.187324 * u - 0.468124 * v),
                t.linear(l + 1.8556 * u),
            ];
        }
    });
    Ok(out)
}

/// Write linear light into a frame.
pub fn write(px: &[Px], f: &mut ViewMut) -> Result<()> {
    check(f.format, f.w, f.h, f.stride, f.uv_stride, f.data.len(), f.uv.len())?;
    if px.len() != f.w * f.h {
        return err("bad_argument", "input and output frames must have the same size");
    }
    let t = tables();
    let w = f.w;
    if f.format == Format::Rgba8 {
        f.data.par_chunks_mut(f.stride).zip(px.par_chunks(w)).enumerate().for_each(|(y, (o, p))| {
            for (x, (o, p)) in o.chunks_exact_mut(4).zip(p).enumerate() {
                for c in 0..3 {
                    o[c] = (t.encoded(p[c].min(1.0)) * 255.0 + 0.5 + dither(x, y, c)).clamp(0.0, 255.0) as u8;
                }
                o[3] = 255;
            }
        });
        return Ok(());
    }
    let deep = f.format == Format::P010;
    let (off, ys, cs) = scale(f.full_range);
    let put = |d: &mut [u8], i: usize, v: f32, n: f32| {
        if deep {
            let q = ((v * 4.0 + 0.5 + n).clamp(0.0, 1023.0) as u16) << 6;
            d[2 * i..2 * i + 2].copy_from_slice(&q.to_le_bytes());
        } else {
            d[i] = (v + 0.5 + n).clamp(0.0, 255.0) as u8;
        }
    };
    let (stride, uv_stride) = (f.stride, f.uv_stride);
    f.data
        .par_chunks_mut(stride * 2)
        .zip(f.uv.par_chunks_mut(uv_stride))
        .zip(px.par_chunks(w * 2))
        .enumerate()
        .for_each(|(k, ((yo, uvo), p))| {
            let rows = p.len() / w;
            let mut c = vec![[0f32; 2]; w];
            for r in 0..rows {
                for x in 0..w {
                    let q = p[r * w + x];
                    let [r8, g8, b8] = q.map(|v| t.encoded(v.min(1.0)));
                    let l = 0.2126 * r8 + 0.7152 * g8 + 0.0722 * b8;
                    c[x][0] += (b8 - l) / 1.8556 / rows as f32;
                    c[x][1] += (r8 - l) / 1.5748 / rows as f32;
                    put(&mut yo[r * stride..], x, l * ys + off, dither(x, 2 * k + r, 0));
                }
            }
            for x in 0..w.div_ceil(2) {
                let (m, a, b) = (c[2 * x], c[(2 * x).saturating_sub(1)], c[(2 * x + 1).min(w - 1)]);
                for i in 0..2 {
                    let v = 0.5 * m[i] + 0.25 * (a[i] + b[i]);
                    put(uvo, 2 * x + i, v * cs + 128.0, dither(x, k, i + 1));
                }
            }
        });
    Ok(())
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
