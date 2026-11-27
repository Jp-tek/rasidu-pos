//! Barcode and shelf labels in TSPL (TSC and clones) and ZPL (Zebra) (HW-05).
//!
//! The layout assumes a 203 dpi print head (8 dots for each millimetre).

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::text::{format_money, sanitize, wrap};

/// Data for one label design. Money is in micros (1 INR = 1_000_000).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LabelDoc {
    pub name: String,
    /// The selling price. Zero means "do not print".
    pub price: i64,
    /// The MRP. Zero means "do not print".
    pub mrp: i64,
    /// The barcode value. The renderers keep ASCII letters, digits and "-./+ ".
    pub barcode: String,
    /// The number of labels. Zero prints one label.
    pub copies: u32,
    /// Label width in millimetres. Zero means 50 mm.
    pub width_mm: u32,
    /// Label height in millimetres. Zero means 25 mm.
    pub height_mm: u32,
}

const DOTS_PER_MM: u32 = 8;
const MARGIN: u32 = 16;
const MAX_COPIES: u32 = 9999;

struct Geometry {
    w: u32,
    h: u32,
    width_mm: u32,
    height_mm: u32,
    copies: u32,
}

fn geometry(doc: &LabelDoc) -> Geometry {
    let width_mm = if doc.width_mm == 0 {
        50
    } else {
        doc.width_mm.clamp(10, 200)
    };
    let height_mm = if doc.height_mm == 0 {
        25
    } else {
        doc.height_mm.clamp(10, 300)
    };
    Geometry {
        w: width_mm * DOTS_PER_MM,
        h: height_mm * DOTS_PER_MM,
        width_mm,
        height_mm,
        copies: doc.copies.clamp(1, MAX_COPIES),
    }
}

/// Keeps only the characters that are safe in a barcode field of both languages.
pub fn clean_barcode(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '/' | '+' | ' '))
        .collect::<String>()
        .trim()
        .to_string()
}

/// Returns true when the value is a 13-digit EAN-13 code with a correct check digit.
pub fn is_ean13(value: &str) -> bool {
    let digits: Vec<u32> = value.chars().filter_map(|c| c.to_digit(10)).collect();
    if value.len() != 13 || digits.len() != 13 {
        return false;
    }
    let sum: u32 = digits[..12]
        .iter()
        .enumerate()
        .map(|(i, d)| if i % 2 == 0 { *d } else { d * 3 })
        .sum();
    (10 - sum % 10) % 10 == digits[12]
}

/// Approximate Code 128 width in modules for `len` characters.
fn code128_modules(len: u32) -> u32 {
    11 * (len + 3) + 2
}

fn narrow_bar(barcode: &str, available: u32) -> u32 {
    let modules = if is_ean13(barcode) {
        95
    } else {
        code128_modules(u32::try_from(barcode.len()).unwrap_or(u32::MAX / 16))
    };
    if modules.saturating_mul(2) <= available {
        2
    } else {
        1
    }
}

/// Name lines that fit the label at the given character width in dots.
fn name_lines(name: &str, w: u32, char_dots: u32) -> Vec<String> {
    let per_line = (w.saturating_sub(2 * MARGIN) / char_dots).max(1) as usize;
    let mut lines = wrap(&sanitize(name), per_line);
    lines.truncate(2);
    lines
}

/// Escapes a TSPL string literal. TSPL writes a double quote as `\["]`.
fn tspl_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in sanitize(s).chars() {
        if c == '"' {
            out.push_str("\\[\"]");
        } else {
            out.push(c);
        }
    }
    out.push('"');
    out
}

/// Renders the label as TSPL commands (CRLF line ends).
pub fn render_label_tspl(doc: &LabelDoc) -> Vec<u8> {
    let g = geometry(doc);
    let mut s = String::new();
    let _ = write!(s, "SIZE {} mm,{} mm\r\n", g.width_mm, g.height_mm);
    s.push_str("GAP 2 mm,0 mm\r\nDIRECTION 1\r\nREFERENCE 0,0\r\nCLS\r\n");

    // Font "2" is 12 x 20 dots. Font "3" is 16 x 24 dots.
    let mut y = MARGIN / 2;
    for line in name_lines(&doc.name, g.w, 12) {
        let _ = write!(s, "TEXT {MARGIN},{y},\"2\",0,1,1,{}\r\n", tspl_quote(&line));
        y += 22;
    }
    let price_y = g.h.saturating_sub(MARGIN / 2 + 24);
    let barcode = clean_barcode(&doc.barcode);
    if !barcode.is_empty() {
        let bar_y = y + 4;
        // Leave space for the human readable line (about 22 dots) and the price.
        let bar_h = price_y.saturating_sub(bar_y + 30).max(24);
        let narrow = narrow_bar(&barcode, g.w.saturating_sub(2 * MARGIN));
        let kind = if is_ean13(&barcode) { "EAN13" } else { "128" };
        let _ = write!(
            s,
            "BARCODE {MARGIN},{bar_y},\"{kind}\",{bar_h},1,0,{narrow},{narrow},{}\r\n",
            tspl_quote(&barcode)
        );
    }
    if doc.price > 0 {
        let text = format!("Rs.{}", format_money(doc.price));
        let _ = write!(
            s,
            "TEXT {MARGIN},{price_y},\"3\",0,1,1,{}\r\n",
            tspl_quote(&text)
        );
    }
    if doc.mrp > 0 {
        let text = format!("MRP Rs.{}", format_money(doc.mrp));
        let len = u32::try_from(text.len()).unwrap_or(0);
        let x = g.w.saturating_sub(MARGIN + len * 12).max(MARGIN);
        let _ = write!(
            s,
            "TEXT {x},{},\"2\",0,1,1,{}\r\n",
            price_y + 4,
            tspl_quote(&text)
        );
    }
    let _ = write!(s, "PRINT {},1\r\n", g.copies);
    s.into_bytes()
}

