#!/usr/bin/env nix
#! nix shell --inputs-from .. nixpkgs#nushell --command nu

const CROSS_CUTTING_SCOPES = [deps, release, pricing, revert]
const WORKSPACE_SCOPES = [adapter, all, rust]
const GENERATED_SUBJECTS = ["Merge ", "Revert ", "fixup!", "squash!", "amend!"]

# Validates the subject in `message_file` against the staged paths.
def main [message_file: path]: nothing -> nothing {
    let paths = git diff --cached --name-only | lines
    validate "commit scope: subject" (commit-subject $message_file) $paths
}

def "main pr" []: nothing -> nothing {
    let pull_request = open $env.GITHUB_EVENT_PATH | get pull_request
    let exempt = $env.TITLE_EXEMPT_LABELS | lines | where {|label| $label != "" }
    if ($pull_request.labels.name | any {|label| $label in $exempt }) {
        return
    }

    let paths = gh api $"repos/($env.GITHUB_REPOSITORY)/pulls/($pull_request.number)/files" --paginate --slurp
    | from json
    | flatten
    | get filename
    let title = $pull_request.title | str trim
    validate "PR title" $title $paths
    if (parse-subject $title).type? == "perf" {
        check-measurements $title ($pull_request.body? | default "")
    }
}

def has-comparison [body: string]: nothing -> bool {
    let count = '(?:reads|writes|calls|syscalls|faults|allocations|requests|queries)'
    let rate = '(?:' + $count + '|req|ops|rows|tokens)/(?:s|sec|min|h)'
    let metric = '(?:' + $rate + '|' + $count + ')'
    let unit = '[ \t]*(?:%|×|(?:x|ns|µs|μs|us|ms|s|secs?|seconds?|mins?|minutes?|h|hrs?|hours?|[kmgt]i?b|' + $metric + ')\b)'
    let reading = '(?i)\d' + $unit
    let readings = $body | parse --regex $reading | take 2 | length
    if $readings == 2 {
        return true
    }
    let number = '\b\d+(?:[,.]\d+)*'
    let separator = '[ \t]*(?:\bto\b|→|->)[ \t]*'
    let span = $number + $separator + $number
    let counter = '(?i)\b' + $metric + '\b[ \t]*(?:(?:fell|dropped|went)[ \t]+from|from|:)[ \t]*'
    (
        ($body =~ ($counter + $span))
        or ($body =~ ('(?i)' + $span + $unit))
        or ($body =~ ($reading + $separator + $number))
    )
}

def check-measurements [title: string, body: string]: nothing -> nothing {
    let clauses = $title
    | str replace --all --regex '(?i)\b(?:then|while|but)\b|\band\b(?!\s+\S+\s+(?:at|to)\s+\d)' ';'
    let claims = $clauses
    | str replace --all --regex '(?i)(?:[:,;]|\bto)\s+(?:cap|limit|bound)\b[^,:;]*?\b(?:at|to)\s+\d+' ''
    let relative = (
        ($claims =~ '(?i)\d[ \t]*(?:%|×|x\b)|\b(?:halve[sd]?|half|twice (?:as|the))\b')
        or ($claims =~ '(?i)(?:[:,;]|\bto)\s+(?:(?:[a-z]+ly|almost)\s+)?(?:double|triple)\b|\b(?:double|triple)[sd]\b')
    )
    let absolute = (
        ($claims =~ '(?i)\b(?:by|from|near|to|under)\s+\d')
        or ($title =~ '(?i)\band\s+(?:cut|reduce|shrink|lower|drop|raise|increase)\s+to\s+\d')
        or ($title =~ '(?i)\bfrom\s+\d[\d,.]*\s*(?:\w+|%)?\s+to\s+\d')
    )
    if not $relative and not $absolute and $clauses != $claims {
        return
    }
    match [
        ($relative or $absolute)
        (has-comparison $body)
    ] {
        [false, true] => {
            print "::warning title=Check the performance title::If the measurements show a gain for this PR, name the metric, improvement and workload in its title before squash."
        }
        [true, false] => {
            print "::warning title=Check the performance evidence::Include the before and after measurements, workload and reproduction steps for the title's claim in the PR body."
        }
    }
}

export def validate [what: string, line: string, paths: list<string>]: nothing -> nothing {
    if ($line | is-empty) or ($GENERATED_SUBJECTS | any {|prefix| $line | str starts-with $prefix }) {
        return
    }

    let parsed = parse-subject $line
    if $parsed == null {
        (reject
            $what
            $line
            "is not a Conventional Commit"
            "Use `<type>(<scope>): <subject>`, for example `feat(codex): add session totals`."
        )
    }

    let owners = path-owners $paths
    let scopes = $parsed.scope
    | default ""
    | split row ","
    | each {|scope| $scope | str trim }
    | where {|scope| $scope != "" }

    match $owners {
        [] => { }
        [$owner] => {
            (check
                $what
                $line
                $scopes
                ($CROSS_CUTTING_SCOPES | prepend $owner)
                $"The change belongs to `($owner)`, so use `($parsed.type)\(($owner)\): ...`."
            )
        }
        [_, _, ..] => {
            (check
                $what
                $line
                $scopes
                (
                    $CROSS_CUTTING_SCOPES
                    | append $WORKSPACE_SCOPES
                    | append $owners
                )
                $"The change spans ($owners | str join ', '), so name one of them or use a scope that covers all of them."
            )
        }
    }
}

# Rejects a subject whose scope is missing from `allowed`.
def check [
    what: string
    line: string
    scopes: list<string>
    allowed: list<string>
    hint: string
]: nothing -> nothing {
    if ($scopes | is-empty) {
        reject $what $line "needs a scope" $hint
    }

    if not ($scopes | all {|scope| $scope in $allowed }) {
        reject $what $line $"is scoped `($scopes | str join ',')`" $hint
    }
}

# Stops the commit with a plain message; `error make` would bury it in a Nushell
# diagnostic that git then indents into noise.
def reject [
    what: string
    line: string
    problem: string
    hint: string
]: nothing -> nothing {
    print --stderr $"($what) ($problem):\n  ($line)\n\n($hint)"
    exit 1
}

# Reads the first line of the commit message that the author actually wrote.
def commit-subject [message_file: path]: nothing -> string {
    open --raw $message_file
    | lines
    | where {|line| not ($line | str starts-with "#") }
    | where {|line| ($line | str trim) != "" }
    | get 0?
    | default ""
    | str trim
}

# Splits a Conventional Commit subject into its type and optional scope.
def parse-subject [line: string]: nothing -> any {
    $line
    | parse --regex '^(?<type>[a-z]+)(?:\((?<scope>[^()]+)\))?!?: \S'
    | get 0?
}

def path-owners [paths: list<string>]: nothing -> list<string> {
    $paths
    | where {|path| ($path | str trim) != "" }
    | each {|path| owner-for-path $path }
    | compact
    | uniq
    | sort
}

# Returns the agent owning a repository-relative path. Only `rust/adapters/*` is
# mapped: each crate is a catch-all whose commits are scoped by feature (`cost`,
# `statusline`, `json`) rather than by crate name, and replaying these rules over
# the log showed that deriving a scope from them rejects good messages.
def owner-for-path [path: string]: nothing -> any {
    match ($path | split row "/") {
        ["rust", "adapters", "common", ..] => "adapter"
        ["rust", "adapters", $agent, ..] if not ($agent | str contains ".") => $agent
        _ => null
    }
}
