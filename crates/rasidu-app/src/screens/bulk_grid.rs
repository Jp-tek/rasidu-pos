//! Bulk edit grid: the pure model of the table. It keeps the cells, the changes, the checks, the cursor,
//! and the keyboard model. It has no UI types, so the tests can drive it like a user.
//! The controller (`bulk_edit.rs`) turns the model into Slint rows.
//!
//! Keys (not editing): a character or Enter starts the edit, Tab or Right = next cell, Shift+Tab or Left =
//! previous cell, Up and Down move, Space toggles a tick cell, Delete clears a cell, Ctrl+S saves.
//! Keys (editing): Enter commits and moves down, Tab commits and moves right, Shift+Tab commits and moves left,
//! Up and Down commit and move (or move in the pick list), Esc cancels the edit.

use std::collections::{HashMap, HashSet};

use rasidu_api::*;
use rasidu_core::bulk::{self as cells, CellKind};

/// How a column edits and shows its value.
#[derive(Debug, Clone, PartialEq)]
pub enum Editor {
    /// Free text: SKU, Unit, HSN, Rack, PLU.
    Text,
    /// Rupees.
    Money,
    /// Quantity: Reorder level, On hand.
    Quantity,
    /// Tick box: Weighed, Active.
    Tick,
    /// A choice from `Column.options`: Category, Brand, Tax rate.
    Pick,
    /// A custom field.
    Custom {
        field_type: CustomFieldType,
        decimals: u8,
    },
    /// No edit.
    ReadOnly,
}

/// One column of the grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub col: BulkEditColumn,
    pub title: String,
    pub editor: Editor,
    /// (id, name) for a pick column. The id "" is "none".
    pub options: Vec<(String, String)>,
    /// Width in logical pixels.
    pub width: f32,
}

impl Column {
    /// A standard column. `options` are for Category, Brand and Tax rate.
    pub fn standard(col: BulkEditColumn, options: Vec<(String, String)>) -> Self {
        let editor = match cells::cell_kind(&col) {
            CellKind::Text => Editor::Text,
            CellKind::Money => Editor::Money,
            CellKind::Quantity => Editor::Quantity,
            CellKind::YesNo => Editor::Tick,
            CellKind::Reference => Editor::Pick,
            CellKind::Custom | CellKind::ReadOnly => Editor::ReadOnly,
        };
        let width = match col {
            BulkEditColumn::Sku | BulkEditColumn::Category | BulkEditColumn::Brand => 130.0,
            BulkEditColumn::TaxRate => 110.0,
            BulkEditColumn::Mrp | BulkEditColumn::Price => 100.0,
            BulkEditColumn::OnHand => 160.0,
            BulkEditColumn::ReorderLevel => 110.0,
            BulkEditColumn::Weighed | BulkEditColumn::Active => 80.0,
            _ => 96.0,
        };
        Column {
            title: col.title().to_string(),
            col,
            editor,
            options,
            width,
        }
    }

    /// The column of a custom field. The title has the unit: "Warranty (months)".
    pub fn custom(def: &CustomFieldDef) -> Self {
        let title = if def.field_type == CustomFieldType::Number && !def.unit.trim().is_empty() {
            format!("{} ({})", def.label, def.unit.trim())
        } else {
            def.label.clone()
        };
        let width = match def.field_type {
            CustomFieldType::Text => 140.0,
            CustomFieldType::Number => 150.0,
            CustomFieldType::Date => 120.0,
            CustomFieldType::YesNo => 90.0,
        };
        Column {
            col: BulkEditColumn::Custom(def.key.clone()),
            title,
            editor: Editor::Custom {
                field_type: def.field_type,
                decimals: def.decimals,
            },
            options: Vec::new(),
            width,
        }
    }

    /// Numbers are right-aligned.
    pub fn right(&self) -> bool {
        matches!(self.editor, Editor::Money | Editor::Quantity)
            || matches!(
                self.editor,
                Editor::Custom {
                    field_type: CustomFieldType::Number,
                    ..
                }
            )
    }

    /// A tick box cell: Space toggles it.
    pub fn is_tick(&self) -> bool {
        matches!(self.editor, Editor::Tick)
            || matches!(
                self.editor,
                Editor::Custom {
                    field_type: CustomFieldType::YesNo,
                    ..
                }
            )
    }

    pub fn is_pick(&self) -> bool {
        self.editor == Editor::Pick
    }

    /// A cell of this column can be empty.
    fn allows_empty(&self) -> bool {
        match &self.editor {
            Editor::Text => self.col != BulkEditColumn::Unit,
            Editor::Pick | Editor::Custom { .. } => true,
            _ => false,
        }
    }

    /// The name of a pick option. An unknown id gives the id.
    fn option_name(&self, id: &str) -> String {
        self.options
            .iter()
            .find(|o| o.0 == id)
            .map(|o| o.1.clone())
            .unwrap_or_else(|| id.to_string())
    }
}

/// One product row.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Row {
    pub id: Id,
    pub name: String,
    pub sku: String,
    pub weighed: bool,
    /// Canonical values that the grid loaded, one for each column.
    pub orig: Vec<String>,
    /// Canonical values now.
    pub cur: Vec<String>,
}

impl Row {
    pub fn new(r: BulkEditRow) -> Self {
        Row {
            id: r.product_id,
            name: r.name,
            sku: r.sku,
            weighed: r.is_weighed,
            orig: r.values.clone(),
            cur: r.values,
        }
    }
}

/// The view of one cell.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CellView {
    pub text: String,
    /// 0 normal, 1 changed (not saved), 2 error.
    pub tone: i32,
    /// -1 = not a tick box, 0 = not ticked, 1 = ticked.
    pub tick: i32,
    /// The cell is empty: the text is a dash in a light colour.
    pub muted: bool,
}

/// A key of the keyboard model.
#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Tab,
    BackTab,
    Enter,
    Escape,
    Space,
    Delete,
    Backspace,
    Home,
    End,
    PageUp,
    PageDown,
    /// Ctrl+Home.
    First,
    /// Ctrl+End.
    Last,
    /// Ctrl+S.
    Save,
    /// A printable character.
    Char(String),
}

impl Key {
    /// The key of a Slint key event. `None` = the grid does not use the key (the event goes on).
    pub fn from_event(text: &str, shift: bool, ctrl: bool) -> Option<Key> {
        use slint::platform::Key as K;
        let is = |k: K| text == char::from(k).to_string();
        if ctrl {
            return match text {
                "s" | "S" => Some(Key::Save),
                _ if is(K::Home) => Some(Key::First),
                _ if is(K::End) => Some(Key::Last),
                _ => None,
            };
        }
        let key = if is(K::UpArrow) {
            Key::Up
        } else if is(K::DownArrow) {
            Key::Down
        } else if is(K::LeftArrow) {
            Key::Left
        } else if is(K::RightArrow) {
            Key::Right
        } else if is(K::Backtab) || (is(K::Tab) && shift) {
            Key::BackTab
        } else if is(K::Tab) {
            Key::Tab
        } else if is(K::Return) {
            Key::Enter
        } else if is(K::Escape) {
            Key::Escape
        } else if is(K::Delete) {
            Key::Delete
        } else if is(K::Backspace) {
            Key::Backspace
        } else if is(K::Home) {
            Key::Home
        } else if is(K::End) {
            Key::End
        } else if is(K::PageUp) {
            Key::PageUp
        } else if is(K::PageDown) {
            Key::PageDown
        } else if text == " " {
            Key::Space
        } else {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                // Private-use characters are function keys and modifiers.
                (Some(c), None) if !c.is_control() && !('\u{e000}'..='\u{f8ff}').contains(&c) => {
                    Key::Char(text.to_string())
                }
                _ => return None,
            }
        };
        Some(key)
    }
}

/// A changed cell that a reload keeps. `typed` = the value is text that did not parse.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub product_id: Id,
    pub column: BulkEditColumn,
    pub value: String,
    pub typed: bool,
}

