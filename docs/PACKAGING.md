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

One-time setup (steps verified against the COPR documentation and `copr-cli --help`):

1. Create a Fedora account at <https://accounts.fedoraproject.org> and log in to
   <https://copr.fedorainfracloud.org> with it.
2. Open <https://copr.fedorainfracloud.org/api/>, copy the generated config into `~/.config/copr`
   and install the client (`sudo dnf install copr-cli`, or `nix shell nixpkgs#copr-cli`).
3. Create the project. **Internet access during builds is off by default and must be enabled**,
   because the spec runs `cargo build`, which downloads crates:

   ```sh
   copr-cli create amdgpu-readable \
     --chroot fedora-43-x86_64 --chroot fedora-44-x86_64 --chroot fedora-rawhide-x86_64 \
     --enable-net on \
     --description "Readable view of all information about an AMD GPU (native window + terminal)" \
     --instructions "sudo dnf copr enable <user>/amdgpu-readable && sudo dnf install amdgpu-readable"
   ```

4. Add the package. The `make srpm` method runs `.copr/Makefile` from the repository (COPR calls
   `make -f .copr/Makefile srpm outdir=<dir> spec=<spec>`), which is what this project provides:

   ```sh
   copr-cli add-package-scm amdgpu-readable \
     --name amdgpu-readable \
     --clone-url https://github.com/JezSonic/amdgpu-readable.git \
     --commit main \
     --spec pkg/fedora/amdgpu-readable.spec \
     --method make_srpm \
     --webhook-rebuild on
   ```

5. Connect CI (pick **one** route, see the table above):
   - **Webhook:** in the project, open *Settings -> Integrations* and take the *custom webhook* URL,
     which has the form `https://copr.fedorainfracloud.org/webhooks/custom/<ID>/<UUID>/amdgpu-readable/`
     (the last part is the package name; the package must exist). Store it as the repository
     secret `COPR_WEBHOOK_URL`. COPR rebuilds the package from `main` when the release workflow
     POSTs to it. Publish releases from `main` after bumping `version` in `Cargo.toml`.
   - **API token:** store the values from step 2 as `COPR_API_LOGIN`, `COPR_API_USERNAME` and
     `COPR_API_TOKEN`, and the project (`<user>/amdgpu-readable`) as the variable `COPR_PROJECT`.
     The release workflow then uploads the SRPM itself. The token expires after about half a year
     and has to be renewed.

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
