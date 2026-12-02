#!/usr/bin/env nix
#! nix shell --inputs-from ../.. nixpkgs#nushell --command nu

use std/assert
use ./check-live-pricing.nu [REQUIRED_MODELS unpriced]

def main []: nothing -> nothing {
    assert ($REQUIRED_MODELS | is-not-empty)
    let fixture = mktemp -d
    let ccusage = $fixture | path join ccusage
    try {
        [
            $"#!($nu.current-exe)"
            'def --wrapped main [...args: string] {'
            '    assert-args $args'
            '    {daily: [{modelsUsed: [priced unpriced]}] totals: {unpricedModels: [unpriced]}} | to json'
            '}'
            'def assert-args [args: list<string>] {'
            '    if $args != [claude daily --offline --mode calculate --json] { exit 64 }'
            '    if not ($env.CLAUDE_CONFIG_DIR | path join projects/live-pricing/session.jsonl | path exists) { exit 65 }'
            '}'
        ] | str join "\n" | save $ccusage
        chmod +x $ccusage
        assert equal (unpriced $ccusage [priced]) []
        assert equal (unpriced $ccusage [priced unpriced absent]) [unpriced absent]
    } catch {|error|
        rm --recursive --force $fixture
        error make {msg: $error.msg}
    }
    rm --recursive --force $fixture
}
