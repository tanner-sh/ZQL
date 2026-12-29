use crate::i18n::{
    CommonMsg, EditableTableMsg,
    editable_table::{
        format_batch_limit_exceeded, format_batch_selected_count, format_cell_json_err,
        format_cell_modal_title, format_col_bool_err, format_col_bool_parse_err,
        format_col_date_err, format_col_datetime_err, format_col_int_err, format_col_int_parse_err,
        format_col_json_err, format_col_non_char_empty_err, format_col_not_null_err,
        format_col_num_err, format_col_num_parse_err, format_col_uint_err,
        format_col_uint_parse_err, format_csv_header_err, format_csv_row_err,
        format_default_value_placeholder, format_fk_jump_menu,
        format_insert_row_col_validation_err, format_json_parse_err, format_row_col_validation_err,
        format_update_row_col_validation_err, format_validation_banner,
    },
};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Render, ScrollEvent,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _, Size,
        button::{Button, ButtonVariants as _},
        input::{Editor, EditorState, Input, InputEvent, InputState},
        menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem},
        table::{Column, ColumnSort, DataTable, TableDelegate, TableEvent, TableState},
        tooltip::Tooltip,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use uuid::Uuid;
use zql_core::{
    CellRows, CellValue, ColumnInfo, DbType, FilterLogic, FilterOperator, ForeignKeyInfo,
    ResultColumn, SortDirection, TableFilterRule, TablePage, TableQuery, TableSortRule, ZqlError,
    ZqlResult,
    i18n::{Locale, current_locale},
    sql_export::format_sql_inserts_quoted,
};
use zql_engine::{
    DataChangeBatch, RowDeleteChange, RowUpdateChange, data_edit::is_generated_column,
    import::json_raw_value_to_cell,
};
use zql_ui_shell::{
    AppState, BADGE_HEIGHT, ConflictCellDisplay, ConflictColumnRow, ConflictModalSpec, FONT_GRID,
    FONT_SM, FONT_XS, ICON_MD, ICON_SM, ICON_XS, MODAL_FORM_WIDTH, ModalShell,
    OverlayCloseCallback, PanelEmpty, ROW_GRID, SPACE_2XS, SPACE_LG, SPACE_MD, SPACE_SM, SPACE_XL,
    SPACE_XS, TOOLBAR_HEIGHT, ThemeTokens, WorkbenchEvent, active_mono_font,
    classify_conflict_column, hairline_v, key_badge, null_pill, pill_badge,
    render_conflict_modal_for,
    shortcuts::{TableRedo, TableUndo},
    tinted_badge, zql_tool_button,
};

/// Maximum local file size (10 MiB) staged directly as pending inserts for CSV/JSON import.
pub const SMALL_IMPORT_STAGE_LIMIT_BYTES: usize = 10 * 1024 * 1024;
/// Maximum number of cells allowed in a single batch column update (UI-14 safety guardrail).
pub const MAX_BATCH_EDIT_CELLS: usize = 1000;
const MAX_UNDO_STEPS: usize = 100;
const MAX_UNDO_BYTES: usize = 16 * 1024 * 1024;

fn lookup_map_ci<'a>(map: &'a HashMap<String, CellValue>, col_name: &str) -> Option<&'a CellValue> {
    map.get(col_name).or_else(|| {
        map.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(col_name))
            .map(|(_, v)| v)
    })
}

fn cell_heap_bytes(val: &CellValue) -> usize {
    val.heap_bytes()
}

fn history_estimated_bytes(entry: &EditHistory) -> usize {
    match entry {
        EditHistory::Cell { name, value, .. } => {
            std::mem::size_of::<EditHistory>()
                + name.capacity()
                + value.as_ref().map_or(0, cell_heap_bytes)
        }
        EditHistory::Snapshot(snap) => {
            let mut total = std::mem::size_of::<EditHistory>()
                + snap.inserts.capacity() * std::mem::size_of::<PendingInsertRow>()
                + snap.deletes.capacity() * std::mem::size_of::<usize>();
            for ins in &snap.inserts {
                total += ins.client_id.capacity();
                for (k, v) in &ins.values {
                    total += k.capacity() + std::mem::size_of::<CellValue>() + cell_heap_bytes(v);
                }
            }
            for cols in snap.updates.values() {
                for (k, v) in cols {
                    total += k.capacity() + std::mem::size_of::<CellValue>() + cell_heap_bytes(v);
                }
            }
            total
        }
    }
}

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

#[derive(Clone, Debug)]
enum EditHistory {
    Snapshot(StagedSnapshot),
    // 结构操作在同一个栈中先还原行顺序。None 表示此列原本没有暂存值，区别于显式 NULL。
    Cell {
        visual_row: usize,
        name: String,
        value: Option<CellValue>,
    },
}

#[derive(Clone, Debug)]
struct MenuRow {
    page_version: u64,
    key: RowKey,
}

struct MenuSnapshot {
    cell: CellValue,
    row_text: String,
    row_pipe: String,
    row_insert: String,
}

impl MenuRow {
    // 打开菜单时读取一次，保证复制的内容对应同一行、同一时刻的暂存值。
    fn snapshot(&self, store: &StagedEditStore, column: usize) -> Option<MenuSnapshot> {
        let values = store.row_values(self.resolve(store)?);
        Some(MenuSnapshot {
            cell: values.get(column)?.clone(),
            row_text: format_row_text(&values),
            row_pipe: values
                .iter()
                .map(|cell| format_cell_copy(cell).replace(['\r', '\n'], " "))
                .collect::<Vec<_>>()
                .join("|"),
            row_insert: format_row_insert_sql_for_db(
                Some(store.db_type),
                store.schema_name.as_deref(),
                &store.table_name,
                &store.columns,
                &values,
            ),
        })
    }

    fn resolve(&self, store: &StagedEditStore) -> Option<usize> {
        if self.page_version != store.page_version {
            return None;
        }
        match &self.key {
            RowKey::Existing(i) if *i < store.rows.len() => Some(store.inserts.len() + i),
            RowKey::Existing(_) => None,
            RowKey::Inserted(id) => store.inserts.iter().position(|row| &row.client_id == id),
        }
    }
}

/// 按列预计算的网格展示元数据，消除 `render_td` 热路径上每格每帧的 `to_ascii_uppercase()` 与外键线性查找克隆。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EditableColumnSemantic {
    #[default]
    Plain,
    Numeric,
    Temporal,
    Json,
    Uuid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EditableColMeta {
    pub semantic: EditableColumnSemantic,
    pub fk_index: Option<usize>,
}

fn precompute_editable_col_meta(
    columns: &[ColumnInfo],
    foreign_keys: &[ForeignKeyInfo],
) -> Vec<EditableColMeta> {
    columns
        .iter()
        .map(|col| {
            let ty_up = col.type_name.trim().to_ascii_uppercase();
            let base_ty = ty_up.split('(').next().unwrap_or(&ty_up).trim();
            let semantic = if is_integer_column_type(base_ty)
                || is_decimal_column_type(base_ty)
                || is_float_column_type(base_ty)
            {
                EditableColumnSemantic::Numeric
            } else if is_date_column_type(base_ty)
                || is_datetime_column_type(base_ty)
                || base_ty.contains("TIME")
                || base_ty.contains("INTERVAL")
            {
                EditableColumnSemantic::Temporal
            } else if is_json_column_type(base_ty)
                || base_ty.contains("XML")
                || ty_up.ends_with("[]")
            {
                EditableColumnSemantic::Json
            } else if base_ty.contains("UUID")
                || base_ty == "BYTEA"
                || base_ty.contains("BLOB")
                || base_ty == "RAW"
            {
                EditableColumnSemantic::Uuid
            } else {
                EditableColumnSemantic::Plain
            };
            let fk_index = foreign_keys
                .iter()
                .position(|fk| fk.column.eq_ignore_ascii_case(&col.name));
            EditableColMeta { semantic, fk_index }
        })
        .collect()
}

/// Pure, unit-testable state store for editable table staging, Undo/Redo, multi-row selection,
/// batch edits, conflict rebasing, and clipboard/SQL formatting.
#[derive(Clone, Debug)]
pub struct StagedEditStore {
    pub db_type: DbType,
    pub schema_name: Option<String>,
    pub table_name: String,
    pub columns: Vec<ColumnInfo>,
    pub col_meta: Vec<EditableColMeta>,
    pub rows: CellRows,
    pub row_locators: Vec<Option<String>>,
    /// 按需记录真实二进制单元格位图（来自 `TablePage::binary_cells`），供懒加载签发 `RowLocator` 使用。
    pub binary_cells: Option<Vec<u8>>,
    pub primary_keys: Vec<String>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    pub editable: bool,
    pub edit_disabled_reason: Option<String>,

    pub inserts: Vec<PendingInsertRow>,
    pub updates: HashMap<usize, HashMap<String, CellValue>>,
    pub deletes: HashSet<usize>,
    pub selected_rows: HashSet<RowKey>,
    /// Client-side type / NOT NULL validation errors keyed by stable `(RowKey, col_idx)`.
    pub validation_errors: HashMap<(RowKey, usize), String>,

    page_version: u64,
    undo_stack: Vec<EditHistory>,
    redo_stack: Vec<EditHistory>,
    undo_bytes: usize,
}

