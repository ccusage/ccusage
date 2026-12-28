use super::*;

fn varint(mut value: u64, output: &mut Vec<u8>) {
    while value >= 0x80 {
        output.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    output.push(value as u8);
}

fn number(field: u64, value: u64) -> Vec<u8> {
    let mut output = Vec::new();
    varint(field << 3, &mut output);
    varint(value, &mut output);
    output
}

fn bytes(field: u64, value: &[u8]) -> Vec<u8> {
    let mut output = Vec::new();
    varint((field << 3) | 2, &mut output);
    varint(value.len() as u64, &mut output);
    output.extend_from_slice(value);
    output
}

fn time(at: u64) -> Vec<u8> {
    number(1, u64::try_from(when(at).secs()).unwrap())
}

// NOTE(2026-12-28): Some records carry no time of their own. It follows from the tokens, so identical copies agree.
fn is_untimed(record: &Record) -> bool {
    record.input % 7 == 0
}

fn generation(record: &Record) -> Vec<u8> {
    let usage = [
        number(2, record.input),
        number(3, record.output),
        number(10, record.output),
        bytes(7, format!("message-{}", record.id).as_bytes()),
        bytes(
            11,
            format!("response-{}-{}", record.id, record.input).as_bytes(),
        ),
    ]
    .concat();
    let mut model = bytes(4, &usage);
    if !is_untimed(record) {
        model.extend(bytes(9, &bytes(4, &time(record.at))));
    }
    let name: &[u8] = if record.input % 2 == 0 {
        b"gemini-3-pro"
    } else {
        b"gemini-3-flash"
    };
    model.extend(bytes(19, name));
    bytes(1, &model)
}

fn first_time(log: &Log) -> u64 {
    log.records
        .iter()
        .map(|record| record.at)
        .min()
        .unwrap_or(log.modified)
}

fn write(root: &Path, logs: &[&Log]) -> Vec<(PathBuf, u64)> {
    logs.iter()
        .map(|log| {
            let (connection, path, _) = database(
                root.join(format!("conversations/conversation-{}.db", log.group)),
                "CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB)",
                &[log],
            );
            connection
                .execute("CREATE TABLE trajectory_metadata_blob (data BLOB)")
                .unwrap();
            insert(
                &connection,
                "INSERT INTO trajectory_metadata_blob VALUES (?)",
                &[sqlite::Value::Binary(bytes(2, &time(first_time(log))))],
            );
            for (index, record) in log.records.iter().enumerate() {
                insert(
                    &connection,
                    "INSERT INTO gen_metadata VALUES (?, ?)",
                    &[
                        integer(index as u64),
                        sqlite::Value::Binary(generation(record)),
                    ],
                );
            }
            (path, log.modified)
        })
        .collect()
}

const LAYOUT: Layout = Layout {
    env: "ANTIGRAVITY_DATA_DIR",
    roots: &["a", "b"],
    diverges_across_groups: true,
    skips_alone: false,
    write,
    reports: |shared| {
        ccusage_adapter_common::parity::every_report(&ccusage_adapter_antigravity::SOURCE, shared)
    },
};

stale_database_tests!(LAYOUT);

#[test]
fn a_retry_under_another_name_stays_dated_by_the_stale_database() {
    let retry = Record {
        at: JUNE_5,
        input: 200,
        ..record(1, MAY_10)
    };
    let history = LAYOUT.write_history(&[
        log(0, 0, MAY_20, &[record(1, MAY_10)]),
        log(1, 1, JUNE_6, &[retry]),
    ]);

    let (reports, _) = LAYOUT.read(&history, &june(true));

    assert_eq!(reports, LAYOUT.read(&history, &june(false)).0);
}
