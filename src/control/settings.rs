//! Settings that can be applied to a GPU. They are sent to the daemon and persisted by it.
//! Every field is optional: `None` means "leave as it is".

use amdgpu_sysfs::gpu_handle::PerformanceLevel;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub performance_level: Option<PerformanceLevel>,
    /// Index in `pp_power_profile_mode` (needs the `manual` performance level).
    pub power_profile_mode: Option<u16>,
    pub power_cap_w: Option<f64>,
    /// Allowed core-clock DPM levels (needs `manual`).
    pub dpm_core: Option<Vec<u8>>,
    /// Allowed memory-clock DPM levels (needs `manual`).
    pub dpm_memory: Option<Vec<u8>>,
    pub fan: Option<FanSettings>,
    pub od: Option<OdSettings>,
}

impl Settings {
    /// Overwrites the fields that are set in `other`.
    pub fn merge(&mut self, other: &Settings) {
        macro_rules! take {
            ($($f:ident),*) => { $( if other.$f.is_some() { self.$f = other.$f.clone(); } )* };
        }
        take!(performance_level, power_profile_mode, power_cap_w, dpm_core, dpm_memory, fan, od);
    }

    pub fn is_empty(&self) -> bool {
        *self == Settings::default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FanMode {
    /// Firmware/kernel controls the fan.
    Auto,
    /// A fixed speed.
    Static,
    /// A temperature -> speed curve.
    Curve,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurvePoint {
    /// Temperature in °C.
    pub temp: i32,
    /// Fan speed in percent (0..=100).
    pub percent: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FanSettings {
    pub mode: FanMode,
    /// Used when `mode` is `static`.
    pub static_percent: f32,
    /// Used when `mode` is `curve`.
    pub curve: Vec<CurvePoint>,
    /// Use the curve stored in the GPU firmware (RDNA 3 and newer) instead of the software one.
    pub hardware_curve: bool,
    /// Firmware "zero RPM" mode (fan stops at low temperatures), if supported.
    pub zero_rpm: Option<bool>,
    /// How often the software controller checks the temperature.
    pub interval_ms: u64,
    /// The fan only slows down after the temperature has stayed low for this long.
    pub spindown_delay_ms: u64,
}

impl Default for FanSettings {
    fn default() -> Self {
        Self {
            mode: FanMode::Auto,
            static_percent: 50.0,
            curve: default_curve(),
            hardware_curve: false,
            zero_rpm: None,
            interval_ms: 1000,
            spindown_delay_ms: 3000,
        }
    }
}

/// A sensible starting curve.
pub fn default_curve() -> Vec<CurvePoint> {
    [(40, 30.0), (55, 40.0), (65, 55.0), (75, 75.0), (85, 100.0)]
        .into_iter()
        .map(|(temp, percent)| CurvePoint { temp, percent })
        .collect()
}

/// Overdrive (`pp_od_clk_voltage`). Clocks are in MHz, voltages in mV.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OdSettings {
    pub sclk_min: Option<i32>,
    pub sclk_max: Option<i32>,
    pub mclk_min: Option<i32>,
    pub mclk_max: Option<i32>,
    /// Core voltage offset (RDNA and newer; usually negative for undervolting).
    pub voltage_offset: Option<i32>,
    /// Core clock offset (RDNA 4 style tables).
    pub sclk_offset: Option<i32>,
    /// Maximum/minimum core voltage (older GCN tables).
    pub voltage_max: Option<i32>,
    pub voltage_min: Option<i32>,
}

impl OdSettings {
    pub fn is_empty(&self) -> bool {
        *self == OdSettings::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_defaults() {
        let s = Settings {
            performance_level: Some(PerformanceLevel::Manual),
            power_cap_w: Some(150.0),
            fan: Some(FanSettings { mode: FanMode::Curve, ..Default::default() }),
            od: Some(OdSettings { sclk_max: Some(2400), voltage_offset: Some(-50), ..Default::default() }),
            ..Default::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains("\"manual\""), "{json}");
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(s, back);
        let empty: Settings = serde_json::from_str("{}").unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn unknown_fields_are_rejected() {
        assert!(serde_json::from_str::<Settings>(r#"{"typo": 1}"#).is_err());
        assert!(serde_json::from_str::<OdSettings>(r#"{"sclk_maxx": 1}"#).is_err());
    }

    #[test]
    fn merge_only_overwrites_set_fields() {
        let mut a = Settings { power_cap_w: Some(100.0), dpm_core: Some(vec![0, 1]), ..Default::default() };
        let b = Settings { power_cap_w: Some(120.0), ..Default::default() };
        a.merge(&b);
        assert_eq!(a.power_cap_w, Some(120.0));
        assert_eq!(a.dpm_core, Some(vec![0, 1]));
    }
}
