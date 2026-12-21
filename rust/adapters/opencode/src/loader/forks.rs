use std::collections::HashMap;

use super::TableSchema;

pub(super) fn fork_copy_cutoffs(
    connection: &sqlite::Connection,
    session_v2: &TableSchema,
    session_message: &TableSchema,
) -> HashMap<String, i64> {
    let mut cutoffs = HashMap::new();
    if !session_v2.has_all(&["id", "fork_session_id", "fork_boundary"])
        || !session_message.has_all(&["id", "session_id", "seq"])
    {
        return cutoffs;
    }
    // NOTE(2026-12-21): A missing final boundary can leave both cursors at DONE. Keep a read cursor open so deferred lookups see the same snapshot.
    let Ok(mut snapshot) = connection.prepare("SELECT 1 FROM session_v2 LIMIT 1") else {
        return cutoffs;
    };
    if !matches!(snapshot.next(), Ok(sqlite::State::Row)) {
        return cutoffs;
    }
    let Ok(mut forks) = connection.prepare(
        "SELECT id, fork_session_id, fork_boundary FROM session_v2 \
         WHERE fork_session_id IS NOT NULL AND fork_boundary IS NOT NULL",
    ) else {
        return cutoffs;
    };
    let mut targets = Vec::new();
    while matches!(forks.next(), Ok(sqlite::State::Row)) {
        let (Ok(fork), Ok(parent), Ok(boundary)) = (
            forks.read::<String, _>(0),
            forks.read::<String, _>(1),
            forks.read::<String, _>(2),
        ) else {
            continue;
        };
        if fork.is_empty() || parent.is_empty() {
            continue;
        }
        let Ok(boundary) = serde_json::from_str::<serde_json::Value>(&boundary) else {
            continue;
        };
        let Some(message) = boundary
            .get("messageID")
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        let exclusive = match boundary.get("type").and_then(serde_json::Value::as_str) {
            Some("through") => false,
            Some("before") => true,
            _ => continue,
        };
        targets.push((fork, parent, message.to_owned(), exclusive));
    }

    // NOTE(2026-09-25, OpenCode 2.0.16, #1782): OpenCode fork copies get new message IDs and preserve seq. Resolve the boundary ID in the parent session.
    let seqs = lookup_sequences(
        connection,
        BY_ID,
        targets.iter().map(|(_, p, m, _)| (p.as_str(), m.as_str())),
    );
    let mut before = HashMap::<String, Vec<(i64, usize)>>::new();
    let mut resolved = Vec::with_capacity(targets.len());
    let mut points = Vec::new();
    for ((fork, parent, _, exclusive), target) in targets.into_iter().zip(seqs) {
        let Some((seq, integer)) = target else {
            continue;
        };
        if exclusive {
            if integer {
                before
                    .entry(parent)
                    .or_default()
                    .push((seq, resolved.len()));
            } else {
                points.push((parent, seq, resolved.len()));
            }
            resolved.push((fork, None));
        } else {
            resolved.push((fork, Some(seq)));
        }
    }
    let indexed = before.values().any(|group| group.len() > 2) && has_sequence_index(connection);
    for (parent, mut pending) in before {
        if !indexed && pending.len() > 2 {
            resolve_predecessors(connection, &parent, &mut pending, &mut resolved);
        }
        points.extend(
            pending
                .into_iter()
                .map(|(seq, index)| (parent.clone(), seq, index)),
        );
    }
    let previous = lookup_sequences(
        connection,
        BEFORE,
        points.iter().map(|(p, seq, _)| (p.as_str(), *seq)),
    );
    for ((_, _, index), cutoff) in points.into_iter().zip(previous) {
        resolved[index].1 = cutoff.map(|(seq, _)| seq);
    }
    for (fork, cutoff) in resolved {
        if let Some(cutoff) = cutoff {
            cutoffs.insert(fork, cutoff);
        }
    }
    cutoffs
}

