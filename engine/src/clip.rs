//! Clips on desktop. FFmpeg decodes and encodes as a separate program; the color is ours.
use crate::analyze::SMALL;
use crate::color::Px;
use crate::edits::{Edits, Measurement};
use crate::error::{err, Error, Result};
use crate::frame::{self, Format, View, ViewMut};
use crate::plane::{shrink, Rgb};
use crate::render::{Place, Renderer};
use crate::scan::Scan;
use serde_json::Value;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::sync_channel;
use std::sync::RwLock;

pub static FFMPEG: RwLock<Option<PathBuf>> = RwLock::new(None);
pub static FFPROBE: RwLock<Option<PathBuf>> = RwLock::new(None);

pub const DESKTOP: bool = cfg!(not(any(target_os = "android", target_os = "ios")));

/// Apps started from the Mac Dock do not see the shell's PATH, so look in the usual places.
pub fn tool(name: &str) -> Option<PathBuf> {
    if !DESKTOP {
        return None;
    }
    let set = if name == "ffmpeg" { &FFMPEG } else { &FFPROBE };
    if let Some(p) = set.read().unwrap_or_else(|e| e.into_inner()).clone() {
        return p.is_file().then_some(p);
    }
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin", "/usr/bin", "/app/bin"].map(PathBuf::from))
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
}

fn need(name: &str) -> Result<PathBuf> {
    if !DESKTOP {
        return err("needs_platform_video", "on phones the app decodes the video");
    }
    match tool(name) {
        Some(p) => Ok(p),
        None => err("no_ffmpeg", "FFmpeg is not installed. Video needs the ffmpeg and ffprobe programs."),
    }
}

#[derive(Clone, Debug)]
pub struct Clip {
    pub path: PathBuf,
    pub w: usize,
    pub h: usize,
    pub rate: String,
    pub fps: f64,
    pub frames: usize,
    pub duration: f64,
    pub bits: u32,
    pub bitrate: u64,
    pub has_audio: bool,
    /// FFmpeg filter that brings unusual clips to BT.709 video range.
    fix: Option<&'static str>,
}

fn ratio(s: &str) -> Option<f64> {
    let (a, b) = s.split_once('/')?;
    let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
    (a > 0.0 && b > 0.0).then(|| a / b)
}

pub fn probe(path: &Path) -> Result<Clip> {
    std::fs::metadata(path)?;
    let out = Command::new(need("ffprobe")?)
        .args(["-v", "error", "-show_streams", "-show_format", "-of", "json"])
        .arg(path)
        .stdin(Stdio::null())
        .output()?;
    let j: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let empty = vec![];
    let streams = j["streams"].as_array().unwrap_or(&empty);
    let Some(v) = streams.iter().find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1) else {
        return err("unsupported_format", "this file has no video that FFmpeg can read");
    };
    let text = |k: &str| v[k].as_str().unwrap_or("");
    let num = |x: &Value| x.as_str().and_then(|s| s.parse::<f64>().ok());
    if ["smpte2084", "arib-std-b67"].contains(&text("color_transfer")) {
        return err("unsupported_hdr", "HDR clips (HLG or PQ) are not supported yet. Film in normal color.");
    }
    let mut rate = text("r_frame_rate").to_string();
    // Variable frame rate files can report the clock rate here; then the average is the honest number.
    if ratio(&rate).map_or(true, |f| f > 250.0) {
        rate = text("avg_frame_rate").to_string();
    }
    let Some(fps) = ratio(&rate) else { return err("damaged_file", "the clip has no frame rate") };
    let turn = v["side_data_list"].as_array().and_then(|l| l.iter().find_map(|s| s["rotation"].as_f64())).unwrap_or(0.0);
    let (mut w, mut h) = (v["width"].as_u64().unwrap_or(0) as usize, v["height"].as_u64().unwrap_or(0) as usize);
    if (turn.abs() as i64 / 90) % 2 == 1 {
        std::mem::swap(&mut w, &mut h);
    }
    if w < 2 || h < 2 {
        return err("damaged_file", "the clip has no picture size");
    }
    let duration = num(&v["duration"]).or_else(|| num(&j["format"]["duration"])).unwrap_or(0.0);
    let odd = !["", "bt709", "unknown", "unspecified"].contains(&text("color_space")) || text("color_range") == "pc";
    let pix = text("pix_fmt");
    Ok(Clip {
        path: path.into(),
        w: w & !1,
        h: h & !1,
        fps,
        frames: num(&v["nb_frames"]).map(|n| n as usize).unwrap_or((duration * fps).round() as usize).max(1),
        rate,
        duration,
        bits: if pix.contains("10") || pix.contains("12") { 10 } else { 8 },
        bitrate: num(&v["bit_rate"]).or_else(|| num(&j["format"]["bit_rate"])).unwrap_or(0.0) as u64,
        has_audio: streams.iter().any(|s| s["codec_type"] == "audio"),
        fix: odd.then_some("scale=out_color_matrix=bt709:out_range=tv"),
    })
}

