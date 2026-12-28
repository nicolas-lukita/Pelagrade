//! Every number Auto uses that is a matter of taste. Edit tuning.json, or pass
//! {"tuning":{...}} to pg_configure to try values without rebuilding.
use crate::error::Result;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock, RwLock};

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tuning {
    pub haze: f32,
    pub red: f32,
    pub max_red_gain: f32,
    pub min_blue_gain: f32,
    pub max_blue_gain: f32,
    pub protect_water: f32,
    pub unsure_trust: f32,
    pub strobe_restraint: f32,
    pub backlit_restraint: f32,
    pub target_mid: f32,
    pub exposure_gain: f32,
    pub exposure_min: f32,
    pub exposure_max: f32,
    pub shadow_start: f32,
    pub shadow_gain: f32,
    pub shadow_max: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub noise_per_red_gain: f32,
    pub smooth_seconds: f32,
    /// Slider offsets added on top of the correction.
    pub looks: BTreeMap<String, BTreeMap<String, f32>>,
}

const DEFAULT: &str = include_str!("tuning.json");

fn cell() -> &'static RwLock<Arc<Tuning>> {
    static T: OnceLock<RwLock<Arc<Tuning>>> = OnceLock::new();
    T.get_or_init(|| RwLock::new(Arc::new(serde_json::from_str(DEFAULT).expect("tuning.json"))))
}

pub fn get() -> Arc<Tuning> {
    cell().read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Replace some values; the rest stay at the built-in defaults.
pub fn set(change: &serde_json::Value) -> Result<()> {
    let mut base: serde_json::Value = serde_json::from_str(DEFAULT)?;
    if let (Some(b), Some(c)) = (base.as_object_mut(), change.as_object()) {
        for (k, v) in c {
            b.insert(k.clone(), v.clone());
        }
    }
    let t: Tuning = serde_json::from_value(base)?;
    *cell().write().unwrap_or_else(|e| e.into_inner()) = Arc::new(t);
    Ok(())
}
