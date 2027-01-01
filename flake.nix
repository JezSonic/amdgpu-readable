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
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.default}/bin/amdgpu-readable";
        };
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
          packages = with pkgs; [ cargo rustc rust-analyzer clippy rocmPackages.amdsmi ];
          # The GUI loads these at runtime (winit/wgpu use dlopen).
          shellHook = ''
            export LD_LIBRARY_PATH="${
              pkgs.lib.makeLibraryPath (with pkgs; [
                wayland libxkbcommon vulkan-loader libGL libx11 libxcursor libxi libxrandr libxcb
              ])
            }:/run/opengl-driver/lib''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
          '';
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
            withRgp = lib.mkEnableOption "Radeon GPU Profiler on the tool's PATH (unfree: also needs allowUnfree for \"rgp\")";
            users = lib.mkOption {
              type = lib.types.listOf lib.types.str;
              default = [ ];
              example = [ "alice" ];
              description = ''
                Users that get the `video` and `render` groups, which grant access to the GPU device
                nodes (/dev/dri/*) that the tool reads.
              '';
            };
            package = lib.mkOption {
              type = lib.types.package;
              default = self.packages.${pkgs.stdenv.hostPlatform.system}.default.override { withRgp = cfg.withRgp; };
              defaultText = lib.literalExpression "amdgpu-readable.packages.<system>.default";
              description = "The amdgpu-readable package to install.";
            };
          };
          config = lib.mkIf cfg.enable {
            environment.systemPackages = [ cfg.package ];
            # OpenGL/Vulkan userspace drivers (Mesa RADV), needed by the graphical window.
            hardware.graphics.enable = lib.mkDefault true;
            users.users = lib.genAttrs cfg.users (_: { extraGroups = [ "video" "render" ]; });
          };
        };
    };
}
