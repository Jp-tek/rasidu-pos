//! Owner: agent S2. Keep the function names and signatures: `lib.rs` calls them.
#![allow(unused_variables, unused_imports)]
use crate::db::Db;
use rasidu_api::*;

pub(crate) fn offers(db: &Db) -> ApiResult<Vec<Offer>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_offer(db: &Db, ctx: &Ctx, offer: Offer) -> ApiResult<Offer> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn price_lists(db: &Db) -> ApiResult<Vec<PriceList>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_price_list(db: &Db, ctx: &Ctx, list: PriceList) -> ApiResult<PriceList> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn price_list_items(db: &Db, list_id: &Id) -> ApiResult<Vec<PriceListItem>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn set_price_list_item(db: &Db, ctx: &Ctx, list_id: &Id, product_id: &Id, price: Option<Micros>) -> ApiResult<()> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn coupons(db: &Db) -> ApiResult<Vec<Coupon>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_coupon(db: &Db, ctx: &Ctx, coupon: Coupon) -> ApiResult<Coupon> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn gift_vouchers(db: &Db) -> ApiResult<Vec<GiftVoucher>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn issue_gift_voucher(db: &Db, ctx: &Ctx, code: &str, amount: Micros) -> ApiResult<GiftVoucher> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn loyalty_settings(db: &Db) -> ApiResult<LoyaltySettings> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_loyalty_settings(db: &Db, ctx: &Ctx, settings: LoyaltySettings) -> ApiResult<()> {
    Err(ApiError::NotImplemented)
}
