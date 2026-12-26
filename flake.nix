{
  description = "Usage analysis tool for Claude Code";

  nixConfig = {
    extra-substituters = [ "https://ryoppippi.cachix.org" ];
    extra-trusted-public-keys = [
      "ryoppippi.cachix.org-1:b2LbtWNvJeL/qb1B6TYOMK+apaCps4SCbzlPRfSQIms="
    ];
  };

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    # NOTE(2026-11-17): Tirith 0.4.2 rejects valid workflow bodies as incomplete (sheeki03/tirith#260). Keep the working pin until the workflow scan passes.
    tirith-nixpkgs.url = "github:NixOS/nixpkgs/91cc1fdf6831e29b6c98768e721a72241f3d0797";
    bun2nix = {
      url = "github:nix-community/bun2nix/0456acb1b7394fc14c414b056aa889df5124943a";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    moonbit = {
      url = "github:moonbit-community/moonbit-overlay/8051e7c533c37c3d7742885cbca01a3ecffff4d2";
      inputs.nixpkgs.follows = "nixpkgs";
      inputs.treefmt-nix.follows = "treefmt-nix";
    };
    crane.url = "github:ipetkov/crane";
    flake-parts.url = "github:hercules-ci/flake-parts";
    agent-skills = {
      url = "github:Kyure-A/agent-skills-nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    # NOTE(2026-12-03): Keep repo-hooks on its own nixpkgs. Its hk then matches the build on ryoppippi.cachix.org instead of compiling locally.
    repo-hooks.url = "github:x-ryoppippi/repo-hooks.nix";
    litellm = {
      url = "file+https://raw.githubusercontent.com/BerriAI/litellm/11ca57fccd00c4cff36e36335e9eb74588814179/model_prices_and_context_window.json";
      flake = false;
    };
    models-dev = {
      url = "github:anomalyco/models.dev";
      flake = false;
    };
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    treefmt-nix = {
      url = "github:numtide/treefmt-nix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    inputs@{ flake-parts, ... }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];

      imports = [
        inputs.treefmt-nix.flakeModule
        inputs.repo-hooks.flakeModules.default
        ./nix/system.nix
        ./nix/agent-skills.nix
        ./nix/treefmt.nix
        ./nix/repo-hooks.nix
        ./nix/packages.nix
        ./nix/pnpm.nix
        ./nix/tirith.nix
        ./nix/static-package.nix
        ./nix/darwin-package.nix
        ./nix/tests.nix
        ./nix/checks.nix
        ./nix/dev-shell.nix
      ];
    };
}
