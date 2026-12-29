//! Tests of the server against a real database file: protocol, each tool, the off switch, the privacy
//! rules, "drafts only", and the behaviour of the real program on pipes.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use rasidu_api::*;
use rasidu_mcp::access::{self, Access};
use rasidu_mcp::protocol::Server;
use rasidu_mcp::{call_log, db_path, tools};
use rasidu_store::SqliteBackend;
use serde_json::{json, Value};

const R: i64 = MICROS_PER_RUPEE;
const U: i64 = MILLI_PER_UNIT;

/// Texts that no result can have. All of them are invented.
const SECRETS: &[&str] = &[
    "Zebulon",
    "Quixote",
    "9123456780",
    "91234",
    "Hidden Lane",
    "36ZZZZZ1234Z1Z5",
    "zebulon@upi",
    "Xanthippe",
    "REG-778899",
    "Privatenote",
    "9988776655",
    "argon2",
    "Drugsupplierphone",
];

struct Shop {
    dir: tempfile::TempDir,
    b: SqliteBackend,
    ctx: Ctx,
    supplier: Supplier,
    product: Product,
    bill: Sale,
    customer: Id,
}

fn tablet(b: &SqliteBackend, ctx: &Ctx) -> Product {
    b.save_product(
        ctx,
        Product {
            name: "Testamol 500".into(),
            sku: "TST500".into(),
            base_unit: "tablet".into(),
            conversions: vec![UnitConversion {
                unit: "strip".into(),
                base_qty: 10 * U,
            }],
            mrp: 3 * R,
            price: 5 * R / 2,
            reorder_level: 500 * U,
            schedule: "H1".into(),
            is_active: true,
            ..Default::default()
        },
    )
    .unwrap()
}

/// A shop with one customer. The customer data is in each place that can have it.
fn shop() -> Shop {
    let dir = tempfile::tempdir().unwrap();
    let b = SqliteBackend::open(&db_path(dir.path())).unwrap();
    let session = b
        .onboard(OnboardingInput {
            org_name: "Test Pharmacy".into(),
            profile: BusinessProfile::Pharmacy,
            store: Store {
                name: "Main".into(),
                state_code: "36".into(),
                is_active: true,
                ..Default::default()
            },
            owner_name: "Owner".into(),
            owner_username: "owner".into(),
            owner_password: "secret1".into(),
            owner_pin: "1234".into(),
            load_demo_data: true,
        })
        .unwrap();
    let store = b.stores().unwrap().remove(0);
    let ctx = Ctx {
        user_id: session.user.id,
        register_id: b
            .registers(&store.id)
            .unwrap()
            .first()
            .map(|r| r.id.clone()),
        store_id: store.id,
    };
    let product = tablet(&b, &ctx);
    let supplier = b
        .save_supplier(
            &ctx,
            Supplier {
                name: "Test Agency".into(),
                phone: "9988776655".into(),
                state_code: "36".into(),
                ..Default::default()
            },
        )
        .unwrap();
    let soon = (chrono::Utc::now() + chrono::Duration::days(30))
        .format("%Y-%m-%d")
        .to_string();
    b.save_purchase(
        &ctx,
        PurchaseInput {
            supplier_id: Some(supplier.id.clone()),
            invoice_no: "INV-1".into(),
            invoice_date: "2026-01-01".into(),
            lines: vec![PurchaseLineInput {
                product_id: product.id.clone(),
                batch_no: "B7".into(),
                expiry: soon,
                qty: 200 * U,
                rate: 3 * R / 2,
                mrp: 3 * R,
                price: 5 * R / 2,
                ..Default::default()
            }],
            ..Default::default()
        },
    )
    .unwrap();
    b.open_shift(&ctx, 1000 * R).unwrap();
    let customer = b
        .save_customer(
            &ctx,
            Customer {
                name: "Zebulon Quixote".into(),
                phone: "9123456780".into(),
                gstin: "36ZZZZZ1234Z1Z5".into(),
                state_code: "36".into(),
                address: "7 Hidden Lane".into(),
                credit_limit: 10_000 * R,
                ..Default::default()
            },
        )
        .unwrap();
    let cart = |qty: i64| CartInput {
        lines: vec![CartLineInput {
            key: "a".into(),
            product_id: product.id.clone(),
            qty: qty * U,
            ..Default::default()
        }],
        customer_id: Some(customer.id.clone()),
        buyer_gstin: "36ZZZZZ1234Z1Z5".into(),
        prescription: Some(Prescription {
            patient_name: "Zebulon Quixote".into(),
            doctor_name: "Xanthippe".into(),
            doctor_reg_no: "REG-778899".into(),
        }),
        ..Default::default()
    };
    let pay = |mode, rupees: i64, reference: &str| PaymentInput {
        mode,
        amount: rupees * R,
        reference: reference.into(),
    };
    let bill = b
        .complete_sale(
            &ctx,
            &cart(40),
            vec![
                pay(PaymentMode::Upi, 60, "zebulon@upi 9123456780"),
                pay(PaymentMode::Khata, 40, "Zebulon"),
            ],
            "k1",
        )
        .unwrap();
    let second = b
        .complete_sale(
            &ctx,
            &cart(10),
            vec![pay(PaymentMode::Cash, 25, "Zebulon")],
            "k2",
        )
        .unwrap();
    b.collect_khata(
        &ctx,
        &customer.id,
        pay(PaymentMode::Cash, 10, "Zebulon 9123456780"),
        "Privatenote",
    )
    .unwrap();
    b.return_sale(
        &ctx,
        ReturnInput {
            sale_id: bill.id.clone(),
            lines: vec![ReturnLineInput {
                sale_line_key: bill.preview.lines[0].key.clone(),
                qty: 4 * U,
                to_damage: false,
            }],
            refund_mode: PaymentMode::Khata,
            reason: "Zebulon Quixote changed his mind".into(),
        },
    )
    .unwrap();
    b.void_sale(&ctx, &second.id, "Zebulon Quixote cancelled")
        .unwrap();
    b.cash_movement(&ctx, 5 * R, false, "Taxi for Zebulon Quixote")
        .unwrap();
    let lot = b.lots(&ctx, &product.id).unwrap().remove(0);
    b.adjust_stock(&ctx, &lot.id, -U, "Given to Zebulon Quixote")
        .unwrap();
    b.hold_sale(&ctx, "Zebulon Quixote", &cart(1)).unwrap();
    b.save_purchase_order(
        &ctx,
        PurchaseOrderInput {
            supplier_id: supplier.id.clone(),
            note: "For Zebulon Quixote 9123456780".into(),
            lines: vec![PurchaseOrderLineInput {
                product_id: product.id.clone(),
                qty: U,
                rate: R,
            }],
            ..Default::default()
        },
    )
    .unwrap();
    turn_on(dir.path(), &ctx);
    Shop {
        dir,
        b,
        ctx,
        supplier,
        product,
        bill,
        customer: customer.id,
    }
}

