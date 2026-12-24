//! Settings > Custom fields: the list of the custom fields of products, the order, activate and
//! deactivate, and the Add / Edit field dialog. Needs `catalog.edit` to change; all users can see it.

use std::cell::RefCell;

use rasidu_api::*;
use rasidu_core::perm;
use slint::ComponentHandle;

use super::purchases::kit;
use crate::app::{bg, can, err_text, model, toast, toast_err};
use crate::{AppWindow, CfRow, CustomFieldsState};

/// The text of a field type in the list.
pub fn type_text(d: &CustomFieldDef) -> String {
    match d.field_type {
        CustomFieldType::Text => "Text".into(),
        CustomFieldType::Number if d.unit.trim().is_empty() => "Number".into(),
        CustomFieldType::Number => format!("Number ({})", d.unit.trim()),
        CustomFieldType::Date => "Date".into(),
        CustomFieldType::YesNo => "Yes / No".into(),
    }
}

/// The values of the dialog as text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DialogText {
    pub label: String,
    /// The key of a new field without "custom." ("warranty"). A field that exists keeps its key.
    pub key: String,
    pub field_type: String,
    pub unit: String,
    pub decimals: String,
    pub searchable: bool,
    pub pick: bool,
    pub list: bool,
}

/// Errors of the dialog: (label, unit). Empty = good.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DialogErrors {
    pub label: String,
    pub key: String,
    pub unit: String,
}

/// The key preview under the label.
pub fn key_text(label: &str, existing_key: &str) -> String {
    if !existing_key.is_empty() {
        return format!("Key: {existing_key}. The key does not change.");
    }
    let key = rasidu_core::custom::key_from_label(label);
    if label.trim().is_empty() || key.len() <= CUSTOM_KEY_PREFIX.len() {
        "The key is made from the label. Imports and exports use it.".into()
    } else {
        format!("Key: {key}. Imports and exports use it. It does not change later.")
    }
}

/// The key (without "custom.") that a new field gets from its label. A key that a different field has gets
/// "_2", "_3", .... A label with no a-z or 0-9 letters (for example "रंग") gives "field", "field_2", ....
pub fn suggested_key(label: &str, others: &[CustomFieldDef]) -> String {
    let base = rasidu_core::custom::key_from_label(label);
    let used = |k: &str| others.iter().any(|d| d.key == k);
    let mut key = base.clone();
    let mut n = 2;
    while used(&key) {
        key = format!("{base}_{n}");
        n += 1;
    }
    key.trim_start_matches(CUSTOM_KEY_PREFIX).to_string()
}

/// The note under "Show as a column in the products list", and true when the list is full (this field does
/// not show as a column). `others` = all fields; `own_id` = the field of the dialog ("" for a new field).
pub fn list_note(others: &[CustomFieldDef], own_id: &str) -> (String, bool) {
    let max = super::products_bulk::MAX_LIST_COLUMNS;
    let mut shown: Vec<&CustomFieldDef> = others
        .iter()
        .filter(|d| d.is_active && d.show_in_list)
        .collect();
    shown.sort_by_key(|d| d.sort_order);
    // A field that exists keeps its place in the order; a new field comes last.
    let own_order = others
        .iter()
        .find(|d| d.id == own_id && !own_id.is_empty())
        .map(|d| d.sort_order)
        .unwrap_or(i32::MAX);
    let before = shown
        .iter()
        .filter(|d| d.id != own_id && d.sort_order < own_order)
        .count();
    if before >= max {
        let fix = if own_id.is_empty() {
            "Stop \"Show as a column\" on one of them, or move this field up after you add it."
        } else {
            "Move this field up, or stop \"Show as a column\" on one of them."
        };
        (
            format!(
                "The products list shows {max} custom columns at most, in the order of this list. {before} fields \
                 before this one show as columns, so this field does not show. {fix}"
            ),
            true,
        )
    } else {
        (
            format!(
                "The products list shows {max} custom columns at most, in the order of this list."
            ),
            false,
        )
    }
}

