mod ccusage 'apps/ccusage'
mod telemetry
mod docs
mod blood

[private]
default:
    @just --list

# Install the JS dependencies needed to work in this repository
[script('bash')]
install mode="always":
    set -euo pipefail
    toolDirs=()
    lockfiles=(pnpm-lock.yaml)
    for tsconfig in nix/tools/*/tsconfig.json; do
        toolDir="$(dirname "$tsconfig")"
        toolDirs+=("$toolDir")
        lockfiles+=("$toolDir/bun.lock")
    done
    case "{{mode}}" in
        always) ;;
        if-stale)
            if [ -e node_modules/.install-stamp ]; then
                needsInstall=false
                for lockfile in "${lockfiles[@]}"; do
                    if [ "$lockfile" -nt node_modules/.install-stamp ]; then
                        needsInstall=true
                        break
                    fi
                done
                if [ "$needsInstall" = false ]; then
                    exit 0
                fi
            fi
            ;;
        *) echo "Unknown install mode: {{mode}}" >&2; exit 1 ;;
    esac
    pnpm install --frozen-lockfile
    for toolDir in "${toolDirs[@]}"; do
        (cd "$toolDir" && bun install --frozen-lockfile)
    done
    touch node_modules/.install-stamp

# Build every workspace package
build: ccusage::build docs::build

# Type-check and lint TypeScript with oxlint's type-aware checker
typecheck:
    oxlint .

# Run the full test suite (Blood and Node) in parallel
[parallel]
test: blood::test test-node

# Run the TypeScript package and tooling tests
test-node: && telemetry::test
    TZ=UTC node --test 'apps/ccusage/**/*.test.ts' 'nix/tools/**/*.test.ts'

# Generate real-sized benchmark fixtures for PR performance comparisons; `--size-mib`, `--codex-size-mib`, `--grok-size-mib`, and `--opencode-size-mib` shrink each one
[positional-arguments]
generate-large-fixture output_dir codex_output_dir *args:
    output_dir="$1" codex_output_dir="$2"; shift 2; apps/ccusage/scripts/generate-large-fixture.ts --output-dir "$output_dir" --codex-output-dir "$codex_output_dir" "$@"

# Generate every fixture the CI perf job and the bench testbox measure, one directory per fixture under `root`
[positional-arguments]
[script('bash')]
generate-benchmark-fixtures root:
    set -euo pipefail
    root="$1"
    generator=apps/ccusage/scripts/generate-large-fixture.ts
    "$generator" --output-dir "$root/large" --codex-output-dir "$root/large-codex" \
        --grok-output-dir "$root/large-grok" --opencode-output-dir "$root/opencode" --opencode-size-mib 256 \
        --opencode-forks-output-dir "$root/opencode-forks"
    "$generator" --output-dir "$root/many-files" --claude-shape many-small-files
    "$generator" --output-dir "$root/proxy" --claude-shape requestless-proxy --size-mib 1024
    "$generator" --output-dir "$root/small" --size-mib 4

# Build git refs (or take binary paths) and compare their report performance; `--real` adds local logs
[positional-arguments]
bench-history *args:
    apps/ccusage/scripts/bench-history.bb "$@"

# Build two git refs (or take binary paths) and prove they print the same reports over the golden seeds; `--real` reads local logs
[positional-arguments]
diff-refs *args:
    apps/ccusage/scripts/diff-refs.bb "$@"

# Format the whole tree (Nix, JS/TS, workflows, typos) via treefmt
fmt:
    nix fmt

# Check tracked code comments against the repository comment rule
comments:
    scripts/comments/check.nu

# Run the same native, schema, packaging and tooling checks as CI
check:
    nix flake check

# Regenerate the published configuration schema
schema:
    nix run .#generate-schema

# Re-resolve the Nix-built JS tools under nix/tools and regenerate their bun.nix
[script('bash')]
gen-bun-nix:
    set -euo pipefail
    for lockfile in nix/tools/*/bun.lock; do
        toolDir="$(dirname "$lockfile")"
        echo "Regenerating $toolDir"
        (cd "$toolDir" && bun install)
    done
    nix run .#generate-bun-nix

# Update the locked LiteLLM pricing snapshot and validate the result
update-litellm-pricing:
    .github/scripts/update-litellm-lock.nu
    just check

# Regenerate committed models.dev snapshots from the pinned input
gen-models-dev-pricing:
    scripts/copy-models-dev-snapshots.nu

# Update the pinned models.dev input, regenerate its pricing snapshot, and validate
update-models-dev-pricing:
    nix flake update models-dev
    just gen-models-dev-pricing
    just check

# Create or update the live rulesets to match .github/rulesets
[positional-arguments]
ruleset-apply *args:
    scripts/ruleset.nu apply "$@"

# Show how the live rulesets differ from .github/rulesets; fails when they do
[positional-arguments]
ruleset-diff *args:
    scripts/ruleset.nu diff "$@"