fn turn_on(dir: &Path, ctx: &Ctx) {
    access::save(
        dir,
        &Access {
            enabled: true,
            user_id: ctx.user_id.clone(),
            store_id: ctx.store_id.clone(),
        },
    )
    .unwrap();
}

impl Shop {
    fn server(&self) -> Server {
        Server::new(self.dir.path().to_path_buf(), "claude", false)
    }
    /// Calls a tool. Gives (result text, is error).
    fn raw(&self, tool: &str, args: Value) -> (String, bool) {
        let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}});
        let r = self
            .server()
            .handle_line(msg.to_string().as_bytes())
            .unwrap();
        let text = r["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{r}"))
            .to_string();
        (text, r["result"]["isError"].as_bool().unwrap())
    }
    fn ok(&self, tool: &str, args: Value) -> Value {
        let (text, is_error) = self.raw(tool, args);
        assert!(!is_error, "{tool}: {text}");
        serde_json::from_str(&text).unwrap()
    }
    fn err(&self, tool: &str, args: Value) -> String {
        let (text, is_error) = self.raw(tool, args);
        assert!(is_error, "{tool}: {text}");
        text
    }
    fn sql<T: rusqlite::types::FromSql>(&self, q: &str) -> T {
        let c = rusqlite::Connection::open(db_path(self.dir.path())).unwrap();
        c.query_row(q, [], |r| r.get(0)).unwrap()
    }
}

fn send(s: &mut Server, m: Value) -> Value {
    s.handle_line(m.to_string().as_bytes()).unwrap()
}

// ---------- Protocol ----------

#[test]
fn handshake_versions() {
    let d = tempfile::tempdir().unwrap();
    let mut s = Server::new(d.path().into(), "", false);
    let mut init = |v: Value| {
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "id": "a", "method": "initialize", "params": {"protocolVersion": v, "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}}),
        )
    };
    for v in ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"] {
        let r = init(json!(v));
        assert_eq!(r["result"]["protocolVersion"], v);
        assert_eq!(r["id"], "a");
        assert!(r["result"]["capabilities"]["tools"].is_object());
        assert_eq!(r["result"]["serverInfo"]["name"], "rasidu");
        assert!(r["result"].get("resultType").is_none());
    }
    for v in [
        json!("1999-01-01"),
        json!("2030-01-01"),
        json!(5),
        Value::Null,
    ] {
        assert_eq!(init(v)["result"]["protocolVersion"], "2025-11-25");
    }
}

#[test]
fn stateless_version() {
    let s = shop();
    let mut srv = Server::new(s.dir.path().into(), "", false);
    let meta = |v: &str| json!({"io.modelcontextprotocol/protocolVersion": v, "io.modelcontextprotocol/clientInfo": {"name": "Next<App>", "version": "1"}, "io.modelcontextprotocol/clientCapabilities": {}});
    let r = send(
        &mut srv,
        json!({"jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {"_meta": meta("2026-07-28")}}),
    );
    assert!(r["result"]["supportedVersions"]
        .as_array()
        .unwrap()
        .contains(&json!("2026-07-28")));
    assert_eq!(r["result"]["resultType"], "complete");
    assert_eq!(
        r["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "rasidu"
    );
    let r = send(
        &mut srv,
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {"_meta": meta("2026-07-28")}}),
    );
    assert!(r["result"]["ttlMs"].is_number() && r["result"]["cacheScope"].is_string());
    let r = send(
        &mut srv,
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "sales_summary", "_meta": meta("2026-07-28")}}),
    );
    assert_eq!(
        (&r["result"]["isError"], &r["result"]["resultType"]),
        (&json!(false), &json!("complete"))
    );
    assert_eq!(call_log::last(s.dir.path(), 1)[0].app, "NextApp");
    let r = send(
        &mut srv,
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list", "params": {"_meta": meta("2099-01-01")}}),
    );
    assert_eq!(r["error"]["code"], -32022);
    assert!(r["error"]["data"]["supported"]
        .as_array()
        .unwrap()
        .contains(&json!("2026-07-28")));
    let r = send(
        &mut srv,
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/list", "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}}}),
    );
    assert_eq!(r["error"]["code"], -32602);
}

