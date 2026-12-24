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

/// The smallest label width in millimetres. A narrower label has no space for
/// the price or for an EAN-13 barcode.
pub const LABEL_MIN_W_MM: u32 = 20;
/// The smallest label height in millimetres (one name line and the price row).
pub const LABEL_MIN_H_MM: u32 = 10;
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
        width_mm.clamp(LABEL_MIN_W_MM, LABEL_MAX_W_MM)
    };
    let h = if height_mm == 0 {
        25
    } else {
        height_mm.clamp(LABEL_MIN_H_MM, LABEL_MAX_H_MM)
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

/// The width of the bars in modules (narrow bars).
fn bar_modules(barcode: &str) -> u32 {
    if is_ean13(barcode) {
        95
    } else {
        code128_modules(u32::try_from(barcode.len()).unwrap_or(u32::MAX / 16))
    }
}

/// The narrow bar width in dots: 2 when the bars fit at 2, else 1. `None` when
/// the bars do not fit at 1 dot.
fn narrow_bar(barcode: &str, available: u32) -> Option<u32> {
    let modules = bar_modules(barcode);
    if modules.saturating_mul(2) <= available {
        Some(2)
    } else if modules <= available {
        Some(1)
    } else {
        None
    }
}

/// Name lines that fit the label at the given character width in dots.
fn name_lines(name: &str, w: u32, char_dots: u32) -> Vec<String> {
    let per_line = (w.saturating_sub(2 * MARGIN) / char_dots).max(1) as usize;
    let mut lines = wrap(&sanitize(name), per_line);
    lines.truncate(2);
    lines
}

/// One font of a language: the font name (TSPL) or the height and width (ZPL),
/// and the size of one character in dots.
#[derive(Clone, Copy)]
struct Font {
    /// TSPL font name, for example "2". Empty for ZPL.
    tspl: &'static str,
    /// ZPL font height and width in dots.
    zpl: (u32, u32),
    /// The width of one character in dots (an estimate for ZPL).
    char_w: u32,
    /// The height of the text in dots.
    h: u32,
}

/// The fonts and the steps of one language.
struct Metrics {
    name: Font,
    /// The distance from one name line to the next.
    name_step: u32,
    /// The fonts for the price, the first one that fits is used.
    price: [Font; 3],
    mrp: Font,
    /// The height of the price row.
    price_row: u32,
}

const TSPL_METRICS: Metrics = Metrics {
    // Font "1" is 8 x 12 dots, font "2" is 12 x 20 dots, font "3" is 16 x 24 dots.
    name: Font {
        tspl: "2",
        zpl: (0, 0),
        char_w: 12,
        h: 20,
    },
    name_step: 22,
    price: [
        Font {
            tspl: "3",
            zpl: (0, 0),
            char_w: 16,
            h: 24,
        },
        Font {
            tspl: "2",
            zpl: (0, 0),
            char_w: 12,
            h: 20,
        },
        Font {
            tspl: "1",
            zpl: (0, 0),
            char_w: 8,
            h: 12,
        },
    ],
    mrp: Font {
        tspl: "2",
        zpl: (0, 0),
        char_w: 12,
        h: 20,
    },
    price_row: 24,
};

const ZPL_METRICS: Metrics = Metrics {
    name: Font {
        tspl: "",
        zpl: (24, 22),
        char_w: 13,
        h: 24,
    },
    name_step: 26,
    price: [
        Font {
            tspl: "",
            zpl: (28, 26),
            char_w: 16,
            h: 28,
        },
        Font {
            tspl: "",
            zpl: (22, 20),
            char_w: 12,
            h: 22,
        },
        Font {
            tspl: "",
            zpl: (16, 14),
            char_w: 9,
            h: 16,
        },
    ],
    mrp: Font {
        tspl: "",
        zpl: (22, 20),
        char_w: 12,
        h: 22,
    },
    price_row: 28,
};

/// The height in dots of the human readable line under the bars (an estimate),
/// and the space from the bars to the price row (the line and a gap).
const HUMAN_LINE: u32 = 22;
const BAR_TO_PRICE: u32 = 30;
/// The smallest bar height in dots (3 mm).
const MIN_BAR_H: u32 = 24;

/// One text of the plan. The position is in label dots, as the user reads it.
struct TextItem {
    x: u32,
    y: u32,
    font: Font,
    text: String,
}

/// The bars of the plan. The position is in label dots, as the user reads it.
struct BarItem {
    x: u32,
    y: u32,
    h: u32,
    narrow: u32,
    value: String,
}

/// The parts of one label and their positions, before the language commands.
/// The plan keeps each part in the label and stops parts from overlapping:
/// on a small label it drops the second name line, then the bars (the code
/// prints as text when there is space), then the "Rs." of the price and of the
/// MRP, then the MRP.
struct Plan {
    texts: Vec<TextItem>,
    bars: Option<BarItem>,
    /// The MRP text, right-aligned at the right margin.
    mrp: Option<TextItem>,
}

fn plan(doc: &LabelDoc, g: &Geometry, m: &Metrics) -> Plan {
    let inner = g.w.saturating_sub(2 * MARGIN);
    let top = MARGIN / 2;
    let price_y = g.h.saturating_sub(MARGIN / 2 + m.price_row);
    // The bottom of the space for the name and the bars.
    let limit = price_y.saturating_sub(2);
    let lines = name_lines(&doc.name, g.w, m.name.char_w);
    let lines_that_fit =
        |n: usize| -> bool { n == 0 || top + (n as u32 - 1) * m.name_step + m.name.h <= limit };
    let mut n = lines.len();
    while n > 1 && !lines_that_fit(n) {
        n -= 1;
    }
    let barcode = clean_barcode(&doc.barcode);
    let mut bars = None;
    let mut code_text = None;
    if !barcode.is_empty() {
        let narrow = narrow_bar(&barcode, inner);
        // Drop the second name line before the bars.
        let mut tried = n;
        loop {
            let bar_y = top + tried as u32 * m.name_step + 4;
            let room = price_y.saturating_sub(bar_y + BAR_TO_PRICE);
            if let (Some(narrow), true) = (narrow, room >= MIN_BAR_H) {
                n = tried;
                bars = Some(BarItem {
                    x: MARGIN,
                    y: bar_y,
                    h: room,
                    narrow,
                    value: barcode.clone(),
                });
                break;
            }
            if tried <= 1 || narrow.is_none() {
                break;
            }
            tried -= 1;
        }
        let len = u32::try_from(barcode.chars().count()).unwrap_or(u32::MAX);
        if bars.is_none() && len.saturating_mul(m.name.char_w) <= inner {
            // No space for the bars: the code prints as text. The code goes before the second name line.
            let mut tried = n;
            loop {
                let y = top + tried as u32 * m.name_step;
                if y + m.name.h <= limit {
                    n = tried;
                    code_text = Some(TextItem {
                        x: MARGIN,
                        y,
                        font: m.name,
                        text: barcode.clone(),
                    });
                    break;
                }
                if tried <= 1 {
                    break;
                }
                tried -= 1;
            }
        }
    }
    let mut texts: Vec<TextItem> = lines
        .into_iter()
        .take(n)
        .enumerate()
        .map(|(i, text)| TextItem {
            x: MARGIN,
            y: top + i as u32 * m.name_step,
            font: m.name,
            text,
        })
        .collect();
    texts.extend(code_text);
    let width = |t: &str, f: &Font| {
        u32::try_from(t.chars().count())
            .unwrap_or(u32::MAX)
            .saturating_mul(f.char_w)
    };
    let mut used = 0;
    if doc.price > 0 {
        let money = format_money(doc.price);
        let choices = [
            (format!("Rs.{money}"), m.price[0]),
            (money.clone(), m.price[0]),
            (money.clone(), m.price[1]),
            (money, m.price[2]),
        ];
        if let Some((text, font)) = choices.into_iter().find(|(t, f)| width(t, f) <= inner) {
            used = width(&text, &font) + 8;
            texts.push(TextItem {
                x: MARGIN,
                y: price_y,
                font,
                text,
            });
        }
    }
    let mut mrp = None;
    if doc.mrp > 0 {
        let money = format_money(doc.mrp);
        let room = inner.saturating_sub(used);
        mrp = [format!("MRP Rs.{money}"), format!("MRP {money}")]
            .into_iter()
            .find(|t| width(t, &m.mrp) <= room)
            .map(|text| TextItem {
                x: g.w
                    .saturating_sub(MARGIN + width(&text, &m.mrp))
                    .max(MARGIN),
                y: price_y + 4,
                font: m.mrp,
                text,
            });
    }
    Plan { texts, bars, mrp }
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
    let plan = plan(doc, &g, &TSPL_METRICS);
    let text = |s: &mut String, t: &TextItem| {
        let (px, py) = g.tspl_at(t.x, t.y);
        let _ = write!(
            s,
            "TEXT {px},{py},\"{}\",{rot},1,1,{}\r\n",
            t.font.tspl,
            tspl_quote(&t.text)
        );
    };
    // The name lines (and the code as text) come before the bars, the price after.
    let (before, after): (Vec<&TextItem>, Vec<&TextItem>) = plan
        .texts
        .iter()
        .partition(|t| plan.bars.as_ref().is_none_or(|b| t.y < b.y));
    for t in before {
        text(&mut s, t);
    }
    if let Some(b) = &plan.bars {
        let kind = if is_ean13(&b.value) { "EAN13" } else { "128" };
        let (px, py) = g.tspl_at(b.x, b.y);
        let _ = write!(
            s,
            "BARCODE {px},{py},\"{kind}\",{},1,{rot},{n},{n},{}\r\n",
            b.h,
            tspl_quote(&b.value),
            n = b.narrow
        );
    }
    for t in after.into_iter().chain(plan.mrp.as_ref()) {
        text(&mut s, t);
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
const ZPL_HUMAN_LINE: u32 = HUMAN_LINE;

/// Renders the label as ZPL II commands.
pub fn render_label_zpl(doc: &LabelDoc) -> Vec<u8> {
    let g = geometry(doc);
    let inner = g.w.saturating_sub(2 * MARGIN);
    let (media_w, media_h) = g.media_dots();
    let o = g.zpl_rot();
    let mut s = String::new();
    let _ = write!(s, "^XA\n^CI0\n^PW{media_w}\n^LL{media_h}\n^LH0,0\n");
    let plan = plan(doc, &g, &ZPL_METRICS);
    let text = |s: &mut String, t: &TextItem| {
        let (px, py) = g.zpl_at(t.x, t.y, t.font.h);
        let (fh, fw) = t.font.zpl;
        let _ = writeln!(
            s,
            "^FO{px},{py}^A0{o},{fh},{fw}^FH_^FD{}^FS",
            zpl_field(&t.text)
        );
    };
    let (before, after): (Vec<&TextItem>, Vec<&TextItem>) = plan
        .texts
        .iter()
        .partition(|t| plan.bars.as_ref().is_none_or(|b| t.y < b.y));
    for t in before {
        text(&mut s, t);
    }
    if let Some(b) = &plan.bars {
        let (px, py) = g.zpl_at(b.x, b.y, b.h + ZPL_HUMAN_LINE);
        let (n, bar_h) = (b.narrow, b.h);
        if is_ean13(&b.value) {
            let _ = writeln!(
                s,
                "^FO{px},{py}^BY{n}^BE{o},{bar_h},Y,N^FD{}^FS",
                &b.value[..12]
            );
        } else {
            let _ = writeln!(
                s,
                "^FO{px},{py}^BY{n}^BC{o},{bar_h},Y,N,N^FH_^FD{}^FS",
                zpl_field(&b.value)
            );
        }
    }
    for t in after {
        text(&mut s, t);
    }
    if let Some(t) = &plan.mrp {
        // A field block of the inner width puts the MRP at the right margin.
        let (px, py) = g.zpl_at(MARGIN, t.y, t.font.h);
        let (fh, fw) = t.font.zpl;
        let _ = writeln!(
            s,
            "^FO{px},{py}^A0{o},{fh},{fw}^FB{inner},1,0,R,0^FH_^FD{}^FS",
            zpl_field(&t.text)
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
        assert_eq!(label_size_mm(5, 400), (20, 300));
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

    /// A box in media dots: (x0, y0, x1, y1).
    type Area = (i64, i64, i64, i64);

    /// The visible length of a TSPL string or a ZPL field (an escape is one character).
    fn visible_len(text: &str) -> i64 {
        let t = text.replace("\\[\"]", "\"");
        let mut n = 0i64;
        let mut chars = t.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '_' {
                // A ZPL hex code "_5E" is one character.
                chars.next();
                chars.next();
            }
            n += 1;
        }
        n
    }

    /// The area of a text or bars in the media. `along` is the size along the
    /// reading direction, `across` the size across it.
    fn turned(x: i64, y: i64, along: i64, across: i64, rot: bool, zpl: bool) -> Area {
        match (rot, zpl) {
            (false, _) => (x, y, x + along, y + across),
            // TSPL turns around the reference point: the text grows to the left.
            (true, false) => (x - across, y, x, y + along),
            // ZPL puts the origin at the top-left corner of the turned box.
            (true, true) => (x, y, x + across, y + along),
        }
    }

    /// The areas of the TSPL elements, read from the commands.
    fn tspl_areas(out: &str) -> Vec<(String, Area)> {
        let mut v = Vec::new();
        for line in out.lines() {
            let parts: Vec<&str> = line.splitn(2, ' ').collect();
            let (cmd, rest) = (parts[0], parts.get(1).copied().unwrap_or(""));
            let f: Vec<&str> = rest.split(',').collect();
            let num = |i: usize| f[i].trim().parse::<i64>().unwrap_or(-1);
            let quoted = rest
                .find(",\"")
                .map(|_| &rest[rest.rfind(",\"").unwrap_or(0) + 2..rest.len() - 1]);
            match cmd {
                "TEXT" => {
                    let (cw, ch) = match f[2] {
                        "\"1\"" => (8, 12),
                        "\"2\"" => (12, 20),
                        _ => (16, 24),
                    };
                    let len = visible_len(quoted.unwrap_or(""));
                    v.push((
                        line.to_string(),
                        turned(num(0), num(1), len * cw, ch, num(3) == 90, false),
                    ));
                }
                "BARCODE" => {
                    let value = quoted.unwrap_or("");
                    let modules = i64::from(bar_modules(value));
                    let along = modules * num(6);
                    let across = num(3) + i64::from(HUMAN_LINE);
                    v.push((
                        line.to_string(),
                        turned(num(0), num(1), along, across, num(5) == 90, false),
                    ));
                }
                _ => {}
            }
        }
        v
    }

    /// The areas of the ZPL elements, read from the commands.
    fn zpl_areas(out: &str) -> Vec<(String, Area)> {
        let mut v = Vec::new();
        for line in out.lines().filter(|l| l.starts_with("^FO")) {
            let cmds: Vec<&str> = line.split('^').filter(|c| !c.is_empty()).collect();
            let xy: Vec<i64> = cmds[0][2..]
                .split(',')
                .filter_map(|n| n.parse().ok())
                .collect();
            let data = line
                .split("^FD")
                .nth(1)
                .unwrap_or("")
                .trim_end_matches("^FS");
            let rot = line.contains("^A0R") || line.contains("^BCR") || line.contains("^BER");
            let font = cmds.iter().find(|c| c.starts_with("A0"));
            let area = if let Some(font) = font {
                let size: Vec<i64> = font[3..]
                    .split(',')
                    .filter_map(|n| n.parse().ok())
                    .collect();
                let cw = match size[0] {
                    24 => 13,
                    28 => 16,
                    22 => 12,
                    _ => 9,
                };
                let along = visible_len(data) * cw;
                match cmds.iter().find(|c| c.starts_with("FB")) {
                    // A right-aligned field block: the text ends at the end of the block.
                    Some(fb) => {
                        let block: i64 = fb[2..]
                            .split(',')
                            .next()
                            .and_then(|n| n.parse().ok())
                            .unwrap_or(0);
                        let a = turned(xy[0], xy[1], block, size[0], rot, true);
                        if rot {
                            (a.0, a.3 - along, a.2, a.3)
                        } else {
                            (a.2 - along, a.1, a.2, a.3)
                        }
                    }
                    None => turned(xy[0], xy[1], along, size[0], rot, true),
                }
            } else {
                let narrow: i64 = cmds
                    .iter()
                    .find(|c| c.starts_with("BY"))
                    .map_or(1, |c| c[2..].parse().unwrap_or(1));
                let bar = cmds
                    .iter()
                    .find(|c| c.starts_with("BE") || c.starts_with("BC"))
                    .copied()
                    .unwrap_or("");
                let h: i64 = bar[3..]
                    .split(',')
                    .nth(1)
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                let modules = if bar.starts_with("BE") {
                    95
                } else {
                    i64::from(code128_modules(visible_len(data) as u32))
                };
                turned(
                    xy[0],
                    xy[1],
                    modules * narrow,
                    h + i64::from(ZPL_HUMAN_LINE),
                    rot,
                    true,
                )
            };
            v.push((line.to_string(), area));
        }
        v
    }

    /// Each element is inside the media, and no two elements overlap.
    fn check_areas(out: &str, areas: &[(String, Area)], media: (i64, i64)) {
        for (line, a) in areas {
            assert!(
                a.0 >= 0 && a.1 >= 0 && a.2 <= media.0 && a.3 <= media.1,
                "outside the media {media:?}: {line} {a:?}\n{out}"
            );
        }
        for (i, (l1, a)) in areas.iter().enumerate() {
            for (l2, b) in &areas[i + 1..] {
                let apart = a.2 <= b.0 || b.2 <= a.0 || a.3 <= b.1 || b.3 <= a.1;
                assert!(apart, "overlap: {l1} {a:?} and {l2} {b:?}\n{out}");
            }
        }
    }

    /// Review finding labels-2: on the smallest labels the elements stay in the
    /// media and do not overlap. The layout drops parts that do not fit.
    #[test]
    fn small_labels_keep_every_element_inside_the_media() {
        let sizes = [
            (LABEL_MIN_W_MM, LABEL_MIN_H_MM),
            (20, 12),
            (25, 15),
            (30, 18),
            (50, 12),
            (50, 18),
            (38, 25),
            (50, 25),
            (100, 50),
            (LABEL_MAX_W_MM, LABEL_MIN_H_MM),
            (LABEL_MIN_W_MM, LABEL_MAX_H_MM),
        ];
        let names = ["Paracetamol 650 mg tablet strip of fifteen", "Tea", ""];
        let codes = [
            "8901234567890",
            "SKU-12",
            "14043",
            "LONG-CODE-1234567890",
            "",
        ];
        let prices = [
            (50_000_000, 60_000_000),
            (123_456_000_000, 150_000_000_000),
            (0, 25_000_000),
            (12_500_000, 0),
        ];
        for (w, h) in sizes {
            for landscape in [false, true] {
                let media = if landscape {
                    (h * 8, w * 8)
                } else {
                    (w * 8, h * 8)
                };
                let media = (i64::from(media.0), i64::from(media.1));
                for name in names {
                    for code in codes {
                        for (price, mrp) in prices {
                            let d = LabelDoc {
                                name: name.to_string(),
                                price,
                                mrp,
                                barcode: code.to_string(),
                                copies: 1,
                                width_mm: w,
                                height_mm: h,
                                landscape,
                            };
                            let t = String::from_utf8(render_label_tspl(&d)).unwrap_or_default();
                            check_areas(&t, &tspl_areas(&t), media);
                            let z = String::from_utf8(render_label_zpl(&d)).unwrap_or_default();
                            check_areas(&z, &zpl_areas(&z), media);
                            // The price always prints.
                            if price > 0 {
                                assert!(t.contains(&format_money(price)), "{t}");
                                assert!(z.contains(&format_money(price)), "{z}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn small_labels_drop_parts_in_order() {
        let base = LabelDoc {
            name: "Paracetamol 650 mg tablet strip of fifteen".to_string(),
            price: 50_000_000,
            mrp: 60_000_000,
            barcode: "8901234567890".to_string(),
            width_mm: 50,
            height_mm: 25,
            ..LabelDoc::default()
        };
        let tspl = |d: &LabelDoc| String::from_utf8(render_label_tspl(d)).unwrap_or_default();
        let count = |t: &str, p: &str| t.lines().filter(|l| l.starts_with(p)).count();
        // 50 x 25: two name lines, the bars, the price and the MRP.
        let t = tspl(&base);
        assert_eq!((count(&t, "TEXT"), count(&t, "BARCODE")), (4, 1), "{t}");
        // 50 x 15: one name line and the bars.
        let t = tspl(&LabelDoc {
            height_mm: 15,
            ..base.clone()
        });
        assert_eq!((count(&t, "TEXT"), count(&t, "BARCODE")), (3, 1), "{t}");
        // 50 x 12 (the review case): no space for the bars. The code prints as text.
        let t = tspl(&LabelDoc {
            height_mm: 12,
            landscape: true,
            ..base.clone()
        });
        assert_eq!(count(&t, "BARCODE"), 0, "{t}");
        assert!(t.contains("\"8901234567890\""), "{t}");
        // 20 mm wide: the MRP has no space beside the price.
        let t = tspl(&LabelDoc {
            width_mm: 20,
            ..base.clone()
        });
        assert!(t.contains("Rs.50.00") && !t.contains("MRP"), "{t}");
        // A long code that is wider than the label prints as text, or not at all.
        let t = tspl(&LabelDoc {
            width_mm: 20,
            barcode: "LONG-CODE-1234567890".into(),
            ..base
        });
        assert_eq!(count(&t, "BARCODE"), 0, "{t}");
    }

    // The output of the code before landscape support (commit de01bcf).
    const PORTRAIT_TSPL: &str = "SIZE 50 mm,25 mm\r\nGAP 2 mm,0 mm\r\nDIRECTION 1\r\nREFERENCE 0,0\r\nCLS\r\nTEXT 16,8,\"2\",0,1,1,\"Tea \\[\"]Gold\\[\"] ^Special~ blend_1\"\r\nBARCODE 16,34,\"EAN13\",104,1,0,2,2,\"8901234567890\"\r\nTEXT 16,168,\"3\",0,1,1,\"Rs.50.00\"\r\nTEXT 240,172,\"2\",0,1,1,\"MRP Rs.60.00\"\r\nPRINT 3,1\r\n";
    const PORTRAIT_ZPL: &str = "^XA\n^CI0\n^PW400\n^LL200\n^LH0,0\n^FO16,8^A0N,24,22^FH_^FDTea \"Gold\" _5ESpecial_7E blend_5F1^FS\n^FO16,38^BY2^BEN,96,Y,N^FD890123456789^FS\n^FO16,164^A0N,28,26^FH_^FDRs.50.00^FS\n^FO16,168^A0N,22,20^FB368,1,0,R,0^FH_^FDMRP Rs.60.00^FS\n^PQ3\n^XZ\n";
}
