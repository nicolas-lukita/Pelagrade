//! Open media, previews, jobs and exports: everything the C interface and the command line share.
use crate::analyze::{analyze, SMALL};
use crate::clip::{self, Clip};
use crate::color::Px;
use crate::edits::{Edits, Geometry, Measurement};
use crate::error::{err, Error, Result};
use crate::frame::{self, View};
use crate::photo::{self, Photo, PreviewOptions};
use crate::plane::shrink;
use crate::render::{Place, Renderer};
use crate::scan::Scan;
use crate::tuning;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

pub enum Kind {
    Photo(Photo),
    Clip(Clip),
}

pub struct Media {
    id: u64,
    pub path: PathBuf,
    pub kind: Kind,
}

/// Works after a panic elsewhere too: nothing here is left half-changed.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn next_id() -> u64 {
    static N: AtomicU64 = AtomicU64::new(1);
    N.fetch_add(1, Ordering::Relaxed)
}

fn registry() -> &'static Mutex<HashMap<u64, Arc<Media>>> {
    static R: OnceLock<Mutex<HashMap<u64, Arc<Media>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

const CLIPS: [&str; 5] = ["mp4", "mov", "m4v", "mkv", "avi"];

pub fn is_clip(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).map_or(false, |e| CLIPS.contains(&e.to_ascii_lowercase().as_str()))
}

pub fn open(path: &Path) -> Result<Arc<Media>> {
    let kind = if is_clip(path) { Kind::Clip(clip::probe(path)?) } else { Kind::Photo(photo::load(path)?) };
    let m = Arc::new(Media { id: next_id(), path: path.into(), kind });
    lock(registry()).insert(m.id, m.clone());
    Ok(m)
}

pub fn media(id: u64) -> Result<Arc<Media>> {
    lock(registry()).get(&id).cloned().map_or_else(|| err("closed", "this item is not open"), Ok)
}

pub fn close(id: u64) {
    lock(registry()).remove(&id);
    let mut c = lock(cache());
    if c.view.as_ref().map_or(false, |v| v.media == id) {
        c.view = None;
    }
    if c.still.as_ref().map_or(false, |s| s.0 .0 == id) {
        c.still = None;
    }
}

impl Media {
    pub fn info(&self) -> Value {
        let name = self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match &self.kind {
            Kind::Photo(p) => json!({"media": self.id, "kind": "photo", "name": name, "width": p.w, "height": p.h}),
            Kind::Clip(c) => json!({"media": self.id, "kind": "clip", "name": name, "width": c.w, "height": c.h,
                "fps": c.fps, "frames": c.frames, "duration": c.duration, "bits": c.bits, "has_audio": c.has_audio}),
        }
    }

    pub fn auto(&self, options: &Value, progress: &dyn Fn(f32) -> bool) -> Result<Edits> {
        let m = match &self.kind {
            Kind::Photo(p) => Measurement::Photo { photo: analyze(&p.small, &tuning::get()) },
            Kind::Clip(c) => clip::auto(c, progress)?,
        };
        Edits::from_auto(m, options)
    }
}

/* ---- Previews ---- */

struct Cached {
    media: u64,
    geometry: Geometry,
    options: ([u64; 4], usize, usize, bool),
    time: u64,
    px: Arc<Vec<Px>>,
    place: Place,
    long: f32,
    w: usize,
    h: usize,
}

type StillKey = (u64, u64, usize, usize);

#[derive(Default)]
struct Cache {
    /// Untouched pixels of the last view, so dragging a slider only repeats the color step.
    view: Option<Cached>,
    /// Last decoded moment of a clip.
    still: Option<(StillKey, Arc<Photo>)>,
}

fn cache() -> &'static Mutex<Cache> {
    static C: OnceLock<Mutex<Cache>> = OnceLock::new();
    C.get_or_init(Default::default)
}

pub struct Shown {
    pub rgba: Vec<u8>,
    pub w: usize,
    pub h: usize,
}

fn numbers<const N: usize>(v: &Value, name: &str) -> Result<Option<[f64; N]>> {
    if v.is_null() {
        return Ok(None);
    }
    match serde_json::from_value::<Vec<f64>>(v.clone()).ok().and_then(|x| <[f64; N]>::try_from(x).ok()) {
        Some(a) if a.iter().all(|x| x.is_finite()) => Ok(Some(a)),
        _ => err("bad_argument", format!("{name} must be a list of {N} numbers")),
    }
}

