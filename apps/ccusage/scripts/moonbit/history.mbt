///|
extern "js" fn history_file_sha256(path : String) -> String =
  #| (path) => {
  #|   const fs = process.getBuiltinModule("fs");
  #|   const crypto = process.getBuiltinModule("crypto");
  #|   return crypto.createHash("sha256").update(fs.readFileSync(path)).digest("hex");
  #| }

///|
extern "js" fn history_is_file(path : String) -> Bool =
  #| (path) => {
  #|   const fs = process.getBuiltinModule("fs");
  #|   try { return fs.statSync(path).isFile(); } catch { return false; }
  #| }

///|
extern "js" fn history_copy_executable(
  source : String,
  target : String,
) -> Unit =
  #| (source, target) => {
  #|   const fs = process.getBuiltinModule("fs");
  #|   fs.copyFileSync(source, target);
  #|   fs.chmodSync(target, fs.statSync(source).mode);
  #| }

///|
extern "js" fn history_rename(source : String, target : String) -> Unit =
  #| (source, target) => process.getBuiltinModule("fs").renameSync(source, target)

///|
extern "js" fn history_lock_acquire(path : String) -> Bool =
  #| (path) => {
  #|   const fs = process.getBuiltinModule("fs");
  #|   const atomics = new Int32Array(new SharedArrayBuffer(4));
  #|   const end = Date.now() + 600000;
  #|   for (;;) {
  #|     try { const fd = fs.openSync(path, "wx"); fs.writeSync(fd, String(process.pid)); fs.closeSync(fd); return true; }
  #|     catch (error) {
  #|       if (!error || error.code !== "EEXIST") throw error;
  #|       try {
  #|         const pid = Number(fs.readFileSync(path, "utf8"));
  #|         if (Number.isInteger(pid) && pid > 0) {
  #|           try { process.kill(pid, 0); } catch (probe) {
  #|             if (probe && probe.code === "ESRCH") { fs.unlinkSync(path); continue; }
  #|           }
  #|         }
  #|       } catch {}
  #|       if (Date.now() >= end) return false;
  #|       Atomics.wait(atomics, 0, 0, 25);
  #|     }
  #|   }
  #| }

///|
extern "js" fn history_lock_release(path : String) -> Unit =
  #| (path) => {
  #|   const fs = process.getBuiltinModule("fs");
  #|   try { fs.unlinkSync(path); } catch (error) { if (error.code !== "ENOENT") throw error; }
  #| }

///|
extern "js" fn history_join(left : String, right : String) -> String =
  #| (left, right) => process.getBuiltinModule("path").join(left, right)

///|
extern "js" fn history_parent(path : String) -> String? =
  #| path => process.getBuiltinModule("path").dirname(path)

///|
fn history_resolve_commit(repo : String, reference : String) -> String raise {
  checked([
    "git",
    "-C",
    repo,
    "rev-parse",
    "--verify",
    "--quiet",
    reference + "^{commit}",
  ])
  .trim()
  .to_owned()
}

///|
fn history_optional_git_show(
  repo : String,
  commit : String,
  path : String,
) -> String {
  let result = run(["git", "-C", repo, "show", commit + ":" + path])
  if result.code == 0 {
    result.out
  } else {
    ""
  }
}

///|
fn history_declares_test_clock(text : String) -> Bool {
  for line in text.split("\n") {
    let line = line.trim()
    match line.split_once("=") {
      Some((key, _)) => if key.trim().to_owned() == "test-clock" { return true }
      None => ()
    }
  }
  false
}

///|
fn history_clock_feature(repo : String, commit : String) -> String {
  if history_declares_test_clock(
      history_optional_git_show(repo, commit, "rust/crates/ccusage/Cargo.toml"),
    ) {
    return "test-clock"
  }
  if history_declares_test_clock(
      history_optional_git_show(
        repo, commit, "rust/crates/ccusage-core/Cargo.toml",
      ),
    ) {
    return "ccusage-core/test-clock"
  }
  ""
}

///|
fn history_build_key(commit : String, feature : String) -> String {
  if feature == "" {
    return commit
  }
  commit + "+" + feature.replace(old="/", new="-")
}

///|
fn history_is_archived_rollout(path : String) -> Bool {
  path.has_prefix("archived_sessions/") &&
  (path.has_suffix(".jsonl") || path.has_suffix(".jsonl.zst"))
}

///|
fn history_is_compressed_rollout(path : String) -> Bool {
  (path.has_prefix("archived_sessions/") || path.has_prefix("sessions/")) &&
  path.has_suffix(".jsonl.zst")
}

