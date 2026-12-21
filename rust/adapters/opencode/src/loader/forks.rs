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
    let indexed = !before.is_empty() && has_sequence_index(connection);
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

// NOTE(2026-12-21): The bundled SQLite omits schema pragmas. Use the index definition only to choose between equivalent queries.
fn has_sequence_index(connection: &sqlite::Connection) -> bool {
    connection
        .prepare(
            "SELECT 1 FROM sqlite_master WHERE tbl_name = 'session_message' AND \
             ((type = 'index' AND sql LIKE '%(%seq%') OR \
              (type = 'table' AND (sql LIKE '%UNIQUE%(%seq%' OR sql LIKE '%PRIMARY KEY%(%session_id%seq%'))) LIMIT 1",
        )
        .and_then(|mut statement| statement.next())
        .is_ok_and(|state| state == sqlite::State::Row)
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
