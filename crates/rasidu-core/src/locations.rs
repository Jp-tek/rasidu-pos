//! Store locations: pick route, bin grid rules, and code helpers. Pure logic.
use rasidu_api::Milli;

pub const MAX_ROWS: u32 = 26;
pub const MAX_COLUMNS: u32 = 30;
pub const MAX_UNITS_PER_STORE: usize = 60;
pub const MAX_BINS_PER_STORE: usize = 2000;
pub const MAX_SHORT_CODE_LEN: usize = 6;
pub const MAX_BIN_CODE_LEN: usize = 8;
pub const UNIT_KINDS: [&str; 6] = ["CABINET", "SHELF", "FRIDGE", "DRAWERS", "COUNTER", "OTHER"];
/// Prefix of a bin scan code: `LOC:<unit short code>:<bin code>`.
pub const SCAN_PREFIX: &str = "LOC:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PickPattern {
    /// Top row left to right, then the next row.
    #[default]
    RowMajor,
    /// Left to right, then right to left on the next row.
    Serpentine,
    /// Left column top to bottom, then the next column.
    ColumnMajor,
}

impl PickPattern {
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "ROW_MAJOR" => Some(Self::RowMajor),
            "SERPENTINE" => Some(Self::Serpentine),
            "COLUMN_MAJOR" => Some(Self::ColumnMajor),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::RowMajor => "ROW_MAJOR",
            Self::Serpentine => "SERPENTINE",
            Self::ColumnMajor => "COLUMN_MAJOR",
        }
    }
}

