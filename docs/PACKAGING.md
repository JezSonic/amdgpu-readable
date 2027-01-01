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

## Secrets and variables

Add them under *Settings -> Secrets and variables -> Actions*. **All of them are optional**: a step
that lacks its secret is skipped, so the workflow runs unconfigured (it then only attaches unsigned
RPMs to the release).

| Name | Kind | Used for |
|------|------|----------|
| `RPM_GPG_PRIVATE_KEY` | secret | ASCII-armored private key (`gpg --armor --export-secret-keys <id>`); when set, the RPMs are signed and the public key is attached to the release as `RPM-GPG-KEY-amdgpu-readable` |
| `RPM_GPG_PASSPHRASE` | secret | passphrase of that key (omit for a key without one) |
| `COPR_WEBHOOK_URL` | secret | trigger a COPR build through its custom webhook (simplest option) |
| `COPR_API_LOGIN`, `COPR_API_USERNAME`, `COPR_API_TOKEN` | secrets | alternative to the webhook: upload the SRPM with `copr-cli` using the values from <https://copr.fedorainfracloud.org/api/> (the token expires after 180 days) |
| `COPR_PROJECT` | variable | COPR project for the API route, e.g. `youruser/amdgpu-readable` |

Use either the webhook or the API token, not both (with a token set, the webhook is ignored).
The signing and COPR-API steps have not been exercised against a real key/project yet.

## COPR (a `dnf copr enable` repository)

1. Create a COPR project (Fedora 43, 44 and rawhide; architecture x86_64) and **enable
   "Internet access during builds"** in its settings: the spec runs `cargo build`, which downloads
   crates.
2. Either
   - **webhook route:** add a package with source type **SCM**, clone URL
     `https://github.com/JezSonic/amdgpu-readable.git`, committish `main`, spec
     `pkg/fedora/amdgpu-readable.spec`, and *Build SRPM with* **`make srpm`** (COPR then runs
     `.copr/Makefile`). Copy the project's custom webhook URL (Settings -> Integrations) into the
     `COPR_WEBHOOK_URL` secret; or
   - **API route:** set the `COPR_API_*` secrets and the `COPR_PROJECT` variable; the release
     workflow uploads the SRPM itself, no package definition is needed beyond creating the project.

Users then install with:

```sh
sudo dnf copr enable <copr-user>/amdgpu-readable
sudo dnf install amdgpu-readable
```

COPR signs its own repositories; the `RPM_GPG_*` secrets only affect the RPMs attached to GitHub
releases.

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
