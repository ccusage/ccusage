{
  inputs,
  pkgs,
  root ? ./.,
  platform ? "native",
  arch ? if pkgs.stdenv.hostPlatform.isAarch64 then "arm64" else "x64",
  telemetryEnabled ? false,
  testing ? false,
}:
pkgs.callPackage ./package.nix {
  inherit
    inputs
    root
    platform
    arch
    telemetryEnabled
    testing
    ;
}
