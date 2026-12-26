///|
fn rejects(tool : String, args : Array[String]) -> Bool {
  try {
    ignore(parse_options(tool, args))
    false
  } catch {
    _ => true
  }
}

///|
test "PR defaults and measurement limits" {
  let tool = "compare-pr-performance"
  let args = [
    "--base-bin", "base", "--head-bin", "head", "--fixture-dir", "logs", "--codex-fixture-dir",
    "codex",
  ]
  let opts = parse_options(tool, args)
  assert_eq(opts.runs, 11)
  assert_eq(opts.warmup, 2)
  assert_eq(opts.threshold, 0.1)
  assert_eq(opts.wall_threshold, 0.08)
  assert_true(rejects(tool, []))
  for
    invalid in [
      ["--runs", "2"],
      ["--wall-threshold", "0"],
      ["--threshold", "1"],
      ["--warmup", "-1"],
    ] {
    assert_true(rejects(tool, args + invalid))
  }
}

///|
test "history accepts flags between unique refs and requires paired fixture paths" {
  let opts = parse_options("bench-history", ["main", "--real", "HEAD"])
  assert_eq(opts.refs, ["main", "HEAD"])
  assert_eq(opts.runs, 5)
  assert_eq(opts.warmup, 1)
  for
    args in [
      ["main", "main"],
      ["--fixture-dir", "a", "main"],
      ["--grok-fixture-dir", "g", "main"],
      ["--runs", "1", "main"],
    ] {
    assert_true(rejects("bench-history", args))
  }
}

///|
test "fixture commands isolate the environment and preserve spaces" {
  let env = fixture_env("a b", "c", "g", "tmp")
  let argv = command_argv("/bin/a b", "claude daily", env, true)
  assert_eq(argv[0:2].iter().collect(), ["env", "-i"])
  assert_true(argv.contains("CLAUDE_CONFIG_DIR=a b"))
  assert_true(argv.contains("GROK_HOME=g"))
  assert_eq(argv[argv.length() - 5:].iter().collect(), [
    "/bin/a b", "claude", "daily", "--offline", "--json",
  ])
}

///|
test "history adds an instruction column only when counters exist" {
  let opts = parse_options("bench-history", ["base", "head"])
  let variants : Array[Variant] = opts.refs.map(label => {
    label,
    bin: label,
    commit: "",
    feature: "",
  })
  for instructions in [None, Some(42.0)] {
    let sample : Sample = { wall: 100.0, cpu: 10.0, rss: 4096.0, instructions, }
    let group = [sample, sample, sample]
    let item : Measurement = {
      command: "daily",
      samples: [group, group],
      label: "",
      fork: false,
    }
    assert_eq(
      history_table(item, variants, opts).contains("Instructions vs prev"),
      instructions is Some(_),
    )
  }
}

///|
test "cache locks exclude another process" {
  let root = temp_dir("moon-cache.")
  defer remove_tree(root)
  let path = history_join(root, "build.lock")
  assert_true(history_lock_acquire(path))
  defer history_lock_release(path)
  let result = run([
    "node", "-e", "try { require('node:fs').openSync(process.argv[1], 'wx') } catch (e) { console.log(e.code) }",
    path,
  ])
  assert_eq(result.out.trim().to_owned(), "EEXIST")
}
