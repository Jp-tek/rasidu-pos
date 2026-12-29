//! Tests of the purchase import: values, header, mapping, units, decisions, and the way to the saved stock.
use super::*;
use crate::screens::purchases::tests::{shop as demo_shop, supplier, Shop as Demo};
use crate::screens::purchases::{totals, Entry, HeaderText};

const R: i64 = MICROS_PER_RUPEE;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).expect("date")
}

fn tax12() -> TaxRate {
    TaxRate {
        id: "t12".into(),
        name: "GST 12%".into(),
        rate_bps: 1200,
        is_active: true,
        ..TaxRate::default()
    }
}

fn shop() -> Shop {
    Shop {
        rules: Rules {
            batch_required: true,
            mrp_enforced: true,
        },
        expiry_tracking: true,
        taxes: vec![tax12()],
        today: d(2026, 12, 1),
    }
}

fn tablet(id: &str, name: &str, packs: &[(&str, i64)]) -> Product {
    Product {
        id: id.into(),
        name: name.into(),
        base_unit: "tab".into(),
        conversions: packs
            .iter()
            .map(|(u, n)| UnitConversion {
                unit: u.to_string(),
                base_qty: n * 1000,
            })
            .collect(),
        tax_rate_id: Some("t12".into()),
        mrp: 5 * R,
        price: 5 * R,
        is_active: true,
        ..Product::default()
    }
}

/// A job from CSV text. All the products in `known` match by name.
fn job(csv: &str, known: &[Product]) -> Job {
    let rows = rasidu_store::sheet::read_bytes(csv.as_bytes().to_vec(), None)
        .expect("csv")
        .rows;
    let header = find_header(&rows);
    let headers = headers_of(&rows, header);
    let mut j = Job {
        cols: guess(&headers),
        header,
        rows,
        units: Units {
            qty_per_pack: true,
            rate_per_pack: true,
        },
        ..Job::default()
    };
    for (key, q) in j.queries() {
        let hit = known
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(&q.name))
            .map(|p| PurchaseProductMatch {
                product: p.clone(),
                by_code: false,
            });
        j.found.insert(key, hit);
    }
    j
}

const HEAD: &str = "Item Name,Batch No,Exp,Qty,Free,PTR,Disc%,MRP,GST%\n";

fn one(row: &str) -> Checked {
    let j = job(
        &format!("{HEAD}{row}"),
        &[tablet("p1", "Demodol 500", &[("strip", 10)])],
    );
    j.check(&shop()).remove(0)
}

#[test]
fn numbers() {
    let money = |t| number(t, 6, true);
    for (t, v) in [
        ("27.35", 27_350_000),
        ("₹ 1,23,456.50", 123_456_500_000),
        ("1,234", 1_234_000_000),
        ("Rs. 12/-", 12_000_000),
        ("Rs12.5", 12_500_000),
        ("INR 7", 7_000_000),
        (".5", 500_000),
        ("5.", 5_000_000),
        ("27.349999999999998", 27_350_000),
        ("1.0000004", 1_000_000),
        ("0.9999999", 1_000_000),
        ("-3", -3_000_000),
        ("0012", 12_000_000),
    ] {
        assert_eq!(money(t), Some(v), "{t}");
    }
    // A decimal comma, a wrong group, text, and an Excel error are not numbers.
    for t in [
        "",
        "-",
        ".",
        "12,50",
        "1.234,56",
        "1,2,3",
        "12x",
        "abc",
        "1.2.3",
        "#N/A",
        "1e5",
        "(5)",
        "99999999999999999999",
        "₹",
        "10 20",
        "1,",
        ",5",
        "٣",
    ] {
        assert_eq!(money(t), None, "{t}");
    }
    assert_eq!(number("1.5", 3, false), Some(1500));
    assert_eq!(number("1.2345", 3, false), None);
    assert_eq!(number("1.2000", 3, false), Some(1200));
}

