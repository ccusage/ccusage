{ lib, ... }:
let
  root = ./..;
in
{
  perSystem =
    {
      config,
      pkgs,
      craneLib,
      testArtifacts,
      ...
    }:
    let
      inherit (config.packages.ccusage.passthru) commonArgs;
      testSrc = import ./rust-src.nix { inherit lib root; };
      testArgs =
        commonArgs
        // testArtifacts.consumerArgs
        // {
          src = testSrc;
          sourceRoot = "source/rust";
          cargoLock = root + /rust/Cargo.lock;
          nativeBuildInputs = commonArgs.nativeBuildInputs or [ ] ++ [ pkgs.jq ];
          inherit (testArtifacts) cargoArtifacts;
          passthru = { inherit (testArtifacts) cargoArtifacts; };
          doCheck = true;
          TZDIR = "${pkgs.tzdata}/share/zoneinfo";
          preBuild = ''
            export HOME=$(mktemp -d)
          '';
        };
    in
    {
      packages.ccusage-tests = craneLib.cargoTest (
        testArgs
        // {
          cargoExtraArgs = "--workspace";
          postCheck = ''
            cargo test --locked --offline --package ccusage-effects --no-default-features
          '';
        }
      );
      checks.ccusage-profiler-tests = craneLib.cargoTest (
        testArgs
        // {
          pnameSuffix = "-profiler";
          cargoExtraArgs = "--package ccusage-core --package ccusage --features ccusage-core/profiling,ccusage/profiling";
        }
      );
    };
}
