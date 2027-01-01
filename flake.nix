{
  description = "amdgpu-readable - a readable view of all information about an AMD GPU";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      # The variant with Radeon GPU Profiler (unfree) is `.override { withRgp = true; }`
      # or the programs.amdgpu-readable.withRgp option of the NixOS module.
      packages = forAllSystems (pkgs: rec {
        amdgpu-readable = pkgs.callPackage ./package.nix { };
        default = amdgpu-readable;
      });

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.system}.default}/bin/amdgpu-readable";
        };
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.system}.default ];
          packages = with pkgs; [ cargo rustc rust-analyzer clippy rocmPackages.amdsmi ];
        };
      });

      # Overlay: pkgs.amdgpu-readable
      overlays.default = final: _prev: {
        amdgpu-readable = final.callPackage ./package.nix { };
      };

      # NixOS: imports = [ amdgpu-readable.nixosModules.default ]; programs.amdgpu-readable.enable = true;
      nixosModules.default =
        { config, lib, pkgs, ... }:
        let
          cfg = config.programs.amdgpu-readable;
        in
        {
          options.programs.amdgpu-readable = {
            enable = lib.mkEnableOption "amdgpu-readable (readable view of AMD GPU information)";
            withRgp = lib.mkEnableOption "Radeon GPU Profiler on the tool's PATH (unfree)";
            package = lib.mkOption {
              type = lib.types.package;
              default = self.packages.${pkgs.stdenv.hostPlatform.system}.default.override { withRgp = cfg.withRgp; };
              defaultText = lib.literalExpression "amdgpu-readable.packages.<system>.default";
              description = "The amdgpu-readable package to install.";
            };
          };
          config = lib.mkIf cfg.enable {
            environment.systemPackages = [ cfg.package ];
          };
        };
    };
}
