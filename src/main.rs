//! amdgpu-readable – czytelna wersja `amdgpu_top -d` z dodatkowymi danymi
//! (sysfs, EDID, procesy, amd-smi, Radeon GPU Profiler).

mod amdsmi;
mod extra;
mod rgp;
mod ui;

use libamdgpu_top::{
    AMDGPU::{DpmClockRange, DpmClockType, GPU_INFO, MetricsInfo, VIDEO_CAPS::CODEC},
    DevicePath, PpFeatureMask,
    app::{AppAmdgpuTop, AppOption},
};
use std::io::IsTerminal;
use std::time::{Duration, Instant};
use ui::Out;

const SECTIONS: &[(&str, &str)] = &[
    ("overview", "identyfikacja i sterownik"),
    ("live", "aktywność, temperatury, moc, zegary (na żywo)"),
    ("gpu", "architektura i jednostki obliczeniowe"),
    ("memory", "pamięć: typ, przepustowość, użycie"),
    ("clocks", "tabele DPM wszystkich zegarów"),
    ("power", "profile mocy i overdrive"),
    ("metrics", "gpu_metrics (telemetria SMU)"),
    ("pci", "PCI, łącze, stan zasilania"),
    ("caches", "pamięci podręczne"),
    ("media", "kodeki wideo (dekodowanie/kodowanie)"),
    ("ip", "bloki IP (hardware IP + IP discovery)"),
    ("firmware", "wersje firmware"),
    ("vbios", "VBIOS"),
    ("displays", "wyświetlacze, EDID, właściwości złączy"),
    ("processes", "procesy używające GPU (fdinfo)"),
    ("ras", "ECC/RAS i pp_feature_mask"),
    ("cpu", "rdzenie CPU (APU)"),
    ("driver", "stan sterownika i parametry modułu"),
    ("amdsmi", "dane z amd-smi (AMD SMI)"),
    ("rgp", "Radeon GPU Profiler"),
];

struct Opts {
    index: usize,
    watch: Option<f32>,
    only: Option<Vec<String>>,
    skip: Vec<String>,
    fast: bool,
    color: bool,
    rgp_cmd: Option<Vec<String>>,
}

fn usage() {
    println!(
        "amdgpu-readable – czytelny podgląd WSZYSTKICH informacji o karcie AMD

UŻYCIE:
  amdgpu-readable [opcje]
  amdgpu-readable rgp list
  amdgpu-readable rgp capture -- <program-vulkan> [args…]
  amdgpu-readable rgp open [plik.rgp]

OPCJE:
  -i, --index N        numer karty (domyślnie 0)
  -w, --watch [SEK]    odświeżaj co SEK sekund (domyślnie 1)
      --only a,b       pokaż tylko wskazane sekcje
      --skip a,b       pomiń wskazane sekcje
      --fast           nie czekaj na próbkowanie fdinfo (procesy bez % użycia)
      --no-color       bez kolorów (także przy NO_COLOR=1 lub przekierowaniu)
      --list-sections  lista sekcji
  -h, --help           ta pomoc"
    );
}

fn parse_args() -> Result<Opts, String> {
    let mut o = Opts {
        index: 0,
        watch: None,
        only: None,
        skip: Vec::new(),
        fast: false,
        color: std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none(),
        rgp_cmd: None,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    let split = |s: &str| s.split(',').map(|x| x.trim().to_lowercase()).collect::<Vec<_>>();
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                usage();
                std::process::exit(0);
            }
            "--list-sections" => {
                for (id, d) in SECTIONS {
                    println!("{id:<10} {d}");
                }
                std::process::exit(0);
            }
            "-i" | "--index" => {
                i += 1;
                o.index = args.get(i).and_then(|s| s.parse().ok()).ok_or("--index wymaga liczby")?;
            }
            "-w" | "--watch" => {
                let secs = args.get(i + 1).and_then(|s| s.parse::<f32>().ok());
                if secs.is_some() {
                    i += 1;
                }
                o.watch = Some(secs.unwrap_or(1.0).max(0.2));
            }
            "--only" => {
                i += 1;
                o.only = Some(split(args.get(i).ok_or("--only wymaga listy")?));
            }
            "--skip" => {
                i += 1;
                o.skip = split(args.get(i).ok_or("--skip wymaga listy")?);
            }
            "--fast" => o.fast = true,
            "--no-color" => o.color = false,
            "rgp" => {
                o.rgp_cmd = Some(args[i + 1..].to_vec());
                break;
            }
            other => return Err(format!("nieznana opcja: {other} (zobacz --help)")),
        }
        i += 1;
    }
    for name in o.only.iter().flatten().chain(o.skip.iter()) {
        if !SECTIONS.iter().any(|(id, _)| id == name) {
            return Err(format!("nieznana sekcja: {name} (zobacz --list-sections)"));
        }
    }
    Ok(o)
}

