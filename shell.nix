{ pkgs ? import <nixpkgs> { } }:
let
  # The GUI loads these at runtime (winit/wgpu use dlopen), so they must be on LD_LIBRARY_PATH.
  guiLibs = with pkgs; [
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
pkgs.mkShell {
  nativeBuildInputs = with pkgs; [ cargo rustc pkg-config gcc ];
  buildInputs = with pkgs; [ libdrm ];
  shellHook = ''
    export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath guiLibs}:/run/opengl-driver/lib''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
  '';
  # optional, for the amd-smi and rgp sections:
  #   nix shell nixpkgs#rocmPackages.amdsmi nixpkgs#rgp
}
