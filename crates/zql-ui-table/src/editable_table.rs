use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Render,
    Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, IconName as ComponentIconName, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        scroll::ScrollableElement as _,
        table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState},
    },
    div, px,
};
use zql_core::{
    CellValue, ColumnInfo, DbType, FilterLogic, FilterOperator, ForeignKeyInfo, ZqlError,
    ZqlResult, SortDirection, TableFilterRule, TablePage, TableQuery, TableSortRule,
};
use zql_engine::{DataChangeBatch, RowDeleteChange, RowUpdateChange};
use zql_ui_shell::{
    AppState, FONT_LG, FONT_SM, FONT_XS, ICON_MD, ICON_SM, ICON_XS, MODAL_FORM_WIDTH,
    MODAL_WIDE_WIDTH, PanelEmpty, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL, SPACE_XS, ThemeTokens,
    hairline_v, key_badge, null_pill, pill_badge,
    shortcuts::{CloseModal, TableRedo, TableUndo},
    type_chip,
};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use uuid::Uuid;

/// Maximum local file size (10 MiB) staged directly as pending inserts for CSV/JSON import.
pub const SMALL_IMPORT_STAGE_LIMIT_BYTES: usize = 10 * 1024 * 1024;

/// Stable key identifying a row in the editable grid (either existing DB row or staged insert).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RowKey {
    Inserted(String),
    Existing(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PendingInsertRow {
    pub client_id: String,
    pub values: HashMap<String, CellValue>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StagedSnapshot {
    inserts: Vec<PendingInsertRow>,
    updates: HashMap<usize, HashMap<String, CellValue>>,
    deletes: HashSet<usize>,
}

/// Pure, unit-testable state store for editable table staging, Undo/Redo, multi-row selection,
/// batch edits, conflict rebasing, and clipboard/SQL formatting.
#[derive(Clone, Debug)]
pub struct StagedEditStore {
    pub db_type: DbType,
    pub schema_name: Option<String>,
    pub table_name: String,
    pub columns: Vec<ColumnInfo>,
    pub rows: Vec<Vec<CellValue>>,
    pub row_locators: Vec<Option<String>>,
    pub primary_keys: Vec<String>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    pub editable: bool,
    pub edit_disabled_reason: Option<String>,

    pub inserts: Vec<PendingInsertRow>,
    pub updates: HashMap<usize, HashMap<String, CellValue>>,
    pub deletes: HashSet<usize>,
    pub selected_rows: HashSet<RowKey>,
    /// Client-side type / NOT NULL validation errors keyed by visual `(row_ix, col_idx)`.
    pub validation_errors: HashMap<(usize, usize), String>,

    undo_stack: Vec<StagedSnapshot>,
    redo_stack: Vec<StagedSnapshot>,
}

impl Default for StagedEditStore {
    fn default() -> Self {
        Self {
            db_type: DbType::Sqlite,
            schema_name: None,
            table_name: String::new(),
            columns: Vec::new(),
            rows: Vec::new(),
            row_locators: Vec::new(),
            primary_keys: Vec::new(),
            foreign_keys: Vec::new(),
            editable: false,
            edit_disabled_reason: None,
            inserts: Vec::new(),
            updates: HashMap::new(),
            deletes: HashSet::new(),
            selected_rows: HashSet::new(),
            validation_errors: HashMap::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }
}

impl StagedEditStore {
    pub fn load_page(
        &mut self,
        db_type: DbType,
        page: TablePage,
        foreign_keys: Vec<ForeignKeyInfo>,
    ) {
        self.db_type = db_type;
        self.schema_name = page.schema_name;
        self.table_name = page.table_name;
        self.columns = page.columns;
        self.rows = page.rows;
        self.row_locators = page.row_locators;
        self.primary_keys = page.primary_keys;
        self.foreign_keys = foreign_keys;
        self.editable = page.editable;
        self.edit_disabled_reason = page.edit_disabled_reason;
        self.inserts.clear();
        self.updates.clear();
        self.deletes.clear();
        self.selected_rows.clear();
        self.validation_errors.clear();
        self.undo_stack.clear();
        self.redo_stack.clear();
    }

    pub fn is_oracle_empty_string_hint(&self) -> bool {
        is_oracle_empty_string_dialect(self.db_type)
    }

    pub fn total_visual_rows(&self) -> usize {
        self.inserts.len() + self.rows.len()
    }

    pub fn row_key_at(&self, visual_row: usize) -> Option<RowKey> {
        if visual_row < self.inserts.len() {
            Some(RowKey::Inserted(self.inserts[visual_row].client_id.clone()))
        } else {
            let idx = visual_row - self.inserts.len();
            if idx < self.rows.len() {
                Some(RowKey::Existing(idx))
            } else {
                None
            }
        }
    }

    pub fn has_pending_changes(&self) -> bool {
        !self.inserts.is_empty() || !self.updates.is_empty() || !self.deletes.is_empty()
    }

    pub fn pending_counts(&self) -> (usize, usize, usize) {
        (self.inserts.len(), self.updates.len(), self.deletes.len())
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub(crate) fn snapshot(&self) -> StagedSnapshot {
        StagedSnapshot {
            inserts: self.inserts.clone(),
            updates: self.updates.clone(),
            deletes: self.deletes.clone(),
        }
    }

    pub(crate) fn can_replace_page(&self, discarded: Option<&StagedSnapshot>) -> bool {
        match discarded {
            Some(before) => self.inserts == before.inserts
                && self.updates == before.updates
                && self.deletes == before.deletes,
            None => !self.has_pending_changes(),
        }
    }

    /// 仅确认已写入的批次，刷新失败或迟到均不能恢复已提交的新增行。
    pub(crate) fn acknowledge_commit(&mut self, sent: &StagedSnapshot) {
        let inserted: HashSet<_> = sent.inserts.iter().map(|r| &r.client_id).collect();
        self.inserts.retain(|r| !inserted.contains(&r.client_id));
        for (idx, changes) in &sent.updates {
            if let Some(row) = self.rows.get_mut(*idx) {
                for (col, cell) in self.columns.iter().zip(row) {
                    if let Some(value) = changes.get(&col.name) {
                        *cell = value.clone();
                    }
                }
            }
            if let Some(live) = self.updates.get_mut(idx) {
                live.retain(|name, value| changes.get(name) != Some(value));
            }
        }
        self.updates.retain(|_, cells| !cells.is_empty());
        for idx in &sent.deletes {
            self.deletes.remove(idx);
            if let Some(locator) = self.row_locators.get_mut(*idx) {
                *locator = None;
            }
        }
        self.validation_errors.clear();
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.prune_selection();
    }

    fn push_undo(&mut self) {
        self.undo_stack.push(self.snapshot());
        if self.undo_stack.len() > 100 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(self.snapshot());
        self.inserts = prev.inserts;
        self.updates = prev.updates;
        self.deletes = prev.deletes;
        self.prune_selection();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(self.snapshot());
        self.inserts = next.inserts;
        self.updates = next.updates;
        self.deletes = next.deletes;
        self.prune_selection();
        true
    }

    fn prune_selection(&mut self) {
        let insert_ids: HashSet<&str> = self
            .inserts
            .iter()
            .map(|r| r.client_id.as_str())
            .collect();
        let row_len = self.rows.len();
        self.selected_rows.retain(|k| match k {
            RowKey::Inserted(id) => insert_ids.contains(id.as_str()),
            RowKey::Existing(idx) => *idx < row_len,
        });
    }

    pub fn cell_value(&self, visual_row: usize, col_idx: usize) -> CellValue {
        let Some(col) = self.columns.get(col_idx) else {
            return CellValue::Null;
        };
        if visual_row < self.inserts.len() {
            return self.inserts[visual_row]
                .values
                .get(&col.name)
                .cloned()
                .unwrap_or(CellValue::Null);
        }
        let existing_idx = visual_row - self.inserts.len();
        if let Some(row_upd) = self.updates.get(&existing_idx)
            && let Some(val) = row_upd.get(&col.name)
        {
            return val.clone();
        }
        self.rows
            .get(existing_idx)
            .and_then(|r| r.get(col_idx))
            .cloned()
            .unwrap_or(CellValue::Null)
    }

    pub fn is_cell_dirty(&self, visual_row: usize, col_idx: usize) -> bool {
        if visual_row < self.inserts.len() {
            return true;
        }
        let existing_idx = visual_row - self.inserts.len();
        let Some(col) = self.columns.get(col_idx) else {
            return false;
        };
        self.updates
            .get(&existing_idx)
            .is_some_and(|m| m.contains_key(&col.name))
    }

    pub fn is_row_deleted(&self, visual_row: usize) -> bool {
        if visual_row < self.inserts.len() {
            return false;
        }
        self.deletes.contains(&(visual_row - self.inserts.len()))
    }

    pub fn is_row_inserted(&self, visual_row: usize) -> bool {
        visual_row < self.inserts.len()
    }

    pub fn is_row_modified(&self, visual_row: usize) -> bool {
        if visual_row < self.inserts.len() {
            return false;
        }
        self.updates.contains_key(&(visual_row - self.inserts.len()))
    }

    pub fn row_values(&self, visual_row: usize) -> Vec<CellValue> {
        (0..self.columns.len())
            .map(|c| self.cell_value(visual_row, c))
            .collect()
    }

    /// Stage a cell edit (preserving `CellValue::Null` vs `CellValue::String("")`).
    pub fn set_cell(&mut self, visual_row: usize, col_idx: usize, new_val: CellValue) -> bool {
        if !self.editable {
            return false;
        }
        let Some(col) = self.columns.get(col_idx).cloned() else {
            return false;
        };
        let current = self.cell_value(visual_row, col_idx);
        if current == new_val {
            return false;
        }
        self.push_undo();
        if visual_row < self.inserts.len() {
            self.inserts[visual_row].values.insert(col.name, new_val);
            return true;
        }
        let existing_idx = visual_row - self.inserts.len();
        if existing_idx >= self.rows.len() {
            return false;
        }
        let orig = self.rows[existing_idx]
            .get(col_idx)
            .cloned()
            .unwrap_or(CellValue::Null);
        let entry = self.updates.entry(existing_idx).or_default();
        if orig == new_val {
            entry.remove(&col.name);
            if entry.is_empty() {
                self.updates.remove(&existing_idx);
            }
        } else {
            entry.insert(col.name, new_val);
        }
        true
    }

    /// Insert a new blank row initialized with column defaults or NULL.
    pub fn insert_blank_row(&mut self) -> Option<String> {
        if !self.editable {
            return None;
        }
        self.push_undo();
        let mut values = HashMap::new();
        for col in &self.columns {
            if let Some(def) = &col.default_value
                && !col.auto_increment
            {
                values.insert(col.name.clone(), CellValue::String(def.clone()));
            } else {
                values.insert(col.name.clone(), CellValue::Null);
            }
        }
        let id = Uuid::new_v4().to_string();
        self.inserts.insert(
            0,
            PendingInsertRow {
                client_id: id.clone(),
                values,
            },
        );
        Some(id)
    }

    /// Stage parsed rows from a small (<=10MB) CSV or JSON import as pending inserts.
    pub fn stage_import_rows(&mut self, rows: Vec<HashMap<String, CellValue>>) -> usize {
        if !self.editable || rows.is_empty() {
            return 0;
        }
        self.push_undo();
        let count = rows.len();
        for map in rows {
            self.inserts.push(PendingInsertRow {
                client_id: Uuid::new_v4().to_string(),
                values: map,
            });
        }
        count
    }

    /// Toggle delete mark on an existing row, or remove a staged insert row.
    pub fn toggle_delete_row(&mut self, visual_row: usize) -> bool {
        if !self.editable {
            return false;
        }
        self.push_undo();
        if visual_row < self.inserts.len() {
            let removed = self.inserts.remove(visual_row);
            self.selected_rows
                .remove(&RowKey::Inserted(removed.client_id));
            return true;
        }
        let existing_idx = visual_row - self.inserts.len();
        if existing_idx >= self.rows.len() {
            return false;
        }
        if !self.deletes.remove(&existing_idx) {
            self.deletes.insert(existing_idx);
        }
        true
    }

    pub fn toggle_select_row(&mut self, visual_row: usize) {
        if let Some(key) = self.row_key_at(visual_row)
            && !self.selected_rows.remove(&key)
        {
            self.selected_rows.insert(key);
        }
    }

    pub fn toggle_select_all(&mut self) {
        let total = self.total_visual_rows();
        if self.selected_rows.len() == total && total > 0 {
            self.selected_rows.clear();
        } else {
            self.selected_rows.clear();
            for i in 0..total {
                if let Some(k) = self.row_key_at(i) {
                    self.selected_rows.insert(k);
                }
            }
        }
    }

    pub fn clear_selection(&mut self) {
        self.selected_rows.clear();
    }

    /// Batch-update a single column across all currently selected rows.
    pub fn batch_update_column(&mut self, col_name: &str, value: CellValue) -> usize {
        if !self.editable || self.selected_rows.is_empty() {
            return 0;
        }
        let Some(col_idx) = self
            .columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(col_name))
        else {
            return 0;
        };
        let canonical = self.columns[col_idx].name.clone();
        self.push_undo();

        let keys: Vec<RowKey> = self.selected_rows.iter().cloned().collect();
        let mut changed = 0usize;
        for key in keys {
            match key {
                RowKey::Inserted(id) => {
                    if let Some(ins) = self.inserts.iter_mut().find(|r| r.client_id == id) {
                        ins.values.insert(canonical.clone(), value.clone());
                        changed += 1;
                    }
                }
                RowKey::Existing(idx) => {
                    if idx < self.rows.len() {
                        let orig = self.rows[idx]
                            .get(col_idx)
                            .cloned()
                            .unwrap_or(CellValue::Null);
                        let entry = self.updates.entry(idx).or_default();
                        if orig == value {
                            entry.remove(&canonical);
                            if entry.is_empty() {
                                self.updates.remove(&idx);
                            }
                        } else {
                            entry.insert(canonical.clone(), value.clone());
                        }
                        changed += 1;
                    }
                }
            }
        }
        changed
    }

    /// Mark all selected existing rows as deleted and drop selected pending inserts.
    pub fn batch_delete_selected(&mut self) -> usize {
        if !self.editable || self.selected_rows.is_empty() {
            return 0;
        }
        self.push_undo();
        let selected = std::mem::take(&mut self.selected_rows);
        let mut count = 0usize;
        let mut drop_insert_ids = HashSet::new();
        for key in selected {
            match key {
                RowKey::Inserted(id) => {
                    drop_insert_ids.insert(id);
                    count += 1;
                }
                RowKey::Existing(idx) => {
                    if idx < self.rows.len() {
                        self.deletes.insert(idx);
                        count += 1;
                    }
                }
            }
        }
        if !drop_insert_ids.is_empty() {
            self.inserts
                .retain(|r| !drop_insert_ids.contains(&r.client_id));
        }
        count
    }

    /// Duplicate all selected rows into staged pending inserts (clearing auto-increment PKs).
    pub fn batch_duplicate_selected(&mut self) -> usize {
        if !self.editable || self.selected_rows.is_empty() {
            return 0;
        }
        self.push_undo();
        let mut new_rows = Vec::new();
        for visual_row in 0..self.total_visual_rows() {
            let Some(key) = self.row_key_at(visual_row) else {
                continue;
            };
            if !self.selected_rows.contains(&key) {
                continue;
            }
            let mut map = HashMap::new();
            for (c_idx, col) in self.columns.iter().enumerate() {
                if col.auto_increment {
                    map.insert(col.name.clone(), CellValue::Null);
                } else {
                    map.insert(col.name.clone(), self.cell_value(visual_row, c_idx));
                }
            }
            new_rows.push(PendingInsertRow {
                client_id: Uuid::new_v4().to_string(),
                values: map,
            });
        }
        let added = new_rows.len();
        for row in new_rows.into_iter().rev() {
            self.inserts.insert(0, row);
        }
        added
    }

    pub fn discard_all(&mut self) {
        if !self.has_pending_changes() && self.validation_errors.is_empty() {
            return;
        }
        self.push_undo();
        self.inserts.clear();
        self.updates.clear();
        self.deletes.clear();
        self.validation_errors.clear();
        self.prune_selection();
    }

    /// Validate all staged inserts and updates against column types and `NOT NULL` constraints.
    /// Populates `self.validation_errors` and returns all violations.
    pub fn validate_staged(&mut self) -> Vec<((usize, usize), String)> {
        self.validation_errors.clear();
        let insert_count = self.inserts.len();
        let db_type = self.db_type;

        for (i_idx, ins) in self.inserts.iter().enumerate() {
            for (c_idx, col) in self.columns.iter().enumerate() {
                let val = ins.values.get(&col.name).unwrap_or(&CellValue::Null);
                if col.auto_increment && val.is_null() {
                    continue;
                }
                if let Err(msg) = validate_cell_value(col, val, db_type, true) {
                    self.validation_errors.insert((i_idx, c_idx), msg);
                }
            }
        }

        for (&row_idx, modified) in &self.updates {
            if self.deletes.contains(&row_idx) {
                continue;
            }
            let visual_row = insert_count + row_idx;
            for (c_idx, col) in self.columns.iter().enumerate() {
                if let Some(val) = modified.get(&col.name)
                    && let Err(msg) = validate_cell_value(col, val, db_type, false)
                {
                    self.validation_errors.insert((visual_row, c_idx), msg);
                }
            }
        }

        let mut list: Vec<_> = self
            .validation_errors
            .iter()
            .map(|(&k, v)| (k, v.clone()))
            .collect();
        list.sort_by_key(|(k, _)| *k);
        list
    }

    /// Build `DataChangeBatch` with optimistic concurrency `original_values`.
    pub fn to_change_batch(
        &self,
        connection_id: i64,
        production_confirmation: Option<String>,
    ) -> ZqlResult<DataChangeBatch> {
        if let Some(((r, c), msg)) = self.validation_errors.iter().next() {
            let col_name = self
                .columns
                .get(*c)
                .map(|col| col.name.as_str())
                .unwrap_or("?");
            return Err(ZqlError::bad_request(format!(
                "第 {} 行列「{col_name}」校验失败：{msg}",
                r + 1
            )));
        }
        // Also validate staged rows on the fly so invalid NULLs/types can never slip through
        for (i_idx, ins) in self.inserts.iter().enumerate() {
            for col in &self.columns {
                let val = ins.values.get(&col.name).unwrap_or(&CellValue::Null);
                if col.auto_increment && val.is_null() {
                    continue;
                }
                if let Err(msg) = validate_cell_value(col, val, self.db_type, true) {
                    return Err(ZqlError::bad_request(format!(
                        "新增第 {} 行列「{}」校验失败：{msg}",
                        i_idx + 1,
                        col.name
                    )));
                }
            }
        }
        for (&row_idx, modified) in &self.updates {
            if self.deletes.contains(&row_idx) {
                continue;
            }
            for col in &self.columns {
                if let Some(val) = modified.get(&col.name)
                    && let Err(msg) = validate_cell_value(col, val, self.db_type, false)
                {
                    return Err(ZqlError::bad_request(format!(
                        "更新第 {} 行列「{}」校验失败：{msg}",
                        self.inserts.len() + row_idx + 1,
                        col.name
                    )));
                }
            }
        }
        let mut inserts = Vec::with_capacity(self.inserts.len());
        for ins in &self.inserts {
            let mut clean = HashMap::new();
            for col in &self.columns {
                if let Some(val) = ins.values.get(&col.name) {
                    if col.auto_increment && val.is_null() {
                        continue;
                    }
                    clean.insert(col.name.clone(), val.clone());
                }
            }
            inserts.push(clean);
        }

        let mut updates = Vec::new();
        let mut sorted_upd_indices: Vec<usize> = self.updates.keys().copied().collect();
        sorted_upd_indices.sort_unstable();
        for idx in sorted_upd_indices {
            if self.deletes.contains(&idx) {
                continue;
            }
            let Some(row_locator) = self.row_locators.get(idx).and_then(|o| o.clone()) else {
                return Err(ZqlError::bad_request("缺少行定位令牌，无法提交更新。"));
            };
            let modified = &self.updates[&idx];
            if modified.is_empty() {
                continue;
            }
            let mut original_values = HashMap::new();
            if let Some(orig_row) = self.rows.get(idx) {
                for (c_idx, col) in self.columns.iter().enumerate() {
                    if modified.contains_key(&col.name) {
                        original_values.insert(
                            col.name.clone(),
                            orig_row.get(c_idx).cloned().unwrap_or(CellValue::Null),
                        );
                    }
                }
            }
            updates.push(RowUpdateChange {
                row_locator,
                original_values,
                updates: modified.clone(),
            });
        }

        let mut deletes = Vec::new();
        let mut sorted_del_indices: Vec<usize> = self.deletes.iter().copied().collect();
        sorted_del_indices.sort_unstable();
        for idx in sorted_del_indices {
            let Some(row_locator) = self.row_locators.get(idx).and_then(|o| o.clone()) else {
                return Err(ZqlError::bad_request("缺少行定位令牌，无法提交删除。"));
            };
            let mut original_values = HashMap::new();
            if let Some(orig_row) = self.rows.get(idx) {
                for (c_idx, col) in self.columns.iter().enumerate() {
                    original_values.insert(
                        col.name.clone(),
                        orig_row.get(c_idx).cloned().unwrap_or(CellValue::Null),
                    );
                }
            }
            deletes.push(RowDeleteChange {
                row_locator,
                original_values,
            });
        }

        Ok(DataChangeBatch {
            connection_id,
            schema_name: self.schema_name.clone(),
            table_name: self.table_name.clone(),
            inserts,
            updates,
            deletes,
            production_confirmation,
            actor: Some("desktop".into()),
        })
    }

    /// Return all mutated/deleted existing rows `(row_idx, row_locator)` in deterministic order
    /// for multi-row optimistic conflict probing.
    pub fn mutated_existing_rows(&self) -> Vec<(usize, String)> {
        let mut indices: Vec<usize> = self
            .updates
            .keys()
            .chain(self.deletes.iter())
            .copied()
            .collect();
        indices.sort_unstable();
        indices.dedup();
        indices
            .into_iter()
            .filter_map(|idx| {
                self.row_locators
                    .get(idx)
                    .and_then(|o| o.clone())
                    .map(|loc| (idx, loc))
            })
            .collect()
    }

    /// Return the first conflicting row candidate (index + locator) for conflict fetching.
    pub fn first_mutated_existing_row(&self) -> Option<(usize, String)> {
        self.mutated_existing_rows().into_iter().next()
    }

    /// Apply conflict resolution for `row_idx`:
    /// - `keep_mine == true` & `latest == Some(...)`: updates baseline `rows[row_idx]` to `latest`
    ///   so subsequent optimistic concurrency checks pass while keeping user's staged `updates`.
    /// - `keep_mine == true` & `latest == None`: target row was deleted in DB; converts the user's
    ///   merged row into a staged `PendingInsertRow` and drops the stale update/delete so `UPDATE`
    ///   is never re-attempted on a missing row.
    /// - `keep_mine == false`: updates `rows[row_idx]` to `latest` and clears staged update/delete
    ///   for that row ("Take Latest").
    pub fn resolve_conflict(
        &mut self,
        row_idx: usize,
        latest: Option<&HashMap<String, CellValue>>,
        keep_mine: bool,
    ) {
        self.push_undo();
        if let Some(latest_map) = latest {
            if let Some(row) = self.rows.get_mut(row_idx) {
                for (c_idx, col) in self.columns.iter().enumerate() {
                    if let Some(latest_val) = latest_map.get(&col.name)
                        && c_idx < row.len()
                    {
                        row[c_idx] = latest_val.clone();
                    }
                }
            }
            if !keep_mine {
                self.updates.remove(&row_idx);
                self.deletes.remove(&row_idx);
            }
        } else if keep_mine {
            // Row was deleted remotely: convert local edits into a new pending insert instead of
            // retrying UPDATE against a nonexistent row.
            let mut merged = HashMap::new();
            let visual_row = self.inserts.len() + row_idx;
            for (c_idx, col) in self.columns.iter().enumerate() {
                merged.insert(col.name.clone(), self.cell_value(visual_row, c_idx));
            }
            self.updates.remove(&row_idx);
            self.deletes.remove(&row_idx);
            self.inserts.insert(
                0,
                PendingInsertRow {
                    client_id: Uuid::new_v4().to_string(),
                    values: merged,
                },
            );
        } else {
            // Row was deleted in DB and user chose Take Latest: discard local edits for it.
            self.updates.remove(&row_idx);
            self.deletes.remove(&row_idx);
        }
    }
}

/// Validate a typed `CellValue` against column data type and `NOT NULL` constraint.
pub fn validate_cell_value(
    col: &ColumnInfo,
    val: &CellValue,
    db_type: DbType,
    is_insert: bool,
) -> Result<(), String> {
    let treated_as_null = match val {
        CellValue::Null => true,
        CellValue::String(s) if s.is_empty() && is_oracle_empty_string_dialect(db_type) => true,
        _ => false,
    };
    if treated_as_null {
        let has_fallback = is_insert && (col.auto_increment || col.default_value.is_some());
        if !col.nullable && !has_fallback {
            return Err(format!("列「{}」不允许为 NULL", col.name));
        }
        return Ok(());
    }

    let ty = col.type_name.trim().to_ascii_uppercase();
    let base_ty = ty.split('(').next().unwrap_or(&ty).trim();

    if is_integer_column_type(base_ty) {
        match val {
            CellValue::Int(_) => return Ok(()),
            CellValue::String(s) if s.trim().parse::<i64>().is_ok() => return Ok(()),
            other => {
                return Err(format!(
                    "列「{}」({}) 需要整数，当前值 \"{}\" 无效",
                    col.name, col.type_name, other
                ));
            }
        }
    }

    if is_float_column_type(base_ty) {
        match val {
            CellValue::Int(_) | CellValue::Float(_) => return Ok(()),
            CellValue::String(s) if s.trim().parse::<f64>().is_ok_and(|f| f.is_finite()) => {
                return Ok(());
            }
            other => {
                return Err(format!(
                    "列「{}」({}) 需要数值，当前值 \"{}\" 无效",
                    col.name, col.type_name, other
                ));
            }
        }
    }

    if is_bool_column_type(base_ty) {
        match val {
            CellValue::Bool(_) => return Ok(()),
            CellValue::Int(0 | 1) => return Ok(()),
            CellValue::String(s)
                if matches!(
                    s.trim().to_ascii_lowercase().as_str(),
                    "true" | "false" | "1" | "0" | "yes" | "no" | "t" | "f"
                ) =>
            {
                return Ok(());
            }
            other => {
                return Err(format!(
                    "列「{}」({}) 需要布尔值 (true/false/1/0)，当前值 \"{}\" 无效",
                    col.name, col.type_name, other
                ));
            }
        }
    }

    if is_json_column_type(base_ty)
        && let CellValue::String(s) = val
        && serde_json::from_str::<serde_json::Value>(s.trim()).is_err()
    {
        return Err(format!("列「{}」({}) 需要合法 JSON 格式", col.name, col.type_name));
    }

    if is_date_column_type(base_ty)
        && let CellValue::String(s) = val
        && !is_valid_sql_date(s.trim())
    {
        return Err(format!(
            "列「{}」({}) 日期格式无效（期望 YYYY-MM-DD）",
            col.name, col.type_name
        ));
    }

    if is_datetime_column_type(base_ty)
        && let CellValue::String(s) = val
        && !is_valid_sql_datetime(s.trim())
    {
        return Err(format!(
            "列「{}」({}) 时间戳格式无效（期望 YYYY-MM-DD HH:MM:SS）",
            col.name, col.type_name
        ));
    }

    Ok(())
}

fn is_integer_column_type(base_ty: &str) -> bool {
    matches!(
        base_ty,
        "INT"
            | "INTEGER"
            | "BIGINT"
            | "SMALLINT"
            | "TINYINT"
            | "MEDIUMINT"
            | "INT2"
            | "INT4"
            | "INT8"
            | "SERIAL"
            | "BIGSERIAL"
            | "SMALLSERIAL"
            | "UINT8"
            | "UINT16"
            | "UINT32"
            | "UINT64"
            | "INT16"
            | "INT32"
            | "INT64"
    ) || (base_ty.contains("INT") && !base_ty.contains("POINT") && !base_ty.contains("INTERVAL"))
}

fn is_float_column_type(base_ty: &str) -> bool {
    base_ty.contains("FLOAT")
        || base_ty.contains("DOUBLE")
        || base_ty.contains("REAL")
        || base_ty.contains("DECIMAL")
        || base_ty.contains("NUMERIC")
        || base_ty == "MONEY"
        || base_ty == "NUMBER"
}

fn is_bool_column_type(base_ty: &str) -> bool {
    base_ty.contains("BOOL") || base_ty == "BIT"
}

fn is_json_column_type(base_ty: &str) -> bool {
    base_ty == "JSON" || base_ty == "JSONB"
}

fn is_date_column_type(base_ty: &str) -> bool {
    base_ty == "DATE"
}

fn is_datetime_column_type(base_ty: &str) -> bool {
    base_ty.starts_with("DATETIME") || base_ty.starts_with("TIMESTAMP")
}

fn is_valid_sql_date(s: &str) -> bool {
    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

fn is_valid_sql_datetime(s: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(s).is_ok()
        || chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").is_ok()
        || chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f").is_ok()
        || chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").is_ok()
        || chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f").is_ok()
        || chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

/// Strictly parse & validate an edited inline input string against `col` metadata.
/// Returns `Ok(None)` if unchanged, `Ok(Some(typed))` if valid, or `Err(reason)` if type / NOT NULL fails
/// (never silently downgrades invalid int/float/bool/json/date to `CellValue::String`).
pub fn parse_and_validate_inline_edit(
    raw: &str,
    initial_text: &str,
    original_val: &CellValue,
    col: &ColumnInfo,
    db_type: DbType,
    is_insert: bool,
) -> Result<Option<CellValue>, String> {
    if raw == initial_text {
        return Ok(None);
    }
    let trimmed = raw.trim();
    let ty_upper = col.type_name.trim().to_ascii_uppercase();
    let base_ty = ty_upper.split('(').next().unwrap_or(&ty_upper).trim();

    if trimmed.is_empty() && (is_integer_column_type(base_ty)
        || is_float_column_type(base_ty)
        || is_bool_column_type(base_ty)
        || is_date_column_type(base_ty)
        || is_datetime_column_type(base_ty)
        || is_json_column_type(base_ty))
    {
        validate_cell_value(col, &CellValue::Null, db_type, is_insert)?;
        return Ok(Some(CellValue::Null));
    }

    let val = if is_integer_column_type(base_ty) || matches!(original_val, CellValue::Int(_)) {
        match trimmed.parse::<i64>() {
            Ok(n) => CellValue::Int(n),
            Err(_) => {
                return Err(format!(
                    "列「{}」({}) 需要整数，无法解析 \"{}\"",
                    col.name, col.type_name, raw
                ));
            }
        }
    } else if is_float_column_type(base_ty) || matches!(original_val, CellValue::Float(_)) {
        match trimmed.parse::<f64>() {
            Ok(f) if f.is_finite() => CellValue::Float(f),
            _ => {
                return Err(format!(
                    "列「{}」({}) 需要数值，无法解析 \"{}\"",
                    col.name, col.type_name, raw
                ));
            }
        }
    } else if is_bool_column_type(base_ty) || matches!(original_val, CellValue::Bool(_)) {
        match trimmed.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "t" => CellValue::Bool(true),
            "false" | "0" | "no" | "f" => CellValue::Bool(false),
            _ => {
                return Err(format!(
                    "列「{}」({}) 需要布尔值 (true/false/1/0)，无法解析 \"{}\"",
                    col.name, col.type_name, raw
                ));
            }
        }
    } else {
        CellValue::String(raw.to_string())
    };

    validate_cell_value(col, &val, db_type, is_insert)?;
    Ok(Some(val))
}

/// Parse an edited inline input string back into a typed `CellValue`.
/// Returns `None` if the text is identical to `initial_text`, preventing untouched `NULL` or
/// typed numeric/bool cells from being silently corrupted on blur/Enter.
pub fn parse_inline_edit_value(
    raw: &str,
    initial_text: &str,
    original_val: &CellValue,
    col_type: Option<&str>,
) -> Option<CellValue> {
    if raw == initial_text {
        return None;
    }
    let trimmed = raw.trim();
    let ty_upper = col_type.unwrap_or("").to_ascii_uppercase();
    let is_int_type = matches!(original_val, CellValue::Int(_))
        || ty_upper.contains("INT")
        || ty_upper == "SERIAL"
        || ty_upper == "BIGSERIAL";
    let is_float_type = matches!(original_val, CellValue::Float(_))
        || ty_upper.contains("FLOAT")
        || ty_upper.contains("DOUBLE")
        || ty_upper.contains("REAL")
        || ty_upper.contains("DECIMAL")
        || ty_upper.contains("NUMERIC");
    let is_bool_type = matches!(original_val, CellValue::Bool(_)) || ty_upper.contains("BOOL");

    if is_int_type && let Ok(n) = trimmed.parse::<i64>() {
        return Some(CellValue::Int(n));
    }
    if is_float_type && let Ok(f) = trimmed.parse::<f64>() {
        return Some(CellValue::Float(f));
    }
    if is_bool_type {
        match trimmed.to_ascii_lowercase().as_str() {
            "true" | "1" => return Some(CellValue::Bool(true)),
            "false" | "0" => return Some(CellValue::Bool(false)),
            _ => {}
        }
    }
    Some(CellValue::String(raw.to_string()))
}

/// Oracle-family databases treat empty string `""` identically to `NULL`.
pub fn is_oracle_empty_string_dialect(db_type: DbType) -> bool {
    db_type.is_oracle_family()
}

/// Format a cell for clipboard copy (preserves `""` vs `NULL`).
pub fn format_cell_copy(val: &CellValue) -> String {
    match val {
        CellValue::Null => "NULL".to_string(),
        CellValue::String(s) => s.clone(),
        CellValue::Bool(b) => b.to_string(),
        CellValue::Int(n) => n.to_string(),
        CellValue::Float(n) => n.to_string(),
    }
}

/// Format a row as pipe-delimited text for clipboard copy.
pub fn format_row_text(values: &[CellValue]) -> String {
    values
        .iter()
        .map(format_cell_copy)
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Format a row as a standalone `INSERT INTO ... VALUES (...)` SQL statement.
pub fn format_row_insert_sql(
    schema: Option<&str>,
    table: &str,
    columns: &[ColumnInfo],
    values: &[CellValue],
) -> String {
    let target = match schema.filter(|s| !s.is_empty()) {
        Some(sc) => format!("{sc}.{table}"),
        None => table.to_string(),
    };
    let cols = columns
        .iter()
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let vals = values
        .iter()
        .map(|v| match v {
            CellValue::Null => "NULL".to_string(),
            CellValue::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
            CellValue::Int(n) => n.to_string(),
            CellValue::Float(n) => n.to_string(),
            CellValue::String(s) => format!("'{}'", s.replace('\'', "''")),
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("INSERT INTO {target} ({cols}) VALUES ({vals});")
}

/// Look up outbound FK metadata matching a column name (case-insensitive).
pub fn find_foreign_key_for_column<'a>(
    fks: &'a [ForeignKeyInfo],
    col_name: &str,
) -> Option<&'a ForeignKeyInfo> {
    fks.iter().find(|fk| fk.column.eq_ignore_ascii_case(col_name))
}

/// Build a `TableQuery` filtering a referenced FK target table to the clicked cell value.
pub fn build_fk_navigation_query(fk: &ForeignKeyInfo, value: &CellValue) -> TableQuery {
    let rule = if value.is_null() {
        TableFilterRule {
            column: fk.referenced_column.clone(),
            operator: FilterOperator::IsNull,
            value: None,
            second_value: None,
            values: Vec::new(),
        }
    } else {
        TableFilterRule {
            column: fk.referenced_column.clone(),
            operator: FilterOperator::Eq,
            value: Some(value.as_display_string()),
            second_value: None,
            values: Vec::new(),
        }
    };
    TableQuery {
        filters: vec![rule],
        sorts: Vec::new(),
        filter_logic: FilterLogic::And,
    }
}

/// Parse small CSV bytes (<= 10 MiB) into staged insert row maps for inline review before commit.
pub fn parse_small_csv_for_staging(bytes: &[u8]) -> ZqlResult<Vec<HashMap<String, CellValue>>> {
    if bytes.len() > SMALL_IMPORT_STAGE_LIMIT_BYTES {
        return Err(ZqlError::bad_request(
            "CSV 文件超过 10MB，请使用后台流式导入模式。",
        ));
    }
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let mut rdr = csv::ReaderBuilder::new().from_reader(slice);
    let headers: Vec<String> = rdr
        .headers()
        .map_err(|e| ZqlError::bad_request(format!("解析 CSV 表头失败：{e}")))?
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let mut out = Vec::new();
    for rec in rdr.records() {
        let record = rec.map_err(|e| ZqlError::bad_request(format!("解析 CSV 行失败：{e}")))?;
        let mut map = HashMap::new();
        for (i, h) in headers.iter().enumerate() {
            let val = record
                .get(i)
                .map(|s| {
                    if s.is_empty() {
                        CellValue::Null
                    } else {
                        CellValue::String(s.to_string())
                    }
                })
                .unwrap_or(CellValue::Null);
            map.insert(h.clone(), val);
        }
        out.push(map);
    }
    Ok(out)
}

/// Parse small JSON bytes (<= 10 MiB, array of objects) into staged insert row maps.
pub fn parse_small_json_for_staging(bytes: &[u8]) -> ZqlResult<Vec<HashMap<String, CellValue>>> {
    if bytes.len() > SMALL_IMPORT_STAGE_LIMIT_BYTES {
        return Err(ZqlError::bad_request(
            "JSON 文件超过 10MB，请使用后台流式导入模式。",
        ));
    }
    let parsed: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| ZqlError::bad_request(format!("解析 JSON 失败：{e}")))?;
    let arr = parsed
        .as_array()
        .ok_or_else(|| ZqlError::bad_request("JSON 导入必须是对象数组。"))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let mut map = HashMap::new();
        for (k, v) in obj {
            let cell = match v {
                serde_json::Value::Null => CellValue::Null,
                serde_json::Value::Bool(b) => CellValue::Bool(*b),
                serde_json::Value::Number(n) => {
                    if let Some(i) = n.as_i64() {
                        CellValue::Int(i)
                    } else if let Some(f) = n.as_f64() {
                        CellValue::Float(f)
                    } else {
                        CellValue::String(n.to_string())
                    }
                }
                serde_json::Value::String(s) => CellValue::String(s.clone()),
                other => CellValue::String(other.to_string()),
            };
            map.insert(k.clone(), cell);
        }
        out.push(map);
    }
    Ok(out)
}

/// Events emitted by `EditableTableView` to its parent `TableWorkspaceView`.
#[derive(Clone, Debug)]
pub enum EditableTableEvent {
    StagedChanged,
    SortChanged(Vec<TableSortRule>),
    FilterByValue {
        column: String,
        value: CellValue,
    },
    NavigateForeignKey {
        schema: Option<String>,
        table: String,
        query: TableQuery,
    },
    StatusNotice(String),
}

/// State for the long-text / JSON cell editor modal.
pub struct CellEditorModalState {
    pub visual_row: usize,
    pub col_idx: usize,
    pub column_name: String,
    pub nullable: bool,
    pub json_mode: bool,
    pub json_error: Option<String>,
    pub editor: Entity<EditorState>,
}

/// State for the side-by-side optimistic concurrency conflict resolution modal.
#[derive(Clone, Debug)]
pub struct ConflictModalState {
    pub row_idx: usize,
    pub row_locator: String,
    pub message: String,
    pub columns: Vec<String>,
    pub original: HashMap<String, CellValue>,
    pub mine: HashMap<String, CellValue>,
    pub latest: Option<HashMap<String, CellValue>>,
}

/// `gpui_kit::component::table::TableDelegate` powering the virtualized `EditableTableView`.
pub struct EditableTableDelegate {
    pub store: StagedEditStore,
    pub tokens: ThemeTokens,
    pub editing_cell: Option<(usize, usize)>,
    pub inline_input: Entity<InputState>,
    parent: gpui_kit::WeakEntity<EditableTableView>,
}

impl EditableTableDelegate {
    fn data_col_idx(col_ix: usize) -> Option<usize> {
        col_ix.checked_sub(1)
    }
}

impl TableDelegate for EditableTableDelegate {
    fn columns_count(&self, _cx: &App) -> usize {
        self.store.columns.len() + 1
    }

    fn rows_count(&self, _cx: &App) -> usize {
        self.store.total_visual_rows()
    }

    fn column(&self, col_ix: usize, _cx: &App) -> Column {
        if col_ix == 0 {
            return Column::new("__select__", "#")
                .width(px(58.0))
                .min_width(px(52.0))
                .max_width(px(72.0))
                .resizable(false)
                .movable(false)
                .fixed_left();
        }
        let Some(data_idx) = Self::data_col_idx(col_ix) else {
            return Column::new("?", "?");
        };
        let Some(col) = self.store.columns.get(data_idx) else {
            return Column::new("?", "?");
        };
        Column::new(col.name.clone(), col.name.clone())
            .width(px(155.0))
            .min_width(px(72.0))
            .max_width(px(520.0))
            .sortable()
            .resizable(true)
            .selectable(true)
    }

    fn render_th(
        &mut self,
        col_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let tokens = self.tokens.clone();
        if col_ix == 0 {
            let total = self.store.total_visual_rows();
            let all_sel = total > 0 && self.store.selected_rows.len() == total;
            let parent = self.parent.clone();
            return div()
                .id("et-select-all-th")
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    let _ = parent.update(cx, |view, cx| view.toggle_select_all(cx));
                })
                .child(
                    div()
                        .w(px(ICON_SM))
                        .h(px(ICON_SM))
                        .rounded(ThemeTokens::radius_xs())
                        .border_1()
                        .border_color(ThemeTokens::color(if all_sel {
                            tokens.primary
                        } else {
                            tokens.border_strong
                        }))
                        .bg(if all_sel {
                            ThemeTokens::color(tokens.primary)
                        } else {
                            ThemeTokens::color(tokens.surface)
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(all_sel, |d| {
                            d.child(
                                Icon::new(IconName::Check)
                                    .size(px(ICON_XS))
                                    .text_color(ThemeTokens::color(tokens.primary_foreground())),
                            )
                        }),
                )
                .into_any_element();
        }
        let Some(data_idx) = Self::data_col_idx(col_ix) else {
            return div().into_any_element();
        };
        let Some(col) = self.store.columns.get(data_idx) else {
            return div().into_any_element();
        };
        let is_fk = find_foreign_key_for_column(&self.store.foreign_keys, &col.name).is_some();
        let mut header = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .overflow_hidden();
        if col.primary_key {
            header = header.child(key_badge("PK", &tokens));
        }
        if is_fk {
            header = header.child(key_badge("FK", &tokens));
        }
        header = header
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(FONT_SM))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .child(col.name.clone()),
            )
            .child(type_chip(col.type_name.clone(), &tokens));
        header.into_any_element()
    }

    fn perform_sort(
        &mut self,
        col_ix: usize,
        sort: ColumnSort,
        _window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        let Some(data_idx) = Self::data_col_idx(col_ix) else {
            return;
        };
        let Some(col) = self.store.columns.get(data_idx) else {
            return;
        };
        let rules = match sort {
            ColumnSort::Ascending => vec![TableSortRule {
                column: col.name.clone(),
                direction: SortDirection::Asc,
            }],
            ColumnSort::Descending => vec![TableSortRule {
                column: col.name.clone(),
                direction: SortDirection::Desc,
            }],
            ColumnSort::Default => Vec::new(),
        };
        let parent = self.parent.clone();
        let _ = parent.update(cx, |_, cx| {
            cx.emit(EditableTableEvent::SortChanged(rules));
        });
    }

    fn render_td(
        &mut self,
        row_ix: usize,
        col_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let tokens = self.tokens.clone();
        let is_inserted = self.store.is_row_inserted(row_ix);
        let is_deleted = self.store.is_row_deleted(row_ix);
        let is_modified = self.store.is_row_modified(row_ix);

        if col_ix == 0 {
            let selected = self
                .store
                .row_key_at(row_ix)
                .is_some_and(|k| self.store.selected_rows.contains(&k));
            let badge = if is_inserted {
                ("+", tokens.success)
            } else if is_deleted {
                ("-", tokens.danger)
            } else if is_modified {
                ("~", tokens.warning)
            } else {
                ("", tokens.text_secondary)
            };
            let parent = self.parent.clone();
            let mut row_lead = div()
                .id(("et-sel-cell", row_ix))
                .relative()
                .w_full()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(SPACE_XS))
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    let _ = parent.update(cx, |view, cx| view.toggle_select_row(row_ix, cx));
                });
            if is_inserted || is_deleted || is_modified {
                let rail_color = if is_inserted {
                    tokens.success
                } else if is_deleted {
                    tokens.danger
                } else {
                    tokens.warning
                };
                row_lead = row_lead.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(2.0))
                        .bg(ThemeTokens::color(rail_color)),
                );
            }
            row_lead = row_lead.child(
                    div()
                        .w(px(ICON_SM))
                        .h(px(ICON_SM))
                        .rounded(ThemeTokens::radius_xs())
                        .border_1()
                        .border_color(ThemeTokens::color(if selected {
                            tokens.primary
                        } else {
                            tokens.border_strong
                        }))
                        .bg(if selected {
                            ThemeTokens::color(tokens.primary)
                        } else {
                            ThemeTokens::color(tokens.surface)
                        })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(selected, |d| {
                            d.child(
                                Icon::new(IconName::Check)
                                    .size(px(ICON_XS))
                                    .text_color(ThemeTokens::color(tokens.primary_foreground())),
                            )
                        }),
                );

            if !badge.0.is_empty() {
                row_lead = row_lead.child(
                    div()
                        .text_size(px(FONT_XS))
                        .font_weight(gpui_kit::FontWeight::BOLD)
                        .text_color(ThemeTokens::color(badge.1))
                        .child(badge.0),
                );
            } else {
                row_lead = row_lead.child(
                    div()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(format!("{}", row_ix + 1)),
                );
            }
            return row_lead.into_any_element();
        }

        let Some(data_idx) = Self::data_col_idx(col_ix) else {
            return div().into_any_element();
        };

        // Active inline editor
        if self.editing_cell == Some((row_ix, data_idx)) {
            return div()
                .w_full()
                .h_full()
                .flex()
                .items_center()
                .child(Input::new(&self.inline_input).xsmall().bordered(true))
                .into_any_element();
        }

        let val = self.store.cell_value(row_ix, data_idx);
        let dirty = self.store.is_cell_dirty(row_ix, data_idx);
        let invalid_err = self.store.validation_errors.get(&(row_ix, data_idx)).cloned();
        let editable = self.store.editable && !is_deleted;
        let oracle_hint = self.store.is_oracle_empty_string_hint();
        let col_info = self.store.columns.get(data_idx).cloned();
        let fk_info = col_info
            .as_ref()
            .and_then(|c| find_foreign_key_for_column(&self.store.foreign_keys, &c.name).cloned());

        let cell_bg = if invalid_err.is_some() {
            Some(ThemeTokens::color_alpha(tokens.danger, 0.18))
        } else if is_deleted {
            Some(ThemeTokens::color(tokens.row_delete_bg))
        } else if is_inserted {
            Some(ThemeTokens::color(tokens.row_insert_bg))
        } else if dirty {
            Some(ThemeTokens::color(tokens.row_update_bg))
        } else {
            None
        };

        let value_node = match &val {
            CellValue::Null => null_pill(dirty, &tokens).into_any_element(),
            CellValue::String(s) if s.is_empty() => div()
                .px(px(SPACE_XS))
                .py(px(1.0))
                .rounded(ThemeTokens::radius_xs())
                .bg(ThemeTokens::color_alpha(tokens.primary, 0.10))
                .text_size(px(FONT_XS))
                .text_color(ThemeTokens::color(tokens.primary))
                .child(if oracle_hint { "\"\" (Oracle=NULL)" } else { "\"\"" })
                .into_any_element(),
            other => {
                let is_numeric = matches!(other, CellValue::Int(_) | CellValue::Float(_));
                let is_bool = matches!(other, CellValue::Bool(_));
                let text = other.as_display_string();
                let mut el = div()
                    .w_full()
                    .truncate()
                    .text_size(px(FONT_SM))
                    .text_color(ThemeTokens::color(if is_deleted {
                        tokens.danger
                    } else if let CellValue::Bool(b) = other {
                        if *b {
                            tokens.success
                        } else {
                            tokens.text_secondary
                        }
                    } else {
                        tokens.text
                    }));
                if is_numeric {
                    el = el.text_right();
                } else if is_bool {
                    el = el.font_weight(gpui_kit::FontWeight::MEDIUM);
                }
                if is_deleted {
                    el = el.line_through();
                }
                el.child(text).into_any_element()
            }
        };

        let parent_menu = self.parent.clone();
        let col_name = col_info.as_ref().map(|c| c.name.clone()).unwrap_or_default();
        let col_nullable = col_info.as_ref().map(|c| c.nullable).unwrap_or(true);
        let val_for_menu = val.clone();
        let row_vals = self.store.row_values(row_ix);
        let schema_for_sql = self.store.schema_name.clone();
        let table_for_sql = self.store.table_name.clone();
        let cols_for_sql = self.store.columns.clone();

        let mut cell = div()
            .id(("et-cell", row_ix * 1024 + data_idx))
            .w_full()
            .h_full()
            .px(px(SPACE_XS))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_XS))
            .overflow_hidden()
            .child(value_node);

        if let Some(bg) = cell_bg {
            cell = cell.bg(bg);
        }
        if invalid_err.is_some() {
            cell = cell
                .border_1()
                .border_color(ThemeTokens::color(tokens.danger))
                .child(
                    Icon::new(IconName::CircleAlert)
                        .size(px(ICON_XS))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.danger)),
                );
        }

        if let Some(ref fk) = fk_info
            && !val.is_null()
        {
            let fk_clone = fk.clone();
            let val_fk = val.clone();
            let parent_fk = self.parent.clone();
            cell = cell.child(
                div()
                    .id(("et-fk-btn", row_ix * 1024 + data_idx))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        let query = build_fk_navigation_query(&fk_clone, &val_fk);
                        let _ = parent_fk.update(cx, |_, cx| {
                            cx.emit(EditableTableEvent::NavigateForeignKey {
                                schema: fk_clone.referenced_schema.clone(),
                                table: fk_clone.referenced_table.clone(),
                                query,
                            });
                        });
                    })
                    .child(
                        Icon::new(IconName::ExternalLink)
                            .size(px(ICON_XS))
                            .text_color(ThemeTokens::color(tokens.primary)),
                    ),
            );
        }

        cell.context_menu(move |mut menu: PopupMenu, _window, _cx| {
            let val_copy = format_cell_copy(&val_for_menu);
            let row_text = format_row_text(&row_vals);
            let row_insert =
                format_row_insert_sql(schema_for_sql.as_deref(), &table_for_sql, &cols_for_sql, &row_vals);
            let p_copy = parent_menu.clone();
            let p_row_txt = parent_menu.clone();
            let p_row_ins = parent_menu.clone();
            let p_null = parent_menu.clone();
            let p_empty = parent_menu.clone();
            let p_filter = parent_menu.clone();
            let p_modal = parent_menu.clone();
            let col_filter = col_name.clone();
            let val_filter = val_for_menu.clone();

            menu = menu
                .item(
                    PopupMenuItem::new("复制单元格")
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(val_copy.clone()));
                            let _ = p_copy.update(cx, |_, cx| {
                                cx.emit(EditableTableEvent::StatusNotice("已复制单元格值".into()));
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("复制整行（文本）")
                        .icon(IconName::FileText)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(row_text.clone()));
                            let _ = p_row_txt.update(cx, |_, cx| {
                                cx.emit(EditableTableEvent::StatusNotice("已复制整行文本".into()));
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("复制整行（INSERT SQL）")
                        .icon(IconName::Code)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(row_insert.clone()));
                            let _ = p_row_ins.update(cx, |_, cx| {
                                cx.emit(EditableTableEvent::StatusNotice("已复制 INSERT 语句".into()));
                            });
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new("设为 NULL")
                        .disabled(!editable || !col_nullable)
                        .on_click(move |_, _, cx| {
                            let _ = p_null.update(cx, |view, cx| {
                                view.set_cell_value(row_ix, data_idx, CellValue::Null, cx);
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(if oracle_hint {
                        "设为空字符串 \"\"（Oracle 等同 NULL）"
                    } else {
                        "设为空字符串 \"\""
                    })
                    .disabled(!editable)
                    .on_click(move |_, _, cx| {
                        let _ = p_empty.update(cx, |view, cx| {
                            view.set_cell_value(
                                row_ix,
                                data_idx,
                                CellValue::String(String::new()),
                                cx,
                            );
                        });
                    }),
                )
                .separator()
                .item(
                    PopupMenuItem::new("按此值筛选")
                        .icon(IconName::ListFilter)
                        .on_click(move |_, _, cx| {
                            let _ = p_filter.update(cx, |_, cx| {
                                cx.emit(EditableTableEvent::FilterByValue {
                                    column: col_filter.clone(),
                                    value: val_filter.clone(),
                                });
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new("弹窗编辑长文本 / JSON")
                        .icon(IconName::Braces)
                        .on_click(move |_, window, cx| {
                            let _ = p_modal.update(cx, |view, cx| {
                                view.open_cell_editor_modal(row_ix, data_idx, window, cx);
                            });
                        }),
                );

            if let Some(ref fk) = fk_info {
                let fk_c = fk.clone();
                let val_fk = val_for_menu.clone();
                let p_fk = parent_menu.clone();
                let fk_label = format!(
                    "跳转外键关联行 → {}.{}",
                    fk.referenced_table, fk.referenced_column
                );
                menu = menu.separator().item(
                    PopupMenuItem::new(fk_label)
                        .icon(IconName::Link)
                        .disabled(val_fk.is_null())
                        .on_click(move |_, _, cx| {
                            let query = build_fk_navigation_query(&fk_c, &val_fk);
                            let _ = p_fk.update(cx, |_, cx| {
                                cx.emit(EditableTableEvent::NavigateForeignKey {
                                    schema: fk_c.referenced_schema.clone(),
                                    table: fk_c.referenced_table.clone(),
                                    query,
                                });
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
    }

    fn context_menu(
        &mut self,
        row_ix: usize,
        menu: PopupMenu,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> PopupMenu {
        let editable = self.store.editable;
        let is_deleted = self.store.is_row_deleted(row_ix);
        let parent_del = self.parent.clone();
        menu.item(
            PopupMenuItem::new(if is_deleted {
                "取消删除标记"
            } else {
                "标记删除此行"
            })
            .icon(IconName::Trash)
            .danger()
            .disabled(!editable)
            .on_click(move |_, _, cx| {
                let _ = parent_del.update(cx, |view, cx| view.toggle_delete_row(row_ix, cx));
            }),
        )
    }

    fn render_empty(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        PanelEmpty::render(IconName::Table2, "当前页暂无数据行", None, &self.tokens)
    }
}

/// Virtualized `EditableTableView` with inline editing, `TableBatchBar`, Undo/Redo,
/// right-click cell menu, and long-text/JSON cell modal editor.
pub struct EditableTableView {
    app_state: Entity<AppState>,
    table_state: Entity<TableState<EditableTableDelegate>>,
    inline_input: Entity<InputState>,
    editing_initial: Option<(String, CellValue, Option<String>)>,
    batch_col: Option<String>,
    batch_value_input: Entity<InputState>,
    cell_modal: Option<CellEditorModalState>,
    cell_modal_focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<EditableTableEvent> for EditableTableView {}

impl EditableTableView {
    pub fn new(
        app_state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tokens = app_state.read(cx).tokens();
        let inline_input = cx.new(|cx| InputState::new(window, cx).clean_on_escape());
        let batch_value_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("批量设置的新值..."));

        let delegate = EditableTableDelegate {
            store: StagedEditStore::default(),
            tokens,
            editing_cell: None,
            inline_input: inline_input.clone(),
            parent: cx.entity().downgrade(),
        };

        let table_state = cx.new(|cx| {
            TableState::new(delegate, window, cx)
                .col_resizable(true)
                .col_movable(false)
                .sortable(true)
                .row_selectable(true)
                .cell_selectable(true)
        });

        let sub_table =
            cx.subscribe_in(&table_state, window, |this, _, ev: &TableEvent, window, cx| {
                if let TableEvent::DoubleClickedCell(row_ix, col_ix) = *ev
                    && let Some(data_idx) = EditableTableDelegate::data_col_idx(col_ix)
                {
                    this.begin_inline_edit(row_ix, data_idx, window, cx);
                }
            });

        let sub_input =
            cx.subscribe_in(&inline_input, window, |this, _, ev: &InputEvent, _, cx| {
                match ev {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => {
                        this.commit_inline_edit(cx);
                    }
                    _ => {}
                }
            });

        let sub_app_state = cx.observe(&app_state, |this, _, cx| {
            let tokens = this.app_state.read(cx).tokens();
            this.table_state.update(cx, |state, cx| {
                state.delegate_mut().tokens = tokens;
                cx.notify();
            });
            cx.notify();
        });

        Self {
            app_state,
            table_state,
            inline_input,
            editing_initial: None,
            batch_col: None,
            batch_value_input,
            cell_modal: None,
            cell_modal_focus: cx.focus_handle(),
            _subs: vec![sub_table, sub_input, sub_app_state],
        }
    }

    pub fn load_page(
        &mut self,
        db_type: DbType,
        page: TablePage,
        foreign_keys: Vec<ForeignKeyInfo>,
        cx: &mut Context<Self>,
    ) {
        self.batch_col = page.columns.first().map(|c| c.name.clone());
        self.cell_modal = None;
        self.table_state.update(cx, |state, cx| {
            state.delegate_mut().editing_cell = None;
            state
                .delegate_mut()
                .store
                .load_page(db_type, page, foreign_keys);
            state.refresh(cx);
        });
        cx.emit(EditableTableEvent::StagedChanged);
        cx.notify();
    }

    pub(crate) fn editing_cell(&self, cx: &App) -> bool {
        self.cell_modal.is_some() || self.table_state.read(cx).delegate().editing_cell.is_some()
    }

    pub fn with_store<R>(&self, cx: &App, f: impl FnOnce(&StagedEditStore) -> R) -> R {
        let state = self.table_state.read(cx);
        f(&state.delegate().store)
    }

    pub fn update_store(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut StagedEditStore),
    ) {
        self.table_state.update(cx, |state, cx| {
            f(&mut state.delegate_mut().store);
            state.refresh(cx);
        });
        cx.emit(EditableTableEvent::StagedChanged);
        cx.notify();
    }

    pub fn begin_inline_edit(
        &mut self,
        row_ix: usize,
        data_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (editable, is_deleted, current_val, col_type) = self.with_store(cx, |s| {
            (
                s.editable,
                s.is_row_deleted(row_ix),
                s.cell_value(row_ix, data_idx),
                s.columns.get(data_idx).map(|c| c.type_name.clone()),
            )
        });
        if !editable || is_deleted {
            return;
        }
        let text = current_val.as_display_string();
        if text.len() > 160 || text.contains('\n') {
            self.open_cell_editor_modal(row_ix, data_idx, window, cx);
            return;
        }
        self.editing_initial = Some((text.clone(), current_val, col_type));
        self.inline_input.update(cx, |inp, cx| {
            inp.set_value(text, window, cx);
            inp.focus(window, cx);
        });
        self.table_state.update(cx, |state, cx| {
            state.delegate_mut().editing_cell = Some((row_ix, data_idx));
            state.refresh(cx);
        });
        cx.notify();
    }

    pub fn commit_inline_edit(&mut self, cx: &mut Context<Self>) {
        let editing = self.table_state.read(cx).delegate().editing_cell;
        let Some((row_ix, data_idx)) = editing else {
            return;
        };
        let raw = self.inline_input.read(cx).value().to_string();
        let initial = self.editing_initial.take();
        let (col_opt, db_type, is_insert) = self.with_store(cx, |s| {
            (
                s.columns.get(data_idx).cloned(),
                s.db_type,
                s.is_row_inserted(row_ix),
            )
        });

        let mut changed = false;
        self.table_state.update(cx, |state, cx| {
            state.delegate_mut().editing_cell = None;
            if let Some(col) = col_opt.as_ref()
                && let Some((ref init_text, ref orig_val, _)) = initial
            {
                match parse_and_validate_inline_edit(
                    &raw,
                    init_text,
                    orig_val,
                    col,
                    db_type,
                    is_insert,
                ) {
                    Ok(Some(new_val)) => {
                        state
                            .delegate_mut()
                            .store
                            .validation_errors
                            .remove(&(row_ix, data_idx));
                        changed = state
                            .delegate_mut()
                            .store
                            .set_cell(row_ix, data_idx, new_val);
                    }
                    Ok(None) => {
                        // Unchanged: keep any existing state untouched
                    }
                    Err(err_msg) => {
                        // Keep cell highlighted in red and block commit until fixed
                        state
                            .delegate_mut()
                            .store
                            .validation_errors
                            .insert((row_ix, data_idx), err_msg);
                    }
                }
            } else if let Some((init_text, orig_val, col_type)) = initial
                && let Some(new_val) =
                    parse_inline_edit_value(&raw, &init_text, &orig_val, col_type.as_deref())
            {
                changed = state
                    .delegate_mut()
                    .store
                    .set_cell(row_ix, data_idx, new_val);
            }
            state.refresh(cx);
        });
        if changed {
            cx.emit(EditableTableEvent::StagedChanged);
        }
        cx.notify();
    }

    pub fn set_cell_value(
        &mut self,
        row_ix: usize,
        data_idx: usize,
        val: CellValue,
        cx: &mut Context<Self>,
    ) {
        self.table_state.update(cx, |state, cx| {
            state.delegate_mut().editing_cell = None;
            let store = &mut state.delegate_mut().store;
            let is_insert = store.is_row_inserted(row_ix);
            let db_type = store.db_type;
            if let Some(col) = store.columns.get(data_idx).cloned() {
                match validate_cell_value(&col, &val, db_type, is_insert) {
                    Ok(()) => {
                        store.validation_errors.remove(&(row_ix, data_idx));
                        store.set_cell(row_ix, data_idx, val);
                    }
                    Err(err_msg) => {
                        store.validation_errors.insert((row_ix, data_idx), err_msg);
                        store.set_cell(row_ix, data_idx, val);
                    }
                }
            } else {
                store.set_cell(row_ix, data_idx, val);
            }
            state.refresh(cx);
        });
        cx.emit(EditableTableEvent::StagedChanged);
        cx.notify();
    }

    pub fn insert_blank_row(&mut self, cx: &mut Context<Self>) {
        self.update_store(cx, |s| {
            s.insert_blank_row();
        });
    }

    pub fn toggle_delete_row(&mut self, row_ix: usize, cx: &mut Context<Self>) {
        self.update_store(cx, |s| {
            s.toggle_delete_row(row_ix);
        });
    }

    pub fn toggle_select_row(&mut self, row_ix: usize, cx: &mut Context<Self>) {
        self.table_state.update(cx, |state, cx| {
            state.delegate_mut().store.toggle_select_row(row_ix);
            state.refresh(cx);
        });
        cx.notify();
    }

    pub fn toggle_select_all(&mut self, cx: &mut Context<Self>) {
        self.table_state.update(cx, |state, cx| {
            state.delegate_mut().store.toggle_select_all();
            state.refresh(cx);
        });
        cx.notify();
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        let mut ok = false;
        self.table_state.update(cx, |state, cx| {
            ok = state.delegate_mut().store.undo();
            if ok {
                state.refresh(cx);
            }
        });
        if ok {
            cx.emit(EditableTableEvent::StagedChanged);
            cx.notify();
        }
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) {
        let mut ok = false;
        self.table_state.update(cx, |state, cx| {
            ok = state.delegate_mut().store.redo();
            if ok {
                state.refresh(cx);
            }
        });
        if ok {
            cx.emit(EditableTableEvent::StagedChanged);
            cx.notify();
        }
    }

    pub fn discard_all(&mut self, cx: &mut Context<Self>) {
        self.update_store(cx, |s| s.discard_all());
    }

    pub fn open_cell_editor_modal(
        &mut self,
        visual_row: usize,
        col_idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (col_name, nullable, val) = self.with_store(cx, |s| {
            let col = s.columns.get(col_idx);
            (
                col.map(|c| c.name.clone()).unwrap_or_default(),
                col.map(|c| c.nullable).unwrap_or(true),
                s.cell_value(visual_row, col_idx),
            )
        });
        let initial = val.as_display_string();
        let trimmed = initial.trim();
        let json_mode = (trimmed.starts_with('{') && trimmed.ends_with('}'))
            || (trimmed.starts_with('[') && trimmed.ends_with(']'));
        let lang = if json_mode { "json" } else { "text" };
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(lang)
                .line_number(true)
                .soft_wrap(true)
                .default_value(initial)
        });
        self.cell_modal = Some(CellEditorModalState {
            visual_row,
            col_idx,
            column_name: col_name,
            nullable,
            json_mode,
            json_error: None,
            editor,
        });
        cx.notify();
    }

    fn render_batch_bar(
        &self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (selected_count, editable, columns, oracle_hint) = self.with_store(cx, |s| {
            (
                s.selected_rows.len(),
                s.editable,
                s.columns.iter().map(|c| c.name.clone()).collect::<Vec<_>>(),
                s.is_oracle_empty_string_hint(),
            )
        });
        if selected_count == 0 {
            return None;
        }
        let target_col = self
            .batch_col
            .clone()
            .or_else(|| columns.first().cloned())
            .unwrap_or_default();
        let entity = cx.entity().clone();
        let cols_menu = columns.clone();

        Some(
            div()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .overflow_hidden()
                .px(px(SPACE_LG))
                .py(px(SPACE_SM))
                .bg(ThemeTokens::color(tokens.surface_subtle))
                .border_b_1()
                .border_color(ThemeTokens::color(tokens.border))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_MD))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(FONT_SM))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child(format!("已选中 {selected_count} 行")),
                        )
                        .child(hairline_v(14.0, tokens))
                        .child(
                            Button::new("batch-col-picker")
                                .ghost()
                                .xsmall()
                                .label(if target_col.is_empty() {
                                    "选择列".to_string()
                                } else {
                                    target_col.clone()
                                })
                                .dropdown_caret(true)
                                .disabled(!editable)
                                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                                    menu = menu.min_w(px(160.0)).max_h(px(260.0)).scrollable(true);
                                    for c in &cols_menu {
                                        let cv = c.clone();
                                        let e = entity.clone();
                                        menu = menu.item(PopupMenuItem::new(c.clone()).on_click(
                                            move |_, _, cx| {
                                                e.update(cx, |this, cx| {
                                                    this.batch_col = Some(cv.clone());
                                                    cx.notify();
                                                });
                                            },
                                        ));
                                    }
                                    menu
                                }),
                        )
                        .child(div().w(px(180.0)).flex_shrink_0().child(Input::new(&self.batch_value_input).xsmall()))
                        .child(
                            Button::new("batch-apply-val")
                                .primary()
                                .xsmall()
                                .label("批量更新")
                                .disabled(!editable || target_col.is_empty())
                                .on_click(cx.listener({
                                    let col = target_col.clone();
                                    move |this, _, _, cx| {
                                        let val = this.batch_value_input.read(cx).value().to_string();
                                        this.update_store(cx, |s| {
                                            s.batch_update_column(&col, CellValue::String(val));
                                        });
                                    }
                                })),
                        )
                        .child(
                            Button::new("batch-set-null")
                                .ghost()
                                .xsmall()
                                .label("设为 NULL")
                                .disabled(!editable || target_col.is_empty())
                                .on_click(cx.listener({
                                    let col = target_col.clone();
                                    move |this, _, _, cx| {
                                        this.update_store(cx, |s| {
                                            s.batch_update_column(&col, CellValue::Null);
                                        });
                                    }
                                })),
                        )
                        .child(
                            Button::new("batch-set-empty")
                                .ghost()
                                .xsmall()
                                .label(if oracle_hint { "设为 \"\" (Oracle=NULL)" } else { "设为 \"\"" })
                                .disabled(!editable || target_col.is_empty())
                                .on_click(cx.listener({
                                    let col = target_col.clone();
                                    move |this, _, _, cx| {
                                        this.update_store(cx, |s| {
                                            s.batch_update_column(&col, CellValue::String(String::new()));
                                        });
                                    }
                                })),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_XS))
                        .child(
                            Button::new("batch-duplicate")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Copy)
                                .label("批量复制行")
                                .disabled(!editable)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.update_store(cx, |s| {
                                        s.batch_duplicate_selected();
                                    });
                                })),
                        )
                        .child(
                            Button::new("batch-delete")
                                .danger()
                                .xsmall()
                                .icon(IconName::Trash)
                                .label("批量删除")
                                .disabled(!editable)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.update_store(cx, |s| {
                                        s.batch_delete_selected();
                                    });
                                })),
                        )
                        .child(hairline_v(14.0, tokens))
                        .child(
                            Button::new("batch-clear-sel")
                                .ghost()
                                .xsmall()
                                .label("取消选择")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.table_state.update(cx, |state, cx| {
                                        state.delegate_mut().store.clear_selection();
                                        state.refresh(cx);
                                    });
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

    fn render_cell_modal(
        &mut self,
        tokens: &ThemeTokens,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let modal = self.cell_modal.as_ref()?;
        let (editable, oracle_hint) =
            self.with_store(cx, |s| (s.editable, s.is_oracle_empty_string_hint()));
        let col_name = modal.column_name.clone();
        let row_ix = modal.visual_row;
        let col_idx = modal.col_idx;
        let nullable = modal.nullable;
        let json_mode = modal.json_mode;
        let json_error = modal.json_error.clone();
        let editor = modal.editor.clone();

        Some(
            div()
                .id("cell-editor-modal-backdrop")
                .absolute()
                .inset_0()
                .track_focus(&self.cell_modal_focus)
                .on_action(cx.listener(|this, _: &CloseModal, _, cx| {
                    this.cell_modal = None;
                    cx.notify();
                }))
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    if ev.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.cell_modal = None;
                        cx.notify();
                    }
                }))
                .bg(tokens.overlay_scrim())
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.cell_modal = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("cell-editor-modal-card")
                        .w(px(MODAL_FORM_WIDTH))
                        .h(px(480.0))
                        .rounded(ThemeTokens::radius_lg())
                        .bg(ThemeTokens::color(tokens.surface_raised))
                        .border_1()
                        .border_color(ThemeTokens::color(tokens.border))
                        .shadow(tokens.popover_shadow())
                        .flex()
                        .flex_col()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(SPACE_XL))
                                .py(px(SPACE_LG))
                                .border_b_1()
                                .border_color(ThemeTokens::color(tokens.border))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            Icon::new(IconName::Braces)
                                                .size(px(ICON_MD))
                                                .flex_shrink_0()
                                                .text_color(ThemeTokens::color(tokens.text_secondary)),
                                        )
                                        .child(
                                            div()
                                                .truncate()
                                                .text_size(px(FONT_LG))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(ThemeTokens::color(tokens.text))
                                                .child(format!(
                                                    "单元格编辑 — {col_name} (第 {} 行)",
                                                    row_ix + 1
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .child(
                                            Button::new("cell-modal-fmt-json")
                                                .ghost()
                                                .xsmall()
                                                .icon(IconName::Sparkles)
                                                .label("格式化 JSON")
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    if let Some(ref mut m) = this.cell_modal {
                                                        let raw = m.editor.read(cx).value().to_string();
                                                        match serde_json::from_str::<serde_json::Value>(&raw)
                                                            .and_then(|v| serde_json::to_string_pretty(&v))
                                                        {
                                                            Ok(pretty) => {
                                                                m.json_mode = true;
                                                                m.json_error = None;
                                                                m.editor.update(cx, |st, cx| {
                                                                    st.set_value(pretty, window, cx);
                                                                });
                                                            }
                                                            Err(e) => {
                                                                m.json_error = Some(format!("JSON 格式错误：{e}"));
                                                            }
                                                        }
                                                        cx.notify();
                                                    }
                                                })),
                                        )
                                        .child(
                                            Button::new("cell-modal-close")
                                                .ghost()
                                                .xsmall()
                                                .icon(ComponentIconName::Close)
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.cell_modal = None;
                                                    cx.notify();
                                                })),
                                        ),
                                ),
                        )
                        .when(oracle_hint, |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(SPACE_XL))
                                    .py(px(SPACE_SM))
                                    .bg(ThemeTokens::color_alpha(tokens.warning, 0.10))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.warning))
                                    .child("提示：Oracle / 达梦方言中空字符串 \"\" 与 NULL 等价。"),
                            )
                        })
                        .when_some(json_error, |d, err| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(SPACE_XL))
                                    .py(px(SPACE_SM))
                                    .bg(ThemeTokens::color_alpha(tokens.danger, 0.10))
                                    .text_size(px(FONT_SM))
                                    .text_color(ThemeTokens::color(tokens.danger))
                                    .child(err),
                            )
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .p(px(SPACE_LG))
                                .child(
                                    div()
                                        .size_full()
                                        .rounded(ThemeTokens::radius_md())
                                        .bg(ThemeTokens::color(tokens.surface_inset))
                                        .border_1()
                                        .border_color(ThemeTokens::color(tokens.border_subtle))
                                        .overflow_hidden()
                                        .child(
                                            Editor::new(&editor)
                                                .h_full()
                                                .appearance(false)
                                                .bordered(false)
                                                .readonly(!editable),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(SPACE_XL))
                                .py(px(SPACE_LG))
                                .border_t_1()
                                .border_color(ThemeTokens::color(tokens.border))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_SM))
                                        .child(
                                            Button::new("cell-modal-set-null")
                                                .ghost()
                                                .small()
                                                .label("设为 NULL")
                                                .disabled(!editable || !nullable)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.set_cell_value(
                                                        row_ix,
                                                        col_idx,
                                                        CellValue::Null,
                                                        cx,
                                                    );
                                                    this.cell_modal = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("cell-modal-set-empty")
                                                .ghost()
                                                .small()
                                                .label("设为空字符串 \"\"")
                                                .disabled(!editable)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.set_cell_value(
                                                        row_ix,
                                                        col_idx,
                                                        CellValue::String(String::new()),
                                                        cx,
                                                    );
                                                    this.cell_modal = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .when(json_mode, |d| {
                                            d.child(pill_badge(
                                                "JSON 模式",
                                                tokens.text_secondary,
                                                tokens.surface_inset,
                                            ))
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(SPACE_MD))
                                        .child(
                                            Button::new("cell-modal-cancel")
                                                .ghost()
                                                .small()
                                                .label("取消")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.cell_modal = None;
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            Button::new("cell-modal-save")
                                                .primary()
                                                .small()
                                                .icon(IconName::Check)
                                                .label("应用修改")
                                                .disabled(!editable)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if let Some(m) = this.cell_modal.take() {
                                                        let text = m.editor.read(cx).value().to_string();
                                                        this.set_cell_value(
                                                            row_ix,
                                                            col_idx,
                                                            CellValue::String(text),
                                                            cx,
                                                        );
                                                    }
                                                })),
                                        ),
                                ),
                        ),
                ),
        )
    }
}

