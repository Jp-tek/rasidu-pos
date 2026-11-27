//! GST maths for India (spec section 6).
use crate::money::mul_div_round;
use rasidu_api::Micros;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaxSplit {
    pub taxable: Micros,
    pub cgst: Micros,
    pub sgst: Micros,
    pub igst: Micros,
    pub cess: Micros,
}

impl TaxSplit {
    pub fn tax_total(&self) -> Micros {
        self.cgst + self.sgst + self.igst + self.cess
    }
}

/// Splits a tax-inclusive amount. `taxable = amount / (1 + rate)`.
/// Intra-state: CGST + SGST. Inter-state: IGST. The parts always add up to `amount`.
pub fn split_inclusive(
    amount: Micros,
    rate_bps: u32,
    cess_bps: u32,
    is_inter_state: bool,
) -> TaxSplit {
    let rate = i64::from(rate_bps);
    let cess_rate = i64::from(cess_bps);
    if rate + cess_rate == 0 {
        return TaxSplit {
            taxable: amount,
            ..TaxSplit::default()
        };
    }
    let taxable = mul_div_round(amount, 10_000, 10_000 + rate + cess_rate);
    let tax = amount - taxable;
    // Divide the tax between GST and cess in the ratio of the rates.
    let cess = mul_div_round(tax, cess_rate, rate + cess_rate);
    let gst = tax - cess;
    if is_inter_state {
        TaxSplit {
            taxable,
            igst: gst,
            cess,
            ..TaxSplit::default()
        }
    } else {
        let cgst = gst / 2;
        TaxSplit {
            taxable,
            cgst,
            sgst: gst - cgst,
            igst: 0,
            cess,
        }
    }
}

/// Tax on a tax-exclusive amount (purchases).
pub fn tax_exclusive(taxable: Micros, rate_bps: u32, cess_bps: u32) -> Micros {
    mul_div_round(taxable, i64::from(rate_bps) + i64::from(cess_bps), 10_000)
}

/// True when the place of supply is a different state. Empty place of supply = store state.
pub fn is_inter_state(store_state: &str, place_of_supply: &str) -> bool {
    let pos = place_of_supply.trim();
    !pos.is_empty() && !store_state.trim().is_empty() && pos != store_state.trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        let s = split_inclusive(118_000_000, 1800, 0, false);
        assert_eq!(
            (s.taxable, s.cgst, s.sgst, s.igst),
            (100_000_000, 9_000_000, 9_000_000, 0)
        );
        let s = split_inclusive(118_000_000, 1800, 0, true);
        assert_eq!((s.taxable, s.igst, s.cgst), (100_000_000, 18_000_000, 0));
        let s = split_inclusive(105_000_000, 500, 0, false);
        assert_eq!(
            (s.taxable, s.cgst, s.sgst),
            (100_000_000, 2_500_000, 2_500_000)
        );
        let s = split_inclusive(152_000_000, 4000, 1200, true);
        assert_eq!(
            (s.taxable, s.igst, s.cess),
            (100_000_000, 40_000_000, 12_000_000)
        );
        assert_eq!(split_inclusive(50_000_000, 0, 0, false).taxable, 50_000_000);
    }

    #[test]
    fn parts_add_up_for_many_values() {
        let mut amount: i64 = 1;
        for i in 0..4000 {
            for &(rate, cess) in &[
                (0u32, 0u32),
                (500, 0),
                (1800, 0),
                (4000, 0),
                (4000, 1200),
                (1200, 100),
                (1, 0),
            ] {
                for inter in [false, true] {
                    let s = split_inclusive(amount, rate, cess, inter);
                    assert_eq!(
                        s.taxable + s.tax_total(),
                        amount,
                        "amount {amount} rate {rate}"
                    );
                    assert!(
                        s.taxable >= 0 && s.cgst >= 0 && s.sgst >= 0 && s.igst >= 0 && s.cess >= 0
                    );
                    assert!((s.cgst - s.sgst).abs() <= 1);
                    if inter {
                        assert_eq!(s.cgst + s.sgst, 0);
                    } else {
                        assert_eq!(s.igst, 0);
                    }
                }
            }
            amount = (amount * 31 + 7 + i) % 9_999_999_999_989;
        }
    }

    #[test]
    fn inter_state_rule() {
        assert!(!is_inter_state("36", ""));
        assert!(!is_inter_state("36", "36"));
        assert!(is_inter_state("36", "29"));
        assert_eq!(tax_exclusive(100_000_000, 1800, 0), 18_000_000);
    }
}
