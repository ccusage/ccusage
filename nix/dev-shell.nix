{ inputs, lib, ... }:
{
  perSystem =
    {
      config,
      system,
      pkgs,
      rustToolchain,
      ...
    }:
    let
      gitWtHook = import ./git-wt.nix { inherit pkgs; };
    in
    {
      devShells.default = pkgs.mkShell {
        CCUSAGE_PRICING_JSON_PATH = "${inputs.litellm}";
        CCUSAGE_SCHEMA_GEN_FROM_WORKSPACE = "1";

        RUSTFLAGS = with config.packages.ccusage.passthru; "${linkerRustflags} ${frontendRustflags}";

        buildInputs =
          (with pkgs; [
            nodejs
            config.packages.pnpm
            config.packages.tirith
            bun
            inputs.bun2nix.packages.${system}.default
            nushell
            config.packages.publint

            rustToolchain
            config.packages.cargo-hawk
            cargo-edit
            cargo-insta
            (cargo-llvm-cov.overrideAttrs { doCheck = false; })
            pkg-config
            openssl
            config.treefmt.build.wrapper
            nixfmt
            deadnix
            statix
            typos
            typos-lsp
            oxfmt
            config.packages.actionlint
            config.packages.blacksmith
            zizmor
            config.packages.oxlint
            just
            clj-kondo
            config.repo-hooks.runner
            gitleaks
            renovate
            jq
            git
            git-wt
            gh
            hyperfine
            similarity
            ast-grep
            ripgrep
            fd
            fzf
            delta
            dust
          ])
          ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
            pkgs.mold
          ]
          ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isDarwin [
            pkgs.apple-sdk_15
            pkgs.llvmPackages.lld
          ];

        shellHook = ''
          export RUSTC_WRAPPER="''${RUSTC_WRAPPER-${lib.getExe pkgs.sccache}}"

          just install if-stale

          ${lib.getExe config.packages.syncAgentSkills}
          ${config.repo-hooks.shellHook}
        ''
        + gitWtHook;
      };
    };
}