#[test]
fn tool_list_has_annotations() {
    let d = tempfile::tempdir().unwrap();
    let mut s = Server::new(d.path().into(), "", false);
    let r = send(
        &mut s,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
    );
    let list = r["result"]["tools"].as_array().unwrap();
    assert_eq!(list.len(), tools::Tool::ALL.len());
    for t in list {
        let write = t["name"] == "create_draft_purchase_order";
        assert_eq!(t["annotations"]["readOnlyHint"], !write, "{t}");
        assert_eq!(t["annotations"]["destructiveHint"], false);
        assert_eq!(t["inputSchema"]["type"], "object");
        assert_eq!(t["inputSchema"]["additionalProperties"], false);
        assert!(!t["description"].as_str().unwrap().is_empty());
    }
}

#[test]
fn bad_messages_get_an_error_and_the_server_continues() {
    let d = tempfile::tempdir().unwrap();
    let mut s = Server::new(d.path().into(), "", false);
    let cases: &[(&[u8], i64)] = &[
        (b"{", -32700),
        (b"not json", -32700),
        (b"\xff\xfe\x00", -32700),
        (b"[]", -32600),
        (b"5", -32600),
        (b"null", -32600),
        (b"\"x\"", -32600),
        (b"{}", -32600),
        (b"{\"id\":1}", -32600),
        (b"{\"id\":1,\"method\":5}", -32600),
        (b"{\"id\":1,\"method\":\"ping\"}", -32600),
        (b"{\"jsonrpc\":\"1.0\",\"id\":1,\"method\":\"ping\"}", -32600),
        (b"{\"jsonrpc\":\"2.0\",\"id\":null,\"method\":\"ping\"}", -32600),
        (b"{\"jsonrpc\":\"2.0\",\"id\":{},\"method\":\"ping\"}", -32600),
        (b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"params\":[]}", -32602),
        (b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"resources/list\"}", -32601),
        (b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\"}", -32602),
        (b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"drop_table\"}}", -32602),
        (b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"low_stock\",\"arguments\":[]}}", -32602),
    ];
    for (line, code) in cases {
        let r = s
            .handle_line(line)
            .unwrap_or_else(|| panic!("{}", String::from_utf8_lossy(line)));
        assert_eq!(
            r["error"]["code"],
            *code,
            "{} -> {r}",
            String::from_utf8_lossy(line)
        );
        assert_eq!(r["jsonrpc"], "2.0");
    }
    let deep = "[".repeat(100_000);
    assert_eq!(
        s.handle_line(deep.as_bytes()).unwrap()["error"]["code"],
        -32700
    );
    // No reply: notifications, replies of the client, and empty lines.
    for line in [
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}",
        "{\"jsonrpc\":\"2.0\",\"method\":\"tools/call\",\"params\":{\"name\":\"low_stock\"}}",
        "{\"jsonrpc\":\"2.0\",\"id\":9,\"result\":{}}",
        "  \r",
        "",
    ] {
        assert!(s.handle_line(line.as_bytes()).is_none(), "{line}");
    }
    let r = s.handle_line(b"[{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"},{\"jsonrpc\":\"2.0\",\"method\":\"x\"},7]").unwrap();
    assert_eq!(r.as_array().unwrap().len(), 2);
}

#[test]
fn a_long_line_does_not_stop_the_stream() {
    let d = tempfile::tempdir().unwrap();
    let mut s = Server::new(d.path().into(), "", false);
    let mut input = vec![b'x'; 5 * 1024 * 1024];
    input.extend(b"\n{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\"}\r\n\n{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"ping\"}");
    let mut out = Vec::new();
    s.run(&input[..], &mut out).unwrap();
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["error"]["code"], -32600);
    assert_eq!((&lines[1]["id"], &lines[2]["id"]), (&json!(7), &json!(8)));
}

// ---------- Tools ----------

#[test]
fn sales_and_bills() {
    let s = shop();
    let v = s.ok("sales_summary", json!({}));
    assert_eq!(v["bill_count"], 1);
    assert_eq!(v["sales_rupees"], 100.0);
    assert_eq!(v["returns_rupees"], 10.0);
    assert_eq!(v["net_sales_rupees"], 90.0);
    assert_eq!(
        v["payments"],
        json!([{"method": "UPI", "amount_rupees": 60.0}, {"method": "Khata", "amount_rupees": 40.0}])
    );
    let old = s.ok(
        "sales_summary",
        json!({"from": "2020-01-01", "to": "2020-01-31"}),
    );
    assert_eq!(
        (&old["bill_count"], &old["sales_rupees"]),
        (&json!(0), &json!(0.0))
    );

    let list = s.ok("search_bills", json!({}));
    assert_eq!(list["total_rows"], 2);
    let one = s.ok(
        "search_bills",
        json!({"bill_no": &s.bill.bill_no.to_lowercase()}),
    );
    assert_eq!(one["rows"][0]["bill_id"], s.bill.id.as_str());
    assert_eq!(one["rows"][0]["total_rupees"], 100.0);
    // The time is the local time of the shop, not UTC.
    let at = chrono::DateTime::parse_from_rfc3339(&s.bill.at).unwrap();
    let local = at
        .with_timezone(&chrono::FixedOffset::east_opt(330 * 60).unwrap())
        .format("%Y-%m-%d %H:%M")
        .to_string();
    assert_eq!(one["rows"][0]["time"], local.as_str());

    for args in [
        json!({"bill_no": s.bill.bill_no}),
        json!({"bill_id": s.bill.id}),
    ] {
        let b = s.ok("get_bill", args);
        assert_eq!(b["items"]["rows"][0]["product"], "Testamol 500");
        assert_eq!(b["items"]["rows"][0]["quantity"], 40.0);
        assert_eq!(b["items"]["rows"][0]["unit"], "tablet");
        assert_eq!(b["total_rupees"], 100.0);
        assert_eq!(b["payments"].as_array().unwrap().len(), 2);
    }
    assert!(s
        .err("get_bill", json!({"bill_no": "NOPE"}))
        .contains("no bill"));
    assert!(s.err("get_bill", json!({})).contains("bill_id"));
}

