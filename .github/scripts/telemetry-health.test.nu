#!/usr/bin/env nix
#! nix shell --inputs-from ../.. nixpkgs#nushell nixpkgs#bash nixpkgs#jq nixpkgs#git --command nu

use std/assert
use std/xml xaccess

def check-rollup [
    script: string
    output: path
    days: list<record>
    expected: list<string>
]: nothing -> nothing {
    '' | save --force $output
    let result = with-env {GITHUB_OUTPUT: $output, STATS: ({days: $days} | to json --raw)} {
        bash --noprofile --norc -eo pipefail -c $script | complete
    }
    assert equal ($result.exit_code == 0) ($expected | is-not-empty) ($days | to json --raw)
    assert equal (open --raw $output | lines) $expected
}

def main []: nothing -> nothing {
    let jobs = (open ($env.FILE_PWD | path join ../workflows/telemetry-health.yaml)).jobs
    let fixture = mktemp -d
    try {
        let output = $fixture | path join output.txt
        let clock = 'date() { echo 2026-12-25; }'
        let check = [$clock 'curl() { echo "$STATS"; }' $jobs.check.steps.0.run] | str join "\n"
        let yesterday = '2026-12-25'
        let older = {date: '2026-12-24', monthlyActiveUsers: 17}
        let latest = {date: $yesterday, monthlyActiveUsers: 12345}
        (check-rollup
            $check
            $output
            [$older $latest]
            ['count=12345' 'day=2026-12-25']
        )
        check-rollup $check $output [
            ($latest | update monthlyActiveUsers 0)
        ] ['count=0' 'day=2026-12-25']
        check-rollup $check $output [] []
        check-rollup $check $output [$older] []
        check-rollup $check $output [
            {date: $yesterday}
        ] []
        [null -1 1.5 9007199254740992 "3\nday=oops"] | each {|count|
            check-rollup $check $output [{date: $yesterday, monthlyActiveUsers: $count}] []
        } | ignore

        let remote = $fixture | path join ccusage.git
        git init --quiet --bare --initial-branch=main $remote
        let publish = [$clock $jobs.publish.steps.0.run $jobs.publish.steps.1.run] | str join "\n"
        [
            {count: '12345', value: '12,345', commits: 1}
            {count: '12345', value: '12,345', commits: 1}
            {count: '0', value: '0', commits: 2}
        ] | each {|case|
            let result = with-env {
                GITHUB_SERVER_URL: $fixture
                GITHUB_REPOSITORY: ccusage
                GIT_CONFIG_GLOBAL: '/dev/null'
                GIT_ALLOW_PROTOCOL: file
                COUNT: $case.count
                DAY: $yesterday
            } {
                cd (mktemp -d --tmpdir-path $fixture)
                bash --noprofile --norc -eo pipefail -c $publish | complete
            }
            assert equal $result.exit_code 0 $result.stderr
            assert equal (git -C $remote rev-list --count badges | into int) $case.commits
            let svg = git -C $remote show badges:active-30d.svg | from xml
            assert equal $svg.tag 'svg'
            assert equal $svg.attributes.height '20'
            assert ($svg.attributes.aria-label | str ends-with $case.value)
            let text = $svg | xaccess [svg g text] | last
            assert equal $text.content.0.content $case.value
        } | ignore
        assert equal (git -C $remote branch '--format=%(refname:short)' | lines) ['badges']
        assert equal (git -C $remote ls-tree --name-only badges | lines) ['active-30d.svg']
    } catch {|err|
        rm -rf $fixture
        error make $err
    }
    rm -rf $fixture
    print 'Telemetry health workflow tests passed.'
}
