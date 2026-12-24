{
  inputs,
  lib,
  root,
  blood,
  bloodStdenv,
  fetchBloodDeps,
  fetchurl,
  python3,
  nodejs,
  apple-sdk_15 ? null,
  jq,
  tzdata,
  file,
  llvmPackages,
  mimalloc,
  unzip,
  zig,
  platform,
  arch,
  telemetryEnabled,
  testing,
  parserControl ? false,
  profileGuided ? true,
  keepSymbols ? false,
}:
let
  inherit (lib.importJSON (root + /package.json)) version;
  manifest = lib.importJSON (root + /apps/ccusage/package.json);
  host = bloodStdenv.hostPlatform;
  windows = platform == "win32";
  linux = platform == "linux";
  intelMac = platform == "darwin" && arch == "x64";
  pgo = profileGuided && canRun && (linux || (platform == "darwin" && !intelMac));
  useIR = windows || linux || intelMac || pgo;
  sqliteFlags =
    "-O3 -DSQLITE_THREADSAFE=1 -DSQLITE_OMIT_UTF16 -DSQLITE_OMIT_LOAD_EXTENSION -DSQLITE_DQS=0 -DSQLITE_TEMP_STORE=3"
    + lib.optionalString linux " -DSQLITE_DEFAULT_MEMSTATUS=0";
  cpu =
    {
      x64 = "x86_64";
      arm64 = "aarch64";
    }
    .${arch};
  target =
    {
      win32 = "${cpu}-pc-windows-msvc";
      linux = "${cpu}-unknown-linux-musl";
      darwin = "${cpu}-apple-darwin";
      native = "";
    }
    .${platform};
  exe = "ccusage" + lib.optionalString windows ".exe";
  canRun =
    platform == "native"
    || (platform == "darwin" && host.isDarwin || linux && host.isLinux) && cpu == host.parsed.cpu.name;
  sqliteSource = fetchurl {
    url = "https://www.sqlite.org/2026/sqlite-amalgamation-3540000.zip";
    hash = "sha256-aOkTsP6OxrTl85HFlKKIcohOgNbNBCoeUMlXvka1qk0=";
  };
  deps = fetchBloodDeps {
    pname = "ccusage";
    inherit version;
    src = lib.fileset.toSource {
      root = root + /blood;
      fileset = lib.fileset.unions [
        (root + /blood/package.blood)
        (root + /blood/package.lock)
      ];
    };
    hash = "sha256-g5cBsc7Z3risJolU+O0gsMu04so7h847F9Dd2w9UjkA=";
  };
  nativeSources = lib.fileset.difference (lib.fileset.fileFilter (
    f: (f.hasExt "blood" && f.name != "catalogue_data.blood") || f.name == "package.lock"
  ) (root + /blood)) (lib.fileset.maybeMissing (root + /blood/.blood));
  source = lib.fileset.toSource {
    inherit root;
    fileset = lib.fileset.unions (
      [
        nativeSources
        (root + /blood/build_prices.py)
        (root + /blood/prices)
        (root + /package.json)
      ]
      ++ lib.optionals (testing || parserControl) [ (root + /blood/controls) ]
      ++ lib.optionals testing [
        (lib.fileset.fileFilter (f: !(f.hasExt "pyc")) (root + /tests))
        (root + /ccusage.example.json)
        (root + /apps/ccusage/config-schema.json)
        (root + /telemetry/src/v1/ping-schema.gen.ts)
        (root + /telemetry/README.md)
        (root + /telemetry/justfile)
        (root + /blood/config_schema.py)
        (root + /blood/telemetry_schema.py)
        (root + /blood/cli-commands.json)
        (root + /blood/cli-help.json)
        (root + /blood/generate_help.py)
        (root + /blood/experiments.py)
      ]
    );
  };
