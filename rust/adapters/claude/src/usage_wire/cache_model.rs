use super::GuardedUsage;
use serde_json::{Value, json};

type Split = (u64, u64);

#[derive(Clone, Copy)]
enum Iteration {
    Message(Option<Split>),
    Advisor(AdvisorKind),
}

#[derive(Clone, Copy)]
enum AdvisorKind {
    Valid,
    InvalidCache,
    NullSpeed,
}

fn cache((five, hour): Split) -> Value {
    json!({"ephemeral_5m_input_tokens": five, "ephemeral_1h_input_tokens": hour})
}

fn wire(event: &Iteration) -> Value {
    match event {
        Iteration::Message(None) => json!({"type": "message"}),
        Iteration::Message(Some(split)) => {
            json!({"type":"message", "cache_creation": cache(*split)})
        }
        Iteration::Advisor(kind) => {
            let mut row = json!({
                "type":"advisor_message", "model":"advisor", "input_tokens":1,
                "output_tokens":2, "cache_creation":cache((1, 3))
            });
            match kind {
                AdvisorKind::Valid => {}
                AdvisorKind::InvalidCache => row["cache_creation"] = json!("invalid"),
                AdvisorKind::NullSpeed => row["speed"] = Value::Null,
            }
            row
        }
    }
}

fn check(events: &[Iteration]) {
    let iterations = json!(events.iter().map(wire).collect::<Vec<_>>());
    let messages = events.iter().filter_map(|event| match event {
        Iteration::Message(split) => Some(*split),
        Iteration::Advisor(_) => None,
    });
    let has_advisor = messages.clone().count() != events.len();
    let complete = messages
        .collect::<Option<Vec<_>>>()
        .filter(|splits| !splits.is_empty())
        .map(|splits| {
            let five = splits.iter().map(|(five, _)| five).sum::<u64>();
            let hour = splits.iter().map(|(_, hour)| hour).sum::<u64>();
            (five, hour)
        });
    for top in [None, Some((2, 0)), Some((1, 2))] {
        let split = complete.or(top);
        for explicit in [
            None,
            Some(json!(0)),
            Some(json!(1)),
            Some(json!(2)),
            Some(Value::Null),
        ] {
            let total = explicit
                .as_ref()
                .and_then(Value::as_u64)
                .unwrap_or_else(|| split.map_or(0, |(five, hour)| five + hour));
            let hour = split.map(|(_, hour)| hour.min(total));
            let mut fields = String::new();
            if let Some(n) = &explicit {
                fields.push_str(&format!(r#","cache_creation_input_tokens":{n}"#));
            }
            if let Some(top) = top {
                fields.push_str(&format!(r#","cache_creation":{}"#, cache(top)));
            }
            for (before, after) in [(fields.as_str(), ""), ("", fields.as_str())] {
                let line = format!(
                    r#"{{"input_tokens":1,"output_tokens":2{before},"iterations":{iterations}{after}}}"#
                );
                let guarded: GuardedUsage = serde_json::from_str(&line).unwrap();
                let null_total = explicit == Some(Value::Null);
                assert_eq!(guarded.has_null, null_total, "{line}");
                if null_total {
                    continue;
                }
                let parsed = guarded.usage;
                let usage = parsed.usage;
                assert_eq!(parsed.has_advisor_iteration, has_advisor, "{line}");
                assert_eq!(usage.cache_creation_input_tokens, total, "{line}");
                assert_eq!(usage.cache_creation_token_count(), total, "{line}");
                assert_eq!(
                    usage.cache_creation.map(|split| split.one_hour_tokens()),
                    hour,
                    "{line}"
                );
                assert_eq!(
                    (
                        usage.input_tokens,
                        usage.output_tokens,
                        usage.cache_read_input_tokens
                    ),
                    (1, 2, 0),
                    "{line}"
                );
                assert_eq!(ccusage_core::total_usage_tokens(usage), total + 3, "{line}");
            }
        }
    }
}

#[test]
fn verify_parent_cache_usage_through_three_iterations() {
    use Iteration::{Advisor, Message};
    fn visit(events: &mut Vec<Iteration>) -> usize {
        check(events);
        let mut count = 1;
        if events.len() < 3 {
            for next in [
                Message(None),
                Message(Some((0, 0))),
                Message(Some((1, 0))),
                Message(Some((0, 1))),
                Message(Some((1, 1))),
                Advisor(AdvisorKind::Valid),
                Advisor(AdvisorKind::InvalidCache),
                Advisor(AdvisorKind::NullSpeed),
            ] {
                events.push(next);
                count += visit(events);
                events.pop();
            }
        }
        count
    }
    assert_eq!(visit(&mut Vec::new()), 1 + 8 + 64 + 512);
}
