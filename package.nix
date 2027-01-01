{
  lib,
  rustPlatform,
  pkg-config,
  libdrm,
  makeWrapper,
  rocmPackages,
  rgp,
  # Put amd-smi on the wrapper PATH (used by the "amdsmi" section); free software
  withAmdSmi ? true,
  # Radeon GPU Profiler is unfree, so it is opt-in (requires allowUnfree)
  withRgp ? false,
}:

rustPlatform.buildRustPackage {
  pname = "amdgpu-readable";
  version = "0.1.0";

  src = lib.cleanSource ./.;
  cargoLock.lockFile = ./Cargo.lock;

  nativeBuildInputs = [ pkg-config makeWrapper ];
  buildInputs = [ libdrm ];

  # The tools are appended to the END of PATH, so the user's own versions take precedence.
  postInstall =
    let
      extra =
        lib.optional withAmdSmi rocmPackages.amdsmi
        ++ lib.optional withRgp rgp;
    in
    lib.optionalString (extra != [ ]) ''
      wrapProgram $out/bin/amdgpu-readable \
        --suffix PATH : ${lib.makeBinPath extra}
    '';

  meta = {
    description = "Readable view of all information about an AMD GPU (amdgpu_top + sysfs + amd-smi + RGP)";
    license = lib.licenses.mit;
    platforms = [ "x86_64-linux" "aarch64-linux" ];
    mainProgram = "amdgpu-readable";
  };
}
