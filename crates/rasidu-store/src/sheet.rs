//! Reads a table file (CSV or XLSX) as text cells. The purchase import uses it.
//! It does not change the text: the caller reads the numbers and the dates.
use calamine::{DataRef, Reader, Xlsx};
use rasidu_api::{ApiError, ApiResult};
use std::io::Cursor;
use std::path::Path;

/// The largest file that the import reads.
const MAX_BYTES: u64 = 20 * 1024 * 1024;
const MAX_ROWS: usize = 20_000;
const MAX_COLS: usize = 200;

/// One row that has text. `no` is the row number in the file, from 1.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SheetRow {
    pub no: u32,
    pub cells: Vec<String>,
}

/// The rows of one sheet. Empty rows are not in `rows`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sheet {
    /// The names of the sheets in the file. Empty for a CSV file.
    pub names: Vec<String>,
    /// The index of the sheet in `names`.
    pub current: usize,
    pub rows: Vec<SheetRow>,
}

fn bad(text: impl Into<String>) -> ApiError {
    ApiError::Validation(text.into())
}

/// Reads the file. `sheet` = index of the sheet for XLSX. `None` = the first sheet that has rows.
pub fn read_file(path: &Path, sheet: Option<usize>) -> ApiResult<Sheet> {
    let cannot = |e: std::io::Error| bad(format!("Rasidu cannot read the file: {e}"));
    let meta = std::fs::metadata(path).map_err(cannot)?;
    if !meta.is_file() {
        return Err(bad("This is not a file. Select a CSV or XLSX file."));
    }
    if meta.len() > MAX_BYTES {
        return Err(bad("The file is larger than 20 MB. Select a smaller file."));
    }
    read_bytes(std::fs::read(path).map_err(cannot)?, sheet)
}

/// Reads the content of a file. The content gives the type, not the file name.
pub fn read_bytes(bytes: Vec<u8>, sheet: Option<usize>) -> ApiResult<Sheet> {
    if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        return Err(bad(
            "This is an old Excel file (.xls) or a file with a password. Open it in Excel and save it as XLSX or CSV.",
        ));
    }
    let out = if bytes.starts_with(b"PK") {
        read_xlsx(bytes, sheet)?
    } else {
        let text = decode_text(&bytes)?;
        let start = text.trim_start().get(..5).unwrap_or("").to_lowercase();
        if start == "<html" || start == "<!doc" || start == "<?xml" || start == "<tabl" {
            return Err(bad(
                "This file is a web page, not a table. Open it in Excel and save it as XLSX or CSV.",
            ));
        }
        Sheet {
            rows: parse_delimited(&text, find_delimiter(&text))?,
            ..Sheet::default()
        }
    };
    if out.rows.is_empty() {
        return Err(bad(if out.names.len() > 1 {
            "This sheet is empty. Select a different sheet."
        } else {
            "The file is empty."
        }));
    }
    Ok(out)
}

// ---------- CSV ----------

/// Windows-1252 characters from 0x80 to 0x9F. The other bytes are equal to Latin-1.
const CP1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}',
    '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

/// Text of the bytes: UTF-8, UTF-16 with a byte order mark, or Windows-1252.
pub fn decode_text(bytes: &[u8]) -> ApiResult<String> {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|b| unit(*b)).collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return Ok(utf16(rest, u16::from_le_bytes));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return Ok(utf16(rest, u16::from_be_bytes));
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if bytes.contains(&0) {
        return Err(bad("This file is not a table. Select a CSV or XLSX file."));
    }
    Ok(match std::str::from_utf8(bytes) {
        Ok(t) => t.to_string(),
        Err(_) => bytes
            .iter()
            .map(|b| match b {
                0x80..=0x9F => CP1252[usize::from(b - 0x80)],
                _ => char::from(*b),
            })
            .collect(),
    })
}

/// The separator that most of the first lines have: comma, semicolon, tab or pipe.
fn find_delimiter(text: &str) -> char {
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(30)
        .collect();
    let score = |d: char| -> usize {
        let mut quoted = false;
        lines
            .iter()
            .map(|l| {
                l.chars()
                    .filter(|c| {
                        if *c == '"' {
                            quoted = !quoted;
                        }
                        *c == d && !quoted
                    })
                    .count()
                    .min(40)
            })
            .sum()
    };
    let mut best = (',', score(','));
    for d in ['\t', ';', '|'] {
        let s = score(d);
        if s > best.1 {
            best = (d, s);
        }
    }
    best.0
}

