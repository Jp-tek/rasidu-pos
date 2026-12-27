//! Sell units: the unit of a new bill line. Prices, stock and lots stay in the base unit.

use rasidu_api::{Product, UnitConversion};

/// One base unit, in milli.
const ONE_BASE: i64 = 1000;

/// The pack unit for "Start bill lines in the pack unit": the conversion with the smallest `base_qty` that is
/// more than one base unit. With two equal sizes, the first one in the list. `None` = no such conversion.
pub fn pack_unit(conversions: &[UnitConversion]) -> Option<&UnitConversion> {
    conversions
        .iter()
        .filter(|c| c.base_qty > ONE_BASE && !c.unit.trim().is_empty())
        .fold(None, |best: Option<&UnitConversion>, c| match best {
            Some(b) if b.base_qty <= c.base_qty => Some(b),
            _ => Some(c),
        })
}

/// The unit of a new bill line for `p`. Empty text = the base unit.
/// 1. `default_unit` is the base unit: the base unit.
/// 2. `default_unit` is a conversion unit: that unit.
/// 3. `default_unit` is empty, or no longer a unit of the product: `pack_unit` when `start_in_pack_unit` is on,
///    else the base unit.
pub fn sell_unit(p: &Product, start_in_pack_unit: bool) -> String {
    let wanted = p.default_unit.trim();
    if !wanted.is_empty() {
        if wanted.eq_ignore_ascii_case(p.base_unit.trim()) {
            return String::new();
        }
        if let Some(c) = find_conversion(&p.conversions, wanted) {
            return c.unit.clone();
        }
    }
    if start_in_pack_unit {
        if let Some(c) = pack_unit(&p.conversions) {
            return c.unit.clone();
        }
    }
    String::new()
}

/// Checks `default_unit` before a save. Gives the value to store: empty, the base unit, or the conversion unit
/// with the spelling of the conversion. A different value gives an error text.
pub fn check_default_unit(p: &Product) -> Result<String, String> {
    let wanted = p.default_unit.trim();
    if wanted.is_empty() {
        return Ok(String::new());
    }
    if wanted.eq_ignore_ascii_case(p.base_unit.trim()) {
        return Ok(p.base_unit.trim().to_string());
    }
    if let Some(c) = find_conversion(&p.conversions, wanted) {
        return Ok(c.unit.trim().to_string());
    }
    Err(format!(
        "The default sell unit \"{wanted}\" is not the base unit or a pack unit of this product. Choose \"Shop setting\", the base unit or a pack unit."
    ))
}

fn find_conversion<'a>(
    conversions: &'a [UnitConversion],
    unit: &str,
) -> Option<&'a UnitConversion> {
    conversions
        .iter()
        .find(|c| c.unit.trim().eq_ignore_ascii_case(unit) && c.base_qty > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(unit: &str, base_qty: i64) -> UnitConversion {
        UnitConversion {
            unit: unit.into(),
            base_qty,
        }
    }

    fn tablet(default_unit: &str, conversions: Vec<UnitConversion>) -> Product {
        Product {
            base_unit: "tab".into(),
            default_unit: default_unit.into(),
            conversions,
            ..Product::default()
        }
    }

    #[test]
    fn pack_unit_is_the_smallest_pack_above_one_base_unit() {
        assert!(pack_unit(&[]).is_none());
        let list = [
            conv("box", 100_000),
            conv("strip", 10_000),
            conv("half", 500),
        ];
        assert_eq!(pack_unit(&list).map(|c| c.unit.as_str()), Some("strip"));
        // One base unit is not a pack.
        assert!(pack_unit(&[conv("each", 1000)]).is_none());
        // Equal sizes: the first one.
        let same = [conv("strip", 10_000), conv("card", 10_000)];
        assert_eq!(pack_unit(&same).map(|c| c.unit.as_str()), Some("strip"));
    }

    #[test]
    fn sell_unit_follows_the_product_then_the_shop() {
        let strip = vec![conv("strip", 10_000)];
        assert_eq!(sell_unit(&tablet("", strip.clone()), false), "");
        assert_eq!(sell_unit(&tablet("", strip.clone()), true), "strip");
        assert_eq!(sell_unit(&tablet("tab", strip.clone()), true), "");
        assert_eq!(sell_unit(&tablet("Strip", strip.clone()), false), "strip");
        // No pack unit: the base unit, also with the shop setting on.
        assert_eq!(sell_unit(&tablet("", vec![]), true), "");
        // A unit that the product does not have now follows the shop setting.
        assert_eq!(sell_unit(&tablet("box", strip.clone()), true), "strip");
        assert_eq!(sell_unit(&tablet("box", strip), false), "");
        let many = vec![conv("box", 150_000), conv("strip", 15_000)];
        assert_eq!(sell_unit(&tablet("", many.clone()), true), "strip");
        assert_eq!(sell_unit(&tablet("box", many), false), "box");
    }

    #[test]
    fn check_default_unit_accepts_only_units_of_the_product() {
        let strip = vec![conv("strip", 10_000)];
        assert_eq!(
            check_default_unit(&tablet("", strip.clone())),
            Ok(String::new())
        );
        assert_eq!(
            check_default_unit(&tablet(" TAB ", strip.clone())),
            Ok("tab".into())
        );
        assert_eq!(
            check_default_unit(&tablet("STRIP", strip.clone())),
            Ok("strip".into())
        );
        let err = check_default_unit(&tablet("box", strip)).unwrap_err();
        assert!(err.contains("\"box\""), "{err}");
    }
}