/// The picture to work on: the photo itself, or one moment of a clip.
fn still(m: &Media, seconds: f64, max_w: usize, max_h: usize, whole: bool) -> Result<StillRef> {
    let c = match &m.kind {
        Kind::Photo(_) => return Ok(StillRef::Own),
        Kind::Clip(c) => c,
    };
    let (w, h) = if whole { clip::fit(c, max_w, max_h) } else { (c.w, c.h) };
    let frame = (seconds.max(0.0) * c.fps).round();
    let key = (m.id, frame as u64, w, h);
    if let Some((k, p)) = &lock(cache()).still {
        if *k == key {
            return Ok(StillRef::Frame(p.clone()));
        }
    }
    let p = Arc::new(Photo::from_frame(clip::frame_at(c, frame / c.fps, w, h)?, w, h));
    lock(cache()).still = Some((key, p.clone()));
    Ok(StillRef::Frame(p))
}

enum StillRef {
    Own,
    Frame(Arc<Photo>),
}

impl StillRef {
    fn photo<'a>(&'a self, m: &'a Media) -> &'a Photo {
        match (self, &m.kind) {
            (StillRef::Frame(p), _) => p,
            (StillRef::Own, Kind::Photo(p)) => p,
            _ => unreachable!("clips always give a frame"),
        }
    }
}

pub fn preview(m: &Media, edits: Option<&Edits>, o: &Value) -> Result<Shown> {
    let size = |k: &str| o[k].as_u64().unwrap_or(1920).clamp(1, 16384) as usize;
    let (max_w, max_h) = (size("max_width"), size("max_height"));
    let mut region = numbers::<4>(&o["region"], "region")?.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    region[0] = region[0].clamp(0.0, 0.999);
    region[1] = region[1].clamp(0.0, 0.999);
    region[2] = region[2].clamp(0.001, 1.0 - region[0]);
    region[3] = region[3].clamp(0.001, 1.0 - region[1]);
    let time = o["time"].as_f64().unwrap_or(0.0);
    let blank;
    let e = match edits {
        Some(e) => e,
        None => {
            blank = Edits::blank();
            &blank
        }
    };
    let is_clip = matches!(m.kind, Kind::Clip(_));
    let geometry = if is_clip { Geometry::default() } else { e.geometry };
    let uncropped = o["uncropped"].as_bool().unwrap_or(false);
    let original = edits.is_none() || o["original"].as_bool().unwrap_or(false);

    let still = still(m, time, max_w, max_h, region == [0.0, 0.0, 1.0, 1.0])?;
    let ph = still.photo(m);
    let options = (region.map(f64::to_bits), max_w, max_h, uncropped);
    let hit = {
        let c = lock(cache());
        c.view.as_ref().and_then(|v| {
            (v.media == m.id && v.geometry == geometry && v.options == options && v.time == time.to_bits())
                .then(|| (v.px.clone(), v.place, v.long, v.w, v.h))
        })
    };
    let (px, place, long, w, h) = match hit {
        Some(v) => v,
        None => {
            let view = PreviewOptions { max_w, max_h, region, uncropped };
            let (px, place, long, w, h) = photo::cut(ph, &geometry, &view);
            let px = Arc::new(px);
            lock(cache()).view =
                Some(Cached { media: m.id, geometry, options, time: time.to_bits(), px: px.clone(), place, long, w, h });
            (px, place, long, w, h)
        }
    };
    let rgba = if original {
        photo::to_rgba(&px)
    } else {
        let (v, me) = e.at(time);
        let mut q = px.to_vec();
        Renderer::new(v, me, &ph.small).run(&mut q, w, &place, long);
        photo::to_rgba(&q)
    };
    Ok(Shown { rgba, w, h })
}

pub fn histogram(s: &Shown) -> Value {
    let mut bins = [[0u32; 256]; 3];
    let (mut low, mut high) = (0u32, 0u32);
    for p in s.rgba.chunks_exact(4) {
        (0..3).for_each(|c| bins[c][p[c] as usize] += 1);
        low += (p[0].max(p[1]).max(p[2]) == 0) as u32;
        high += (p[0].min(p[1]).min(p[2]) == 255) as u32;
    }
    let n = (s.w * s.h) as f32;
    json!({"r": bins[0].to_vec(), "g": bins[1].to_vec(), "b": bins[2].to_vec(),
           "clipped_low": low as f32 / n, "clipped_high": high as f32 / n})
}

pub fn pick_white(m: &Media, e: &Edits, o: &Value) -> Result<Edits> {
    let (Some(x), Some(y)) = (o["x"].as_f64(), o["y"].as_f64()) else { return err("bad_argument", "x and y are needed") };
    let time = o["time"].as_f64().unwrap_or(0.0);
    let s = still(m, time, 1280, 1280, true)?;
    let mut e = e.clone();
    let keep = e.geometry;
    if matches!(m.kind, Kind::Clip(_)) {
        e.geometry = Geometry::default();
    }
    let mut out = photo::pick_white(s.photo(m), &e, x.clamp(0.0, 1.0), y.clamp(0.0, 1.0), time)?;
    out.geometry = keep;
    Ok(out)
}

