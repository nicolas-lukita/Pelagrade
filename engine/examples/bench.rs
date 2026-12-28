//! cargo run --release --example bench photo.jpg
use pelagrade::*;
use std::time::Instant;
fn time<T>(name: &str, n: usize, mut f: impl FnMut() -> T) -> T {
    f();
    let t = Instant::now();
    for _ in 1..n { f(); }
    let r = f();
    println!("{name:<28}{:>8.1} ms", t.elapsed().as_secs_f64() * 1000.0 / n as f64);
    r
}
fn main() {
    let path = std::env::args().nth(1).expect("photo path");
    let p = time("load", 3, || photo::load(path.as_ref()).unwrap());
    println!("{} x {}, {} threads", p.w, p.h, rayon::current_num_threads());
    let m = time("analyze", 5, || analyze::analyze(&p.small, &tuning::get()));
    let e = edits::Edits::from_auto(edits::Measurement::Photo { photo: m }, &serde_json::json!({})).unwrap();
    let (v, m) = e.at(0.0);
    let view = photo::View::new(p.w, p.h, &e.geometry, false);
    let s = 1920.0 / p.w.max(p.h) as f64;
    let (w, h) = ((p.w as f64 * s) as usize, (p.h as f64 * s) as usize);
    let place = view.place([0.0, 0.0, 1.0, 1.0], w, h);
    let px = time("resample to 1920", 5, || photo::resample(&p.levels, &place, w, h));
    let r = time("prepare (masks, curve)", 5, || render::Renderer::new(v, m, &p.small));
    time("copy", 5, || px.clone());
    time("render 1920", 5, || { let mut q = px.clone(); r.run(&mut q, w, &place, 1920.0); q });
    let quiet = render::Renderer::new(edits::Values { noise: 0.0, ..v }, m, &p.small);
    time("render 1920, no noise step", 5, || { let mut q = px.clone(); quiet.run(&mut q, w, &place, 1920.0); q });
    time("to rgba", 5, || photo::to_rgba(&px));
}
