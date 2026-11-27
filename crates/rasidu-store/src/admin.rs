//! Owner: agent S2. Keep the function names and signatures: `lib.rs` calls them.
#![allow(unused_variables, unused_imports)]
use crate::db::Db;
use rasidu_api::*;

pub(crate) fn audit_log(db: &Db, ctx: &Ctx, entity: &str, limit: u32, offset: u32) -> ApiResult<Vec<AuditEntry>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn backup_to(db: &Db, ctx: &Ctx, path: &str) -> ApiResult<()> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn integrity_check(db: &Db) -> ApiResult<Vec<String>> {
    Err(ApiError::NotImplemented)
}
