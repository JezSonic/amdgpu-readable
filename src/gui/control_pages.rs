//! The "Fan control", "Power & performance" and "Overclocking" pages.
//! The pages only *read* the hardware (sysfs is world-readable); every change is sent to the
//! control daemon, which validates and applies it.

use super::{Palette, card, tone_label};
use crate::control::fan;
use crate::control::gpu::{self, Lim, Probe};
use crate::control::proto::{Request, Response};
use crate::control::settings::{CurvePoint, FanMode, FanSettings, OdSettings, Settings, default_curve};
use crate::control::client;
use crate::model::Tone;
use amdgpu_sysfs::gpu_handle::PerformanceLevel;
use eframe::egui::{self, RichText};
use egui_plot::{Line, Plot, PlotPoints, Points, VLine};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ControlPage {
    Fan,
    Power,
    Overclock,
}

impl ControlPage {
    pub const ALL: [(ControlPage, &'static str, &'static str); 3] = [
        (ControlPage::Fan, "fan", "Fan control"),
        (ControlPage::Power, "power", "Power & performance"),
        (ControlPage::Overclock, "oc", "Overclocking"),
    ];

    pub fn from_id(id: &str) -> Option<ControlPage> {
        Self::ALL.iter().find(|(_, i, _)| *i == id).map(|(p, _, _)| *p)
    }
}

type Reply = Receiver<Result<Response, String>>;

enum Daemon {
    Unknown,
    Connected(String),
    Unavailable(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OdField {
    SclkMin,
    SclkMax,
    MclkMin,
    MclkMax,
    VoltageOffset,
    SclkOffset,
    VoltageMax,
    VoltageMin,
}

struct OdRow {
    field: OdField,
    label: &'static str,
    unit: &'static str,
    value: i32,
    initial: i32,
    min: i32,
    max: i32,
}

pub struct ControlUi {
    bdf: String,
    probe: Option<Probe>,
    probed_at: Option<Instant>,
    daemon: Daemon,
    ping: Option<Reply>,
    op: Option<Reply>,
    status: Option<Reply>,
    /// What the daemon has saved / is managing (it knows things the hardware cannot tell us).
    saved_fan: Option<FanSettings>,
    fan_manager: String,
    fan_fallback: Option<String>,
    loaded: bool,
    persist: bool,
    result: Option<(String, Tone, Vec<String>)>,
    // fan
    fan: FanSettings,
    // power
    perf: PerformanceLevel,
    profile: Option<u16>,
    dpm_core: Vec<(u8, bool)>,
    dpm_memory: Vec<(u8, bool)>,
    dpm_touched: bool,
    cap: f64,
    // overclocking
    od: Vec<OdRow>,
    acknowledged: bool,
}

impl Default for ControlUi {
    fn default() -> Self {
        Self {
            bdf: String::new(),
            probe: None,
            probed_at: None,
            daemon: Daemon::Unknown,
            ping: None,
            op: None,
            status: None,
            saved_fan: None,
            fan_manager: String::new(),
            fan_fallback: None,
            loaded: false,
            persist: true,
            result: None,
            fan: FanSettings::default(),
            perf: PerformanceLevel::Auto,
            profile: None,
            dpm_core: Vec::new(),
            dpm_memory: Vec::new(),
            dpm_touched: false,
            cap: 0.0,
            od: Vec::new(),
            acknowledged: false,
        }
    }
}

fn spawn(ctx: &egui::Context, req: Request) -> Reply {
    let (tx, rx) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(client::request(&req));
        ctx.request_repaint();
    });
    rx
}