/// Checks the dialog and makes the definition. `base` is the field to change, or a default for a new field.
pub fn build_def(
    base: &CustomFieldDef,
    t: &DialogText,
    others: &[CustomFieldDef],
) -> Result<CustomFieldDef, DialogErrors> {
    let mut e = DialogErrors::default();
    let label = t.label.trim();
    if label.is_empty() {
        e.label = "Enter a label.".into();
    } else if label.chars().count() > 60 {
        e.label = "Use 60 characters or fewer.".into();
    } else if others
        .iter()
        .any(|d| d.id != base.id && d.label.trim().eq_ignore_ascii_case(label))
    {
        e.label = "A field with this label exists.".into();
    }
    let mut key = base.key.clone();
    if base.id.is_empty() {
        let slug = t.key.trim().to_lowercase();
        key = format!("{CUSTOM_KEY_PREFIX}{slug}");
        if slug.is_empty() {
            e.key = "Enter a key. Example: warranty".into();
        } else if !rasidu_core::custom::is_valid_key(&key) {
            e.key = "Use a to z, 0 to 9 and _ only, 40 characters or fewer. Example: launch_date"
                .into();
        } else if others.iter().any(|d| d.key == key) {
            e.key = format!("The key {key} is in use. Change the key.");
        }
    }
    let field_type = CustomFieldType::parse(&t.field_type).unwrap_or_default();
    if field_type == CustomFieldType::Number && t.unit.trim().chars().count() > 20 {
        e.unit = "Use 20 characters or fewer.".into();
    }
    if e != DialogErrors::default() {
        return Err(e);
    }
    let number = field_type == CustomFieldType::Number;
    Ok(CustomFieldDef {
        label: label.to_string(),
        field_type,
        unit: if number {
            t.unit.trim().to_string()
        } else {
            String::new()
        },
        decimals: if number {
            t.decimals
                .trim()
                .parse::<u8>()
                .unwrap_or(0)
                .min(rasidu_core::custom::MAX_DECIMALS)
        } else {
            0
        },
        searchable: t.searchable && field_type.can_search(),
        show_in_pick: t.pick,
        show_in_list: t.list,
        is_active: if base.id.is_empty() {
            true
        } else {
            base.is_active
        },
        key,
        ..base.clone()
    })
}

/// The ids in the new order after a move of row `i` up (-1) or down (+1). `None` = no move.
pub fn moved(ids: &[Id], i: usize, dir: i32) -> Option<Vec<Id>> {
    let j = i as i64 + dir as i64;
    if i >= ids.len() || j < 0 || j as usize >= ids.len() {
        return None;
    }
    let mut v = ids.to_vec();
    v.swap(i, j as usize);
    Some(v)
}

fn row(d: &CustomFieldDef) -> CfRow {
    CfRow {
        id: d.id.as_str().into(),
        label: d.label.as_str().into(),
        key: d.key.as_str().into(),
        kind: type_text(d).into(),
        searchable: d.searchable,
        pick: d.show_in_pick,
        in_list: d.show_in_list,
        used: kit::count(d.used_by as usize, "product", "products").into(),
        active: d.is_active,
    }
}

#[derive(Default)]
struct St {
    list: Vec<CustomFieldDef>,
    /// The field in the dialog. Empty id = new field.
    base: CustomFieldDef,
    /// A new field: the key follows the label until the user types in the key input.
    key_typed: bool,
}

thread_local! {
    static ST: RefCell<St> = RefCell::new(St::default());
}

fn st<R>(f: impl FnOnce(&mut St) -> R) -> R {
    ST.with(|s| f(&mut s.borrow_mut()))
}

/// Settings calls this when the section opens.
pub fn show(ui: &AppWindow) {
    let g = ui.global::<CustomFieldsState>();
    g.set_can_edit(can(perm::CATALOG_EDIT));
    g.set_loading(true);
    g.set_error("".into());
    bg(
        |b| b.custom_fields(true),
        |ui, r| {
            let g = ui.global::<CustomFieldsState>();
            g.set_loading(false);
            match r {
                Ok(mut list) => {
                    list.sort_by_key(|d| (d.sort_order, d.label.to_lowercase()));
                    g.set_rows(model(list.iter().map(row).collect()));
                    st(|s| s.list = list);
                }
                Err(e) => {
                    g.set_rows(model(vec![]));
                    g.set_error(match e {
                        ApiError::NotImplemented => {
                            "Custom fields are not available yet in this version.".into()
                        }
                        e => err_text(&e).into(),
                    });
                }
            }
        },
    );
}

