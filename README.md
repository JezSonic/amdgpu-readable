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

```sh
amdgpu-readable                              # everything, once
amdgpu-readable -w 1 --only live,processes   # live view, refreshed every second
amdgpu-readable --skip driver,amdsmi         # hide some sections
amdgpu-readable -i 1                         # second card
amdgpu-readable --list-sections
```

Options: `-i/--index N`, `-w/--watch [SECS]`, `--only a,b`, `--skip a,b`, `--fast`
(skip fdinfo sampling), `--no-color`, `--list-sections`. Colors are disabled automatically when
the output is redirected or `NO_COLOR` is set. In `--watch` mode the `amdsmi` section is skipped
by default (it spawns several Python processes) - enable it explicitly with `--only`.

### Radeon GPU Profiler

RGP is a GUI for `.rgp` files rather than a live data source, so the integration works like this:

```sh
amdgpu-readable rgp capture -- vkcube   # runs a program with MESA_VK_TRACE=rgp (RADV)
amdgpu-readable rgp list                # lists the .rgp captures that were found
amdgpu-readable rgp open [file.rgp]     # opens it in RadeonGPUProfiler (newest by default)
```

For reliable captures, pin the clocks:
`echo profile_peak | sudo tee /sys/bus/pci/devices/<BDF>/power_dpm_force_performance_level`.

## Installation

### Nix (flake)

```sh
nix run github:JezSonic/amdgpu-readable
```

NixOS:

```nix
# your system flake.nix
inputs.amdgpu-readable = {
  url = "github:JezSonic/amdgpu-readable";
  inputs.nixpkgs.follows = "nixpkgs";
};

# inside modules = [ ... ]
amdgpu-readable.nixosModules.default
{
  programs.amdgpu-readable.enable = true;
  # programs.amdgpu-readable.withRgp = true;   # Radeon GPU Profiler on PATH (unfree!)
}
```

Without the module: `environment.systemPackages = [ amdgpu-readable.packages.${system}.default ];`
or use the overlay `amdgpu-readable.overlays.default` (provides `pkgs.amdgpu-readable`).

The package appends `amd-smi` to the **end** of `PATH`, so a version already on your system wins.
`rgp` is unfree (`allowUnfree` / `allowUnfreePredicate`), so it is off by default.

### Cargo

Requirements: Rust (2024 edition), `pkg-config` and `libdrm` (including `libdrm_amdgpu`).

```sh
nix-shell        # or: nix develop
cargo build --release
./target/release/amdgpu-readable
```

## Limitations

* The available data depends on the card and driver - for example, on a Renoir APU
  `amd-smi metric` returns almost only `N/A`, and `gpu_metrics` has just a subset of fields.
  Unsupported values are hidden.
* debugfs is not read (it needs root).
* Access to `/dev/dri/*` is required (usually the `video`/`render` groups).
* The RGP integration has only been tested for tool detection and launching; the `MESA_VK_TRACE_*`
  variables come from the Mesa documentation and were not verified against a real capture.

## License

MIT - see [LICENSE](LICENSE). The project builds on `libamdgpu_top` and `libdrm_amdgpu_sys`
(both MIT) by Umio Yasuno.
