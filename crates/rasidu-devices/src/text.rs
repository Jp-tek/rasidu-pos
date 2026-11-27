//! Text helpers: ASCII-safe conversion, money and quantity format, wrap and align.
//!
//! All layout helpers count characters. The sanitizer makes every string
//! pure printable ASCII, so one character is one byte and one print column.

/// Converts text to printable ASCII.
///
/// The rupee sign becomes "Rs.". Common punctuation and Latin letters with
/// accents become their ASCII forms. Control characters become spaces.
/// Other characters become "?" (one "?" for a run of such characters).
/// Runs of white space become one space. The result has no leading or
/// trailing space.
pub fn sanitize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_unknown = false;
    for c in input.chars() {
        let mapped: Option<&str> = if c.is_ascii() { None } else { map_non_ascii(c) };
        if c.is_ascii() {
            last_unknown = false;
            if c.is_ascii_control() {
                out.push(' ');
            } else {
                out.push(c);
            }
        } else if let Some(m) = mapped {
            last_unknown = false;
            out.push_str(m);
        } else if is_invisible(c) {
            // Keep the run state: joiners sit inside words of other scripts.
        } else {
            if !last_unknown {
                out.push('?');
            }
            last_unknown = true;
        }
    }
    collapse_spaces(&out)
}

/// Converts text with line breaks to a list of sanitized lines.
/// Empty lines are removed.
pub fn sanitize_lines(input: &str) -> Vec<String> {
    input
        .split(['\n', '\r'])
        .map(sanitize)
        .filter(|l| !l.is_empty())
        .collect()
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split(' ').filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{00AD}'
    )
}

fn map_non_ascii(c: char) -> Option<&'static str> {
    let s = match c {
        '\u{20B9}' => "Rs.",
        '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
        | '\u{2212}' => "-",
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{2032}' | '\u{00B4}' => "'",
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{2033}' | '\u{00AB}' | '\u{00BB}' => "\"",
        '\u{2026}' => "...",
        '\u{2022}' | '\u{00B7}' | '\u{2219}' => "*",
        '\u{00D7}' => "x",
        '\u{00F7}' => "/",
        '\u{00A0}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => " ",
        '\u{00B0}' => "deg",
        '\u{00BC}' => "1/4",
        '\u{00BD}' => "1/2",
        '\u{00BE}' => "3/4",
        '\u{00A9}' => "(C)",
        '\u{00AE}' => "(R)",
        '\u{2122}' => "TM",
        '\u{00B5}' | '\u{03BC}' => "u",
        '\u{00B2}' => "2",
        '\u{00B3}' => "3",
        '\u{00B9}' => "1",
        '\u{20AC}' => "EUR",
        '\u{00A3}' => "GBP",
        '\u{00A2}' => "c",
        '\u{2116}' => "No.",
        _ => return map_latin(c),
    };
    Some(s)
}

fn map_latin(c: char) -> Option<&'static str> {
    let s = match c {
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' | 'Ā' | 'Ă' | 'Ą' => "A",
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
        'Æ' => "AE",
        'æ' => "ae",
        'Ç' | 'Ć' | 'Č' => "C",
        'ç' | 'ć' | 'č' => "c",
        'Ð' | 'Ď' | 'Ḍ' => "D",
        'ð' | 'ď' | 'ḍ' => "d",
        'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ę' | 'Ě' => "E",
        'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' => "e",
        'Ḥ' => "H",
        'ḥ' => "h",
        'Ì' | 'Í' | 'Î' | 'Ï' | 'Ī' => "I",
        'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ı' => "i",
        'Ł' | 'Ḷ' => "L",
        'ł' | 'ḷ' => "l",
        'Ṁ' | 'Ṃ' => "M",
        'ṁ' | 'ṃ' => "m",
        'Ñ' | 'Ń' | 'Ň' | 'Ṇ' | 'Ṅ' => "N",
        'ñ' | 'ń' | 'ň' | 'ṇ' | 'ṅ' => "n",
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' | 'Ō' | 'Ő' => "O",
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => "o",
        'Œ' => "OE",
        'œ' => "oe",
        'Ř' | 'Ṛ' => "R",
        'ř' | 'ṛ' => "r",
        'Ś' | 'Š' | 'Ş' | 'Ṣ' => "S",
        'ś' | 'š' | 'ş' | 'ṣ' => "s",
        'ß' => "ss",
        'Ť' | 'Ṭ' => "T",
        'ť' | 'ṭ' => "t",
        'Þ' => "TH",
        'þ' => "th",
        'Ù' | 'Ú' | 'Û' | 'Ü' | 'Ū' | 'Ů' | 'Ű' => "U",
        'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => "u",
        'Ý' | 'Ÿ' => "Y",
        'ý' | 'ÿ' => "y",
        'Ž' | 'Ź' | 'Ż' => "Z",
        'ž' | 'ź' | 'ż' => "z",
        _ => return None,
    };
    Some(s)
}