/* ---- Export ---- */

pub fn export(m: &Media, e: &Edits, o: &Value, progress: &(dyn Fn(f32) -> bool + Sync)) -> Result<Value> {
    let Some(path) = o["path"].as_str().filter(|p| !p.is_empty()).map(PathBuf::from) else {
        return err("bad_argument", "path is needed");
    };
    if let (Ok(a), Ok(b)) = (path.canonicalize(), m.path.canonicalize()) {
        if a == b {
            return err("is_original", "the export would replace the original file");
        }
    }
    if path.exists() && !o["overwrite"].as_bool().unwrap_or(false) {
        return err("exists", "a file with this name already exists");
    }
    // Write beside the target and rename at the end, so a stopped export leaves nothing broken.
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let part = path.with_file_name(format!(".{name}.{}.part", next_id()));
    let done = (|| match &m.kind {
        Kind::Photo(p) => {
            let format = o["format"].as_str().unwrap_or("jpeg").to_string();
            let quality = o["quality"].as_u64().unwrap_or(98).clamp(1, 100) as u8;
            let (w, h) = photo::export(p, &m.path, e, &photo::ExportOptions { format, quality }, &part, progress)?;
            Ok(json!({"width": w, "height": h}))
        }
        Kind::Clip(c) => {
            let format = o["format"].as_str().unwrap_or("hevc");
            if !["hevc", "prores"].contains(&format) {
                return err("bad_argument", format!("clips cannot be saved as {format}"));
            }
            let encoder = clip::export(c, e, &clip::Export { format, crf: o["crf"].as_u64() }, &part, progress)?;
            Ok(json!({"width": c.w, "height": c.h, "encoder": encoder}))
        }
    })();
    let done = done.and_then(|mut v| {
        std::fs::rename(&part, &path)?;
        v["bytes"] = json!(std::fs::metadata(&path)?.len());
        v["path"] = json!(path.to_string_lossy());
        Ok(v)
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/* ---- Jobs ---- */

pub struct Job {
    progress: AtomicU32,
    stop: AtomicBool,
    result: Mutex<Option<Result<Value>>>,
}

fn jobs() -> &'static Mutex<HashMap<u64, Arc<Job>>> {
    static J: OnceLock<Mutex<HashMap<u64, Arc<Job>>>> = OnceLock::new();
    J.get_or_init(Default::default)
}

impl Job {
    pub fn step(&self, p: f32) -> bool {
        self.progress.store(p.to_bits(), Ordering::Relaxed);
        !self.stop.load(Ordering::Relaxed)
    }
}

pub fn start(work: impl FnOnce(&Job) -> Result<Value> + Send + 'static) -> Result<u64> {
    let job = Arc::new(Job { progress: AtomicU32::new(0), stop: AtomicBool::new(false), result: Mutex::new(None) });
    let id = next_id();
    lock(jobs()).insert(id, job.clone());
    let j = job.clone();
    let spawned = std::thread::Builder::new().name("pelagrade job".into()).spawn(move || {
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&j)));
        let r = r.unwrap_or_else(|_| err("internal", "the engine hit an unexpected problem"));
        *lock(&j.result) = Some(r);
    });
    if let Err(e) = spawned {
        lock(jobs()).remove(&id);
        return Err(e.into());
    }
    Ok(id)
}

pub fn job(id: u64) -> Result<Value> {
    let Some(j) = lock(jobs()).get(&id).cloned() else { return err("closed", "no such job") };
    let r = lock(&j.result);
    let p = f32::from_bits(j.progress.load(Ordering::Relaxed));
    Ok(match &*r {
        None => json!({"state": "running", "progress": p, "result": null, "error": null}),
        Some(Ok(v)) => json!({"state": "done", "progress": 1.0, "result": v, "error": null}),
        Some(Err(e)) if e.code == "cancelled" => json!({"state": "cancelled", "progress": p, "result": null, "error": null}),
        Some(Err(e)) => json!({"state": "failed", "progress": p, "result": null, "error": e.json()}),
    })
}

pub fn cancel(id: u64) {
    if let Some(j) = lock(jobs()).get(&id) {
        j.stop.store(true, Ordering::Relaxed);
    }
}

pub fn free_job(id: u64) {
    cancel(id);
    lock(jobs()).remove(&id);
}

/* ---- Playback on desktop ---- */

struct Play {
    reader: clip::Reader,
    fps: f64,
    start: f64,
    next: u64,
}

