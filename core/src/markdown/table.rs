//! A Markdown table as rows of cells, for editing it as a grid. A table is only written back (with
//! its columns lined up) once something in it changes; until then its source stays as it was.

use super::render::Align;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    /// One per column.
    pub aligns: Vec<Align>,
    /// The header first. Every row has a cell for every column. A cell is Markdown, with `|` and
    /// line breaks as they are meant, not as they are escaped in the note.
    pub rows: Vec<Vec<String>>,
}

impl Table {
    /// An empty table with a header and `rows` rows below it.
    pub fn new(columns: usize, rows: usize) -> Table {
        let columns = columns.max(1);
        Table { aligns: vec![Align::None; columns], rows: vec![vec![String::new(); columns]; rows + 1] }
    }

    /// Reads the source of a table block. Rows longer than the header widen the table: Markdown
    /// wouldn't show their last cells, but dropping them would lose text.
    pub fn parse(source: &str) -> Option<Table> {
        let mut lines = source.split('\n').filter(|l| !l.trim().is_empty());
        let header = cells(lines.next()?);
        let mut aligns: Vec<Align> = cells(lines.next()?).iter().map(|c| align_of(c)).collect::<Option<_>>()?;
        let mut rows = vec![header];
        rows.extend(lines.map(cells));
        let columns = rows.iter().map(Vec::len).max()?.max(aligns.len());
        aligns.resize(columns, Align::None);
        for r in &mut rows {
            r.resize(columns, String::new());
        }
        Some(Table { aligns, rows })
    }

    pub fn columns(&self) -> usize {
        self.aligns.len()
    }

    /// The table as Markdown, its columns lined up.
    pub fn source(&self) -> String {
        let escaped: Vec<Vec<String>> = self.rows.iter().map(|r| r.iter().map(|c| escape(c)).collect()).collect();
        let widths: Vec<usize> = (0..self.columns())
            .map(|c| escaped.iter().map(|r| r[c].chars().count()).max().unwrap_or(0).max(3))
            .collect();
        let row = |r: &[String]| {
            let mut line = String::from("|");
            for (c, cell) in r.iter().enumerate() {
                let room = widths[c] - cell.chars().count();
                let left = match self.aligns[c] {
                    Align::Right => room,
                    Align::Center => room / 2,
                    _ => 0,
                };
                line.push_str(&format!(" {}{cell}{} |", " ".repeat(left), " ".repeat(room - left)));
            }
            line
        };
        let mut out = vec![row(&escaped[0])];
        let mut rule = String::from("|");
        for (c, align) in self.aligns.iter().enumerate() {
            let w = widths[c];
            rule.push_str(&match align {
                Align::None => format!(" {} |", "-".repeat(w)),
                Align::Left => format!(" :{} |", "-".repeat(w - 1)),
                Align::Right => format!(" {}: |", "-".repeat(w - 1)),
                Align::Center => format!(" :{}: |", "-".repeat(w - 2)),
            });
        }
        out.push(rule);
        out.extend(escaped[1..].iter().map(|r| row(r)));
        out.join("\n")
    }

    /// Adds an empty row before row `at`; never above the header.
    pub fn insert_row(&mut self, at: usize) {
        self.rows.insert(at.clamp(1, self.rows.len()), vec![String::new(); self.columns()]);
    }

    /// Removes row `at`; the header stays, or it would be no table.
    pub fn remove_row(&mut self, at: usize) {
        if at > 0 && at < self.rows.len() {
            self.rows.remove(at);
        }
    }

    pub fn insert_column(&mut self, at: usize) {
        let at = at.min(self.columns());
        self.aligns.insert(at, Align::None);
        for r in &mut self.rows {
            r.insert(at, String::new());
        }
    }

    /// Removes column `at`, unless it is the only one.
    pub fn remove_column(&mut self, at: usize) {
        if self.columns() > 1 && at < self.columns() {
            self.aligns.remove(at);
            for r in &mut self.rows {
                r.remove(at);
            }
        }
    }
}

/// A line typed as `| a | b |`, turned into a table when Enter is pressed after it: the table's
/// source and where its first empty row starts.
pub fn from_typed_header(line: &str) -> Option<(String, usize)> {
    let t = line.trim();
    if line.contains('\n') || t.len() < 3 || !t.starts_with('|') || !t.ends_with('|') || t.ends_with("\\|") {
        return None;
    }
    let header = cells(t);
    if header.iter().all(String::is_empty) || header.iter().all(|c| align_of(c).is_some()) {
        return None;
    }
    let mut table = Table::new(header.len(), 1);
    table.rows[0] = header;
    let source = table.source();
    let row = source.rfind('\n').map_or(0, |i| i + 1);
    Some((source, row))
}

/// Where the cell at `offset` of a table's source is: its row (0: the header) and column.
pub fn cell_at(source: &str, offset: usize) -> (usize, usize) {
    let mut start = 0;
    for (i, line) in source.split('\n').enumerate() {
        if offset <= start + line.len() {
            let ranges = cell_ranges(line);
            let at = offset - start;
            let column = ranges.iter().position(|r| at <= r.1).unwrap_or(ranges.len().saturating_sub(1));
            // The line of dashes has no cells to be in: the header above it.
            return (i.saturating_sub(1), column);
        }
        start += line.len() + 1;
    }
    (0, 0)
}