impl ControlUi {
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.ping {
            match rx.try_recv() {
                Ok(Ok(r)) if r.ok => {
                    let v = r.data.as_ref().and_then(|d| d["version"].as_str()).unwrap_or("?").to_string();
                    self.daemon = Daemon::Connected(v);
                    self.ping = None;
                    self.status = Some(spawn(ctx, Request::Status { device: self.bdf.clone() }));
                }
                Ok(Ok(r)) => {
                    self.daemon = Daemon::Unavailable(r.error.unwrap_or_else(|| "the daemon refused the request".into()));
                    self.ping = None;
                }
                Ok(Err(e)) => {
                    self.daemon = Daemon::Unavailable(e);
                    self.ping = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.ping = None,
            }
        }
        if let Some(rx) = &self.op {
            match rx.try_recv() {
                Ok(Ok(r)) if r.ok => {
                    self.result = Some(("Done".into(), Tone::Ok, r.log));
                    self.loaded = false; // re-read the values from the hardware
                    self.op = None;
                    self.status = Some(spawn(ctx, Request::Status { device: self.bdf.clone() }));
                }
                Ok(Ok(r)) => {
                    self.result = Some((r.error.unwrap_or_else(|| "failed".into()), Tone::Bad, r.log));
                    self.op = None;
                }
                Ok(Err(e)) => {
                    self.result = Some((e, Tone::Bad, Vec::new()));
                    self.op = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.op = None,
            }
        }
        if let Some(rx) = &self.status {
            match rx.try_recv() {
                Ok(Ok(r)) if r.ok => {
                    if let Some(d) = &r.data {
                        self.saved_fan = d["saved"]["fan"].as_object().and_then(|_| serde_json::from_value(d["saved"]["fan"].clone()).ok());
                        self.fan_manager = d["fan_manager"].as_str().unwrap_or("").to_string();
                        self.fan_fallback = d["fan_fallback"].as_str().map(str::to_string);
                        self.loaded = false; // the saved fan settings may change what the editor shows
                    }
                    self.status = None;
                }
                Ok(_) => self.status = None,
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.status = None,
            }
        }
        if matches!(self.daemon, Daemon::Unknown) && self.ping.is_none() {
            self.ping = Some(spawn(ctx, Request::Ping));
        }
    }

    fn refresh_probe(&mut self) {
        if self.probed_at.is_some_and(|t| t.elapsed() < Duration::from_millis(900)) {
            return;
        }
        self.probed_at = Some(Instant::now());
        self.probe = gpu::Gpu::open(&self.bdf).ok().map(|g| gpu::probe(&g));
    }

    /// Copies the hardware values into the edit fields (once, and again after a change).
    fn load_from_hardware(&mut self) {
        let Some(p) = &self.probe else { return };
        self.loaded = true;

        let fp = &p.fan;
        self.fan = FanSettings::default();
        self.fan.zero_rpm = fp.zero_rpm;
        match fp.control.as_deref() {
            Some("manual") => {
                self.fan.mode = FanMode::Static;
                self.fan.static_percent = fp.pwm.map(fan::pwm_to_percent).unwrap_or(50.0).round();
            }
            _ => self.fan.mode = FanMode::Auto,
        }
        if let Some(hw) = &fp.hw_curve {
            // firmware curve points become the starting point of the editor
            self.fan.curve = hw.points.iter().map(|&(temp, pct)| CurvePoint { temp, percent: pct as f32 }).collect();
            if !fp.controllable {
                self.fan.hardware_curve = true;
            }
        }

        // A software curve / fixed speed kept by the daemon cannot be read back from the hardware.
        if matches!(self.fan_manager.as_str(), "curve" | "static") {
            if let Some(saved) = &self.saved_fan {
                self.fan = saved.clone();
            }
        }

        self.perf = p.performance_level.as_deref().and_then(|s| s.parse().ok()).unwrap_or(PerformanceLevel::Auto);
        self.profile = None;
        self.dpm_core = p.dpm_core.iter().map(|l| (l.index, true)).collect();
        self.dpm_memory = p.dpm_memory.iter().map(|l| (l.index, true)).collect();
        self.dpm_touched = false;
        self.cap = p.power_cap.as_ref().map(|c| c.current).unwrap_or(0.0);

        self.od.clear();
        if let Some(od) = &p.od {
            let mut add = |field, label, unit, l: &Lim| {
                if let (Some(cur), Some(min), Some(max)) = (l.current, l.min, l.max) {
                    if min < max {
                        self.od.push(OdRow { field, label, unit, value: cur, initial: cur, min, max });
                    }
                }
            };
            add(OdField::SclkMin, "Minimum core clock", "MHz", &od.sclk_min);
            add(OdField::SclkMax, "Maximum core clock", "MHz", &od.sclk_max);
            add(OdField::MclkMin, "Minimum memory clock", "MHz", &od.mclk_min);
            add(OdField::MclkMax, "Maximum memory clock", "MHz", &od.mclk_max);
            add(OdField::SclkOffset, "Core clock offset", "MHz", &od.sclk_offset);
            add(OdField::VoltageOffset, "Voltage offset", "mV", &od.voltage_offset);
            add(OdField::VoltageMax, "Maximum voltage", "mV", &od.voltage_max);
            add(OdField::VoltageMin, "Minimum voltage", "mV", &od.voltage_min);
        }
    }

    fn send(&mut self, ctx: &egui::Context, settings: Settings) {
        self.result = None;
        self.op = Some(spawn(ctx, Request::Apply { device: self.bdf.clone(), settings, persist: self.persist }));
    }

    fn send_reset(&mut self, ctx: &egui::Context) {
        self.result = None;
        self.op = Some(spawn(ctx, Request::Reset { device: self.bdf.clone() }));
    }

    fn connected(&self) -> bool {
        matches!(self.daemon, Daemon::Connected(_))
    }

    fn busy(&self) -> bool {
        self.op.is_some()
    }
}

/// Entry point called by the GUI for the three control pages.
pub fn show(ui: &mut egui::Ui, p: &Palette, st: &mut ControlUi, page: ControlPage, bdf: &str) {
    let ctx = ui.ctx().clone();
    if st.bdf != bdf {
        *st = ControlUi { bdf: bdf.to_string(), ..Default::default() };
    }
    st.poll(&ctx);
    st.refresh_probe();
    if !st.loaded {
        st.load_from_hardware();
    }
    ctx.request_repaint_after(Duration::from_secs(1));

    let title = ControlPage::ALL.iter().find(|(pg, _, _)| *pg == page).map(|(_, _, t)| *t).unwrap_or("");
    ui.heading(title);
    ui.add_space(4.0);
    daemon_banner(ui, p, st, &ctx);
    ui.add_space(8.0);

    let Some(probe) = st.probe.clone() else {
        ui.label(RichText::new("Cannot read the GPU.").color(p.bad));
        return;
    };
    match page {
        ControlPage::Fan => fan_page(ui, p, st, &probe, &ctx),
        ControlPage::Power => power_page(ui, p, st, &probe, &ctx),
        ControlPage::Overclock => overclock_page(ui, p, st, &probe, &ctx),
    }
}

fn daemon_banner(ui: &mut egui::Ui, p: &Palette, st: &mut ControlUi, ctx: &egui::Context) {
    match &st.daemon {
        Daemon::Connected(v) => {
            ui.label(RichText::new(format!("Control daemon connected (version {v}). Changes are applied by the daemon.")).color(p.ok).small());
        }
        Daemon::Unknown => {
            ui.label(RichText::new("Checking the control daemon…").color(p.dim).small());
        }
        Daemon::Unavailable(e) => {
            let e = e.clone();
            card(ui, p, |ui| {
                tone_label(ui, p, "Changes are disabled: the control daemon is not available.", Tone::Warn);
                ui.label(RichText::new(&e).color(p.dim));
                ui.add_space(4.0);
                ui.label(RichText::new("Fan control, power limits and overclocking need a small root service (as in LACT). On NixOS enable it with:").color(p.dim).small());
                ui.label(RichText::new("programs.amdgpu-readable.control.enable = true;\nprograms.amdgpu-readable.users = [ \"<your-user>\" ];").monospace().small());
                ui.label(RichText::new("Everything below is still shown read-only.").color(p.dim).small());
                if ui.button("Check again").clicked() {
                    st.daemon = Daemon::Unknown;
                    st.ping = Some(spawn(ctx, Request::Ping));
                }
            });
        }
    }
}

fn result_line(ui: &mut egui::Ui, p: &Palette, st: &ControlUi) {
    if st.busy() {
        ui.label(RichText::new("Applying…").color(p.dim));
    }
    if let Some((msg, tone, log)) = &st.result {
        tone_label(ui, p, msg, *tone);
        for l in log {
            ui.label(RichText::new(format!("  {l}")).color(p.dim).small());
        }
    }
}

fn bar(ui: &mut egui::Ui, p: &Palette, pct: f32, width: f32, text: String) {
    ui.horizontal(|ui| {
        super::gauge(ui, p, pct, width, 14.0);
        ui.label(text);
    });
}

// ───────────────────────────── fan ─────────────────────────────

fn fan_page(ui: &mut egui::Ui, p: &Palette, st: &mut ControlUi, probe: &Probe, ctx: &egui::Context) {
    let fp = &probe.fan;
    card(ui, p, |ui| {
        ui.label(RichText::new("Current state").strong().size(15.0));
        egui::Grid::new("fan-state").num_columns(2).spacing([28.0, 7.0]).show(ui, |ui| {
            ui.label(RichText::new("Control mode").color(p.dim));
            ui.label(fp.control.clone().unwrap_or_else(|| "not available".into()));
            ui.end_row();
            if let Some(pwm) = fp.pwm {
                ui.label(RichText::new("Speed").color(p.dim));
                bar(ui, p, fan::pwm_to_percent(pwm), 180.0, format!("{:.0}%", fan::pwm_to_percent(pwm)));
                ui.end_row();
            }
            if let Some(rpm) = fp.rpm {
                ui.label(RichText::new("Fan").color(p.dim));
                match fp.rpm_max.filter(|m| *m > 0) {
                    Some(max) => bar(ui, p, rpm as f32 * 100.0 / max as f32, 180.0, format!("{rpm} RPM")),
                    None => {
                        ui.label(format!("{rpm} RPM"));
                    }
                }
                ui.end_row();
            }
            for t in &fp.temps {
                let Some(cur) = t.current else { continue };
                ui.label(RichText::new(format!("Temperature ({})", t.label)).color(p.dim));
                let scale = t.crit.filter(|c| *c > 0.0).unwrap_or(100.0);
                bar(ui, p, cur * 100.0 / scale, 180.0, format!("{cur:.0} °C"));
                ui.end_row();
            }
        });
    });
    ui.add_space(8.0);

    if let Some(reason) = &st.fan_fallback {
        card(ui, p, |ui| {
            tone_label(ui, p, &format!("Manual fan control was stopped and the fan was handed back to the firmware: {reason}."), Tone::Warn);
            ui.label(RichText::new("Apply your fan settings again once the cause is fixed.").color(p.dim).small());
        });
        ui.add_space(8.0);
    }

    if !fp.controllable && fp.hw_curve.is_none() {
        card(ui, p, |ui| {
            ui.label(RichText::new("No controllable fan").strong().size(15.0));
            ui.label(RichText::new(
                "This GPU does not expose fan control. Integrated GPUs (APUs) and some laptop or \
                 workstation cards are cooled by fans the kernel does not let the GPU driver steer.",
            ).color(p.dim));
        });
        return;
    }

    let enabled = st.connected() && !st.busy();
    let hw_available = fp.hw_curve.is_some();
    card(ui, p, |ui| {
        ui.label(RichText::new("Fan control").strong().size(15.0));
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut st.fan.mode, FanMode::Auto, "Automatic");
                ui.radio_value(&mut st.fan.mode, FanMode::Static, "Fixed speed");
                ui.radio_value(&mut st.fan.mode, FanMode::Curve, "Curve");
            });
            ui.add_space(4.0);
            match st.fan.mode {
                FanMode::Auto => {
                    ui.label(RichText::new("The kernel/firmware decides. This is the safe default.").color(p.dim));
                }
                FanMode::Static => {
                    ui.add(egui::Slider::new(&mut st.fan.static_percent, 0.0..=100.0).suffix("%").text("speed"));
                    if st.fan.static_percent < 20.0 {
                        tone_label(ui, p, "A very low fixed speed can let the GPU overheat. The daemon hands the fan back to the firmware at the emergency temperature.", Tone::Warn);
                    }
                }
                FanMode::Curve => curve_editor(ui, p, st, probe, hw_available),
            }
            if probe.fan.zero_rpm.is_some() {
                ui.add_space(4.0);
                let mut z = st.fan.zero_rpm.unwrap_or(false);
                if ui.checkbox(&mut z, "Zero RPM mode (the fan stops at low temperatures)").changed() {
                    st.fan.zero_rpm = Some(z);
                }
            }
        });
    });
    ui.add_space(8.0);

    let mode_ok = match st.fan.mode {
        FanMode::Curve => fan::validate_curve(&st.fan.curve).is_ok(),
        FanMode::Static => st.fan.static_percent.is_finite(),
        FanMode::Auto => true,
    };
    card(ui, p, |ui| {
        ui.add_enabled_ui(enabled, |ui| {
            ui.checkbox(&mut st.persist, "Keep these settings after a reboot");
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(enabled && mode_ok, egui::Button::new("Apply")).clicked() {
                st.send(ctx, Settings { fan: Some(st.fan.clone()), ..Default::default() });
            }
            if ui.add_enabled(enabled, egui::Button::new("Restore defaults"))
                .on_hover_text("Automatic fan, stock clocks, default power limit. Also forgets saved settings.")
                .clicked()
            {
                st.send_reset(ctx);
            }
        });
        result_line(ui, p, st);
    });
}

