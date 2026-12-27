//! Search mode of the checkout input (pure logic, no Slint).
//! The pill at the left of the scan box shows the mode. F3 or a click on the pill changes it:
//! All -> Drug code -> Name -> Salt -> Barcode/SKU -> All. A text that starts with "#" searches the code
//! field. The mode goes back to All after an item goes into the bill.
use rasidu_api::{ExactHit, ExactKind, PickChip, SearchFields, SearchMode};

/// The minimum number of characters before a search starts. A code can be one digit.
pub fn min_chars(mode: SearchMode) -> usize {
    if mode == SearchMode::DrugCode {
        1
    } else {
        2
    }
}

/// The maximum number of characters of the pill text.
const PILL_CHARS: usize = 12;

/// The text, cut to `max` characters with "…" at the end.
fn short(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// The search mode state of the checkout.
#[derive(Debug, Clone, PartialEq)]
pub struct ModeState {
    /// The mode of the pill (F3 and the pill click change it).
    pub pill: SearchMode,
    /// The code field (`OrgSettings::search_code_field`). `None` = no Drug code mode and "#" is a character.
    pub code_field_id: Option<String>,
    /// The label of the code field, for the pill: "Drug code".
    pub code_label: String,
    /// The modes that F3 skips (`OrgSettings::search_hidden_modes`). `All` is never skipped.
    pub hidden: Vec<SearchMode>,
}

impl Default for ModeState {
    fn default() -> Self {
        Self {
            pill: SearchMode::All,
            code_field_id: None,
            code_label: "Drug code".into(),
            hidden: Vec::new(),
        }
    }
}

impl ModeState {
    /// True when there is a code field.
    pub fn has_code(&self) -> bool {
        self.code_field_id.is_some()
    }

    /// Sets the fields that the back end gives. Without a code field, the Drug code mode goes back to All.
    pub fn set_fields(&mut self, fields: &SearchFields) {
        match &fields.code {
            Some(def) => {
                self.code_field_id = Some(def.id.clone());
                self.code_label = if def.label.trim().is_empty() {
                    "Drug code".into()
                } else {
                    def.label.trim().to_string()
                };
            }
            None => {
                self.code_field_id = None;
                self.code_label = "Drug code".into();
                if self.pill == SearchMode::DrugCode {
                    self.pill = SearchMode::All;
                }
            }
        }
    }

    /// F3: the next mode. The Drug code mode is skipped when there is no code field.
    /// The Salt mode stays: it also searches the generic name, which all shops can have.
    /// The modes in `hidden` are skipped. All always shows.
    pub fn cycle(&mut self) -> SearchMode {
        for _ in 0..5 {
            self.pill = match self.pill {
                SearchMode::All if self.has_code() => SearchMode::DrugCode,
                SearchMode::All | SearchMode::DrugCode => SearchMode::Name,
                SearchMode::Name => SearchMode::Salt,
                SearchMode::Salt => SearchMode::BarcodeSku,
                SearchMode::BarcodeSku => SearchMode::All,
            };
            if self.pill == SearchMode::All || !self.hidden.contains(&self.pill) {
                break;
            }
        }
        self.pill
    }

    /// After an item goes into the bill.
    pub fn reset(&mut self) {
        self.pill = SearchMode::All;
    }

    /// The mode and the search text of a typed text. A text that starts with "#" is the Drug code mode
    /// for the rest of the text, when there is a code field.
    pub fn parse<'a>(&self, text: &'a str) -> (SearchMode, &'a str) {
        let text = text.trim();
        if self.has_code() {
            if let Some(rest) = text.strip_prefix('#') {
                return (SearchMode::DrugCode, rest.trim());
            }
        }
        (self.pill, text)
    }

    /// The text of the pill for a mode. A long code field label is cut, so the pill keeps its width.
    pub fn pill_text(&self, mode: SearchMode) -> String {
        match mode {
            SearchMode::All => "All".into(),
            SearchMode::DrugCode => short(&self.code_label, PILL_CHARS),
            SearchMode::Name => "Name".into(),
            SearchMode::Salt => "Salt".into(),
            SearchMode::BarcodeSku => "Barcode/SKU".into(),
        }
    }

    /// The placeholder of the scan box: what the mode searches. `tight` = a narrow box.
    /// The texts are short: the box is narrow at 1024 x 768 and 1280 x 800.
    pub fn placeholder(&self, mode: SearchMode, tight: bool) -> String {
        match (mode, tight) {
            (SearchMode::All, true) => "Scan or search".into(),
            (SearchMode::All, false) if self.has_code() => "Scan or type a name or #code".into(),
            (SearchMode::All, false) => "Scan or type a name or SKU".into(),
            (SearchMode::DrugCode, true) => short(&self.code_label, PILL_CHARS),
            (SearchMode::DrugCode, false) => {
                format!("Type the {}", self.code_label.to_lowercase())
            }
            (SearchMode::Name, true) => "Product name".into(),
            (SearchMode::Name, false) => "Type the product name".into(),
            (SearchMode::Salt, true) => "Salt name".into(),
            (SearchMode::Salt, false) => "Type the salt name".into(),
            (SearchMode::BarcodeSku, true) => "Barcode or SKU".into(),
            (SearchMode::BarcodeSku, false) => "Type a barcode or SKU".into(),
        }
    }

    /// The accessible label of the pill.
    pub fn pill_label(&self, mode: SearchMode) -> String {
        format!(
            "Search mode: {}. Press F3 to change the mode.",
            self.pill_text(mode)
        )
    }
}

