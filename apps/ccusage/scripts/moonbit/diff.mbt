///|
extern "js" fn diff_spawn(
  program : String,
  args : FixedArray[String],
  env : FixedArray[String],
  clean : Bool,
  cwd : String,
) -> String =
  #| (program, args, env, clean, cwd) => {
  #|   const cp = process.getBuiltinModule("child_process");
  #|   const inherited = { ...process.env };
  #|   const childEnv = clean ? {} : inherited;
  #|   if (!clean) {
  #|     delete childEnv.LOG_LEVEL;
  #|     delete childEnv.CCUSAGE_TEST_NOW;
  #|   }
  #|   for (const pair of env) {
  #|     const i = pair.indexOf("=");
  #|     if (i >= 0) childEnv[pair.slice(0, i)] = pair.slice(i + 1);
  #|   }
  #|   const result = cp.spawnSync(program, args, {
  #|     cwd: cwd || undefined,
  #|     env: childEnv,
  #|     encoding: null,
  #|     maxBuffer: 128 * 1024 * 1024,
  #|   });
  #|   return JSON.stringify({
  #|     code: result.status === null ? 255 : result.status,
  #|     stdout: Buffer.from(result.stdout || []).toString("utf8"),
  #|     stderr: Buffer.from(result.stderr || []).toString("utf8"),
  #|     error: result.error ? result.error.message : "",
  #|   });
  #| }

///|
extern "js" fn diff_spawn_batch(payload : String) -> String =
  #| (payload) => {
  #|   const cp = process.getBuiltinModule("child_process");
  #|   const script = String.raw`
  #|     const { spawn } = process.getBuiltinModule("child_process");
  #|     const jobs = JSON.parse(process.getBuiltinModule("fs").readFileSync(0, "utf8"));
  #|     function run(job) {
  #|       return new Promise((resolve) => {
  #|         const inherited = { ...process.env };
  #|         const childEnv = job.clean ? {} : inherited;
  #|         if (!job.clean) {
  #|           delete childEnv.LOG_LEVEL;
  #|           delete childEnv.CCUSAGE_TEST_NOW;
  #|         }
  #|         for (const pair of job.env) {
  #|           const i = pair.indexOf("=");
  #|           if (i >= 0) childEnv[pair.slice(0, i)] = pair.slice(i + 1);
  #|         }
  #|         let child;
  #|         let error = "";
  #|         const stdout = [];
  #|         const stderr = [];
  #|         try {
  #|           child = spawn(job.bin, job.args, {
  #|             cwd: job.cwd || undefined, env: childEnv,
  #|             stdio: ["ignore", "pipe", "pipe"],
  #|           });
  #|         } catch (e) {
  #|           resolve({ code: 255, stdout: "", stderr: "", error: e.message });
  #|           return;
  #|         }
  #|         child.stdout.on("data", chunk => stdout.push(chunk));
  #|         child.stderr.on("data", chunk => stderr.push(chunk));
  #|         child.on("error", e => { error = e.message; });
  #|         child.on("close", code => resolve({
  #|           code: code === null ? 255 : code,
  #|           stdout: Buffer.concat(stdout).toString("base64"),
  #|           stderr: Buffer.concat(stderr).toString("base64"),
  #|           error,
  #|         }));
  #|       });
  #|     }
  #|     Promise.all(jobs.map(run)).then(results => {
  #|       process.stdout.write(JSON.stringify(results));
  #|     }).catch(error => {
  #|       process.stdout.write(JSON.stringify({ error: error.message }));
  #|     });
  #|   `;
  #|   const result = cp.spawnSync(process.execPath, ["-e", script], {
  #|     input: payload,
  #|     encoding: "utf8", maxBuffer: 256 * 1024 * 1024,
  #|   });
  #|   if (result.error) return JSON.stringify({ error: result.error.message });
  #|   if (result.status !== 0) return JSON.stringify({ error: result.stderr || "batch runner failed" });
  #|   return result.stdout || "[]";
  #| }

///|
extern "js" fn diff_write_raw(path : String, encoded : String) -> Unit =
  #| (path, encoded) => {
  #|   const fs = process.getBuiltinModule("fs");
  #|   fs.writeFileSync(path, Buffer.from(encoded, "base64"), { mode: 0o600 });
  #| }

///|
extern "js" fn diff_directory_empty(path : String) -> Bool =
  #| (path) => {
  #|   const fs = process.getBuiltinModule("fs");
  #|   try { return fs.readdirSync(path).length === 0; }
  #|   catch (error) { if (error.code === "ENOENT") return true; throw error; }
  #| }