fn curve_editor(ui: &mut egui::Ui, p: &Palette, st: &mut ControlUi, probe: &Probe, hw_available: bool) {
    if hw_available {
        let before = st.fan.hardware_curve;
        ui.horizontal(|ui| {
            ui.radio_value(&mut st.fan.hardware_curve, false, "Software curve (the daemon adjusts the fan)");
            ui.radio_value(&mut st.fan.hardware_curve, true, "Firmware curve (stored in the GPU)");
        });
        if st.fan.hardware_curve && !before {
            if let Some(hw) = &probe.fan.hw_curve {
                st.fan.curve = hw.points.iter().map(|&(temp, pct)| CurvePoint { temp, percent: pct as f32 }).collect();
            }
        }
    } else {
        st.fan.hardware_curve = false;
    }
    let hw = st.fan.hardware_curve;
    let (tmin, tmax) = probe.fan.hw_curve.as_ref().filter(|_| hw).map(|c| c.temp_range).unwrap_or((0, 110));
    let (smin, smax) = probe.fan.hw_curve.as_ref().filter(|_| hw).map(|c| (c.speed_range.0 as f32, c.speed_range.1 as f32)).unwrap_or((0.0, 100.0));

    ui.add_space(4.0);
    let mut remove: Option<usize> = None;
    egui::Grid::new("curve-points").num_columns(4).spacing([18.0, 6.0]).show(ui, |ui| {
        for h in ["#", "Temperature", "Speed", ""] {
            ui.label(RichText::new(h).small().strong().color(p.dim));
        }
        ui.end_row();
        let count = st.fan.curve.len();
        for (i, pt) in st.fan.curve.iter_mut().enumerate() {
            ui.label(format!("{}", i + 1));
            ui.add(egui::DragValue::new(&mut pt.temp).range(tmin..=tmax).suffix(" °C"));
            ui.add(egui::DragValue::new(&mut pt.percent).range(smin..=smax).speed(0.5).suffix("%").max_decimals(0));
            if !hw && count > 2 && ui.small_button("remove").clicked() {
                remove = Some(i);
            }
            ui.end_row();
        }
    });
    if let Some(i) = remove {
        st.fan.curve.remove(i);
    }
    ui.horizontal(|ui| {
        if !hw {
            if ui.button("Add point").clicked() {
                let last = st.fan.curve.last().copied().unwrap_or(CurvePoint { temp: 60, percent: 50.0 });
                st.fan.curve.push(CurvePoint { temp: (last.temp + 5).min(tmax), percent: (last.percent + 5.0).min(100.0) });
            }
            if ui.button("Default curve").clicked() {
                st.fan.curve = default_curve();
            }
        }
    });
    match fan::validate_curve(&st.fan.curve) {
        Ok(()) => {}
        Err(e) => tone_label(ui, p, &format!("Curve rejected: {e}"), Tone::Bad),
    }

    // preview
    let now_temp = probe.fan.temps.iter().filter_map(|t| t.current).reduce(f32::max);
    let pts: Vec<[f64; 2]> = st.fan.curve.iter().map(|c| [c.temp as f64, c.percent as f64]).collect();
    Plot::new("fan-curve-preview")
        .height(190.0)
        .allow_zoom(false)
        .allow_drag(false)
        .allow_scroll(false)
        .include_x(20.0)
        .include_x(100.0)
        .include_y(0.0)
        .include_y(100.0)
        .x_axis_label("temperature (°C)")
        .y_axis_label("fan speed (%)")
        .show(ui, |pui| {
            pui.line(Line::new("curve", PlotPoints::from(pts.clone())).color(p.gauge).width(2.0));
            pui.points(Points::new("points", PlotPoints::from(pts)).radius(5.0).color(p.gauge));
            if let Some(t) = now_temp {
                pui.vline(VLine::new("now", t as f64).color(p.warn));
            }
        });
}

