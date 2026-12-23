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
            paths: ['blood/codex.blood']
            valid: true
        }
        {
            title: 'feat(coding): totals'
            paths: ['blood/codex.blood']
            valid: false
        }
        {
            title: 'fix: totals'
            paths: ['blood/codex.blood']
            valid: false
        }
        {
            title: 'fix(pricing): totals'
            paths: ['blood/pricing.blood']
            valid: true
        }
        {
            title: 'fix(shared): totals'
            paths: ['blood/config_schema.py']
            valid: true
        }
        {
            title: 'fix(all): totals'
            paths: ['blood/codex.blood' 'blood/pi.blood']
            valid: true
        }
        {
            title: 'fix(blood): totals'
            paths: ['blood/codex.blood' 'blood/pi.blood']
            valid: true
        }
        {
            title: 'fix(rust): totals'
            paths: ['blood/codex.blood' 'blood/pi.blood']
            valid: false
        }
        {
            title: 'fix(codex): totals'
            paths: ['blood/rollout.blood']
            valid: true
        }
        {
            title: 'fix(claude): totals'
            paths: ['blood/blocks.blood']
            valid: true
        }
        {
            title: 'fix(claude): totals'
            paths: ['blood/claude_chain.blood']
            valid: true
        }
        {
            title: 'fix(cline): totals'
            paths: ['blood/cline_tests.blood']
            valid: true
        }
        {
            title: 'fix(deps): totals'
            paths: ['blood/pi.blood']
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
            paths: ['blood/pi.blood']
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
            TEST_PR_FILES: '[[{"filename":"blood/codex.blood"}]]'
        } {
            [
                {title: 'feat(codex): totals', labels: [], valid: true}
                {title: 'feat(coding): totals', labels: [], valid: false}
                {title: 'feat(coding): totals', labels: [{name: dependencies}], valid: true}
                {title: 'feat(coding): totals', labels: [{name: 'autorelease: pending'}], valid: true}
            ]
            | each {|case|
                {pull_request: {number: 7, title: $case.title, labels: $case.labels}}
                | to json | save --force $event
                let result = nu ($env.FILE_PWD | path join validate-commit-scope.nu) pr | complete
                assert equal ($result.exit_code == 0) $case.valid $result.stderr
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
