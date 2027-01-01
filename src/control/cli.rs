//! Command-line front ends: `amdgpu-readable daemon` and `amdgpu-readable ctl`.

use super::client;
use super::daemon;
use super::gpu;
use super::proto::{Request, socket_path};
use super::settings::Settings;
use std::io::Read;
use std::path::PathBuf;

pub fn daemon_usage() {
    println!(
        "amdgpu-readable daemon - the privileged control daemon (run it as root, normally via systemd)

USAGE:
  amdgpu-readable daemon [--socket PATH] [--group NAME]
  amdgpu-readable daemon --restore-fans      give every fan back to the kernel and exit

  --socket PATH   unix socket to listen on (default /run/amdgpu-readable.sock; ignored when
                  systemd passes a socket)
  --group NAME    group that owns the socket and may therefore control the GPU"
    );
}

pub fn daemon_cmd(args: &[String]) -> i32 {
    let mut a = daemon::Args { socket: socket_path(), group: None, restore_fans: false };
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                daemon_usage();
                return 0;
            }
            "--socket" => {
                i += 1;
                match args.get(i) {
                    Some(p) => a.socket = PathBuf::from(p),
                    None => return usage_err("--socket needs a path"),
                }
            }
            "--group" => {
                i += 1;
                match args.get(i) {
                    Some(g) => a.group = Some(g.clone()),
                    None => return usage_err("--group needs a name"),
                }
            }
            "--restore-fans" => a.restore_fans = true,
            other => return usage_err(&format!("unknown daemon option: {other}")),
        }
        i += 1;
    }
    match daemon::run(a) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

pub fn ctl_usage() {
    println!(
        "amdgpu-readable ctl - talk to the control daemon

USAGE:
  amdgpu-readable ctl [--device BDF] <command>

COMMANDS:
  caps               what this GPU lets you control, with limits (read-only, no daemon needed)
  ping               check that the daemon is running
  devices            list the GPUs the daemon can control
  status             saved settings and fan manager state
  apply FILE [--persist]
                     apply settings from a JSON file (\"-\" reads stdin); --persist also saves
                     them so they are restored at boot
  reset              restore defaults and forget the saved settings

The device defaults to the first amdgpu GPU (use --device 0000:04:00.0 or the global -i N)."
    );
}

fn usage_err(msg: &str) -> i32 {
    eprintln!("error: {msg}");
    2
}

pub fn ctl_cmd(args: &[String], index: usize) -> i32 {
    let mut device: Option<String> = None;
    let mut rest: Vec<&String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-h" | "--help" => {
                ctl_usage();
                return 0;
            }
            "--device" => {
                i += 1;
                match args.get(i) {
                    Some(d) => device = Some(d.clone()),
                    None => return usage_err("--device needs a PCI address"),
                }
            }
            _ => rest.push(&args[i]),
        }
        i += 1;
    }
    let Some(cmd) = rest.first().map(|s| s.as_str()) else {
        ctl_usage();
        return 2;
    };
    let dev = || -> Result<String, String> {
        match &device {
            Some(d) => Ok(d.clone()),
            None => gpu::list_devices()
                .get(index)
                .cloned()
                .ok_or_else(|| format!("no amdgpu device with index {index} found")),
        }
    };

    let req = match cmd {
        "caps" => {
            let result = dev().and_then(|d| gpu::Gpu::open(&d)).map(|g| gpu::probe(&g));
            return match result {
                Ok(p) => {
                    println!("{}", serde_json::to_string_pretty(&p).unwrap_or_default());
                    0
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    1
                }
            };
        }
        "ping" => Request::Ping,
        "devices" => Request::ListDevices,
        "status" => match dev() {
            Ok(device) => Request::Status { device },
            Err(e) => return usage_err(&e),
        },
        "reset" => match dev() {
            Ok(device) => Request::Reset { device },
            Err(e) => return usage_err(&e),
        },
        "apply" => {
            let Some(file) = rest.get(1) else { return usage_err("apply needs a JSON file (or - for stdin)") };
            let persist = rest.iter().any(|a| a.as_str() == "--persist");
            let mut text = String::new();
            let read = if file.as_str() == "-" {
                std::io::stdin().read_to_string(&mut text).map(|_| ())
            } else {
                std::fs::read_to_string(file.as_str()).map(|s| text = s)
            };
            if let Err(e) = read {
                return usage_err(&format!("cannot read {file}: {e}"));
            }
            let settings: Settings = match serde_json::from_str(&text) {
                Ok(s) => s,
                Err(e) => return usage_err(&format!("invalid settings: {e}")),
            };
            match dev() {
                Ok(device) => Request::Apply { device, settings, persist },
                Err(e) => return usage_err(&e),
            }
        }
        other => return usage_err(&format!("unknown ctl command: {other} (see `ctl --help`)")),
    };

    match client::request(&req) {
        Ok(resp) => {
            for l in &resp.log {
                println!("  {l}");
            }
            if let Some(d) = &resp.data {
                println!("{}", serde_json::to_string_pretty(d).unwrap_or_default());
            }
            if resp.ok {
                0
            } else {
                eprintln!("error: {}", resp.error.unwrap_or_else(|| "failed".into()));
                1
            }
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}
