//! Collectors: read everything from the card and build a display-independent [`Snapshot`].

use crate::model::{ChartSpec, Out, Snapshot, Section, Tile, Tone, Value};
use crate::{amdsmi, extra, rgp, ui};
use libamdgpu_top::{
    AMDGPU::{DpmClockRange, DpmClockType, GPU_INFO, MetricsInfo, VIDEO_CAPS::CODEC},
    PpFeatureMask,
    app::AppAmdgpuTop,
};

pub const SECTIONS: &[(&str, &str, &str)] = &[
    ("overview", "Identification", "identification and driver"),
    ("live", "Live", "activity, temperatures, power, clocks (live)"),
    ("gpu", "Architecture and compute", "architecture and compute units"),
    ("memory", "Memory", "memory: type, bandwidth, usage"),
    ("clocks", "Clocks - DPM tables", "DPM tables of all clocks"),
    ("power", "Power management", "power profiles and overdrive"),
    ("metrics", "gpu_metrics (SMU telemetry)", "gpu_metrics (SMU telemetry)"),
    ("pci", "PCI and bus", "PCI, link, power state"),
    ("caches", "Caches", "caches"),
    ("media", "Video codecs", "video codecs (decode/encode)"),
    ("ip", "IP blocks", "IP blocks (hardware IP + IP discovery)"),
    ("firmware", "Firmware", "firmware versions"),
    ("vbios", "VBIOS", "VBIOS"),
    ("displays", "Displays", "displays, EDID, connector properties"),
    ("processes", "Processes using the GPU (fdinfo)", "processes using the GPU (fdinfo)"),
    ("ras", "ECC / RAS", "ECC/RAS and pp_feature_mask"),
    ("cpu", "CPU cores (APU)", "CPU cores (APU)"),
    ("driver", "Driver", "driver state and module parameters"),
    ("amdsmi", "AMD SMI (amd-smi)", "data from amd-smi (AMD SMI)"),
    ("rgp", "Radeon GPU Profiler", "Radeon GPU Profiler"),
];

pub struct Options<'a> {
    /// Decides which sections to collect.
    pub want: &'a dyn Fn(&str) -> bool,
    /// Skip waiting-dependent data (fdinfo percentages are shown as unavailable).
    pub fast: bool,
    /// Seconds since the collector started.
    pub time: f64,
    /// Text for the header line, e.g. "snapshot".
    pub mode: String,
}

pub fn collect(app: &mut AppAmdgpuTop, opts: &Options) -> Snapshot {
    let mut o = Out::new();
    let drm = app
        .get_drm_version_struct()
        .map(|d| (d.version_major, d.version_minor, d.version_patchlevel));
    let card_name = app
        .device_path
        .card
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    for (id, title, _) in SECTIONS {
        if !(opts.want)(id) {
            continue;
        }
        o.section(id, title);
        match *id {
            "overview" => overview(&mut o, app, drm),
            "live" => live(&mut o, app),
            "gpu" => gpu(&mut o, app),
            "memory" => memory(&mut o, app),
            "clocks" => extra::dpm_tables(&mut o, &app.device_info.sysfs_path),
            "power" => {
                extra::power_profiles(&mut o, &app.device_info.sysfs_path);
                extra::overdrive(&mut o, &app.device_info.sysfs_path);
                extra::hwmon_all(&mut o, &app.device_info.sysfs_path);
            }
            "metrics" => metrics(&mut o, app),
            "pci" => extra::pci_details(&mut o, &app.device_info.sysfs_path),
            "caches" => caches(&mut o, app),
            "media" => media(&mut o, app),
            "ip" => ip(&mut o, app),
            "firmware" => firmware(&mut o, app),
            "vbios" => vbios(&mut o, app),
            "displays" => displays(&mut o, app, &card_name),
            "processes" => processes(&mut o, app, opts.fast),
            "ras" => ras(&mut o, app),
            "cpu" => cpu(&mut o, app),
            "driver" => {
                extra::driver_state(&mut o, &app.device_info.sysfs_path);
                extra::module_params(&mut o);
            }
            "amdsmi" => amdsmi::section(&mut o, &app.device_info.pci_bus.to_string()),
            "rgp" => rgp::section(&mut o, &app.device_info.sysfs_path),
            _ => {}
        }
    }

    let (tiles, series, charts) = dashboard(app);
    Snapshot {
        title: app.device_info.marketing_name.clone(),
        subtitle: format!("{}  ·  {}", app.device_info.pci_bus, opts.mode),
        time: opts.time,
        sections: o.into_sections(),
        tiles,
        series,
        charts,
    }
}

/// Builds just one section (used by the GUI for slow sections such as amd-smi).
pub fn collect_one(app: &mut AppAmdgpuTop, id: &'static str) -> Option<Section> {
    let want = move |s: &str| s == id;
    let snap = collect(
        app,
        &Options { want: &want, fast: true, time: 0.0, mode: String::new() },
    );
    snap.sections.into_iter().next()
}

// ───────────────────────────── helpers ─────────────────────────────

fn range_bar(o: &mut Out, label: &str, cur: u32, min: u32, max: u32) {
    let pct = if max > min { cur.saturating_sub(min) as f32 * 100.0 / (max - min) as f32 } else { 100.0 };
    o.bar(label, pct, Some(format!("{cur} MHz  (range {min}–{max})")));
}

