//! amdgpu-readable - a readable version of `amdgpu_top -d` with extra data
//! (sysfs, EDID, processes, amd-smi, Radeon GPU Profiler), as text or as a native window.

mod amdsmi;
mod collect;
mod control;
mod extra;
#[cfg(feature = "gui")]
mod gui;
mod model;
mod rgp;
mod text;
mod ui;

use collect::{Options, SECTIONS};
use libamdgpu_top::{
    DevicePath,
    app::{AppAmdgpuTop, AppOption},
};
use std::io::IsTerminal;
use std::time::{Duration, Instant};

pub struct Opts {
    pub index: usize,
    pub watch: Option<f32>,
    pub only: Option<Vec<String>>,
    pub skip: Vec<String>,
    pub fast: bool,
    pub color: bool,
    pub gui: bool,
    pub screenshot: Option<String>,
    pub rgp_cmd: Option<Vec<String>>,
    pub sub_cmd: Option<(String, Vec<String>)>,
}

fn usage() {
    println!(
        "amdgpu-readable - a readable view of ALL information about your AMD GPU

USAGE:
  amdgpu-readable                      open the graphical window (default)
  amdgpu-readable --text [options]     print everything once, as text in the terminal
  amdgpu-readable rgp list
  amdgpu-readable rgp capture [--frame N | --per-submit | --trigger FILE] -- <vulkan-program>
  amdgpu-readable rgp open [file.rgp]
  amdgpu-readable ctl <caps|apply|status|reset|...>   fan/power/overclocking (see `ctl --help`)
  amdgpu-readable daemon                              the privileged control daemon (root)

OPTIONS:
  -g, --gui            open the graphical window (this is the default)
  -t, --text           print text in the terminal instead of opening the window
  -i, --index N        card index (default 0)
  -w, --watch [SECS]   text mode: refresh every SECS seconds (default 1)
      --only a,b       text mode: show only the listed sections
      --skip a,b       text mode: hide the listed sections
      --fast           text mode: do not wait for fdinfo sampling (no usage % for processes)
      --no-color       text mode: disable colors (also implied by NO_COLOR=1 or a pipe)
      --list-sections  list the sections
  -h, --help           show this help

Options that only make sense in the terminal (--watch, --only, --skip, --fast, --no-color) and
running without a graphical session (no WAYLAND_DISPLAY/DISPLAY) select text mode automatically."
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
        gui: false,
        screenshot: None,
        rgp_cmd: None,
        sub_cmd: None,
    };
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut explicit: Option<bool> = None; // Some(true) = --gui, Some(false) = --text
    let mut implies_text = false;
    let mut i = 0;
    let split = |s: &str| s.split(',').map(|x| x.trim().to_lowercase()).collect::<Vec<_>>();
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                usage();
                std::process::exit(0);
            }
            "--list-sections" => {
                for (id, _, d) in SECTIONS {
                    println!("{id:<10} {d}");
                }
                std::process::exit(0);
            }
            "-i" | "--index" => {
                i += 1;
                o.index = args.get(i).and_then(|s| s.parse().ok()).ok_or("--index needs a number")?;
            }
            "-w" | "--watch" => {
                let secs = args.get(i + 1).and_then(|s| s.parse::<f32>().ok());
                if secs.is_some() {
                    i += 1;
                }
                o.watch = Some(secs.unwrap_or(1.0).max(0.2));
                implies_text = true;
            }
            "--only" => {
                i += 1;
                o.only = Some(split(args.get(i).ok_or("--only needs a list")?));
                implies_text = true;
            }
            "--skip" => {
                i += 1;
                o.skip = split(args.get(i).ok_or("--skip needs a list")?);
                implies_text = true;
            }
            "--fast" => {
                o.fast = true;
                implies_text = true;
            }
            "--no-color" => {
                o.color = false;
                implies_text = true;
            }
            "-g" | "--gui" => explicit = Some(true),
            "-t" | "--text" | "--cli" => explicit = Some(false),
            // Developer option: save a screenshot of the GUI to a PNG file and exit.
            "--screenshot" => {
                i += 1;
                o.screenshot = Some(args.get(i).ok_or("--screenshot needs a file name")?.clone());
                explicit = Some(true);
            }
            "rgp" => {
                o.rgp_cmd = Some(args[i + 1..].to_vec());
                break;
            }
            "daemon" | "ctl" => {
                o.sub_cmd = Some((args[i].clone(), args[i + 1..].to_vec()));
                break;
            }
            other => return Err(format!("unknown option: {other} (see --help)")),
        }
        i += 1;
    }
    // The window is the default whenever it is built in and a graphical session is available.
    let have_display = std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
    o.gui = match explicit {
        Some(v) => v,
        None => cfg!(feature = "gui") && have_display && !implies_text && o.rgp_cmd.is_none() && o.sub_cmd.is_none(),
    };
    for name in o.only.iter().flatten().chain(o.skip.iter()) {
        if !SECTIONS.iter().any(|(id, _, _)| id == name) {
            return Err(format!("unknown section: {name} (see --list-sections)"));
        }
    }
    Ok(o)
}

