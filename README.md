# amdgpu-readable

A readable terminal view of **all** the information available about an AMD GPU. It starts from
[`amdgpu_top`](https://github.com/Umio-Yasuno/amdgpu_top) (more precisely from its library,
[`libamdgpu_top`](https://crates.io/crates/libamdgpu_top)) and adds data from sysfs, EDID,
per-process usage, `amd-smi` and the Radeon GPU Profiler - laid out in sections, tables and bars
instead of a wall of text.

```
── Live ────────────────────────────────────────────────────────────────
  GFX                        ████████░░░░░░░░░░░░░░░░░░░░  28%
  Clocks
  GFX (SCLK)                 1600 MHz (range 200–1600)
  Temperatures
  Edge                       45 °C
```

## What it shows

| Section     | Contents |
|-------------|----------|
| `overview`  | name, ASIC, family, GFX target, DRM/SMU versions |
| `live`      | activity (GFX/UMC/media), clocks, temperatures, power, voltages, fan, PCIe |
| `gpu`       | SE/SA/CU, ROPs, FP32, fill rate |
| `memory`    | type, width, bandwidth, ReBAR, VRAM/GTT usage with bars |
| `clocks`    | DPM tables of all clocks (active state highlighted) |
| `power`     | power profiles, overdrive, full hwmon |
| `metrics`   | `gpu_metrics` (SMU telemetry) - only the fields the card actually reports |
| `pci`       | IDs, OEM, PCIe link, NUMA, IOMMU, runtime power state |
| `caches`    | L1/GL1/L2/L3 |
| `media`     | video codecs (decode/encode) |
| `ip`        | hardware IP blocks and the IP discovery table |
| `firmware`  | firmware versions (ioctl + sysfs) |
| `vbios`     | VBIOS details |
| `displays`  | connectors, EDID (model, size, native mode), backlight, libdrm properties |
| `processes` | processes using the GPU (fdinfo): VRAM, GTT, GFX, COMPUTE, DMA, MEDIA |
| `ras`       | ECC/RAS, `pp_feature_mask` |
| `cpu`       | CPU core frequencies (APUs) |
| `driver`    | driver state, `amdgpu` module parameters |
| `amdsmi`    | data from `amd-smi` (`N/A` fields are skipped) |
| `rgp`       | Radeon GPU Profiler: tool detection, RADV, list of captures |

## Usage

Running it without arguments opens the graphical window. Use `--text` for terminal output.

```sh
amdgpu-readable                              # graphical window (default)
amdgpu-readable --text                       # everything, once, as text
amdgpu-readable -w 1 --only live,processes   # text mode, refreshed every second
amdgpu-readable --text --skip driver,amdsmi  # hide some sections
amdgpu-readable -i 1                         # second card
amdgpu-readable --list-sections
```

Options: `-g/--gui`, `-t/--text`, `-i/--index N`, `-w/--watch [SECS]`, `--only a,b`, `--skip a,b`,
`--fast` (skip fdinfo sampling), `--no-color`, `--list-sections`. The terminal-only options
(`--watch`, `--only`, `--skip`, `--fast`, `--no-color`) select text mode automatically, and so does
running without a graphical session (no `WAYLAND_DISPLAY`/`DISPLAY`). Colors are disabled
automatically when the output is redirected or `NO_COLOR` is set. In `--watch` mode the `amdsmi`
section is skipped by default (it spawns several Python processes) - enable it explicitly with
`--only`.

### Graphical window

A native window with a dashboard of live gauges and charts (history of the last two minutes), a
page for every section with each value shown as a labelled card, gauge, chip or table, a search box
that looks through all data, pause/refresh-rate controls and a "Copy as text" button. The
`gpu_metrics` page has live charts for CPU core temperature/power/clocks, VCLK/DCLK and more.

On NixOS, run it from the flake (`nix run github:JezSonic/amdgpu-readable`), the
installed package or `nix-shell`; they put the Wayland/X11/Vulkan libraries on `LD_LIBRARY_PATH`.
A plain `cargo build` binary started outside such a shell fails with *"The wayland library could
not be loaded"*.

### Fan control, power limits and overclocking

The window has a **Control** group with *Fan control*, *Power & performance* and *Overclocking*
pages, modelled on [LACT](https://github.com/ilya-zlobintsev/LACT):

* **Fan:** automatic, a fixed speed, or a temperature curve you edit with a live preview. The curve is
  either kept in the GPU firmware (RDNA 3 and newer) or run in software by the daemon, which only
  slows the fan down after the temperature has stayed low for a few seconds.
* **Power & performance:** performance level, power profile, allowed DPM levels and the power limit.
* **Overclocking:** core/memory clocks, voltage (offset) and clock offsets, within the limits the GPU
  reports.

Writing to the GPU needs root, so the window never does it directly. A small **control daemon**
(`amdgpu-readable daemon`, run by systemd) listens on a unix socket that only members of the
`amdgpu-readable` group can use; the window and `amdgpu-readable ctl` send it requests. The daemon
validates everything against the limits the GPU reports, applies it, can save it so it is restored
at boot, and keeps the software fan curve running.

Safety measures: invalid or out-of-range values are rejected before anything is written; fan curves
must not slow down as it gets hotter and must give at least 60% at 85 °C; if the GPU gets to the
emergency temperature, the temperature cannot be read or anything fails, the daemon gives the fan
back to the firmware; it does the same when it stops (`ExecStopPost`), even after a crash.

`ctl` works from a terminal too:

```sh
amdgpu-readable ctl caps                 # what this GPU allows, with limits (no daemon needed)
amdgpu-readable ctl status
echo '{"power_cap_w": 180}' | amdgpu-readable ctl apply - --persist
amdgpu-readable ctl reset                # stock settings, forget saved ones
```

Not every GPU supports everything: integrated GPUs have no fan or power-limit controls, and
overclocking needs the kernel parameter `amdgpu.ppfeaturemask=0xffffffff` (on NixOS:
`programs.amdgpu-readable.control.overdrive = true`). The pages explain what is missing on your
GPU. The write paths were tested against a simulated sysfs tree; please be careful on real hardware
and report problems.

### Radeon GPU Profiler

In the window, the *Radeon GPU Profiler* page is a control panel: buttons to open RGP, the Developer
Panel and the Developer Service; a form that starts a Vulkan program with RADV tracing and a choice of
trigger (frame number, manual "Take capture now" button, per submit); copy-ready commands to pin or
restore the GPU clocks; and the list of captures with "Open in RGP". The command-line equivalents:

RGP is a GUI for `.rgp` files rather than a live data source, so the integration works like this:

```sh
amdgpu-readable rgp capture -- vkcube                 # capture frame 100 (MESA_VK_TRACE_FRAME)
amdgpu-readable rgp capture --frame 300 -- vkcube     # a different frame
amdgpu-readable rgp capture --trigger /tmp/t -- game  # capture when you run: touch /tmp/t
amdgpu-readable rgp capture --per-submit -- ./compute # per-submit capture (compute-only workloads)
amdgpu-readable rgp list                              # lists the .rgp captures that were found
amdgpu-readable rgp open [file.rgp]                   # opens it in RadeonGPUProfiler (newest by default)
```

This sets `MESA_VK_TRACE=rgp` (RADV) plus one trigger. Per the
[Mesa environment variable docs](https://docs.mesa3d.org/envvars.html), a capture only happens
when it is triggered (F1 on X11, `MESA_VK_TRACE_FRAME` or `MESA_VK_TRACE_TRIGGER`; both of those
are ignored with `MESA_VK_TRACE_PER_SUBMIT`), and traces are written to `/tmp`.

For reliable captures, pin the clocks:
`echo profile_peak | sudo tee /sys/bus/pci/devices/<BDF>/power_dpm_force_performance_level`.

## Installation

### Nix (flake)

```sh
nix run github:JezSonic/amdgpu-readable                 # window (or --text for the terminal)
nix run github:JezSonic/amdgpu-readable#with-rgp        # same, plus Radeon GPU Profiler
```

`#with-rgp` downloads the proprietary Radeon GPU Profiler from AMD (gpuopen.com) and puts it on the
tool's `PATH`, so `rgp capture` / `rgp open` work out of the box. Because RGP is unfree, this output
is built with `allowUnfree` enabled for its own package set - choosing it is your explicit opt-in to
AMD's license. The default output never pulls in unfree software. To keep it installed:
`nix profile install github:JezSonic/amdgpu-readable#amdgpu-readable-rgp`.

NixOS (flake-based configuration):

```nix
# flake.nix of your system
inputs.amdgpu-readable = {
  url = "github:JezSonic/amdgpu-readable";
  inputs.nixpkgs.follows = "nixpkgs";
};

# inside modules = [ ... ] (or in any imported module)
amdgpu-readable.nixosModules.default
{
  programs.amdgpu-readable = {
    enable = true;
    users = [ "your-user" ];   # adds the `video` and `render` groups (and the control group)
    control.enable = true;     # fan curves, power limits, overclocking (root daemon, see above)
    # control.overdrive = true; # adds amdgpu.ppfeaturemask=0xffffffff, needed for overclocking
    # withRgp = true;          # Radeon GPU Profiler on PATH (unfree, see below)
  };
}
```

What the module sets up for you, and what you still need:

| Need | Provided by |
|------|-------------|
| The program with its Wayland/X11/Vulkan/GL runtime libraries | `programs.amdgpu-readable.enable` (the package wraps `LD_LIBRARY_PATH`) |
| `amd-smi` for the *AMD SMI* section | bundled in the package (`rocmPackages.amdsmi`), appended to the end of `PATH` |
| Mesa OpenGL/Vulkan drivers (RADV) for the window | the module sets `hardware.graphics.enable = true` (as a default) |
| Fan / power / overclocking controls | `programs.amdgpu-readable.control.enable = true` (systemd socket + service) and your user in `users` |
| Overclocking | `programs.amdgpu-readable.control.overdrive = true` (kernel parameter, needs a reboot) |
| Access to `/dev/dri/*` | `programs.amdgpu-readable.users = [ "you" ]` (groups `video`, `render`) |
| The `amdgpu` kernel driver | standard on NixOS for AMD GPUs (`services.xserver.videoDrivers = [ "amdgpu" ]` is only needed for X11 sessions) |
| Radeon GPU Profiler (optional) | `withRgp = true` **and** allow the unfree package, see below (the module builds with *your* nixpkgs config) |
| A Vulkan program to capture (optional) | e.g. `environment.systemPackages = [ pkgs.vulkan-tools ];` (`vkcube`) |
| Pinned clocks for profiling (optional) | run `echo profile_peak \| sudo tee /sys/bus/pci/devices/<BDF>/power_dpm_force_performance_level` |

Radeon GPU Profiler is unfree. If you enable `withRgp`, allow it explicitly:

```nix
nixpkgs.config.allowUnfreePredicate = pkg: builtins.elem (lib.getName pkg) [ "rgp" ];
```

(merge it with your existing predicate if you already have one).

Without the module: `environment.systemPackages = [ amdgpu-readable.packages.${system}.default ];`
or use the overlay `amdgpu-readable.overlays.default` (provides `pkgs.amdgpu-readable`).

The package appends `amd-smi` to the **end** of `PATH`, so a version already on your system wins.
`rgp` is unfree (`allowUnfree` / `allowUnfreePredicate`), so it is off by default.

### Fedora (RPM)

Every GitHub release has ready-made RPMs for Fedora 43 and 44 attached:

```sh
sudo dnf install ./amdgpu-readable-*.fc43.x86_64.rpm
```

The control daemon ships disabled: `sudo systemctl enable --now amdgpu-readable.socket amdgpu-readable.service`, then add your user to the `amdgpu-readable` group and log in again.

A COPR repository can be set up as well; see [docs/PACKAGING.md](docs/PACKAGING.md) (this also
explains why the package is not, and cannot be pushed automatically to, RPM Fusion).

### Cargo

Requirements: Rust (2024 edition), `pkg-config` and `libdrm` (including `libdrm_amdgpu`).

```sh
nix-shell        # or: nix develop   (also exports LD_LIBRARY_PATH for the GUI)
cargo build --release
./target/release/amdgpu-readable --gui
```

`cargo build --no-default-features` builds a CLI-only binary without the graphical window.

## Limitations

* The available data depends on the card and driver - for example, on a Renoir APU
  `amd-smi metric` returns almost only `N/A`, and `gpu_metrics` has just a subset of fields.
  Unsupported values are hidden.
* debugfs is not read (it needs root).
* Access to `/dev/dri/*` is required (usually the `video`/`render` groups).
* The RGP integration has been tested for tool detection and for launching programs. The
  `MESA_VK_TRACE_*` variables were checked against the Mesa documentation, but no real `.rgp`
  capture has been taken with it yet.

## License

MIT - see [LICENSE](LICENSE). Third-party components, notably the LGPL-licensed `amdgpu-sysfs`
crate, are listed in [THIRD_PARTY.md](THIRD_PARTY.md). The project builds on `libamdgpu_top` and
`libdrm_amdgpu_sys` (both MIT) by Umio Yasuno, and its control features follow the approach of
[LACT](https://github.com/ilya-zlobintsev/LACT) (MIT).
