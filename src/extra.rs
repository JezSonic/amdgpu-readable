//! Dane, których `amdgpu_top` nie pokazuje (albo pokazuje skrótowo), czytane prosto z sysfs:
//! tabele DPM, profile mocy, pełny hwmon, parametry modułu, wyświetlacze z EDID itd.

use crate::ui::{self, Out};
use std::fs;
use std::path::{Path, PathBuf};

pub fn read(p: impl AsRef<Path>) -> Option<String> {
    let s = fs::read_to_string(p).ok()?;
    let s = s.trim();
    if s.is_empty() { None } else { Some(s.to_string()) }
}

fn read_u64(p: impl AsRef<Path>) -> Option<u64> {
    let s = read(p)?;
    if let Some(h) = s.strip_prefix("0x") {
        u64::from_str_radix(h, 16).ok()
    } else {
        s.parse().ok()
    }
}

/// Tabela `pp_dpm_*`: wiersze `N: 635Mhz *` → (indeks, MHz, aktywny).
fn parse_dpm(s: &str) -> Vec<(u32, String, bool)> {
    s.lines()
        .filter_map(|l| {
            let (idx, rest) = l.split_once(':')?;
            let active = rest.trim_end().ends_with('*');
            let val = rest.trim().trim_end_matches('*').trim().to_string();
            Some((idx.trim().parse().ok()?, val, active))
        })
        .collect()
}

pub fn dpm_tables(o: &mut Out, sysfs: &Path) {
    let tables = [
        ("pp_dpm_sclk", "GFX (SCLK)"),
        ("pp_dpm_mclk", "Pamięć (MCLK)"),
        ("pp_dpm_fclk", "Fabric (FCLK)"),
        ("pp_dpm_socclk", "SoC (SOCCLK)"),
        ("pp_dpm_dcefclk", "Display (DCEFCLK)"),
        ("pp_dpm_vclk", "Video (VCLK)"),
        ("pp_dpm_dclk", "Video (DCLK)"),
        ("pp_dpm_pcie", "PCIe"),
    ];
    let mut any = false;
    for (file, label) in tables {
        let Some(s) = read(sysfs.join(file)) else { continue };
        let rows = parse_dpm(&s);
        if rows.is_empty() {
            continue;
        }
        any = true;
        let line: Vec<String> = rows
            .iter()
            .map(|(_, v, act)| if *act { ui::green(&format!("[{v}]")) } else { v.clone() })
            .collect();
        o.kv(label, line.join("  "));
    }
    if !any {
        o.note("sterownik nie udostępnia tabel DPM");
    } else {
        o.note("[w nawiasach] = aktualnie aktywny stan DPM");
    }
}

pub fn power_profiles(o: &mut Out, sysfs: &Path) {
    let Some(s) = read(sysfs.join("pp_power_profile_mode")) else { return };
    o.sub("Profile mocy (pp_power_profile_mode)");
    for l in s.lines() {
        let active = l.contains('*');
        let l = l.replace('*', " ");
        let l = format!("    {}", l.trim_end());
        o.raw(if active { ui::green(&format!("{l}  ◄ aktywny")) } else { l });
    }
}

pub fn overdrive(o: &mut Out, sysfs: &Path) {
    let Some(s) = read(sysfs.join("pp_od_clk_voltage")) else { return };
    o.sub("Overdrive (pp_od_clk_voltage)");
    for l in s.lines() {
        o.raw(format!("    {l}"));
    }
}

