---
title: 'ccusage reports take 61% less time and 63% less peak memory on Linux'
description: 'Nine reports ran about 2.5 times as fast on Linux after the Rust refactor. See the timings, memory use and pricing changes in ccusage v20.1.0.'
date: 2026-11-22
image: /blog/rust-refactor-og.png
---

# ccusage reports take 61% less time and 63% less peak memory on Linux

_22 November 2026 · ryoppippi_

![ccusage blog graphic reading 'Rewritten for speed: 2.5× faster, 2.7× less memory', with three cards showing 0.39× wall time on Linux, 0.37× peak memory on Linux, and 175 pull requests](/blog/rust-refactor-og.png)

On our Linux benchmark, `ccusage daily` used to take 3.50 seconds and peak at 1,963 MiB. The same report now takes 1.33 seconds and peaks at 914 MiB. It reads Claude Code, Codex and Grok histories together, so an improvement to any of those readers can change the result.

Across [175 pull requests](https://github.com/ccusage/ccusage/compare/e1665aed1...7213900fe) we reworked how ccusage parses logs, prices requests and divides work between threads. We also changed the allocator and the way we build and test the CLI. These changes ship in v20.1.0.

## The numbers

For the [timing, memory and binary size comparisons](https://github.com/ccusage/ccusage/pull/2521), we built two revisions with the release settings. Our starting point, [`e1665aed1`](https://github.com/ccusage/ccusage/commit/e1665aed1e5f799a20c5611b062b98a33fede56f), was already 52 commits past v20.0.51. We ran that build and [`7213900fe`](https://github.com/ccusage/ccusage/commit/7213900fe141e2c8dfdbc191da46389d80f72e01) on generated fixtures. We used the published npm package separately to check the output.

**A note from December.** Two versions can agree on the wrong answer. We later found that both builds in our [December comparison](/blog/after-20-1-4#the-bug-i-found-while-writing-this-post) counted one output token for a Claude subagent response that actually contained 41. The <a href="/blog/check-completions.py" download>separate completion check</a> generates the records and works out the expected bill from the input. The November checks measured agreement with the published package.

The table gives the geometric mean of the after/before ratios across nine commands. On Linux, 0.39× the elapsed time means the reports ran about 2.5 times as fast. Peak memory fell to 0.37× its former level, a 63% reduction.

|                      | Wall time | CPU time | Peak memory |
| -------------------- | --------: | -------: | ----------: |
| Linux x64 (32 vCPU)  | **0.39×** |    0.49× |   **0.37×** |
| macOS arm64 (12 CPU) | **0.42×** |    0.55× |   **0.41×** |

A separate run on local copies of a maintainer’s logs used [an earlier build](https://github.com/ccusage/ccusage/commit/b90a65c15). It took 0.45× the wall time and 0.43× the peak memory of the baseline. Only the ratios left the machine.

### Measured times on benchmark machines

Ratios hide how long you actually wait, so here are the measured times. The input is the generated benchmark dataset from our CI, including 10.3 GiB of Claude Code logs, 14.2 GiB of Codex logs (4.5 GiB compressed on disk), Grok logs and a 256 MiB OpenCode database. The combined `ccusage daily` command reads every source it detects. In [this run’s environment](https://github.com/ccusage/ccusage/blob/7213900fe141e2c8dfdbc191da46389d80f72e01/apps/ccusage/scripts/compare_pr_performance/system.clj#L64-L76) it saw Claude, Codex and Grok. We supplied the OpenCode database separately for the two OpenCode commands. Wall time is the mean of 15 runs after 3 warm-ups, measured with hyperfine. The OpenCode rows use the shell's `time` over 15 interleaved runs after 3 warm-ups instead, because [the timer affected those multi-threaded runs](https://github.com/ccusage/ccusage/pull/2461). Peak memory is the median of 5 runs (15 for OpenCode).

**Linux x64, 32 vCPU**

| Command                               | Wall time, before → after | Peak memory, before → after |
| ------------------------------------- | ------------------------: | --------------------------: |
| `ccusage claude daily`                |       1.23 s → **0.54 s** |     1,941 MiB → **512 MiB** |
| `ccusage claude session`              |       1.48 s → **0.86 s** |   2,005 MiB → **1,037 MiB** |
| `ccusage claude blocks`               |       1.56 s → **1.04 s** |   1,997 MiB → **1,106 MiB** |
| `ccusage claude daily --since …`      |       0.86 s → **0.28 s** |     1,005 MiB → **255 MiB** |
| `ccusage codex daily`                 |       2.85 s → **1.01 s** |     1,403 MiB → **521 MiB** |
| `ccusage codex session`               |       3.05 s → **1.12 s** |     1,441 MiB → **543 MiB** |
| `ccusage daily` (Claude, Codex, Grok) |       3.50 s → **1.33 s** |     1,963 MiB → **914 MiB** |
| `ccusage opencode daily`              |       436 ms → **127 ms** |         94 MiB → **31 MiB** |
| `ccusage opencode session`            |       483 ms → **129 ms** |         96 MiB → **31 MiB** |

**macOS, Apple silicon, 12 CPU**

| Command                               | Wall time, before → after | Peak memory, before → after |
| ------------------------------------- | ------------------------: | --------------------------: |
| `ccusage claude daily`                |       1.10 s → **0.48 s** |     1,842 MiB → **522 MiB** |
| `ccusage claude session`              |       1.30 s → **0.61 s** |   2,108 MiB → **1,078 MiB** |
| `ccusage claude blocks`               |       1.35 s → **0.71 s** |   2,103 MiB → **1,097 MiB** |
| `ccusage claude daily --since …`      |       0.65 s → **0.31 s** |       750 MiB → **258 MiB** |
| `ccusage codex daily`                 |       2.99 s → **1.33 s** |     1,488 MiB → **487 MiB** |
| `ccusage codex session`               |       2.93 s → **1.31 s** |     1,568 MiB → **523 MiB** |
| `ccusage daily` (Claude, Codex, Grok) |       3.50 s → **1.63 s** |     2,170 MiB → **815 MiB** |
| `ccusage opencode daily`              |       410 ms → **119 ms** |         64 MiB → **34 MiB** |
| `ccusage opencode session`            |       408 ms → **119 ms** |         64 MiB → **35 MiB** |

## Where the speed came from

The gains came from a series of small, measured changes.

- **Parallel parsing.** Codex logs are now parsed in parallel across up to 16 cores ([#2481](https://github.com/ccusage/ccusage/pull/2481)), making Codex reports up to 39% faster on 2–12-core machines.
- **Reading less.** `--since` skips Claude logs that cannot contain matching usage, even when their modification times are stale ([#2432](https://github.com/ccusage/ccusage/pull/2432), [#2462](https://github.com/ccusage/ccusage/pull/2462)).
- **Less lock contention in SQLite.** OpenCode reports were spending CPU time on SQLite's heap-accounting mutex and the system allocator. Turning off the unused accounting and routing SQLite's allocations through mimalloc cut their CPU time by 46–47% on Linux ([#2486](https://github.com/ccusage/ccusage/pull/2486)).
- **Less memory from the allocator.** On Linux, stopping the allocator from requesting transparent huge pages cut daily-report peak memory by 27–29% ([#2482](https://github.com/ccusage/ccusage/pull/2482)). macOS now uses mimalloc too ([#2450](https://github.com/ccusage/ccusage/pull/2450)).
- **Lazy pricing.** The embedded pricing catalogue stays compressed until a lookup needs it ([#2491](https://github.com/ccusage/ccusage/pull/2491)), cutting the instruction count of small reports by 37%.
- **A faster build.** On Linux and Apple silicon, the compiler now uses profiles of real code paths to guide the release build ([#2457](https://github.com/ccusage/ccusage/pull/2457)). We compile our code and all dependencies except SQLite with `opt-level = 3` ([#2458](https://github.com/ccusage/ccusage/pull/2458), [#2518](https://github.com/ccusage/ccusage/pull/2518)).

## The trade-off in binary size

Building for speed made the binaries larger. The gzip-compressed Linux x64 binary grew by 0.90 MB and the macOS arm64 binary by 0.91 MB. We rounded the differences after subtracting the original byte counts. Most of that comes from the extra profiling step and the move to `opt-level = 3`. We measured each change on its own and kept only those that justified their extra size. Building SQLite for speed would have added another 0.3 MB for at most 3% on one command, so we left it out.

| Binary            | `e1665aed1` | `7213900fe` |   Change |
| ----------------- | ----------: | ----------: | -------: |
| Linux x64         |     5.32 MB |     7.16 MB |   +34.5% |
| Linux x64, gzip   |     2.68 MB |     3.57 MB | +0.90 MB |
| macOS arm64       |     3.88 MB |     5.71 MB |     +47% |
| macOS arm64, gzip |     2.27 MB |     3.18 MB | +0.91 MB |

## More accurate costs

A report over unchanged logs can show a different cost after the upgrade. These are the main reasons.

- Gemini is billed under Google as its own vendor, with its dated price changes. Vertex is billed as a separate host.
- Prompts over 200K tokens are billed as whole requests for Anthropic, Gemini, and xAI, including your `pricingOverrides`.
- A host's own listing (Bedrock, Azure, and others) is used before the vendor's list price.
- A vendor's free model used through a paid host is billed as a marked estimate (`estimatedPricing` / `estimatedModels` in [JSON output](/guide/json-output)) instead of $0.
- Model IDs match the pricing catalogue regardless of letter case, including overrides.
- DeepSeek V4 follows the vendor's current rates and cut-off.
- Tokens that do not fit any priced category are no longer billed or counted as output.

See [Cost Calculation Modes](/guide/cost-modes) for how ccusage picks a price.

## Other changes you may notice

- A configured `project` now filters every Claude report. Previously it applied only to `daily`.
- [`weekly`](/guide/weekly-reports) is available for every agent.
- Codex `service_tier = "ultrafast"` in `config.toml` is honored for usage that records no tier.
- SQLite-backed reports (Kilo, Hermes, OpenCode, and others) no longer crash intermittently on Apple silicon when several databases are opened at once ([#2520](https://github.com/ccusage/ccusage/pull/2520)).

## Checking the reports against v20.0.51

For the [output comparison](https://github.com/ccusage/ccusage/pull/2521#output-changes-against-the-released-package), we used the published `ccusage@20.0.51` package as our baseline. We checked the final build against it in three ways.

- 816 golden report cases covering every agent, report, and major option (JSON, tables, date windows, cost modes, time zones, and sort order).
- 43 synthetic cases for edge cases such as `--last` around today and DeepSeek's dated price change.
- 205 cases on local copies of a maintainer’s real logs. We excluded live `blocks` reports because their results depend on the time of the run.

We traced each difference to the change that introduced it.

We compared performance in CI and measured the larger changes on dedicated Linux and macOS machines before they landed.

## What's next

- The [summary pull request](https://github.com/ccusage/ccusage/pull/2521) has the full per-command numbers and methodology.
- A few items were measured and deferred. Codex parsing stops scaling past about 22 threads on very large machines, and profile-guided builds are not yet byte-for-byte reproducible.

If a report slows down or a cost looks wrong after you upgrade, please [open an issue](https://github.com/ccusage/ccusage/issues) with the command and a small example. Keep private logs out of the issue.