impl Render for EditableTableView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = self.app_state.read(cx).tokens();
        self.table_state.update(cx, |state, _| {
            state.delegate_mut().tokens = tokens.clone();
        });

        let batch_bar = self.render_batch_bar(&tokens, cx);
        let cell_modal = self.render_cell_modal(&tokens, cx);
        let first_validation_err = self.with_store(cx, |s| {
            let count = s.validation_errors.len();
            s.validation_errors
                .iter()
                .next()
                .map(|((r, _), msg)| (count, *r + 1, msg.clone()))
        });
        let validation_banner = first_validation_err.map(|(count, row_num, msg)| {
            div()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .overflow_hidden()
                .px(px(SPACE_LG))
                .py(px(SPACE_SM))
                .bg(ThemeTokens::color_alpha(tokens.danger, 0.10))
                .border_b_1()
                .border_color(ThemeTokens::color_alpha(tokens.danger, 0.35))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(SPACE_MD))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.danger))
                        .child(
                            Icon::new(IconName::CircleAlert)
                                .size(px(ICON_SM))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(tokens.danger)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .child(format!(
                                    "校验未通过（共 {count} 处，已阻断提交）· 第 {row_num} 行：{msg}"
                                )),
                        ),
                )
                .child(
                    Button::new("et-clear-val-errs")
                        .ghost()
                        .xsmall()
                        .label("清除提示")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.update_store(cx, |s| s.validation_errors.clear());
                        })),
                )
        });

        div()
            .id("editable-table-view-root")
            .key_context("EditableTable")
            .relative()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_action(cx.listener(|this, _: &TableUndo, _, cx| {
                this.undo(cx);
            }))
            .on_action(cx.listener(|this, _: &TableRedo, _, cx| {
                this.redo(cx);
            }))
            .when_some(validation_banner, |d, banner| d.child(banner))
            .when_some(batch_bar, |d, bar| d.child(bar))
            .child(
                div().flex_1().min_w_0().min_h_0().overflow_hidden().child(
                    DataTable::new(&self.table_state)
                        .xsmall()
                        .header_row_height(px(28.0))
                        .stripe(false)
                        .bordered(true)
                        .scrollbar_visible(true, true),
                ),
            )
            .when_some(cell_modal, |d, modal| d.child(modal))
    }
}

