---
title: 'What’s new in ccusage 20.1.6'
description: 'We timed all 20 agents, sped up reports for Antigravity, Codex and dsh, and used Verus to check when we can read SQLite without locks.'
date: 2026-12-29
---

<script setup>
import ReportComparison from './ReportComparison.vue'
</script>

# What’s new in ccusage 20.1.6

_29 December 2026 · ryoppippi_

Our [last benchmarks](/blog/after-20-1-4) missed the slowest agent on our own Mac. We tested Claude, Codex, Grok and OpenCode. When we timed all 20 agents, Antigravity stood out. We had about 1,800 conversation databases, and we were opening them one at a time.

We [added Antigravity and dsh to our pull request benchmarks](https://github.com/ccusage/ccusage/pull/2981) and looked at where each report spent its time. For Codex, even the order in which we opened files mattered.

## How long does a report take?

We ran 47 commands on generated histories. We started with 19 reports for Claude, Codex, Grok, OpenCode, Antigravity and dsh. Those six sets of logs total **18.2 GB** before SQLite creates its sidecar files. Claude accounts for 11.1 GB and Codex for 4.8 GB. We included 600 Antigravity databases and 3,000 dsh session files for this comparison, so the combined reports cover more data than they did in the previous post.

We also measured `daily` and `session` for each of the other 14 agents. Choose **14 other agents** to see those 28 reports. We generated their histories separately, so they don’t contribute to the combined figures.

Compared with 20.1.5, the median elapsed time fell for all 47 commands on eight vCPUs and for 43 on 32 vCPUs.

The combined `daily` report went from **1.98 to 1.84 seconds** on eight vCPUs and from 1.10 to 1.04 seconds on 32. It finished sooner in all 12 pairs at each CPU count.

The improvement was larger in percentage terms when we filtered by date. We ran `daily --since 20260928` against the same histories. On 32 vCPUs, elapsed time went from **390 to 285 ms** and peak memory from 299 to 261 MiB. On eight vCPUs, elapsed time fell from 604 to 501 ms and peak memory went from 215 to 157 MiB.

On 32 vCPUs, `dsh daily` went from 195.5 to 74.9 ms and peak memory fell from 148.5 to 103.7 MiB. With `antigravity daily` we traded memory and CPU time for a shorter wait. Elapsed time went from 96.5 to 31.8 ms, CPU time from 96.1 to 131.4 ms and peak memory from 14.8 to 24.2 MiB.

The `blocks` report went from **684 to 598 ms** on eight vCPUs and from 529 to 516 ms on 32.

The four slower reports on 32 vCPUs were `claude daily`, `claude weekly`, `claude monthly` and `opencode session`. The Claude reports took 0.5% to 1.1% longer. For `opencode session`, the difference was about as large as the variation we saw between identical executables. The median went from 27.8 to 28.4 ms, and a copy of the new build took 29.0 ms. The new build finished sooner than 20.1.5 in six of the 12 pairs.

We repeated those four comparisons on a second 32-vCPU VM. We used a fresh build with updated prices and ran 36 rounds per command. The daily and weekly reports each took about 0.2% longer than on 20.1.5. The monthly and OpenCode session reports took slightly less time. We wouldn’t claim a consistent speed-up for any of the four.

For the other 14 agents, both reports finished sooner in every pair on both CPU counts. On 32 vCPUs, `gemini daily` went from 136 to 45 ms and `kimi session` from 149 to 55 ms. Peak memory for `gemini daily` went from 97.2 to 98.0 MiB.

<ReportComparison version="20.1.6" />

| Download the 12 rounds per build | 8 vCPUs                                                       | 32 vCPUs                                                       |
| -------------------------------- | ------------------------------------------------------------- | -------------------------------------------------------------- |
| Six agents and combined reports  | [19 reports (CSV)](/blog/report-runs-20-1-6-linux-8.csv)      | [19 reports (CSV)](/blog/report-runs-20-1-6-linux-32.csv)      |
| Other 14 agents                  | [28 reports (CSV)](/blog/report-runs-20-1-6-individual-8.csv) | [28 reports (CSV)](/blog/report-runs-20-1-6-individual-32.csv) |

[Reproduce the comparison](#repeating-the-comparison)

We used [offline pricing](/guide/cost-modes) and [JSON output](/guide/json-output). For each command, we got the same output byte for byte across all three executables and both CPU counts. We also [compared reports for all 20 agents](https://github.com/ccusage/ccusage/blob/3df2365296437015c36d575223df55b170475599/apps/ccusage/scripts/diff-refs) on a smaller set of generated logs. All 602 comparisons matched.

Each run started a new process. We warmed the file cache with two runs per binary and kept the next 12. We alternated the published 20.1.5 executable, our pre-release build and a byte-for-byte copy of the new build, using each of the six possible orders twice. The chart shows medians. Select a row to compare the two medians with the identical copy. We left the optional [Codex index](/guide/environment-variables#ccusage-index-dir) off.

## Opening 1,800 databases

Antigravity stores each conversation in its own SQLite database. Even a read-only connection can create two files next to a database in write-ahead logging (WAL) mode. SQLite sets up these `-wal` and `-shm` files under a process-wide lock. Starting more readers still left them waiting for each other.

We now [open up to eight Antigravity databases at once](https://github.com/ccusage/ccusage/pull/2980) and restore the original order before removing duplicates. On local Unix file systems with reliable timestamps, we can use SQLite’s `immutable=1` mode if the database uses WAL mode, its modification time is at least five seconds old and the WAL is absent or empty. That avoids both the lock and the [extra files](https://github.com/ccusage/ccusage/issues/2954).

After reading, we check the database and WAL again. If we cannot confirm that the read was stable, we discard it and open a normal connection.

Goose, Hermes, Kilo, OpenClaw and ZCode use the same reader. We use normal connections on Windows, for OpenCode, for recently modified databases and for non-empty WALs. SQLite can still create both files in those cases. You can see this if you run `ccusage` just after creating a database.

On a separate set of 1,800 generated databases (3.9 GB), `antigravity daily` went from **404 to 152 ms** with warm caches and from **1,184 to 544 ms** with cold caches. With a warm cache, CPU time grew from 402 to 707 ms and peak memory from 54 to 91 MiB. With a cold cache, peak memory went from 47 to 92 MiB.

These were medians of 12 warm runs and four cold runs on a 32-vCPU Linux VM, isolating the SQLite change. On the same VM, adding these databases to our original four agents made the combined report slightly slower after this change, from 1,111 to 1,137 ms. Codex was still the last agent to finish.

We went back to the memory figures. Each connection kept its own cache of database pages, even though we read the metadata once and closed the connection. We now [ask SQLite to keep about 64 KiB per Antigravity connection](https://github.com/ccusage/ccusage/pull/2989). SQLite can use more. We leave the database settings on disk alone.

On the 600 databases from the chart, this change brought peak memory down from **40.6 to 23.6 MiB** and elapsed time from 34.1 to 30.8 ms. Those are medians of 32 pairs on 32 vCPUs. We still use more memory than we did when we read one database at a time.

### What if a writer arrives halfway through?

Suppose we read the first page of a database, another process commits, and we read the last page. Can we end up counting a mixture of two versions? We [used Verus](https://github.com/ccusage/ccusage/pull/2982) to check the actual functions that decide when to try a read without locks and whether to accept its result. Verus checks a mathematical model of what the writer can do while we read. CI runs the proof with `nix build .#verify-rust`.

Another process can commit, copy pages back from the WAL or replace the database during a read. While the WAL holds data, we make no assumption about the contents of the main file. Under the assumptions below, Verus proves that if the reader accepts a result, all the pages it saw belong to one committed state.

The [assumptions](https://github.com/ccusage/ccusage/blob/3df2365296437015c36d575223df55b170475599/rust/adapters/common/README.md#idle-sqlite-databases-on-unix) matter. The database must remain in WAL mode, SQLite must follow its WAL rules and the file system must report changes reliably. In particular, the original combination of device, inode, size and timestamps must not disappear and then return during a read. A network drive that caches file attributes can break that assumption. A later commit can still be waiting in the WAL. The proof covers consistency during this read. It can’t tell us whether an agent recorded the correct token count.

## Skipping older logs

We [extended date filtering to 14 more agents](https://github.com/ccusage/ccusage/pull/2983). With `--since`, we can leave a log closed if its last change was more than a day before the requested start. This assumes file times reflect when records were written and allows a day for clocks to disagree. For SQLite we also check the WAL and journal, where recent changes may still be waiting. Windows can report an old modification time for a database that is still open, so we always read databases there.

An older copy can affect which entries we count. That determines what we can skip.

| We can skip                             | Agents                                                                      |
| --------------------------------------- | --------------------------------------------------------------------------- |
| An individual log                       | Amp, Cline, Droid, Gemini, Goose, OpenClaw (JSONL), OpenCode (legacy files) |
| A session or chat if all copies are old | dsh, Codebuff                                                               |
| A whole source if every log is old      | Antigravity, Grok, Hermes, Kilo, OpenClaw (SQLite), ZCode                   |

Copilot reconciles all its logs, so we still read them together. Claude, Codex, Kimi, Pi and Qwen already had date-based shortcuts. A damaged file we skip no longer produces a warning. The `Detected:` line may include an agent whose old logs contain no usage.

We compared the shortcuts with a full read across 300,000 generated histories in 15 different log formats. With 2% of files from the requested day, `dsh daily --since` fell from **173 to 11 ms**, Codebuff from 103 to 10 ms and Gemini from 78 to 5 ms on 32 vCPUs. Antigravity fell from 101 to 8 ms when every database was old. With recent activity it went from 99 to 104 ms.

## Looking up prices while reading

When we profiled dsh, reading the files took less time than removing duplicates, looking up prices and sorting. We were doing all three on a single thread. Now [the readers also price entries](https://github.com/ccusage/ccusage/pull/2984) for dsh, Gemini, Kimi, Codebuff and Qwen. Each reader reuses prices for the models it has seen. For dsh, we still remove entries inherited from a parent session before pricing.

Here is what that change alone did on generated logs on 32 vCPUs, using medians of 11 runs with identical output. The dsh fixture held 124,000 entries. Keeping priced entries in memory earlier increased peak usage for four of the five agents.

| Command          | Elapsed time |   Peak memory |
| ---------------- | -----------: | ------------: |
| `dsh daily`      |  194 → 80 ms | 115 → 125 MiB |
| `dsh session`    |  200 → 88 ms | 115 → 124 MiB |
| `kimi daily`     |  134 → 67 ms |   86 → 97 MiB |
| `gemini daily`   |   85 → 45 ms |  77 → 109 MiB |
| `codebuff daily` |  100 → 74 ms |  83 → 102 MiB |
| `qwen daily`     |   78 → 66 ms | 106 → 104 MiB |

### How much of a row do we need to sort?

In the first version we split dsh and Gemini rows into groups, sorted them in parallel and merged them. Each row already carried its model, prices and token counts. Moving all of that data through a sort buffer and then into a new list accounted for much of the extra memory.

We now [sort the timestamps and row positions together](https://github.com/ccusage/ccusage/pull/2990), then move each row into place. Rows with the same timestamp keep their original order unless the agent specifies another key. For example, Cline orders ties by session ID. If the times already run forwards, we skip the time sort. If they run backwards, we can reverse the list only when there are no ties.

With the Linux release build on 32 vCPUs, this step alone took peak memory for `dsh daily` from **155.5 to 104.0 MiB** across 32 pairs. It fell in every pair. Elapsed time went from 82.7 to 78.4 ms. For Gemini, 1,500 files with 80 messages each went from 139.5 to 97.7 MiB across 15 pairs. These runs used a different build from the table above.

We use the same approach for 18 agents. How much it helps depends on how the rows arrive. With 90,000 messages in random time order, `pi daily` took 70 ms, down from 96 ms. With 45,000 Codebuff messages spread over just three timestamps, we spent more time breaking ties. We saw a slowdown from 43.2 to 45.6 ms, and reproduced it on a second machine.

### How many times should we copy a message ID?

To keep the last copy of each Codebuff message, we walked backwards, copied every ID into a set, collected the surviving rows and reversed the list. We can [borrow the IDs](https://github.com/ccusage/ccusage/pull/2991) long enough to mark the rows we need. Then we drop the set and remove duplicates in place. Droid also keeps the last copy. Hermes, Kilo and ZCode keep the first.

On another run with the three timestamps, this step took `codebuff daily` from **44.3 to 38.4 ms** across 16 pairs on eight vCPUs. With 90,000 messages in random order on 32 vCPUs, we saw elapsed time fall from 76.3 to 52.8 ms and peak memory from 146 to 98.8 MiB. Both fell in all 32 pairs.

With Qwen, we had been turning seven fields into a JSON string to tell whether we’d already seen an entry in a live or archived chat. We can compare the fields directly. We still distinguish `Z` and `+00:00` in the original timestamp, even when they mean the same instant. On 96,000 messages, `qwen daily` went from **82.9 to 59.5 ms** and used 104.9 MiB at its peak, down from 118.2 MiB, across 26 pairs on 32 vCPUs.

Kimi has one more rule. If a later copy of a message gives us the output count that was missing from the first, we want its numbers in the first copy’s position. We tried sorting everything before removing duplicates. That was fast when every message was unique, but with 20 copies of each session, `kimi daily` went from 25 to 41 ms.

We now [give each message a position](https://github.com/ccusage/ccusage/pull/2993) while the files’ contents are still in memory. Then we can move each row into place and sort only the ones we keep. For 96,000 messages on 32 vCPUs, peak memory fell from **129.9 to 76.4 MiB** and elapsed time from **65.9 to 44.7 ms**. Both fell in all 28 pairs. A separate check on the same pull request used eight vCPUs and a build without profile data. Peak memory fell in all 20 pairs there too, from 96.1 to 76.8 MiB.

With 20 copies on eight vCPUs, our release build took 23.6 ms, down from 24.7 ms over 14 pairs. With 1,000 copies of a single session, the list of positions cost us about 1 MiB.

### Writing 96,000 sessions as JSON

A daily report can fit years of work into a few hundred rows. Ask for sessions instead and you may get a row for every conversation. We used to hold all those rows in memory, then build a second copy as JSON before writing the first byte.

We now [write each session as we go](https://github.com/ccusage/ccusage/pull/2995). We still need the rows to sort them and calculate totals. We can write each model’s figures directly, in the same key order as before. With `--no-cost`, we check one row’s model breakdowns at a time so a stored price can’t slip through to the terminal or a `jq` filter.

On eight vCPUs we ran `hermes session --json --offline` on 96,000 conversations. With this change, peak memory fell from **294.5 to 185.3 MiB** and elapsed time from **556 to 373 ms**. On the same number of Goose conversations we saw 263.3 to 183.6 MiB and 524 to 372 ms. These are medians of 14 pairs for each agent.

### How often do we need to look up a price?

One of our checks got slower. After we changed how we write session reports, `droid daily` took 24.5 ms on a second machine, up from 23.8 ms. The slowdown showed up in the three-row table too, even though it never writes session JSON.

We tried sorting the paths more quickly. That helped when we shuffled the names in isolation. In the CLI, the directory walker had already sorted most of them. Spreading the files over four roots made the new version slower in 39 of 42 pairs. We dropped it.

Instead, we looked at what happened after we read each file. With 12,000 sessions on the same model, we built the same list of possible prices 12,000 times. We now [remember up to 32 lookups per report](https://github.com/ccusage/ccusage/pull/2996). We keep the original model name as well as the one we display. A provider the user chose can have a different rate from one we inferred.

We still work out the cost for each session. For example, the same DeepSeek model could have one price in the morning and another a few hours later. If a file’s modification time is all we have, we use it for the report date and leave it out of the pricing decision.

On eight vCPUs, `droid daily` went from **23.3 to 18.4 ms**. It finished sooner in all 48 pairs. With eight combinations of models and providers, we saw 23.5 to 19.1 ms over 20 pairs. If we gave every file a different unknown model, we paid for lookups we couldn’t reuse. The median rose from 448 to 465 ms on one machine and from 463 to 466 ms on another.

## Why one Codex file can decide the running time

Suppose a report has 13,769 files to read. If a 1.65 GB session reaches a reader near the end, the other readers can finish their work and sit idle. A fork that needs the parent’s history might then make us read that file again.

We now [move large files forward in the queue](https://github.com/ccusage/ccusage/pull/2985) and keep a separate, bounded history for large parents. A parent may still need a second read if its history is too large or has been evicted. We also fixed a counting error when two copies of a parent disagreed about a request. The order in which readers finished could decide which copy a fork inherited. We now make that choice in the same order as a serial scan.

On that [generated history](https://github.com/ccusage/ccusage/pull/2985), `codex daily` went from **2.114 to 1.432 seconds** on 32 vCPUs, a 32% reduction over 11 runs. On our usual 7,312 files, it went from 805 to 778 ms. Keeping the larger history had a cost. On the 13,769 files with 18 vCPUs, `codex session` used 577 MiB at its peak, up from 506 MiB.

Even a report for a single day can need the first line of an older file to identify a fork’s parent. That can mean decoding an entire compressed frame. We [let each available reader take the next file](https://github.com/ccusage/ccusage/pull/2986). On the usual fixture, `codex daily --since 20260928` fell from **465 to 413 ms** on eight vCPUs. On 32 vCPUs it fell from 240 to 222 ms, but total CPU time rose from 4.91 to 5.34 seconds. Both comparisons used 15 paired runs.

File size only explained part of the cost. Codex can report token usage for one response and then send a running total that already includes it. We used to build a second event for that response and usually throw it away. We now [keep the details until we need them](https://github.com/ccusage/ccusage/pull/2987). If a compaction marker arrives late, we still have the original time, model and service tier.

We saved memory on both sets of files. On the 13,769-file history, peak memory for `codex daily` fell from **607 to 571 MiB** on 18 vCPUs using a PGO build, which we trained on generated logs. On our usual 7,312 files it fell from 364 to 358 MiB. These are medians of 11 and 13 rounds respectively.

We saw mixed results for elapsed time. On 18 vCPUs we saw 810 → 798 ms for the usual daily report. An independent check on the same pull request measured a 2.3% slowdown across 50 pairs, and our regular CI found no significant change. We wouldn’t count on a speed-up from this change alone.

## Finding five letters in 11 GB

Most of a Claude log is text we can skip. Before parsing a line, we look for an object called `usage`. We used to check each opening brace to see if the key just before it was `"usage"`. On our 10,723 generated logs, that meant checking more than **53 million braces**, many of them in tool output.

We [look for the quoted key first](https://github.com/ccusage/ccusage/pull/2988). When we see `"usage":{`, we can send the line straight to the parser. If neither the key nor an escape beginning with `\u00` is present, we can skip the line. Any of the five letters in `usage` can be written as a JSON escape, and they all start that way.

What if the first match is `"usage":null`? There might still be a real usage object later on the line. We keep the original check for cases like that, for whitespace around the colon and for escaped keys. We compared reports and warnings on 10,752 generated lines, including damaged records.

On eight vCPUs, this change alone took `claude daily` from **642.5 to 567.8 ms** over 13 pairs. On 32 vCPUs the same comparison went from 405 to 390 ms. We built both with Cargo in release mode, without the profile data used to build the binaries in the chart. The combined daily report on 32 vCPUs took 1,025 ms either way.

### Sorting Claude blocks

We came back to `claude blocks` because it took slightly longer on 32 vCPUs in an early comparison. We were already sorting references to the entries, so we didn’t have to move whole rows. But every comparison still had to follow two references to read the timestamps.

We [reused the timestamp sort](https://github.com/ccusage/ccusage/pull/2997) from the other agents. For entries that arrive out of order, we can put the timestamps next to each other in memory. If two messages have the same time, their order still matters. Swapping them could change which model appears first in a block or which reset time we report.

With the change on its own, the same 508 blocks took **513 ms, down from 539 ms**, on 32 vCPUs. Peak memory went from 448.7 to 450.1 MiB. On eight vCPUs the report took 596 ms, down from 622 ms. It finished sooner in all 16 pairs on 32 vCPUs and all 12 pairs on eight. We used the same method for the statusline and for `claude session --id`. In the single-session tests the difference was small.

An independent check on [the same pull request](https://github.com/ccusage/ccusage/pull/2997) also produced identical JSON for all 508 blocks. The improvement was smaller. The new build finished sooner in 18 of 24 pairs in one run and 28 of 40 in another. The median saving per pair ranged from 4.7 to 18.7 ms.

## What we saw on one Mac

We also tried several of the changes separately on our own logs. With the parallel SQLite reader, the median time for `antigravity daily` fell by about 79% over six runs per build. The logs changed during those runs, so we use the fixed inputs above for the direct comparison.

For dsh, we saw an 8% reduction, with the new build ahead in 13 of 15 pairs. Reading those dsh files accounted for most of the time.

Across all agents, the date filter cut CPU time by 29% for a report starting on the day we ran it. It finished sooner in five of eight pairs on a busy machine. That’s one reason the chart lets you look at CPU time separately from elapsed time.

## Repeating the comparison

We ran Python 3.12.3 on a Blacksmith AMD EPYC VM running Linux 6.6.141 with 32 vCPUs. For the smaller run we restricted the same VM to the first eight vCPUs. The old executable came from the [20.1.5 npm package](https://www.npmjs.com/package/@ccusage/ccusage-linux-x64/v/20.1.5). We built the source tree of [`3df236529`](https://github.com/ccusage/ccusage/commit/3df2365296437015c36d575223df55b170475599) with the Nix target we use for the Linux x64 release. Both executables report version 20.1.5 because we measured before updating the release number. Our pre-release build also predates [a pricing update](https://github.com/ccusage/ccusage/commit/0888ae2bf13c3f018e77c6c7230ab1af5d761472). We repeated all 47 commands at both CPU counts with the updated prices and got the same JSON.

The build runs an instrumented executable on generated logs and feeds the profile back to the compiler. The profile can vary between builds, so we used the same executable for both CPU counts. For the individual changes above we measured each against its own baseline. Some of the savings overlap.

::: details Run the 47 reports on Linux

Start in an empty, private directory on x86-64 Linux with Nix flakes, Git, curl, GNU time and Python 3.11 or later. The commands below require 32 available logical CPUs. Both scripts select the first CPUs allowed for your process and check the selection before timing. Save <a href="/blog/compare-reports.py" download>the runner</a> as `compare-reports.py`. Allow room for the build and for the extra histories the generator creates for CI.

```sh
set -eu
git clone https://github.com/ccusage/ccusage.git repo
git -C repo fetch origin refs/pull/2997/head
git -C repo checkout --detach 3df2365296437015c36d575223df55b170475599
test "$(git -C repo rev-parse 'HEAD^{tree}')" = '165d504d895dcebf662e538414fafee26b5fbd7e'
nix build --out-link current './repo#ccusage-static-telemetry'

curl -fsSLo old.tgz https://registry.npmjs.org/@ccusage/ccusage-linux-x64/-/ccusage-linux-x64-20.1.5.tgz
tar -xzf old.tgz package/bin/ccusage
echo 'f58ee1d6bdeb46ebaa281da16d08fe631ce8f8e70648736f218acd42dbae6889  package/bin/ccusage' | sha256sum -c -

fixtures="$PWD/fixtures"
(cd repo && nix develop --command just generate-benchmark-fixtures "$fixtures")
for n in 8 32; do
  python3 -I compare-reports.py --six-sources --cpus "$n" \
    "$fixtures" "$PWD/package/bin/ccusage" "$PWD/current/bin/ccusage" > "runs-$n.csv"
done
```

For the other 28 reports, save <a href="/blog/compare-extra.py" download>the additional fixture generator</a> next to `compare-reports.py`. It creates a separate set of temporary files and SQLite databases, then runs the same measurements for eight and 32 vCPUs. Use a new directory for the results. Replace `extra-runs` with `--verify` for one pass that checks the outputs and token totals without saving timings.

```sh
python3 -I compare-extra.py "$PWD/package/bin/ccusage" "$PWD/current/bin/ccusage" extra-runs
```

On a smaller machine, choose a count you have available. For example, replace `8 32` with `4` in the loop and add `--cpus 4` at the end of the second command.

We give each build its own temporary home for each command. We use UTC and disable telemetry. We redirect JSON to a temporary file and verify it outside the timed interval. CPU time adds user and system time across threads, so it can exceed elapsed time. Peak memory is the maximum resident set size of the command. We start each command through GNU time so that the smaller reports do not inherit Python’s peak memory. Elapsed and CPU time include that extra process.

:::
