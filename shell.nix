{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  nativeBuildInputs = with pkgs; [ cargo rustc pkg-config gcc ];
  buildInputs = with pkgs; [ libdrm ];
  # opcjonalnie, dla sekcji amd-smi i rgp:
  #   nix shell nixpkgs#rocmPackages.amdsmi nixpkgs#rgp
}
