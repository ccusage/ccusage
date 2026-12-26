///|
test "performance statistics use median and preserve range" {
  let even = summarize([9.0, 1.0, 2.0, 4.0])
  assert_eq(even.median, 3.0)
  assert_eq(even.min, 1.0)
  assert_eq(even.max, 9.0)
  let odd = summarize([9.0, 1.0, 2.0, 4.0, 7.0])
  assert_eq(odd.median, 4.0)
}

///|
test "performance verdict requires threshold and consensus" {
  assert_eq(classify_ratios([1.2, 1.2, 1.2, 1.2, 0.9], 0.1).verdict, Regression)
  assert_eq(
    classify_ratios([0.7, 0.7, 0.7, 0.7, 0.7], 0.1).verdict,
    Improvement,
  )
  assert_eq(
    classify_ratios([1.3, 1.3, 1.3, 0.9, 0.9, 0.9, 0.9], 0.1).verdict,
    Unchanged,
  )
  assert_eq(
    classify_ratios(
      [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 3.0],
      0.1,
    ).verdict,
    Unchanged,
  )
}

///|
test "performance comparisons pair rounds and use the separate wall threshold" {
  let base : Array[Sample] = [
    { wall: 100.0, cpu: 100.0, rss: 1024.0, instructions: None, },
    { wall: 200.0, cpu: 200.0, rss: 1024.0, instructions: None, },
    { wall: 300.0, cpu: 300.0, rss: 1024.0, instructions: None, },
  ]
  let head : Array[Sample] = [
    { wall: 109.0, cpu: 109.0, rss: 1024.0, instructions: None, },
    { wall: 327.0, cpu: 327.0, rss: 1024.0, instructions: None, },
    { wall: 218.0, cpu: 218.0, rss: 1024.0, instructions: None, },
  ]
  let sample_groups = [base, head]
  let result = compare_samples(sample_groups, 0, 1, 0.1, 0.08)
  assert_eq(result.wall.summary.median, 1.09)
  assert_eq(result.wall.verdict, Unchanged)
  let reordered : Array[Sample] = [
    { wall: 109.0, cpu: 109.0, rss: 1024.0, instructions: None, },
    { wall: 218.0, cpu: 218.0, rss: 1024.0, instructions: None, },
    { wall: 327.0, cpu: 327.0, rss: 1024.0, instructions: None, },
  ]
  let changed = compare_samples([base, reordered], 0, 1, 0.1, 0.08)
  assert_eq(changed.wall.verdict, Regression)
  assert_true(changed.instructions is None)
}

///|
test "performance report formatting keeps displayed units stable" {
  assert_eq(format_duration(1000.0), "1.00s")
  assert_eq(format_duration(999.0), "999ms")
  assert_eq(format_size(1536L), "1.50 KiB")
  assert_eq(
    format_spread({ median: 1.0, min: 0.9, max: 1.2, }, false),
    "1.00 (0.90–1.20)",
  )
  assert_eq(escaped_cell("a|b\nc"), "a\\|b<br>c")
}

///|
test "measurement rounds rotate starting variant" {
  assert_eq(round_order(2, 0), [0, 1])
  assert_eq(round_order(2, 1), [1, 0])
  assert_eq(round_order(3, 2), [2, 0, 1])
}

///|
test "OpenCode fork validation checks token totals and report equivalence" {
  let root = temp_dir("moon-fork-validation.")
  defer remove_tree(root)
  let home = root + "/home"
  mkdir(home)
  let binary = root + "/ccusage"
  write_text(
    binary, "#!/bin/sh\nprintf '%s\\n' '{\"totals\":{\"totalTokens\":956800,\"inputTokens\":1}}'\n",
  )
  ignore(run(["chmod", "+x", binary]))
  let variant : Variant = {
    label: "base",
    bin: binary,
    commit: "",
    feature: "",
  }
  let cases : Array[Case] = [
    {
      label: "before",
      command: "opencode daily",
      env: ["HOME=" + home, "OPENCODE_DATA_DIR=" + root + "/before-200"],
      forks: Some(200),
    },
    {
      label: "indexed",
      command: "opencode daily",
      env: ["HOME=" + home, "OPENCODE_DATA_DIR=" + root + "/indexed-200"],
      forks: Some(200),
    },
    {
      label: "through",
      command: "opencode daily",
      env: ["HOME=" + home, "OPENCODE_DATA_DIR=" + root + "/through-200"],
      forks: Some(200),
    },
  ]
  verify_forks(variant, cases)
  let mismatch = root + "/different-report"
  write_text(
    mismatch,
    "#!/bin/sh\ncase $OPENCODE_DATA_DIR in */before-200) exec \"\{binary}\";; esac\nprintf '%s\\n' '{\"totals\":{\"totalTokens\":956800,\"inputTokens\":2}}'\n",
  )
  ignore(run(["chmod", "+x", mismatch]))
  let inconsistent = try {
    verify_forks({ ..variant, bin: mismatch, }, cases)
    false
  } catch {
    _ => true
  }
  assert_true(inconsistent)
  let bad_total = root + "/bad-total"
  write_text(
    bad_total, "#!/bin/sh\nprintf '%s\\n' '{\"totals\":{\"totalTokens\":0}}'\n",
  )
  ignore(run(["chmod", "+x", bad_total]))
  let invalid = try {
    verify_forks({ ..variant, bin: bad_total, }, cases)
    false
  } catch {
    _ => true
  }
  assert_true(invalid)
}

