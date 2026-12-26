///|
fn show_diff(left : String, right : String, json : Bool) -> Unit raise {
  let mut paths = [left, right]
  if json {
    let a = run(["jq", "-S", ".", left])
    let b = run(["jq", "-S", ".", right])
    if a.code == 0 && b.code == 0 && a.out != b.out {
      paths = [left + ".sorted.json", right + ".sorted.json"]
      write_text(paths[0], a.out)
      write_text(paths[1], b.out)
    }
  }
  let result = run(["diff", "-u", ..paths])
  if result.code > 1 {
    fail(result.err)
  }
  let lines = result.out.trim_end().split("\n").collect()
  for i, line in lines {
    if i == 40 {
      println("... (\{lines.length()-40} more lines)")
      break
    }
    println(line)
  }
}

///|
fn diff_print(state : DiffState, verdict : DiffVerdict) -> Unit raise {
  let tag = match verdict.status {
    Identical => "PASS    "
    Different => "FAIL    "
    Unstable => "UNSTABLE"
    Failed => "ERROR   "
  }
  println(tag + " " + state.case_.args.join(" "))
  let error = diff_state_error(state)
  if error != "" {
    println("  comparison could not run (\{error})")
  }
  if verdict.streams.is_empty() {
    return
  }
  let unstable = verdict.status == Unstable
  let left = state.base[verdict.base_index]
  let right = if unstable {
    state.base[verdict.head_index]
  } else {
    state.head[verdict.head_index]
  }
  for stream in verdict.streams {
    if stream == "exit" {
      println(
        "  exit code: \{left.label}=\{left.code}, \{right.label}=\{right.code}",
      )
    } else {
      let a = if stream == "stdout" { left.out_path } else { left.err_path }
      let b = if stream == "stdout" { right.out_path } else { right.err_path }
      println("  \{stream} differs:\n    \{a}\n    \{b}")
      show_diff(a, b, state.case_.json && stream == "stdout")
    }
  }
}
