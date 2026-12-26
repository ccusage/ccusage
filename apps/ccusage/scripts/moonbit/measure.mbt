///|
fn command_argv(
  bin : String,
  command : String,
  env : Array[String],
  clean : Bool,
) -> Array[String] {
  let argv = if clean { ["env", "-i"] } else { ["env"] }
  argv.append(env)
  argv.push(bin)
  for word in command.split(" ") {
    if !word.is_empty() {
      argv.push(word.to_owned())
    }
  }
  argv.append(["--offline", "--json"])
  argv
}

///|
fn round_order(variants : Int32, round : Int32) -> Array[Int32] {
  let order = []
  for position in 0..<variants {
    order.push((position + round) % variants)
  }
  order
}

// NOTE(2026-11-21, #2449): Hyperfine skewed parallel OpenCode timings. Use Bash for wall and CPU, with six digits to avoid rounding 0.9998 seconds to 0.:00.

///|
fn timed(argv : Array[String], dir : String, title : String) -> Sample raise {
  let shell =
    #|TIMEFORMAT='%6R %6U %6S'; dir=$1; shift
    #|{ time command time -f %M -o "$dir/rss" "$@" >/dev/null 2>"$dir/errors"; } 2>"$dir/times"
  let p = run(["env", "LC_ALL=C", "bash", "-c", shell, "timed", dir, ..argv])
  guard p.code == 0 else {
    let errors = if exists("\{dir}/errors") {
      read_text("\{dir}/errors")
    } else {
      p.err
    }
    fail("\{title} failed (\{p.code}): \{errors}")
  }
  let fields = read_text("\{dir}/times").trim().split(" ").collect()
  guard fields.length() == 3 else { fail("Invalid timing data for \{title}") }
  let wall = @string.parse_double(fields[0])
  let cpu = @string.parse_double(fields[1]) + @string.parse_double(fields[2])
  let rss = @string.parse_double(read_text("\{dir}/rss").trim())
  {
    wall: wall * 1000.0,
    cpu: cpu * 1000.0,
    rss: rss * 1024.0,
    instructions: None,
  }
}

///|
fn counters(text : String, variants : Array[Variant]) -> Array[Double?] raise {
  guard @json.parse(text)
    is { "schema_version": 2, "results": Array(results), .. } else {
    fail("Expected hyperfine JSON schema version 2")
  }
  let counts = []
  for variant in variants {
    let mut found = false
    let mut count = None
    for result in results {
      guard result is { "name": String(name), .. } else {
        fail("Missing hyperfine command name")
      }
      if name != variant.label {
        continue
      }
      if found {
        fail("Duplicate hyperfine result for \{name}")
      }
      found = true
      if result
        is {
          "measurements": [
            { "instructions": { "value": Number(n, ..), .. }, .. },
            ..,
          ],
          ..
        } {
        count = Some(n)
      }
    }
    if !found {
      fail("Missing hyperfine result for \{variant.label}")
    }
    counts.push(count)
  }
  counts
}

///|
fn measure(
  variants : Array[Variant],
  command : String,
  env : Array[String],
  clean : Bool,
  opts : Options,
  title : String,
) -> Measurement raise {
  let dir = temp_dir("ccusage-perf.")
  defer remove_tree(dir)
  progress("\{title} / \{command} started")
  let commands = variants.map(v => command_argv(v.bin, command, env, clean))
  let samples = Array::makei(variants.length(), _ => [])
  for rounds in [opts.warmup, opts.runs] {
    for round in 0..<rounds {
      for index in round_order(variants.length(), round) {
        let sample = timed(
          commands[index],
          dir,
          "\{title} / \{variants[index].label} / \{command}",
        )
        samples[index].push(sample)
      }
    }
  }
  let path = "\{dir}/hyperfine.json"
  let argv = [
    "hyperfine", "--shell", "none", "--runs", "1", "--metrics", "all", "--export-json",
    path, "--style", "none", "--output", "pipe",
  ]
  for variant in variants {
    argv.append(["--command-name", variant.label])
  }
  for args in commands {
    argv.push(args.map(arg => @json.to_json(arg).stringify()).join(" "))
  }
  ignore(checked(argv))
  let counts = counters(read_text(path), variants)
  let measured = Array::makei(variants.length(), i => {
    samples[i][opts.warmup:].map(s => { ..s, instructions: counts[i], })
  })
  progress("\{title} / \{command} done")
  { command, samples: measured, label: "", fork: false, }
}
