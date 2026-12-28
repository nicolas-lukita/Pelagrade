//! Open photos, cut out the wanted view, and write full-quality files.
use crate::analyze::SMALL;
use crate::color::{luma, tables, Px};
use crate::edits::{Edits, Geometry};
use crate::error::{err, Error, Result};
use crate::exif::Exif;
use crate::plane::{shrink, Rgb};
use crate::render::{dither, Place, Renderer};
use rayon::prelude::*;
use std::path::Path;

/// Encoded pixels. Photos keep their 8 bits; smaller copies use 16.
pub enum Data {
    U8(Vec<[u8; 3]>),
    U16(Vec<[u16; 3]>),
}

pub struct Level {
    pub w: usize,
    pub h: usize,
    pub d: Data,
}

impl Level {
    #[inline(always)]
    pub fn get(&self, x: usize, y: usize) -> Px {
        let t = tables();
        match &self.d {
            Data::U8(d) => d[y * self.w + x].map(|v| t.lin8[v as usize]),
            Data::U16(d) => d[y * self.w + x].map(|v| t.lin16[v as usize]),
        }
    }
    fn half(&self) -> Level {
        let (w, h) = ((self.w / 2).max(1), (self.h / 2).max(1));
        let t = tables();
        let mut d = vec![[0u16; 3]; w * h];
        d.par_chunks_mut(w).enumerate().for_each(|(y, o)| {
            for (x, o) in o.iter_mut().enumerate() {
                let (x1, y1) = ((2 * x + 1).min(self.w - 1), (2 * y + 1).min(self.h - 1));
                let q = [self.get(2 * x, 2 * y), self.get(x1, 2 * y), self.get(2 * x, y1), self.get(x1, y1)];
                for c in 0..3 {
                    let v = (q[0][c] + q[1][c] + q[2][c] + q[3][c]) * 0.25;
                    o[c] = (t.encoded(v) * 65535.0 + 0.5) as u16;
                }
            }
        });
        Level { w, h, d: Data::U16(d) }
    }
}

pub struct Photo {
    pub w: usize,
    pub h: usize,
    /// Full size, then half, quarter and so on.
    pub levels: Vec<Level>,
    pub small: Rgb,
    exif: Option<Exif>,
    is_jpeg: bool,
}

pub fn load(path: &Path) -> Result<Photo> {
    let bytes = std::fs::read(path)?;
    decode(&bytes)
}

fn bad(e: impl std::fmt::Display) -> Error {
    Error { code: "damaged_file", message: e.to_string() }
}

const MAX_PIXELS: usize = 150_000_000;

pub fn decode(bytes: &[u8]) -> Result<Photo> {
    let is_jpeg = bytes.starts_with(&[0xFF, 0xD8]);
    let (w, h, mut px, icc, exif);
    if is_jpeg {
        use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
        let o = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB).set_max_width(65535).set_max_height(65535);
        let mut d = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(bytes), o);
        d.decode_headers().map_err(bad)?;
        let (iw, ih) = d.dimensions().ok_or_else(|| bad("no size"))?;
        if iw * ih > MAX_PIXELS {
            return err("too_large", "the photo is larger than 150 megapixels");
        }
        let raw = d.decode().map_err(bad)?;
        if raw.len() != iw * ih * 3 {
            return err("damaged_file", "the photo is cut short");
        }
        (w, h) = (iw, ih);
        px = Data::U8(raw.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect());
        icc = d.icc_profile();
        exif = d.exif().and_then(|e| Exif::parse(e));
    } else {
        let fmt = match image::guess_format(bytes) {
            Ok(f @ (image::ImageFormat::Png | image::ImageFormat::Tiff)) => f,
            _ => return err("unsupported_format", "only JPEG, PNG and TIFF photos can be opened"),
        };
        use image::ImageDecoder;
        let r = image::ImageReader::with_format(std::io::Cursor::new(bytes), fmt);
        let mut d = r.into_decoder().map_err(bad)?;
        let (iw, ih) = d.dimensions();
        if iw as usize * ih as usize > MAX_PIXELS {
            return err("too_large", "the photo is larger than 150 megapixels");
        }
        icc = d.icc_profile().ok().flatten();
        exif = d.exif_metadata().ok().flatten().and_then(|e| Exif::parse(&e));
        let img = image::DynamicImage::from_decoder(d).map_err(bad)?;
        (w, h) = (iw as usize, ih as usize);
        let deep = img.color().bytes_per_pixel() / img.color().channel_count() > 1;
        px = if deep {
            Data::U16(img.into_rgb16().pixels().map(|p| p.0).collect())
        } else {
            Data::U8(img.into_rgb8().pixels().map(|p| p.0).collect())
        };
    }
    if w == 0 || h == 0 {
        return err("damaged_file", "the photo has no pixels");
    }
    if let Some(icc) = icc {
        to_srgb(&mut px, &icc);
    }
    let turn = exif.as_ref().map_or(1, |e| e.orientation());
    Ok(Photo::new(orient(Level { w, h, d: px }, turn), exif, is_jpeg))
}

