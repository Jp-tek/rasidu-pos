//! Owner: agent S1. Keep the function names and signatures: `lib.rs` calls them.
#![allow(unused_variables, unused_imports)]
use crate::db::Db;
use rasidu_api::*;

pub(crate) fn scan(db: &Db, ctx: &Ctx, input: &str) -> ApiResult<ScanResult> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn preview_cart(db: &Db, ctx: &Ctx, cart: &CartInput) -> ApiResult<CartPreview> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn complete_sale(db: &Db, ctx: &Ctx, cart: &CartInput, payments: Vec<PaymentInput>, idempotency_key: &str) -> ApiResult<Sale> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn hold_sale(db: &Db, ctx: &Ctx, label: &str, cart: &CartInput) -> ApiResult<HeldSale> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn held_sales(db: &Db, ctx: &Ctx) -> ApiResult<Vec<HeldSale>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn resume_sale(db: &Db, ctx: &Ctx, held_id: &Id) -> ApiResult<CartInput> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn sale(db: &Db, id: &Id) -> ApiResult<Sale> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn search_sales(db: &Db, ctx: &Ctx, query: &str, from: &str, to: &str, limit: u32) -> ApiResult<Vec<SaleSummary>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn void_sale(db: &Db, ctx: &Ctx, sale_id: &Id, reason: &str) -> ApiResult<Sale> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn return_sale(db: &Db, ctx: &Ctx, input: ReturnInput) -> ApiResult<SaleReturn> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn upi_uri(db: &Db, ctx: &Ctx, amount: Micros, note: &str) -> ApiResult<String> {
    Err(ApiError::NotImplemented)
}
