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
      packages = forAllSystems (pkgs:
        let
          system = pkgs.stdenv.hostPlatform.system;
          # Radeon GPU Profiler is proprietary (unfree). Only the `amdgpu-readable-rgp` output
          # below uses a nixpkgs with unfree enabled, so picking that output is your explicit
          # opt-in to AMD's license; the default package never touches unfree software.
          unfreePkgs = import nixpkgs { inherit system; config.allowUnfree = true; };
        in
        rec {
          amdgpu-readable = pkgs.callPackage ./package.nix { };
          amdgpu-readable-rgp = unfreePkgs.callPackage ./package.nix { withRgp = true; };
          default = amdgpu-readable;
        });

      apps = forAllSystems (pkgs:
        let
          system = pkgs.stdenv.hostPlatform.system;
          mk = pkg: { type = "app"; program = "${pkg}/bin/amdgpu-readable"; };
        in
        {
          default = mk self.packages.${system}.default;
          # nix run github:JezSonic/amdgpu-readable#with-rgp   (downloads the unfree Radeon GPU Profiler)
          with-rgp = mk self.packages.${system}.amdgpu-readable-rgp;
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
          ctl = cfg.control;
          bin = "${cfg.package}/bin/amdgpu-readable";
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
                nodes (/dev/dri/*) that the tool reads. With `control.enable` they also join the
                control group and may change fan, power and overclocking settings.
              '';
            };
            control = {
              enable = lib.mkEnableOption ''
                the GPU control daemon: fan curves, power limits and overclocking (a root service
                behind a group-restricted unix socket, like LACT)
              '';
              group = lib.mkOption {
                type = lib.types.str;
                default = "amdgpu-readable";
                description = "Group whose members may talk to the control daemon.";
              };
              overdrive = lib.mkEnableOption ''
                overclocking support by booting with `amdgpu.ppfeaturemask=0xffffffff` (required
                for the overclocking page; it also enables other driver features, see the kernel docs)
              '';
            };
            package = lib.mkOption {
              type = lib.types.package;
              # Built from the system's own pkgs, so your nixpkgs.config (allowUnfree etc.) applies.
              default = pkgs.callPackage ./package.nix { withRgp = cfg.withRgp; };
              defaultText = lib.literalExpression "pkgs.callPackage ./package.nix { withRgp = config.programs.amdgpu-readable.withRgp; }";
              description = "The amdgpu-readable package to install.";
            };
          };

          config = lib.mkIf cfg.enable (lib.mkMerge [
            {
              environment.systemPackages = [ cfg.package ];
              # OpenGL/Vulkan userspace drivers (Mesa RADV), needed by the graphical window.
              hardware.graphics.enable = lib.mkDefault true;
              users.users = lib.genAttrs cfg.users (_: {
                extraGroups = [ "video" "render" ] ++ lib.optional ctl.enable ctl.group;
              });
            }

            (lib.mkIf ctl.enable {
              users.groups.${ctl.group} = { };

              systemd.sockets.amdgpu-readable = {
                description = "amdgpu-readable GPU control socket";
                wantedBy = [ "sockets.target" ];
                socketConfig = {
                  ListenStream = "/run/amdgpu-readable.sock";
                  SocketMode = "0660";
                  SocketUser = "root";
                  SocketGroup = ctl.group;
                };
              };

              systemd.services.amdgpu-readable = {
                description = "amdgpu-readable GPU control daemon (fan curves, power limits, overclocking)";
                requires = [ "amdgpu-readable.socket" ];
                after = [ "amdgpu-readable.socket" ];
                wantedBy = [ "multi-user.target" ];
                serviceConfig = {
                  ExecStart = "${bin} daemon";
                  # Whatever happens to the daemon, never leave the fan in manual mode.
                  ExecStopPost = "${bin} daemon --restore-fans";
                  StateDirectory = "amdgpu-readable";
                  Restart = "on-failure";
                  RestartSec = 2;
                  # Hardening. Writing to /sys needs root but no capabilities; ProtectKernelTunables
                  # must stay off because it would make /sys read-only.
                  NoNewPrivileges = true;
                  ProtectSystem = "strict";
                  ProtectHome = true;
                  PrivateTmp = true;
                  ProtectKernelModules = true;
                  ProtectControlGroups = true;
                  RestrictAddressFamilies = "AF_UNIX";
                  RestrictNamespaces = true;
                  LockPersonality = true;
                  MemoryDenyWriteExecute = true;
                  SystemCallArchitectures = "native";
                };
              };
            })

            (lib.mkIf ctl.overdrive {
              boot.kernelParams = [ "amdgpu.ppfeaturemask=0xffffffff" ];
            })
          ]);
        };
    };
}