fn open_dialog(ui: &AppWindow, index: Option<usize>) {
    if !can(perm::CATALOG_EDIT) {
        toast(
            ui,
            "You do not have the permission to change custom fields.",
            2,
        );
        return;
    }
    let base = match index {
        Some(i) => match st(|s| s.list.get(i).cloned()) {
            Some(d) => d,
            None => return,
        },
        None => CustomFieldDef {
            is_active: true,
            show_in_list: false,
            ..CustomFieldDef::default()
        },
    };
    let g = ui.global::<CustomFieldsState>();
    let new = base.id.is_empty();
    g.set_d_title(if new {
        "Add custom field".into()
    } else {
        format!("Edit {}", base.label).into()
    });
    g.set_d_save_text(if new {
        "Add field".into()
    } else {
        "Save field".into()
    });
    g.set_d_label(base.label.as_str().into());
    g.set_d_key(key_text(&base.label, &base.key).into());
    g.set_d_key_editable(new);
    let others = st(|s| s.list.clone());
    g.set_d_key_input(
        if new {
            suggested_key(&base.label, &others)
        } else {
            String::new()
        }
        .into(),
    );
    g.set_d_err_key("".into());
    let (note, full) = list_note(&others, &base.id);
    g.set_d_list_note(note.into());
    g.set_d_list_full(full);
    g.set_d_type(base.field_type.as_str().into());
    let locked = !new && base.used_by > 0;
    g.set_d_type_locked(locked);
    g.set_d_locked_note(if locked {
        format!(
            "The type cannot change: {} have a value.",
            kit::count(base.used_by as usize, "product", "products")
        )
        .into()
    } else {
        "".into()
    });
    g.set_d_unit(base.unit.as_str().into());
    g.set_d_decimals(base.decimals.to_string().into());
    g.set_d_searchable(base.searchable);
    g.set_d_pick(base.show_in_pick);
    g.set_d_list(base.show_in_list);
    g.set_d_err_label("".into());
    g.set_d_err_unit("".into());
    g.set_d_error("".into());
    g.set_d_busy(false);
    st(|s| {
        s.base = base;
        s.key_typed = false;
    });
    g.set_d_open(true);
}

fn save(ui: &AppWindow) {
    let g = ui.global::<CustomFieldsState>();
    if g.get_d_busy() {
        return;
    }
    let text = DialogText {
        label: g.get_d_label().into(),
        key: g.get_d_key_input().into(),
        field_type: g.get_d_type().into(),
        unit: g.get_d_unit().into(),
        decimals: g.get_d_decimals().into(),
        searchable: g.get_d_searchable(),
        pick: g.get_d_pick(),
        list: g.get_d_list(),
    };
    let (base, others) = st(|s| (s.base.clone(), s.list.clone()));
    let def = match build_def(&base, &text, &others) {
        Ok(d) => d,
        Err(e) => {
            g.set_d_err_label(e.label.into());
            g.set_d_err_key(e.key.into());
            g.set_d_err_unit(e.unit.into());
            return;
        }
    };
    g.set_d_err_label("".into());
    g.set_d_err_key("".into());
    g.set_d_err_unit("".into());
    g.set_d_error("".into());
    g.set_d_busy(true);
    let cx = crate::app::ctx();
    let new = base.id.is_empty();
    bg(
        move |b| {
            if new {
                b.create_custom_field(&cx, def)
            } else {
                b.update_custom_field(&cx, def)
            }
        },
        move |ui, r| {
            let g = ui.global::<CustomFieldsState>();
            g.set_d_busy(false);
            match r {
                Ok(d) => {
                    g.set_d_open(false);
                    ui.invoke_refocus();
                    toast(
                        ui,
                        &if new {
                            format!("{} is added. It shows in the product form.", d.label)
                        } else {
                            format!("{} is saved.", d.label)
                        },
                        3,
                    );
                    show(ui);
                }
                Err(e) => g.set_d_error(err_text(&e).into()),
            }
        },
    );
}

fn move_row(ui: &AppWindow, i: usize, dir: i32) {
    let ids: Vec<Id> = st(|s| s.list.iter().map(|d| d.id.clone()).collect());
    let Some(order) = moved(&ids, i, dir) else {
        return;
    };
    let cx = crate::app::ctx();
    let _ = ui;
    bg(
        move |b| b.reorder_custom_fields(&cx, order),
        |ui, r| match r {
            Ok(_) => show(ui),
            Err(e) => toast_err(ui, &e),
        },
    );
}