// NOTE(2026-12-21): The bundled SQLite omits schema pragmas and EXPLAIN. Use point lookups only for a recognized key prefix, or a covering index can still scan the whole parent for each fork.
fn has_sequence_index(connection: &sqlite::Connection) -> bool {
    let Ok(mut definitions) = connection.prepare(
        "SELECT type, sql FROM sqlite_master WHERE tbl_name = 'session_message' \
         AND type IN ('table', 'index') AND sql IS NOT NULL",
    ) else {
        return false;
    };
    while matches!(definitions.next(), Ok(sqlite::State::Row)) {
        let (Ok(kind), Ok(sql)) = (
            definitions.read::<String, _>(0),
            definitions.read::<String, _>(1),
        ) else {
            continue;
        };
        let sql = sql.to_ascii_lowercase();
        for (at, _) in sql.match_indices('(') {
            let prefix = sql[..at].trim_end();
            let Some((key, tail)) = sql[at + 1..].split_once(')') else {
                break;
            };
            if kind == "index" {
                if tail.trim().is_empty() && has_session_sequence_prefix(key) {
                    return true;
                }
                break;
            }
            if (prefix.ends_with("unique") || prefix.ends_with("primary key"))
                && has_session_sequence_prefix(key)
            {
                return true;
            }
        }
    }
    false
}

fn has_session_sequence_prefix(key: &str) -> bool {
    let mut columns = key.split(',');
    ["session_id", "seq"].into_iter().all(|name| {
        let Some(column) = columns.next() else {
            return false;
        };
        let mut parts = column.split_ascii_whitespace();
        parts
            .next()
            .is_some_and(|s| s.trim_matches(['"', '`', '[', ']', '\'']) == name)
            && matches!(parts.next(), None | Some("asc" | "desc"))
            && parts.next().is_none()
    })
}

const BY_ID: &str =
    "SELECT seq FROM session_message WHERE session_id=b.column2 AND id=b.column3 LIMIT 1";
const BEFORE: &str =
    "SELECT MAX(seq) FROM session_message WHERE session_id=b.column2 AND seq<b.column3";

fn lookup_sequences<'a, T: sqlite::BindableWithIndex + Copy>(
    connection: &sqlite::Connection,
    query: &str,
    requests: impl IntoIterator<Item = (&'a str, T)>,
) -> Vec<Option<(i64, bool)>> {
    let mut requests = requests.into_iter();
    let mut resolved = Vec::new();
    loop {
        let chunk: Vec<_> = requests.by_ref().take(256).collect();
        if chunk.is_empty() {
            break;
        }
        let start = resolved.len();
        resolved.resize(start + chunk.len(), None);
        let output = &mut resolved[start..];
        if query_chunk(connection, query, &chunk, output).is_err() && chunk.len() > 1 {
            // NOTE(2026-12-21): An unreadable boundary can abort a batch. Isolate each key so unrelated forks retain their cutoffs.
            for (key, result) in chunk.chunks(1).zip(output.chunks_mut(1)) {
                let _ = query_chunk(connection, query, key, result);
            }
        }
    }
    resolved
}

fn query_chunk<T: sqlite::BindableWithIndex + Copy>(
    connection: &sqlite::Connection,
    query: &str,
    chunk: &[(&str, T)],
    output: &mut [Option<(i64, bool)>],
) -> sqlite::Result<()> {
    use std::fmt::Write;
    let mut sql = format!("SELECT b.column1, ({query}) FROM (VALUES ");
    for slot in 0..chunk.len() {
        if slot > 0 {
            sql.push(',');
        }
        write!(&mut sql, "({slot},?,?)").expect("writing into a string");
    }
    sql.push_str(") AS b");
    let mut rows = connection.prepare(sql)?;
    for (j, &(parent, key)) in chunk.iter().enumerate() {
        rows.bind((2 * j + 1, parent))?;
        rows.bind((2 * j + 2, key))?;
    }
    while rows.next()? == sqlite::State::Row {
        let slot = usize::try_from(rows.read::<i64, _>(0)?).expect("bounded slot");
        let integer = rows.column_type(1)? == sqlite::Type::Integer;
        output[slot] = rows.read::<Option<i64>, _>(1)?.map(|seq| (seq, integer));
    }
    Ok(())
}

