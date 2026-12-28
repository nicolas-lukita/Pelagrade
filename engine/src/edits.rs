//! The edits object: what Auto measured, which look and strength to use, and what the
//! user changed by hand.
use crate::analyze::{Measured, FIELDS};
use crate::error::{err, Result};
use crate::tuning::{self, Tuning};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub const FORMAT: u32 = 1;
pub const ENGINE: &str = env!("CARGO_PKG_VERSION");

macro_rules! sliders {
    ($($id:ident $label:literal $group:literal $min:literal $max:literal $default:literal;)*) => {
        /// One number per slider.
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Values { $(pub $id: f32,)* }
        impl Default for Values {
            fn default() -> Self { Values { $($id: $default as f32,)* } }
        }
        impl Values {
            pub const IDS: &'static [&'static str] = &[$(stringify!($id),)*];
            pub fn get_mut(&mut self, id: &str) -> Option<&mut f32> {
                match id { $(stringify!($id) => Some(&mut self.$id),)* _ => None }
            }
            pub fn get(&self, id: &str) -> Option<f32> { let mut c = *self; c.get_mut(id).copied() }
            pub fn to_map(&self) -> BTreeMap<String, f32> {
                [$((stringify!($id).to_string(), self.$id),)*].into_iter().collect()
            }
        }
        pub fn range(id: &str) -> Option<(f32, f32, f32)> {
            match id { $(stringify!($id) => Some(($min as f32, $max as f32, $default as f32)),)* _ => None }
        }
        pub fn slider_info() -> Value {
            json!([$({"id": stringify!($id), "label": $label, "group": $group, "min": $min, "max": $max,
                      "default": $default, "step": 1, "bipolar": $min < 0},)*])
        }
    };
}

sliders! {
    cast          "Cast removal"    "water"  0 100 0;
    red           "Red recovery"    "water"  0 100 0;
    haze          "Haze"            "water"  0 100 0;
    flash_protect "Flash protect"   "water"  0 100 100;
    water         "Water color"     "water"  -100 100 0;
    exposure      "Exposure"        "light"  -100 100 0;
    brilliance    "Brilliance"      "light"  -100 100 0;
    highlights    "Highlights"      "light"  -100 100 0;
    shadows       "Shadows"         "light"  -100 100 0;
    contrast      "Contrast"        "light"  -100 100 0;
    brightness    "Brightness"      "light"  -100 100 0;
    black_point   "Black point"     "light"  -100 100 0;
    levels        "Auto levels"     "light"  0 100 0;
    saturation    "Saturation"      "color"  -100 100 0;
    vibrance      "Vibrance"        "color"  -100 100 0;
    warmth        "Warmth"          "color"  -100 100 0;
    tint          "Tint"            "color"  -100 100 0;
    reds          "Reds"            "color"  -100 100 0;
    sharpness     "Sharpness"       "detail" 0 100 0;
    definition    "Definition"      "detail" 0 100 0;
    noise         "Noise reduction" "detail" 0 100 0;
    vignette      "Vignette"        "detail" -100 100 0;
}

pub const LOOKS: &[(&str, &str)] =
    &[("natural", "Natural"), ("vivid", "Vivid"), ("deep_blue", "Deep blue"), ("macro", "Macro")];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Geometry {
    pub crop: [f64; 4],
    pub turns: u8,
    pub straighten: f64,
    pub flip: bool,
}

