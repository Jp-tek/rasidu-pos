//! Owner: agent S1. Keep the function names and signatures: `lib.rs` calls them.
#![allow(unused_variables, unused_imports)]
use crate::db::Db;
use rasidu_api::*;

pub(crate) fn save_purchase(db: &Db, ctx: &Ctx, purchase: PurchaseInput) -> ApiResult<PurchaseSummary> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn purchases(db: &Db, ctx: &Ctx, from: &str, to: &str, limit: u32) -> ApiResult<Vec<PurchaseSummary>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn return_purchase(db: &Db, ctx: &Ctx, supplier_id: &Id, lines: Vec<(Id, Milli)>, reason: &str) -> ApiResult<LedgerEntry> {
    Err(ApiError::NotImplemented)
}
