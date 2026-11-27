//! Owner: agent S1. Keep the function names and signatures: `lib.rs` calls them.
#![allow(unused_variables, unused_imports)]
use crate::db::Db;
use rasidu_api::*;

pub(crate) fn categories(db: &Db) -> ApiResult<Vec<Category>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_category(db: &Db, ctx: &Ctx, category: Category) -> ApiResult<Category> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn brands(db: &Db) -> ApiResult<Vec<Brand>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_brand(db: &Db, ctx: &Ctx, brand: Brand) -> ApiResult<Brand> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn tax_rates(db: &Db) -> ApiResult<Vec<TaxRate>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_tax_rate(db: &Db, ctx: &Ctx, rate: TaxRate) -> ApiResult<TaxRate> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn search_products(db: &Db, ctx: &Ctx, query: &str, limit: u32, offset: u32) -> ApiResult<Vec<Product>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn product(db: &Db, ctx: &Ctx, id: &Id) -> ApiResult<Product> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_product(db: &Db, ctx: &Ctx, product: Product) -> ApiResult<Product> {
    Err(ApiError::NotImplemented)
}
