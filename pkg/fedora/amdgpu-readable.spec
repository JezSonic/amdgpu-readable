# Built both by CI (release assets) and by COPR (see .copr/Makefile).
# `pkg_version` is injected by the Makefile from Cargo.toml so the tag, Cargo.toml and RPM agree.
Name:           amdgpu-readable
Version:        %{?pkg_version}%{!?pkg_version:0.2.0}
Release:        1%{?dist}
Summary:        Readable view of all information about an AMD GPU
# amdgpu-sysfs (LGPL-3.0-or-later) is linked in statically. The licenses of the other Rust crates are
# not listed here; this spec is meant for COPR and release assets, not for the Fedora repositories.
License:        MIT AND LGPL-3.0-or-later
URL:            https://github.com/JezSonic/amdgpu-readable
Source0:        %{name}-%{version}.tar.gz

BuildRequires:  rust >= 1.85
BuildRequires:  cargo
BuildRequires:  gcc
BuildRequires:  pkgconfig
BuildRequires:  pkgconfig(libdrm)
BuildRequires:  pkgconfig(libdrm_amdgpu)
BuildRequires:  desktop-file-utils
BuildRequires:  systemd-rpm-macros

Requires(pre):  shadow-utils
%{?systemd_requires}

# The window loads these at runtime (winit/wgpu use dlopen), so rpm cannot detect them.
Requires:       libdrm
Requires:       vulkan-loader
Requires:       mesa-vulkan-drivers
Requires:       libxkbcommon
Requires:       libwayland-client
Requires:       libX11
Requires:       libXcursor
Requires:       libXi
Requires:       libXrandr
Requires:       libxcb
Recommends:     libglvnd-opengl

%description
amdgpu-readable shows all available information about an AMD GPU in a native window (live gauges
and charts, a page for every section, search) or as text in the terminal. It builds on
libamdgpu_top and adds data from sysfs, EDID, per-process usage, amd-smi and the Radeon GPU
Profiler.

It can also control the GPU (fan curves, power limits, overclocking) through a small root daemon
that is shipped disabled: enable it with `systemctl enable --now amdgpu-readable.socket
amdgpu-readable.service` and add your user to the `amdgpu-readable` group.

%prep
%autosetup -n %{name}-%{version}

%build
# Needs network access to fetch crates (enable "internet access" for COPR builds).
cargo build --release --locked

%install
install -Dm755 target/release/%{name} %{buildroot}%{_bindir}/%{name}
install -Dm644 pkg/%{name}.desktop %{buildroot}%{_datadir}/applications/%{name}.desktop
install -Dm644 res/%{name}.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/%{name}.svg
install -Dm644 pkg/systemd/%{name}.service %{buildroot}%{_unitdir}/%{name}.service
install -Dm644 pkg/systemd/%{name}.socket %{buildroot}%{_unitdir}/%{name}.socket

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/%{name}.desktop

%pre
getent group amdgpu-readable >/dev/null || groupadd -r amdgpu-readable
exit 0

%post
%systemd_post %{name}.socket %{name}.service

%preun
%systemd_preun %{name}.socket %{name}.service

%postun
%systemd_postun_with_restart %{name}.socket %{name}.service

%files
%license LICENSE
%doc README.md
%{_bindir}/%{name}
%{_datadir}/applications/%{name}.desktop
%{_datadir}/icons/hicolor/scalable/apps/%{name}.svg
%{_unitdir}/%{name}.service
%{_unitdir}/%{name}.socket

%changelog
* Fri Jan 01 2027 amdgpu-readable contributors - %{version}-1
- Automated build from the upstream release, see the GitHub release notes for the changelog.
