use unicode_width::UnicodeWidthChar;

fn skip_ansi_escape(bytes: &[u8], index: usize) -> usize {
    let mut index = index + 1;
    if index < bytes.len() && bytes[index] == b'[' {
        index += 1;
        while index < bytes.len() && !(bytes[index] as char).is_ascii_alphabetic() {
            index += 1;
        }
        index += usize::from(index < bytes.len());
    }
    index
}

pub(crate) fn visible_width(value: &str) -> usize {
    let bytes = value.as_bytes();
    let mut width = 0;
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == 0x1b {
            index = skip_ansi_escape(bytes, index);
            continue;
        }
        let Some(ch) = value[index..].chars().next() else {
            break;
        };
        width += char_display_width(ch);
        index += ch.len_utf8();
    }
    width
}

fn contains_ansi(value: &str) -> bool {
    value.as_bytes().contains(&0x1b)
}

fn char_display_width(ch: char) -> usize {
    UnicodeWidthChar::width(ch).unwrap_or(0)
}

pub(crate) fn visible_width_max_line(value: &str) -> usize {
    value.lines().map(visible_width).max().unwrap_or_default()
}

pub(crate) fn ansi_continuation(value: &str) -> String {
    let mut continuation = String::new();
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != 0x1b {
            let Some(ch) = value[index..].chars().next() else {
                break;
            };
            index += ch.len_utf8();
            continue;
        }
        let end = skip_ansi_escape(bytes, index);
        let escape = &value[index..end];
        if escape.ends_with('m') {
            if escape == "\x1b[0m" {
                continuation.clear();
            } else {
                continuation.push_str(escape);
            }
        }
        index = end;
    }
    continuation
}

pub(crate) fn ensure_ansi_reset(value: &str) -> String {
    if !contains_ansi(value) || value.ends_with("\x1b[0m") {
        return value.to_string();
    }
    format!("{value}\x1b[0m")
}

/// Shorten `value` to at most `width` display columns, marking the cut with `…`.
///
/// The result never exceeds `width`, so a `width` of zero yields an empty
/// string. Values that already fit are returned unchanged. ANSI escapes are
/// copied through without spending width, and a reset is appended before the
/// ellipsis so a cut inside a colored run cannot leak its style into the rest of
/// the line.
///
/// # Examples
///
/// ```
/// use ccusage_terminal::truncate_to_width;
///
/// assert_eq!(truncate_to_width("fits", 10), "fits");
/// assert_eq!(truncate_to_width("Loading usage logs", 10), "Loading u…");
/// assert_eq!(truncate_to_width("Loading usage logs", 0), "");
/// ```
pub fn truncate_to_width(value: &str, width: usize) -> String {
    if visible_width(value) <= width {
        return value.to_string();
    }
    if width == 0 {
        return String::new();
    }
    if width == 1 {
        return "…".to_string();
    }
    let mut output = String::new();
    let mut current_width = 0;
    let mut index = 0;
    let bytes = value.as_bytes();
    while index < bytes.len() {
        if bytes[index] == 0x1b {
            let start = index;
            index = skip_ansi_escape(bytes, index);
            output.push_str(&value[start..index]);
            continue;
        }
        let Some(ch) = value[index..].chars().next() else {
            break;
        };
        let char_width = char_display_width(ch);
        if current_width + char_width >= width {
            break;
        }
        output.push(ch);
        current_width += char_width;
        index += ch.len_utf8();
    }
    if contains_ansi(value) && !output.ends_with("\x1b[0m") {
        output.push_str("\x1b[0m");
    }
    output.push('…');
    output
}

fn push_unbroken(
    value: &str,
    width: usize,
    line: &mut String,
    used: &mut usize,
    lines: &mut Vec<String>,
) {
    let mut at = 0;
    while at < value.len() {
        if value.as_bytes()[at] == 0x1b {
            let next = skip_ansi_escape(value.as_bytes(), at);
            line.push_str(&value[at..next]);
            at = next;
            continue;
        }
        let Some(ch) = value[at..].chars().next() else {
            break;
        };
        let (glyph, columns) = match char_display_width(ch) {
            w if w > width => ('…', 1),
            w => (ch, w),
        };
        if *used + columns > width {
            lines.push(ensure_ansi_reset(line.as_str()));
            *line = ansi_continuation(line.as_str());
            *used = 0;
        }
        line.push(glyph);
        *used += columns;
        at += ch.len_utf8();
    }
}

