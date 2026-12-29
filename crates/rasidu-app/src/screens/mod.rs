//! SHARED FILE (append-only). Read docs/UI_CONVENTIONS.md, section "Shared files", before you edit.
//!
//! Screen registry. To register a screen, add ONE line with the module name to the list below.
//! The module is `src/screens/<name>.rs`. It has `pub fn init(ui: &AppWindow)`.
//! The name is also the screen id in the navigation catalogue (`src/shell.rs`, `NAV`).
//! Then add the two lines in `ui/main.slint`. Do not change other lines in this file.

use crate::AppWindow;

macro_rules! screens {
    ($($name:ident,)*) => {
        $(pub mod $name;)*

        /// Ids of the screens that have their own Slint file and controller.
        pub const BUILT: &[&str] = &[$(stringify!($name)),*];

        /// Wires the callbacks of all screens. `main` calls this one time.
        pub fn init_all(ui: &AppWindow) {
            $($name::init(ui);)*
        }
    };
}

// --- screens: one line for each screen, in alphabetical order ---
screens! {
    bills,
    customers,
    expiry_returns,
    home,
    inventory,
    labels,
    locations,
    offers,
    products,
    purchase_orders,
    purchases,
    reorder,
    reports,
    settings,
    shift,
    stock_take,
    suppliers,
}

// --- sub-views: modules without their own navigation entry. The owner screen calls their `init`. ---
pub mod bulk_edit;
pub mod bulk_grid;
pub mod bulk_history;
pub mod custom_fields;
pub mod product_import;
pub mod product_photos;
pub mod products_bulk;
pub mod purchase_import;
