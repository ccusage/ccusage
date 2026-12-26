///|
fn diff_test_run(
  label : String,
  code : Int32,
  stdout : String,
  stderr : String,
) -> DiffRun {
  { label, code, stdout, stderr, out_path: "", err_path: "", error: "", }
}

///|
test "diff classification accepts matching reports" {
  let a = diff_test_run("base", 0, "report", "")
  let b = diff_test_run("head", 0, "report", "")
  assert_eq(diff_classify([a, a], [b, b], false).status, Identical)
}

///|
test "diff classification detects an unstable reference" {
  let a = diff_test_run("base-1", 0, "first", "")
  let b = diff_test_run("base-2", 0, "second", "")
  let h = diff_test_run("head", 0, "second", "")
  let verdict = diff_classify([a, b], [h, h], false)
  assert_eq(verdict.status, Unstable)
  assert_eq(verdict.base_index, 0)
  assert_eq(verdict.head_index, 1)
  assert_eq(verdict.streams, ["stdout"])
}

///|
test "diff classification detects output changes" {
  let a = diff_test_run("base", 0, "one", "")
  let b = diff_test_run("head", 0, "two", "")
  let verdict = diff_classify([a, a], [b, b], false)
  assert_eq(verdict.status, Different)
  assert_eq(verdict.streams, ["stdout"])
}

///|
test "diff classification can ignore stderr" {
  let a = diff_test_run("base", 0, "same", "")
  let b = diff_test_run("head", 0, "same", "noise")
  assert_eq(diff_classify([a, a], [b, b], true).status, Identical)
  assert_eq(diff_classify([a, a], [b, b], false).streams, ["stderr"])
}

///|
test "diff classification reports matching command failures" {
  let a = diff_test_run("base", 3, "", "failed")
  let b = diff_test_run("head", 3, "", "failed")
  let verdict = diff_classify([a, a], [b, b], false)
  assert_eq(verdict.status, Failed)
  assert_eq(verdict.streams, ["exit"])
}

///|
test "diff command plan covers report output variants" {
  let cases = diff_command_plan(["claude daily"], "20260101", "20260131", false)
  assert_eq(cases.length(), 7)
  assert_eq(cases[1].args, ["claude", "daily", "--offline", "--timezone", "UTC"])
  assert_eq(cases[3].args, [
    "claude", "daily", "--offline", "--timezone", "UTC", "--json", "--since", "20260101",
    "--until", "20260131",
  ])
  assert_eq(cases[6].args.contains("Asia/Tokyo"), true)
}

///|
test "real diff plans only end-date windows" {
  let cases = diff_command_plan(["claude daily"], "20260101", "20260131", true)
  let window = cases[3].args
  assert_eq(window[window.length() - 4:], [
    "--since", "20260101", "--until", "20260131",
  ])
  let real = cases[0].args
  assert_eq(real[real.length() - 2:], ["--until", "20260131"])
}

///|
test "date validation rejects malformed bounds" {
  assert_eq(diff_date("20260101"), true)
  assert_eq(diff_date("20260231"), true)
  assert_eq(diff_date("2026-01-01"), false)
  assert_eq(diff_date("2026010x"), false)
  assert_eq(diff_date(""), false)
}

///|
test "help command parser stops after the command section" {
  let commands = diff_help_commands(
    "USAGE\nCOMMANDS:\n  daily  Show usage\n  telemetry  Manage\n\nOPTIONS:\n  --json",
  )
  assert_eq(commands, ["daily", "telemetry"])
}

///|
test "report command names are restricted to usage reports" {
  assert_eq(diff_is_report("daily"), true)
  assert_eq(diff_is_report("weekly"), true)
  assert_eq(diff_is_report("telemetry"), false)
  assert_eq(diff_is_report("statusline"), false)
}

///|
test "child process results preserve exit code and both streams" {
  let raw = diff_raw(
    "/bin/sh",
    ["-c", "printf output; printf warning >&2; exit 3"],
    [],
    true,
    "",
  )
  assert_eq(raw.code, 3)
  assert_eq(raw.stdout, "output")
  assert_eq(raw.stderr, "warning")
  assert_eq(raw.error, "")
}

///|
test "clean child environments retain explicit fixture values" {
  let raw = diff_raw(
    "/bin/sh",
    ["-c", "printf %s \"$CCUSAGE_TEST_NOW:$TZ\""],
    ["CCUSAGE_TEST_NOW=20260101", "TZ=UTC"],
    true,
    "",
  )
  assert_eq(raw.stdout, "20260101:UTC")
}

///|
test "golden runs pin the clock only if both builds support it" {
  let manifest = @json.parse(
    "{\"env\":{\"CCUSAGE_TEST_NOW\":\"20260101\",\"LOG_LEVEL\":\"4\"}}",
  )
  assert_true(
    diff_environment(manifest, false, true).contains(
      "CCUSAGE_TEST_NOW=20260101",
    ),
  )
  assert_true(
    !diff_environment(manifest, false, false).contains(
      "CCUSAGE_TEST_NOW=20260101",
    ),
  )
  assert_true(!diff_environment(manifest, false, true).contains("LOG_LEVEL=4"))
}

///|
test "repeated comparisons keep prior evidence" {
  let root = temp_dir("moon-output.")
  defer remove_tree(root)
  let first = diff_output_dir(root)
  write_text(diff_path(first, "saved"), "evidence")
  let second = diff_output_dir(root)
  assert_true(first != second)
  assert_eq(read_text(diff_path(first, "saved")), "evidence")
}