#[test]
fn a_search_cannot_show_that_a_person_is_a_customer() {
    let s = shop();
    for q in ["Zebulon", "quixote", "9123456780", "91234"] {
        assert_eq!(
            s.ok("search_bills", json!({"bill_no": q}))["total_rows"],
            0,
            "{q}"
        );
        assert!(s.err("get_bill", json!({"bill_no": q})).contains("no bill"));
    }
    assert_eq!(
        s.ok("search_suppliers", json!({"query": "99887"}))["total_rows"],
        0
    );
}

#[test]
fn products_stock_and_expiry() {
    let s = shop();
    let v = s.ok("search_products", json!({"query": "testamol"}));
    let p = &v["rows"][0];
    assert_eq!(
        (
            &p["stock"],
            &p["price_rupees_per_unit"],
            &p["mrp_rupees_per_unit"]
        ),
        (&json!(163.0), &json!(2.5), &json!(3.0))
    );
    assert_eq!(p["packs"], json!(["1 strip = 10 tablet"]));
    let all = s.ok("search_products", json!({"limit": 3}));
    assert_eq!(
        (&all["returned_rows"], &all["next_offset"]),
        (&json!(3), &json!(3))
    );
    let next = s.ok("search_products", json!({"limit": 3, "offset": 3}));
    assert_ne!(all["rows"][0]["product_id"], next["rows"][0]["product_id"]);

    // A product with no stock is low too.
    s.b.save_product(
        &s.ctx,
        Product {
            name: "Empty Syrup".into(),
            base_unit: "bottle".into(),
            price: R,
            mrp: R,
            reorder_level: 5 * U,
            is_active: true,
            ..Default::default()
        },
    )
    .unwrap();
    let low = s.ok("low_stock", json!({"limit": 200}));
    let row = |n: &str| {
        low["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["product"] == n)
            .cloned()
            .unwrap()
    };
    assert_eq!(row("Empty Syrup")["stock"], 0.0);
    let t = row("Testamol 500");
    assert_eq!(
        (&t["last_supplier"], &t["last_rate_rupees"]),
        (&json!("Test Agency"), &json!(1.5))
    );
    assert!(t["suggested_quantity"].as_f64().unwrap() > 0.0);
    let count: i64 = s.sql("SELECT COUNT(*) FROM product p WHERE is_active=1 AND reorder_level>0 AND COALESCE((SELECT SUM(qty) FROM lot WHERE product_id=p.id),0)<=reorder_level");
    assert_eq!(low["total_rows"], count);

    let e = s.ok("expiring_lots", json!({"days": 40}));
    let lot = e["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["batch"] == "B7")
        .unwrap();
    assert_eq!(
        (&lot["quantity"], &lot["value_at_cost_rupees"]),
        (&json!(163.0), &json!(244.5))
    );
    assert_eq!(
        s.ok("expiring_lots", json!({"days": 5}))["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["batch"] == "B7")
            .count(),
        0
    );
}

#[test]
fn bad_arguments_give_a_clear_error() {
    let s = shop();
    for (tool, args, word) in [
        ("sales_summary", json!({"from": "01/02/2026"}), "date"),
        ("sales_summary", json!({"from": "2026-02-30"}), "date"),
        (
            "sales_summary",
            json!({"from": "2026-03-02", "to": "2026-03-01"}),
            "after",
        ),
        ("sales_summary", json!({"form": "2026-03-02"}), "Unknown"),
        ("search_products", json!({"limit": 5000}), "whole number"),
        ("search_products", json!({"limit": "5"}), "whole number"),
        ("search_products", json!({"query": "x".repeat(500)}), "200"),
        (
            "expiring_lots",
            json!({"include_expired": "yes"}),
            "true or false",
        ),
        ("run_report", json!({}), "list_reports"),
        ("run_report", json!({"report": "users"}), "list_reports"),
        (
            "run_report",
            json!({"report": "movement_ledger"}),
            "product_id",
        ),
        (
            "run_report",
            json!({"report": "customer_ageing"}),
            "customers",
        ),
    ] {
        let t = s.err(tool, args.clone());
        assert!(t.contains(word), "{tool} {args}: {t}");
    }
    // SQL in an argument is only text.
    assert_eq!(
        s.ok("search_bills", json!({"bill_no": "' OR 1=1 --"}))["total_rows"],
        0
    );
    assert_eq!(
        s.ok("search_suppliers", json!({"query": "%"}))["total_rows"],
        0
    );
}

// ---------- Privacy ----------

#[test]
fn no_tool_and_no_report_shows_a_customer() {
    let s = shop();
    let mut texts: Vec<(String, String)> = Vec::new();
    let mut run =
        |tool: &str, args: Value| texts.push((format!("{tool} {args}"), s.raw(tool, args).0));
    for t in tools::Tool::ALL {
        run(t.name(), json!({}));
    }
    run(
        "sales_summary",
        json!({"from": "2000-01-01", "to": "2100-01-01"}),
    );
    run("search_bills", json!({"from": "2000-01-01", "limit": 200}));
    run("get_bill", json!({"bill_id": s.bill.id}));
    run("search_products", json!({"limit": 200}));
    run("low_stock", json!({"limit": 200}));
    run(
        "expiring_lots",
        json!({"days": 3650, "include_expired": true, "limit": 200}),
    );
    run("list_draft_purchase_orders", json!({"limit": 200}));
    run("search_suppliers", json!({"limit": 200}));
    run(
        "create_draft_purchase_order",
        json!({"supplier_id": s.supplier.id, "lines": [{"product_id": s.product.id, "quantity": 1}]}),
    );
    // Each report of the back end, also the ones that are blocked.
    let mut with_rows = 0;
    for r in s.b.report_list().unwrap() {
        let (text, is_error) = s.raw("run_report", json!({"report": r.key, "from": "2000-01-01", "to": "2100-01-01", "product_id": s.product.id, "limit": 200}));
        assert_eq!(is_error, r.key == "customer_ageing", "{}: {text}", r.key);
        if !is_error && serde_json::from_str::<Value>(&text).unwrap()["total_rows"] != 0 {
            with_rows += 1;
        }
        texts.push((r.key, text));
    }
    assert!(
        with_rows >= 18,
        "the test data must reach most reports: {with_rows}"
    );
    for (what, text) in &texts {
        for secret in SECRETS {
            assert!(
                !text.to_lowercase().contains(&secret.to_lowercase()),
                "{what} shows {secret}: {text}"
            );
        }
    }
    // The test is only useful when the back end has the data in these reports.
    let raw = |key: &str| {
        let q = ReportQuery {
            key: key.into(),
            product_id: Some(s.product.id.clone()),
            ..Default::default()
        };
        format!("{:?}", s.b.run_report(&s.ctx, &q).unwrap())
    };
    for key in [
        "day_book",
        "cash_book",
        "h1_register",
        "movement_ledger",
        "customer_ageing",
    ] {
        assert!(raw(key).contains("Zebulon"), "{key}");
    }
    assert!(raw("supplier_dues").contains("9988776655"));
    // The log has no arguments and no data.
    let log = std::fs::read_to_string(call_log::path(s.dir.path())).unwrap();
    for word in SECRETS.iter().chain(&["Testamol", "2100-01-01"]) {
        assert!(!log.contains(word), "{word}");
    }
}

// ---------- The switch ----------

#[test]
fn the_switch_works_at_once() {
    let s = shop();
    let mut srv = s.server();
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "search_products"}});
    assert_eq!(send(&mut srv, msg.clone())["result"]["isError"], false);
    access::turn_off(s.dir.path()).unwrap();
    let drafts: i64 = s.sql("SELECT COUNT(*) FROM purchase_order");
    for t in tools::Tool::ALL {
        let text = s.err(t.name(), json!({}));
        assert!(text.contains("AI access is off"), "{text}");
    }
    let r = send(&mut srv, msg.clone());
    assert_eq!(r["result"]["isError"], true);
    assert_eq!(call_log::last(s.dir.path(), 1)[0].result, "refused");
    s.err("create_draft_purchase_order", json!({"supplier_id": s.supplier.id, "lines": [{"product_id": s.product.id, "quantity": 1}]}));
    assert_eq!(s.sql::<i64>("SELECT COUNT(*) FROM purchase_order"), drafts);
    turn_on(s.dir.path(), &s.ctx);
    assert_eq!(send(&mut srv, msg)["result"]["isError"], false);
}

