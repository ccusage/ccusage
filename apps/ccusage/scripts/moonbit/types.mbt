///|
struct Options {
  values : Map[String, String]
  refs : Array[String]
  runs : Int32
  warmup : Int32
  threshold : Double
  wall_threshold : Double
}

///|
fn opt(opts : Options, key : String) -> String {
  opts.values.get(key).unwrap_or("")
}

///|
fn has(opts : Options, key : String) -> Bool {
  opts.values.contains(key)
}

///|
struct Variant {
  label : String
  bin : String
  commit : String
  feature : String
}

///|
struct Stats {
  bytes : Int64
  files : Int32
}

///|
struct Sample {
  wall : Double
  cpu : Double
  rss : Double
  instructions : Double?
}

///|
struct Measurement {
  command : String
  samples : Array[Array[Sample]]
  label : String
  fork : Bool
}

///|
struct Shape {
  label : String
  description : String
  stats : Stats?
}

///|
struct Context {
  claude : Stats
  codex : Stats
  grok : Stats?
  shapes : Array[Shape]
  base_size : Int64?
  head_size : Int64?
}
