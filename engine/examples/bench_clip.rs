//! cargo run --release --example bench_clip clip.mp4
use pelagrade::*;
use std::time::Instant;
fn main() {
    let c = clip::probe(std::env::args().nth(1).expect("clip path").as_ref()).unwrap();
    let t = Instant::now();
    let m = clip::auto(&c, &|_| true).unwrap();
    println!("auto        {:.1} ms a frame", t.elapsed().as_secs_f64() * 1000.0 / c.frames as f64);
    let e = edits::Edits::from_auto(m, &serde_json::json!({})).unwrap();
    let t = Instant::now();
    let mut r = clip::Reader::open(&c, c.w, c.h, 0.0, Some(10)).unwrap();
    let mut all = vec![];
    while let Some(b) = r.next().unwrap() { all.push(b); }
    println!("decode      {:.1} ms a frame", t.elapsed().as_secs_f64() * 100.0);
    let t = Instant::now();
    let small = clip::small_copy(&clip::view(&all[0], c.w, c.h)).unwrap();
    println!("small copy  {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
    let (v, m) = e.at(0.0);
    let t = Instant::now();
    render::Renderer::new(v, m, &small);
    println!("prepare     {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
    let mut out = vec![0u8; all[0].len()];
    for (name, e) in [("format only", None), ("no noise step", { let mut q = e.clone(); q.update(&serde_json::json!({"set": {"noise": 0}})).unwrap(); Some(q) }), ("color", Some(e))] {
    let t = Instant::now();
    for f in &all {
        let (data, uv) = out.split_at_mut(c.w * c.h * 2);
        let mut o = frame::ViewMut { format: frame::Format::P010, w: c.w, h: c.h, stride: c.w * 2, data, uv_stride: c.w * 2, uv, full_range: false };
        clip::render_frame(&clip::view(f, c.w, c.h), &mut o, e.as_ref(), 0.0).unwrap();
    }
    println!("{name:<14}{:.1} ms a frame", t.elapsed().as_secs_f64() * 1000.0 / all.len() as f64);
    }
}
