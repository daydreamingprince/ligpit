//! A CSV that spreadsheets open as text and numbers, never as formulas.

/// A spreadsheet may run a cell that starts like a formula, also after spaces.
/// A plain number such as `-12.50` cannot, so it stays a number.
fn guarded(text: &str) -> String {
    let starts_formula = text.starts_with(['\t', '\r', '\n'])
        || text
            .trim_start()
            .starts_with(['=', '+', '-', '@', '＝', '＋', '－', '＠']);
    let digits = text.strip_prefix('-').unwrap_or(text);
    let plain_number = digits.starts_with(|c: char| c.is_ascii_digit())
        && digits.ends_with(|c: char| c.is_ascii_digit())
        && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
        && digits.matches('.').count() <= 1;
    if starts_formula && !plain_number {
        format!("'{text}")
    } else {
        text.to_string()
    }
}

/// Comma separated, CRLF lines, and a byte order mark so that Excel reads `₱`.
pub fn csv(rows: &[Vec<String>]) -> String {
    let mut out = String::from("\u{feff}");
    for row in rows {
        for (at, cell) in row.iter().enumerate() {
            if at > 0 {
                out.push(',');
            }
            let cell = guarded(cell);
            if cell.contains([',', '"', '\r', '\n', ';']) {
                out.push('"');
                out.push_str(&cell.replace('"', "\"\""));
                out.push('"');
            } else {
                out.push_str(&cell);
            }
        }
        out.push_str("\r\n");
    }
    out
}