/// The texts of the chips of one result: (matched values, other values).
/// An exact match chip ("Drug code 145") comes first in the matched text. The matched chip of the code field
/// then does not show again.
pub fn result_chips(
    exact: Option<&ExactHit>,
    chips: &[PickChip],
    code_field_id: Option<&str>,
) -> (String, String) {
    let skip_code = exact.is_some_and(|h| h.kind == ExactKind::CodeField);
    let shown: Vec<PickChip> = chips
        .iter()
        .filter(|c| !(skip_code && c.is_match && Some(c.field_id.as_str()) == code_field_id))
        .cloned()
        .collect();
    let (matched, info) = super::chip_texts(&shown);
    let matched = match exact {
        Some(h) if matched.is_empty() => h.chip.clone(),
        Some(h) => format!("{} · {matched}", h.chip),
        None => matched,
    };
    (matched, info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rasidu_api::CustomFieldDef;

    fn with_code() -> ModeState {
        let mut m = ModeState::default();
        m.set_fields(&SearchFields {
            code: Some(CustomFieldDef {
                id: "f1".into(),
                label: "Drug code".into(),
                ..Default::default()
            }),
            salt: None,
        });
        m
    }

    #[test]
    fn hash_prefix_is_the_drug_code_mode() {
        let m = with_code();
        assert_eq!(m.parse("#145"), (SearchMode::DrugCode, "145"));
        assert_eq!(m.parse("  # 145 "), (SearchMode::DrugCode, "145"));
        assert_eq!(m.parse("#"), (SearchMode::DrugCode, ""));
        assert_eq!(m.parse("145"), (SearchMode::All, "145"));
        // "#" wins over the pill.
        let mut n = with_code();
        n.pill = SearchMode::Name;
        assert_eq!(n.parse("#145"), (SearchMode::DrugCode, "145"));
        assert_eq!(n.parse("para"), (SearchMode::Name, "para"));
        // No code field: "#" is an ordinary character.
        let none = ModeState::default();
        assert_eq!(none.parse("#145"), (SearchMode::All, "#145"));
    }

    #[test]
    fn f3_cycles_the_modes() {
        let mut m = with_code();
        let order: Vec<SearchMode> = (0..5).map(|_| m.cycle()).collect();
        assert_eq!(
            order,
            vec![
                SearchMode::DrugCode,
                SearchMode::Name,
                SearchMode::Salt,
                SearchMode::BarcodeSku,
                SearchMode::All
            ]
        );
    }

    #[test]
    fn f3_skips_the_drug_code_mode_without_a_code_field() {
        let mut m = ModeState::default();
        let order: Vec<SearchMode> = (0..4).map(|_| m.cycle()).collect();
        assert_eq!(
            order,
            vec![
                SearchMode::Name,
                SearchMode::Salt,
                SearchMode::BarcodeSku,
                SearchMode::All
            ]
        );
        // The code field goes away while the pill shows it: back to All.
        let mut m = with_code();
        m.cycle();
        assert_eq!(m.pill, SearchMode::DrugCode);
        m.set_fields(&SearchFields::default());
        assert_eq!(m.pill, SearchMode::All);
    }

    #[test]
    fn reset_after_add_goes_back_to_all() {
        let mut m = with_code();
        m.cycle();
        m.cycle();
        assert_eq!(m.pill, SearchMode::Name);
        m.reset();
        assert_eq!(m.pill, SearchMode::All);
        assert_eq!(m.parse("para"), (SearchMode::All, "para"));
    }

    #[test]
    fn pill_and_placeholder_say_what_the_mode_searches() {
        let mut m = with_code();
        assert_eq!(m.pill_text(SearchMode::All), "All");
        assert_eq!(m.pill_text(SearchMode::DrugCode), "Drug code");
        assert_eq!(m.pill_text(SearchMode::BarcodeSku), "Barcode/SKU");
        assert_eq!(
            m.placeholder(SearchMode::DrugCode, false),
            "Type the drug code"
        );
        assert_eq!(
            m.placeholder(SearchMode::All, false),
            "Scan or type a name or #code"
        );
        assert!(!ModeState::default()
            .placeholder(SearchMode::All, false)
            .contains('#'));
        assert_eq!(m.placeholder(SearchMode::Salt, true), "Salt name");
        // Each placeholder fits the box at 1280 x 800 (about 28 characters).
        for mode in [
            SearchMode::All,
            SearchMode::DrugCode,
            SearchMode::Name,
            SearchMode::Salt,
            SearchMode::BarcodeSku,
        ] {
            assert!(m.placeholder(mode, false).chars().count() <= 28, "{mode:?}");
            assert!(m.pill_text(mode).chars().count() <= 12, "{mode:?}");
        }
        assert!(m.pill_label(SearchMode::Name).contains("F3"));
        // A different code field shows its label.
        m.set_fields(&SearchFields {
            code: Some(CustomFieldDef {
                id: "f2".into(),
                label: "Batch code".into(),
                ..Default::default()
            }),
            salt: None,
        });
        assert_eq!(m.pill_text(SearchMode::DrugCode), "Batch code");
        m.code_label = "Drug code of the government list".into();
        assert_eq!(m.pill_text(SearchMode::DrugCode), "Drug code o…");
        assert_eq!(min_chars(SearchMode::DrugCode), 1);
        assert_eq!(min_chars(SearchMode::All), 2);
    }

    #[test]
    fn exact_chip_comes_first_and_is_not_shown_twice() {
        let hit = ExactHit {
            product_id: "p1".into(),
            kind: ExactKind::CodeField,
            chip: "Drug code 145".into(),
        };
        let chips = vec![
            PickChip {
                field_id: "f1".into(),
                label: "Drug code".into(),
                value: "145".into(),
                is_match: true,
            },
            PickChip {
                field_id: "f3".into(),
                label: "Type".into(),
                value: "Tablet".into(),
                is_match: false,
            },
        ];
        assert_eq!(
            result_chips(Some(&hit), &chips, Some("f1")),
            ("Drug code 145".to_string(), "Type: Tablet".to_string())
        );
        assert_eq!(
            result_chips(None, &chips, Some("f1")),
            ("Drug code: 145".to_string(), "Type: Tablet".to_string())
        );
        let sku = ExactHit {
            kind: ExactKind::Sku,
            chip: "SKU 145".into(),
            ..hit.clone()
        };
        assert_eq!(
            result_chips(Some(&sku), &chips, Some("f1")).0,
            "SKU 145 · Drug code: 145"
        );
        assert_eq!(result_chips(Some(&hit), &[], None).0, "Drug code 145");
    }

    #[test]
    fn cycle_skips_hidden_modes() {
        let mut m = ModeState {
            code_field_id: Some("f".into()),
            hidden: vec![SearchMode::Salt, SearchMode::BarcodeSku],
            ..ModeState::default()
        };
        assert_eq!(m.cycle(), SearchMode::DrugCode);
        assert_eq!(m.cycle(), SearchMode::Name);
        assert_eq!(m.cycle(), SearchMode::All);
        m.hidden = vec![
            SearchMode::DrugCode,
            SearchMode::Name,
            SearchMode::Salt,
            SearchMode::BarcodeSku,
        ];
        assert_eq!(m.cycle(), SearchMode::All);
        assert_eq!(m.cycle(), SearchMode::All);
        // "#" still searches the code field when the Drug code mode is hidden.
        assert_eq!(m.parse("#145"), (SearchMode::DrugCode, "145"));
    }
}
