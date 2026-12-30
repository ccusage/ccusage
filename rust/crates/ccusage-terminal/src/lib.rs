mod output;
mod style;
mod table;
mod terminal;
mod title;
mod width;

pub(crate) use output::stderr_is_terminal;
pub use output::{stdout, stdout_is_terminal, write_stderr, write_stdout};
pub use style::{Color, TerminalStyle, color, color_stderr};
pub use table::{Align, ColumnKind, SimpleTable};
pub use terminal::terminal_width;
pub use title::print_box_title;
pub use width::truncate_to_width;
