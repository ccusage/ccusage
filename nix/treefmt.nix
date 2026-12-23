{
  inputs,
  lib,
  ...
}:
let
  root = ./..;
in
{
  perSystem =
    {
      config,
      system,
      pkgs,
      ...
    }:
    let
      generator =
        name: script:
        pkgs.writeShellApplication {
          inherit name;
          runtimeInputs = [ pkgs.python3 ];
          text = "python3 blood/${script}.py";
        };
      schemaGen = generator "ccusage-config-schema-gen" "config_schema";
      telemetrySchemaGen = generator "ccusage-telemetry-schema-gen" "telemetry_schema";
      helpGen = generator "ccusage-help-gen" "generate_help";
      generateBunNix = pkgs.writeShellApplication {
        name = "generate-bun-nix";
        runtimeInputs = [
          inputs.bun2nix.packages.${system}.default
          pkgs.coreutils
        ];
        text = ''
          for lockfile in nix/tools/*/bun.lock; do
            toolDir="$(dirname "$lockfile")"
            echo "Regenerating $toolDir"
            (cd "$toolDir" && bun2nix -o bun.nix)
          done
        '';
      };
    in
    {
      packages.generate-bun-nix = generateBunNix;
      treefmt = {
        inherit pkgs;
        projectRoot = root;
        projectRootFile = "flake.nix";

        programs = {
          deadnix.enable = true;
          nixfmt.enable = true;
          statix.enable = true;
          typos = {
            enable = true;
            configFile = "./typos.toml";
          };
        };

        settings.formatter.typos.excludes = [
          "blood/prices/*.json"
          "blood/help_data.blood"
        ];

        settings.global.excludes = [
          ".github/tagpr-template.md"
          "tests/prices/*"
          "tests/cli/fixtures/*"
          "tests/cli/snapshots/*"
          "tests/cli/*_cases/**"
          "nix/tools/*/bun.lock"
          "nix/tools/*/bun.nix"
        ];

        settings.formatter = {
          deadnix.priority = 1;
          statix.priority = 2;
          nixfmt.priority = 3;
          oxfmt = {
            command = lib.getExe pkgs.oxfmt;
            options = [ "--no-error-on-unmatched-pattern" ];
            includes = [ "*" ];
            priority = 4;
          };
          actionlint = {
            command = lib.getExe config.packages.actionlint;
            includes = [
              ".github/workflows/*.yaml"
              ".github/workflows/*.yml"
            ];
            priority = 5;
          };
          zizmor = {
            command = lib.getExe pkgs.zizmor;
            options = [
              "--offline"
              "--min-severity"
              "high"
              "--min-confidence"
              "high"
            ];
            includes = [
              ".github/workflows/*.yaml"
              ".github/workflows/*.yml"
              ".github/actions/*/action.yaml"
              ".github/actions/*/action.yml"
            ];
            priority = 6;
          };
          nufmt = {
            command = lib.getExe pkgs.nufmt;
            includes = [ "*.nu" ];
            priority = 7;
          };
          oxlint = {
            command = lib.getExe config.packages.oxlint;
            options = [
              "--fix"
              "--config"
              "nix/oxlint-check.json"
              "--no-error-on-unmatched-pattern"
            ];
            includes = [
              "*.cjs"
              "*.js"
              "*.jsx"
              "*.mjs"
              "*.ts"
              "*.tsx"
            ];
            priority = 8;
          };
          schema-gen = {
            command = lib.getExe schemaGen;
            includes = [
              "apps/ccusage/config-schema.json"
              "blood/config_schema.py"
              "blood/config_schema/*"
            ];
            priority = 10;
          };
          telemetry-schema-gen = {
            command = lib.getExe telemetrySchemaGen;
            includes = [
              "telemetry/src/v1/ping-schema.gen.ts"
              "blood/telemetry_schema.py"
              "blood/telemetry.blood"
            ];
            priority = 10;
          };
          help-gen = {
            command = lib.getExe helpGen;
            includes = [
              "blood/cli-help.json"
              "blood/cli-commands.json"
              "blood/help_data.blood"
              "blood/generate_help.py"
            ];
            priority = 10;
          };
        };
      };

      apps.generate-schema = {
        type = "app";
        program = lib.getExe schemaGen;
      };
      apps.generate-telemetry-schema = {
        type = "app";
        program = lib.getExe telemetrySchemaGen;
      };
      apps.generate-bun-nix = {
        type = "app";
        program = lib.getExe generateBunNix;
      };
    };
}