/// The live edit of the current cell.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Edit {
    pub text: String,
    /// The highlighted suggestion of a pick column.
    pub pick: usize,
    /// The user moved the highlight (Up or Down) or clicked a suggestion. Then the highlighted suggestion is
    /// the value, also when the text is empty. Typing clears it.
    pub picked: bool,
    /// The input selects all text when it opens (Enter), or puts the cursor at the end (typing).
    pub select_all: bool,
}

/// What a key did.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Step {
    /// The grid used the key.
    pub handled: bool,
    /// The user asked to save (Ctrl+S).
    pub save: bool,
}

const HANDLED: Step = Step {
    handled: true,
    save: false,
};
const IGNORED: Step = Step {
    handled: false,
    save: false,
};
const PAGE_ROWS: usize = 10;
const MAX_SUGGESTIONS: usize = 8;

/// The grid model.
#[derive(Debug, Default)]
pub struct Grid {
    pub cols: Vec<Column>,
    pub rows: Vec<Row>,
    /// The current cell.
    pub row: usize,
    pub col: usize,
    pub edit: Option<Edit>,
    /// Typed text that did not parse: (text, message).
    bad: HashMap<(usize, usize), (String, String)>,
    /// Problems between cells: price above MRP, SKU used two times.
    rule: HashMap<(usize, usize), String>,
    /// Problems from the back-end check.
    server: HashMap<(usize, usize), String>,
    /// Back-end problems on columns that the grid does not show.
    pub hidden_errors: Vec<String>,
    /// Cells to draw again.
    dirty: Vec<(usize, usize)>,
}

impl Grid {
    pub fn new(cols: Vec<Column>, rows: Vec<Row>) -> Self {
        let mut g = Grid {
            cols,
            rows,
            ..Grid::default()
        };
        g.check_rules();
        g.dirty.clear();
        g
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() || self.cols.is_empty()
    }

    pub fn column_index(&self, col: &BulkEditColumn) -> Option<usize> {
        self.cols.iter().position(|c| &c.col == col)
    }

    /// The cells that changed since the last call. The controller draws them again.
    pub fn take_dirty(&mut self) -> Vec<(usize, usize)> {
        let mut seen = HashSet::new();
        std::mem::take(&mut self.dirty)
            .into_iter()
            .filter(|c| seen.insert(*c))
            .collect()
    }

    fn touch(&mut self, r: usize, c: usize) {
        self.dirty.push((r, c));
    }

    // ---------- Values and views ----------

    pub fn is_changed(&self, r: usize, c: usize) -> bool {
        self.bad.contains_key(&(r, c))
            || self
                .rows
                .get(r)
                .is_some_and(|row| row.cur.get(c) != row.orig.get(c))
    }

    /// The problem of a cell, or `None`.
    pub fn error_at(&self, r: usize, c: usize) -> Option<String> {
        self.bad
            .get(&(r, c))
            .map(|b| b.1.clone())
            .or_else(|| self.rule.get(&(r, c)).cloned())
            .or_else(|| self.server.get(&(r, c)).cloned())
    }

    /// The display text of a canonical value in a column.
    pub fn format(&self, c: usize, value: &str) -> String {
        let Some(col) = self.cols.get(c) else {
            return String::new();
        };
        match &col.editor {
            Editor::Pick => {
                if value.is_empty() {
                    String::new()
                } else {
                    col.option_name(value)
                }
            }
            Editor::Custom {
                field_type: CustomFieldType::Date,
                ..
            } => crate::dates::fmt_date(value),
            Editor::Custom {
                field_type: CustomFieldType::YesNo,
                ..
            } => rasidu_core::custom::display(CustomFieldType::YesNo, "", value),
            Editor::Custom { .. } | Editor::Text | Editor::ReadOnly => value.to_string(),
            Editor::Money | Editor::Quantity | Editor::Tick => cells::format_cell(&col.col, value),
        }
    }

    pub fn view(&self, r: usize, c: usize) -> CellView {
        let (Some(row), Some(col)) = (self.rows.get(r), self.cols.get(c)) else {
            return CellView::default();
        };
        let value = row.cur.get(c).cloned().unwrap_or_default();
        let tone = if self.error_at(r, c).is_some() {
            2
        } else if self.is_changed(r, c) {
            1
        } else {
            0
        };
        if let Some((text, _)) = self.bad.get(&(r, c)) {
            return CellView {
                text: text.clone(),
                tone,
                tick: -1,
                muted: false,
            };
        }
        if col.is_tick() {
            return CellView {
                text: String::new(),
                tone,
                tick: i32::from(value == "1"),
                muted: false,
            };
        }
        let text = self.format(c, &value);
        let muted = text.is_empty();
        CellView {
            text: if muted { "—".into() } else { text },
            tone,
            tick: -1,
            muted,
        }
    }

    /// The text that the input shows when the edit starts with Enter.
    pub fn edit_text(&self, r: usize, c: usize) -> String {
        if let Some((text, _)) = self.bad.get(&(r, c)) {
            return text.clone();
        }
        let value = self
            .rows
            .get(r)
            .and_then(|row| row.cur.get(c))
            .cloned()
            .unwrap_or_default();
        match self.cols.get(c).map(|col| &col.editor) {
            Some(Editor::Custom {
                field_type: CustomFieldType::Date,
                ..
            }) => crate::dates::parse_iso(&value)
                .map(|d| d.format("%d/%m/%Y").to_string())
                .unwrap_or(value),
            Some(Editor::Money) => cells::format_money(&value).replace(',', ""),
            _ => self.format(c, &value),
        }
    }

    /// Parses typed text for a cell. `Ok` = the canonical value.
    pub fn parse(
        &self,
        r: usize,
        c: usize,
        text: &str,
        pick: Option<usize>,
    ) -> Result<String, String> {
        let col = &self.cols[c];
        let weighed = self.is_weighed(r);
        match &col.editor {
            Editor::ReadOnly => Err("This cell cannot change.".into()),
            Editor::Pick => {
                let t = text.trim();
                // Empty text and no highlighted suggestion = no value.
                if t.is_empty() && pick.is_none() {
                    return Ok(String::new());
                }
                if let Some(o) = col
                    .options
                    .iter()
                    .find(|o| !t.is_empty() && o.1.eq_ignore_ascii_case(t))
                {
                    return Ok(o.0.clone());
                }
                let found = self.suggestions_for(c, t);
                match pick.and_then(|i| found.get(i)).or(if found.len() == 1 {
                    found.first()
                } else {
                    None
                }) {
                    Some(o) => Ok(o.0.clone()),
                    None => Err(format!(
                        "Pick a {} from the list.",
                        col.title.to_lowercase()
                    )),
                }
            }
            Editor::Custom {
                field_type,
                decimals,
            } => {
                let t = text.trim();
                // A date can also be typed like the other date fields of the app: "12 mar", "today".
                if *field_type == CustomFieldType::Date
                    && !t.is_empty()
                    && rasidu_core::custom::parse_date(t).is_none()
                {
                    if let Some(d) = crate::dates::parse_user_date(t, crate::dates::today_local()) {
                        return Ok(crate::dates::iso(d));
                    }
                }
                cells::parse_custom_cell(*field_type, *decimals, t)
            }
            _ => cells::parse_cell(&col.col, text, weighed),
        }
    }

    /// The Weighed value of a row now: the grid value when the Weighed column is in the grid, else the stored
    /// value. The On hand cell of a weighed product takes 3 decimal places (the same rule as the back end).
    pub fn is_weighed(&self, r: usize) -> bool {
        let Some(row) = self.rows.get(r) else {
            return false;
        };
        match self.column_index(&BulkEditColumn::Weighed) {
            Some(wc) if !self.bad.contains_key(&(r, wc)) => {
                row.cur.get(wc).is_some_and(|v| v == "1")
            }
            _ => row.weighed,
        }
    }

    /// Pick options that contain the text (no case). An empty text gives all options.
    fn suggestions_for(&self, c: usize, text: &str) -> Vec<(String, String)> {
        let t = text.trim().to_lowercase();
        self.cols[c]
            .options
            .iter()
            .filter(|o| !o.0.is_empty() && (t.is_empty() || o.1.to_lowercase().contains(&t)))
            .take(MAX_SUGGESTIONS)
            .cloned()
            .collect()
    }

