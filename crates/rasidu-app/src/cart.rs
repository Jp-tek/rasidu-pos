//! Cart state for the checkout screen. Pure logic: no UI and no back-end calls.

use serde::{Deserialize, Serialize};

use rasidu_api::{
    CartInput, CartLineInput, Customer, Discount, Id, Micros, Milli, Prescription, Product,
};

use crate::money::line_value;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CartLine {
    pub key: String,
    pub product_id: Id,
    pub name: String,
    pub base_unit: String,
    /// (unit name, base quantity in milli). The base unit is not in this list.
    pub units: Vec<(String, Milli)>,
    pub lot_id: Option<Id>,
    /// Quantity in base units.
    pub qty: Milli,
    /// Display unit. Empty = base unit.
    pub unit: String,
    pub discount: Discount,
    /// Price for one base unit. Used only before the preview arrives.
    pub price: Micros,
    /// Old free rack text of the product. The location badge shows it when the product has no bin.
    #[serde(default)]
    pub rack: String,
}

impl CartLine {
    /// Base quantity of one display unit.
    pub fn unit_factor(&self) -> Milli {
        self.units
            .iter()
            .find(|(u, _)| *u == self.unit)
            .map(|(_, q)| *q)
            .filter(|q| *q > 0)
            .unwrap_or(1000)
    }

    /// Quantity in the display unit, in milli.
    pub fn display_qty(&self) -> Milli {
        let f = self.unit_factor() as i128;
        ((self.qty as i128) * 1000 / f) as Milli
    }

