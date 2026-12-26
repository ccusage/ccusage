///|
struct Summary {
  median : Double
  min : Double
  max : Double
}

///|
#derive(Eq, Debug)
enum Verdict {
  Regression
  Improvement
  Unchanged
}

///|
struct Metric {
  summary : Summary
  verdict : Verdict
}

///|
struct Comparison {
  wall : Metric
  cpu : Metric
  rss : Metric
  instructions : Summary?
}

///|
struct VariantSummary {
  wall : Summary
  cpu : Summary
  rss : Summary
}

///|
struct Overall {
  regression : Bool
  text : String
}

///|
extern "js" fn fixed(value : Double, places : Int32) -> String =
  #| (value, places) => value.toFixed(places)

///|
fn summarize(values : Array[Double]) -> Summary raise {
  guard values.length() > 0 else { fail("Cannot summarize zero measurements") }
  let sorted = values.copy()
  sorted.sort()
  let n = sorted.length()
  let median = if n % 2 == 1 {
    sorted[n / 2]
  } else {
    (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
  }
  { median, min: sorted[0], max: sorted[n - 1], }
}

///|
fn classify_ratios(ratios : Array[Double], threshold : Double) -> Metric raise {
  let summary = summarize(ratios)
  let required = ratios.length() - ratios.length() / 5
  let above = ratios.iter().filter(x => x > 1.0).count()
  let below = ratios.iter().filter(x => x < 1.0).count()
  let verdict = match summary.median {
    median if median > 1.0 + threshold && above >= required => Regression
    median if median < 1.0 - threshold && below >= required => Improvement
    _ => Unchanged
  }
  { summary, verdict, }
}

///|
fn compare_samples(
  samples : Array[Array[Sample]],
  reference : Int32,
  variant : Int32,
  threshold : Double,
  wall_threshold : Double,
) -> Comparison raise {
  guard reference < samples.length() && variant < samples.length() else {
    fail("Comparison variant index is out of range")
  }
  let base_samples = samples[reference]
  let head_samples = samples[variant]
  guard base_samples.length() > 0 &&
    base_samples.length() == head_samples.length() else {
    fail("Comparison requires matching, non-empty sample rounds")
  }
  let wall : Array[Double] = []
  let cpu : Array[Double] = []
  let rss : Array[Double] = []
  let instructions : Array[Double] = []
  let mut has_instructions = true
  for index in 0..<base_samples.length() {
    let base = base_samples[index]
    let head = head_samples[index]
    for sample in [base, head] {
      guard sample.wall > 0.0 && sample.cpu > 0.0 && sample.rss > 0.0 else {
        fail("Comparison measurements must be positive")
      }
    }
    wall.push(head.wall / base.wall)
    cpu.push(head.cpu / base.cpu)
    rss.push(head.rss / base.rss)
    match (base.instructions, head.instructions) {
      (Some(a), Some(b)) if a > 0.0 => instructions.push(b / a)
      _ => has_instructions = false
    }
  }
  {
    wall: classify_ratios(wall, wall_threshold),
    cpu: classify_ratios(cpu, threshold),
    rss: classify_ratios(rss, threshold),
    instructions: if has_instructions {
      Some(summarize(instructions))
    } else {
      None
    },
  }
}

///|
fn variant_summary(
  samples : Array[Array[Sample]],
  variant : Int32,
) -> VariantSummary raise {
  guard variant < samples.length() && samples[variant].length() > 0 else {
    fail("Cannot summarize zero measurements")
  }
  let wall : Array[Double] = []
  let cpu : Array[Double] = []
  let rss : Array[Double] = []
  for sample in samples[variant] {
    wall.push(sample.wall)
    cpu.push(sample.cpu)
    rss.push(sample.rss)
  }
  { wall: summarize(wall), cpu: summarize(cpu), rss: summarize(rss), }
}

///|
fn format_duration(milliseconds : Double) -> String {
  if milliseconds >= 1000.0 {
    fixed(milliseconds / 1000.0, 2) + "s"
  } else {
    fixed(milliseconds, 0) + "ms"
  }
}

///|
fn format_ratio(value : Double) -> String {
  fixed(value, 2)
}

///|
fn format_size(bytes : Int64) -> String {
  fixed(bytes.to_double() / 1024.0, 2) + " KiB"
}

///|
fn format_data_size(bytes : Int64) -> String {
  if bytes >= 1073741824L {
    fixed(bytes.to_double() / 1073741824.0, 2) + " GiB"
  } else {
    fixed(bytes.to_double() / 1048576.0, 2) + " MiB"
  }
}

///|
fn format_memory_size(bytes : Double) -> String {
  if bytes >= 1073741824.0 {
    fixed(bytes / 1073741824.0, 2) + " GiB"
  } else if bytes >= 1048576.0 {
    fixed(bytes / 1048576.0, 0) + " MiB"
  } else {
    fixed(bytes / 1024.0, 0) + " KiB"
  }
}

///|
fn format_spread(summary : Summary, duration : Bool) -> String {
  let formatter = if duration { format_duration } else { format_ratio }
  formatter(summary.median) +
  " (" +
  formatter(summary.min) +
  "–" +
  formatter(summary.max) +
  ")"
}

///|
fn escaped_cell(value : String) -> String {
  value.replace(old="|", new="\\|").replace(old="\n", new="<br>")
}

///|
fn table(headers : Array[String], rows : Array[Array[String]]) -> String {
  let header_cells = headers.map(escaped_cell).join(" | ")
  let separators = headers.map(fn(_) { "---" }).join(" | ")
  let lines = ["| " + header_cells + " |", "| " + separators + " |"]
  for row in rows {
    lines.push("| " + row.map(escaped_cell).join(" | ") + " |")
  }
  lines.join("\n")
}

///|
fn comparison_labels(comparison : Comparison) -> Array[String] {
  let labels : Array[String] = []
  match comparison.wall.verdict {
    Regression => labels.push("slower")
    Improvement => labels.push("faster")
    Unchanged => ()
  }
  match comparison.cpu.verdict {
    Regression => labels.push("more CPU")
    Improvement => labels.push("less CPU")
    Unchanged => ()
  }
  match comparison.rss.verdict {
    Regression => labels.push("more memory")
    Improvement => labels.push("less memory")
    Unchanged => ()
  }
  labels
}

///|
fn comparison_verdict(comparison : Comparison) -> String {
  let labels = comparison_labels(comparison)
  if labels.length() == 0 {
    return "unchanged"
  }
  (if metric_regressed(comparison) { "⚠️ " } else { "✅ " }) +
  labels.join(", ")
}

///|
fn metric_regressed(comparison : Comparison) -> Bool {
  comparison.wall.verdict == Regression ||
  comparison.cpu.verdict == Regression ||
  comparison.rss.verdict == Regression
}

///|
fn metric_improved(comparison : Comparison) -> Bool {
  comparison.wall.verdict == Improvement ||
  comparison.cpu.verdict == Improvement ||
  comparison.rss.verdict == Improvement
}

///|
fn percent(ratio : Double) -> Int32 {
  (ratio * 100.0 + 0.5).to_int()
}

///|
fn result_name(result : Measurement) -> String {
  if result.label == "" {
    return "`" + result.command + "`"
  }
  "`" + result.command + "` on " + result.label
}

///|
fn result_description(result : Measurement, comparison : Comparison) -> String {
  result_name(result) + " (" + comparison_labels(comparison).join(", ") + ")"
}

///|
fn overall_verdict(
  opts : Options,
  results : Array[Measurement],
  targeted : Array[Measurement],
) -> Overall raise {
  let all : Array[Measurement] = []
  for result in results {
    all.push(result)
  }
  for result in targeted {
    all.push(result)
  }
  let regressions : Array[String] = []
  let improvements : Array[String] = []
  for result in all {
    let comparison = compare_samples(
      result.samples,
      0,
      1,
      opts.threshold,
      opts.wall_threshold,
    )
    if metric_regressed(comparison) {
      regressions.push(result_description(result, comparison))
    }
    if metric_improved(comparison) {
      improvements.push(result_description(result, comparison))
    }
  }
  let wall = percent(opts.wall_threshold)
  let cpu = percent(opts.threshold)
  if regressions.length() > 0 {
    return {
      regression: true,
      text: "**Verdict: ⚠️ possible regression** in " +
      regressions.join(", ") +
      "; wall time above +" +
      wall.to_string() +
      "% or CPU time or peak RSS above +" +
      cpu.to_string() +
      "%, consistent across rounds.",
    }
  }
  if improvements.length() > 0 {
    return {
      regression: false,
      text: "**Verdict: ✅ improved** in " +
      improvements.join(", ") +
      "; nothing regressed beyond the thresholds.",
    }
  }
  {
    regression: false,
    text: "**Verdict: no significant change** (no command moved consistently beyond ±" +
    wall.to_string() +
    "% wall time or ±" +
    cpu.to_string() +
    "% CPU time and peak RSS).",
  }
}

///|
fn fixture_line(context : Context) -> String {
  let text = "Fixture: generated Claude logs (" +
    format_data_size(context.claude.bytes) +
    " on disk, " +
    context.claude.files.to_string() +
    " files)"
  let grok = match context.grok {
    Some(stats) =>
      ", and Grok logs (" +
      format_data_size(stats.bytes) +
      " on disk, " +
      stats.files.to_string() +
      " files)"
    None => ""
  }
  text +
  (if context.grok is Some(_) { ", Codex logs (" } else { " and Codex logs (" }) +
  format_data_size(context.codex.bytes) +
  " on disk, " +
  context.codex.files.to_string() +
  " files, mostly zstd-compressed)" +
  grok +
  " shaped like current real logs; every value is synthetic."
}

///|
fn method_line(opts : Options) -> String {
  "Base and PR are built from source the same way on this runner and run `--offline --json` in " +
  opts.runs.to_string() +
  " interleaved rounds after " +
  opts.warmup.to_string() +
  " warmup rounds; each round runs both binaries once in alternating order. Wall time, CPU time, and peak RSS come from the shell's `time` and GNU `time` around each run; instruction counts come from one extra hyperfine pass. Cells show median (min–max). Ratios are PR/base per round, so below 1.00 is better. A command is flagged when the median CPU-time or peak-RSS ratio moves past " +
  percent(opts.threshold).to_string() +
  "% and at least four in five rounds agree; the same holds when the median wall-time ratio moves past " +
  percent(opts.wall_threshold).to_string() +
  "%."
}

///|
fn shape_lines(shapes : Array[Shape]) -> Array[String] {
  let lines : Array[String] = []
  for shape in shapes {
    match shape.stats {
      Some(stats) =>
        lines.push(
          "- **" +
          shape.label +
          "** (" +
          format_data_size(stats.bytes) +
          " on disk, " +
          stats.files.to_string() +
          " files): " +
          shape.description +
          ".",
        )
      None =>
        lines.push(
          "- **" +
          shape.label +
          "**: the fixture above. Each file's mtime is its last record, so `--since` the day of the median mtime skips about half of the Claude files and `--since` the 95th-percentile day skips nearly all of them by mtime alone, and one Codex rollout in eight is a fork of the one before it.",
        )
    }
  }
  lines
}

///|
fn result_row(
  result : Measurement,
  threshold : Double,
  wall_threshold : Double,
  include_fixture : Bool,
  include_instructions : Bool,
) -> Array[String] raise {
  let row : Array[String] = []
  if include_fixture {
    row.push(result.label)
  }
  row.push("`" + result.command + "`")
  let base = variant_summary(result.samples, 0)
  let head = variant_summary(result.samples, 1)
  let comparison = compare_samples(
    result.samples,
    0,
    1,
    threshold,
    wall_threshold,
  )
  row.push(format_duration(base.cpu.median))
  row.push(format_duration(head.cpu.median))
  row.push(format_spread(comparison.cpu.summary, false))
  row.push(format_spread(base.wall, true))
  row.push(format_spread(head.wall, true))
  row.push(format_spread(comparison.wall.summary, false))
  row.push(format_memory_size(base.rss.median))
  row.push(format_memory_size(head.rss.median))
  row.push(format_spread(comparison.rss.summary, false))
  if include_instructions {
    row.push(
      match comparison.instructions {
        Some(count) => format_ratio(count.median)
        None => "-"
      },
    )
  }
  row.push(comparison_verdict(comparison))
  row
}

///|
fn has_instruction_comparison(result : Measurement) -> Bool {
  if result.samples.length() < 2 {
    return false
  }
  let base = result.samples[0]
  let head = result.samples[result.samples.length() - 1]
  if base.length() == 0 || base.length() != head.length() {
    return false
  }
  for index in 0..<base.length() {
    if base[index].instructions is None || head[index].instructions is None {
      return false
    }
  }
  true
}

///|
fn comparison_table(
  results : Array[Measurement],
  threshold : Double,
  wall_threshold : Double,
  fixture : Bool,
) -> String raise {
  let mut instructions = true
  for result in results {
    if !has_instruction_comparison(result) {
      instructions = false
    }
  }
  let rows : Array[Array[String]] = []
  for result in results {
    rows.push(
      result_row(
        result,
        threshold,
        wall_threshold,
        fixture && result.label != "",
        instructions,
      ),
    )
  }
  let headers : Array[String] = []
  if fixture {
    headers.push("Fixture")
  }
  for
    header in [
      "Command", "CPU base", "CPU PR", "CPU ratio", "Wall base", "Wall PR", "Wall ratio",
      "RSS base", "RSS PR", "RSS ratio",
    ] {
    headers.push(header)
  }
  if instructions {
    headers.push("Instructions ratio")
  }
  headers.push("Verdict")
  table(headers, rows)
}

///|
fn regression_warning(
  opts : Options,
  results : Array[Measurement],
  targeted : Array[Measurement],
) -> String raise {
  let overall = overall_verdict(opts, results, targeted)
  if overall.regression {
    overall.text.replace(old="*", new="")
  } else {
    ""
  }
}

///|
fn history_table(
  result : Measurement,
  variants : Array[Variant],
  opts : Options,
) -> String raise {
  let comparisons : Array[Comparison] = []
  let mut counters = variants.length() > 1
  for index in 1..<variants.length() {
    let pair = compare_samples(
      result.samples,
      index - 1,
      index,
      opts.threshold,
      opts.wall_threshold,
    )
    if pair.instructions is None {
      counters = false
    }
    comparisons.push(pair)
  }
  let headers : Array[String] = [
    "Ref", "Commit", "CPU", "Wall", "Peak RSS", "Wall vs prev", "CPU vs prev", "RSS vs prev",
  ]
  if counters {
    headers.push("Instructions vs prev")
  }
  headers.push("Verdict")
  let rows : Array[Array[String]] = []
  for index in 0..<variants.length() {
    let variant = variants[index]
    let summary = variant_summary(result.samples, index)
    let row : Array[String] = [
      variant.label,
      if variant.commit == "" {
        "-"
      } else {
        "`" + format_sha(variant.commit) + "`"
      },
      format_spread(summary.cpu, true),
      format_spread(summary.wall, true),
      format_memory_size(summary.rss.median),
    ]
    if index == 0 {
      while row.length() < headers.length() {
        row.push("-")
      }
    } else {
      let pair = comparisons[index - 1]
      row.push(format_spread(pair.wall.summary, false))
      row.push(format_spread(pair.cpu.summary, false))
      row.push(format_spread(pair.rss.summary, false))
      if counters {
        row.push(
          match pair.instructions {
            Some(count) => format_ratio(count.median)
            None => "-"
          },
        )
      }
      row.push(comparison_verdict(pair))
    }
    rows.push(row)
  }
  "### `" + result.command + " --offline --json`\n\n" + table(headers, rows)
}

///|
fn render_report(
  opts : Options,
  context : Context,
  results : Array[Measurement],
  targeted : Array[Measurement],
) -> String raise {
  let overall = overall_verdict(opts, results, targeted)
  let out : Array[String] = []
  if opt(opts, "head-sha") != "" {
    out.push("<!-- ccusage-perf-comment:" + opt(opts, "head-sha") + " -->")
  }
  out.push("## ccusage performance comparison")
  out.push("")
  if opt(opts, "head-sha") != "" {
    let pr = "PR: `" +
      format_sha(opt(opts, "head-sha")) +
      "`" +
      (if opt(opts, "base-sha") != "" {
        " merged onto Base: `" + format_sha(opt(opts, "base-sha")) + "`"
      } else {
        ""
      })
    out.push(pr)
    out.push("")
  }
  out.push(overall.text)
  out.push("")
  out.push(fixture_line(context))
  out.push("")
  out.push(method_line(opts))
  out.push("")
  out.push(
    comparison_table(results, opts.threshold, opts.wall_threshold, false),
  )
  out.push("")
  let shapes : Array[Measurement] = []
  let forks : Array[Measurement] = []
  for item in targeted {
    if item.fork {
      forks.push(item)
    } else {
      shapes.push(item)
    }
  }
  if shapes.length() > 0 {
    out.push("### Targeted shapes")
    out.push("")
    out.push(
      "Commands and fixtures that reach code paths the table above does not:",
    )
    out.push("")
    for line in shape_lines(context.shapes) {
      out.push(line)
    }
    out.push("")
    out.push(
      comparison_table(shapes, opts.threshold, opts.wall_threshold, true),
    )
    out.push("")
  }
  if forks.length() > 0 {
    out.push("<details>")
    out.push("<summary>OpenCode fork lookups on 60,000 messages</summary>")
    out.push("")
    out.push(
      "Each fork copies one message. `before` finds the preceding parent message without a sequence index. `indexed` adds an index on (session_id, seq). `through` names the last copy directly without that index.",
    )
    out.push(
      "Before timing, each build must count 16 tokens per unique message and return the same report for all variants at a given fork count.",
    )
    out.push("")
    out.push(comparison_table(forks, opts.threshold, opts.wall_threshold, true))
    out.push("")
    out.push("</details>")
    out.push("")
  }
  out.push("### Binary size")
  out.push("")
  let rows : Array[Array[String]] = []
  rows.push([
    "release binary",
    match context.base_size {
      Some(bytes) => format_size(bytes)
      None => "-"
    },
    match context.head_size {
      Some(bytes) => format_size(bytes)
      None => "-"
    },
    size_delta(context.base_size, context.head_size),
  ])
  out.push(table(["Artifact", "Base", "PR", "Delta"], rows))
  out.push("")
  out.join("\n")
}

///|
fn format_sha(sha : String) -> String {
  if sha.length() <= 12 {
    sha
  } else {
    sha.unsafe_substring(start=0, end=12)
  }
}

///|
fn size_delta(base : Int64?, head : Int64?) -> String {
  match (base, head) {
    (Some(a), Some(b)) => {
      let delta = b - a
      (if delta >= 0L { "+" } else { "" }) + format_size(delta.abs())
    }
    _ => "-"
  }
}