#[test]
fn only_an_active_owner_gives_access() {
    let s = shop();
    let user =
        s.b.save_user(
            &s.ctx,
            UserInput {
                name: "M".into(),
                username: "m".into(),
                role: RoleKind::Manager,
                store_ids: vec![s.ctx.store_id.clone()],
                password: Some("secret2".into()),
                is_active: true,
                ..Default::default()
            },
        )
        .unwrap();
    for id in [user.id.as_str(), "nobody", ""] {
        turn_on(
            s.dir.path(),
            &Ctx {
                user_id: id.into(),
                ..s.ctx.clone()
            },
        );
        assert!(s.err("low_stock", json!({})).contains("owner"));
    }
}

#[test]
fn a_container_keeps_the_database_closed() {
    let s = shop();
    let mut srv = Server::new(s.dir.path().into(), "claude", true);
    let r = send(
        &mut srv,
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "low_stock"}}),
    );
    assert_eq!(r["result"]["isError"], true);
    assert!(r["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("container"));
}

// ---------- Drafts ----------

/// The row count and a text of all rows of each table, except the tables that a draft may change.
fn snapshot(dir: &Path) -> Vec<(String, String)> {
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    let mut st = c.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'product_fts%' ORDER BY name").unwrap();
    let names: Vec<String> = st
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    names
        .into_iter()
        .filter(|n| {
            ![
                "purchase_order",
                "purchase_order_line",
                "audit_log",
                "change_log",
                "bill_series",
            ]
            .contains(&n.as_str())
        })
        .map(|n| {
            let mut st = c
                .prepare(&format!("SELECT * FROM \"{n}\" ORDER BY rowid"))
                .unwrap();
            let cols = st.column_count();
            let rows: Vec<String> = st
                .query_map([], |r| {
                    Ok((0..cols)
                        .map(|i| format!("{:?}", r.get_ref(i).unwrap()))
                        .collect::<String>())
                })
                .unwrap()
                .map(Result::unwrap)
                .collect();
            (n, rows.join("\n"))
        })
        .collect()
}

#[test]
fn a_draft_is_the_only_change() {
    let s = shop();
    let before = snapshot(s.dir.path());
    let old_orders: String =
        s.sql("SELECT group_concat(id || status || note || updated_at) FROM purchase_order");
    let v = s.ok(
        "create_draft_purchase_order",
        json!({"supplier_id": s.supplier.id, "expected_date": "2030-01-15", "lines": [{"product_id": s.product.id, "quantity": 250.5, "rate_rupees": 1.55}]}),
    );
    assert_eq!(v["created"]["status"], "DRAFT");
    assert_eq!(v["created"]["from_ai_app"], true);
    assert_eq!(v["created"]["total_without_tax_rupees"], 388.28);
    // Each read tool too: nothing changes.
    for t in tools::Tool::ALL {
        s.raw(t.name(), json!({}));
    }
    assert_eq!(snapshot(s.dir.path()), before);
    assert!(s
        .sql::<String>(
            "SELECT group_concat(id || status || note || updated_at) FROM purchase_order"
        )
        .starts_with(&old_orders));
    let o = s.b.purchase_orders(&s.ctx, "", 10).unwrap();
    assert_eq!(o.len(), 2);
    let o = o
        .into_iter()
        .find(|o| o.po_no == v["created"]["order_no"].as_str().unwrap())
        .unwrap();
    assert_eq!(
        (o.status.as_str(), o.lines[0].qty, o.lines[0].rate),
        ("DRAFT", 250_500, 1_550_000)
    );
    assert_eq!(
        o.note,
        "Draft from an AI app (Claude). Check it before you send it."
    );
    assert!(s.b.integrity_check().unwrap().is_empty());
}

#[test]
fn bad_drafts_are_refused() {
    let s = shop();
    let (sup, p) = (s.supplier.id.as_str(), s.product.id.as_str());
    let line = |q: Value| json!([{"product_id": p, "quantity": q}]);
    let off =
        s.b.save_product(
            &s.ctx,
            Product {
                name: "Old".into(),
                base_unit: "pcs".into(),
                is_active: false,
                ..Default::default()
            },
        )
        .unwrap();
    let many: Vec<Value> = (0..101)
        .map(|_| json!({"product_id": p, "quantity": 1}))
        .collect();
    for args in [
        json!({"supplier_id": sup}),
        json!({"supplier_id": sup, "lines": []}),
        json!({"supplier_id": sup, "lines": many}),
        json!({"supplier_id": "", "lines": line(json!(1))}),
        json!({"supplier_id": "x", "lines": line(json!(1))}),
        json!({"supplier_id": sup, "lines": line(json!(0))}),
        json!({"supplier_id": sup, "lines": line(json!(-1))}),
        json!({"supplier_id": sup, "lines": line(json!("5"))}),
        json!({"supplier_id": sup, "lines": line(json!(1e12))}),
        json!({"supplier_id": sup, "lines": [{"product_id": "x", "quantity": 1}]}),
        json!({"supplier_id": sup, "lines": [{"product_id": off.id, "quantity": 1}]}),
        json!({"supplier_id": sup, "lines": [{"product_id": p, "quantity": 1}, {"product_id": p, "quantity": 2}]}),
        json!({"supplier_id": sup, "lines": [{"product_id": p, "quantity": 1, "rate_rupees": -1}]}),
        json!({"supplier_id": sup, "lines": [{"product_id": p, "quantity": 1000000, "rate_rupees": 1000000}]}),
        json!({"supplier_id": sup, "lines": [{"product_id": p, "quantity": 1, "status": "SENT"}]}),
        json!({"supplier_id": sup, "lines": line(json!(1)), "expected_date": "soon"}),
        // The client cannot name an order, a status or a note.
        json!({"supplier_id": sup, "lines": line(json!(1)), "id": "x"}),
        json!({"supplier_id": sup, "lines": line(json!(1)), "status": "SENT"}),
    ] {
        s.err("create_draft_purchase_order", args);
    }
    assert_eq!(s.sql::<i64>("SELECT COUNT(*) FROM purchase_order"), 1);
    for _ in 0..25 {
        s.ok(
            "create_draft_purchase_order",
            json!({"supplier_id": sup, "lines": line(json!(1))}),
        );
    }
    assert!(s
        .err(
            "create_draft_purchase_order",
            json!({"supplier_id": sup, "lines": line(json!(1))})
        )
        .contains("open drafts"));
}

#[test]
fn the_store_function_cannot_change_an_order() {
    let s = shop();
    let old = s.b.purchase_orders(&s.ctx, "DRAFT", 5).unwrap().remove(0);
    let input = PurchaseOrderInput {
        id: Some(old.id.clone()),
        supplier_id: s.supplier.id.clone(),
        lines: vec![PurchaseOrderLineInput {
            product_id: s.product.id.clone(),
            qty: 9 * U,
            rate: 0,
        }],
        ..Default::default()
    };
    let new =
        rasidu_store::create_draft_purchase_order(&db_path(s.dir.path()), &s.ctx, input).unwrap();
    assert_ne!(new.id, old.id);
    assert_eq!(s.b.purchase_order(&s.ctx, &old.id).unwrap(), old);
    let ro = SqliteBackend::open_read_only(&db_path(s.dir.path())).unwrap();
    assert!(ro
        .set_purchase_order_status(&s.ctx, &old.id, "SENT")
        .is_err());
    assert!(ro
        .save_customer(
            &s.ctx,
            Customer {
                name: "x".into(),
                ..Default::default()
            }
        )
        .is_err());
}

// ---------- Database problems ----------

#[test]
fn a_different_version_is_an_error_and_not_a_migration() {
    let s = shop();
    for v in [
        rasidu_store::db::SCHEMA_VERSION + 1,
        rasidu_store::db::SCHEMA_VERSION - 1,
        0,
    ] {
        let c = rusqlite::Connection::open(db_path(s.dir.path())).unwrap();
        c.execute_batch(&format!("PRAGMA user_version = {v}"))
            .unwrap();
        for t in tools::Tool::ALL {
            let text = s.err(t.name(), json!({}));
            assert!(text.contains("different version"), "{text}");
        }
        assert_eq!(s.sql::<i64>("PRAGMA user_version"), v);
        let e = rasidu_store::create_draft_purchase_order(
            &db_path(s.dir.path()),
            &s.ctx,
            PurchaseOrderInput::default(),
        );
        assert!(matches!(e, Err(ApiError::Conflict(_))));
    }
}

#[test]
fn missing_damaged_and_locked_databases() {
    let s = shop();
    let d = tempfile::tempdir().unwrap();
    turn_on(d.path(), &s.ctx);
    let call = |dir: &Path| {
        let mut srv = Server::new(dir.into(), "", false);
        let r = send(
            &mut srv,
            json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "low_stock"}}),
        );
        assert_eq!(r["result"]["isError"], true, "{r}");
        r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert!(call(d.path()).contains("no Rasidu database"));
    assert!(
        !db_path(d.path()).exists(),
        "the server must not make a database"
    );
    std::fs::write(
        db_path(d.path()),
        "this is not a database, it is a text file with some length",
    )
    .unwrap();
    assert!(call(d.path()).contains("could not read"));
    std::fs::write(db_path(d.path()), "").unwrap();
    assert!(call(d.path()).contains("different version"));
    assert_eq!(std::fs::metadata(db_path(d.path())).unwrap().len(), 0);

    // A different process bills in a write transaction: reads work, and a draft waits and then gives an error.
    let c = rusqlite::Connection::open(db_path(s.dir.path())).unwrap();
    c.execute_batch("BEGIN IMMEDIATE; UPDATE product SET rack='Z9'")
        .unwrap();
    s.ok("search_products", json!({}));
    let t = s.err("create_draft_purchase_order", json!({"supplier_id": s.supplier.id, "lines": [{"product_id": s.product.id, "quantity": 1}]}));
    assert!(t.contains("busy"), "{t}");
    c.execute_batch("ROLLBACK").unwrap();
    // An exclusive lock (WAL off) stops the reads too.
    drop(c);
    let d2 = tempfile::tempdir().unwrap();
    std::fs::write(db_path(d2.path()), "").unwrap();
    let c = rusqlite::Connection::open(db_path(d2.path())).unwrap();
    c.execute_batch("CREATE TABLE t(a); PRAGMA user_version=6; BEGIN EXCLUSIVE;")
        .unwrap();
    turn_on(d2.path(), &s.ctx);
    assert!(call(d2.path()).contains("busy"));
}

