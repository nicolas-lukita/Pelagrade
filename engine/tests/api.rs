//! Tests through the C interface, the way the app uses it.
use pelagrade::ffi::*;
use serde_json::{json, Value};
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::null;

fn c(v: impl ToString) -> CString {
    CString::new(v.to_string()).unwrap()
}

fn raw(p: *mut std::ffi::c_char) -> Value {
    let v = serde_json::from_str(unsafe { CStr::from_ptr(p) }.to_str().unwrap()).unwrap();
    unsafe { pg_string_free(p) };
    v
}

fn ok(p: *mut std::ffi::c_char) -> Value {
    let v = raw(p);
    assert_eq!(v["ok"], true, "{v}");
    v
}

fn code(p: *mut std::ffi::c_char) -> String {
    let v = raw(p);
    assert_eq!(v["ok"], false, "{v}");
    v["error"]["code"].as_str().unwrap().into()
}

fn wait(started: Value) -> Value {
    let id = started["job"].as_u64().unwrap();
    loop {
        let j = ok(pg_job(id));
        if j["state"] != "running" {
            pg_job_free(id);
            return j;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("pelagrade-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A reef-like scene: open water above, textured seabed below, seen through blue water.
fn scene(w: usize, h: usize, shift: usize, red: f32) -> Vec<u8> {
    let mut d = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let v = if y < h / 3 {
                [0.05, 0.38 + 0.1 * y as f32 / h as f32, 0.62]
            } else {
                let n = (((x + shift) / 8 * 31 + y / 8 * 17) % 13) as f32 / 13.0;
                [red * (0.3 + 0.5 * n), 0.3 + 0.4 * n, 0.35 + 0.4 * n]
            };
            d.extend(v.map(|v| (v * 255.0) as u8));
        }
    }
    d
}

fn exif() -> Vec<u8> {
    // Little endian: Model "TG-7", Orientation 6, Exif directory with a date.
    let mut b = b"II\x2a\0\x08\0\0\0".to_vec();
    let entry = |b: &mut Vec<u8>, t: u16, k: u16, n: u32, v: [u8; 4]| {
        b.extend(t.to_le_bytes());
        b.extend(k.to_le_bytes());
        b.extend(n.to_le_bytes());
        b.extend(v);
    };
    b.extend(3u16.to_le_bytes());
    entry(&mut b, 0x0110, 2, 5, 50u32.to_le_bytes());
    entry(&mut b, 0x0112, 3, 1, [6, 0, 0, 0]);
    entry(&mut b, 0x8769, 4, 1, 56u32.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b.extend(b"TG-7\0\0");
    b.extend(1u16.to_le_bytes());
    entry(&mut b, 0x9003, 2, 20, 74u32.to_le_bytes());
    b.extend(0u32.to_le_bytes());
    b.extend(b"2026:12:28 10:00:00\0");
    b
}

fn write_jpeg(path: &Path, w: usize, h: usize, with_exif: bool) {
    let mut e = jpeg_encoder::Encoder::new_file(path, 95).unwrap();
    if with_exif {
        e.add_app_segment(1, [b"Exif\0\0".to_vec(), exif()].concat()).unwrap();
    }
    e.encode(&scene(w, h, 0, 0.3), w as u16, h as u16, jpeg_encoder::ColorType::Rgb).unwrap();
}

fn open(p: &Path) -> Value {
    ok(unsafe { pg_open(c(p.display()).as_ptr()) })
}

fn auto(media: u64) -> Value {
    let j = wait(ok(unsafe { pg_auto_start(media, null()) }));
    assert_eq!(j["state"], "done", "{j}");
    j["result"]["edits"].clone()
}

fn preview(media: u64, e: Option<&Value>, o: Value) -> (Value, Vec<u8>) {
    let mut img = PgImage { data: std::ptr::null_mut(), width: 0, height: 0, len: 0 };
    let e = e.map(c);
    let v = ok(unsafe { pg_preview(media, e.as_ref().map_or(null(), |e| e.as_ptr()), c(o).as_ptr(), &mut img) });
    assert_eq!(img.len, img.width as u64 * img.height as u64 * 4);
    let d = unsafe { std::slice::from_raw_parts(img.data, img.len as usize) }.to_vec();
    unsafe { pg_image_free(&mut img) };
    assert!(img.data.is_null());
    (v, d)
}

fn export(media: u64, e: &Value, o: Value) -> Value {
    wait(ok(unsafe { pg_export_start(media, c(e).as_ptr(), c(o).as_ptr()) }))
}

fn update(e: &Value, change: Value) -> Value {
    ok(unsafe { pg_update(c(e).as_ptr(), c(change).as_ptr()) })["edits"].clone()
}

fn mean(d: &[u8], ch: usize) -> f64 {
    d.chunks(4).map(|p| p[ch] as f64).sum::<f64>() / (d.len() / 4) as f64
}

#[test]
fn photo_from_open_to_export() {
    let d = dir("photo");
    let src = d.join("in put é.jpg");
    write_jpeg(&src, 1200, 800, true);
    let before = std::fs::read(&src).unwrap();
    let m = open(&src);
    assert_eq!((m["width"].as_u64(), m["height"].as_u64()), (Some(800), Some(1200)), "turned upright");
    let id = m["media"].as_u64().unwrap();
    let e = auto(id);

    let (v, shown) = preview(id, Some(&e), json!({"max_width": 400, "max_height": 400, "histogram": true}));
    assert_eq!((v["width"].as_u64(), v["height"].as_u64()), (Some(267), Some(400)));
    let count: u64 = v["histogram"]["r"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap()).sum();
    assert_eq!(count, 267 * 400);
    let (_, orig) = preview(id, Some(&e), json!({"max_width": 400, "max_height": 400, "original": true}));
    assert!(mean(&shown, 0) > mean(&orig, 0) + 5.0, "red comes back");

    for (format, file) in [("jpeg", "a.jpg"), ("tiff", "a.tif"), ("png", "a.png")] {
        let p = d.join(file);
        let r = export(id, &e, json!({"path": p.to_str(), "format": format}));
        assert_eq!(r["state"], "done", "{r}");
        let back = open(&p);
        assert_eq!((back["width"].as_u64(), back["height"].as_u64()), (Some(800), Some(1200)), "{format}");
        let (_, again) = preview(back["media"].as_u64().unwrap(), None, json!({"max_width": 400, "max_height": 400}));
        let off = again.iter().zip(&shown).map(|(a, b)| a.abs_diff(*b) as f64).sum::<f64>() / again.len() as f64;
        assert!(off < 1.5, "{format} differs from the preview by {off}");
        let bytes = std::fs::read(&p).unwrap();
        for s in ["TG-7", "2026:12:28 10:00:00"] {
            assert!(bytes.windows(s.len()).any(|w| w == s.as_bytes()), "{format} lost {s}");
        }
        pg_close(back["media"].as_u64().unwrap());
    }

    let p = d.join("same.jpg");
    let none = update(&e, json!({"strength": 0, "reset": "all"}));
    assert_eq!(export(id, &none, json!({"path": p.to_str()}))["state"], "done");
    assert_eq!(std::fs::read(&p).unwrap(), before, "no edit copies the file");

    let r = export(id, &e, json!({"path": p.to_str()}));
    assert_eq!(r["error"]["code"], "exists");
    let r = export(id, &e, json!({"path": src.to_str(), "overwrite": true}));
    assert_eq!(r["error"]["code"], "is_original");
    let r = export(id, &e, json!({"path": d.join("no/such/folder/x.jpg").to_str()}));
    assert_eq!(r["state"], "failed");
    assert_eq!(std::fs::read(&src).unwrap(), before);
    assert!(std::fs::read_dir(&d).unwrap().flatten().all(|f| !f.file_name().to_string_lossy().ends_with(".part")));
    pg_close(id);
    assert_eq!(code(unsafe { pg_auto_start(id, null()) }), "closed");
}

#[test]
fn turning_a_photo_moves_pixels_without_changing_them() {
    let d = dir("turn");
    let src = d.join("a.png");
    let (w, h) = (90usize, 60usize);
    let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % w) as u8, (i / w) as u8, ((i * 7) % 251) as u8]).collect();
    image::save_buffer(&src, &px, w as u32, h as u32, image::ColorType::Rgb8).unwrap();
    let id = open(&src)["media"].as_u64().unwrap();
    let at = |x: usize, y: usize| &px[(y * w + x) * 3..][..3];
    let blank = ok(unsafe { pg_update(null(), null()) })["edits"].clone();
    // Quarter turn clockwise: the top left corner ends up top right.
    let e = update(&blank, json!({"geometry": {"turns": 1}}));
    let (v, o) = preview(id, Some(&e), json!({}));
    assert_eq!((v["width"].as_u64(), v["height"].as_u64()), (Some(60), Some(90)));
    for (x, y) in [(0, 0), (59, 0), (13, 71), (59, 89)] {
        assert_eq!(&o[(y * 60 + x) * 4..][..3], at(y, h - 1 - x), "{x} {y}");
    }
    let e = update(&blank, json!({"geometry": {"flip": true, "crop": [0.0, 0.5, 0.5, 0.5]}}));
    let (v, o) = preview(id, Some(&e), json!({}));
    assert_eq!((v["width"].as_u64(), v["height"].as_u64()), (Some(45), Some(30)));
    assert_eq!(&o[..3], at(89, 30));
    let (v, _) = preview(id, Some(&e), json!({"uncropped": true}));
    assert_eq!(v["width"], 90);
    // Straightening leaves no empty corners.
    let e = update(&blank, json!({"geometry": {"straighten": 10}, "set": {"exposure": 1}}));
    let (v, _) = preview(id, Some(&e), json!({}));
    assert!(v["width"].as_u64().unwrap() < 90);
}

