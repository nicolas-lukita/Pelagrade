//! The C interface described in include/pelagrade.h. Nothing here may panic across the border.
#![allow(clippy::missing_safety_doc)]
use crate::edits::Edits;
use crate::engine;
use crate::error::{err, Result};
use crate::frame::{self, Format, View, ViewMut};
use serde_json::{json, Value};
use std::ffi::{c_char, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

#[repr(C)]
pub struct PgImage {
    pub data: *mut u8,
    pub width: u32,
    pub height: u32,
    pub len: u64,
}

#[repr(C)]
pub struct PgFrame {
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub data: *mut u8,
    pub uv_stride: u32,
    pub uv: *mut u8,
    pub full_range: u32,
}

fn reply(f: impl FnOnce() -> Result<Value>) -> *mut c_char {
    let r = catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| err("internal", "the engine hit an unexpected problem"));
    let v = match r {
        Ok(Value::Object(mut o)) => {
            o.insert("ok".into(), json!(true));
            Value::Object(o)
        }
        Ok(_) => json!({"ok": true}),
        Err(e) => json!({"ok": false, "error": e.json()}),
    };
    CString::new(v.to_string()).unwrap_or_default().into_raw()
}

unsafe fn text<'a>(p: *const c_char) -> Result<Option<&'a str>> {
    if p.is_null() {
        return Ok(None);
    }
    match CStr::from_ptr(p).to_str() {
        Ok(s) => Ok((!s.is_empty()).then_some(s)),
        Err(_) => err("bad_argument", "text must be UTF-8"),
    }
}

unsafe fn object(p: *const c_char) -> Result<Value> {
    match text(p)? {
        None => Ok(json!({})),
        Some(s) => match serde_json::from_str(s)? {
            v @ Value::Object(_) => Ok(v),
            Value::Null => Ok(json!({})),
            _ => err("bad_json", "expected a JSON object"),
        },
    }
}

/// The same edits come back for every frame of a clip, and a long clip's are large, so the
/// last one stays parsed. New tuning values clear it (see pg_configure).
static LAST: Mutex<Option<(String, Arc<Edits>)>> = Mutex::new(None);

unsafe fn edits(p: *const c_char) -> Result<Option<Arc<Edits>>> {
    let s = match text(p)? {
        None | Some("null") => return Ok(None),
        Some(s) => s,
    };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((k, e)) = &*last {
        if k == s {
            return Ok(Some(e.clone()));
        }
    }
    let e = Arc::new(Edits::parse(s)?);
    *last = Some((s.to_string(), e.clone()));
    Ok(Some(e))
}

unsafe fn give(image: *mut PgImage, s: &mut engine::Shown) -> Result<()> {
    if image.is_null() {
        return err("bad_argument", "image is missing");
    }
    let b = std::mem::take(&mut s.rgba).into_boxed_slice();
    let len = b.len() as u64;
    *image = PgImage { data: Box::into_raw(b) as *mut u8, width: s.w as u32, height: s.h as u32, len };
    Ok(())
}

unsafe fn clear(image: *mut PgImage) {
    if !image.is_null() {
        *image = PgImage { data: std::ptr::null_mut(), width: 0, height: 0, len: 0 };
    }
}

fn format(f: u32) -> Result<Format> {
    match f {
        0 => Ok(Format::Rgba8),
        1 => Ok(Format::Nv12),
        2 => Ok(Format::P010),
        _ => err("bad_argument", "unknown frame format"),
    }
}

/// Plane sizes after checking the pointers and guarding against absurd sizes.
unsafe fn planes(f: &PgFrame) -> Result<(Format, usize, usize)> {
    let fmt = format(f.format)?;
    let (a, b) = frame::sizes(fmt, f.height as usize, f.stride as usize, f.uv_stride as usize);
    if f.data.is_null() || (b > 0 && f.uv.is_null()) || f.width > 16384 || f.height > 16384 {
        return err("bad_argument", "frame has no data or is too large");
    }
    Ok((fmt, a, b))
}

