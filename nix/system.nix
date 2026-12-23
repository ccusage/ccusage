{ inputs, ... }:
{
  perSystem =
    { system, ... }:
    {
      _module.args.pkgs = import inputs.nixpkgs {
        inherit system;
        overlays = [
          inputs.blood-nix.overlays.default
          (_: previous: {
            blood = previous.blood.override {
              sources = {
                version = "0.0.20";
                source = "sha256-RkPexNHGgn8bID0+2mP7otw2nbxBY3uH7w0r8uy3XQQ=";
                archives = {
                  aarch64-darwin = {
                    host = "macos-arm64";
                    sha256 = "37dc883a2d77a5331526331da3afc10ed796ebaae739c5d676e05614f3cd4d92";
                  };
                  x86_64-linux = {
                    host = "linux-x86_64";
                    sha256 = "84c56ebaf9043debfb346ecb1e1463bfe58f95ad533884f2b26b890d7d7d91c7";
                  };
                  aarch64-linux = {
                    host = "linux-arm64";
                    sha256 = "0a743a752bc9577bb88f3b4a73ca159025f5397d893754c868adaec1799b280c";
                  };
                };
              };
            };
          })
        ];
      };
    };
}