///|
struct DiffRaw {
  code : Int32
  stdout : String
  stderr : String
  error : String
}

///|
struct DiffCase {
  id : String
  args : Array[String]
  json : Bool
}

///|
struct DiffRun {
  label : String
  code : Int32
  stdout : String
  stderr : String
  out_path : String
  err_path : String
  error : String
}

///|
#derive(Eq, Hash, Debug)
enum DiffStatus {
  Identical
  Different
  Unstable
  Failed
}

///|
struct DiffVerdict {
  status : DiffStatus
  streams : Array[String]
  base_index : Int32
  head_index : Int32
}

///|
struct DiffState {
  case_ : DiffCase
  base : Array[DiffRun]
  head : Array[DiffRun]
}

///|
struct DiffVariant {
  name : String
  args : Array[String]
  window : Bool
  timezone : String
}

///|
struct DiffRequest {
  case_index : Int32
  side : String
  number : Int32
}

///|
extern "js" fn diff_is_directory(path : String) -> Bool =
  #| path => {
  #|   try { return process.getBuiltinModule("fs").statSync(path).isDirectory(); }
  #|   catch (_) { return false; }
  #| }

///|
extern "js" fn diff_utc_dates() -> FixedArray[String] =
  #| () => {
  #|   const today = new Date();
  #|   today.setUTCHours(0, 0, 0, 0);
  #|   const format = d => d.toISOString().slice(0, 10).replaceAll("-", "");
  #|   return [
  #|     format(new Date(today.getTime() - 30 * 86400000)),
  #|     format(new Date(today.getTime() - 86400000)),
  #|   ];
  #| }

///|
fn diff_raw(
  program : String,
  args : Array[String],
  env : Array[String],
  clean : Bool,
  cwd : String,
) -> DiffRaw raise {
  let text = diff_spawn(
    program,
    FixedArray::from_array(args),
    FixedArray::from_array(env),
    clean,
    cwd,
  )
  let parsed = @json.parse(text) catch {
    _ => fail("invalid child process response")
  }
  diff_raw_from_json(parsed)
}

///|
fn diff_raw_from_json(value : @json.Json) -> DiffRaw {
  match value {
    @json.Json::Object(fields) => {
      let code = match fields.get("code") {
        Some(@json.Json::Number(number, ..)) => number.to_int()
        _ => 255
      }
      let stdout = match fields.get("stdout") {
        Some(@json.Json::String(text)) => text
        _ => ""
      }
      let stderr = match fields.get("stderr") {
        Some(@json.Json::String(text)) => text
        _ => ""
      }
      let error = match fields.get("error") {
        Some(@json.Json::String(text)) => text
        _ => ""
      }
      { code, stdout, stderr, error, }
    }
    _ =>
      {
        code: 255,
        stdout: "",
        stderr: "",
        error: "invalid child process response",
      }
  }
}

///|
fn diff_spawn_requests(
  requests : Array[DiffRequest],
  states : Array[DiffState],
  base : String,
  head : String,
  env : Array[String],
  clean : Bool,
  cwd : String,
) -> Array[DiffRaw] raise {
  let jobs : Array[@json.Json] = []
  for request in requests {
    let case_ = states[request.case_index].case_
    let job : Map[String, @json.Json] = Map([])
    job["bin"] = @json.Json::string(
      if request.side == "head" {
        head
      } else {
        base
      },
    )
    job["args"] = @json.Json::array(
      case_.args.map(fn(arg) { @json.Json::string(arg) }),
    )
    job["env"] = @json.Json::array(
      env.map(fn(pair) { @json.Json::string(pair) }),
    )
    job["clean"] = @json.Json::boolean(clean)
    job["cwd"] = @json.Json::string(cwd)
    jobs.push(@json.Json::object(job))
  }
  let response = diff_spawn_batch(@json.Json::array(jobs).stringify())
  let parsed = @json.parse(response) catch {
    _ => fail("invalid parallel child process response")
  }
  match parsed {
    @json.Json::Array(results) => {
      if results.length() != requests.length() {
        fail("parallel child process response count did not match requests")
      }
      results.map(diff_raw_from_json)
    }
    @json.Json::Object(fields) => {
      let message = match fields.get("error") {
        Some(@json.Json::String(text)) => text
        _ => "parallel child process runner failed"
      }
      requests.map(fn(_) {
        { code: 255, stdout: "", stderr: "", error: message, }
      })
    }
    _ => fail("invalid parallel child process response")
  }
}

