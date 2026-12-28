---
title: 'What’s new in ccusage 20.1.5'
description: 'We rewrote ccusage in Blood and kept Rust. On Linux, ccusage daily takes 27% less time with 30% less memory than v20.1.4, plus billing fixes.'
date: 2026-12-27
---

<script setup>
import ReportComparison from './ReportComparison.vue'
</script>

# What’s new in ccusage 20.1.5 {#i-rewrote-ccusage-in-blood-and-kept-rust}

_27 December 2026, updated 28 December · ryoppippi_

We rewrote `ccusage` in [Blood](https://github.com/ccusage/ccusage/pull/2786) to find out whether it could run faster. A few days later we were looking at two bills for a million output tokens. One said $9.00. The other said $7.50.

We now had two implementations of the same command, right down to the names of the npm packages. They could read the same logs, use the same price list and still give us different answers. Timing them could wait. Which one was right?

We kept Rust. Finding out where the two versions disagreed turned out to be the best reason to have written the second one.

In the final pre-release build, the combined `ccusage daily` report took **27% less time** and used **30% less peak memory** than v20.1.4 on 16 GB of generated logs on Linux. Earlier, at [`9ab770a32`](https://github.com/ccusage/ccusage/commit/9ab770a328c905ee45a2c14197eaebc530b53e4e), a Claude daily report on our own history on the M5 Max took 15.4% less time and used 23.6% less peak memory.

[Final numbers for 20.1.5](#the-final-numbers-for-20-1-5) · [Why we kept Rust](#a-second-implementation-makes-a-good-witness) · [How to repeat the comparison](#how-to-repeat-the-linux-run)

## The first comparison, before the Claude fix {#what-changed-when-i-ran-it}

We ran the benchmarks below while preparing 20.1.5. We compared [v20.1.4](https://github.com/ccusage/ccusage/releases/tag/v20.1.4), released on 20 December, with [`c20dc43dd`](https://github.com/ccusage/ccusage/commit/c20dc43dda1d7c5960bf136436c526b95ebba35b) from 27 December. Both builds use Rust. Both missed the same tokens.

On a 32-vCPU Linux machine with about 16 GB of generated history on disk, the combined `ccusage daily` report took **21% less time**, from 1.20 seconds to 0.95 seconds. Its peak memory fell from **969 MiB to 732 MiB**.

The part we liked best was getting a month-by-month Claude report in about the time it takes to get a daily one. The monthly report went from 712 to 394 ms. The Claude daily report went from 457 to 393 ms.

<ReportComparison />

These numbers predate the Claude billing fixes and the later memory and scheduling work. We ran the comparison again [after the first fix](#how-much-of-the-speed-up-survived-the-fix) and once more [for the final pre-release build](#the-final-numbers-for-20-1-5).

Pick a metric, then select one of the ten commands to see all three results. The third executable is a byte-for-byte copy of the second. That tells us how much faster a program can look simply by racing itself.

<a href="/blog/report-comparison.png" download>Save the elapsed time chart</a> · [Download all 360 measurements](/blog/report-runs.csv) · <a href="/blog/compare-reports.py" download>Download the runner</a> · [Reproduce the comparison](#how-to-repeat-the-linux-run)

### A daily Claude report on two Macs

What happens when we run `ccusage claude daily --offline --json` on a real history? We copied about 19,500 files from iCloud to local storage on each Mac before starting the clock. The files took up 20.35 GiB in all.

| Machine                                 | Elapsed time | CPU time | Peak resident memory |
| --------------------------------------- | -----------: | -------: | -------------------: |
| M3 Pro, 11 cores, 36 GiB RAM, 1 TB SSD  |        −1.9% |    +0.7% |               −23.7% |
| M5 Max, 18 cores, 128 GiB RAM, 2 TB SSD |       −13.4% |    −0.3% |               −20.7% |

Each percentage compares the two medians on **one** machine between v20.1.4 and `c20dc43dd`. On both, the newer build finished first in all 12 pairs. The striking difference on the M3 Pro was how much less memory it used. Saving almost a quarter of the memory translated into very little extra speed.

::: details Was the M3 Pro waiting for its SSD?

We took the parser out of the experiment and had 11 workers read the files, starting with the largest. We tried progressively larger subsets, reading each once to warm the cache and four more times to measure it. Up to 16 GiB, the M3 Pro could read the lot again with almost no physical disk reads. At 20.35 GiB, the system read the equivalent of **83–98% of the input** from disk on each pass. Reading a byte took about five times as long on average.

On the M5 Max even the full set stayed warm. We saw the same pattern when we ran ccusage. The M3 Pro read roughly the input size from disk each time, while the M5 Max hardly touched the disk. The results suggest that what mattered here was how much of the history stayed in the filesystem cache. The counters include reads by other processes. They tell us how many bytes came from disk. To tell whether the M3 Pro saturated its SSD, we'd also need to know how fast the drive could serve this mix of files. We didn't measure that limit.

:::

For this comparison we checked the daily token counts first. The two builds agreed. Twelve model and date combinations across seven days still had different costs. Every one had been marked as missing a price in v20.1.4. We took the new rates and calculated the cost again, keeping cache reads and the two cache-write lifetimes separate. The totals agreed to the cent. It's surprisingly easy to mistake a price list update for a counting bug.

## A second implementation makes a good witness

We wanted a fair race. The [Blood branch](https://github.com/ccusage/ccusage/pull/2786) replaced the CLI, all 20 adapters, configuration, pricing, statuslines and packaging. It even had its own JSON parser. There was no point in writing a fast parser that only knew about the lines we happened to use in a benchmark.

On a large combined report on Linux, Rust finished first **48 times out of 48**, with medians of 1.23 seconds for Rust and 1.63 seconds for Blood. On the M5 Max, Blood initially looked about 77 ms faster. So we added a second copy of the Rust binary to the race and shuffled the order. Blood finished ahead of the original Rust build in 47 of 96 rounds. The median difference between the two was 0.09% per pair. The two identical copies of Rust differed by 0.51%.

Blood did win some of the smaller races and the single-threaded large report, which took 12.37 seconds against 13.79 for Rust once we fixed `--single-thread`. We closed the PR. By then we had a very effective way of finding bugs in Rust. We could feed both implementations a small history, find the first field they disagreed about and reduce the file until we could work out the answer by hand.

### How much does a million tokens cost?

The $9.00 and $7.50 above came from [two spellings of a model in Antigravity](https://github.com/ccusage/ccusage/pull/2802). We could get **both answers out of Rust** just by changing the model name.

For `gemini-3.5-flash`, ccusage found an exact match in its pinned price list. A million output tokens came to **$9.00**. The other spelling, `gemini-3-flash-agent`, maps to `gemini-3.5-flash-high`. If there's no rate for that particular effort level, [our guide](https://github.com/ccusage/ccusage/blob/7bbf43df7f8ae4a140cc703b26b40ec89c7f068f/docs/guide/antigravity/index.md#what-gets-calculated) says to use the base rate. So **$9.00 was the right estimate for both names**. The old lookup found a [fuzzy match at $7.50 in a different catalogue](https://github.com/ccusage/ccusage/blob/7bbf43df7f8ae4a140cc703b26b40ec89c7f068f/rust/crates/ccusage-pricing-snapshots/src/models-dev-pricing.json#L16392-L16402) before it even tried the exact base name.

A million output tokens made the difference obvious. The actual regression test was tiny. It had 940 fresh input tokens, 120 output tokens and 2,000 cache reads. Using the [pinned prices](https://github.com/BerriAI/litellm/blob/e41435e4cf422916020900f0dfde0a840b3cf8b3/model_prices_and_context_window.json#L41547-L41617) per million, the arithmetic was

```text
(940 × 1.50 + 120 × 9.00 + 2,000 × 0.15) / 1,000,000 = $0.002790
```

At $7.50 it came to $0.002610. Both round to $0.00 at two decimal places. Even our frozen price lists hid the bug because they happened to agree on $9.00. The test now supplies two deliberately different prices. It checks which rate ccusage picks. Only the provider can tell you what it actually charged.

### How many threads does one thread take?

For one comparison we passed `--single-thread` to both programs. Each Rust parser ran on a single thread, just as we'd asked. The combined report had started **one loader per coding agent**.

We sampled how many threads were actually reading. With a synthetic history from four sources, in [574 of 1,727 intervals](https://github.com/ccusage/ccusage/pull/2797) at least two threads each read 64 KiB or more. The flag wasn't doing what we thought it did.

Changing a parallel loop to a serial one sounds simple until the first loader waits for a message from the second. Claude and OpenCode can both have a copy of the same conversation. They exchange information about which turns to count so you don't pay for them twice in the report. In serial mode we now settle that question on the calling thread. We ran the same check again. One thread, zero overlaps in 2,387 samples, exactly the same token total.

## What we brought back from Blood {#what-i-brought-back-from-blood}

There was one bit of Blood we kept thinking about. In the [report code](https://github.com/ccusage/ccusage/blob/63a3dd78fe6de286aece4ffe71d5d8548b708f1b/blood/report.blood#L358), a function could declare `needs { Prices }`. The signature told us exactly what the caller had to provide. The caller could supply a live catalogue, a local snapshot or the two contradictory prices from the test above.

How much Rust would it take to get some of that convenience back? The core of [`ccusage-effects`](https://github.com/ccusage/ccusage/tree/c20dc43dda1d7c5960bf136436c526b95ebba35b/rust/crates/ccusage-effects) fits in one source file. It uses `no_std`, has no Cargo dependencies and needs no macros. An `Effect` describes a request and the type of its answer. A `Handler` knows how to answer it. The module that owns a request can keep its constructor private.

The interesting part is what happens when two operations have to go in order. Suppose we're saving a cache file. A failed write must leave yesterday's good copy alone. So the code that publishes the file only gets permission to do so **after** the write succeeds. The [driver](https://github.com/ccusage/ccusage/pull/2893) lends out one step at a time. You can't save a step to use twice or swap in a different file handler halfway through.

Rust checks who can use those operations. [Verus](https://github.com/ccusage/ccusage/blob/c20dc43dda1d7c5960bf136436c526b95ebba35b/nix/verify-rust.nix) lets us ask other questions. If a write fails and cleaning up the temporary file fails too, which error reaches the caller? Can a billing window end before the first request in it?

That last one sounds ridiculous until you try a 15-minute window and a first request at 11:53. We rounded the start down to 11:00. The window was over by 11:15, a good 38 minutes before it had anything to bill. [Now it runs from 11:53 to 12:08](https://github.com/ccusage/ccusage/pull/2836). We still round to the hour when that includes the first request and keeps the windows from overlapping.

A much more visible one was [29,000 tokens out of 200,000](https://github.com/ccusage/ccusage/pull/2848). That's 14.5%. The statusline said 14%. Dividing in floating point before multiplying by 100 put the answer just below the halfway mark. We now calculate the ratio with integers and round once. The test covers 303 halfway cases. The proof checks the rounding rule over the function's input domain.

You can run the proofs with `nix build .#verify-rust`. They cover the effects crate and selected functions elsewhere in ccusage. A handler could still lie about writing a file. That's why we also keep tests that open real files, contend for locks and run `jq` as a child process.

## Why weekly used to cost more than daily

If we already have a row per day, making a weekly report should be cheap. Why did `claude weekly` take 711 ms when `claude daily` took 457 ms?

We were paying for the difference **before we added up a single week**. The daily reader kept a compact 192-byte record. Weekly and monthly went through the full loader, retaining information they'd soon throw away. [Both can now use the daily reader](https://github.com/ccusage/ccusage/pull/2855). All three finish within four milliseconds of one another on the Linux fixture.

The other reports needed different fixes. A session report does need to know the project, session and version. It can [share those strings](https://github.com/ccusage/ccusage/pull/2859) across the records in a file. To build five-hour windows we [stop collecting fields we won't use](https://github.com/ccusage/ccusage/pull/2852) and [sort references](https://github.com/ccusage/ccusage/pull/2850) instead of shuffling whole records around.

Then there's the part we can't parallelise away. If Claude Code writes the same response to two files, two perfectly good readers can each hand us a perfectly good bill. We still have to decide which one to keep.

Most messages never need the full machinery for tracking copies across sessions. We now [keep the first record in a flat table](https://github.com/ccusage/ccusage/pull/2932). If a later record takes a different route, we build the extra indexes for that message then. To check that we hadn't traded accuracy for speed, we compared the surviving records, their order and the list of copies against the old algorithm on 8,192 generated histories.

The test told us the new code gave the same answers as the old code. It couldn't tell us whether those answers were right.

## The bug we found while writing this post {#the-bug-i-found-while-writing-this-post}

Going back through older outputs, we found a case where the numbers changed even though the price list had nothing to do with it. In the parent conversation, Claude Code had written a progress update. The subagent had a transcript of its own. Both records named the same message and request.

Here's a made-up example small enough to check by eye.

| Where the record came from | Input | Output | Stop reason   |
| -------------------------- | ----: | -----: | ------------- |
| Parent's progress update   |   100 |      1 | Still running |
| Subagent's response        |   100 |     41 | `end_turn`    |

How many output tokens should the report show? **41.** The first token is already in the final count. Both v20.1.4 and the commit we measured said **1**, whichever file they read first.

There was a good reason to trust a parent transcript. A [side conversation can replay a parent's history](https://github.com/ccusage/ccusage/issues/913) with a _different_ request ID, sometimes including a very large cache read. Picking the bigger record in every case would bring that bug straight back. We also found that the first parent record might be a copy from another session. If we threw the second copy away too soon, we lost the link to the subagent that had finished the work.

[The fix](https://github.com/ccusage/ccusage/pull/2946) checks for that link before combining copies. It requires the same session, message, request, model, rate class and prompt counts, right down to the split between five-minute and one-hour cache writes.

A copy in another transcript can have different input counts for the very same request. We check the timestamp and the presence of a price across all the parent copies. The longer response has to be at least as recent as the newest one. If any parent recorded a price, the subagent record must have one too.

We keep one complete record. Taking the largest input and the largest output separately could give us a bill for a request that never happened. At $3 per million input tokens and $15 per million output tokens, the whole response in the example costs **$0.000915**. [The regression test](https://github.com/ccusage/ccusage/blob/0ef605ade314cad2ca8cef6bf9abd64a4dbd7654/rust/crates/ccusage/tests/claude_cli.rs#L2973-L3005) puts those two records in different files and checks the bill in five reports.

For an independent check, we went back to the transcripts and looked for a stop reason on the subagent response where the parent had none. We counted those responses again by day. The independent tally changed the output count on 24 days. With the fix, input, output, cache reads and cache writes agreed for every day, both with the usual worker pool and with a single thread.

We'd already timed both builds when we found this. Neither includes the fix. Two reports can have identical checksums and both be wrong.

The first fix had a nasty surprise of its own. We ran it over the large generated history on [a second 32-vCPU Linux machine](#what-happened-on-a-second-machine). `claude daily` went from 455 to 586 ms. Counting the extra tokens couldn't explain that. **There weren't any.** The generator gives each replay a fresh request ID.

A timer showed us where 114 ms had gone. We’d built an index of 134,046 possible matches and thrown all of them away. We already had to look up every message ID to remove duplicates. The same lookup could tell us whether we’d seen a message in the parent transcript, a subagent file or both. Only the last group needed the more expensive checks.

We also went back to processing one batch of parsed records at a time during deduplication. The file readers still ran in parallel. When we ran the comparison again, `claude daily` took 457 ms before the fix and 453 ms after it. A second copy of the new binary took 452 ms. We'd call that a tie.

Then a reviewer asked what would happen if a copy of the parent record had lost its request ID. It might be the only copy with a price, so we wanted to keep it. But once we’d replaced the original, how would we know which request we’d already counted? We’d lost that information. We could drop a second request entirely. In another example we could count the first one twice, just because the copy was stamped noon and the subagent finished two seconds later.

We kept the request ID alongside the winning record and checked the time of each matching parent copy as well as the time of the response. Some of the overhead came back in our next run. Here are the three comparisons for `claude daily`. We measured the same baseline afresh each time.

| Version of the fix                            | Before |  After | Second copy of the new build | Peak RSS before → after |
| --------------------------------------------- | -----: | -----: | ---------------------------: | ----------------------: |
| [First attempt](/blog/completion-first.csv)   | 455 ms | 586 ms |                       586 ms |           485 → 528 MiB |
| [Shared lookup](/blog/completion-runs.csv)    | 457 ms | 453 ms |                       452 ms |           485 → 454 MiB |
| [After review](/blog/completion-reviewed.csv) | 455 ms | 481 ms |                       480 ms |           484 → 454 MiB |

The last version took about 6% longer and used about 6% less memory than its baseline. `claude session` went from 568 to 598 ms and `claude blocks` from 490 to 508 ms. The static Linux executable grew by 171,648 bytes, from 8,575,688 to 8,747,336.

::: details How we checked the 26 ms slowdown across three builds

Each row in the table links to a CSV with results for all [ten commands](#how-to-repeat-the-linux-run) on the second Linux machine. In those files, `release` means [the build before the fix](https://github.com/ccusage/ccusage/commit/9e08721a6e03471617365d03422cbfe1ce4b106a). The three `current` builds were [`0ef605ade`](https://github.com/ccusage/ccusage/commit/0ef605ade314cad2ca8cef6bf9abd64a4dbd7654), [`96ee813f4`](https://github.com/ccusage/ccusage/commit/96ee813f4386646d4478b4afa3874577a0d712f9) and [`b75b46e31`](https://github.com/ccusage/ccusage/commit/b75b46e3181c3543b5ea2ad31444e6a27f9f240d), in that order. All 1,080 outputs matched the corresponding reports in the chart.

Were those extra 26 ms in `claude daily` repeatable? We ran the original, shared lookup and reviewed builds in all six orders twice. With the usual pool of workers, the reviewed build took longer than the original in all twelve rounds. With `--single-thread`, it took 3.10 seconds against 3.11 seconds. That put a limit on what we could conclude from a single-threaded profile.

We [repeated that check](/blog/completion-workers.csv) with the same three builds. The file calls them `base`, `grouped` and `reviewed`. Compared with the original, the reviewed build took 27 ms longer with the usual pool and less than 1 ms longer with one worker. Each build had two warm-ups for each setting, followed by all six orders twice.

:::

Our benchmark still gave the new code almost no completions to match. We made two more histories, each with 65,536 parent records and as many subagent records. In the first, one in sixteen subagent records completed its parent’s response. The other fifteen replayed a message with a different request ID. In the second, every response had a completion. We knew what to expect without running ccusage. In the first case, count one token per request, then add 40 more for each of the 4,096 completions. That’s **229,376 output tokens**. In the second, it’s 65,536 × 41, or **2,686,976**.

The old build reported 65,536 in both cases. All five reports got both answers and both prices right after the fix, with one worker and with the usual pool. Matching all those records costs time. With a completion for every request, `claude daily` took 27 ms before the fix, 59 ms with the shared lookup and 67 ms after review. We'd happily pay those 40 ms to recover the other 2.6 million tokens.

::: details Reproduce the token counts and check the five reports

We ran those three builds in all six orders twice on the second machine, after checking all five reports with the reviewed build. The [72 timings](/blog/completion-matches.csv) are for `claude daily --offline --mode calculate --json`. The `build` column labels the original build `before`, the shared lookup `grouped` and the reviewed build `current`. A stride of 16 means one completion in sixteen. A stride of 1 means every request had one.

You can try the <a href="/blog/check-completions.py" download>standalone check</a> with `python3 -I check-completions.py /path/to/ccusage`. It makes both histories in temporary directories and checks the token counts and costs. It also runs five smaller examples, including the one where a copy lost its request ID and the one where a shorter copy was the only record of a $2 charge. A build from before [#2946](https://github.com/ccusage/ccusage/pull/2946) should fail this check.

:::

## How much of the speed-up survived the fix?

How long would the report take once it counted all 41 tokens?

We went back to the second Linux machine after [#2946](https://github.com/ccusage/ccusage/pull/2946) landed. We kept the v20.1.4 binary and the generated files, built [`9ab770a32`](https://github.com/ccusage/ccusage/commit/9ab770a328c905ee45a2c14197eaebc530b53e4e) with the same Nix target and repeated the ten commands with a fresh control copy.

The combined report went from **1,339 to 1,091 ms** (18.5% less time) and from **935 to 761 MiB** (18.6% less peak memory). The control took 1,107 ms. The new build beat v20.1.4 in all twelve rounds. The executable grew from 7,467,944 to 8,784,008 bytes on this machine. All [360 measurements](/blog/release-integration.csv) have matching output hashes for each command. As before, we checked the completed responses separately.

On the M5 Max we ran v20.1.4, `c20dc43dd` and [the `9ab770a32` arm64 build](https://github.com/ccusage/ccusage/actions/runs/52075618126) on the same local history. We gave each build two warm-ups and ran all six orders twice. Compared with v20.1.4, the corrected Claude daily report took **15.4% less time** and **23.6% less peak memory**. It used 0.4% more CPU time. The two newer builds were within 1% of each other on all three measures. macOS reported nominal thermal conditions throughout.

This time we wanted the answers to differ. The output count changed on 24 days. With one worker and with the usual pool, all four daily counts matched our independent tally from the completed responses.

## What landed before the release

We hadn't tagged 20.1.5 yet. Between `9ab770a32` and [`43aa69ad3`](https://github.com/ccusage/ccusage/commit/43aa69ad32d636eeb7271b9a23b346b029193803), we cut memory and scheduling overhead across the readers and fixed three more Claude accounting bugs.

### The final numbers for 20.1.5 {#the-final-numbers-for-20-1-5}

We ran the published runner one last time on a Blacksmith VM with 32 AMD EPYC vCPUs and about 124 GiB of RAM, comparing v20.1.4 with [`43aa69ad3`](https://github.com/ccusage/ccusage/commit/43aa69ad32d636eeb7271b9a23b346b029193803) and a byte-identical control copy across all ten commands.

On the 16 GB generated fixture, the combined `daily` report went from 1,350 to 987 ms (**27% less time**) and from 940 to 658 MiB (**30% less peak memory**). The control copy took 978 ms, and `43aa69ad3` beat v20.1.4 in all twelve rounds. The same was true of the other nine commands. The static Linux executable went from 7,453,864 to 8,722,184 bytes.

| Command            | Elapsed: v20.1.4 → `43aa69ad3` | Control copy | Peak RSS: v20.1.4 → `43aa69ad3` |
| ------------------ | -----------------------------: | -----------: | ------------------------------: |
| `daily`            |                 1,350 → 987 ms |       978 ms |                   940 → 658 MiB |
| `claude daily`     |                   601 → 439 ms |       439 ms |                   512 → 260 MiB |
| `claude weekly`    |                   839 → 438 ms |       435 ms |                 1,012 → 260 MiB |
| `claude monthly`   |                   838 → 434 ms |       435 ms |                 1,011 → 260 MiB |
| `claude session`   |                   918 → 528 ms |       527 ms |                 1,058 → 274 MiB |
| `claude blocks`    |                 1,115 → 569 ms |       571 ms |                 1,100 → 448 MiB |
| `codex daily`      |                   979 → 742 ms |       736 ms |                   516 → 414 MiB |
| `codex session`    |                 1,128 → 810 ms |       807 ms |                   555 → 431 MiB |
| `opencode daily`   |                    113 → 28 ms |        28 ms |                     30 → 29 MiB |
| `opencode session` |                    117 → 29 ms |        29 ms |                     31 → 29 MiB |

All [360 final measurements](/blog/release-final.csv) have matching output hashes for each command. The generated logs don’t contain the cases the Claude billing fixes change, which is why both builds print the same reports.

### Some past costs will change

If you have used GPT-5.6 or Claude Sonnet 5.5, older days can show a different cost after you update. We used to price those models at today’s rate, whatever the date. Now each request gets the price that applied on its day ([#2889](https://github.com/ccusage/ccusage/pull/2889)).

Take 100,000 input and 100,000 output tokens of `gpt-5.6-luna`. OpenAI cut its price on 30 July, so the same usage costs $0.70 on 27 July and $0.14 on 31 July. The token counts stay the same.

### Cutting peak memory in Claude and session reports

Large Claude reports held too many copies of the same data. `claude daily` kept each file's parsed rows and allocated a second full copy for deduplication. Passing references to the original batches cut peak memory without changing the output ([#2955](https://github.com/ccusage/ccusage/pull/2955)), and moving `claude session` and combined `session` onto the same compact reader brought even bigger drops ([#2959](https://github.com/ccusage/ccusage/pull/2959), [#2960](https://github.com/ccusage/ccusage/pull/2960)).

A Claude response also writes a run of identical usage records, one per content block. Storing the first full record with a repeat count cut peak memory further ([#2956](https://github.com/ccusage/ccusage/pull/2956)), and indexing each stored record once saved time hashing repeats ([#2958](https://github.com/ccusage/ccusage/pull/2958)). That check adds work when nothing repeats: on 40,000 small files totaling 603 MB, `claude daily` rose by 1.59 ms, from 172.94 to 174.53 ms.

Each row isolates one PR on a 32-vCPU Blacksmith AMD EPYC VM running Ubuntu 24.04.

| PR                                                    | Command and input                               |                Elapsed |              Peak RSS |
| ----------------------------------------------------- | ----------------------------------------------- | ---------------------: | --------------------: |
| [#2955](https://github.com/ccusage/ccusage/pull/2955) | `claude daily`, 11.10 GB (10,723 files)         |     519.13 → 486.59 ms |   453.03 → 376.50 MiB |
| [#2956](https://github.com/ccusage/ccusage/pull/2956) | `claude daily`, 11.10 GB with repeated blocks   |     485.51 → 459.98 ms |   376.62 → 261.25 MiB |
| [#2958](https://github.com/ccusage/ccusage/pull/2958) | `claude daily`, 11.10 GB with repeated blocks   |     462.97 → 433.02 ms |   259.50 → 257.00 MiB |
| [#2959](https://github.com/ccusage/ccusage/pull/2959) | `claude session`, 11.10 GB with repeated blocks |     552.37 → 451.81 ms |   448.83 → 279.38 MiB |
| [#2960](https://github.com/ccusage/ccusage/pull/2960) | `session`, 16.33 GB (four agents)               | 1,393.95 → 1,212.92 ms | 1,333.40 → 657.33 MiB |

### Less waiting and one fewer copy

On 40,000 small Claude files totaling 603 MB, waking a reader for every new file caused 40,186 voluntary context switches, roughly one per file. Waking a reader only when all readers are idle or the queue builds up dropped that to 1,909 switches and cut `claude daily` from **167.44 to 102.72 ms** on 32 vCPUs ([#2961](https://github.com/ccusage/ccusage/pull/2961)). On 8 vCPUs the gain was tiny, 74.16 to 72.14 ms.

In a combined report on 32 vCPUs, Claude could fill every core while Codex was still decompressing zstd rollouts, leaving both pools fighting for the same CPUs. On machines with 24 or more CPUs, Claude now leaves room for Codex at the start. That cut 16.33 GB four-agent `daily` from **1,065.01 to 976.74 ms** on 32 vCPUs, at a cost of roughly 50 MiB more peak memory, 629.90 to 679.97 MiB ([#2967](https://github.com/ccusage/ccusage/pull/2967)).

Three narrower changes helped specific workloads on the same 32-vCPU VM. Keeping small, clean compressed Codex forks in memory after probing their parent avoids decompressing the same zstd frame twice, cutting `codex daily` from 43.04 to 38.04 ms on 160 mixed forks ([#2963](https://github.com/ccusage/ccusage/pull/2963)). Raising OpenCode's SQLite reader cap from 6 to 12 cut `opencode daily` on the 291 MiB database from 42.2 to 30.8 ms ([#2970](https://github.com/ccusage/ccusage/pull/2970)). Moving already-built JSON rows instead of cloning them inside `json!` cut 16.33 GB four-agent `session` from 1,170 / 1,171 ms across two baseline builds to 1,140 ms ([#2974](https://github.com/ccusage/ccusage/pull/2974)).

### When a gateway gives every response the same message ID

Three more Claude accounting bugs landed before the release.

Copying a Claude sidechain replay into a second session could turn one $1.50 charge into $5. When the parent replaced the first replay during the scan, we lost the link to the copy in the second transcript. Tracing session and request links from the parents first counts that copy once ([#2965](https://github.com/ccusage/ccusage/pull/2965)).

The order of the lines could also make a charge disappear. In a two-session example with 105 paid tokens ($0.00085) in one session and 150 tokens ($0) without a request ID in another, ccusage reported 150 tokens and $0 in 8 of 120 line orders, because a parent absorbed a record that belonged to another request. With each parent line written three times it was 13. Now a parent claims every replay in its session at once and absorbs at most one record without a request ID in its own session ([#2969](https://github.com/ccusage/ccusage/pull/2969)).

The third bug hit gateways that give every Claude response the same message ID ([#1635](https://github.com/ccusage/ccusage/issues/1635)). We simulated 400 days of transcripts across two seeds where the true total was known beforehand.

| Simulated transcripts (400 days × 2 seeds) | Before | After [#2972](https://github.com/ccusage/ccusage/pull/2972) |
| ------------------------------------------ | -----: | ----------------------------------------------------------: |
| Normal API logs                            |  exact |                                                       exact |
| Request IDs missing                        |  exact |                                                       exact |
| One message ID for everything              | −38.8% |                                                       exact |
| One message ID, distinct request IDs       | −39.0% |                                                       exact |

That **39%** figure comes from a simulation and depends on how many subagent calls it generates. It is not an estimate for real users. What it exposed was real: behind those gateways, ccusage dropped genuine subagent calls.

`/btw` side questions replay the parent conversation in a sidechain, often with new request IDs ([#913](https://github.com/ccusage/ccusage/issues/913)), so ccusage matched copies by message ID and session alone. That holds only while one message ID belongs to one response. Once a gateway stamps one ID on every response, every subagent call in that session looks like a copy of a main-thread row and disappears. Matching row by row also meant missing lines could make totals depend on read order.

[The fix](https://github.com/ccusage/ccusage/pull/2972) tightens the rule. A message ID counts as reused when its parent rows have different request IDs, or different input or cache counts while a parent lacks a request ID. Parents with neither a request ID nor any tokens are ignored. For reused IDs, sharing a session is no longer enough. A sidechain row with a different request ID is a copy only if its input and cache counts also match, or its timestamp when it has no input counts. Linked copies are grouped before anything is counted: any group tied to a parent is dropped, and otherwise its fullest row counts once. A parent without a request ID now joins a request only through a replay with the same session, timestamp and counts.

Normal logs run at the same speed, while 131,072 synthetic rows reusing one ID without request IDs took 69.7 ms instead of 37.9 ms on 32 vCPUs because ccusage now compares and counts those subagent calls.

Four limits remain:

- If a gateway reuses message IDs and rewrites both the request ID and the input or cache counts in copies, those copies are charged again.
- Two separate calls with the same reused ID, session and identical input and cache counts are counted once, such as starting an agent twice with the same prompt.
- Reuse is detected from parent rows. If no parent rows with that ID remain, or only one response does, subagent calls can still be missed.
- Copies with different recorded costs for the same token counts can still give an order-dependent cost.

## The 20× speed-up we threw away {#the-20×-speed-up-i-threw-away}

Could we make `claude daily` ten times as fast? In a separate experiment on Linux, an earlier build took about 540 ms to scan the history. Our target was 54 ms. The figures here and in the statusline experiment below compare each change with its own starting point. We stripped out the JSON parser and the accounting and just read the files. That took **272 ms**. To reach 54 ms, we'd have to skip most of the reads.

We tried [saving completed days for five minutes](https://github.com/ccusage/ccusage/pull/2925). If an old file changed, a price changed, or a message might also appear in a live file, ccusage could fall back to a fresh scan. We made the cache opt-in.

On the 10,723 generated Claude files, the median fell from **542.36 ms without the cache to 26.02 ms on a hit**. The JSON matched in all twelve pairs. Even adding a new turn each time worked beautifully. Those were early prototype measurements, before two more checks for model aliases and future dates.

Then we tried it on a real history. One malformed record was enough to keep the cache from being written at all.

We tried reading just the suspect files again. That made repeated runs about 2.8 times as fast on that history. The first run took 14% longer. A [combined report with Codex](https://github.com/ccusage/ccusage/pull/2927) on Linux still had to do the Codex work, so 1,177 ms became 822 ms. The prototypes for both adapters together also added about 165 kB to the Mac binary.

We couldn’t reproduce the 20× speed-up on our own history. The smaller gain didn’t justify storing summaries of people’s activity on disk. **There is no new daily report cache in the build measured here.**

### Why the statusline is different

A statusline runs over and over while you work. A minute ago, we might already have worked out today's spend, the session cost and when the active block ends. We can reuse those answers. But if you've just switched models, you shouldn't see the previous model on screen. We used to cache the whole rendered string. [Now we cache the history](https://github.com/ccusage/ccusage/pull/2883) and render it with the current hook data.

When a new turn arrives, we [read the files once](https://github.com/ccusage/ccusage/pull/2853) for both today and the active block, widening the search if it could reach back further. On Unix we can also [skip unchanged files](https://github.com/ccusage/ccusage/pull/2915) that are safely outside both windows. A short-lived index keeps timestamps, salted digests and compact tags to spot possible duplicates. It contains no conversation text, raw paths or prices.

[Resumed sessions](https://github.com/ccusage/ccusage/pull/2920) and [billing windows that straddle midnight](https://github.com/ccusage/ccusage/pull/2922) make that trickier than checking each file's modification time. When we can't rule out an overlap, we go back and read the history.

In [18 paired runs](https://github.com/ccusage/ccusage/pull/2915) with one growing transcript and 10,723 unrelated historical files, a refresh within the five-minute interval went from 459 ms to 23 ms. The first scan still had to do all the work. In the one pair we measured it took 461 ms before and 491 ms after the change.

A statusline can often establish that last month's work is irrelevant. A report of every day you've ever used Claude can't.

## One Codex report got 399 times faster. Another got slower

We gave ccusage a particularly awkward job. We forked a conversation, forked the fork and kept going until we had a chain of 512 linked conversations. Each one had a copy of the same 32 usage events without explicit record IDs. To work out what to charge, ccusage has to trace the copies back through their parents.

It used to walk that chain from scratch for every conversation, searching a growing list for cycles at every step. [Remembering the answer for each ancestor and usage signature](https://github.com/ccusage/ccusage/pull/2909) cut that from 3,522 ms to 8.83 ms. That's where the **399×** comes from. With distinct timestamps on the copies, the gain disappeared. The median rose from 8.16 to 8.62 ms. On the ordinary large fixture it rose from 934 to 942 ms. All three comparisons isolate that one PR.

The improvement on the large Codex reports at the top of this post came from a week's worth of changes. Among them, we [reuse information collected while looking for parent threads](https://github.com/ccusage/ccusage/pull/2774) and [build batches for pricing in parallel](https://github.com/ccusage/ccusage/pull/2881). For a given set of rows, one worker adds up an entire reporting period in the same order as the serial calculation.

For a smaller control, we generated 64 uncompressed JSONL files with 256 turns each, no forks and 12 KiB of repetitive tool output per turn. We traced the reads separately. Both versions read all 213,814,149 bytes and returned the same 171,040,372 tokens and price. With 24 runs per build, the median for `codex daily` rose from **8.52 ms to 9.82 ms**. The identical copy took 9.71 ms. Peak memory went from 14 MiB to 19.75 MiB. With `--single-thread` the times were much closer, 45.13 and 45.78 ms.

::: details Check the 192 runs on the smaller Codex history

You can [download the 192 measurements](/blog/codex-runs.csv) for this smaller test and <a href="/blog/codex-input.py" download>generate the same files</a>. We ran both Nix builds, the copy and the published Linux v20.1.4 binary, which took 8.49 ms. For each thread setting we ran two warm-ups per build, then all 24 orders of those four executables in a shuffled sequence. A small C launcher measured elapsed time, CPU time and peak memory with `posix_spawn` and `wait4`. All 192 outputs had the same SHA-256 digest.

:::

The big benchmark alone would have missed that regression. If we'd picked just the chain of 512 forks, we'd have had a wonderful headline and a very misleading post.

## How much of a log line do we need to keep?

The [Copilot reader](https://github.com/ccusage/ccusage/pull/2868) kept every decoded OpenTelemetry record until the end of the file. Most of what it held on to was useful for a few microseconds. Now we extract the call and any information that might tell us which session or model it belongs to, then let the rest go. A span that doesn't itself represent a billable call can still supply that information for another span.

On one generated file with 96,000 records, that took peak memory from 276 MiB to 57 MiB. These are measurements from the individual PR. The same principle helped with full JSON documents in other readers, where each reader can have both the file and its decoded messages in memory. On many-core machines, [starting fewer readers](https://github.com/ccusage/ccusage/pull/2937) sometimes made the whole job finish sooner.

In the first comparison (`c20dc43dd` against v20.1.4), the largest percentage drop in elapsed time was for `opencode daily`, which took 64% less time before [raising the reader cap](#less-waiting-and-one-fewer-copy) cut it further. For its [SQLite database](https://github.com/ccusage/ccusage/pull/2774), readers can reuse prepared statements, work through bounded ranges of rows and hand them back in order. The [buffer reuse work](https://github.com/ccusage/ccusage/pull/2940) for older OpenCode installations applies to individual JSON files. It can't explain the SQLite result.

## How to repeat the Linux run

We ran this on a Blacksmith x86-64 VM with 32 AMD EPYC vCPUs, about 124 GiB of RAM visible to the guest, Ubuntu 24.04.4 LTS, Linux 6.6.141 and Python 3.12.3. We built the static, profile-guided binaries for [v20.1.4](https://github.com/ccusage/ccusage/commit/39959630d9cf960e2fe421be378d3c25aa000fe8) and [`c20dc43dd`](https://github.com/ccusage/ccusage/commit/c20dc43dda1d7c5960bf136436c526b95ebba35b) with the same Nix target. Each used its own embedded prices. Both had telemetry compiled in and disabled at runtime.

The executable grew from 7,471,784 to 8,586,120 bytes. Compressed with `gzip -9n`, it went from 3,722,128 to 4,265,642 bytes. That's an extra 544 kB to download if you compress just the binary that way.

The [fixture generator](https://github.com/ccusage/ccusage/blob/c20dc43dda1d7c5960bf136436c526b95ebba35b/justfile#L66-L78) produced 10,723 Claude files (11.10 GB), 7,312 Codex files (4.82 GB on disk, about 15.3 GB before compression), 706 Grok files (99 MB) and an OpenCode database (305 MB). The unqualified `daily` command reads all four sources. Each of the other commands reads a single source.

::: details 1. Reproduce the chart for all ten commands

To run the chart comparison on Linux with Nix flakes, Git and Python 3.11 or later, save <a href="/blog/compare-reports.py" download>the runner</a> as `compare-reports.py` in an empty working directory. Allow room for the builds and tens of gigabytes of generated data. The runner executes a second copy of the CLI from a temporary directory. If your system blocks that, set `TMPDIR` to an executable filesystem first.

```sh
git clone https://github.com/ccusage/ccusage.git repo &&
  git -C repo checkout --detach c20dc43dda1d7c5960bf136436c526b95ebba35b &&
  nix build --out-link release 'github:ccusage/ccusage/39959630d9cf960e2fe421be378d3c25aa000fe8#ccusage-static-telemetry' &&
  nix build --out-link current './repo#ccusage-static-telemetry' &&
  fixtures="$PWD/fixtures" &&
  (cd repo && nix develop --command just generate-benchmark-fixtures "$fixtures") &&
  python3 -I compare-reports.py "$fixtures" "$PWD/release/bin/ccusage" "$PWD/current/bin/ccusage" > local.csv
```

Every run starts a fresh process, directly, with `--offline --json`, UTC and an isolated home directory. Each build gets two warm-ups per command. We run all six possible orders of the three executables twice. Timing starts immediately before launching the CLI and ends when it exits. CPU time adds up work across threads. Peak memory is the maximum resident set size for that process. The bars show medians of 12 runs, with a common scale starting at zero for each metric.

We caught a mistake in the first version of our runner. OpenCode had exactly the same peak memory reading every time. The Python process had just parsed a much larger report and its own memory use was showing up in the child's high-water mark. The published runner reads the JSON in a separate process, checks the measurement floor with `true` and rejects a comparison if the output bytes differ. We reran the entire set.

:::

::: details 2. Run the same commands after the Claude fix

To repeat it, start in the directory where you [ran the original comparison](#how-to-repeat-the-linux-run). Leave `repo` at `c20dc43dd`. The first run already created `fixtures` and `release`. Build the corrected version separately so you can compare both sets of results.

```sh
nix build --out-link corrected 'github:ccusage/ccusage/9ab770a328c905ee45a2c14197eaebc530b53e4e#ccusage-static-telemetry' &&
  python3 -I compare-reports.py "$PWD/fixtures" "$PWD/release/bin/ccusage" "$PWD/corrected/bin/ccusage" > corrected.csv
```

:::

::: details 3. Run the same commands on the final pre-release build

From the same directory, build `43aa69ad3` and run the same script against the `release` binary and `fixtures`.

```sh
nix build --out-link final 'github:ccusage/ccusage/43aa69ad32d636eeb7271b9a23b346b029193803#ccusage-static-telemetry' &&
  python3 -I compare-reports.py "$PWD/fixtures" "$PWD/release/bin/ccusage" "$PWD/final/bin/ccusage" > final.csv
```

:::

::: details Optional control for the smaller Codex history

For the smaller Codex run, download <a href="/blog/codex-input.py" download>the generator</a> and <a href="/blog/compare-codex.py" download>the timing script</a> into the same directory. The script compiles the small C launcher with `cc`. These commands fetch the published Linux x64 package once and generate another 214 MB of data. Neither step is timed. The commands stop before extraction if the downloaded archive has the wrong checksum.

```sh
python3 -I codex-input.py codex-control &&
  curl -fLo linux.tgz https://registry.npmjs.org/@ccusage/ccusage-linux-x64/-/ccusage-linux-x64-20.1.4.tgz &&
  echo 'f6aa7217f847b0c3649f6d472ce10cb021ef4d5f28beb78aeeca25000cb31c96  linux.tgz' | sha256sum -c - &&
  tar -xzf linux.tgz package/bin/ccusage &&
  python3 -I compare-codex.py codex-control package/bin/ccusage release/bin/ccusage current/bin/ccusage > codex-local.csv
```

The script checks the total before accepting a timing. Cached input and reasoning output are already in that count. Adding them again would inflate the total.

For each thread setting, we took all 24 permutations of `npm`, `release`, `current` and `copy` in that order and shuffled them with Python 3.12's `random.Random(1227)`. We ran the orders for rounds 22 and 23 once as warm-ups before measuring rounds 0 to 23. You can check the order in the `round` and `position` columns of [the Codex CSV](/blog/codex-runs.csv).

:::

### What happened on a second machine

We repeated both Linux benchmarks on another 32-vCPU VM. The combined `daily` report fell from 1,331 to 1,103 ms, a 17% saving. The smaller Codex report went the other way again, from 8.60 to 9.57 ms. All 552 reports matched the corresponding output from the first machine byte for byte. We kept the [second set of ten reports](/blog/report-repeat.csv) and the [small Codex run](/blog/codex-repeat.csv) separate so you can see how much the timings moved.

### Notes on the Mac runs

Both Macs ran macOS 27.2.1 on mains power. We used the published arm64 executable for v20.1.4 and [the arm64 CI build](https://github.com/ccusage/ccusage/actions/runs/52049498307/job/160937037098) for `c20dc43dd` (and [the `9ab770a32` arm64 build](https://github.com/ccusage/ccusage/actions/runs/52075618126) after the first Claude fix). They both print `20.1.4`, so we kept the build identifiers. The release includes telemetry, which we disabled. The CI build omits it.

We alternated which build went first, with two warm-ups and 12 measured pairs per machine. Each run started a fresh process in UTC and used the same offline command and local files on that Mac. The M5 Max reported nominal thermal conditions during the comparison. The Mac figures are ratios only. The public downloads contain only measurements on generated Linux data.

If you see a different result, we'd love to know which command you ran, how many files you have and roughly how big they are. That's enough to start [an issue](https://github.com/ccusage/ccusage/issues). Please keep the transcripts private.
