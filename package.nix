{
  lib,
  rustPlatform,
  pkg-config,
  libdrm,
  makeWrapper,
  rocmPackages,
  rgp,
  # amd-smi w PATH wrappera (sekcja "amdsmi"); wolne oprogramowanie
  withAmdSmi ? true,
  # Radeon GPU Profiler jest unfree – włączane jawnie (wymaga allowUnfree)
  withRgp ? false,
}:

rustPlatform.buildRustPackage {
  pname = "amdgpu-readable";
  version = "0.1.0";

  src = lib.cleanSource ./.;
  cargoLock.lockFile = ./Cargo.lock;

  nativeBuildInputs = [ pkg-config makeWrapper ];
  buildInputs = [ libdrm ];

  # Narzędzia dokładamy na KONIEC PATH, więc własne wersje użytkownika mają pierwszeństwo.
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
    description = "Czytelny podgląd wszystkich informacji o karcie AMD (amdgpu_top + sysfs + amd-smi + RGP)";
    license = lib.licenses.mit;
    platforms = [ "x86_64-linux" "aarch64-linux" ];
    mainProgram = "amdgpu-readable";
  };
}
