//! Onboarding, login, PIN quick-switch, and session start.

use rasidu_api::*;
use slint::ComponentHandle;

use crate::app::{self, bg, err_text, row, with};
use crate::{AppWindow, Auth, Shell, Theme};

pub fn wire(ui: &AppWindow) {
    let auth = ui.global::<Auth>();
    let weak = ui.as_weak();
    auth.on_onboard(
        move |org, profile, store, state, gstin, owner, user, pass, pin, demo| {
            let Some(ui) = weak.upgrade() else { return };
            let a = ui.global::<Auth>();
            let state = state.trim().to_string();
            let pin = pin.trim().to_string();
            let problem = if org.trim().is_empty()
                || store.trim().is_empty()
                || owner.trim().is_empty()
                || user.trim().is_empty()
            {
                Some("Fill in the business name, store name, owner name and username.")
            } else if state.len() != 2 || !state.chars().all(|c| c.is_ascii_digit()) {
                Some("The GST state code has 2 digits. Example: 36.")
            } else if !gstin.trim().is_empty() && gstin.trim().len() != 15 {
                Some("A GSTIN has 15 characters.")
            } else if pass.len() < 4 {
                Some("The password must have 4 characters or more.")
            } else if !(4..=6).contains(&pin.len()) || !pin.chars().all(|c| c.is_ascii_digit()) {
                Some("The PIN has 4 to 6 digits.")
            } else {
                None
            };
            if let Some(p) = problem {
                a.set_error(p.into());
                return;
            }
            let input = OnboardingInput {
                org_name: org.trim().to_string(),
                profile: match profile.as_str() {
                    "Grocery" => BusinessProfile::Grocery,
                    "Pharmacy" => BusinessProfile::Pharmacy,
                    _ => BusinessProfile::General,
                },
                store: Store {
                    name: store.trim().to_string(),
                    state_code: state,
                    gstin: gstin.trim().to_uppercase(),
                    is_active: true,
                    ..Store::default()
                },
                owner_name: owner.trim().to_string(),
                owner_username: user.trim().to_string(),
                owner_password: pass.to_string(),
                owner_pin: pin,
                load_demo_data: demo,
            };
            a.set_error("".into());
            a.set_busy(true);
            bg(move |b| b.onboard(input), session_result);
        },
    );
    let weak = ui.as_weak();
    auth.on_login(move |user, pass| {
        let Some(ui) = weak.upgrade() else { return };
        let a = ui.global::<Auth>();
        if user.trim().is_empty() || pass.is_empty() {
            a.set_error("Enter the username and the password.".into());
            return;
        }
        a.set_error("".into());
        a.set_busy(true);
        let (user, pass) = (user.trim().to_string(), pass.to_string());
        bg(move |b| b.login(&user, &pass), session_result);
    });
    let weak = ui.as_weak();
    auth.on_login_pin(move |user_id, pin| {
        let Some(ui) = weak.upgrade() else { return };
        let a = ui.global::<Auth>();
        a.set_error("".into());
        a.set_busy(true);
        let (user_id, pin) = (user_id.to_string(), pin.trim().to_string());
        bg(move |b| b.login_pin(&user_id, &pin), session_result);
    });

    let shell = ui.global::<Shell>();
    let weak = ui.as_weak();
    shell.on_logout(move || {
        let Some(ui) = weak.upgrade() else { return };
        // Unsaved changes in the bulk edit table ask Save, Discard or Stay first.
        if crate::screens::bulk_edit::stop_session_change(&ui, false) {
            return;
        }
        with(|s| {
            s.session = None;
            s.cart.clear();
            s.preview = None;
            s.exchange_credit = None;
        });
        crate::checkout::render(&ui);
        show_login(&ui);
    });
    let weak = ui.as_weak();
    shell.on_toggle_theme(move || {
        let Some(ui) = weak.upgrade() else { return };
        let dark = ui.global::<Theme>().get_dark();
        crate::shell::update_prefs(&ui, |p| {
            p.theme = if dark { "light".into() } else { "dark".into() }
        });
    });
}

/// Decides the first screen: onboarding or login.
pub fn start(ui: &AppWindow) {
    ui.global::<Shell>().set_view("loading".into());
    bg(
        |b| b.is_onboarded(),
        |ui, r| match r {
            Ok(true) => {
                show_login(ui);
                #[cfg(debug_assertions)]
                dev_login();
            }
            Ok(false) => {
                ui.global::<Shell>().set_view("onboarding".into());
                #[cfg(debug_assertions)]
                dev_onboard();
            }
            Err(e) => {
                let sh = ui.global::<Shell>();
                sh.set_fatal_text(format!("The database is not ready. {}", err_text(&e)).into());
                sh.set_view("fatal".into());
            }
        },
    );
}

fn show_login(ui: &AppWindow) {
    let a = ui.global::<Auth>();
    a.set_busy(false);
    a.set_error("".into());
    ui.global::<Shell>().set_modal("".into());
    ui.global::<Shell>().set_view("login".into());
    bg(
        |b| b.users(),
        |ui, r| {
            let users: Vec<_> = r
                .unwrap_or_default()
                .iter()
                .filter(|u| u.is_active && u.has_pin)
                .take(6)
                .map(|u| row(&u.id, &[u.name.as_str()], 0))
                .collect();
            ui.global::<Auth>().set_users(app::model(users));
        },
    );
}

