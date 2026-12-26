use super::ColumnKind;

const MIN_WRAP_COLUMN_WIDTH: usize = 8;
const MAX_FALLBACK_TEXT_WIDTH: usize = 12;

pub(super) struct ContentWidths<'a> {
    pub(super) numeric: &'a [usize],
    pub(super) text: &'a [usize],
}

pub(super) fn fit_widths_to_terminal(
    widths: Vec<usize>,
    columns: &[ColumnKind],
    terminal_width: usize,
    first_column_min: usize,
    has_model_column: bool,
    content_widths: ContentWidths<'_>,
    compact_dates: bool,
) -> Vec<usize> {
    if cli_table_required_width(&widths) <= terminal_width {
        return widths;
    }

    let mut content_minimums = widths
        .iter()
        .enumerate()
        .map(|(index, _)| {
            if columns.get(index) == Some(&ColumnKind::Numeric) {
                content_widths
                    .numeric
                    .get(index)
                    .copied()
                    .unwrap_or_default()
                    .saturating_add(2)
                    .max(10)
            } else if columns.get(index) == Some(&ColumnKind::Primary) {
                first_column_min
            } else if preferred_wrap_column(columns.get(index).copied(), has_model_column) {
                12
            } else {
                content_widths
                    .text
                    .get(index)
                    .copied()
                    .unwrap_or_default()
                    .saturating_add(2)
                    .clamp(MIN_WRAP_COLUMN_WIDTH, MAX_FALLBACK_TEXT_WIDTH)
            }
        })
        .collect::<Vec<_>>();
    let primary_min = content_widths
        .text
        .first()
        .copied()
        .unwrap_or_default()
        .saturating_add(2)
        .clamp(7, first_column_min);
    while cli_table_required_width(&content_minimums) > terminal_width {
        let Some(index) = content_minimums
            .iter()
            .enumerate()
            .filter(|(index, width)| {
                let floor = if *index == 0 && columns.first() == Some(&ColumnKind::Primary) {
                    primary_min.max(MIN_WRAP_COLUMN_WIDTH)
                } else {
                    MIN_WRAP_COLUMN_WIDTH
                };
                columns.get(*index) != Some(&ColumnKind::Numeric) && **width > floor
            })
            .max_by_key(|(index, width)| {
                (
                    preferred_wrap_column(columns.get(*index).copied(), has_model_column),
                    **width,
                )
            })
            .map(|(index, _)| index)
        else {
            break;
        };
        content_minimums[index] -= 1;
    }
    if cli_table_required_width(&content_minimums) > terminal_width {
        for (index, width) in content_minimums.iter_mut().enumerate() {
            if columns.get(index) == Some(&ColumnKind::Numeric) {
                *width = content_widths
                    .numeric
                    .get(index)
                    .copied()
                    .unwrap_or_default()
                    .saturating_add(2)
                    .max(MIN_WRAP_COLUMN_WIDTH);
            } else if index == 0 && compact_dates && columns.first() == Some(&ColumnKind::Primary) {
                *width = primary_min;
            }
        }
    }
    let mut expansion_limits = widths;
    if compact_dates && let Some(first) = expansion_limits.first_mut() {
        *first = first_column_min;
    }
    let spare = terminal_width.saturating_sub(cli_table_required_width(&content_minimums));
    distribute_spare_width(&mut content_minimums, &expansion_limits, spare);
    content_minimums
}

fn preferred_wrap_column(kind: Option<ColumnKind>, has_model_column: bool) -> bool {
    match kind {
        Some(ColumnKind::Models) => true,
        Some(ColumnKind::Detail) => !has_model_column,
        _ => false,
    }
}

fn distribute_spare_width(widths: &mut [usize], natural_widths: &[usize], mut spare: usize) {
    if widths.is_empty() {
        return;
    }
    let mut start = 0;
    while spare > 0 {
        let Some(index) = (0..widths.len())
            .map(|offset| (start + offset) % widths.len())
            .find(|index| widths[*index] < natural_widths[*index])
        else {
            break;
        };
        widths[index] += 1;
        spare -= 1;
        start = (index + 1) % widths.len();
    }
}

pub(super) fn cli_table_required_width(widths: &[usize]) -> usize {
    widths.iter().sum::<usize>() + widths.len() + 1
}
