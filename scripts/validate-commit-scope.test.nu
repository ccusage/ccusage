#!/usr/bin/env nix
#! nix shell --inputs-from .. nixpkgs#nushell --command nu

use std/assert
use ./validate-commit-scope.nu validate

def "main validate" [title: string, ...paths: string]: nothing -> nothing {
    validate "test subject" $title $paths
}

def main []: nothing -> nothing {
    let script = $env.CURRENT_FILE
    [
        {
            title: 'feat(codex): totals'
            paths: ['rust/adapters/codex/src/lib.rs']
            valid: true
        }
        {
            title: 'feat(coding): totals'
            paths: ['rust/adapters/codex/src/lib.rs']
            valid: false
        }
        {
            title: 'fix: totals'
            paths: ['rust/adapters/codex/src/lib.rs']
            valid: false
        }
        {
            title: 'fix(adapter): totals'
            paths: ['rust/adapters/common/src/lib.rs']
            valid: true
        }
        {
            title: 'fix(all): totals'
            paths: ['rust/adapters/codex/src/lib.rs' 'rust/adapters/pi/src/lib.rs']
            valid: true
        }
        {
            title: 'fix(deps): totals'
            paths: ['rust/adapters/pi/Cargo.toml']
            valid: true
        }
        {
            title: 'ci: update checks'
            paths: ['.github/workflows/ci.yaml']
            valid: true
        }
        {
            title: 'invalid title'
            paths: []
            valid: false
        }
        {
            title: 'Merge branch main'
            paths: ['rust/adapters/pi/src/lib.rs']
            valid: true
        }
    ]
    | each {|case|
        let result = nu $script validate $case.title ...$case.paths | complete
        assert equal ($result.exit_code == 0) $case.valid $case.title
    }
    | ignore

    let fixture = mktemp -d
    try {
        let mock = $fixture | path join gh
        [
            $"#!($nu.current-exe)"
            'def --wrapped main [...args: string] { print $env.TEST_PR_FILES }'
        ] | str join "\n" | save $mock
        ^chmod +x $mock
        let event = $fixture | path join event.json
        with-env {
            PATH: ($env.PATH | prepend $fixture)
            GITHUB_EVENT_PATH: $event
            GITHUB_REPOSITORY: 'test/repo'
            TITLE_EXEMPT_LABELS: "autorelease: pending\ndependencies\n"
            TEST_PR_FILES: '[[{"filename":"rust/adapters/codex/src/lib.rs"}]]'
        } {
            let chain = '512 linked threads took 3,522.25 ms before and 8.83 ms after.'
            let rss = 'Peak RSS fell from 100 MiB to 60 MiB.'
            let lower_rss = 'perf(codex): cut peak RSS by 40% for long sessions'
            let measurements = [
                [title body warning];
                ['perf(codex): resolve shared fork ancestors once per usage signature' $chain title]
                ['perf(codex): speed up daily 399× on 512 linked threads with matching usage' $chain null]
                ['perf(codex): reuse buffers across 16 readers' $rss title]
                ['perf(codex): reuse buffers on 4 GiB inputs' $rss title]
                ['perf(codex): halve refresh time on Linux' 'From 0.66 ms to 0.31 ms.' null]
                ['perf(codex): avoid double parsing' null null]
                ['perf(codex): avoid double parsing' $chain title]
                ['perf(codex): avoid parsing each file twice' $chain title]
                ['perf(codex): parse linked sessions twice as fast' null evidence]
                ['perf(codex): nearly double throughput on linked sessions' null evidence]
                ['perf(codex): limit latency and reduce to 2 ms' null evidence]
                ['perf(codex): bound reads and bring daily time to 2 ms' null evidence]
                ['perf(codex): cap reads under 2 MiB at 16 concurrent operations' null null]
                ['perf(codex): double throughput on long sessions' null evidence]
                ['perf(codex): batch files and triple throughput' null evidence]
                ['perf(codex): cap workers at 16, double throughput' null evidence]
                ['perf(codex): skip triple buffering' null null]
                ['perf(codex): cut latency in half' null evidence]
                ['perf(codex): cut latency in half' 'From 2 to 1 second.' null]
                ['perf(codex): cap pending refreshes at 16' 'Time stayed flat at 21 ms and 21 ms.' null]
                ['perf(codex): limit pending refreshes to 16' null null]
                ['perf(codex): bound HTTP/2 streams while reducing latency to 2 ms' null evidence]
                ['perf(codex): limit reads and shrink latency to 2 ms' null evidence]
                ['perf(codex): batch writes to limit pending refreshes to 16' null null]
                ['perf(codex): cap requests under 1 MiB at 16' null null]
                ['perf(codex): limit reads from 2 MiB inputs to 16' null null]
                ['perf(codex): limit latency from 100 ms to 20 ms' null evidence]
                ['perf(codex): double throughput' 'Requests/s went from 120 to 240.' null]
                ['perf(codex): reuse connections' 'ops/s: 120 → 240.' title]
                ['perf(codex): limit reads and writes to 16' null null]
                ['perf(codex): cap concurrent reads and writes to 16' null null]
                ['perf(codex): limit 50% of requests to 16' null null]
                ['perf(codex): limit 50% of requests to 16 and cut time by 10%' null evidence]
                ['perf(codex): cap reads to 16 and cut latency to 2 ms' null evidence]
                ['perf(codex): reduce the upper bound from 100 ms to 20 ms' null evidence]
                ['perf(codex): lower the file limit from 32 to 16' null evidence]
                ['perf(codex): halve requests' 'Before: 120 requests. After: 60 requests.' null]
                ['perf(codex): double throughput' '120 requests/s → 240 requests/s.' null]
                ['perf(codex): reuse connections' '120 requests/s → 240 requests/s.' title]
                ['perf(codex): double throughput' '120 → 240 ops/s.' null]
                ['perf(codex): double throughput' 'One trial at 120 requests/s.' evidence]
                ['perf(codex): limit HTTP/2 streams to 16' null null]
                ['perf(codex): limit 2 MiB reads to 16' null null]
                ['perf(codex): limit HTTP/2 streams to 16 and cut latency to 2 ms' null evidence]
                ['perf(codex): bound HTTP/2 streams and cut latency to 2 ms' null evidence]
                ['perf(codex): cap the queue at 16 and cut latency by 20%' null evidence]
                ['perf(codex): cap the queue at 16 and cut latency by 20 ms' null evidence]
                ['perf(codex): cut latency by 20 ms and limit readers to 16' null evidence]
                ['perf(codex): cut file reads by 75%' 'Reads fell from 120 to 30.' null]
                ['perf(codex): skip cached input' 'File reads dropped from 1,500 to 500.' title]
                ['perf(codex): cut page faults by 90%' 'Minor page faults: 1,200 → 120.' null]
                ['perf(codex): cut file reads by 75%' 'Read the code from lines 120 to 150.' evidence]
                ['perf(codex): reuse buffers' 'See lines 10 to 20.' null]
                ['perf(codex): skip reads for empty sessions' null null]
                ['perf(codex): reduce reads' "100 ms → 60 ms\n::error::sentinel" title]
                ['perf(codex): halve run time for linked threads' 'Time fell from 2 min to 1 min.' null]
                ['perf(codex): reuse an index' 'Time fell from 2 minutes to 1 minute.' title]
                ['perf(codex): halve run time for linked threads' '2.4 → 1.2 min.' null]
                ['perf(codex): halve run time for linked threads' '2.4 min -> 1.2.' null]
                [$lower_rss 'See lines 10 to 20. Measured on the 4 GiB benchmark.' evidence]
                [$lower_rss 'Measured on the 4 GiB benchmark. See lines 10 → 20.' evidence]
                [$lower_rss 'RSS fell from 1,536 to 921.6 MiB.' null]
                [$lower_rss $rss null]
                [$lower_rss 'Peak RSS fell from 100 to 60 MiB.' null]
                [$lower_rss 'Measured on the 4 GiB benchmark.' evidence]
                [$lower_rss 'The results double as a smoke test.' evidence]
                [$lower_rss null evidence]
                ['fix(codex): reject reports over 2 MiB' $rss null]
            ]

            [
                ...$measurements
                {title: 'Merge branch main', labels: [], valid: true}
                {title: 'perf(coding): cut time by 50%', labels: [{name: dependencies}], valid: true}
                {title: 'feat(codex): totals', labels: [], valid: true}
                {title: 'feat(coding): totals', labels: [], valid: false}
                {title: 'feat(coding): totals', labels: [{name: dependencies}], valid: true}
                {title: 'feat(coding): totals', labels: [{name: 'autorelease: pending'}], valid: true}
            ]
            | each {|case|
                {pull_request: {number: 7, title: $case.title, body: $case.body?, labels: ($case.labels? | default [])}}
                | to json | save --force $event
                let result = nu ($env.FILE_PWD | path join validate-commit-scope.nu) pr | complete
                assert equal ($result.exit_code == 0) ($case.valid? | default true) $result.stderr
                assert not ($result.stdout | str contains 'sentinel')
                assert not ($result.stderr | str contains 'sentinel')
                if $case.warning? == null {
                    assert not ($result.stdout | str contains "::warning") $case.title
                } else {
                    assert ($result.stdout | str contains $"::warning title=Check the performance ($case.warning)::") $case.title
                }
            }
            | ignore
        }
    } catch {|err|
        rm -rf $fixture
        error make $err
    }
    rm -rf $fixture
    print 'Commit and PR scope tests passed.'
}
