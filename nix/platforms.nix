{ inputs, lib, ... }:
{
  perSystem =
    { config, pkgs, ... }:
    let
      host = pkgs.stdenv.hostPlatform;
      arch = if host.isAarch64 then "arm64" else "x64";
      build = args: import ../default.nix ({ inherit inputs pkgs; } // args);
      platforms = [
        "linux"
        "win32"
      ]
      ++ lib.optional host.isDarwin "darwin";
      targets = lib.cartesianProduct {
        platform = platforms;
        arch = [
          "arm64"
          "x64"
        ];
        telemetryEnabled = [
          false
          true
        ];
      };
      release =
        target:
        let
          suffix = lib.optionalString target.telemetryEnabled "-telemetry";
        in
        lib.nameValuePair "ccusage-release-${target.platform}-${target.arch}${suffix}" (build target);
    in
    {
      packages =
        builtins.listToAttrs (map release targets)
        // {
          ccusage-tests = build { testing = true; };
          ccusage-static = config.packages."ccusage-release-linux-${arch}";
          ccusage-static-no-pgo = config.packages.ccusage-static.override { profileGuided = false; };
        }
        // lib.optionalAttrs host.isDarwin {
          ccusage-darwin-x64 = config.packages.ccusage-release-darwin-x64;
        };
    };
}