// ---------- Pick route ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickUnit {
    pub id: String,
    pub walk_order: i64,
    pub rows: u32,
    pub columns: u32,
    pub pattern: PickPattern,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickBin {
    pub id: String,
    pub unit_id: String,
    /// 0-based top-left cell of the bin.
    pub row: u32,
    pub col: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PickLine {
    pub key: String,
    pub product_id: String,
    pub product_name: String,
    pub qty: Milli,
    /// Bins of the product in the store: (bin id, is primary).
    pub bins: Vec<(String, bool)>,
    /// Old free-text rack of the product. Shown when the product has no bin.
    pub fallback_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedLine {
    pub key: String,
    pub product_id: String,
    pub product_name: String,
    pub qty: Milli,
    /// Other bins that hold the product.
    pub overflow_bin_ids: Vec<String>,
    pub fallback_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedStop {
    /// 1-based, in walking order.
    pub stop_number: u32,
    /// `None` = the last stop, for lines without a location.
    pub bin_id: Option<String>,
    pub unit_id: Option<String>,
    pub walk_key: i64,
    pub lines: Vec<PlannedLine>,
}

/// Position of a cell in the pick pattern of its unit. 0 = first.
pub fn cell_index(pattern: PickPattern, rows: u32, columns: u32, row: u32, col: u32) -> i64 {
    let (rows, columns, row, col) = (
        i64::from(rows),
        i64::from(columns),
        i64::from(row),
        i64::from(col),
    );
    match pattern {
        PickPattern::RowMajor => row * columns + col,
        PickPattern::Serpentine => {
            row * columns
                + if row % 2 == 0 {
                    col
                } else {
                    (columns - 1 - col).max(0)
                }
        }
        PickPattern::ColumnMajor => col * rows + row,
    }
}

/// Sort key of a bin across the units of a store.
pub fn walk_key(unit: &PickUnit, bin: &PickBin) -> i64 {
    unit.walk_order * 100_000 + cell_index(unit.pattern, unit.rows, unit.columns, bin.row, bin.col)
}

/// Key of a bin in the route: (sort key = walk order, unit id, cell index), walk key, unit id.
type BinKey = ((i64, String, i64), i64, String);

/// Plans the pick route.
/// - Each line goes to its primary bin. Without a primary bin, it goes to the bin with the lowest walk key.
/// - Lines in the same bin make one stop. Stops are in walking order and have numbers 1..n.
/// - Lines without a bin make one last stop and keep their rack text.
/// - Lines in a stop are in product-name order. The same input gives the same output.
pub fn plan_pick_route(
    units: &[PickUnit],
    bins: &[PickBin],
    lines: &[PickLine],
) -> Vec<PlannedStop> {
    // Sort key of a bin: (walk order, unit id, cell index). The unit id breaks a tie on the walk order.
    let key_of = |bin_id: &str| -> Option<BinKey> {
        let bin = bins.iter().find(|b| b.id == bin_id)?;
        let unit = units.iter().find(|u| u.id == bin.unit_id)?;
        let cell = cell_index(unit.pattern, unit.rows, unit.columns, bin.row, bin.col);
        Some((
            (unit.walk_order, unit.id.clone(), cell),
            walk_key(unit, bin),
            unit.id.clone(),
        ))
    };
    struct Stop {
        sort: (i64, String, i64),
        walk_key: i64,
        bin_id: String,
        unit_id: String,
        lines: Vec<PlannedLine>,
    }
    let mut stops: Vec<Stop> = Vec::new();
    let mut unlocated: Vec<PlannedLine> = Vec::new();
    for line in lines {
        // Known bins of the line, with their keys.
        let mut known: Vec<(&(String, bool), BinKey)> = line
            .bins
            .iter()
            .filter_map(|b| key_of(&b.0).map(|k| (b, k)))
            .collect();
        known.sort_by(|a, b| a.1 .0.cmp(&b.1 .0).then_with(|| a.0 .0.cmp(&b.0 .0)));
        let chosen =
            known
                .iter()
                .position(|(b, _)| b.1)
                .or(if known.is_empty() { None } else { Some(0) });
        let mut planned = PlannedLine {
            key: line.key.clone(),
            product_id: line.product_id.clone(),
            product_name: line.product_name.clone(),
            qty: line.qty,
            overflow_bin_ids: Vec::new(),
            fallback_text: line.fallback_text.clone(),
        };
        match chosen {
            None => unlocated.push(planned),
            Some(i) => {
                planned.overflow_bin_ids = known
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .map(|(_, (b, _))| b.0.clone())
                    .collect();
                let (bin, (sort, walk_key, unit_id)) = &known[i];
                match stops.iter_mut().find(|s| s.bin_id == bin.0) {
                    Some(stop) => stop.lines.push(planned),
                    None => stops.push(Stop {
                        sort: sort.clone(),
                        walk_key: *walk_key,
                        bin_id: bin.0.clone(),
                        unit_id: unit_id.clone(),
                        lines: vec![planned],
                    }),
                }
            }
        }
    }
    stops.sort_by(|a, b| a.sort.cmp(&b.sort).then_with(|| a.bin_id.cmp(&b.bin_id)));
    let by_name = |a: &PlannedLine, b: &PlannedLine| {
        a.product_name
            .to_lowercase()
            .cmp(&b.product_name.to_lowercase())
            .then_with(|| a.key.cmp(&b.key))
    };
    let mut out: Vec<PlannedStop> = Vec::new();
    for mut stop in stops {
        stop.lines.sort_by(by_name);
        out.push(PlannedStop {
            stop_number: out.len() as u32 + 1,
            bin_id: Some(stop.bin_id),
            unit_id: Some(stop.unit_id),
            walk_key: stop.walk_key,
            lines: stop.lines,
        });
    }
    if !unlocated.is_empty() {
        unlocated.sort_by(by_name);
        out.push(PlannedStop {
            stop_number: out.len() as u32 + 1,
            bin_id: None,
            unit_id: None,
            walk_key: i64::MAX,
            lines: unlocated,
        });
    }
    out
}

// ---------- Bin grid ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridBin {
    pub id: String,
    pub code: String,
    pub row: u32,
    pub col: u32,
    pub row_span: u32,
    pub col_span: u32,
}

impl GridBin {
    fn covers(&self, row: u32, col: u32) -> bool {
        row >= self.row
            && row < self.row + self.row_span
            && col >= self.col
            && col < self.col + self.col_span
    }
}

/// Default bin code: row letter and 1-based column number. Row 1, column 2 gives "B3".
pub fn derive_bin_code(row: u32, col: u32) -> String {
    let letter = char::from(b'A' + (row.min(MAX_ROWS - 1)) as u8);
    format!("{letter}{}", col + 1)
}

/// Checks the size of a unit.
pub fn validate_unit_size(rows: u32, columns: u32) -> Result<(), String> {
    if !(1..=MAX_ROWS).contains(&rows) || !(1..=MAX_COLUMNS).contains(&columns) {
        return Err(format!(
            "A unit has 1 to {MAX_ROWS} rows and 1 to {MAX_COLUMNS} columns."
        ));
    }
    Ok(())
}

/// Checks a bin code: 1 to 8 characters, letters, digits, and '-'.
pub fn validate_bin_code(code: &str) -> Result<(), String> {
    let ok = !code.is_empty()
        && code.len() <= MAX_BIN_CODE_LEN
        && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "A bin code has 1 to {MAX_BIN_CODE_LEN} letters, digits, or '-'."
        ))
    }
}

/// Checks a short code: 1 to 6 characters, letters, digits, space, and '-'.
pub fn validate_short_code(code: &str) -> Result<(), String> {
    let ok = !code.trim().is_empty()
        && code.len() <= MAX_SHORT_CODE_LEN
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '-');
    if ok {
        Ok(())
    } else {
        Err(format!(
            "A short code has 1 to {MAX_SHORT_CODE_LEN} letters, digits, spaces, or '-'."
        ))
    }
}

