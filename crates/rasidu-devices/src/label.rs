//! Barcode and shelf labels in TSPL (TSC and clones) and ZPL (Zebra) (HW-05).
//!
//! The layout assumes a 203 dpi print head (8 dots for each millimetre).
//!
//! Size and orientation: `width_mm` x `height_mm` is the label as the user
//! reads it. In portrait the printer media is `width_mm` wide and the text runs
//! across the print head. In landscape the label goes through the printer
//! turned 90 degrees: the media is `height_mm` wide and `width_mm` long, and
//! each element turns 90 degrees clockwise.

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
    /// The label goes through the printer turned 90 degrees (see the module text).
    pub landscape: bool,
}

/// The smallest label side in millimetres.
pub const LABEL_MIN_MM: u32 = 10;
/// The largest label width in millimetres.
pub const LABEL_MAX_W_MM: u32 = 200;
/// The largest label height in millimetres.
pub const LABEL_MAX_H_MM: u32 = 300;

const DOTS_PER_MM: u32 = 8;
const MARGIN: u32 = 16;
const MAX_COPIES: u32 = 9999;

struct Geometry {
    /// The label width as the user reads it, in dots.
    w: u32,
    /// The label height as the user reads it, in dots.
    h: u32,
    width_mm: u32,
    height_mm: u32,
    copies: u32,
    landscape: bool,
}

/// The label size in millimetres (width, height) as the user reads it.
/// Zero gives 50 x 25 mm. Other values are kept in the limits.
pub fn label_size_mm(width_mm: u32, height_mm: u32) -> (u32, u32) {
    let w = if width_mm == 0 {
        50
    } else {
        width_mm.clamp(LABEL_MIN_MM, LABEL_MAX_W_MM)
    };
    let h = if height_mm == 0 {
        25
    } else {
        height_mm.clamp(LABEL_MIN_MM, LABEL_MAX_H_MM)
    };
    (w, h)
}

fn geometry(doc: &LabelDoc) -> Geometry {
    let (width_mm, height_mm) = label_size_mm(doc.width_mm, doc.height_mm);
    Geometry {
        w: width_mm * DOTS_PER_MM,
        h: height_mm * DOTS_PER_MM,
        width_mm,
        height_mm,
        copies: doc.copies.clamp(1, MAX_COPIES),
        landscape: doc.landscape,
    }
}

impl Geometry {
    /// The media size in millimetres (across the print head, along the feed).
    fn media_mm(&self) -> (u32, u32) {
        if self.landscape {
            (self.height_mm, self.width_mm)
        } else {
            (self.width_mm, self.height_mm)
        }
    }

    /// The media size in dots (across the print head, along the feed).
    fn media_dots(&self) -> (u32, u32) {
        let (w, h) = self.media_mm();
        (w * DOTS_PER_MM, h * DOTS_PER_MM)
    }

    /// The TSPL position of a point of the label. In landscape the label turns
    /// 90 degrees clockwise: the point (x, y) goes to (media width - y, x).
    fn tspl_at(&self, x: u32, y: u32) -> (u32, u32) {
        if self.landscape {
            (self.h.saturating_sub(y), x)
        } else {
            (x, y)
        }
    }

    /// The ZPL field origin of a box at (x, y) with the height `box_h`.
    /// ZPL puts the origin at the top-left corner of the turned box.
    fn zpl_at(&self, x: u32, y: u32, box_h: u32) -> (u32, u32) {
        if self.landscape {
            (self.h.saturating_sub(y + box_h), x)
        } else {
            (x, y)
        }
    }

    /// The TSPL rotation value.
    fn tspl_rot(&self) -> u32 {
        if self.landscape {
            90
        } else {
            0
        }
    }