#[test]
fn zoomed_view_matches_the_whole_picture() {
    let d = dir("zoom");
    write_jpeg(&d.join("a.jpg"), 1600, 1200, false);
    let id = open(&d.join("a.jpg"))["media"].as_u64().unwrap();
    let e = update(&auto(id), json!({"set": {"definition": 40, "vignette": 30}}));
    let (_, all) = preview(id, Some(&e), json!({"max_width": 1600, "max_height": 1600}));
    let (v, part) = preview(id, Some(&e), json!({"max_width": 1600, "max_height": 1600, "region": [0.25, 0.5, 0.25, 0.25]}));
    assert_eq!((v["width"].as_u64(), v["height"].as_u64()), (Some(400), Some(300)));
    for y in 10..290 {
        for x in 10..390 {
            let (a, b) = (&all[((y + 600) * 1600 + x + 400) * 4..][..3], &part[(y * 400 + x) * 4..][..3]);
            assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 1), "{x} {y} {a:?} {b:?}");
        }
    }
}

#[test]
fn white_picker_makes_the_point_neutral() {
    let d = dir("white");
    write_jpeg(&d.join("a.jpg"), 900, 600, false);
    let id = open(&d.join("a.jpg"))["media"].as_u64().unwrap();
    let e = update(&auto(id), json!({"set": {"warmth": -40, "tint": 20}}));
    let spread = |e: &Value| {
        let (_, o) = preview(id, Some(e), json!({"region": [0.495, 0.695, 0.01, 0.01]}));
        let m = [mean(&o, 0), mean(&o, 1), mean(&o, 2)];
        m.iter().cloned().fold(0.0, f64::max) - m.iter().cloned().fold(255.0, f64::min)
    };
    let picked = ok(unsafe { pg_pick_white(id, c(&e).as_ptr(), c(json!({"x": 0.5, "y": 0.7})).as_ptr()) })["edits"].clone();
    assert!(spread(&picked) < 5.0 && spread(&e) > 10.0, "{} {}", spread(&e), spread(&picked));
}