impl Default for StagedEditStore {
    fn default() -> Self {
        Self {
            db_type: DbType::Sqlite,
            schema_name: None,
            table_name: String::new(),
            columns: Vec::new(),
            col_meta: Vec::new(),
            rows: CellRows::new(),
            row_locators: Vec::new(),
            binary_cells: None,
            primary_keys: Vec::new(),
            foreign_keys: Vec::new(),
            editable: false,
            edit_disabled_reason: None,
            inserts: Vec::new(),
            updates: HashMap::new(),
            deletes: HashSet::new(),
            selected_rows: HashSet::new(),
            validation_errors: HashMap::new(),
            page_version: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            undo_bytes: 0,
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
        self.page_version = self.page_version.wrapping_add(1);
        self.db_type = db_type;
        self.schema_name = page.schema_name;
        self.table_name = page.table_name;
        self.col_meta = precompute_editable_col_meta(&page.columns, &foreign_keys);
        self.columns = page.columns;
        self.rows = page.rows;
        self.row_locators = page.row_locators;
        self.binary_cells = page.binary_cells;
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
        self.undo_bytes = 0;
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

    pub fn visual_row_for_key(&self, key: &RowKey) -> Option<usize> {
        match key {
            RowKey::Inserted(id) => self.inserts.iter().position(|r| &r.client_id == id),
            RowKey::Existing(idx) if *idx < self.rows.len() => Some(self.inserts.len() + idx),
            RowKey::Existing(_) => None,
        }
    }

    pub fn is_primary_key_column(&self, col_name: &str) -> bool {
        self.primary_keys
            .iter()
            .any(|pk| pk.eq_ignore_ascii_case(col_name))
            || self
                .columns
                .iter()
                .any(|c| c.primary_key && c.name.eq_ignore_ascii_case(col_name))
    }

    pub fn validation_error_at(&self, visual_row: usize, col_idx: usize) -> Option<&str> {
        let key = self.row_key_at(visual_row)?;
        self.validation_errors
            .get(&(key, col_idx))
            .map(String::as_str)
    }

    pub fn set_validation_error(&mut self, visual_row: usize, col_idx: usize, msg: String) {
        if let Some(key) = self.row_key_at(visual_row) {
            self.validation_errors.insert((key, col_idx), msg);
        }
    }

    pub fn clear_validation_error(&mut self, visual_row: usize, col_idx: usize) {
        if let Some(key) = self.row_key_at(visual_row) {
            self.validation_errors.remove(&(key, col_idx));
        }
    }

    /// Drop validation errors whose rows were removed/deleted or whose current values are now valid.
    pub fn prune_validation_errors(&mut self) {
        if self.validation_errors.is_empty() {
            return;
        }
        let keys: Vec<(RowKey, usize)> = self.validation_errors.keys().cloned().collect();
        for (key, col_idx) in keys {
            let Some(visual_row) = self.visual_row_for_key(&key) else {
                self.validation_errors.remove(&(key, col_idx));
                continue;
            };
            if self.is_row_deleted(visual_row) {
                self.validation_errors.remove(&(key, col_idx));
                continue;
            }
            let Some(col) = self.columns.get(col_idx) else {
                self.validation_errors.remove(&(key, col_idx));
                continue;
            };
            let val = self.cell_value(visual_row, col_idx);
            let is_insert = matches!(key, RowKey::Inserted(_));
            if validate_cell_value(col, &val, self.db_type, is_insert).is_ok() {
                self.validation_errors.remove(&(key, col_idx));
            }
        }
    }

    /// Return the first validation error sorted deterministically by visual `(row_ix, col_idx)`.
    pub fn first_validation_error_visual(&self) -> Option<(usize, usize, String)> {
        self.validation_errors
            .iter()
            .filter_map(|((key, col_idx), msg)| {
                let row_ix = self.visual_row_for_key(key)?;
                Some((row_ix, *col_idx, msg.clone()))
            })
            .min_by_key(|(r, c, _)| (*r, *c))
    }

    fn menu_row(&self, visual_row: usize) -> Option<MenuRow> {
        Some(MenuRow {
            page_version: self.page_version,
            key: self.row_key_at(visual_row)?,
        })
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
            Some(before) => {
                self.inserts == before.inserts
                    && self.updates == before.updates
                    && self.deletes == before.deletes
            }
            None => !self.has_pending_changes(),
        }
    }

    /// 仅确认已写入的批次，刷新失败或迟到均不能恢复已提交的新增行。
    /// 同步从本地 `rows` 移除已提交删除行、重映射索引，并失效修改过主键行的旧 `row_locators`（P2-02）。
    pub(crate) fn acknowledge_commit(&mut self, sent: &StagedSnapshot) {
        self.page_version = self.page_version.wrapping_add(1);
        let inserted: HashSet<_> = sent.inserts.iter().map(|r| &r.client_id).collect();
        self.inserts.retain(|r| !inserted.contains(&r.client_id));

        let pk_modified_indices: Vec<usize> = sent
            .updates
            .iter()
            .filter_map(|(idx, changes)| {
                changes
                    .keys()
                    .any(|k| self.is_primary_key_column(k))
                    .then_some(*idx)
            })
            .collect();

        let col_count = self.columns.len();
        for (idx, changes) in &sent.updates {
            if let Some(row) = self.rows.get_mut(*idx) {
                for (col_idx, (col, cell)) in self.columns.iter().zip(row).enumerate() {
                    if let Some(value) = changes.get(&col.name) {
                        *cell = value.clone();
                        zql_core::binary_cell_bit_clear(
                            &mut self.binary_cells,
                            col_count,
                            *idx,
                            col_idx,
                        );
                    }
                }
            }
            if let Some(live) = self.updates.get_mut(idx) {
                live.retain(|name, value| changes.get(name) != Some(value));
            }
        }
        for idx in pk_modified_indices {
            if let Some(locator) = self.row_locators.get_mut(idx) {
                *locator = None;
            }
        }
        self.updates.retain(|_, cells| !cells.is_empty());

        // Physically remove committed deleted rows from `self.rows` & `self.row_locators`
        // and remap surviving `Existing(idx)` indices across `updates`, `deletes`, `selected_rows`.
        if !sent.deletes.is_empty() {
            let old_len = self.rows.len();
            if self.row_locators.len() < old_len {
                self.row_locators.resize(old_len, None);
            }
            let mut old_to_new: Vec<Option<usize>> = vec![None; old_len];
            let mut new_rows = CellRows::with_capacity(old_len, self.columns.len());
            let mut new_locators = Vec::with_capacity(old_len);
            let old_rows = std::mem::take(&mut self.rows);
            let old_locators = std::mem::take(&mut self.row_locators);
            let old_binary = self.binary_cells.take();
            for (old_idx, (row, loc)) in old_rows.into_iter().zip(old_locators).enumerate() {
                if sent.deletes.contains(&old_idx) {
                    continue;
                }
                let new_idx = new_rows.len();
                old_to_new[old_idx] = Some(new_idx);
                new_rows.push_row(row);
                new_locators.push(loc);
            }
            if let Some(old_bits) = old_binary {
                let mut new_bits: Option<Vec<u8>> = Some(Vec::new());
                for (old_idx, new_idx_opt) in old_to_new.iter().enumerate() {
                    let Some(new_idx) = new_idx_opt else {
                        continue;
                    };
                    for col_idx in 0..col_count {
                        if zql_core::binary_cell_bit_get(
                            Some(&old_bits),
                            col_count,
                            old_idx,
                            col_idx,
                        ) {
                            zql_core::binary_cell_bit_set(
                                &mut new_bits,
                                col_count,
                                *new_idx,
                                col_idx,
                            );
                        }
                    }
                }
                self.binary_cells = new_bits;
            }
            self.rows = new_rows;
            self.row_locators = new_locators;

            let old_updates = std::mem::take(&mut self.updates);
            for (old_idx, cells) in old_updates {
                if let Some(Some(new_idx)) = old_to_new.get(old_idx) {
                    self.updates.insert(*new_idx, cells);
                }
            }

            let old_deletes = std::mem::take(&mut self.deletes);
            for old_idx in old_deletes {
                if !sent.deletes.contains(&old_idx)
                    && let Some(Some(new_idx)) = old_to_new.get(old_idx)
                {
                    self.deletes.insert(*new_idx);
                }
            }

            let old_selected = std::mem::take(&mut self.selected_rows);
            for key in old_selected {
                match key {
                    RowKey::Inserted(id) => {
                        self.selected_rows.insert(RowKey::Inserted(id));
                    }
                    RowKey::Existing(old_idx) => {
                        if let Some(Some(new_idx)) = old_to_new.get(old_idx) {
                            self.selected_rows.insert(RowKey::Existing(*new_idx));
                        }
                    }
                }
            }
        }

        self.validation_errors.clear();
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.undo_bytes = 0;
        self.prune_selection();
    }

    fn push_undo(&mut self) {
        self.record(EditHistory::Snapshot(self.snapshot()));
    }

    fn record(&mut self, change: EditHistory) {
        let entry_bytes = history_estimated_bytes(&change);
        self.undo_bytes = self.undo_bytes.saturating_add(entry_bytes);
        self.undo_stack.push(change);
        while self.undo_stack.len() > MAX_UNDO_STEPS
            || (self.undo_bytes > MAX_UNDO_BYTES && self.undo_stack.len() > 1)
        {
            let evicted = self.undo_stack.remove(0);
            self.undo_bytes = self
                .undo_bytes
                .saturating_sub(history_estimated_bytes(&evicted));
        }
        self.redo_stack.clear();
    }

    /// 按需为即将提交的修改/删除行补齐缺失的 HMAC `RowLocator`（配合 `browse_table_lazy` 消除全页预编码）。
    pub fn materialize_missing_locators(
        &mut self,
        connection_id: i64,
        mut encode: impl FnMut(
            i64,
            Option<&str>,
            &str,
            &[CellValue],
            &[(String, usize)],
        ) -> Option<String>,
    ) {
        self.materialize_missing_locators_with_types(
            connection_id,
            |_db_type, cid, sc, tbl, _cols, row, _row_idx, _bin_cells, pks| {
                encode(cid, sc, tbl, row, pks)
            },
        );
    }

    /// 按需为即将提交的修改/删除行补齐缺失的带真实二进制/文本存储类标记的 HMAC `RowLocator`。
    #[allow(clippy::type_complexity)]
    pub fn materialize_missing_locators_with_types(
        &mut self,
        connection_id: i64,
        mut encode: impl FnMut(
            DbType,
            i64,
            Option<&str>,
            &str,
            &[ColumnInfo],
            &[CellValue],
            usize,
            Option<&[u8]>,
            &[(String, usize)],
        ) -> Option<String>,
    ) {
        if !self.editable || self.primary_keys.is_empty() {
            return;
        }
        let pk_indices: Vec<(String, usize)> = self
            .primary_keys
            .iter()
            .filter_map(|pk| {
                self.columns
                    .iter()
                    .position(|c| c.name.eq_ignore_ascii_case(pk))
                    .map(|idx| (pk.clone(), idx))
            })
            .collect();
        if pk_indices.len() != self.primary_keys.len() {
            return;
        }
        if self.row_locators.len() < self.rows.len() {
            self.row_locators.resize(self.rows.len(), None);
        }
        let mut target_indices: Vec<usize> = self
            .updates
            .keys()
            .chain(self.deletes.iter())
            .copied()
            .collect();
        target_indices.sort_unstable();
        target_indices.dedup();
        let db_type = self.db_type;
        let schema_name = self.schema_name.as_deref();
        let table_name = self.table_name.as_str();
        let columns = &self.columns;
        let binary_cells = self.binary_cells.as_deref();
        for idx in target_indices {
            if self
                .row_locators
                .get(idx)
                .and_then(|l| l.as_ref())
                .is_none()
                && let Some(row) = self.rows.get(idx)
                && let Some(loc) = encode(
                    db_type,
                    connection_id,
                    schema_name,
                    table_name,
                    columns,
                    row,
                    idx,
                    binary_cells,
                    &pk_indices,
                )
            {
                self.row_locators[idx] = Some(loc);
            }
        }
    }

    fn swap_history(&mut self, mut change: EditHistory) -> EditHistory {
        match &mut change {
            EditHistory::Snapshot(snapshot) => {
                std::mem::swap(&mut self.inserts, &mut snapshot.inserts);
                std::mem::swap(&mut self.updates, &mut snapshot.updates);
                std::mem::swap(&mut self.deletes, &mut snapshot.deletes);
                self.prune_selection();
            }
            EditHistory::Cell {
                visual_row,
                name,
                value,
            } => {
                *value = self.replace_staged_value(*visual_row, name, value.take());
            }
        }
        change
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.undo_bytes = self
            .undo_bytes
            .saturating_sub(history_estimated_bytes(&prev));
        let next = self.swap_history(prev);
        self.redo_stack.push(next);
        self.prune_validation_errors();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let prev = self.swap_history(next);
        self.undo_bytes = self
            .undo_bytes
            .saturating_add(history_estimated_bytes(&prev));
        self.undo_stack.push(prev);
        self.prune_validation_errors();
        true
    }

    fn prune_selection(&mut self) {
        let insert_ids: HashSet<&str> = self.inserts.iter().map(|r| r.client_id.as_str()).collect();
        let row_len = self.rows.len();
        self.selected_rows.retain(|k| match k {
            RowKey::Inserted(id) => insert_ids.contains(id.as_str()),
            RowKey::Existing(idx) => *idx < row_len,
        });
    }

    /// 零拷贝借用视觉行 `(visual_row, col_idx)` 当前生效的单元格引用（优先新增行/暂存修改，其次原页切片）。
    #[inline]
    pub fn cell_value_ref(&self, visual_row: usize, col_idx: usize) -> Option<&CellValue> {
        let col = self.columns.get(col_idx)?;
        if visual_row < self.inserts.len() {
            return lookup_map_ci(&self.inserts[visual_row].values, &col.name);
        }
        let existing_idx = visual_row - self.inserts.len();
        if let Some(row_upd) = self.updates.get(&existing_idx)
            && let Some(val) = row_upd.get(&col.name)
        {
            return Some(val);
        }
        self.rows.get(existing_idx).and_then(|r| r.get(col_idx))
    }

    pub fn cell_value(&self, visual_row: usize, col_idx: usize) -> CellValue {
        self.cell_value_ref(visual_row, col_idx)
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
        self.updates
            .contains_key(&(visual_row - self.inserts.len()))
    }

    pub fn row_values(&self, visual_row: usize) -> Vec<CellValue> {
        (0..self.columns.len())
            .map(|c| self.cell_value(visual_row, c))
            .collect()
    }

    fn replace_staged_value(
        &mut self,
        visual_row: usize,
        name: &str,
        value: Option<CellValue>,
    ) -> Option<CellValue> {
        if let Some(row) = self.inserts.get_mut(visual_row) {
            return match value {
                Some(value) => row.values.insert(name.to_owned(), value),
                None => row.values.remove(name),
            };
        }
        let idx = visual_row - self.inserts.len();
        if let Some(value) = value {
            return self
                .updates
                .entry(idx)
                .or_default()
                .insert(name.to_owned(), value);
        }
        let row = self.updates.get_mut(&idx)?;
        let previous = row.remove(name);
        if row.is_empty() {
            self.updates.remove(&idx);
        }
        previous
    }

    /// Stage a cell edit (preserving `CellValue::Null` vs `CellValue::String("")`).
    pub fn set_cell(&mut self, visual_row: usize, col_idx: usize, new_val: CellValue) -> bool {
        if !self.editable || visual_row >= self.total_visual_rows() {
            return false;
        }
        let Some(col) = self.columns.get(col_idx) else {
            return false;
        };
        if is_generated_column(col) {
            return false;
        }
        if self.cell_value(visual_row, col_idx) == new_val {
            return false;
        }
        let name = col.name.clone();
        let restored = visual_row
            .checked_sub(self.inserts.len())
            .is_some_and(|idx| self.rows[idx].get(col_idx).unwrap_or(&CellValue::Null) == &new_val);
        let value = self.replace_staged_value(visual_row, &name, (!restored).then_some(new_val));
        self.record(EditHistory::Cell {
            visual_row,
            name,
            value,
        });
        true
    }

    /// Insert a new blank row leaving `DEFAULT` / auto-increment columns unset so the database
    /// evaluates real `DEFAULT` expressions instead of pre-filling raw SQL text as literals (P1-02).
    pub fn insert_blank_row(&mut self) -> Option<String> {
        if !self.editable {
            return None;
        }
        self.push_undo();
        let id = Uuid::new_v4().to_string();
        self.inserts.insert(
            0,
            PendingInsertRow {
                client_id: id.clone(),
                values: HashMap::new(),
            },
        );
        Some(id)
    }

    /// Stage parsed rows from a small (<=10MB) CSV or JSON import as pending inserts,
    /// normalizing column names case-insensitively against table metadata (P2-01).
    pub fn stage_import_rows(&mut self, rows: Vec<HashMap<String, CellValue>>) -> usize {
        if !self.editable || rows.is_empty() {
            return 0;
        }
        self.push_undo();
        let count = rows.len();
        for map in rows {
            let normalized = if self.columns.is_empty() {
                map
            } else {
                let mut norm = HashMap::with_capacity(map.len());
                for (raw_key, val) in map {
                    if let Some(col) = self
                        .columns
                        .iter()
                        .find(|c| c.name.eq_ignore_ascii_case(&raw_key))
                    {
                        norm.insert(col.name.clone(), val);
                    } else {
                        norm.insert(raw_key, val);
                    }
                }
                norm
            };
            self.inserts.push(PendingInsertRow {
                client_id: Uuid::new_v4().to_string(),
                values: normalized,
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
            self.prune_validation_errors();
            return true;
        }
        let existing_idx = visual_row - self.inserts.len();
        if existing_idx >= self.rows.len() {
            return false;
        }
        if !self.deletes.remove(&existing_idx) {
            self.deletes.insert(existing_idx);
        }
        self.prune_validation_errors();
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

    fn eligible_batch_targets(&self) -> (Vec<usize>, HashSet<String>) {
        let mut existing = Vec::new();
        let mut inserts = HashSet::new();
        for key in &self.selected_rows {
            match key {
                RowKey::Inserted(id) => {
                    if self.inserts.iter().any(|r| &r.client_id == id) {
                        inserts.insert(id.clone());
                    }
                }
                RowKey::Existing(idx) => {
                    if *idx < self.rows.len() && !self.deletes.contains(idx) {
                        existing.push(*idx);
                    }
                }
            }
        }
        (existing, inserts)
    }

    fn apply_batch_value_unchecked(
        &mut self,
        col_idx: usize,
        canonical: &str,
        value: CellValue,
        existing_targets: &[usize],
        insert_targets: &HashSet<String>,
    ) -> usize {
        self.push_undo();
        let mut changed = 0;
        for &idx in existing_targets {
            let Some(row) = self.rows.get(idx) else {
                continue;
            };
            if row.get(col_idx).unwrap_or(&CellValue::Null) == &value {
                if let Some(entry) = self.updates.get_mut(&idx) {
                    entry.remove(canonical);
                    if entry.is_empty() {
                        self.updates.remove(&idx);
                    }
                }
            } else {
                self.updates
                    .entry(idx)
                    .or_default()
                    .insert(canonical.to_string(), value.clone());
            }
            self.validation_errors
                .remove(&(RowKey::Existing(idx), col_idx));
            changed += 1;
        }
        if !insert_targets.is_empty() {
            for row in &mut self.inserts {
                if insert_targets.contains(&row.client_id) {
                    row.values.insert(canonical.to_string(), value.clone());
                    self.validation_errors
                        .remove(&(RowKey::Inserted(row.client_id.clone()), col_idx));
                    changed += 1;
                }
            }
        }
        changed
    }

    /// Batch-update a single non-PK column across all non-deleted selected rows (capped at 1000 cells).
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
        if self.is_primary_key_column(&canonical) || is_generated_column(&self.columns[col_idx]) {
            return 0;
        }
        let (existing_targets, insert_targets) = self.eligible_batch_targets();
        let total = existing_targets.len() + insert_targets.len();
        if total == 0 || total > MAX_BATCH_EDIT_CELLS {
            return 0;
        }
        self.apply_batch_value_unchecked(
            col_idx,
            &canonical,
            value,
            &existing_targets,
            &insert_targets,
        )
    }

    /// Strictly parse & validate a batch-bar raw text input against column metadata and guardrails
    /// (forbids PK columns, skips deleted rows, enforces 1000-cell cap, parses typed values).
    pub fn batch_update_column_from_input(
        &mut self,
        col_name: &str,
        raw: &str,
    ) -> Result<usize, String> {
        let locale = current_locale();
        if !self.editable || self.selected_rows.is_empty() {
            return Ok(0);
        }
        let Some(col_idx) = self
            .columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(col_name))
        else {
            return Ok(0);
        };
        let col = self.columns[col_idx].clone();
        if self.is_primary_key_column(&col.name) {
            return Err(EditableTableMsg::BatchErrPrimaryKeyForbidden
                .get(locale)
                .into());
        }
        if is_generated_column(&col) {
            return Err(EditableTableMsg::BatchErrGeneratedColumnForbidden
                .get(locale)
                .into());
        }
        let (existing_targets, insert_targets) = self.eligible_batch_targets();
        let total = existing_targets.len() + insert_targets.len();
        if total == 0 {
            return Err(EditableTableMsg::BatchErrNoEligibleRows.get(locale).into());
        }
        if total > MAX_BATCH_EDIT_CELLS {
            return Err(format_batch_limit_exceeded(
                total,
                MAX_BATCH_EDIT_CELLS,
                locale,
            ));
        }
        // Validate against the stricter constraint (existing rows cannot fall back to DEFAULT/AI).
        let is_insert_only = existing_targets.is_empty();
        let typed = parse_typed_cell_input(raw, &col, self.db_type, is_insert_only)?;
        Ok(self.apply_batch_value_unchecked(
            col_idx,
            &col.name,
            typed,
            &existing_targets,
            &insert_targets,
        ))
    }

    /// Strictly validate and apply an explicit `CellValue` (e.g. `NULL` or `""`) in batch mode.
    pub fn batch_set_column_value(
        &mut self,
        col_name: &str,
        value: CellValue,
    ) -> Result<usize, String> {
        let locale = current_locale();
        if !self.editable || self.selected_rows.is_empty() {
            return Ok(0);
        }
        let Some(col_idx) = self
            .columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(col_name))
        else {
            return Ok(0);
        };
        let col = self.columns[col_idx].clone();
        if self.is_primary_key_column(&col.name) {
            return Err(EditableTableMsg::BatchErrPrimaryKeyForbidden
                .get(locale)
                .into());
        }
        if is_generated_column(&col) {
            return Err(EditableTableMsg::BatchErrGeneratedColumnForbidden
                .get(locale)
                .into());
        }
        let (existing_targets, insert_targets) = self.eligible_batch_targets();
        let total = existing_targets.len() + insert_targets.len();
        if total == 0 {
            return Err(EditableTableMsg::BatchErrNoEligibleRows.get(locale).into());
        }
        if total > MAX_BATCH_EDIT_CELLS {
            return Err(format_batch_limit_exceeded(
                total,
                MAX_BATCH_EDIT_CELLS,
                locale,
            ));
        }
        if matches!(&value, CellValue::String(s) if s.is_empty())
            && !supports_empty_string_value(&col.type_name)
        {
            return Err(EditableTableMsg::BatchErrEmptyStringForbidden
                .get(locale)
                .into());
        }
        let is_insert_only = existing_targets.is_empty();
        validate_cell_value(&col, &value, self.db_type, is_insert_only)?;
        Ok(self.apply_batch_value_unchecked(
            col_idx,
            &col.name,
            value,
            &existing_targets,
            &insert_targets,
        ))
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
        self.prune_validation_errors();
        count
    }

    /// Duplicate all selected rows into staged pending inserts (clearing BOTH auto-increment
    /// and non-auto-increment primary key columns to avoid PK collisions — UI-14).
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
                if is_generated_column(col) {
                    continue;
                }
                if col.auto_increment || self.is_primary_key_column(&col.name) {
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
    /// Populates `self.validation_errors` (keyed by stable `RowKey`) and returns visual violations.
    pub fn validate_staged(&mut self) -> Vec<((usize, usize), String)> {
        self.validation_errors.clear();
        let insert_count = self.inserts.len();
        let db_type = self.db_type;

        for ins in &self.inserts {
            let row_key = RowKey::Inserted(ins.client_id.clone());
            for (c_idx, col) in self.columns.iter().enumerate() {
                let val = lookup_map_ci(&ins.values, &col.name).unwrap_or(&CellValue::Null);
                if (col.auto_increment || col.default_value.is_some() || is_generated_column(col))
                    && val.is_null()
                {
                    continue;
                }
                if let Err(msg) = validate_cell_value(col, val, db_type, true) {
                    self.validation_errors.insert((row_key.clone(), c_idx), msg);
                }
            }
        }

        for (&row_idx, modified) in &self.updates {
            if self.deletes.contains(&row_idx) || row_idx >= self.rows.len() {
                continue;
            }
            let row_key = RowKey::Existing(row_idx);
            for (c_idx, col) in self.columns.iter().enumerate() {
                if let Some(val) = modified.get(&col.name)
                    && let Err(msg) = validate_cell_value(col, val, db_type, false)
                {
                    self.validation_errors.insert((row_key.clone(), c_idx), msg);
                }
            }
        }

        let _ = insert_count;
        let mut list: Vec<((usize, usize), String)> = self
            .validation_errors
            .iter()
            .filter_map(|((key, c_idx), msg)| {
                let visual_row = self.visual_row_for_key(key)?;
                Some(((visual_row, *c_idx), msg.clone()))
            })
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
        let locale = current_locale();
        if let Some((r, c, msg)) = self.first_validation_error_visual() {
            let col_name = self
                .columns
                .get(c)
                .map(|col| col.name.as_str())
                .unwrap_or("?");
            return Err(ZqlError::bad_request(format_row_col_validation_err(
                r + 1,
                col_name,
                &msg,
                locale,
            )));
        }
        // Also validate staged rows on the fly so invalid NULLs/types can never slip through
        for (i_idx, ins) in self.inserts.iter().enumerate() {
            for col in &self.columns {
                let val = lookup_map_ci(&ins.values, &col.name).unwrap_or(&CellValue::Null);
                if (col.auto_increment || col.default_value.is_some() || is_generated_column(col))
                    && val.is_null()
                {
                    continue;
                }
                if let Err(msg) = validate_cell_value(col, val, self.db_type, true) {
                    return Err(ZqlError::bad_request(format_insert_row_col_validation_err(
                        i_idx + 1,
                        &col.name,
                        &msg,
                        locale,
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
                    return Err(ZqlError::bad_request(format_update_row_col_validation_err(
                        self.inserts.len() + row_idx + 1,
                        &col.name,
                        &msg,
                        locale,
                    )));
                }
            }
        }
        let mut inserts = Vec::with_capacity(self.inserts.len());
        for ins in &self.inserts {
            let mut clean = HashMap::new();
            for col in &self.columns {
                if let Some(val) = lookup_map_ci(&ins.values, &col.name) {
                    // Omit auto-increment, DEFAULT, or generated columns left unset/NULL so the
                    // database evaluates native expressions (P1-02 / #07).
                    if (col.auto_increment
                        || col.default_value.is_some()
                        || is_generated_column(col))
                        && val.is_null()
                    {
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
                return Err(ZqlError::bad_request(
                    EditableTableMsg::ErrMissingLocatorUpdate.get(locale),
                ));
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
                return Err(ZqlError::bad_request(
                    EditableTableMsg::ErrMissingLocatorDelete.get(locale),
                ));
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
    ///   so subsequent optimistic concurrency checks pass while keeping user's staged `updates` or `deletes`.
    /// - `latest == None` & row was marked for `DELETE` (`self.deletes.contains(&row_idx)`):
    ///   remote deletion already satisfies the user's delete intent — clears pending delete/update
    ///   and NEVER converts it into a `PendingInsertRow` (P2-03).
    /// - `keep_mine == true` & `latest == None` (for an edited row): target row was deleted in DB;
    ///   converts the user's merged row into a staged `PendingInsertRow` and drops the stale update.
    /// - `keep_mine == false`: updates `rows[row_idx]` to `latest` and clears staged update/delete
    ///   for that row ("Take Latest").
    pub fn resolve_conflict(
        &mut self,
        row_idx: usize,
        latest: Option<&HashMap<String, CellValue>>,
        keep_mine: bool,
    ) {
        self.page_version = self.page_version.wrapping_add(1);
        self.push_undo();
        let is_pending_delete = self.deletes.contains(&row_idx);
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
        } else if is_pending_delete {
            // Row was already deleted remotely and user wanted to delete it: deletion is achieved.
            self.updates.remove(&row_idx);
            self.deletes.remove(&row_idx);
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
        self.prune_validation_errors();
    }
}

/// Validate a typed `CellValue` against column data type and `NOT NULL` constraint.
pub fn validate_cell_value(
    col: &ColumnInfo,
    val: &CellValue,
    db_type: DbType,
    is_insert: bool,
) -> Result<(), String> {
    let locale = current_locale();
    let treated_as_null = match val {
        CellValue::Null => true,
        CellValue::String(s) if s.is_empty() && is_oracle_empty_string_dialect(db_type) => true,
        _ => false,
    };
    if is_generated_column(col) {
        if treated_as_null && is_insert {
            return Ok(());
        }
        return Err(EditableTableMsg::BatchErrGeneratedColumnForbidden
            .get(locale)
            .into());
    }
    if treated_as_null {
        let has_fallback = is_insert && (col.auto_increment || col.default_value.is_some());
        if !col.nullable && !has_fallback {
            return Err(format_col_not_null_err(&col.name, locale));
        }
        return Ok(());
    }

    let ty = col.type_name.trim().to_ascii_uppercase();
    let base_ty = ty.split('(').next().unwrap_or(&ty).trim();

    if matches!(val, CellValue::String(s) if s.is_empty())
        && !supports_empty_string_value(&col.type_name)
    {
        return Err(format_col_non_char_empty_err(
            &col.name,
            &col.type_name,
            locale,
        ));
    }

    if is_unsigned_integer_column_type(&ty, base_ty) {
        match val {
            CellValue::Int(n) if *n >= 0 => return Ok(()),
            CellValue::String(s) if s.trim().parse::<u64>().is_ok() => return Ok(()),
            other => {
                return Err(format_col_uint_err(
                    &col.name,
                    &col.type_name,
                    &other.to_string(),
                    locale,
                ));
            }
        }
    }

    if is_integer_column_type(base_ty) {
        match val {
            CellValue::Int(_) => return Ok(()),
            CellValue::String(s) if s.trim().parse::<i64>().is_ok() => return Ok(()),
            other => {
                return Err(format_col_int_err(
                    &col.name,
                    &col.type_name,
                    &other.to_string(),
                    locale,
                ));
            }
        }
    }

    if is_decimal_column_type(base_ty) {
        match val {
            CellValue::Int(_) => return Ok(()),
            CellValue::Float(f) if f.is_finite() => return Ok(()),
            CellValue::String(s) if is_valid_decimal_literal(s.trim()) => return Ok(()),
            other => {
                return Err(format_col_num_err(
                    &col.name,
                    &col.type_name,
                    &other.to_string(),
                    locale,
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
                return Err(format_col_num_err(
                    &col.name,
                    &col.type_name,
                    &other.to_string(),
                    locale,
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
                return Err(format_col_bool_err(
                    &col.name,
                    &col.type_name,
                    &other.to_string(),
                    locale,
                ));
            }
        }
    }

    if is_json_column_type(base_ty)
        && let CellValue::String(s) = val
        && serde_json::from_str::<Box<serde_json::value::RawValue>>(s.trim()).is_err()
    {
        return Err(format_col_json_err(&col.name, &col.type_name, locale));
    }

    if is_date_column_type(base_ty)
        && let CellValue::String(s) = val
        && !is_valid_sql_date(s.trim())
    {
        return Err(format_col_date_err(&col.name, &col.type_name, locale));
    }

    if is_datetime_column_type(base_ty)
        && let CellValue::String(s) = val
        && !is_valid_sql_datetime(s.trim())
    {
        return Err(format_col_datetime_err(&col.name, &col.type_name, locale));
    }

    Ok(())
}

/// Validate strict SQL decimal literal syntax (arbitrary precision, no NaN/Inf).
pub fn is_valid_decimal_literal(s: &str) -> bool {
    let body = s
        .strip_prefix('+')
        .or_else(|| s.strip_prefix('-'))
        .unwrap_or(s);
    if body.is_empty() {
        return false;
    }
    let (mantissa, exp) = match body.find(['e', 'E']) {
        Some(pos) => (&body[..pos], Some(&body[pos + 1..])),
        None => (body, None),
    };
    let (int_part, frac_part) = match mantissa.split_once('.') {
        Some((a, b)) => (a, b),
        None => (mantissa, ""),
    };
    if (int_part.is_empty() && frac_part.is_empty())
        || !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return false;
    }
    if let Some(e) = exp {
        let e_digits = e
            .strip_prefix('+')
            .or_else(|| e.strip_prefix('-'))
            .unwrap_or(e);
        if e_digits.is_empty() || !e_digits.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    true
}

fn is_unsigned_integer_column_type(ty_upper: &str, base_ty: &str) -> bool {
    matches!(base_ty, "UINT8" | "UINT16" | "UINT32" | "UINT64")
        || (is_integer_column_type(base_ty) && ty_upper.contains("UNSIGNED"))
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

fn is_decimal_column_type(base_ty: &str) -> bool {
    base_ty.contains("DECIMAL")
        || base_ty.contains("NUMERIC")
        || matches!(base_ty, "DEC" | "FIXED" | "MONEY" | "SMALLMONEY" | "NUMBER")
}

fn is_float_column_type(base_ty: &str) -> bool {
    base_ty.contains("FLOAT") || base_ty.contains("DOUBLE") || base_ty.contains("REAL")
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

fn is_binary_column_type(base_ty: &str) -> bool {
    base_ty.contains("BLOB")
        || base_ty == "BYTEA"
        || base_ty.contains("BINARY")
        || base_ty == "RAW"
        || base_ty == "LONG RAW"
        || base_ty == "IMAGE"
}

/// Returns `true` when empty string `""` is meaningful for this column type (character/text/json/unknown).
/// Strict numeric, decimal, boolean, temporal, and binary columns reject `""`.
pub fn supports_empty_string_value(type_name: &str) -> bool {
    let ty = type_name.trim().to_ascii_uppercase();
    let base_ty = ty.split('(').next().unwrap_or(&ty).trim();
    if base_ty.is_empty() {
        return true;
    }
    !(is_integer_column_type(base_ty)
        || is_decimal_column_type(base_ty)
        || is_float_column_type(base_ty)
        || is_bool_column_type(base_ty)
        || is_date_column_type(base_ty)
        || is_datetime_column_type(base_ty)
        || is_binary_column_type(base_ty))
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

/// Parse & validate a raw user text string against `col` metadata (shared by inline edit,
/// cell editor modal, and batch column update). Preserves arbitrary-precision `DECIMAL`/`NUMERIC`/
/// `NUMBER`/`MONEY` as exact `CellValue::String` (P1-01) and supports full `u64` unsigned range.
pub fn parse_typed_cell_input(
    raw: &str,
    col: &ColumnInfo,
    db_type: DbType,
    is_insert: bool,
) -> Result<CellValue, String> {
    let trimmed = raw.trim();
    let ty_upper = col.type_name.trim().to_ascii_uppercase();
    let base_ty = ty_upper.split('(').next().unwrap_or(&ty_upper).trim();

    if trimmed.is_empty()
        && (is_integer_column_type(base_ty)
            || is_decimal_column_type(base_ty)
            || is_float_column_type(base_ty)
            || is_bool_column_type(base_ty)
            || is_date_column_type(base_ty)
            || is_datetime_column_type(base_ty)
            || is_json_column_type(base_ty))
    {
        validate_cell_value(col, &CellValue::Null, db_type, is_insert)?;
        return Ok(CellValue::Null);
    }

    let locale = current_locale();
    let val = if is_unsigned_integer_column_type(&ty_upper, base_ty) {
        match trimmed.parse::<u64>() {
            Ok(n) if n <= i64::MAX as u64 => CellValue::Int(n as i64),
            Ok(_) => CellValue::from_string(trimmed),
            Err(_) => {
                return Err(format_col_uint_parse_err(
                    &col.name,
                    &col.type_name,
                    raw,
                    locale,
                ));
            }
        }
    } else if is_integer_column_type(base_ty) {
        match trimmed.parse::<i64>() {
            Ok(n) => CellValue::Int(n),
            Err(_) => {
                return Err(format_col_int_parse_err(
                    &col.name,
                    &col.type_name,
                    raw,
                    locale,
                ));
            }
        }
    } else if is_decimal_column_type(base_ty) {
        if is_valid_decimal_literal(trimmed) {
            // Preserve exact decimal text without IEEE 754 f64 precision loss (P1-01).
            CellValue::from_string(trimmed)
        } else {
            return Err(format_col_num_parse_err(
                &col.name,
                &col.type_name,
                raw,
                locale,
            ));
        }
    } else if is_float_column_type(base_ty) {
        match trimmed.parse::<f64>() {
            Ok(f) if f.is_finite() => CellValue::Float(f),
            _ => {
                return Err(format_col_num_parse_err(
                    &col.name,
                    &col.type_name,
                    raw,
                    locale,
                ));
            }
        }
    } else if is_bool_column_type(base_ty) {
        match trimmed.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "t" => CellValue::Bool(true),
            "false" | "0" | "no" | "f" => CellValue::Bool(false),
            _ => {
                return Err(format_col_bool_parse_err(
                    &col.name,
                    &col.type_name,
                    raw,
                    locale,
                ));
            }
        }
    } else {
        CellValue::from_string(raw)
    };

    validate_cell_value(col, &val, db_type, is_insert)?;
    Ok(val)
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
    let ty_upper = col.type_name.trim().to_ascii_uppercase();
    let base_ty = ty_upper.split('(').next().unwrap_or(&ty_upper).trim();
    if !base_ty.is_empty() {
        return parse_typed_cell_input(raw, col, db_type, is_insert).map(Some);
    }
    let trimmed = raw.trim();
    let locale = current_locale();
    let val = if matches!(original_val, CellValue::Int(_)) {
        match trimmed.parse::<i64>() {
            Ok(n) => CellValue::Int(n),
            Err(_) => {
                return Err(format_col_int_parse_err(
                    &col.name,
                    &col.type_name,
                    raw,
                    locale,
                ));
            }
        }
    } else if matches!(original_val, CellValue::Float(_)) {
        match trimmed.parse::<f64>() {
            Ok(f) if f.is_finite() => CellValue::Float(f),
            _ => {
                return Err(format_col_num_parse_err(
                    &col.name,
                    &col.type_name,
                    raw,
                    locale,
                ));
            }
        }
    } else if matches!(original_val, CellValue::Bool(_)) {
        match trimmed.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "t" => CellValue::Bool(true),
            "false" | "0" | "no" | "f" => CellValue::Bool(false),
            _ => {
                return Err(format_col_bool_parse_err(
                    &col.name,
                    &col.type_name,
                    raw,
                    locale,
                ));
            }
        }
    } else {
        CellValue::from_string(raw)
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
    let ty_upper = col_type.unwrap_or("").trim().to_ascii_uppercase();
    let base_ty = ty_upper.split('(').next().unwrap_or(&ty_upper).trim();
    if is_decimal_column_type(base_ty) {
        return Some(CellValue::from_string(trimmed));
    }
    if is_unsigned_integer_column_type(&ty_upper, base_ty) {
        if let Ok(n) = trimmed.parse::<u64>() {
            return Some(if n <= i64::MAX as u64 {
                CellValue::Int(n as i64)
            } else {
                CellValue::from_string(trimmed)
            });
        }
        return Some(CellValue::from_string(raw));
    }
    let is_int_type = matches!(original_val, CellValue::Int(_)) || is_integer_column_type(base_ty);
    let is_float_type =
        matches!(original_val, CellValue::Float(_)) || is_float_column_type(base_ty);
    let is_bool_type = matches!(original_val, CellValue::Bool(_)) || is_bool_column_type(base_ty);

    if is_int_type && let Ok(n) = trimmed.parse::<i64>() {
        return Some(CellValue::Int(n));
    }
    if is_float_type
        && let Ok(f) = trimmed.parse::<f64>()
        && f.is_finite()
    {
        return Some(CellValue::Float(f));
    }
    if is_bool_type {
        match trimmed.to_ascii_lowercase().as_str() {
            "true" | "1" => return Some(CellValue::Bool(true)),
            "false" | "0" => return Some(CellValue::Bool(false)),
            _ => {}
        }
    }
    Some(CellValue::from_string(raw))
}

/// Oracle-family databases treat empty string `""` identically to `NULL`.
pub fn is_oracle_empty_string_dialect(db_type: DbType) -> bool {
    db_type.is_oracle_family()
}

/// Format a cell for clipboard copy (preserves `""` vs `NULL`).
pub fn format_cell_copy(val: &CellValue) -> String {
    match val {
        CellValue::Null => "NULL".to_string(),
        CellValue::String(s) => s.to_string(),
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

/// Format a row as a standalone `INSERT INTO ... VALUES (...)` SQL statement using dialect-safe
/// identifier quoting and literal escaping (`format_sql_inserts_quoted` — UI-11 / P3-01).
pub fn format_row_insert_sql_for_db(
    db_type: Option<DbType>,
    schema: Option<&str>,
    table: &str,
    columns: &[ColumnInfo],
    values: &[CellValue],
) -> String {
    let quote_seg = |seg: &str| format!("\"{}\"", seg.replace('"', "\"\""));
    let qualified_quoted = match schema.filter(|s| !s.is_empty()) {
        Some(sc) => format!("{}.{}", quote_seg(sc), quote_seg(table)),
        None => quote_seg(table),
    };
    let result_cols: Vec<ResultColumn> = columns
        .iter()
        .map(|c| ResultColumn {
            key: c.name.clone(),
            label: c.name.clone(),
            type_name: Some(c.type_name.clone()),
            nullable: c.nullable,
            ..Default::default()
        })
        .collect();
    let row_slice = [values.to_vec()];
    format_sql_inserts_quoted(db_type, &qualified_quoted, &result_cols, &row_slice)
        .trim_end_matches('\n')
        .to_string()
}

/// Format a row as a standalone `INSERT INTO ... VALUES (...)` SQL statement (ANSI quoting fallback).
pub fn format_row_insert_sql(
    schema: Option<&str>,
    table: &str,
    columns: &[ColumnInfo],
    values: &[CellValue],
) -> String {
    format_row_insert_sql_for_db(None, schema, table, columns, values)
}

/// Look up outbound FK metadata matching a column name (case-insensitive).
pub fn find_foreign_key_for_column<'a>(
    fks: &'a [ForeignKeyInfo],
    col_name: &str,
) -> Option<&'a ForeignKeyInfo> {
    fks.iter()
        .find(|fk| fk.column.eq_ignore_ascii_case(col_name))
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
    let locale = current_locale();
    if bytes.len() > SMALL_IMPORT_STAGE_LIMIT_BYTES {
        return Err(ZqlError::bad_request(
            EditableTableMsg::ErrCsvTooLarge.get(locale),
        ));
    }
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let mut rdr = csv::ReaderBuilder::new().from_reader(slice);
    let headers: Vec<String> = rdr
        .headers()
        .map_err(|e| ZqlError::bad_request(format_csv_header_err(&e.to_string(), locale)))?
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    let mut out = Vec::new();
    for rec in rdr.records() {
        let record =
            rec.map_err(|e| ZqlError::bad_request(format_csv_row_err(&e.to_string(), locale)))?;
        let mut map = HashMap::new();
        for (i, h) in headers.iter().enumerate() {
            let val = record
                .get(i)
                .map(|s| {
                    if s.is_empty() {
                        CellValue::Null
                    } else {
                        CellValue::from_string(s)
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
/// Uses `serde_json::value::RawValue` and shares `json_raw_value_to_cell` with direct import
/// so unsigned / large integers (> i64::MAX) never suffer silent IEEE-754 f64 precision loss.
pub fn parse_small_json_for_staging(bytes: &[u8]) -> ZqlResult<Vec<HashMap<String, CellValue>>> {
    let locale = current_locale();
    if bytes.len() > SMALL_IMPORT_STAGE_LIMIT_BYTES {
        return Err(ZqlError::bad_request(
            EditableTableMsg::ErrJsonTooLarge.get(locale),
        ));
    }
    let root: Box<serde_json::value::RawValue> = serde_json::from_slice(bytes)
        .map_err(|e| ZqlError::bad_request(format_json_parse_err(&e.to_string(), locale)))?;
    if !root.get().trim_start().starts_with('[') {
        return Err(ZqlError::bad_request(
            EditableTableMsg::ErrJsonNotArray.get(locale),
        ));
    }
    let arr: Vec<Box<serde_json::value::RawValue>> = serde_json::from_str(root.get())
        .map_err(|e| ZqlError::bad_request(format_json_parse_err(&e.to_string(), locale)))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if !item.get().trim_start().starts_with('{') {
            continue;
        }
        let obj: std::collections::BTreeMap<String, Box<serde_json::value::RawValue>> =
            serde_json::from_str(item.get()).map_err(|e| {
                ZqlError::bad_request(format_json_parse_err(&e.to_string(), locale))
            })?;
        let mut map = HashMap::with_capacity(obj.len());
        for (k, raw) in obj {
            let cell = json_raw_value_to_cell(&raw)?;
            map.insert(k, cell);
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
    pub supports_empty: bool,
    pub initial_text: String,
    pub original_val: CellValue,
    pub json_mode: bool,
    pub json_error: Option<String>,
    pub editor: Entity<EditorState>,
}

/// State for the side-by-side optimistic concurrency conflict resolution modal.
#[derive(Clone, Debug)]
pub struct ConflictModalState {
    pub row_idx: usize,
    pub row_locator: String,
    pub is_delete: bool,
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
    pub locale: Locale,
    pub editing_cell: Option<(usize, usize)>,
    pub inline_input: Entity<InputState>,
    parent: gpui_kit::WeakEntity<EditableTableView>,
}

fn is_uuid_like_str(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b[8] == b'-'
        && b[13] == b'-'
        && b[18] == b'-'
        && b[23] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| matches!(i, 8 | 13 | 18 | 23) || c.is_ascii_hexdigit())
}

/// 使用预计算的列语义大类与展示切片分类单元格着色、等宽字体与右对齐，消除热路径 `to_ascii_uppercase()` 分配。
fn classify_cell_semantic_style_with_hint(
    val: &CellValue,
    display_str: &str,
    hint: EditableColumnSemantic,
    tokens: &ThemeTokens,
) -> (u32, bool, bool) {
    if matches!(val, CellValue::Int(_) | CellValue::Float(_)) {
        return (tokens.code_number, true, true);
    }
    match hint {
        EditableColumnSemantic::Numeric => return (tokens.code_number, true, true),
        EditableColumnSemantic::Temporal => return (tokens.data_temporal, true, false),
        EditableColumnSemantic::Json => return (tokens.data_json, true, false),
        EditableColumnSemantic::Uuid => return (tokens.data_uuid, true, false),
        EditableColumnSemantic::Plain => {}
    }
    if matches!(val, CellValue::String(_)) {
        let t = display_str.trim();
        if is_uuid_like_str(t) {
            return (tokens.data_uuid, true, false);
        }
        if ((t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')))
            && t.len() >= 2
        {
            return (tokens.data_json, true, false);
        }
        if t.len() >= 10 && t.len() <= 35 && is_valid_sql_datetime(t) {
            return (tokens.data_temporal, true, false);
        }
    }
    (tokens.text, false, false)
}

impl EditableTableDelegate {
    fn data_col_idx(col_ix: usize) -> Option<usize> {
        col_ix.checked_sub(1)
    }
}

/// Abbreviate verbose SQL column types (`NUMERIC(12, 2)` -> `num`, `TIMESTAMPTZ` -> `ts`,
/// `VARCHAR(255)` -> `text`, `INTEGER` -> `int`) so `28px` data-grid headers preserve room for column names.
pub(crate) fn compact_grid_type_tag(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let up = trimmed.to_ascii_uppercase();
    if up.ends_with("[]") || up.starts_with("ARRAY") {
        return "arr".to_string();
    }
    if up.starts_with("JSONB") {
        return "jsonb".to_string();
    }
    if up.contains("JSON") {
        return "json".to_string();
    }
    if up.contains("UUID") {
        return "uuid".to_string();
    }
    if up.contains("XML") {
        return "xml".to_string();
    }
    if up.starts_with("BOOL") || up == "BIT" || up == "BIT(1)" {
        return "bool".to_string();
    }
    if up.starts_with("BIGINT") || up == "INT8" || up == "BIGSERIAL" {
        return "int8".to_string();
    }
    if up.starts_with("SMALLINT") || up.starts_with("TINYINT") || up == "INT2" || up == "INT1" {
        return "int2".to_string();
    }
    if up.starts_with("INT") || up == "MEDIUMINT" || up == "SERIAL" {
        return "int".to_string();
    }
    if up.starts_with("NUMERIC")
        || up.starts_with("DECIMAL")
        || up.starts_with("DEC")
        || up.starts_with("NUMBER")
        || up == "MONEY"
    {
        return "num".to_string();
    }
    if up.starts_with("DOUBLE")
        || up.starts_with("FLOAT")
        || up.starts_with("REAL")
        || up.starts_with("BINARY_FLOAT")
        || up.starts_with("BINARY_DOUBLE")
    {
        return "float".to_string();
    }
    if up.starts_with("TIMESTAMP") || up.starts_with("DATETIME") || up == "SMALLDATETIME" {
        return "ts".to_string();
    }
    if up == "DATE" {
        return "date".to_string();
    }
    if up.starts_with("TIME") {
        return "time".to_string();
    }
    if up.starts_with("INTERVAL") {
        return "intv".to_string();
    }
    if up.contains("BLOB")
        || up.starts_with("BYTEA")
        || up.starts_with("VARBINARY")
        || up.starts_with("BINARY")
        || up.starts_with("RAW")
    {
        return "blob".to_string();
    }
    if up.contains("TEXT")
        || up.contains("VARCHAR")
        || up.starts_with("CHARACTER VARYING")
        || up.contains("CLOB")
    {
        return "text".to_string();
    }
    if up.starts_with("CHAR") || up.starts_with("NCHAR") {
        return "char".to_string();
    }
    let base = trimmed
        .split(['(', ' '])
        .next()
        .unwrap_or(trimmed)
        .to_ascii_lowercase();
    if base.chars().count() > 6 {
        base.chars().take(6).collect()
    } else {
        base
    }
}

/// Build the full hover tooltip summarizing column name, raw SQL type, PK/FK target, nullability,
/// auto-increment, default expression, and remarks.
pub(crate) fn format_column_header_tooltip(
    col: &ColumnInfo,
    fk: Option<&ForeignKeyInfo>,
) -> String {
    let mut parts = vec![col.name.clone()];
    if !col.type_name.trim().is_empty() {
        parts.push(col.type_name.trim().to_string());
    }
    if col.primary_key {
        parts.push("PK".to_string());
    }
    if let Some(fk_info) = fk {
        let target = match fk_info.referenced_schema.as_deref() {
            Some(s) if !s.is_empty() => format!(
                "FK → {}.{}.{}",
                s, fk_info.referenced_table, fk_info.referenced_column
            ),
            _ => format!(
                "FK → {}.{}",
                fk_info.referenced_table, fk_info.referenced_column
            ),
        };
        parts.push(target);
    }
    if !col.nullable {
        parts.push("NOT NULL".to_string());
    }
    if col.auto_increment {
        parts.push("AUTO_INCREMENT".to_string());
    }
    if let Some(def) = col
        .default_value
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("DEFAULT {def}"));
    }
    if let Some(rem) = col
        .remarks
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        parts.push(rem.to_string());
    }
    parts.join(" · ")
}

/// Estimate an adaptive initial column width (`144px..=280px`) from column name length, `PK`/`FK`
/// badges, NOT NULL marker, compact type tag, and `DataTable` sort icon reserve so common `10~18`
/// character column names never start truncated.
pub(crate) fn estimate_grid_column_width(col: &ColumnInfo, is_fk: bool) -> f32 {
    let name_px: f32 = col
        .name
        .chars()
        .map(|ch| if ch.is_ascii() { 8.4 } else { 14.0 })
        .sum::<f32>()
        + 14.0;
    let name_budget = name_px.max(48.0);
    let pad_and_sort = SPACE_MD + SPACE_XS + 24.0;
    let pk_px = if col.primary_key { 28.0 } else { 0.0 };
    let fk_px = if is_fk { 28.0 } else { 0.0 };
    let nn_px = if !col.nullable && !col.primary_key {
        10.0
    } else {
        0.0
    };
    let short_ty = compact_grid_type_tag(&col.type_name);
    let ty_px = if short_ty.is_empty() {
        0.0
    } else {
        short_ty.chars().count() as f32 * 7.0 + 14.0
    };
    (pad_and_sort + pk_px + fk_px + nn_px + name_budget + ty_px).clamp(144.0, 280.0)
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
                .width(px(54.0))
                .min_width(px(48.0))
                .max_width(px(80.0))
                .p_0()
                .resizable(false)
                .movable(false)
                .selectable(false)
                .fixed_left();
        }
        let Some(data_idx) = Self::data_col_idx(col_ix) else {
            return Column::new("?", "?").p_0();
        };
        let Some(col) = self.store.columns.get(data_idx) else {
            return Column::new("?", "?").p_0();
        };
        let is_fk = self
            .store
            .col_meta
            .get(data_idx)
            .and_then(|m| m.fk_index)
            .is_some();
        let init_w = estimate_grid_column_width(col, is_fk);
        Column::new(col.name.clone(), col.name.clone())
            .width(px(init_w))
            .min_width(px(96.0))
            .max_width(px(520.0))
            .p_0()
            .sortable()
            .resizable(true)
            .selectable(true)
    }

    fn render_tr(
        &mut self,
        row_ix: usize,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> Stateful<gpui_kit::Div> {
        let mut tr = div()
            .id(("et-row", row_ix))
            .group(gpui_kit::SharedString::from(format!("et-tr-{row_ix}")));
        if self.store.is_row_deleted(row_ix) {
            tr = tr.bg(ThemeTokens::color(self.tokens.row_delete_bg));
        } else if self.store.is_row_inserted(row_ix) {
            tr = tr.bg(ThemeTokens::color(self.tokens.row_insert_bg));
        } else if self.store.is_row_modified(row_ix) {
            tr = tr.bg(ThemeTokens::color_alpha(
                self.tokens.row_update_bg,
                if self.tokens.mode.is_dark() {
                    0.34
                } else {
                    0.40
                },
            ));
        }
        tr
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
            let sel_count = self.store.selected_rows.len();
            let all_sel = total > 0 && sel_count == total;
            let partial_sel = sel_count > 0 && !all_sel;
            let active_box = all_sel || partial_sel;
            let parent = self.parent.clone();
            let th_group = gpui_kit::SharedString::from("et-th-0");
            let root = div()
                .id("et-select-all-th")
                .group(th_group.clone())
                .relative()
                .w(px(54.0))
                .h_full()
                .mr(px(-8.0))
                .flex_shrink_0()
                .px(px(SPACE_SM))
                .flex()
                .items_center()
                .justify_end()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    let _ = parent.update(cx, |view, cx| view.toggle_select_all(cx));
                });
            if active_box {
                return root
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .w(px(ICON_SM))
                                    .h(px(ICON_SM))
                                    .flex_shrink_0()
                                    .rounded(ThemeTokens::radius_xs())
                                    .bg(ThemeTokens::color(tokens.primary))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(if all_sel {
                                            IconName::Check
                                        } else {
                                            IconName::Minus
                                        })
                                        .size(px(ICON_XS))
                                        .text_color(
                                            ThemeTokens::color(tokens.primary_foreground()),
                                        ),
                                    ),
                            ),
                    )
                    .into_any_element();
            }
            return root
                .child(
                    div()
                        .text_size(px(FONT_SM))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(ThemeTokens::color(tokens.line_number))
                        .group_hover(th_group.clone(), |s| s.opacity(0.0))
                        .child("#"),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.0)
                        .group_hover(th_group, |s| s.opacity(1.0))
                        .child(
                            div()
                                .w(px(ICON_SM))
                                .h(px(ICON_SM))
                                .rounded(ThemeTokens::radius_xs())
                                .border_1()
                                .border_color(ThemeTokens::color(tokens.border_strong))
                                .bg(ThemeTokens::color(tokens.surface_raised)),
                        ),
                )
                .into_any_element();
        }
        let Some(data_idx) = Self::data_col_idx(col_ix) else {
            return div().into_any_element();
        };
        let Some(col) = self.store.columns.get(data_idx) else {
            return div().into_any_element();
        };
        let fk_info = self
            .store
            .col_meta
            .get(data_idx)
            .and_then(|m| m.fk_index)
            .and_then(|idx| self.store.foreign_keys.get(idx));
        let is_fk = fk_info.is_some();
        let tip_text = format_column_header_tooltip(col, fk_info);
        // Header follows the cells: numeric columns are right-aligned.
        let align_right = self
            .store
            .col_meta
            .get(data_idx)
            .is_some_and(|m| m.semantic == EditableColumnSemantic::Numeric)
            || zql_ui_shell::column_values_align_right(
                (0..self.store.rows.len())
                    .filter_map(|r| self.store.rows.get(r).and_then(|row| row.get(data_idx))),
            );

        let mut name_group = div()
            .flex_1()
            .min_w(px(48.0))
            .flex()
            .items_center()
            .gap(px(2.0))
            .overflow_hidden()
            .when(align_right, |d| d.justify_end())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(FONT_SM))
                    .font_weight(gpui_kit::FontWeight::MEDIUM)
                    .text_color(ThemeTokens::color(tokens.text))
                    .child(col.name.clone()),
            );
        if !col.nullable && !col.primary_key {
            name_group = name_group.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(FONT_XS))
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .text_color(ThemeTokens::color(tokens.danger))
                    .child("*"),
            );
        }

        let mut header = div()
            .id(("et-col-th", col_ix))
            .w_full()
            .h_full()
            .min_w_0()
            .pl(px(SPACE_MD))
            .pr(px(SPACE_SM))
            .border_r_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .gap(px(SPACE_XS))
            .overflow_hidden()
            .tooltip(move |window, cx| Tooltip::new(tip_text.clone()).build(window, cx));
        if col.primary_key {
            header = header.child(key_badge("PK", &tokens));
        }
        if is_fk {
            header = header.child(key_badge("FK", &tokens));
        }
        header = header.child(name_group);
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
                ("", tokens.text_disabled)
            };
            let parent = self.parent.clone();
            let tr_group = gpui_kit::SharedString::from(format!("et-tr-{row_ix}"));
            let mut row_lead = div()
                .id(("et-sel-cell", row_ix))
                .relative()
                .w_full()
                .h_full()
                .px(px(SPACE_SM))
                .border_r_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .justify_end()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                    let _ = parent.update(cx, |view, cx| view.toggle_select_row(row_ix, cx));
                });
            if is_inserted || is_deleted || is_modified || selected {
                let rail_color = if selected {
                    tokens.primary
                } else if is_inserted {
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
                        .w(px(2.5))
                        .bg(ThemeTokens::color(rail_color)),
                );
            }
            if selected {
                return row_lead
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .w(px(ICON_SM))
                                    .h(px(ICON_SM))
                                    .flex_shrink_0()
                                    .rounded(ThemeTokens::radius_xs())
                                    .bg(ThemeTokens::color(tokens.primary))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(IconName::Check).size(px(ICON_XS)).text_color(
                                            ThemeTokens::color(tokens.primary_foreground()),
                                        ),
                                    ),
                            ),
                    )
                    .into_any_element();
            }

            let resting_mark = if !badge.0.is_empty() {
                let (bfg, bbg, bborder) = tokens.badge_tint(badge.1);
                div()
                    .size(px(ICON_MD))
                    .rounded(ThemeTokens::radius_xs())
                    .bg(bbg)
                    .border_1()
                    .border_color(bborder)
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(active_mono_font())
                    .text_size(px(FONT_XS))
                    .line_height(px(ICON_MD))
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .text_color(bfg)
                    .group_hover(tr_group.clone(), |s| s.opacity(0.0))
                    .child(badge.0)
                    .into_any_element()
            } else {
                div()
                    .text_right()
                    .font_family(active_mono_font())
                    .text_size(px(FONT_XS))
                    .text_color(ThemeTokens::color(tokens.line_number))
                    .group_hover(tr_group.clone(), |s| s.opacity(0.0))
                    .child(format!("{}", row_ix + 1))
                    .into_any_element()
            };
            return row_lead
                .child(resting_mark)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(0.0)
                        .group_hover(tr_group, |s| s.opacity(1.0))
                        .child(
                            div()
                                .w(px(ICON_SM))
                                .h(px(ICON_SM))
                                .rounded(ThemeTokens::radius_xs())
                                .border_1()
                                .border_color(ThemeTokens::color(tokens.border_strong))
                                .bg(ThemeTokens::color(tokens.surface_raised)),
                        ),
                )
                .into_any_element();
        }

        let Some(data_idx) = Self::data_col_idx(col_ix) else {
            return div().into_any_element();
        };

        // Active inline editor (`CONTROL_SM = 24px` centered inside `ROW_GRID = 28px` cell)
        if self.editing_cell == Some((row_ix, data_idx)) {
            return div()
                .w_full()
                .h_full()
                .px(px(SPACE_2XS))
                .border_r_1()
                .border_color(ThemeTokens::color(tokens.border_subtle))
                .flex()
                .items_center()
                .child(Input::new(&self.inline_input).small().bordered(true))
                .into_any_element();
        }

        let val = self
            .store
            .cell_value_ref(row_ix, data_idx)
            .unwrap_or(&CellValue::Null);
        let dirty = self.store.is_cell_dirty(row_ix, data_idx);
        let invalid_err = self
            .store
            .validation_error_at(row_ix, data_idx)
            .map(ToString::to_string);
        let oracle_hint = self.store.is_oracle_empty_string_hint();
        let col_info = self.store.columns.get(data_idx);
        let col_generated = col_info.is_some_and(is_generated_column);
        let editable = self.store.editable && !is_deleted && !col_generated;
        let col_meta = self
            .store
            .col_meta
            .get(data_idx)
            .copied()
            .unwrap_or_default();
        let default_expr_hint = if is_inserted && val.is_null() {
            col_info
                .and_then(|c| c.default_value.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        } else {
            None
        };

        // Row-level insert/delete tints are painted seamlessly on `render_tr`; cell-level tints
        // emphasize validation errors or individually updated cells on existing rows.
        let is_cell_updated = dirty && !is_inserted && !is_deleted;
        let is_inserted_populated = is_inserted && !val.is_null();
        let cell_bg = if invalid_err.is_some() {
            Some(ThemeTokens::color_alpha(tokens.danger, 0.16))
        } else if is_cell_updated {
            Some(ThemeTokens::color(tokens.row_update_bg))
        } else {
            None
        };

        let value_node = match val {
            CellValue::Null => {
                if let Some(ref def_expr) = default_expr_hint {
                    div()
                        .max_w_full()
                        .truncate()
                        .px(px(SPACE_XS))
                        .py(px(1.0))
                        .rounded(ThemeTokens::radius_xs())
                        .bg(ThemeTokens::color(tokens.surface_inset))
                        .font_family(active_mono_font())
                        .italic()
                        .text_size(px(FONT_XS))
                        .text_color(ThemeTokens::color(tokens.text_muted))
                        .child(format_default_value_placeholder(def_expr))
                        .into_any_element()
                } else {
                    null_pill(dirty, &tokens).into_any_element()
                }
            }
            CellValue::String(s) if s.is_empty() => div()
                .px(px(SPACE_XS))
                .py(px(1.0))
                .rounded(ThemeTokens::radius_xs())
                .bg(ThemeTokens::color(tokens.surface_inset))
                .font_family(active_mono_font())
                .text_size(px(FONT_XS))
                .text_color(ThemeTokens::color(if dirty {
                    tokens.warning
                } else {
                    tokens.text_muted
                }))
                .child(if oracle_hint {
                    "\"\" (Oracle=NULL)"
                } else {
                    "\"\""
                })
                .into_any_element(),
            CellValue::Bool(b) if !is_deleted => {
                let label = if *b { "true" } else { "false" };
                if dirty {
                    let (fg, bg, _) = tokens.badge_tint(tokens.warning);
                    div()
                        .px(px(SPACE_XS + 1.0))
                        .py(px(1.0))
                        .rounded(ThemeTokens::radius_xs())
                        .bg(bg)
                        .font_family(active_mono_font())
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_size(px(FONT_XS))
                        .text_color(fg)
                        .child(label)
                        .into_any_element()
                } else {
                    div()
                        .font_family(active_mono_font())
                        .text_size(px(FONT_GRID))
                        .text_color(ThemeTokens::color(if *b {
                            tokens.text
                        } else {
                            tokens.text_muted
                        }))
                        .child(label)
                        .into_any_element()
                }
            }
            other => {
                // 单行网格缩略展示：安全按 UTF-8 字符上限截断并折叠换行/制表，完整原文保留供行内编辑、双击查看与复制。
                let display_cow = zql_ui_shell::format_cell_value_for_grid(other);
                let (sem_fg, use_mono, align_right) = classify_cell_semantic_style_with_hint(
                    other,
                    display_cow.as_ref(),
                    col_meta.semantic,
                    &tokens,
                );
                let mut el = div()
                    .w_full()
                    .truncate()
                    .text_size(px(FONT_GRID))
                    .text_color(ThemeTokens::color(if is_deleted {
                        tokens.danger
                    } else {
                        sem_fg
                    }));
                if use_mono {
                    el = el.font_family(active_mono_font());
                }
                if align_right {
                    el = el.text_right();
                }
                if is_deleted {
                    el = el.line_through();
                }
                el.child(display_cow.into_owned()).into_any_element()
            }
        };

        let parent_menu = self.parent.clone();
        let target = self.store.menu_row(row_ix);
        let col_name = col_info.map(|c| c.name.clone()).unwrap_or_default();
        let col_nullable = col_info.map(|c| c.nullable).unwrap_or(true);
        let col_supports_empty = col_info
            .map(|c| supports_empty_string_value(&c.type_name))
            .unwrap_or(true);
        let col_stride = self.store.columns.len().max(1);
        let cell_elem_idx = row_ix.saturating_mul(col_stride).saturating_add(data_idx);
        let mut cell = div()
            .id(("et-cell", cell_elem_idx))
            .relative()
            .w_full()
            .h_full()
            .px(px(SPACE_MD))
            .border_r_1()
            .border_color(ThemeTokens::color(tokens.border_subtle))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(SPACE_XS))
            .overflow_hidden()
            .child(value_node);

        if let Some(bg) = cell_bg {
            cell = cell.bg(bg);
        }

        // Crisp 5x5px top-right Dirty Corner Indicator (never collides with vertical grid borders)
        if invalid_err.is_some() {
            cell = cell
                .border_1()
                .border_color(ThemeTokens::color(tokens.danger))
                .child(
                    div()
                        .absolute()
                        .top(px(2.0))
                        .right(px(2.0))
                        .size(px(5.0))
                        .rounded(px(1.0))
                        .bg(ThemeTokens::color(tokens.danger)),
                )
                .child(
                    Icon::new(IconName::CircleAlert)
                        .size(px(ICON_XS))
                        .flex_shrink_0()
                        .text_color(ThemeTokens::color(tokens.danger)),
                );
        } else if is_cell_updated {
            cell = cell.child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .right(px(2.0))
                    .size(px(5.0))
                    .rounded(px(1.0))
                    .bg(ThemeTokens::color(tokens.cell_dirty_corner)),
            );
        } else if is_inserted_populated {
            cell = cell.child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .right(px(2.0))
                    .size(px(5.0))
                    .rounded(px(1.0))
                    .bg(ThemeTokens::color(tokens.success)),
            );
        }