///|
fn diff_run_checked(
  program : String,
  args : Array[String],
  env : Array[String],
  clean : Bool,
  cwd : String,
) -> String raise {
  let output = diff_raw(program, args, env, clean, cwd)
  if output.error != "" {
    fail("could not run \{program}: \{output.error}")
  }
  if output.code != 0 {
    fail("\{program} exited \{output.code}: \{output.stderr}")
  }
  output.stdout
}

///|
fn diff_path(parent : String, child : String) -> String {
  if parent == "" {
    child
  } else if parent.has_suffix("/") {
    parent + child
  } else {
    parent + "/" + child
  }
}

///|
fn diff_help_commands(text : String) -> Array[String] {
  let commands : Array[String] = []
  let mut in_commands = false
  for line in text.split("\n") {
    let value = line.trim()
    if !in_commands {
      if value == "COMMANDS:" {
        in_commands = true
      }
    } else {
      if value == "" {
        break
      }
      let fields = value.split(" ").collect()
      if fields.length() > 0 && fields[0] != "" {
        commands.push(fields[0].to_owned())
      }
    }
  }
  commands
}

///|
fn diff_is_report(name : String) -> Bool {
  name == "daily" ||
  name == "weekly" ||
  name == "monthly" ||
  name == "session" ||
  name == "blocks"
}

///|
fn diff_report_commands(binary : String) -> Array[String] raise {
  let root = diff_run_checked(binary, ["--help"], [], false, "")
  let commands : Array[String] = []
  for command in diff_help_commands(root) {
    let sub = diff_run_checked(binary, [command, "--help"], [], false, "")
    let reports = diff_help_commands(sub)
    if reports.is_empty() {
      if diff_is_report(command) {
        commands.push(command)
      }
    } else {
      for report in reports {
        if diff_is_report(report) {
          commands.push(command + " " + report)
        }
      }
    }
  }
  if commands.is_empty() {
    fail("\{binary} --help lists no report commands")
  }
  commands
}

///|
fn diff_output_variants() -> Array[DiffVariant] {
  [
    { name: "json", args: ["--json"], window: false, timezone: "UTC", },
    { name: "table", args: [], window: false, timezone: "UTC", },
    {
      name: "json-breakdown",
      args: ["--json", "--breakdown"],
      window: false,
      timezone: "UTC",
    },
    { name: "json-window", args: ["--json"], window: true, timezone: "UTC", },
    {
      name: "json-mode-calculate",
      args: ["--json", "--mode", "calculate"],
      window: false,
      timezone: "UTC",
    },
    {
      name: "json-mode-display",
      args: ["--json", "--mode", "display"],
      window: false,
      timezone: "UTC",
    },
    {
      name: "json-tz-tokyo",
      args: ["--json"],
      window: false,
      timezone: "Asia/Tokyo",
    },
  ]
}

///|
fn diff_command_plan(
  commands : Array[String],
  since : String,
  until : String,
  real : Bool,
) -> Array[DiffCase] {
  let result : Array[DiffCase] = []
  for command in commands {
    let words = command.split(" ").collect()
    for variant in diff_output_variants() {
      let args : Array[String] = []
      for word in words {
        args.push(word.to_owned())
      }
      args.push("--offline")
      args.push("--timezone")
      args.push(variant.timezone)
      for arg in variant.args {
        args.push(arg)
      }
      if real {
        if variant.window {
          args.push("--since")
          args.push(since)
        }
        args.push("--until")
        args.push(until)
      } else if variant.window {
        args.push("--since")
        args.push(since)
        args.push("--until")
        args.push(until)
      }
      result.push({
        id: command.replace(old=" ", new="-") + "--" + variant.name,
        args,
        json: variant.args.contains("--json"),
      })
    }
  }
  result
}

///|
fn diff_date(value : String) -> Bool {
  value.length() == 8 && value.to_array().all(fn(c) { c >= '0' && c <= '9' })
}

///|
fn diff_manifest_field(value : @json.Json, name : String) -> @json.Json? {
  match value {
    @json.Json::Object(fields) => fields.get(name)
    _ => None
  }
}

///|
fn diff_string(value : @json.Json?) -> String {
  match value {
    Some(@json.Json::String(text)) => text
    _ => ""
  }
}