#[test]
fn iphone_display_p3_photos_are_converted() {
    let d = dir("p3");
    let p3 = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    let px = [200u8, 100, 100].repeat(64 * 64);
    let mut seen = vec![];
    for (name, icc) in [("p3.jpg", Some(p3)), ("plain.jpg", None)] {
        let mut e = jpeg_encoder::Encoder::new_file(d.join(name), 100).unwrap();
        if let Some(i) = icc {
            e.add_icc_profile(&i).unwrap();
        }
        e.encode(&px, 64, 64, jpeg_encoder::ColorType::Rgb).unwrap();
        let (_, o) = preview(open(&d.join(name))["media"].as_u64().unwrap(), None, json!({}));
        seen.push([o[0], o[1], o[2]]);
    }
    assert!(seen[1].iter().zip([200, 100, 100]).all(|(a, b)| a.abs_diff(b) <= 2), "{seen:?}");
    // The same numbers mean a stronger red in Display P3: about 213, 94, 96 in sRGB.
    assert!(seen[0].iter().zip([213, 94, 96]).all(|(a, b)| a.abs_diff(b) <= 3), "{seen:?}");
}

#[test]
fn bad_input_gives_errors_not_crashes() {
    let d = dir("bad");
    let t = d.join("a.jpg");
    assert_eq!(code(unsafe { pg_open(c(t.display()).as_ptr()) }), "not_found");
    std::fs::write(&t, b"hello").unwrap();
    assert_eq!(code(unsafe { pg_open(c(t.display()).as_ptr()) }), "unsupported_format");
    write_jpeg(&d.join("b.jpg"), 300, 200, true);
    let b = std::fs::read(d.join("b.jpg")).unwrap();
    for n in (0..b.len()).step_by(97) {
        std::fs::write(&t, &b[..n]).unwrap();
        let v = raw(unsafe { pg_open(c(t.display()).as_ptr()) });
        assert!(v["ok"] == true || v["error"]["code"] != "internal", "{n} {v}");
        if v["ok"] == true {
            pg_close(v["media"].as_u64().unwrap());
        }
    }
    assert_eq!(code(unsafe { pg_open(null()) }), "bad_argument");
    assert_eq!(code(unsafe { pg_update(c("[1]").as_ptr(), null()) }), "bad_json");
    assert_eq!(code(pg_job(999999)), "closed");
    let mut img = PgImage { data: std::ptr::null_mut(), width: 0, height: 0, len: 0 };
    assert_eq!(code(unsafe { pg_preview(999999, null(), null(), &mut img) }), "closed");
    let info = ok(pg_info());
    assert!(info["sliders"].as_array().unwrap().len() > 15);
}