fn main() {
    let opts = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("błąd: {e}");
            std::process::exit(2);
        }
    };
    ui::set_color(opts.color);

    if let Some(cmd) = &opts.rgp_cmd {
        let code = match cmd.first().map(String::as_str) {
            Some("list") | None => rgp::list(),
            Some("capture") => {
                let rest: Vec<String> = cmd[1..].iter().skip_while(|a| *a == "--").cloned().collect();
                rgp::capture(&rest)
            }
            Some("open") => rgp::open(cmd.get(1).map(String::as_str)),
            Some(x) => {
                eprintln!("nieznana komenda rgp: {x} (list | capture | open)");
                2
            }
        };
        std::process::exit(code);
    }

    let paths: Vec<DevicePath> = DevicePath::get_device_path_list()
        .into_iter()
        .filter(|d| d.is_amdgpu())
        .collect();
    let Some(path) = paths.get(opts.index).cloned() else {
        eprintln!("Nie znaleziono karty AMDGPU o indeksie {} (wykryto: {}).", opts.index, paths.len());
        std::process::exit(1);
    };
    let dev = match path.init() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Nie można otworzyć {} (kod {e}). Czy masz dostęp do /dev/dri?", path.render.display());
            std::process::exit(1);
        }
    };
    let Some(mut app) = AppAmdgpuTop::new(dev, path.clone(), &AppOption::default()) else {
        eprintln!("amdgpu_top nie zdołał zainicjować urządzenia.");
        std::process::exit(1);
    };

    app.update(Duration::ZERO);

    if let Some(secs) = opts.watch {
        let interval = Duration::from_secs_f32(secs);
        loop {
            let t = Instant::now();
            let text = render(&mut app, &opts, interval, true);
            print!("\x1b[H\x1b[2J{text}");
            let _ = std::io::Write::flush(&mut std::io::stdout());
            std::thread::sleep(interval.saturating_sub(t.elapsed()));
            app.update(interval);
        }
    } else {
        let sample = if opts.fast { Duration::ZERO } else { Duration::from_millis(1000) };
        if !sample.is_zero() {
            std::thread::sleep(sample);
            app.update(sample);
        }
        print!("{}", render(&mut app, &opts, sample, false));
    }
}

fn want(opts: &Opts, id: &str, watching: bool) -> bool {
    if opts.skip.iter().any(|s| s == id) {
        return false;
    }
    match &opts.only {
        Some(list) => list.iter().any(|s| s == id),
        // amd-smi to kilka procesów Pythona – w trybie watch tylko na życzenie.
        None => !(watching && id == "amdsmi"),
    }
}

fn render(app: &mut AppAmdgpuTop, opts: &Opts, interval: Duration, watching: bool) -> String {
    let mut o = Out::new();
    let drm = app.get_drm_version_struct().map(|d| (d.version_major, d.version_minor, d.version_patchlevel));
    let card_name = app
        .device_path
        .card
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    let title = format!(" {} ", app.device_info.marketing_name);
    o.raw(format!(
        "{}{}{}",
        ui::bold("▌"),
        ui::cyan(&title),
        ui::dim(&format!(
            "  {}  ·  {}",
            app.device_info.pci_bus,
            if watching { format!("odświeżanie co {:.1}s  (Ctrl+C = wyjście)", interval.as_secs_f32()) } else { "migawka".into() }
        ))
    ));

    for (id, _) in SECTIONS {
        if !want(opts, id, watching) {
            continue;
        }
        match *id {
            "overview" => overview(&mut o, app, drm),
            "live" => live(&mut o, app),
            "gpu" => gpu(&mut o, app),
            "memory" => memory(&mut o, app),
            "clocks" => {
                o.section("Zegary – tabele DPM");
                extra::dpm_tables(&mut o, &app.device_info.sysfs_path);
            }
            "power" => {
                o.section("Zarządzanie energią");
                extra::power_profiles(&mut o, &app.device_info.sysfs_path);
                extra::overdrive(&mut o, &app.device_info.sysfs_path);
                extra::hwmon_all(&mut o, &app.device_info.sysfs_path);
            }
            "metrics" => metrics(&mut o, app),
            "pci" => {
                o.section("PCI i magistrala");
                extra::pci_details(&mut o, &app.device_info.sysfs_path);
            }
            "caches" => caches(&mut o, app),
            "media" => media(&mut o, app),
            "ip" => ip(&mut o, app),
            "firmware" => firmware(&mut o, app),
            "vbios" => vbios(&mut o, app),
            "displays" => displays(&mut o, app, &card_name),
            "processes" => processes(&mut o, app, opts.fast && !watching),
            "ras" => ras(&mut o, app),
            "cpu" => cpu(&mut o, app),
            "driver" => {
                o.section("Sterownik");
                extra::driver_state(&mut o, &app.device_info.sysfs_path);
                extra::module_params(&mut o);
            }
            "amdsmi" => {
                o.section("AMD SMI (amd-smi)");
                amdsmi::section(&mut o, &app.device_info.pci_bus.to_string());
            }
            "rgp" => {
                o.section("Radeon GPU Profiler");
                rgp::section(&mut o, &app.device_info.sysfs_path);
            }
            _ => {}
        }
    }
    o.buf
}

