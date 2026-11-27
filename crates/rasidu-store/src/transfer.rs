//! Owner: agent S2. Keep the function names and signatures: `lib.rs` calls them.
#![allow(unused_variables, unused_imports)]
use crate::db::Db;
use rasidu_api::*;

pub(crate) fn create_transfer(db: &Db, ctx: &Ctx, to_store_id: &Id, lines: Vec<(Id, Milli)>, note: &str) -> ApiResult<StockTransfer> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn transfers(db: &Db, ctx: &Ctx, limit: u32) -> ApiResult<Vec<StockTransfer>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn receive_transfer(db: &Db, ctx: &Ctx, transfer_id: &Id, received: Vec<(Id, Milli)>, note: &str) -> ApiResult<StockTransfer> {
    Err(ApiError::NotImplemented)
}