fn metric_scale(app: &AppAmdgpuTop) -> Option<bool> {
    let h = app.stat.metrics.as_ref()?.get_header()?;
    Some(h.format_revision == 1)
}

/// In gpu_metrics tables the type's maximum value means "unsupported".
trait Max {
    fn is_max(&self) -> bool;
}
macro_rules! impl_max {
    ($($t:ty),*) => { $(impl Max for $t { fn is_max(&self) -> bool { *self == <$t>::MAX || *self == u16::MAX as $t } })* }
}
impl_max!(u16, u32, u64);

// ───────────────────────────── sections ─────────────────────────────

fn overview(o: &mut Out, app: &AppAmdgpuTop, drm: Option<(i32, i32, i32)>) {
    let i = &app.device_info;
    let e = &i.ext_info;
    o.kv("Name", &i.marketing_name);
    o.kv("Type", if i.is_apu { "APU (integrated)" } else { "dGPU (discrete)" });
    o.kv("Family / ASIC", format!("{} / {}", e.get_family_name(), i.asic_name));
    o.kv("Chip class", e.get_chip_class());
    o.kv_opt("GFX target (LLVM/ROCm)", i.gfx_target_version.as_ref());
    o.kv("Device ID . Rev ID", format!("{:#06X} . {:#04X}", e.device_id(), e.pci_rev_id()));
    o.kv("PCI address", i.pci_bus);
    o.kv("Device nodes", format!("{}  {}", app.device_path.card.display(), app.device_path.render.display()));
    if let Some((a, b, c)) = drm {
        o.kv("amdgpu DRM version", format!("{a}.{b}.{c}"));
    }
    o.kv_opt("ROCm version", libamdgpu_top::get_rocm_version());
    o.kv("gpu_metrics support", if i.supports_gpu_metrics { "yes" } else { "no" });
    if let Some(v) = i.smu_ip_version {
        o.kv("SMU version (PM)", format!("{}.{}.{}", v.0, v.1, v.2));
    }
    o.kv_opt("SMC firmware version", i.smc_fw_version.map(|v| format!("{v:#X}")));
    if i.has_npu {
        o.kv("NPU", "yes");
    }
}