/// Callback invoked when cancelling or dismissing a modal overlay.
pub type ModalCancelCallback = Rc<dyn Fn(&mut Window, &mut App)>;

/// Render the side-by-side optimistic concurrency Conflict Resolution Modal.
pub fn render_conflict_resolution_modal(
    conflict: &ConflictModalState,
    focus_handle: &FocusHandle,
    tokens: &ThemeTokens,
    on_keep_mine: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    on_take_latest: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    on_cancel: ModalCancelCallback,
) -> impl IntoElement {
    let deleted_remotely = conflict.latest.is_none();

    let rows = conflict.columns.iter().map(|col| {
        let orig = conflict
            .original
            .get(col)
            .cloned()
            .unwrap_or(CellValue::Null);
        let mine = conflict
            .mine
            .get(col)
            .cloned()
            .unwrap_or_else(|| orig.clone());
        let latest = conflict
            .latest
            .as_ref()
            .and_then(|m| m.get(col))
            .cloned()
            .unwrap_or(CellValue::Null);
        let differs = conflict.latest.is_some() && (orig != latest || mine != latest);

        div()
            .w_full()
            .px(px(SPACE_LG))
            .py(px(SPACE_SM))
            .border_b_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .when(differs, |d| {
                d.bg(ThemeTokens::color_alpha(tokens.warning, 0.12))
            })
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .text_size(px(FONT_SM))
            .child(
                div()
                    .w(px(140.0))
                    .flex_shrink_0()
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.text))
                    .truncate()
                    .child(col.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_color(ThemeTokens::color(tokens.text_secondary))
                    .truncate()
                    .child(format_cell_copy(&orig)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_color(ThemeTokens::color(tokens.primary))
                    .truncate()
                    .child(format_cell_copy(&mine)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_color(ThemeTokens::color(if deleted_remotely {
                        tokens.danger
                    } else {
                        tokens.success
                    }))
                    .truncate()
                    .child(if deleted_remotely {
                        "（已被其他会话删除）".to_string()
                    } else {
                        format_cell_copy(&latest)
                    }),
            )
    });

    let cancel_backdrop = on_cancel.clone();
    let cancel_action = on_cancel.clone();
    let cancel_key = on_cancel.clone();
    let cancel_btn = on_cancel;

    div()
        .id("conflict-resolution-backdrop")
        .absolute()
        .inset_0()
        .track_focus(focus_handle)
        .on_action(move |_: &CloseModal, window, cx| cancel_action(window, cx))
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            if ev.keystroke.key == "escape" {
                cx.stop_propagation();
                cancel_key(window, cx);
            }
        })
        .bg(tokens.overlay_scrim())
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cancel_backdrop(window, cx);
        })
        .child(
            div()
                .id("conflict-resolution-card")
                .w(px(MODAL_WIDE_WIDTH))
                .max_h(px(620.0))
                .rounded(ThemeTokens::radius_lg())
                .overflow_hidden()
                .bg(ThemeTokens::color(tokens.surface_raised))
                .border_1()
                .border_color(ThemeTokens::color(tokens.border))
                .shadow(tokens.popover_shadow())
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // Top 3px optimistic-concurrency warning rail
                .child(
                    div()
                        .w_full()
                        .h(px(3.0))
                        .flex_shrink_0()
                        .bg(ThemeTokens::color(if deleted_remotely {
                            tokens.danger
                        } else {
                            tokens.warning
                        })),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(SPACE_XL))
                        .py(px(SPACE_LG))
                        .border_b_1()
                        .border_color(ThemeTokens::color(tokens.border))
                        .flex()
                        .items_center()
                        .gap(px(SPACE_MD))
                        .child(
                            Icon::new(IconName::TriangleAlert)
                                .size(px(ICON_MD))
                                .flex_shrink_0()
                                .text_color(ThemeTokens::color(if deleted_remotely {
                                    tokens.danger
                                } else {
                                    tokens.warning
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(FONT_LG))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(ThemeTokens::color(tokens.text))
                                .child("数据并发冲突解决（Optimistic Concurrency）"),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(SPACE_XL))
                        .py(px(SPACE_MD))
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(conflict.message.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .mx(px(SPACE_XL))
                        .h(px(28.0))
                        .px(px(SPACE_LG))
                        .rounded_t(ThemeTokens::radius_md())
                        .bg(ThemeTokens::color(tokens.surface_subtle))
                        .border_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                        .flex()
                        .items_center()
                        .gap(px(SPACE_MD))
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.text_secondary))
                        .child(div().w(px(140.0)).flex_shrink_0().child("列名"))
                        .child(div().flex_1().min_w_0().overflow_hidden().child("原始值 (Original)"))
                        .child(div().flex_1().min_w_0().overflow_hidden().child("我的修改 (Mine)"))
                        .child(div().flex_1().min_w_0().overflow_hidden().child("数据库最新值 (Latest)")),
                )
                .child(
                    div()
                        .id("conflict-diff-scroll")
                        .mx(px(SPACE_XL))
                        .mb(px(SPACE_LG))
                        .flex_1()
                        .min_h_0()
                        .max_h(px(340.0))
                        .border_x_1()
                        .border_b_1()
                        .border_color(ThemeTokens::color(tokens.border_subtle))
                        .rounded_b(ThemeTokens::radius_md())
                        .overflow_y_scrollbar()
                        .child(div().flex().flex_col().children(rows)),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(SPACE_XL))
                        .py(px(SPACE_LG))
                        .border_t_1()
                        .border_color(ThemeTokens::color(tokens.border))
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(SPACE_MD))
                        .child(
                            Button::new("conflict-cancel")
                                .ghost()
                                .small()
                                .label("取消")
                                .on_click(move |_, window, cx| cancel_btn(window, cx)),
                        )
                        .child(
                            Button::new("conflict-take-latest")
                                .secondary()
                                .small()
                                .icon(IconName::RefreshCw)
                                .label("采用最新值 (Take Latest)")
                                .on_click(on_take_latest),
                        )
                        .child(
                            Button::new("conflict-keep-mine")
                                .primary()
                                .small()
                                .icon(IconName::Save)
                                .label(if deleted_remotely {
                                    "保留我的修改（该行已被删除）"
                                } else {
                                    "保留我的修改 (Keep Mine)"
                                })
                                .disabled(deleted_remotely)
                                .on_click(on_keep_mine),
                        ),
                ),
        )
}