/* ---- Video. Needs ffmpeg; skipped without it. ---- */

fn have_ffmpeg() -> bool {
    ok(pg_info())["video"]["ffmpeg"] != ""
}

/// Two scenes with a cut at 1.5 s, 10-bit, with sound.
fn write_clip(path: &Path) {
    let (w, h, n) = (320usize, 180usize, 90usize);
    let raw_path = path.with_extension("raw");
    let mut all = vec![];
    for i in 0..n {
        all.extend(if i < 45 { scene(w, h, i / 2, 0.35) } else { scene(w, h, 500 + i, 0.05).iter().map(|v| v / 2).collect() });
    }
    std::fs::write(&raw_path, all).unwrap();
    let s = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", "320x180", "-r", "30", "-i"])
        .arg(&raw_path)
        .args(["-f", "lavfi", "-i", "sine=440:r=48000", "-shortest", "-c:a", "aac", "-c:v", "libx265", "-crf", "12"])
        .args(["-vf", "scale=out_color_matrix=bt709", "-pix_fmt", "yuv420p10le", "-x265-params", "log-level=error"])
        .args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"])
        .arg(path)
        .status()
        .unwrap();
    assert!(s.success());
    std::fs::remove_file(raw_path).unwrap();
}

fn audio_hash(p: &Path) -> Vec<u8> {
    Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(p).args(["-map", "0:a", "-c", "copy", "-f", "md5", "-"]).output().unwrap().stdout
}

#[test]
fn clip_from_open_to_export() {
    if !have_ffmpeg() {
        return;
    }
    let d = dir("clip");
    let src = d.join("a.MP4");
    write_clip(&src);
    let m = open(&src);
    assert_eq!((m["kind"].as_str(), m["frames"].as_u64(), m["bits"].as_u64()), (Some("clip"), Some(90), Some(10)));
    let id = m["media"].as_u64().unwrap();
    let e = auto(id);
    let starts: Vec<f64> = e["measured"]["scenes"].as_array().unwrap().iter().map(|s| s["start"].as_f64().unwrap()).collect();
    assert_eq!(starts.len(), 2, "{starts:?}");
    assert!((starts[1] - 1.5).abs() < 0.001);

    let out = d.join("out.mp4");
    let r = export(id, &e, json!({"path": out.to_str(), "crf": 10}));
    assert_eq!(r["state"], "done", "{r}");
    let b = open(&out);
    for k in ["width", "height", "fps", "frames"] {
        assert_eq!(b[k], m[k], "{k}");
    }
    assert_eq!(b["bits"], 10);
    assert_eq!(audio_hash(&src), audio_hash(&out));
    // What the preview shows is what the file contains, in both scenes.
    let bid = b["media"].as_u64().unwrap();
    for t in [0.5, 1.4, 1.6, 2.9] {
        let (_, a) = preview(id, Some(&e), json!({"time": t}));
        let (_, z) = preview(bid, None, json!({"time": t}));
        let off = a.iter().zip(&z).map(|(a, b)| a.abs_diff(*b) as f64).sum::<f64>() / a.len() as f64;
        assert!(off < 2.5, "at {t}: {off}");
    }

    // Trim.
    let cut = update(&e, json!({"trim": [1.0, 2.0]}));
    let p = d.join("cut.mp4");
    assert_eq!(export(id, &cut, json!({"path": p.to_str(), "crf": 20}))["state"], "done");
    assert_eq!(open(&p)["frames"], 30);

    let p = d.join("master.mov");
    let r = export(id, &e, json!({"path": p.to_str(), "format": "prores"}));
    assert_eq!(r["state"], "done", "{r}");

    // Playback gives frames in order with a clean end.
    let play = ok(unsafe { pg_play_start(id, c(json!({"time": 2.5, "max_width": 160})).as_ptr()) })["play"].as_u64().unwrap();
    let mut times = vec![];
    loop {
        let mut img = PgImage { data: std::ptr::null_mut(), width: 0, height: 0, len: 0 };
        let v = ok(unsafe { pg_play_next(play, c(&e).as_ptr(), 0, &mut img) });
        if v["end"] == true {
            break;
        }
        assert_eq!(img.width, 160);
        unsafe { pg_image_free(&mut img) };
        times.push(v["time"].as_f64().unwrap());
    }
    pg_play_free(play);
    assert_eq!(times.len(), 15);
    assert!((times[0] - 2.5).abs() < 1e-6);
}