// ───────────────────────────── sekcje ─────────────────────────────

fn overview(o: &mut Out, app: &AppAmdgpuTop, drm: Option<(i32, i32, i32)>) {
    let i = &app.device_info;
    let e = &i.ext_info;
    o.section("Identyfikacja");
    o.kv("Nazwa", &i.marketing_name);
    o.kv("Typ", if i.is_apu { "APU (zintegrowana)" } else { "dGPU (dyskretna)" });
    o.kv("Rodzina / ASIC", format!("{} / {}", e.get_family_name(), i.asic_name));
    o.kv("Klasa układu", e.get_chip_class());
    o.kv_opt("Cel GFX (LLVM/ROCm)", i.gfx_target_version.as_ref());
    o.kv("Device ID . Rev ID", format!("{:#06X} . {:#04X}", e.device_id(), e.pci_rev_id()));
    o.kv("Adres PCI", i.pci_bus);
    o.kv("Węzły urządzenia", format!("{}  {}", app.device_path.card.display(), app.device_path.render.display()));
    if let Some((a, b, c)) = drm {
        o.kv("Wersja DRM amdgpu", format!("{a}.{b}.{c}"));
    }
    o.kv_opt("Wersja ROCm", libamdgpu_top::get_rocm_version());
    o.kv("Obsługa gpu_metrics", if i.supports_gpu_metrics { "tak" } else { "nie" });
    if let Some(v) = i.smu_ip_version {
        o.kv("Wersja SMU (PM)", format!("{}.{}.{}", v.0, v.1, v.2));
    }
    o.kv_opt("Wersja firmware SMC", i.smc_fw_version.map(|v| format!("{v:#X}")));
    if i.has_npu {
        o.kv("NPU", "tak");
    }
}