        if let Some(fk_idx) = col_meta.fk_index
            && !val.is_null()
        {
            let parent_fk = self.parent.clone();
            let fk_hover_bg = ThemeTokens::color_alpha(tokens.primary, 0.24);
            cell = cell.child(
                div()
                    .id(("et-fk-btn", cell_elem_idx))
                    .h(px(BADGE_HEIGHT))
                    .px(px(SPACE_XS))
                    .rounded(ThemeTokens::radius_xs())
                    .bg(ThemeTokens::color(tokens.primary_soft))
                    .border_1()
                    .border_color(ThemeTokens::color_alpha(tokens.primary, 0.28))
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .cursor_pointer()
                    .hover(move |s| s.bg(fk_hover_bg))
                    .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                        cx.stop_propagation();
                        // 仅在点击外键跳转图标时按需读取外键元数据与完整单元格值，避免渲染热路径每格克隆 ForeignKeyInfo。
                        let nav = parent_fk.upgrade().and_then(|view| {
                            view.read(cx).with_store(cx, |store| {
                                let fk = store.foreign_keys.get(fk_idx)?;
                                let cell_val = store.cell_value_ref(row_ix, data_idx)?;
                                if cell_val.is_null() {
                                    return None;
                                }
                                Some((
                                    fk.referenced_schema.clone(),
                                    fk.referenced_table.clone(),
                                    build_fk_navigation_query(fk, cell_val),
                                ))
                            })
                        });
                        if let Some((schema, table, query)) = nav {
                            let _ = parent_fk.update(cx, |_, cx| {
                                cx.emit(EditableTableEvent::NavigateForeignKey {
                                    schema,
                                    table,
                                    query,
                                });
                            });
                        }
                    })
                    .child(
                        Icon::new(IconName::ExternalLink)
                            .size(px(ICON_XS))
                            .text_color(ThemeTokens::color(tokens.primary)),
                    ),
            );
        }

        let menu_locale = self.locale;
        cell.context_menu(move |mut menu: PopupMenu, _window, cx| {
            let Some(target) = target.as_ref() else {
                return menu;
            };
            let locale = parent_menu
                .upgrade()
                .map(|v| v.read(cx).app_state.read(cx).locale())
                .unwrap_or(menu_locale);
            let Some(MenuSnapshot {
                cell: val_for_menu,
                row_text,
                row_pipe,
                row_insert,
            }) = parent_menu.upgrade().and_then(|view| {
                view.read(cx)
                    .with_store(cx, |s| target.snapshot(s, data_idx))
            })
            else {
                return menu;
            };
            let val_copy = format_cell_copy(&val_for_menu);
            let p_copy = parent_menu.clone();
            let p_row_txt = parent_menu.clone();
            let p_row_pipe = parent_menu.clone();
            let p_row_ins = parent_menu.clone();
            let p_null = parent_menu.clone();
            let p_empty = parent_menu.clone();
            let p_filter = parent_menu.clone();
            let p_modal = parent_menu.clone();
            let target_null = target.clone();
            let target_empty = target.clone();
            let target_modal = target.clone();
            let col_filter = col_name.clone();
            let val_filter = val_for_menu.clone();

            menu = menu
                .item(
                    PopupMenuItem::new(EditableTableMsg::MenuCopyCell.get(locale))
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(val_copy.clone()));
                            let _ = p_copy.update(cx, |_, cx| {
                                cx.emit(EditableTableEvent::StatusNotice(
                                    EditableTableMsg::NoticeCopiedCell.get(locale).into(),
                                ));
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(EditableTableMsg::MenuCopyRowText.get(locale))
                        .icon(IconName::FileText)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(row_text.clone()));
                            let _ = p_row_txt.update(cx, |_, cx| {
                                cx.emit(EditableTableEvent::StatusNotice(
                                    EditableTableMsg::NoticeCopiedRowText.get(locale).into(),
                                ));
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(EditableTableMsg::MenuCopyRowPipe.get(locale))
                        .icon(IconName::Copy)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(row_pipe.clone()));
                            let _ = p_row_pipe.update(cx, |_, cx| {
                                cx.emit(EditableTableEvent::StatusNotice(
                                    EditableTableMsg::NoticeCopiedRowPipe.get(locale).into(),
                                ));
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(EditableTableMsg::MenuCopyRowInsert.get(locale))
                        .icon(IconName::Code)
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(row_insert.clone()));
                            let _ = p_row_ins.update(cx, |_, cx| {
                                cx.emit(EditableTableEvent::StatusNotice(
                                    EditableTableMsg::NoticeCopiedRowInsert.get(locale).into(),
                                ));
                            });
                        }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(EditableTableMsg::MenuSetNull.get(locale))
                        .disabled(!editable || !col_nullable)
                        .on_click(move |_, _, cx| {
                            let _ = p_null.update(cx, |view, cx| {
                                if let Some(row) = view.with_store(cx, |s| target_null.resolve(s)) {
                                    view.set_cell_value(row, data_idx, CellValue::Null, cx);
                                }
                            });
                        }),
                )
                .item(
                    PopupMenuItem::new(if oracle_hint {
                        EditableTableMsg::MenuSetEmptyOracle.get(locale)
                    } else {
                        EditableTableMsg::MenuSetEmpty.get(locale)
                    })
                    .disabled(!editable || !col_supports_empty || (oracle_hint && !col_nullable))
                    .on_click(move |_, _, cx| {
                        let _ = p_empty.update(cx, |view, cx| {
                            if let Some(row) = view.with_store(cx, |s| target_empty.resolve(s)) {
                                view.set_cell_value(row, data_idx, CellValue::from_string(""), cx);
                            }
                        });
                    }),
                )
                .separator()
                .item(
                    PopupMenuItem::new(EditableTableMsg::MenuFilterByValue.get(locale))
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
                    PopupMenuItem::new(EditableTableMsg::MenuEditCellModal.get(locale))
                        .icon(IconName::Braces)
                        .on_click(move |_, window, cx| {
                            let _ = p_modal.update(cx, |view, cx| {
                                if let Some(row) = view.with_store(cx, |s| target_modal.resolve(s))
                                {
                                    view.open_cell_editor_modal(row, data_idx, window, cx);
                                }
                            });
                        }),
                );

            let fk_for_menu = col_meta.fk_index.and_then(|idx| {
                parent_menu.upgrade().and_then(|view| {
                    view.read(cx)
                        .with_store(cx, |s| s.foreign_keys.get(idx).cloned())
                })
            });
            if let Some(ref fk) = fk_for_menu {
                let fk_c = fk.clone();
                let val_fk = val_for_menu.clone();
                let p_fk = parent_menu.clone();
                let fk_label =
                    format_fk_jump_menu(&fk.referenced_table, &fk.referenced_column, locale);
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
        let locale = self.locale;
        let editable = self.store.editable;
        let Some(target) = self.store.menu_row(row_ix) else {
            return menu;
        };
        let is_deleted = self.store.is_row_deleted(row_ix);
        let parent_del = self.parent.clone();
        menu.item(
            PopupMenuItem::new(if is_deleted {
                EditableTableMsg::MenuUnmarkDeleteRow.get(locale)
            } else {
                EditableTableMsg::MenuMarkDeleteRow.get(locale)
            })
            .icon(IconName::Trash)
            .danger()
            .disabled(!editable)
            .on_click(move |_, _, cx| {
                let _ = parent_del.update(cx, |view, cx| {
                    if let Some(row) = view.with_store(cx, |s| target.resolve(s)) {
                        view.toggle_delete_row(row, cx);
                    }
                });
            }),
        )
    }

    fn render_empty(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        PanelEmpty::render(
            IconName::Table2,
            EditableTableMsg::EmptyPageRows.get(self.locale),
            None,
            &self.tokens,
        )
    }
}

/// Virtualized `EditableTableView` with inline editing, `TableBatchBar`, Undo/Redo,
/// right-click cell menu, and long-text/JSON cell modal editor.
pub struct EditableTableView {
    app_state: Entity<AppState>,
    instance_id: String,
    table_state: Entity<TableState<EditableTableDelegate>>,
    inline_input: Entity<InputState>,
    editing_initial: Option<(String, CellValue, Option<String>)>,
    batch_col: Option<String>,
    batch_value_input: Entity<InputState>,
    batch_error: Option<String>,
    cell_modal: Option<CellEditorModalState>,
    cell_modal_focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<EditableTableEvent> for EditableTableView {}

impl EditableTableView {
    pub fn new(app_state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (tokens, locale) = {
            let state = app_state.read(cx);
            (state.tokens(), state.locale())
        };
        let inline_input = cx.new(|cx| InputState::new(window, cx).clean_on_escape());
        let batch_value_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(EditableTableMsg::BatchValuePlaceholder.get(locale))
        });

        let delegate = EditableTableDelegate {
            store: StagedEditStore::default(),
            tokens,
            locale,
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
                .row_header(false)
        });

        let sub_table = cx.subscribe_in(
            &table_state,
            window,
            |this, _, ev: &TableEvent, window, cx| {
                if let TableEvent::DoubleClickedCell(row_ix, col_ix) = *ev
                    && let Some(data_idx) = EditableTableDelegate::data_col_idx(col_ix)
                {
                    this.begin_inline_edit(row_ix, data_idx, window, cx);
                }
            },
        );

        let sub_input = cx.subscribe_in(
            &inline_input,
            window,
            |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    this.commit_inline_edit(cx);
                }
                _ => {}
            },
        );

        let mut last_observed = {
            let state = app_state.read(cx);
            (state.theme_mode, state.locale())
        };
        let sub_app_state = cx.observe(&app_state, move |this, _, cx| {
            let (theme_mode, tokens, locale) = {
                let state = this.app_state.read(cx);
                (state.theme_mode, state.tokens(), state.locale())
            };
            let next_obs = (theme_mode, locale);
            if next_obs == last_observed {
                return;
            }
            last_observed = next_obs;
            this.table_state.update(cx, |state, cx| {
                state.delegate_mut().tokens = tokens;
                state.delegate_mut().locale = locale;
                cx.notify();
            });
            cx.notify();
        });

        let sub_lang = cx.subscribe_in(
            &app_state,
            window,
            |this, _, ev: &WorkbenchEvent, window, cx| {
                if let WorkbenchEvent::LanguageChanged(locale) = ev {
                    this.batch_value_input.update(cx, |inp, cx| {
                        inp.set_placeholder(
                            EditableTableMsg::BatchValuePlaceholder.get(*locale),
                            window,
                            cx,
                        );
                    });
                    this.table_state.update(cx, |state, cx| {
                        state.delegate_mut().locale = *locale;
                        state.refresh(cx);
                    });
                    cx.notify();
                }
            },
        );

        Self {
            app_state,
            instance_id: Uuid::new_v4().simple().to_string(),
            table_state,
            inline_input,
            editing_initial: None,
            batch_col: None,
            batch_value_input,
            batch_error: None,
            cell_modal: None,
            cell_modal_focus: cx.focus_handle(),
            _subs: vec![sub_table, sub_input, sub_app_state, sub_lang],
        }
    }

    fn sync_cell_modal_guard(&self, cx: &mut Context<Self>) {
        let key = format!("table-cell:{}", self.instance_id);
        let active = self.cell_modal.is_some();
        self.app_state.update(cx, |s, _| {
            s.set_local_modal_active(key, active);
        });
    }

    pub(crate) fn clear_local_modal_guards(&mut self, cx: &mut Context<Self>) {
        self.cell_modal = None;
        self.sync_cell_modal_guard(cx);
    }

    pub fn load_page(
        &mut self,
        db_type: DbType,
        page: TablePage,
        foreign_keys: Vec<ForeignKeyInfo>,
        cx: &mut Context<Self>,
    ) {
        self.batch_col = page
            .columns
            .iter()
            .find(|c| {
                !c.primary_key
                    && !is_generated_column(c)
                    && !page
                        .primary_keys
                        .iter()
                        .any(|pk| pk.eq_ignore_ascii_case(&c.name))
            })
            .or_else(|| page.columns.first())
            .map(|c| c.name.clone());
        self.batch_error = None;
        self.cell_modal = None;
        self.sync_cell_modal_guard(cx);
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

    pub fn update_store(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut StagedEditStore)) {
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
        let (editable, is_deleted, is_generated, current_val, col_type) =
            self.with_store(cx, |s| {
                let col = s.columns.get(data_idx);
                (
                    s.editable,
                    s.is_row_deleted(row_ix),
                    col.is_some_and(is_generated_column),
                    s.cell_value(row_ix, data_idx),
                    col.map(|c| c.type_name.clone()),
                )
            });
        if !editable || is_deleted || is_generated {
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
                    &raw, init_text, orig_val, col, db_type, is_insert,
                ) {
                    Ok(Some(new_val)) => {
                        state
                            .delegate_mut()
                            .store
                            .clear_validation_error(row_ix, data_idx);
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
                            .set_validation_error(row_ix, data_idx, err_msg);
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
                        store.clear_validation_error(row_ix, data_idx);
                        store.set_cell(row_ix, data_idx, val);
                    }
                    Err(err_msg) => {
                        store.set_validation_error(row_ix, data_idx, err_msg);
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
        let (col_name, nullable, supports_empty, val) = self.with_store(cx, |s| {
            let col = s.columns.get(col_idx);
            (
                col.map(|c| c.name.clone()).unwrap_or_default(),
                col.map(|c| c.nullable).unwrap_or(true),
                col.map(|c| supports_empty_string_value(&c.type_name))
                    .unwrap_or(true),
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
                .default_value(initial.clone())
        });
        self.cell_modal = Some(CellEditorModalState {
            visual_row,
            col_idx,
            column_name: col_name,
            nullable,
            supports_empty,
            initial_text: initial,
            original_val: val,
            json_mode,
            json_error: None,
            editor,
        });
        self.sync_cell_modal_guard(cx);
        window.focus(&self.cell_modal_focus, cx);
        cx.notify();
    }

    fn render_batch_bar(
        &self,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (selected_count, editable, columns, oracle_hint) = self.with_store(cx, |s| {
            let cols = s
                .columns
                .iter()
                .map(|c| {
                    (
                        c.name.clone(),
                        s.is_primary_key_column(&c.name),
                        is_generated_column(c),
                        c.nullable,
                        supports_empty_string_value(&c.type_name),
                    )
                })
                .collect::<Vec<_>>();
            (
                s.selected_rows.len(),
                s.editable,
                cols,
                s.is_oracle_empty_string_hint(),
            )
        });
        if selected_count == 0 {
            return None;
        }
        let target_col_meta = self
            .batch_col
            .as_deref()
            .and_then(|wanted| {
                columns
                    .iter()
                    .find(|(n, ..)| n.eq_ignore_ascii_case(wanted))
            })
            .or_else(|| {
                columns
                    .iter()
                    .find(|(_, is_pk, is_gen, ..)| !*is_pk && !*is_gen)
            })
            .or_else(|| columns.first())
            .cloned();
        let (target_col, target_is_pk, target_is_gen, target_nullable, target_supports_empty) =
            target_col_meta.unwrap_or_else(|| (String::new(), false, false, false, false));
        let target_locked = target_is_pk || target_is_gen;
        let entity = cx.entity().clone();
        let cols_menu = columns;

        Some(
            div()
                .relative()
                .w_full()
                .min_w_0()
                .min_h(px(TOOLBAR_HEIGHT))
                .flex_shrink_0()
                .overflow_hidden()
                .px(px(SPACE_LG))
                .py(px(SPACE_XS))
                .bg(ThemeTokens::color(tokens.primary_soft))
                .border_b_1()
                .border_color(ThemeTokens::color_alpha(tokens.primary, 0.28))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(SPACE_MD))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(3.0))
                        .bg(ThemeTokens::color(tokens.primary)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .gap(px(SPACE_SM))
                        .child(tinted_badge(
                            format_batch_selected_count(selected_count, locale),
                            tokens.primary,
                            tokens,
                        ))
                        .child(hairline_v(14.0, tokens))
                        .child(
                            Button::new("batch-col-picker")
                                .outline()
                                .small()
                                .label(if target_col.is_empty() {
                                    EditableTableMsg::BatchSelectCol.get(locale).to_string()
                                } else {
                                    target_col.clone()
                                })
                                .dropdown_caret(true)
                                .disabled(!editable)
                                .dropdown_menu({
                                    let current_col = target_col.clone();
                                    move |mut menu: PopupMenu, _, _| {
                                        menu =
                                            menu.min_w(px(184.0)).max_h(px(260.0)).scrollable(true);
                                        for (c, is_pk, is_gen, _, _) in &cols_menu {
                                            let cv = c.clone();
                                            let e = entity.clone();
                                            let label = if *is_pk {
                                                format!("{c} (PK)")
                                            } else if *is_gen {
                                                format!("{c} (GEN)")
                                            } else {
                                                c.clone()
                                            };
                                            menu = menu.item(
                                                PopupMenuItem::new(label)
                                                    .checked(current_col == *c)
                                                    .disabled(*is_pk || *is_gen)
                                                    .on_click(move |_, _, cx| {
                                                        e.update(cx, |this, cx| {
                                                            this.batch_col = Some(cv.clone());
                                                            this.batch_error = None;
                                                            cx.notify();
                                                        });
                                                    }),
                                            );
                                        }
                                        menu
                                    }
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(96.0))
                                .max_w(px(168.0))
                                .child(Input::new(&self.batch_value_input).small()),
                        )
                        .child(
                            Button::new("batch-apply-val")
                                .secondary()
                                .small()
                                .label(EditableTableMsg::BatchApply.get(locale))
                                .disabled(!editable || target_col.is_empty() || target_locked)
                                .on_click(cx.listener({
                                    let col = target_col.clone();
                                    move |this, _, _, cx| {
                                        let val =
                                            this.batch_value_input.read(cx).value().to_string();
                                        let mut outcome = Ok(0);
                                        this.table_state.update(cx, |state, cx| {
                                            outcome = state
                                                .delegate_mut()
                                                .store
                                                .batch_update_column_from_input(&col, &val);
                                            if outcome.is_ok() {
                                                state.refresh(cx);
                                            }
                                        });
                                        match outcome {
                                            Ok(_) => {
                                                this.batch_error = None;
                                                cx.emit(EditableTableEvent::StagedChanged);
                                            }
                                            Err(msg) => {
                                                this.batch_error = Some(msg);
                                            }
                                        }
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("batch-set-null")
                                .ghost()
                                .small()
                                .label(EditableTableMsg::BatchSetNull.get(locale))
                                .disabled(
                                    !editable
                                        || target_col.is_empty()
                                        || target_locked
                                        || !target_nullable,
                                )
                                .on_click(cx.listener({
                                    let col = target_col.clone();
                                    move |this, _, _, cx| {
                                        let mut outcome = Ok(0);
                                        this.table_state.update(cx, |state, cx| {
                                            outcome = state
                                                .delegate_mut()
                                                .store
                                                .batch_set_column_value(&col, CellValue::Null);
                                            if outcome.is_ok() {
                                                state.refresh(cx);
                                            }
                                        });
                                        match outcome {
                                            Ok(_) => {
                                                this.batch_error = None;
                                                cx.emit(EditableTableEvent::StagedChanged);
                                            }
                                            Err(msg) => {
                                                this.batch_error = Some(msg);
                                            }
                                        }
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("batch-set-empty")
                                .ghost()
                                .small()
                                .label(if oracle_hint {
                                    EditableTableMsg::BatchSetEmptyOracle.get(locale)
                                } else {
                                    EditableTableMsg::BatchSetEmpty.get(locale)
                                })
                                .disabled(
                                    !editable
                                        || target_col.is_empty()
                                        || target_locked
                                        || !target_supports_empty
                                        || (oracle_hint && !target_nullable),
                                )
                                .on_click(cx.listener({
                                    let col = target_col.clone();
                                    move |this, _, _, cx| {
                                        let mut outcome = Ok(0);
                                        this.table_state.update(cx, |state, cx| {
                                            outcome =
                                                state.delegate_mut().store.batch_set_column_value(
                                                    &col,
                                                    CellValue::from_string(""),
                                                );
                                            if outcome.is_ok() {
                                                state.refresh(cx);
                                            }
                                        });
                                        match outcome {
                                            Ok(_) => {
                                                this.batch_error = None;
                                                cx.emit(EditableTableEvent::StagedChanged);
                                            }
                                            Err(msg) => {
                                                this.batch_error = Some(msg);
                                            }
                                        }
                                        cx.notify();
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
                            zql_tool_button(
                                "batch-duplicate",
                                IconName::Copy,
                                Some(EditableTableMsg::BatchDuplicate.get(locale).into()),
                            )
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
                                .small()
                                .icon(IconName::Trash)
                                .label(EditableTableMsg::BatchDelete.get(locale))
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
                                .small()
                                .label(EditableTableMsg::BatchClearSel.get(locale))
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
        window: &Window,
        tokens: &ThemeTokens,
        locale: Locale,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let modal = self.cell_modal.as_ref()?;
        let col_idx = modal.col_idx;
        let (editable, oracle_hint) = self.with_store(cx, |s| {
            let col_generated = s.columns.get(col_idx).is_some_and(is_generated_column);
            (
                s.editable && !col_generated,
                s.is_oracle_empty_string_hint(),
            )
        });
        let col_name = modal.column_name.clone();
        let row_ix = modal.visual_row;
        let nullable = modal.nullable;
        let supports_empty = modal.supports_empty;
        let json_mode = modal.json_mode;
        let json_error = modal.json_error.clone();
        let editor = modal.editor.clone();

        let fmt_json_btn = zql_tool_button(
            "cell-modal-fmt-json",
            IconName::TextAlignStart,
            Some(EditableTableMsg::BtnFormatJson.get(locale).into()),
        )
        .on_click(cx.listener(|this, _, window, cx| {
            let loc = this.app_state.read(cx).locale();
            if let Some(ref mut m) = this.cell_modal {
                let raw = m.editor.read(cx).value().to_string();
                match format_json_preserving_numbers(&raw) {
                    Ok(pretty) => {
                        m.json_mode = true;
                        m.json_error = None;
                        m.editor.update(cx, |st, cx| {
                            st.set_value(pretty, window, cx);
                        });
                    }
                    Err(e) => {
                        m.json_error = Some(format_cell_json_err(&e.to_string(), loc));
                    }
                }
                cx.notify();
            }
        }));

        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(oracle_hint, |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .px(px(SPACE_XL))
                        .py(px(SPACE_SM))
                        .bg(ThemeTokens::color_alpha(tokens.warning, 0.10))
                        .text_size(px(FONT_SM))
                        .text_color(ThemeTokens::color(tokens.warning))
                        .child(EditableTableMsg::OracleEmptyStringHint.get(locale)),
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
                    .bg(ThemeTokens::color(tokens.surface))
                    .overflow_hidden()
                    .child(
                        Editor::new(&editor)
                            .h_full()
                            .appearance(false)
                            .bordered(false)
                            .readonly(!editable),
                    ),
            );

        let footer_left = div()
            .flex()
            .items_center()
            .gap(px(SPACE_SM))
            .child(
                Button::new("cell-modal-set-null")
                    .ghost()
                    .label(EditableTableMsg::MenuSetNull.get(locale))
                    .disabled(!editable || !nullable)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_cell_value(row_ix, col_idx, CellValue::Null, cx);
                        this.cell_modal = None;
                        this.sync_cell_modal_guard(cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("cell-modal-set-empty")
                    .ghost()
                    .label(EditableTableMsg::MenuSetEmpty.get(locale))
                    .disabled(!editable || !supports_empty || (oracle_hint && !nullable))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_cell_value(row_ix, col_idx, CellValue::from_string(""), cx);
                        this.cell_modal = None;
                        this.sync_cell_modal_guard(cx);
                        cx.notify();
                    })),
            )
            .when(json_mode, |d| {
                d.child(pill_badge(
                    EditableTableMsg::BadgeJsonMode.get(locale),
                    tokens.text_secondary,
                    tokens.surface_inset,
                ))
            })
            .into_any_element();

        let footer_right = div()
            .flex()
            .items_center()
            .gap(px(SPACE_MD))
            .child(
                Button::new("cell-modal-cancel")
                    .ghost()
                    .label(CommonMsg::Cancel.get(locale))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.cell_modal = None;
                        this.sync_cell_modal_guard(cx);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("cell-modal-save")
                    .primary()
                    .icon(IconName::Check)
                    .label(EditableTableMsg::BtnApplyCellEdit.get(locale))
                    .disabled(!editable)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let Some(ref m) = this.cell_modal else {
                            return;
                        };
                        let text = m.editor.read(cx).value().to_string();
                        let initial_text = m.initial_text.clone();
                        let original_val = m.original_val.clone();
                        let (col_opt, db_type, is_insert) = this.with_store(cx, |s| {
                            (
                                s.columns.get(col_idx).cloned(),
                                s.db_type,
                                s.is_row_inserted(row_ix),
                            )
                        });
                        if let Some(col) = col_opt {
                            match parse_and_validate_inline_edit(
                                &text,
                                &initial_text,
                                &original_val,
                                &col,
                                db_type,
                                is_insert,
                            ) {
                                Ok(Some(typed)) => {
                                    this.cell_modal = None;
                                    this.sync_cell_modal_guard(cx);
                                    this.set_cell_value(row_ix, col_idx, typed, cx);
                                }
                                Ok(None) => {
                                    // Unchanged: close cleanly without corrupting typed cells.
                                    this.cell_modal = None;
                                    this.sync_cell_modal_guard(cx);
                                    cx.notify();
                                }
                                Err(err_msg) => {
                                    if let Some(ref mut modal) = this.cell_modal {
                                        modal.json_error = Some(err_msg);
                                    }
                                    cx.notify();
                                }
                            }
                        } else {
                            this.cell_modal = None;
                            this.sync_cell_modal_guard(cx);
                            this.set_cell_value(row_ix, col_idx, CellValue::from_string(text), cx);
                        }
                    })),
            )
            .into_any_element();

        let weak_close = cx.weak_entity();
        Some(
            ModalShell::new(
                "cell-editor-modal",
                IconName::Braces,
                format_cell_modal_title(&col_name, row_ix + 1, locale),
            )
            .locale(locale)
            .width(MODAL_FORM_WIDTH)
            .height(480.0)
            .focus_handle(self.cell_modal_focus.clone())
            .header_trailing(fmt_json_btn)
            .body(body)
            .footer(Some(footer_left), Some(footer_right))
            .on_close(Rc::new(move |_, cx| {
                let _ = weak_close.update(cx, |this, cx| {
                    this.cell_modal = None;
                    this.sync_cell_modal_guard(cx);
                    cx.notify();
                });
            }))
            .render(window, tokens),
        )
    }
}

impl Render for EditableTableView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (tokens, locale) = {
            let state = self.app_state.read(cx);
            (state.tokens(), state.locale())
        };
        self.table_state.update(cx, |state, _| {
            state.delegate_mut().tokens = tokens.clone();
            state.delegate_mut().locale = locale;
        });

        let batch_bar = self.render_batch_bar(&tokens, locale, cx);
        let cell_modal = self.render_cell_modal(window, &tokens, locale, cx);
        let batch_error_banner = self.batch_error.clone().map(|msg| {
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
                        .child(div().min_w_0().flex_1().truncate().child(msg)),
                )
                .child(
                    Button::new("et-clear-batch-err")
                        .ghost()
                        .small()
                        .label(EditableTableMsg::BtnClearValidationErrs.get(locale))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.batch_error = None;
                            cx.notify();
                        })),
                )
        });
        let first_validation_err = self.with_store(cx, |s| {
            let count = s.validation_errors.len();
            s.first_validation_error_visual()
                .map(|(r, _, msg)| (count, r + 1, msg))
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
                                .child(format_validation_banner(count, row_num, &msg, locale)),
                        ),
                )
                .child(
                    Button::new("et-clear-val-errs")
                        .ghost()
                        .small()
                        .label(EditableTableMsg::BtnClearValidationErrs.get(locale))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.update_store(cx, |s| s.validation_errors.clear());
                        })),
                )
        });

        let grid_pane = div()
            .id("et-data-table-pane")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                if !ev.modifiers.shift {
                    return;
                }
                let delta = ev.delta.pixel_delta(px(ROW_GRID));
                if delta.x == px(0.0) && delta.y != px(0.0) {
                    cx.stop_propagation();
                    this.table_state.update(cx, |st, cx| {
                        let head_bounds = st.horizontal_scroll_handle.bounds();
                        let col_len = st.delegate().store.columns.len();
                        let mut total_w = px(0.0);
                        for dc in 0..col_len {
                            total_w += st.col_width(dc + 1).unwrap_or(px(148.0));
                        }
                        let max_x = st
                            .horizontal_scroll_handle
                            .max_offset()
                            .x
                            .max((total_w - head_bounds.size.width).max(px(0.0)));
                        let mut off = st.horizontal_scroll_handle.offset();
                        let next_x = (off.x + delta.y).clamp(-max_x, px(0.0));
                        if next_x != off.x {
                            off.x = next_x;
                            st.horizontal_scroll_handle.set_offset(off);
                            cx.notify();
                        }
                    });
                }
            }))
            .child(
                DataTable::new(&self.table_state)
                    .with_size(Size::Size(px(ROW_GRID)))
                    .header_row_height(px(ROW_GRID))
                    .stripe(true)
                    .bordered(false)
                    .scrollbar_visible(true, true),
            );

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
            .when_some(batch_error_banner, |d, banner| d.child(banner))
            .when_some(batch_bar, |d, bar| d.child(bar))
            .child(grid_pane)
            .when_some(cell_modal, |d, modal| d.child(modal))
    }
}

