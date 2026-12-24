//! Permission matrix by role (spec section 2).
use rasidu_api::RoleKind;

pub const SALE_CREATE: &str = "sale.create";
pub const SALE_DISCOUNT_OVER_LIMIT: &str = "sale.discount_over_limit";
pub const SALE_RETURN: &str = "sale.return";
pub const SALE_VOID: &str = "sale.void";
pub const COST_VIEW: &str = "cost.view";
pub const CATALOG_VIEW: &str = "catalog.view";
pub const CATALOG_EDIT: &str = "catalog.edit";
pub const PURCHASE_VIEW: &str = "purchase.view";
pub const PURCHASE_EDIT: &str = "purchase.edit";
pub const STOCK_VIEW: &str = "stock.view";
pub const STOCK_ADJUST: &str = "stock.adjust";
pub const SHIFT_USE: &str = "shift.use";
pub const SHIFT_APPROVE: &str = "shift.approve";
pub const PARTY_EDIT: &str = "party.edit";
pub const REPORTS_VIEW: &str = "reports.view";
pub const REPORTS_ALL_STORES: &str = "reports.all_stores";
pub const ADMIN_MANAGE: &str = "admin.manage";
pub const INTEGRATIONS_MANAGE: &str = "integrations.manage";
/// Design store locations and map products to bins. Default: owner and manager.
pub const LOCATION_MANAGE: &str = "location.manage";
/// Edit a bill of a different user or of a closed shift. Default: owner and manager.
pub const SALE_EDIT_ANY: &str = "sale.edit_any";
/// Bulk edit of products, the bulk edit history, and revert. Default: the roles with `catalog.edit`.
/// On hand cells also need `stock.adjust`.
pub const CATALOG_BULK_EDIT: &str = "catalog.bulk_edit";

const ALL: &[&str] = &[
    SALE_CREATE,
    SALE_DISCOUNT_OVER_LIMIT,
    SALE_RETURN,
    SALE_VOID,
    COST_VIEW,
    CATALOG_VIEW,
    CATALOG_EDIT,
    PURCHASE_VIEW,
    PURCHASE_EDIT,
    STOCK_VIEW,
    STOCK_ADJUST,
    SHIFT_USE,
    SHIFT_APPROVE,
    PARTY_EDIT,
    REPORTS_VIEW,
    REPORTS_ALL_STORES,
    ADMIN_MANAGE,
    INTEGRATIONS_MANAGE,
    LOCATION_MANAGE,
    SALE_EDIT_ANY,
    CATALOG_BULK_EDIT,
];
const MANAGER: &[&str] = &[
    SALE_CREATE,
    SALE_DISCOUNT_OVER_LIMIT,
    SALE_RETURN,
    SALE_VOID,
    COST_VIEW,
    CATALOG_VIEW,
    CATALOG_EDIT,
    PURCHASE_VIEW,
    PURCHASE_EDIT,
    STOCK_VIEW,
    STOCK_ADJUST,
    SHIFT_USE,
    SHIFT_APPROVE,
    PARTY_EDIT,
    REPORTS_VIEW,
    LOCATION_MANAGE,
    SALE_EDIT_ANY,
    CATALOG_BULK_EDIT,
];
const CASHIER: &[&str] = &[
    SALE_CREATE,
    SALE_RETURN,
    CATALOG_VIEW,
    STOCK_VIEW,
    SHIFT_USE,
    PARTY_EDIT,
    REPORTS_VIEW,
];
const ACCOUNTANT: &[&str] = &[
    COST_VIEW,
    CATALOG_VIEW,
    PURCHASE_VIEW,
    STOCK_VIEW,
    REPORTS_VIEW,
    REPORTS_ALL_STORES,
];

/// Returns the permissions of a role.
pub fn permissions(role: RoleKind) -> &'static [&'static str] {
    match role {
        RoleKind::Owner => ALL,
        RoleKind::Manager => MANAGER,
        RoleKind::Cashier => CASHIER,
        RoleKind::Accountant => ACCOUNTANT,
    }
}

/// Returns true when the role has the permission.
pub fn has_permission(role: RoleKind, perm: &str) -> bool {
    permissions(role).contains(&perm)
}

/// Stored name of a role.
pub fn role_name(role: RoleKind) -> &'static str {
    match role {
        RoleKind::Owner => "Owner",
        RoleKind::Manager => "Manager",
        RoleKind::Cashier => "Cashier",
        RoleKind::Accountant => "Accountant",
    }
}

/// Parses a stored role name. An unknown name gives the role with the fewest rights.
pub fn parse_role(s: &str) -> RoleKind {
    match s {
        "Owner" => RoleKind::Owner,
        "Manager" => RoleKind::Manager,
        "Accountant" => RoleKind::Accountant,
        _ => RoleKind::Cashier,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matrix() {
        assert!(has_permission(RoleKind::Owner, ADMIN_MANAGE));
        for perm in [SALE_EDIT_ANY, LOCATION_MANAGE, CATALOG_BULK_EDIT] {
            assert!(
                has_permission(RoleKind::Owner, perm) && has_permission(RoleKind::Manager, perm)
            );
            assert!(
                !has_permission(RoleKind::Cashier, perm)
                    && !has_permission(RoleKind::Accountant, perm)
            );
        }
        assert!(!has_permission(RoleKind::Manager, ADMIN_MANAGE));
        assert!(has_permission(RoleKind::Manager, SALE_VOID));
        assert!(!has_permission(RoleKind::Cashier, SALE_VOID));
        assert!(!has_permission(RoleKind::Cashier, PURCHASE_EDIT));
        assert!(!has_permission(RoleKind::Accountant, SALE_CREATE));
        assert!(has_permission(RoleKind::Accountant, COST_VIEW));
        // Bulk edit goes to each role that can edit the catalog.
        for role in [
            RoleKind::Owner,
            RoleKind::Manager,
            RoleKind::Cashier,
            RoleKind::Accountant,
        ] {
            assert_eq!(
                has_permission(role, CATALOG_BULK_EDIT),
                has_permission(role, CATALOG_EDIT)
            );
        }
        assert_eq!(parse_role(role_name(RoleKind::Manager)), RoleKind::Manager);
    }
}