/// Stops the program when dropped, so cancelling never leaves one running.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Decoded 10-bit frames, in order.
pub struct Reader {
    out: ChildStdout,
    child: Running,
    pub w: usize,
    pub h: usize,
}

impl Reader {
    pub fn open(c: &Clip, w: usize, h: usize, start: f64, frames: Option<usize>) -> Result<Reader> {
        let mut cmd = Command::new(need("ffmpeg")?);
        cmd.args(["-v", "error", "-nostdin"]);
        if cfg!(target_os = "macos") {
            cmd.args(["-hwaccel", "videotoolbox"]);
        }
        if start > 0.0 {
            cmd.args(["-ss", &format!("{start:.6}")]);
        }
        cmd.arg("-i").arg(&c.path).args(["-map", "0:v:0", "-an", "-fps_mode", "cfr", "-r", &c.rate]);
        let mut vf: Vec<String> = c.fix.iter().map(|s| s.to_string()).collect();
        if (w, h) != (c.w, c.h) {
            vf.push(format!("scale={w}:{h}:flags=area"));
        } else {
            vf.push(format!("crop={w}:{h}:0:0"));
        }
        cmd.args(["-vf", &vf.join(",")]);
        if let Some(n) = frames {
            cmd.args(["-frames:v", &n.to_string()]);
        }
        let mut child = cmd
            .args(["-f", "rawvideo", "-pix_fmt", "p010le", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let out = child.stdout.take().expect("piped");
        Ok(Reader { out, child: Running(child), w, h })
    }

    /// Next frame, or None at the end.
    pub fn next(&mut self) -> Result<Option<Vec<u8>>> {
        let n = self.w * self.h * 3;
        let mut b = Vec::with_capacity(n);
        (&mut self.out).take(n as u64).read_to_end(&mut b)?;
        Ok((b.len() == n).then_some(b))
    }

    fn ended_well(&mut self) -> bool {
        self.child.0.wait().map_or(false, |s| s.success())
    }
}

pub fn view(b: &[u8], w: usize, h: usize) -> View<'_> {
    let (data, uv) = b.split_at(w * h * 2);
    View { format: Format::P010, w, h, stride: w * 2, data, uv_stride: w * 2, uv, full_range: false }
}

/// Size that fits inside a box, with even sides.
pub fn fit(c: &Clip, max_w: usize, max_h: usize) -> (usize, usize) {
    let s = (max_w as f64 / c.w as f64).min(max_h as f64 / c.h as f64).min(1.0);
    if s >= 1.0 {
        return (c.w, c.h);
    }
    let even = |v: usize| ((v as f64 * s / 2.0).round() as usize * 2).max(2);
    (even(c.w), even(c.h))
}

pub fn frame_at(c: &Clip, seconds: f64, w: usize, h: usize) -> Result<Vec<Px>> {
    let last = (c.duration - 1.0 / c.fps).max(0.0);
    let t = seconds.clamp(0.0, last);
    // Asking for the very end can miss the final frame, so step back until one arrives.
    for back in [0.0, 1.0, 3.0, 15.0] {
        let mut r = Reader::open(c, w, h, (t - back / c.fps).max(0.0), Some(1))?;
        if let Some(b) = r.next()? {
            return frame::read(&view(&b, w, h));
        }
    }
    err("decode_failed", "FFmpeg could not decode this moment of the clip")
}

/// `progress` returns false to stop.
pub fn auto(c: &Clip, progress: &dyn Fn(f32) -> bool) -> Result<Measurement> {
    let (w, h) = fit(c, SMALL, SMALL);
    let mut r = Reader::open(c, w, h, 0.0, None)?;
    let mut scan = Scan::new(c.fps);
    let mut i = 0;
    while let Some(b) = r.next()? {
        scan.push(i as f64 / c.fps, &small_copy(&view(&b, w, h))?)?;
        i += 1;
        if !progress((i as f32 / c.frames as f32).min(0.99)) {
            return err("cancelled", "cancelled");
        }
    }
    if i == 0 {
        return err("decode_failed", "FFmpeg could not decode this clip");
    }
    scan.finish()
}

/// The analysis copy of a frame.
pub fn small_copy(f: &View) -> Result<Rgb> {
    let (w, h) = (f.w, f.h);
    if w.max(h) <= 2 * SMALL {
        let px = frame::read(f)?;
        return Ok(shrink(w, h, SMALL, 1, |x, y| px[y * w + x]));
    }
    f.check()?;
    let step = (w.max(h) / 1500).max(1);
    Ok(shrink(w, h, SMALL, step, |x, y| f.pixel(x, y)))
}

/// Correct one frame. Works through bands of rows that fit in the processor cache.
pub fn render_frame(f: &View, out: &mut ViewMut, e: Option<&Edits>, seconds: f64) -> Result<()> {
    f.check()?;
    let (w, h) = (f.w, f.h);
    if (w, h) != (out.w, out.h) {
        return err("bad_argument", "input and output frames must have the same size");
    }
    let Some(e) = e else {
        return frame::write_bands(out, |y0, o| {
            let t = crate::color::tables();
            f.read_rows(y0, o);
            o.iter_mut().for_each(|p| *p = p.map(|v| t.linear(v)));
        });
    };
    let small = small_copy(f)?;
    let (v, m) = e.at(seconds);
    let r = Renderer::new(v, m, &small);
    let (long, whole) = (w.max(h) as f32, Place::whole(w, h));
    let margin = r.margin(long);
    frame::write_bands(out, |y0, o| {
        let rows = o.len() / w;
        let (from, to) = (y0.saturating_sub(margin), (y0 + rows + margin).min(h));
        BAND.with_borrow_mut(|px| {
            px.resize((to - from) * w, [0.0; 3]);
            f.read_rows(from, px);
            r.run_band(px, w, &whole.from_row(from), long, y0 - from..y0 - from + rows);
            let skip = (y0 - from) * w;
            o.copy_from_slice(&px[skip..skip + o.len()]);
        })
    })
}

thread_local! {
    static BAND: std::cell::RefCell<Vec<Px>> = const { std::cell::RefCell::new(vec![]) };
}

struct Encoder {
    name: &'static str,
    before: Vec<String>,
    filter: &'static str,
    args: Vec<String>,
}

fn encoders(c: &Clip, format: &str, quality: Option<u64>) -> Vec<Encoder> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    if format == "prores" {
        let hq = ["-profile:v", "3", "-vendor", "apl0"];
        return vec![Encoder { name: "prores_ks", before: vec![], filter: "format=yuv422p10le", args: s(&hq) }];
    }
    // At or above the source, and never starved when the source rate is unknown.
    let floor = (c.w * c.h) as f64 * c.fps * 0.12;
    let rate = (c.bitrate as f64 * 1.25).max(floor).min(400e6) as u64;
    let b = rate.to_string();
    let max = (rate * 3 / 2).to_string();
    let crf = quality.unwrap_or(14).to_string();
    let hard = |name, before: &[&str], filter, extra: &[&str]| {
        let mut args = s(extra);
        args.extend(s(&["-b:v", &b, "-maxrate", &max, "-bufsize", &max]));
        Encoder { name, before: s(before), filter, args }
    };
    let mut l = vec![];
    if quality.is_none() {
        if cfg!(target_os = "macos") {
            l.push(hard("hevc_videotoolbox", &[], "format=p010le", &["-profile:v", "main10"]));
        } else {
            l.push(hard("hevc_nvenc", &[], "format=p010le", &["-profile:v", "main10", "-preset", "p6"]));
            l.push(hard("hevc_vaapi", &["-vaapi_device", "/dev/dri/renderD128"], "format=p010le,hwupload", &["-profile:v", "main10"]));
        }
    }
    l.push(Encoder {
        name: "libx265",
        before: vec![],
        filter: "format=yuv420p10le",
        args: s(&["-preset", "fast", "-crf", &crf, "-x265-params", "log-level=error"]),
    });
    l
}

