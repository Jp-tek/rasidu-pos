//! Owner: agent S1. Keep the function names and signatures: `lib.rs` calls them.
#![allow(unused_variables, unused_imports)]
use crate::db::Db;
use rasidu_api::*;

pub(crate) fn open_shift(db: &Db, ctx: &Ctx, opening_cash: Micros) -> ApiResult<Shift> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn current_shift(db: &Db, ctx: &Ctx) -> ApiResult<Option<Shift>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn cash_movement(db: &Db, ctx: &Ctx, amount: Micros, is_in: bool, reason: &str) -> ApiResult<Shift> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn close_shift(db: &Db, ctx: &Ctx, counted: Vec<ModeTotal>, approver_id: Option<Id>) -> ApiResult<Shift> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn shifts(db: &Db, ctx: &Ctx, limit: u32) -> ApiResult<Vec<Shift>> {
    Err(ApiError::NotImplemented)
}
