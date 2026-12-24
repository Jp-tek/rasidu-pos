//! The CSV import wizard (file step and column step) and the time zone list.

use crate::app::*;
use crate::AppWindow;

pub const IMPORT_KINDS: [(&str, &str); 4] = [
    ("Products", "products"),
    ("Opening stock", "opening_stock"),
    ("Customers", "customers"),
    ("Suppliers", "suppliers"),
];
pub const TIMEZONES: [&str; 3] = ["Asia/Kolkata", "UTC", "+05:30"];

fn code_of(table: &[(&'static str, &'static str)], label: &str) -> &'static str {
    table
        .iter()
        .find(|x| x.0 == label)
        .map(|x| x.1)
        .unwrap_or(table[0].1)
}

/// Finds the CSV column for a mapping text: empty = no column, a number from 1, or a header name.
pub fn resolve_column(text: &str, headers: &[String]) -> Result<Option<usize>, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if let Ok(n) = t.parse::<usize>() {
        return if n >= 1 && n <= headers.len() {
            Ok(Some(n - 1))
        } else {
            Err(format!(
                "Column {n} does not exist. The file has {} columns.",
                headers.len()
            ))
        };
    }
    headers
        .iter()
        .position(|h| h.trim().eq_ignore_ascii_case(t))
        .map(Some)
        .ok_or(format!("The file has no column with the name \"{t}\"."))
}

/// Opens the first step of the import. Returns `false` for an unknown action.
pub fn on_action(ui: &AppWindow, id: &str) -> bool {
    match id {
        "import-start" => {
            let kinds: Vec<&str> = IMPORT_KINDS.iter().map(|k| k.0).collect();
            open_form(
                ui,
                "import-file",
                "",
                "Import a CSV file",
                "The first row of the file must have the column names.",
                "Next",
                vec![
                    f_choice("kind", "Data", kinds[0], &kinds),
                    f_hint(
                        "path",
                        "File path",
                        "",
                        "Example: C:\\Users\\me\\products.csv",
                    ),
                ],
            );
        }
        _ => return false,
    }
    true
}

pub fn on_submit(ui: &AppWindow, id: &str, arg: &str, v: &Values) -> bool {
    let cx = ctx();
    let arg = arg.to_string();
    match id {
        "import-file" => {
            let kind = code_of(&IMPORT_KINDS, &v.get("kind"));
            let path = v.get("path").trim_matches('"').to_string();
            if path.is_empty() {
                form_error(ui, "Enter the path of the CSV file.");
                return true;
            }
            if !std::path::Path::new(&path).is_file() {
                form_error(ui, "This file does not exist. Check the path.");
                return true;
            }
            form_busy(ui);
            bg(
                move |b| b.import_preview(kind, &path).map(|p| (path, p)),
                move |ui, r| match r {
                    // Products: the import screen sets the custom field columns too.
                    Ok((path, p)) if kind == "products" => {
                        close_modal(ui);
                        crate::screens::product_import::open(ui, path, p);
                    }
                    Ok((path, p)) => {
                        let fields = p
                            .target_fields
                            .iter()
                            .map(|t| {
                                let key = t.trim_end_matches('*');
                                let guess = p
                                    .suggested_mapping
                                    .iter()
                                    .find(|m| m.0 == key)
                                    .and_then(|m| m.1)
                                    .and_then(|i| p.headers.get(i))
                                    .cloned()
                                    .unwrap_or_default();
                                f_hint(
                                    key,
                                    t,
                                    &guess,
                                    if t.ends_with('*') {
                                        "Necessary. Column name or number."
                                    } else {
                                        "Column name or number. Empty = not in the file."
                                    },
                                )
                            })
                            .collect();
                        let cols: Vec<String> = p
                            .headers
                            .iter()
                            .enumerate()
                            .map(|(i, h)| format!("{} {h}", i + 1))
                            .collect();
                        let sample = p
                            .sample_rows
                            .first()
                            .map(|r| format!(" First row: {}", r.join(" | ")))
                            .unwrap_or_default();
                        with(|s| s.import_preview = Some(p));
                        open_form(
                            ui,
                            "import-map",
                            &format!("{kind}|{path}"),
                            "Match the columns",
                            &format!("Columns in the file: {}.{sample}", cols.join(", ")),
                            "Import",
                            fields,
                        );
                    }
                    Err(e) => form_error(ui, &err_text(&e)),
                },
            );
        }
        "import-map" => {
            let Some(p) = with(|s| s.import_preview.clone()) else {
                close_modal(ui);
                return true;
            };
            let Some((kind, path)) = arg
                .split_once('|')
                .map(|(k, p)| (k.to_string(), p.to_string()))
            else {
                close_modal(ui);
                return true;
            };
            let mut mapping = Vec::new();
            for t in &p.target_fields {
                let key = t.trim_end_matches('*');
                match resolve_column(&v.get(key), &p.headers) {
                    Ok(None) if t.ends_with('*') => {
                        form_error(ui, &format!("\"{key}\" is necessary. Enter its column."));
                        return true;
                    }
                    Ok(col) => mapping.push((key.to_string(), col)),
                    Err(e) => {
                        form_error(ui, &format!("{key}: {e}"));
                        return true;
                    }
                }
            }
            form_busy(ui);
            bg(
                move |b| b.import_run(&cx, &kind, &path, mapping),
                |ui, r| match r {
                    Ok(res) => {
                        close_modal(ui);
                        toast(
                            ui,
                            &format!(
                                "Import complete. {} rows imported, {} skipped.",
                                res.imported, res.skipped
                            ),
                            if res.errors.is_empty() { 3 } else { 0 },
                        );
                        with(|s| s.import_result = Some(res));
                        crate::shell::reload(ui);
                    }
                    Err(e) => form_error(ui, &err_text(&e)),
                },
            );
        }
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_columns() {
        let h = vec!["Name".to_string(), "SKU".to_string(), " Price ".to_string()];
        assert_eq!(resolve_column("", &h), Ok(None));
        assert_eq!(resolve_column("2", &h), Ok(Some(1)));
        assert_eq!(resolve_column("price", &h), Ok(Some(2)));
        assert!(resolve_column("4", &h).is_err());
        assert!(resolve_column("0", &h).is_err());
        assert!(resolve_column("Cost", &h).is_err());
    }

    #[test]
    fn maps_import_labels_to_codes() {
        assert_eq!(code_of(&IMPORT_KINDS, "Customers"), "customers");
        assert_eq!(code_of(&IMPORT_KINDS, "?"), "products");
    }
}