in
assert !testing || (!telemetryEnabled && platform == "native");
bloodStdenv.mkDerivation {
  pname = if testing then "ccusage-tests" else "ccusage";
  inherit version;
  src = source;
  strictDeps = true;
  nativeBuildInputs = [
    blood
    python3
    file
    unzip
  ]
  ++ lib.optionals (windows || linux || intelMac) [ zig ]
  ++ lib.optional (intelMac || linux || pgo) llvmPackages.llvm
  ++ lib.optional pgo nodejs
  ++ lib.optionals testing [ jq ];
  buildInputs = lib.optionals (host.isDarwin && (!useIR || pgo)) [ apple-sdk_15 ];
  BLOOD_PKG_CACHE = deps;
  CCUSAGE_PRICING_JSON_PATH = "${inputs.litellm}";
  TZDIR = "${tzdata}/share/zoneinfo";
  dontConfigure = true;
  dontStrip = keepSymbols || (useIR && !(pgo && !linux));
  dontPatchELF = useIR;

  buildPhase = ''
    runHook preBuild
    export HOME="$TMPDIR/home"
    export XDG_CACHE_HOME="$HOME/.cache"
    mkdir -p "$HOME"
    cd blood
    ${lib.optionalString parserControl ''
      mv scanner.blood fields.blood "$TMPDIR/"
      cp controls/standard.blood.in standard.blood
    ''}
    unzip -qj ${sqliteSource} '*/sqlite3.c' -d "$TMPDIR"
    python3 build_prices.py ${
      lib.optionalString (
        testing || windows || linux || (platform == "native" && host.isLinux)
      ) ''--zoneinfo "$TZDIR"''
    } \
      ${lib.optionalString testing "--frozen"} ${lib.optionalString telemetryEnabled "--telemetry"}
  ''
  + (
    if useIR then
      ''
        blood build --release --emit ir --target ${target} -o "$TMPDIR/ir"
        ${lib.optionalString (intelMac || pgo) ''
          # NOTE(2026-12-23, #2786): Intel Mach-O needs trap locations in one object. PGO also needs stable function identities between builds.
          llvm-link "$TMPDIR"/ir/*.ll -o "$TMPDIR/ccusage.bc"
        ''}
        ${lib.optionalString intelMac ''
          # NOTE(2026-12-23, #2786): Blood 0.0.20 uses Darwin's 64-bit inode layout. Intel libSystem binds bare stat names to the legacy layout.
          for symbol in stat fstat lstat fstatat; do
            printf -- '---\nfunction: {source: %s, target: %s$INODE64}\n' "$symbol" "$symbol"
          done > "$TMPDIR/inode64.yaml"
          opt -passes=rewrite-symbols -rewrite-map-file="$TMPDIR/inode64.yaml" \
            "$TMPDIR/ccusage.bc" -o "$TMPDIR/intel.bc"
        ''}
        ${lib.optionalString linux ''
          allocator=(
            -O3 -fno-builtin-malloc -ffunction-sections -fdata-sections
            -DMI_MALLOC_OVERRIDE -DMI_NO_THP=1 -DMI_DEFAULT_ALLOW_THP=0
            -DMI_BUILD_RELEASE -DNDEBUG -DMI_DEBUG=0
            -I${mimalloc.src}/include -I${mimalloc.src}/src
            -c ${mimalloc.src}/src/static.c
          )
        ''}
        ${lib.optionalString pgo ''
          # NOTE(2026-12-23, #2786): Blood 0.0.20 accepts --pgo generate without emitting counters on Darwin. Instrument and optimise the same linked IR with Clang.
          cc=${lib.getExe llvmPackages.clang}
          flags=(-O3 -ffp-contract=off -Wno-override-module -ffunction-sections -fdata-sections)
          "$cc" ${sqliteFlags} -c "$TMPDIR/sqlite3.c" -o "$TMPDIR/sqlite3.o"
          objects=("$TMPDIR/sqlite3.o")
          ${lib.optionalString linux ''
            "$cc" "''${allocator[@]}" -o "$TMPDIR/allocator-host.o"
            objects+=("$TMPDIR/allocator-host.o")
          ''}
          "$cc" "''${flags[@]}" -fprofile-generate "$TMPDIR/ccusage.bc" "''${objects[@]}" -lm -pthread -o "$TMPDIR/instrumented"
          ${import ./nix/pgo-profile.nix { inherit root; }}
          "$cc" "''${flags[@]}" -fprofile-use="$TMPDIR/usage.profdata" -Werror=profile-instr-out-of-date \
            -c "$TMPDIR/ccusage.bc" -o "$TMPDIR/ccusage.o"
        ''}
        ${
          if pgo && !linux then
            ''
              "$cc" "$TMPDIR/ccusage.o" "$TMPDIR/sqlite3.o" -Wl,-dead_strip ${
                lib.optionalString (!keepSymbols) "-Wl,-x"
              } -o ${exe}
            ''
          else
            ''
              export ZIG_GLOBAL_CACHE_DIR="$TMPDIR/zig-global" ZIG_LOCAL_CACHE_DIR="$TMPDIR/zig-local"
              compiler=(zig cc -target ${cpu}-${
                if linux then
                  "linux-musl"
                else if windows then
                  "windows-gnu"
                else
                  "macos.15.0"
              } \
                -mcpu=${if arch == "x64" then "x86_64_v3" else "generic+dotprod+lse"} -fno-sanitize=all)
              ${lib.optionalString linux ''
                "''${compiler[@]}" "''${allocator[@]}" -o "$TMPDIR/allocator.o"
              ''}
              "''${compiler[@]}" \
                ${lib.optionalString (!keepSymbols) "-s"} -ffp-contract=off -Wno-override-module \
                ${sqliteFlags} \
                ${
                  if pgo then
                    ''"$TMPDIR/ccusage.o"''
                  else if intelMac then
                    ''"$TMPDIR/intel.bc"''
                  else
                    ''"$TMPDIR"/ir/*.ll''
                } "$TMPDIR/sqlite3.c" \
                ${
                  if windows then
                    ''"$TMPDIR/ir/blood0.res" -lkernel32 -lbcrypt -lws2_32 -lapi-ms-win-core-synch-l1-2-0 -Wl,--stack,8388608''
                  else if linux then
                    ''"$TMPDIR/allocator.o" -static -lm''
                  else
                    "-lm"
                } \
                -o ${exe}
              ${lib.optionalString linux ''
                llvm-objcopy --add-section .license.mimalloc=${mimalloc.src}/LICENSE ${exe}
              ''}
            ''
        }
      ''
    else
      ''
        "$CC" ${
          lib.optionalString (platform == "darwin") "-arch ${if arch == "x64" then "x86_64" else "arm64"}"
        } \
          ${sqliteFlags} \
          -c "$TMPDIR/sqlite3.c" -o "$TMPDIR/sqlite3.o"
        "$AR" rcs "$TMPDIR/libsqlite3.a" "$TMPDIR/sqlite3.o"
        export NIX_LDFLAGS="-L$TMPDIR ''${NIX_LDFLAGS-}"
        blood build ${
          lib.optionalString (!testing) "--release --opt 3 --lto full"
        } ${lib.optionalString keepSymbols "--symbols"} \
          ${lib.optionalString (target != "") "--target ${target}"} -o ${exe}
      ''
  )
  + ''
    cd ..
    runHook postBuild
  '';

  doCheck = testing;
  checkPhase = ''
    runHook preCheck
    python3 blood/generate_help.py --check
    python3 blood/experiments.py effects
    (cd blood && blood test)
    export CCUSAGE_BIN="$PWD/blood/ccusage"
    python3 tests/cli/matrix.py "$CCUSAGE_BIN"
    python3 -m unittest discover -s tests/cli
    runHook postCheck
  '';

  installPhase = ''
    runHook preInstall
    mkdir -p "$out/bin"
    install -m755 blood/${exe} "$out/bin/${exe}"
    runHook postInstall
  '';

  doInstallCheck = true;
  installCheckPhase = ''
    runHook preInstallCheck
    binary="$out/bin/${exe}"
    info=$(file -b "$binary")
    echo "$info"
    echo "$info" | grep -Ei '${if arch == "arm64" then "aarch64|arm64" else "x86[_-]64"}'
    ${lib.optionalString (!canRun) ''LC_ALL=C grep -aFq '${version}' "$binary"''}
    ${lib.optionalString canRun ''test "$("$binary" --version)" = "ccusage ${version}"''}
    ${lib.optionalString linux ''file "$binary" | grep -q "statically linked"''}
    ${lib.optionalString windows ''file "$binary" | grep -q "PE32+"''}
    ${lib.optionalString intelMac ''
      llvm-nm -uj "$binary" > "$TMPDIR/imports"
      if grep -Ex '_(stat|fstat|lstat|fstatat)' "$TMPDIR/imports"; then
        echo "The Intel macOS binary imports the legacy stat ABI" >&2
        exit 1
      fi
    ''}
    ${lib.optionalString (host.isDarwin && !linux && !windows) ''
      if otool -L "$binary" | awk '/^\t/ { print $1 }' | grep -Ev '^(/usr/lib/|/System/Library/)'; then
        echo "The macOS binary depends on an external library" >&2
        exit 1
      fi
    ''}
    runHook postInstallCheck
  '';

  passthru = {
    inherit deps;
    compiler = blood;
    inherit pgo;
  };
  meta = {
    inherit (manifest) description homepage;
    license = lib.licenses.mit;
    mainProgram = exe;
    platforms = blood.meta.platforms;
  };
}
