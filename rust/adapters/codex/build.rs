use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
};

fn main() -> io::Result<()> {
    // NOTE(2026-12-25): Adapter crates share a fixed package version. Changes to model routing or usage decoding must invalidate archived records even in development builds.
    let mut revision = DefaultHasher::new();
    for input in [
        "../../Cargo.lock",
        "../../crates/ccusage-core/src/date_utils.rs",
        "../../crates/ccusage-core/src/date_utils/time_math.rs",
        "../../crates/ccusage-core/src/fast.rs",
        "../../crates/ccusage-core/src/types.rs",
        "../common/src/json.rs",
        "../common/src/jsonl.rs",
        "../common/src/jsonl/encoding.rs",
        "../common/src/jsonl/lenient.rs",
        "../common/src/timestamps.rs",
        "src/parser.rs",
        "src/parser/cache.rs",
        "src/parser/cache/limits.rs",
        "src/parser/cache/wire.rs",
        "src/parser/exec.rs",
        "src/parser/model.rs",
        "src/parser/replay_filter.rs",
        "src/parser/timestamp.rs",
        "src/parser/usage.rs",
        "src/reader.rs",
        "src/replay.rs",
        "src/session_id.rs",
        "src/speed.rs",
        "src/types.rs",
        "src/types/wire.rs",
    ] {
        println!("cargo:rerun-if-changed={input}");
        input.hash(&mut revision);
        fs::read(input)?.hash(&mut revision);
    }
    println!(
        "cargo:rustc-env=CCUSAGE_ROLLOUT_REVISION={:016x}",
        revision.finish()
    );
    Ok(())
}