/// Wszystkie czujniki z hwmon (nazwy wg etykiet), z przeliczeniem na jednostki.
pub fn hwmon_all(o: &mut Out, sysfs: &Path) {
    let Ok(dir) = fs::read_dir(sysfs.join("hwmon")) else { return };
    for hw in dir.flatten() {
        let p = hw.path();
        let name = read(p.join("name")).unwrap_or_default();
        let mut rows: Vec<(String, String)> = Vec::new();
        let Ok(files) = fs::read_dir(&p) else { continue };
        let mut names: Vec<String> = files
            .flatten()
            .filter_map(|f| f.file_name().into_string().ok())
            .collect();
        names.sort();
        for f in &names {
            let Some((prefix, kind)) = hwmon_kind(f) else { continue };
            let Some(raw) = read_u64_signed(p.join(f)) else { continue };
            let label = read(p.join(format!("{prefix}_label")));
            let what = match kind {
                "temp" => format!("{}", raw as f64 / 1000.0) + " °C",
                "in" => format!("{raw} mV"),
                "freq" => format!("{:.0} MHz", raw as f64 / 1e6),
                "power" => format!("{:.2} W", raw as f64 / 1e6),
                "curr" => format!("{raw} mA"),
                "fan" => format!("{raw} RPM"),
                "pwm" => format!("{raw}/255"),
                _ => raw.to_string(),
            };
            let key = match &label {
                Some(l) => format!("{f} ({l})"),
                None => f.clone(),
            };
            rows.push((key, what));
        }
        if rows.is_empty() {
            continue;
        }
        o.sub(&format!("hwmon: {name}"));
        for (k, v) in rows {
            o.raw(format!("    {:<32} {}", k, v));
        }
    }
}

fn read_u64_signed(p: PathBuf) -> Option<i64> {
    read(p)?.parse().ok()
}

fn hwmon_kind(f: &str) -> Option<(String, &'static str)> {
    let (prefix, suffix) = f.rsplit_once('_')?;
    // tylko wartości liczbowe, bez *_label itp.
    if !matches!(
        suffix,
        "input" | "average" | "cap" | "cap_max" | "cap_min" | "cap_default" | "crit" | "crit_hyst"
            | "emergency" | "max" | "min" | "target"
    ) {
        return None;
    }
    let kind = if prefix.starts_with("temp") { "temp" }
        else if prefix.starts_with("in") { "in" }
        else if prefix.starts_with("freq") { "freq" }
        else if prefix.starts_with("power") { "power" }
        else if prefix.starts_with("curr") { "curr" }
        else if prefix.starts_with("fan") { "fan" }
        else { return None };
    Some((prefix.to_string(), kind))
}

pub fn pci_details(o: &mut Out, sysfs: &Path) {
    let vid = read_u64(sysfs.join("vendor"));
    let did = read_u64(sysfs.join("device"));
    let svid = read_u64(sysfs.join("subsystem_vendor"));
    let sdid = read_u64(sysfs.join("subsystem_device"));
    if let (Some(v), Some(d)) = (vid, did) {
        o.kv("PCI ID (vendor:device)", format!("{v:04x}:{d:04x}"));
    }
    if let (Some(v), Some(d)) = (svid, sdid) {
        o.kv("Subsystem (OEM)", format!("{v:04x}:{d:04x}  {}", oem_name(v)));
    }
    o.kv_opt("Rewizja", read(sysfs.join("revision")));
    o.kv_opt("Klasa PCI", read(sysfs.join("class")));
    let link = |cur_s: &str, cur_w: &str| -> Option<String> {
        Some(format!("{} x{}", read(sysfs.join(cur_s))?, read(sysfs.join(cur_w))?))
    };
    o.kv_opt("Łącze PCIe (aktualne)", link("current_link_speed", "current_link_width"));
    o.kv_opt("Łącze PCIe (maks. karty)", link("max_link_speed", "max_link_width"));
    o.kv_opt("Węzeł NUMA", read(sysfs.join("numa_node")));
    o.kv_opt("Lokalne CPU", read(sysfs.join("local_cpulist")));
    o.kv_opt("Grupa IOMMU", fs::read_link(sysfs.join("iommu_group")).ok().and_then(|p| {
        p.file_name().map(|n| n.to_string_lossy().to_string())
    }));
    o.kv_opt("Maska DMA (bity)", read(sysfs.join("dma_mask_bits")));
    o.kv_opt("Boot VGA", read(sysfs.join("boot_vga")).map(|v| if v == "1" { "tak".into() } else { "nie".to_string() }));
    o.kv_opt("IRQ", read(sysfs.join("irq")));
    o.kv_opt("Zarządzanie energią PCI", read(sysfs.join("power/runtime_status")));
    o.kv_opt("Sterownik", fs::read_link(sysfs.join("driver")).ok().and_then(|p| {
        p.file_name().map(|n| n.to_string_lossy().to_string())
    }));
}