#[test]
fn cancelling_an_export_leaves_nothing_behind() {
    if !have_ffmpeg() {
        return;
    }
    let d = dir("cancel");
    let src = d.join("a.mp4");
    write_clip(&src);
    let id = open(&src)["media"].as_u64().unwrap();
    let e = auto(id);
    let p = d.join("x.mp4");
    let j = ok(unsafe { pg_export_start(id, c(&e).as_ptr(), c(json!({"path": p.to_str()})).as_ptr()) });
    pg_job_cancel(j["job"].as_u64().unwrap());
    assert_eq!(wait(j)["state"], "cancelled");
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
}

/// The phone route must give the same picture as the desktop route.
#[test]
fn phone_frames_match_desktop() {
    if !have_ffmpeg() {
        return;
    }
    let d = dir("phone");
    let src = d.join("a.mp4");
    write_clip(&src);
    let id = open(&src)["media"].as_u64().unwrap();
    let desktop = auto(id);
    let out = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(&src).args(["-f", "rawvideo", "-pix_fmt", "p010le", "-"]).output().unwrap().stdout;
    let (w, h) = (320usize, 180usize);
    let size = w * h * 3;
    let mut frames: Vec<Vec<u8>> = out.chunks_exact(size).map(|c| c.to_vec()).collect();
    assert_eq!(frames.len(), 90);
    let as_frame = |b: &mut Vec<u8>| {
        let p = b.as_mut_ptr();
        PgFrame { format: 2, width: w as u32, height: h as u32, stride: 640, data: p, uv_stride: 640, uv: unsafe { p.add(w * h * 2) }, full_range: 0 }
    };
    let scan = ok(unsafe { pg_scan_new(c(json!({"width": w, "height": h, "fps": 30})).as_ptr()) })["scan"].as_u64().unwrap();
    for (i, f) in frames.iter_mut().enumerate() {
        ok(unsafe { pg_scan_frame(scan, i as f64 / 30.0, &as_frame(f)) });
    }
    let e = ok(unsafe { pg_scan_finish(scan, null()) })["edits"].clone();
    assert_eq!(e["values"], desktop["values"]);
    assert_eq!(e["measured"], desktop["measured"]);

    let t = 20;
    let mut rgba = vec![0u8; w * h * 4];
    let mut o = PgFrame { format: 0, width: w as u32, height: h as u32, stride: 1280, data: rgba.as_mut_ptr(), uv_stride: 0, uv: std::ptr::null_mut(), full_range: 0 };
    ok(unsafe { pg_render_frame(c(&e).as_ptr(), t as f64 / 30.0, &as_frame(&mut frames[t]), &mut o) });
    let (_, want) = preview(id, Some(&desktop), json!({"time": t as f64 / 30.0}));
    assert!(rgba.iter().zip(&want).all(|(a, b)| a.abs_diff(*b) <= 2));
    // Every per-thread path at once, on a frame with many bands.
    let sharp = update(&e, json!({"set": {"sharpness": 80, "noise": 80, "definition": 40}}));
    let (bw, bh) = (3840usize, 2160usize);
    let mut big = vec![0x80u8; bw * bh * 3];
    let p = big.as_mut_ptr();
    let f = |p: *mut u8| PgFrame { format: 2, width: bw as u32, height: bh as u32, stride: bw as u32 * 2, data: p, uv_stride: bw as u32 * 2, uv: unsafe { p.add(bw * bh * 2) }, full_range: 0 };
    let sharp = c(&sharp);
    for _ in 0..4 {
        ok(unsafe { pg_render_frame(sharp.as_ptr(), 0.6, &f(p), &mut f(p)) });
    }
    // In place, same format.
    let mut f = frames[t].clone();
    let a = as_frame(&mut f);
    let mut b = PgFrame { ..a };
    ok(unsafe { pg_render_frame(c(&e).as_ptr(), 0.6, &a, &mut b) });
    assert_ne!(f, frames[t]);
}