// NOTE(2026-09-25, OpenCode 2.0.16, #1782): Parent seq values can be sparse. Only the greatest smaller seq excludes copies without hiding fork-local messages.
fn resolve_predecessors(
    connection: &sqlite::Connection,
    parent: &str,
    pending: &mut Vec<(i64, usize)>,
    resolved: &mut [(String, Option<i64>)],
) {
    pending.sort_unstable();
    let Some(&(upper, _)) = pending.last() else {
        return;
    };
    let Ok(mut rows) = connection.prepare(
        "SELECT seq FROM session_message WHERE session_id = ?1 AND seq < ?2 ORDER BY seq DESC",
    ) else {
        return;
    };
    if rows
        .bind((1, parent))
        .and_then(|()| rows.bind((2, upper)))
        .is_err()
    {
        return;
    }
    while !pending.is_empty() {
        match rows.next() {
            Ok(sqlite::State::Done) => {
                pending.clear();
                break;
            }
            Ok(sqlite::State::Row) => {}
            Err(_) => return,
        }
        // NOTE(2026-12-21): SQLite orders mixed storage classes differently from integer comparisons. Leave the remaining boundaries for MAX.
        if !matches!(rows.column_type(0), Ok(sqlite::Type::Integer)) {
            return;
        }
        let Ok(seq) = rows.read::<i64, _>(0) else {
            return;
        };
        while let Some(&(boundary, index)) = pending.last()
            && boundary > seq
        {
            resolved[index].1 = Some(seq);
            pending.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::has_sequence_index;

    #[test]
    fn resolves_batched_boundaries_in_fork_order_across_missing_and_repeated_targets() {
        let fixture = ccusage_test_support::Fixture::new();
        let db = sqlite::open(fixture.path("opencode.db")).unwrap();
        db.execute(
            "CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT, seq);
            INSERT INTO session_message VALUES('low','p',-1),('high','p',45),('text','q','74')",
        )
        .unwrap();
        let requests = [
            ("p", "high"),
            ("p", "missing"),
            ("q", "high"),
            ("q", "text"),
            ("p", "low"),
        ];
        let values =
            super::lookup_sequences(&db, super::BY_ID, requests.into_iter().cycle().take(1300));
        let expected = [
            Some((45, true)),
            None,
            None,
            Some((74, false)),
            Some((-1, true)),
        ];
        assert_eq!(
            values,
            expected.into_iter().cycle().take(1300).collect::<Vec<_>>()
        );
        let previous = super::lookup_sequences(
            &db,
            super::BEFORE,
            [("p", -1_i64), ("p", 5), ("p", 45), ("p", 46), ("q", 12)],
        );
        assert_eq!(
            previous,
            [
                None,
                Some((-1, true)),
                Some((-1, true)),
                Some((45, true)),
                None
            ]
        );
    }

    #[test]
    fn only_use_point_lookups_for_a_session_sequence_prefix() {
        let fixture = ccusage_test_support::Fixture::new();
        let db = sqlite::open(fixture.path("opencode.db")).unwrap();
        db.execute(
            "CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT, seq INTEGER)",
        )
        .unwrap();
        assert!(!has_sequence_index(&db));
        for (definition, usable) in [
            ("(id, session_id, seq)", false),
            ("(session_id, id, seq)", false),
            ("(session_id, seq + 1)", false),
            ("(session_id, seq) WHERE seq > 0", false),
            ("(session_id, seq)", true),
            (r#"("session_id", "seq" DESC, id)"#, true),
        ] {
            db.execute(format!(
                "CREATE INDEX by_seq ON session_message {definition}"
            ))
            .unwrap();
            assert_eq!(has_sequence_index(&db), usable, "{definition}");
            db.execute("DROP INDEX by_seq").unwrap();
        }
        db.execute("DROP TABLE session_message; CREATE TABLE session_message(id TEXT, session_id TEXT, seq INTEGER, UNIQUE(session_id, seq))").unwrap();
        assert!(has_sequence_index(&db));
    }
}