fn oem_name(id: u64) -> &'static str {
    match id {
        0x17aa => "(Lenovo)",
        0x1043 => "(ASUS)",
        0x103c => "(HP)",
        0x1028 => "(Dell)",
        0x1462 => "(MSI)",
        0x1458 => "(Gigabyte)",
        0x1025 => "(Acer)",
        0x1002 => "(AMD)",
        0x1da2 => "(Sapphire)",
        0x148c => "(PowerColor)",
        0x1849 => "(ASRock)",
        0x1682 => "(XFX)",
        0x144d => "(Samsung)",
        0x1d05 => "(Tongfang)",
        0x1558 => "(Clevo)",
        _ => "",
    }
}

/// Różne pojedyncze pliki sterownika (tryb zasilania, reset, izolacja...).
pub fn driver_state(o: &mut Out, sysfs: &Path) {
    o.kv_opt("Poziom wydajności (DPM)", read(sysfs.join("power_dpm_force_performance_level")));
    o.kv_opt("Stan zasilania DPM", read(sysfs.join("power_dpm_state")));
    o.kv_opt("Liczba stanów mocy", read(sysfs.join("pp_num_states")).map(|s| s.replace('\n', "; ")));
    o.kv_opt("Enforce isolation", read(sysfs.join("enforce_isolation")));
    o.kv_opt("Thermal throttling log", read(sysfs.join("thermal_throttling_logging")));
    for (f, label) in [
        ("gfx_reset_mask", "Maska resetu GFX"),
        ("compute_reset_mask", "Maska resetu Compute"),
        ("sdma_reset_mask", "Maska resetu SDMA"),
        ("vcn_reset_mask", "Maska resetu VCN"),
        ("jpeg_reset_mask", "Maska resetu JPEG"),
    ] {
        o.kv_opt(label, read(sysfs.join(f)));
    }
    if let Some(m) = read(sysfs.join("reset_method")) {
        o.kv("Metoda resetu PCI", m);
    }
    o.kv_opt("Cleaner shader", read(sysfs.join("run_cleaner_shader")).map(|_| "dostępny".to_string()));
    o.kv_opt("VBIOS (sysfs)", {
        let v = read(sysfs.join("vbios_version"));
        let b = read(sysfs.join("vbios_build"));
        match (v, b) {
            (Some(v), Some(b)) => Some(format!("{v} (build {b})")),
            (Some(v), None) => Some(v),
            _ => None,
        }
    });
}

pub fn busy_counters(o: &mut Out, sysfs: &Path) {
    for (f, label) in [("gpu_busy_percent", "GPU busy"), ("mem_busy_percent", "Pamięć busy"), ("vcn_busy_percent", "VCN busy")] {
        if let Some(v) = read_u64(sysfs.join(f)) {
            o.kv(label, ui::bar(v as f32, 24));
        }
    }
}

pub fn extra_memory(o: &mut Out, sysfs: &Path) {
    for (f, label) in [
        ("mem_info_vram_used", "VRAM używane (sysfs)"),
        ("mem_info_vis_vram_used", "Widoczny VRAM używany"),
        ("mem_info_gtt_used", "GTT używane"),
        ("mem_info_preempt_used", "Pamięć preempt używana"),
    ] {
        if let Some(v) = read_u64(sysfs.join(f)) {
            o.kv(label, ui::bytes(v));
        }
    }
    o.kv_opt("Producent pamięci", read(sysfs.join("mem_info_vram_vendor")));
}

