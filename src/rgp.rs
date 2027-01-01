//! Integracja z Radeon GPU Profilerem (RGP).
//!
//! RGP to GUI do analizy plików `.rgp`, a nie źródło danych na żywo, więc integracja polega na:
//!  * wykryciu narzędzi (RGP, Radeon Developer Panel/Service),
//!  * zrobieniu przechwycenia sterownikiem Mesa RADV (`MESA_VK_TRACE=rgp`),
//!  * wylistowaniu przechwyceń i otwarciu ich w RGP.

use crate::extra;
use crate::ui::{self, Out};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

const BINS: &[(&str, &[&str])] = &[
    ("Radeon GPU Profiler", &["RadeonGPUProfiler", "rgp"]),
    ("Radeon Developer Panel", &["RadeonDeveloperPanel"]),
    ("Radeon Developer Service", &["RadeonDeveloperService", "RadeonDeveloperServiceCLI"]),
];

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

pub fn rgp_binary() -> Option<PathBuf> {
    BINS[0].1.iter().find_map(|b| which(b))
}

fn search_dirs() -> Vec<PathBuf> {
    let mut v = vec![PathBuf::from("/tmp")];
    if let Ok(d) = std::env::var("TMPDIR") { v.push(d.into()); }
    if let Ok(d) = std::env::var("MESA_VK_TRACE_DIR") { v.push(d.into()); }
    if let Ok(h) = std::env::var("HOME") {
        v.push(Path::new(&h).to_path_buf());
        v.push(Path::new(&h).join("Documents"));
    }
    if let Ok(c) = std::env::current_dir() { v.push(c); }
    v.sort();
    v.dedup();
    v
}

pub struct Capture {
    pub path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
}

pub fn captures() -> Vec<Capture> {
    let mut out = Vec::new();
    for d in search_dirs() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "rgp") {
                if let Ok(m) = e.metadata() {
                    out.push(Capture { path: p, size: m.len(), modified: m.modified().unwrap_or(SystemTime::UNIX_EPOCH) });
                }
            }
        }
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.modified));
    out
}

fn age(t: SystemTime) -> String {
    let s = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    match s {
        0..=59 => format!("{s}s temu"),
        60..=3599 => format!("{}min temu", s / 60),
        3600..=86399 => format!("{}h temu", s / 3600),
        _ => format!("{}d temu", s / 86400),
    }
}

pub fn section(o: &mut Out, sysfs: &Path) {
    for (name, bins) in BINS {
        let found = bins.iter().find_map(|b| which(b));
        match found {
            Some(p) => o.kv(name, ui::green(&format!("✔ {}", p.display()))),
            None => o.kv(name, ui::dim("✘ nie zainstalowano")),
        }
    }
    if rgp_binary().is_none() {
        o.note("zainstaluj: nix shell nixpkgs#rgp");
    }

    // Czy sterownik Vulkan to RADV (tylko on robi przechwycenia `MESA_VK_TRACE=rgp` bez Radeon Developer Panel).
    let icd = std::fs::read_dir("/run/opengl-driver/share/vulkan/icd.d")
        .ok()
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect::<Vec<_>>())
        .unwrap_or_default();
    if icd.iter().any(|n| n.contains("radeon")) {
        o.kv("Vulkan ICD", ui::green("RADV (Mesa) – obsługuje MESA_VK_TRACE=rgp"));
    } else if !icd.is_empty() {
        o.kv("Vulkan ICD", icd.join(", "));
    }
    o.kv("MESA_VK_TRACE (env)", std::env::var("MESA_VK_TRACE").unwrap_or_else(|_| ui::dim("nie ustawione")));

    let level = extra::read(sysfs.join("power_dpm_force_performance_level")).unwrap_or_default();
    if !level.is_empty() {
        let ok = level == "profile_peak";
        o.kv(
            "Zegary do profilowania",
            if ok {
                ui::green("profile_peak (stałe zegary ✔)")
            } else {
                ui::yellow(&format!("{level} – dla wiarygodnych wyników ustaw profile_peak"))
            },
        );
        if !ok {
            o.note(&format!("echo profile_peak | sudo tee {}/power_dpm_force_performance_level", sysfs.display()));
        }
    }

    let caps = captures();
    if caps.is_empty() {
        o.note("brak przechwyceń .rgp  →  amdgpu-readable rgp capture -- <program-vulkan>");
    } else {
        o.sub(&format!("Przechwycenia .rgp ({})", caps.len()));
        for c in caps.iter().take(8) {
            o.raw(format!("    {:<60} {:>9}  {}", c.path.display(), ui::bytes(c.size), ui::dim(&age(c.modified))));
        }
        if caps.len() > 8 {
            o.note(&format!("… i {} starszych", caps.len() - 8));
        }
    }
}

/// `rgp capture -- cmd args…`: uruchamia program z włączonym trace'em RADV i pokazuje nowe pliki.
pub fn capture(cmd: &[String]) -> i32 {
    if cmd.is_empty() {
        eprintln!("użycie: amdgpu-readable rgp capture -- <program> [argumenty]");
        return 2;
    }
    let before: std::collections::HashSet<PathBuf> = captures().into_iter().map(|c| c.path).collect();
    eprintln!("▶ MESA_VK_TRACE=rgp {}", cmd.join(" "));
    let status = Command::new(&cmd[0])
        .args(&cmd[1..])
        .env("MESA_VK_TRACE", "rgp")
        .status();
    match status {
        Ok(s) => eprintln!("program zakończył się: {s}"),
        Err(e) => {
            eprintln!("nie udało się uruchomić {}: {e}", cmd[0]);
            return 1;
        }
    }
    let new: Vec<_> = captures().into_iter().filter(|c| !before.contains(&c.path)).collect();
    if new.is_empty() {
        eprintln!("Nie powstał żaden plik .rgp. Sprawdź, czy program używa Vulkana przez RADV");
        eprintln!("(sterownik zapisuje capture przy pierwszej klatce/zamknięciu; szczegóły: MESA_VK_TRACE_FRAME, MESA_VK_TRACE_TRIGGER).");
        return 1;
    }
    for c in &new {
        println!("{}  ({})", c.path.display(), ui::bytes(c.size));
    }
    0
}

/// `rgp open [plik]`: otwiera plik (domyślnie najnowszy) w RGP.
pub fn open(file: Option<&str>) -> i32 {
    let Some(bin) = rgp_binary() else {
        eprintln!("Nie znaleziono RadeonGPUProfiler w PATH (nix shell nixpkgs#rgp).");
        return 1;
    };
    let path = match file {
        Some(f) => PathBuf::from(f),
        None => match captures().into_iter().next() {
            Some(c) => c.path,
            None => {
                eprintln!("Brak plików .rgp do otwarcia.");
                return 1;
            }
        },
    };
    eprintln!("▶ {} {}", bin.display(), path.display());
    match Command::new(bin).arg(&path).status() {
        Ok(s) if s.success() => 0,
        Ok(_) => 1,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

pub fn list() -> i32 {
    let caps = captures();
    if caps.is_empty() {
        println!("brak plików .rgp");
        return 0;
    }
    for c in caps {
        println!("{}  {}  {}", c.path.display(), ui::bytes(c.size), age(c.modified));
    }
    0
}
