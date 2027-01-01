{
  lib,
  rustPlatform,
  pkg-config,
  libdrm,
  makeWrapper,
  copyDesktopItems,
  makeDesktopItem,
  rocmPackages,
  rgp,
  wayland,
  libxkbcommon,
  vulkan-loader,
  libGL,
  libx11,
  libxcursor,
  libxi,
  libxrandr,
  libxcb,
  # Build the native window (egui). Disable for a CLI-only package.
  withGui ? true,
  # Put amd-smi on the wrapper PATH (used by the "amdsmi" section); free software
  withAmdSmi ? true,
  # Radeon GPU Profiler is unfree, so it is opt-in (requires allowUnfree)
  withRgp ? false,
}:

let
  # The GUI loads these at runtime (winit/wgpu use dlopen).
  guiLibs = [
    wayland
    libxkbcommon
    vulkan-loader
    libGL
    libx11
    libxcursor
    libxi
    libxrandr
    libxcb
  ];
in
rustPlatform.buildRustPackage {
  pname = "amdgpu-readable";
  version = "0.2.0";

  src = lib.cleanSource ./.;
  cargoLock.lockFile = ./Cargo.lock;

  buildNoDefaultFeatures = !withGui;

  nativeBuildInputs = [ pkg-config makeWrapper ] ++ lib.optional withGui copyDesktopItems;
  buildInputs = [ libdrm ];

  desktopItems = lib.optional withGui (makeDesktopItem {
    name = "amdgpu-readable";
    desktopName = "AMDGPU Readable";
    genericName = "GPU monitor";
    comment = "Readable view of all information about your AMD GPU";
    exec = "amdgpu-readable";
    icon = "amdgpu-readable";
    terminal = false;
    categories = [ "System" "Monitor" ];
    keywords = [ "amd" "gpu" "radeon" "amdgpu" ];
  });

  # Tools are appended to the END of PATH, so the user's own versions take precedence.
  # GUI libraries (and the driver directory on NixOS) go on LD_LIBRARY_PATH.
  postInstall =
    let
      installIcon = lib.optionalString withGui ''
        install -Dm644 res/amdgpu-readable.svg $out/share/icons/hicolor/scalable/apps/amdgpu-readable.svg
      '';
      extraBins =
        lib.optional withAmdSmi rocmPackages.amdsmi
        ++ lib.optional withRgp rgp;
      args =
        # Remember the original LD_LIBRARY_PATH so programs we start do not inherit our GUI libs.
        lib.optionals withGui [ "--run" "export AMDGPU_READABLE_HOST_LD_LIBRARY_PATH=\"\${LD_LIBRARY_PATH-}\"" ]
        ++ lib.optionals (extraBins != [ ]) [ "--suffix" "PATH" ":" (lib.makeBinPath extraBins) ]
        ++ lib.optionals withGui [
          "--suffix" "LD_LIBRARY_PATH" ":" "${lib.makeLibraryPath guiLibs}:/run/opengl-driver/lib"
        ];
    in
    installIcon
    + lib.optionalString (args != [ ]) ''
      wrapProgram $out/bin/amdgpu-readable ${lib.escapeShellArgs args}
    '';

  meta = {
    description = "Readable view of all information about an AMD GPU (amdgpu_top + sysfs + amd-smi + RGP), as text or a native window";
    license = lib.licenses.mit;
    platforms = [ "x86_64-linux" "aarch64-linux" ];
    mainProgram = "amdgpu-readable";
  };
}