pub(crate) fn wrap_unbroken(value: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    for value in value.lines() {
        let mut line = String::new();
        let mut used = 0;
        push_unbroken(value, width, &mut line, &mut used, &mut lines);
        lines.push(ensure_ansi_reset(&line));
    }
    lines
}

pub(crate) fn cell_words(line: &str) -> Vec<String> {
    let mut remaining = line.split_whitespace();
    let mut words = Vec::new();
    while let Some(word) = remaining.next() {
        if visible_width(word) == 1 && word.contains('-') {
            words.push(
                remaining
                    .next()
                    .map_or_else(|| word.to_string(), |next| format!("{word} {next}")),
            );
        } else {
            words.push(word.to_string());
        }
    }
    words
}

pub(crate) fn wrap_word_lines(value: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    for value in value.lines() {
        if visible_width(value) <= width {
            lines.push(ensure_ansi_reset(value));
            continue;
        }
        let words = cell_words(value);
        if words.is_empty() {
            lines.extend(wrap_unbroken(value, width));
            continue;
        }
        let mut line = String::new();
        let mut used = 0;
        for (index, word) in words.iter().enumerate() {
            let word_width = visible_width(word);
            if index > 0 && used + 1 + word_width > width {
                lines.push(ensure_ansi_reset(&line));
                line = ansi_continuation(&line);
                used = 0;
            } else if index > 0 {
                line.push(' ');
                used += 1;
            }
            push_unbroken(word, width, &mut line, &mut used, &mut lines);
        }
        lines.push(ensure_ansi_reset(&line));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_width_does_not_emit_a_digit() {
        assert_eq!(wrap_unbroken("123", 0), [""]);
    }

    #[test]
    fn numbers_wider_than_the_terminal_keep_every_digit_and_reset_color() {
        assert_eq!(
            wrap_unbroken("\x1b[33m123,456,789\x1b[0m", 4),
            [
                "\x1b[33m123,\x1b[0m",
                "\x1b[33m456,\x1b[0m",
                "\x1b[33m789\x1b[0m"
            ]
        );
    }

    #[test]
    fn visible_width_handles_combining_marks_and_cjk() {
        assert_eq!(visible_width("e\u{0301}"), 1);
        assert_eq!(visible_width("表"), 2);
    }

    #[test]
    fn truncate_to_width_keeps_values_that_already_fit() {
        assert_eq!(
            truncate_to_width("Loading usage logs", 40),
            "Loading usage logs"
        );
    }

    #[test]
    fn truncate_to_width_stays_within_the_requested_width() {
        assert_eq!(truncate_to_width("Loading usage logs", 10), "Loading u…");
    }

    #[test]
    fn truncate_to_width_writes_nothing_when_no_column_is_available() {
        assert_eq!(truncate_to_width("Loading usage logs", 0), "");
        assert_eq!(truncate_to_width("Loading usage logs", 1), "…");
    }

    #[test]
    fn truncate_to_width_never_splits_a_wide_char_across_the_boundary() {
        assert_eq!(truncate_to_width("表表表表", 5), "表表…");
    }

    #[test]
    fn truncate_to_width_preserves_ansi_reset() {
        let truncated = truncate_to_width("\x1b[33mvery-long-value\x1b[0m", 8);

        assert!(truncated.ends_with("\x1b[0m…"));
    }

    #[test]
    fn snapshots_ansi_truncation_boundary() {
        insta::assert_snapshot!(truncate_to_width("\x1b[33mvery-long-value\x1b[0m", 8));
    }

    #[test]
    fn char_display_width_handles_standard_width_cases() {
        assert_eq!(char_display_width('a'), 1);
        assert_eq!(char_display_width('表'), 2);
        assert_eq!(char_display_width('\u{0301}'), 0);
        assert_eq!(char_display_width('\x07'), 0);
        assert_eq!(char_display_width('±'), 1);
    }
}