/// Parses CSV text (RFC 4180). A quote mark starts a quoted cell only at the start of a cell,
/// so that `Pipe 5"` stays as it is. The row numbers count each line break, also in quoted cells.
fn parse_delimited(text: &str, delimiter: char) -> ApiResult<Vec<SheetRow>> {
    let mut rows = Vec::new();
    let mut cells: Vec<String> = Vec::new();
    let mut cell = String::new();
    let (mut line, mut start) = (1u32, 1u32);
    let mut quoted = false;
    // The current cell started with a quote mark that is closed.
    let mut closed = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        // CRLF, LF and CR end a line.
        let newline = match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                true
            }
            '\n' => true,
            _ => false,
        };
        if quoted {
            if newline {
                line += 1;
                cell.push(' ');
            } else if c != '"' {
                cell.push(c);
            } else if chars.peek() == Some(&'"') {
                chars.next();
                cell.push('"');
            } else {
                quoted = false;
                closed = true;
            }
            continue;
        }
        if newline {
            cells.push(std::mem::take(&mut cell));
            push_row(&mut rows, start, std::mem::take(&mut cells))?;
            line += 1;
            start = line;
            closed = false;
        } else if c == delimiter {
            cells.push(std::mem::take(&mut cell));
            closed = false;
        } else if c == '"' && !closed && cell.trim().is_empty() {
            cell.clear();
            quoted = true;
        } else {
            cell.push(c);
        }
    }
    if quoted {
        return Err(bad(format!(
            "A quote mark in row {start} has no end. Correct the file, or save it as XLSX."
        )));
    }
    cells.push(cell);
    push_row(&mut rows, start, cells)?;
    Ok(rows)
}

fn push_row(rows: &mut Vec<SheetRow>, no: u32, mut cells: Vec<String>) -> ApiResult<()> {
    for c in &mut cells {
        *c = clean(c);
    }
    while cells.last().is_some_and(|c| c.is_empty()) {
        cells.pop();
    }
    if cells.is_empty() {
        return Ok(());
    }
    if rows.len() >= MAX_ROWS {
        return Err(bad(format!(
            "The file has more than {MAX_ROWS} rows. Divide it into smaller files."
        )));
    }
    if cells.len() > MAX_COLS {
        return Err(bad(format!(
            "Row {no} has more than {MAX_COLS} columns. Rasidu cannot read this file."
        )));
    }
    rows.push(SheetRow { no, cells });
    Ok(())
}

/// Changes line breaks, tabs and no-break spaces to one space, and removes the outer spaces.
fn clean(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c == '\u{feff}' || c == '\u{200b}')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

// ---------- XLSX ----------

/// A number as Excel shows it: no binary noise (27.349999999999998 gives "27.35") and no ".0".
fn number_text(v: f64) -> String {
    let t = format!("{v:.6}");
    let t = t.trim_end_matches('0').trim_end_matches('.');
    if t == "-0" {
        "0".into()
    } else {
        t.into()
    }
}

fn cell_text(v: &DataRef) -> String {
    match v {
        DataRef::Int(i) => i.to_string(),
        DataRef::Float(f) => number_text(*f),
        DataRef::String(s) => s.clone(),
        DataRef::SharedString(s) => s.to_string(),
        DataRef::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        DataRef::DateTime(d) if d.is_duration() => number_text(d.as_f64()),
        DataRef::DateTime(d) => {
            let (y, m, day, ..) = d.to_ymd_hms_milli();
            format!("{y:04}-{m:02}-{day:02}")
        }
        DataRef::DateTimeIso(s) => s.get(..10).unwrap_or(s).to_string(),
        DataRef::DurationIso(s) => s.clone(),
        DataRef::Error(e) => e.to_string(),
        DataRef::Empty => String::new(),
    }
}

fn read_xlsx(bytes: Vec<u8>, sheet: Option<usize>) -> ApiResult<Sheet> {
    let cannot =
        "Rasidu cannot read this Excel file. Open it in Excel and save it again as XLSX or CSV.";
    let mut book: Xlsx<_> = Xlsx::new(Cursor::new(bytes)).map_err(|_| bad(cannot))?;
    let names = book.sheet_names();
    if names.is_empty() {
        return Err(bad("The file has no sheets."));
    }
    if let Some(i) = sheet {
        let name = names
            .get(i)
            .ok_or_else(|| bad("This sheet is not in the file."))?;
        let rows = sheet_rows(&mut book, name).map_err(|e| e.unwrap_or_else(|| bad(cannot)))?;
        return Ok(Sheet {
            current: i,
            rows,
            names,
        });
    }
    // The first sheet that has rows. A chart sheet or an empty cover sheet does not stop the import.
    let mut error = None;
    for (i, name) in names.iter().enumerate() {
        match sheet_rows(&mut book, name) {
            Ok(rows) if rows.is_empty() => {}
            Ok(rows) => {
                return Ok(Sheet {
                    current: i,
                    rows,
                    names,
                })
            }
            Err(e) => error = error.or(Some(e.unwrap_or_else(|| bad(cannot)))),
        }
    }
    match error {
        Some(e) => Err(e),
        None => Ok(Sheet {
            names,
            ..Sheet::default()
        }),
    }
}

