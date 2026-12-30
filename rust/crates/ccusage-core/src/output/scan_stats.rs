use std::time::Duration;

use crate::{
    Color, Diagnostics, cli::SharedArgs, diagnostics::ScanStats, log_level, output::format_number,
    terminal_style,
};

#[derive(Clone, Copy)]
struct AgentScanStats<'a> {
    label: &'a str,
    stats: ScanStats,
}

/// Prints the scan footer of a report that loaded one source.
pub fn print_scan_footer(shared: &SharedArgs, label: &str, diagnostics: &Diagnostics) {
    print_scan_footers(
        shared,
        &[(label, diagnostics)],
        diagnostics.scan_stats().elapsed,
    );
}

/// Prints the scan footer of a report whose sources finished loading after `wall_elapsed`.
pub fn print_scan_footers(
    shared: &SharedArgs,
    sources: &[(&str, &Diagnostics)],
    wall_elapsed: Duration,
) {
    if shared.json || shared.jq.is_some() || (!shared.stats && log_level() == Some(0)) {
        return;
    }
    let agents = sources
        .iter()
        .map(|(label, diagnostics)| AgentScanStats {
            label,
            stats: diagnostics.scan_stats(),
        })
        .collect::<Vec<_>>();
    if shared.stats {
        let breakdown = format_scan_breakdown(&agents, wall_elapsed);
        ccusage_terminal::errln!("\n{breakdown}");
        return;
    }
    let total = aggregate_stats(&agents, wall_elapsed);
    if total.files_scanned == 0 && total.files_skipped == 0 {
        return;
    }
    let summary = format_scan_summary(total);
    let styled = ccusage_terminal::color_stderr(terminal_style(shared), summary, Color::Dim);
    ccusage_terminal::errln!("{styled}");
}

fn aggregate_stats(agents: &[AgentScanStats<'_>], wall_elapsed: Duration) -> ScanStats {
    let mut total = ScanStats {
        elapsed: wall_elapsed,
        ..ScanStats::default()
    };
    for agent in agents {
        total.files_scanned = total
            .files_scanned
            .saturating_add(agent.stats.files_scanned);
        total.bytes_scanned = total
            .bytes_scanned
            .saturating_add(agent.stats.bytes_scanned);
        total.files_skipped = total
            .files_skipped
            .saturating_add(agent.stats.files_skipped);
    }
    total
}

fn format_scan_summary(stats: ScanStats) -> String {
    let files = format_number(stats.files_scanned);
    let file_noun = if stats.files_scanned == 1 {
        "file"
    } else {
        "files"
    };
    let size = format_bytes(stats.bytes_scanned);
    let duration = format_duration(stats.elapsed);
    if stats.files_skipped > 0 {
        let skipped = format_number(stats.files_skipped);
        let skipped_noun = if stats.files_skipped == 1 {
            "older file"
        } else {
            "older files"
        };
        format!(
            "Scanned {files} {file_noun} ({size}), skipped {skipped} {skipped_noun} in {duration}"
        )
    } else {
        format!("Scanned {files} {file_noun} ({size}) in {duration}")
    }
}

fn format_scan_breakdown(agents: &[AgentScanStats<'_>], wall_elapsed: Duration) -> String {
    let mut active: Vec<AgentScanStats<'_>> = agents
        .iter()
        .copied()
        .filter(|agent| agent.stats.files_scanned > 0 || agent.stats.files_skipped > 0)
        .collect();
    if active.is_empty() {
        return format!(
            "Scan stats (wall: {}): no log files scanned",
            format_duration(wall_elapsed)
        );
    }
    active.sort_by(|left, right| {
        right
            .stats
            .elapsed
            .cmp(&left.stats.elapsed)
            .then_with(|| left.label.cmp(right.label))
    });

    let mut rows: Vec<[String; 5]> = Vec::with_capacity(active.len() + 2);
    rows.push([
        "Agent".to_string(),
        "Files".to_string(),
        "Skipped".to_string(),
        "Size".to_string(),
        "Time".to_string(),
    ]);
    for agent in &active {
        rows.push([
            agent.label.to_string(),
            format_number(agent.stats.files_scanned),
            format_number(agent.stats.files_skipped),
            format_bytes(agent.stats.bytes_scanned),
            format_duration(agent.stats.elapsed),
        ]);
    }
    if active.len() > 1 {
        let total = aggregate_stats(&active, wall_elapsed);
        rows.push([
            "Total".to_string(),
            format_number(total.files_scanned),
            format_number(total.files_skipped),
            format_bytes(total.bytes_scanned),
            format_duration(total.elapsed),
        ]);
    }

    let mut widths = [0usize; 5];
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.len());
        }
    }

    let mut lines = Vec::with_capacity(rows.len() + 1);
    if active.len() > 1 {
        lines.push(format!(
            "Scan stats (wall: {}):",
            format_duration(wall_elapsed)
        ));
    } else {
        lines.push("Scan stats:".to_string());
    }
    for row in &rows {
        lines.push(format!(
            "  {:<w0$}  {:>w1$}  {:>w2$}  {:>w3$}  {:>w4$}",
            row[0],
            row[1],
            row[2],
            row[3],
            row[4],
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2],
            w3 = widths[3],
            w4 = widths[4],
        ));
    }
    lines.join("\n")
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if bytes < 1_000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1_000.0 && unit + 1 < UNITS.len() {
        value /= 1_000.0;
        unit += 1;
    }
    if value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1_000.0;
        unit += 1;
    }
    let suffix = UNITS[unit];
    if value < 10.0 {
        format!("{value:.2} {suffix}")
    } else if value < 100.0 {
        format!("{value:.1} {suffix}")
    } else {
        format!("{value:.0} {suffix}")
    }
}