///|
fn history_reads_input_class(
  repo : String,
  variant : Variant,
  commit : String,
) -> Bool {
  if variant.commit == "" {
    return false
  }
  run(["git", "-C", repo, "merge-base", "--is-ancestor", commit, variant.commit]).code ==
  0
}

///|
fn history_codex_layout(
  repo : String,
  variants : Array[Variant],
  custom_dir : String,
) -> (String, String, String, String) raise {
  let archived_commit = "a9b12c43ac608d308bb4a2c5f5673dc6b9e530c1"
  let zstd_commit = "44a3aa84e84cbc1afa40dab3f2849e03e9a9b054"
  let archived_skipped : Array[String] = []
  let zstd_skipped : Array[String] = []
  for variant in variants {
    if !history_reads_input_class(repo, variant, archived_commit) {
      archived_skipped.push(variant.label)
    }
    if !history_reads_input_class(repo, variant, zstd_commit) {
      zstd_skipped.push(variant.label)
    }
  }
  if archived_skipped.is_empty() && zstd_skipped.is_empty() {
    return ("current", "", "", "")
  }
  let reasons : Array[String] = []
  if !archived_skipped.is_empty() {
    reasons.push(
      archived_skipped.join(", ") +
      " cannot read archived sessions (added in #1230)",
    )
  }
  if !zstd_skipped.is_empty() {
    reasons.push(
      zstd_skipped.join(", ") +
      " cannot read zstd-compressed rollouts (added in #1890)",
    )
  }
  let details = reasons.join("; ")
  let real_warning = "⚠️ **Warning:** in local logs, " +
    details +
    ", so Codex and unified rows across those changes compare different input.\n\n"
  if custom_dir == "" {
    return (
      "legacy",
      "Note: " +
      details +
      ". The Codex fixture therefore uses the legacy layout: every rollout uncompressed under `sessions/`, which every ref reads in full.",
      "",
      real_warning,
    )
  }
  let mut archived_present = false
  let mut zstd_present = false
  let entries = fs_result("files", custom_dir)
  for i = 1; i < entries.length(); i = i + 3 {
    let path = entries[i]
    if history_is_archived_rollout(path) {
      archived_present = true
    }
    if history_is_compressed_rollout(path) {
      zstd_present = true
    }
  }
  let custom_details : Array[String] = []
  if archived_present && !archived_skipped.is_empty() {
    custom_details.push(
      archived_skipped.join(", ") +
      " cannot read archived sessions (added in #1230)",
    )
  }
  if zstd_present && !zstd_skipped.is_empty() {
    custom_details.push(
      zstd_skipped.join(", ") +
      " cannot read zstd-compressed rollouts (added in #1890)",
    )
  }
  let warning = if custom_details.is_empty() {
    ""
  } else {
    "⚠️ **Warning:** the custom Codex fixture contains input some refs skip: " +
    custom_details.join("; ") +
    ". Those refs read less input, so their Codex and unified rows are not comparable. Omit both fixture options to get a fixture every ref reads."
  }
  ("custom", "", warning, real_warning)
}

///|
fn history_fixture_paths(
  cache : String,
  size_mib : String,
  layout : String,
  hash : String,
) -> (String, String, String) {
  let size_key = if size_mib == "" { "profiled" } else { size_mib }
  let root = history_join(
    history_join(cache, "fixture"),
    size_key + "-" + layout + "-" + hash[:12].to_owned(),
  )
  (
    history_join(root, "claude"),
    history_join(root, "codex"),
    history_join(root, "grok"),
  )
}

///|
fn history_ensure_fixture(
  repo : String,
  cache : String,
  size_mib : String,
  layout : String,
) -> (String, String, String) raise {
  let generator = history_join(
    repo, "apps/ccusage/scripts/generate-large-fixture.ts",
  )
  let hash = history_file_sha256(generator)[:12].to_owned()
  let (claude, codex, grok) = history_fixture_paths(
    cache, size_mib, layout, hash,
  )
  let fixture_root = history_parent(claude).unwrap_or(".")
  let done = history_join(fixture_root, ".complete")
  let lock = fixture_root + ".moonbit.lock"
  mkdir(history_parent(fixture_root).unwrap_or("."))
  guard history_lock_acquire(lock) else {
    fail("Timed out waiting for fixture cache lock: " + lock)
  }
  defer history_lock_release(lock)
  if !exists(done) {
    if exists(fixture_root) {
      remove_tree(fixture_root)
    }
    progress(
      "generating " +
      (if size_mib == "" { "real-sized" } else { size_mib + " MiB" }) +
      " fixtures in " +
      fixture_root,
    )
    let argv : Array[String] = [
      generator, "--output-dir", claude, "--codex-output-dir", codex, "--grok-output-dir",
      grok, "--codex-layout", layout,
    ]
    if size_mib != "" {
      argv.push("--size-mib")
      argv.push(size_mib)
      argv.push("--codex-size-mib")
      argv.push(size_mib)
      argv.push("--grok-size-mib")
      argv.push(size_mib)
    }
    ignore(checked(argv))
    write_text(done, "")
  }
  (claude, codex, grok)
}

