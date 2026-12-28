//! Video Auto: measure frames across the clip, split at cuts, and smooth over time.
use crate::analyze::{analyze, Measured, FIELDS};
use crate::color::tables;
use crate::edits::{Measurement, Sample, Scene};
use crate::error::{err, Result};
use crate::plane::{percentile, shrink, Rgb};
use crate::tuning;

const PER_SECOND: f64 = 2.0;

pub struct Scan {
    fps: f64,
    times: Vec<f64>,
    diffs: Vec<f32>,
    last: Option<Rgb>,
    samples: Vec<(usize, Measured)>,
    next: f64,
}

impl Scan {
    pub fn new(fps: f64) -> Scan {
        let fps = if fps.is_finite() && fps > 0.0 { fps } else { 30.0 };
        Scan { fps, times: vec![], diffs: vec![], last: None, samples: vec![], next: f64::MIN }
    }

    /// `small` is the frame at analysis size.
    pub fn push(&mut self, seconds: f64, small: &Rgb) -> Result<()> {
        if self.times.last().map_or(false, |t| seconds <= *t) {
            return err("bad_argument", "frames must be in order");
        }
        let t = tables();
        let tiny = shrink(small.w, small.h, 64, 1, |x, y| small.d[y * small.w + x].map(|v| t.encoded(v)));
        self.diffs.push(match &self.last {
            Some(l) if l.d.len() == tiny.d.len() => {
                let s: f32 = l.d.iter().flatten().zip(tiny.d.iter().flatten()).map(|(a, b)| (a - b).abs()).sum();
                s / (3 * tiny.d.len()) as f32
            }
            _ => 0.0,
        });
        self.last = Some(tiny);
        if seconds + 0.25 / self.fps >= self.next {
            self.samples.push((self.times.len(), analyze(small, &tuning::get())));
            self.next = seconds + 1.0 / PER_SECOND;
        }
        self.times.push(seconds);
        Ok(())
    }

    pub fn finish(self) -> Result<Measurement> {
        if self.samples.is_empty() {
            return err("empty_clip", "the clip has no frames");
        }
        let gap = (self.times.last().unwrap() - self.times[0]) / (self.times.len().max(2) - 1) as f64;
        let mut edges = vec![0];
        edges.extend(find_cuts(&self.diffs, 1.0 / gap.max(1e-3)));
        edges.push(self.times.len());
        let scenes = edges
            .windows(2)
            .map(|e| {
                let mut inside: Vec<(usize, Measured)> =
                    self.samples.iter().filter(|s| (e[0]..e[1]).contains(&s.0)).copied().collect();
                if inside.is_empty() {
                    // A scene shorter than the sampling gap borrows the nearest measurement.
                    inside.push(*self.samples.iter().min_by_key(|s| s.0.abs_diff(e[0])).unwrap());
                }
                let t: Vec<f64> = inside.iter().map(|s| self.times[s.0]).collect();
                let v: Vec<[f32; FIELDS]> = inside.iter().map(|s| s.1.pack()).collect();
                Scene { start: if e[0] == 0 { 0.0 } else { self.times[e[0]] }, samples: smooth(&t, &v) }
            })
            .collect();
        Ok(Measurement::Clip { scenes })
    }
}

/// A cut is one frame-to-frame change far above everything around it.
fn find_cuts(d: &[f32], fps: f64) -> Vec<usize> {
    let r = ((fps / 2.0).round() as usize).max(3);
    (1..d.len())
        .filter(|&i| {
            if d[i] <= 0.08 {
                return false;
            }
            let near: Vec<f32> =
                (i.saturating_sub(r).max(1)..(i + 1 + r).min(d.len())).filter(|&k| k != i).map(|k| d[k]).collect();
            let top = near.iter().fold(0f32, |a, b| a.max(*b));
            !near.is_empty() && d[i] > 5.0 * percentile(&near, 50.0) && d[i] > 2.0 * top
        })
        .collect()
}

/// Drop outliers with a running median, then average with a soft window. The whole clip is
/// known in advance, so this adds no lag.
fn smooth(t: &[f64], v: &[[f32; FIELDS]]) -> Vec<Sample> {
    let n = v.len();
    let med: Vec<[f32; FIELDS]> = (0..n)
        .map(|i| {
            let w = &v[i.saturating_sub(2)..(i + 3).min(n)];
            std::array::from_fn(|c| percentile(&w.iter().map(|x| x[c]).collect::<Vec<_>>(), 50.0))
        })
        .collect();
    let sigma = tuning::get().smooth_seconds.max(0.1) as f64 / 4.0;
    (0..n)
        .map(|i| {
            let mut s = [0f64; FIELDS];
            let mut total = 0.0;
            for j in 0..n {
                let w = (-0.5 * ((t[i] - t[j]) / sigma).powi(2)).exp();
                if w > 1e-6 {
                    total += w;
                    (0..FIELDS).for_each(|c| s[c] += w * med[j][c] as f64);
                }
            }
            Sample { t: t[i] as f32, m: Measured::unpack(&s.map(|x| (x / total) as f32)) }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_are_found_but_fast_motion_is_not() {
        let mut d = vec![0.01f32; 100];
        d[40] = 0.3;
        assert_eq!(find_cuts(&d, 30.0), vec![40]);
        let busy: Vec<f32> = (0..100).map(|i| 0.1 + 0.02 * ((i * 7) % 5) as f32).collect();
        assert!(find_cuts(&busy, 30.0).is_empty());
    }

    #[test]
    fn one_odd_sample_does_not_move_the_track() {
        let t: Vec<f64> = (0..20).map(|i| i as f64 * 0.5).collect();
        let mut v = vec![Measured::default().pack(); 20];
        v[10][9] = 4.0;
        assert!(smooth(&t, &v).iter().all(|s| (s.m.gains[0] - 1.0).abs() < 1e-5));
    }
}
