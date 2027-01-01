//! Reading the controllable state of a GPU (`probe`), validating settings against it and
//! writing them (`apply`, `reset`). All hardware access goes through the `amdgpu-sysfs` crate.

use super::fan::{percent_to_pwm, validate_curve};
use super::settings::{CurvePoint, FanMode, FanSettings, OdSettings, Settings};
use amdgpu_sysfs::{
    gpu_handle::{
        GpuHandle, PerformanceLevel, PowerLevelKind,
        fan_control::{FanCurve, FanCurveRanges},
        overdrive::{ClocksTable, ClocksTableGen, Range},
    },
    hw_mon::{FanControlMethod, HwMon},
};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Where sysfs lives. Overridable only through the environment of the (root) daemon, which
/// nobody but root can set; used by tests.
pub fn sysfs_root() -> PathBuf {
    std::env::var_os("AMDGPU_READABLE_SYSFS_ROOT").map(PathBuf::from).unwrap_or_else(|| "/sys".into())
}

/// `0000:04:00.0` style PCI address. Anything else is rejected, which also rules out path tricks.
pub fn is_valid_bdf(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 12
        && b[4] == b':'
        && b[7] == b':'
        && b[10] == b'.'
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 | 10 => true,
            11 => (b'0'..=b'7').contains(c),
            _ => c.is_ascii_hexdigit(),
        })
}

pub struct Gpu {
    pub bdf: String,
    /// The sysfs root this device was opened from (normally `/sys`).
    pub root: PathBuf,
    pub path: PathBuf,
    pub handle: GpuHandle,
}

impl Gpu {
    pub fn open(bdf: &str) -> Result<Gpu, String> {
        Self::open_at(&sysfs_root(), bdf)
    }

    pub fn open_at(root: &Path, bdf: &str) -> Result<Gpu, String> {
        if !is_valid_bdf(bdf) {
            return Err(format!("invalid PCI address: {bdf:?}"));
        }
        let path = root.join("bus/pci/devices").join(bdf);
        let handle = GpuHandle::new_from_path(path.clone()).map_err(|e| format!("cannot open {bdf}: {e}"))?;
        if handle.get_driver() != "amdgpu" {
            return Err(format!("{bdf} is not bound to the amdgpu driver"));
        }
        Ok(Gpu { bdf: bdf.to_string(), root: root.to_path_buf(), path, handle })
    }

    pub fn hwmon(&self) -> Option<&HwMon> {
        self.handle.hw_monitors.first()
    }
}

/// Lists the PCI addresses of all amdgpu devices.
pub fn list_devices() -> Vec<String> {
    list_devices_at(&sysfs_root())
}

pub fn list_devices_at(root: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(root.join("bus/pci/devices")) else { return Vec::new() };
    let mut v: Vec<String> = rd
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| is_valid_bdf(n) && Gpu::open_at(root, n).is_ok())
        .collect();
    v.sort();
    v
}

// ───────────────────────────── probe ─────────────────────────────

