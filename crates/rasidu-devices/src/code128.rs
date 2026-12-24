//! A CODE128 encoder (code set B) for barcodes that the printer driver draws.
//! Thermal printers make the barcode themselves (GS k), so they do not use this.

/// The bar and space widths of the 107 CODE128 symbols. Each symbol has 6 widths
/// (bar, space, bar, space, bar, space) with a sum of 11 modules.
/// The stop symbol (106) has 7 widths with a sum of 13 modules.
const PATTERNS: [&str; 107] = [
    "212222", "222122", "222221", "121223", "121322", "131222", "122213", "122312", "132212",
    "221213", "221312", "231212", "112232", "122132", "122231", "113222", "123122", "123221",
    "223211", "221132", "221231", "213212", "223112", "312131", "311222", "321122", "321221",
    "312212", "322112", "322211", "212123", "212321", "232121", "111323", "131123", "131321",
    "112313", "132113", "132311", "211313", "231113", "231311", "112133", "112331", "132131",
    "113123", "113321", "133121", "313121", "211331", "231131", "213113", "213311", "213131",
    "311123", "311321", "331121", "312113", "312311", "332111", "314111", "221411", "431111",
    "111224", "111422", "121124", "121421", "141122", "141221", "112214", "112412", "122114",
    "122411", "142112", "142211", "241211", "221114", "413111", "241112", "134111", "111242",
    "121142", "121241", "114212", "124112", "124211", "411212", "421112", "421211", "212141",
    "214121", "412121", "111143", "111341", "131141", "114113", "114311", "411113", "411311",
    "113141", "114131", "311141", "411131", "211412", "211214", "211232", "2331112",
];

const START_B: usize = 104;
const START_C: usize = 105;
/// In code set C, this value changes to code set B.
const CODE_B: usize = 100;
const STOP: usize = 106;
/// Empty modules on each side of the barcode.
const QUIET: usize = 10;

fn push(out: &mut Vec<bool>, symbol: usize) {
    let mut bar = true;
    for w in PATTERNS[symbol].bytes() {
        for _ in 0..(w - b'0') {
            out.push(bar);
        }
        bar = !bar;
    }
}

/// The symbol values of the data in code set B, with the start, the check and the stop symbols.
/// Characters outside printable ASCII are removed. `None` when no character remains.
pub(crate) fn symbols_b(data: &str) -> Option<Vec<usize>> {
    let values: Vec<usize> = data
        .chars()
        .filter(|c| (' '..='~').contains(c))
        .map(|c| c as usize - 32)
        .collect();
    if values.is_empty() {
        return None;
    }
    let mut check = START_B;
    for (i, v) in values.iter().enumerate() {
        check += (i + 1) * v;
    }
    let mut out = Vec::with_capacity(values.len() + 3);
    out.push(START_B);
    out.extend(values);
    out.push(check % 103);
    out.push(STOP);
    Some(out)
}

/// The symbol values of the data. Data of 4 digits or more uses code set C
/// (two digits in one symbol), so the barcode is shorter. An odd last digit
/// goes in code set B. Other data uses [`symbols_b`].
pub(crate) fn symbols_auto(data: &str) -> Option<Vec<usize>> {
    let digits: Vec<usize> = data
        .chars()
        .filter(|c| (' '..='~').contains(c))
        .map(|c| c as usize)
        .collect();
    if digits.len() < 4 || !digits.iter().all(|c| (48..=57).contains(c)) {
        return symbols_b(data);
    }
    let mut values: Vec<usize> = digits
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[a, b]| (a - 48) * 10 + (b - 48))
        .collect();
    if digits.len() % 2 == 1 {
        values.push(CODE_B);
        values.push(digits[digits.len() - 1] - 32);
    }
    let mut check = START_C;
    for (i, v) in values.iter().enumerate() {
        check += (i + 1) * v;
    }
    let mut out = Vec::with_capacity(values.len() + 3);
    out.push(START_C);
    out.extend(values);
    out.push(check % 103);
    out.push(STOP);
    Some(out)
}

fn modules(symbols: Vec<usize>) -> Vec<bool> {
    let mut out = vec![false; QUIET];
    for s in symbols {
        push(&mut out, s);
    }
    out.extend(std::iter::repeat_n(false, QUIET));
    out
}

/// The modules of the shortest barcode for the data (see [`symbols_auto`]).
pub(crate) fn encode_auto(data: &str) -> Option<Vec<bool>> {
    Some(modules(symbols_auto(data)?))
}

/// The modules of the barcode, with quiet zones: true = bar.
pub(crate) fn encode_b(data: &str) -> Option<Vec<bool>> {
    Some(modules(symbols_b(data)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_consistent() {
        let mut seen = std::collections::HashSet::new();
        for (i, p) in PATTERNS.iter().enumerate() {
            let sum: u32 = p.bytes().map(|b| u32::from(b - b'0')).sum();
            assert_eq!(sum, if i == STOP { 13 } else { 11 }, "symbol {i}");
            assert!(seen.insert(*p), "duplicate symbol {i}");
        }
    }

    fn bits(v: &[bool]) -> String {
        v.iter().map(|&b| if b { '1' } else { '0' }).collect()
    }

    #[test]
    fn start_and_stop_patterns() {
        let m = encode_b("A").unwrap_or_default();
        let s = bits(&m[QUIET..m.len() - QUIET]);
        assert!(s.starts_with("11010010000"), "{s}");
        assert!(s.ends_with("1100011101011"), "{s}");
        // Start, data, check: 11 modules each. Stop: 13.
        assert_eq!(s.len(), 11 * 3 + 13);
    }

    #[test]
    fn check_symbol() {
        // A worked example of the check symbol for "PJJ123C":
        // 104 + 1*48 + 2*42 + 3*42 + 4*17 + 5*18 + 6*19 + 7*35 = 879; 879 mod 103 = 55.
        let s = symbols_b("PJJ123C").unwrap_or_default();
        assert_eq!(s[s.len() - 2], 55);
        assert!(symbols_b("").is_none());
        assert!(symbols_b("\u{1}").is_none());
    }

    #[test]
    fn digits_use_code_set_c() {
        // "1234": start C, 12, 34, check, stop. Check: 105 + 1*12 + 2*34 = 185; 185 mod 103 = 82.
        assert_eq!(
            symbols_auto("1234").unwrap_or_default(),
            vec![START_C, 12, 34, 82, STOP]
        );
        // An odd count: the last digit goes in code set B ("5" = 21).
        // Check: 105 + 12 + 2*34 + 3*100 + 4*21 = 569; 569 mod 103 = 54.
        assert_eq!(
            symbols_auto("12345").unwrap_or_default(),
            vec![START_C, 12, 34, CODE_B, 21, 54, STOP]
        );
        // Short or mixed data stays in code set B.
        assert_eq!(symbols_auto("123"), symbols_b("123"));
        assert_eq!(symbols_auto("SKU-1234"), symbols_b("SKU-1234"));
        // An EAN-13 value is shorter in code set C.
        let c = encode_auto("8901234567890").unwrap_or_default();
        let b = encode_b("8901234567890").unwrap_or_default();
        assert!(c.len() < b.len());
        assert_eq!(c.len(), 2 * QUIET + 11 * 10 + 13);
    }
}