#[test]
fn very_large_results_are_cut() {
    let s = shop();
    {
        let c = rusqlite::Connection::open(db_path(s.dir.path())).unwrap();
        c.execute_batch(
            "BEGIN; WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<20000)
             INSERT INTO product(id,name,sku,base_unit,reorder_level,is_active,created_at,updated_at)
             SELECT 'big'||i, 'Big '||i||' '||printf('%.*c', 3000, 'w'), 'S'||i, 'pcs', 1000, 1, 't', 't' FROM n; COMMIT;",
        )
        .unwrap();
    }
    for (tool, args) in [
        ("search_products", json!({"query": "", "limit": 200})),
        ("low_stock", json!({"limit": 200})),
        ("run_report", json!({"report": "low_stock", "limit": 200})),
    ] {
        let (text, is_error) = s.raw(tool, args);
        assert!(!is_error, "{text}");
        assert!(text.len() < 70_000, "{tool}: {}", text.len());
        let v: Value = serde_json::from_str(&text).unwrap();
        assert!(v["total_rows"].as_u64().unwrap() >= 20_000);
        assert!(v["next_offset"].as_u64().unwrap() > 0);
    }
}

// ---------- The real program ----------

struct Live {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    id: i64,
}

impl Live {
    fn start(dir: &Path, app: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rasidu-mcp"))
            .args(["--data-dir", dir.to_str().unwrap(), "--app", app])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            id: 0,
        }
    }
    fn write(&mut self, line: &[u8]) {
        let i = self.input.as_mut().unwrap();
        i.write_all(line).unwrap();
        i.write_all(b"\n").unwrap();
        i.flush().unwrap();
    }
    fn read(&mut self) -> Value {
        let mut l = String::new();
        self.output.read_line(&mut l).unwrap();
        serde_json::from_str(&l)
            .unwrap_or_else(|e| panic!("stdout has a line that is not JSON ({e}): {l:?}"))
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        self.write(
            json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})
                .to_string()
                .as_bytes(),
        );
        let r = self.read();
        assert_eq!(r["id"], self.id);
        r
    }
    fn call(&mut self, tool: &str, args: Value) -> (Value, bool) {
        let r = self.request("tools/call", json!({"name": tool, "arguments": args}));
        let text = r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        (
            serde_json::from_str(&text).unwrap_or(Value::String(text)),
            r["result"]["isError"].as_bool().unwrap(),
        )
    }
    /// Closes stdin. The program must stop, with nothing more on stdout and nothing on stderr.
    fn finish(mut self) {
        drop(self.input.take());
        let mut rest = String::new();
        std::io::Read::read_to_string(&mut self.output, &mut rest).unwrap();
        assert_eq!(rest, "");
        let mut err = String::new();
        std::io::Read::read_to_string(&mut self.child.stderr.take().unwrap(), &mut err).unwrap();
        assert_eq!(err, "");
        assert!(self.child.wait().unwrap().success());
    }
}

