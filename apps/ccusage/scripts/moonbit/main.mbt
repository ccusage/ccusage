///|
extern "js" fn arguments() -> FixedArray[String] =
  #| () => process.argv.slice(2)

///|
extern "js" fn exit_code(code : Int32) -> Unit =
  #| code => { process.exitCode = code }

///|
fn flags(tool : String) -> Array[(String, String, String)] {
  let list = []

  if tool == "compare-pr-performance" {
    list.push(("base-bin", "FILE", "Base ccusage binary"))
    list.push(("head-bin", "FILE", "PR ccusage binary"))
    list.push(("base-sha", "SHA", "Base commit"))
    list.push(("head-sha", "SHA", "PR commit for the comment marker"))
    list.push(("many-files-fixture-dir", "DIR", "Many small Claude files"))
    list.push(
      ("proxy-fixture-dir", "DIR", "Claude gateway logs without request IDs"),
    )
    list.push(("small-fixture-dir", "DIR", "Small Claude fixture"))
    list.push(("opencode-fixture-dir", "DIR", "Large OpenCode database"))
    list.push(("opencode-forks-fixture-dir", "DIR", "OpenCode fork variants"))
  } else {
    list.push(("cache-dir", "DIR", "Build and fixture cache"))
    list.push(
      (
        "real",
        "",
        if tool == "diff-refs" {
          "Compare local logs instead of fixtures"
        } else {
          "Also measure local logs"
        },
      ),
    )
  }
  if tool == "diff-refs" {
    list.push(
      (
        "fixture", "DIR", "Reuse a golden fixture or export one into an empty directory",
      ),
    )
    list.push(("allow-stderr-diff", "", "Compare stdout and exit code only"))
    list.push(("since", "YYYYMMDD", "Start of the fixture window"))
    list.push(("until", "YYYYMMDD", "End of the fixture window"))
    list.push(("jobs", "N", "Concurrent comparisons (default 1)"))
    list.push(("output-dir", "DIR", "Keep outputs for differing commands here"))
  } else {
    list.push(("fixture-dir", "DIR", "Claude fixture"))
    list.push(("codex-fixture-dir", "DIR", "Codex fixture"))
    list.push(("grok-fixture-dir", "DIR", "Optional Grok fixture"))
    list.push(("output", "FILE", "Write Markdown to this file"))
    list.push(("runs", "N", "Interleaved rounds, at least 3"))
    list.push(("warmup", "N", "Warmup rounds"))
    list.push(("threshold", "RATIO", "CPU and RSS threshold (default 0.10)"))
    list.push(("wall-threshold", "RATIO", "Wall time threshold (default 0.08)"))
  }
  if tool == "bench-history" {
    list.push(("size-mib", "N", "Size of each generated fixture in MiB"))
    list.push(("commands", "LIST", "Comma-separated report commands"))
  }
  list.push(("help", "", "Show help"))

  list
}

///|
fn usage(tool : String) -> String {
  let refs = match tool {
    "bench-history" => " <ref|binary>..."
    "diff-refs" => " <base> <head>"
    _ => ""
  }
  let lines = ["Usage: \{tool} [options]\{refs}", ""]
  for flag in flags(tool) {
    let (key, value, description) = flag
    lines.push("  --\{key} \{value}\t\{description}")
  }
  lines.join("\n") + "\n"
}

///|
fn parse_options(tool : String, args : Array[String]) -> Options raise {
  let spec = Map([])
  for entry in flags(tool) {
    spec[entry.0] = entry.1
  }
  let values = Map([])
  let refs = []
  let mut positional = false
  let mut i = 0
  while i < args.length() {
    let arg = if args[i] == "-h" { "--help" } else { args[i] }
    i += 1
    if positional || !arg.has_prefix("-") {
      refs.push(arg)
      continue
    }
    if arg == "--" {
      positional = true
      continue
    }
    guard arg.strip_prefix("--") is Some(name) else {
      fail("Unknown option \{arg}")
    }
    let (key, inline) = match name.to_owned().split_once("=") {
      Some((key, value)) => (key.to_owned(), Some(value.to_owned()))
      None => (name.to_owned(), None)
    }
    guard spec.get(key) is Some(kind) else { fail("Unknown option --\{key}") }
    if kind == "" {
      guard inline is None else { fail("--\{key} takes no value") }
      values[key] = "true"
    } else if inline is Some(value) {
      values[key] = value
    } else {
      guard i < args.length() && !args[i].has_prefix("--") else {
        fail("--\{key} needs a value")
      }
      values[key] = args[i]
      i += 1
    }
  }
  let hist = tool == "bench-history"
  fn count(key : String, fallback : Int32, minimum : Int32) -> Int32 raise {
    guard values.get(key) is Some(raw) else { return fallback }
    let n = @string.parse_int(raw)
    guard n >= minimum else { fail("--\{key} must be at least \{minimum}") }
    n
  }
  fn ratio(key : String, fallback : Double) -> Double raise {
    guard values.get(key) is Some(raw) else { return fallback }
    let x = @string.parse_double(raw)
    guard x > 0.0 && x < 1.0 else { fail("--\{key} must be between 0 and 1") }
    x
  }
  if !values.contains("help") {
    match tool {
      "diff-refs" => {
        guard refs.length() == 2 else {
          fail("Expected exactly two refs or binaries")
        }
        if values.contains("fixture") && values.contains("real") {
          fail("--real and --fixture are mutually exclusive")
        }
        values["jobs"] = count("jobs", 1, 1).to_string()
      }
      "bench-history" => {
        guard !refs.is_empty() else {
          fail("Expected at least one ref or binary")
        }
        let seen = Map([])
        for name in refs {
          if seen.contains(name) {
            fail("Duplicate ref: \{name}")
          }
          seen[name] = true
        }
        let custom = values.contains("fixture-dir")
        if custom != values.contains("codex-fixture-dir") ||
          (!custom && values.contains("grok-fixture-dir")) {
          fail("Pass --fixture-dir and --codex-fixture-dir together")
        }
        ignore(count("size-mib", 1, 1))
      }
      _ => {
        guard refs.is_empty() else { fail("Unexpected positional argument") }
        for key in ["base-bin", "head-bin", "fixture-dir", "codex-fixture-dir"] {
          if values.get(key).unwrap_or("") == "" {
            fail("--\{key} is required")
          }
        }
      }
    }
  }
  {
    values,
    refs,
    runs: count("runs", if hist { 5 } else { 11 }, 3),
    warmup: count("warmup", if hist { 1 } else { 2 }, 0),
    threshold: ratio("threshold", 0.1),
    wall_threshold: ratio("wall-threshold", 0.08),
  }
}

///|
fn execute(tool : String, args : Array[String]) -> Int32 raise {
  guard ["compare-pr-performance", "bench-history", "diff-refs"].contains(tool) else {
    fail("Expected compare-pr-performance, bench-history or diff-refs")
  }
  let opts = parse_options(tool, args)
  if has(opts, "help") {
    stdout(usage(tool))
    return 0
  }
  match tool {
    "diff-refs" => diff(opts)
    "bench-history" => history(opts)
    _ => compare_pr(opts)
  }
}

///|
fn main {
  let args = arguments().iter().collect()
  let tool = if args.is_empty() { "" } else { args.remove(0) }
  let code = execute(tool, args) catch {
    e => {
      stderr(e.to_string())
      2
    }
  }
  exit_code(code)
}
