//! The control daemon: runs as root (systemd), owns a unix socket, applies settings, persists them
//! and keeps software fan control running. Modelled on the design of LACT's daemon.

use super::fan::{SoftFan, emergency_temp};
use super::gpu::{self, Gpu, Managed};
use super::proto::{Request, Response, VERSION};
use super::settings::Settings;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::FromRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default, Serialize, Deserialize)]
struct Config {
    #[serde(default)]
    gpus: BTreeMap<String, Settings>,
}

enum FanKind {
    Static(f32),
    Curve(SoftFan),
}

struct FanRuntime {
    kind: FanKind,
    interval: Duration,
    last: Option<Instant>,
}

pub struct State {
    root: PathBuf,
    state_dir: PathBuf,
    config: Config,
    fans: HashMap<String, FanRuntime>,
    /// GPUs whose manual fan control was abandoned, with the reason.
    fallback: HashMap<String, String>,
}

pub fn state_dir() -> PathBuf {
    std::env::var_os("AMDGPU_READABLE_STATE_DIR").map(PathBuf::from).unwrap_or_else(|| "/var/lib/amdgpu-readable".into())
}

impl State {
    pub fn new(root: PathBuf, state_dir: PathBuf) -> State {
        let config = match std::fs::read_to_string(state_dir.join("config.json")) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_else(|e| {
                eprintln!("ignoring unreadable config.json: {e}");
                Config::default()
            }),
            Err(_) => Config::default(),
        };
        State { root, state_dir, config, fans: HashMap::new(), fallback: HashMap::new() }
    }

    fn save(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.state_dir)?;
        let tmp = self.state_dir.join("config.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.config).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, self.state_dir.join("config.json"))
    }

    pub fn handle(&mut self, req: Request) -> Response {
        match req {
            Request::Ping => Response::ok(serde_json::json!({ "version": VERSION })),
            Request::ListDevices => Response::ok(serde_json::json!(gpu::list_devices_at(&self.root))),
            Request::Status { device } => self.status(&device),
            Request::Apply { device, settings, persist } => self.apply(&device, settings, persist),
            Request::Reset { device } => self.reset(&device),
        }
    }

    fn status(&self, bdf: &str) -> Response {
        if let Err(e) = Gpu::open_at(&self.root, bdf) {
            return Response::err(e);
        }
        let manager = match self.fans.get(bdf).map(|f| &f.kind) {
            Some(FanKind::Static(_)) => "static",
            Some(FanKind::Curve(_)) => "curve",
            None => "none",
        };
        Response::ok(serde_json::json!({
            "version": VERSION,
            "device": bdf,
            "saved": self.config.gpus.get(bdf),
            "fan_manager": manager,
            "fan_fallback": self.fallback.get(bdf),
        }))
    }

    fn apply(&mut self, bdf: &str, settings: Settings, persist: bool) -> Response {
        let gpu = match Gpu::open_at(&self.root, bdf) {
            Ok(g) => g,
            Err(e) => return Response::err(e),
        };
        if let Err(e) = gpu::validate(&gpu::probe(&gpu), &settings) {
            return Response::err(e);
        }
        match gpu::apply(&gpu, &settings) {
            Ok(out) => {
                if out.stop_managed {
                    self.fans.remove(bdf);
                    self.fallback.remove(bdf);
                }
                if let (Some(m), Some(f)) = (out.managed, settings.fan.as_ref()) {
                    let kind = match m {
                        Managed::Static(p) => FanKind::Static(p),
                        Managed::Curve(c) => {
                            // apply() wrote the speed for the current temperature; start from there
                            let initial = gpu
                                .hwmon()
                                .and_then(gpu::current_temp)
                                .map(|(t, _)| super::fan::curve_percent(&c, t))
                                .unwrap_or(100.0);
                            FanKind::Curve(SoftFan::with_initial(c, Duration::from_millis(f.spindown_delay_ms), initial))
                        }
                    };
                    self.fans.insert(
                        bdf.to_string(),
                        FanRuntime { kind, interval: Duration::from_millis(f.interval_ms), last: None },
                    );
                    self.fallback.remove(bdf);
                }
                let mut resp = Response::ok_log(out.log);
                if persist {
                    self.config.gpus.entry(bdf.to_string()).or_default().merge(&settings);
                    if let Err(e) = self.save() {
                        resp.ok = false;
                        resp.error = Some(format!("applied, but could not save the settings for the next boot: {e}"));
                    }
                }
                resp
            }
            Err((out, e)) => {
                if settings.fan.is_some() {
                    // Never leave a half-configured manual fan behind.
                    let _ = gpu::restore_fan_auto(&gpu);
                    self.fans.remove(bdf);
                }
                Response { ok: false, error: Some(e), log: out.log, data: None }
            }
        }
    }

    fn reset(&mut self, bdf: &str) -> Response {
        let gpu = match Gpu::open_at(&self.root, bdf) {
            Ok(g) => g,
            Err(e) => return Response::err(e),
        };
        self.fans.remove(bdf);
        self.fallback.remove(bdf);
        let log = gpu::reset(&gpu);
        self.config.gpus.remove(bdf);
        let mut resp = Response::ok_log(log);
        if let Err(e) = self.save() {
            resp.ok = false;
            resp.error = Some(format!("reset done, but the saved settings could not be updated: {e}"));
        }
        resp
    }

    /// Re-applies the saved settings (called at start-up).
    pub fn apply_saved(&mut self) -> Vec<String> {
        let saved: Vec<(String, Settings)> = self.config.gpus.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let mut lines = Vec::new();
        for (bdf, s) in saved {
            let r = self.apply(&bdf, s, false);
            match (r.ok, r.error) {
                (true, _) => lines.push(format!("{bdf}: restored saved settings ({} steps)", r.log.len())),
                (false, e) => lines.push(format!("{bdf}: could not restore saved settings: {}", e.unwrap_or_default())),
            }
        }
        lines
    }

    fn give_up(&mut self, gpu: Option<&Gpu>, bdf: &str, reason: String) {
        eprintln!("{bdf}: {reason}; handing the fan back to the firmware");
        if let Some(g) = gpu {
            let _ = gpu::restore_fan_auto(g);
        }
        self.fans.remove(bdf);
        self.fallback.insert(bdf.to_string(), reason);
    }

    /// One iteration of the fan manager. Safe to call often; each GPU honours its own interval.
    pub fn tick_fans(&mut self, now: Instant) {
        let due: Vec<String> = self
            .fans
            .iter()
            .filter(|(_, rt)| rt.last.is_none_or(|l| now.duration_since(l) >= rt.interval))
            .map(|(k, _)| k.clone())
            .collect();
        for bdf in due {
            let gpu = match Gpu::open_at(&self.root, &bdf) {
                Ok(g) => g,
                Err(e) => {
                    self.give_up(None, &bdf, format!("cannot open the device: {e}"));
                    continue;
                }
            };
            let Some(hw) = gpu.hwmon() else {
                self.give_up(Some(&gpu), &bdf, "no hwmon device".into());
                continue;
            };
            let Some((temp, crit)) = gpu::current_temp(hw) else {
                self.give_up(Some(&gpu), &bdf, "the temperature cannot be read".into());
                continue;
            };
            if temp >= emergency_temp(crit) {
                self.give_up(Some(&gpu), &bdf, format!("the GPU reached {temp:.0} °C"));
                continue;
            }
            let Some(rt) = self.fans.get_mut(&bdf) else { continue };
            rt.last = Some(now);
            let pct = match &mut rt.kind {
                FanKind::Static(p) => *p,
                FanKind::Curve(f) => f.step(temp, now),
            };
            if let Err(e) = gpu::write_pwm(hw, pct) {
                self.give_up(Some(&gpu), &bdf, format!("cannot set the fan speed: {e}"));
            }
        }
    }

    /// Gives every fan back to the kernel (shutdown).
    pub fn restore_all_fans(&mut self) {
        restore_all_fans_at(&self.root);
        self.fans.clear();
    }
}