///|
fn diff_manifest_usable(manifest : @json.Json) -> Bool {
  let cwd = diff_string(diff_manifest_field(manifest, "cwd"))
  if cwd == "" || !diff_is_directory(cwd) {
    return false
  }
  let env = match diff_manifest_field(manifest, "env") {
    Some(@json.Json::Object(values)) => values
    _ => return false
  }
  if env.is_empty() {
    return false
  }
  for value in env.values() {
    match value {
      @json.Json::String(_) => ()
      _ => return false
    }
  }
  let window = match diff_manifest_field(manifest, "window") {
    Some(value) => value
    None => return false
  }
  if !diff_date(diff_string(diff_manifest_field(window, "since"))) ||
    !diff_date(diff_string(diff_manifest_field(window, "until"))) {
    return false
  }
  let seeded = match diff_manifest_field(manifest, "seeded") {
    Some(@json.Json::Array(values)) => values
    _ => return false
  }
  if seeded.is_empty() {
    return false
  }
  for value in seeded {
    let name = match value {
      @json.Json::String(text) => text
      _ => return false
    }
    let stores = diff_string(env.get(name))
    if stores == "" {
      return false
    }
    let mut found = false
    for store in stores.split(",") {
      if exists(store.trim().to_owned()) {
        found = true
      }
    }
    if !found {
      return false
    }
  }
  true
}

///|
fn diff_manifest(dir : String) -> @json.Json raise {
  let file = diff_path(dir, "golden-env.json")
  if !exists(file) {
    fail("\{dir} is not a golden fixture: golden-env.json is missing")
  }
  let parsed = @json.parse(read_text(file)) catch {
    _ => fail("golden-env.json is not valid JSON")
  }
  if !diff_manifest_usable(parsed) {
    fail(
      "\{dir} is not a usable golden fixture. Pass an empty --fixture directory to export a fresh one.",
    )
  }
  parsed
}

///|
fn diff_fixture(repo : String, dir : String) -> @json.Json raise {
  if !exists(dir) || diff_directory_empty(dir) {
    mkdir(dir)
    progress("exporting golden fixture to " + dir)
    let _ = diff_run_checked(
      "cargo",
      [
        "test",
        "--manifest-path",
        diff_path(repo, "rust/Cargo.toml"),
        "--package",
        "ccusage",
        "--test",
        "golden_matrix",
        "--",
        "--ignored",
        "--exact",
        "export_golden_fixture",
      ],
      ["CCUSAGE_GOLDEN_FIXTURE_DIR=" + dir],
      false,
      repo,
    )
  }
  diff_manifest(dir)
}

///|
fn diff_environment(
  manifest : @json.Json,
  real : Bool,
  pin_clock : Bool,
) -> Array[String] {
  let result : Array[String] = []
  if !real {
    match diff_manifest_field(manifest, "env") {
      Some(@json.Json::Object(values)) =>
        for (key, value) in values {
          if key == "LOG_LEVEL" ||
            key == "COLUMNS" ||
            key == "TZ" ||
            key == "NO_COLOR" {
            continue
          }
          if !pin_clock && key == "CCUSAGE_TEST_NOW" {
            continue
          }
          match value {
            @json.Json::String(text) => result.push(key + "=" + text)
            _ => ()
          }
        }
      _ => ()
    }
  }
  result.push("COLUMNS=200")
  result.push("NO_COLOR=1")
  result.push("TZ=UTC")
  result
}

///|
fn diff_bytes_equal(left : String, right : String) -> Bool {
  left == right
}

///|
fn diff_first_difference(
  reference : DiffRun,
  runs : Array[DiffRun],
  allow_stderr : Bool,
) -> (Int32, Array[String])? {
  for index, run in runs {
    let streams : Array[String] = []
    if reference.code != run.code {
      streams.push("exit")
    }
    if !diff_bytes_equal(reference.stdout, run.stdout) {
      streams.push("stdout")
    }
    if !allow_stderr && !diff_bytes_equal(reference.stderr, run.stderr) {
      streams.push("stderr")
    }
    if !streams.is_empty() {
      return Some((index, streams))
    }
  }
  None
}

///|
fn diff_classify(
  base : Array[DiffRun],
  head : Array[DiffRun],
  allow_stderr : Bool,
) -> DiffVerdict {
  let reference = base[0]
  let prior : Array[DiffRun] = []
  for i = 1; i < base.length(); i = i + 1 {
    prior.push(base[i])
  }
  match diff_first_difference(reference, prior, allow_stderr) {
    Some((index, streams)) =>
      return {
        status: Unstable,
        streams,
        base_index: 0,
        head_index: index + 1,
      }
    None => ()
  }
  match diff_first_difference(reference, head, allow_stderr) {
    Some((index, streams)) =>
      return { status: Different, streams, base_index: 0, head_index: index, }
    None => ()
  }
  if reference.code == 0 {
    { status: Identical, streams: [], base_index: 0, head_index: 0, }
  } else {
    { status: Failed, streams: ["exit"], base_index: 0, head_index: 0, }
  }
}

