{ lib, ... }:
{
  perSystem =
    {
      config,
      pkgs,
      rustToolchain,
      ...
    }:
    let
      hookCommand =
        name: runtimeInputs: text:
        lib.getExe (
          pkgs.writeShellApplication {
            name = "ccusage-hook-${name}";
            inherit runtimeInputs text;
          }
        );
      inherit (config.checks.ccusage-clippy.passthru.clippyArgs) cargoExtraArgs cargoClippyExtraArgs;
      treefmt = lib.getExe config.treefmt.build.wrapper;
      gitleaks = lib.getExe pkgs.gitleaks;
      scriptGlob = map (ext: "**/*.${ext}") [
        "ts"
        "tsx"
        "js"
        "jsx"
        "mjs"
        "cjs"
      ];
      renovateConfigValidator = {
        glob = [
          "**/renovate.json"
          "**/renovate.json5"
        ];
        check = "${pkgs.renovate}/bin/renovate-config-validator --strict";
      };
      generators = [
        "schema-gen"
        "telemetry-schema-gen"
      ];
      generatorTreefmt = "${treefmt} --no-cache --formatters ${lib.concatStringsSep "," generators}";
      # NOTE(2026-12-04): hk quotes {{files}} but inserts its other variables as they are. Paths can hold spaces or quotes, so these are single-quoted for the shell.
      shellQuoted = var: "'{{${var} | replace(from=\"'\", to=`'\"'\"'`)}}'";
    in
    {
      repo-hooks = {
        check.enable = false;
        settings.hooks = {
          pre-commit = {
            fix = true;
            stash = "git";
            steps = {
              renovate-config-validator = renovateConfigValidator;
              treefmt = {
                glob = "**/*";
                check = "${treefmt} --fail-on-change --no-cache {{files}}";
                fix = "${treefmt} {{files}}";
              };
              # NOTE(2026-12-04): hk stages only the files a step was given. The schema generators write files they were not given, so this step stages those outputs explicitly.
              generated-schemas = {
                glob = lib.concatMap (name: config.treefmt.settings.formatter.${name}.includes) generators;
                depends = [ "treefmt" ];
                check = "${generatorTreefmt} --fail-on-change {{files}}";
                fix = "${generatorTreefmt} {{files}}";
                stage = [
                  "apps/ccusage/config-schema.json"
                  "telemetry/src/v1/ping-schema.gen.ts"
                ];
              };
              gitleaks = {
                depends = [
                  "treefmt"
                  "generated-schemas"
                ];
                check = "${gitleaks} protect --staged --config .gitleaks.toml";
              };
            };
          };

          commit-msg.steps.commit-scope.check = "${lib.getExe pkgs.nushell} scripts/validate-commit-scope.nu ${shellQuoted "commit_msg_file"}";

          pre-push.steps = {
            renovate-config-validator = renovateConfigValidator;
            treefmt = {
              glob = "**/*";
              check = "${treefmt} --fail-on-change";
            };
            gitleaks.check = "${gitleaks} detect --config .gitleaks.toml";
            oxlint = {
              glob = scriptGlob;
              check = "${lib.getExe config.packages.oxlint} .";
            };
            clippy = {
              glob = "rust/**/*.rs";
              check = hookCommand "clippy" [
                rustToolchain
              ] "cargo clippy --manifest-path rust/Cargo.toml ${cargoExtraArgs} ${cargoClippyExtraArgs}";
            };
            # NOTE(2026-12-04): HK_TO_REF names only the first ref of a push. Each ref git is pushing is checked here, read from the hook's input lines.
            comments.check = "${
              hookCommand "comments"
                [
                  pkgs.nushell
                  pkgs.ast-grep
                  pkgs.just
                  pkgs.git
                  pkgs.gnutar
                ]
                ''
                  refs=()
                  while read -r _ local _ _; do
                    [[ -z "$local" || "$local" =~ ^0+$ ]] || refs+=("$local")
                  done <<<"''${1:-}"
                  if [[ -z "''${1:-}" ]]; then
                    if [[ -n "''${HK_TO_REF:-}" ]]; then
                      exec nu --no-config-file scripts/comments/check.nu --ref "$HK_TO_REF"
                    fi
                    exec nu --no-config-file scripts/comments/check.nu
                  fi
                  status=0
                  for ref in "''${refs[@]}"; do
                    nu --no-config-file scripts/comments/check.nu --ref "$ref" || status=1
                  done
                  exit "$status"
                ''
            } ${shellQuoted "hook_stdin"}";
            node-test = {
              glob = scriptGlob;
              depends = [ "oxlint" ];
              check = hookCommand "node-test" [
                pkgs.just
                pkgs.nodejs
              ] "just test-node";
            };
            cargo-test = {
              glob = [
                "rust/**/*.rs"
                "rust/**/Cargo.toml"
                "rust/Cargo.lock"
              ];
              depends = [ "clippy" ];
              check = hookCommand "cargo-test" [
                pkgs.just
                rustToolchain
              ] "just rust::test";
            };
          };
        };
      };
    };
}
