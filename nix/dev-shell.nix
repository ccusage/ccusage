{ inputs, lib, ... }:
{
  perSystem =
    {
      config,
      system,
      pkgs,
      ...
    }:
    let
      gitWtHook = import ./git-wt.nix { inherit pkgs; };
    in
    {
      devShells.default = pkgs.mkShell {
        CCUSAGE_PRICING_JSON_PATH = "${inputs.litellm}";
        BLOOD_PKG_CACHE = "${config.packages.ccusage.passthru.deps}";
        TZDIR = "${pkgs.tzdata}/share/zoneinfo";

        buildInputs =
          (with pkgs; [
            nodejs
            config.packages.pnpm
            config.packages.tirith
            bun
            inputs.bun2nix.packages.${system}.default
            nushell
            config.packages.publint

            blood
            sqlite
            python3
            curl
            pkg-config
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
          ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isDarwin [
            pkgs.apple-sdk_15
            pkgs.llvmPackages.lld
          ];

        shellHook = ''
          just install if-stale

          ${lib.getExe config.packages.syncAgentSkills}
          ${config.repo-hooks.shellHook}
        ''
        + gitWtHook;
      };
    };
}