fn toggle_active(ui: &AppWindow, i: usize) {
    let Some(d) = st(|s| s.list.get(i).cloned()) else {
        return;
    };
    let run = move |ui: &AppWindow, d: CustomFieldDef| {
        let cx = crate::app::ctx();
        let on = !d.is_active;
        let id = d.id.clone();
        let _ = ui;
        bg(
            move |b| b.set_custom_field_active(&cx, &id, on),
            move |ui, r| match r {
                Ok(d) => {
                    toast(
                        ui,
                        &if on {
                            format!("{} is active again.", d.label)
                        } else {
                            format!("{} is inactive. The values stay.", d.label)
                        },
                        3,
                    );
                    show(ui);
                }
                Err(e) => toast_err(ui, &e),
            },
        );
    };
    if d.is_active {
        let label = d.label.clone();
        crate::shell_menu::confirm(
            ui,
            &format!("Deactivate {label}?"),
            "The field does not show in the product form, the lists and billing. The values stay, and you can activate the field again.",
            "Deactivate",
            move |ui| run(ui, d.clone()),
        );
    } else {
        run(ui, d);
    }
}

pub fn init(ui: &AppWindow) {
    let g = ui.global::<CustomFieldsState>();
    macro_rules! on {
        ($setter:ident, |$ui:ident $(, $arg:ident)*| $body:expr) => {{
            let weak = ui.as_weak();
            g.$setter(move |$($arg),*| {
                if let Some($ui) = weak.upgrade() {
                    let $ui = &$ui;
                    $body;
                }
            });
        }};
    }
    on!(on_add, |ui| open_dialog(ui, None));
    on!(on_edit, |ui, i| open_dialog(ui, Some(i.max(0) as usize)));
    on!(on_move, |ui, i, dir| move_row(ui, i.max(0) as usize, dir));
    on!(on_toggle_active, |ui, i| toggle_active(
        ui,
        i.max(0) as usize
    ));
    on!(on_d_label_edited, |ui, t| {
        let (key, typed, others) = st(|s| (s.base.key.clone(), s.key_typed, s.list.clone()));
        let g = ui.global::<CustomFieldsState>();
        g.set_d_key(key_text(t.as_str(), &key).into());
        g.set_d_err_label("".into());
        // A new field: the key follows the label until the user types a key.
        if key.is_empty() && !typed {
            g.set_d_key_input(suggested_key(t.as_str(), &others).into());
            g.set_d_err_key("".into());
        }
    });
    on!(on_d_key_edited, |ui, _t| {
        st(|s| s.key_typed = true);
        ui.global::<CustomFieldsState>().set_d_err_key("".into());
    });
    on!(on_d_cancel, |ui| {
        ui.global::<CustomFieldsState>().set_d_open(false);
        // The dialog had the focus. The screen takes it again, so Ctrl+K, F1 and F12 work.
        ui.invoke_refocus();
    });
    on!(on_d_type_picked, |ui, t| {
        let g = ui.global::<CustomFieldsState>();
        if !g.get_d_type_locked() {
            g.set_d_type(t);
        }
    });
    on!(on_d_save, |ui| save(ui));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(label: &str, ty: &str) -> DialogText {
        DialogText {
            key: suggested_key(label, &[]),
            label: label.into(),
            field_type: ty.into(),
            unit: " months ".into(),
            decimals: "2".into(),
            searchable: true,
            pick: true,
            list: false,
        }
    }

    #[test]
    fn dialog_makes_a_definition() {
        let d = build_def(
            &CustomFieldDef::default(),
            &text(" Warranty ", "number"),
            &[],
        )
        .expect("def");
        assert_eq!(d.label, "Warranty");
        assert_eq!(d.field_type, CustomFieldType::Number);
        assert_eq!(d.unit, "months");
        assert_eq!(d.decimals, 2);
        assert!(d.searchable && d.show_in_pick && d.is_active);
        // Date and yes/no fields are not searchable and have no unit.
        let d =
            build_def(&CustomFieldDef::default(), &text("Fragile", "yes_no"), &[]).expect("def");
        assert!(!d.searchable);
        assert_eq!(d.unit, "");
        assert_eq!(d.decimals, 0);
    }

    #[test]
    fn dialog_finds_bad_labels() {
        assert_eq!(
            build_def(&CustomFieldDef::default(), &text(" ", "text"), &[])
                .unwrap_err()
                .label,
            "Enter a label."
        );
        let others = vec![CustomFieldDef {
            id: "f1".into(),
            key: "custom.colour".into(),
            label: "Colour".into(),
            ..CustomFieldDef::default()
        }];
        assert!(
            build_def(&CustomFieldDef::default(), &text("colour", "text"), &others)
                .unwrap_err()
                .label
                .contains("exists")
        );
        // The same field keeps its label.
        let same = build_def(&others[0], &text("Colour", "text"), &others).expect("def");
        assert_eq!(same.key, "custom.colour");
        assert!(build_def(
            &CustomFieldDef::default(),
            &text(&"x".repeat(61), "text"),
            &[]
        )
        .is_err());
    }

    #[test]
    fn a_new_field_takes_a_key_that_the_user_can_change() {
        let others = vec![CustomFieldDef {
            id: "f1".into(),
            key: "custom.field".into(),
            label: "रंग".into(),
            ..CustomFieldDef::default()
        }];
        // A label with no Latin letters: the key is free, and the user can type a better one.
        assert_eq!(suggested_key("आकार", &others), "field_2");
        assert_eq!(suggested_key("Launch date", &others), "launch_date");
        let mut t = text("आकार", "text");
        t.key = suggested_key("आकार", &others);
        assert_eq!(
            build_def(&CustomFieldDef::default(), &t, &others)
                .expect("def")
                .key,
            "custom.field_2"
        );
        t.key = "size".into();
        assert_eq!(
            build_def(&CustomFieldDef::default(), &t, &others)
                .expect("def")
                .key,
            "custom.size"
        );
        t.key = "field".into();
        assert!(build_def(&CustomFieldDef::default(), &t, &others)
            .unwrap_err()
            .key
            .contains("in use"));
        t.key = "Size!".into();
        assert!(build_def(&CustomFieldDef::default(), &t, &others)
            .unwrap_err()
            .key
            .starts_with("Use a to z"));
        t.key = " ".into();
        assert!(build_def(&CustomFieldDef::default(), &t, &others)
            .unwrap_err()
            .key
            .starts_with("Enter a key"));
        // A field that exists keeps its key: the key input is not used.
        t.key = "other".into();
        assert_eq!(
            build_def(&others[0], &t, &others).expect("def").key,
            "custom.field"
        );
    }

    #[test]
    fn the_list_note_tells_about_the_column_limit() {
        let field = |id: &str, order: i32, list: bool| CustomFieldDef {
            id: id.into(),
            key: format!("custom.{id}"),
            label: id.into(),
            sort_order: order,
            show_in_list: list,
            is_active: true,
            ..CustomFieldDef::default()
        };
        let three = vec![
            field("a", 0, true),
            field("b", 1, true),
            field("c", 2, true),
            field("d", 3, false),
        ];
        let (note, full) = list_note(&three, "");
        assert!(full && note.contains("3 fields before this one"), "{note}");
        let (_, full) = list_note(&three, "d");
        assert!(full);
        let (note, full) = list_note(&three, "b");
        assert!(!full && note.starts_with("The products list shows 3 custom columns at most"));
        let (_, full) = list_note(&three[..2], "");
        assert!(!full);
    }

    #[test]
    fn key_preview_and_types() {
        assert_eq!(
            key_text("Warranty months", ""),
            "Key: custom.warranty_months. Imports and exports use it. It does not change later."
        );
        assert!(key_text("", "").starts_with("The key is made"));
        assert_eq!(
            key_text("New name", "custom.old"),
            "Key: custom.old. The key does not change."
        );
        let d = CustomFieldDef {
            field_type: CustomFieldType::Number,
            unit: "months".into(),
            ..CustomFieldDef::default()
        };
        assert_eq!(type_text(&d), "Number (months)");
    }

    #[test]
    fn rows_move_up_and_down() {
        let ids: Vec<Id> = vec!["a".into(), "b".into(), "c".into()];
        assert_eq!(
            moved(&ids, 1, -1),
            Some(vec!["b".into(), "a".into(), "c".into()])
        );
        assert_eq!(moved(&ids, 2, 1), None);
        assert_eq!(moved(&ids, 0, -1), None);
    }
}