/// Checks the bins of a unit: each bin is in the grid, no two bins overlap, and no two bins have the same code.
pub fn validate_bin_grid(rows: u32, columns: u32, bins: &[GridBin]) -> Result<(), String> {
    validate_unit_size(rows, columns)?;
    let mut owner: Vec<Option<usize>> = vec![None; (rows * columns) as usize];
    for (i, bin) in bins.iter().enumerate() {
        if bin.row_span == 0
            || bin.col_span == 0
            || bin.row + bin.row_span > rows
            || bin.col + bin.col_span > columns
        {
            return Err(format!("Bin {} is out of the grid.", bin.code));
        }
        if bins[..i]
            .iter()
            .any(|b| b.code.eq_ignore_ascii_case(&bin.code))
        {
            return Err(format!("The bin code {} is used two times.", bin.code));
        }
        for r in bin.row..bin.row + bin.row_span {
            for c in bin.col..bin.col + bin.col_span {
                let cell = &mut owner[(r * columns + c) as usize];
                if let Some(other) = cell {
                    return Err(format!(
                        "Bins {} and {} overlap.",
                        bins[*other].code, bin.code
                    ));
                }
                *cell = Some(i);
            }
        }
    }
    Ok(())
}

/// Result of a resize.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ResizePlan {
    /// Ids of bins with the top-left cell out of the new grid. They are removed.
    pub remove: Vec<String>,
    /// Bins cut by the new edge: (id, new row span, new column span).
    pub clip: Vec<(String, u32, u32)>,
    /// New 1×1 cells: (row, column). The code is `derive_bin_code`.
    pub create: Vec<(u32, u32)>,
}

/// Plans a resize of a unit.
/// - A bin with its top-left cell out of the new grid is removed.
/// - A merged bin that the new edge cuts is clipped.
/// - Each cell without a bin gets a new 1×1 bin.
/// - Bins keep their id, so products stay attached.
pub fn resize_unit(
    bins: &[GridBin],
    new_rows: u32,
    new_columns: u32,
) -> Result<ResizePlan, String> {
    validate_unit_size(new_rows, new_columns)?;
    let mut plan = ResizePlan::default();
    let mut kept: Vec<GridBin> = Vec::new();
    for bin in bins {
        if bin.row >= new_rows || bin.col >= new_columns {
            plan.remove.push(bin.id.clone());
            continue;
        }
        let row_span = bin.row_span.min(new_rows - bin.row);
        let col_span = bin.col_span.min(new_columns - bin.col);
        if row_span != bin.row_span || col_span != bin.col_span {
            plan.clip.push((bin.id.clone(), row_span, col_span));
        }
        kept.push(GridBin {
            row_span,
            col_span,
            ..bin.clone()
        });
    }
    for row in 0..new_rows {
        for col in 0..new_columns {
            if !kept.iter().any(|b| b.covers(row, col)) {
                plan.create.push((row, col));
            }
        }
    }
    Ok(plan)
}

/// Checks that the bins fill one rectangle with no gap. Returns (row, column, row span, column span).
/// The bin at the top-left cell of the rectangle is the bin that stays after a merge.
pub fn merge_rect(bins: &[GridBin]) -> Result<(u32, u32, u32, u32), String> {
    if bins.len() < 2 {
        return Err("Select two bins or more to merge.".to_string());
    }
    let row = bins.iter().map(|b| b.row).min().unwrap_or(0);
    let col = bins.iter().map(|b| b.col).min().unwrap_or(0);
    let row_end = bins.iter().map(|b| b.row + b.row_span).max().unwrap_or(0);
    let col_end = bins.iter().map(|b| b.col + b.col_span).max().unwrap_or(0);
    let area: u32 = bins.iter().map(|b| b.row_span * b.col_span).sum();
    // The bins of a correct grid do not overlap. Thus equal areas mean that the bins fill the rectangle.
    if area != (row_end - row) * (col_end - col) {
        return Err("The selected bins must make one full rectangle.".to_string());
    }
    Ok((row, col, row_end - row, col_end - col))
}

/// Cells of a merged bin that become new bins after a split. The top-left cell stays with the old bin.
pub fn split_cells(bin: &GridBin) -> Vec<(u32, u32)> {
    let mut cells = Vec::new();
    for row in bin.row..bin.row + bin.row_span {
        for col in bin.col..bin.col + bin.col_span {
            if (row, col) != (bin.row, bin.col) {
                cells.push((row, col));
            }
        }
    }
    cells
}

// ---------- Codes and text ----------

