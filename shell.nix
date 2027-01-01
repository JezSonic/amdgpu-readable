{ pkgs ? import <nixpkgs> { } }:
pkgs.mkShell {
  nativeBuildInputs = with pkgs; [ cargo rustc pkg-config gcc ];
  buildInputs = with pkgs; [ libdrm ];
  # optional, for the amd-smi and rgp sections:
  #   nix shell nixpkgs#rocmPackages.amdsmi nixpkgs#rgp
}