pub fn firmware_dir(o: &mut Out, sysfs: &Path) {
    let Ok(dir) = fs::read_dir(sysfs.join("fw_version")) else { return };
    let mut v: Vec<(String, String)> = dir
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            Some((name.trim_end_matches("_fw_version").to_string(), read(e.path())?))
        })
        .collect();
    v.sort();
    o.sub("Firmware (sysfs fw_version)");
    let rows: Vec<Vec<String>> = std::iter::once(vec!["KOMPONENT".into(), "WERSJA".into()])
        .chain(v.into_iter().map(|(n, ver)| vec![n.to_uppercase(), ver]))
        .collect();
    o.raw(ui::table(&rows, "    ").trim_end());
}

pub fn module_params(o: &mut Out) {
    let Ok(dir) = fs::read_dir("/sys/module/amdgpu/parameters") else { return };
    let mut v: Vec<(String, String)> = dir
        .flatten()
        .filter_map(|e| Some((e.file_name().into_string().ok()?, read(e.path())?)))
        .collect();
    v.sort();
    if let Some(ver) = read("/sys/module/amdgpu/version") {
        o.kv("Wersja modułu", ver);
    }
    o.kv_opt("Kernel", read("/proc/sys/kernel/osrelease"));
    o.sub("Parametry modułu amdgpu");
    // dwie kolumny, żeby było zwarcie
    let half = v.len().div_ceil(2);
    for i in 0..half {
        let l = &v[i];
        let left = format!("{:<30} {:<12}", l.0, l.1);
        match v.get(i + half) {
            Some(r) => o.raw(format!("    {left} {:<30} {}", r.0, r.1)),
            None => o.raw(format!("    {left}")),
        }
    }
}

pub struct Display {
    pub name: String,
    pub status: String,
    pub enabled: String,
    pub dpms: Option<String>,
    pub modes: Vec<String>,
    pub edid: Option<Edid>,
}

#[derive(Default)]
pub struct Edid {
    pub manufacturer: String,
    pub product: u16,
    pub model: Option<String>,
    pub serial_text: Option<String>,
    pub serial: u32,
    pub year: u32,
    pub week: u8,
    pub size_cm: (u8, u8),
    pub digital: bool,
    pub preferred: Option<(u32, u32, f32)>,
    pub ext_blocks: u8,
}

pub fn displays(card_name: &str) -> Vec<Display> {
    let Ok(dir) = fs::read_dir("/sys/class/drm") else { return Vec::new() };
    let mut out = Vec::new();
    let mut entries: Vec<_> = dir.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let n = e.file_name().to_string_lossy().to_string();
        let Some(conn) = n.strip_prefix(&format!("{card_name}-")) else { continue };
        let p = e.path();
        let Some(status) = read(p.join("status")) else { continue };
        let modes = read(p.join("modes"))
            .map(|m| m.lines().map(|s| s.to_string()).collect())
            .unwrap_or_default();
        let edid = fs::read(p.join("edid")).ok().and_then(|b| parse_edid(&b));
        out.push(Display {
            name: conn.to_string(),
            status,
            enabled: read(p.join("enabled")).unwrap_or_default(),
            dpms: read(p.join("dpms")),
            modes,
            edid,
        });
    }
    out
}