/// Makes a short code from a unit name. "Cabinet 3" gives "Cab 3". "Fridge" gives "Fri".
/// "Counter drawers" gives "CD". The result has 6 characters or fewer.
pub fn short_code_from_name(name: &str) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect();
    let number = words
        .iter()
        .rev()
        .find(|w| w.chars().all(|c| c.is_ascii_digit()))
        .cloned();
    let text: Vec<&String> = words
        .iter()
        .filter(|w| !w.chars().all(|c| c.is_ascii_digit()))
        .collect();
    let capital = |w: &str, n: usize| -> String {
        let mut out = String::new();
        for (i, c) in w.chars().take(n).enumerate() {
            out.push(if i == 0 {
                c.to_ascii_uppercase()
            } else {
                c.to_ascii_lowercase()
            });
        }
        out
    };
    let code = match (text.first(), number) {
        (None, Some(n)) => n,
        (None, None) => "U".to_string(),
        (Some(first), Some(n)) => {
            let n: String = n.chars().take(2).collect();
            format!(
                "{} {n}",
                capital(first, MAX_SHORT_CODE_LEN - 1 - n.len().min(3))
                    .chars()
                    .take(3)
                    .collect::<String>()
            )
        }
        (Some(first), None) if text.len() == 1 => capital(first, 3),
        (Some(_), None) => text
            .iter()
            .filter_map(|w| w.chars().next())
            .map(|c| c.to_ascii_uppercase())
            .take(4)
            .collect(),
    };
    code.chars().take(MAX_SHORT_CODE_LEN).collect()
}

/// Scan code that the bin label shows: `LOC:<unit short code>:<bin code>`.
pub fn bin_scan_code(short_code: &str, bin_code: &str) -> String {
    format!("{SCAN_PREFIX}{short_code}:{bin_code}")
}

/// Parses a bin scan code. Returns (unit short code, bin code). The prefix check ignores the case.
pub fn parse_bin_scan_code(text: &str) -> Option<(String, String)> {
    let text = text.trim();
    let head = text.get(..SCAN_PREFIX.len())?;
    if !head.eq_ignore_ascii_case(SCAN_PREFIX) {
        return None;
    }
    let (unit, bin) = text[SCAN_PREFIX.len()..].rsplit_once(':')?;
    let (unit, bin) = (unit.trim(), bin.trim());
    if unit.is_empty() || bin.is_empty() {
        return None;
    }
    Some((unit.to_string(), bin.to_string()))
}

/// A slot from the old free-text rack field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RackSlot {
    /// Unit letters in upper case: "A", "AB".
    pub unit: String,
    /// 1-based slot number.
    pub slot: u32,
    /// The text marks the rack as locked.
    pub is_locked: bool,
}