/// The rows of one sheet. It reads cell by cell: one cell far away in the sheet must not use all the memory.
fn sheet_rows(
    book: &mut Xlsx<Cursor<Vec<u8>>>,
    name: &str,
) -> Result<Vec<SheetRow>, Option<ApiError>> {
    let mut reader = book.worksheet_cells_reader(name).map_err(|_| None)?;
    let mut rows = Vec::new();
    let mut cells: Vec<String> = Vec::new();
    let mut at = 0u32;
    while let Some(cell) = reader.next_cell().map_err(|_| None)? {
        let (r, c) = cell.get_position();
        if r != at {
            push_row(&mut rows, at + 1, std::mem::take(&mut cells))?;
            at = r;
        }
        let text = cell_text(cell.get_value());
        if text.trim().is_empty() {
            continue;
        }
        let c = c as usize;
        if c >= MAX_COLS {
            continue;
        }
        if cells.len() <= c {
            cells.resize(c + 1, String::new());
        }
        cells[c] = text;
    }
    push_row(&mut rows, at + 1, cells)?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn csv(text: &str) -> Vec<Vec<String>> {
        read_bytes(text.as_bytes().to_vec(), None)
            .expect("csv")
            .rows
            .into_iter()
            .map(|r| r.cells)
            .collect()
    }

    /// Makes an XLSX file. Each sheet is the XML of its rows.
    pub fn xlsx(sheets: &[(&str, &str)]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opt = zip::write::SimpleFileOptions::default();
        let mut put = |name: &str, text: String| {
            z.start_file(name, opt).expect("start");
            z.write_all(text.as_bytes()).expect("write");
        };
        let ns = "http://schemas.openxmlformats.org";
        let mut types = format!("<?xml version=\"1.0\"?><Types xmlns=\"{ns}/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/>");
        let (mut list, mut rels) = (String::new(), String::new());
        for (i, (name, rows)) in sheets.iter().enumerate() {
            let n = i + 1;
            types.push_str(&format!("<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"));
            list.push_str(&format!(
                "<sheet name=\"{name}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>"
            ));
            rels.push_str(&format!("<Relationship Id=\"rId{n}\" Type=\"{ns}/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"));
            put(&format!("xl/worksheets/sheet{n}.xml"), format!("<?xml version=\"1.0\"?><worksheet xmlns=\"{ns}/spreadsheetml/2006/main\"><sheetData>{rows}</sheetData></worksheet>"));
        }
        put("[Content_Types].xml", types + "</Types>");
        put("_rels/.rels", format!("<?xml version=\"1.0\"?><Relationships xmlns=\"{ns}/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{ns}/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"));
        put("xl/workbook.xml", format!("<?xml version=\"1.0\"?><workbook xmlns=\"{ns}/spreadsheetml/2006/main\" xmlns:r=\"{ns}/officeDocument/2006/relationships\"><sheets>{list}</sheets></workbook>"));
        rels.push_str(&format!("<Relationship Id=\"rIdS\" Type=\"{ns}/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>"));
        put("xl/_rels/workbook.xml.rels", format!("<?xml version=\"1.0\"?><Relationships xmlns=\"{ns}/package/2006/relationships\">{rels}</Relationships>"));
        // Style 1 is a date.
        put("xl/styles.xml", format!("<?xml version=\"1.0\"?><styleSheet xmlns=\"{ns}/spreadsheetml/2006/main\"><cellXfs count=\"2\"><xf numFmtId=\"0\"/><xf numFmtId=\"14\"/></cellXfs></styleSheet>"));
        z.finish().expect("finish").into_inner()
    }

    #[test]
    fn csv_quotes_line_ends_and_row_numbers() {
        assert_eq!(
            csv("a,b\r\n\"x, y\",\"he said \"\"no\"\"\"\r\n"),
            vec![vec!["a", "b"], vec!["x, y", "he said \"no\""]]
        );
        // A quote mark in the middle of a cell is text.
        assert_eq!(csv("Pipe 5\",2\nNut,3")[0], vec!["Pipe 5\"", "2"]);
        // CR only, and spaces that are not normal spaces.
        assert_eq!(csv("a,b\r1\u{a0},2")[1], vec!["1", "2"]);
        // Empty rows do not change the row numbers.
        let s = read_bytes(
            b"title\n\n,,\nname,qty\n\"two\nlines\",1\nlast,2".to_vec(),
            None,
        )
        .expect("csv");
        assert_eq!(
            s.rows.iter().map(|r| r.no).collect::<Vec<_>>(),
            vec![1, 4, 5, 7]
        );
        assert_eq!(s.rows[2].cells[0], "two lines");
        assert!(read_bytes(b"a,b\n\"open,1\n2,3".to_vec(), None).is_err());
    }

    #[test]
    fn csv_delimiters() {
        assert_eq!(csv("a;b;c\n1,5;2;3")[1], vec!["1,5", "2", "3"]);
        assert_eq!(csv("a\tb\n1,000\t2")[1], vec!["1,000", "2"]);
        assert_eq!(csv("a|b\n1|2")[1], vec!["1", "2"]);
        assert_eq!(csv("a,b\n\"x;y;z;w\",2")[1], vec!["x;y;z;w", "2"]);
    }

    #[test]
    fn csv_encodings() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFname").unwrap(), "name");
        assert_eq!(decode_text("₹ 5".as_bytes()).unwrap(), "₹ 5");
        // Windows-1252: 0x96 is a dash, 0xE9 is e with an accent, 0x80 is the euro sign.
        assert_eq!(decode_text(b"Caf\xE9 \x96 \x80").unwrap(), "Café – €");
        let le: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("a\t₹".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(decode_text(&le).unwrap(), "a\t₹");
        assert!(decode_text(b"\x01\x00\x02\x00").is_err());
    }

    #[test]
    fn files_that_are_not_tables_give_a_clear_error() {
        for (bytes, text) in [
            (&b""[..], "empty"),
            (&b" \n,,,\n"[..], "empty"),
            (&b"\xD0\xCF\x11\xE0rest"[..], ".xls"),
            (&b"PK\x03\x04not a zip"[..], "Excel"),
            (&b"<html><table></table></html>"[..], "web page"),
            (&b"%PDF\x00\x01"[..], "not a table"),
        ] {
            let e = read_bytes(bytes.to_vec(), None).unwrap_err().to_string();
            assert!(e.contains(text), "{e}");
        }
        let many = "a,b\n".repeat(MAX_ROWS + 1);
        assert!(read_bytes(many.into_bytes(), None).is_err());
        let wide = ",a".repeat(MAX_COLS + 1);
        assert!(read_bytes(wide.into_bytes(), None).is_err());
        assert!(read_file(Path::new("/no/such/file.csv"), None).is_err());
        assert!(read_file(&std::env::temp_dir(), None).is_err());
    }

    #[test]
    fn xlsx_sheets_numbers_and_dates() {
        let bill = r#"<row r="1"><c r="A1" t="inlineStr"><is><t>Demo bill</t></is></c></row>
<row r="4"><c r="B4" t="inlineStr"><is><t>Name</t></is></c><c r="C4" t="inlineStr"><is><t>Rate</t></is></c></row>
<row r="5"><c r="B5" t="inlineStr"><is><t>Soap</t></is></c><c r="C5"><v>27.349999999999998</v></c><c r="D5" s="1"><v>46692</v></c><c r="E5"><v>8901234567890</v></c><c r="F5" t="e"><v>#N/A</v></c></row>"#;
        let file = xlsx(&[("Cover", ""), ("Bill", bill), ("Empty", "")]);
        // The first sheet with rows opens.
        let s = read_bytes(file.clone(), None).expect("xlsx");
        assert_eq!(s.names, vec!["Cover", "Bill", "Empty"]);
        assert_eq!(s.current, 1);
        assert_eq!(
            s.rows.iter().map(|r| r.no).collect::<Vec<_>>(),
            vec![1, 4, 5]
        );
        assert_eq!(s.rows[1].cells, vec!["", "Name", "Rate"]);
        assert_eq!(
            s.rows[2].cells,
            vec!["", "Soap", "27.35", "2027-11-01", "8901234567890", "#N/A"]
        );
        let e = read_bytes(file.clone(), Some(2)).unwrap_err().to_string();
        assert!(e.contains("different sheet"), "{e}");
        assert!(read_bytes(file, Some(9)).is_err());
        assert!(read_bytes(xlsx(&[("Only", "")]), None).is_err());
    }

    #[test]
    fn a_cell_far_away_does_not_use_all_the_memory() {
        let rows = r#"<row r="1"><c r="A1"><v>1</v></c><c r="XFD1"><v>2</v></c></row><row r="1048576"><c r="XFD1048576"><v>5</v></c></row>"#;
        let s = read_bytes(xlsx(&[("S", rows)]), None).expect("xlsx");
        assert_eq!(s.rows.len(), 1);
        assert_eq!(s.rows[0].cells, vec!["1"]);
    }
}