fn format_duration(duration: Duration) -> String {
    if duration < Duration::from_millis(100) {
        let millis = duration.as_millis();
        if millis == 0 && !duration.is_zero() {
            "<1ms".to_string()
        } else {
            format!("{millis}ms")
        }
    } else {
        format!("{:.2}s", duration.as_secs_f64())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bytes_across_scales() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(999), "999 B");
        assert_eq!(format_bytes(1_000), "1.00 KB");
        assert_eq!(format_bytes(12_345), "12.3 KB");
        assert_eq!(format_bytes(512_000), "512 KB");
        assert_eq!(format_bytes(999_900), "1.00 MB");
        assert_eq!(format_bytes(84_200_000), "84.2 MB");
        assert_eq!(format_bytes(3_420_000_000), "3.42 GB");
        assert_eq!(format_bytes(1_500_000_000_000), "1.50 TB");
    }

    #[test]
    fn formats_durations_across_scales() {
        assert_eq!(format_duration(Duration::ZERO), "0ms");
        assert_eq!(format_duration(Duration::from_micros(400)), "<1ms");
        assert_eq!(format_duration(Duration::from_millis(42)), "42ms");
        assert_eq!(format_duration(Duration::from_millis(99)), "99ms");
        assert_eq!(format_duration(Duration::from_millis(100)), "0.10s");
        assert_eq!(format_duration(Duration::from_millis(410)), "0.41s");
        assert_eq!(format_duration(Duration::from_millis(1234)), "1.23s");
    }

    #[test]
    fn formats_single_line_scan_summary() {
        assert_eq!(
            format_scan_summary(ScanStats {
                files_scanned: 4_218,
                bytes_scanned: 3_420_000_000,
                files_skipped: 0,
                elapsed: Duration::from_millis(410),
            }),
            "Scanned 4,218 files (3.42 GB) in 0.41s"
        );
        assert_eq!(
            format_scan_summary(ScanStats {
                files_scanned: 120,
                bytes_scanned: 84_000_000,
                files_skipped: 4_098,
                elapsed: Duration::from_millis(42),
            }),
            "Scanned 120 files (84.0 MB), skipped 4,098 older files in 42ms"
        );
        assert_eq!(
            format_scan_summary(ScanStats {
                files_scanned: 1,
                bytes_scanned: 512,
                files_skipped: 1,
                elapsed: Duration::from_millis(1),
            }),
            "Scanned 1 file (512 B), skipped 1 older file in 1ms"
        );
    }

    #[test]
    fn formats_per_agent_breakdown_sorted_by_elapsed_desc() {
        let output = format_scan_breakdown(
            &[
                AgentScanStats {
                    label: "OpenCode",
                    stats: ScanStats {
                        files_scanned: 26,
                        bytes_scanned: 32_400_000,
                        files_skipped: 0,
                        elapsed: Duration::from_millis(42),
                    },
                },
                AgentScanStats {
                    label: "Claude",
                    stats: ScanStats {
                        files_scanned: 3_812,
                        bytes_scanned: 2_980_000_000,
                        files_skipped: 120,
                        elapsed: Duration::from_millis(340),
                    },
                },
                AgentScanStats {
                    label: "Empty",
                    stats: ScanStats::default(),
                },
                AgentScanStats {
                    label: "Codex",
                    stats: ScanStats {
                        files_scanned: 380,
                        bytes_scanned: 410_000_000,
                        files_skipped: 0,
                        elapsed: Duration::from_millis(180),
                    },
                },
            ],
            Duration::from_millis(410),
        );

        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(lines[0], "Scan stats (wall: 0.41s):");
        assert!(
            lines[1].contains("Agent")
                && lines[1].contains("Files")
                && lines[1].contains("Skipped")
        );
        assert!(
            lines[2].contains("Claude") && lines[2].contains("3,812") && lines[2].contains("120")
        );
        assert!(lines[3].contains("Codex") && lines[3].contains("380"));
        assert!(lines[4].contains("OpenCode") && lines[4].contains("26"));
        assert!(
            lines[5].contains("Total") && lines[5].contains("4,218") && lines[5].contains("0.41s")
        );
        assert_eq!(lines.len(), 6);
    }

    #[test]
    fn formats_single_agent_breakdown_without_total_row() {
        let output = format_scan_breakdown(
            &[AgentScanStats {
                label: "Claude",
                stats: ScanStats {
                    files_scanned: 10,
                    bytes_scanned: 20_000,
                    files_skipped: 3,
                    elapsed: Duration::from_millis(15),
                },
            }],
            Duration::from_millis(15),
        );

        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(lines[0], "Scan stats:");
        assert_eq!(lines.len(), 3);
        assert!(lines[2].contains("Claude") && lines[2].contains("10") && lines[2].contains("3"));
    }

    #[test]
    fn formats_empty_breakdown() {
        assert_eq!(
            format_scan_breakdown(&[], Duration::from_millis(5)),
            "Scan stats (wall: 5ms): no log files scanned"
        );
    }
}