///|
fn history_build_cached_variant(
  repo : String,
  cache : String,
  worktree : String,
  commit : String,
  feature : String,
) -> String raise {
  let key = history_build_key(commit, feature)
  let bin = history_join(
    history_join(cache, "bin"),
    history_join(key, "ccusage"),
  )
  if history_is_file(bin) {
    return bin
  }
  let lock = history_join(cache, "moonbit-build.lock")
  guard history_lock_acquire(lock) else {
    fail("Timed out waiting for build cache lock: " + lock)
  }
  defer history_lock_release(lock)
  if history_is_file(bin) {
    return bin
  }
  if !exists(worktree) {
    ignore(
      checked([
        "git", "-C", repo, "worktree", "add", "--detach", "--quiet", worktree, commit,
      ]),
    )
  }
  ignore(
    checked(["git", "-C", worktree, "checkout", "--detach", "--quiet", commit]),
  )
  progress("building " + key)
  let argv : Array[String] = [
    "env",
    "CARGO_TARGET_DIR=" + history_join(cache, "target"),
    "cargo",
    "build",
    "--manifest-path",
    history_join(worktree, "rust/Cargo.toml"),
    "--release",
    "-p",
    "ccusage",
    "--bin",
    "ccusage",
  ]
  if feature != "" {
    argv.push("--features")
    argv.push(feature)
  }
  ignore(checked(argv))
  mkdir(history_parent(bin).unwrap_or(cache))
  let partial = bin + ".partial"
  history_copy_executable(
    history_join(history_join(cache, "target"), "release/ccusage"),
    partial,
  )
  history_rename(partial, bin)
  bin
}

///|
fn resolve_variants(opts : Options, pin_clock : Bool) -> Array[Variant] raise {
  let repo = checked(["git", "rev-parse", "--show-toplevel"]).trim().to_owned()
  let configured_cache = opt(opts, "cache-dir")
  let cache = if configured_cache == "" {
    history_join(repo, "rust/target/bench-history")
  } else {
    absolute(configured_cache)
  }
  mkdir(cache)
  let scratch = temp_dir("ccusage-bench-src.")
  let worktree = history_join(scratch, "src")
  defer {
    if exists(worktree) {
      let _ = run(["git", "-C", repo, "worktree", "remove", "--force", worktree])
    }
    remove_tree(scratch)
  }
  let variants : Array[Variant] = []
  for reference in opts.refs {
    if history_is_file(reference) {
      variants.push({
        label: reference,
        bin: absolute(reference),
        commit: "",
        feature: "",
      })
      continue
    }
    let commit = history_resolve_commit(repo, reference)
    let feature = if pin_clock {
      history_clock_feature(repo, commit)
    } else {
      ""
    }
    let bin = history_build_cached_variant(
      repo, cache, worktree, commit, feature,
    )
    variants.push({ label: reference, bin, commit, feature, })
  }
  variants
}

///|
fn history_commands(opts : Options) -> Array[String] {
  let configured = opt(opts, "commands")
  if configured == "" {
    return default_commands()
  }
  configured.split(",").map(fn(command) { command.trim().to_owned() }).collect()
}

///|
fn history_section(
  title : String,
  variants : Array[Variant],
  env : Array[String],
  clean : Bool,
  commands : Array[String],
  opts : Options,
) -> String raise {
  let sections : Array[String] = []
  for command in commands {
    let result = measure(variants, command, env, clean, opts, title)
    sections.push(history_table(result, variants, opts))
  }
  "## " + title + "\n\n" + sections.join("\n\n") + "\n\n"
}

