///|
struct Output {
  code : Int32
  out : String
  err : String
}

///|
extern "js" fn spawn(argv : FixedArray[String]) -> FixedArray[String] =
  #| ([file, ...args]) => {
  #|   const p = process.getBuiltinModule("child_process").spawnSync(file, args, {
  #|     encoding: "utf8", maxBuffer: 256 * 1024 * 1024, stdio: ["ignore","pipe","pipe"]
  #|   });
  #|   return [String(p.status ?? 127), p.stdout ?? "", p.error?.message ?? p.stderr ?? ""];
  #| }

///|
fn run(argv : Array[String]) -> Output {
  let parts = spawn(FixedArray::makei(argv.length(), i => argv[i]))
  let code = @string.parse_int(parts[0]) catch { _ => 127 }
  { code, out: parts[1], err: parts[2], }
}

///|
fn checked(argv : Array[String]) -> String raise {
  let p = run(argv)
  guard p.code == 0 else { fail("\{argv[0]} failed (\{p.code}): \{p.err}") }
  p.out
}

///|
extern "js" fn absolute(path : String) -> String =
  #| path => process.getBuiltinModule("path").resolve(path.replace(/^~(?=\/|$)/,process.getBuiltinModule("os").homedir()))

///|
extern "js" fn exists(path : String) -> Bool =
  #| path => process.getBuiltinModule("fs").existsSync(path)

///|
extern "js" fn remove_tree(path : String) -> Unit =
  #| path => process.getBuiltinModule("fs").rmSync(path,{recursive:true,force:true})

///|
extern "js" fn fs_call(
  op : String,
  path : String,
  text : String,
) -> FixedArray[String] =
  #| (op, path, text) => {
  #|   const fs = process.getBuiltinModule("fs");
  #|   try {
  #|     switch (op) {
  #|       case "temp": return [fs.mkdtempSync(process.getBuiltinModule("path").resolve(process.getBuiltinModule("os").tmpdir(), path))];
  #|       case "read": return [fs.readFileSync(path,"utf8")];
  #|       case "write": fs.writeFileSync(path,text); return [""];
  #|       case "mkdir": fs.mkdirSync(path,{recursive:true}); return [""];
  #|       case "size": return [String(fs.statSync(path).size)];
  #|       case "files": {
  #|         const results = [""], todo = [path];
  #|         while(todo.length){
  #|           for(const entry of fs.readdirSync(todo.pop(),{withFileTypes:true})){
  #|             const file = process.getBuiltinModule("path").join(entry.parentPath,entry.name);
  #|             if(entry.isDirectory()) todo.push(file);
  #|             if(entry.isFile()){
  #|               const info = fs.statSync(file);
  #|               results.push(process.getBuiltinModule("path").relative(path,file), String(info.size), String(info.mtimeMs));
  #|             }
  #|           }
  #|         }
  #|         return results;
  #|       }
  #|     }
  #|   } catch(e) {return ["",e.message]}
  #| }

///|
fn fs_result(
  op : String,
  path : String,
  text~ : String = "",
) -> Array[String] raise {
  let result = fs_call(op, path, text)
  if result.length() == 2 {
    fail(result[1])
  }
  result.iter().collect()
}

///|
fn temp_dir(prefix : String) -> String raise {
  fs_result("temp", prefix)[0]
}

///|
fn mkdir(path : String) -> Unit raise {
  ignore(fs_result("mkdir", path))
}

///|
fn read_text(path : String) -> String raise {
  fs_result("read", path)[0]
}

///|
fn write_text(path : String, text : String) -> Unit raise {
  ignore(fs_result("write", path, text~))
}

///|
fn file_bytes(path : String) -> Int64 raise {
  @string.parse_int64(fs_result("size", path)[0])
}

///|
fn inventory(path : String) -> (Stats, Array[Double]) raise {
  let entries = fs_result("files", path)
  let mut bytes = 0L
  let times = []
  for i = 1; i < entries.length(); i = i + 3 {
    bytes += @string.parse_int64(entries[i + 1])
    if entries[i].has_suffix(".jsonl") {
      times.push(@string.parse_double(entries[i + 2]))
    }
  }
  ({ bytes, files: entries.length() / 3, }, times)
}

///|
fn stats(path : String) -> Stats raise {
  inventory(path).0
}

///|
extern "js" fn stdout(text : String) -> Unit =
  #| text => process.stdout.write(text)

///|
extern "js" fn stderr(text : String) -> Unit =
  #| text => process.stderr.write(text + "\n")

///|
extern "js" fn github_actions() -> Bool =
  #| () => "GITHUB_ACTIONS" in process.env

///|
fn progress(text : String) -> Unit {
  stderr("[ccusage-perf] \{text}")
}

///|
fn write_report(opts : Options, text : String) -> Unit raise {
  if has(opts, "output") {
    write_text(absolute(opt(opts, "output")), text)
  } else {
    stdout(text)
  }
}

///|
fn fixture_env(
  claude : String,
  codex : String,
  grok : String,
  home : String,
) -> Array[String] {
  let env = [
    "HOME=\{home}",
    "COLUMNS=200",
    "LOG_LEVEL=0",
    "NO_COLOR=1",
    "TZ=UTC",
  ]
  if claude != "" {
    env.push("CLAUDE_CONFIG_DIR=\{claude}")
  }
  if codex != "" {
    env.push("CODEX_HOME=\{codex}")
  }
  if grok != "" {
    env.push("GROK_HOME=\{grok}")
  }
  env
}

///|
fn default_commands() -> Array[String] {
  ["claude daily", "claude session", "codex daily", "daily"]
}