#[test]
fn a_full_session_while_the_shop_bills() {
    let s = shop();
    let mut a = Live::start(s.dir.path(), "claude");
    let mut c = Live::start(s.dir.path(), "chatgpt");
    for l in [&mut a, &mut c] {
        let r = l.request("initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "x", "version": "1"}}));
        assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
        l.write(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}");
        assert_eq!(
            l.request("tools/list", json!({}))["result"]["tools"]
                .as_array()
                .unwrap()
                .len(),
            11
        );
    }
    a.write(b"{ broken");
    assert_eq!(a.read()["error"]["code"], -32700);
    // The shop (the first connection) bills all the time. Both servers read, and one makes drafts.
    let bills = std::sync::atomic::AtomicBool::new(true);
    let slowest = std::thread::scope(|t| {
        let shop = &s;
        let on = &bills;
        let biller = t.spawn(move || {
            let mut slowest = std::time::Duration::ZERO;
            for i in 0..40 {
                let cart = CartInput {
                    lines: vec![CartLineInput {
                        key: "a".into(),
                        product_id: shop.product.id.clone(),
                        qty: U,
                        ..Default::default()
                    }],
                    customer_id: Some(shop.customer.clone()),
                    prescription: Some(Prescription {
                        patient_name: "P".into(),
                        doctor_name: "D".into(),
                        doctor_reg_no: "1".into(),
                    }),
                    ..Default::default()
                };
                let start = std::time::Instant::now();
                let p = shop.b.preview_cart(&shop.ctx, &cart).unwrap();
                let pay = PaymentInput {
                    mode: PaymentMode::Cash,
                    amount: p.grand_total,
                    reference: String::new(),
                };
                shop.b
                    .complete_sale(&shop.ctx, &cart, vec![pay], &format!("live{i}"))
                    .unwrap();
                slowest = slowest.max(start.elapsed());
            }
            on.store(false, std::sync::atomic::Ordering::SeqCst);
            slowest
        });
        let mut drafts = 0;
        while bills.load(std::sync::atomic::Ordering::SeqCst) && !biller.is_finished() {
            assert!(!a.call("sales_summary", json!({})).1);
            assert!(
                !c.call("run_report", json!({"report": "sales_by_product"}))
                    .1
            );
            if drafts < 10 {
                drafts += 1;
                let (v, e) = c.call("create_draft_purchase_order", json!({"supplier_id": s.supplier.id, "lines": [{"product_id": s.product.id, "quantity": 1}]}));
                assert!(!e, "{v}");
            }
        }
        biller.join().unwrap()
    });
    assert!(
        slowest < std::time::Duration::from_secs(3),
        "a bill waited {slowest:?}"
    );
    assert_eq!(a.call("sales_summary", json!({})).0["bill_count"], 41);
    assert!(s.b.integrity_check().unwrap().is_empty());
    let log = call_log::last(s.dir.path(), 200);
    assert!(log.iter().any(|c| c.app == "Claude") && log.iter().any(|c| c.app == "ChatGPT"));

    // Off stops both running processes with the next call. On starts them again.
    access::turn_off(s.dir.path()).unwrap();
    for l in [&mut a, &mut c] {
        let (v, e) = l.call("search_products", json!({}));
        assert!(e && v.as_str().unwrap().contains("AI access is off"), "{v}");
    }
    turn_on(s.dir.path(), &s.ctx);
    assert!(!a.call("search_products", json!({})).1);

    // An update of the app changes the database version while the server runs.
    s.sql::<String>("SELECT 'x'");
    let db = rusqlite::Connection::open(db_path(s.dir.path())).unwrap();
    db.execute_batch("PRAGMA user_version = 99").unwrap();
    let (v, e) = a.call("search_products", json!({}));
    assert!(
        e && v.as_str().unwrap().contains("restart this AI app"),
        "{v}"
    );
    a.finish();
    c.finish();
}

#[test]
fn the_process_holds_no_file_between_calls() {
    let s = shop();
    let mut a = Live::start(s.dir.path(), "claude");
    assert!(!a.call("low_stock", json!({})).1);
    // The shop closes: the last connection cleans up the WAL files. An open server file would keep them.
    let (dir, args) = (s.dir, json!({}));
    drop(s.b);
    assert!(!dir.path().join("rasidu.db-wal").exists());
    // With the shop closed, the reads still work.
    assert!(!a.call("low_stock", args).1);
    a.finish();
}
