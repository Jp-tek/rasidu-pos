//! Owner: agent S2. Keep the function names and signatures: `lib.rs` calls them.
#![allow(unused_variables, unused_imports)]
use crate::db::Db;
use rasidu_api::*;

pub(crate) fn search_customers(db: &Db, query: &str, limit: u32) -> ApiResult<Vec<Customer>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_customer(db: &Db, ctx: &Ctx, customer: Customer) -> ApiResult<Customer> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn customer_ledger(db: &Db, customer_id: &Id, from: &str, to: &str) -> ApiResult<Vec<LedgerEntry>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn collect_khata(db: &Db, ctx: &Ctx, customer_id: &Id, payment: PaymentInput, note: &str) -> ApiResult<LedgerEntry> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn search_suppliers(db: &Db, query: &str, limit: u32) -> ApiResult<Vec<Supplier>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_supplier(db: &Db, ctx: &Ctx, supplier: Supplier) -> ApiResult<Supplier> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn supplier_ledger(db: &Db, supplier_id: &Id, from: &str, to: &str) -> ApiResult<Vec<LedgerEntry>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn pay_supplier(db: &Db, ctx: &Ctx, supplier_id: &Id, payment: PaymentInput, note: &str) -> ApiResult<LedgerEntry> {
    Err(ApiError::NotImplemented)
}
