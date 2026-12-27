---
title: 'What’s new in ccusage 20.0.0'
description: 'The first native release kept bunx ccusage working, shipped six platform packages and expanded from five agents to fifteen. A look back at May 2026.'
date: 2026-12-27
---

# What’s new in ccusage 20.0.0 {#how-ccusage-20-put-a-rust-binary-behind-an-npm-command}

_27 December 2026 · ccusage_

In May we shipped two major releases three days apart. [Version 19](/blog/ccusage-19) changed what you saw when you ran `ccusage daily`. [Version 20](https://github.com/ccusage/ccusage/releases/tag/v20.0.0) changed almost everything that happened after you pressed Enter.

```bash
bunx ccusage daily
```

That command still worked. With v20 installed, Bun launched a small JavaScript file, which found a native executable and passed it the arguments. Rust read the logs, calculated the prices and printed the table.

If you try that command today, Bun can [reuse a local or cached copy](/guide/installation). Run `bunx ccusage@20.0.0 daily` to try the version we shipped in May, or `bunx ccusage@latest daily` to request the registry’s latest release.

## Getting the same answer twice

The [Rust rewrite](https://github.com/ccusage/ccusage/pull/977) was already under way while we were speeding up the TypeScript reader. For a while both implementations lived in the same repository. We could give them the same history, compare the JSON and investigate any difference before removing the old CLI.

A parser can count the right number of rows and still send you the wrong bill. For example, a Claude response might first appear with a partial token count and then again with the final count. [Version 19 already preferred the more complete record](https://github.com/ccusage/ccusage/blob/v19.0.3/apps/ccusage/src/adapter/claude/data-loader.ts#L1629). Splitting the files between workers meant the Rust implementation had to get the answer right whichever worker finished first.

Rust let us divide files among workers by size and search the input for individual bytes with `memchr`. Distributing by file count alone could leave one worker reading a huge transcript long after the others had finished.

### Two benchmarks from the rewrite

One [early test recorded in the merge commit](https://github.com/ccusage/ccusage/commit/a2ca34a59) timed `daily --offline --json` on 1 GiB of generated Claude logs. The JavaScript build on Bun took 15.099 seconds and the Rust build took 284.1 milliseconds. That's about 53 times as fast.

But the JavaScript reader was moving too. In a [separate comparison on 12 May](https://github.com/ccusage/ccusage/pull/977#latest-performance), we used a build from the [work on speeding up TypeScript](https://github.com/ccusage/ccusage/pull/984) on local Claude data. On an 11-core M3 Pro, one warm-up and three measured runs gave means of 1.643 seconds for JavaScript and 340.3 milliseconds for Rust, a 4.83× difference. Other processes were active on that machine.

The input, builds and conditions changed between those tests. Neither number tells you how much faster the final v20.0.0 package was than v19.0.3.

## What npm had to get right

Moving the report code into one executable gave us six things to ship. The [release workflow](https://github.com/ccusage/ccusage/blob/v20.0.0/.github/workflows/release.yaml) built x64 and arm64 binaries for Linux, macOS and Windows. Each one went into a separate npm package. Linux used static musl builds so the executable could run on systems without glibc. We also bundled SQLite for OpenCode.

The root package listed all six as optional dependencies. Your package manager could then install just the one for your machine. On an Apple silicon Mac, for example, the [launcher](https://github.com/ccusage/ccusage/blob/v20.0.0/apps/ccusage/src/cli.ts) looked for `@ccusage/ccusage-darwin-arm64/bin/ccusage`. If the executable had lost its execute bits during extraction, the launcher restored them. Then it passed through the terminal streams and exit status.

That explains an odd installation failure. If you told npm to skip optional dependencies, the launcher was present but the program it needed was missing. The error asked you to reinstall with optional dependencies enabled. There was no JavaScript version of the report left to run.

The [new Nix flake](https://github.com/ccusage/ccusage/pull/1057) also let you run the native program directly.

## What else arrived in those three days?

The [49 commits between v19.0.3 and v20.0.0](https://github.com/ccusage/ccusage/compare/v19.0.3...v20.0.0) brought the number of supported agents from five to fifteen. OpenClaw, Gemini CLI, GitHub Copilot CLI, Hermes Agent, Factory Droid, Codebuff, Qwen, Kimi, Kilo and Goose joined the original five.

Codex could now [read saved output from `codex exec`](https://github.com/ccusage/ccusage/pull/1036). Configuration schema generation [moved into Rust](https://github.com/ccusage/ccusage/pull/1058), and we [preserved the schema root](https://github.com/ccusage/ccusage/pull/1074) so editor integrations could keep finding it.

We still wanted to keep the download small. The [original release profile](https://github.com/ccusage/ccusage/blob/v20.0.0/rust/Cargo.toml) used `opt-level = "z"` for the executable and `"s"` for dependencies. In November, we [measured the cost of changing that choice](/blog/rust-refactor) and accepted a larger download to make reports faster.

For current platform support and installation options, see the [installation guide](/guide/installation).