    pub fn display_unit(&self) -> &str {
        if self.unit.is_empty() {
            &self.base_unit
        } else {
            &self.unit
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cart {
    pub lines: Vec<CartLine>,
    pub customer: Option<Customer>,
    pub bill_discount: Discount,
    pub coupon_code: String,
    pub buyer_gstin: String,
    pub prescription: Option<Prescription>,
    pub approver_id: Option<Id>,
    next_key: u64,
}

impl Cart {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    fn new_key(&mut self) -> String {
        self.next_key += 1;
        format!("L{}", self.next_key)
    }

    /// Adds a product in the base unit. `qty` is in base units (for example a weight from a scale barcode).
    /// A line with the same product, automatic lot and base unit gets more quantity.
    /// Returns the index of the line.
    pub fn add_product(&mut self, p: &Product, qty: Milli) -> usize {
        let qty = if qty <= 0 { 1000 } else { qty };
        if let Some(i) = self
            .lines
            .iter()
            .position(|l| l.product_id == p.id && l.lot_id.is_none() && l.unit.is_empty())
        {
            self.lines[i].qty = self.lines[i].qty.saturating_add(qty);
            return i;
        }
        self.push_line(p, qty, String::new())
    }

    /// Adds `count` of `unit` (display milli: 1000 = one unit). An empty `unit`, or a unit that the product does
    /// not have, is the base unit. A line with the same product and automatic lot gets `count` more of the unit
    /// that the line shows now, also after an F7 unit change. Returns the index of the line.
    pub fn add_in_unit(&mut self, p: &Product, count: Milli, unit: &str) -> usize {
        let count = if count <= 0 { 1000 } else { count };
        if let Some(i) = self
            .lines
            .iter()
            .position(|l| l.product_id == p.id && l.lot_id.is_none())
        {
            let line = &mut self.lines[i];
            let more = (count as i128) * (line.unit_factor() as i128) / 1000;
            line.qty = line
                .qty
                .saturating_add(more.clamp(1, i64::MAX as i128) as Milli);
            return i;
        }
        let unit = p
            .conversions
            .iter()
            .find(|c| c.unit == unit && c.base_qty > 0)
            .map(|c| c.unit.clone())
            .unwrap_or_default();
        let index = self.push_line(p, 1000, unit);
        let line = &mut self.lines[index];
        let qty = (count as i128) * (line.unit_factor() as i128) / 1000;
        line.qty = qty.clamp(1, i64::MAX as i128) as Milli;
        index
    }

    fn push_line(&mut self, p: &Product, qty: Milli, unit: String) -> usize {
        let key = self.new_key();
        self.lines.push(CartLine {
            key,
            product_id: p.id.clone(),
            name: p.name.clone(),
            base_unit: p.base_unit.clone(),
            units: p
                .conversions
                .iter()
                .map(|c| (c.unit.clone(), c.base_qty))
                .collect(),
            lot_id: None,
            qty,
            unit,
            discount: Discount::None,
            price: p.price,
            rack: p.rack.clone(),
        });
        self.lines.len() - 1
    }

    /// Changes the quantity by a number of display units. A result of zero or less removes the line.
    /// Returns `true` if the line stays in the cart.
    pub fn bump(&mut self, index: usize, steps: i64) -> bool {
        let Some(line) = self.lines.get_mut(index) else {
            return false;
        };
        let new_qty = line
            .qty
            .saturating_add(steps.saturating_mul(line.unit_factor()));
        if new_qty <= 0 {
            self.lines.remove(index);
            false
        } else {
            line.qty = new_qty;
            true
        }
    }

    /// Sets the quantity from a display-unit quantity.
    pub fn set_display_qty(&mut self, index: usize, display_qty: Milli) -> bool {
        let Some(line) = self.lines.get_mut(index) else {
            return false;
        };
        if display_qty <= 0 {
            return false;
        }
        let q = (display_qty as i128) * (line.unit_factor() as i128) / 1000;
        if q <= 0 || q > i64::MAX as i128 {
            return false;
        }
        line.qty = q as Milli;
        true
    }

    /// Changes the display unit and keeps the display quantity.
    pub fn set_unit(&mut self, index: usize, unit: &str) {
        let Some(line) = self.lines.get_mut(index) else {
            return;
        };
        let shown = line.display_qty();
        line.unit = if unit == line.base_unit {
            String::new()
        } else {
            unit.to_string()
        };
        let q = (shown as i128) * (line.unit_factor() as i128) / 1000;
        if q > 0 && q <= i64::MAX as i128 {
            line.qty = q as Milli;
        }
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.lines.len() {
            self.lines.remove(index);
        }
    }

    pub fn clear(&mut self) {
        let next_key = self.next_key;
        *self = Cart {
            next_key,
            ..Cart::default()
        };
    }

    /// Estimated total before the preview arrives. The back end gives the real total.
    pub fn estimate(&self) -> Micros {
        self.lines
            .iter()
            .fold(0i64, |a, l| a.saturating_add(line_value(l.price, l.qty)))
    }

    pub fn to_input(&self) -> CartInput {
        CartInput {
            lines: self
                .lines
                .iter()
                .map(|l| CartLineInput {
                    key: l.key.clone(),
                    product_id: l.product_id.clone(),
                    lot_id: l.lot_id.clone(),
                    qty: l.qty,
                    unit: l.unit.clone(),
                    discount: l.discount,
                })
                .collect(),
            customer_id: self.customer.as_ref().map(|c| c.id.clone()),
            bill_discount: self.bill_discount,
            coupon_code: self.coupon_code.clone(),
            buyer_gstin: self.buyer_gstin.clone(),
            place_of_supply: self
                .customer
                .as_ref()
                .map(|c| c.state_code.clone())
                .unwrap_or_default(),
            prescription: self.prescription.clone(),
            approver_id: self.approver_id.clone(),
        }
    }

    /// Loads a held sale. `products` gives the name, the base unit and the pack units of each line, so that a
    /// line in a pack unit shows the correct quantity. For a product that is not in `products`, the preview
    /// gives the name later.
    pub fn load_input(
        &mut self,
        input: CartInput,
        customer: Option<Customer>,
        products: &[Product],
    ) {
        self.clear();
        for l in input.lines {
            let key = self.new_key();
            let p = products.iter().find(|p| p.id == l.product_id);
            self.lines.push(CartLine {
                key,
                product_id: l.product_id,
                name: p.map(|p| p.name.clone()).unwrap_or_default(),
                base_unit: p.map(|p| p.base_unit.clone()).unwrap_or_default(),
                units: p
                    .map(|p| {
                        p.conversions
                            .iter()
                            .map(|c| (c.unit.clone(), c.base_qty))
                            .collect()
                    })
                    .unwrap_or_default(),
                lot_id: l.lot_id,
                qty: l.qty,
                unit: l.unit,
                discount: l.discount,
                price: p.map(|p| p.price).unwrap_or(0),
                rack: p.map(|p| p.rack.clone()).unwrap_or_default(),
            });
        }
        self.customer = customer;
        self.bill_discount = input.bill_discount;
        self.coupon_code = input.coupon_code;
        self.buyer_gstin = input.buyer_gstin;
        self.prescription = input.prescription;
        self.approver_id = input.approver_id;
    }

    /// `true` if a discount is larger than the limit in basis points.
    pub fn discount_over_limit(&self, limit_bps: u32) -> bool {
        let over = |d: Discount, value: Micros| match d {
            Discount::None => false,
            Discount::Percent(bps) => bps > limit_bps,
            Discount::Amount(a) => (a as i128) * 10_000 > (value as i128) * (limit_bps as i128),
        };
        self.lines
            .iter()
            .any(|l| over(l.discount, line_value(l.price, l.qty)))
            || over(self.bill_discount, self.estimate())
    }
}

/// The cart file on disk. It lets the app restore a bill after a crash or a restart.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedCart {
    pub store_id: Id,
    pub user_id: Id,
    pub cart: Cart,
}

fn cart_file(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join("cart.json")
}

/// Saves the cart. An empty cart removes the file.
pub fn save_cart(dir: &std::path::Path, store_id: &Id, user_id: &Id, cart: &Cart) {
    let path = cart_file(dir);
    if cart.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    let saved = SavedCart {
        store_id: store_id.clone(),
        user_id: user_id.clone(),
        cart: cart.clone(),
    };
    if let Ok(text) = serde_json::to_string(&saved) {
        // Write to a temporary file first. A crash during the write does not damage the old file.
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

/// Loads the saved cart of this store. A damaged file gives `None`.
pub fn load_cart(dir: &std::path::Path, store_id: &Id) -> Option<Cart> {
    let text = std::fs::read_to_string(cart_file(dir)).ok()?;
    let saved: SavedCart = serde_json::from_str(&text).ok()?;
    (saved.store_id == *store_id && !saved.cart.is_empty()).then_some(saved.cart)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rasidu_api::UnitConversion;

    fn product(id: &str, price: Micros) -> Product {
        Product {
            id: id.into(),
            name: format!("P {id}"),
            base_unit: "tab".into(),
            price,
            conversions: vec![UnitConversion {
                unit: "strip".into(),
                base_qty: 10_000,
            }],
            ..Product::default()
        }
    }

    #[test]
    fn add_merges_same_product() {
        let mut c = Cart::default();
        assert_eq!(c.add_product(&product("a", 5_000_000), 1000), 0);
        assert_eq!(c.add_product(&product("b", 1_000_000), 2000), 1);
        assert_eq!(c.add_product(&product("a", 5_000_000), 3000), 0);
        assert_eq!(c.lines.len(), 2);
        assert_eq!(c.lines[0].qty, 4000);
        assert_eq!(c.estimate(), 22_000_000);
    }

    fn many_packs(id: &str) -> Product {
        Product {
            conversions: vec![
                UnitConversion {
                    unit: "box".into(),
                    base_qty: 150_000,
                },
                UnitConversion {
                    unit: "strip".into(),
                    base_qty: 15_000,
                },
            ],
            ..product(id, 2_000_000)
        }
    }

    #[test]
    fn add_uses_the_product_default_unit() {
        let mut c = Cart::default();
        let mut p = product("a", 5_000_000);
        p.default_unit = "strip".into();
        // The product setting wins over the shop setting (off here).
        assert_eq!(crate::checkout::add_to_cart(&mut c, &p, 1000, false), 0);
        assert_eq!(
            (c.lines[0].unit.as_str(), c.lines[0].qty),
            ("strip", 10_000)
        );
        assert_eq!(
            (c.lines[0].display_qty(), c.lines[0].display_unit()),
            (1000, "strip")
        );
        assert_eq!(c.estimate(), 50_000_000);
        // The same product again: 1 more strip.
        assert_eq!(crate::checkout::add_to_cart(&mut c, &p, 1000, false), 0);
        assert_eq!((c.lines.len(), c.lines[0].qty), (1, 20_000));
        // "3*code" gives 3 strips.
        crate::checkout::add_to_cart(&mut c, &p, 3000, false);
        assert_eq!(c.lines[0].qty, 50_000);
        // The base unit as the default unit stays in tablets, also with the shop setting on.
        let mut tab = product("b", 1_000_000);
        tab.default_unit = "tab".into();
        crate::checkout::add_to_cart(&mut c, &tab, 1000, true);
        assert_eq!((c.lines[1].unit.as_str(), c.lines[1].qty), ("", 1000));
    }

    #[test]
    fn add_follows_the_shop_setting_when_the_product_has_no_default() {
        let p = product("a", 1_000_000);
        let mut off = Cart::default();
        crate::checkout::add_to_cart(&mut off, &p, 1000, false);
        assert_eq!((off.lines[0].unit.as_str(), off.lines[0].qty), ("", 1000));
        let mut on = Cart::default();
        crate::checkout::add_to_cart(&mut on, &p, 1000, true);
        assert_eq!(
            (on.lines[0].unit.as_str(), on.lines[0].qty),
            ("strip", 10_000)
        );
        // No pack unit: the base unit.
        let mut plain = product("c", 1_000_000);
        plain.conversions.clear();
        crate::checkout::add_to_cart(&mut on, &plain, 1000, true);
        assert_eq!((on.lines[1].unit.as_str(), on.lines[1].qty), ("", 1000));
        // A weighed product stays in the base unit: the quantity can be a weight from a scale barcode.
        let mut loose = product("d", 1_000_000);
        loose.is_weighed = true;
        crate::checkout::add_to_cart(&mut on, &loose, 250, true);
        assert_eq!((on.lines[2].unit.as_str(), on.lines[2].qty), ("", 250));
    }

    #[test]
    fn shop_setting_takes_the_smallest_pack() {
        let mut c = Cart::default();
        crate::checkout::add_to_cart(&mut c, &many_packs("a"), 1000, true);
        assert_eq!(
            (c.lines[0].unit.as_str(), c.lines[0].qty),
            ("strip", 15_000)
        );
        // A product default of the big pack.
        let mut p = many_packs("b");
        p.default_unit = "box".into();
        crate::checkout::add_to_cart(&mut c, &p, 1000, true);
        assert_eq!((c.lines[1].unit.as_str(), c.lines[1].qty), ("box", 150_000));
    }

    #[test]
    fn f7_change_after_the_default_unit() {
        let mut c = Cart::default();
        let p = product("a", 1_000_000);
        crate::checkout::add_to_cart(&mut c, &p, 1000, true);
        assert_eq!(c.lines[0].qty, 10_000);
        // F7 to tablets keeps the shown quantity: 1 strip becomes 1 tab.
        c.set_unit(0, "tab");
        assert_eq!((c.lines[0].unit.as_str(), c.lines[0].qty), ("", 1000));
        // The next add of the same product adds 1 of the unit of the line now.
        crate::checkout::add_to_cart(&mut c, &p, 1000, true);
        assert_eq!((c.lines.len(), c.lines[0].qty), (1, 2000));
        c.set_unit(0, "strip");
        assert_eq!(c.lines[0].qty, 20_000);
        crate::checkout::add_to_cart(&mut c, &p, 1000, true);
        assert_eq!(c.lines[0].qty, 30_000);
        // The cart input has base units and the unit.
        let input = c.to_input();
        assert_eq!(
            (input.lines[0].qty, input.lines[0].unit.as_str()),
            (30_000, "strip")
        );
    }

    #[test]
    fn held_bill_in_a_pack_unit_restores_the_pack_size() {
        let p = product("a", 1_000_000);
        let mut c = Cart::default();
        crate::checkout::add_to_cart(&mut c, &p, 2000, true);
        let input = c.to_input();
        let mut back = Cart::default();
        back.load_input(input.clone(), None, std::slice::from_ref(&p));
        assert_eq!(
            (back.lines[0].display_qty(), back.lines[0].display_unit()),
            (2000, "strip")
        );
        assert_eq!(back.lines[0].qty, 20_000);
        // 1 more strip after the restore.
        assert!(back.bump(0, 1));
        assert_eq!(back.lines[0].qty, 30_000);
        // Without the product (for example a deleted product) the line keeps its base quantity.
        let mut bare = Cart::default();
        bare.load_input(input, None, &[]);
        assert_eq!(bare.lines[0].qty, 20_000);
    }

    #[test]
    fn old_cart_file_still_loads() {
        let dir = std::env::temp_dir().join(format!("rasidu-cart-old-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        // A cart.json from before the default sell unit (no rack field), with a line in strips.
        let old = r#"{"store_id":"s1","user_id":"u1","cart":{"lines":[{"key":"L1","product_id":"a","name":"P a","base_unit":"tab","units":[["strip",10000]],"lot_id":null,"qty":20000,"unit":"strip","discount":"None","price":1000000}],"customer":null,"bill_discount":"None","coupon_code":"","buyer_gstin":"","prescription":null,"approver_id":null,"next_key":1}}"#;
        std::fs::write(dir.join("cart.json"), old).expect("write");
        let mut c = load_cart(&dir, &"s1".to_string()).expect("old cart");
        assert_eq!(
            (c.lines[0].display_qty(), c.lines[0].display_unit()),
            (2000, "strip")
        );
        crate::checkout::add_to_cart(&mut c, &product("a", 1_000_000), 1000, false);
        assert_eq!((c.lines.len(), c.lines[0].qty), (1, 30_000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keys_are_unique_after_clear() {
        let mut c = Cart::default();
        c.add_product(&product("a", 1), 1000);
        let k1 = c.lines[0].key.clone();
        c.clear();
        c.add_product(&product("a", 1), 1000);
        assert_ne!(k1, c.lines[0].key);
    }

    #[test]
    fn bump_removes_at_zero() {
        let mut c = Cart::default();
        c.add_product(&product("a", 1), 1000);
        assert!(c.bump(0, 1));
        assert_eq!(c.lines[0].qty, 2000);
        assert!(c.bump(0, -1));
        assert!(!c.bump(0, -1));
        assert!(c.is_empty());
        assert!(!c.bump(5, 1));
    }

    #[test]
    fn unit_change_keeps_display_qty() {
        let mut c = Cart::default();
        c.add_product(&product("a", 1_000_000), 2000);
        c.set_unit(0, "strip");
        assert_eq!(c.lines[0].qty, 20_000);
        assert_eq!(c.lines[0].display_qty(), 2000);
        assert!(c.set_display_qty(0, 1500));
        assert_eq!(c.lines[0].qty, 15_000);
        c.set_unit(0, "tab");
        assert_eq!(c.lines[0].unit, "");
        assert_eq!(c.lines[0].qty, 1500);
        assert!(!c.set_display_qty(0, 0));
    }

    #[test]
    fn to_input_copies_lines() {
        let mut c = Cart::default();
        c.add_product(&product("a", 1), 1000);
        c.lines[0].discount = Discount::Percent(500);
        let i = c.to_input();
        assert_eq!(i.lines.len(), 1);
        assert_eq!(i.lines[0].discount, Discount::Percent(500));
        assert_eq!(i.customer_id, None);
    }

    #[test]
    fn detects_over_limit_discount() {
        let mut c = Cart::default();
        c.add_product(&product("a", 100_000_000), 1000);
        c.lines[0].discount = Discount::Percent(500);
        assert!(!c.discount_over_limit(500));
        assert!(c.discount_over_limit(400));
        c.lines[0].discount = Discount::Amount(6_000_000);
        assert!(c.discount_over_limit(500));
        c.lines[0].discount = Discount::None;
        c.bill_discount = Discount::Amount(5_000_000);
        assert!(!c.discount_over_limit(500));
    }

    #[test]
    fn saves_and_restores_cart() {
        let dir = std::env::temp_dir().join(format!("rasidu-cart-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut c = Cart::default();
        c.add_product(&product("a", 5_000_000), 2000);
        c.lines[0].discount = Discount::Percent(250);
        save_cart(&dir, &"s1".to_string(), &"u1".to_string(), &c);
        assert_eq!(load_cart(&dir, &"s1".to_string()), Some(c.clone()));
        assert_eq!(load_cart(&dir, &"other".to_string()), None);
        // A restored cart makes new keys that do not collide.
        let mut restored = load_cart(&dir, &"s1".to_string()).expect("cart");
        restored.add_product(&product("b", 1), 1000);
        assert_ne!(restored.lines[0].key, restored.lines[1].key);
        std::fs::write(dir.join("cart.json"), "{broken").expect("write");
        assert_eq!(load_cart(&dir, &"s1".to_string()), None);
        save_cart(&dir, &"s1".to_string(), &"u1".to_string(), &Cart::default());
        assert!(!dir.join("cart.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