/// Callback invoked when cancelling or dismissing a modal overlay.
pub type ModalCancelCallback = OverlayCloseCallback;

/// Render the side-by-side optimistic concurrency Conflict Resolution Modal via `zql-ui-shell`'s
/// unified `render_conflict_modal_for` foundation using [`current_locale`].
#[allow(clippy::too_many_arguments)]
pub fn render_conflict_resolution_modal(
    conflict: &ConflictModalState,
    focus_handle: &FocusHandle,
    window: &Window,
    tokens: &ThemeTokens,
    on_keep_mine: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    on_take_latest: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    on_cancel: ModalCancelCallback,
) -> impl IntoElement {
    render_conflict_resolution_modal_for(
        conflict,
        focus_handle,
        window,
        tokens,
        current_locale(),
        on_keep_mine,
        on_take_latest,
        on_cancel,
    )
}

/// Render the side-by-side optimistic concurrency Conflict Resolution Modal in an explicit [`Locale`]
/// via `zql-ui-shell`'s unified `render_conflict_modal_for` foundation.
#[allow(clippy::too_many_arguments)]
pub fn render_conflict_resolution_modal_for(
    conflict: &ConflictModalState,
    focus_handle: &FocusHandle,
    window: &Window,
    tokens: &ThemeTokens,
    locale: Locale,
    on_keep_mine: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    on_take_latest: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    on_cancel: ModalCancelCallback,
) -> impl IntoElement {
    let deleted_remotely = conflict.latest.is_none();
    let is_delete = conflict.is_delete;
    let display_message = if is_delete && deleted_remotely {
        format!(
            "{} {}",
            EditableTableMsg::ConflictDeleteRemoteDeleted.get(locale),
            conflict.message
        )
    } else if is_delete {
        format!(
            "{} {}",
            EditableTableMsg::ConflictDeleteRemoteModified.get(locale),
            conflict.message
        )
    } else {
        conflict.message.clone()
    };
    let footer_actions = if is_delete && deleted_remotely {
        // Remote row is already deleted and user intended DELETE: only accept already-deleted,
        // NEVER offer to re-insert the row (P2-03).
        vec![
            Button::new("conflict-accept-deleted")
                .primary()
                .icon(IconName::Check)
                .label(EditableTableMsg::ConflictAcceptDeleted.get(locale))
                .on_click(on_take_latest)
                .into_any_element(),
        ]
    } else if is_delete {
        vec![
            Button::new("conflict-take-latest")
                .secondary()
                .icon(IconName::RefreshCw)
                .label(EditableTableMsg::ConflictTakeLatest.get(locale))
                .on_click(on_take_latest)
                .into_any_element(),
            Button::new("conflict-keep-mine")
                .danger()
                .icon(IconName::Trash)
                .label(EditableTableMsg::ConflictKeepDelete.get(locale))
                .on_click(on_keep_mine)
                .into_any_element(),
        ]
    } else {
        vec![
            Button::new("conflict-take-latest")
                .secondary()
                .icon(IconName::RefreshCw)
                .label(EditableTableMsg::ConflictTakeLatest.get(locale))
                .on_click(on_take_latest)
                .into_any_element(),
            Button::new("conflict-keep-mine")
                .primary()
                .icon(IconName::Save)
                .label(if deleted_remotely {
                    EditableTableMsg::ConflictKeepMineReinsert.get(locale)
                } else {
                    EditableTableMsg::ConflictKeepMine.get(locale)
                })
                .on_click(on_keep_mine)
                .into_any_element(),
        ]
    };
    let rows = conflict
        .columns
        .iter()
        .map(|col| {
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
            let latest_val_opt = conflict
                .latest
                .as_ref()
                .map(|m| m.get(col).unwrap_or(&CellValue::Null));
            let kind = classify_conflict_column(&orig, &mine, latest_val_opt);
            ConflictColumnRow {
                column: SharedString::from(col.clone()),
                kind,
                original: ConflictCellDisplay::from_cell_value(&orig, format_cell_copy),
                mine: ConflictCellDisplay::from_cell_value(&mine, format_cell_copy),
                latest: latest_val_opt
                    .map(|v| ConflictCellDisplay::from_cell_value(v, format_cell_copy)),
            }
        })
        .collect();

    render_conflict_modal_for(
        ConflictModalSpec {
            id: SharedString::from("conflict-resolution"),
            title: SharedString::from(EditableTableMsg::ConflictTitle.get(locale)),
            message: SharedString::from(display_message),
            deleted_remotely,
            rows,
            focus_handle: focus_handle.clone(),
            on_cancel,
            footer_actions,
        },
        locale,
        window,
        tokens,
    )
}

