//! Owner: agent S2. Keep the function names and signatures: `lib.rs` calls them.
#![allow(unused_variables, unused_imports)]
use crate::db::Db;
use rasidu_api::*;

pub(crate) fn import_preview(db: &Db, kind: &str, csv_path: &str) -> ApiResult<ImportPreview> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn import_run(db: &Db, ctx: &Ctx, kind: &str, csv_path: &str, mapping: Vec<(String, Option<usize>)>) -> ApiResult<ImportResult> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn export_gstr1_json(db: &Db, ctx: &Ctx, from: &str, to: &str, path: &str) -> ApiResult<()> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn export_tally_xml(db: &Db, ctx: &Ctx, from: &str, to: &str, path: &str) -> ApiResult<()> {
    Err(ApiError::NotImplemented)
}
