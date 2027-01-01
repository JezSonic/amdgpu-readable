# Built both by CI (release assets) and by COPR (see .copr/Makefile).
# `pkg_version` is injected by the Makefile from Cargo.toml so the tag, Cargo.toml and RPM agree.
Name:           amdgpu-readable
Version:        %{?pkg_version}%{!?pkg_version:0.1.0}
Release:        1%{?dist}
Summary:        Readable view of all information about an AMD GPU
# Licenses of the statically linked Rust crates are not listed here; this spec is meant for COPR
# and release assets, not for inclusion in the Fedora repositories.
License:        MIT
URL:            https://github.com/JezSonic/amdgpu-readable
Source0:        %{name}-%{version}.tar.gz

BuildRequires:  rust >= 1.85
BuildRequires:  cargo
BuildRequires:  gcc
BuildRequires:  pkgconfig
BuildRequires:  pkgconfig(libdrm)
BuildRequires:  pkgconfig(libdrm_amdgpu)
BuildRequires:  desktop-file-utils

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

%prep
%autosetup -n %{name}-%{version}

%build
# Needs network access to fetch crates (enable "internet access" for COPR builds).
cargo build --release --locked

%install
install -Dm755 target/release/%{name} %{buildroot}%{_bindir}/%{name}
install -Dm644 pkg/%{name}.desktop %{buildroot}%{_datadir}/applications/%{name}.desktop
install -Dm644 res/%{name}.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/%{name}.svg

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/%{name}.desktop

%files
%license LICENSE
%doc README.md
%{_bindir}/%{name}
%{_datadir}/applications/%{name}.desktop
%{_datadir}/icons/hicolor/scalable/apps/%{name}.svg

%changelog
* Fri Jan 01 2027 amdgpu-readable contributors - %{version}-1
- Automated build from the upstream release, see the GitHub release notes for the changelog.