///|
fn diff_run(
  raw : DiffRaw,
  case_ : DiffCase,
  output_dir : String,
  side : String,
  number : Int32,
) -> DiffRun {
  let directory = diff_path(output_dir, case_.id)
  let prefix = side + "-" + number.to_string()
  {
    label: side + " run " + number.to_string(),
    code: raw.code,
    stdout: raw.stdout,
    stderr: raw.stderr,
    out_path: diff_path(directory, prefix + ".stdout"),
    err_path: diff_path(directory, prefix + ".stderr"),
    error: raw.error,
  }
}

///|
fn diff_save_run(run : DiffRun) -> Unit {
  diff_write_raw(run.out_path, run.stdout)
  diff_write_raw(run.err_path, run.stderr)
}

///|
fn diff_run_batch(
  states : Array[DiffState],
  indices : Array[Int32],
  side : String,
  number : Int32,
  base : String,
  head : String,
  env : Array[String],
  clean : Bool,
  cwd : String,
  output_dir : String,
) -> Unit raise {
  let requests : Array[DiffRequest] = []
  for case_index in indices {
    requests.push({ case_index, side, number, })
  }
  if requests.is_empty() {
    return
  }
  let results = diff_spawn_requests(
    requests, states, base, head, env, clean, cwd,
  )
  for index in 0..<requests.length() {
    let request = requests[index]
    let case_ = states[request.case_index].case_
    let run = diff_run(
      results[index],
      case_,
      output_dir,
      request.side,
      request.number,
    )
    if request.side == "head" {
      states[request.case_index].head.push(run)
    } else {
      states[request.case_index].base.push(run)
    }
  }
}

///|
fn diff_state_error(state : DiffState) -> String {
  for run in state.base {
    if run.error != "" {
      return run.error
    }
  }
  for run in state.head {
    if run.error != "" {
      return run.error
    }
  }
  ""
}

///|
fn diff_classify_state(state : DiffState, allow_stderr : Bool) -> DiffVerdict {
  if diff_state_error(state) != "" {
    return { status: Failed, streams: [], base_index: 0, head_index: 0, }
  }
  diff_classify(state.base, state.head, allow_stderr)
}

///|
fn diff_compare_chunk(
  states : Array[DiffState],
  base : String,
  head : String,
  env : Array[String],
  clean : Bool,
  cwd : String,
  output_dir : String,
  allow_stderr : Bool,
) -> Array[DiffVerdict] raise {
  let indices : Array[Int32] = []
  for i in 0..<states.length() {
    indices.push(i)
  }
  for round in 1..<3 {
    diff_run_batch(
      states, indices, "base", round, base, head, env, clean, cwd, output_dir,
    )
    diff_run_batch(
      states, indices, "head", round, base, head, env, clean, cwd, output_dir,
    )
  }
  let confirm : Array[Int32] = []
  for i in indices {
    let status = diff_classify_state(states[i], allow_stderr).status
    if status == Unstable || status == Different {
      confirm.push(i)
    }
  }
  for round in 3..<6 {
    if confirm.is_empty() {
      break
    }
    diff_run_batch(
      states, confirm, "base", round, base, head, env, clean, cwd, output_dir,
    )
    diff_run_batch(
      states, confirm, "head", round, base, head, env, clean, cwd, output_dir,
    )
  }
  let verdicts : Array[DiffVerdict] = []
  for state in states {
    let verdict = diff_classify_state(state, allow_stderr)
    let any_run_error = diff_state_error(state) != ""
    if verdict.status != Identical && !any_run_error {
      mkdir(diff_path(output_dir, state.case_.id))
      for run in state.base {
        diff_save_run(run)
      }
      for run in state.head {
        diff_save_run(run)
      }
    }
    diff_print(state, verdict)
    verdicts.push(verdict)
  }
  verdicts
}