pub fn restore_all_fans_at(root: &Path) {
    for bdf in gpu::list_devices_at(root) {
        if let Ok(g) = Gpu::open_at(root, &bdf) {
            if let Err(e) = gpu::restore_fan_auto(&g) {
                eprintln!("{bdf}: {e}");
            }
        }
    }
}

// ───────────────────────────── server ─────────────────────────────

static SHUTDOWN: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: i32) {
    SHUTDOWN.store(true, Ordering::SeqCst);
}

/// Serves one connection: one JSON request per line, one JSON reply per line.
pub fn serve_connection(stream: UnixStream, state: &Mutex<State>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let Ok(mut out) = stream.try_clone() else { return };
    let mut input = BufReader::new(stream);
    loop {
        let mut line = String::new();
        // a request is tiny; refuse anything above 1 MiB
        match input.by_ref().take(1 << 20).read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let resp = match serde_json::from_str::<Request>(line.trim()) {
            Ok(req) => state.lock().unwrap_or_else(|e| e.into_inner()).handle(req),
            Err(e) => Response::err(format!("bad request: {e}")),
        };
        let mut reply = serde_json::to_string(&resp).unwrap_or_else(|_| r#"{"ok":false}"#.into());
        reply.push('\n');
        if out.write_all(reply.as_bytes()).is_err() {
            return;
        }
    }
}

pub struct Args {
    pub socket: PathBuf,
    pub group: Option<String>,
    pub restore_fans: bool,
}

/// The socket passed by systemd socket activation, if any.
fn systemd_socket() -> Option<UnixListener> {
    let pid: u32 = std::env::var("LISTEN_PID").ok()?.parse().ok()?;
    let fds: u32 = std::env::var("LISTEN_FDS").ok()?.parse().ok()?;
    (pid == std::process::id() && fds >= 1).then(|| unsafe { UnixListener::from_raw_fd(3) })
}

fn bind_socket(path: &Path, group: Option<&str>) -> Result<UnixListener, String> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if path.exists() {
        std::fs::remove_file(path).map_err(|e| format!("cannot remove the old socket {}: {e}", path.display()))?;
    }
    let listener = UnixListener::bind(path).map_err(|e| format!("cannot bind {}: {e}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660)).map_err(|e| e.to_string())?;
    if let Some(name) = group {
        let g = nix::unistd::Group::from_name(name)
            .map_err(|e| format!("group lookup failed: {e}"))?
            .ok_or_else(|| format!("group {name:?} does not exist"))?;
        nix::unistd::chown(path, None, Some(g.gid)).map_err(|e| format!("cannot give the socket to group {name}: {e}"))?;
    }
    Ok(listener)
}

pub fn run(args: Args) -> Result<(), String> {
    let root = gpu::sysfs_root();
    if args.restore_fans {
        restore_all_fans_at(&root);
        return Ok(());
    }
    if !nix::unistd::geteuid().is_root() && std::env::var_os("AMDGPU_READABLE_SYSFS_ROOT").is_none() {
        eprintln!("warning: the daemon is not running as root, so it will not be able to write to sysfs");
    }
    use nix::sys::signal::{SigHandler, Signal, signal};
    unsafe {
        for s in [Signal::SIGTERM, Signal::SIGINT] {
            signal(s, SigHandler::Handler(on_signal)).map_err(|e| e.to_string())?;
        }
    }

    let mut st = State::new(root, state_dir());
    for line in st.apply_saved() {
        eprintln!("{line}");
    }
    let state = Arc::new(Mutex::new(st));

    let (listener, owns_socket) = match systemd_socket() {
        Some(l) => (l, false),
        None => (bind_socket(&args.socket, args.group.as_deref())?, true),
    };
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;

    let fan_state = Arc::clone(&state);
    let fan_thread = std::thread::spawn(move || {
        while !SHUTDOWN.load(Ordering::SeqCst) {
            fan_state.lock().unwrap_or_else(|e| e.into_inner()).tick_fans(Instant::now());
            std::thread::sleep(Duration::from_millis(200));
        }
    });

    eprintln!("amdgpu-readable daemon {VERSION} ready");
    while !SHUTDOWN.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let st = Arc::clone(&state);
                std::thread::spawn(move || serve_connection(stream, &st));
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => eprintln!("accept failed: {e}"),
        }
    }
    eprintln!("shutting down: restoring automatic fan control");
    let _ = fan_thread.join();
    state.lock().unwrap_or_else(|e| e.into_inner()).restore_all_fans();
    if owns_socket {
        let _ = std::fs::remove_file(&args.socket);
    }
    Ok(())
}

