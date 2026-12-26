{ inputs, lib, ... }:
let
  root = ./..;
in
{
  perSystem =
    {
      config,
      pkgs,
      craneLib,
      system,
      testArtifacts,
      ...
    }:
    let
      inherit (config.packages.ccusage.passthru)
        commonArgs
        version
        ;
      inherit (testArtifacts) cargoArtifacts;
      rustSrc = import ./rust-src.nix { inherit lib root; };
      repoSrc = lib.cleanSourceWith {
        name = "source";
        src = root;
        filter =
          path: type:
          !(
            type == "directory"
            && builtins.elem (baseNameOf path) [
              "node_modules"
              "target"
              "dist"
              "coverage"
            ]
          );
      };
      clippyArgs = {
        cargoExtraArgs = "--workspace";
        cargoClippyExtraArgs = "--all-targets --config 'build.warnings=\"deny\"'";
      };
      ccusage-clippy = craneLib.cargoClippy (
        commonArgs
        // testArtifacts.consumerArgs
        // clippyArgs
        // {
          src = rustSrc;
          sourceRoot = "source/rust";
          cargoLock = root + /rust/Cargo.lock;
          inherit cargoArtifacts;
          passthru = { inherit clippyArgs; };
        }
      );
      ccusage-profiler-clippy = craneLib.cargoClippy (
        commonArgs
        // testArtifacts.consumerArgs
        // clippyArgs
        // {
          pnameSuffix = "-profiler-clippy";
          cargoExtraArgs = "--package ccusage-core --package ccusage --features ccusage-core/profiling,ccusage/profiling";
          src = rustSrc;
          sourceRoot = "source/rust";
          cargoLock = root + /rust/Cargo.lock;
          inherit cargoArtifacts;
        }
      );
      ccusage-test-only-features = craneLib.mkCargoDerivation (
        commonArgs
        // testArtifacts.consumerArgs
        // {
          pname = "ccusage-test-only-features";
          src = rustSrc;
          sourceRoot = "source/rust";
          cargoLock = root + /rust/Cargo.lock;
          cargoArtifacts = null;
          buildPhaseCargoCommand = ''
            cargo tree --workspace --edges normal,build --target all --prefix none --format '{p}|{f}' \
              | awk -F '|' '{ sub(/ \(\*\)$/, "", $2); split($1, package, " "); n = split($2, features, ","); for (i = 1; i <= n; i++) print package[1], features[i] }' \
              | sort -u > features
            if ! grep -qx 'ccusage-adapter-common sqlite' features; then
              echo "cargo tree output format not understood: ccusage-adapter-common's sqlite feature, active in every release build, is missing" >&2
              exit 1
            fi
            if grep -E ' (frozen-test-data|resolver-trace|test-environment)$' features > leaks; then
              echo "test-only features reach a non-test build:" >&2
              cat leaks >&2
              exit 1
            fi
          '';
          installPhaseCommand = "touch $out";
        }
      );
      ccusage-hawk = craneLib.mkCargoDerivation (
        commonArgs
        // testArtifacts.consumerArgs
        // {
          pname = "ccusage-hawk";
          src = rustSrc;
          sourceRoot = "source/rust";
          cargoLock = root + /rust/Cargo.lock;
          cargoArtifacts = testArtifacts.hawkArtifacts;
          nativeBuildInputs = commonArgs.nativeBuildInputs or [ ] ++ [ config.packages.cargo-hawk ];
          buildPhaseCargoCommand = ''
            cargo hawk check --manifest-path Cargo.toml --target-dir "''${CARGO_TARGET_DIR:-target}" -D warnings
          '';
        }
      );
      ccusage-unsafe-code = import ./unsafe-code-check.nix {
        inherit
          commonArgs
          craneLib
          lib
          root
          ;
        inherit (pkgs) nushell;
        inherit cargoArtifacts;
        withScriptTests = true;
      };
      ccusage-fmt = craneLib.cargoFmt {
        pname = "ccusage-rust";
        inherit version;
        src = rustSrc;
        sourceRoot = "source/rust";
        cargoExtraArgs = "--all";
      };
      bun-nix =
        mkRepoCheck "bun-nix-check"
          [
            config.packages.generate-bun-nix
            pkgs.diffutils
          ]
          ''
            generate-bun-nix
            diff -ru "$src/nix/tools" nix/tools
          '';
      mkRepoCheck =
        name: nativeBuildInputs: command:
        pkgs.runCommand name
          {
            src = repoSrc;
            inherit nativeBuildInputs;
          }
          ''
            cp -R "$src" source
            chmod -R u+w source
            cd source
            ${command}
            touch "$out"
          '';
    in
    {
      checks = {
        benchmark-tests = lib.mkIf (inputs.moonbit.packages ? ${system}) (
          pkgs.runCommand "benchmark-tests"
            {
              nativeBuildInputs = [
                inputs.moonbit.packages.${system}.default
                pkgs.nodejs
                pkgs.bash
                pkgs.flock
                pkgs.time
                pkgs.jq
                pkgs.diffutils
              ];
            }
            ''
              export HOME="$TMPDIR"
              cp ${../apps/ccusage/scripts/benchmark.mbtx} benchmark.mbtx
              cp ${../apps/ccusage/scripts/run-harness} run-harness
              bash run-harness
              touch "$out"
            ''
        );
        benchmark-proof = lib.mkIf (inputs.moonbit.packages ? ${system}) (
          pkgs.runCommand "benchmark-proof"
            {
              nativeBuildInputs = [
                inputs.moonbit.packages.${system}.default
                pkgs.z3
                pkgs.jq
              ];
            }
            ''
              export HOME="$TMPDIR"
              echo 'name = "ccusage/benchmark"' > moon.mod
              echo 'proof_enabled = true' > moon.pkg
              # NOTE(2026-12-26): moon prove requires a package and rejects JS externs. Extract the contracted functions from the script.
              awk '
                /^fn / { body = $0; next }
                body { body = body ORS $0 }
                /^}$/ {
                  if (body ~ /proof_ensure:/) print body
                  body = ""
                }
              ' ${../apps/ccusage/scripts/benchmark.mbtx} > benchmark.mbt
              moon prove
              report=_build/verif/benchmark.proof.json
              jq -e '.result == "success" and .summary.valid >= 6' "$report"
              cp "$report" "$out"
            ''
        );
        ccusage-package = config.packages.ccusage;
        ccusage-tests = config.packages.ccusage-tests;
        clippy-config = mkRepoCheck "clippy-config-check" [ pkgs.nushell ] ''
          nu --no-config-file scripts/check-clippy-config.nu rust
        '';
        models-dev-dependencies = mkRepoCheck "models-dev-dependencies-check" [ pkgs.nushell ] ''
          nu scripts/check-models-dev-dependencies.nu \
            ${inputs.models-dev}/bun.lock nix/tools/models-dev-gen/package.json
        '';
        workspace-dependency-inheritance =
          mkRepoCheck "workspace-dependency-inheritance-check" [ pkgs.nushell ]
            ''
              nu --no-config-file scripts/check-workspace-dependency-inheritance.nu rust
            '';
        comments = mkRepoCheck "comment-check" [ pkgs.nushell pkgs.ast-grep pkgs.just ] ''
          nu --no-config-file scripts/comments/check.nu --source-tree
        '';
        infra-scripts =
          mkRepoCheck "infra-script-tests"
            [
              pkgs.ast-grep
              pkgs.nushell
              pkgs.just
              pkgs.jq
              pkgs.git
            ]
            ''
              nu --no-config-file scripts/comments/tests/check.test.nu
              nu scripts/validate-commit-scope.test.nu
              nu scripts/check-models-dev-dependencies.test.nu
              nu scripts/check-workspace-dependency-inheritance.test.nu
              nu scripts/check-nushell.test.nu
              nu apps/ccusage/scripts/verify-native-package.test.nu
              nu .github/scripts/contribution-gate.test.nu
              nu .github/scripts/check-live-pricing.test.nu
              nu .github/scripts/pricing-lock.test.nu
              nu .github/scripts/upsert-pr-comment.test.nu
              nu .github/scripts/check-links.test.nu
              nu .github/scripts/profile-instructions.test.nu
              nu .github/scripts/binary-size.test.nu
              nu .github/scripts/telemetry-health.test.nu
              nu .github/scripts/workflow-shell.test.nu
              nu .github/scripts/install.test.nu
            '';
        inherit
          bun-nix
          ccusage-clippy
          ccusage-fmt
          ccusage-hawk
          ccusage-profiler-clippy
          ccusage-test-only-features
          ccusage-unsafe-code
          ;
        oxlint = mkRepoCheck "oxlint-check" [ config.packages.oxlint ] ''
          oxlint --config nix/oxlint-check.json .
        '';
        gitleaks = mkRepoCheck "gitleaks-check" [ pkgs.gitleaks ] ''
          gitleaks detect --source . --config .gitleaks.toml --no-git
        '';
        nushell-ide-check = mkRepoCheck "nushell-ide-check" [ pkgs.nushell ] ''
          nu --no-config-file scripts/check-nushell.nu .
        '';
        config-example = mkRepoCheck "config-example-check" [ pkgs.check-jsonschema ] ''
          check-jsonschema --schemafile apps/ccusage/config-schema.json ccusage.example.json
        '';
        publint =
          mkRepoCheck "publint-check"
            [
              config.packages.publint
              pkgs.fd
              pkgs.nodejs
            ]
            ''
              mapfile -t packageManifests < <(fd --type f '^package\.json$' . --exclude nix/tools)

              node - "''${packageManifests[@]}" <<'EOF'
              const fs = require("node:fs");
              const path = require("node:path");

              function touchGeneratedFile(packageDir, relativePath) {
                const targetPath = path.join(packageDir, relativePath);
                fs.mkdirSync(path.dirname(targetPath), { recursive: true });
                if (!fs.existsSync(targetPath)) {
                  fs.writeFileSync(targetPath, "");
                }
                if (!relativePath.endsWith(".exe")) {
                  fs.chmodSync(targetPath, 0o755);
                }
              }

              for (const manifestPath of process.argv.slice(2)) {
                const packageDir = path.dirname(manifestPath);
                const packageJson = JSON.parse(fs.readFileSync(manifestPath, "utf8"));
                if (path.normalize(manifestPath).startsWith("packages/")) {
                  for (const relativePath of packageJson.files ?? []) {
                    if (relativePath.startsWith("bin/")) {
                      touchGeneratedFile(packageDir, relativePath);
                    }
                  }
                }
              }
              EOF

              for packageJson in "''${packageManifests[@]}"; do
                packageDir="$(dirname "$packageJson")"
                echo "Running publint for $packageDir"
                publint run "$packageDir" --pack false
              done
            '';
      };
    };
}
