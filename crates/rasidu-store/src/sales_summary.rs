//! Sales totals and the payment split of one store for a period. The rules are the same as in the dashboard:
//! a bill counts on its bill date, a return counts on its return date, and a cancelled bill does not count.
use crate::admin::date_bounds;
use crate::db::{internal, query_all, require_perm, Db};
use rasidu_api::*;
use rasidu_core::perm;
use rusqlite::params;

pub(crate) fn sales_summary(db: &Db, ctx: &Ctx, from: &str, to: &str) -> ApiResult<SalesSummary> {
    let (from, to) = date_bounds(from, to);
    db.with_conn(|conn| {
        require_perm(conn, ctx, perm::REPORTS_VIEW)?;
        let p = params![ctx.store_id, from, to];
        let (bill_count, sales_total, discount_total, tax_total) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(grand_total), 0), COALESCE(SUM(discount_total), 0), COALESCE(SUM(tax_total), 0)
                 FROM sale WHERE status = 'POSTED' AND store_id = ?1 AND bill_date >= ?2 AND bill_date <= ?3",
                p,
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(internal)?;
        let (return_count, returns_total) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(total), 0) FROM sale_return WHERE store_id = ?1
                 AND COALESCE(NULLIF(return_date, ''), substr(at, 1, 10)) >= ?2
                 AND COALESCE(NULLIF(return_date, ''), substr(at, 1, 10)) <= ?3",
                p,
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(internal)?;
        let payments = query_all(
            conn,
            "SELECT p.mode, SUM(p.amount) FROM payment p JOIN sale s ON s.id = p.sale_id
             WHERE p.kind = 'SALE' AND s.status = 'POSTED' AND s.store_id = ?1 AND s.bill_date >= ?2 AND s.bill_date <= ?3
             GROUP BY p.mode HAVING SUM(p.amount) <> 0 ORDER BY 2 DESC",
            p,
            |r| Ok((crate::reports::parse_mode(&r.get::<_, String>(0)?), r.get(1)?)),
        )?;
        Ok(SalesSummary {
            bill_count,
            sales_total,
            discount_total,
            tax_total,
            returns_total,
            return_count,
            payments,
        })
    })
}