#[test]
fn expiry_formats() {
    let end = d(2027, 11, 30);
    for t in [
        "11/27",
        "11-2027",
        "11/2027",
        "Nov-27",
        "NOV 2027",
        "Nov'27",
        "nov27",
        "NOV2027",
        "November 2027",
        "11.27",
        "30/11/2027",
        "30-11-27",
        "30-Nov-2027",
        "30 NOV 27",
        "2027-11-30",
        "2027-11-30 00:00:00",
        "30/11/2027 00:00:00",
        "2027-11-30T00:00:00",
        "46721",
    ] {
        let e = expiry(t).unwrap_or_else(|| panic!("{t}"));
        assert_eq!((e.date, e.from_first_day), (end, false), "{t}");
    }
    // February, also in a leap year.
    assert_eq!(expiry("2/28").unwrap().date, d(2028, 2, 29));
    assert_eq!(expiry("02-2027").unwrap().date, d(2027, 2, 28));
    assert_eq!(expiry("12/27").unwrap().date, d(2027, 12, 31));
    // Excel keeps a typed "Nov-27" as 1 Nov 2027: serial 46692.
    for t in ["2027-11-01", "46692"] {
        let e = expiry(t).unwrap();
        assert_eq!((e.date, e.from_first_day), (end, true), "{t}");
    }
    // A text date with a day stays as it is.
    assert_eq!(expiry("01/11/2027").unwrap().date, d(2027, 11, 1));
    assert_eq!(expiry("03/11/2027").unwrap().date, d(2027, 11, 3));
    for t in [
        "13/27",
        "00/27",
        "11/27/2027",
        "31/02/2027",
        "soon",
        "1127",
        "2027",
        "11",
        "11/2",
        "11/1927",
        "99999",
        "Xyz-27",
        "1/2/3/4",
        "é/27",
        "12345678901",
        "2027-13-01",
        "11//",
    ] {
        assert_eq!(expiry(t), None, "{t}");
    }
}

#[test]
fn pack_texts() {
    for (t, n) in [
        ("10'S", 10),
        ("10 S", 10),
        ("1x15", 15),
        ("1*10 TAB", 10),
        ("15", 15),
        ("10 Tabs", 10),
        ("1's", 1),
    ] {
        assert_eq!(pack_size(t), Some(n * 1000), "{t}");
    }
    for t in ["", "100ML", "10x10", "strip", "5GM", "0", "10+2"] {
        assert_eq!(pack_size(t), None, "{t}");
    }
}

#[test]
fn header_row_below_title_rows() {
    let j = job(
        "DEMO AGENCIES,,,\nInvoice No: D-77,,Date: 01/12/2026,\n,,,\nSr,Item Name,Batch No,Exp,Qty,PTR,MRP\n1,Demodol 500,B1,11/27,1,20,50",
        &[],
    );
    assert_eq!(j.rows[j.header].no, 4);
    assert_eq!(j.items().len(), 1);
    assert_eq!(
        j.cols,
        vec![
            None,
            Some(Name),
            Some(Batch),
            Some(Expiry),
            Some(Qty),
            Some(Rate),
            Some(Mrp)
        ]
    );
    // No known names: the first row with 3 cells.
    let rows = |t: &str| {
        rasidu_store::sheet::read_bytes(t.as_bytes().to_vec(), None)
            .unwrap()
            .rows
    };
    assert_eq!(find_header(&rows("title\naa,bb,cc\n1,2,3")), 1);
    assert_eq!(find_header(&rows("title")), 0);
    // Only the header: no items.
    let only = rows("Item Name,Qty,Rate");
    assert_eq!(headers_of(&only, 0).len(), 3);
    assert!(Job {
        rows: only,
        ..Job::default()
    }
    .check(&shop())
    .is_empty());
    // A row that is wider than the header gives more columns.
    assert_eq!(headers_of(&rows("a,b\n1,2,3,4"), 0).len(), 4);
}