fn session_result(ui: &AppWindow, r: ApiResult<Session>) {
    let a = ui.global::<Auth>();
    a.set_busy(false);
    match r {
        Ok(session) => enter(ui, session),
        Err(e) => a.set_error(err_text(&e).into()),
    }
}

/// Loads the store, register, settings and shift. Then shows the main view.
pub(crate) fn enter(_ui: &AppWindow, session: Session) {
    let user = session.user.clone();
    bg(
        move |b| {
            let stores = b.stores().unwrap_or_default();
            let store = stores
                .iter()
                .find(|s| {
                    s.is_active && (user.store_ids.is_empty() || user.store_ids.contains(&s.id))
                })
                .or_else(|| stores.first())
                .cloned();
            let store_id = store.as_ref().map(|s| s.id.clone()).unwrap_or_default();
            let register_id = b
                .registers(&store_id)
                .ok()
                .and_then(|r| r.into_iter().find(|r| r.is_active))
                .map(|r| r.id);
            let ctx = Ctx {
                user_id: user.id.clone(),
                store_id,
                register_id,
            };
            let settings = b.settings().unwrap_or_default();
            let shift = b.current_shift(&ctx).ok().flatten();
            (ctx, store, settings, shift)
        },
        move |ui, (ctx, store, settings, shift)| {
            let sh = ui.global::<Shell>();
            sh.set_user_name(session.user.name.as_str().into());
            sh.set_user_role(rasidu_core::perm::role_name(session.user.role).into());
            sh.set_store_name(
                store
                    .as_ref()
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| settings.org_name.clone())
                    .into(),
            );
            with(|s| {
                s.session = Some(session);
                s.ctx = ctx;
                s.store = store;
                s.settings = settings;
                s.cart.clear();
                s.preview = None;
                // Restore the bill that was open when the app stopped.
                if let Some(cart) = crate::cart::load_cart(&app::data_dir(), &s.ctx.store_id) {
                    s.cart = cart;
                }
            });
            if with(|s| !s.cart.is_empty()) {
                crate::checkout::cart_changed(ui);
                app::toast(ui, "The open bill is back. Press F12 to continue.", 0);
            }
            set_shift(ui, shift);
            crate::forms::refresh_sync_badge(ui);
            sh.set_view("main".into());
            let first = if cfg!(debug_assertions) {
                std::env::var("RASIDU_DEV_PAGE").unwrap_or_default()
            } else {
                String::new()
            };
            crate::shell::refresh_nav(ui);
            crate::shell_menu::refresh_stores(ui);
            crate::shell_menu::refresh_user_menu(ui);
            let first = if first.is_empty() || !crate::shell::can_open(&first) {
                "home".to_string()
            } else {
                first
            };
            crate::shell::navigate(ui, &first);
            ui.invoke_refocus();
            #[cfg(debug_assertions)]
            crate::dev::start(ui);
        },
    );
}

/// Stores the shift and updates the top bar.
pub fn set_shift(ui: &AppWindow, shift: Option<Shift>) {
    let sh = ui.global::<Shell>();
    let open = shift
        .as_ref()
        .map(|s| s.closed_at.is_none())
        .unwrap_or(false);
    sh.set_shift_open(open);
    sh.set_shift_text(
        match &shift {
            Some(s) if open => format!("Shift open · {}", s.register_name),
            _ => "No shift".to_string(),
        }
        .into(),
    );
    with(|s| s.shift = if open { shift } else { None });
}

/// Debug builds only: `RASIDU_DEV_LOGIN=user:password` signs in at the start.
/// This is for restart checks (the open bill comes back). Release builds do not have this code.
#[cfg(debug_assertions)]
fn dev_login() {
    let Ok(text) = std::env::var("RASIDU_DEV_LOGIN") else {
        return;
    };
    if let Some((user, pass)) = text.split_once(':') {
        let (user, pass) = (user.to_string(), pass.to_string());
        bg(move |b| b.login(&user, &pass), session_result);
    }
}

/// Debug builds only: `RASIDU_DEV_ONBOARD=1` makes a demo shop and signs in.
/// This is for screenshots and smoke tests. Release builds do not have this code.
#[cfg(debug_assertions)]
fn dev_onboard() {
    if std::env::var("RASIDU_DEV_ONBOARD").as_deref() != Ok("1") {
        return;
    }
    let input = OnboardingInput {
        org_name: "Demo Stores".into(),
        profile: BusinessProfile::Pharmacy,
        store: Store {
            name: "Main store".into(),
            state_code: "36".into(),
            is_active: true,
            ..Store::default()
        },
        owner_name: "Asha".into(),
        owner_username: "owner".into(),
        owner_password: "secret1".into(),
        owner_pin: "1234".into(),
        load_demo_data: true,
    };
    bg(move |b| b.onboard(input), session_result);
}