/// Parses rack text. Form: optional word (`rack`, `cab`, `cabinet`, `r`), 1 or 2 letters,
/// optional separator (`-`, `/`, space), 1 or 2 digits.
/// "A1", "a-1", "Rack B 12", and "D1 (locked)" parse. "Top shelf" does not parse.
pub fn parse_rack_text(text: &str) -> Option<RackSlot> {
    let lower = text.trim().to_ascii_lowercase();
    let mut rest = lower.as_str();
    for word in ["cabinet", "rack", "cab"] {
        if let Some(r) = rest.strip_prefix(word) {
            // The word must end here: "rackA1" is not a rack word plus a slot.
            if r.starts_with(|c: char| !c.is_ascii_alphabetic()) {
                rest = r.trim_start();
                break;
            }
        }
    }
    // A single "r" is a prefix only when letters come after it: "R B 12".
    if let Some(r) = rest.strip_prefix("r ") {
        if r.trim_start()
            .starts_with(|c: char| c.is_ascii_alphabetic())
        {
            rest = r.trim_start();
        }
    }
    let letters: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphabetic())
        .collect();
    if letters.is_empty() || letters.len() > 2 {
        return None;
    }
    let after = rest[letters.len()..].trim_start();
    let after = after.strip_prefix(['-', '/']).unwrap_or(after).trim_start();
    let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 2 {
        return None;
    }
    let tail = &after[digits.len()..];
    // The number must end at a word boundary.
    if tail.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        return None;
    }
    let slot: u32 = digits.parse().ok()?;
    if slot == 0 {
        return None;
    }
    Some(RackSlot {
        unit: letters.to_ascii_uppercase(),
        slot,
        is_locked: tail.contains("lock"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(id: &str, walk_order: i64, rows: u32, columns: u32, pattern: PickPattern) -> PickUnit {
        PickUnit {
            id: id.into(),
            walk_order,
            rows,
            columns,
            pattern,
        }
    }

    fn bin(id: &str, unit_id: &str, row: u32, col: u32) -> PickBin {
        PickBin {
            id: id.into(),
            unit_id: unit_id.into(),
            row,
            col,
        }
    }

    fn line(key: &str, name: &str, bins: &[(&str, bool)], rack: &str) -> PickLine {
        PickLine {
            key: key.into(),
            product_id: format!("p-{key}"),
            product_name: name.into(),
            qty: 1000,
            bins: bins.iter().map(|(b, p)| (b.to_string(), *p)).collect(),
            fallback_text: rack.into(),
        }
    }

    fn grid(id: &str, row: u32, col: u32, row_span: u32, col_span: u32) -> GridBin {
        GridBin {
            id: id.into(),
            code: id.into(),
            row,
            col,
            row_span,
            col_span,
        }
    }

    /// A full grid of 1×1 bins. The id of a bin is its derived code.
    fn full_grid(rows: u32, columns: u32) -> Vec<GridBin> {
        (0..rows)
            .flat_map(|r| (0..columns).map(move |c| (r, c)))
            .map(|(r, c)| grid(&derive_bin_code(r, c), r, c, 1, 1))
            .collect()
    }

    #[test]
    fn cell_index_for_each_pattern() {
        // 3 rows, 4 columns.
        let order = |p: PickPattern| -> Vec<String> {
            let mut cells: Vec<(i64, String)> = (0..3)
                .flat_map(|r| (0..4).map(move |c| (r, c)))
                .map(|(r, c)| (cell_index(p, 3, 4, r, c), derive_bin_code(r, c)))
                .collect();
            cells.sort();
            cells.into_iter().map(|c| c.1).collect()
        };
        assert_eq!(
            order(PickPattern::RowMajor).join(" "),
            "A1 A2 A3 A4 B1 B2 B3 B4 C1 C2 C3 C4"
        );
        assert_eq!(
            order(PickPattern::Serpentine).join(" "),
            "A1 A2 A3 A4 B4 B3 B2 B1 C1 C2 C3 C4"
        );
        assert_eq!(
            order(PickPattern::ColumnMajor).join(" "),
            "A1 B1 C1 A2 B2 C2 A3 B3 C3 A4 B4 C4"
        );
        for p in [
            PickPattern::RowMajor,
            PickPattern::Serpentine,
            PickPattern::ColumnMajor,
        ] {
            assert_eq!(PickPattern::parse(p.as_str()), Some(p));
        }
        assert_eq!(PickPattern::parse("ZIGZAG"), None);
    }

    #[test]
    fn route_follows_the_walk_order_and_the_pattern() {
        let units = vec![
            unit("u2", 1, 2, 3, PickPattern::RowMajor),
            unit("u1", 0, 2, 3, PickPattern::Serpentine),
        ];
        let bins = vec![
            bin("u1-a1", "u1", 0, 0),
            bin("u1-b1", "u1", 1, 0),
            bin("u1-b3", "u1", 1, 2),
            bin("u2-a2", "u2", 0, 1),
            bin("u2-b1", "u2", 1, 0),
        ];
        let lines = vec![
            line("1", "Zinc", &[("u2-b1", true)], ""),
            line("2", "Aspirin", &[("u1-b1", true)], ""),
            line("3", "Brufen", &[("u1-b3", true)], ""),
            line("4", "Cetirizine", &[("u2-a2", true)], ""),
            line("5", "Dolo", &[("u1-a1", true)], ""),
            line("6", "Eno", &[], "Top shelf"),
            line("7", "Crocin", &[("u1-b3", true)], ""),
            line("8", "Avil", &[], ""),
        ];
        let stops = plan_pick_route(&units, &bins, &lines);
        let summary: Vec<(u32, Option<&str>, Vec<&str>)> = stops
            .iter()
            .map(|s| {
                (
                    s.stop_number,
                    s.bin_id.as_deref(),
                    s.lines.iter().map(|l| l.product_name.as_str()).collect(),
                )
            })
            .collect();
        // Unit u1 is first (walk order 0). Serpentine: row B goes right to left, so B3 is before B1.
        assert_eq!(
            summary,
            vec![
                (1, Some("u1-a1"), vec!["Dolo"]),
                (2, Some("u1-b3"), vec!["Brufen", "Crocin"]),
                (3, Some("u1-b1"), vec!["Aspirin"]),
                (4, Some("u2-a2"), vec!["Cetirizine"]),
                (5, Some("u2-b1"), vec!["Zinc"]),
                (6, None, vec!["Avil", "Eno"]),
            ]
        );
        assert_eq!(stops[5].lines[1].fallback_text, "Top shelf");
        assert_eq!(stops[1].unit_id.as_deref(), Some("u1"));
        assert!(stops.windows(2).all(|w| w[0].walk_key <= w[1].walk_key));
    }

    #[test]
    fn route_uses_the_primary_bin_and_lists_the_overflow() {
        let units = vec![
            unit("u1", 0, 2, 2, PickPattern::RowMajor),
            unit("u2", 1, 2, 2, PickPattern::RowMajor),
        ];
        let bins = vec![
            bin("near", "u1", 0, 0),
            bin("far", "u2", 1, 1),
            bin("mid", "u1", 1, 1),
        ];
        // The primary bin wins, also when a different bin is nearer.
        let stops = plan_pick_route(
            &units,
            &bins,
            &[line(
                "1",
                "A",
                &[("near", false), ("far", true), ("mid", false)],
                "",
            )],
        );
        assert_eq!(stops[0].bin_id.as_deref(), Some("far"));
        assert_eq!(
            stops[0].lines[0].overflow_bin_ids,
            vec!["near".to_string(), "mid".to_string()]
        );
        // Without a primary bin, the lowest walk key wins.
        let stops = plan_pick_route(
            &units,
            &bins,
            &[line("1", "A", &[("far", false), ("mid", false)], "")],
        );
        assert_eq!(stops[0].bin_id.as_deref(), Some("mid"));
        // A bin that is not in the store data (deleted unit) does not count.
        let stops = plan_pick_route(&units, &bins, &[line("1", "A", &[("gone", true)], "R1")]);
        assert_eq!(
            (
                stops.len(),
                stops[0].bin_id.clone(),
                stops[0].lines[0].fallback_text.as_str()
            ),
            (1, None, "R1")
        );
        assert!(plan_pick_route(&units, &bins, &[]).is_empty());
    }

    #[test]
    fn route_uses_the_top_left_cell_of_a_merged_bin_and_breaks_ties_by_unit_id() {
        // A merged bin covers B1 and B2. Its key comes from B1.
        let units = vec![
            unit("ub", 0, 2, 3, PickPattern::RowMajor),
            unit("ua", 0, 2, 3, PickPattern::RowMajor),
        ];
        let bins = vec![
            bin("merged", "ub", 1, 0),
            bin("b3", "ub", 1, 2),
            bin("a3", "ub", 0, 2),
            bin("other", "ua", 1, 2),
        ];
        let lines = vec![
            line("1", "P", &[("b3", true)], ""),
            line("2", "Q", &[("merged", true)], ""),
            line("3", "R", &[("a3", true)], ""),
            line("4", "S", &[("other", true)], ""),
        ];
        let stops = plan_pick_route(&units, &bins, &lines);
        // Same walk order: unit "ua" is before "ub" by id.
        assert_eq!(
            stops
                .iter()
                .map(|s| s.bin_id.clone().unwrap_or_default())
                .collect::<Vec<_>>(),
            vec!["other", "a3", "merged", "b3"]
        );
    }

    #[test]
    fn route_properties_hold_for_many_inputs() {
        let units: Vec<PickUnit> = (0..4)
            .map(|i| {
                unit(
                    &format!("u{i}"),
                    i64::from(3 - i),
                    3,
                    4,
                    [
                        PickPattern::RowMajor,
                        PickPattern::Serpentine,
                        PickPattern::ColumnMajor,
                    ][(i % 3) as usize],
                )
            })
            .collect();
        let bins: Vec<PickBin> = units
            .iter()
            .flat_map(|u| {
                (0..3)
                    .flat_map(move |r| (0..4).map(move |c| (r, c)))
                    .map(move |(r, c)| bin(&format!("{}-{r}-{c}", u.id), &u.id, r, c))
            })
            .collect();
        let mut seed: u64 = 7;
        let mut next = |m: u64| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % m
        };
        for _ in 0..200 {
            let count = 1 + next(12);
            let lines: Vec<PickLine> = (0..count)
                .map(|i| {
                    let n = next(4) as usize;
                    let picked: Vec<(String, bool)> = (0..n)
                        .map(|j| (bins[next(bins.len() as u64) as usize].id.clone(), j == 1))
                        .collect();
                    PickLine {
                        key: format!("k{i}"),
                        product_id: format!("p{i}"),
                        product_name: format!("N{}", next(50)),
                        qty: 1000,
                        bins: picked,
                        fallback_text: String::new(),
                    }
                })
                .collect();
            let stops = plan_pick_route(&units, &bins, &lines);
            // Each line is in exactly one stop.
            let mut keys: Vec<&str> = stops
                .iter()
                .flat_map(|s| s.lines.iter().map(|l| l.key.as_str()))
                .collect();
            keys.sort_unstable();
            let mut expected: Vec<&str> = lines.iter().map(|l| l.key.as_str()).collect();
            expected.sort_unstable();
            assert_eq!(keys, expected);
            // Stop numbers are 1..n. Walk keys do not decrease. Only the last stop can be without a bin.
            assert!(stops
                .iter()
                .enumerate()
                .all(|(i, s)| s.stop_number as usize == i + 1));
            assert!(stops.windows(2).all(|w| w[0].walk_key <= w[1].walk_key));
            assert!(stops.iter().rev().skip(1).all(|s| s.bin_id.is_some()));
            // The same input gives the same output.
            assert_eq!(stops, plan_pick_route(&units, &bins, &lines));
            // One more line does not change the relative order of the stops.
            let mut more = lines.clone();
            more.push(PickLine {
                key: "extra".into(),
                product_name: "Extra".into(),
                bins: vec![(bins[next(bins.len() as u64) as usize].id.clone(), true)],
                ..PickLine::default()
            });
            let after: Vec<Option<String>> = plan_pick_route(&units, &bins, &more)
                .into_iter()
                .map(|s| s.bin_id)
                .collect();
            let before: Vec<Option<String>> = stops.into_iter().map(|s| s.bin_id).collect();
            let kept: Vec<Option<String>> =
                after.into_iter().filter(|b| before.contains(b)).collect();
            assert_eq!(kept, before);
        }
    }

    #[test]
    fn bin_codes() {
        assert_eq!(derive_bin_code(0, 0), "A1");
        assert_eq!(derive_bin_code(1, 2), "B3");
        assert_eq!(derive_bin_code(25, 29), "Z30");
        assert!(validate_bin_code("B3").is_ok());
        assert!(validate_bin_code("TOP-1").is_ok());
        assert!(validate_bin_code("").is_err());
        assert!(validate_bin_code("TOO-LONG-1").is_err());
        assert!(validate_bin_code("A 1").is_err());
        assert!(validate_short_code("Cab 2").is_ok());
        assert!(validate_short_code("Cabinet").is_err());
        assert!(validate_short_code(" ").is_err());
        assert!(validate_short_code("A:1").is_err());
    }

    #[test]
    fn grid_validation() {
        assert!(validate_bin_grid(2, 3, &full_grid(2, 3)).is_ok());
        // A merged bin with the cells that it covers removed.
        let mut merged = full_grid(2, 3);
        merged.retain(|b| b.id != "A2" && b.id != "B1" && b.id != "B2");
        merged[0] = grid("A1", 0, 0, 2, 2);
        assert!(validate_bin_grid(2, 3, &merged).is_ok());
        // Overlap: the merged bin and a cell under it.
        let mut overlap = merged.clone();
        overlap.push(grid("B2", 1, 1, 1, 1));
        assert!(validate_bin_grid(2, 3, &overlap)
            .unwrap_err()
            .contains("overlap"));
        // Out of the grid.
        assert!(validate_bin_grid(2, 3, &[grid("A3", 0, 2, 1, 2)])
            .unwrap_err()
            .contains("out of the grid"));
        assert!(validate_bin_grid(2, 3, &[grid("C1", 2, 0, 1, 1)]).is_err());
        assert!(validate_bin_grid(2, 3, &[grid("A1", 0, 0, 0, 1)]).is_err());
        // The same code two times, with a different case.
        let twice = vec![
            grid("a1", 0, 0, 1, 1),
            GridBin {
                id: "x".into(),
                ..grid("A1", 0, 1, 1, 1)
            },
        ];
        assert!(validate_bin_grid(2, 3, &twice)
            .unwrap_err()
            .contains("two times"));
        // Size limits.
        assert!(validate_bin_grid(0, 3, &[]).is_err());
        assert!(validate_bin_grid(27, 3, &[]).is_err());
        assert!(validate_bin_grid(26, 31, &[]).is_err());
        assert!(validate_bin_grid(26, 30, &full_grid(26, 30)).is_ok());
    }

    #[test]
    fn resize_rules() {
        // Grow 2×2 to 3×3: five new cells.
        let plan = resize_unit(&full_grid(2, 2), 3, 3).unwrap();
        assert!(plan.remove.is_empty() && plan.clip.is_empty());
        assert_eq!(plan.create, vec![(0, 2), (1, 2), (2, 0), (2, 1), (2, 2)]);
        // Shrink 3×3 to 2×2: the bins of row C and column 3 go.
        let plan = resize_unit(&full_grid(3, 3), 2, 2).unwrap();
        assert_eq!(plan.remove, vec!["A3", "B3", "C1", "C2", "C3"]);
        assert!(plan.create.is_empty() && plan.clip.is_empty());
        // A merged bin (A2 to B3) cut by the new edge is clipped to A2 to B2.
        let mut bins = full_grid(2, 3);
        bins.retain(|b| !["A3", "B2", "B3"].contains(&b.id.as_str()));
        bins[1] = grid("A2", 0, 1, 2, 2);
        assert!(validate_bin_grid(2, 3, &bins).is_ok());
        let plan = resize_unit(&bins, 2, 2).unwrap();
        assert_eq!(plan.clip, vec![("A2".to_string(), 2, 1)]);
        assert!(plan.remove.is_empty() && plan.create.is_empty());
        // The same bin with its top-left cell out of the grid is removed. Its other cells get new bins.
        let plan = resize_unit(&bins, 2, 1).unwrap();
        assert_eq!(plan.remove, vec!["A2".to_string()]);
        assert!(plan.create.is_empty());
        // Grow again after a clip: the cells that the bin lost come back as new bins.
        let clipped: Vec<GridBin> = vec![
            grid("A1", 0, 0, 1, 1),
            grid("A2", 0, 1, 2, 1),
            grid("B1", 1, 0, 1, 1),
        ];
        assert_eq!(
            resize_unit(&clipped, 2, 3).unwrap().create,
            vec![(0, 2), (1, 2)]
        );
        // No change.
        assert_eq!(
            resize_unit(&full_grid(2, 2), 2, 2).unwrap(),
            ResizePlan::default()
        );
        assert!(resize_unit(&full_grid(2, 2), 0, 2).is_err());
        assert!(resize_unit(&full_grid(2, 2), 2, 31).is_err());
    }

    #[test]
    fn merge_and_split_rules() {
        let bins = full_grid(3, 3);
        let pick = |ids: &[&str]| -> Vec<GridBin> {
            bins.iter()
                .filter(|b| ids.contains(&b.id.as_str()))
                .cloned()
                .collect()
        };
        assert_eq!(merge_rect(&pick(&["A1", "A2"])), Ok((0, 0, 1, 2)));
        assert_eq!(
            merge_rect(&pick(&["B2", "B3", "C2", "C3"])),
            Ok((1, 1, 2, 2))
        );
        // An L shape and two cells that do not touch are not rectangles.
        assert!(merge_rect(&pick(&["A1", "A2", "B1"])).is_err());
        assert!(merge_rect(&pick(&["A1", "A3"])).is_err());
        assert!(merge_rect(&pick(&["A1"])).is_err());
        // A merged bin plus a cell make a larger rectangle.
        let merged = vec![
            grid("A1", 0, 0, 2, 1),
            grid("A2", 0, 1, 1, 1),
            grid("B2", 1, 1, 1, 1),
        ];
        assert_eq!(merge_rect(&merged), Ok((0, 0, 2, 2)));
        assert_eq!(
            split_cells(&grid("A1", 0, 0, 2, 2)),
            vec![(0, 1), (1, 0), (1, 1)]
        );
        assert!(split_cells(&grid("A1", 0, 0, 1, 1)).is_empty());
    }

    #[test]
    fn short_codes_from_names() {
        assert_eq!(short_code_from_name("Cabinet 3"), "Cab 3");
        assert_eq!(short_code_from_name("cabinet 12"), "Cab 12");
        assert_eq!(short_code_from_name("Fridge"), "Fri");
        assert_eq!(short_code_from_name("Counter drawers"), "CD");
        assert_eq!(short_code_from_name("Shelf 1"), "She 1");
        assert_eq!(short_code_from_name("Rack A"), "RA");
        assert_eq!(short_code_from_name("7"), "7");
        assert_eq!(short_code_from_name(""), "U");
        assert_eq!(short_code_from_name("Top shelf near the door"), "TSNT");
        for name in [
            "Cabinet 3",
            "A very long name 123456",
            "x",
            "Fridge-2",
            "ab cd ef gh ij",
        ] {
            let code = short_code_from_name(name);
            assert!(validate_short_code(&code).is_ok(), "{name} -> {code}");
        }
    }

    #[test]
    fn scan_codes() {
        assert_eq!(bin_scan_code("Cab 2", "B3"), "LOC:Cab 2:B3");
        assert_eq!(
            parse_bin_scan_code("LOC:Cab 2:B3"),
            Some(("Cab 2".into(), "B3".into()))
        );
        assert_eq!(
            parse_bin_scan_code(" loc:F:a1 "),
            Some(("F".into(), "a1".into()))
        );
        assert_eq!(parse_bin_scan_code("8901000000035"), None);
        assert_eq!(parse_bin_scan_code("LOC:B3"), None);
        assert_eq!(parse_bin_scan_code("LOC::B3"), None);
        assert_eq!(parse_bin_scan_code("LO"), None);
    }

    #[test]
    fn rack_text() {
        let slot = |unit: &str, slot: u32, is_locked: bool| {
            Some(RackSlot {
                unit: unit.into(),
                slot,
                is_locked,
            })
        };
        assert_eq!(parse_rack_text("A1"), slot("A", 1, false));
        assert_eq!(parse_rack_text("a-1"), slot("A", 1, false));
        assert_eq!(parse_rack_text("Rack B 12"), slot("B", 12, false));
        assert_eq!(parse_rack_text("D1 (locked)"), slot("D", 1, true));
        assert_eq!(parse_rack_text("cab C/7"), slot("C", 7, false));
        assert_eq!(parse_rack_text("Cabinet AB 3"), slot("AB", 3, false));
        assert_eq!(parse_rack_text("R B 2"), slot("B", 2, false));
        assert_eq!(parse_rack_text("  r3 "), slot("R", 3, false));
        assert_eq!(parse_rack_text("Top shelf"), None);
        assert_eq!(parse_rack_text(""), None);
        assert_eq!(parse_rack_text("A"), None);
        assert_eq!(parse_rack_text("12"), None);
        assert_eq!(parse_rack_text("A0"), None);
        assert_eq!(parse_rack_text("A123"), None);
        assert_eq!(parse_rack_text("ABC1"), None);
        assert_eq!(parse_rack_text("A1b"), None);
    }
}