/// An encoder can be listed and still not work on this computer, so try one frame.
fn works(ffmpeg: &Path, e: &Encoder) -> bool {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-v", "error", "-nostdin"]).args(&e.before);
    cmd.args(["-f", "lavfi", "-i", "color=c=gray:s=640x360:r=30:d=0.1", "-vf", e.filter, "-c:v", e.name]).args(&e.args);
    cmd.args(["-f", "null", "-"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd.status().map_or(false, |s| s.success())
}

pub struct Export<'a> {
    pub format: &'a str,
    /// x265 CRF. None picks the best working encoder at the source's bitrate or above.
    pub crf: Option<u64>,
}

/// Same size, frame rate and sound as the source, always 10-bit. Returns the encoder's name.
pub fn export(c: &Clip, e: &Edits, o: &Export, out: &Path, progress: &(dyn Fn(f32) -> bool + Sync)) -> Result<&'static str> {
    let ffmpeg = need("ffmpeg")?;
    let list = encoders(c, o.format, o.crf);
    let Some(enc) = list.iter().find(|x| works(&ffmpeg, x)) else {
        return err("no_encoder", "FFmpeg on this computer cannot write this format");
    };
    let start = e.trim.map_or(0.0, |t| (t[0] * c.fps).round() / c.fps);
    if start >= c.duration && c.duration > 0.0 {
        return err("bad_argument", "the trim starts after the end of the clip");
    }
    let count = e.trim.map(|t| (((t[1] - start) * c.fps).round() as usize).max(1));
    let total = count.unwrap_or(c.frames).min(c.frames).max(1);

    let mut cmd = Command::new(&ffmpeg);
    cmd.args(["-v", "error", "-nostdin", "-y"]).args(&enc.before);
    cmd.args(["-f", "rawvideo", "-pix_fmt", "p010le", "-color_range", "tv", "-colorspace", "bt709"]);
    cmd.args(["-s", &format!("{}x{}", c.w, c.h), "-r", &c.rate, "-i", "-"]);
    if let Some(n) = count {
        cmd.args(["-ss", &format!("{start:.6}"), "-t", &format!("{:.6}", n as f64 / c.fps)]);
    }
    cmd.arg("-i").arg(&c.path);
    cmd.args(["-map", "0:v", "-map", "1:a?", "-map_metadata", "1", "-c:a", "copy", "-vf", enc.filter, "-c:v", enc.name]);
    cmd.args(&enc.args);
    cmd.args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"]);
    if o.format == "prores" {
        cmd.args(["-f", "mov"]);
    } else {
        cmd.args(["-tag:v", "hvc1", "-movflags", "+faststart", "-f", "mp4"]);
    }
    let mut child = cmd.arg(out).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
    let mut stdin = child.stdin.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let mut child = Running(child);
    let mut reader = Reader::open(c, c.w, c.h, start, count)?;
    let (w, h) = (c.w, c.h);

    // Decode, color and encode at the same time.
    let done = std::thread::scope(|s| -> Result<usize> {
        let (to_color, from_reader) = sync_channel::<Result<Vec<u8>>>(2);
        let (to_writer, from_color) = sync_channel::<Vec<u8>>(2);
        let reader = &mut reader;
        s.spawn(move || {
            while let Some(b) = reader.next().transpose() {
                if to_color.send(b).is_err() {
                    break;
                }
            }
        });
        let writer = s.spawn(move || -> std::io::Result<()> {
            for b in from_color {
                stdin.write_all(&b)?;
            }
            Ok(())
        });
        let mut i = 0usize;
        let mut run = || -> Result<()> {
            for b in &from_reader {
                let b = b?;
                let mut o = vec![0u8; b.len()];
                let (data, uv) = o.split_at_mut(w * h * 2);
                let mut to = ViewMut { format: Format::P010, w, h, stride: w * 2, data, uv_stride: w * 2, uv, full_range: false };
                render_frame(&view(&b, w, h), &mut to, Some(e), start + i as f64 / c.fps)?;
                if to_writer.send(o).is_err() {
                    return Ok(()); // the encoder stopped; its own message follows below
                }
                i += 1;
                if !progress((i as f32 / total as f32).min(0.99)) {
                    return err("cancelled", "cancelled");
                }
            }
            Ok(())
        };
        let r = run();
        drop(from_reader);
        drop(to_writer);
        if r.is_err() {
            let _ = child.0.kill();
        }
        let wrote = writer.join().expect("writer thread");
        r?;
        let mut why = String::new();
        let _ = stderr.read_to_string(&mut why);
        let ok = child.0.wait()?.success();
        if !ok || wrote.is_err() {
            let full = why.contains("No space left");
            let last = why.lines().last().unwrap_or("the encoder stopped").to_string();
            return Err(Error { code: if full { "disk_full" } else { "write_failed" }, message: last });
        }
        Ok(i)
    })?;
    if done == 0 {
        return err("decode_failed", "FFmpeg could not decode this clip");
    }
    if !reader.ended_well() && done + 2 < total {
        return err("decode_failed", format!("the clip could only be read up to frame {done} of {total}"));
    }
    progress(1.0);
    Ok(enc.name)
}