// ───────────────────────────── power & performance ─────────────────────────────

const LEVELS: [(PerformanceLevel, &str); 8] = [
    (PerformanceLevel::Auto, "Automatic"),
    (PerformanceLevel::Low, "Lowest clocks"),
    (PerformanceLevel::High, "Highest clocks"),
    (PerformanceLevel::Manual, "Manual (allows profiles and DPM levels)"),
    (PerformanceLevel::ProfileStandard, "Profile: standard"),
    (PerformanceLevel::ProfileMinSclk, "Profile: minimum core clock"),
    (PerformanceLevel::ProfileMinMclk, "Profile: minimum memory clock"),
    (PerformanceLevel::ProfilePeak, "Profile: peak (fixed clocks, best for profiling)"),
];

fn power_page(ui: &mut egui::Ui, p: &Palette, st: &mut ControlUi, probe: &Probe, ctx: &egui::Context) {
    let enabled = st.connected() && !st.busy();
    let current = probe.performance_level.clone().unwrap_or_else(|| "unknown".into());

    card(ui, p, |ui| {
        ui.label(RichText::new("Performance level").strong().size(15.0));
        ui.label(RichText::new(format!("Current: {current}")).color(p.dim));
        ui.add_enabled_ui(enabled, |ui| {
            let selected = LEVELS.iter().find(|(l, _)| *l == st.perf).map(|(_, n)| *n).unwrap_or("?");
            egui::ComboBox::from_id_salt("perf-level").selected_text(selected).width(360.0).show_ui(ui, |ui| {
                for (l, name) in LEVELS {
                    ui.selectable_value(&mut st.perf, l, name);
                }
            });
        });
    });
    ui.add_space(8.0);

    let manual = st.perf == PerformanceLevel::Manual;
    card(ui, p, |ui| {
        ui.label(RichText::new("Power profile and DPM levels").strong().size(15.0));
        if !manual {
            ui.label(RichText::new("Choose the Manual performance level above to change these.").color(p.dim));
        }
        ui.add_enabled_ui(enabled && manual, |ui| {
            if probe.power_profiles.is_empty() {
                ui.label(RichText::new("This GPU has no selectable power profiles.").color(p.dim));
            } else {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Power profile").color(p.dim));
                    let sel = st
                        .profile
                        .and_then(|i| probe.power_profiles.iter().find(|m| m.index == i))
                        .map(|m| m.name.clone())
                        .unwrap_or_else(|| "(unchanged)".into());
                    egui::ComboBox::from_id_salt("power-profile").selected_text(sel).show_ui(ui, |ui| {
                        ui.selectable_value(&mut st.profile, None, "(unchanged)");
                        for m in &probe.power_profiles {
                            ui.selectable_value(&mut st.profile, Some(m.index), &m.name);
                        }
                    });
                });
            }
            ui.add_space(6.0);
            ui.label(RichText::new("Allowed DPM levels (the GPU only uses the ticked ones)").color(p.dim).small());
            let mut touched = false;
            for (title, levels, info) in [
                ("Core clock", &mut st.dpm_core, &probe.dpm_core),
                ("Memory clock", &mut st.dpm_memory, &probe.dpm_memory),
            ] {
                if levels.is_empty() {
                    continue;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(title).color(p.dim));
                    for (idx, on) in levels.iter_mut() {
                        let mhz = info.iter().find(|l| l.index == *idx).map(|l| l.mhz).unwrap_or(0);
                        if ui.checkbox(on, format!("{mhz} MHz")).changed() {
                            touched = true;
                        }
                    }
                });
            }
            if touched {
                st.dpm_touched = true;
            }
        });
    });
    ui.add_space(8.0);

    card(ui, p, |ui| {
        ui.label(RichText::new("Power limit").strong().size(15.0));
        match &probe.power_cap {
            None => {
                ui.label(RichText::new("This GPU does not expose a configurable power limit.").color(p.dim));
            }
            Some(c) => {
                ui.label(RichText::new(format!("Current {:.0} W, default {:.0} W, allowed {:.0}-{:.0} W", c.current, c.default, c.min, c.max)).color(p.dim));
                ui.add_enabled_ui(enabled, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(egui::Slider::new(&mut st.cap, c.min..=c.max).suffix(" W"));
                        if ui.button("Default").clicked() {
                            st.cap = c.default;
                        }
                    });
                });
            }
        }
    });
    ui.add_space(8.0);

    // what would be sent
    let mut s = Settings::default();
    let level_changed = Some(st.perf.to_string()) != probe.performance_level;
    let wants_manual_things = st.profile.is_some() || st.dpm_touched;
    if level_changed || wants_manual_things {
        s.performance_level = Some(if wants_manual_things { PerformanceLevel::Manual } else { st.perf });
    }
    if manual {
        s.power_profile_mode = st.profile;
        if st.dpm_touched {
            let on = |v: &[(u8, bool)]| v.iter().filter(|(_, o)| *o).map(|(i, _)| *i).collect::<Vec<u8>>();
            s.dpm_core = Some(on(&st.dpm_core));
            s.dpm_memory = Some(on(&st.dpm_memory));
        }
    }
    if let Some(c) = &probe.power_cap {
        if (st.cap - c.current).abs() >= 0.5 {
            s.power_cap_w = Some(st.cap.round());
        }
    }
    let nothing = s.is_empty();

    card(ui, p, |ui| {
        ui.add_enabled_ui(enabled, |ui| {
            ui.checkbox(&mut st.persist, "Keep these settings after a reboot");
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(enabled && !nothing, egui::Button::new("Apply")).clicked() {
                st.send(ctx, s.clone());
            }
            if ui.add_enabled(enabled, egui::Button::new("Restore defaults")).clicked() {
                st.send_reset(ctx);
            }
        });
        if nothing && enabled {
            ui.label(RichText::new("Nothing changed.").color(p.dim).small());
        }
        result_line(ui, p, st);
    });
}