impl Photo {
    fn new(full: Level, exif: Option<Exif>, is_jpeg: bool) -> Photo {
        let small = shrink(full.w, full.h, SMALL, 1, |x, y| full.get(x, y));
        let mut levels = vec![full];
        while levels.last().map_or(false, |l| l.w.max(l.h) > 900) {
            let next = levels[levels.len() - 1].half();
            levels.push(next);
        }
        Photo { w: levels[0].w, h: levels[0].h, levels, small, exif, is_jpeg }
    }

    /// One moment of a clip, so it can be shown like a photo.
    pub fn from_frame(px: Vec<Px>, w: usize, h: usize) -> Photo {
        let t = tables();
        let d = px.par_iter().map(|p| p.map(|v| (t.encoded(v) * 65535.0 + 0.5) as u16)).collect();
        Photo::new(Level { w, h, d: Data::U16(d) }, None, false)
    }
}

/// Convert pixels with another color profile (such as Adobe RGB) to sRGB.
fn to_srgb(px: &mut Data, icc: &[u8]) {
    use moxcms::{ColorProfile, Layout, TransformOptions};
    let Ok(from) = ColorProfile::new_from_slice(icc) else { return };
    let to = ColorProfile::new_srgb();
    let o = TransformOptions::default();
    let Ok(probe) = from.create_transform_8bit(Layout::Rgb, &to, Layout::Rgb, o) else { return };
    // Do not touch the pixels when the profile already is sRGB.
    let test: Vec<u8> = (0..125).flat_map(|i| [(i % 5) * 63, (i / 5 % 5) * 63, (i / 25) * 63]).collect();
    let mut out = vec![0u8; test.len()];
    if probe.transform(&test, &mut out).is_err() || test.iter().zip(&out).all(|(a, b)| a.abs_diff(*b) <= 2) {
        return;
    }
    match px {
        Data::U8(d) => d.par_chunks_mut(65536).for_each(|c| {
            let src = c.to_vec();
            let _ = probe.transform(src.as_flattened(), c.as_flattened_mut());
        }),
        Data::U16(d) => {
            if let Ok(t) = from.create_transform_16bit(Layout::Rgb, &to, Layout::Rgb, o) {
                d.par_chunks_mut(65536).for_each(|c| {
                    let src = c.to_vec();
                    let _ = t.transform(src.as_flattened(), c.as_flattened_mut());
                });
            }
        }
    }
}

fn orient(l: Level, tag: u16) -> Level {
    if !(2..=8).contains(&tag) {
        return l;
    }
    let (w, h) = if tag >= 5 { (l.h, l.w) } else { (l.w, l.h) };
    let from = |x: usize, y: usize| match tag {
        2 => (l.w - 1 - x, y),
        3 => (l.w - 1 - x, l.h - 1 - y),
        4 => (x, l.h - 1 - y),
        5 => (y, x),
        6 => (y, l.h - 1 - x),
        7 => (l.w - 1 - y, l.h - 1 - x),
        _ => (l.w - 1 - y, x),
    };
    fn turn<T: Copy + Send + Sync + Default>(d: &[T], sw: usize, w: usize, h: usize, f: impl Fn(usize, usize) -> (usize, usize) + Sync) -> Vec<T> {
        let mut o = vec![T::default(); w * h];
        o.par_chunks_mut(w).enumerate().for_each(|(y, r)| {
            for (x, p) in r.iter_mut().enumerate() {
                let (a, b) = f(x, y);
                *p = d[b * sw + a];
            }
        });
        o
    }
    let d = match &l.d {
        Data::U8(d) => Data::U8(turn(d, l.w, w, h, from)),
        Data::U16(d) => Data::U16(turn(d, l.w, w, h, from)),
    };
    Level { w, h, d }
}

/// The finished picture: its size at full quality and where each point comes from.
pub struct View {
    pub w: f64,
    pub h: f64,
    sw: f64,
    sh: f64,
    g: Geometry,
    zoom: f64,
}

