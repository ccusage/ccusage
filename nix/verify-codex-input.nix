{
  autoPatchelfHook,
  fetchurl,
  lib,
  runCommand,
  rust-bin,
  stdenv,
  unzip,
}:
let
  version = "0.2026.12.20.7c69201";
  rust = rust-bin.stable."1.100.1".minimal;
  releases = {
    aarch64-darwin = {
      target = "arm64-macos";
      hash = "sha256-K00XNpyOjhnSBFXNqKwFdoXA8HNUg+qWT5n0x7pWYnw=";
    };
    aarch64-linux = {
      target = "arm64-linux";
      hash = "sha256-Vqfo4GXoa4+wUy9VQ8cpAGH4yGsHiNFd+LaosfIruKo=";
    };
    x86_64-linux = {
      target = "x86-linux";
      hash = "sha256-6trvF5I0Pnu4wiDWNBHSKNiYCF9aZrynnhV1TPRDs2U=";
    };
  };
  inherit (releases.${stdenv.hostPlatform.system}) target hash;
  archive = fetchurl {
    url = "https://github.com/verus-lang/verus/releases/download/release/${version}/verus-${version}-${target}.zip";
    inherit hash;
  };
in
runCommand "verify-codex-input"
  {
    nativeBuildInputs = [ unzip ] ++ lib.optionals stdenv.hostPlatform.isLinux [ autoPatchelfHook ];
    buildInputs = [ rust ] ++ lib.optionals stdenv.hostPlatform.isLinux [ stdenv.cc.cc.lib ];
  }
  ''
    unzip -q ${archive}
    cd verus-${target}
    ${lib.optionalString stdenv.hostPlatform.isLinux "autoPatchelf ."}
    ${lib.optionalString stdenv.hostPlatform.isDarwin "export DYLD_FALLBACK_LIBRARY_PATH=${rust}/lib"}
    export VERUS_Z3_PATH="$PWD/z3"
    ./rust_verify --sysroot ${rust} --edition=2024 --crate-type=lib --crate-name codex_input \
      --verify-root --verify-function non_cached_input_tokens \
      ${../rust/adapters/codex/src/input.rs}
    touch "$out"
  ''
