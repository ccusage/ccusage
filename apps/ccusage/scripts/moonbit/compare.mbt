///|
struct Case {
  label : String
  command : String
  env : Array[String]
  forks : Int32?
}

///|
extern "js" fn utc_day(ms : Double) -> String =
  #| ms => new Date(ms).toISOString().slice(0,10).replaceAll("-","")

///|
fn since_commands(times : Array[Double]) -> Array[String] raise {
  guard !times.is_empty() else { fail("No Claude transcripts in the fixture") }
  times.sort()
  let n = times.length()
  [
    "claude daily --since " + utc_day(times[n / 2]),
    "claude daily --since " + utc_day(times[19 * (n - 1) / 20]),
    "codex session",
  ]
}

///|
fn opencode_env(dir : String, home : String) -> Array[String] {
  [..fixture_env("", "", "", home), "OPENCODE_DATA_DIR=\{dir}"]
}

///|
fn fork_cases(root : String, home : String) -> Array[Case] {
  let cases = []
  for n in [0, 10, 50, 100, 200] {
    for mode in ["before", "indexed", "through"] {
      if n == 0 && mode == "through" {
        continue
      }
      cases.push({
        label: "\{n} forks, \{mode}",
        command: "opencode daily",
        env: opencode_env("\{root}/\{mode}-\{n}", home),
        forks: Some(n),
      })
    }
  }
  cases
}

///|
fn verify_forks(variant : Variant, cases : Array[Case]) -> Unit raise {
  let reports : Map[Int32, String] = Map([])
  for item in cases {
    guard item.forks is Some(n) else { continue }
    let result = @json.parse(
      checked(command_argv(variant.bin, item.command, item.env, true)),
    )
    let expected = 16 * (60000 - n)
    guard result is { "totals": { "totalTokens": Number(count, ..), .. }, .. } &&
      count == expected.to_double() else {
      fail("\{variant.label} / \{item.label}: expected \{expected} tokens")
    }
    let serialized = result.stringify()
    if reports.get(n) is Some(previous) && previous != serialized {
      fail(
        "\{variant.label} / \{item.label}: inconsistent OpenCode fork reports",
      )
    }
    reports[n] = serialized
  }
}

///|
fn compare_pr(opts : Options) -> Int32 raise {
  let home = temp_dir("ccusage-perf-home.")
  defer remove_tree(home)
  let base = absolute(opt(opts, "base-bin"))
  let head = absolute(opt(opts, "head-bin"))
  let variants : Array[Variant] = [
    { label: "base", bin: base, commit: "", feature: "", },
    { label: "PR", bin: head, commit: "", feature: "", },
  ]
  let claude = absolute(opt(opts, "fixture-dir"))
  let codex = absolute(opt(opts, "codex-fixture-dir"))
  let grok = if has(opts, "grok-fixture-dir") {
    absolute(opt(opts, "grok-fixture-dir"))
  } else {
    ""
  }
  let env = fixture_env(claude, codex, grok, home)
  let (logs, times) = inventory(claude)
  let shapes : Array[Shape] = [{ label: "main", description: "", stats: None, }]
  let cases : Array[Case] = since_commands(times).map(command => {
    label: "main",
    command,
    env,
    forks: None,
  })
  for
    fixture in [
      (
        "many-files",
        "many small files",
        "Claude logs spread as many small files over many project directories, so discovery dominates",
        ["claude daily"],
      ),
      (
        "proxy",
        "requestless proxy",
        "Claude logs written through a gateway that drops request IDs",
        ["claude daily"],
      ),
      (
        "small",
        "tiny",
        "a few MiB of Claude logs to expose fixed startup costs",
        ["daily"],
      ),
      (
        "opencode",
        "large OpenCode database",
        "a WAL-mode OpenCode database with long message payloads",
        ["opencode daily", "opencode daily --single-thread"],
      ),
    ] {
    let (key, label, description, commands) = fixture
    guard opts.values.get(key + "-fixture-dir") is Some(path) else { continue }
    let dir = absolute(path)
    shapes.push({ label, description, stats: Some(stats(dir)), })
    let vars = if key == "opencode" {
      opencode_env(dir, home)
    } else {
      fixture_env(dir, "", "", home)
    }
    for command in commands {
      cases.push({ label, command, env: vars, forks: None, })
    }
  }
  if opts.values.get("opencode-forks-fixture-dir") is Some(root) {
    let forks = fork_cases(absolute(root), home)
    for variant in variants {
      verify_forks(variant, forks)
    }
    cases.append(forks)
  }
  let context : Context = {
    claude: logs,
    codex: stats(codex),
    grok: if grok == "" {
      None
    } else {
      Some(stats(grok))
    },
    shapes,
    base_size: Some(file_bytes(base)),
    head_size: Some(file_bytes(head)),
  }
  let results = []
  for command in default_commands() {
    results.push(measure(variants, command, env, true, opts, "PR vs base"))
  }
  let targeted = []
  for item in cases {
    let row = measure(
      variants,
      item.command,
      item.env,
      true,
      opts,
      "PR vs base / " + item.label,
    )
    targeted.push({ ..row, label: item.label, fork: item.forks is Some(_), })
  }
  write_report(opts, render_report(opts, context, results, targeted))
  if github_actions() {
    let warning = regression_warning(opts, results, targeted)
    if warning != "" {
      println("::warning title=ccusage performance::" + warning)
    }
  }
  0
}
