//! Owner: agent S1. Keep the function names and signatures: `lib.rs` calls them.
#![allow(unused_variables, unused_imports)]
use crate::db::Db;
use rasidu_api::*;

pub(crate) fn is_onboarded(db: &Db) -> ApiResult<bool> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn onboard(db: &Db, input: OnboardingInput) -> ApiResult<Session> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn login(db: &Db, username: &str, password: &str) -> ApiResult<Session> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn login_pin(db: &Db, user_id: &Id, pin: &str) -> ApiResult<Session> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn verify_manager_pin(db: &Db, store_id: &Id, pin: &str) -> ApiResult<User> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn settings(db: &Db) -> ApiResult<OrgSettings> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_settings(db: &Db, ctx: &Ctx, settings: OrgSettings) -> ApiResult<()> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn stores(db: &Db) -> ApiResult<Vec<Store>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_store(db: &Db, ctx: &Ctx, store: Store) -> ApiResult<Store> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn registers(db: &Db, store_id: &Id) -> ApiResult<Vec<Register>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_register(db: &Db, ctx: &Ctx, register: Register) -> ApiResult<Register> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn users(db: &Db) -> ApiResult<Vec<User>> {
    Err(ApiError::NotImplemented)
}

pub(crate) fn save_user(db: &Db, ctx: &Ctx, user: UserInput) -> ApiResult<User> {
    Err(ApiError::NotImplemented)
}
