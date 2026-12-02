#!/usr/bin/env nix
#! nix shell --inputs-from ../.. nixpkgs#nushell --command nu

# NOTE(2026-12-02, #2625): Tests price against frozen data, so they cannot notice a live snapshot that stops listing a model. Check that the live binary still prices these offline, without asserting any rate.
export const REQUIRED_MODELS = [
    claude-fable-5-1
    gpt-5.5
    grok-4.3
    grok-4.7-fast
    grok-build-0.1
    glm-5.1
    kimi-k2.7-code
    kimi-k3
    moonshot/kimi-k2.5
    moonshot/kimi-k2.6
]

# Fail when the ccusage binary at `ccusage` leaves a required model unpriced
# offline.
def main [ccusage: path]: nothing -> nothing {
    let failures = unpriced $ccusage $REQUIRED_MODELS
    if ($failures | is-not-empty) {
        error make {
            msg: $"The live pricing snapshot no longer prices: ($failures | str join ', ')"
        }
    }
    print $"Live pricing prices all ($REQUIRED_MODELS | length) required models offline."
}

# The models in `models` that `ccusage` reports as unpriced or never reads.
export def unpriced [ccusage: path, models: list<string>]: nothing -> list<string> {
    let root = mktemp -d
    let projects = $root | path join projects/live-pricing
    mkdir $projects ($root | path join home)
    $models
    | enumerate
    | each {|model|
        {
            type: assistant
            timestamp: "2026-11-01T12:00:00.000Z"
            sessionId: live-pricing
            message: {
                id: $"message-($model.index)"
                model: $model.item
                usage: {input_tokens: 1000 output_tokens: 1000}
            }
        }
        | to json --raw
    }
    | str join "\n"
    | save ($projects | path join session.jsonl)
    let report = with-env {
        HOME: ($root | path join home)
        CLAUDE_CONFIG_DIR: $root
        TZ: UTC
        NO_COLOR: "1"
    } {
        ^$ccusage claude daily --offline --mode calculate --json | from json
    }
    rm --recursive --force $root
    let read = $report.daily | get modelsUsed | flatten
    let unpriced = $report.totals.unpricedModels? | default []
    $models | where {|model| $model in $unpriced or $model not-in $read }
}