/// Formats micros (1 INR = 1_000_000) as rupees with two decimals and
/// Indian digit grouping, for example "12,34,567.89".
///
/// The function rounds half away from zero to the nearest paisa.
pub fn format_money(micros: i64) -> String {
    let m = i128::from(micros);
    let negative = m < 0;
    let abs = m.abs();
    let paise = (abs + 5_000) / 10_000;
    let rupees = paise / 100;
    let frac = paise % 100;
    let grouped = group_indian(&rupees.to_string());
    if negative && paise != 0 {
        format!("-{grouped}.{frac:02}")
    } else {
        format!("{grouped}.{frac:02}")
    }
}

/// Formats micros with an explicit "+" sign for positive values.
pub fn format_money_signed(micros: i64) -> String {
    let s = format_money(micros);
    if s.starts_with('-') || s == "0.00" {
        s
    } else {
        format!("+{s}")
    }
}

/// Groups a string of digits in the Indian system: the last three digits,
/// then groups of two.
pub fn group_indian(digits: &str) -> String {
    let len = digits.len();
    if len <= 3 {
        return digits.to_string();
    }
    let (head, tail) = digits.split_at(len - 3);
    let mut groups: Vec<&str> = Vec::new();
    let mut end = head.len();
    while end > 0 {
        let start = end.saturating_sub(2);
        groups.push(&head[start..end]);
        end = start;
    }
    groups.reverse();
    let mut out = groups.join(",");
    out.push(',');
    out.push_str(tail);
    out
}

/// Formats a quantity in milli units (1 unit = 1000) without trailing zeros,
/// for example 1500 gives "1.5" and 2000 gives "2".
pub fn format_qty(milli: i64) -> String {
    let m = i128::from(milli);
    let negative = m < 0;
    let abs = m.abs();
    let whole = abs / 1000;
    let frac = abs % 1000;
    let mut s = whole.to_string();
    if frac != 0 {
        let f = format!("{frac:03}");
        s.push('.');
        s.push_str(f.trim_end_matches('0'));
    }
    if negative {
        format!("-{s}")
    } else {
        s
    }
}

/// Formats basis points as a percent without trailing zeros,
/// for example 1800 gives "18" and 250 gives "2.5".
pub fn format_bps(bps: u32) -> String {
    let whole = bps / 100;
    let frac = bps % 100;
    if frac == 0 {
        whole.to_string()
    } else {
        let f = format!("{frac:02}");
        format!("{whole}.{}", f.trim_end_matches('0'))
    }
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// Wraps text at word boundaries. Words longer than `width` are split.
/// Every output line has at most `width` characters.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    wrap_hanging(text, width, 0)
}

/// Wraps text. Lines after the first start with `indent` spaces.
/// Every output line has at most `width` characters.
pub fn wrap_hanging(text: &str, width: usize, indent: usize) -> Vec<String> {
    let width = width.max(1);
    let indent = if indent >= width { 0 } else { indent };
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut current_len = 0usize;
    let mut limit = width;
    for word in text.split(' ').filter(|w| !w.is_empty()) {
        let wlen = char_len(word);
        let sep = usize::from(current_len > 0);
        if current_len + sep + wlen <= limit {
            if sep == 1 {
                current.push(' ');
            }
            current.push_str(word);
            current_len += sep + wlen;
            continue;
        }
        if current_len > 0 {
            lines.push(std::mem::take(&mut current));
            limit = width - indent;
        }
        let mut rest: String = word.to_string();
        while char_len(&rest) > limit {
            let head: String = rest.chars().take(limit).collect();
            let tail: String = rest.chars().skip(limit).collect();
            lines.push(head);
            limit = width - indent;
            rest = tail;
        }
        current_len = char_len(&rest);
        current = rest;
    }
    if current_len > 0 {
        lines.push(current);
    }
    let pad = " ".repeat(indent);
    lines
        .into_iter()
        .enumerate()
        .map(|(i, l)| {
            if i == 0 || indent == 0 {
                l
            } else {
                format!("{pad}{l}")
            }
        })
        .collect()
}

