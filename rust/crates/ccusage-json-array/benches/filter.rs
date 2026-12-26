use std::{hint::black_box, time::Instant};

use ccusage_json_array::select;
use serde_json::Value;

fn keep(row: &Value) -> bool {
    row.get("role").and_then(Value::as_str) == Some("assistant")
}

fn collect_first(input: &str) -> Vec<(usize, Value)> {
    serde_json::from_str::<Vec<Value>>(input)
        .expect("valid fixture")
        .into_iter()
        .enumerate()
        .filter(|(_, row)| keep(row))
        .collect()
}

fn select_during_read(input: &str) -> Vec<(usize, Value)> {
    select(input, keep).expect("valid fixture")
}

fn measure(input: &str, run: fn(&str) -> Vec<(usize, Value)>) -> u128 {
    let start = Instant::now();
    for _ in 0..4 {
        black_box(run(black_box(input)));
    }
    start.elapsed().as_micros() / 4
}

fn main() {
    for (label, size, count, stride) in [
        ("tiny", 64, 128, 2),
        ("wide", 32768, 256, 2),
        ("sparse", 2048, 2048, 20),
        ("all kept", 128, 4096, 1),
    ] {
        let user = format!(r#"{{"role":"user","content":"{}"}}"#, "x".repeat(size));
        let rows = (0..count)
            .map(|i| {
                if i % stride == 0 {
                    r#"{"role":"assistant","usage":{"input":123,"output":12}}"#
                } else {
                    user.as_str()
                }
            })
            .collect::<Vec<_>>();
        let input = format!("[{}]", rows.join(","));
        assert_eq!(select_during_read(&input), collect_first(&input));
        let readers = [collect_first, select_during_read];
        let mut samples = [Vec::with_capacity(15), Vec::with_capacity(15)];
        for round in 0..15 {
            for index in [round % 2, 1 - round % 2] {
                samples[index].push(measure(&input, readers[index]));
            }
        }
        for series in &mut samples {
            series.sort_unstable();
        }
        ccusage_terminal::outln!(
            "{label}  collect {} us  select {} us",
            samples[0][7],
            samples[1][7]
        )
        .expect("write timings");
    }
}