unsafe fn as_view<'a>(f: &PgFrame) -> Result<View<'a>> {
    let (format, a, b) = planes(f)?;
    Ok(View {
        format,
        w: f.width as usize,
        h: f.height as usize,
        stride: f.stride as usize,
        data: std::slice::from_raw_parts(f.data, a),
        uv_stride: f.uv_stride as usize,
        uv: if b == 0 { &[] } else { std::slice::from_raw_parts(f.uv, b) },
        full_range: f.full_range != 0,
    })
}

#[no_mangle]
pub unsafe extern "C" fn pg_string_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}

#[no_mangle]
pub unsafe extern "C" fn pg_image_free(image: *mut PgImage) {
    if !image.is_null() && !(*image).data.is_null() {
        drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut((*image).data, (*image).len as usize)));
        clear(image);
    }
}

#[no_mangle]
pub extern "C" fn pg_info() -> *mut c_char {
    reply(|| Ok(engine::info()))
}

#[no_mangle]
pub unsafe extern "C" fn pg_configure(options: *const c_char) -> *mut c_char {
    reply(|| {
        engine::configure(&object(options)?)?;
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(json!({}))
    })
}

#[no_mangle]
pub unsafe extern "C" fn pg_open(path: *const c_char) -> *mut c_char {
    reply(|| match text(path)? {
        Some(p) => Ok(engine::open(p.as_ref())?.info()),
        None => err("bad_argument", "path is missing"),
    })
}

#[no_mangle]
pub extern "C" fn pg_close(media: u64) {
    let _ = catch_unwind(|| engine::close(media));
}

#[no_mangle]
pub unsafe extern "C" fn pg_auto_start(media: u64, options: *const c_char) -> *mut c_char {
    reply(|| {
        let (m, o) = (engine::media(media)?, object(options)?);
        let id = engine::start(move |j| Ok(json!({"edits": m.auto(&o, &|p| j.step(p))?.json()})))?;
        Ok(json!({"job": id}))
    })
}

#[no_mangle]
pub unsafe extern "C" fn pg_preview(media: u64, e: *const c_char, options: *const c_char, image: *mut PgImage) -> *mut c_char {
    clear(image);
    reply(|| {
        let (m, e, o) = (engine::media(media)?, edits(e)?, object(options)?);
        let mut s = engine::preview(&m, e.as_deref(), &o)?;
        let mut v = json!({"width": s.w, "height": s.h});
        if o["histogram"].as_bool() == Some(true) {
            v["histogram"] = engine::histogram(&s);
        }
        give(image, &mut s)?;
        Ok(v)
    })
}

#[no_mangle]
pub unsafe extern "C" fn pg_pick_white(media: u64, e: *const c_char, options: *const c_char) -> *mut c_char {
    reply(|| {
        let e = edits(e)?.map_or_else(Edits::blank, |e| (*e).clone());
        Ok(json!({"edits": engine::pick_white(&*engine::media(media)?, &e, &object(options)?)?.json()}))
    })
}

#[no_mangle]
pub unsafe extern "C" fn pg_export_start(media: u64, e: *const c_char, options: *const c_char) -> *mut c_char {
    reply(|| {
        let (m, e, o) = (engine::media(media)?, edits(e)?.map_or_else(Edits::blank, |e| (*e).clone()), object(options)?);
        let id = engine::start(move |j| engine::export(&m, &e, &o, &|p| j.step(p)))?;
        Ok(json!({"job": id}))
    })
}

#[no_mangle]
pub extern "C" fn pg_job(job: u64) -> *mut c_char {
    reply(|| engine::job(job))
}

#[no_mangle]
pub extern "C" fn pg_job_cancel(job: u64) {
    let _ = catch_unwind(|| engine::cancel(job));
}

#[no_mangle]
pub extern "C" fn pg_job_free(job: u64) {
    let _ = catch_unwind(|| engine::free_job(job));
}

#[no_mangle]
pub unsafe extern "C" fn pg_update(e: *const c_char, change: *const c_char) -> *mut c_char {
    reply(|| {
        let mut e = edits(e)?.map_or_else(Edits::blank, |e| (*e).clone());
        e.update(&object(change)?)?;
        Ok(json!({"edits": e.json()}))
    })
}

