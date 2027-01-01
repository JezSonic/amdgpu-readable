# Packaging and releases

## Fedora RPMs

Every published GitHub release triggers `.github/workflows/release.yml`, which

1. checks that the release tag (`vX.Y.Z`) matches `version` in `Cargo.toml`,
2. builds an RPM inside `fedora:43` and `fedora:44` containers from
   `pkg/fedora/amdgpu-readable.spec`,
3. attaches the RPMs to the release, and
4. optionally calls a COPR webhook so the COPR repository rebuilds the new version.

To cut a release: bump `version` in `Cargo.toml`, commit, tag `vX.Y.Z`, and publish a GitHub
release for that tag. Install a built RPM with `sudo dnf install ./amdgpu-readable-*.rpm`.
`workflow_dispatch` re-runs the build for an existing tag.

`ci.yml` builds the RPM and runs the tests on every push and pull request.

## COPR (a `dnf copr enable` repository)

1. Create a COPR project (Fedora versions 43, 44, rawhide; architecture x86_64) and **enable
   "Internet access during builds"** in its settings: the spec runs `cargo build`, which downloads
   crates.
2. Add a package: source type **SCM**, clone URL `https://github.com/JezSonic/amdgpu-readable.git`,
   committish `main`, spec `pkg/fedora/amdgpu-readable.spec`, build SRPM with **`make srpm`**
   (COPR then runs `.copr/Makefile`).
3. Copy the project's custom webhook URL (Settings -> Integrations) into the repository secret
   `COPR_WEBHOOK_URL`. The release workflow calls it after the RPMs are attached.

Users then install with:

```sh
sudo dnf copr enable <copr-user>/amdgpu-readable
sudo dnf install amdgpu-readable
```

## Why not RPM Fusion?

RPM Fusion is not a target for automatic uploads. Its *free* repository carries software with a
free licence that Fedora cannot ship for legal reasons (patents, codecs, ...) and *nonfree* carries
redistributable proprietary software; new packages go through a manual review in Bugzilla and need a
human maintainer. An MIT-licensed monitoring tool does not qualify. Fedora's own repositories would
require packaging every Rust dependency as a separate RPM. COPR plus release assets is what the LACT
project uses, and it is the practical route here.

## Runtime dependencies

The window loads the Wayland/X11/Vulkan libraries at run time (`dlopen`), so they are listed as
explicit `Requires:` in the spec. `amd-smi` and the Radeon GPU Profiler are optional and are not
packaged.