/// Validate JSON syntax via `serde_json::value::RawValue` and pretty-print lexically with
/// 2-space indentation so arbitrary-precision integers (e.g. `> u64::MAX`) are never rounded
/// through `f64`.
fn format_json_preserving_numbers(raw: &str) -> Result<String, serde_json::Error> {
    let validated: Box<serde_json::value::RawValue> = serde_json::from_str(raw)?;
    let s = validated.get();
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(s.len() + 32);
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;

    let push_indent = |buf: &mut String, lvl: usize| {
        for _ in 0..lvl {
            buf.push_str("  ");
        }
    };

    while i < len {
        let ch = chars[i];
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
                i += 1;
            }
            ' ' | '\t' | '\r' | '\n' => {
                i += 1;
            }
            '{' | '[' => {
                let closer = if ch == '{' { '}' } else { ']' };
                let mut j = i + 1;
                while j < len && matches!(chars[j], ' ' | '\t' | '\r' | '\n') {
                    j += 1;
                }
                if j < len && chars[j] == closer {
                    out.push(ch);
                    out.push(closer);
                    i = j + 1;
                } else {
                    out.push(ch);
                    depth += 1;
                    out.push('\n');
                    push_indent(&mut out, depth);
                    i += 1;
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                out.push('\n');
                push_indent(&mut out, depth);
                out.push(ch);
                i += 1;
            }
            ',' => {
                out.push(',');
                out.push('\n');
                push_indent(&mut out, depth);
                i += 1;
            }
            ':' => {
                out.push_str(": ");
                i += 1;
            }
            _ => {
                out.push(ch);
                i += 1;
            }
        }
    }
    Ok(out)
}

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
                    generated_expression: None,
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
                    generated_expression: None,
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
                    generated_expression: None,
                },
            ],
            rows: CellRows::from(vec![
                vec![
                    CellValue::Int(1),
                    CellValue::Int(10),
                    CellValue::String("a".into()),
                ],
                vec![CellValue::Int(2), CellValue::Int(20), CellValue::Null],
            ]),
            row_locators: vec![Some("loc1".into()), Some("loc2".into())],
            primary_keys: vec!["id".into()],
            editable: true,
            edit_disabled_reason: None,
            next_cursor: None,
            prev_cursor: None,
            has_more: false,
            elapsed_ms: 5,
            binary_cells: None,
        }
    }

    #[test]
    fn replacing_page_requires_explicit_discard_of_the_exact_pending_changes() {
        for operation in ["insert", "update", "delete"] {
            let mut store = StagedEditStore::default();
            store.load_page(DbType::Sqlite, sample_page(), vec![]);
            assert!(store.can_replace_page(None));
            match operation {
                "insert" => {
                    store.insert_blank_row();
                }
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
        assert!(store.set_cell(0, 2, CellValue::from_string("")));
        assert_eq!(store.cell_value(0, 2), CellValue::from_string(""));
        assert!(!store.cell_value(0, 2).is_null());

        // Set row 0 note to NULL
        assert!(store.set_cell(0, 2, CellValue::Null));
        assert!(store.cell_value(0, 2).is_null());

        // Undo back to ""
        assert!(store.undo());
        assert_eq!(store.cell_value(0, 2), CellValue::from_string(""));

        // Redo back to NULL
        assert!(store.redo());
        assert!(store.cell_value(0, 2).is_null());
    }

    #[test]
    fn cell_history_supports_interleaved_undo_redo_without_full_snapshots() {
        let mut store = StagedEditStore::default();
        store.load_page(DbType::PostgreSql, sample_page(), vec![]);
        assert!(store.set_cell(0, 2, CellValue::String("one".into())));
        assert!(store.set_cell(0, 1, CellValue::Int(11)));
        assert!(store.undo());
        assert_eq!(store.cell_value(0, 1), CellValue::Int(10));
        assert_eq!(store.cell_value(0, 2), CellValue::String("one".into()));
        assert!(store.undo());
        assert_eq!(store.cell_value(0, 2), CellValue::String("a".into()));
        assert!(store.redo());
        assert_eq!(store.cell_value(0, 2), CellValue::String("one".into()));
        assert!(store.redo());
        assert_eq!(store.cell_value(0, 1), CellValue::Int(11));
    }

    #[test]
    fn menu_tracks_insertions_but_never_reuses_a_row_from_another_page() {
        let mut store = StagedEditStore::default();
        store.load_page(DbType::PostgreSql, sample_page(), vec![]);
        let original = store.menu_row(0).unwrap();
        store.insert_blank_row().unwrap();
        let added = store.menu_row(0).unwrap();
        assert!(store.set_cell(0, 2, CellValue::String("x'y\nz".into())));
        store.insert_blank_row().unwrap();
        let copy = added.snapshot(&store, 2).unwrap();
        assert_eq!(copy.cell, CellValue::String("x'y\nz".into()));
        assert!(copy.row_pipe.ends_with("|x'y z"));
        assert!(copy.row_insert.contains("'x''y\nz'"));
        assert_eq!(original.resolve(&store), Some(2));
        assert_eq!(
            original.snapshot(&store, 2).unwrap().cell,
            CellValue::String("a".into())
        );
        assert!(store.toggle_delete_row(1));
        assert!(added.snapshot(&store, 2).is_none());
        assert!(store.undo());
        assert_eq!(added.resolve(&store), Some(1));
        store.load_page(DbType::PostgreSql, sample_page(), vec![]);
        assert!(original.snapshot(&store, 2).is_none());
        assert!(added.resolve(&store).is_none());
    }

    #[test]
    fn cell_history_preserves_missing_values_and_structural_changes() {
        let mut store = StagedEditStore::default();
        store.load_page(DbType::PostgreSql, sample_page(), vec![]);
        let original = store.snapshot();
        assert!(store.set_cell(0, 2, CellValue::Null));
        let updated = store.snapshot();
        assert_eq!(store.stage_import_rows(vec![HashMap::new()]), 1);
        let imported = store.snapshot();
        assert!(store.set_cell(0, 2, CellValue::from_string("")));
        let edited = store.snapshot();
        store.toggle_select_row(0);
        store.toggle_select_row(1);
        assert_eq!(
            store.batch_update_column("note", CellValue::String("a".into())),
            2
        );
        let batch = store.snapshot();
        assert!(store.updates.is_empty());
        for expected in [&edited, &imported, &updated, &original] {
            assert!(store.undo());
            assert_eq!(&store.snapshot(), expected);
        }
        for expected in [&updated, &imported, &edited, &batch] {
            assert!(store.redo());
            assert_eq!(&store.snapshot(), expected);
        }
        store.acknowledge_commit(&batch);
        assert!(!store.undo());
        assert!(!store.redo());
    }

    #[test]
    fn batch_operations_update_duplicate_and_delete_selected_rows() {
        let mut store = StagedEditStore::default();
        store.load_page(DbType::Oracle, sample_page(), vec![]);
        assert!(store.is_oracle_empty_string_hint());

        store.toggle_select_row(0);
        store.toggle_select_row(1);
        assert_eq!(
            store.batch_update_column("note", CellValue::String("bulk".into())),
            2
        );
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
        assert_eq!(json_rows[1].get("name"), Some(&CellValue::from_string("")));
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
            generated_expression: None,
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
                &CellValue::from_string(""),
                DbType::Oracle,
                false
            )
            .is_err()
        );
        assert!(
            validate_cell_value(
                &name_col,
                &CellValue::from_string(""),
                DbType::PostgreSql,
                false
            )
            .is_ok()
        );
    }

    #[test]
    fn header_compact_type_tags_adaptive_widths_and_tooltips_prevent_truncation() {
        assert_eq!(compact_grid_type_tag("INTEGER"), "int");
        assert_eq!(compact_grid_type_tag("BIGINT"), "int8");
        assert_eq!(compact_grid_type_tag("NUMERIC(12, 2)"), "num");
        assert_eq!(compact_grid_type_tag("VARCHAR(255)"), "text");
        assert_eq!(compact_grid_type_tag("TEXT"), "text");
        assert_eq!(compact_grid_type_tag("BOOLEAN"), "bool");
        assert_eq!(compact_grid_type_tag("TIMESTAMPTZ"), "ts");
        assert_eq!(compact_grid_type_tag("JSON"), "json");

        let fk = ForeignKeyInfo {
            name: Some("fk_orders_customer".into()),
            column: "customer_id".into(),
            referenced_schema: None,
            referenced_table: "customers".into(),
            referenced_column: "id".into(),
        };
        let customer_col = ColumnInfo {
            name: "customer_id".into(),
            type_name: "INTEGER".into(),
            column_size: None,
            decimal_digits: None,
            nullable: false,
            default_value: None,
            primary_key: false,
            auto_increment: false,
            remarks: None,
            extra: None,
            generated_expression: None,
        };
        let amount_col = ColumnInfo {
            name: "amount_usd".into(),
            type_name: "NUMERIC(12, 2)".into(),
            column_size: Some(12),
            decimal_digits: Some(2),
            nullable: false,
            default_value: None,
            primary_key: false,
            auto_increment: false,
            remarks: None,
            extra: None,
            generated_expression: None,
        };
        let id_col = ColumnInfo {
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
            generated_expression: None,
        };

        assert!(estimate_grid_column_width(&customer_col, true) >= 210.0);
        assert!(estimate_grid_column_width(&amount_col, false) >= 175.0);
        assert!(
            estimate_grid_column_width(&customer_col, true)
                > estimate_grid_column_width(&id_col, false)
        );

        let tip = format_column_header_tooltip(&customer_col, Some(&fk));
        assert!(tip.contains("customer_id"));
        assert!(tip.contains("INTEGER"));
        assert!(tip.contains("FK → customers.id"));
        assert!(tip.contains("NOT NULL"));
    }

    #[test]
    fn staged_edit_store_precomputes_col_meta_and_borrows_cells_zero_copy() {
        let mut store = StagedEditStore::default();
        let long_text = format!("line1\nline2\t{}", "汉".repeat(500));
        let page = TablePage {
            schema_name: Some("public".into()),
            table_name: "orders".into(),
            columns: vec![
                ColumnInfo {
                    name: "id".into(),
                    type_name: "BIGINT".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: true,
                    auto_increment: true,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
                ColumnInfo {
                    name: "customer_id".into(),
                    type_name: "INTEGER".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
                ColumnInfo {
                    name: "payload".into(),
                    type_name: "JSONB".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
            ],
            rows: CellRows::from(vec![vec![
                CellValue::Int(1),
                CellValue::Int(99),
                CellValue::from_string(long_text.clone()),
            ]]),
            row_locators: vec![Some("loc-1".into())],
            primary_keys: vec!["id".into()],
            editable: true,
            edit_disabled_reason: None,
            next_cursor: None,
            prev_cursor: None,
            has_more: false,
            elapsed_ms: 2,
            binary_cells: None,
        };
        let fks = vec![ForeignKeyInfo {
            name: Some("fk_orders_customer".into()),
            column: "customer_id".into(),
            referenced_schema: Some("public".into()),
            referenced_table: "customers".into(),
            referenced_column: "id".into(),
        }];
        store.load_page(DbType::PostgreSql, page, fks);
        assert_eq!(store.col_meta.len(), 3);
        assert_eq!(store.col_meta[0].semantic, EditableColumnSemantic::Numeric);
        assert_eq!(store.col_meta[0].fk_index, None);
        assert_eq!(store.col_meta[1].semantic, EditableColumnSemantic::Numeric);
        assert_eq!(store.col_meta[1].fk_index, Some(0));
        assert_eq!(store.col_meta[2].semantic, EditableColumnSemantic::Json);
        assert_eq!(store.col_meta[2].fk_index, None);

        // 零拷贝借用返回完整原始文本，网格缩略展示截断并折叠换行
        let borrowed = store.cell_value_ref(0, 2).expect("borrowed payload");
        assert_eq!(borrowed.as_display_string(), long_text);
        let display = zql_ui_shell::format_cell_value_for_grid(borrowed);
        assert!(!display.contains('\n') && !display.contains('\t'));
        assert!(display.ends_with('…'));

        // 暂存修改后 cell_value_ref 优先返回修改值
        store.updates.entry(0).or_default().insert(
            "payload".into(),
            CellValue::String("{\"updated\":true}".into()),
        );
        assert_eq!(
            store.cell_value_ref(0, 2),
            Some(&CellValue::String("{\"updated\":true}".into()))
        );
    }

    #[test]
    fn p1_01_decimal_preserves_exact_string_and_uint64_accepts_large_unsigned() {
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
            generated_expression: None,
        };

        for ty in ["DECIMAL(20,4)", "NUMERIC(19,0)", "NUMBER(20,2)", "MONEY"] {
            let col = mk_col("amount", ty, false);
            let exact = "9007199254740993.1234";
            let parsed = parse_and_validate_inline_edit(
                exact,
                "0.00",
                &CellValue::String("0.00".into()),
                &col,
                DbType::PostgreSql,
                false,
            )
            .expect("valid decimal must pass");
            assert_eq!(
                parsed,
                Some(CellValue::String(exact.into())),
                "exact decimal must stay CellValue::String for {ty}"
            );
            // Invalid decimal strings rejected
            assert!(
                parse_and_validate_inline_edit(
                    "NaN",
                    "0.00",
                    &CellValue::String("0.00".into()),
                    &col,
                    DbType::PostgreSql,
                    false,
                )
                .is_err()
            );
            assert!(
                parse_and_validate_inline_edit(
                    "inf",
                    "0.00",
                    &CellValue::String("0.00".into()),
                    &col,
                    DbType::PostgreSql,
                    false,
                )
                .is_err()
            );
        }

        // UINT64 & BIGINT UNSIGNED support values > i64::MAX and reject negative values
        for ty in ["UINT64", "BIGINT UNSIGNED", "BIGINT(20) UNSIGNED"] {
            let col = mk_col("snowflake_id", ty, false);
            let big = "18446744073709551615"; // u64::MAX
            let parsed_big = parse_and_validate_inline_edit(
                big,
                "1",
                &CellValue::Int(1),
                &col,
                DbType::MySql,
                false,
            )
            .expect("u64::MAX must be accepted");
            assert_eq!(parsed_big, Some(CellValue::String(big.into())));

            let parsed_small = parse_and_validate_inline_edit(
                "42",
                "1",
                &CellValue::Int(1),
                &col,
                DbType::MySql,
                false,
            )
            .expect("small unsigned fits in i64");
            assert_eq!(parsed_small, Some(CellValue::Int(42)));

            assert!(
                parse_and_validate_inline_edit(
                    "-1",
                    "1",
                    &CellValue::Int(1),
                    &col,
                    DbType::MySql,
                    false,
                )
                .is_err()
            );
        }
    }

    #[test]
    fn p1_02_insert_blank_row_does_not_prefill_default_expr_and_omits_default_columns_on_commit() {
        let mut page = sample_page();
        page.columns.push(ColumnInfo {
            name: "created_at".into(),
            type_name: "TIMESTAMP".into(),
            column_size: None,
            decimal_digits: None,
            nullable: false,
            default_value: Some("CURRENT_TIMESTAMP".into()),
            primary_key: false,
            auto_increment: false,
            remarks: None,
            extra: None,
            generated_expression: None,
        });
        page.columns.push(ColumnInfo {
            name: "status".into(),
            type_name: "VARCHAR(32)".into(),
            column_size: None,
            decimal_digits: None,
            nullable: false,
            default_value: Some("'active'::character varying".into()),
            primary_key: false,
            auto_increment: false,
            remarks: None,
            extra: None,
            generated_expression: None,
        });
        let expanded: Vec<Vec<CellValue>> = page
            .rows
            .into_iter()
            .map(|mut row| {
                row.push(CellValue::String("2026-01-01 00:00:00".into()));
                row.push(CellValue::String("active".into()));
                row
            })
            .collect();
        page.rows = CellRows::from(expanded);

        let mut store = StagedEditStore::default();
        store.load_page(DbType::PostgreSql, page, vec![]);
        store.insert_blank_row().expect("insert blank row");
        // Must NOT prefill raw SQL default expressions as String literals
        assert_eq!(store.cell_value(0, 3), CellValue::Null);
        assert_eq!(store.cell_value(0, 4), CellValue::Null);

        // Set required non-default column user_id
        assert!(store.set_cell(0, 1, CellValue::Int(99)));
        assert!(store.validate_staged().is_empty());

        let batch = store
            .to_change_batch(1, None)
            .expect("change batch succeeds");
        assert_eq!(batch.inserts.len(), 1);
        assert_eq!(batch.inserts[0].get("user_id"), Some(&CellValue::Int(99)));
        // Default / auto-increment columns left NULL are omitted so DB evaluates DEFAULT
        assert!(!batch.inserts[0].contains_key("id"));
        assert!(!batch.inserts[0].contains_key("created_at"));
        assert!(!batch.inserts[0].contains_key("status"));

        // Explicit override on a DEFAULT column IS sent
        assert!(store.set_cell(0, 4, CellValue::String("pending".into())));
        let batch2 = store.to_change_batch(1, None).expect("override succeeds");
        assert_eq!(
            batch2.inserts[0].get("status"),
            Some(&CellValue::String("pending".into()))
        );
    }

    #[test]
    fn p2_01_and_ui_14_stable_validation_keys_batch_guardrails_duplicate_pk_and_ci_import() {
        let mut page = sample_page();
        // Add a non-auto-increment composite PK column to test UI-14 duplicate PK clearing
        page.columns[0].auto_increment = false;
        let mut store = StagedEditStore::default();
        store.load_page(DbType::PostgreSql, page, vec![]);

        // Validation error stays pinned to Existing(0) even when new blank rows are inserted at index 0
        store.set_validation_error(0, 1, "bad int".into());
        assert_eq!(store.validation_error_at(0, 1), Some("bad int"));
        store.insert_blank_row();
        assert_eq!(store.validation_error_at(0, 1), None);
        assert_eq!(store.validation_error_at(1, 1), Some("bad int"));

        // Undo clears stale validation error when the cell value is valid again
        assert!(store.undo());
        assert!(store.validation_errors.is_empty());

        // Batch guardrails: PK forbidden, deleted rows skipped, type parsed, non-char "" rejected
        store.toggle_select_row(0);
        store.toggle_select_row(1);
        store.toggle_delete_row(1); // mark row 1 deleted

        assert!(store.batch_update_column_from_input("id", "999").is_err());
        assert_eq!(store.batch_update_column("id", CellValue::Int(999)), 0);
        assert!(
            store
                .batch_update_column_from_input("user_id", "not_int")
                .is_err()
        );
        assert!(
            store
                .batch_set_column_value("user_id", CellValue::from_string(""))
                .is_err()
        );
        assert!(
            store
                .batch_set_column_value("user_id", CellValue::Null)
                .is_err()
        );

        // Valid batch int update applies ONLY to non-deleted row 0 with typed CellValue::Int
        assert_eq!(
            store.batch_update_column_from_input("user_id", "777"),
            Ok(1)
        );
        assert_eq!(store.cell_value(0, 1), CellValue::Int(777));
        assert_eq!(store.cell_value(1, 1), CellValue::Int(20)); // deleted row untouched

        // Duplicate clears non-auto-increment PK as well
        store.clear_selection();
        store.toggle_select_row(0);
        assert_eq!(store.batch_duplicate_selected(), 1);
        assert_eq!(store.inserts[0].values.get("id"), Some(&CellValue::Null));
        assert_eq!(
            store.inserts[0].values.get("user_id"),
            Some(&CellValue::Int(777))
        );

        // Case-insensitive import column matching
        let mut ci_row = HashMap::new();
        ci_row.insert("ID".into(), CellValue::Int(55));
        ci_row.insert("USER_ID".into(), CellValue::Int(88));
        ci_row.insert("Note".into(), CellValue::String("hello".into()));
        store.discard_all();
        assert_eq!(store.stage_import_rows(vec![ci_row]), 1);
        assert_eq!(store.cell_value(0, 0), CellValue::Int(55));
        assert_eq!(store.cell_value(0, 1), CellValue::Int(88));
        let batch = store.to_change_batch(1, None).expect("ci import batch");
        assert_eq!(batch.inserts[0].get("user_id"), Some(&CellValue::Int(88)));
        assert_eq!(
            batch.inserts[0].get("note"),
            Some(&CellValue::String("hello".into()))
        );

        // Enforce MAX_BATCH_EDIT_CELLS = 1000 cap
        let mut huge_store = StagedEditStore::default();
        let mut huge_page = sample_page();
        huge_page.rows = (0..1005)
            .map(|i| vec![CellValue::Int(i), CellValue::Int(i), CellValue::Null])
            .collect::<CellRows>();
        huge_page.row_locators = vec![Some("loc".into()); 1005];
        huge_store.load_page(DbType::PostgreSql, huge_page, vec![]);
        huge_store.toggle_select_all();
        assert!(
            huge_store
                .batch_update_column_from_input("note", "x")
                .is_err()
        );
    }

    #[test]
    fn ui_11_format_row_insert_sql_quotes_identifiers_and_escapes_by_dialect() {
        let cols = vec![
            ColumnInfo {
                name: "order id".into(),
                type_name: "INTEGER".into(),
                column_size: None,
                decimal_digits: None,
                nullable: false,
                default_value: None,
                primary_key: true,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
            ColumnInfo {
                name: "path".into(),
                type_name: "VARCHAR(100)".into(),
                column_size: None,
                decimal_digits: None,
                nullable: true,
                default_value: None,
                primary_key: false,
                auto_increment: false,
                remarks: None,
                extra: None,
                generated_expression: None,
            },
        ];
        let vals = vec![CellValue::Int(7), CellValue::String("C:\\temp\\a'b".into())];

        let mysql_sql = format_row_insert_sql_for_db(
            Some(DbType::MySql),
            Some("shop"),
            "order items",
            &cols,
            &vals,
        );
        assert!(
            mysql_sql
                .starts_with("INSERT INTO `shop`.`order items` (`order id`, `path`) VALUES (7, ")
        );
        assert!(mysql_sql.contains("_utf8mb4 X'"));

        let mssql_sql = format_row_insert_sql_for_db(
            Some(DbType::SqlServer),
            Some("dbo"),
            "select",
            &cols,
            &[CellValue::Int(7), CellValue::String("中文".into())],
        );
        assert!(
            mssql_sql.starts_with(
                "INSERT INTO [dbo].[select] ([order id], [path]) VALUES (7, N'中文');"
            )
        );
    }

    #[test]
    fn p2_02_and_p2_03_acknowledge_commit_removes_deleted_rows_invalidates_pk_locator_and_delete_conflict_never_reinserts()
     {
        let mut store = StagedEditStore::default();
        store.load_page(DbType::PostgreSql, sample_page(), vec![]);

        // Update PK on row 0 and delete row 1
        assert!(store.set_cell(0, 0, CellValue::Int(100)));
        assert!(store.toggle_delete_row(1));
        let sent = store.snapshot();

        // Acknowledge commit removes deleted row 1 from `rows` and invalidates PK-changed row 0 locator
        store.acknowledge_commit(&sent);
        assert_eq!(store.rows.len(), 1);
        assert_eq!(store.rows[0][0], CellValue::Int(100));
        assert_eq!(store.row_locators.len(), 1);
        assert_eq!(store.row_locators[0], None);

        // P2-03: Pending DELETE conflict where remote row is already gone (latest == None)
        // must NEVER convert into a PendingInsertRow even when keep_mine == true!
        let mut store2 = StagedEditStore::default();
        store2.load_page(DbType::PostgreSql, sample_page(), vec![]);
        assert!(store2.toggle_delete_row(0));
        store2.resolve_conflict(0, None, true);
        assert!(store2.inserts.is_empty());
        assert!(store2.deletes.is_empty());
        assert!(!store2.has_pending_changes());
    }

    #[test]
    fn json_staging_preserves_large_u64_and_generated_columns_are_readonly_with_aligned_locators() {
        // #09: parse_small_json_for_staging preserves u64 > i64::MAX without f64 rounding
        let staged = parse_small_json_for_staging(
            br#"[{"id":18446744073709551615,"neg":-9223372036854775809,"small":42,"ratio":1.5}]"#,
        )
        .unwrap();
        assert_eq!(staged.len(), 1);
        assert_eq!(
            staged[0].get("id"),
            Some(&CellValue::from_string("18446744073709551615"))
        );
        assert_eq!(
            staged[0].get("neg"),
            Some(&CellValue::from_string("-9223372036854775809"))
        );
        assert_eq!(staged[0].get("small"), Some(&CellValue::Int(42)));
        assert_eq!(staged[0].get("ratio"), Some(&CellValue::Float(1.5)));

        // #07: generated column before primary key keeps cell values & materialized RowLocator aligned
        let page = TablePage {
            schema_name: Some("main".into()),
            table_name: "gen_items".into(),
            columns: vec![
                ColumnInfo {
                    name: "calc_v".into(),
                    type_name: "INT".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: Some("VIRTUAL GENERATED".into()),
                    generated_expression: None,
                },
                ColumnInfo {
                    name: "id".into(),
                    type_name: "INTEGER".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: true,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
                ColumnInfo {
                    name: "calc_s".into(),
                    type_name: "INT".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: Some("STORED GENERATED".into()),
                    generated_expression: None,
                },
                ColumnInfo {
                    name: "val".into(),
                    type_name: "INT".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
            ],
            rows: CellRows::from_rows(vec![vec![
                CellValue::Int(93),
                CellValue::Int(1),
                CellValue::Int(11),
                CellValue::Int(92),
            ]]),
            row_locators: Vec::new(),
            primary_keys: vec!["id".into()],
            editable: true,
            edit_disabled_reason: None,
            next_cursor: None,
            prev_cursor: None,
            has_more: false,
            elapsed_ms: 1,
            binary_cells: None,
        };
        let mut store = StagedEditStore::default();
        store.load_page(DbType::Sqlite, page, vec![]);

        assert_eq!(store.cell_value(0, 0), CellValue::Int(93));
        assert_eq!(store.cell_value(0, 1), CellValue::Int(1));
        assert_eq!(store.cell_value(0, 2), CellValue::Int(11));
        assert_eq!(store.cell_value(0, 3), CellValue::Int(92));

        // Direct edit & batch edit on generated columns must be blocked
        assert!(!store.set_cell(0, 0, CellValue::Int(999)));
        assert!(!store.set_cell(0, 2, CellValue::Int(999)));
        store.toggle_select_row(0);
        assert_eq!(store.batch_update_column("calc_v", CellValue::Int(999)), 0);
        assert!(
            store
                .batch_update_column_from_input("calc_s", "999")
                .is_err()
        );

        // Duplicating row omits generated columns
        assert_eq!(store.batch_duplicate_selected(), 1);
        assert!(!store.inserts[0].values.contains_key("calc_v"));
        assert!(!store.inserts[0].values.contains_key("calc_s"));
        assert_eq!(
            store.inserts[0].values.get("val"),
            Some(&CellValue::Int(92))
        );
        store.discard_all();

        // Editing `val` and materializing lazy RowLocator encodes PK `id=1` (index 1), not `calc_v=93`
        assert!(store.set_cell(0, 3, CellValue::Int(100)));
        let mut captured_pk: Option<(String, CellValue)> = None;
        store.materialize_missing_locators(7, |_, _, _, row, pk_cols| {
            assert_eq!(pk_cols, &[("id".to_string(), 1usize)]);
            captured_pk = Some((pk_cols[0].0.clone(), row[pk_cols[0].1].clone()));
            Some("tok-1".into())
        });
        assert_eq!(captured_pk, Some(("id".into(), CellValue::Int(1))));
        let batch = store.to_change_batch(7, None).unwrap();
        assert_eq!(batch.updates.len(), 1);
        assert_eq!(batch.updates[0].row_locator, "tok-1");
        assert_eq!(
            batch.updates[0].original_values.get("val"),
            Some(&CellValue::Int(92))
        );

        // #09: lexical JSON formatter preserves > u64::MAX numbers inside nested objects & arrays
        let formatted = format_json_preserving_numbers(
            r#"{"big":18446744073709551615123,"empty":{},"arr":[18446744073709551615123,{"k":"a:b,c"}]}"#,
        )
        .unwrap();
        assert!(formatted.contains("18446744073709551615123"));
        assert!(formatted.contains("\"empty\": {}"));
        assert!(format_json_preserving_numbers("{bad").is_err());

        // #20: StagedEditStore preserves & remaps `binary_cells` across lazy locator encoding & row deletes
        let mut bin_bits = None;
        zql_core::binary_cell_bit_set(&mut bin_bits, 2, 1, 1);
        let bin_page = TablePage {
            schema_name: Some("main".into()),
            table_name: "mixed_blob".into(),
            columns: vec![
                ColumnInfo {
                    name: "id".into(),
                    type_name: "INTEGER".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: false,
                    default_value: None,
                    primary_key: true,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
                ColumnInfo {
                    name: "data".into(),
                    type_name: "BLOB".into(),
                    column_size: None,
                    decimal_digits: None,
                    nullable: true,
                    default_value: None,
                    primary_key: false,
                    auto_increment: false,
                    remarks: None,
                    extra: None,
                    generated_expression: None,
                },
            ],
            rows: CellRows::from_rows(vec![
                vec![CellValue::Int(1), CellValue::from("0xABCD")],
                vec![CellValue::Int(2), CellValue::from("0xABCD")],
            ]),
            row_locators: Vec::new(),
            primary_keys: vec!["id".into()],
            editable: true,
            edit_disabled_reason: None,
            next_cursor: None,
            prev_cursor: None,
            has_more: false,
            elapsed_ms: 1,
            binary_cells: bin_bits,
        };
        let mut bin_store = StagedEditStore::default();
        bin_store.load_page(DbType::Sqlite, bin_page, vec![]);
        assert!(bin_store.toggle_delete_row(0));
        let mut observed_flags = Vec::new();
        bin_store.materialize_missing_locators_with_types(
            9,
            |_db, _cid, _sc, _tbl, cols, _row, row_idx, bits, _pks| {
                observed_flags.push(zql_core::binary_cell_bit_get(bits, cols.len(), row_idx, 1));
                Some(format!("loc-{row_idx}"))
            },
        );
        assert_eq!(observed_flags, vec![false]);
        let snap = bin_store.snapshot();
        bin_store.acknowledge_commit(&snap);
        assert_eq!(bin_store.rows.len(), 1);
        assert!(zql_core::binary_cell_bit_get(
            bin_store.binary_cells.as_deref(),
            2,
            0,
            1
        ));
    }
}