fn live(o: &mut Out, app: &AppAmdgpuTop) {
    o.section("Na żywo");
    let act = &app.stat.activity;
    for (label, v) in [("GFX", act.gfx), ("Pamięć (UMC)", act.umc), ("Media (VCN)", act.media)] {
        if let Some(v) = v {
            o.kv(label, ui::bar(v as f32, 28));
        }
    }
    extra::busy_counters(o, &app.device_info.sysfs_path);

    let Some(s) = &app.stat.sensors else {
        o.note("czujniki niedostępne (karta uśpiona?)");
        return;
    };
    o.blank();
    o.sub("Zegary");
    o.kv_opt("GFX (SCLK)", s.sclk.map(|v| format!("{v} MHz (zakres {}–{})", app.device_info.min_gpu_clk, app.device_info.max_gpu_clk)));
    o.kv_opt("Pamięć (MCLK)", s.mclk.map(|v| format!("{v} MHz (zakres {}–{})", app.device_info.min_mem_clk, app.device_info.max_mem_clk)));
    for (label, f) in [("Fabric (FCLK)", s.fclk_dpm.clone()), ("SoC (SOCCLK)", DpmClockRange::from_sysfs(DpmClockType::SOCCLK, &s.sysfs_path))] {
        if let Some(f) = f {
            o.kv(label, format!("{} MHz (zakres {}–{})", f.current_mhz, f.min_mhz, f.max_mhz));
        }
    }

    o.blank();
    o.sub("Temperatury");
    for t in [&s.edge_temp, &s.junction_temp, &s.memory_temp].into_iter().flatten() {
        let mut v = format!("{} °C", t.current);
        if let Some(c) = t.critical {
            v.push_str(&ui::dim(&format!("   krytyczna {c} °C")));
        }
        if let Some(c) = t.emergency {
            v.push_str(&ui::dim(&format!("   awaryjna {c} °C")));
        }
        let pct = t.critical.map(|c| t.current as f32 * 100.0 / c.max(1) as f32);
        o.kv(&format!("{}", t.type_), match pct {
            Some(p) => format!("{} {}", ui::by_pct(p, &format!("{:>3} °C", t.current)), v.split_once("   ").map(|x| format!("  {}", x.1)).unwrap_or_default()),
            None => v,
        });
    }
    o.kv_opt("CPU Tctl", s.tctl.map(|v| format!("{} °C", v / 1000)));

    o.blank();
    o.sub("Moc i napięcia");
    for p in [&s.average_power, &s.input_power].into_iter().flatten() {
        o.kv(&format!("Moc ({})", p.type_), format!("{} W", p.value));
    }
    if let Some(c) = &s.power_cap {
        o.kv("Limit mocy", format!("{} W  (zakres {}–{} W, domyślny {} W)", c.current, c.min, c.max, c.default));
    }
    o.kv_opt("Napięcie GFX (VDDGFX)", s.vddgfx.map(|v| format!("{v} mV")));
    o.kv_opt("Napięcie NB (VDDNB)", s.vddnb.map(|v| format!("{v} mV")));
    o.kv_opt("Profil mocy", s.power_profile.as_ref().map(|p| p.to_string()));
    o.kv_opt("Stan zasilania PCI", s.pci_power_state.as_ref());

    if s.fan_rpm.is_some() || s.fan_max_rpm.is_some() {
        o.blank();
        o.sub("Wentylator");
        if let Some(r) = s.fan_rpm {
            let pct = s.fan_max_rpm.map(|m| r as f32 * 100.0 / m.max(1) as f32);
            o.kv("Obroty", match pct {
                Some(p) => format!("{r} RPM  {}", ui::bar(p, 16)),
                None => format!("{r} RPM"),
            });
        }
        o.kv_opt("Obroty maks.", s.fan_max_rpm.map(|v| format!("{v} RPM")));
    }

    let links = [
        ("Bieżące łącze", &s.current_link),
        ("DPM min", &s.min_dpm_link),
        ("DPM maks.", &s.max_dpm_link),
        ("Maks. karty", &s.max_gpu_link),
        ("Maks. systemu", &s.max_system_link),
    ];
    if links.iter().any(|(_, l)| l.is_some()) {
        o.blank();
        o.sub("PCIe (wg DPM)");
        for (label, l) in links {
            if let Some(l) = l {
                o.kv(label, format!("Gen{} x{}", l.r#gen, l.width));
            }
        }
    }
}

fn gpu(o: &mut Out, app: &AppAmdgpuTop) {
    let i = &app.device_info;
    let e = &i.ext_info;
    o.section("Architektura i obliczenia");
    o.kv("Shader Engines (SE)", e.max_se());
    o.kv("Shader Arrays / SE", e.max_sa_per_se());
    let (hi, lo) = (e.get_max_good_cu_per_sa(), e.get_min_good_cu_per_sa());
    if hi != lo {
        o.kv("CU / SA", format!("{hi} i {lo} (niejednolite – część CU wyłączona)"));
    } else {
        o.kv("CU / SA", hi);
    }
    o.kv("Compute Units (aktywne)", e.cu_active_number());
    let rop = e.calc_rop_count();
    o.kv(
        if i.asic_name.rbplus_allowed() { "Render Backends+ (RB+)" } else { "Render Backends (RB)" },
        format!("{} ({rop} ROP)", e.rb_pipes()),
    );
    o.blank();
    o.kv("Zegar GPU", format!("{}–{} MHz", i.min_gpu_clk, i.max_gpu_clk));
    o.kv_opt("Zegar GPU (OC maks.)", i.max_od_gpu_clk.map(|v| format!("{v} MHz")));
    o.kv("FP32 szczytowo", format!("{} GFLOPS", e.peak_gflops()));
    o.kv("Fill-rate szczytowy", format!("{} GP/s", rop * i.max_gpu_clk / 1000));
    o.kv("Przybliżone TMU", format!("{} (4/CU)", e.cu_active_number() * 4));
}

fn memory(o: &mut Out, app: &AppAmdgpuTop) {
    let i = &app.device_info;
    let e = &i.ext_info;
    o.section("Pamięć");
    o.kv("Typ", e.get_vram_type());
    o.kv("Szerokość magistrali", format!("{}-bit", e.vram_bit_width));
    o.kv_opt("Producent", i.memory_vendor.as_ref());
    o.kv("Zegar pamięci", format!("{}–{} MHz", i.min_mem_clk, i.max_mem_clk));
    o.kv_opt("Zegar pamięci (OC maks.)", i.max_od_mem_clk.map(|v| format!("{v} MHz")));
    o.kv("Przepustowość szczytowa", format!("{} GB/s", e.peak_memory_bw_gb()));
    o.kv("Resizable BAR", if i.resizable_bar { ui::green("włączony") } else { ui::yellow("wyłączony") });
    o.kv("ECC", if i.ecc_memory { "tak" } else { "nie" });
    o.blank();

    let m = &app.stat.vram_usage.0;
    let mut rows = vec![vec!["PULA".into(), "UŻYCIE".into(), "".into(), "UŻYTECZNE".into(), "RAZEM".into(), "MAKS. ALOKACJA".into()]];
    for (label, h) in [("VRAM", &m.vram), ("VRAM widoczny dla CPU", &m.cpu_accessible_vram), ("GTT (pamięć systemowa)", &m.gtt)] {
        let pct = h.heap_usage as f32 * 100.0 / h.usable_heap_size.max(1) as f32;
        rows.push(vec![
            label.into(),
            ui::bytes(h.heap_usage),
            ui::bar(pct, 14),
            ui::bytes(h.usable_heap_size),
            ui::bytes(h.total_heap_size),
            ui::bytes(h.max_allocation),
        ]);
    }
    o.raw(ui::table(&rows, "  ").trim_end());
    o.blank();
    extra::extra_memory(o, &i.sysfs_path);
}

fn metrics(o: &mut Out, app: &AppAmdgpuTop) {
    o.section("gpu_metrics (telemetria SMU)");
    let Some(m) = &app.stat.metrics else {
        o.note("niedostępne na tej karcie/sterowniku");
        return;
    };
    let Some(h) = m.get_header() else {
        o.note("nierozpoznany format tabeli");
        return;
    };
    o.kv("Wersja tabeli", format!("v{}.{}  ({} B)", h.format_revision, h.content_revision, h.structure_size));

    // v1 podaje °C i W, v2+ – centy °C i mW.
    let v1 = h.format_revision == 1;
    let t = move |v: u16| if v1 { format!("{v} °C") } else { format!("{:.1} °C", v as f32 / 100.0) };
    let w16 = move |v: u16| if v1 { format!("{v} W") } else { format!("{:.2} W", v as f32 / 1000.0) };
    let w32 = move |v: u32| if v1 { format!("{v} W") } else { format!("{:.2} W", v as f32 / 1000.0) };
    let mhz = |v: u16| format!("{v} MHz");
    macro_rules! clk {
        ($label:expr, $get:ident) => {
            if let Some(v) = m.$get() {
                if !v.is_max() && v >= 20 { o.kv($label, mhz(v)); }
            }
        };
    }
    let pct = |v: u16| ui::bar(v as f32, 20);
    let mv = |v: u16| format!("{v} mV");
    let ma = |v: u16| format!("{v} mA");

    macro_rules! line {
        ($label:expr, $get:ident, $fmt:expr) => {
            if let Some(v) = m.$get() {
                if !v.is_max() { o.kv($label, ($fmt)(v)); }
            }
        };
    }
    macro_rules! list {
        ($label:expr, $get:ident, $fmt:expr) => {
            if let Some(v) = m.$get() {
                let v: Vec<String> = v.into_iter().filter(|x| *x != u16::MAX).map($fmt).collect();
                if !v.is_empty() { o.kv($label, v.join("  ")); }
            }
        };
    }

    o.sub("Temperatury");
    line!("Edge", get_temperature_edge, t);
    line!("Hotspot", get_temperature_hotspot, t);
    line!("Pamięć", get_temperature_mem, t);
    line!("VR GFX", get_temperature_vrgfx, t);
    line!("VR SoC", get_temperature_vrsoc, t);
    line!("VR Mem", get_temperature_vrmem, t);
    line!("GFX", get_temperature_gfx, t);
    line!("SoC", get_temperature_soc, t);
    line!("Skin", get_temperature_skin, t);
    list!("Rdzenie CPU", get_temperature_core, t);
    list!("L3", get_temperature_l3, t);
    line!("Średnia GFX", get_average_temperature_gfx, t);
    line!("Średnia SoC", get_average_temperature_soc, t);

    o.sub("Aktywność");
    line!("GFX", get_average_gfx_activity, pct);
    line!("UMC (pamięć)", get_average_umc_activity, pct);
    line!("Multimedia", get_average_mm_activity, pct);
    list!("IPU/NPU", get_average_ipu_activity, pct);
    list!("Rdzenie CPU C0", get_average_core_c0_activity, |v: u16| format!("{:.0}%", v as f32 / 100.0));
    line!("DRAM odczyt", get_average_dram_reads, |v: u16| format!("{v} MB/s"));
    line!("DRAM zapis", get_average_dram_writes, |v: u16| format!("{v} MB/s"));

    o.sub("Moc");
    line!("Socket (średnia)", get_average_socket_power, w32);
    line!("Socket (bieżąca)", get_current_socket_power, w16);
    line!("CPU", get_average_cpu_power, w16);
    line!("SoC", get_average_soc_power, w16);
    line!("GFX", get_average_gfx_power, w16);
    line!("GFX (32 bit)", get_average_gfx_power_u32, w32);
    line!("APU", get_average_apu_power, w32);
    line!("dGPU", get_average_dgpu_power, w32);
    line!("System", get_average_sys_power, w16);
    line!("Wszystkie rdzenie", get_average_all_core_power, w32);
    list!("Rdzenie CPU", get_average_core_power, w16);
    line!("Limit STAPM", get_stapm_power_limit, w16);
    line!("Bieżący limit STAPM", get_current_stapm_power_limit, w16);

    o.sub("Napięcia i prądy");
    line!("SoC", get_voltage_soc, mv);
    line!("GFX", get_voltage_gfx, mv);
    line!("Pamięć", get_voltage_mem, mv);
    line!("CPU (średnie)", get_average_cpu_voltage, mv);
    line!("SoC (średnie)", get_average_soc_voltage, mv);
    line!("GFX (średnie)", get_average_gfx_voltage, mv);
    line!("Prąd CPU", get_average_cpu_current, ma);
    line!("Prąd SoC", get_average_soc_current, ma);
    line!("Prąd GFX", get_average_gfx_current, ma);

    o.sub("Zegary");
    clk!("GFX (średni)", get_average_gfxclk_frequency);
    clk!("SoC (średni)", get_average_socclk_frequency);
    clk!("UCLK (średni)", get_average_uclk_frequency);
    clk!("FCLK (średni)", get_average_fclk_frequency);
    clk!("VCLK (średni)", get_average_vclk_frequency);
    clk!("DCLK (średni)", get_average_dclk_frequency);
    clk!("VCLK1 (średni)", get_average_vclk1_frequency);
    clk!("DCLK1 (średni)", get_average_dclk1_frequency);
    clk!("VPE (średni)", get_average_vpeclk_frequency);
    clk!("GFX (bieżący)", get_current_gfxclk);
    clk!("SoC (bieżący)", get_current_socclk);
    clk!("UCLK (bieżący)", get_current_uclk);
    clk!("FCLK (bieżący)", get_current_fclk);
    clk!("VCLK (bieżący)", get_current_vclk);
    clk!("DCLK (bieżący)", get_current_dclk);
    list!("Rdzenie CPU", get_current_coreclk, mhz);
    list!("L3", get_current_l3clk, mhz);
    clk!("Maks. rdzenia CPU", get_current_core_maxfreq);
    clk!("Maks. GFX", get_current_gfx_maxfreq);

    o.sub("Wentylator i PCIe");
    line!("Obroty", get_current_fan_speed, |v: u16| format!("{v} RPM"));
    if let Some(v) = m.get_fan_pwm() { if v != 0 && !v.is_max() { o.kv("PWM", v); } }
    line!("Szerokość PCIe", get_pcie_link_width, |v: u16| format!("x{v}"));
    line!("Prędkość PCIe", get_pcie_link_speed, |v: u16| format!("{:.1} GT/s", v as f32 / 10.0));

    o.sub("Throttling");
    if let Some(ts) = m.get_throttle_status_info() {
        if ts.is_zero() {
            o.kv("Status", ui::green("brak ograniczeń"));
        } else {
            o.kv("Aktywne ograniczenia", ui::yellow(&format!("{:?}", ts.get_all_throttler_type())));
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
    line!("Licznik zegara systemu", get_system_clock_counter, |v: u64| v.to_string());
}

/// Wartość „niewspierane” w tabelach gpu_metrics to maksimum typu.
trait Max {
    fn is_max(&self) -> bool;
}
macro_rules! impl_max { ($($t:ty),*) => { $(impl Max for $t { fn is_max(&self) -> bool { *self == <$t>::MAX || *self == u16::MAX as $t } })* } }
impl_max!(u16, u32, u64);

fn caches(o: &mut Out, app: &AppAmdgpuTop) {
    let i = &app.device_info;
    o.section("Pamięci podręczne");
    o.kv("L1 (na CU)", format!("{} KiB", i.l1_cache_size_kib_per_cu));
    if i.gl1_cache_size_kib_per_sa > 0 {
        o.kv("GL1 (na SA)", format!("{} KiB", i.gl1_cache_size_kib_per_sa));
    }
    o.kv("L2", format!("{} KiB  ({} banków)", i.total_l2_cache_size_kib, i.actual_num_tcc_blocks));
    if i.total_l3_cache_size_mib > 0 {
        o.kv("L3 (Infinity Cache)", format!("{} MiB", i.total_l3_cache_size_mib));
    }
}

fn media(o: &mut Out, app: &AppAmdgpuTop) {
    let i = &app.device_info;
    o.section("Kodeki wideo");
    let (Some(dec), Some(enc)) = (&i.decode, &i.encode) else {
        o.note("brak informacji o kodekach");
        return;
    };
    let f = |c: Option<(u32, u32)>| -> String {
        match c {
            Some((w, h)) => format!("{w}×{h}"),
            None => ui::dim("—"),
        }
    };
    let mut rows = vec![vec!["KODEK".into(), "DEKODOWANIE".into(), "KODOWANIE".into()]];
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
        rows.push(vec![codec.to_string(), f(d), f(e)]);
    }
    o.raw(ui::table(&rows, "  ").trim_end());
}

fn ip(o: &mut Out, app: &AppAmdgpuTop) {
    let i = &app.device_info;
    o.section("Bloki IP");
    let mut rows = vec![vec!["BLOK".into(), "LICZBA".into(), "WERSJA".into(), "KOLEJKI".into()]];
    for h in &i.hw_ip_info_list {
        rows.push(vec![
            h.ip_type.to_string(),
            h.count.to_string(),
            format!("{}.{}", h.info.hw_ip_version_major, h.info.hw_ip_version_minor),
            h.info.num_queues().to_string(),
        ]);
    }
    o.sub("Hardware IP (ioctl)");
    o.raw(ui::table(&rows, "    ").trim_end());

    for die in &i.ip_die_entries {
        o.sub(&format!("IP discovery, die {}", die.die_id));
        let mut rows = vec![vec!["IP".into(), "INST.".into(), "WERSJA".into()]];
        for ip in &die.ip_hw_ids {
            let Some(first) = ip.instances.first() else { continue };
            rows.push(vec![
                ip.hw_id.to_string(),
                ip.instances.len().to_string(),
                format!("{}.{}.{}", first.major, first.minor, first.revision),
            ]);
        }
        // w dwóch kolumnach obok siebie, żeby nie wydłużać wyjścia
        let half = rows.len().div_ceil(2).max(2);
        let (a, b) = rows.split_at(half);
        let left = ui::table(a, "    ");
        let right = ui::table(&std::iter::once(rows[0].clone()).chain(b.iter().cloned()).collect::<Vec<_>>(), "");
        let (ll, rl): (Vec<_>, Vec<_>) = (left.lines().collect(), right.lines().collect());
        let lw = ll.iter().map(|l| visible_len(l)).max().unwrap_or(0);
        for (n, l) in ll.iter().enumerate() {
            let pad = " ".repeat(lw.saturating_sub(visible_len(l)) + 4);
            match (n, rl.get(n)) {
                (_, Some(r)) if b.len() > 0 => o.raw(format!("{l}{pad}{r}")),
                _ => o.raw(l),
            }
        }
    }
}

fn visible_len(s: &str) -> usize {
    let mut n = 0;
    let mut esc = false;
    for c in s.chars() {
        if esc {
            if c == 'm' { esc = false; }
        } else if c == '\x1b' {
            esc = true;
        } else {
            n += 1;
        }
    }
    n
}

fn firmware(o: &mut Out, app: &AppAmdgpuTop) {
    let i = &app.device_info;
    o.section("Firmware");
    let mut rows = vec![vec!["KOMPONENT".into(), "WERSJA".into(), "FEATURE".into()]];
    for fw in &i.fw_versions {
        if fw.version == 0 {
            continue;
        }
        let mec2 = (fw.ip_instance, fw.index) == (0, 1) && fw.fw_type.to_string() == "GFX_MEC";
        let name = if mec2 { "GFX_MEC2".to_string() } else { fw.fw_type.to_string() };
        rows.push(vec![name, format!("{:#X}", fw.version), fw.feature.to_string()]);
    }
    o.raw(ui::table(&rows, "  ").trim_end());
    o.blank();
    extra::firmware_dir(o, &i.sysfs_path);
}

fn vbios(o: &mut Out, app: &AppAmdgpuTop) {
    o.section("VBIOS");
    match &app.device_info.vbios {
        Some(v) => {
            o.kv("Nazwa", &v.name);
            o.kv("Numer części", &v.pn);
            o.kv("Wersja", &v.ver);
            o.kv("Data", &v.date);
            o.kv("Rozmiar", ui::bytes(v.size as u64));
        }
        None => o.note("brak danych VBIOS"),
    }
}

fn displays(o: &mut Out, app: &AppAmdgpuTop, card_name: &str) {
    o.section("Wyświetlacze");
    extra::print_displays(o, card_name);
    extra::backlight(o);

    // Właściwości złączy z libdrm (aktywne tryby, max bpc, VRR, HDCP…)
    let interesting = [
        "max bpc", "vrr_capable", "Colorspace", "Broadcast RGB", "link-status", "audio",
        "scaling mode", "panel orientation", "abm level", "content type", "Content Protection",
        "HDCP Content Type", "underscan", "non-desktop", "privacy-screen sw-state",
    ];
    for c in libamdgpu_top::connector_info(&app.device_path) {
        if c.connection.to_string() != "Connected" {
            continue;
        }
        let mut shown = Vec::new();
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
            shown.push(format!("{}={}", p.name, val));
        }
        if !shown.is_empty() {
            o.sub(&format!("Właściwości {}-{} (libdrm)", c.connector_type, c.connector_type_id));
            for chunk in shown.chunks(3) {
                o.raw(format!("    {}", chunk.join("   ")));
            }
        }
    }
}

fn processes(o: &mut Out, app: &AppAmdgpuTop, fast: bool) {
    o.section("Procesy używające GPU (fdinfo)");
    let procs = &app.stat.fdinfo.proc_usage;
    if procs.is_empty() {
        o.note("żaden widoczny proces nie używa karty");
        return;
    }
    let pct = |v: i64| if fast { ui::dim("—") } else { format!("{v}%") };
    let mut rows = vec![vec![
        "PID".into(), "PROCES".into(), "VRAM".into(), "GTT".into(), "GFX".into(), "COMPUTE".into(), "DMA".into(), "MEDIA".into(), "CPU".into(),
    ]];
    let mut list: Vec<_> = procs.iter().collect();
    list.sort_by_key(|p| std::cmp::Reverse((p.usage.gfx + p.usage.compute, p.usage.vram_usage)));
    for p in list {
        let u = &p.usage;
        rows.push(vec![
            p.pid.to_string(),
            p.name.clone(),
            ui::kib(u.vram_usage),
            ui::kib(u.gtt_usage),
            pct(u.gfx),
            pct(u.compute),
            pct(u.dma),
            pct(u.media.max(u.vcn_unified)),
            pct(u.cpu),
        ]);
    }
    o.raw(ui::table(&rows, "  ").trim_end());
}

fn ras(o: &mut Out, app: &AppAmdgpuTop) {
    o.section("ECC / RAS");
    o.kv("ECC w pamięci", if app.device_info.ecc_memory { "tak" } else { "nie" });
    if let Some(e) = &app.stat.memory_error_count {
        o.kv("Błędy UMC skorygowane", e.corrected);
        o.kv("Błędy UMC nieskorygowane", e.uncorrected);
    }
    let mask = PpFeatureMask::get_all_enabled_feature();
    if !mask.is_empty() {
        o.sub("pp_feature_mask – włączone funkcje zarządzania energią");
        let s = format!("{mask:?}");
        let names: Vec<String> = s
            .trim_matches(|c| c == '[' || c == ']')
            .split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect();
        for chunk in names.chunks(3) {
            o.raw(format!("    {}", chunk.iter().map(|n| format!("{n:<32}")).collect::<String>().trim_end()));
        }
    }
}

fn cpu(o: &mut Out, app: &AppAmdgpuTop) {
    let Some(s) = &app.stat.sensors else { return };
    if s.all_cpu_core_freq_info.is_empty() {
        return;
    }
    o.section("Rdzenie CPU (APU)");
    let mut rows = vec![vec!["RDZEŃ".into(), "MIN".into(), "AKTUALNA".into(), "MAKS.".into(), "".into()]];
    for f in &s.all_cpu_core_freq_info {
        let pct = f.cur as f32 * 100.0 / f.max.max(1) as f32;
        rows.push(vec![
            format!("{}", f.core_id),
            format!("{} MHz", f.min),
            format!("{} MHz", f.cur),
            format!("{} MHz", f.max),
            ui::bar(pct, 12),
        ]);
    }
    o.raw(ui::table(&rows, "  ").trim_end());
}
