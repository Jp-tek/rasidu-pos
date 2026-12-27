# Rasidu — Product Specification (v1)

> **Rasidu** is an open-source, self-hostable point-of-sale and retail back office for Indian shops: pharmacies, kirana/grocery stores, supermarkets and general stores, from one counter to many branches.

| | |
|---|---|
| Status | Draft — spec agreed, not yet implemented |
| Last updated | 2026-10-02 |
| Architecture | See [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) |
| License | MIT (this repository). The original spec planned AGPL-3.0 for the app; see §13 for the libraries. |

---

## 1. Goals and non-goals

### Goals
1. **One codebase for many retail formats.** Pharmacy, grocery, supermarket and general store are configurations, not forks.
2. **India-first compliance.** GST (regular and composition), HSN, Indian invoice rules, drug-licence and Schedule H/H1 requirements.
3. **Multi-store organisations.** One org, many stores, shared catalog, per-store stock and staff, stock transfers.
4. **Stable and modular.** Structure, conventions and engineering practices mirror [Twenty CRM](https://github.com/twentyhq/twenty).
5. **Cheap to self-host.** One `docker compose up`; a single org runs on an AWS **t3.small (2 vCPU, 2 GB RAM)**.
6. **Fast at the counter.** Keyboard and barcode first; a bill of 10 scanned items in under 30 seconds.

### Non-goals for v1
- Offline billing (planned for v2; v1 data model is prepared for it — §11).
- Custom objects / custom fields / metadata engine (fixed schema in v1).
- Native mobile or desktop apps (browser only in v1).
- Languages other than English (all strings are translatable from day one).
- Countries other than India (tax engine is data-driven so presets can be added).
- Accounting beyond party ledgers, day book and cash book (no full double-entry GL; export to Tally instead).
- Hosted multi-tenant SaaS (architecture allows it later).

---

## 2. Personas and roles

| Persona | Typical user | Needs |
|---|---|---|
| **Owner** | Shop owner, multi-store proprietor | Profit, stock value, dues, GST numbers, control over prices and staff |
| **Store manager** | Branch in-charge, senior pharmacist | Purchases, stock, transfers, shift approval, returns |
| **Cashier** | Counter staff | Fast billing, returns within policy, shift open/close |
| **Accountant** | In-house or external CA | GST exports, ledgers, Tally export (read-only) |

### Permission matrix (default roles; owner can edit role permissions)

| Capability | Owner | Manager | Cashier | Accountant |
|---|:-:|:-:|:-:|:-:|
| Create sale, hold/resume | ✅ | ✅ | ✅ | – |
| Discount above store limit | ✅ | ✅ | ❌ (needs manager PIN) | – |
| Return / exchange | ✅ | ✅ | within policy | – |
| Cancel (void) a bill | ✅ | ✅ | ❌ | – |
| See cost price / profit | ✅ | configurable | ❌ | ✅ |
| Products, prices, price lists | ✅ | ✅ | view | view |
| Purchases, suppliers | ✅ | ✅ | ❌ | view |
| Stock adjustment / transfer | ✅ | ✅ | ❌ | view |
| Open/close shift | ✅ | ✅ | ✅ (own) | – |
| Reports | all stores | own stores | own shift | all (read) |
| Users, roles, stores, settings | ✅ | ❌ | ❌ | ❌ |
| API keys, webhooks, integrations | ✅ | ❌ | ❌ | ❌ |

Users are assigned to one or more stores; all data access is scoped by **org → store → role**.

---

## 3. Glossary

| Term | Meaning |
|---|---|
| **Org** (workspace) | The business. Equivalent of a Twenty *workspace*. Owns catalog, parties, users. |
| **Store** | A physical branch with its own GSTIN (optional), address, stock, registers, bill series. |
| **Register** | A billing counter/terminal inside a store. |
| **Shift** | A cashier's session on a register: opening cash → sales → closing count. |
| **Product** | A sellable item. May have variants (size/pack). |
| **Lot** | A quantity of a product in a store with the same batch no., expiry, cost and MRP. Every product has lots; stores without batch tracking get one implicit lot per product per price. |
| **FEFO** | First-expiry-first-out: checkout picks the soonest-expiring sellable lot. |
| **MRP** | Maximum retail price (tax-inclusive), legally printed on packaged goods. |
| **Khata** | Customer credit account (sell now, pay later). |
| **Party** | A customer or supplier. |
| **Bill of supply** | Invoice issued by composition-scheme dealers / for exempt goods — no tax charged. |
| **PLU** | Short code for loose items, used in weighing-scale barcodes. |

---

## 4. Business profiles

A profile is a preset of feature flags and seed data chosen during onboarding. Every flag can be changed later per org or per store.

| Flag | General | Grocery / Supermarket | Pharmacy |
|---|:-:|:-:|:-:|
| `IS_BATCH_TRACKING_ENABLED` | off | optional | **on** |
| `IS_EXPIRY_TRACKING_ENABLED` | off | on | **on** |
| `IS_WEIGHED_ITEMS_ENABLED` | off | **on** | off |
| `IS_PACK_UNIT_CONVERSION_ENABLED` | optional | on | **on** (strip ↔ tablet) |
| `IS_PRESCRIPTION_CONTROL_ENABLED` | off | off | **on** |
| `IS_MRP_ENFORCED` | on | on | **on** |
| Seed catalog | – | FMCG with barcodes | common medicines |

---

## 5. Functional requirements

Requirements are grouped by **milestone**. Each milestone is a usable, tagged GitHub release. IDs (e.g. `SELL-04`) are referenced by tests and issues.

### M0 — Foundation

| ID | Requirement | Acceptance criteria |
|---|---|---|
| FND-01 | Monorepo, tooling, CI | `yarn start` runs front + server + worker; CI runs lint, typecheck, unit, integration and e2e on every PR. |
| FND-02 | Docker self-hosting | `docker compose up` with `.env` brings up server, worker, Postgres, Redis; total RSS under 1.6 GB at idle on t3.small. |
| FND-03 | Onboarding | First visit creates org, first store, owner user and chooses a business profile; under 3 minutes. |
| FND-04 | Authentication | Email + password, password reset by email, optional TOTP 2FA, session refresh; 4-digit **PIN quick-switch** between users on a register. |
| FND-05 | Org, stores, registers | CRUD for stores (address, state, GSTIN, drug licence nos., bill series prefix) and registers. |
| FND-06 | Users and roles | Invite by email; assign roles and stores; role permissions editable (§2). |
| FND-07 | Settings | Currency (INR), timezone (default `Asia/Kolkata`), financial year start (1 April), rounding rule, receipt templates, feature flags. |
| FND-08 | UI kit | `rasidu-ui` React components over Biings `bds.css`, documented in Storybook. |
| FND-09 | Audit log | Every create/update/delete on business records stores actor, timestamp, before/after. |

### M1 — Sell

**Catalog and tax**

| ID | Requirement | Acceptance criteria |
|---|---|---|
| CAT-01 | Products | Name, SKU, one or more barcodes, category, brand, HSN, tax rate, base unit, MRP, selling price, reorder level per store, images. |
| CAT-02 | Variants | A product can have variants (e.g. 500 g / 1 kg) each with own SKU, barcode and price. |
| CAT-03 | Units and conversions | Units (pcs, kg, g, L, ml, tab, strip, box); per-product pack conversions (1 strip = 10 tab). Stock is held in the base unit; quantities support 3 decimals. |
| CAT-04 | Tax rates | Rates as data: name, total %, components (CGST/SGST or IGST, cess). Ships GST 2.0 slabs (0, 5, 18, 40%). Changing a rate never alters past bills. |
| CAT-05 | Pharmacy fields | When prescription control is on: schedule (OTC/H/H1/X/G), generic name/composition, manufacturer, rack location. |
| CAT-06 | Categories and brands | Tree of categories; brands; used by reports and offers. |

**Inventory**

| ID | Requirement | Acceptance criteria |
|---|---|---|
| INV-01 | Lots | Each lot: store, product, batch no., expiry, cost, MRP, selling price, quantity. |
| INV-02 | Stock movements | Every quantity change writes an immutable `stockMovement` (reason: purchase, sale, return, transfer-out/in, adjustment, damage, expiry). Lot quantity always equals the sum of its movements (verified by a nightly job). |
| INV-03 | FEFO | Checkout auto-picks the soonest-expiring sellable lot; cashier can override the lot. |
| INV-04 | Expired / near-expiry block | Expired lots cannot be sold; near-expiry (configurable, default 30 days) shows a warning. |
| INV-05 | Stock adjustment | Manager adjusts quantity with a reason; requires permission. |
| INV-06 | Concurrency | Two registers selling the last unit: exactly one succeeds; the other gets a clear "out of stock" error. Negative stock is configurable per store (default: blocked). |

**Purchases**

| ID | Requirement | Acceptance criteria |
|---|---|---|
| PUR-01 | Purchase bill | Supplier, supplier invoice no./date, lines (product, batch, expiry, qty, free qty, rate, discount %, tax, MRP); creates lots and movements. |
| PUR-02 | Totals check | Entered supplier total vs computed total; mismatch warning above ₹1. |
| PUR-03 | Opening stock | Purchase without supplier, flagged as opening stock. |
| PUR-04 | Price update prompt | If MRP/selling price differs from current, prompt to update product price. |

**Checkout**

| ID | Requirement | Acceptance criteria |
|---|---|---|
| SELL-01 | Universal input | One input accepts barcode scans, name/generic search, SKU and `qty*code` (e.g. `3*8901234`). Enter adds the top result. |
| SELL-02 | Weighing-scale barcodes | Configurable EAN-13 formats with prefix (20–29), PLU, and embedded weight or price; decoded into product + quantity. |
| SELL-03 | Manual weight entry | Weighed items prompt for quantity with up to 3 decimals. |
| SELL-04 | Line editing | Change qty, unit (strip/tab), lot, line discount (% or ₹) within the cashier's limit; remove line. |
| SELL-05 | Customer | Optional; quick add by phone. Required for khata, loyalty and Schedule H/H1/X items. |
| SELL-06 | Prescription control | Schedule H/H1/X items require patient name, doctor name (and registration no. for H1/X); stored on the bill for the H1 register. |
| SELL-07 | Split payments | Any mix of cash, UPI, card, khata (credit), voucher, loyalty points; change calculated for cash. |
| SELL-08 | UPI QR | Show dynamic UPI QR (`upi://pay?...&am=`) for the exact amount; with Razorpay connected, payment auto-confirms (M4). |
| SELL-09 | Hold / resume | Park the current bill with a label; resume from any register in the same store; held bills expire at shift close (configurable). |
| SELL-10 | Bill numbering | Gap-free series per store per financial year, ≤16 characters (e.g. `HYD1/2526/000123`). |
| SELL-11 | Invoice types | Tax invoice (B2C/B2B with buyer GSTIN), bill of supply (composition/exempt). B2B captures buyer GSTIN and place of supply; IGST applied when inter-state. |
| SELL-12 | Rounding | Bill total rounded per settings (default nearest ₹1) with a separate round-off line. |
| SELL-13 | Server-side pricing | Client sends only product/lot/qty/discount intents; the server computes prices, tax, totals in a single transaction. Client preview uses the same shared pricing code. |
| SELL-14 | Keyboard shortcuts | F2 payment, F4 hold, F6 customer, F9 complete & print, Esc cancel line; full flow possible without a mouse. |

**Printing and hardware (M1 scope)**

| ID | Requirement | Acceptance criteria |
|---|---|---|
| HW-01 | Thermal receipts | 58 mm and 80 mm ESC/POS via WebUSB/WebSerial (Chrome/Edge, Android Chrome); auto-cut; logo; GST-compliant fields. |
| HW-02 | Print fallback | Browser print dialog for A4/A5/thermal when direct printing is unavailable. |
| HW-03 | Cash drawer | Drawer kick via the receipt printer on cash payments and on "open drawer" (logged, permission-gated). |
| HW-04 | Barcode scanner | Any keyboard-wedge scanner; scan detected by keystroke timing even when focus is elsewhere on the checkout screen. |

**Cash register**

| ID | Requirement | Acceptance criteria |
|---|---|---|
| REG-01 | Open shift | Cashier opens a shift on a register with opening cash (denomination count optional). |
| REG-02 | Cash in/out | Petty cash in/out with reason. |
| REG-03 | Close shift | Count cash; system shows expected vs counted and variance per payment mode; manager approval when variance exceeds threshold; Z-report printed. |
| REG-04 | Sales require a shift | No bill can be created on a register without an open shift. |

### M2 — Operate

| ID | Requirement | Acceptance criteria |
|---|---|---|
| RET-01 | Returns | Return against an original bill (search by bill no./customer/phone); partial quantities; stock returned to the original lot (or to damage). |
| RET-02 | Refund modes | Cash, original payment mode, khata credit or credit note; credit notes are numbered and GST-compliant. |
| RET-03 | Exchange | Return + new sale in one flow, settling the difference. |
| RET-04 | Void | Manager voids a bill (same day, same shift); stock and payments reversed; bill retained with status `VOIDED`. |
| KHT-01 | Khata | Credit limit per customer; sale on credit blocked/overridable above limit; running balance. |
| KHT-02 | Collections | Record receipts against khata (any payment mode); printed receipt. |
| KHT-03 | Statement | Customer statement for a date range (print / share). |
| SUP-01 | Supplier ledger | Purchases, payments, debit notes; outstanding per supplier; due dates. |
| SUP-02 | Purchase returns | Return to supplier by lot (e.g. expiry returns); debit note generated. |
| TRF-01 | Stock transfer | Store A sends lots to store B → status `IN_TRANSIT` → B receives (full/partial, with discrepancy reasons). Stock leaves A on dispatch and enters B on receipt. |
| TRF-02 | Transfer pricing | Transfer at cost; inter-state transfers between different GSTINs generate a delivery challan / tax invoice as required. |
| RPT-01 | Sales & profit | By day/store/register/cashier/category/brand/product; gross, discount, tax, net, cost, margin; top/bottom sellers. |
| RPT-02 | Stock | Stock on hand and value (at cost and MRP), low stock vs reorder level, near-expiry/expired, dead stock (no sale in N days), movement ledger per product. |
| RPT-03 | Tax | GST summary by rate and HSN; B2B / B2C large / B2C small split; credit/debit notes; matches GSTR-1 sections. |
| RPT-04 | Party ledgers | Customer credit ageing (0–30/31–60/61–90/90+), supplier dues, day book, cash book. |
| RPT-05 | Export | Every report exports CSV/XLSX; heavy reports run as background jobs and notify when ready. |
| IMP-01 | Spreadsheet import | CSV/XLSX import for products, opening stock, customers, suppliers with column mapping, validation preview and error file (Twenty-style spreadsheet import). |
| IMP-02 | Catalog presets | Optional starter catalogs per profile (medicines; FMCG with barcodes) selectable at onboarding or later. |
| DSH-01 | Dashboard | Today: sales, bills, average bill, payment-mode split, low-stock count, expiring count, khata outstanding; store selector. |

### M3 — Grow

| ID | Requirement | Acceptance criteria |
|---|---|---|
| PRM-01 | Discounts & offers | Rules: % or ₹ off item/category/brand/bill; buy X get Y; combos; minimum bill value; validity window and days/hours; store scope; priority and stackability. |
| PRM-02 | Offer transparency | Applied offers shown per line on screen and receipt; manual discount still bounded by role limit. |
| PRL-01 | Price lists | Named price lists (retail, wholesale, per customer group, per store); price list resolution order: customer → store → default. Never above MRP when MRP is enforced. |
| LOY-01 | Loyalty | Earn rate (points per ₹), redemption value, min redemption, expiry; points ledger per customer; reversal on returns. |
| VCH-01 | Coupons | Codes with rules (single/multi-use, per customer, validity, min bill). |
| VCH-02 | Gift vouchers | Prepaid vouchers sold as a product; redeemable as a payment mode; balance tracked; partial redemption. |
| HW-05 | Label printing | Barcode/shelf labels (product, price, MRP, barcode) on TSC/Zebra/thermal label printers (TSPL/ZPL via WebUSB) or A4 sheets; print from product list and from purchase bill. |
| HW-06 | Customer display | Second window/screen showing lines, total, offers and UPI QR; synced with the checkout in real time. |

### M4 — Connect

| ID | Requirement | Acceptance criteria |
|---|---|---|
| INT-01 | Razorpay | Dynamic QR and payment links per bill; payment confirmed by webhook marks the bill paid; refunds through the gateway. Provider interface allows PhonePe/Paytm/Pine Labs later. |
| INT-02 | WhatsApp / SMS | Send bill (PDF link), khata reminders, offer messages via providers (WhatsApp Cloud API; MSG91/Gupshup SMS) with DLT template IDs; opt-out respected. |
| INT-03 | GST exports | GSTR-1 JSON (offline tool format) and GSTR-3B summary XLSX for a period. |
| INT-04 | Tally export | Sales, purchases, receipts, payments as Tally XML vouchers. |
| INT-05 | E-invoice | For orgs over the e-invoicing threshold: generate IRN + signed QR for B2B invoices via a GSP/IRP provider; IRN printed on invoice. |
| INT-06 | Public API | API keys (org-scoped, role-scoped, revocable); GraphQL and REST with OpenAPI docs; rate limited. |
| INT-07 | Webhooks | Subscriptions to events (`sale.created`, `sale.voided`, `return.created`, `stock.low`, `lot.expiring`, `purchase.created`, `transfer.received`, …); signed payloads (HMAC); retries with backoff; delivery log. |
| IMP-03 | Importers from other POS | Importers for Marg, Vyapar, Busy and Tally exports (products, parties, opening stock, balances). |

### v2 — Offline (out of scope for v1)
Separate offline-capable client that bills without internet and syncs later. See §11 for what v1 does to prepare.

---

## 6. India compliance rules

| Rule | Implementation |
|---|---|
| GST rates | Data-driven rate table; GST 2.0 slabs (0, 5, 18, 40%) seeded; cess supported as a component. |
| Intra vs inter-state | Store state vs place of supply: CGST+SGST if same state, IGST otherwise. B2C place of supply = store state. |
| MRP is tax-inclusive | For MRP-based selling: `taxable = amount ÷ (1 + rate)`; tax = `amount − taxable`. |
| Composition dealers | Org/store setting; issues *bill of supply*, no tax on invoice, composition reports. |
| Invoice fields | Supplier name, address, GSTIN, invoice no. (≤16 chars, unique per FY), date, buyer GSTIN (B2B), HSN, qty, rate, taxable value, tax split, place of supply (inter-state), signature line. |
| HSN digits | Configurable (4 or 6 digits) based on turnover. |
| Credit / debit notes | Numbered series, linked to original invoice. |
| Pharmacy | Drug licence nos. (Form 20/21) printed; Schedule H/H1/X prescription data captured; H1 register report retained ≥3 years. |
| Financial year | 1 April – 31 March; bill series reset per FY. |
| Data retention | Bills, notes and ledgers never hard-deleted; only voided/reversed. |

---

## 7. Domain model (overview)

Full field lists live in the server entities; this is the shape.

```
org ─┬─ store ─┬─ register ── shift ── cashMovement
     │         ├─ lot ── stockMovement
     │         └─ billSeries
     ├─ user ── userStore, role, rolePermission
     ├─ category, brand, unit, taxRate ── taxRateComponent
     ├─ product ─┬─ productVariant ── barcode
     │           └─ productUnitConversion, productStoreSetting (reorder level, price)
     ├─ priceList ── priceListItem
     ├─ customer ── khataEntry, loyaltyEntry
     ├─ supplier ── supplierLedgerEntry
     ├─ purchase ── purchaseLine          purchaseReturn ── purchaseReturnLine
     ├─ sale ─┬─ saleLine ── saleLineTax, appliedOffer
     │        └─ payment                   saleReturn ── saleReturnLine, creditNote
     ├─ heldSale
     ├─ stockTransfer ── stockTransferLine
     ├─ offer ── offerCondition, offerReward;  coupon;  giftVoucher ── voucherEntry
     ├─ apiKey, webhook ── webhookDelivery
     ├─ integrationConnection (razorpay, whatsapp, sms, einvoice)
     └─ auditLog
```

**Data conventions** (mirroring Twenty):
- IDs are UUIDs (UUIDv7, time-ordered; client-generatable for v2 offline).
- Money is stored as `amountMicros` (bigint) + `currencyCode`, like Twenty's currency field.
- Quantities are `numeric(14,3)` in the product's base unit.
- Every table has `createdAt`, `updatedAt`, `createdBy`; business documents also have `deletedAt` (soft delete) except posted bills, which are immutable.
- Sale lines snapshot product name, HSN, lot, MRP, price, tax rate at time of sale.

---

## 8. Non-functional requirements

| Area | Requirement |
|---|---|
| Footprint | Single org with 5 stores runs on t3.small (2 GB RAM): idle RSS < 1.6 GB, peak < 1.9 GB. Postgres tuned (`shared_buffers` 256 MB), Redis capped at 64 MB, server and worker Node heap capped. |
| Checkout latency | Product search p95 < 150 ms; sale completion p95 < 500 ms on t3.small with 50k products and 1M sale lines. |
| Throughput | 20 concurrent registers per org without lock contention errors. |
| Correctness | Money and stock changes are transactional; nightly integrity job verifies lot quantity = Σ movements and ledger balances = Σ entries. |
| Availability | Health endpoints; restart-safe worker jobs (idempotent); graceful shutdown. |
| Backups | Documented `pg_dump` cron in docker setup; optional S3-compatible upload; restore tested in CI. |
| Security | Argon2 password hashing, JWT access + refresh tokens, row scoping by org/store on every query, rate limiting, secrets encrypted at rest, webhook HMAC signing, OWASP ASVS L1. |
| Privacy | Customer phone/name are personal data (DPDP Act 2023): export and delete-on-request for customers without open khata. |
| Browser support | Latest Chrome/Edge desktop and Android Chrome; Safari/Firefox supported except direct hardware (falls back to print dialog). |
| Responsive | Checkout usable on 10" tablets; stock lookup and reports usable on phones. |
| Accessibility | Keyboard operable; visible focus; WCAG 2.2 AA contrast. |
| i18n | All user-facing strings through Lingui; English only shipped in v1. |
| Upgrades | Versioned migrations and upgrade commands with `up`/`down` (Twenty pattern); upgrading never requires manual SQL. |
| Observability | Structured logs, optional Sentry and OpenTelemetry. |

---

## 9. Hardware strategy (browser-only clients)

| Device | Primary path | Fallback |
|---|---|---|
| Receipt printer (ESC/POS, USB) | WebUSB / WebSerial from Chrome/Edge | Browser print dialog |
| Receipt printer (LAN/Bluetooth) | Web Bluetooth (supported models) | Browser print dialog; `rasidu-bridge` helper (v2) |
| Cash drawer | ESC/POS kick through receipt printer | Manual |
| Label printer (TSPL/ZPL) | WebUSB | A4 label sheets via print dialog |
| Barcode scanner | Keyboard wedge | Camera scanning on phones (`BarcodeDetector`) |
| Weighing scale | Scale-printed barcodes (SELL-02) | Manual weight entry; direct serial scales via WebSerial (stretch) |
| Customer display | Second browser window synced via `BroadcastChannel` | — |

---

## 10. Integrations architecture (summary)

Each integration is a **provider behind an interface** (e.g. `PaymentProvider`, `MessagingProvider`, `EInvoiceProvider`) configured per org under Settings → Integrations, with credentials encrypted at rest. Outbound calls run in the worker with retries; inbound callbacks (payment webhooks) are verified and idempotent. See `docs/ARCHITECTURE.md` §7.

---

## 11. Preparing for v2 offline (built into v1)

- Client-generatable UUIDv7 IDs for all documents.
- Bill numbering through `billSeries` rows that can later be allocated per register as reserved ranges.
- Stock as an append-only movement log (mergeable), never blind overwrites.
- Pricing, tax and offer engines in `rasidu-shared` (isomorphic), so an offline client computes identical totals.
- Idempotency keys on every mutation endpoint.

---

## 12. Milestones and release plan

| Milestone | Scope | Release |
|---|---|---|
| **M0 Foundation** | FND-01…09 | `v0.1.0` |
| **M1 Sell** | CAT, INV, PUR, SELL, HW-01…04, REG | `v0.2.0` — first usable POS |
| **M2 Operate** | RET, KHT, SUP, TRF, RPT, IMP-01/02, DSH | `v0.3.0` |
| **M3 Grow** | PRM, PRL, LOY, VCH, HW-05/06 | `v0.4.0` |
| **M4 Connect** | INT-01…07, IMP-03 | `v1.0.0` |
| **v2** | Offline client + sync, `rasidu-bridge`, more languages | `v2.0.0` |

Each milestone ships with: migrations, unit + integration + e2e tests for its requirement IDs, Storybook stories for new UI, docs pages, and a demo seed.

---

## 13. Licensing

| Part | License |
|---|---|
| `rasidu-server`, `rasidu-front`, `rasidu-docker`, everything not listed below | AGPL-3.0 |
| `rasidu-shared`, `rasidu-sdk`, `rasidu-client-sdk`, `create-rasidu-app`, `rasidu-apps/*` | MIT |
| `rasidu-ui` | CC BY-SA 4.0 for the bundled Biings design system assets (`biings-ds`); our component code MIT. Attribution to Biings Technologies in README and Storybook. "Biings" is a registered trademark and is not used in Rasidu branding. |
| Fonts | Open-licensed substitutes (OFL) for Averta and Plush unless their licenses permit redistribution. |

---

## 14. Open questions

| # | Question | Owner | Default if unanswered |
|---|---|---|---|
| Q1 | GitHub org name (`rasidu` user is taken) | Product | `rasiduhq` |
| Q2 | Register `rasidu.com` (unregistered as of 2026-10-02) | Product | Register before public launch |
| Q3 | Confirm Averta/Plush font licensing in `biings-ds` | Engineering | Use OFL substitutes |
| Q4 | E-invoice GSP provider choice | Product | Provider interface; first adapter chosen in M4 |
| Q5 | WhatsApp provider (Cloud API direct vs BSP) | Product | WhatsApp Cloud API |
| Q6 | Allow negative stock per store by default? | Product | Blocked |