/// Horizontal alignment of a cell or a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Pads `s` to `width` characters. The caller makes sure `s` fits.
pub fn pad(s: &str, width: usize, align: Align) -> String {
    let len = char_len(s);
    if len >= width {
        return s.to_string();
    }
    let space = width - len;
    match align {
        Align::Left => format!("{s}{}", " ".repeat(space)),
        Align::Right => format!("{}{s}", " ".repeat(space)),
        Align::Center => {
            let left = space / 2;
            format!("{}{s}{}", " ".repeat(left), " ".repeat(space - left))
        }
    }
}

/// Puts `left` at the left edge and `right` at the right edge.
///
/// When both do not fit on one line, `left` wraps and `right` goes on the
/// next line, right-aligned. Every output line has at most `width` characters.
pub fn key_value(left: &str, right: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let l = char_len(left);
    let r = char_len(right);
    if r == 0 {
        return wrap(left, width);
    }
    if l == 0 && r <= width {
        return vec![pad(right, width, Align::Right)];
    }
    if l + 1 + r <= width {
        return vec![format!("{left}{}{right}", " ".repeat(width - l - r))];
    }
    let mut out = wrap(left, width);
    // Put the value on the last left line when it fits there.
    if let Some(last) = out.last_mut() {
        let ll = char_len(last);
        if ll + 1 + r <= width {
            let filled = format!("{last}{}{right}", " ".repeat(width - ll - r));
            *last = filled;
            return out;
        }
    }
    for piece in wrap(right, width) {
        out.push(pad(&piece, width, Align::Right));
    }
    out
}

/// Lays out cells in fixed columns with one space between columns.
/// Returns `None` when a cell does not fit in its column.
pub fn columns(cells: &[(&str, usize, Align)]) -> Option<String> {
    let mut parts: Vec<String> = Vec::with_capacity(cells.len());
    for (text, width, align) in cells {
        if char_len(text) > *width {
            return None;
        }
        parts.push(pad(text, *width, *align));
    }
    Some(parts.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_grouping() {
        assert_eq!(format_money(0), "0.00");
        assert_eq!(format_money(1_000_000), "1.00");
        assert_eq!(format_money(999_994_999), "999.99");
        assert_eq!(format_money(999_995_000), "1,000.00");
        assert_eq!(format_money(123_456_789_000_000), "12,34,56,789.00");
        assert_eq!(format_money(1_234_567_890_000), "12,34,567.89");
        assert_eq!(format_money(-1_500_000), "-1.50");
        assert_eq!(format_money(-4_000), "0.00");
        assert_eq!(format_money(5_000), "0.01");
        assert!(format_money(i64::MIN).starts_with('-'));
        assert!(!format_money(i64::MAX).is_empty());
        assert_eq!(format_money_signed(20_000), "+0.02");
        assert_eq!(format_money_signed(-20_000), "-0.02");
    }

    #[test]
    fn qty_and_bps() {
        assert_eq!(format_qty(2000), "2");
        assert_eq!(format_qty(1500), "1.5");
        assert_eq!(format_qty(250), "0.25");
        assert_eq!(format_qty(1), "0.001");
        assert_eq!(format_qty(-500), "-0.5");
        assert_eq!(format_bps(1800), "18");
        assert_eq!(format_bps(250), "2.5");
        assert_eq!(format_bps(25), "0.25");
        assert_eq!(format_bps(0), "0");
    }

    #[test]
    fn sanitize_non_ascii() {
        assert_eq!(sanitize("₹ 50 – café"), "Rs. 50 - cafe");
        assert_eq!(sanitize("Pārle\tG\u{1b}[0m"), "Parle G [0m");
        assert_eq!(sanitize("दवा tablet"), "? tablet");
        assert_eq!(sanitize("  a   b  "), "a b");
        assert!(sanitize("中文テキスト😀").is_ascii());
    }

    #[test]
    fn wrap_limits() {
        let lines = wrap_hanging("1. AVERYVERYLONGWORDTHATDOESNOTFIT and more", 10, 3);
        for l in &lines {
            assert!(l.chars().count() <= 10, "{l:?}");
        }
        assert_eq!(lines[0], "1.");
        assert!(lines[1].starts_with("   "));
        let kv = key_value("Left side text", "12,34,567.00", 16);
        for l in &kv {
            assert!(l.len() <= 16);
        }
    }
}