impl Default for Geometry {
    fn default() -> Self {
        Geometry { crop: [0.0, 0.0, 1.0, 1.0], turns: 0, straighten: 0.0, flip: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sample {
    pub t: f32,
    pub m: Measured,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scene {
    pub start: f64,
    pub samples: Vec<Sample>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Measurement {
    Clip { scenes: Vec<Scene> },
    Photo { photo: Measured },
    None {},
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Edits {
    pub format: u32,
    #[serde(default)]
    pub engine: String,
    #[serde(default = "photo")]
    pub kind: String,
    pub look: String,
    pub strength: f32,
    /// Output only: rebuilt from the rest by `refresh`.
    #[serde(default)]
    pub values: BTreeMap<String, f32>,
    #[serde(default)]
    pub auto: BTreeMap<String, f32>,
    #[serde(default)]
    pub manual: BTreeMap<String, f32>,
    #[serde(default)]
    pub geometry: Geometry,
    #[serde(default)]
    pub trim: Option<[f64; 2]>,
    #[serde(default)]
    pub check: bool,
    #[serde(default)]
    pub reasons: Vec<String>,
    #[serde(default = "nothing")]
    pub measured: Measurement,
}

fn photo() -> String {
    "photo".into()
}
fn nothing() -> Measurement {
    Measurement::None {}
}

fn known_look(look: &str) -> Result<()> {
    if LOOKS.iter().any(|l| l.0 == look) { Ok(()) } else { err("bad_argument", format!("unknown look: {look}")) }
}

/// Auto's slider values at full strength.
fn auto_values(a: &Measured, look: &str, t: &Tuning) -> Values {
    let trust = t.unsure_trust + (1.0 - t.unsure_trust) * a.confidence; // unsure: do less
    let room = 1.0 - t.strobe_restraint * (a.flash_share / 0.7).min(1.0); // strobe shots are mostly right already
    let open = 1.0 - t.backlit_restraint * a.backlit;
    let red_lift = (a.gains[0] / a.gains[1].max(1e-3) - 1.0).max(0.0);
    let mid = ((a.mid - a.black) / (a.white - a.black).max(0.15)).clamp(0.02, 1.0);
    let mut v = Values {
        cast: 100.0 * trust * (0.4 + 0.6 * room) * open,
        red: t.red * open,
        haze: t.haze,
        noise: (t.noise_per_red_gain * red_lift).min(100.0),
        levels: 100.0 * room,
        exposure: ((t.target_mid - mid) * t.exposure_gain).clamp(t.exposure_min, t.exposure_max) * room,
        shadows: ((t.shadow_start - mid) * t.shadow_gain).clamp(0.0, t.shadow_max) * room,
        contrast: t.contrast * room,
        saturation: t.saturation * room,
        ..Values::default()
    };
    if let Some(l) = t.looks.get(look) {
        for (k, d) in l {
            if let Some(x) = v.get_mut(k) {
                *x += d;
            }
        }
    }
    v
}

fn typical(scenes: &[Scene]) -> Measured {
    let all: Vec<[f32; FIELDS]> = scenes.iter().flat_map(|s| s.samples.iter().map(|x| x.m.pack())).collect();
    if all.is_empty() {
        return Measured::default();
    }
    let mut out = [0f32; FIELDS];
    for (c, o) in out.iter_mut().enumerate() {
        let v: Vec<f32> = all.iter().map(|a| a[c]).collect();
        *o = crate::plane::percentile(&v, 50.0);
    }
    Measured::unpack(&out)
}

impl Edits {
    /// No correction at all.
    pub fn blank() -> Edits {
        let mut e = Edits {
            format: FORMAT,
            engine: ENGINE.into(),
            kind: photo(),
            look: "natural".into(),
            strength: 0.0,
            values: BTreeMap::new(),
            auto: BTreeMap::new(),
            manual: BTreeMap::new(),
            geometry: Geometry::default(),
            trim: None,
            check: false,
            reasons: vec![],
            measured: Measurement::None {},
        };
        e.refresh();
        e
    }

    /// Options: {"look":"auto","strength":80}
    pub fn from_auto(measured: Measurement, options: &Value) -> Result<Edits> {
        let mut e = Edits::blank();
        let m = match &measured {
            Measurement::Photo { photo } => {
                e.check = photo.confidence < 0.5;
                *photo
            }
            Measurement::Clip { scenes } => {
                e.kind = "clip".into();
                let all: Vec<&Sample> = scenes.iter().flat_map(|s| &s.samples).collect();
                e.check = all.iter().filter(|s| s.m.confidence < 0.5).count() * 2 > all.len();
                typical(scenes)
            }
            Measurement::None {} => Measured::default(),
        };
        if e.check {
            e.reasons = m.reasons();
        }
        let look = options["look"].as_str().unwrap_or("auto");
        e.look = if look != "auto" { look } else if m.flash_share > 0.6 { "macro" } else { "natural" }.into();
        known_look(&e.look)?;
        e.strength = options["strength"].as_f64().unwrap_or(80.0).clamp(0.0, 100.0) as f32;
        e.measured = measured;
        e.refresh();
        Ok(e)
    }

    pub fn parse(s: &str) -> Result<Edits> {
        let mut e: Edits = serde_json::from_str(s)?;
        if e.format != FORMAT {
            return err("bad_format", format!("edits format {} is not supported", e.format));
        }
        known_look(&e.look)?;
        e.strength = if e.strength.is_finite() { e.strength.clamp(0.0, 100.0) } else { 0.0 };
        e.manual.retain(|k, v| range(k).is_some() && v.is_finite());
        e.refresh();
        Ok(e)
    }

    pub fn measured_at(&self, seconds: f64) -> Measured {
        match &self.measured {
            Measurement::None {} => Measured::default(),
            Measurement::Photo { photo } => *photo,
            Measurement::Clip { scenes } => {
                let Some(s) = scenes.iter().rev().find(|s| s.start <= seconds + 1e-4).or(scenes.first()) else {
                    return Measured::default();
                };
                let t = seconds as f32;
                let v = &s.samples;
                let i = v.partition_point(|x| x.t <= t);
                if v.is_empty() {
                    return Measured::default();
                }
                if i == 0 {
                    return v[0].m;
                }
                if i == v.len() {
                    return v[i - 1].m;
                }
                let (a, b) = (&v[i - 1], &v[i]);
                let f = (t - a.t) / (b.t - a.t).max(1e-6);
                let (x, y) = (a.m.pack(), b.m.pack());
                let mut o = [0f32; FIELDS];
                for c in 0..FIELDS {
                    o[c] = x[c] + (y[c] - x[c]) * f;
                }
                Measured::unpack(&o)
            }
        }
    }

    fn combine(&self, m: &Measured, tune: &Tuning, with_manual: bool) -> Values {
        let full = auto_values(m, &self.look, tune);
        let mut v = Values::default();
        let s = self.strength / 100.0;
        for id in Values::IDS {
            let (lo, hi, base) = range(id).unwrap();
            let auto = base + (full.get(id).unwrap() - base) * s;
            let hand = if with_manual { self.manual.get(*id).copied().unwrap_or(0.0) } else { 0.0 };
            *v.get_mut(id).unwrap() = (auto.clamp(lo, hi) + hand).clamp(lo, hi);
        }
        v
    }

    /// Exact slider values and measurements for one moment.
    pub fn at(&self, seconds: f64) -> (Values, Measured) {
        let m = self.measured_at(seconds);
        if matches!(self.measured, Measurement::None {}) {
            // Without measurements Auto has nothing to say; only manual changes count.
            let mut v = Values::default();
            for (id, d) in &self.manual {
                if let (Some(x), Some((lo, hi, _))) = (v.get_mut(id), range(id)) {
                    *x = (*x + d).clamp(lo, hi);
                }
            }
            return (v, m);
        }
        (self.combine(&m, &tuning::get(), true), m)
    }

    fn typical_auto(&self) -> Values {
        match &self.measured {
            Measurement::None {} => Values::default(),
            Measurement::Photo { photo } => self.combine(photo, &tuning::get(), false),
            Measurement::Clip { scenes } => self.combine(&typical(scenes), &tuning::get(), false),
        }
    }

    pub fn refresh(&mut self) {
        let auto = self.typical_auto().to_map();
        self.values = auto
            .iter()
            .map(|(k, a)| {
                let (lo, hi, _) = range(k).unwrap();
                (k.clone(), (a + self.manual.get(k).copied().unwrap_or(0.0)).clamp(lo, hi).round())
            })
            .collect();
        self.auto = auto.into_iter().map(|(k, v)| (k, v.round())).collect();
        self.engine = ENGINE.into();
    }

    /// True when rendering would not change a single pixel.
    pub fn is_identity(&self) -> bool {
        let g = &self.geometry;
        g.crop == [0.0, 0.0, 1.0, 1.0] && g.turns % 4 == 0 && g.straighten == 0.0 && !g.flip && self.no_color_change()
    }

    pub fn no_color_change(&self) -> bool {
        (self.strength == 0.0 || matches!(self.measured, Measurement::None {}))
            && self.manual.iter().all(|(k, v)| *v == 0.0 || k == "flash_protect")
    }

    pub fn update(&mut self, change: &Value) -> Result<()> {
        let Some(c) = change.as_object() else { return err("bad_argument", "change must be an object") };
        let number = |v: &Value, k: &str| -> Result<f64> {
            v.as_f64().filter(|x| x.is_finite()).map_or_else(|| err("bad_argument", format!("{k} must be a number")), Ok)
        };
        if let Some(v) = c.get("look") {
            let l = v.as_str().unwrap_or("");
            known_look(l)?;
            self.look = l.into();
        }
        if let Some(v) = c.get("strength") {
            self.strength = number(v, "strength")?.clamp(0.0, 100.0) as f32;
        }
        match c.get("reset") {
            Some(Value::String(s)) if s == "all" => {
                self.manual.clear();
                self.geometry = Geometry::default();
                self.trim = None;
            }
            Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str()).for_each(|k| {
                self.manual.remove(k);
            }),
            None => {}
            _ => return err("bad_argument", "reset must be \"all\" or a list of slider ids"),
        }
        if let Some(set) = c.get("set").and_then(|v| v.as_object()) {
            let auto = self.typical_auto();
            for (k, v) in set {
                let Some((lo, hi, _)) = range(k) else { return err("bad_argument", format!("unknown slider: {k}")) };
                let shown = (number(v, k)? as f32).clamp(lo, hi);
                let d = shown - auto.get(k).unwrap();
                // Setting a slider back to what Auto shows is the same as not touching it.
                if shown == auto.get(k).unwrap().round() || d.abs() < 1e-3 {
                    self.manual.remove(k);
                } else {
                    self.manual.insert(k.clone(), d);
                }
            }
        }
        if let Some(g) = c.get("geometry") {
            let mut now = serde_json::to_value(self.geometry)?;
            if let (Some(n), Some(g)) = (now.as_object_mut(), g.as_object()) {
                g.iter().for_each(|(k, v)| {
                    n.insert(k.clone(), v.clone());
                });
            }
            let mut g: Geometry = serde_json::from_value(now)?;
            let [x, y, w, h] = g.crop;
            if ![x, y, w, h, g.straighten].iter().all(|v| v.is_finite()) {
                return err("bad_argument", "crop must be finite");
            }
            let (x, y) = (x.clamp(0.0, 0.99), y.clamp(0.0, 0.99));
            g.crop = [x, y, w.clamp(0.01, 1.0 - x), h.clamp(0.01, 1.0 - y)];
            g.turns %= 4;
            g.straighten = g.straighten.clamp(-45.0, 45.0);
            self.geometry = g;
        }
        if let Some(t) = c.get("trim") {
            self.trim = match t {
                Value::Null => None,
                t => {
                    let [a, b]: [f64; 2] = serde_json::from_value(t.clone())?;
                    if !(a >= 0.0 && b > a) {
                        return err("bad_argument", "trim must be [start, end] with end after start");
                    }
                    Some([a, b])
                }
            };
        }
        self.refresh();
        Ok(())
    }

    pub fn paste(&self, onto: &Edits, geometry: bool) -> Edits {
        let mut e = onto.clone();
        e.look = self.look.clone();
        e.strength = self.strength;
        e.manual = self.manual.clone();
        if geometry {
            e.geometry = self.geometry;
        }
        e.refresh();
        e
    }

    pub fn json(&self) -> Value {
        serde_json::to_value(self).expect("edits serialize")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Edits {
        let m = Measured { gains: [2.0, 0.9, 0.7], mid: 0.2, ..Measured::default() };
        Edits::from_auto(Measurement::Photo { photo: m }, &json!({})).unwrap()
    }

    #[test]
    fn manual_changes_survive_a_new_look_and_reset_restores_auto() {
        let mut e = sample();
        let auto = e.values["exposure"];
        e.update(&json!({"set": {"exposure": auto + 10.0}})).unwrap();
        assert_eq!(e.values["exposure"], auto + 10.0);
        e.update(&json!({"look": "vivid"})).unwrap();
        assert_eq!(e.values["exposure"], auto + 10.0);
        e.update(&json!({"reset": ["exposure"]})).unwrap();
        assert_eq!(e.values["exposure"], auto);
        assert!(e.manual.is_empty());
    }

    #[test]
    fn json_round_trip_keeps_everything() {
        let mut e = sample();
        e.update(&json!({"set": {"tint": -7}, "geometry": {"turns": 1, "crop": [0.1, 0.1, 0.5, 0.5]}})).unwrap();
        let back = Edits::parse(&e.json().to_string()).unwrap();
        assert_eq!(back.json(), e.json());
        assert_eq!(back.at(0.0).0, e.at(0.0).0);
    }

    #[test]
    fn bad_input_is_refused() {
        let mut e = sample();
        assert!(e.update(&json!({"set": {"nope": 1}})).is_err());
        assert!(e.update(&json!({"look": "nope"})).is_err());
        assert!(e.update(&json!({"trim": [5, 2]})).is_err());
        assert!(Edits::parse("{}").is_err());
        assert!(Edits::parse("{\"format\":9,\"look\":\"natural\",\"strength\":1}").is_err());
    }

    #[test]
    fn identity_is_recognised() {
        assert!(Edits::blank().is_identity());
        let mut e = sample();
        assert!(!e.is_identity());
        e.update(&json!({"strength": 0})).unwrap();
        assert!(e.is_identity());
        e.update(&json!({"set": {"warmth": 3}})).unwrap();
        assert!(!e.is_identity());
    }
}
