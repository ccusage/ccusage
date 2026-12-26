use ccusage_json_array::select;
use serde_json::{Value, json};

fn wanted(v: &Value) -> bool {
    v.get("role").and_then(Value::as_str) == Some("assistant")
}

#[test]
fn keeps_source_positions_and_last_duplicate_values() {
    let json = r#" [null,
        {"role":"assistant","role":"user"},
        {"role":"user","ro\u006ce":"assistant","id":1},
        [{"role":"assistant"}],
        {"role":"assistant","id":2}] "#;
    let rows = select(json, wanted).unwrap();
    assert_eq!(
        rows,
        [
            (2, json!({"role":"assistant","id":1})),
            (4, json!({"role":"assistant","id":2})),
        ]
    );
}

#[test]
fn matches_collect_then_filter_for_every_subset_of_ten_rows() {
    for mask in 0_u32..1024 {
        let json =
            serde_json::to_string(&(0..10).map(|i| (mask >> i) & 1).collect::<Vec<_>>()).unwrap();
        let reference = serde_json::from_str::<Vec<u32>>(&json)
            .unwrap()
            .into_iter()
            .enumerate()
            .filter(|(_, n)| *n != 0)
            .collect::<Vec<_>>();
        assert_eq!(select(&json, |n: &u32| *n != 0).unwrap(), reference);
    }
    assert!(select("[]", wanted).unwrap().is_empty());
}

#[test]
fn errors_match_the_full_reader_even_in_discarded_data() {
    let valid = r#"[{"role":"assistant"},{"role":"user","content":"unseen"}]"#;
    for end in 0..valid.len() {
        same_error(&valid[..end]);
    }
    for doc in [
        r#"[{"role":"assistant"}, {"role":"user","text":"\uDC00"}]"#,
        r#"[{"role":"assistant"}, {"role":"user","x":1e999}]"#,
        r#"[{"role":"assistant"}, {"role":"user","x":}]"#,
        r#"[{"role":"assistant"}] []"#,
        r#"[{"role":"assistant"},]"#,
        "null",
        "{}",
    ] {
        same_error(doc);
    }
    same_error(&format!("{}{}", "[".repeat(130), "]".repeat(130)));
}

fn same_error(doc: &str) {
    let expected = serde_json::from_str::<Vec<Value>>(doc).expect_err("invalid array");
    let actual = select(doc, wanted).expect_err("invalid array");
    assert_eq!(actual.classify(), expected.classify());
    assert_eq!(
        (actual.line(), actual.column()),
        (expected.line(), expected.column())
    );
}

#[test]
fn retained_strings_can_borrow_the_input() {
    let doc = r#"["drop","keep"]"#;
    let selected = select(doc, |s: &&str| *s == "keep").unwrap();
    assert_eq!(selected, [(1, "keep")]);
    assert!(
        doc.as_bytes()
            .as_ptr_range()
            .contains(&selected[0].1.as_ptr())
    );
}
