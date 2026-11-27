//! Owner: agent S1. Keep the function names and signatures: `lib.rs` calls them.
#![allow(unused_variables, unused_imports)]
use crate::db::Db;
use rasidu_api::*;

pub(crate) fn lots(db: &Db, ctx: &Ctx, product_id: &Id) -> ApiResult<Vec<Lot>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn adjust_stock(db: &Db, ctx: &Ctx, lot_id: &Id, qty_delta: Milli, reason: &str) -> ApiResult<Lot> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn stock_movements(db: &Db, ctx: &Ctx, product_id: &Id, limit: u32) -> ApiResult<Vec<StockMovement>> {
    Err(ApiError::NotImplemented)
}