impl View {
    pub fn new(sw: usize, sh: usize, g: &Geometry, uncropped: bool) -> View {
        let mut g = *g;
        if uncropped {
            g.crop = [0.0, 0.0, 1.0, 1.0];
        }
        let (sw, sh) = (sw as f64, sh as f64);
        let (fw, fh) = if g.turns % 2 == 1 { (sh, sw) } else { (sw, sh) };
        let a = g.straighten.to_radians();
        let (s, c) = (a.sin().abs(), a.cos().abs());
        // Zoom in just enough that a straightened picture has no empty corners.
        let zoom = (c + s * fh / fw).max(c + s * fw / fh);
        View { w: (g.crop[2] * fw / zoom).max(1.0), h: (g.crop[3] * fh / zoom).max(1.0), sw, sh, g, zoom }
    }

    /// A point of the finished picture (0..1) in the source picture (0..1).
    pub fn source(&self, x: f64, y: f64) -> (f64, f64) {
        let g = &self.g;
        let (fw, fh) = if g.turns % 2 == 1 { (self.sh, self.sw) } else { (self.sw, self.sh) };
        let px = (g.crop[0] + x * g.crop[2] - 0.5) * fw / self.zoom;
        let py = (g.crop[1] + y * g.crop[3] - 0.5) * fh / self.zoom;
        let (s, c) = g.straighten.to_radians().sin_cos();
        // Positive straighten turns the picture clockwise.
        let (mut u, v) = ((px * c + py * s) / fw + 0.5, (-px * s + py * c) / fh + 0.5);
        if g.flip {
            u = 1.0 - u;
        }
        match g.turns % 4 {
            1 => (v, 1.0 - u),
            2 => (1.0 - u, 1.0 - v),
            3 => (1.0 - v, u),
            _ => (u, v),
        }
    }

    /// Map output pixels of a `w` x `h` image showing `region` to the source.
    pub fn place(&self, region: [f64; 4], w: usize, h: usize) -> Place {
        let at = |i: f64, j: f64| {
            self.source(region[0] + (i + 0.5) / w as f64 * region[2], region[1] + (j + 0.5) / h as f64 * region[3])
        };
        let (o, x, y) = (at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0));
        Place { u: [x.0 - o.0, y.0 - o.0, o.0], v: [x.1 - o.1, y.1 - o.1, o.1] }
    }
}

fn cubic(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

/// Read the output pixels from the source. Exact copy when nothing is resized or tilted.
pub fn resample(levels: &[Level], p: &Place, w: usize, h: usize) -> Vec<Px> {
    let full = &levels[0];
    let step = |l: &Level| {
        let ax = (p.u[0] * l.w as f64).hypot(p.v[0] * l.h as f64);
        let ay = (p.u[1] * l.w as f64).hypot(p.v[1] * l.h as f64);
        ax.max(ay)
    };
    let l = levels.iter().find(|l| step(l) <= 1.5).unwrap_or(&levels[levels.len() - 1]);
    let (lw, lh) = (l.w as f64, l.h as f64);
    let (a, b, c) = (p.u[0] * lw, p.u[1] * lw, p.u[2] * lw - 0.5);
    let (d, e, f) = (p.v[0] * lh, p.v[1] * lh, p.v[2] * lh - 0.5);
    // A whole-pixel map stays within a tenth of a pixel across the picture.
    let drift = 0.1 / w.max(h) as f64;
    let whole = |v: f64| (v - v.round()).abs() < drift;
    let exact = std::ptr::eq(l, full) && [a, b, d, e].iter().all(|v| whole(*v) && v.abs() < 1.5);
    let mut out = vec![[0f32; 3]; w * h];
    let (mx, my) = (l.w as i64 - 1, l.h as i64 - 1);
    if exact {
        let r = |v: f64| v.round() as i64;
        let (a, b, c, d, e, f) = (r(a), r(b), r(c), r(d), r(e), r(f));
        out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let (x, y) = (x as i64, y as i64);
                *o = l.get((a * x + b * y + c).clamp(0, mx) as usize, (d * x + e * y + f).clamp(0, my) as usize);
            }
        });
        return out;
    }
    let sharp = step(l) <= 1.05; // near full size or enlarging: keep detail
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            let (fx, fy) = (x as f64, y as f64);
            let sx = (a * fx + b * fy + c).clamp(0.0, mx as f64);
            let sy = (d * fx + e * fy + f).clamp(0.0, my as f64);
            let (ix, iy) = (sx.floor() as i64, sy.floor() as i64);
            let (tx, ty) = ((sx - ix as f64) as f32, (sy - iy as f64) as f32);
            let get = |x: i64, y: i64| l.get(x.clamp(0, mx) as usize, y.clamp(0, my) as usize);
            let mut s = [0f32; 3];
            if sharp {
                let (kx, ky) = (cubic(tx), cubic(ty));
                for j in 0..4 {
                    for i in 0..4 {
                        let k = kx[i] * ky[j];
                        let q = get(ix + i as i64 - 1, iy + j as i64 - 1);
                        (0..3).for_each(|c| s[c] += k * q[c]);
                    }
                }
            } else {
                for (i, j, k) in [(0, 0, (1.0 - tx) * (1.0 - ty)), (1, 0, tx * (1.0 - ty)), (0, 1, (1.0 - tx) * ty), (1, 1, tx * ty)] {
                    let q = get(ix + i, iy + j);
                    (0..3).for_each(|c| s[c] += k * q[c]);
                }
            }
            *o = s.map(|v| v.max(0.0));
        }
    });
    out
}