#[test]
fn guess_uses_the_best_header_one_time() {
    let g = |h: &[&str]| guess(&h.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(
        g(&[
            "Product Code",
            "Product Name",
            "Pack",
            "HSN Code",
            "Qty.",
            "Sch Qty",
            "Purchase Rate",
            "S.Rate",
            "M.R.P.",
            "Disc %",
            "GST%",
            "Amount"
        ]),
        vec![
            Some(Code),
            Some(Name),
            Some(Pack),
            Some(Hsn),
            Some(Qty),
            Some(Free),
            Some(Rate),
            Some(Price),
            Some(Mrp),
            Some(Disc),
            Some(Gst),
            Some(Amount)
        ]
    );
    // An amount column is not a percent column.
    assert_eq!(g(&["Disc Amt", "GST Amt", "CGST%"]), vec![None, None, None]);
    assert_eq!(g(&["PTR", "Rate"]), vec![Some(Rate), None]);
}

#[test]
fn saved_mapping_follows_the_header_text() {
    let h = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let headers = h(&["Item", "Net", "Qty", "Rate", ""]);
    let units = Units {
        qty_per_pack: true,
        rate_per_pack: false,
    };
    let map = to_map(
        &headers,
        &[Some(Name), Some(Rate), Some(Qty), None, None],
        units,
    );
    assert_eq!(map.columns.len(), 4);
    assert!(map.qty_per_pack && !map.rate_per_pack);
    // A different column order, a new column, and different letters.
    let (cols, used) = apply_map(&h(&["RATE", "qty", "ITEM", "MRP", "Net"]), &map);
    assert!(used);
    assert_eq!(
        cols,
        vec![None, Some(Qty), Some(Name), Some(Mrp), Some(Rate)]
    );
    // A file with no saved column gets the guess.
    let (cols, used) = apply_map(&h(&["Description", "Quantity"]), &map);
    assert!(!used);
    assert_eq!(cols, vec![Some(Name), Some(Qty)]);
    // Unknown field keys of a newer version are not used.
    let odd = PurchaseImportMap {
        columns: vec![("Item".into(), "colour".into())],
        ..PurchaseImportMap::default()
    };
    assert_eq!(apply_map(&h(&["Item"]), &odd).0, vec![None]);
    for f in FIELDS {
        assert_eq!(Field::parse(f.key()), Some(f));
    }
}

#[test]
fn mapping_needs_product_quantity_and_rate() {
    assert!(check_columns(&[Some(Name), Some(Qty), Some(Rate), None]).is_ok());
    assert!(check_columns(&[Some(Code), Some(Qty), Some(Rate)]).is_ok());
    assert!(check_columns(&[Some(Qty), Some(Rate)])
        .unwrap_err()
        .contains("name"));
    assert!(check_columns(&[Some(Name), Some(Rate)])
        .unwrap_err()
        .contains("Quantity"));
    assert!(check_columns(&[Some(Name), Some(Qty)])
        .unwrap_err()
        .contains("Rate"));
    assert!(
        check_columns(&[Some(Name), Some(Qty), Some(Qty), Some(Rate)])
            .unwrap_err()
            .contains("Two columns")
    );
}

#[test]
fn packs_change_to_base_units() {
    let c = one("demodol 500,B1,11/27,10,1,27.35,5,55.50,12");
    assert_eq!(c.state, State::Ready, "{:?}", c.notes);
    assert_eq!((c.qty, c.free, c.pack), (100_000, 10_000, 10_000));
    assert_eq!((c.rate, c.mrp, c.disc), (2_735_000, 5_550_000, 500));
    assert_eq!(c.expiry, "2027-11-30");
    // 273.50 - 5% = 259.825, + 12% = 291.004
    assert_eq!(c.total, 291_004_000);

    // The four settings of quantity and rate.
    let p = tablet("p1", "Demodol 500", &[("strip", 10)]);
    let mut j = job(&format!("{HEAD}Demodol 500,B1,11/27,20,,4,,5,"), &[p]);
    for (qty_per_pack, rate_per_pack, qty, rate) in [
        (true, true, 200_000, 400_000),
        (true, false, 200_000, 4 * R),
        (false, true, 20_000, 400_000),
        (false, false, 20_000, 4 * R),
    ] {
        j.units = Units {
            qty_per_pack,
            rate_per_pack,
        };
        let c = &j.check(&shop())[0];
        assert_eq!((c.qty, c.rate), (qty, rate));
    }
}

#[test]
fn a_rate_that_does_not_divide_keeps_the_bill_total() {
    let mut p = tablet("p1", "Demodol 500", &[("strip", 14)]);
    p.tax_rate_id = None;
    let j = job(&format!("{HEAD}Demodol 500,B1,11/27,700,,100,,145,"), &[p]);
    let c = j.check(&shop());
    assert_eq!(c[0].qty, 9_800_000);
    assert_eq!(c[0].rate, 7_142_857);
    // 700 packs x 100.00 = 70,000.00. The difference is less than one paisa.
    assert!((c[0].total - 70_000 * R).abs() < 10_000, "{}", c[0].total);
    // The text of the form keeps the same value.
    let lines = to_lines(&c, &[]).unwrap();
    assert_eq!(lines[0].rate, "7.142857");
    assert_eq!(totals(&lines).total, c[0].total);
}

#[test]
fn the_pack_must_be_clear() {
    let check = |pack: &str, packs: &[(&str, i64)]| {
        job(
            &format!("Item Name,Pack,Batch,Qty,Rate\nDemodol 500,{pack},B1,2,30"),
            &[tablet("p1", "Demodol 500", packs)],
        )
        .check(&shop())
        .remove(0)
    };
    let both = [("strip", 10), ("box", 100)];
    assert_eq!(check("", &both).state, State::Decide);
    // The file says which pack it is.
    let c = check("10'S", &both);
    assert!(!c.state.blocks());
    assert_eq!(c.qty, 20_000);
    // The file and Rasidu are different.
    assert_eq!(check("15'S", &both[..1]).state, State::Decide);
    assert_eq!(check("15'S", &[]).state, State::Decide);
    // No pack at all: one pack is one unit, with a warning.
    let c = check("", &[]);
    assert_eq!((c.state, c.qty), (State::Warning, 2000));
    // The user sets the pack.
    let mut j = job(
        "Item Name,Pack,Batch,Qty,Rate\nDemodol 500,15'S,B1,2,30",
        &[tablet("p1", "Demodol 500", &both)],
    );
    j.packs.insert("p1".into(), 15_000);
    let c = &j.check(&shop())[0];
    assert!(!c.state.blocks());
    assert_eq!((c.qty, c.rate), (30_000, 2 * R));
}

#[test]
fn bad_cells_are_errors() {
    for (row, text) in [
        ("Demodol 500,,11/27,1,,20,,50,", "batch"),
        ("Demodol 500,B1,31/31,1,,20,,50,", "expiry"),
        ("Demodol 500,B1,11/27,ten,,20,,50,", "quantity"),
        ("Demodol 500,B1,11/27,,,20,,50,", "quantity is missing"),
        ("Demodol 500,B1,11/27,0,,20,,50,", "quantity is 0"),
        ("Demodol 500,B1,11/27,-2,,20,,50,", "below 0"),
        ("Demodol 500,B1,11/27,0,5,20,,50,", "only free"),
        ("Demodol 500,B1,11/27,,5,20,,50,", "only free"),
        ("Demodol 500,B1,11/27,1,x,20,,50,", "free quantity"),
        ("Demodol 500,B1,11/27,1.2345,,20,,50,", "quantity"),
        ("Demodol 500,B1,11/27,1,,,,50,", "rate is missing"),
        ("Demodol 500,B1,11/27,1,,-20,,50,", "Rate"),
        ("Demodol 500,B1,11/27,1,,\"20,50\",,50,", "Rate"),
        ("Demodol 500,B1,11/27,1,,20,120,50,", "Discount"),
        ("Demodol 500,B1,11/27,1,,20,,#REF!,", "MRP"),
    ] {
        let c = one(row);
        assert_eq!(c.state, State::Error, "{row}: {:?}", c.notes);
        assert!(c.notes[0].contains(text), "{row}: {:?}", c.notes);
        assert!(to_lines(&[c], &[]).is_err());
    }
}

#[test]
fn warnings_do_not_block() {
    for (row, text) in [
        ("Demodol 500,B1,11/25,1,,20,,50,", "expired"),
        ("Demodol 500,B1,,1,,20,,50,", "no expiry"),
        (
            "Demodol 500,B1,11/27,1,,20,,50,18",
            "GST in the file is 18%",
        ),
        ("Demodol 500,B1,11/27,1,,60,,50,", "above the MRP"),
        ("Demodol 500,B1,11/27,1,,20,,500,", "very different"),
        ("Demodol 500,B1,11/27,1,,0,,50,", "rate is 0"),
        ("Demodol 500,B1,11/27,1,,20,0.05,50,", "discount is only"),
        ("Demodol 500,B1,11/27,1,,20,,40,", "selling price"),
    ] {
        let c = one(row);
        assert_eq!(c.state, State::Warning, "{row}: {:?}", c.notes);
        assert!(c.notes.join(" ").contains(text), "{row}: {:?}", c.notes);
    }
    // GST 12 and the Excel percent 0.12 are the same.
    assert_eq!(
        one("Demodol 500,B1,11/27,1,,20,,50,0.12").state,
        State::Ready
    );
}

#[test]
fn free_units_in_the_quantity_cell() {
    let c = one("Demodol 500,B1,11/27,10+1,,20,,50,");
    assert_eq!((c.qty, c.free), (100_000, 10_000));
    let c = one("Demodol 500,B1,11/27,10,10+1,20,,50,");
    assert_eq!((c.qty, c.free), (100_000, 10_000));
    // The same free quantity two times counts one time. Different values are an error.
    let c = one("Demodol 500,B1,11/27,10+1,1,20,,50,");
    assert_eq!((c.qty, c.free), (100_000, 10_000));
    assert_eq!(
        one("Demodol 500,B1,11/27,10+1,2,20,,50,").state,
        State::Error
    );
}

#[test]
fn an_unknown_product_needs_a_decision() {
    let csv = format!("{HEAD}Newcin,B1,11/27,1,,20,,50,\nNEWCIN,B2,12/27,2,,20,,50,\nDemodol 500,B3,11/27,1,,20,,50,");
    let known = tablet("p1", "Demodol 500", &[("strip", 10)]);
    let mut j = job(&csv, std::slice::from_ref(&known));
    let rows = j.check(&shop());
    assert_eq!(
        rows.iter().map(|c| c.state).collect::<Vec<_>>(),
        vec![State::Decide, State::Decide, State::Ready]
    );
    let n = counts(&rows);
    assert_eq!((n.decide, n.used), (2, 1));
    assert!(blocker(&n).unwrap().contains("2 rows need a decision"));
    assert!(to_lines(&rows, &[]).is_err());

    // Link: both rows of the item get the product.
    j.choices
        .insert(rows[0].key.clone(), Choice::Link(known.clone()));
    let linked = j.check(&shop());
    assert!(linked
        .iter()
        .all(|c| c.product.as_ref().map(|p| p.id.as_str()) == Some("p1")));
    assert_eq!(to_lines(&linked, &[tax12()]).unwrap().len(), 3);

    // Create: the temporary product.
    let new = tablet("new:1", "Newcin", &[("strip", 15)]);
    j.choices.insert(rows[0].key.clone(), Choice::Create(new));
    let made = j.check(&shop());
    assert_eq!((made[0].qty, made[1].qty), (15_000, 30_000));
    // The old price of the new product does not count: the price follows the MRP of the row.
    assert_eq!(made[0].state, State::Ready, "{:?}", made[0].notes);
    assert_eq!(made[0].price, 3_333_333);
    let entry = Entry {
        lines: to_lines(&made, &[tax12()]).unwrap(),
        ..Entry::default()
    };
    // One product for the two rows. The first line gives the MRP for one tablet: 50 / 15.
    let new = entry.new_products();
    assert_eq!(new.len(), 1);
    assert_eq!(new[0].mrp, 3_333_333);

    // Skip one row: the other row still needs the decision.
    j.choices.clear();
    j.skipped.insert(2, true);
    let rows = j.check(&shop());
    assert_eq!(rows[0].state, State::Skipped);
    assert!(blocker(&counts(&rows)).is_some());
    j.skipped.insert(3, true);
    let rows = j.check(&shop());
    assert_eq!(blocker(&counts(&rows)), None);
    assert_eq!(to_lines(&rows, &[]).unwrap().len(), 1);
    j.skipped.insert(4, true);
    assert!(blocker(&counts(&j.check(&shop()))).is_some());
}

#[test]
fn a_code_with_a_different_name_needs_a_decision() {
    let p = tablet("p1", "Demodol 500", &[("strip", 10)]);
    let mut j = job(
        "Code,Item Name,Batch,Qty,Rate\n101,Othercin Syrup,B1,1,20\n101,DEMODOL-500 TAB,B1,1,20\n8.90123E+12,Demodol 500,B2,1,20",
        std::slice::from_ref(&p),
    );
    for (k, f) in j.found.iter_mut() {
        if k.0 == "101" {
            *f = Some(PurchaseProductMatch {
                product: p.clone(),
                by_code: true,
            });
        }
    }
    let rows = j.check(&shop());
    assert_eq!(rows[0].state, State::Decide);
    assert_eq!(
        rows[0].suggestion.as_ref().map(|p| p.id.as_str()),
        Some("p1")
    );
    assert!(rows[0].product.is_none());
    assert!(rows[1].product.is_some());
    // The code that Excel destroyed is not used.
    assert_eq!(rows[2].key.0, "");
    assert!(rows[2].product.is_some() && rows[2].notes.join(" ").contains("Excel"));
}

#[test]
fn rows_without_an_item_and_duplicates() {
    let line = "Demodol 500,B1,11/27,1,,20,,50,";
    let j = job(
        &format!("{HEAD}{line}\n{line}\nItem Name,Batch No,Exp,Qty,Free,PTR,Disc%,MRP,GST%\n,B9,11/27,3,,20,,50,\n,,,,,,,,\nTotal,,,5,,100,,,\nGrand Total,,,,,,,,560\nThank you,,,,,,,,\n,,,7,,,,,"),
        &[tablet("p1", "Demodol 500", &[("strip", 10)])],
    );
    let rows = j.check(&shop());
    let states: Vec<_> = rows.iter().map(|c| (c.no, c.state)).collect();
    assert_eq!(
        states,
        vec![
            (2, State::Ready),
            (3, State::Warning),
            (4, State::Skipped),
            // A row with a batch but no product is not dropped: the user selects the product.
            (5, State::Decide),
            (7, State::Skipped),
            (8, State::Skipped),
            (9, State::Skipped),
            (10, State::Skipped),
        ]
    );
    assert!(rows[1].notes[0].contains("row 2"));
    // The user can use a row that Rasidu left out.
    let mut j = j;
    j.skipped.insert(7, false);
    assert_ne!(j.check(&shop())[4].state, State::Skipped);
}

#[test]
fn corrected_cells_replace_the_file() {
    let mut j = job(
        &format!("{HEAD}Demodol 500,,bad,x,,20,,50,"),
        &[tablet("p1", "Demodol 500", &[("strip", 10)])],
    );
    assert_eq!(j.check(&shop())[0].notes.len(), 3);
    j.edits.insert(
        2,
        BTreeMap::from([
            (Batch, "B7".to_string()),
            (Expiry, "11/27".to_string()),
            (Qty, "3".to_string()),
        ]),
    );
    let c = &j.check(&shop())[0];
    assert_eq!((c.state, c.qty), (State::Ready, 30_000));
    assert_eq!(c.batch, "B7");
}

#[test]
fn totals_and_amounts() {
    let p = tablet("p1", "Demodol 500", &[("strip", 10)]);
    let check = |amount: &str| {
        job(
            &format!("Item Name,Batch,Exp,Qty,Rate,Amount\nDemodol 500,B1,11/27,10,20,{amount}"),
            std::slice::from_ref(&p),
        )
        .check(&shop())
    };
    // Without tax 200, with tax 224.
    for a in ["200", "224.00", "200.40", ""] {
        assert_eq!(check(a)[0].state, State::Ready, "{a}");
    }
    let rows = check("2000");
    assert!(rows[0].notes[0].contains("amount in the file"));
    let n = counts(&rows);
    assert_eq!(n.total, 224 * R);
    assert_eq!(total_note(&n, 0), "");
    assert_eq!(total_note(&n, 224 * R + R / 2), "");
    assert!(total_note(&n, 230 * R).contains("difference"));
}

/// The way of the user: file, decisions, form, save. Checks the stock and the money in the database.
fn save_through_the_form(s: &Demo, j: &Job, invoice: &str) -> ApiResult<PurchaseSummary> {
    let taxes = s.b.tax_rates().unwrap();
    let rules = Rules {
        batch_required: true,
        mrp_enforced: true,
    };
    let shop = Shop {
        rules,
        expiry_tracking: true,
        taxes: taxes.clone(),
        today: d(2026, 12, 1),
    };
    let rows = j.check(&shop);
    let n = counts(&rows);
    let lines = to_lines(&rows, &taxes).map_err(ApiError::Validation)?;
    assert_eq!(totals(&lines).total, n.total);
    let sup =
        s.b.search_suppliers("Demo Agencies", 1)
            .unwrap()
            .pop()
            .unwrap_or_else(|| supplier(s, "Demo Agencies"));
    let entry = Entry {
        import: true,
        supplier: Some((sup.id, sup.name)),
        lines,
        taxes,
        rules,
        ..Entry::default()
    };
    let h = HeaderText {
        invoice_no: invoice.into(),
        invoice_date: "2026-12-01".into(),
        entered_total: fmt_exact(n.total),
        update_prices: true,
        ..HeaderText::default()
    };
    let input = entry
        .to_input(&h)
        .map_err(|p| ApiError::Validation(format!("{p:?}")))?;
    s.b.import_purchase(&s.ctx, input, entry.new_products())
}

fn find_all(s: &Demo, j: &mut Job) {
    let (keys, list): (Vec<_>, Vec<_>) = j.queries().into_iter().unzip();
    let found = s.b.match_purchase_products(&s.ctx, &list).unwrap();
    j.found = keys.into_iter().zip(found).collect();
}

#[test]
fn the_file_gives_the_correct_stock_and_money() {
    let s = demo_shop(BusinessProfile::Pharmacy);
    let taxes = s.b.tax_rates().unwrap();
    let gst18 = taxes.iter().find(|t| t.rate_bps == 1800).expect("GST 18%");
    let known =
        s.b.save_product(
            &s.ctx,
            Product {
                id: String::new(),
                tax_rate_id: Some(gst18.id.clone()),
                ..tablet("", "Demodol 500", &[("strip", 14)])
            },
        )
        .unwrap();
    let mut j = job(
        &format!("DEMO AGENCIES\n{HEAD}Demodol 500,B1,11/27,10+1,,\"₹1,027.35\",2.5,\"1,400.00\",18\nNewcin,N1,Feb-28,5,,33.33,,50,18\nTotal,,,15,,,,,"),
        &[],
    );
    find_all(&s, &mut j);
    let rows = j.check(&shop());
    assert_eq!(rows[1].state, State::Decide);
    // Nothing can be saved while a row has no decision.
    assert!(save_through_the_form(&s, &j, "D-1").is_err());

    let mut new = tablet("new:1", "Newcin", &[("strip", 15)]);
    new.tax_rate_id = Some(gst18.id.clone());
    j.choices.insert(rows[1].key.clone(), Choice::Create(new));
    // The new product has the MRP of the known product at first. The file gives the correct one.
    let saved = save_through_the_form(&s, &j, "D-1").unwrap();
    let after = s.b.product(&s.ctx, &known.id).unwrap();
    assert_eq!(after.stock, 11 * 14 * 1000);
    assert_eq!(after.mrp, 100 * R);
    let made =
        s.b.match_purchase_products(
            &s.ctx,
            &[PurchaseProductQuery {
                name: "Newcin".into(),
                ..PurchaseProductQuery::default()
            }],
        )
        .unwrap()[0]
            .clone()
            .unwrap()
            .product;
    assert_eq!(made.stock, 75_000);
    assert_eq!(made.mrp, 3_333_333);
    let lots = s.b.lots(&s.ctx, &made.id).unwrap();
    assert_eq!(lots[0].expiry, "2028-02-29");
    // 10 x 1027.35 - 2.5% = 10016.6625; 5 x 33.33 = 166.65; + 18% = 12016.30875.
    assert!(
        (saved.total - 12_016_308_750).abs() < 10_000,
        "{}",
        saved.total
    );
    assert!(s.b.integrity_check().unwrap().is_empty());

    // The same bill again: nothing changes.
    find_all(&s, &mut j);
    j.choices.clear();
    let e = save_through_the_form(&s, &j, "d-1").unwrap_err();
    assert!(matches!(e, ApiError::Conflict(_)), "{e:?}");
    assert_eq!(s.b.product(&s.ctx, &known.id).unwrap().stock, 154_000);
}

#[test]
fn two_thousand_rows() {
    let s = demo_shop(BusinessProfile::Pharmacy);
    for i in 0..50 {
        s.b.save_product(
            &s.ctx,
            Product {
                id: String::new(),
                tax_rate_id: None,
                ..tablet("", &format!("Demo item {i}"), &[("strip", 10)])
            },
        )
        .unwrap();
    }
    let mut csv = HEAD.to_string();
    for i in 0..2000 {
        csv.push_str(&format!("Demo item {},B{i},11/27,2,,20,,50,\n", i % 50));
    }
    let mut j = job(&csv, &[]);
    let start = std::time::Instant::now();
    find_all(&s, &mut j);
    let saved = save_through_the_form(&s, &j, "D-2000").unwrap();
    println!("2000 rows: {:?}", start.elapsed());
    assert_eq!(saved.line_count, 2000);
    assert_eq!(saved.total, 2000 * 40 * R);
    assert!(s.b.integrity_check().unwrap().is_empty());
}

#[test]
fn exact_money_text() {
    for (v, t) in [
        (2_735_000, "2.735"),
        (7_142_857, "7.142857"),
        (1_234_567_890_000, "12,34,567.89"),
        (5 * R, "5.00"),
        (500_000, "0.50"),
        (1, "0.000001"),
        (0, "0.00"),
        (1_999_999, "1.999999"),
    ] {
        assert_eq!(fmt_exact(v), t);
        assert_eq!(crate::money::parse_money(t), Some(v));
    }
}
