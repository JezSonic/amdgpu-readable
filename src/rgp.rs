//! Integration with the Radeon GPU Profiler (RGP).
//!
//! RGP is a GUI for analyzing `.rgp` files, not a live data source, so the integration:
//!  * detects the tools (RGP, Radeon Developer Panel/Service),
//!  * takes captures through the Mesa RADV driver (`MESA_VK_TRACE=rgp`),
//!  * lists the captures and opens them in RGP.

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
        0..=59 => format!("{s}s ago"),
        60..=3599 => format!("{}min ago", s / 60),
        3600..=86399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86400),
    }
}

pub fn section(o: &mut Out, sysfs: &Path) {
    for (name, bins) in BINS {
        let found = bins.iter().find_map(|b| which(b));
        match found {
            Some(p) => o.kv(name, ui::green(&format!("✔ {}", p.display()))),
            None => o.kv(name, ui::dim("✘ not installed")),
        }
    }
    if rgp_binary().is_none() {
        o.note("install: nix shell nixpkgs#rgp");
    }

    // Is the Vulkan driver RADV? Only it can capture with `MESA_VK_TRACE=rgp` without the Radeon Developer Panel.
    let icd = std::fs::read_dir("/run/opengl-driver/share/vulkan/icd.d")
        .ok()
        .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect::<Vec<_>>())
        .unwrap_or_default();
    if icd.iter().any(|n| n.contains("radeon")) {
        o.kv("Vulkan ICD", ui::green("RADV (Mesa) - supports MESA_VK_TRACE=rgp"));
    } else if !icd.is_empty() {
        o.kv("Vulkan ICD", icd.join(", "));
    }
    o.kv("MESA_VK_TRACE (env)", std::env::var("MESA_VK_TRACE").unwrap_or_else(|_| ui::dim("not set")));

    let level = extra::read(sysfs.join("power_dpm_force_performance_level")).unwrap_or_default();
    if !level.is_empty() {
        let ok = level == "profile_peak";
        o.kv(
            "Clocks for profiling",
            if ok {
                ui::green("profile_peak (fixed clocks ✔)")
            } else {
                ui::yellow(&format!("{level} - set profile_peak for reliable results"))
            },
        );
        if !ok {
            o.note(&format!("echo profile_peak | sudo tee {}/power_dpm_force_performance_level", sysfs.display()));
        }
    }

    let caps = captures();
    if caps.is_empty() {
        o.note("no .rgp captures  →  amdgpu-readable rgp capture -- <vulkan-program>");
    } else {
        o.sub(&format!("Captures .rgp ({})", caps.len()));
        for c in caps.iter().take(8) {
            o.raw(format!("    {:<60} {:>9}  {}", c.path.display(), ui::bytes(c.size), ui::dim(&age(c.modified))));
        }
        if caps.len() > 8 {
            o.note(&format!("… and {} older", caps.len() - 8));
        }
    }
}

/// `rgp capture -- cmd args…`: runs a program with RADV tracing enabled and prints new files.
pub fn capture(cmd: &[String]) -> i32 {
    if cmd.is_empty() {
        eprintln!("usage: amdgpu-readable rgp capture -- <program> [args]");
        return 2;
    }
    let before: std::collections::HashSet<PathBuf> = captures().into_iter().map(|c| c.path).collect();
    eprintln!("▶ MESA_VK_TRACE=rgp {}", cmd.join(" "));
    let status = Command::new(&cmd[0])
        .args(&cmd[1..])
        .env("MESA_VK_TRACE", "rgp")
        .status();
    match status {
        Ok(s) => eprintln!("program exited: {s}"),
        Err(e) => {
            eprintln!("failed to start {}: {e}", cmd[0]);
            return 1;
        }
    }
    let new: Vec<_> = captures().into_iter().filter(|c| !before.contains(&c.path)).collect();
    if new.is_empty() {
        eprintln!("No .rgp file was created. Check that the program uses Vulkan through RADV");
        eprintln!("(see MESA_VK_TRACE_FRAME and MESA_VK_TRACE_TRIGGER in the Mesa RADV documentation).");
        return 1;
    }
    for c in &new {
        println!("{}  ({})", c.path.display(), ui::bytes(c.size));
    }
    0
}

/// `rgp open [file]`: opens a file (the newest one by default) in RGP.
pub fn open(file: Option<&str>) -> i32 {
    let Some(bin) = rgp_binary() else {
        eprintln!("RadeonGPUProfiler not found in PATH (nix shell nixpkgs#rgp).");
        return 1;
    };
    let path = match file {
        Some(f) => PathBuf::from(f),
        None => match captures().into_iter().next() {
            Some(c) => c.path,
            None => {
                eprintln!("No .rgp files to open.");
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
        println!("no .rgp files");
        return 0;
    }
    for c in caps {
        println!("{}  {}  {}", c.path.display(), ui::bytes(c.size), age(c.modified));
    }
    0
}
