# Instructions for AI agents and contributors

## Language: everything is in English

All content in this repository **must be written in English**, with no exceptions:

- source code comments and doc comments (`//`, `///`, `//!`)
- all user-facing text: CLI output, section titles, labels, help text, error and status messages
- `README.md` and any other documentation
- commit messages and pull request descriptions
- Nix files (comments, option descriptions, package metadata)
- identifiers (variables, functions, types, modules)

Do not introduce Polish (or any other language) in new code or documentation, and translate any
non-English text you come across when touching a file. This applies regardless of the language
the conversation with the user happens to be in.

## Project notes

- Rust 2024 edition; built on the `libamdgpu_top` crate, which needs `libdrm` (with `libdrm_amdgpu`)
  and `pkg-config` at build time. Use `nix-shell` or `nix develop` for a ready environment.
- Layout: `src/main.rs` (CLI and sections), `src/extra.rs` (sysfs/EDID data), `src/amdsmi.rs`
  (`amd-smi` integration), `src/rgp.rs` (Radeon GPU Profiler integration), `src/ui.rs`
  (formatting helpers).
- Unsupported or `N/A` values must be hidden rather than printed as placeholders.
- Keep the flake working: run `nix flake check` and `nix build` after changing Nix files or
  `Cargo.lock`. Flakes only see files tracked by git, so `git add` new files first.