///|
fn diff_dates(
  real : Bool,
  manifest : @json.Json,
  opts : Options,
) -> (String, String) {
  if !real {
    let window = match diff_manifest_field(manifest, "window") {
      Some(value) => value
      None => @json.Json::null()
    }
    let since = if opt(opts, "since") != "" {
      opt(opts, "since")
    } else {
      diff_string(diff_manifest_field(window, "since"))
    }
    let until = if opt(opts, "until") != "" {
      opt(opts, "until")
    } else {
      diff_string(diff_manifest_field(window, "until"))
    }
    return (since, until)
  }
  let dates = diff_utc_dates()
  (dates[0], dates[1])
}

///|
fn diff_output_dir(configured : String) -> String raise {
  if configured == "" {
    return temp_dir("ccusage-diff-refs.")
  }
  let root = absolute(configured)
  mkdir(root)
  temp_dir(diff_path(root, "comparison-"))
}

///|
fn diff(opts : Options) -> Int32 raise {
  let real = has(opts, "real")
  if has(opts, "fixture") && real {
    fail("--real and --fixture are mutually exclusive")
  }
  if opts.refs.length() != 2 {
    fail("Pass exactly two git refs or ccusage binary paths: <base> <head>")
  }
  let fixture_dir = if real {
    ""
  } else if opt(opts, "fixture") != "" {
    absolute(opt(opts, "fixture"))
  } else {
    temp_dir("ccusage-diff-fixture.")
  }
  let own_fixture = !real && opt(opts, "fixture") == ""
  defer (if own_fixture { remove_tree(fixture_dir) })
  let manifest = if real {
    @json.Json::null()
  } else {
    diff_fixture(
      checked(["git", "rev-parse", "--show-toplevel"]).trim().to_owned(),
      fixture_dir,
    )
  }
  let variants = resolve_variants(opts, true)
  if variants.length() != 2 {
    fail("diff-refs expected one base and one head binary")
  }
  let base = variants[0].bin
  let head = variants[1].bin
  let pin = variants[0].feature != "" && variants[1].feature != ""
  if !real &&
    !pin &&
    diff_string(
      diff_manifest_field(
        diff_manifest_field(manifest, "env").unwrap_or(@json.Json::null()),
        "CCUSAGE_TEST_NOW",
      ),
    ) !=
    "" {
    progress(
      "one or both binaries cannot use CCUSAGE_TEST_NOW, so comparison runs under the wall clock",
    )
  }
  let env = diff_environment(manifest, real, pin)
  let cwd = if real {
    ""
  } else {
    diff_string(diff_manifest_field(manifest, "cwd"))
  }
  let (since, until) = diff_dates(real, manifest, opts)
  let cases = diff_command_plan(diff_report_commands(head), since, until, real)
  if cases.is_empty() {
    fail("No report commands found")
  }
  progress(
    "comparing " +
    cases.length().to_string() +
    " commands: base " +
    base +
    ", head " +
    head +
    (if real {
      " (real local logs)"
    } else {
      " (golden fixture " + fixture_dir + ")"
    }),
  )
  let output_dir = diff_output_dir(opt(opts, "output-dir"))
  let counts : Map[DiffStatus, Int32] = Map([])
  counts[Identical] = 0
  counts[Different] = 0
  counts[Unstable] = 0
  counts[Failed] = 0
  let jobs = @string.parse_int(opt(opts, "jobs"))
  let allow_stderr = has(opts, "allow-stderr-diff")
  let mut start = 0
  while start < cases.length() {
    let end = if start + jobs < cases.length() {
      start + jobs
    } else {
      cases.length()
    }
    let states : Array[DiffState] = []
    for i in start..<end {
      let case_ = cases[i]
      states.push({ case_, base: [], head: [], })
    }
    let verdicts = diff_compare_chunk(
      states,
      base,
      head,
      env,
      !real,
      cwd,
      output_dir,
      allow_stderr,
    )
    for verdict in verdicts {
      counts[verdict.status] = counts.get(verdict.status).unwrap_or(0) + 1
    }
    start = end
  }
  println("")
  println("| Commands run | Identical | Different | Unstable | Failed |")
  println("| --- | --- | --- | --- | --- |")
  println(
    "| " +
    cases.length().to_string() +
    " | " +
    counts[Identical].to_string() +
    " | " +
    counts[Different].to_string() +
    " | " +
    counts[Unstable].to_string() +
    " | " +
    counts[Failed].to_string() +
    " |",
  )
  if counts[Identical] == cases.length() {
    remove_tree(output_dir)
  } else {
    println("\nSaved outputs: " + output_dir)
  }
  if counts[Unstable] > 0 || counts[Failed] > 0 {
    return 2
  }
  if counts[Different] > 0 {
    return 1
  }
  0
}