pub struct PreviewOptions {
    pub max_w: usize,
    pub max_h: usize,
    pub region: [f64; 4],
    pub uncropped: bool,
}

/// Untouched pixels of a view, where they come from, the long side of the whole picture at
/// this scale, and the size.
pub fn cut(ph: &Photo, g: &Geometry, o: &PreviewOptions) -> (Vec<Px>, Place, f32, usize, usize) {
    let view = View::new(ph.w, ph.h, g, o.uncropped);
    let (rw, rh) = (view.w * o.region[2], view.h * o.region[3]);
    let s = (o.max_w as f64 / rw).min(o.max_h as f64 / rh).min(1.0);
    let (w, h) = (((rw * s).round() as usize).max(1), ((rh * s).round() as usize).max(1));
    let place = view.place(o.region, w, h);
    (resample(&ph.levels, &place, w, h), place, (ph.w.max(ph.h) as f64 * s) as f32, w, h)
}

pub fn to_rgba(px: &[Px]) -> Vec<u8> {
    let t = tables();
    let mut out = vec![255u8; px.len() * 4];
    out.par_chunks_mut(4 * 4096).zip(px.par_chunks(4096)).for_each(|(o, p)| {
        for (o, p) in o.chunks_exact_mut(4).zip(p) {
            for c in 0..3 {
                o[c] = (t.encoded(p[c].min(1.0)) * 255.0 + 0.5) as u8;
            }
        }
    });
    out
}

/// Make the point neutral by moving warmth and tint.
pub fn pick_white(ph: &Photo, e: &Edits, x: f64, y: f64, seconds: f64) -> Result<Edits> {
    let r = 0.006;
    let region = [(x - r).clamp(0.0, 1.0 - 2.0 * r), (y - r).clamp(0.0, 1.0 - 2.0 * r), 2.0 * r, 2.0 * r];
    let o = PreviewOptions { max_w: 24, max_h: 24, region, uncropped: false };
    let (px, place, long, w, _) = cut(ph, &e.geometry, &o);
    let mut e = e.clone();
    for _ in 0..6 {
        let (v, m) = e.at(seconds);
        let mut px = px.clone();
        Renderer::new(v, m, &ph.small).run(&mut px, w, &place, long);
        let mut s = [0f64; 3];
        px.iter().for_each(|p| (0..3).for_each(|c| s[c] += p[c] as f64));
        let p = s.map(|v| (v / px.len() as f64) as f32);
        if luma(p) < 0.001 || p.iter().any(|v| *v > 0.995) {
            return err("bad_point", "that spot is too dark or too bright to measure");
        }
        let [l, a, b] = crate::color::to_oklab(p);
        if a.abs() < 0.0015 && b.abs() < 0.0015 {
            break;
        }
        let boost = (1.0 + v.saturation / 100.0 * 1.4).max(0.2);
        let mv = |now: f32, d: f32| now - d / (0.08 * l * boost) * 100.0;
        // For clips, work from the typical value so the change lands on this frame.
        let (w0, t0) = (e.values["warmth"], e.values["tint"]);
        let set = serde_json::json!({"set": {
            "warmth": w0 + mv(v.warmth, b) - v.warmth, "tint": t0 + mv(v.tint, a) - v.tint}});
        e.update(&set)?;
    }
    Ok(e)
}

pub struct ExportOptions {
    pub format: String,
    pub quality: u8,
}

