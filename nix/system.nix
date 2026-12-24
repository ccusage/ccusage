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
                version = "0.0.22";
                source = "sha256-cKTClYp7lGg7g7yUDybvZFtJP488VRgGp9hx7z3NXhI=";
                archives = {
                  aarch64-darwin = {
                    host = "macos-arm64";
                    sha256 = "c25990eff1787df0a1be04a66173f5f46c32d0c9c90766ec3b28a70d6f17d5c4";
                  };
                  x86_64-linux = {
                    host = "linux-x86_64";
                    sha256 = "f2189452575967f00d754e8a9c67dc6a915f9d8e8110b65514dcf52547e20b7b";
                  };
                  aarch64-linux = {
                    host = "linux-arm64";
                    sha256 = "2a40114ff137097ea3910351f8859762712af567d5d4387ccf92ed15071da468";
                  };
                };
              };
            };
          })
        ];
      };
    };
}
