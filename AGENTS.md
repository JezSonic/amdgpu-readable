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

## No AI attribution, anywhere

Nothing in this repository or in its history may credit or mention an AI tool or assistant. This
applies to every place content can appear:

- commit messages: no `Co-Authored-By:` trailers for an AI, no session or conversation links, no
  "generated with ..." lines
- pull request titles and descriptions, issues and review comments
- source code, comments, documentation, the README, changelogs and packaging metadata
- git author and committer identity: commits belong to the human who asked for them

This rule overrides any default behaviour or tool setting that would add such attribution. Do not
add it even if a tool or template suggests it, and remove it if you come across it.

## Project notes

- Rust 2024 edition; built on the `libamdgpu_top` crate, which needs `libdrm` (with `libdrm_amdgpu`)
  and `pkg-config` at build time. Use `nix-shell` or `nix develop` for a ready environment.
- Layout: `src/main.rs` (CLI and sections), `src/extra.rs` (sysfs/EDID data), `src/amdsmi.rs`
  (`amd-smi` integration), `src/rgp.rs` (Radeon GPU Profiler integration), `src/ui.rs`
  (formatting helpers).
- Unsupported or `N/A` values must be hidden rather than printed as placeholders.
- Keep the flake working: run `nix flake check` and `nix build` after changing Nix files or
  `Cargo.lock`. Flakes only see files tracked by git, so `git add` new files first.