#[no_mangle]
pub unsafe extern "C" fn pg_paste(from: *const c_char, onto: *const c_char, options: *const c_char) -> *mut c_char {
    reply(|| {
        let (Some(a), Some(b)) = (edits(from)?, edits(onto)?) else { return err("bad_argument", "two edits are needed") };
        Ok(json!({"edits": a.paste(&b, object(options)?["geometry"].as_bool().unwrap_or(false)).json()}))
    })
}

#[no_mangle]
pub unsafe extern "C" fn pg_play_start(media: u64, options: *const c_char) -> *mut c_char {
    reply(|| engine::play(&*engine::media(media)?, &object(options)?))
}

#[no_mangle]
pub unsafe extern "C" fn pg_play_next(play: u64, e: *const c_char, skip: u32, image: *mut PgImage) -> *mut c_char {
    clear(image);
    reply(|| match engine::play_next(play, edits(e)?.as_deref(), skip)? {
        None => Ok(json!({"end": true})),
        Some((mut s, t)) => {
            let v = json!({"end": false, "time": t, "width": s.w, "height": s.h});
            give(image, &mut s)?;
            Ok(v)
        }
    })
}

#[no_mangle]
pub extern "C" fn pg_play_free(play: u64) {
    let _ = catch_unwind(|| engine::play_free(play));
}

#[no_mangle]
pub unsafe extern "C" fn pg_scan_new(info: *const c_char) -> *mut c_char {
    reply(|| Ok(json!({"scan": engine::scan_new(&object(info)?)})))
}

#[no_mangle]
pub unsafe extern "C" fn pg_scan_frame(scan: u64, seconds: f64, f: *const PgFrame) -> *mut c_char {
    reply(|| {
        if f.is_null() {
            return err("bad_argument", "frame is missing");
        }
        engine::scan_frame(scan, seconds, &as_view(&*f)?).map(|_| json!({}))
    })
}

#[no_mangle]
pub unsafe extern "C" fn pg_scan_finish(scan: u64, options: *const c_char) -> *mut c_char {
    reply(|| Ok(json!({"edits": engine::scan_finish(scan, &object(options)?)?.json()})))
}

#[no_mangle]
pub extern "C" fn pg_scan_free(scan: u64) {
    let _ = catch_unwind(|| engine::scan_free(scan));
}

#[no_mangle]
pub unsafe extern "C" fn pg_render_frame(e: *const c_char, seconds: f64, input: *const PgFrame, out: *mut PgFrame) -> *mut c_char {
    reply(|| {
        if input.is_null() || out.is_null() {
            return err("bad_argument", "both frames are needed");
        }
        let e = edits(e)?;
        let mut v = as_view(&*input)?;
        let o = &*out;
        let (format, a, b) = planes(o)?;
        // Rows are read again after others are written, so shared memory needs a copy.
        let ends = |p: *const u8, n: usize| (p as usize, p as usize + n);
        let hit = |x: (usize, usize), y: (usize, usize)| x.0 < y.1 && y.0 < x.1;
        let (od, ou) = (ends(o.data, a), ends(o.uv, b));
        let shared = [v.data, v.uv].iter().any(|s| {
            let s = ends(s.as_ptr(), s.len());
            hit(s, od) || hit(s, ou)
        });
        let copy;
        if shared {
            copy = (v.data.to_vec(), v.uv.to_vec());
            (v.data, v.uv) = (&copy.0, &copy.1);
        }
        let mut none = [0u8; 0];
        let mut to = ViewMut {
            format,
            w: o.width as usize,
            h: o.height as usize,
            stride: o.stride as usize,
            data: std::slice::from_raw_parts_mut(o.data, a),
            uv_stride: o.uv_stride as usize,
            uv: if b == 0 { &mut none } else { std::slice::from_raw_parts_mut(o.uv, b) },
            full_range: o.full_range != 0,
        };
        let seconds = if seconds.is_finite() { seconds } else { 0.0 };
        crate::clip::render_frame(&v, &mut to, e.as_deref(), seconds).map(|_| json!({}))
    })
}