/// Opens the card with the given index. Errors are reported as printable messages.
pub fn open_app(index: usize) -> Result<AppAmdgpuTop, String> {
    let paths: Vec<DevicePath> = DevicePath::get_device_path_list()
        .into_iter()
        .filter(|d| d.is_amdgpu())
        .collect();
    let path = paths
        .get(index)
        .cloned()
        .ok_or_else(|| format!("No AMDGPU card with index {index} found ({} detected).", paths.len()))?;
    let dev = path
        .init()
        .map_err(|e| format!("Cannot open {} (code {e}). Do you have access to /dev/dri?", path.render.display()))?;
    AppAmdgpuTop::new(dev, path, &AppOption::default())
        .ok_or_else(|| "amdgpu_top failed to initialize the device.".to_string())
}

fn main() {
    let opts = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    };
    ui::set_color(opts.color);

    if let Some((name, rest)) = &opts.sub_cmd {
        let code = match name.as_str() {
            "daemon" => control::cli::daemon_cmd(rest),
            _ => control::cli::ctl_cmd(rest, opts.index),
        };
        std::process::exit(code);
    }

    if let Some(cmd) = &opts.rgp_cmd {
        let code = match cmd.first().map(String::as_str) {
            Some("list") | None => rgp::list(),
            Some("capture") => {
                let mut co = rgp::CaptureOpts::default();
                let mut rest: &[String] = &cmd[1..];
                while let Some(first) = rest.first() {
                    match first.as_str() {
                        "--" => {
                            rest = &rest[1..];
                            break;
                        }
                        "--per-submit" => {
                            co.per_submit = true;
                            rest = &rest[1..];
                        }
                        "--frame" => match rest.get(1).and_then(|v| v.parse().ok()) {
                            Some(n) => {
                                co.frame = Some(n);
                                rest = &rest[2..];
                            }
                            None => {
                                eprintln!("--frame needs a number");
                                std::process::exit(2);
                            }
                        },
                        "--trigger" => match rest.get(1) {
                            Some(f) => {
                                co.trigger = Some(f.clone());
                                rest = &rest[2..];
                            }
                            None => {
                                eprintln!("--trigger needs a file name");
                                std::process::exit(2);
                            }
                        },
                        _ => break,
                    }
                }
                rgp::capture(&co, rest)
            }
            Some("open") => rgp::open(cmd.get(1).map(String::as_str)),
            Some(x) => {
                eprintln!("unknown rgp command: {x} (list | capture | open)");
                2
            }
        };
        std::process::exit(code);
    }

    if opts.gui {
        #[cfg(feature = "gui")]
        {
            if let Err(e) = gui::run(opts) {
                eprintln!("error: {e}");
                eprintln!("hint: use --text for terminal output; on NixOS run the installed package or `nix-shell`");
                eprintln!("      (they put the Wayland/X11/Vulkan libraries on LD_LIBRARY_PATH).");
                std::process::exit(1);
            }
            return;
        }
        #[cfg(not(feature = "gui"))]
        {
            eprintln!("error: this build does not include the graphical interface (feature `gui`).");
            std::process::exit(1);
        }
    }

    let mut app = match open_app(opts.index) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    app.update(Duration::ZERO);
    let started = Instant::now();

    let watching = opts.watch.is_some();
    let want = |id: &str| -> bool {
        if opts.skip.iter().any(|s| s == id) {
            return false;
        }
        match &opts.only {
            Some(list) => list.iter().any(|s| s == id),
            // amd-smi spawns several Python processes - in watch mode only on request.
            None => !(watching && id == "amdsmi"),
        }
    };

    if let Some(secs) = opts.watch {
        let interval = Duration::from_secs_f32(secs);
        loop {
            let t = Instant::now();
            let mode = format!("refreshing every {:.1}s  (Ctrl+C to quit)", interval.as_secs_f32());
            let snap = collect::collect(
                &mut app,
                &Options { want: &want, fast: false, time: started.elapsed().as_secs_f64(), mode },
            );
            print!("\x1b[H\x1b[2J{}", text::render(&snap));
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
        let snap = collect::collect(
            &mut app,
            &Options { want: &want, fast: opts.fast, time: 0.0, mode: "snapshot".into() },
        );
        print!("{}", text::render(&snap));
    }
}
