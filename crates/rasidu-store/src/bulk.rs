//! Bulk edit of products, bulk edit history and revert, and the product CSV import and export with custom fields.
//! Contract phase: `bulk_stock_stores` works. The other functions are stubs that return `not_built`.
//! The store agent builds them. Rules: see the doc comments of `rasidu_api::Backend`.
use crate::db::{query_all, require_perm, Db};
use rasidu_api::*;
use rasidu_core::perm;

/// The error of a function that is not built yet. The UI shows "Not available yet" for `NotImplemented`.
pub(crate) fn not_built(name: &str) -> ApiError {
    let _ = name; // The name helps a reader find the stub. `NotImplemented` has no text.
    ApiError::NotImplemented
}

pub(crate) fn bulk_stock_stores(db: &Db, ctx: &Ctx) -> ApiResult<Vec<Store>> {
    db.with_conn(|c| {
        let role = require_perm(c, ctx, perm::STOCK_ADJUST)?;
        let cols = crate::foundation::STORE_COLS
            .split(',')
            .map(|col| format!("s.{col}"))
            .collect::<Vec<_>>()
            .join(",");
        let all = role == RoleKind::Owner;
        query_all(
            c,
            &format!(
                "SELECT {cols} FROM store s
                 WHERE ?2 OR s.id=?3 OR EXISTS(SELECT 1 FROM user_store us WHERE us.user_id=?1 AND us.store_id=s.id)
                 ORDER BY (s.id=?3) DESC, s.created_at, s.id"
            ),
            rusqlite::params![ctx.user_id, all, ctx.store_id],
            crate::foundation::store_from_row,
        )
    })
}

pub(crate) fn product_ids_matching(
    db: &Db,
    ctx: &Ctx,
    query: &str,
    filter: &ProductFilter,
    max: u32,
) -> ApiResult<(Vec<Id>, u32)> {
    let _ = (db, ctx, query, filter, max);
    Err(not_built("product_ids_matching"))
}

pub(crate) fn bulk_edit_rows(
    db: &Db,
    ctx: &Ctx,
    product_ids: Vec<Id>,
    columns: Vec<BulkEditColumn>,
    stock_store_id: &Id,
) -> ApiResult<Vec<BulkEditRow>> {
    let _ = (db, ctx, product_ids, columns, stock_store_id);
    Err(not_built("bulk_edit_rows"))
}

pub(crate) fn validate_bulk_changes(
    db: &Db,
    ctx: &Ctx,
    request: &BulkEditRequest,
) -> ApiResult<Vec<BulkValidationError>> {
    let _ = (db, ctx, request);
    Err(not_built("validate_bulk_changes"))
}

pub(crate) fn save_bulk_changes(
    db: &Db,
    ctx: &Ctx,
    request: BulkEditRequest,
) -> ApiResult<BulkEditBatch> {
    let _ = (db, ctx, request);
    Err(not_built("save_bulk_changes"))
}

pub(crate) fn bulk_set_value(
    db: &Db,
    ctx: &Ctx,
    request: BulkSetRequest,
) -> ApiResult<BulkEditBatch> {
    let _ = (db, ctx, request);
    Err(not_built("bulk_set_value"))
}

pub(crate) fn bulk_edit_batches(
    db: &Db,
    ctx: &Ctx,
    limit: u32,
    offset: u32,
) -> ApiResult<Vec<BulkEditBatch>> {
    let _ = (db, ctx, limit, offset);
    Err(not_built("bulk_edit_batches"))
}

pub(crate) fn bulk_edit_batch(db: &Db, ctx: &Ctx, batch_id: &Id) -> ApiResult<BulkEditBatchDetail> {
    let _ = (db, ctx, batch_id);
    Err(not_built("bulk_edit_batch"))
}

pub(crate) fn plan_bulk_revert(db: &Db, ctx: &Ctx, batch_id: &Id) -> ApiResult<RevertPlan> {
    let _ = (db, ctx, batch_id);
    Err(not_built("plan_bulk_revert"))
}

pub(crate) fn revert_bulk_batch(
    db: &Db,
    ctx: &Ctx,
    batch_id: &Id,
    mode: RevertMode,
) -> ApiResult<BulkEditBatch> {
    let _ = (db, ctx, batch_id, mode);
    Err(not_built("revert_bulk_batch"))
}

pub(crate) fn import_products_run(
    db: &Db,
    ctx: &Ctx,
    csv_path: &str,
    plan: ProductImportPlan,
) -> ApiResult<ProductImportResult> {
    let _ = (db, ctx, csv_path, plan);
    Err(not_built("import_products_run"))
}

pub(crate) fn check_product_import(
    db: &Db,
    ctx: &Ctx,
    csv_path: &str,
    plan: &ProductImportPlan,
) -> ApiResult<ProductImportCheck> {
    let _ = (db, ctx, csv_path, plan);
    Err(not_built("check_product_import"))
}

pub(crate) fn export_products_csv(
    db: &Db,
    ctx: &Ctx,
    path: &str,
    product_ids: Vec<Id>,
    template_only: bool,
) -> ApiResult<u32> {
    let _ = (db, ctx, path, product_ids, template_only);
    Err(not_built("export_products_csv"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::internal;

    #[test]
    fn stock_stores_follow_the_user() {
        let db = Db::open_in_memory().unwrap();
        db.with_tx(|tx| {
            tx.execute_batch(
                "INSERT INTO store(id,name,created_at,updated_at) VALUES('s1','Main store','1','1');
                 INSERT INTO store(id,name,created_at,updated_at) VALUES('s2','Branch','2','2');
                 INSERT INTO store(id,name,created_at,updated_at) VALUES('s3','Godown','3','3');
                 INSERT INTO user(id,name,username,password_hash,pin_hash,role,created_at,updated_at) VALUES('u1','Asha','asha','x','x','Owner','t','t');
                 INSERT INTO user(id,name,username,password_hash,pin_hash,role,created_at,updated_at) VALUES('u2','Mona','mona','x','x','Manager','t','t');
                 INSERT INTO user(id,name,username,password_hash,pin_hash,role,created_at,updated_at) VALUES('u3','Ravi','ravi','x','x','Cashier','t','t');
                 INSERT INTO user_store(id,user_id,store_id,created_at,updated_at) VALUES('us1','u2','s3','t','t');",
            )
            .map_err(internal)
        })
        .unwrap();
        let ctx = |user: &str, store: &str| Ctx {
            user_id: user.into(),
            store_id: store.into(),
            register_id: None,
        };
        let ids = |c: Ctx| -> Vec<String> {
            bulk_stock_stores(&db, &c)
                .unwrap()
                .into_iter()
                .map(|s| s.id)
                .collect()
        };
        assert_eq!(ids(ctx("u1", "s2")), vec!["s2", "s1", "s3"]);
        assert_eq!(ids(ctx("u2", "s1")), vec!["s1", "s3"]);
        assert!(matches!(
            bulk_stock_stores(&db, &ctx("u3", "s1")),
            Err(ApiError::PermissionDenied(_))
        ));
        assert_eq!(
            save_bulk_changes(&db, &ctx("u1", "s1"), BulkEditRequest::default()),
            Err(ApiError::NotImplemented)
        );
    }
}
