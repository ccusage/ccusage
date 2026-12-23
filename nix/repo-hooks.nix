{ lib, ... }:
{
  perSystem =
    {
      config,
      pkgs,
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
        "help-gen"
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
                  "blood/help_data.blood"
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
            blood-test = {
              glob = [
                "blood/**/*"
                "tests/cli/**/*"
                "tests/prices/**/*"
                "package.nix"
                "default.nix"
                "flake.{nix,lock}"
                "nix/**/*.nix"
                "apps/ccusage/{config-schema,package}.json"
                "package.json"
                "ccusage.example.json"
              ];
              check = "nix build --no-link .#ccusage-tests";
            };
          };
        };
      };
    };
}
