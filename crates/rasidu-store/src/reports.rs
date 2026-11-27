//! Owner: agent S2. Keep the function names and signatures: `lib.rs` calls them.
#![allow(unused_variables, unused_imports)]
use crate::db::Db;
use rasidu_api::*;

pub(crate) fn dashboard(db: &Db, ctx: &Ctx, store_id: Option<Id>) -> ApiResult<Dashboard> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn report_list(db: &Db) -> ApiResult<Vec<ReportInfo>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn run_report(db: &Db, ctx: &Ctx, query: &ReportQuery) -> ApiResult<ReportTable> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn export_report_csv(db: &Db, ctx: &Ctx, query: &ReportQuery, path: &str) -> ApiResult<()> {
    Err(ApiError::NotImplemented)
}