    /// The names in the pick list of the current edit. Empty when the current column is not a pick column.
    pub fn suggestions(&self) -> Vec<String> {
        match (&self.edit, self.cols.get(self.col)) {
            (Some(e), Some(col)) if col.is_pick() => self
                .suggestions_for(self.col, &e.text)
                .into_iter()
                .map(|o| o.1)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Writes a canonical value into a cell and runs the checks again.
    pub fn set_value(&mut self, r: usize, c: usize, value: String) {
        if r >= self.rows.len() || c >= self.cols.len() {
            return;
        }
        self.bad.remove(&(r, c));
        self.server.remove(&(r, c));
        self.rows[r].cur[c] = value;
        self.touch(r, c);
        self.after_change(r, c);
    }

    /// Writes typed text into a cell. Text that does not parse stays in the cell with its message.
    pub fn set_text(&mut self, r: usize, c: usize, text: &str, pick: Option<usize>) {
        match self.parse(r, c, text, pick) {
            Ok(v) => self.set_value(r, c, v),
            Err(message) => {
                self.server.remove(&(r, c));
                self.bad.insert((r, c), (text.trim().to_string(), message));
                self.touch(r, c);
                self.after_change(r, c);
            }
        }
    }

    fn after_change(&mut self, r: usize, c: usize) {
        match self.cols[c].col {
            BulkEditColumn::Price | BulkEditColumn::Mrp => self.check_price(r),
            BulkEditColumn::Sku => self.check_skus(),
            BulkEditColumn::Weighed => self.recheck_on_hand(r),
            _ => {}
        }
    }

    /// The Weighed value of a row changed: the On hand cell is checked again with the new decimal places.
    fn recheck_on_hand(&mut self, r: usize) {
        let Some(oc) = self.column_index(&BulkEditColumn::OnHand) else {
            return;
        };
        let text = match self.bad.get(&(r, oc)) {
            Some((typed, _)) => typed.clone(),
            None if self.rows[r].cur[oc] != self.rows[r].orig[oc] => {
                self.format(oc, &self.rows[r].cur[oc]).replace(',', "")
            }
            None => return,
        };
        self.set_text(r, oc, &text, None);
    }

    // ---------- Checks between cells ----------

    fn check_rules(&mut self) {
        for r in 0..self.rows.len() {
            self.check_price(r);
        }
        self.check_skus();
    }

    /// Price <= MRP when MRP > 0. The problem shows on the price cell.
    fn check_price(&mut self, r: usize) {
        let (Some(pc), Some(mc)) = (
            self.column_index(&BulkEditColumn::Price),
            self.column_index(&BulkEditColumn::Mrp),
        ) else {
            return;
        };
        let had = self.rule.remove(&(r, pc)).is_some();
        let num = |c: usize| -> Option<i64> {
            if self.bad.contains_key(&(r, c)) {
                return None;
            }
            self.rows[r].cur[c].parse().ok()
        };
        if let (Some(price), Some(mrp)) = (num(pc), num(mc)) {
            // Only a changed cell gets the problem. Old data with a price above the MRP stays as it is.
            if mrp > 0 && price > mrp && (self.is_changed(r, pc) || self.is_changed(r, mc)) {
                self.rule.insert(
                    (r, pc),
                    format!(
                        "Price is above MRP ({}).",
                        cells::format_money(&mrp.to_string())
                    ),
                );
            }
        }
        if had || self.rule.contains_key(&(r, pc)) {
            self.touch(r, pc);
        }
    }

    /// A changed SKU must not be the SKU of a different row.
    fn check_skus(&mut self) {
        let Some(c) = self.column_index(&BulkEditColumn::Sku) else {
            return;
        };
        let mut count: HashMap<String, usize> = HashMap::new();
        for row in &self.rows {
            let s = row.cur[c].trim().to_lowercase();
            if !s.is_empty() {
                *count.entry(s).or_default() += 1;
            }
        }
        for r in 0..self.rows.len() {
            let s = self.rows[r].cur[c].trim().to_lowercase();
            let dup =
                !s.is_empty() && count.get(&s).copied().unwrap_or(0) > 1 && self.is_changed(r, c);
            let had = self.rule.contains_key(&(r, c));
            if dup {
                self.rule.insert(
                    (r, c),
                    format!(
                        "SKU {} is in the grid two times.",
                        self.rows[r].cur[c].trim()
                    ),
                );
            } else {
                self.rule.remove(&(r, c));
            }
            if dup != had {
                self.touch(r, c);
            }
        }
    }

    /// Adds the problems of the back-end check. Problems of hidden columns go to `hidden_errors`.
    pub fn set_server_errors(&mut self, errors: &[BulkValidationError]) {
        for key in std::mem::take(&mut self.server).into_keys() {
            self.touch(key.0, key.1);
        }
        self.hidden_errors.clear();
        for e in errors {
            let r = self.rows.iter().position(|row| row.id == e.product_id);
            let c = self.column_index(&e.column);
            match (r, c) {
                (Some(r), Some(c)) => {
                    self.server.insert((r, c), e.message.clone());
                    self.touch(r, c);
                }
                _ => {
                    let name = r.map(|r| self.rows[r].name.clone()).unwrap_or_default();
                    self.hidden_errors.push(if name.is_empty() {
                        e.message.clone()
                    } else {
                        format!("{name}: {}", e.message)
                    });
                }
            }
        }
    }

    // ---------- Counts and the save request ----------

    pub fn change_count(&self) -> usize {
        (0..self.rows.len())
            .map(|r| {
                (0..self.cols.len())
                    .filter(|c| self.is_changed(r, *c))
                    .count()
            })
            .sum()
    }

    pub fn error_count(&self) -> usize {
        let mut keys: HashSet<(usize, usize)> = self.bad.keys().copied().collect();
        keys.extend(self.rule.keys().copied());
        keys.extend(self.server.keys().copied());
        keys.len() + self.hidden_errors.len()
    }

    /// The first cell with a problem, in reading order.
    pub fn first_error(&self) -> Option<(usize, usize)> {
        let mut keys: Vec<(usize, usize)> = self
            .bad
            .keys()
            .chain(self.rule.keys())
            .chain(self.server.keys())
            .copied()
            .collect();
        keys.sort();
        keys.first().copied()
    }

    pub fn column_has_changes(&self, c: usize) -> bool {
        (0..self.rows.len()).any(|r| self.is_changed(r, c))
    }

    /// The changed cells for the save. Cells with a problem are not in the list.
    pub fn changes(&self) -> Vec<BulkCellChange> {
        let mut out = Vec::new();
        for (r, row) in self.rows.iter().enumerate() {
            for (c, col) in self.cols.iter().enumerate() {
                if row.cur[c] != row.orig[c] && !self.bad.contains_key(&(r, c)) {
                    out.push(BulkCellChange {
                        product_id: row.id.clone(),
                        column: col.col.clone(),
                        old_value: row.orig[c].clone(),
                        new_value: row.cur[c].clone(),
                    });
                }
            }
        }
        out
    }

    /// The changes by column: [("Price", 2), ("On hand", 1)].
    pub fn change_summary(&self) -> Vec<(String, usize)> {
        let mut out: Vec<(String, usize)> = Vec::new();
        for (c, col) in self.cols.iter().enumerate() {
            let n = (0..self.rows.len())
                .filter(|r| self.is_changed(*r, c))
                .count();
            if n > 0 {
                out.push((col.title.clone(), n));
            }
        }
        out
    }

    /// The changed cells, to put back after a reload (other columns, other store, a conflict).
    pub fn pending(&self) -> Vec<Pending> {
        let mut out = Vec::new();
        for (r, row) in self.rows.iter().enumerate() {
            for (c, col) in self.cols.iter().enumerate() {
                let typed = self.bad.get(&(r, c)).map(|b| b.0.clone());
                if typed.is_some() || row.cur[c] != row.orig[c] {
                    out.push(Pending {
                        product_id: row.id.clone(),
                        column: col.col.clone(),
                        typed: typed.is_some(),
                        value: typed.unwrap_or_else(|| row.cur[c].clone()),
                    });
                }
            }
        }
        out
    }

    /// Puts changes back after a reload. Changes of products or columns that are not in the grid go.
    pub fn apply_pending(&mut self, pending: &[Pending]) {
        for p in pending {
            let (Some(r), Some(c)) = (
                self.rows.iter().position(|row| row.id == p.product_id),
                self.column_index(&p.column),
            ) else {
                continue;
            };
            if p.typed {
                self.set_text(r, c, &p.value, None);
            } else {
                self.set_value(r, c, p.value.clone());
            }
        }
    }

    /// After a save: the cells of the saved request get their new value as the loaded value. A cell that the
    /// user changed again while the save ran keeps its new change (it is not in the database yet).
    pub fn mark_saved_with(&mut self, saved: &[BulkCellChange]) {
        for ch in saved {
            let (Some(r), Some(c)) = (
                self.rows.iter().position(|row| row.id == ch.product_id),
                self.column_index(&ch.column),
            ) else {
                continue;
            };
            self.rows[r].orig[c] = ch.new_value.clone();
            self.server.remove(&(r, c));
            self.touch(r, c);
        }
        self.hidden_errors.clear();
        self.rule.clear();
        self.check_rules();
    }

    /// Discards all changes.
    pub fn discard(&mut self) {
        for row in &mut self.rows {
            row.cur = row.orig.clone();
        }
        self.bad.clear();
        self.rule.clear();
        self.server.clear();
        self.hidden_errors.clear();
        self.edit = None;
        self.check_rules();
    }

    // ---------- Cursor ----------

    fn clamp(&mut self) {
        self.row = self.row.min(self.rows.len().saturating_sub(1));
        self.col = self.col.min(self.cols.len().saturating_sub(1));
    }

    /// Moves to a cell. It touches the old and the new cell.
    pub fn go(&mut self, r: usize, c: usize) {
        if self.is_empty() {
            return;
        }
        let (or, oc) = (self.row, self.col);
        self.row = r;
        self.col = c;
        self.clamp();
        self.touch(or, oc);
        let (nr, nc) = (self.row, self.col);
        self.touch(nr, nc);
    }

    /// Next cell in reading order. At the end of a row it goes to the first cell of the next row.
    fn next(&mut self) {
        if self.col + 1 < self.cols.len() {
            self.go(self.row, self.col + 1);
        } else if self.row + 1 < self.rows.len() {
            self.go(self.row + 1, 0);
        }
    }

    fn is_last_cell(&self) -> bool {
        self.row + 1 >= self.rows.len() && self.col + 1 >= self.cols.len()
    }

    fn prev(&mut self) {
        if self.col > 0 {
            self.go(self.row, self.col - 1);
        } else if self.row > 0 {
            self.go(self.row - 1, self.cols.len() - 1);
        }
    }

    fn down(&mut self, n: usize) {
        self.go(
            (self.row + n).min(self.rows.len().saturating_sub(1)),
            self.col,
        );
    }

    fn up(&mut self, n: usize) {
        self.go(self.row.saturating_sub(n), self.col);
    }

    // ---------- Edit ----------

    fn editable(&self) -> bool {
        !self.is_empty() && self.cols[self.col].editor != Editor::ReadOnly
    }

    /// Starts the edit of the current cell. `typed` = the first character (it replaces the value).
    pub fn start_edit(&mut self, typed: Option<&str>) -> bool {
        if !self.editable() {
            return false;
        }
        let text = match typed {
            Some(t) => t.to_string(),
            None => self.edit_text(self.row, self.col),
        };
        self.edit = Some(Edit {
            text,
            pick: 0,
            picked: false,
            select_all: typed.is_none(),
        });
        self.touch(self.row, self.col);
        true
    }

    /// Ends the edit with the typed text.
    pub fn commit(&mut self, text: &str) {
        let Some(edit) = self.edit.take() else { return };
        let (r, c) = (self.row, self.col);
        let is_pick = self.cols[c].is_pick();
        // A pick cell uses the highlighted suggestion when the user chose it, or when there is text to match.
        let pick = (is_pick && (edit.picked || !text.trim().is_empty())).then_some(edit.pick);
        // No change of the text = no change of the value (a money cell can show "1899.00" for "1,899.00").
        if text == self.edit_text(r, c)
            && !self.bad.contains_key(&(r, c))
            && !(is_pick && edit.picked)
        {
            self.touch(r, c);
            return;
        }
        self.set_text(r, c, text, pick);
    }

    /// Ends the edit. The cell keeps its value.
    pub fn cancel(&mut self) {
        if self.edit.take().is_some() {
            self.touch(self.row, self.col);
        }
    }

    /// Toggles the tick box of the current cell.
    pub fn toggle(&mut self) -> bool {
        if self.is_empty() || !self.cols[self.col].is_tick() {
            return false;
        }
        let (r, c) = (self.row, self.col);
        let on = self.rows[r].cur[c] == "1";
        // A custom yes/no field with no value counts as "No".
        self.set_value(r, c, if on { "0" } else { "1" }.into());
        true
    }

    /// Clears the current cell when the column allows an empty value.
    fn clear(&mut self) -> bool {
        if self.is_empty() || !self.cols[self.col].allows_empty() {
            return false;
        }
        self.set_value(self.row, self.col, String::new());
        true
    }

    /// A key when no edit is open.
    pub fn key(&mut self, key: Key) -> Step {
        if self.edit.is_some() {
            let text = self
                .edit
                .as_ref()
                .map(|e| e.text.clone())
                .unwrap_or_default();
            return self.edit_key(key, &text);
        }
        if self.is_empty() {
            return IGNORED;
        }
        match key {
            Key::Up => self.up(1),
            Key::Down => self.down(1),
            Key::PageUp => self.up(PAGE_ROWS),
            Key::PageDown => self.down(PAGE_ROWS),
            // Tab at the last cell and Shift+Tab at the first cell go on: the focus leaves the table.
            Key::Tab if self.is_last_cell() => return IGNORED,
            Key::BackTab if self.row == 0 && self.col == 0 => return IGNORED,
            Key::Right | Key::Tab => self.next(),
            Key::Left | Key::BackTab => self.prev(),
            Key::Home => self.go(self.row, 0),
            Key::End => self.go(self.row, self.cols.len() - 1),
            Key::First => self.go(0, self.col),
            Key::Last => self.go(self.rows.len() - 1, self.col),
            Key::Save => {
                return Step {
                    handled: true,
                    save: true,
                }
            }
            Key::Escape => return IGNORED,
            Key::Space => {
                if !self.toggle() {
                    self.start_edit(Some(""));
                }
            }
            Key::Enter => {
                // A tick box has no input: Enter goes down.
                if self.cols[self.col].is_tick() || !self.start_edit(None) {
                    self.down(1);
                }
            }
            Key::Delete => {
                self.clear();
            }
            Key::Backspace => {
                self.start_edit(Some(""));
            }
            Key::Char(t) => {
                if self.cols[self.col].is_tick() {
                    // y / n / 1 / 0 set a tick box.
                    if let Some(on) = rasidu_core::custom::parse_yes_no(&t) {
                        let (r, c) = (self.row, self.col);
                        self.set_value(r, c, if on { "1" } else { "0" }.into());
                    }
                } else {
                    self.start_edit(Some(&t));
                }
            }
        }
        HANDLED
    }

    /// A key while the edit is open. `text` = the text of the input now.
    pub fn edit_key(&mut self, key: Key, text: &str) -> Step {
        let pick_list = self.cols.get(self.col).is_some_and(|c| c.is_pick());
        if let Some(e) = self.edit.as_mut() {
            e.text = text.to_string();
        }
        match key {
            Key::Escape => self.cancel(),
            Key::Enter => {
                self.commit(text);
                self.down(1);
            }
            Key::Tab => {
                self.commit(text);
                self.next();
            }
            Key::BackTab => {
                self.commit(text);
                self.prev();
            }
            Key::Up | Key::Down if pick_list => {
                let n = self.suggestions().len();
                if let Some(e) = self.edit.as_mut() {
                    e.pick = match key {
                        // The first Down highlights the first suggestion when the text is empty.
                        Key::Down if !e.picked && e.text.trim().is_empty() => 0,
                        Key::Up => e.pick.saturating_sub(1),
                        _ => (e.pick + 1).min(n.saturating_sub(1)),
                    };
                    e.picked = n > 0;
                }
            }
            Key::Up => {
                self.commit(text);
                self.up(1);
            }
            Key::Down => {
                self.commit(text);
                self.down(1);
            }
            Key::Save => {
                self.commit(text);
                return Step {
                    handled: true,
                    save: true,
                };
            }
            _ => return IGNORED,
        }
        HANDLED
    }

    /// The text of the input changed (each typed character).
    pub fn edit_changed(&mut self, text: &str) {
        if let Some(e) = self.edit.as_mut() {
            if e.text != text {
                e.text = text.to_string();
                e.pick = 0;
                e.picked = false;
            }
        }
    }

    /// A click on a cell. A double click starts the edit. A click on the current tick cell toggles it.
    /// The UI sends a double click as "click, click, double click", so a double click on a tick cell does
    /// nothing more: the second click toggled it already.
    pub fn click(&mut self, r: usize, c: usize, double: bool) {
        if self.is_empty() {
            return;
        }
        if let Some(e) = self.edit.clone() {
            if (r, c) == (self.row, self.col) {
                return;
            }
            self.commit(&e.text);
        }
        let same = (r, c) == (self.row, self.col);
        self.go(r, c);
        if self.cols[self.col].is_tick() {
            if same && !double {
                self.toggle();
            }
        } else if double {
            self.start_edit(None);
        }
    }

    /// A click on the product name of a row: the row becomes current in the same column. No value changes.
    pub fn select_row(&mut self, r: usize) {
        if self.is_empty() {
            return;
        }
        if let Some(e) = self.edit.clone() {
            if r == self.row {
                return;
            }
            self.commit(&e.text);
        }
        self.go(r, self.col);
    }

    /// The date of the open edit of a date cell, for the date picker: (year, month, day). Today when the cell
    /// is empty. `None` when the edit is not on a date cell.
    pub fn edit_date(&self) -> Option<(i32, u32, u32)> {
        use chrono::Datelike;
        let col = self.cols.get(self.col)?;
        if !matches!(
            col.editor,
            Editor::Custom {
                field_type: CustomFieldType::Date,
                ..
            }
        ) {
            return None;
        }
        let text = match &self.edit {
            Some(e) => e.text.clone(),
            None => self
                .rows
                .get(self.row)
                .and_then(|r| r.cur.get(self.col))
                .cloned()
                .unwrap_or_default(),
        };
        let d = rasidu_core::custom::parse_date(&text)
            .and_then(|iso| crate::dates::parse_iso(&iso))
            .or_else(|| crate::dates::parse_user_date(&text, crate::dates::today_local()))
            .unwrap_or_else(crate::dates::today_local);
        Some((d.year(), d.month(), d.day()))
    }

    /// The date picker gave a date: the open edit of the date cell ends with it.
    pub fn pick_date(&mut self, year: i32, month: u32, day: u32) {
        if self.edit_date().is_none() {
            return;
        }
        let text = format!("{day:02}/{month:02}/{year:04}");
        self.commit(&text);
    }

    /// The text that a screen reader says for the current cell: "Row 3 of 6, Shampoo, Price: 429.00,
    /// changed, Price is above MRP (400.00)."
    pub fn describe_current(&self) -> String {
        let (r, c) = (self.row, self.col);
        let (Some(row), Some(col)) = (self.rows.get(r), self.cols.get(c)) else {
            return String::new();
        };
        let v = self.view(r, c);
        let value = if v.tick >= 0 {
            if v.tick == 1 { "ticked" } else { "not ticked" }.to_string()
        } else if v.muted {
            "empty".to_string()
        } else {
            v.text
        };
        let mut out = format!(
            "Row {} of {}, {}, {}: {}",
            r + 1,
            self.rows.len(),
            row.name,
            col.title,
            value
        );
        if self.is_changed(r, c) {
            out.push_str(", changed, not saved");
        }
        if let Some(e) = self.error_at(r, c) {
            out.push_str(", problem: ");
            out.push_str(&e);
        }
        out
    }

    /// Picks a suggestion with the mouse.
    pub fn pick_suggestion(&mut self, index: usize) {
        if let Some(e) = self.edit.as_mut() {
            e.pick = index;
            e.picked = true;
            let text = e.text.clone();
            self.commit(&text);
        }
    }

    /// The column at a position in the scrolled part of a row (0 = the left edge of the first column).
    pub fn column_at(&self, x: f32) -> Option<usize> {
        let mut left = 0.0;
        for (i, c) in self.cols.iter().enumerate() {
            if x >= left && x < left + c.width {
                return Some(i);
            }
            left += c.width;
        }
        None
    }

    /// The left edge of each column, and the total width.
    pub fn x_positions(&self) -> (Vec<f32>, f32) {
        let mut out = Vec::with_capacity(self.cols.len());
        let mut x = 0.0;
        for c in &self.cols {
            out.push(x);
            x += c.width;
        }
        (out, x)
    }
}

/// The columns of the "Columns" menu, in the order of the table: the standard columns, On hand, the active
/// custom fields, then Weighed and Active (the prototype order). On hand needs `stock.adjust`.
/// A column that the user adds goes to its place in this order, so the other columns do not move.
pub fn available_columns(defs: &[CustomFieldDef], can_stock: bool) -> Vec<BulkEditColumn> {
    let flags = [BulkEditColumn::Weighed, BulkEditColumn::Active];
    let mut out: Vec<BulkEditColumn> = BulkEditColumn::STANDARD
        .iter()
        .filter(|c| !flags.contains(c) && **c != BulkEditColumn::OnHand)
        .cloned()
        .collect();
    if can_stock {
        out.push(BulkEditColumn::OnHand);
    }
    out.extend(
        defs.iter()
            .filter(|d| d.is_active)
            .map(|d| BulkEditColumn::Custom(d.key.clone())),
    );
    out.extend(flags);
    out
}

/// The columns that the grid shows first: SKU, MRP, Price, On hand, Active, and the custom fields that are
/// columns in the products list.
pub fn default_columns(defs: &[CustomFieldDef], can_stock: bool) -> Vec<BulkEditColumn> {
    let mut out = vec![
        BulkEditColumn::Sku,
        BulkEditColumn::Mrp,
        BulkEditColumn::Price,
    ];
    if can_stock {
        out.push(BulkEditColumn::OnHand);
    }
    out.extend(
        defs.iter()
            .filter(|d| d.is_active && d.show_in_list)
            .map(|d| BulkEditColumn::Custom(d.key.clone())),
    );
    out.push(BulkEditColumn::Active);
    out
}

/// Puts the chosen columns in the order of `available_columns`. Unknown columns go.
pub fn ordered(chosen: &[BulkEditColumn], available: &[BulkEditColumn]) -> Vec<BulkEditColumn> {
    available
        .iter()
        .filter(|c| chosen.contains(c))
        .cloned()
        .collect()
}

/// "4 unsaved changes".
pub fn unsaved_text(n: usize) -> String {
    match n {
        0 => "No changes".into(),
        1 => "1 unsaved change".into(),
        n => format!("{n} unsaved changes"),
    }
}

/// The summary for the leave dialog: "Price (2), On hand (1)".
pub fn summary_text(parts: &[(String, usize)]) -> String {
    parts
        .iter()
        .map(|(t, n)| format!("{t} ({n})"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts() -> Vec<(String, String)> {
        vec![
            ("c1".into(), "Cosmetics".into()),
            ("c2".into(), "Grocery".into()),
            ("c3".into(), "Hair care".into()),
        ]
    }

    fn def(key: &str, label: &str, t: CustomFieldType) -> CustomFieldDef {
        CustomFieldDef {
            id: format!("id-{key}"),
            key: format!("custom.{key}"),
            label: label.into(),
            field_type: t,
            unit: if t == CustomFieldType::Number {
                "months".into()
            } else {
                String::new()
            },
            is_active: true,
            show_in_list: true,
            ..CustomFieldDef::default()
        }
    }

    /// Columns: SKU, Category, MRP, Price, On hand, Active, Colour, Warranty, Imported.
    fn grid() -> Grid {
        let cols = vec![
            Column::standard(BulkEditColumn::Sku, vec![]),
            Column::standard(BulkEditColumn::Category, opts()),
            Column::standard(BulkEditColumn::Mrp, vec![]),
            Column::standard(BulkEditColumn::Price, vec![]),
            Column::standard(BulkEditColumn::OnHand, vec![]),
            Column::standard(BulkEditColumn::Active, vec![]),
            Column::custom(&def("colour", "Colour", CustomFieldType::Text)),
            Column::custom(&def("warranty", "Warranty", CustomFieldType::Number)),
            Column::custom(&def("imported", "Imported", CustomFieldType::YesNo)),
        ];
        let row = |id: &str, sku: &str, mrp: &str, price: &str, weighed: bool| {
            Row::new(BulkEditRow {
                product_id: id.into(),
                name: format!("Product {id}"),
                sku: sku.into(),
                is_weighed: weighed,
                values: vec![
                    sku.into(),
                    "c1".into(),
                    mrp.into(),
                    price.into(),
                    "38000".into(),
                    "1".into(),
                    "Ruby Red".into(),
                    "".into(),
                    "1".into(),
                ],
            })
        };
        Grid::new(
            cols,
            vec![
                row("p1", "LIP-MAT-04", "499000000", "449000000", false),
                row("p2", "LIP-MAT-05", "499000000", "449000000", false),
                row("p3", "KJ-01", "110000000", "99000000", true),
            ],
        )
    }

    fn press(g: &mut Grid, keys: &[Key]) {
        for k in keys {
            g.key(k.clone());
        }
    }

    #[test]
    fn keys_map_from_slint_events() {
        use slint::platform::Key as K;
        let s = |k: K| char::from(k).to_string();
        assert_eq!(Key::from_event(&s(K::Tab), false, false), Some(Key::Tab));
        assert_eq!(Key::from_event(&s(K::Tab), true, false), Some(Key::BackTab));
        assert_eq!(
            Key::from_event(&s(K::Backtab), true, false),
            Some(Key::BackTab)
        );
        assert_eq!(
            Key::from_event(&s(K::Return), false, false),
            Some(Key::Enter)
        );
        assert_eq!(Key::from_event("s", false, true), Some(Key::Save));
        assert_eq!(Key::from_event("a", false, true), None);
        assert_eq!(
            Key::from_event("7", false, false),
            Some(Key::Char("7".into()))
        );
        assert_eq!(Key::from_event(" ", false, false), Some(Key::Space));
        assert_eq!(Key::from_event(&s(K::F2), false, false), None);
        assert_eq!(Key::from_event(&s(K::Shift), false, false), None);
    }

    #[test]
    fn tab_and_arrows_move_in_reading_order_and_stop_at_the_edges() {
        let mut g = grid();
        assert_eq!((g.row, g.col), (0, 0));
        press(&mut g, &[Key::Left, Key::Up]);
        assert_eq!((g.row, g.col), (0, 0));
        press(&mut g, &[Key::Tab, Key::Right]);
        assert_eq!((g.row, g.col), (0, 2));
        // Tab at the end of a row goes to the first cell of the next row; Shift+Tab goes back.
        g.go(0, 8);
        press(&mut g, &[Key::Tab]);
        assert_eq!((g.row, g.col), (1, 0));
        press(&mut g, &[Key::BackTab]);
        assert_eq!((g.row, g.col), (0, 8));
        press(&mut g, &[Key::Down, Key::Down, Key::Down]);
        assert_eq!((g.row, g.col), (2, 8));
        press(&mut g, &[Key::Home, Key::First]);
        assert_eq!((g.row, g.col), (0, 0));
        press(&mut g, &[Key::End, Key::Last]);
        assert_eq!((g.row, g.col), (2, 8));
        // The last cell: the table does not use Tab, so the focus can leave the table.
        assert!(!g.key(Key::Tab).handled);
        assert_eq!((g.row, g.col), (2, 8));
        g.go(0, 0);
        assert!(!g.key(Key::BackTab).handled);
        assert!(g.key(Key::Tab).handled);
    }

    #[test]
    fn typing_starts_the_edit_enter_commits_and_moves_down() {
        let mut g = grid();
        g.go(0, 3);
        g.key(Key::Char("4".into()));
        assert_eq!(
            g.edit.as_ref().map(|e| (e.text.as_str(), e.select_all)),
            Some(("4", false))
        );
        let step = g.edit_key(Key::Enter, "429");
        assert!(step.handled && !step.save);
        assert!(g.edit.is_none());
        assert_eq!((g.row, g.col), (1, 3));
        assert_eq!(g.rows[0].cur[3], "429000000");
        assert!(g.is_changed(0, 3));
        let v = g.view(0, 3);
        assert_eq!((v.text.as_str(), v.tone), ("429.00", 1));
        assert_eq!(g.change_count(), 1);
    }

    #[test]
    fn enter_opens_the_edit_with_the_value_and_esc_cancels() {
        let mut g = grid();
        g.go(0, 2);
        g.key(Key::Enter);
        let e = g.edit.clone().expect("edit");
        assert_eq!(e.text, "499.00");
        assert!(e.select_all);
        g.edit_key(Key::Escape, "1");
        assert!(g.edit.is_none());
        assert_eq!(g.rows[0].cur[2], "499000000");
        assert_eq!((g.row, g.col), (0, 2));
        // The same text again is no change.
        g.key(Key::Enter);
        g.edit_key(Key::Enter, "499.00");
        assert_eq!(g.change_count(), 0);
    }

    #[test]
    fn tab_commits_and_moves_right_shift_tab_moves_left() {
        let mut g = grid();
        g.go(0, 6);
        g.key(Key::Char("N".into()));
        g.edit_key(Key::Tab, "Nude");
        assert_eq!((g.row, g.col), (0, 7));
        assert_eq!(g.rows[0].cur[6], "Nude");
        g.key(Key::Char("2".into()));
        g.edit_key(Key::BackTab, "24");
        assert_eq!((g.row, g.col), (0, 6));
        assert_eq!(g.rows[0].cur[7], "24");
        assert_eq!(g.view(0, 7).text, "24");
    }

    #[test]
    fn space_toggles_a_tick_cell_and_y_n_set_it() {
        let mut g = grid();
        g.go(1, 5);
        g.key(Key::Space);
        assert_eq!(g.rows[1].cur[5], "0");
        assert_eq!(g.view(1, 5).tick, 0);
        g.key(Key::Space);
        assert_eq!(g.rows[1].cur[5], "1");
        assert!(!g.is_changed(1, 5), "back to the old value = no change");
        g.go(1, 8);
        g.key(Key::Char("n".into()));
        assert_eq!(g.rows[1].cur[8], "0");
        // Enter on a tick cell goes down; there is no input.
        g.key(Key::Enter);
        assert!(g.edit.is_none());
        assert_eq!((g.row, g.col), (2, 8));
    }

    #[test]
    fn price_above_mrp_is_an_error_that_blocks_the_save() {
        let mut g = grid();
        g.go(2, 3);
        g.key(Key::Char("1".into()));
        g.edit_key(Key::Enter, "129");
        assert_eq!(
            g.error_at(2, 3).as_deref(),
            Some("Price is above MRP (110.00).")
        );
        assert_eq!(g.view(2, 3).tone, 2);
        assert_eq!(g.error_count(), 1);
        assert_eq!(g.first_error(), Some((2, 3)));
        // A higher MRP solves the problem.
        g.go(2, 2);
        g.key(Key::Char("1".into()));
        g.edit_key(Key::Enter, "150");
        assert_eq!(g.error_at(2, 3), None);
        assert_eq!(g.error_count(), 0);
        assert_eq!(g.changes().len(), 2);
    }

    #[test]
    fn bad_text_stays_in_the_cell_with_its_message() {
        let mut g = grid();
        g.go(0, 7);
        g.key(Key::Char("a".into()));
        g.edit_key(Key::Enter, "abc");
        assert_eq!(g.view(0, 7).text, "abc");
        assert_eq!(g.error_at(0, 7).as_deref(), Some("Must be a number."));
        assert!(g.changes().is_empty(), "a bad cell is not in the save");
        assert_eq!(g.change_count(), 1);
        // Negative money and too many decimals.
        g.go(0, 3);
        g.key(Key::Char("-".into()));
        g.edit_key(Key::Enter, "-5");
        assert_eq!(
            g.error_at(0, 3).as_deref(),
            Some("The amount cannot be negative.")
        );
        // On hand: whole units for a product that is not weighed, 3 decimals for a weighed product.
        g.go(0, 4);
        g.key(Key::Char("1".into()));
        g.edit_key(Key::Enter, "1.5");
        assert_eq!(g.error_at(0, 4).as_deref(), Some("Must be a whole number."));
        g.go(2, 4);
        g.key(Key::Char("1".into()));
        g.edit_key(Key::Enter, "1.255");
        assert_eq!(g.error_at(2, 4), None);
        assert_eq!(g.rows[2].cur[4], "1255");
        // Delete on a money cell does nothing; on a custom cell it clears the value.
        g.go(1, 3);
        g.key(Key::Delete);
        assert!(!g.is_changed(1, 3));
        g.go(1, 6);
        g.key(Key::Delete);
        assert_eq!(g.rows[1].cur[6], "");
        assert!(g.view(1, 6).muted);
    }

    #[test]
    fn a_duplicate_sku_is_an_error_on_the_changed_row() {
        let mut g = grid();
        g.go(1, 0);
        g.key(Key::Char("L".into()));
        g.edit_key(Key::Enter, "lip-mat-04");
        assert!(g.error_at(1, 0).is_some());
        assert_eq!(
            g.error_at(0, 0),
            None,
            "the row that did not change has no error"
        );
        g.go(1, 0);
        g.key(Key::Enter);
        g.edit_key(Key::Enter, "LIP-MAT-06");
        assert_eq!(g.error_count(), 0);
    }

    #[test]
    fn pick_cells_take_a_name_from_the_list() {
        let mut g = grid();
        g.go(0, 1);
        assert_eq!(g.view(0, 1).text, "Cosmetics");
        g.key(Key::Char("h".into()));
        g.edit_changed("ha");
        assert_eq!(g.suggestions(), vec!["Hair care".to_string()]);
        g.edit_key(Key::Enter, "ha");
        assert_eq!(g.rows[0].cur[1], "c3");
        // Up and Down move in the list while the edit is open.
        g.go(0, 1);
        g.key(Key::Char("c".into()));
        g.edit_changed("r");
        assert_eq!(
            g.suggestions(),
            vec!["Grocery".to_string(), "Hair care".to_string()]
        );
        g.edit_key(Key::Down, "r");
        assert_eq!(g.edit.as_ref().map(|e| e.pick), Some(1));
        assert_eq!(
            (g.row, g.col),
            (0, 1),
            "the cursor stays while the list is open"
        );
        g.edit_key(Key::Enter, "r");
        assert_eq!(g.rows[0].cur[1], "c3");
        // A name that is not in the list is an error. Empty = no category.
        g.go(1, 1);
        g.key(Key::Char("z".into()));
        g.edit_key(Key::Enter, "zzz");
        assert_eq!(
            g.error_at(1, 1).as_deref(),
            Some("Pick a category from the list.")
        );
        g.go(1, 1);
        g.key(Key::Delete);
        assert_eq!(g.rows[1].cur[1], "");
        assert_eq!(g.error_at(1, 1), None);
    }

    #[test]
    fn a_pick_from_an_empty_input_takes_the_highlighted_name() {
        let mut g = grid();
        // Backspace opens an empty input. Down highlights the first name, Down again the second.
        g.go(0, 1);
        g.key(Key::Backspace);
        assert_eq!(g.suggestions().len(), 3);
        g.edit_key(Key::Down, "");
        assert_eq!(g.edit.as_ref().map(|e| (e.pick, e.picked)), Some((0, true)));
        g.edit_key(Key::Down, "");
        g.edit_key(Key::Enter, "");
        assert_eq!(g.rows[0].cur[1], "c2", "Grocery, not an empty category");
        // A row with no category: a click on a name of the list sets it.
        g.go(1, 1);
        g.key(Key::Delete);
        assert_eq!(g.rows[1].cur[1], "");
        g.key(Key::Backspace);
        g.pick_suggestion(2);
        assert_eq!(g.rows[1].cur[1], "c3");
        // Enter on an empty input with no highlight clears the category.
        g.go(2, 1);
        g.key(Key::Backspace);
        g.edit_key(Key::Enter, "");
        assert_eq!(g.rows[2].cur[1], "");
    }

    #[test]
    fn on_hand_decimals_follow_the_weighed_value_of_the_grid() {
        let cols = vec![
            Column::standard(BulkEditColumn::OnHand, vec![]),
            Column::standard(BulkEditColumn::Weighed, vec![]),
        ];
        let row = |id: &str, weighed: bool| {
            Row::new(BulkEditRow {
                product_id: id.into(),
                name: id.into(),
                sku: String::new(),
                is_weighed: weighed,
                values: vec!["1000".into(), if weighed { "1" } else { "0" }.into()],
            })
        };
        let mut g = Grid::new(cols, vec![row("a", false), row("b", true)]);
        // Not weighed: 1.255 is an error. Tick Weighed: the same text is good.
        g.go(0, 0);
        g.key(Key::Char("1".into()));
        g.edit_key(Key::Enter, "1.255");
        assert_eq!(g.error_at(0, 0).as_deref(), Some("Must be a whole number."));
        g.go(0, 1);
        g.key(Key::Space);
        assert_eq!(g.error_at(0, 0), None);
        assert_eq!(g.rows[0].cur[0], "1255");
        // Weighed: untick Weighed and the 3 decimals become an error.
        g.go(1, 0);
        g.key(Key::Char("2".into()));
        g.edit_key(Key::Enter, "2.5");
        assert_eq!(g.error_at(1, 0), None);
        g.go(1, 1);
        g.key(Key::Space);
        assert_eq!(g.error_at(1, 0).as_deref(), Some("Must be a whole number."));
    }

    #[test]
    fn a_date_cell_takes_the_date_of_the_picker() {
        let mut g = Grid::new(
            vec![Column::custom(&def(
                "launch",
                "Launch",
                CustomFieldType::Date,
            ))],
            vec![Row::new(BulkEditRow {
                product_id: "p1".into(),
                name: "Soap".into(),
                sku: String::new(),
                is_weighed: false,
                values: vec!["2026-03-12".into()],
            })],
        );
        assert_eq!(g.edit_date(), Some((2026, 3, 12)));
        g.key(Key::Enter);
        g.pick_date(2026, 12, 24);
        assert!(g.edit.is_none());
        assert_eq!(g.rows[0].cur[0], "2026-12-24");
        assert!(g
            .describe_current()
            .starts_with("Row 1 of 1, Soap, Launch: "));
        assert!(g.describe_current().ends_with("changed, not saved"));
        // A picker date for a cell that is not a date does nothing.
        let mut g = grid();
        g.go(0, 3);
        g.key(Key::Enter);
        assert_eq!(g.edit_date(), None);
        g.pick_date(2026, 1, 1);
        assert_eq!(g.rows[0].cur[3], "449000000");
    }

    #[test]
    fn server_errors_map_to_cells_and_hidden_columns() {
        let mut g = grid();
        g.set_server_errors(&[
            BulkValidationError {
                product_id: "p2".into(),
                column: BulkEditColumn::Sku,
                message: "SKU is in use.".into(),
            },
            BulkValidationError {
                product_id: "p1".into(),
                column: BulkEditColumn::Hsn,
                message: "HSN must be 4, 6, or 8 digits.".into(),
            },
        ]);
        assert_eq!(g.error_at(1, 0).as_deref(), Some("SKU is in use."));
        assert_eq!(
            g.hidden_errors,
            vec!["Product p1: HSN must be 4, 6, or 8 digits.".to_string()]
        );
        assert_eq!(g.error_count(), 2);
        // An edit of the cell removes its back-end problem.
        g.go(1, 0);
        g.key(Key::Char("X".into()));
        g.edit_key(Key::Enter, "X-1");
        assert_eq!(g.error_at(1, 0), None);
    }

    #[test]
    fn save_request_discard_and_mark_saved() {
        let mut g = grid();
        g.go(0, 3);
        g.key(Key::Char("4".into()));
        g.edit_key(Key::Tab, "429");
        g.key(Key::Char("4".into()));
        g.edit_key(Key::Enter, "40");
        let ch = g.changes();
        assert_eq!(ch.len(), 2);
        assert_eq!(
            ch[0],
            BulkCellChange {
                product_id: "p1".into(),
                column: BulkEditColumn::Price,
                old_value: "449000000".into(),
                new_value: "429000000".into()
            }
        );
        assert_eq!(ch[1].column, BulkEditColumn::OnHand);
        assert_eq!(ch[1].new_value, "40000");
        assert_eq!(summary_text(&g.change_summary()), "Price (1), On hand (1)");
        assert!(g.column_has_changes(3) && !g.column_has_changes(0));
        // The user changes the MRP while the save runs. The save marks only the cells that it sent.
        g.go(1, 2);
        g.key(Key::Char("5".into()));
        g.edit_key(Key::Enter, "520");
        g.mark_saved_with(&ch);
        assert_eq!(g.change_count(), 1);
        assert!(g.is_changed(1, 2), "the later change is not saved yet");
        assert_eq!(g.rows[0].orig[3], "429000000");
        assert_eq!(g.changes()[0].column, BulkEditColumn::Mrp);
        g.discard();
        assert_eq!(g.change_count(), 0);
        g.go(0, 3);
        g.key(Key::Char("1".into()));
        g.edit_key(Key::Enter, "1");
        assert_eq!(g.change_count(), 1);
        g.discard();
        assert_eq!(g.change_count(), 0);
        assert_eq!(unsaved_text(4), "4 unsaved changes");
        assert_eq!(unsaved_text(1), "1 unsaved change");
    }

    #[test]
    fn a_reload_keeps_the_changes() {
        let mut g = grid();
        g.go(0, 3);
        g.key(Key::Char("4".into()));
        g.edit_key(Key::Enter, "429");
        g.go(1, 7);
        g.key(Key::Char("x".into()));
        g.edit_key(Key::Enter, "xx");
        let p = g.pending();
        assert_eq!(p.len(), 2);
        assert!(p.iter().any(|x| x.typed && x.value == "xx"));
        let mut fresh = grid();
        fresh.apply_pending(&p);
        assert_eq!(fresh.rows[0].cur[3], "429000000");
        assert_eq!(fresh.error_at(1, 7).as_deref(), Some("Must be a number."));
        assert_eq!(fresh.change_count(), 2);
    }

    #[test]
    fn ctrl_s_commits_the_open_edit_and_asks_to_save() {
        let mut g = grid();
        g.go(0, 6);
        g.key(Key::Char("B".into()));
        let step = g.edit_key(Key::Save, "Black");
        assert!(step.save);
        assert_eq!(g.rows[0].cur[6], "Black");
        assert!(g.key(Key::Save).save);
    }

    #[test]
    fn clicks_select_toggle_and_start_the_edit() {
        let mut g = grid();
        g.click(1, 3, false);
        assert_eq!((g.row, g.col), (1, 3));
        assert!(g.edit.is_none());
        g.click(1, 3, true);
        assert!(g.edit.is_some());
        // A click on a different cell commits the open edit.
        g.edit_changed("300");
        g.click(2, 5, false);
        assert_eq!(g.rows[1].cur[3], "300000000");
        assert_eq!(
            g.rows[2].cur[5], "1",
            "the first click on a tick cell only selects it"
        );
        g.click(2, 5, false);
        assert_eq!(g.rows[2].cur[5], "0");
        // A double click arrives as click, click, double click: one toggle in all.
        g.click(1, 8, false);
        g.click(1, 8, false);
        g.click(1, 8, true);
        assert_eq!(g.rows[1].cur[8], "0");
        // A click on the product name selects the row in the same column. No value changes.
        g.go(0, 5);
        g.select_row(0);
        g.select_row(2);
        assert_eq!((g.row, g.col), (2, 5));
        assert_eq!(g.rows[0].cur[5], "1");
        assert_eq!(g.rows[2].cur[5], "0");
        let (xs, total) = g.x_positions();
        assert_eq!(xs[1], 130.0);
        assert_eq!(g.column_at(131.0), Some(1));
        assert_eq!(g.column_at(total + 1.0), None);
    }

    #[test]
    fn columns_menu_lists_standard_and_custom_columns() {
        let defs = vec![
            def("colour", "Colour", CustomFieldType::Text),
            CustomFieldDef {
                is_active: false,
                ..def("old", "Old", CustomFieldType::Text)
            },
        ];
        let all = available_columns(&defs, false);
        assert!(!all.contains(&BulkEditColumn::OnHand));
        assert!(all.contains(&BulkEditColumn::Custom("custom.colour".into())));
        assert!(!all.contains(&BulkEditColumn::Custom("custom.old".into())));
        let d = default_columns(&defs, true);
        assert_eq!(d[3], BulkEditColumn::OnHand);
        assert_eq!(d.last(), Some(&BulkEditColumn::Active));
        let o = ordered(&[BulkEditColumn::Price, BulkEditColumn::Sku], &all);
        assert_eq!(o, vec![BulkEditColumn::Sku, BulkEditColumn::Price]);
        // The default columns are in the menu order, so an added column does not move the others.
        let all = available_columns(&defs, true);
        assert_eq!(ordered(&d, &all), d);
        let mut more = d.clone();
        more.push(BulkEditColumn::Category);
        let o = ordered(&more, &all);
        assert_eq!(
            o,
            vec![
                BulkEditColumn::Sku,
                BulkEditColumn::Category,
                BulkEditColumn::Mrp,
                BulkEditColumn::Price,
                BulkEditColumn::OnHand,
                BulkEditColumn::Custom("custom.colour".into()),
                BulkEditColumn::Active,
            ]
        );
        assert_eq!(
            Column::custom(&def("warranty", "Warranty", CustomFieldType::Number)).title,
            "Warranty (months)"
        );
    }

    #[test]
    fn a_thousand_rows_stay_fast_to_check() {
        let cols = vec![
            Column::standard(BulkEditColumn::Sku, vec![]),
            Column::standard(BulkEditColumn::Mrp, vec![]),
            Column::standard(BulkEditColumn::Price, vec![]),
        ];
        let rows = (0..1000)
            .map(|i| {
                Row::new(BulkEditRow {
                    product_id: format!("p{i}"),
                    name: format!("P{i}"),
                    sku: format!("S{i}"),
                    is_weighed: false,
                    values: vec![format!("S{i}"), "100000000".into(), "90000000".into()],
                })
            })
            .collect();
        let mut g = Grid::new(cols, rows);
        let t = std::time::Instant::now();
        for i in 0..200 {
            g.go(i, 0);
            g.key(Key::Char("X".into()));
            g.edit_key(Key::Enter, &format!("X{i}"));
        }
        assert_eq!(g.change_count(), 200);
        assert!(t.elapsed().as_millis() < 2000, "{:?}", t.elapsed());
    }
}