/// Write the finished photo. `progress` returns false to stop.
pub fn export(ph: &Photo, source: &Path, e: &Edits, o: &ExportOptions, out: &Path, progress: &dyn Fn(f32) -> bool) -> Result<(usize, usize)> {
    if o.format == "jpeg" && ph.is_jpeg && e.is_identity() {
        std::fs::copy(source, out)?;
        return Ok((ph.w, ph.h));
    }
    let view = View::new(ph.w, ph.h, &e.geometry, false);
    let (w, h) = (view.w.round() as usize, view.h.round() as usize);
    let place = view.place([0.0, 0.0, 1.0, 1.0], w, h);
    let mut px = resample(&ph.levels, &place, w, h);
    if !progress(0.2) {
        return err("cancelled", "cancelled");
    }
    let (v, m) = e.at(0.0);
    Renderer::new(v, m, &ph.small).run(&mut px, w, &place, ph.w.max(ph.h) as f32);
    if !progress(0.6) {
        return err("cancelled", "cancelled");
    }
    let t = tables();
    let icc = moxcms::ColorProfile::new_srgb().encode().map_err(|e| Error { code: "internal", message: format!("{e:?}") })?;
    let exif = ph.exif.as_ref();
    let sixteen = |big: bool| -> Vec<u8> {
        let mut d = vec![0u8; px.len() * 6];
        d.par_chunks_mut(6 * 4096).zip(px.par_chunks(4096)).for_each(|(o, p)| {
            for (o, p) in o.chunks_exact_mut(6).zip(p) {
                for c in 0..3 {
                    let v = (t.encoded(p[c].min(1.0)) * 65535.0 + 0.5) as u16;
                    o[2 * c..2 * c + 2].copy_from_slice(&if big { v.to_be_bytes() } else { v.to_le_bytes() });
                }
            }
        });
        d
    };
    let fail = |e: &dyn std::fmt::Display| Error { code: "write_failed", message: e.to_string() };
    match o.format.as_str() {
        "jpeg" => {
            if w > 65535 || h > 65535 {
                return err("too_large", "too large for JPEG");
            }
            let mut d = vec![0u8; px.len() * 3];
            // Without a color change there is nothing to hide, so keep the exact values.
            let amount = if e.no_color_change() { 0.0 } else { 1.0 };
            d.par_chunks_mut(3 * w).zip(px.par_chunks(w)).enumerate().for_each(|(y, (o, p))| {
                for (x, (o, p)) in o.chunks_exact_mut(3).zip(p).enumerate() {
                    for c in 0..3 {
                        o[c] = (t.encoded(p[c].min(1.0)) * 255.0 + 0.5 + amount * dither(x, y, c)).clamp(0.0, 255.0) as u8;
                    }
                }
            });
            let file = std::io::BufWriter::new(std::fs::File::create(out)?);
            let mut enc = jpeg_encoder::Encoder::new(file, o.quality.clamp(1, 100));
            enc.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
            enc.set_optimized_huffman_tables(true);
            if let Some(x) = exif {
                let mut seg = b"Exif\0\0".to_vec();
                seg.extend(x.for_export(w, h));
                if seg.len() < 65533 {
                    enc.add_app_segment(1, seg).map_err(|e| fail(&e))?;
                }
            }
            enc.add_icc_profile(&icc).map_err(|e| fail(&e))?;
            enc.encode(&d, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| fail(&e))?;
        }
        "png" => {
            let mut info = png::Info::with_size(w as u32, h as u32);
            info.color_type = png::ColorType::Rgb;
            info.bit_depth = png::BitDepth::Sixteen;
            info.icc_profile = Some(icc.into());
            info.exif_metadata = exif.map(|x| x.for_export(w, h).into());
            let file = std::io::BufWriter::new(std::fs::File::create(out)?);
            let mut enc = png::Encoder::with_info(file, info).map_err(|e| fail(&e))?;
            enc.set_compression(png::Compression::Fast);
            let mut wr = enc.write_header().map_err(|e| fail(&e))?;
            wr.write_image_data(&sixteen(true)).map_err(|e| fail(&e))?;
            wr.finish().map_err(|e| fail(&e))?;
        }
        "tiff" => {
            let big = exif.map_or(false, |x| x.big_endian());
            crate::exif::write_tiff(out, w, h, &sixteen(big), &icc, exif, big)?;
        }
        f => return err("bad_argument", format!("photos cannot be saved as {f}")),
    }
    progress(1.0);
    Ok((w, h))
}
