# amdgpu-readable

Czytelny podgląd **wszystkich** informacji o karcie AMD w terminalu. Punktem wyjścia jest
[`amdgpu_top`](https://github.com/Umio-Yasuno/amdgpu_top) (a dokładnie jego biblioteka
[`libamdgpu_top`](https://crates.io/crates/libamdgpu_top)), do którego dokładamy dane z sysfs,
EDID, procesów, `amd-smi` i Radeon GPU Profilera – w układzie z sekcjami, tabelami i paskami
zamiast ściany tekstu.

```
── Na żywo ─────────────────────────────────────────────────────────────
  GFX                        ████████░░░░░░░░░░░░░░░░░░░░  28%
  Zegary
  GFX (SCLK)                 1600 MHz (zakres 200–1600)
  Temperatury
  Edge                       45 °C
```

## Co pokazuje

| Sekcja      | Zawartość |
|-------------|-----------|
| `overview`  | nazwa, ASIC, rodzina, cel GFX, wersje DRM/SMU |
| `live`      | aktywność (GFX/UMC/media), zegary, temperatury, moc, napięcia, wentylator, PCIe |
| `gpu`       | SE/SA/CU, ROP, FP32, fill-rate |
| `memory`    | typ, szerokość, przepustowość, ReBAR, użycie VRAM/GTT z paskami |
| `clocks`    | tabele DPM wszystkich zegarów (aktywny stan zaznaczony) |
| `power`     | profile mocy, overdrive, pełny hwmon |
| `metrics`   | `gpu_metrics` (telemetria SMU) – tylko pola, które karta faktycznie raportuje |
| `pci`       | ID, OEM, łącze PCIe, NUMA, IOMMU, stan zasilania |
| `caches`    | L1/GL1/L2/L3 |
| `media`     | kodeki wideo (dekodowanie/kodowanie) |
| `ip`        | bloki hardware IP i tablica IP discovery |
| `firmware`  | wersje firmware (ioctl + sysfs) |
| `vbios`     | dane VBIOS |
| `displays`  | złącza, EDID (model, rozmiar, tryb natywny), podświetlenie, właściwości libdrm |
| `processes` | procesy używające GPU (fdinfo): VRAM, GTT, GFX, COMPUTE, DMA, MEDIA |
| `ras`       | ECC/RAS, `pp_feature_mask` |
| `cpu`       | częstotliwości rdzeni CPU (APU) |
| `driver`    | stan sterownika, parametry modułu `amdgpu` |
| `amdsmi`    | dane z `amd-smi` (pola `N/A` są pomijane) |
| `rgp`       | Radeon GPU Profiler: wykrycie narzędzi, RADV, lista przechwyceń |

## Użycie

```sh
amdgpu-readable                              # wszystko, jednorazowo
amdgpu-readable -w 1 --only live,processes   # podgląd na żywo co 1 s
amdgpu-readable --skip driver,amdsmi         # bez wybranych sekcji
amdgpu-readable -i 1                         # druga karta
amdgpu-readable --list-sections
```

Opcje: `-i/--index N`, `-w/--watch [SEK]`, `--only a,b`, `--skip a,b`, `--fast`
(bez próbkowania fdinfo), `--no-color`, `--list-sections`. Kolory wyłączają się same przy
przekierowaniu wyjścia i przy `NO_COLOR`. W trybie `--watch` sekcja `amdsmi` jest domyślnie
pomijana (uruchamia kilka procesów Pythona) – włączysz ją przez `--only`.

### Radeon GPU Profiler

RGP to GUI do plików `.rgp`, a nie źródło danych na żywo, więc integracja polega na:

```sh
amdgpu-readable rgp capture -- vkcube   # uruchamia program z MESA_VK_TRACE=rgp (RADV)
amdgpu-readable rgp list                # znalezione przechwycenia .rgp
amdgpu-readable rgp open [plik.rgp]     # otwiera w RadeonGPUProfiler (domyślnie najnowszy)
```

Do wiarygodnych przechwyceń ustaw stałe zegary:
`echo profile_peak | sudo tee /sys/bus/pci/devices/<BDF>/power_dpm_force_performance_level`.

## Instalacja

### Nix (flake)

```sh
nix run github:<login>/amdgpu-readable
```

NixOS:

```nix
# flake.nix systemu
inputs.amdgpu-readable = {
  url = "github:<login>/amdgpu-readable";
  inputs.nixpkgs.follows = "nixpkgs";
};

# w modules = [ ... ]
amdgpu-readable.nixosModules.default
{
  programs.amdgpu-readable.enable = true;
  # programs.amdgpu-readable.withRgp = true;   # Radeon GPU Profiler w PATH (unfree!)
}
```

Bez modułu: `environment.systemPackages = [ amdgpu-readable.packages.${system}.default ];`
albo overlay `amdgpu-readable.overlays.default` (daje `pkgs.amdgpu-readable`).

Pakiet dokłada `amd-smi` na **koniec** `PATH`, więc własna wersja w systemie ma pierwszeństwo.
`rgp` jest niewolne (`allowUnfree` / `allowUnfreePredicate`), dlatego domyślnie wyłączone.

### Cargo

Potrzebne: Rust (edycja 2024), `pkg-config`, `libdrm` (z `libdrm_amdgpu`).

```sh
nix-shell        # albo: nix develop
cargo build --release
./target/release/amdgpu-readable
```

## Ograniczenia

* Zakres danych zależy od karty i sterownika – np. na APU Renoir `amd-smi metric` zwraca
  prawie same `N/A`, a `gpu_metrics` ma tylko część pól. Nieobsługiwane wartości są ukrywane.
* Nie czyta debugfs (wymaga roota).
* Wymaga dostępu do `/dev/dri/*` (zwykle grupy `video`/`render`).
* Integracja z RGP została przetestowana tylko w zakresie wykrywania i uruchamiania;
  zmienne `MESA_VK_TRACE_*` pochodzą z dokumentacji Mesa, nie były sprawdzane na realnym capture.

## Licencja

MIT – zobacz [LICENSE](LICENSE). Projekt korzysta z `libamdgpu_top` i `libdrm_amdgpu_sys`
(MIT) autorstwa Umio Yasuno.
