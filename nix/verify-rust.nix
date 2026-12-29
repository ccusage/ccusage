{
  autoPatchelfHook,
  fetchurl,
  jq,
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
runCommand "verify-rust"
  {
    nativeBuildInputs = [
      jq
      unzip
    ]
    ++ lib.optionals stdenv.hostPlatform.isLinux [ autoPatchelfHook ];
    buildInputs = [ rust ] ++ lib.optionals stdenv.hostPlatform.isLinux [ stdenv.cc.cc.lib ];
  }
  ''
    unzip -q ${archive}
    cd verus-${target}
    ${lib.optionalString stdenv.hostPlatform.isLinux "autoPatchelf ."}
    ${lib.optionalString stdenv.hostPlatform.isDarwin "export DYLD_FALLBACK_LIBRARY_PATH=${rust}/lib"}
    export VERUS_Z3_PATH="$PWD/z3"
    check_proofs() {
      local expected="$1"
      shift
      jq -er --argjson expected "$expected" --args '
        $ARGS.positional[] as $target |
        if (."verification-results" | .verified == $expected and .errors == 0 and ."encountered-error" == false and ."encountered-vir-error" == false)
           and (."func-details" | has($target))
        then "Verified \($target)"
        else error("Expected \($expected) obligations for \($target)")
        end
      ' "$@" < result.json
    }
    verify() {
      ./rust_verify --sysroot ${rust} --edition=2024 --crate-type=lib --crate-name ccusage \
        --verify-root --verify-function "$2" --output-json "$1" > result.json
      check_proofs "''${3:-1}" "ccusage::$2"
    }
    verify_module() {
      local file="$1"
      local expected="$2"
      shift 2
      ./rust_verify --sysroot ${rust} --edition=2024 --crate-type=lib --crate-name ccusage \
        --verify-root --output-json "$file" > result.json
      jq -er --argjson expected "$expected" --argjson targets "$(printf '%s\n' "$@" | jq -R '"ccusage::" + .' | jq -s '.')" '
        if (."verification-results" | .verified == $expected and .errors == 0 and ."encountered-error" == false and ."encountered-vir-error" == false)
           and (."func-details" as $d | $targets | all(. as $t | $d | has($t)))
        then "Verified \($targets | join(", ")) (\($expected) obligations)"
        else error("Expected \($expected) obligations for \($targets | join(", "))")
        end
      ' result.json
    }
    verify ${../rust/adapters/antigravity/src/parser/model/estimate.rs} gemini_base
    verify ${../rust/adapters/claude/src/blocks/projection/counts.rs} classify_limit
    verify ${../rust/adapters/claude/src/blocks/projection/counts.rs} project_tokens
    verify ${../rust/adapters/claude/src/blocks/window.rs} block_window
    verify ${../rust/adapters/claude/src/blocks/window.rs} gap_start
    verify ${../rust/adapters/claude/src/commands/statusline/archive/policy.rs} archive_end
    verify ${../rust/adapters/claude/src/commands/statusline/archive/policy.rs} fresh
    verify ${../rust/adapters/claude/src/commands/statusline/cache/decision.rs} decide
    verify ${../rust/adapters/claude/src/commands/statusline/cache/session.rs} session_name 2
    verify ${../rust/adapters/claude/src/commands/statusline/context/percentage.rs} rounded_percent
    verify_module ${../rust/adapters/claude/src/paths/drvfs/policy.rs} 2 use_readers
    verify ${../rust/adapters/claude/src/paths/probe.rs} probe_window
    verify ${../rust/adapters/claude/src/paths/probe.rs} combined_bound
    verify ${../rust/adapters/claude/src/paths/probe.rs} ProbeWindow::extend
    verify ${../rust/adapters/claude/src/paths/probe.rs} ProbeWindow::preceding_end
    verify ${../rust/adapters/claude/src/usage_wire/cache_split.rs} split_cache_creation
    verify ${../rust/adapters/claude/src/usage_wire/iterations/field.rs} Field::record
    verify ${../rust/adapters/codex/src/aggregate/dedupe/occurrences.rs} record_occurrence
    verify ${../rust/adapters/codex/src/aggregate/dedupe/occurrences.rs} paired_copies
    verify ${../rust/adapters/common/src/file_cache/decision.rs} payload_size
    verify ${../rust/adapters/common/src/jsonl/encoding.rs} primary_encoding
    verify ${../rust/adapters/common/src/jsonl/encoding.rs} alternate_encoding
    verify ${../rust/adapters/common/src/parallel/readers.rs} plan_reads
    verify ${../rust/adapters/common/src/parallel/readers.rs} ReadWorkers::take_slot
    verify ${../rust/adapters/common/src/parallel/readers.rs} file_workers
    verify ${../rust/adapters/common/src/parallel/readers.rs} document_workers
    verify ${../rust/adapters/common/src/parallel/readers.rs} grouped_workers
    verify ${../rust/adapters/common/src/parallel/readers.rs} wake_path_reader
    verify ${../rust/adapters/common/src/sqlite/session.rs} open
    verify ${../rust/adapters/common/src/sqlite/session.rs} count
    verify_module ${../rust/adapters/common/src/sqlite/settled/decision.rs} 7 old_enough eligible empty same preserve prefix one_snapshot
    verify_module ${../rust/crates/ccusage-alloc-counter/src/stats.rs} 6 Stats::record
    verify_module ${../rust/crates/ccusage-core/src/profiler/allocations.rs} 9 AllocationTotals::since AllocationTotals::plus AllocationTotals::record_flush two_flushes_count_once
    verify_module ${../rust/crates/ccusage-json-array/src/selection.rs} 3 empty Selection::record Selection::into_rows
    verify ${../rust/adapters/common/src/walk/queue.rs} take_next
    verify ${../rust/adapters/copilot/src/loader/balance.rs} claim_gap
    verify ${../rust/adapters/copilot/src/loader/balance.rs} count_requests
    verify ${../rust/adapters/copilot/src/loader/balance.rs} unexplained_credits
    verify ${../rust/adapters/copilot/src/parser/otel/export.rs} Export::merge
    verify ${../rust/adapters/copilot/src/parser/otel/session.rs} SessionHint::merge
    verify ${../rust/adapters/copilot/src/parser/otel/session.rs} SessionHint::resolve
    verify ${../rust/adapters/copilot/src/parser/otel/session.rs} merge_laws
    ./rust_verify --sysroot ${rust} --edition=2024 --crate-type=lib --crate-name ccusage_effects \
      --cfg 'feature="alloc"' --output-json ${../rust/crates/ccusage-effects/src/lib.rs} > result.json
    jq -e '."verification-results"."is-verifying-entire-crate"' result.json > /dev/null
    check_proofs 6 ccusage_effects::Step::into_parts ccusage_effects::bounded::read \
      ccusage_effects::pipe::deliver_once ccusage_effects::pipe::deliver \
      ccusage_effects::publication::publish_once ccusage_effects::publication::commit
    verify ${../rust/crates/ccusage-core/src/fast/line_reader/cursor.rs} Cursor::scan
    verify ${../rust/crates/ccusage-core/src/fast/line_reader/cursor.rs} Cursor::compact
    verify ${../rust/crates/ccusage-core/src/fast/line_reader/cursor.rs} Cursor::append
    verify ${../rust/crates/ccusage-core/src/output/json/delivery.rs} route
    verify ${../rust/crates/ccusage-core/src/output/json/delivery.rs} prepare
    verify ${../rust/crates/ccusage-core/src/output/json/delivery.rs} emit
    verify ${../rust/crates/ccusage-core/src/pricing/access.rs} ModelsDev::request
    verify ${../rust/crates/ccusage/src/http/policy.rs} valid_tag 2
    verify ${../rust/crates/ccusage/src/http/policy.rs} response
    verify ${../rust/crates/ccusage/src/http/policy.rs} cache_change
    verify ${../rust/crates/ccusage/src/telemetry/policy.rs} eligible
    verify ${../rust/crates/ccusage/src/telemetry/policy.rs} plan
    verify ${../rust/crates/ccusage-core/src/accounting.rs} add_optional_count
    verify ${../rust/crates/ccusage-core/src/accounting.rs} report_token_total
    verify ${../rust/crates/ccusage-core/src/accounting.rs} report_remainder
    verify ${../rust/crates/ccusage-core/src/accounting.rs} exceeds_context_threshold
    verify ${../rust/crates/ccusage-core/src/accounting.rs} split_tokens_at
    verify ${../rust/crates/ccusage-core/src/date_utils/time_math.rs} pruning_cutoff
    verify ${../rust/crates/ccusage-core/src/date_utils/time_math.rs} PruneBefore::is_stale
    verify ${../rust/crates/ccusage-core/src/date_utils/time_math.rs} hour_start
    verify ${../rust/crates/ccusage-core/src/date_utils/time_math.rs} day_time
    verify ${../rust/crates/ccusage-core/src/date_utils/time_math.rs} offset_minutes
    verify ${../rust/crates/ccusage-core/src/date_utils/time_math.rs} utc_millis
    verify ${../rust/crates/ccusage-core/src/input.rs} non_cached_input_tokens
    verify ${../rust/crates/ccusage-core/src/input.rs} split_context_input
    verify ${../rust/crates/ccusage-core/src/input.rs} split_input
    verify ${../rust/crates/ccusage-core/src/pricing/access.rs} refresh_access
    verify ${../rust/crates/ccusage/src/telemetry/policy.rs} sender
    verify ${../rust/crates/ccusage/src/telemetry/policy.rs} claim
    verify ${../rust/crates/ccusage/src/telemetry/policy.rs} valid_id 2
    verify ${../rust/adapters/codex/src/parser/cache/limits.rs} fits_count
    verify ${../rust/adapters/pi/src/loader/parent.rs} ParentMatch::include
    verify_module ${../rust/crates/ccusage-terminal/src/table/budget.rs} 13 expansion_limit required_width distribute_spare_width
    verify_module ${../rust/adapters/pi/src/parser/omp_fill.rs} 17 reported_total_tokens omp_fills_total replay_total_tokens replay_effective_total fork_copy_matches_original complete_null_and_explicit_zero_stay_unfilled
    verify_module ${../rust/adapters/pi/src/parser/provider_pricing.rs} 12 use_recorded_cost pricing_decision provider_candidate_action lemma_foreign_provider_decision_stays_foreign_or_recorded lemma_calculate_mode_always_routes_provider lemma_auto_mode_precedence lemma_routed_model_always_emits_single_exact_candidate lemma_unrouted_preserves_inferred_pricing
    touch "$out"
  ''