    /// The ZPL field orientation: N (normal) or R (turned 90 degrees clockwise).
    fn zpl_rot(&self) -> char {
        if self.landscape {
            'R'
        } else {
            'N'
        }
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
    let (media_w, media_h) = g.media_mm();
    let rot = g.tspl_rot();
    let mut s = String::new();
    let _ = write!(s, "SIZE {media_w} mm,{media_h} mm\r\n");
    s.push_str("GAP 2 mm,0 mm\r\nDIRECTION 1\r\nREFERENCE 0,0\r\nCLS\r\n");

    // Font "2" is 12 x 20 dots. Font "3" is 16 x 24 dots.
    let mut y = MARGIN / 2;
    for line in name_lines(&doc.name, g.w, 12) {
        let (px, py) = g.tspl_at(MARGIN, y);
        let _ = write!(
            s,
            "TEXT {px},{py},\"2\",{rot},1,1,{}\r\n",
            tspl_quote(&line)
        );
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
        let (px, py) = g.tspl_at(MARGIN, bar_y);
        let _ = write!(
            s,
            "BARCODE {px},{py},\"{kind}\",{bar_h},1,{rot},{narrow},{narrow},{}\r\n",
            tspl_quote(&barcode)
        );
    }
    if doc.price > 0 {
        let text = format!("Rs.{}", format_money(doc.price));
        let (px, py) = g.tspl_at(MARGIN, price_y);
        let _ = write!(
            s,
            "TEXT {px},{py},\"3\",{rot},1,1,{}\r\n",
            tspl_quote(&text)
        );
    }
    if doc.mrp > 0 {
        let text = format!("MRP Rs.{}", format_money(doc.mrp));
        let len = u32::try_from(text.len()).unwrap_or(0);
        let x = g.w.saturating_sub(MARGIN + len * 12).max(MARGIN);
        let (px, py) = g.tspl_at(x, price_y + 4);
        let _ = write!(
            s,
            "TEXT {px},{py},\"2\",{rot},1,1,{}\r\n",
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

/// The height in dots of the human readable line under a ZPL barcode (an estimate).
const ZPL_HUMAN_LINE: u32 = 22;

/// Renders the label as ZPL II commands.
pub fn render_label_zpl(doc: &LabelDoc) -> Vec<u8> {
    let g = geometry(doc);
    let inner = g.w.saturating_sub(2 * MARGIN);
    let (media_w, media_h) = g.media_dots();
    let o = g.zpl_rot();
    let mut s = String::new();
    let _ = write!(s, "^XA\n^CI0\n^PW{media_w}\n^LL{media_h}\n^LH0,0\n");

    let mut y = MARGIN / 2;
    for line in name_lines(&doc.name, g.w, 13) {
        let (px, py) = g.zpl_at(MARGIN, y, 24);
        let _ = writeln!(s, "^FO{px},{py}^A0{o},24,22^FH_^FD{}^FS", zpl_field(&line));
        y += 26;
    }
    let price_y = g.h.saturating_sub(MARGIN / 2 + 28);
    let barcode = clean_barcode(&doc.barcode);
    if !barcode.is_empty() {
        let bar_y = y + 4;
        let bar_h = price_y.saturating_sub(bar_y + 30).max(24);
        let narrow = narrow_bar(&barcode, inner);
        let (px, py) = g.zpl_at(MARGIN, bar_y, bar_h + ZPL_HUMAN_LINE);
        if is_ean13(&barcode) {
            let _ = writeln!(
                s,
                "^FO{px},{py}^BY{narrow}^BE{o},{bar_h},Y,N^FD{}^FS",
                &barcode[..12]
            );
        } else {
            let _ = writeln!(
                s,
                "^FO{px},{py}^BY{narrow}^BC{o},{bar_h},Y,N,N^FH_^FD{}^FS",
                zpl_field(&barcode)
            );
        }
    }
    if doc.price > 0 {
        let text = format!("Rs.{}", format_money(doc.price));
        let (px, py) = g.zpl_at(MARGIN, price_y, 28);
        let _ = writeln!(s, "^FO{px},{py}^A0{o},28,26^FH_^FD{}^FS", zpl_field(&text));
    }
    if doc.mrp > 0 {
        let text = format!("MRP Rs.{}", format_money(doc.mrp));
        let (px, py) = g.zpl_at(MARGIN, price_y + 4, 22);
        let _ = writeln!(
            s,
            "^FO{px},{py}^A0{o},22,20^FB{inner},1,0,R,0^FH_^FD{}^FS",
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
            landscape: false,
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

    /// The numbers after the command name and before the first quote.
    fn nums(line: &str, cmd: &str) -> Vec<i64> {
        let rest = line.trim_start_matches(cmd).trim();
        rest.split(',')
            .take_while(|p| !p.contains('"'))
            .filter_map(|p| p.trim().parse::<i64>().ok())
            .collect()
    }

    fn landscape_doc(barcode: &str) -> LabelDoc {
        LabelDoc {
            name: "Paracetamol 650 mg tablet strip of fifteen".to_string(),
            barcode: barcode.to_string(),
            landscape: true,
            ..doc()
        }
    }

    #[test]
    fn tspl_landscape_turns_the_label() {
        for code in ["8901234567890", "SKU-12"] {
            let out =
                String::from_utf8(render_label_tspl(&landscape_doc(code))).unwrap_or_default();
            // The media is 25 mm wide and 50 mm long.
            assert!(out.starts_with("SIZE 25 mm,50 mm\r\n"), "{out}");
            assert!(out.contains("DIRECTION 1\r\n"));
            let (mw, mh) = (25 * 8, 50 * 8);
            let mut seen = 0;
            for line in out.lines() {
                let (cmd, rot_at) = if line.starts_with("TEXT ") {
                    ("TEXT", 3)
                } else if line.starts_with("BARCODE ") {
                    ("BARCODE", 5)
                } else {
                    continue;
                };
                seen += 1;
                let n = nums(line, cmd);
                // TEXT x,y,"font",rotation,... and BARCODE x,y,"type",height,readable,rotation,...
                let rot = line
                    .split(',')
                    .nth(rot_at)
                    .and_then(|v| v.trim().parse::<i64>().ok());
                assert_eq!(rot, Some(90), "{line}");
                assert!(n[0] > 0 && n[0] <= mw && n[1] >= 0 && n[1] < mh, "{line}");
            }
            assert_eq!(seen, 5, "{out}");
        }
    }

    #[test]
    fn zpl_landscape_turns_the_label() {
        for code in ["8901234567890", "SKU-12"] {
            let out = String::from_utf8(render_label_zpl(&landscape_doc(code))).unwrap_or_default();
            assert!(out.contains("^PW200\n^LL400\n"), "{out}");
            assert!(!out.contains("^A0N") && !out.contains("^BCN") && !out.contains("^BEN"));
            assert!(out.contains("^A0R,24,22"), "{out}");
            assert!(out.contains("^BCR") || out.contains("^BER"), "{out}");
            for line in out.lines().filter(|l| l.starts_with("^FO")) {
                let xy: Vec<i64> = line[3..]
                    .split('^')
                    .next()
                    .unwrap_or_default()
                    .split(',')
                    .filter_map(|v| v.parse().ok())
                    .collect();
                assert_eq!(xy.len(), 2, "{line}");
                assert!(
                    xy[0] >= 0 && xy[0] < 200 && xy[1] >= 0 && xy[1] < 400,
                    "{line}"
                );
            }
        }
    }

    #[test]
    fn landscape_keeps_the_reading_order() {
        // The first name line is at the top of the label as the user reads it.
        // Turned clockwise, the top of the label is the right side of the media.
        let out =
            String::from_utf8(render_label_tspl(&landscape_doc("SKU-12"))).unwrap_or_default();
        let texts: Vec<Vec<i64>> = out
            .lines()
            .filter(|l| l.starts_with("TEXT "))
            .map(|l| nums(l, "TEXT"))
            .collect();
        assert!(texts.len() >= 3);
        // Name lines move to the left; the price line is at the left edge.
        assert!(texts[0][0] > texts[1][0], "{out}");
        assert!(texts.last().map(|t| t[0]).unwrap_or(0) < texts[0][0]);
    }

    #[test]
    fn portrait_output_does_not_change() {
        let tspl = String::from_utf8(render_label_tspl(&doc())).unwrap_or_default();
        assert_eq!(tspl, PORTRAIT_TSPL, "{tspl}");
        let zpl = String::from_utf8(render_label_zpl(&doc())).unwrap_or_default();
        assert_eq!(zpl, PORTRAIT_ZPL, "{zpl}");
    }

    #[test]
    fn size_limits() {
        assert_eq!(label_size_mm(0, 0), (50, 25));
        assert_eq!(label_size_mm(5, 400), (10, 300));
        assert_eq!(label_size_mm(250, 9), (200, 10));
        let d = LabelDoc {
            width_mm: 75,
            height_mm: 50,
            landscape: true,
            ..doc()
        };
        let t = String::from_utf8(render_label_tspl(&d)).unwrap_or_default();
        assert!(t.starts_with("SIZE 50 mm,75 mm\r\n"));
    }

    // The output of the code before landscape support (commit de01bcf).
    const PORTRAIT_TSPL: &str = "SIZE 50 mm,25 mm\r\nGAP 2 mm,0 mm\r\nDIRECTION 1\r\nREFERENCE 0,0\r\nCLS\r\nTEXT 16,8,\"2\",0,1,1,\"Tea \\[\"]Gold\\[\"] ^Special~ blend_1\"\r\nBARCODE 16,34,\"EAN13\",104,1,0,2,2,\"8901234567890\"\r\nTEXT 16,168,\"3\",0,1,1,\"Rs.50.00\"\r\nTEXT 240,172,\"2\",0,1,1,\"MRP Rs.60.00\"\r\nPRINT 3,1\r\n";
    const PORTRAIT_ZPL: &str = "^XA\n^CI0\n^PW400\n^LL200\n^LH0,0\n^FO16,8^A0N,24,22^FH_^FDTea \"Gold\" _5ESpecial_7E blend_5F1^FS\n^FO16,38^BY2^BEN,96,Y,N^FD890123456789^FS\n^FO16,164^A0N,28,26^FH_^FDRs.50.00^FS\n^FO16,168^A0N,22,20^FB368,1,0,R,0^FH_^FDMRP Rs.60.00^FS\n^PQ3\n^XZ\n";
}