fn plays() -> &'static Mutex<HashMap<u64, Arc<Mutex<Play>>>> {
    static P: OnceLock<Mutex<HashMap<u64, Arc<Mutex<Play>>>>> = OnceLock::new();
    P.get_or_init(Default::default)
}

pub fn play(m: &Media, o: &Value) -> Result<Value> {
    let Kind::Clip(c) = &m.kind else { return err("bad_argument", "only clips can be played") };
    let size = |k: &str| o[k].as_u64().unwrap_or(960).clamp(16, 4096) as usize;
    let (w, h) = clip::fit(c, size("max_width"), size("max_height"));
    let start = (o["time"].as_f64().unwrap_or(0.0).max(0.0) * c.fps).round() / c.fps;
    let p = Play { reader: clip::Reader::open(c, w, h, start, None)?, fps: c.fps, start, next: 0 };
    let id = next_id();
    lock(plays()).insert(id, Arc::new(Mutex::new(p)));
    Ok(json!({"play": id, "width": w, "height": h, "fps": c.fps}))
}

/// Next frame to show. `skip` drops that many frames first, to catch up with the sound.
pub fn play_next(id: u64, e: Option<&Edits>, skip: u32) -> Result<Option<(Shown, f64)>> {
    let Some(p) = lock(plays()).get(&id).cloned() else { return err("closed", "playback has ended") };
    let mut p = lock(&p);
    for _ in 0..skip {
        if p.reader.next()?.is_none() {
            return Ok(None);
        }
        p.next += 1;
    }
    let Some(b) = p.reader.next()? else { return Ok(None) };
    let t = p.start + p.next as f64 / p.fps;
    p.next += 1;
    let (w, h) = (p.reader.w, p.reader.h);
    let mut px = frame::read(&clip::view(&b, w, h))?;
    if let Some(e) = e {
        clip::render_frame(&mut px, w, h, e, t);
    }
    Ok(Some((Shown { rgba: photo::to_rgba(&px), w, h }, t)))
}

pub fn play_free(id: u64) {
    lock(plays()).remove(&id);
}

/* ---- Frames from the phone's own decoder ---- */

fn scans() -> &'static Mutex<HashMap<u64, Arc<Mutex<Scan>>>> {
    static S: OnceLock<Mutex<HashMap<u64, Arc<Mutex<Scan>>>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

pub fn scan_new(info: &Value) -> u64 {
    let id = next_id();
    lock(scans()).insert(id, Arc::new(Mutex::new(Scan::new(info["fps"].as_f64().unwrap_or(30.0)))));
    id
}

pub fn scan_frame(id: u64, seconds: f64, f: &View) -> Result<()> {
    let Some(s) = lock(scans()).get(&id).cloned() else { return err("closed", "no such scan") };
    if !seconds.is_finite() {
        return err("bad_argument", "seconds must be a number");
    }
    let px = frame::read(f)?;
    let step = (f.w.max(f.h) / 1500).max(1);
    let small = shrink(f.w, f.h, SMALL, step, |x, y| px[y * f.w + x]);
    let r = lock(&s).push(seconds, &small);
    r
}

pub fn scan_finish(id: u64, options: &Value) -> Result<Edits> {
    let Some(s) = lock(scans()).remove(&id) else { return err("closed", "no such scan") };
    match Arc::try_unwrap(s) {
        Ok(m) => Edits::from_auto(m.into_inner().unwrap_or_else(|e| e.into_inner()).finish()?, options),
        Err(_) => err("busy", "a frame is still being read"),
    }
}

pub fn scan_free(id: u64) {
    lock(scans()).remove(&id);
}

/* ---- Settings ---- */

pub fn configure(o: &Value) -> Result<()> {
    for (key, cell) in [("ffmpeg", &clip::FFMPEG), ("ffprobe", &clip::FFPROBE)] {
        if let Some(p) = o[key].as_str() {
            *cell.write().unwrap_or_else(|e| e.into_inner()) = (!p.is_empty()).then(|| p.into());
        }
    }
    if !o["tuning"].is_null() {
        tuning::set(&o["tuning"])?;
    }
    if let Some(n) = o["threads"].as_u64() {
        // Only possible before the first picture is processed.
        rayon::ThreadPoolBuilder::new()
            .num_threads(n as usize)
            .build_global()
            .map_err(|_| Error { code: "too_late", message: "set threads before opening anything".into() })?;
    }
    Ok(())
}

pub fn info() -> Value {
    let looks: Vec<Value> = crate::edits::LOOKS.iter().map(|(i, l)| json!({"id": i, "label": l})).collect();
    let path = clip::tool("ffmpeg").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    json!({"version": crate::edits::ENGINE, "abi": 1, "sliders": crate::edits::slider_info(), "looks": looks,
           "video": {"desktop": clip::DESKTOP, "ffmpeg": path}})
}