#[derive(Clone, Debug, Default, Serialize)]
pub struct Lim {
    pub current: Option<i32>,
    pub min: Option<i32>,
    pub max: Option<i32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct OdProbe {
    pub kind: String,
    pub sclk_min: Lim,
    pub sclk_max: Lim,
    pub mclk_min: Lim,
    pub mclk_max: Lim,
    pub voltage_offset: Lim,
    pub sclk_offset: Lim,
    pub voltage_max: Lim,
    pub voltage_min: Lim,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProfileInfo {
    pub index: u16,
    pub name: String,
    pub active: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct PowerCapInfo {
    pub current: f64,
    pub default: f64,
    pub min: f64,
    pub max: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct DpmLevel {
    pub index: u8,
    pub mhz: u64,
    pub active: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct TempInfo {
    pub label: String,
    pub current: Option<f32>,
    pub crit: Option<f32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct HwCurveInfo {
    pub points: Vec<(i32, u8)>,
    pub temp_range: (i32, i32),
    pub speed_range: (u8, u8),
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct FanProbe {
    /// `pwm1` can be written (manual control is possible).
    pub controllable: bool,
    pub control: Option<String>,
    pub pwm: Option<u8>,
    pub pwm_min: Option<u8>,
    pub pwm_max: Option<u8>,
    pub rpm: Option<u32>,
    pub rpm_max: Option<u32>,
    pub temps: Vec<TempInfo>,
    pub hw_curve: Option<HwCurveInfo>,
    pub zero_rpm: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Probe {
    pub bdf: String,
    pub performance_level: Option<String>,
    pub power_profiles: Vec<ProfileInfo>,
    pub power_cap: Option<PowerCapInfo>,
    pub dpm_core: Vec<DpmLevel>,
    pub dpm_memory: Vec<DpmLevel>,
    pub fan: FanProbe,
    pub od: Option<OdProbe>,
    /// `Some(false)` when the kernel parameter `amdgpu.ppfeaturemask` has the overdrive bit cleared.
    pub od_kernel_enabled: Option<bool>,
}

const PP_OVERDRIVE_MASK: u64 = 0x4000;

fn lim(current: Option<i32>, range: Option<Range>) -> Lim {
    Lim { current, min: range.and_then(|r| r.min), max: range.and_then(|r| r.max) }
}

fn probe_od(table: &ClocksTableGen) -> OdProbe {
    let cur_s = table.get_current_sclk_range();
    let cur_m = table.get_current_mclk_range();
    let cur_v = table.get_current_voltage_range();
    let mut od = OdProbe {
        kind: String::new(),
        sclk_min: lim(cur_s.min, table.get_min_sclk_range()),
        sclk_max: lim(table.get_max_sclk().or(cur_s.max), table.get_max_sclk_range()),
        mclk_min: lim(cur_m.min, table.get_min_mclk_range()),
        mclk_max: lim(cur_m.max, table.get_max_mclk_range()),
        voltage_offset: Lim::default(),
        sclk_offset: Lim::default(),
        voltage_max: lim(cur_v.and_then(|r| r.max), table.get_max_voltage_range()),
        voltage_min: lim(cur_v.and_then(|r| r.min), table.get_min_voltage_range()),
    };
    match table {
        ClocksTableGen::Rdna(t) => {
            od.kind = "rdna".into();
            od.voltage_offset = lim(t.voltage_offset, t.od_range.voltage_offset);
            od.sclk_offset = lim(t.sclk_offset, t.od_range.sclk_offset);
        }
        ClocksTableGen::Gcn(_) => od.kind = "gcn".into(),
    }
    od
}

/// Parses the header-less `pp_power_profile_mode` list: ` 3          VIDEO` (`*` marks the active one).
pub fn parse_simple_profiles(text: &str) -> Vec<ProfileInfo> {
    text.lines()
        .filter_map(|l| {
            let active = l.contains('*');
            let mut it = l.split_whitespace();
            let index: u16 = it.next()?.parse().ok()?;
            let name = it.next()?.trim_end_matches(['*', ':']);
            (!name.is_empty()).then(|| ProfileInfo { index, name: name.to_string(), active })
        })
        .collect()
}

pub fn probe(g: &Gpu) -> Probe {
    let h = &g.handle;
    let mut p = Probe { bdf: g.bdf.clone(), ..Default::default() };

    p.performance_level = h.get_power_force_performance_level().ok().map(|l| l.to_string());

    if let Ok(t) = h.get_power_profile_modes() {
        p.power_profiles = t
            .modes
            .iter()
            .map(|(i, m)| ProfileInfo { index: *i, name: m.name.clone(), active: *i == t.active })
            .collect();
    }
    if p.power_profiles.is_empty() {
        // APUs print a bare "index NAME" list without the column header the library expects.
        if let Ok(text) = std::fs::read_to_string(g.path.join("pp_power_profile_mode")) {
            p.power_profiles = parse_simple_profiles(&text);
        }
    }

    if let Some(hw) = g.hwmon() {
        if let (Ok(cur), Ok(max), Ok(min), Ok(def)) =
            (hw.get_power_cap(), hw.get_power_cap_max(), hw.get_power_cap_min(), hw.get_power_cap_default())
        {
            p.power_cap = Some(PowerCapInfo { current: cur, default: def, min, max });
        }
    }

    let to_levels = |r: Result<amdgpu_sysfs::gpu_handle::PowerLevels<u64>, amdgpu_sysfs::error::Error>| -> Vec<DpmLevel> {
        use amdgpu_sysfs::gpu_handle::PowerLevelId;
        let Ok(l) = r else { return Vec::new() };
        l.levels
            .iter()
            .filter_map(|lv| match lv.id {
                PowerLevelId::Index(i) => Some(DpmLevel { index: i, mhz: lv.value, active: l.active == Some(lv.id) }),
                PowerLevelId::Sleep => None,
            })
            .collect()
    };
    p.dpm_core = to_levels(h.get_core_clock_levels());
    p.dpm_memory = to_levels(h.get_memory_clock_levels());

    // fan
    if let Some(hw) = g.hwmon() {
        let f = &mut p.fan;
        f.control = hw.get_fan_control_method().ok().map(|m| match m {
            FanControlMethod::None => "none".to_string(),
            FanControlMethod::Manual => "manual".to_string(),
            FanControlMethod::Auto => "auto".to_string(),
        });
        f.pwm = hw.get_fan_pwm().ok();
        f.pwm_min = hw.get_fan_min_pwm().ok();
        f.pwm_max = hw.get_fan_max_pwm().ok();
        f.rpm = hw.get_fan_current().ok();
        f.rpm_max = hw.get_fan_max().ok();
        f.controllable = f.control.is_some() && f.pwm.is_some();
        let mut temps: Vec<TempInfo> = hw
            .get_temps()
            .into_iter()
            .map(|(label, t)| TempInfo { label, current: t.current, crit: t.crit })
            .collect();
        temps.sort_by(|a, b| a.label.cmp(&b.label));
        f.temps = temps;
    }
    if let Ok(c) = h.get_fan_curve() {
        if let Some(r) = c.allowed_ranges {
            p.fan.hw_curve = Some(HwCurveInfo {
                points: c.points.to_vec(),
                temp_range: (*r.temperature_range.start(), *r.temperature_range.end()),
                speed_range: (*r.speed_range.start(), *r.speed_range.end()),
            });
        }
    }
    p.fan.zero_rpm = h.get_fan_zero_rpm_enable().ok();

    if let Ok(table) = h.get_clocks_table() {
        p.od = Some(probe_od(&table));
    }
    p.od_kernel_enabled = std::fs::read_to_string(g.root.join("module/amdgpu/parameters/ppfeaturemask"))
        .ok()
        .and_then(|s| {
            let s = s.trim();
            match s.strip_prefix("0x") {
                Some(h) => u64::from_str_radix(h, 16).ok(),
                None => s.parse::<u64>().ok(),
            }
        })
        .map(|m| m & PP_OVERDRIVE_MASK != 0);
    p
}

// ───────────────────────────── validation ─────────────────────────────

pub fn validate(p: &Probe, s: &Settings) -> Result<(), String> {
    if let Some(cap) = s.power_cap_w {
        let info = p.power_cap.as_ref().ok_or("this GPU does not expose a power cap")?;
        if !cap.is_finite() || cap < info.min || cap > info.max {
            return Err(format!("power cap {cap} W is outside the allowed {}-{} W", info.min, info.max));
        }
    }
    if let Some(i) = s.power_profile_mode {
        if !p.power_profiles.iter().any(|m| m.index == i) {
            return Err(format!("unknown power profile mode {i}"));
        }
    }
    for (name, wanted, have) in [("core", &s.dpm_core, &p.dpm_core), ("memory", &s.dpm_memory, &p.dpm_memory)] {
        if let Some(levels) = wanted {
            if levels.is_empty() {
                return Err(format!("at least one {name} DPM level must stay enabled"));
            }
            for l in levels {
                // set_enabled_power_levels() can only write single-digit indices
                if *l > 9 || !have.iter().any(|d| d.index == *l) {
                    return Err(format!("unknown {name} DPM level {l}"));
                }
            }
        }
    }
    if let Some(f) = &s.fan {
        validate_fan(p, f)?;
    }
    if let Some(od) = &s.od {
        if !od.is_empty() {
            if p.od_kernel_enabled == Some(false) {
                return Err("overclocking is disabled in the kernel: boot with amdgpu.ppfeaturemask=0xffffffff \
                            (NixOS: programs.amdgpu-readable.control.overdrive = true)"
                    .into());
            }
            let info = p.od.as_ref().ok_or("this GPU does not expose overclocking (pp_od_clk_voltage)")?;
            for (name, v, l) in [
                ("minimum core clock", od.sclk_min, &info.sclk_min),
                ("maximum core clock", od.sclk_max, &info.sclk_max),
                ("minimum memory clock", od.mclk_min, &info.mclk_min),
                ("maximum memory clock", od.mclk_max, &info.mclk_max),
                ("voltage offset", od.voltage_offset, &info.voltage_offset),
                ("core clock offset", od.sclk_offset, &info.sclk_offset),
                ("maximum voltage", od.voltage_max, &info.voltage_max),
                ("minimum voltage", od.voltage_min, &info.voltage_min),
            ] {
                let Some(v) = v else { continue };
                let (Some(min), Some(max)) = (l.min, l.max) else {
                    return Err(format!("{name} cannot be changed on this GPU"));
                };
                if v < min || v > max {
                    return Err(format!("{name} {v} is outside the allowed range {min}..{max}"));
                }
            }
            if let (Some(a), Some(b)) = (od.sclk_min, od.sclk_max) {
                if a > b {
                    return Err("minimum core clock is above the maximum".into());
                }
            }
            if let (Some(a), Some(b)) = (od.mclk_min, od.mclk_max) {
                if a > b {
                    return Err("minimum memory clock is above the maximum".into());
                }
            }
        }
    }
    Ok(())
}

fn validate_fan(p: &Probe, f: &FanSettings) -> Result<(), String> {
    if f.interval_ms < 200 || f.interval_ms > 10_000 {
        return Err("fan check interval must be between 200 and 10000 ms".into());
    }
    if let Some(z) = f.zero_rpm {
        let _ = z;
        if p.fan.zero_rpm.is_none() {
            return Err("this GPU has no zero-RPM fan mode".into());
        }
    }
    match f.mode {
        FanMode::Auto => Ok(()),
        FanMode::Static => {
            if !p.fan.controllable {
                return Err("this GPU has no controllable fan".into());
            }
            if !f.static_percent.is_finite() || !(0.0..=100.0).contains(&f.static_percent) {
                return Err("fan speed must be between 0 and 100%".into());
            }
            Ok(())
        }
        FanMode::Curve => {
            validate_curve(&f.curve)?;
            if f.hardware_curve {
                let hw = p.fan.hw_curve.as_ref().ok_or("this GPU has no firmware fan curve")?;
                if hw.points.len() != f.curve.len() {
                    return Err(format!("the firmware curve has exactly {} points", hw.points.len()));
                }
                for c in &f.curve {
                    if c.temp < hw.temp_range.0 || c.temp > hw.temp_range.1 {
                        return Err(format!("temperature {} °C is outside the firmware range {}..{} °C", c.temp, hw.temp_range.0, hw.temp_range.1));
                    }
                    let pct = c.percent.round();
                    if pct < hw.speed_range.0 as f32 || pct > hw.speed_range.1 as f32 {
                        return Err(format!("speed {pct}% is outside the firmware range {}..{}%", hw.speed_range.0, hw.speed_range.1));
                    }
                }
                Ok(())
            } else if p.fan.controllable {
                Ok(())
            } else {
                Err("this GPU has no controllable fan".into())
            }
        }
    }
}

// ───────────────────────────── apply ─────────────────────────────

/// What the daemon has to keep doing after settings were written.
#[derive(Clone, Debug, PartialEq)]
pub enum Managed {
    Static(f32),
    Curve(Vec<CurvePoint>),
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub log: Vec<String>,
    /// Manual fan control the daemon must maintain (and watch for overheating).
    pub managed: Option<Managed>,
    /// Stop maintaining manual fan control for this GPU.
    pub stop_managed: bool,
}

/// Applies the changes of `modify_table` without touching the hardware; used by `apply` and tests.
pub fn modify_table(table: &mut ClocksTableGen, od: &OdSettings) -> Result<(), String> {
    let e = |x: amdgpu_sysfs::error::Error| x.to_string();
    if let Some(v) = od.sclk_min {
        table.set_min_sclk(v).map_err(e)?;
    }
    if let Some(v) = od.sclk_max {
        table.set_max_sclk(v).map_err(e)?;
    }
    if let Some(v) = od.mclk_min {
        table.set_min_mclk(v).map_err(e)?;
    }
    if let Some(v) = od.mclk_max {
        table.set_max_mclk(v).map_err(e)?;
    }
    if let Some(v) = od.voltage_max {
        table.set_max_voltage(v).map_err(e)?;
    }
    if let Some(v) = od.voltage_min {
        table.set_min_voltage(v).map_err(e)?;
    }
    match table {
        ClocksTableGen::Rdna(t) => {
            if let Some(v) = od.voltage_offset {
                t.voltage_offset = Some(v);
            }
            if let Some(v) = od.sclk_offset {
                t.sclk_offset = Some(v);
            }
        }
        ClocksTableGen::Gcn(_) => {
            if od.voltage_offset.is_some() || od.sclk_offset.is_some() {
                return Err("voltage/clock offsets are not supported by this GPU generation".into());
            }
        }
    }
    Ok(())
}

fn ctx<T>(what: &str, r: Result<T, amdgpu_sysfs::error::Error>) -> Result<T, String> {
    r.map_err(|e| format!("{what}: {e}"))
}

/// Writes `settings`. Call [`validate`] first. On error the already written steps are in `log`.
pub fn apply(g: &Gpu, s: &Settings) -> Result<Outcome, (Outcome, String)> {
    let mut out = Outcome::default();
    match apply_inner(g, s, &mut out) {
        Ok(()) => Ok(out),
        Err(e) => Err((out, e)),
    }
}

fn apply_inner(g: &Gpu, s: &Settings, out: &mut Outcome) -> Result<(), String> {
    let h = &g.handle;

    if let Some(od) = s.od.as_ref().filter(|o| !o.is_empty()) {
        let mut table = ctx("read clocks table", h.get_clocks_table())?;
        modify_table(&mut table, od)?;
        let commit = ctx("write clocks table", h.set_clocks_table(&table))?;
        ctx("commit clocks table", commit.commit())?;
        out.log.push("overclocking: clocks table written and committed".into());
    }

    let needs_manual = s.dpm_core.is_some() || s.dpm_memory.is_some() || s.power_profile_mode.is_some();
    let level = match (s.performance_level, needs_manual) {
        (Some(l), _) => Some(l),
        (None, true) => Some(PerformanceLevel::Manual),
        (None, false) => None,
    };
    if let Some(l) = level {
        if needs_manual && l != PerformanceLevel::Manual {
            return Err("DPM levels and power profiles need the `manual` performance level".into());
        }
        ctx("set performance level", h.set_power_force_performance_level(l))?;
        out.log.push(format!("performance level: {l}"));
    }
    if let Some(i) = s.power_profile_mode {
        ctx("set power profile", h.set_active_power_profile_mode(i))?;
        out.log.push(format!("power profile mode: {i}"));
    }
    if let Some(l) = &s.dpm_core {
        ctx("set core DPM levels", h.set_enabled_power_levels(PowerLevelKind::CoreClock, l))?;
        out.log.push(format!("core DPM levels: {l:?}"));
    }
    if let Some(l) = &s.dpm_memory {
        ctx("set memory DPM levels", h.set_enabled_power_levels(PowerLevelKind::MemoryClock, l))?;
        out.log.push(format!("memory DPM levels: {l:?}"));
    }
    if let Some(w) = s.power_cap_w {
        let hw = g.hwmon().ok_or("no hwmon device")?;
        ctx("set power cap", hw.set_power_cap(w))?;
        out.log.push(format!("power cap: {w} W"));
    }
    if let Some(f) = &s.fan {
        apply_fan(g, f, out)?;
    }
    Ok(())
}

fn apply_fan(g: &Gpu, f: &FanSettings, out: &mut Outcome) -> Result<(), String> {
    let h = &g.handle;
    if let Some(z) = f.zero_rpm {
        let c = ctx("set zero RPM", h.set_fan_zero_rpm_enable(z))?;
        ctx("commit zero RPM", c.commit())?;
        out.log.push(format!("fan zero RPM: {z}"));
    }
    match f.mode {
        FanMode::Auto => {
            let hw = g.hwmon().ok_or("no hwmon device")?;
            ctx("restore automatic fan control", hw.set_fan_control_method(FanControlMethod::Auto))?;
            let _ = h.reset_fan_curve(); // not present before RDNA 3
            out.stop_managed = true;
            out.log.push("fan: automatic".into());
        }
        FanMode::Static => {
            let hw = g.hwmon().ok_or("no hwmon device")?;
            write_pwm(hw, f.static_percent)?;
            out.managed = Some(Managed::Static(f.static_percent));
            out.log.push(format!("fan: static {:.0}%", f.static_percent));
        }
        FanMode::Curve if f.hardware_curve => {
            let hw = g.hwmon().ok_or("no hwmon device")?;
            let ranges = ctx("read firmware fan curve", h.get_fan_curve())?
                .allowed_ranges
                .ok_or("the firmware fan curve cannot be changed")?;
            let curve = FanCurve {
                points: f.curve.iter().map(|p| (p.temp, p.percent.round() as u8)).collect(),
                allowed_ranges: Some(FanCurveRanges {
                    temperature_range: ranges.temperature_range,
                    speed_range: ranges.speed_range,
                }),
            };
            // The firmware runs its curve while the kernel is in automatic mode.
            ctx("set automatic fan mode", hw.set_fan_control_method(FanControlMethod::Auto))?;
            let c = ctx("write firmware fan curve", h.set_fan_curve(&curve))?;
            ctx("commit firmware fan curve", c.commit())?;
            out.stop_managed = true;
            out.log.push(format!("fan: firmware curve with {} points", f.curve.len()));
        }
        FanMode::Curve => {
            let hw = g.hwmon().ok_or("no hwmon device")?;
            let start = current_temp(hw).map(|(t, _)| super::fan::curve_percent(&f.curve, t)).unwrap_or(100.0);
            write_pwm(hw, start)?;
            out.managed = Some(Managed::Curve(f.curve.clone()));
            out.log.push(format!("fan: software curve with {} points", f.curve.len()));
        }
    }
    Ok(())
}

/// Switches to manual mode and writes the speed.
pub fn write_pwm(hw: &HwMon, percent: f32) -> Result<u8, String> {
    let min = hw.get_fan_min_pwm().unwrap_or(0);
    let max = hw.get_fan_max_pwm().unwrap_or(255);
    let pwm = percent_to_pwm(percent, min, max);
    ctx("set manual fan mode", hw.set_fan_control_method(FanControlMethod::Manual))?;
    ctx("set fan speed", hw.set_fan_pwm(pwm))?;
    Ok(pwm)
}

/// The temperature that drives the fan: junction (hotspot) if present, otherwise edge.
/// Returns (current, critical).
pub fn current_temp(hw: &HwMon) -> Option<(f32, Option<f32>)> {
    let temps = hw.get_temps();
    for label in ["junction", "edge"] {
        if let Some(t) = temps.get(label) {
            if let Some(c) = t.current {
                return Some((c, t.crit));
            }
        }
    }
    temps.values().find_map(|t| t.current.map(|c| (c, t.crit)))
}

/// Gives the fan back to the kernel/firmware.
pub fn restore_fan_auto(g: &Gpu) -> Result<(), String> {
    if let Some(hw) = g.hwmon() {
        ctx("restore automatic fan control", hw.set_fan_control_method(FanControlMethod::Auto))?;
    }
    Ok(())
}

/// Restores the defaults: automatic fan, auto performance level, default power cap, stock clocks.
pub fn reset(g: &Gpu) -> Vec<String> {
    let h = &g.handle;
    let mut log = Vec::new();
    let mut note = |what: &str, r: Result<(), String>| match r {
        Ok(()) => log.push(format!("{what}: reset")),
        Err(e) => log.push(format!("{what}: skipped ({e})")),
    };
    if h.get_clocks_table().is_ok() {
        note("overclocking", ctx("reset clocks table", h.reset_clocks_table()).and_then(|c| ctx("commit", c.commit())));
    }
    if h.get_power_force_performance_level().is_ok() {
        // re-enable every DPM level, then hand control back
        let _ = h.set_power_force_performance_level(PerformanceLevel::Manual);
        for (kind, levels) in [
            (PowerLevelKind::CoreClock, h.get_core_clock_levels()),
            (PowerLevelKind::MemoryClock, h.get_memory_clock_levels()),
        ] {
            if let Ok(l) = levels {
                let all: Vec<u8> = l
                    .levels
                    .iter()
                    .filter_map(|x| match x.id {
                        amdgpu_sysfs::gpu_handle::PowerLevelId::Index(i) if i <= 9 => Some(i),
                        _ => None,
                    })
                    .collect();
                if !all.is_empty() {
                    let _ = h.set_enabled_power_levels(kind, &all);
                }
            }
        }
        note("performance level", ctx("set auto", h.set_power_force_performance_level(PerformanceLevel::Auto)));
    }
    if let Some(hw) = g.hwmon() {
        if let Ok(def) = hw.get_power_cap_default() {
            note("power cap", ctx("set default", hw.set_power_cap(def)));
        }
    }
    let _ = h.reset_fan_curve();
    note("fan", restore_fan_auto(g));
    log
}

// ───────────────────────────── tests ─────────────────────────────

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    const RDNA_OD: &str = "OD_SCLK:\n0: 500Mhz\n1: 2500Mhz\nOD_MCLK:\n1: 1000Mhz\nOD_VDDGFX_OFFSET:\n0mV\nOD_RANGE:\nSCLK:     500Mhz       2800Mhz\nMCLK:     674Mhz       1075Mhz\nVDDGFX_OFFSET: -200mV         0mV\n";
    pub(crate) const BDF: &str = "0000:03:00.0";

    /// Builds a fake sysfs tree resembling an RDNA 2 card.
    pub(crate) fn fake_gpu(dir: &Path) -> Gpu {
        let dev = dir.join("bus/pci/devices").join(BDF);
        let hw = dev.join("hwmon/hwmon3");
        fs::create_dir_all(&hw).unwrap();
        let w = |p: PathBuf, c: &str| fs::write(p, c).unwrap();
        w(dev.join("uevent"), "DRIVER=amdgpu\nPCI_ID=1002:73BF\nPCI_SLOT_NAME=0000:03:00.0\n");
        w(dev.join("power_dpm_force_performance_level"), "auto\n");
        w(dev.join("pp_od_clk_voltage"), RDNA_OD);
        w(dev.join("pp_dpm_sclk"), "0: 500Mhz\n1: 1500Mhz *\n2: 2500Mhz\n");
        w(dev.join("pp_dpm_mclk"), "0: 96Mhz\n1: 1000Mhz *\n");
        w(hw.join("name"), "amdgpu\n");
        w(hw.join("temp1_input"), "52000\n");
        w(hw.join("temp1_label"), "edge\n");
        w(hw.join("temp1_crit"), "100000\n");
        w(hw.join("temp2_input"), "60000\n");
        w(hw.join("temp2_label"), "junction\n");
        w(hw.join("temp2_crit"), "110000\n");
        w(hw.join("pwm1"), "100\n");
        w(hw.join("pwm1_enable"), "2\n");
        w(hw.join("pwm1_min"), "0\n");
        w(hw.join("pwm1_max"), "255\n");
        w(hw.join("fan1_input"), "1200\n");
        w(hw.join("power1_cap"), "200000000\n");
        w(hw.join("power1_cap_max"), "250000000\n");
        w(hw.join("power1_cap_min"), "100000000\n");
        w(hw.join("power1_cap_default"), "200000000\n");
        Gpu::open_at(dir, BDF).unwrap()
    }

    fn read(g: &Gpu, rel: &str) -> String {
        fs::read_to_string(g.path.join(rel)).unwrap().trim().to_string()
    }

    #[test]
    fn simple_profile_list_of_an_apu() {
        let text = " 1 3D_FULL_SCREEN \n 3          VIDEO \n 4             VR \n 5        COMPUTE \n 6         CUSTOM *\n";
        let p = parse_simple_profiles(text);
        assert_eq!(p.iter().map(|x| (x.index, x.name.as_str())).collect::<Vec<_>>(),
            vec![(1, "3D_FULL_SCREEN"), (3, "VIDEO"), (4, "VR"), (5, "COMPUTE"), (6, "CUSTOM")]);
        assert!(p[4].active && !p[0].active);
        assert!(parse_simple_profiles("NUM MODE_NAME BUSY_SET_POINT\n").is_empty());
    }

    #[test]
    fn bdf_validation() {
        assert!(is_valid_bdf("0000:04:00.0"));
        assert!(is_valid_bdf("000a:ff:1f.7"));
        for bad in ["", "0000:04:00.8", "../../etc", "0000:04:00.0/../x", "0000:04:00", "zzzz:04:00.0"] {
            assert!(!is_valid_bdf(bad), "{bad}");
        }
    }

    #[test]
    fn rejects_non_amdgpu_devices() {
        let d = tempfile::tempdir().unwrap();
        let g = fake_gpu(d.path());
        fs::write(g.path.join("uevent"), "DRIVER=nouveau\n").unwrap();
        assert!(Gpu::open_at(d.path(), BDF).is_err());
    }

    #[test]
    fn probe_reads_everything() {
        let d = tempfile::tempdir().unwrap();
        let g = fake_gpu(d.path());
        let p = probe(&g);
        assert_eq!(p.performance_level.as_deref(), Some("auto"));
        let cap = p.power_cap.unwrap();
        assert_eq!((cap.min, cap.max, cap.default), (100.0, 250.0, 200.0));
        assert!(p.fan.controllable);
        assert_eq!(p.fan.pwm, Some(100));
        assert_eq!(p.fan.rpm, Some(1200));
        assert_eq!(p.dpm_core.len(), 3);
        assert!(p.dpm_core[1].active);
        let od = p.od.unwrap();
        assert_eq!(od.kind, "rdna");
        assert_eq!(od.sclk_max.current, Some(2500));
        assert_eq!(od.sclk_max.max, Some(2800));
        assert_eq!(od.voltage_offset.min, Some(-200));
    }

    #[test]
    fn validation_catches_bad_input() {
        let d = tempfile::tempdir().unwrap();
        let p = probe(&fake_gpu(d.path()));
        let ok = |s: Settings| validate(&p, &s);
        assert!(ok(Settings { power_cap_w: Some(220.0), ..Default::default() }).is_ok());
        assert!(ok(Settings { power_cap_w: Some(300.0), ..Default::default() }).is_err());
        assert!(ok(Settings { power_cap_w: Some(f64::NAN), ..Default::default() }).is_err());
        assert!(ok(Settings { dpm_core: Some(vec![]), ..Default::default() }).is_err());
        assert!(ok(Settings { dpm_core: Some(vec![7]), ..Default::default() }).is_err());
        assert!(ok(Settings { dpm_core: Some(vec![0, 2]), ..Default::default() }).is_ok());
        let od = |o: OdSettings| Settings { od: Some(o), ..Default::default() };
        ok(od(OdSettings { sclk_max: Some(2700), ..Default::default() })).unwrap();
        assert!(ok(od(OdSettings { sclk_max: Some(3500), ..Default::default() })).is_err(), "above range");
        assert!(ok(od(OdSettings { voltage_offset: Some(-300), ..Default::default() })).is_err());
        assert!(ok(od(OdSettings { sclk_min: Some(2700), sclk_max: Some(2000), ..Default::default() })).is_err());
        let fan = |f: FanSettings| Settings { fan: Some(f), ..Default::default() };
        assert!(ok(fan(FanSettings { mode: FanMode::Static, static_percent: 120.0, ..Default::default() })).is_err());
        assert!(ok(fan(FanSettings { mode: FanMode::Static, static_percent: 60.0, ..Default::default() })).is_ok());
        assert!(ok(fan(FanSettings { mode: FanMode::Curve, hardware_curve: true, ..Default::default() })).is_err(), "no firmware curve");
        assert!(ok(fan(FanSettings { mode: FanMode::Curve, ..Default::default() })).is_ok());
    }

    #[test]
    fn validation_blocks_overclocking_when_kernel_disables_it() {
        let d = tempfile::tempdir().unwrap();
        let g = fake_gpu(d.path());
        let param = d.path().join("module/amdgpu/parameters");
        fs::create_dir_all(&param).unwrap();
        fs::write(param.join("ppfeaturemask"), "0xfff7bfff\n").unwrap(); // overdrive bit (0x4000) cleared
        let p = probe(&g);
        assert_eq!(p.od_kernel_enabled, Some(false));
        fs::write(param.join("ppfeaturemask"), "0xffffffff\n").unwrap();
        assert_eq!(probe(&g).od_kernel_enabled, Some(true));
        let s = Settings { od: Some(OdSettings { sclk_max: Some(2600), ..Default::default() }), ..Default::default() };
        let err = validate(&p, &s).unwrap_err();
        assert!(err.contains("ppfeaturemask"), "{err}");
    }

    #[test]
    fn unsupported_hardware_is_reported_not_panicked() {
        // an APU-like tree: no fan, no power cap, no overdrive
        let d = tempfile::tempdir().unwrap();
        let g = fake_gpu(d.path());
        for f in ["pwm1", "pwm1_enable", "power1_cap", "power1_cap_max"] {
            fs::remove_file(g.path.join("hwmon/hwmon3").join(f)).unwrap();
        }
        fs::remove_file(g.path.join("pp_od_clk_voltage")).unwrap();
        let p = probe(&g);
        assert!(!p.fan.controllable && p.power_cap.is_none() && p.od.is_none());
        let fan = Settings { fan: Some(FanSettings { mode: FanMode::Static, ..Default::default() }), ..Default::default() };
        assert!(validate(&p, &fan).unwrap_err().contains("no controllable fan"));
        let od = Settings { od: Some(OdSettings { sclk_max: Some(1), ..Default::default() }), ..Default::default() };
        assert!(validate(&p, &od).is_err());
    }

    #[test]
    fn od_commands_for_rdna() {
        let mut table: ClocksTableGen = RDNA_OD.parse().unwrap();
        let old = table.clone();
        let od = OdSettings { sclk_max: Some(2600), mclk_max: Some(1050), voltage_offset: Some(-40), ..Default::default() };
        modify_table(&mut table, &od).unwrap();
        let cmds = table.get_commands(&old).unwrap();
        assert!(cmds.contains(&"s 1 2600".to_string()), "{cmds:?}");
        assert!(cmds.contains(&"m 1 1050".to_string()), "{cmds:?}");
        assert!(cmds.contains(&"vo -40".to_string()), "{cmds:?}");
        assert!(cmds.contains(&"s 0 500".to_string()), "unchanged minimum is re-written as is: {cmds:?}");
    }

    #[test]
    fn od_out_of_range_is_rejected_by_the_table() {
        let mut table: ClocksTableGen = RDNA_OD.parse().unwrap();
        let od = OdSettings { sclk_max: Some(9000), ..Default::default() };
        assert!(modify_table(&mut table, &od).is_err());
    }

    #[test]
    fn apply_static_fan_writes_manual_mode_and_pwm() {
        let d = tempfile::tempdir().unwrap();
        let g = fake_gpu(d.path());
        let s = Settings {
            fan: Some(FanSettings { mode: FanMode::Static, static_percent: 50.0, ..Default::default() }),
            ..Default::default()
        };
        validate(&probe(&g), &s).unwrap();
        let out = apply(&g, &s).unwrap();
        assert_eq!(read(&g, "hwmon/hwmon3/pwm1_enable"), "1");
        assert_eq!(read(&g, "hwmon/hwmon3/pwm1"), "128");
        assert_eq!(out.managed, Some(Managed::Static(50.0)));
    }

    #[test]
    fn apply_software_curve_sets_initial_speed_from_temperature() {
        let d = tempfile::tempdir().unwrap();
        let g = fake_gpu(d.path());
        let curve = vec![CurvePoint { temp: 40, percent: 20.0 }, CurvePoint { temp: 80, percent: 100.0 }];
        let s = Settings {
            fan: Some(FanSettings { mode: FanMode::Curve, curve: curve.clone(), ..Default::default() }),
            ..Default::default()
        };
        validate(&probe(&g), &s).unwrap();
        let out = apply(&g, &s).unwrap();
        // junction is 60 C -> 60% -> pwm 153
        assert_eq!(read(&g, "hwmon/hwmon3/pwm1"), "153");
        assert_eq!(out.managed, Some(Managed::Curve(curve)));
    }

    #[test]
    fn apply_auto_fan_restores_kernel_control() {
        let d = tempfile::tempdir().unwrap();
        let g = fake_gpu(d.path());
        fs::write(g.path.join("hwmon/hwmon3/pwm1_enable"), "1\n").unwrap();
        let s = Settings { fan: Some(FanSettings::default()), ..Default::default() };
        let out = apply(&g, &s).unwrap();
        assert_eq!(read(&g, "hwmon/hwmon3/pwm1_enable"), "2");
        assert!(out.stop_managed);
    }

    #[test]
    fn apply_power_and_performance() {
        let d = tempfile::tempdir().unwrap();
        let g = fake_gpu(d.path());
        let s = Settings {
            power_cap_w: Some(225.5),
            performance_level: Some(PerformanceLevel::Manual),
            dpm_core: Some(vec![1, 2]),
            ..Default::default()
        };
        validate(&probe(&g), &s).unwrap();
        apply(&g, &s).unwrap();
        assert_eq!(read(&g, "hwmon/hwmon3/power1_cap"), "225500000");
        assert_eq!(read(&g, "power_dpm_force_performance_level"), "manual");
        assert_eq!(read(&g, "pp_dpm_sclk"), "1 2");
    }

    #[test]
    fn dpm_levels_force_the_manual_level() {
        let d = tempfile::tempdir().unwrap();
        let g = fake_gpu(d.path());
        let s = Settings { dpm_core: Some(vec![0]), ..Default::default() };
        apply(&g, &s).unwrap();
        assert_eq!(read(&g, "power_dpm_force_performance_level"), "manual");
    }

    #[test]
    fn dpm_levels_with_a_non_manual_level_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let g = fake_gpu(d.path());
        let s = Settings { dpm_core: Some(vec![0]), performance_level: Some(PerformanceLevel::High), ..Default::default() };
        assert!(apply(&g, &s).is_err());
    }

    #[test]
    fn reset_restores_defaults() {
        let d = tempfile::tempdir().unwrap();
        let g = fake_gpu(d.path());
        fs::write(g.path.join("hwmon/hwmon3/pwm1_enable"), "1\n").unwrap();
        fs::write(g.path.join("hwmon/hwmon3/power1_cap"), "120000000\n").unwrap();
        let log = reset(&g);
        assert_eq!(read(&g, "hwmon/hwmon3/pwm1_enable"), "2");
        assert_eq!(read(&g, "hwmon/hwmon3/power1_cap"), "200000000");
        assert_eq!(read(&g, "power_dpm_force_performance_level"), "auto");
        assert!(log.iter().any(|l| l.starts_with("fan")), "{log:?}");
    }
}