// ───────────────────────────── tests ─────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::gpu::tests::{BDF, fake_gpu};
    use crate::control::settings::{CurvePoint, FanMode, FanSettings};
    use std::fs;

    struct Env {
        _dir: tempfile::TempDir,
        root: PathBuf,
        state_dir: PathBuf,
        gpu: Gpu,
    }

    fn env() -> Env {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("sys");
        let gpu = fake_gpu(&root);
        let state_dir = dir.path().join("state");
        Env { _dir: dir, root, state_dir, gpu }
    }

    fn state(e: &Env) -> State {
        State::new(e.root.clone(), e.state_dir.clone())
    }

    fn read(e: &Env, rel: &str) -> String {
        fs::read_to_string(e.gpu.path.join(rel)).unwrap().trim().to_string()
    }

    fn set_temp(e: &Env, label_file: &str, millideg: u32) {
        fs::write(e.gpu.path.join("hwmon/hwmon3").join(label_file), format!("{millideg}\n")).unwrap();
    }

    fn curve_request(spindown_ms: u64) -> Request {
        Request::Apply {
            device: BDF.into(),
            persist: false,
            settings: Settings {
                fan: Some(FanSettings {
                    mode: FanMode::Curve,
                    curve: vec![CurvePoint { temp: 40, percent: 20.0 }, CurvePoint { temp: 80, percent: 100.0 }],
                    spindown_delay_ms: spindown_ms,
                    interval_ms: 200,
                    ..Default::default()
                }),
                ..Default::default()
            },
        }
    }

    #[test]
    fn apply_with_persist_is_saved_and_restored_after_a_restart() {
        let e = env();
        let mut st = state(&e);
        let r = st.handle(Request::Apply {
            device: BDF.into(),
            persist: true,
            settings: Settings { power_cap_w: Some(180.0), ..Default::default() },
        });
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(read(&e, "hwmon/hwmon3/power1_cap"), "180000000");
        assert!(e.state_dir.join("config.json").exists());

        // "reboot": the kernel forgets the setting, a fresh daemon restores it
        fs::write(e.gpu.path.join("hwmon/hwmon3/power1_cap"), "200000000\n").unwrap();
        let mut fresh = state(&e);
        let lines = fresh.apply_saved();
        assert!(lines[0].contains("restored"), "{lines:?}");
        assert_eq!(read(&e, "hwmon/hwmon3/power1_cap"), "180000000");
    }

    #[test]
    fn without_persist_nothing_is_saved() {
        let e = env();
        let mut st = state(&e);
        st.handle(Request::Apply { device: BDF.into(), persist: false, settings: Settings { power_cap_w: Some(150.0), ..Default::default() } });
        assert!(!e.state_dir.join("config.json").exists());
    }

    #[test]
    fn invalid_settings_are_rejected_before_anything_is_written() {
        let e = env();
        let mut st = state(&e);
        let r = st.handle(Request::Apply {
            device: BDF.into(),
            persist: true,
            settings: Settings { power_cap_w: Some(999.0), performance_level: Some(amdgpu_sysfs::gpu_handle::PerformanceLevel::High), ..Default::default() },
        });
        assert!(!r.ok);
        assert!(r.error.unwrap().contains("power cap"));
        assert_eq!(read(&e, "power_dpm_force_performance_level"), "auto", "nothing applied");
        assert!(!e.state_dir.join("config.json").exists(), "nothing saved");
    }

    #[test]
    fn bad_device_names_are_rejected() {
        let e = env();
        let mut st = state(&e);
        for bad in ["../../etc", "0000:03:00.0/../..", "", "nope"] {
            let r = st.handle(Request::Status { device: bad.into() });
            assert!(!r.ok, "{bad}");
        }
    }

    #[test]
    fn software_fan_curve_speeds_up_at_once_and_slows_down_after_the_delay() {
        let e = env();
        let mut st = state(&e);
        assert!(st.handle(curve_request(2000)).ok);
        let t0 = Instant::now();

        set_temp(&e, "temp2_input", 80_000); // junction 80 C -> 100%
        st.tick_fans(t0);
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1"), "255");

        set_temp(&e, "temp2_input", 40_000); // cooled down -> 20%, but only after the delay
        st.tick_fans(t0 + Duration::from_millis(500));
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1"), "255", "still at full speed");
        st.tick_fans(t0 + Duration::from_millis(3000));
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1"), "51", "20% of 255");
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1_enable"), "1");
    }

    #[test]
    fn applying_a_curve_does_not_spike_the_fan() {
        let e = env();
        let mut st = state(&e);
        assert!(st.handle(curve_request(5000)).ok);
        // junction 60 C -> 60% -> pwm 153, and the first tick must keep it there
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1"), "153");
        st.tick_fans(Instant::now());
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1"), "153");
    }

    #[test]
    fn overheating_hands_the_fan_back_to_the_firmware() {
        let e = env();
        let mut st = state(&e);
        assert!(st.handle(curve_request(0)).ok);
        set_temp(&e, "temp2_input", 108_000); // junction crit is 110 C -> emergency at 95 C
        st.tick_fans(Instant::now());
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1_enable"), "2", "automatic again");
        let r = st.handle(Request::Status { device: BDF.into() });
        let d = r.data.unwrap();
        assert_eq!(d["fan_manager"], "none");
        assert!(d["fan_fallback"].as_str().unwrap().contains("108"), "{d}");
    }

    #[test]
    fn unreadable_temperature_hands_the_fan_back() {
        let e = env();
        let mut st = state(&e);
        assert!(st.handle(curve_request(0)).ok);
        for f in ["temp1_input", "temp2_input"] {
            fs::remove_file(e.gpu.path.join("hwmon/hwmon3").join(f)).unwrap();
        }
        st.tick_fans(Instant::now());
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1_enable"), "2");
    }

    #[test]
    fn the_interval_is_respected() {
        let e = env();
        let mut st = state(&e);
        let mut req = curve_request(0);
        if let Request::Apply { settings, .. } = &mut req {
            settings.fan.as_mut().unwrap().interval_ms = 1000;
        }
        assert!(st.handle(req).ok);
        let t0 = Instant::now();
        set_temp(&e, "temp2_input", 80_000);
        st.tick_fans(t0);
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1"), "255");
        fs::write(e.gpu.path.join("hwmon/hwmon3/pwm1"), "7\n").unwrap();
        st.tick_fans(t0 + Duration::from_millis(300)); // too early: no write
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1"), "7");
        st.tick_fans(t0 + Duration::from_millis(1100));
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1"), "255");
    }

    #[test]
    fn switching_to_auto_stops_the_manager() {
        let e = env();
        let mut st = state(&e);
        assert!(st.handle(curve_request(0)).ok);
        let r = st.handle(Request::Apply {
            device: BDF.into(),
            persist: false,
            settings: Settings { fan: Some(FanSettings::default()), ..Default::default() },
        });
        assert!(r.ok);
        assert_eq!(st.handle(Request::Status { device: BDF.into() }).data.unwrap()["fan_manager"], "none");
    }

    #[test]
    fn reset_restores_defaults_and_forgets_saved_settings() {
        let e = env();
        let mut st = state(&e);
        st.handle(Request::Apply { device: BDF.into(), persist: true, settings: Settings { power_cap_w: Some(150.0), ..Default::default() } });
        let r = st.handle(Request::Reset { device: BDF.into() });
        assert!(r.ok, "{:?}", r.error);
        assert_eq!(read(&e, "hwmon/hwmon3/power1_cap"), "200000000");
        let saved = st.handle(Request::Status { device: BDF.into() }).data.unwrap();
        assert!(saved["saved"].is_null());
    }

    #[test]
    fn shutdown_gives_every_fan_back() {
        let e = env();
        let mut st = state(&e);
        assert!(st.handle(curve_request(0)).ok);
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1_enable"), "1");
        st.restore_all_fans();
        assert_eq!(read(&e, "hwmon/hwmon3/pwm1_enable"), "2");
    }

    #[test]
    fn a_corrupt_config_is_ignored_not_fatal() {
        let e = env();
        fs::create_dir_all(&e.state_dir).unwrap();
        fs::write(e.state_dir.join("config.json"), "{ this is not json").unwrap();
        let mut st = state(&e);
        assert!(st.apply_saved().is_empty());
    }

    #[test]
    fn the_socket_protocol_round_trips() {
        let e = env();
        let st = Arc::new(Mutex::new(state(&e)));
        let (client, server) = UnixStream::pair().unwrap();
        let th = {
            let st = Arc::clone(&st);
            std::thread::spawn(move || serve_connection(server, &st))
        };
        let mut w = client.try_clone().unwrap();
        let mut r = BufReader::new(client);
        let mut ask = |line: &str| -> Response {
            w.write_all(format!("{line}\n").as_bytes()).unwrap();
            let mut reply = String::new();
            r.read_line(&mut reply).unwrap();
            serde_json::from_str(&reply).unwrap()
        };
        assert!(ask(r#"{"cmd":"ping"}"#).ok);
        let devices = ask(r#"{"cmd":"list_devices"}"#).data.unwrap();
        assert_eq!(devices[0], BDF);
        let bad = ask("not json at all");
        assert!(!bad.ok && bad.error.unwrap().contains("bad request"));
        let unknown = ask(r#"{"cmd":"format_disk"}"#);
        assert!(!unknown.ok);
        let applied = ask(&format!(r#"{{"cmd":"apply","device":"{BDF}","settings":{{"power_cap_w":170}}}}"#));
        assert!(applied.ok, "{:?}", applied.error);
        assert_eq!(read(&e, "hwmon/hwmon3/power1_cap"), "170000000");
        drop(w);
        drop(r);
        th.join().unwrap();
    }
}