///|
fn history(opts : Options) -> Int32 raise {
  let repo = checked(["git", "rev-parse", "--show-toplevel"]).trim().to_owned()
  let configured_cache = opt(opts, "cache-dir")
  let cache = if configured_cache == "" {
    history_join(repo, "rust/target/bench-history")
  } else {
    absolute(configured_cache)
  }
  mkdir(cache)
  let variants = resolve_variants(opts, false)
  let configured_claude = opt(opts, "fixture-dir")
  let configured_codex = opt(opts, "codex-fixture-dir")
  let configured_grok = opt(opts, "grok-fixture-dir")
  let custom_claude = if configured_claude == "" {
    ""
  } else {
    absolute(configured_claude)
  }
  let custom_codex = if configured_codex == "" {
    ""
  } else {
    absolute(configured_codex)
  }
  let custom_grok = if configured_grok == "" {
    ""
  } else {
    absolute(configured_grok)
  }
  let (layout, compatibility_note, compatibility_warning, real_warning) = history_codex_layout(
    repo, variants, custom_codex,
  )
  let (claude, codex, grok) = if custom_claude != "" {
    (custom_claude, custom_codex, custom_grok)
  } else {
    history_ensure_fixture(repo, cache, opt(opts, "size-mib"), layout)
  }
  let commands = history_commands(opts)
  let home = temp_dir("ccusage-perf-home.")
  defer remove_tree(home)
  let env = fixture_env(claude, codex, grok, home)
  let claude_stats = stats(claude)
  let codex_stats = stats(codex)
  let grok_stats = if grok == "" { None } else { Some(stats(grok)) }
  let grok_summary = match grok_stats {
    Some(value) =>
      "; Grok " +
      format_data_size(value.bytes) +
      ", " +
      value.files.to_string() +
      " files"
    None => ""
  }
  let title = "Synthetic fixture (Claude " +
    format_data_size(claude_stats.bytes) +
    ", " +
    claude_stats.files.to_string() +
    " files; Codex " +
    format_data_size(codex_stats.bytes) +
    ", " +
    codex_stats.files.to_string() +
    " files" +
    grok_summary +
    ")"
  let text = "# ccusage performance history\n\n" +
    (if compatibility_warning != "" {
      compatibility_warning + "\n\n"
    } else {
      ""
    }) +
    (if compatibility_note != "" { compatibility_note + "\n\n" } else { "" }) +
    opts.runs.to_string() +
    " interleaved rounds after " +
    opts.warmup.to_string() +
    " warmup rounds; cells show median (min–max); ratios are this ref / previous ref per round.\n\n" +
    history_section(title, variants, env, true, commands, opts)
  let full = if has(opts, "real") {
    let local_env : Array[String] = [
      "LOG_LEVEL=0", "COLUMNS=200", "NO_COLOR=1", "TZ=UTC",
    ]
    text +
    real_warning +
    history_section("Local logs", variants, local_env, false, commands, opts)
  } else {
    text
  }
  write_report(opts, full)
  0
}

///|
test "history ref builds are isolated by the requested clock feature" {
  assert_eq(history_build_key("abc", ""), "abc")
  assert_eq(history_build_key("abc", "test-clock"), "abc+test-clock")
  assert_eq(
    history_build_key("abc", "ccusage-core/test-clock"),
    "abc+ccusage-core-test-clock",
  )
  assert_true(history_declares_test_clock("[features]\ntest-clock = []\n"))
  assert_true(
    !history_declares_test_clock("[features]\ntest-clock-extra = []\n"),
  )
}

///|
test "Codex fixture selection detects the input layouts old refs skip" {
  let variant : Variant = { label: "v1", bin: "/v1", commit: "", feature: "", }
  let fixture = temp_dir("moon-history-codex.")
  defer remove_tree(fixture)
  let archived = history_join(fixture, "archived_sessions/2026/04.jsonl")
  let current = history_join(fixture, "sessions/2026/05.jsonl.zst")
  mkdir(history_parent(archived).unwrap_or(fixture))
  mkdir(history_parent(current).unwrap_or(fixture))
  write_text(archived, "")
  write_text(current, "")
  let (layout, _, warning, _) = history_codex_layout(
    "/repo",
    [variant],
    fixture,
  )
  assert_eq(layout, "custom")
  assert_true(warning.contains("cannot read archived sessions"))
  assert_true(warning.contains("cannot read zstd-compressed rollouts"))
  assert_true(history_is_archived_rollout("archived_sessions/2026/04.jsonl"))
  assert_true(history_is_compressed_rollout("sessions/2026/04.jsonl.zst"))
  assert_true(!history_is_compressed_rollout("sessions/2026/04.jsonl"))
}
