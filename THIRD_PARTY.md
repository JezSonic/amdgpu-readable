# Third-party components

amdgpu-readable is MIT licensed. It links the following notable libraries; see each project for its
full license text.

| Crate | License | Used for |
|-------|---------|----------|
| [`amdgpu-sysfs`](https://github.com/ilya-zlobintsev/amdgpu-sysfs-rs) | **LGPL-3.0-or-later** | reading and writing the amdgpu sysfs interface (overclocking tables, fan curves, power profiles) |
| [`libamdgpu_top`](https://github.com/Umio-Yasuno/amdgpu_top) | MIT | GPU information |
| [`libdrm_amdgpu_sys`](https://github.com/Umio-Yasuno/libdrm-amdgpu-sys-rs) | MIT | libdrm bindings |
| [`egui` / `eframe` / `egui_plot`](https://github.com/emilk/egui) | MIT OR Apache-2.0 | the graphical window |
| [`serde`, `serde_json`, `nix`, ...](https://crates.io) | MIT OR Apache-2.0 | serialization, system calls |

## About the LGPL component

`amdgpu-sysfs` is statically linked into the binary, as is normal for Rust. The complete corresponding
source of this program is public, so you can rebuild it with a modified version of that crate
(`cargo build` with a `[patch.crates-io]` entry, or a vendored copy), which is what the LGPL asks for.
The full license texts are available at <https://www.gnu.org/licenses/lgpl-3.0.html>.

The complete, exact list of dependencies and their versions is in `Cargo.lock`.