fn parse_edid(b: &[u8]) -> Option<Edid> {
    if b.len() < 128 || b[0..8] != [0, 255, 255, 255, 255, 255, 255, 0] {
        return None;
    }
    let m = u16::from_be_bytes([b[8], b[9]]);
    let c = |v: u16| (b'A' - 1 + (v & 0x1f) as u8) as char;
    let manufacturer: String = [c(m >> 10), c(m >> 5), c(m)].iter().collect();
    let mut e = Edid {
        manufacturer,
        product: u16::from_le_bytes([b[10], b[11]]),
        serial: u32::from_le_bytes([b[12], b[13], b[14], b[15]]),
        week: b[16],
        year: 1990 + b[17] as u32,
        size_cm: (b[21], b[22]),
        digital: b[20] & 0x80 != 0,
        ext_blocks: b[126],
        ..Default::default()
    };
    for (i, off) in [54usize, 72, 90, 108].iter().enumerate() {
        let d = &b[*off..*off + 18];
        if d[0] == 0 && d[1] == 0 {
            let text = || {
                String::from_utf8_lossy(&d[5..18])
                    .split('\n')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_string()
            };
            match d[3] {
                0xfc => e.model = Some(text()),
                0xff => e.serial_text = Some(text()),
                _ => {}
            }
        } else if i == 0 {
            let clock = u16::from_le_bytes([d[0], d[1]]) as f32 * 10_000.0;
            let h = d[2] as u32 | ((d[4] as u32 & 0xf0) << 4);
            let hb = d[3] as u32 | ((d[4] as u32 & 0x0f) << 8);
            let v = d[5] as u32 | ((d[7] as u32 & 0xf0) << 4);
            let vb = d[6] as u32 | ((d[7] as u32 & 0x0f) << 8);
            let total = ((h + hb) * (v + vb)) as f32;
            if total > 0.0 {
                e.preferred = Some((h, v, clock / total));
            }
        }
    }
    Some(e)
}

pub fn print_displays(o: &mut Out, card_name: &str) {
    let list = displays(card_name);
    if list.is_empty() {
        o.note("brak złączy");
        return;
    }
    for d in list {
        let connected = d.status == "connected";
        let badge = if connected { ui::green("● podłączony") } else { ui::dim("○ brak sygnału") };
        o.sub(&format!("{}  {badge}", d.name));
        if !connected {
            continue;
        }
        o.kv("Włączony / DPMS", format!("{} / {}", d.enabled, d.dpms.clone().unwrap_or_else(|| "?".into())));
        if let Some(e) = &d.edid {
            let mon = e.model.clone().unwrap_or_else(|| "(brak nazwy)".into());
            o.kv("Monitor", format!("{mon}  [{} {:04X}]", e.manufacturer, e.product));
            o.kv("Produkcja", format!("tydzień {} / {}", e.week, e.year));
            let sn = e.serial_text.clone().or_else(|| (e.serial != 0).then(|| e.serial.to_string()));
            o.kv_opt("Numer seryjny", sn);
            let (w, h) = e.size_cm;
            if w > 0 && h > 0 {
                let diag = ((w as f32).powi(2) + (h as f32).powi(2)).sqrt() / 2.54;
                o.kv("Rozmiar fizyczny", format!("{w}×{h} cm  (~{diag:.1}\")"));
            }
            o.kv("Wejście", if e.digital { "cyfrowe" } else { "analogowe" });
            if let Some((w, h, hz)) = e.preferred {
                o.kv("Tryb natywny (EDID)", format!("{w}×{h} @ {hz:.2} Hz"));
            }
            o.kv("Bloki rozszerzeń EDID", e.ext_blocks);
        }
        if !d.modes.is_empty() {
            let shown: Vec<_> = d.modes.iter().take(12).cloned().collect();
            let more = d.modes.len().saturating_sub(shown.len());
            let mut s = shown.join("  ");
            if more > 0 {
                s.push_str(&ui::dim(&format!("  (+{more})")));
            }
            o.kv(&format!("Tryby ({})", d.modes.len()), s);
        }
    }
}

pub fn backlight(o: &mut Out) {
    let Ok(dir) = fs::read_dir("/sys/class/backlight") else { return };
    for e in dir.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if !name.starts_with("amdgpu") {
            continue;
        }
        if let (Some(cur), Some(max)) = (read_u64(p.join("actual_brightness")), read_u64(p.join("max_brightness"))) {
            o.kv(&format!("Podświetlenie ({name})"), ui::bar(cur as f32 * 100.0 / max.max(1) as f32, 24));
        }
    }
}
