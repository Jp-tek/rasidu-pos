//! Permission checks for the Cashier role. The UI hides each action that this role must not do.
//! The UI and the handlers use `app::can`, so the test sets a Cashier session and asks the same predicate.

use rasidu_api::{RoleKind, Session, User};
use rasidu_core::perm;

use crate::app::{can, with};
use crate::shell;
use crate::shell_menu::static_commands;

fn sign_in_as(role: RoleKind) {
    let permissions = perm::permissions(role)
        .iter()
        .map(|p| p.to_string())
        .collect();
    with(|s| {
        s.session = Some(Session {
            user: User {
                name: "Test".into(),
                role,
                ..User::default()
            },
            permissions,
        })
    });
}

#[test]
fn cashier_cannot_do_the_hidden_actions() {
    sign_in_as(RoleKind::Cashier);
    // Products: no cost or margin column, no edit, no import.
    assert!(!can(perm::COST_VIEW));
    assert!(!can(perm::CATALOG_EDIT));
    assert!(!can(perm::ADMIN_MANAGE));
    // Bills: no void, no edit of the bill of a different user.
    assert!(!can(perm::SALE_VOID));
    assert!(!can(perm::SALE_EDIT_ANY));
    // Stock, buying, locations, shift approval, sync.
    assert!(!can(perm::STOCK_ADJUST));
    assert!(!can(perm::PURCHASE_EDIT));
    assert!(!can(perm::LOCATION_MANAGE));
    assert!(!can(perm::SHIFT_APPROVE));
    assert!(!can(perm::INTEGRATIONS_MANAGE));
    assert!(!can(perm::REPORTS_ALL_STORES));
    // The Cashier can sell, return, and use the shift.
    assert!(can(perm::SALE_CREATE) && can(perm::SALE_RETURN) && can(perm::SHIFT_USE));
}

#[test]
fn cashier_screens_and_commands_follow_the_role() {
    sign_in_as(RoleKind::Cashier);
    assert!(shell::can_open("sell") && shell::can_open("bills") && shell::can_open("home"));
    assert!(!shell::can_open("purchases") && !shell::can_open("stock_take"));
    let ids: Vec<String> = static_commands("", |p| p.map(can).unwrap_or(true))
        .into_iter()
        .map(|c| c.0)
        .collect();
    assert!(ids.contains(&"act:new-bill".to_string()));
    assert!(!ids.contains(&"act:new-product".to_string()));
    assert!(!ids.contains(&"act:new-purchase".to_string()));
    assert!(!ids.contains(&"go:purchases".to_string()));
}

#[test]
fn cashier_sees_no_admin_section_in_settings() {
    let sections = crate::screens::settings::find_sections("", false);
    let ids: Vec<&str> = sections.iter().map(|s| s.id).collect();
    assert_eq!(ids, vec!["printers", "appearance", "about"]);
    // The owner sees all sections.
    assert!(crate::screens::settings::find_sections("", true).len() > ids.len());
}

#[test]
fn owner_keeps_each_action() {
    sign_in_as(RoleKind::Owner);
    for p in [
        perm::COST_VIEW,
        perm::SALE_VOID,
        perm::ADMIN_MANAGE,
        perm::SALE_EDIT_ANY,
    ] {
        assert!(can(p), "owner lacks {p}");
    }
}

#[test]
fn cashier_cannot_bulk_edit_or_change_custom_fields() {
    sign_in_as(RoleKind::Cashier);
    assert!(!can(perm::CATALOG_BULK_EDIT));
    // The selection column, the bar and the history stay hidden; the settings list has no custom fields.
    let ids: Vec<&str> = crate::screens::settings::find_sections_for(
        "",
        can(perm::ADMIN_MANAGE),
        can(perm::CATALOG_EDIT),
    )
    .iter()
    .map(|s| s.id)
    .collect();
    assert_eq!(ids, vec!["printers", "appearance", "about"]);
}

#[test]
fn manager_bulk_edits_and_sees_custom_fields() {
    sign_in_as(RoleKind::Manager);
    assert!(can(perm::CATALOG_BULK_EDIT));
    assert!(can(perm::CATALOG_EDIT));
    assert!(!can(perm::ADMIN_MANAGE));
    let ids: Vec<&str> = crate::screens::settings::find_sections_for(
        "",
        can(perm::ADMIN_MANAGE),
        can(perm::CATALOG_EDIT),
    )
    .iter()
    .map(|s| s.id)
    .collect();
    assert!(ids.contains(&"custom_fields"), "{ids:?}");
    assert!(!ids.contains(&"users"));
}
