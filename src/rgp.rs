//! Integration with the Radeon GPU Profiler (RGP).
//!
//! RGP is a GUI for analyzing `.rgp` files, not a live data source, so the integration:
//!  * detects the tools (RGP, Radeon Developer Panel/Service),
//!  * takes captures through the Mesa RADV driver (`MESA_VK_TRACE=rgp`),
//!  * lists the captures and opens them in RGP.

use crate::extra;
use crate::model::{Out, Tone, Value};
use crate::ui;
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
    if let Ok(h) = std::env::var("HOME") {
        v.push(Path::new(&h).to_path_buf());
        v.push(Path::new(&h).join("Documents"));
    }
    if let Ok(c) = std::env::current_dir() { v.push(c); }
    v.sort();
    v.dedup();
    v
}

#[derive(Clone)]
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

pub fn age(t: SystemTime) -> String {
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
            Some(p) => o.toned(name, format!("installed ({})", p.display()), Tone::Ok),
            None => o.toned(name, "not installed", Tone::Dim),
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
        o.toned("Vulkan ICD", "RADV (Mesa) - supports MESA_VK_TRACE=rgp", Tone::Ok);
    } else if !icd.is_empty() {
        o.kv("Vulkan ICD", icd.join(", "));
    }
    match std::env::var("MESA_VK_TRACE") {
        Ok(v) => o.kv("MESA_VK_TRACE (env)", v),
        Err(_) => o.toned("MESA_VK_TRACE (env)", "not set", Tone::Dim),
    }

    let level = extra::read(sysfs.join("power_dpm_force_performance_level")).unwrap_or_default();
    if !level.is_empty() {
        if level == "profile_peak" {
            o.toned("Clocks for profiling", "profile_peak (fixed clocks)", Tone::Ok);
        } else {
            o.toned("Clocks for profiling", format!("{level} - set profile_peak for reliable results"), Tone::Warn);
            o.note(&format!("echo profile_peak | sudo tee {}/power_dpm_force_performance_level", sysfs.display()));
        }
    }

    let caps = captures();
    if caps.is_empty() {
        o.note("no .rgp captures  -  run: amdgpu-readable rgp capture -- <vulkan-program>");
    } else {
        o.sub(&format!("Captures .rgp ({})", caps.len()));
        let rows = caps
            .iter()
            .take(12)
            .map(|c| vec![Value::text(c.path.display().to_string()), Value::text(ui::bytes(c.size)), Value::text(age(c.modified))])
            .collect();
        o.table(&["FILE", "SIZE", "AGE"], rows);
        if caps.len() > 12 {
            o.note(&format!("... and {} older", caps.len() - 12));
        }
    }
}

/// The Nix wrapper appends GUI libraries to `LD_LIBRARY_PATH` for *this* program. Programs we
/// start (RGP, the profiled application) must not inherit them, so restore the original value.
fn host_env(c: &mut Command) {
    if let Ok(orig) = std::env::var("AMDGPU_READABLE_HOST_LD_LIBRARY_PATH") {
        if orig.is_empty() {
            c.env_remove("LD_LIBRARY_PATH");
        } else {
            c.env("LD_LIBRARY_PATH", orig);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Profiler,
    Panel,
    Service,
}

pub fn tool_path(t: Tool) -> Option<PathBuf> {
    let idx = match t {
        Tool::Profiler => 0,
        Tool::Panel => 1,
        Tool::Service => 2,
    };
    BINS[idx].1.iter().find_map(|b| which(b))
}

/// Starts a GUI tool detached from us (optionally with a file to open).
pub fn spawn_tool(t: Tool, file: Option<&Path>) -> std::io::Result<()> {
    let path = tool_path(t).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "tool not found in PATH"))?;
    let mut c = Command::new(path);
    if let Some(f) = file {
        c.arg(f);
    }
    host_env(&mut c);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let mut child = c.spawn()?;
    // Reap it in the background so it does not stay a zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// How a capture is triggered. Mesa only writes a trace when one of these fires (or F1 on X11).
#[derive(Default)]
pub struct CaptureOpts {
    /// `MESA_VK_TRACE_FRAME`: capture this frame index.
    pub frame: Option<u32>,
    /// `MESA_VK_TRACE_PER_SUBMIT`: capture per queue submit (useful for compute-only workloads).
    pub per_submit: bool,
    /// `MESA_VK_TRACE_TRIGGER`: capture when this file is created.
    pub trigger: Option<String>,
}

const DEFAULT_FRAME: u32 = 100;

/// Builds the command that runs `cmd` with RADV tracing enabled, plus a human-readable
/// description of the environment it sets.
pub fn capture_command(o: &CaptureOpts, cmd: &[String]) -> (Command, String) {
    let mut c = Command::new(&cmd[0]);
    c.args(&cmd[1..]).env("MESA_VK_TRACE", "rgp");
    host_env(&mut c);
    // FRAME and TRIGGER are ignored by Mesa when PER_SUBMIT is enabled.
    let desc = if o.per_submit {
        c.env("MESA_VK_TRACE_PER_SUBMIT", "1");
        "MESA_VK_TRACE=rgp MESA_VK_TRACE_PER_SUBMIT=1".to_string()
    } else if let Some(t) = &o.trigger {
        c.env("MESA_VK_TRACE_TRIGGER", t);
        format!("MESA_VK_TRACE=rgp MESA_VK_TRACE_TRIGGER={t}")
    } else {
        let f = o.frame.unwrap_or(DEFAULT_FRAME);
        c.env("MESA_VK_TRACE_FRAME", f.to_string());
        format!("MESA_VK_TRACE=rgp MESA_VK_TRACE_FRAME={f}")
    };
    (c, desc)
}

/// Splits a command line into arguments, honouring single and double quotes.
pub fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote, mut any) = (Vec::new(), String::new(), None::<char>, false);
    for ch in s.chars() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"') | (None, '\'') => {
                quote = Some(ch);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if any || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `rgp capture [--frame N | --per-submit | --trigger FILE] -- cmd args…`: runs a program with
/// RADV tracing enabled and prints the new files. Per the Mesa docs, traces go to /tmp.
pub fn capture(o: &CaptureOpts, cmd: &[String]) -> i32 {
    if cmd.is_empty() {
        eprintln!("usage: amdgpu-readable rgp capture [--frame N | --per-submit | --trigger FILE] -- <program> [args]");
        return 2;
    }
    let before: std::collections::HashSet<PathBuf> = captures().into_iter().map(|c| c.path).collect();
    let (mut c, desc) = capture_command(o, cmd);
    eprintln!("▶ {desc} {}", cmd.join(" "));
    if let Some(t) = &o.trigger {
        if !o.per_submit {
            eprintln!("  create the file to take a capture:  touch {t}");
        }
    }
    match c.status() {
        Ok(s) => eprintln!("program exited: {s}"),
        Err(e) => {
            eprintln!("failed to start {}: {e}", cmd[0]);
            return 1;
        }
    }
    let new: Vec<_> = captures().into_iter().filter(|c| !before.contains(&c.path)).collect();
    if new.is_empty() {
        eprintln!("No .rgp file was created in /tmp. Check that the program renders at least the requested");
        eprintln!("frame through Vulkan/RADV, or use --trigger FILE / --per-submit.");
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
    let mut c = Command::new(bin);
    c.arg(&path);
    host_env(&mut c);
    match c.status() {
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
