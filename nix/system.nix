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
                version = "0.0.21";
                source = "sha256-nAwCPF72hfZpBt4WI1nAnGF8cLv1bdAKvuy/AJFdlBw=";
                archives = {
                  aarch64-darwin = {
                    host = "macos-arm64";
                    sha256 = "6e9ab48ee402bbec2d22ac5fcf414ab01d2fe5faec5a52c6204df1d299245f5a";
                  };
                  x86_64-linux = {
                    host = "linux-x86_64";
                    sha256 = "d04da5052614a835d88a8b8f8e6a49d1a0351bdb8d20b0428f71d397247ab53c";
                  };
                  aarch64-linux = {
                    host = "linux-arm64";
                    sha256 = "6b64e1616218c160e4d42788cf559bff881f454b457e60e7df96f60ffa298870";
                  };
                };
              };
            };
          })
        ];
      };
    };
}