/// Escapes ZPL field data for use after `^FH_`.
/// The characters `^`, `~` and `_` become hex codes.
fn zpl_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in sanitize(s).chars() {
        match c {
            '^' => out.push_str("_5E"),
            '~' => out.push_str("_7E"),
            '_' => out.push_str("_5F"),
            c => out.push(c),
        }
    }
    out
}

/// Renders the label as ZPL II commands.
pub fn render_label_zpl(doc: &LabelDoc) -> Vec<u8> {
    let g = geometry(doc);
    let inner = g.w.saturating_sub(2 * MARGIN);
    let mut s = String::new();
    let _ = write!(s, "^XA\n^CI0\n^PW{}\n^LL{}\n^LH0,0\n", g.w, g.h);

    let mut y = MARGIN / 2;
    for line in name_lines(&doc.name, g.w, 13) {
        let _ = writeln!(s, "^FO{MARGIN},{y}^A0N,24,22^FH_^FD{}^FS", zpl_field(&line));
        y += 26;
    }
    let price_y = g.h.saturating_sub(MARGIN / 2 + 28);
    let barcode = clean_barcode(&doc.barcode);
    if !barcode.is_empty() {
        let bar_y = y + 4;
        let bar_h = price_y.saturating_sub(bar_y + 30).max(24);
        let narrow = narrow_bar(&barcode, inner);
        if is_ean13(&barcode) {
            let _ = writeln!(
                s,
                "^FO{MARGIN},{bar_y}^BY{narrow}^BEN,{bar_h},Y,N^FD{}^FS",
                &barcode[..12]
            );
        } else {
            let _ = writeln!(
                s,
                "^FO{MARGIN},{bar_y}^BY{narrow}^BCN,{bar_h},Y,N,N^FH_^FD{}^FS",
                zpl_field(&barcode)
            );
        }
    }
    if doc.price > 0 {
        let text = format!("Rs.{}", format_money(doc.price));
        let _ = writeln!(
            s,
            "^FO{MARGIN},{price_y}^A0N,28,26^FH_^FD{}^FS",
            zpl_field(&text)
        );
    }
    if doc.mrp > 0 {
        let text = format!("MRP Rs.{}", format_money(doc.mrp));
        let _ = writeln!(
            s,
            "^FO{MARGIN},{}^A0N,22,20^FB{inner},1,0,R,0^FH_^FD{}^FS",
            price_y + 4,
            zpl_field(&text)
        );
    }
    let _ = write!(s, "^PQ{}\n^XZ\n", g.copies);
    s.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> LabelDoc {
        LabelDoc {
            name: "Tea \"Gold\" ^Special~ blend_1".to_string(),
            price: 50_000_000,
            mrp: 60_000_000,
            barcode: "8901234567890".to_string(),
            copies: 3,
            width_mm: 50,
            height_mm: 25,
        }
    }

    #[test]
    fn tspl_escapes_quotes() {
        let out = String::from_utf8(render_label_tspl(&doc())).unwrap_or_default();
        assert!(out.starts_with("SIZE 50 mm,25 mm\r\n"));
        assert!(out.contains("\\[\"]Gold\\[\"]"), "{out}");
        assert!(out.contains("PRINT 3,1\r\n"));
        // Every quote in a TEXT line is a delimiter or part of an escape.
        for line in out.lines().filter(|l| l.starts_with("TEXT")) {
            let unescaped = line.replace("\\[\"]", "");
            assert_eq!(unescaped.matches('"').count(), 4, "{line}");
        }
    }

    #[test]
    fn zpl_escapes_specials() {
        let out = String::from_utf8(render_label_zpl(&doc())).unwrap_or_default();
        assert!(out.starts_with("^XA\n"));
        assert!(out.ends_with("^PQ3\n^XZ\n"));
        assert!(out.contains("_5ESpecial_7E"), "{out}");
        assert!(
            out.contains("blend_5F1") || out.contains("blend_5F"),
            "{out}"
        );
        // Field data has no raw caret or tilde.
        for line in out.lines() {
            if let Some(pos) = line.find("^FD") {
                let data = &line[pos + 3..line.len().saturating_sub(3)];
                assert!(!data.contains('^') && !data.contains('~'), "{line}");
            }
        }
    }

    #[test]
    fn barcode_kinds() {
        assert!(is_ean13("8901234567890"));
        assert!(!is_ean13("8901234567891"));
        let mut d = doc();
        d.barcode = "SKU-12^~\"".to_string();
        let t = String::from_utf8(render_label_tspl(&d)).unwrap_or_default();
        assert!(t.contains("\"128\""));
        assert!(t.contains("\"SKU-12\"\r\n"));
        let z = String::from_utf8(render_label_zpl(&d)).unwrap_or_default();
        assert!(z.contains("^BCN"));
        d.copies = 0;
        d.width_mm = 0;
        let z = String::from_utf8(render_label_zpl(&d)).unwrap_or_default();
        assert!(z.contains("^PQ1\n") && z.contains("^PW400\n"));
    }
}