///|
test "performance comment contains marker, targeted fork data and binary sizes" {
  let base : Array[Sample] = [
    { wall: 100.0, cpu: 90.0, rss: 1048576.0, instructions: Some(100.0), },
    { wall: 100.0, cpu: 90.0, rss: 1048576.0, instructions: Some(100.0), },
    { wall: 100.0, cpu: 90.0, rss: 1048576.0, instructions: Some(100.0), },
  ]
  let head : Array[Sample] = [
    { wall: 120.0, cpu: 110.0, rss: 2097152.0, instructions: Some(120.0), },
    { wall: 121.0, cpu: 111.0, rss: 2097152.0, instructions: Some(121.0), },
    { wall: 119.0, cpu: 109.0, rss: 2097152.0, instructions: Some(119.0), },
  ]
  let options : Options = {
    values: Map([
      ("head-sha", "2222222222222222222222222222222222222222"),
      ("base-sha", "1111111111111111111111111111111111111111"),
    ]),
    refs: [],
    runs: 3,
    warmup: 0,
    threshold: 0.1,
    wall_threshold: 0.08,
  }
  let result : Measurement = {
    command: "daily",
    samples: [base, head],
    label: "",
    fork: false,
  }
  let shape : Measurement = {
    ..result,
    command: "claude daily",
    label: "tiny",
    fork: false,
  }
  let fork : Measurement = {
    ..result,
    command: "opencode daily",
    label: "200 forks, through",
    fork: true,
  }
  let context : Context = {
    claude: { bytes: 1048576L, files: 1, },
    codex: { bytes: 524288L, files: 2, },
    grok: None,
    shapes: [{ label: "main", description: "main fixture", stats: None, }],
    base_size: Some(1048576L),
    head_size: Some(2097152L),
  }
  let text = render_report(options, context, [result], [shape, fork])
  assert_true(text.has_prefix("<!-- ccusage-perf-comment:222222222222"))
  assert_true(text.contains("### Targeted shapes"))
  assert_true(text.contains("200 forks, through"))
  assert_true(text.contains("OpenCode fork lookups on 60,000 messages"))
  assert_true(text.contains("### Binary size"))
  assert_true(
    regression_warning(options, [result], []).contains("possible regression"),
  )
}

///|
test "zero candidate timings cannot count as an improvement" {
  let base : Sample = { wall: 10.0, cpu: 2.0, rss: 1024.0, instructions: None, }
  let invalid = { ..base, cpu: 0.0, }
  let rejected = try {
    ignore(compare_samples([[base], [invalid]], 0, 1, 0.1, 0.08))
    false
  } catch {
    _ => true
  }
  assert_true(rejected)
}

///|
test "instruction counters match labels even when results arrive out of order" {
  let variants : Array[Variant] = ["base", "head"].map(label => {
    label,
    bin: label,
    commit: "",
    feature: "",
  })
  let json =
    #|{"schema_version":2,"results":[{"name":"head","measurements":[{}]},{"name":"base","measurements":[{"instructions":{"value":42}}]}]}
  let values = counters(json, variants)
  assert_eq(values, [Some(42.0), None])
}

///|
test "failed commands propagate their stderr" {
  let dir = temp_dir("moon-timing.")
  defer remove_tree(dir)
  let failed = try {
    ignore(timed(["bash", "-c", "echo sentinel >&2; exit 7"], dir, "timing"))
    false
  } catch {
    e => e.to_string().contains("sentinel")
  }
  assert_true(failed)
}