/// Where the text of a cell ends in the source.
pub fn cell_end(source: &str, row: usize, column: usize) -> usize {
    let line_index = if row == 0 { 0 } else { row + 1 };
    let start: usize = source.split('\n').take(line_index).map(|l| l.len() + 1).sum();
    let line = source.split('\n').nth(line_index).unwrap_or("");
    let end = cell_ranges(line).get(column).map_or(line.len(), |&(s, e)| s + line[s..e].trim_end().len().max(1));
    (start + end).min(source.len())
}

/// The ranges between the `|` of a row, spaces included.
fn cell_ranges(line: &str) -> Vec<(usize, usize)> {
    let mut bars: Vec<usize> = Vec::new();
    let mut escaped = false;
    for (i, c) in line.char_indices() {
        if c == '|' && !escaped {
            bars.push(i);
        }
        escaped = c == '\\' && !escaped;
    }
    let mut out = Vec::new();
    let mut from = 0;
    for &b in &bars {
        if !(from == 0 && line[..b].trim().is_empty()) {
            out.push((from, b));
        }
        from = b + 1;
    }
    if !line[from.min(line.len())..].trim().is_empty() {
        out.push((from, line.len()));
    }
    out
}

/// The cells of a row, split at every `|` that isn't escaped.
fn cells(line: &str) -> Vec<String> {
    let t = line.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let mut out = vec![String::new()];
    let mut chars = t.chars().peekable();
    let mut closed = false;
    while let Some(c) = chars.next() {
        closed = false;
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                out.last_mut().unwrap().push('|');
            }
            '|' => {
                out.push(String::new());
                closed = true;
            }
            _ => out.last_mut().unwrap().push(c),
        }
    }
    if closed {
        out.pop(); // the `|` that ends the row
    }
    out.iter().map(|c| c.trim().replace("<br/>", "\n").replace("<br>", "\n")).collect()
}

fn escape(cell: &str) -> String {
    cell.trim().replace('|', "\\|").replace('\n', "<br>")
}

fn align_of(cell: &str) -> Option<Align> {
    let dashes = cell.trim_matches(':');
    if dashes.is_empty() || dashes.chars().any(|c| c != '-') {
        return None;
    }
    Some(match (cell.starts_with(':'), cell.ends_with(':')) {
        (true, true) => Align::Center,
        (true, false) => Align::Left,
        (false, true) => Align::Right,
        _ => Align::None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::blocks::{BlockKind, parse};

    #[test]
    fn tables_round_trip() {
        let t = Table::parse("|a|b\\|c|\n|:-|--:|\n| 1 | two<br>lines |\n| ü |").unwrap();
        assert_eq!(t.aligns, vec![Align::Left, Align::Right]);
        assert_eq!(t.rows[0], vec!["a", "b|c"]);
        assert_eq!(t.rows[1], vec!["1", "two\nlines"]);
        assert_eq!(t.rows[2], vec!["ü", ""]);
        let source = t.source();
        assert_eq!(
            source.split('\n').collect::<Vec<_>>(),
            vec![
                "| a   |         b\\|c |",
                "| :-- | -----------: |",
                "| 1   | two<br>lines |",
                "| ü   |              |",
            ]
        );
        assert_eq!(Table::parse(&source).unwrap(), t);
        assert_eq!(parse(&source)[0].kind, BlockKind::Table);
        assert_eq!(parse(&source).len(), 1);
    }

    #[test]
    fn no_cell_is_ever_dropped() {
        let t = Table::parse("| a |\n|---|\n| 1 | 2 | 3 |").unwrap();
        assert_eq!(t.rows[1], vec!["1", "2", "3"]);
        assert_eq!(t.columns(), 3);
    }

    #[test]
    fn rows_and_columns_come_and_go() {
        let mut t = Table::new(2, 1);
        t.rows[1][1] = "x".into();
        t.insert_column(0);
        t.insert_row(0);
        assert_eq!(t.rows.len(), 3);
        assert_eq!(t.rows[2], vec!["", "", "x"], "nothing goes above the header");
        t.remove_column(0);
        t.remove_row(0);
        t.remove_row(1);
        assert_eq!(t.rows, vec![vec!["", ""], vec!["", "x"]]);
        t.remove_column(0);
        t.remove_column(0);
        assert_eq!(t.columns(), 1);
        assert_eq!(parse(&t.source())[0].kind, BlockKind::Table);
    }

    #[test]
    fn a_typed_header_becomes_a_table() {
        let (source, row) = from_typed_header("| a | b |").unwrap();
        assert_eq!(source, "| a   | b   |\n| --- | --- |\n|     |     |");
        assert_eq!(&source[row..], "|     |     |");
        for no in ["a | b", "| a", "|---|", "||", "text"] {
            assert!(from_typed_header(no).is_none(), "{no}");
        }
    }

    #[test]
    fn cells_are_found_in_the_source() {
        let source = "| a | b\\|c |\n| - | - |\n| x | y |";
        assert_eq!(cell_at(source, 2), (0, 0));
        assert_eq!(cell_at(source, 7), (0, 1));
        assert_eq!(cell_at(source, source.len()), (1, 1));
        assert_eq!(cell_end(source, 0, 1), source.find("c |").unwrap() + 1);
        let end = cell_end(source, 1, 0);
        assert_eq!(&source[..end], "| a | b\\|c |\n| - | - |\n| x");
        assert_eq!(cell_at("a | b\n- | -\n1 | 2", 16), (1, 1));
    }
}