fn live(o: &mut Out, app: &AppAmdgpuTop) {
    let act = &app.stat.activity;
    for (label, v) in [("GFX", act.gfx), ("Memory (UMC)", act.umc), ("Media (VCN)", act.media)] {
        if let Some(v) = v {
            o.bar(label, v as f32, None);
        }
    }
    extra::busy_counters(o, &app.device_info.sysfs_path);

    let Some(s) = &app.stat.sensors else {
        o.note("sensors unavailable (card suspended?)");
        return;
    };
    let di = &app.device_info;
    o.sub("Clocks");
    if let Some(v) = s.sclk {
        range_bar(o, "GFX (SCLK)", v, di.min_gpu_clk, di.max_gpu_clk);
    }
    if let Some(v) = s.mclk {
        range_bar(o, "Memory (MCLK)", v, di.min_mem_clk, di.max_mem_clk);
    }
    for (label, f) in [
        ("Fabric (FCLK)", s.fclk_dpm.clone()),
        ("SoC (SOCCLK)", DpmClockRange::from_sysfs(DpmClockType::SOCCLK, &s.sysfs_path)),
    ] {
        if let Some(f) = f {
            range_bar(o, label, f.current_mhz, f.min_mhz, f.max_mhz);
        }
    }

    o.sub("Temperatures");
    for t in [&s.edge_temp, &s.junction_temp, &s.memory_temp].into_iter().flatten() {
        let scale = t.critical.filter(|c| *c > 0).unwrap_or(100) as f32;
        let mut text = format!("{} °C", t.current);
        if let Some(c) = t.critical {
            text.push_str(&format!("  (critical {c} °C"));
            match t.emergency {
                Some(e) => text.push_str(&format!(", emergency {e} °C)")),
                None => text.push(')'),
            }
        }
        o.bar(&t.type_.to_string(), t.current as f32 * 100.0 / scale, Some(text));
    }
    o.kv_opt("CPU Tctl", s.tctl.map(|v| format!("{} °C", v / 1000)));

    o.sub("Power and voltages");
    for p in [&s.average_power, &s.input_power].into_iter().flatten() {
        let label = format!("Power ({})", p.type_);
        match &s.power_cap {
            Some(c) if c.max > 0 => o.bar(&label, p.value as f32 * 100.0 / c.max as f32, Some(format!("{} W", p.value))),
            _ => o.kv(&label, format!("{} W", p.value)),
        }
    }
    if let Some(c) = &s.power_cap {
        o.kv("Power limit", format!("{} W  (range {}–{} W, default {} W)", c.current, c.min, c.max, c.default));
    }
    o.kv_opt("GFX voltage (VDDGFX)", s.vddgfx.map(|v| format!("{v} mV")));
    o.kv_opt("NB voltage (VDDNB)", s.vddnb.map(|v| format!("{v} mV")));
    o.kv_opt("Power profile", s.power_profile.as_ref().map(|p| p.to_string()));
    o.kv_opt("PCI power state", s.pci_power_state.as_ref());

    if s.fan_rpm.is_some() || s.fan_max_rpm.is_some() {
        o.sub("Fan");
        if let Some(r) = s.fan_rpm {
            match s.fan_max_rpm {
                Some(m) => o.bar("Speed", r as f32 * 100.0 / m.max(1) as f32, Some(format!("{r} RPM"))),
                None => o.kv("Speed", format!("{r} RPM")),
            }
        }
        o.kv_opt("Max speed", s.fan_max_rpm.map(|v| format!("{v} RPM")));
    }

    let links = [
        ("Current link", &s.current_link),
        ("DPM min", &s.min_dpm_link),
        ("DPM max", &s.max_dpm_link),
        ("Card max", &s.max_gpu_link),
        ("System max", &s.max_system_link),
    ];
    o.sub("PCIe (per DPM)");
    for (label, l) in links {
        if let Some(l) = l {
            o.kv(label, format!("Gen{} x{}", l.r#gen, l.width));
        }
    }
}

fn gpu(o: &mut Out, app: &AppAmdgpuTop) {
    let i = &app.device_info;
    let e = &i.ext_info;
    o.sub("Compute");
    o.kv("Shader Engines (SE)", e.max_se());
    o.kv("Shader Arrays / SE", e.max_sa_per_se());
    let (hi, lo) = (e.get_max_good_cu_per_sa(), e.get_min_good_cu_per_sa());
    if hi != lo {
        o.kv("CU / SA", format!("{hi} and {lo} (uneven - some CUs disabled)"));
    } else {
        o.kv("CU / SA", hi);
    }
    o.kv("Compute Units (active)", e.cu_active_number());
    let rop = e.calc_rop_count();
    o.kv(
        if i.asic_name.rbplus_allowed() { "Render Backends+ (RB+)" } else { "Render Backends (RB)" },
        format!("{} ({rop} ROP)", e.rb_pipes()),
    );
    o.sub("Performance");
    o.kv("GPU clock", format!("{}–{} MHz", i.min_gpu_clk, i.max_gpu_clk));
    o.kv_opt("GPU clock (OC max)", i.max_od_gpu_clk.map(|v| format!("{v} MHz")));
    o.kv("FP32 peak", format!("{} GFLOPS", e.peak_gflops()));
    o.kv("Peak fill rate", format!("{} GP/s", rop * i.max_gpu_clk / 1000));
    o.kv("TMUs (approx.)", format!("{} (4/CU)", e.cu_active_number() * 4));
}

fn memory(o: &mut Out, app: &AppAmdgpuTop) {
    let i = &app.device_info;
    let e = &i.ext_info;
    o.sub("Hardware");
    o.kv("Type", e.get_vram_type());
    o.kv("Bus width", format!("{}-bit", e.vram_bit_width));
    o.kv_opt("Vendor", i.memory_vendor.as_ref());
    o.kv("Memory clock", format!("{}–{} MHz", i.min_mem_clk, i.max_mem_clk));
    o.kv_opt("Memory clock (OC max)", i.max_od_mem_clk.map(|v| format!("{v} MHz")));
    o.kv("Peak bandwidth", format!("{} GB/s", e.peak_memory_bw_gb()));
    if i.resizable_bar {
        o.toned("Resizable BAR", "enabled", Tone::Ok);
    } else {
        o.toned("Resizable BAR", "disabled", Tone::Warn);
    }
    o.kv("ECC", if i.ecc_memory { "yes" } else { "no" });

    let m = &app.stat.vram_usage.0;
    let mut rows = Vec::new();
    for (label, h) in [("VRAM", &m.vram), ("CPU-visible VRAM", &m.cpu_accessible_vram), ("GTT (system memory)", &m.gtt)] {
        let pct = h.heap_usage as f32 * 100.0 / h.usable_heap_size.max(1) as f32;
        rows.push(vec![
            Value::text(label),
            Value::text(ui::bytes(h.heap_usage)),
            Value::bar(pct, None),
            Value::text(ui::bytes(h.usable_heap_size)),
            Value::text(ui::bytes(h.total_heap_size)),
            Value::text(ui::bytes(h.max_allocation)),
        ]);
    }
    o.sub("Usage");
    o.table(&["POOL", "USED", "", "USABLE", "TOTAL", "MAX ALLOCATION"], rows);
    o.sub("From sysfs");
    extra::extra_memory(o, &i.sysfs_path);
}

fn metrics(o: &mut Out, app: &AppAmdgpuTop) {
    let Some(m) = &app.stat.metrics else {
        o.note("not available on this card/driver");
        return;
    };
    let Some(h) = m.get_header() else {
        o.note("unrecognized table format");
        return;
    };
    o.kv("Table version", format!("v{}.{}  ({} B)", h.format_revision, h.content_revision, h.structure_size));

    // v1 reports °C and W, v2+ report centi-°C and mW.
    let v1 = h.format_revision == 1;
    let t = move |v: u16| if v1 { format!("{v} °C") } else { format!("{:.1} °C", v as f32 / 100.0) };
    let w16 = move |v: u16| if v1 { format!("{v} W") } else { format!("{:.2} W", v as f32 / 1000.0) };
    let w32 = move |v: u32| if v1 { format!("{v} W") } else { format!("{:.2} W", v as f32 / 1000.0) };
    let mhz = |v: u16| format!("{v} MHz");
    let pct = |v: u16| Value::bar(v as f32, None);
    let mv = |v: u16| format!("{v} mV");
    let ma = |v: u16| format!("{v} mA");

    macro_rules! line {
        ($label:expr, $get:ident, $fmt:expr) => {
            if let Some(v) = m.$get() {
                if !v.is_max() {
                    o.kv_v($label, ($fmt)(v).into());
                }
            }
        };
    }
    macro_rules! list {
        ($label:expr, $get:ident, $fmt:expr) => {
            if let Some(v) = m.$get() {
                let v: Vec<String> = v.into_iter().filter(|x| *x != u16::MAX).map($fmt).collect();
                if !v.is_empty() {
                    o.kv_v($label, Value::chips(v));
                }
            }
        };
    }
    macro_rules! clk {
        ($label:expr, $get:ident) => {
            if let Some(v) = m.$get() {
                if !v.is_max() && v >= 20 {
                    o.kv($label, mhz(v));
                }
            }
        };
    }

    o.sub("Temperatures");
    line!("Edge", get_temperature_edge, t);
    line!("Hotspot", get_temperature_hotspot, t);
    line!("Memory", get_temperature_mem, t);
    line!("VR GFX", get_temperature_vrgfx, t);
    line!("VR SoC", get_temperature_vrsoc, t);
    line!("VR Mem", get_temperature_vrmem, t);
    line!("GFX", get_temperature_gfx, t);
    line!("SoC", get_temperature_soc, t);
    line!("Skin", get_temperature_skin, t);
    list!("CPU cores", get_temperature_core, t);
    list!("L3", get_temperature_l3, t);
    line!("GFX (average)", get_average_temperature_gfx, t);
    line!("SoC (average)", get_average_temperature_soc, t);

    o.sub("Activity");
    line!("GFX", get_average_gfx_activity, pct);
    line!("UMC (memory)", get_average_umc_activity, pct);
    line!("Multimedia", get_average_mm_activity, pct);
    list!("IPU/NPU", get_average_ipu_activity, |v: u16| format!("{v}%"));
    list!("CPU cores C0", get_average_core_c0_activity, |v: u16| format!("{:.0}%", v as f32 / 100.0));
    line!("DRAM reads", get_average_dram_reads, |v: u16| format!("{v} MB/s"));
    line!("DRAM writes", get_average_dram_writes, |v: u16| format!("{v} MB/s"));

    o.sub("Power");
    line!("Socket (average)", get_average_socket_power, w32);
    line!("Socket (current)", get_current_socket_power, w16);
    line!("CPU", get_average_cpu_power, w16);
    line!("SoC", get_average_soc_power, w16);
    line!("GFX", get_average_gfx_power, w16);
    line!("GFX (32-bit)", get_average_gfx_power_u32, w32);
    line!("APU", get_average_apu_power, w32);
    line!("dGPU", get_average_dgpu_power, w32);
    line!("System", get_average_sys_power, w16);
    line!("All cores", get_average_all_core_power, w32);
    list!("CPU cores", get_average_core_power, w16);
    line!("STAPM limit", get_stapm_power_limit, w16);
    line!("Current STAPM limit", get_current_stapm_power_limit, w16);

    o.sub("Voltages and currents");
    line!("SoC", get_voltage_soc, mv);
    line!("GFX", get_voltage_gfx, mv);
    line!("Memory", get_voltage_mem, mv);
    line!("CPU (average)", get_average_cpu_voltage, mv);
    line!("SoC (average)", get_average_soc_voltage, mv);
    line!("GFX (average)", get_average_gfx_voltage, mv);
    line!("CPU current", get_average_cpu_current, ma);
    line!("SoC current", get_average_soc_current, ma);
    line!("GFX current", get_average_gfx_current, ma);

    o.sub("Clocks");
    clk!("GFX (average)", get_average_gfxclk_frequency);
    clk!("SoC (average)", get_average_socclk_frequency);
    clk!("UCLK (average)", get_average_uclk_frequency);
    clk!("FCLK (average)", get_average_fclk_frequency);
    clk!("VCLK (average)", get_average_vclk_frequency);
    clk!("DCLK (average)", get_average_dclk_frequency);
    clk!("VCLK1 (average)", get_average_vclk1_frequency);
    clk!("DCLK1 (average)", get_average_dclk1_frequency);
    clk!("VPE (average)", get_average_vpeclk_frequency);
    clk!("GFX (current)", get_current_gfxclk);
    clk!("SoC (current)", get_current_socclk);
    clk!("UCLK (current)", get_current_uclk);
    clk!("FCLK (current)", get_current_fclk);
    clk!("VCLK (current)", get_current_vclk);
    clk!("DCLK (current)", get_current_dclk);
    list!("CPU cores", get_current_coreclk, mhz);
    list!("L3", get_current_l3clk, mhz);
    clk!("CPU core max", get_current_core_maxfreq);
    clk!("GFX max", get_current_gfx_maxfreq);

    o.sub("Fan and PCIe");
    line!("Speed", get_current_fan_speed, |v: u16| format!("{v} RPM"));
    if let Some(v) = m.get_fan_pwm() {
        if v != 0 && !v.is_max() {
            o.kv("PWM", v);
        }
    }
    line!("PCIe width", get_pcie_link_width, |v: u16| format!("x{v}"));
    line!("PCIe speed", get_pcie_link_speed, |v: u16| format!("{:.1} GT/s", v as f32 / 10.0));

    o.sub("Throttling");
    if let Some(ts) = m.get_throttle_status_info() {
        if ts.is_zero() {
            o.toned("Status", "no limits active", Tone::Ok);
        } else {
            o.toned("Active limits", format!("{:?}", ts.get_all_throttler_type()), Tone::Warn);
        }
    }
    for (label, v) in [
        ("Residency PROCHOT", m.get_throttle_residency_prochot()),
        ("Residency SPL", m.get_throttle_residency_spl()),
        ("Residency FPPT", m.get_throttle_residency_fppt()),
        ("Residency SPPT", m.get_throttle_residency_sppt()),
        ("Residency THM core", m.get_throttle_residency_thm_core()),
        ("Residency THM GFX", m.get_throttle_residency_thm_gfx()),
        ("Residency THM SoC", m.get_throttle_residency_thm_soc()),
    ] {
        if let Some(v) = v {
            o.kv(label, v);
        }
    }
    line!("System clock counter", get_system_clock_counter, |v: u64| v.to_string());
}

fn caches(o: &mut Out, app: &AppAmdgpuTop) {
    let i = &app.device_info;
    o.kv("L1 (per CU)", format!("{} KiB", i.l1_cache_size_kib_per_cu));
    if i.gl1_cache_size_kib_per_sa > 0 {
        o.kv("GL1 (per SA)", format!("{} KiB", i.gl1_cache_size_kib_per_sa));
    }
    o.kv("L2", format!("{} KiB  ({} banks)", i.total_l2_cache_size_kib, i.actual_num_tcc_blocks));
    if i.total_l3_cache_size_mib > 0 {
        o.kv("L3 (Infinity Cache)", format!("{} MiB", i.total_l3_cache_size_mib));
    }
}

fn media(o: &mut Out, app: &AppAmdgpuTop) {
    let i = &app.device_info;
    let (Some(dec), Some(enc)) = (&i.decode, &i.encode) else {
        o.note("no codec information");
        return;
    };
    let f = |c: Option<(u32, u32)>| match c {
        Some((w, h)) => Value::text(format!("{w}×{h}")),
        None => Value::toned("not supported", Tone::Dim),
    };
    let mut rows = Vec::new();
    for (codec, d, e) in [
        (CODEC::MPEG2, dec.mpeg2.map(|c| (c.max_width, c.max_height)), enc.mpeg2.map(|c| (c.max_width, c.max_height))),
        (CODEC::MPEG4, dec.mpeg4.map(|c| (c.max_width, c.max_height)), enc.mpeg4.map(|c| (c.max_width, c.max_height))),
        (CODEC::VC1, dec.vc1.map(|c| (c.max_width, c.max_height)), enc.vc1.map(|c| (c.max_width, c.max_height))),
        (CODEC::MPEG4_AVC, dec.mpeg4_avc.map(|c| (c.max_width, c.max_height)), enc.mpeg4_avc.map(|c| (c.max_width, c.max_height))),
        (CODEC::HEVC, dec.hevc.map(|c| (c.max_width, c.max_height)), enc.hevc.map(|c| (c.max_width, c.max_height))),
        (CODEC::JPEG, dec.jpeg.map(|c| (c.max_width, c.max_height)), enc.jpeg.map(|c| (c.max_width, c.max_height))),
        (CODEC::VP9, dec.vp9.map(|c| (c.max_width, c.max_height)), enc.vp9.map(|c| (c.max_width, c.max_height))),
        (CODEC::AV1, dec.av1.map(|c| (c.max_width, c.max_height)), enc.av1.map(|c| (c.max_width, c.max_height))),
    ] {
        rows.push(vec![Value::text(codec.to_string()), f(d), f(e)]);
    }
    o.table(&["CODEC", "DECODE", "ENCODE"], rows);
}

fn ip(o: &mut Out, app: &AppAmdgpuTop) {
    let i = &app.device_info;
    let rows = i
        .hw_ip_info_list
        .iter()
        .map(|h| {
            vec![
                Value::text(h.ip_type.to_string()),
                Value::text(h.count.to_string()),
                Value::text(format!("{}.{}", h.info.hw_ip_version_major, h.info.hw_ip_version_minor)),
                Value::text(h.info.num_queues().to_string()),
            ]
        })
        .collect();
    o.sub("Hardware IP (ioctl)");
    o.table(&["BLOCK", "COUNT", "VERSION", "QUEUES"], rows);

    for die in &i.ip_die_entries {
        let rows = die
            .ip_hw_ids
            .iter()
            .filter_map(|ip| {
                let first = ip.instances.first()?;
                Some(vec![
                    Value::text(ip.hw_id.to_string()),
                    Value::text(ip.instances.len().to_string()),
                    Value::text(format!("{}.{}.{}", first.major, first.minor, first.revision)),
                ])
            })
            .collect();
        o.sub(&format!("IP discovery, die {}", die.die_id));
        o.table_ext(&["IP", "INST.", "VERSION"], rows, true);
    }
}

fn firmware(o: &mut Out, app: &AppAmdgpuTop) {
    let i = &app.device_info;
    let mut rows = Vec::new();
    for fw in &i.fw_versions {
        if fw.version == 0 {
            continue;
        }
        let mec2 = (fw.ip_instance, fw.index) == (0, 1) && fw.fw_type.to_string() == "GFX_MEC";
        let name = if mec2 { "GFX_MEC2".to_string() } else { fw.fw_type.to_string() };
        rows.push(vec![Value::text(name), Value::text(format!("{:#X}", fw.version)), Value::text(fw.feature.to_string())]);
    }
    o.sub("Firmware (ioctl)");
    o.table(&["COMPONENT", "VERSION", "FEATURE"], rows);
    extra::firmware_dir(o, &i.sysfs_path);
}

fn vbios(o: &mut Out, app: &AppAmdgpuTop) {
    match &app.device_info.vbios {
        Some(v) => {
            o.kv("Name", &v.name);
            o.kv("Part number", &v.pn);
            o.kv("Version", &v.ver);
            o.kv("Date", &v.date);
            o.kv("Size", ui::bytes(v.size as u64));
        }
        None => o.note("no VBIOS data"),
    }
}

fn displays(o: &mut Out, app: &AppAmdgpuTop, card_name: &str) {
    extra::print_displays(o, card_name);
    extra::backlight(o);

    // Connector properties from libdrm (active modes, max bpc, VRR, HDCP…)
    let interesting = [
        "max bpc", "vrr_capable", "Colorspace", "Broadcast RGB", "link-status", "audio",
        "scaling mode", "panel orientation", "abm level", "content type", "Content Protection",
        "HDCP Content Type", "underscan", "non-desktop", "privacy-screen sw-state",
    ];
    for c in libamdgpu_top::connector_info(&app.device_path) {
        if !c.connection.to_string().eq_ignore_ascii_case("connected") {
            continue;
        }
        o.sub(&format!("Properties of {}-{} (libdrm)", c.connector_type, c.connector_type_id));
        for (p, v) in &c.mode_props {
            if !interesting.contains(&p.name.as_str()) {
                continue;
            }
            let val = p
                .enums
                .iter()
                .find(|e| e.value as u64 == *v)
                .map(|e| format!("{:?}", e.name()).trim_matches('"').to_string())
                .unwrap_or_else(|| v.to_string());
            o.kv(&p.name, val);
        }
    }
}

fn processes(o: &mut Out, app: &AppAmdgpuTop, fast: bool) {
    let procs = &app.stat.fdinfo.proc_usage;
    if procs.is_empty() {
        o.note("no visible process is using the card");
        return;
    }
    let pct = |v: i64| if fast { Value::toned("-", Tone::Dim) } else { Value::text(format!("{v}%")) };
    let mut list: Vec<_> = procs.iter().collect();
    list.sort_by_key(|p| std::cmp::Reverse((p.usage.gfx + p.usage.compute, p.usage.vram_usage)));
    let rows = list
        .into_iter()
        .map(|p| {
            let u = &p.usage;
            vec![
                Value::text(p.pid.to_string()),
                Value::text(p.name.clone()),
                Value::text(ui::kib(u.vram_usage)),
                Value::text(ui::kib(u.gtt_usage)),
                pct(u.gfx),
                pct(u.compute),
                pct(u.dma),
                pct(u.media.max(u.vcn_unified)),
                pct(u.cpu),
            ]
        })
        .collect();
    o.table(&["PID", "PROCESS", "VRAM", "GTT", "GFX", "COMPUTE", "DMA", "MEDIA", "CPU"], rows);
}

fn ras(o: &mut Out, app: &AppAmdgpuTop) {
    o.kv("Memory ECC", if app.device_info.ecc_memory { "yes" } else { "no" });
    if let Some(e) = &app.stat.memory_error_count {
        o.kv("UMC errors (corrected)", e.corrected);
        o.kv("UMC errors (uncorrected)", e.uncorrected);
    }
    let mask = PpFeatureMask::get_all_enabled_feature();
    if !mask.is_empty() {
        let s = format!("{mask:?}");
        let names: Vec<String> = s
            .trim_matches(|c| c == '[' || c == ']')
            .split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect();
        o.sub("pp_feature_mask - enabled power management features");
        o.kv_v("Enabled", Value::chips(names));
    }
}

fn cpu(o: &mut Out, app: &AppAmdgpuTop) {
    let Some(s) = &app.stat.sensors else { return };
    let rows: Vec<Vec<Value>> = s
        .all_cpu_core_freq_info
        .iter()
        .map(|f| {
            let pct = f.cur as f32 * 100.0 / f.max.max(1) as f32;
            vec![
                Value::text(f.core_id.to_string()),
                Value::text(format!("{} MHz", f.min)),
                Value::text(format!("{} MHz", f.cur)),
                Value::text(format!("{} MHz", f.max)),
                Value::bar(pct, None),
            ]
        })
        .collect();
    if rows.is_empty() {
        o.note("not available");
        return;
    }
    o.table(&["CORE", "MIN", "CURRENT", "MAX", "LOAD VS MAX"], rows);
}

// ───────────────────────── dashboard, series and charts ─────────────────────────

/// Accumulates numeric samples and the chart definitions that plot them.
struct Charts {
    series: Vec<(String, f64)>,
    specs: Vec<ChartSpec>,
}

impl Charts {
    fn add(&mut self, id: &str, title: &str, unit: &str, y_max: Option<f64>, open: bool, items: Vec<(String, String, Option<f64>)>) {
        let mut spec_series = Vec::new();
        for (key, label, v) in items {
            if let Some(v) = v {
                self.series.push((key.clone(), v));
                spec_series.push((key, label));
            }
        }
        if !spec_series.is_empty() {
            self.specs.push(ChartSpec {
                id: id.into(),
                title: title.into(),
                unit: unit.into(),
                series: spec_series,
                y_max,
                open_by_default: open,
            });
        }
    }
}

fn s(key: &str, label: &str, v: Option<f64>) -> (String, String, Option<f64>) {
    (key.to_string(), label.to_string(), v)
}

fn dashboard(app: &AppAmdgpuTop) -> (Vec<Tile>, Vec<(String, f64)>, Vec<ChartSpec>) {
    let di = &app.device_info;
    let act = &app.stat.activity;
    let sens = app.stat.sensors.as_ref();
    let sysfs = &di.sysfs_path;
    let busy = extra::read(sysfs.join("gpu_busy_percent")).and_then(|v| v.parse::<f64>().ok());
    let gfx = act.gfx.map(|v| v as f64).or(busy);

    let mut tiles = Vec::new();
    let mut tile = |key: &str, label: &str, value: String, detail: String, pct: Option<f32>| {
        tiles.push(Tile { key: key.into(), label: label.into(), value, detail, pct });
    };

    if let Some(g) = gfx {
        tile("gfx", "GPU load", format!("{g:.0}%"), "GFX engine".into(), Some(g as f32));
    }
    let m = &app.stat.vram_usage.0;
    for (key, label, h) in [("vram", "VRAM", &m.vram), ("gtt", "GTT", &m.gtt)] {
        let pct = h.heap_usage as f32 * 100.0 / h.usable_heap_size.max(1) as f32;
        tile(
            key,
            label,
            ui::bytes(h.heap_usage),
            format!("of {} usable", ui::bytes(h.usable_heap_size)),
            Some(pct),
        );
    }
    let mut temp_now = None;
    if let Some(s) = sens {
        if let Some(v) = s.sclk {
            let pct = if di.max_gpu_clk > di.min_gpu_clk {
                v.saturating_sub(di.min_gpu_clk) as f32 * 100.0 / (di.max_gpu_clk - di.min_gpu_clk) as f32
            } else {
                100.0
            };
            tile("sclk", "GFX clock", format!("{v} MHz"), format!("range {}–{} MHz", di.min_gpu_clk, di.max_gpu_clk), Some(pct));
        }
        if let Some(v) = s.mclk {
            let pct = if di.max_mem_clk > di.min_mem_clk {
                v.saturating_sub(di.min_mem_clk) as f32 * 100.0 / (di.max_mem_clk - di.min_mem_clk) as f32
            } else {
                100.0
            };
            tile("mclk", "Memory clock", format!("{v} MHz"), format!("range {}–{} MHz", di.min_mem_clk, di.max_mem_clk), Some(pct));
        }
        if let Some(t) = s.edge_temp.as_ref().or(s.junction_temp.as_ref()) {
            temp_now = Some(t.current as f64);
            let scale = t.critical.filter(|c| *c > 0).unwrap_or(100) as f32;
            tile("temp", "Temperature", format!("{} °C", t.current), t.type_.to_string(), Some(t.current as f32 * 100.0 / scale));
        }
        if let Some(p) = s.any_hwmon_power() {
            let pct = s.power_cap.as_ref().filter(|c| c.max > 0).map(|c| p.value as f32 * 100.0 / c.max as f32);
            tile("power", "Power", format!("{} W", p.value), p.type_.to_string(), pct);
        }
    }
    if let Some(v) = act.media {
        tile("media", "Media engine", format!("{v}%"), "VCN".into(), Some(v as f32));
    }

    let mut ch = Charts { series: Vec::new(), specs: Vec::new() };
    let f = |v: Option<u16>| v.map(|v| v as f64);

    ch.add("activity", "GPU activity", "%", Some(100.0), true, vec![
        s("act_gfx", "GFX", gfx),
        s("act_umc", "Memory (UMC)", f(act.umc)),
        s("act_media", "Media", f(act.media)),
    ]);
    ch.add("clocks", "GPU clocks", "MHz", None, true, vec![
        s("clk_sclk", "GFX (SCLK)", sens.and_then(|x| x.sclk).map(|v| v as f64)),
        s("clk_mclk", "Memory (MCLK)", sens.and_then(|x| x.mclk).map(|v| v as f64)),
        s("clk_fclk", "Fabric (FCLK)", sens.and_then(|x| x.fclk_dpm.as_ref()).map(|d| d.current_mhz as f64)),
        s("clk_socclk", "SoC (SOCCLK)", sens.and_then(|x| DpmClockRange::from_sysfs(DpmClockType::SOCCLK, &x.sysfs_path)).map(|d| d.current_mhz as f64)),
    ]);

    // gpu_metrics based series
    let m = app.stat.metrics.as_ref();
    let v1 = metric_scale(app).unwrap_or(false);
    let tc = |v: u16| if v == u16::MAX { None } else if v1 { Some(v as f64) } else { Some(v as f64 / 100.0) };
    let mw = |v: u16| if v == u16::MAX { None } else if v1 { Some(v as f64 * 1000.0) } else { Some(v as f64) };
    let mhz_ok = |v: u16| if v == u16::MAX || v < 20 { None } else { Some(v as f64) };
    let cores = |v: Option<Vec<u16>>, conv: &dyn Fn(u16) -> Option<f64>, key: &str, label: &str| -> Vec<(String, String, Option<f64>)> {
        v.unwrap_or_default().into_iter().enumerate().map(|(i, x)| (format!("{key}_{i}"), format!("{label}{i}"), conv(x))).collect()
    };

    ch.add("temps", "Temperatures", "°C", None, true, vec![
        s("temp_edge", "Edge", sens.and_then(|x| x.edge_temp.as_ref()).map(|t| t.current as f64).or(temp_now)),
        s("temp_junction", "Junction", sens.and_then(|x| x.junction_temp.as_ref()).map(|t| t.current as f64)),
        s("temp_mem", "Memory", sens.and_then(|x| x.memory_temp.as_ref()).map(|t| t.current as f64)),
        s("temp_gfx", "GFX (metrics)", m.and_then(|m| m.get_temperature_gfx()).and_then(tc)),
        s("temp_soc", "SoC (metrics)", m.and_then(|m| m.get_temperature_soc()).and_then(tc)),
        s("temp_tctl", "CPU Tctl", sens.and_then(|x| x.tctl).map(|v| v as f64 / 1000.0)),
    ]);
    ch.add("power", "Power", "W", None, true, vec![
        s("pw_hwmon", "Board (hwmon)", sens.and_then(|x| x.any_hwmon_power()).map(|p| p.value as f64)),
        s("pw_socket", "Socket (metrics)", m.and_then(|m| m.get_average_socket_power()).filter(|v| !v.is_max()).map(|v| if v1 { v as f64 } else { v as f64 / 1000.0 })),
        s("pw_cpu", "CPU", m.and_then(|m| m.get_average_cpu_power()).and_then(mw).map(|v| v / 1000.0)),
        s("pw_soc", "SoC", m.and_then(|m| m.get_average_soc_power()).and_then(mw).map(|v| v / 1000.0)),
        s("pw_gfx", "GFX", m.and_then(|m| m.get_average_gfx_power()).and_then(mw).map(|v| v / 1000.0)),
    ]);
    ch.add("memory", "Memory usage", "MiB", None, true, vec![
        s("mem_vram", "VRAM", Some((m_heap(app, 0) >> 20) as f64)),
        s("mem_gtt", "GTT", Some((m_heap(app, 1) >> 20) as f64)),
    ]);
    ch.add("voltage", "Voltages", "mV", None, false, vec![
        s("v_gfx", "VDDGFX", sens.and_then(|x| x.vddgfx).map(|v| v as f64)),
        s("v_nb", "VDDNB", sens.and_then(|x| x.vddnb).map(|v| v as f64)),
    ]);
    ch.add("fan", "Fan", "RPM", None, false, vec![s("fan", "Fan", sens.and_then(|x| x.fan_rpm).map(|v| v as f64))]);

    let mut core_temp = cores(m.and_then(|m| m.get_temperature_core()), &tc, "ctemp", "Core");
    core_temp.extend(cores(m.and_then(|m| m.get_temperature_l3()), &tc, "l3temp", "L3 "));
    ch.add("core_temp", "CPU core / L3 temperature", "°C", None, false, core_temp);
    ch.add("core_power", "CPU core power", "mW", None, false, cores(m.and_then(|m| m.get_average_core_power()), &mw, "cpow", "Core"));
    let mut core_clk = cores(m.and_then(|m| m.get_current_coreclk()), &mhz_ok, "cclk", "Core");
    core_clk.extend(cores(m.and_then(|m| m.get_current_l3clk()), &mhz_ok, "l3clk", "L3 "));
    ch.add("core_clock", "CPU core / L3 clock", "MHz", None, false, core_clk);
    ch.add("vcn_clock", "VCLK / DCLK", "MHz", None, false, vec![
        s("vclk_avg", "VCLK (avg)", m.and_then(|m| m.get_average_vclk_frequency()).and_then(mhz_ok)),
        s("vclk_cur", "VCLK (cur)", m.and_then(|m| m.get_current_vclk()).and_then(mhz_ok)),
        s("dclk_avg", "DCLK (avg)", m.and_then(|m| m.get_average_dclk_frequency()).and_then(mhz_ok)),
        s("dclk_cur", "DCLK (cur)", m.and_then(|m| m.get_current_dclk()).and_then(mhz_ok)),
    ]);
    ch.add("soc_clocks", "SoC clocks (metrics)", "MHz", None, false, vec![
        s("mclk_gfx", "GFX (cur)", m.and_then(|m| m.get_current_gfxclk()).and_then(mhz_ok)),
        s("mclk_soc", "SoC (cur)", m.and_then(|m| m.get_current_socclk()).and_then(mhz_ok)),
        s("mclk_fclk", "FCLK (cur)", m.and_then(|m| m.get_current_fclk()).and_then(mhz_ok)),
        s("mclk_uclk", "UCLK (cur)", m.and_then(|m| m.get_current_uclk()).and_then(mhz_ok)),
    ]);

    (tiles, ch.series, ch.specs)
}

/// heap_usage of the VRAM (0) or GTT (1) pool in bytes.
fn m_heap(app: &AppAmdgpuTop, which: u8) -> u64 {
    let m = &app.stat.vram_usage.0;
    if which == 0 { m.vram.heap_usage } else { m.gtt.heap_usage }
}