// ───────────────────────────── overclocking ─────────────────────────────

fn overclock_page(ui: &mut egui::Ui, p: &Palette, st: &mut ControlUi, probe: &Probe, ctx: &egui::Context) {
    card(ui, p, |ui| {
        tone_label(ui, p, "Overclocking can crash the system, corrupt data and may void your warranty.", Tone::Warn);
        ui.label(RichText::new("Change values in small steps, and test for stability after every change.").color(p.dim));
    });
    ui.add_space(8.0);

    if probe.od_kernel_enabled == Some(false) {
        card(ui, p, |ui| {
            tone_label(ui, p, "Overclocking is switched off in the kernel.", Tone::Bad);
            ui.label(RichText::new("The kernel parameter amdgpu.ppfeaturemask has the overdrive bit (0x4000) cleared. Enable it and reboot:").color(p.dim));
            ui.label(RichText::new("NixOS:   programs.amdgpu-readable.control.overdrive = true;\nOther:   add amdgpu.ppfeaturemask=0xffffffff to the kernel command line").monospace().small());
        });
        ui.add_space(8.0);
    }
    if probe.od.is_none() || st.od.is_empty() {
        card(ui, p, |ui| {
            ui.label(RichText::new("No overclocking controls").strong().size(15.0));
            ui.label(RichText::new(
                "This GPU does not expose adjustable clocks or voltages through pp_od_clk_voltage \
                 (common on integrated GPUs), or the driver did not report usable limits.",
            ).color(p.dim));
        });
        return;
    }

    let enabled = st.connected() && !st.busy() && probe.od_kernel_enabled != Some(false);
    card(ui, p, |ui| {
        ui.label(RichText::new("Clocks and voltage").strong().size(15.0));
        egui::Grid::new("od-rows").num_columns(3).spacing([24.0, 9.0]).show(ui, |ui| {
            for r in &mut st.od {
                ui.label(RichText::new(r.label).color(p.dim));
                ui.add_enabled(
                    enabled,
                    egui::Slider::new(&mut r.value, r.min..=r.max).suffix(format!(" {}", r.unit)).clamping(egui::SliderClamping::Always),
                );
                let changed = r.value != r.initial;
                ui.horizontal(|ui| {
                    let note = if changed { format!("was {} {}", r.initial, r.unit) } else { "unchanged".to_string() };
                    ui.label(RichText::new(note).color(if changed { p.warn } else { p.dim }).small());
                    if changed && ui.small_button("undo").clicked() {
                        r.value = r.initial;
                    }
                });
                ui.end_row();
            }
        });
    });
    ui.add_space(8.0);

    let mut od = OdSettings::default();
    for r in st.od.iter().filter(|r| r.value != r.initial) {
        let v = Some(r.value);
        match r.field {
            OdField::SclkMin => od.sclk_min = v,
            OdField::SclkMax => od.sclk_max = v,
            OdField::MclkMin => od.mclk_min = v,
            OdField::MclkMax => od.mclk_max = v,
            OdField::VoltageOffset => od.voltage_offset = v,
            OdField::SclkOffset => od.sclk_offset = v,
            OdField::VoltageMax => od.voltage_max = v,
            OdField::VoltageMin => od.voltage_min = v,
        }
    }
    let nothing = od.is_empty();

    card(ui, p, |ui| {
        ui.add_enabled_ui(enabled, |ui| {
            ui.checkbox(&mut st.acknowledged, "I understand the risks");
            ui.checkbox(&mut st.persist, "Keep these settings after a reboot");
        });
        ui.horizontal(|ui| {
            if ui.add_enabled(enabled && st.acknowledged && !nothing, egui::Button::new("Apply overclock")).clicked() {
                st.send(ctx, Settings { od: Some(od.clone()), ..Default::default() });
            }
            if ui.add_enabled(enabled, egui::Button::new("Restore stock clocks"))
                .on_hover_text("Also restores the automatic fan and default power limit, and forgets saved settings.")
                .clicked()
            {
                st.send_reset(ctx);
            }
        });
        if nothing && enabled {
            ui.label(RichText::new("Nothing changed.").color(p.dim).small());
        }
        result_line(ui, p, st);
    });
}