trait DivWhenExt: Sized {
    fn when(self, cond: bool, f: impl FnOnce(Self) -> Self) -> Self {
        if cond { f(self) } else { self }
    }
    fn when_some<T>(self, opt: Option<T>, f: impl FnOnce(Self, T) -> Self) -> Self {
        match opt {
            Some(v) => f(self, v),
            None => self,
        }
    }
}

impl DivWhenExt for gpui_kit::Div {}
impl DivWhenExt for gpui_kit::Stateful<gpui_kit::Div> {}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_page() -> TablePage {
        TablePage {
            schema_name: Some("public".into()),
            table_name: "orders".into(),
            columns: vec![
                ColumnInfo {
                    name: "id".into(),
                    type_name: "INTEGER".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: true,
                    auto_increment: true,
                    remarks: None,
                    extra: None,
                },
                ColumnInfo {
                    name: "user_id".into(),
                    type_name: "INTEGER".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                },
                ColumnInfo {
                    name: "note".into(),
                    type_name: "TEXT".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                },
            ],
            rows: vec![
                vec![CellValue::Int(1), CellValue::Int(10), CellValue::String("a".into())],
                vec![CellValue::Int(2), CellValue::Int(20), CellValue::Null],
            ],
            row_locators: vec![Some("loc1".into()), Some("loc2".into())],
            primary_keys: vec!["id".into()],
            editable: true,
            edit_disabled_reason: None,
            next_cursor: None,
            prev_cursor: None,
            has_more: false,
            elapsed_ms: 5,
        }
    }

    #[test]
    fn replacing_page_requires_explicit_discard_of_the_exact_pending_changes() {
        for operation in ["insert", "update", "delete"] {
            let mut store = StagedEditStore::default();
            store.load_page(DbType::Sqlite, sample_page(), vec![]);
            assert!(store.can_replace_page(None));
            match operation {
                "insert" => { store.insert_blank_row(); }
                "update" => assert!(store.set_cell(0, 1, CellValue::Int(11))),
                "delete" => assert!(store.toggle_delete_row(1)),
                _ => unreachable!(),
            }
            let draft = store.snapshot();
            assert!(!store.can_replace_page(None));
            assert_eq!(store.snapshot(), draft);
            assert!(store.can_undo());
            assert!(store.can_replace_page(Some(&draft)));
            store.insert_blank_row();
            assert!(!store.can_replace_page(Some(&draft)));
            assert!(store.undo());
            assert_eq!(store.snapshot(), draft);
        }
    }

    #[test]
    fn committed_batch_cannot_be_resubmitted_when_refresh_fails() {
        let mut store = StagedEditStore::default();
        store.load_page(DbType::Sqlite, sample_page(), vec![]);
        assert!(store.set_cell(0, 1, CellValue::Int(11)));
        store.toggle_delete_row(1);
        store.insert_blank_row();
        assert!(store.set_cell(0, 1, CellValue::Int(3)));
        let submitted = store.snapshot();
        assert_eq!(store.pending_counts(), (1, 1, 1));
        store.insert_blank_row();
        assert!(store.set_cell(0, 1, CellValue::Int(4)));
        store.acknowledge_commit(&submitted);
        assert_eq!(store.pending_counts(), (1, 0, 0));
        assert_eq!(store.rows[0][1], CellValue::Int(11));
        let batch = store.to_change_batch(1, None).unwrap();
        assert_eq!(batch.inserts[0]["user_id"], CellValue::Int(4));
        assert!(!store.undo());
        assert!(!store.redo());
    }

    #[test]
    fn staged_edits_distinguish_null_and_empty_string_with_undo_redo() {
        let mut store = StagedEditStore::default();
        store.load_page(DbType::PostgreSql, sample_page(), vec![]);

        // Set row 0 note to empty string ""
        assert!(store.set_cell(0, 2, CellValue::String(String::new())));
        assert_eq!(store.cell_value(0, 2), CellValue::String(String::new()));
        assert!(!store.cell_value(0, 2).is_null());

        // Set row 0 note to NULL
        assert!(store.set_cell(0, 2, CellValue::Null));
        assert!(store.cell_value(0, 2).is_null());

        // Undo back to ""
        assert!(store.undo());
        assert_eq!(store.cell_value(0, 2), CellValue::String(String::new()));

        // Redo back to NULL
        assert!(store.redo());
        assert!(store.cell_value(0, 2).is_null());
    }

    #[test]
    fn batch_operations_update_duplicate_and_delete_selected_rows() {
        let mut store = StagedEditStore::default();
        store.load_page(DbType::Oracle, sample_page(), vec![]);
        assert!(store.is_oracle_empty_string_hint());

        store.toggle_select_row(0);
        store.toggle_select_row(1);
        assert_eq!(store.batch_update_column("note", CellValue::String("bulk".into())), 2);
        assert_eq!(store.cell_value(0, 2), CellValue::String("bulk".into()));
        assert_eq!(store.cell_value(1, 2), CellValue::String("bulk".into()));

        assert_eq!(store.batch_duplicate_selected(), 2);
        assert_eq!(store.inserts.len(), 2);
        // Auto-increment PK cleared on duplicate
        assert_eq!(store.inserts[0].values.get("id"), Some(&CellValue::Null));

        assert_eq!(store.batch_delete_selected(), 2);
        assert_eq!(store.deletes.len(), 2);
    }

    #[test]
    fn conflict_resolution_keep_mine_and_take_latest_rebase_correctly() {
        let mut store = StagedEditStore::default();
        store.load_page(DbType::MySql, sample_page(), vec![]);
        store.set_cell(0, 2, CellValue::String("mine".into()));

        let mut latest = HashMap::new();
        latest.insert("id".into(), CellValue::Int(1));
        latest.insert("user_id".into(), CellValue::Int(10));
        latest.insert("note".into(), CellValue::String("remote".into()));

        // Keep Mine updates baseline row to "remote" while preserving pending update "mine"
        store.resolve_conflict(0, Some(&latest), true);
        assert_eq!(store.rows[0][2], CellValue::String("remote".into()));
        assert_eq!(store.cell_value(0, 2), CellValue::String("mine".into()));
        let batch = store.to_change_batch(1, None).unwrap();
        assert_eq!(
            batch.updates[0].original_values.get("note"),
            Some(&CellValue::String("remote".into()))
        );

        // Take Latest drops pending update and shows "remote"
        store.resolve_conflict(0, Some(&latest), false);
        assert_eq!(store.cell_value(0, 2), CellValue::String("remote".into()));
        assert!(!store.has_pending_changes());

        // Deleted-row conflict with Keep Mine converts to pending insert instead of broken UPDATE
        store.set_cell(1, 2, CellValue::String("resurrect".into()));
        store.resolve_conflict(1, None, true);
        assert!(store.updates.is_empty());
        assert_eq!(store.inserts.len(), 1);
        assert_eq!(
            store.inserts[0].values.get("note"),
            Some(&CellValue::String("resurrect".into()))
        );
    }

    #[test]
    fn inline_edit_preserves_untouched_null_and_typed_values() {
        // Untouched NULL cell on blur/Enter returns None (never corrupted to "")
        assert_eq!(
            parse_inline_edit_value("", "", &CellValue::Null, Some("TEXT")),
            None
        );
        // Untouched Int cell on blur/Enter returns None (never converted to String)
        assert_eq!(
            parse_inline_edit_value("42", "42", &CellValue::Int(42), Some("INTEGER")),
            None
        );
        // Edited Int cell parses back as CellValue::Int
        assert_eq!(
            parse_inline_edit_value("99", "42", &CellValue::Int(42), Some("INTEGER")),
            Some(CellValue::Int(99))
        );
        // Edited Float & Bool cells parse back to typed variants
        assert_eq!(
            parse_inline_edit_value("3.5", "1.5", &CellValue::Float(1.5), Some("DOUBLE")),
            Some(CellValue::Float(3.5))
        );
        assert_eq!(
            parse_inline_edit_value("true", "false", &CellValue::Bool(false), Some("BOOLEAN")),
            Some(CellValue::Bool(true))
        );
        // Edited NULL cell on TEXT column produces String
        assert_eq!(
            parse_inline_edit_value("hello", "", &CellValue::Null, Some("TEXT")),
            Some(CellValue::String("hello".into()))
        );
    }

    #[test]
    fn fk_navigation_and_small_csv_json_staging_work() {
        let fk = ForeignKeyInfo {
            name: Some("fk_orders_user".into()),
            column: "user_id".into(),
            referenced_schema: Some("public".into()),
            referenced_table: "users".into(),
            referenced_column: "id".into(),
        };
        let q = build_fk_navigation_query(&fk, &CellValue::Int(42));
        assert_eq!(q.filters.len(), 1);
        assert_eq!(q.filters[0].column, "id");
        assert_eq!(q.filters[0].operator, FilterOperator::Eq);
        assert_eq!(q.filters[0].value.as_deref(), Some("42"));

        let csv_rows = parse_small_csv_for_staging(b"id,name\n1,Alice\n2,\n").unwrap();
        assert_eq!(csv_rows.len(), 2);
        assert_eq!(csv_rows[1].get("name"), Some(&CellValue::Null));

        let json_rows =
            parse_small_json_for_staging(br#"[{"id":1,"name":"Alice"},{"id":2,"name":""}]"#)
                .unwrap();
        assert_eq!(json_rows.len(), 2);
        assert_eq!(
            json_rows[1].get("name"),
            Some(&CellValue::String(String::new()))
        );
    }

    #[test]
    fn client_side_validation_rejects_invalid_types_and_not_null_violations() {
        let mk_col = |name: &str, ty: &str, nullable: bool| ColumnInfo {
            name: name.into(),
            type_name: ty.into(),
            column_size: None,
            decimal_digits: None,
            nullable,
            default_value: None,
            primary_key: false,
            auto_increment: false,
            remarks: None,
            extra: None,
        };

        let int_col = mk_col("age", "INTEGER", false);
        assert!(
            parse_and_validate_inline_edit(
                "not_a_num",
                "20",
                &CellValue::Int(20),
                &int_col,
                DbType::PostgreSql,
                false
            )
            .is_err()
        );
        assert_eq!(
            parse_and_validate_inline_edit(
                "25",
                "20",
                &CellValue::Int(20),
                &int_col,
                DbType::PostgreSql,
                false
            ),
            Ok(Some(CellValue::Int(25)))
        );
        assert!(
            validate_cell_value(&int_col, &CellValue::Null, DbType::PostgreSql, false).is_err()
        );

        let float_col = mk_col("price", "DECIMAL(10,2)", true);
        assert!(
            parse_and_validate_inline_edit(
                "12.34",
                "",
                &CellValue::Null,
                &float_col,
                DbType::MySql,
                false
            )
            .is_ok()
        );
        assert!(
            parse_and_validate_inline_edit(
                "NaN",
                "",
                &CellValue::Null,
                &float_col,
                DbType::MySql,
                false
            )
            .is_err()
        );

        let bool_col = mk_col("active", "BOOLEAN", false);
        assert!(
            parse_and_validate_inline_edit(
                "maybe",
                "true",
                &CellValue::Bool(true),
                &bool_col,
                DbType::PostgreSql,
                false
            )
            .is_err()
        );

        let json_col = mk_col("meta", "JSONB", true);
        assert!(
            validate_cell_value(
                &json_col,
                &CellValue::String("{bad json".into()),
                DbType::PostgreSql,
                false
            )
            .is_err()
        );
        assert!(
            validate_cell_value(
                &json_col,
                &CellValue::String(r#"{"ok":true}"#.into()),
                DbType::PostgreSql,
                false
            )
            .is_ok()
        );

        let date_col = mk_col("born_on", "DATE", true);
        assert!(
            validate_cell_value(
                &date_col,
                &CellValue::String("2026-02-30".into()),
                DbType::PostgreSql,
                false
            )
            .is_err()
        );
        assert!(
            validate_cell_value(
                &date_col,
                &CellValue::String("2026-02-28".into()),
                DbType::PostgreSql,
                false
            )
            .is_ok()
        );

        // Oracle treats "" as NULL -> violates NOT NULL
        let name_col = mk_col("title", "VARCHAR2(50)", false);
        assert!(
            validate_cell_value(
                &name_col,
                &CellValue::String(String::new()),
                DbType::Oracle,
                false
            )
            .is_err()
        );
        assert!(
            validate_cell_value(
                &name_col,
                &CellValue::String(String::new()),
                DbType::PostgreSql,
                false
            )
            .is_ok()
        );
    }
}
