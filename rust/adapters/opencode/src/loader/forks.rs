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
    let mut before = HashMap::<String, Vec<(i64, usize)>>::new();
    let mut resolved = Vec::new();
    let Ok(mut lookup) = connection
        .prepare("SELECT seq FROM session_message WHERE session_id = ?1 AND id = ?2 LIMIT 1")
    else {
        return cutoffs;
    };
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
        // NOTE(2026-09-25, OpenCode 2.0.16, #1782): OpenCode fork copies get new message IDs and preserve seq. Resolve the boundary ID in the parent session.
        let Some((seq, integer)) = boundary_seq(&mut lookup, &parent, message) else {
            continue;
        };
        let cutoff = match boundary.get("type").and_then(serde_json::Value::as_str) {
            Some("through") => Some(seq),
            Some("before") if integer => {
                before
                    .entry(parent)
                    .or_default()
                    .push((seq, resolved.len()));
                None
            }
            Some("before") => last_parent_seq_before(connection, &parent, seq),
            _ => continue,
        };
        resolved.push((fork, cutoff));
    }
    let indexed = before.values().any(|group| group.len() > 2) && has_sequence_index(connection);
    for (parent, mut pending) in before {
        if !indexed && pending.len() > 2 {
            resolve_predecessors(connection, &parent, &mut pending, &mut resolved);
        }
        for (boundary, index) in pending {
            resolved[index].1 = last_parent_seq_before(connection, &parent, boundary);
        }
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

fn boundary_seq(
    lookup: &mut sqlite::Statement<'_>,
    parent: &str,
    message: &str,
) -> Option<(i64, bool)> {
    lookup.reset().ok()?;
    lookup.bind((1, parent)).ok()?;
    lookup.bind((2, message)).ok()?;
    match lookup.next() {
        Ok(sqlite::State::Row) => {
            let integer = matches!(lookup.column_type(0), Ok(sqlite::Type::Integer));
            let seq = lookup.read::<Option<i64>, _>(0).ok()??;
            Some((seq, integer))
        }
        _ => None,
    }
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

fn last_parent_seq_before(
    connection: &sqlite::Connection,
    parent_id: &str,
    boundary_seq: i64,
) -> Option<i64> {
    let Ok(mut statement) = connection
        .prepare("SELECT MAX(seq) FROM session_message WHERE session_id = ?1 AND seq < ?2")
    else {
        return None;
    };
    statement.bind((1, parent_id)).ok()?;
    statement.bind((2, boundary_seq)).ok()?;
    match statement.next() {
        Ok(sqlite::State::Row) => statement.read::<Option<i64>, _>(0).ok()?,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::has_sequence_index;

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
