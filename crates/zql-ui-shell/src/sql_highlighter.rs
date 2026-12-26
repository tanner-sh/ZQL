//! 纯 Rust 增量 SQL 语法高亮器（行级状态检查点 × 11 方言词法与前瞻规则）。
//!
//! 设计要点：
//! - **行级状态检查点（Line-State Checkpointing）**：仅维护每行起始词法状态（8 字节 `Copy`），
//!   单行编辑若未改变跨行状态则在 1 行内立即早停收敛，零全量语法树驻留开销。
//! - **视口按需着色（Viewport-Only Tokenization）**：`styles` 仅扫描与当前视口字节区间重叠的行，
//!   自动合并相邻同样式区间并保证对请求区间 100% 连续无重叠覆盖。
//! - **11 方言词法策略与语义消歧**：按 `DbType` 区分反斜杠转义（MySQL/ClickHouse 开启，
//!   PostgreSQL/Oracle/SQL Server/SQLite/DM/H2 默认关闭，PostgreSQL `E'...'` 按前缀开启）、
//!   美元引号 `$$` / `$tag$`、Oracle `q'[...]'`、`#` 行注释与 T-SQL `#temp` 临时表、
//!   引用标识符（`"col"` / `` `col` `` / `[col]` 保持普通标识符前景色，不误染字符串色）、
//!   绑定参数（`:param` / `$1` / `@var` / `@@sysvar` 与 PostgreSQL `::type` 强转消歧）以及函数调用括号前瞻。

use std::{
    cell::Cell,
    collections::hash_map::DefaultHasher,
    hash::{Hash as _, Hasher as _},
    ops::Range,
    rc::Rc,
};

use gpui_kit::{
    Context, Entity, HighlightStyle, SharedString, Window,
    component::input::{
        EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
        InputHighlighterFactory, Rope, RopeExt as _,
    },
};
use zql_core::DbType;

/// 代码折叠全缓冲区扫描字节上限（与编辑器同步解析预算一致，避免超大转储脚本卡顿）。
const FOLD_SCAN_MAX_BYTES: usize = 256 * 1024;

/// 函数调用括号向后前瞻的最大水平空白字节数。
const FUNCTION_PAREN_LOOKAHEAD_CAP: usize = 64;

/// 各数据库方言的词法高亮策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SqlLexicalPolicy {
    /// 普通单引号字符串 `'...'` 是否把 `\` 视为转义符。
    pub backslash_escapes: bool,
    /// 是否支持 PostgreSQL / ClickHouse / H2 美元引号 `$$...$$` 与 `$tag$...$tag$`。
    pub dollar_quotes: bool,
    /// 是否支持 Oracle / 达梦 / OceanBase-Oracle 的 `q'[...]'` 替代引号字符串。
    pub oracle_q_quotes: bool,
    /// 是否把 `#` 视为单行注释起始符（MySQL / MariaDB / OceanBase-MySQL / ClickHouse）。
    pub hash_comments: bool,
    /// 是否把 `[ident]` 视为方括号引用标识符（SQL Server / SQLite）。
    pub bracket_identifiers: bool,
    /// 是否把 `` `ident` `` 视为反引号引用标识符。
    pub backtick_identifiers: bool,
    /// 块注释 `/* ... */` 是否支持嵌套。
    pub nested_block_comments: bool,
    /// 是否识别 SQL Server 独立批处理分隔行 `GO [count]`。
    pub tsql_batch_go: bool,
    /// 是否允许 `@var` / `@@sysvar` 变量高亮。
    pub at_variables: bool,
}

impl SqlLexicalPolicy {
    /// 根据可选 `DbType` 解析词法高亮策略；`None` 时采用兼顾标准 SQL 转义安全的通用策略。
    pub const fn for_db_type(db_type: Option<DbType>) -> Self {
        match db_type {
            Some(DbType::MySql | DbType::MariaDb | DbType::OceanBaseMySql) => Self {
                backslash_escapes: true,
                dollar_quotes: false,
                oracle_q_quotes: false,
                hash_comments: true,
                bracket_identifiers: false,
                backtick_identifiers: true,
                nested_block_comments: false,
                tsql_batch_go: false,
                at_variables: true,
            },
            Some(DbType::PostgreSql) => Self {
                backslash_escapes: false,
                dollar_quotes: true,
                oracle_q_quotes: false,
                hash_comments: false,
                bracket_identifiers: false,
                backtick_identifiers: false,
                nested_block_comments: true,
                tsql_batch_go: false,
                at_variables: false,
            },
            Some(DbType::Oracle | DbType::Dameng | DbType::OceanBaseOracle) => Self {
                backslash_escapes: false,
                dollar_quotes: false,
                oracle_q_quotes: true,
                hash_comments: false,
                bracket_identifiers: false,
                backtick_identifiers: false,
                nested_block_comments: false,
                tsql_batch_go: false,
                at_variables: false,
            },
            Some(DbType::SqlServer) => Self {
                backslash_escapes: false,
                dollar_quotes: false,
                oracle_q_quotes: false,
                hash_comments: false,
                bracket_identifiers: true,
                backtick_identifiers: false,
                nested_block_comments: true,
                tsql_batch_go: true,
                at_variables: true,
            },
            Some(DbType::Sqlite) => Self {
                backslash_escapes: false,
                dollar_quotes: false,
                oracle_q_quotes: false,
                hash_comments: false,
                bracket_identifiers: true,
                backtick_identifiers: true,
                nested_block_comments: false,
                tsql_batch_go: false,
                at_variables: true,
            },
            Some(DbType::ClickHouse) => Self {
                backslash_escapes: true,
                dollar_quotes: true,
                oracle_q_quotes: false,
                hash_comments: true,
                bracket_identifiers: false,
                backtick_identifiers: true,
                nested_block_comments: true,
                tsql_batch_go: false,
                at_variables: false,
            },
            Some(DbType::H2) => Self {
                backslash_escapes: false,
                dollar_quotes: true,
                oracle_q_quotes: false,
                hash_comments: false,
                bracket_identifiers: false,
                backtick_identifiers: true,
                nested_block_comments: false,
                tsql_batch_go: false,
                at_variables: true,
            },
            None => Self {
                backslash_escapes: false,
                dollar_quotes: true,
                oracle_q_quotes: true,
                hash_comments: false,
                bracket_identifiers: true,
                backtick_identifiers: true,
                nested_block_comments: false,
                tsql_batch_go: false,
                at_variables: true,
            },
        }
    }
}

/// 每行起始处的紧凑词法状态（8 字节 `Copy`）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum LineState {
    #[default]
    Normal,
    BlockComment {
        depth: u8,
    },
    SingleQuote {
        backslash_escape: bool,
    },
    DollarQuote {
        tag_hash: u32,
        tag_len: u8,
    },
    OracleQQuote {
        close_byte: u8,
    },
    DoubleQuoteIdent,
    BacktickIdent,
    BracketIdent,
}

const _: () = assert!(std::mem::size_of::<LineState>() <= 8);

/// 动态切换 SQL 编辑器方言的轻量句柄（用于连接可切换的编辑器实例）。
#[derive(Clone, Debug)]
pub struct SqlHighlightHandle {
    db_type: Rc<Cell<Option<DbType>>>,
}

impl SqlHighlightHandle {
    pub fn new(db_type: Option<DbType>) -> Self {
        Self {
            db_type: Rc::new(Cell::new(db_type)),
        }
    }

    pub fn db_type(&self) -> Option<DbType> {
        self.db_type.get()
    }

    pub fn factory(&self) -> InputHighlighterFactory {
        let cell = self.db_type.clone();
        Rc::new(move |language| {
            language
                .eq_ignore_ascii_case("sql")
                .then(|| Box::new(ZqlSqlHighlighter::new(cell.get())) as Box<dyn InputHighlighter>)
        })
    }

    /// 将当前句柄绑定到 `EditorState`（自动设置为 `"sql"` 语言并注入纯 Rust 高亮工厂）。
    pub fn configure(&self, state: EditorState) -> EditorState {
        let mut state = state.language("sql");
        state.ensure_highlighter_factory(self.factory());
        state
    }

    /// 当连接切换导致 `DbType` 改变时，重建编辑器高亮状态并触发重绘；方言未变时零开销跳过。
    pub fn set_db_type(
        &self,
        db_type: Option<DbType>,
        editor: &Entity<EditorState>,
        cx: &mut gpui_kit::App,
    ) {
        if self.db_type.get() == db_type {
            return;
        }
        self.db_type.set(db_type);
        let factory = self.factory();
        editor.update(cx, |st, cx| {
            st.set_highlighter_factory(factory, cx);
        });
    }
}

/// 创建固定方言的纯 Rust SQL 高亮器工厂。
pub fn sql_highlighter_factory(db_type: Option<DbType>) -> InputHighlighterFactory {
    Rc::new(move |language| {
        language
            .eq_ignore_ascii_case("sql")
            .then(|| Box::new(ZqlSqlHighlighter::new(db_type)) as Box<dyn InputHighlighter>)
    })
}

/// 为 SQL `EditorState` 设置 `"sql"` 语言并绑定纯 Rust 增量 SQL 高亮器。
pub fn configure_sql_editor(state: EditorState, db_type: Option<DbType>) -> EditorState {
    let mut state = state.language("sql");
    state.ensure_highlighter_factory(sql_highlighter_factory(db_type));
    state
}

/// 纯 Rust 增量 SQL 高亮器实现。
pub struct ZqlSqlHighlighter {
    db_type: Option<DbType>,
    policy: SqlLexicalPolicy,
    text: Rope,
    /// `line_states[row]` 记录第 `row` 行（0-based）行首进入状态。
    line_states: Vec<LineState>,
    /// 按 `start_line` 排序的折叠候选缓存，随 `update(..., folding: true, ...)` 增量维护。
    cached_folds: Vec<FoldRange>,
    /// `cached_folds` 的前缀最大 `end_line`（单调不降），使 `fold_ranges_for_edit` 与跨行边界判定均达 `O(log F)` 二分查找。
    cached_fold_prefix_max_end: Vec<usize>,
    /// 折叠缓存是否与当前 `text` 同步。
    folds_valid: bool,
    /// 当前文档是否存在未闭合的括号 / 块注释 / 代码块 / region 起点（决定是否可安全使用局部窗口重算）。
    has_unclosed_opener: bool,
    /// 每行结构折叠签名，用于单行非结构编辑快路径（零全量扫描）。
    line_fold_sigs: Vec<u64>,
    #[cfg(test)]
    fold_full_rebuilds: u64,
}

impl ZqlSqlHighlighter {
    pub fn new(db_type: Option<DbType>) -> Self {
        Self {
            db_type,
            policy: SqlLexicalPolicy::for_db_type(db_type),
            text: Rope::new(),
            line_states: vec![LineState::Normal],
            cached_folds: Vec::new(),
            cached_fold_prefix_max_end: Vec::new(),
            folds_valid: false,
            has_unclosed_opener: false,
            line_fold_sigs: Vec::new(),
            #[cfg(test)]
            fold_full_rebuilds: 0,
        }
    }

    pub fn db_type(&self) -> Option<DbType> {
        self.db_type
    }

    pub fn line_states(&self) -> &[LineState] {
        &self.line_states
    }

    #[cfg(test)]
    pub fn fold_full_rebuilds(&self) -> u64 {
        self.fold_full_rebuilds
    }

    /// 全量重算行首状态表；返回实际扫描的行数。
    pub fn rebuild_all(&mut self, text: &Rope) -> usize {
        self.text = text.clone();
        self.folds_valid = false;
        let num_lines = text.lines_len().max(1);
        self.line_states.clear();
        self.line_states.reserve(num_lines);

        let mut state = LineState::Normal;
        for row in 0..num_lines {
            self.line_states.push(state);
            if row + 1 < num_lines {
                let line = text.slice_line(row);
                state = match line.as_str() {
                    Some(s) => advance_line_state(self.policy, self.db_type, state, s.as_bytes()),
                    None => {
                        let owned = line.to_string();
                        advance_line_state(self.policy, self.db_type, state, owned.as_bytes())
                    }
                };
            }
        }
        num_lines
    }

    /// 按增量编辑局部更新行首状态表；一旦后续行状态与旧缓存一致即立刻早停。
    /// 返回本次实际重新扫描的行数（便于单测验证增量早停）。
    pub fn apply_edit(&mut self, edit: Option<InputEdit>, text: &Rope) -> usize {
        self.apply_edit_inner(edit, text, false)
    }

    /// 结合折叠增量维护的编辑更新入口（供 `InputHighlighter::update` 与单测调用）。
    pub fn apply_edit_with_folding(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
    ) -> usize {
        self.apply_edit_inner(edit, text, folding)
    }

    fn apply_edit_inner(&mut self, edit: Option<InputEdit>, text: &Rope, folding: bool) -> usize {
        let Some(edit) = edit else {
            let scanned = self.rebuild_all(text);
            if folding {
                self.rebuild_folds_full(text);
            }
            return scanned;
        };

        let new_num_lines = text.lines_len().max(1);
        let start_row = edit.start_position.row;
        let old_end_row = edit.old_end_position.row;
        let new_end_row = edit.new_end_position.row;

        if start_row >= self.line_states.len()
            || old_end_row >= self.line_states.len()
            || start_row > old_end_row
            || start_row > new_end_row
            || new_end_row >= new_num_lines
        {
            let scanned = self.rebuild_all(text);
            if folding {
                self.rebuild_folds_full(text);
            }
            return scanned;
        }

        let old_span = old_end_row - start_row + 1;
        let new_span = new_end_row - start_row + 1;
        let expected_lines = self
            .line_states
            .len()
            .saturating_add(new_span)
            .saturating_sub(old_span);
        if expected_lines != new_num_lines {
            let scanned = self.rebuild_all(text);
            if folding {
                self.rebuild_folds_full(text);
            }
            return scanned;
        }

        self.text = text.clone();
        let line_count_changed = old_span != new_span;
        if line_count_changed {
            self.line_states.splice(
                (start_row + 1)..(old_end_row + 1),
                std::iter::repeat_n(LineState::Normal, new_span - 1),
            );
        }

        let mut scanned = 0usize;
        let mut row = start_row;
        let mut boundary_state_changed = false;
        while row + 1 < new_num_lines {
            let entry = self.line_states[row];
            let line = text.slice_line(row);
            let next_state = match line.as_str() {
                Some(s) => advance_line_state(self.policy, self.db_type, entry, s.as_bytes()),
                None => {
                    let owned = line.to_string();
                    advance_line_state(self.policy, self.db_type, entry, owned.as_bytes())
                }
            };
            scanned += 1;

            if row >= new_end_row && self.line_states[row + 1] == next_state {
                break;
            }
            if row >= new_end_row {
                boundary_state_changed = true;
            }
            self.line_states[row + 1] = next_state;
            row += 1;
        }
        if scanned == 0 {
            // 编辑落在最后一行且未产生跨行行数变化。
            scanned = 1;
        }

        if folding {
            self.update_folds_incremental(
                text,
                start_row,
                old_end_row,
                new_end_row,
                line_count_changed,
                boundary_state_changed,
            );
        } else {
            self.folds_valid = false;
        }
        scanned
    }

    fn set_cached_folds(&mut self, folds: Vec<FoldRange>) {
        self.cached_fold_prefix_max_end.clear();
        self.cached_fold_prefix_max_end.reserve(folds.len());
        let mut running_max = 0usize;
        for f in &folds {
            running_max = running_max.max(f.end_line);
            self.cached_fold_prefix_max_end.push(running_max);
        }
        self.cached_folds = folds;
    }

    #[inline]
    fn is_row_crossed_by_cached_fold(&self, row: usize) -> bool {
        let hi = self.cached_folds.partition_point(|f| f.start_line < row);
        hi > 0 && self.cached_fold_prefix_max_end[hi - 1] >= row
    }

    fn rebuild_folds_full(&mut self, text: &Rope) {
        #[cfg(test)]
        {
            self.fold_full_rebuilds = self.fold_full_rebuilds.saturating_add(1);
        }
        if text.len() > FOLD_SCAN_MAX_BYTES {
            self.set_cached_folds(Vec::new());
            self.line_fold_sigs.clear();
            self.has_unclosed_opener = false;
            self.folds_valid = true;
            return;
        }
        let (folds, sigs, has_unclosed) =
            compute_sql_fold_ranges_with_meta(self.policy, self.db_type, text);
        self.set_cached_folds(folds);
        self.line_fold_sigs = sigs;
        self.has_unclosed_opener = has_unclosed;
        self.folds_valid = true;
    }

    fn update_folds_incremental(
        &mut self,
        text: &Rope,
        start_row: usize,
        old_end_row: usize,
        new_end_row: usize,
        line_count_changed: bool,
        boundary_state_changed: bool,
    ) {
        if text.len() > FOLD_SCAN_MAX_BYTES {
            self.set_cached_folds(Vec::new());
            self.line_fold_sigs.clear();
            self.has_unclosed_opener = false;
            self.folds_valid = true;
            return;
        }
        let num_lines = text.lines_len();
        if !self.folds_valid {
            self.rebuild_folds_full(text);
            return;
        }

        // 快路径：单行编辑、行数未变且行尾词法状态未越界传播时，仅计算该行结构签名。
        // 若该行括号/注释/块关键字/region 签名未变，则全文档折叠表 100% 不变（O(line_len) 零全量扫描）。
        if !line_count_changed
            && !boundary_state_changed
            && start_row == old_end_row
            && start_row == new_end_row
            && start_row < self.line_fold_sigs.len()
            && self.line_fold_sigs.len() == num_lines
        {
            let entry = self
                .line_states
                .get(start_row)
                .copied()
                .unwrap_or(LineState::Normal);
            let line_slice = text.slice_line(start_row);
            let new_sig = match line_slice.as_str() {
                Some(s) => compute_line_fold_sig(self.policy, self.db_type, entry, s.as_bytes()),
                None => {
                    let owned = line_slice.to_string();
                    compute_line_fold_sig(self.policy, self.db_type, entry, owned.as_bytes())
                }
            };
            if new_sig == self.line_fold_sigs[start_row] {
                return;
            }
        }

        // 局部窗口路径：若原文档无未闭合起点，则寻找包裹编辑区间的最近干净顶层边界 `[lo, old_hi)`
        // （边界处 `LineState::Normal` 且无既有折叠跨越该行），仅重算该局部窗口并平移下游行号。
        if !self.has_unclosed_opener
            && !boundary_state_changed
            && !self.line_fold_sigs.is_empty()
            && self.try_update_folds_in_local_window(text, start_row, old_end_row, new_end_row)
        {
            return;
        }

        self.rebuild_folds_full(text);
    }

    fn try_update_folds_in_local_window(
        &mut self,
        text: &Rope,
        start_row: usize,
        old_end_row: usize,
        new_end_row: usize,
    ) -> bool {
        let new_num_lines = text.lines_len();
        let line_delta = new_end_row as isize - old_end_row as isize;
        let old_num_lines = self.line_fold_sigs.len();

        // 向下/向上寻找干净边界：行首为 Normal，且没有任何旧折叠区间跨越该行。
        // 注意：对 `(s, e)`，若 `s < row && row <= e`，则第 `row` 行起始时该折叠块仍在栈上。
        let mut lo = start_row;
        while lo > 0 {
            let state_normal = self.line_states.get(lo).copied() == Some(LineState::Normal);
            if state_normal && !self.is_row_crossed_by_cached_fold(lo) {
                break;
            }
            lo -= 1;
        }
        if lo > 0 && self.line_states.get(lo).copied() != Some(LineState::Normal) {
            return false;
        }

        let mut old_hi = (old_end_row + 1).min(old_num_lines);
        while old_hi < old_num_lines {
            let mapped_new = (old_hi as isize + line_delta) as usize;
            let state_normal = self.line_states.get(mapped_new).copied() == Some(LineState::Normal);
            if state_normal && !self.is_row_crossed_by_cached_fold(old_hi) {
                break;
            }
            old_hi += 1;
        }
        let new_hi = (old_hi as isize + line_delta) as usize;
        if new_hi > new_num_lines || lo > new_hi {
            return false;
        }

        let mut local_candidates: Vec<FoldRange> = Vec::new();
        let mut local_sigs: Vec<u64> = Vec::with_capacity(new_hi - lo);
        let mut paren_stack: Vec<usize> = Vec::new();
        let mut block_stack: Vec<(BlockFoldKind, usize)> = Vec::new();
        let mut region_stack: Vec<usize> = Vec::new();
        let mut comment_open_line: Option<usize> = None;
        let mut state = LineState::Normal;

        for row in lo..new_hi {
            let line_slice = text.slice_line(row);
            let owned;
            let bytes = match line_slice.as_str() {
                Some(s) => s.as_bytes(),
                None => {
                    owned = line_slice.to_string();
                    owned.as_bytes()
                }
            };
            local_sigs.push(compute_line_fold_sig(
                self.policy,
                self.db_type,
                state,
                bytes,
            ));
            state = scan_line_folds(
                self.policy,
                self.db_type,
                row,
                bytes,
                state,
                &mut comment_open_line,
                &mut paren_stack,
                &mut block_stack,
                &mut region_stack,
                &mut local_candidates,
            );
        }

        // 若窗口结束时存在未闭合块/注释或词法状态与下游不匹配，回退全量重算以确保 100% 等价。
        let stacks_empty = paren_stack.is_empty()
            && block_stack.is_empty()
            && region_stack.is_empty()
            && comment_open_line.is_none();
        let expected_exit = if new_hi < new_num_lines {
            self.line_states
                .get(new_hi)
                .copied()
                .unwrap_or(LineState::Normal)
        } else {
            state
        };
        if !stacks_empty || state != expected_exit {
            return false;
        }

        local_candidates.retain(|r| r.end_line >= r.start_line + 2 && r.end_line <= new_num_lines);
        local_candidates.sort_by(|a, b| {
            a.start_line
                .cmp(&b.start_line)
                .then_with(|| b.end_line.cmp(&a.end_line))
        });
        local_candidates.dedup_by_key(|r| r.start_line);

        // 拼接更新后的折叠表：保留 `< lo`、插入局部新候选、按 `line_delta` 平移 `>= old_hi`。
        let mut merged = Vec::with_capacity(self.cached_folds.len() + local_candidates.len());
        let mut inserted_local = false;
        for f in &self.cached_folds {
            if f.start_line < lo {
                merged.push(*f);
            } else if f.start_line >= old_hi {
                if !inserted_local {
                    merged.extend_from_slice(&local_candidates);
                    inserted_local = true;
                }
                let shifted_start = (f.start_line as isize + line_delta) as usize;
                let shifted_end = (f.end_line as isize + line_delta) as usize;
                if shifted_end >= shifted_start + 2 && shifted_end <= new_num_lines {
                    merged.push(FoldRange::new(shifted_start, shifted_end));
                }
            }
        }
        if !inserted_local {
            merged.extend_from_slice(&local_candidates);
        }

        self.set_cached_folds(merged);
        self.line_fold_sigs.splice(lo..old_hi, local_sigs);
        true
    }
}

impl InputHighlighter for ZqlSqlHighlighter {
    fn language(&self) -> SharedString {
        "sql".into()
    }

    fn update(
        &mut self,
        edit: Option<InputEdit>,
        text: &Rope,
        folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        self.apply_edit_with_folding(edit, text, folding);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        if range.start >= range.end {
            return vec![(range.start..range.end, HighlightStyle::default())];
        }
        let text_len = self.text.len();
        let clamped_end = range.end.min(text_len);
        let clamped_start = range.start.min(clamped_end);
        if clamped_start >= clamped_end {
            return vec![(range.start..range.end, HighlightStyle::default())];
        }

        let palette = ResolvedPalette::resolve(resolver);
        let mut emitter = StyleEmitter::new(range.start, range.end, palette.default);

        let num_lines = self.text.lines_len();
        if num_lines == 0 {
            return emitter.finish();
        }

        let start_row = self
            .text
            .offset_to_point(clamped_start)
            .row
            .min(num_lines - 1);
        let end_probe = clamped_end.saturating_sub(1).max(clamped_start);
        let end_row = self.text.offset_to_point(end_probe).row.min(num_lines - 1);

        let mut state = self
            .line_states
            .get(start_row)
            .copied()
            .unwrap_or(LineState::Normal);

        for row in start_row..=end_row {
            let line_offset = self.text.line_start_offset(row);
            let line_slice = self.text.slice_line(row);
            state = match line_slice.as_str() {
                Some(s) => tokenize_line(
                    self.policy,
                    self.db_type,
                    state,
                    s.as_bytes(),
                    line_offset,
                    clamped_start..clamped_end,
                    &palette,
                    &mut emitter,
                ),
                None => {
                    let owned = line_slice.to_string();
                    tokenize_line(
                        self.policy,
                        self.db_type,
                        state,
                        owned.as_bytes(),
                        line_offset,
                        clamped_start..clamped_end,
                        &palette,
                        &mut emitter,
                    )
                }
            };
        }

        emitter.finish()
    }

    fn fold_ranges(&self, text: &Rope) -> Vec<FoldRange> {
        if self.folds_valid {
            return self.cached_folds.clone();
        }
        compute_sql_fold_ranges(self.policy, self.db_type, text)
    }

    fn fold_ranges_for_edit(&self, range: Range<usize>, text: &Rope) -> Vec<FoldRange> {
        if !self.folds_valid {
            return compute_sql_fold_ranges(self.policy, self.db_type, text);
        }
        if self.cached_folds.is_empty() {
            return Vec::new();
        }
        let len = text.len();
        let edit_start_line = text.offset_to_point(range.start.min(len)).row;
        let edit_end_line = text.offset_to_point(range.end.min(len)).row;

        // `cached_folds` 按 `start_line` 升序、`cached_fold_prefix_max_end` 单调不降：
        // 双二分锁定 `[lo, hi)` 候选窗口，返回所有与 `[edit_start_line, edit_end_line]` 相交的折叠，
        // 严格满足 `FoldMap::merge_candidates_for_edit` 零误删语义。
        let lo = self
            .cached_fold_prefix_max_end
            .partition_point(|&max_end| max_end < edit_start_line);
        let hi = self
            .cached_folds
            .partition_point(|f| f.start_line <= edit_end_line);
        if lo >= hi {
            return Vec::new();
        }
        let mut touched = Vec::with_capacity(hi - lo);
        for f in &self.cached_folds[lo..hi] {
            if f.end_line >= edit_start_line {
                touched.push(*f);
            }
        }
        touched
    }
}

#[derive(Clone, Copy)]
struct ResolvedPalette {
    default: HighlightStyle,
    keyword: HighlightStyle,
    function: HighlightStyle,
    string: HighlightStyle,
    string_escape: HighlightStyle,
    number: HighlightStyle,
    boolean: HighlightStyle,
    constant: HighlightStyle,
    type_: HighlightStyle,
    variable: HighlightStyle,
    operator: HighlightStyle,
    punctuation: HighlightStyle,
    bracket: HighlightStyle,
    comment: HighlightStyle,
}

impl ResolvedPalette {
    fn resolve(resolver: &dyn HighlightStyleResolver) -> Self {
        let default = HighlightStyle::default();
        let keyword = resolver.style("keyword").unwrap_or(default);
        let function = resolver.style("function").unwrap_or(default);
        let string = resolver.style("string").unwrap_or(default);
        let string_escape = resolver.style("string.escape").unwrap_or(string);
        let number = resolver.style("number").unwrap_or(default);
        let constant = resolver.style("constant").unwrap_or(number);
        let boolean = resolver.style("boolean").unwrap_or(constant);
        let type_ = resolver.style("type").unwrap_or(default);
        let variable = resolver
            .style("variable.special")
            .or_else(|| resolver.style("variable"))
            .unwrap_or(default);
        let operator = resolver.style("operator").unwrap_or(default);
        let punctuation = resolver
            .style("punctuation.delimiter")
            .or_else(|| resolver.style("punctuation"))
            .unwrap_or(operator);
        let bracket = resolver
            .style("punctuation.bracket")
            .or_else(|| resolver.style("punctuation"))
            .unwrap_or(operator);
        let comment = resolver.style("comment").unwrap_or(default);
        Self {
            default,
            keyword,
            function,
            string,
            string_escape,
            number,
            boolean,
            constant,
            type_,
            variable,
            operator,
            punctuation,
            bracket,
            comment,
        }
    }
}

/// 保证输出区间严格单调连续、完全覆盖 `target_start..target_end` 并自动合并相邻同样式片段。
struct StyleEmitter {
    target_start: usize,
    target_end: usize,
    cursor: usize,
    default_style: HighlightStyle,
    runs: Vec<(Range<usize>, HighlightStyle)>,
}

impl StyleEmitter {
    fn new(target_start: usize, target_end: usize, default_style: HighlightStyle) -> Self {
        Self {
            target_start,
            target_end,
            cursor: target_start,
            default_style,
            runs: Vec::with_capacity(32),
        }
    }

    #[inline]
    fn push_raw(&mut self, range: Range<usize>, style: HighlightStyle) {
        if range.start >= range.end {
            return;
        }
        if let Some(last) = self.runs.last_mut()
            && last.0.end == range.start
            && last.1 == style
        {
            last.0.end = range.end;
            return;
        }
        self.runs.push((range, style));
    }

    #[inline]
    fn emit(&mut self, token_range: Range<usize>, style: HighlightStyle) {
        let start = token_range.start.max(self.cursor);
        let end = token_range.end.min(self.target_end);
        if start >= end {
            return;
        }
        if start > self.cursor {
            self.push_raw(self.cursor..start, self.default_style);
        }
        self.push_raw(start..end, style);
        self.cursor = end;
    }

    fn finish(mut self) -> Vec<(Range<usize>, HighlightStyle)> {
        if self.cursor < self.target_end {
            self.push_raw(self.cursor..self.target_end, self.default_style);
            self.cursor = self.target_end;
        }
        if self.runs.is_empty() {
            self.runs
                .push((self.target_start..self.target_end, self.default_style));
        }
        self.runs
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrevSig {
    None,
    /// `.` 限定符后的标识符若不带 `(` 则视为列/属性名，而非类型或关键字。
    Dot,
    /// `INTO` / `TABLE` / `VIEW` / `INDEX` / `UPDATE` / `WITH` 之后的目标对象名，即便后跟 `(` 也不是函数。
    ObjectTarget,
    /// `schema.` 之后仍处于对象目标位置（例如 `CREATE TABLE public.orders (...)`）。
    ObjectTargetDot,
    /// 标识符/右括号/右方括号之后，紧邻的 `[` 在通用模式下视为数组下标而非引用标识符。
    ValueOrIdent,
    Other,
}

#[inline]
fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash = 0x811c_9dc5u32;
    for &b in bytes {
        hash ^= b as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

#[inline]
fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

#[inline]
fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

#[inline]
fn is_dollar_tag_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

#[inline]
fn is_dollar_tag_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80
}

/// 返回从 `idx` 开始的完整 UTF-8 字符结束字节偏移，绝不落在多字节字符中间。
#[inline]
fn next_utf8_char_end(bytes: &[u8], idx: usize) -> usize {
    if idx >= bytes.len() {
        return bytes.len();
    }
    let mut end = idx + 1;
    while end < bytes.len() && (bytes[end] & 0b1100_0000) == 0b1000_0000 {
        end += 1;
    }
    end
}

#[inline]
fn oracle_q_close_delimiter(open: u8) -> u8 {
    match open {
        b'[' => b']',
        b'{' => b'}',
        b'(' => b')',
        b'<' => b'>',
        other => other,
    }
}

/// 尝试在 `bytes[pos..]` 匹配美元引号起始定界符 `$$` 或 `$tag$`，返回 `(定界符总字节长度, tag_hash, tag_len)`。
#[inline]
fn match_dollar_quote_open(bytes: &[u8], pos: usize) -> Option<(usize, u32, u8)> {
    if bytes.get(pos).copied() != Some(b'$') {
        return None;
    }
    let next = *bytes.get(pos + 1)?;
    if next == b'$' {
        return Some((2, fnv1a_32(&[]), 0));
    }
    if !is_dollar_tag_start(next) {
        return None;
    }
    let mut j = pos + 1;
    while j < bytes.len() && is_dollar_tag_continue(bytes[j]) && (j - (pos + 1)) <= 64 {
        j += 1;
    }
    if bytes.get(j).copied() == Some(b'$') {
        let tag = &bytes[(pos + 1)..j];
        Some((tag.len() + 2, fnv1a_32(tag), tag.len() as u8))
    } else {
        None
    }
}

#[inline]
fn matches_dollar_quote_close(bytes: &[u8], pos: usize, tag_hash: u32, tag_len: u8) -> bool {
    if bytes.get(pos).copied() != Some(b'$') {
        return false;
    }
    let tag_usize = tag_len as usize;
    let close_dollar = pos + 1 + tag_usize;
    if bytes.get(close_dollar).copied() != Some(b'$') {
        return false;
    }
    let candidate = &bytes[(pos + 1)..close_dollar];
    if tag_len > 0
        && (!is_dollar_tag_start(candidate[0])
            || !candidate.iter().copied().all(is_dollar_tag_continue))
    {
        return false;
    }
    fnv1a_32(candidate) == tag_hash
}

/// 仅推进单行末尾的跨行状态（用于 `rebuild_all` 与 `apply_edit` 的极速状态扫描，零堆分配）。
fn advance_line_state(
    policy: SqlLexicalPolicy,
    db_type: Option<DbType>,
    mut state: LineState,
    bytes: &[u8],
) -> LineState {
    let len = bytes.len();
    let mut i = 0usize;
    let mut prev_ident_or_closer = false;

    while i < len {
        match state {
            LineState::BlockComment { mut depth } => {
                if policy.nested_block_comments
                    && bytes[i] == b'/'
                    && i + 1 < len
                    && bytes[i + 1] == b'*'
                {
                    depth = depth.saturating_add(1);
                    state = LineState::BlockComment { depth };
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    if policy.nested_block_comments && depth > 1 {
                        depth -= 1;
                        state = LineState::BlockComment { depth };
                    } else {
                        state = LineState::Normal;
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            LineState::SingleQuote { backslash_escape } => {
                if backslash_escape && bytes[i] == b'\\' {
                    if i + 1 < len {
                        i = next_utf8_char_end(bytes, i + 1);
                    } else {
                        i = len;
                    }
                } else if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                    } else {
                        state = LineState::Normal;
                        prev_ident_or_closer = true;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            LineState::DollarQuote { tag_hash, tag_len } => {
                if matches_dollar_quote_close(bytes, i, tag_hash, tag_len) {
                    i += (tag_len as usize) + 2;
                    state = LineState::Normal;
                    prev_ident_or_closer = true;
                } else {
                    i += 1;
                }
            }
            LineState::OracleQQuote { close_byte } => {
                if bytes[i] == close_byte && i + 1 < len && bytes[i + 1] == b'\'' {
                    i += 2;
                    state = LineState::Normal;
                    prev_ident_or_closer = true;
                } else {
                    i += 1;
                }
            }
            LineState::DoubleQuoteIdent => {
                if policy.backslash_escapes && bytes[i] == b'\\' {
                    i = if i + 1 < len {
                        next_utf8_char_end(bytes, i + 1)
                    } else {
                        len
                    };
                } else if bytes[i] == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                    } else {
                        state = LineState::Normal;
                        prev_ident_or_closer = true;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            LineState::BacktickIdent => {
                if bytes[i] == b'`' {
                    if i + 1 < len && bytes[i + 1] == b'`' {
                        i += 2;
                    } else {
                        state = LineState::Normal;
                        prev_ident_or_closer = true;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            LineState::BracketIdent => {
                if bytes[i] == b']' {
                    if i + 1 < len && bytes[i + 1] == b']' {
                        i += 2;
                    } else {
                        state = LineState::Normal;
                        prev_ident_or_closer = true;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            LineState::Normal => {
                let b = bytes[i];
                if b.is_ascii_whitespace() {
                    prev_ident_or_closer = false;
                    i += 1;
                    continue;
                }
                if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
                    break;
                }
                if policy.hash_comments && b == b'#' {
                    break;
                }
                if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    state = LineState::BlockComment { depth: 1 };
                    prev_ident_or_closer = false;
                    i += 2;
                    continue;
                }
                if b == b'\'' {
                    state = LineState::SingleQuote {
                        backslash_escape: policy.backslash_escapes,
                    };
                    i += 1;
                    continue;
                }
                if b == b'"' {
                    state = LineState::DoubleQuoteIdent;
                    i += 1;
                    continue;
                }
                if policy.backtick_identifiers && b == b'`' {
                    state = LineState::BacktickIdent;
                    i += 1;
                    continue;
                }
                if policy.bracket_identifiers
                    && b == b'['
                    && !(db_type.is_none() && prev_ident_or_closer)
                {
                    // 仅 SQL Server 允许方括号标识符跨行；其他模式单行内未闭合不污染后续行。
                    let mut j = i + 1;
                    let mut closed = false;
                    while j < len {
                        if bytes[j] == b']' {
                            if j + 1 < len && bytes[j + 1] == b']' {
                                j += 2;
                            } else {
                                closed = true;
                                j += 1;
                                break;
                            }
                        } else {
                            j += 1;
                        }
                    }
                    if closed {
                        i = j;
                        prev_ident_or_closer = true;
                    } else if db_type == Some(DbType::SqlServer) {
                        state = LineState::BracketIdent;
                        i = len;
                    } else {
                        i += 1;
                        prev_ident_or_closer = false;
                    }
                    continue;
                }
                if policy.dollar_quotes
                    && b == b'$'
                    && let Some((delim_len, tag_hash, tag_len)) = match_dollar_quote_open(bytes, i)
                {
                    state = LineState::DollarQuote { tag_hash, tag_len };
                    i += delim_len;
                    continue;
                }
                if is_ident_start(b) {
                    // 检查字符串前缀：E'...' / N'...' / X'...' / B'...' / U&'...' / Oracle q'[...]' / nq'[...]'
                    if let Some((prefix_len, next_state)) =
                        match_prefixed_string_open(policy, bytes, i)
                    {
                        state = next_state;
                        i += prefix_len;
                        continue;
                    }
                    let mut j = i + 1;
                    while j < len && is_ident_continue(bytes[j]) {
                        j += 1;
                    }
                    prev_ident_or_closer = true;
                    i = j;
                    continue;
                }
                prev_ident_or_closer = matches!(b, b')' | b']');
                i = next_utf8_char_end(bytes, i);
            }
        }
    }

    if matches!(state, LineState::BracketIdent) && db_type != Some(DbType::SqlServer) {
        LineState::Normal
    } else {
        state
    }
}

/// 匹配带前缀的字符串字面量（如 `E'...'`、`N'...'`、`X'...'`、`B'...'`、`U&'...'`、Oracle `q'[...]'`）。
#[inline]
fn match_prefixed_string_open(
    policy: SqlLexicalPolicy,
    bytes: &[u8],
    pos: usize,
) -> Option<(usize, LineState)> {
    let b0 = bytes[pos].to_ascii_uppercase();
    // Oracle q'[...]' 或 nq'[...]'
    if policy.oracle_q_quotes {
        if b0 == b'Q'
            && bytes.get(pos + 1).copied() == Some(b'\'')
            && let Some(&open_delim) = bytes.get(pos + 2)
            && !open_delim.is_ascii_whitespace()
        {
            return Some((
                3,
                LineState::OracleQQuote {
                    close_byte: oracle_q_close_delimiter(open_delim),
                },
            ));
        }
        if b0 == b'N'
            && bytes
                .get(pos + 1)
                .is_some_and(|b| b.eq_ignore_ascii_case(&b'Q'))
            && bytes.get(pos + 2).copied() == Some(b'\'')
            && let Some(&open_delim) = bytes.get(pos + 3)
            && !open_delim.is_ascii_whitespace()
        {
            return Some((
                4,
                LineState::OracleQQuote {
                    close_byte: oracle_q_close_delimiter(open_delim),
                },
            ));
        }
    }

    // PostgreSQL / 通用 E'...' C 转义字符串
    if b0 == b'E' && bytes.get(pos + 1).copied() == Some(b'\'') {
        return Some((
            2,
            LineState::SingleQuote {
                backslash_escape: true,
            },
        ));
    }

    // N'...' / X'...' / B'...'
    if matches!(b0, b'N' | b'X' | b'B') && bytes.get(pos + 1).copied() == Some(b'\'') {
        return Some((
            2,
            LineState::SingleQuote {
                backslash_escape: policy.backslash_escapes,
            },
        ));
    }

    // U&'...' Unicode 转义字符串
    if b0 == b'U'
        && bytes.get(pos + 1).copied() == Some(b'&')
        && bytes.get(pos + 2).copied() == Some(b'\'')
    {
        return Some((
            3,
            LineState::SingleQuote {
                backslash_escape: policy.backslash_escapes,
            },
        ));
    }

    None
}

/// 对单行进行精确词法着色并返回下一行起始状态。
#[allow(clippy::too_many_arguments)]
fn tokenize_line(
    policy: SqlLexicalPolicy,
    db_type: Option<DbType>,
    mut state: LineState,
    bytes: &[u8],
    line_offset: usize,
    clip: Range<usize>,
    palette: &ResolvedPalette,
    emitter: &mut StyleEmitter,
) -> LineState {
    let len = bytes.len();
    let mut i = 0usize;
    let mut prev_sig = PrevSig::None;
    let mut first_token_on_line = true;

    while i < len {
        match state {
            LineState::BlockComment { mut depth } => {
                let seg_start = i;
                while i < len {
                    if policy.nested_block_comments
                        && bytes[i] == b'/'
                        && i + 1 < len
                        && bytes[i + 1] == b'*'
                    {
                        depth = depth.saturating_add(1);
                        state = LineState::BlockComment { depth };
                        i += 2;
                    } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                        i += 2;
                        if policy.nested_block_comments && depth > 1 {
                            depth -= 1;
                            state = LineState::BlockComment { depth };
                        } else {
                            state = LineState::Normal;
                            break;
                        }
                    } else {
                        i = next_utf8_char_end(bytes, i);
                    }
                }
                if line_offset + i > clip.start && line_offset + seg_start < clip.end {
                    emitter.emit(
                        (line_offset + seg_start)..(line_offset + i),
                        palette.comment,
                    );
                }
            }
            LineState::SingleQuote { backslash_escape } => {
                let mut seg_start = i;
                while i < len {
                    if backslash_escape && bytes[i] == b'\\' {
                        if i > seg_start {
                            emitter
                                .emit((line_offset + seg_start)..(line_offset + i), palette.string);
                        }
                        let esc_end = if i + 1 < len {
                            next_utf8_char_end(bytes, i + 1)
                        } else {
                            len
                        };
                        emitter.emit(
                            (line_offset + i)..(line_offset + esc_end),
                            palette.string_escape,
                        );
                        i = esc_end;
                        seg_start = i;
                    } else if bytes[i] == b'\'' {
                        if i + 1 < len && bytes[i + 1] == b'\'' {
                            if i > seg_start {
                                emitter.emit(
                                    (line_offset + seg_start)..(line_offset + i),
                                    palette.string,
                                );
                            }
                            emitter.emit(
                                (line_offset + i)..(line_offset + i + 2),
                                palette.string_escape,
                            );
                            i += 2;
                            seg_start = i;
                        } else {
                            i += 1;
                            emitter
                                .emit((line_offset + seg_start)..(line_offset + i), palette.string);
                            seg_start = i;
                            state = LineState::Normal;
                            prev_sig = PrevSig::ValueOrIdent;
                            first_token_on_line = false;
                            break;
                        }
                    } else {
                        i = next_utf8_char_end(bytes, i);
                    }
                }
                if i > seg_start {
                    emitter.emit((line_offset + seg_start)..(line_offset + i), palette.string);
                }
            }
            LineState::DollarQuote { tag_hash, tag_len } => {
                let seg_start = i;
                while i < len {
                    if matches_dollar_quote_close(bytes, i, tag_hash, tag_len) {
                        i += (tag_len as usize) + 2;
                        state = LineState::Normal;
                        prev_sig = PrevSig::ValueOrIdent;
                        first_token_on_line = false;
                        break;
                    }
                    i = next_utf8_char_end(bytes, i);
                }
                emitter.emit((line_offset + seg_start)..(line_offset + i), palette.string);
            }
            LineState::OracleQQuote { close_byte } => {
                let seg_start = i;
                while i < len {
                    if bytes[i] == close_byte && i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                        state = LineState::Normal;
                        prev_sig = PrevSig::ValueOrIdent;
                        first_token_on_line = false;
                        break;
                    }
                    i = next_utf8_char_end(bytes, i);
                }
                emitter.emit((line_offset + seg_start)..(line_offset + i), palette.string);
            }
            LineState::DoubleQuoteIdent => {
                let seg_start = i;
                while i < len {
                    if policy.backslash_escapes && bytes[i] == b'\\' {
                        i = if i + 1 < len {
                            next_utf8_char_end(bytes, i + 1)
                        } else {
                            len
                        };
                    } else if bytes[i] == b'"' {
                        if i + 1 < len && bytes[i + 1] == b'"' {
                            i += 2;
                        } else {
                            i += 1;
                            state = LineState::Normal;
                            break;
                        }
                    } else {
                        i = next_utf8_char_end(bytes, i);
                    }
                }
                // 双引号引用标识符按 DBX 规范保持主标识符颜色（支持 schema."func"(...) 函数调用前瞻）。
                let style = if matches!(state, LineState::Normal)
                    && !matches!(prev_sig, PrevSig::ObjectTarget | PrevSig::ObjectTargetDot)
                    && has_following_open_paren(bytes, i)
                {
                    palette.function
                } else {
                    palette.default
                };
                emitter.emit((line_offset + seg_start)..(line_offset + i), style);
                if matches!(state, LineState::Normal) {
                    prev_sig = if matches!(prev_sig, PrevSig::ObjectTarget) {
                        PrevSig::ObjectTarget
                    } else {
                        PrevSig::ValueOrIdent
                    };
                    first_token_on_line = false;
                }
            }
            LineState::BacktickIdent => {
                let seg_start = i;
                while i < len {
                    if bytes[i] == b'`' {
                        if i + 1 < len && bytes[i + 1] == b'`' {
                            i += 2;
                        } else {
                            i += 1;
                            state = LineState::Normal;
                            break;
                        }
                    } else {
                        i = next_utf8_char_end(bytes, i);
                    }
                }
                let style = if matches!(state, LineState::Normal)
                    && !matches!(prev_sig, PrevSig::ObjectTarget | PrevSig::ObjectTargetDot)
                    && has_following_open_paren(bytes, i)
                {
                    palette.function
                } else {
                    palette.default
                };
                emitter.emit((line_offset + seg_start)..(line_offset + i), style);
                if matches!(state, LineState::Normal) {
                    prev_sig = if matches!(prev_sig, PrevSig::ObjectTarget) {
                        PrevSig::ObjectTarget
                    } else {
                        PrevSig::ValueOrIdent
                    };
                    first_token_on_line = false;
                }
            }
            LineState::BracketIdent => {
                let seg_start = i;
                while i < len {
                    if bytes[i] == b']' {
                        if i + 1 < len && bytes[i + 1] == b']' {
                            i += 2;
                        } else {
                            i += 1;
                            state = LineState::Normal;
                            break;
                        }
                    } else {
                        i = next_utf8_char_end(bytes, i);
                    }
                }
                emitter.emit(
                    (line_offset + seg_start)..(line_offset + i),
                    palette.default,
                );
                if matches!(state, LineState::Normal) {
                    prev_sig = if matches!(prev_sig, PrevSig::ObjectTarget) {
                        PrevSig::ObjectTarget
                    } else {
                        PrevSig::ValueOrIdent
                    };
                    first_token_on_line = false;
                }
            }
            LineState::Normal => {
                let b = bytes[i];
                if b.is_ascii_whitespace() {
                    i += 1;
                    continue;
                }

                // 1. 单行注释 `-- ...`
                if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
                    emitter.emit((line_offset + i)..(line_offset + len), palette.comment);
                    break;
                }

                // 2. `#`：MySQL/ClickHouse 行注释 / `#{param}` 模板参数 / SQL Server `#temp` 临时表 / PG `#>` 运算符
                if b == b'#' {
                    if bytes.get(i + 1).copied() == Some(b'{')
                        && let Some(close_rel) = bytes[(i + 2)..]
                            .iter()
                            .position(|&c| c == b'}' || c.is_ascii_whitespace())
                        && bytes[i + 2 + close_rel] == b'}'
                        && close_rel > 0
                    {
                        let end = i + 3 + close_rel;
                        emitter.emit((line_offset + i)..(line_offset + end), palette.variable);
                        i = end;
                        prev_sig = PrevSig::ValueOrIdent;
                        first_token_on_line = false;
                        continue;
                    }
                    if policy.hash_comments {
                        emitter.emit((line_offset + i)..(line_offset + len), palette.comment);
                        break;
                    }
                    if db_type == Some(DbType::SqlServer) {
                        let mut j = i + 1;
                        if j < len && bytes[j] == b'#' {
                            j += 1;
                        }
                        if j < len && is_ident_start(bytes[j]) {
                            while j < len && is_ident_continue(bytes[j]) {
                                j += 1;
                            }
                            emitter.emit((line_offset + i)..(line_offset + j), palette.default);
                            i = j;
                            prev_sig = PrevSig::ValueOrIdent;
                            first_token_on_line = false;
                            continue;
                        }
                    }
                }

                // 3. 块注释 `/* ... */`
                if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    emitter.emit((line_offset + i)..(line_offset + i + 2), palette.comment);
                    state = LineState::BlockComment { depth: 1 };
                    i += 2;
                    continue;
                }

                // 4. 普通单引号字符串 `'...'`
                if b == b'\'' {
                    emitter.emit((line_offset + i)..(line_offset + i + 1), palette.string);
                    state = LineState::SingleQuote {
                        backslash_escape: policy.backslash_escapes,
                    };
                    i += 1;
                    continue;
                }

                // 5. 双引号引用标识符 `"col"`
                if b == b'"' {
                    state = LineState::DoubleQuoteIdent;
                    i += 1;
                    // 把起始引号一并并入标识符范围（默认样式）。
                    emitter.emit((line_offset + i - 1)..(line_offset + i), palette.default);
                    continue;
                }

                // 6. 反引号引用标识符 `` `col` ``
                if policy.backtick_identifiers && b == b'`' {
                    state = LineState::BacktickIdent;
                    i += 1;
                    emitter.emit((line_offset + i - 1)..(line_offset + i), palette.default);
                    continue;
                }

                // 7. 方括号引用标识符 `[col]`（通用模式下排除紧接在值/标识符后的数组下标 `arr[1]`）
                if policy.bracket_identifiers
                    && b == b'['
                    && !(db_type.is_none() && matches!(prev_sig, PrevSig::ValueOrIdent))
                {
                    let mut j = i + 1;
                    let mut closed = false;
                    while j < len {
                        if bytes[j] == b']' {
                            if j + 1 < len && bytes[j + 1] == b']' {
                                j += 2;
                            } else {
                                closed = true;
                                j += 1;
                                break;
                            }
                        } else {
                            j = next_utf8_char_end(bytes, j);
                        }
                    }
                    if closed {
                        emitter.emit((line_offset + i)..(line_offset + j), palette.default);
                        i = j;
                        prev_sig = if matches!(prev_sig, PrevSig::ObjectTarget) {
                            PrevSig::ObjectTarget
                        } else {
                            PrevSig::ValueOrIdent
                        };
                        first_token_on_line = false;
                        continue;
                    } else if db_type == Some(DbType::SqlServer) {
                        emitter.emit((line_offset + i)..(line_offset + len), palette.default);
                        state = LineState::BracketIdent;
                        break;
                    }
                }

                // 8. `$`：美元引号 `$$` / `$tag$`、位置参数 `$1` 或模板参数 `${param}`
                if b == b'$' {
                    if bytes.get(i + 1).copied() == Some(b'{')
                        && let Some(close_rel) = bytes[(i + 2)..]
                            .iter()
                            .position(|&c| c == b'}' || c.is_ascii_whitespace())
                        && bytes[i + 2 + close_rel] == b'}'
                        && close_rel > 0
                    {
                        let end = i + 3 + close_rel;
                        emitter.emit((line_offset + i)..(line_offset + end), palette.variable);
                        i = end;
                        prev_sig = PrevSig::ValueOrIdent;
                        first_token_on_line = false;
                        continue;
                    }
                    if policy.dollar_quotes
                        && let Some((delim_len, tag_hash, tag_len)) =
                            match_dollar_quote_open(bytes, i)
                    {
                        emitter.emit(
                            (line_offset + i)..(line_offset + i + delim_len),
                            palette.string,
                        );
                        state = LineState::DollarQuote { tag_hash, tag_len };
                        i += delim_len;
                        continue;
                    }
                    if bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                        let mut j = i + 2;
                        while j < len && bytes[j].is_ascii_digit() {
                            j += 1;
                        }
                        if !bytes.get(j).copied().is_some_and(is_ident_continue) {
                            emitter.emit((line_offset + i)..(line_offset + j), palette.variable);
                            i = j;
                            prev_sig = PrevSig::ValueOrIdent;
                            first_token_on_line = false;
                            continue;
                        }
                    }
                }

                // 9. `:`：PostgreSQL `::` 类型强转、`:=` 赋值 与 `:param` 具名绑定参数
                if b == b':' {
                    if bytes.get(i + 1).copied() == Some(b':') {
                        emitter.emit((line_offset + i)..(line_offset + i + 2), palette.operator);
                        i += 2;
                        prev_sig = PrevSig::Other;
                        first_token_on_line = false;
                        continue;
                    }
                    if bytes.get(i + 1).copied() == Some(b'=') {
                        emitter.emit((line_offset + i)..(line_offset + i + 2), palette.operator);
                        i += 2;
                        prev_sig = PrevSig::Other;
                        first_token_on_line = false;
                        continue;
                    }
                    if let Some(&next_b) = bytes.get(i + 1)
                        && (is_ident_start(next_b) || next_b.is_ascii_digit())
                    {
                        let mut j = i + 2;
                        while j < len && is_ident_continue(bytes[j]) {
                            j += 1;
                        }
                        emitter.emit((line_offset + i)..(line_offset + j), palette.variable);
                        i = j;
                        prev_sig = PrevSig::ValueOrIdent;
                        first_token_on_line = false;
                        continue;
                    }
                }

                // 10. `@`：`@var` / `@@sysvar` 会话与系统变量（区分 PostgreSQL `@>` / `@?` / `@@` 运算符）
                if b == b'@' && policy.at_variables {
                    let mut j = i + 1;
                    if j < len && bytes[j] == b'@' {
                        j += 1;
                    }
                    if j < len && is_ident_start(bytes[j]) {
                        while j < len && is_ident_continue(bytes[j]) {
                            j += 1;
                        }
                        emitter.emit((line_offset + i)..(line_offset + j), palette.variable);
                        i = j;
                        prev_sig = PrevSig::ValueOrIdent;
                        first_token_on_line = false;
                        continue;
                    }
                }

                // 11. 数值字面量（整数、小数、科学计数法、十六进制 `0x...`、二进制 `0b...`）
                if b.is_ascii_digit()
                    || (b == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
                {
                    let end = scan_number_end(bytes, i);
                    emitter.emit((line_offset + i)..(line_offset + end), palette.number);
                    i = end;
                    prev_sig = PrevSig::ValueOrIdent;
                    first_token_on_line = false;
                    continue;
                }

                // 12. 词法前缀字符串（`E'...'`、`N'...'`、`X'...'`、`q'[...]'` 等）或关键字/类型/函数/标识符
                if is_ident_start(b) {
                    if let Some((prefix_len, next_state)) =
                        match_prefixed_string_open(policy, bytes, i)
                    {
                        emitter.emit(
                            (line_offset + i)..(line_offset + i + prefix_len),
                            palette.string,
                        );
                        state = next_state;
                        i += prefix_len;
                        continue;
                    }

                    let mut j = i + 1;
                    while j < len && is_ident_continue(bytes[j]) {
                        j += 1;
                    }
                    let word = &bytes[i..j];
                    let followed_by_paren = has_following_open_paren(bytes, j);
                    let (style, next_prev_sig) = classify_word(
                        policy,
                        word,
                        prev_sig,
                        first_token_on_line,
                        followed_by_paren,
                        &bytes[j..],
                        palette,
                    );
                    emitter.emit((line_offset + i)..(line_offset + j), style);
                    prev_sig = next_prev_sig;
                    first_token_on_line = false;
                    i = j;
                    continue;
                }

                // 13. 括号、分隔符与多字符运算符
                if matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}') {
                    emitter.emit((line_offset + i)..(line_offset + i + 1), palette.bracket);
                    prev_sig = if matches!(b, b')' | b']') {
                        PrevSig::ValueOrIdent
                    } else {
                        PrevSig::Other
                    };
                    first_token_on_line = false;
                    i += 1;
                    continue;
                }

                if b == b'.' {
                    emitter.emit(
                        (line_offset + i)..(line_offset + i + 1),
                        palette.punctuation,
                    );
                    prev_sig = if matches!(prev_sig, PrevSig::ObjectTarget) {
                        PrevSig::ObjectTargetDot
                    } else {
                        PrevSig::Dot
                    };
                    first_token_on_line = false;
                    i += 1;
                    continue;
                }

                if matches!(b, b',' | b';') {
                    emitter.emit(
                        (line_offset + i)..(line_offset + i + 1),
                        palette.punctuation,
                    );
                    prev_sig = PrevSig::Other;
                    first_token_on_line = false;
                    i += 1;
                    continue;
                }

                let op_end = scan_operator_end(bytes, i);
                if op_end > i {
                    emitter.emit((line_offset + i)..(line_offset + op_end), palette.operator);
                    prev_sig = PrevSig::Other;
                    first_token_on_line = false;
                    i = op_end;
                } else {
                    let ch_end = next_utf8_char_end(bytes, i);
                    emitter.emit((line_offset + i)..(line_offset + ch_end), palette.default);
                    i = ch_end;
                }
            }
        }
    }

    if matches!(state, LineState::BracketIdent) && db_type != Some(DbType::SqlServer) {
        LineState::Normal
    } else {
        state
    }
}

#[inline]
fn has_following_open_paren(bytes: &[u8], mut idx: usize) -> bool {
    let limit = (idx + FUNCTION_PAREN_LOOKAHEAD_CAP).min(bytes.len());
    while idx < limit && matches!(bytes[idx], b' ' | b'\t') {
        idx += 1;
    }
    bytes.get(idx).copied() == Some(b'(')
}

#[inline]
fn is_tsql_standalone_go(rest_of_line: &[u8]) -> bool {
    let mut k = 0usize;
    while k < rest_of_line.len() && matches!(rest_of_line[k], b' ' | b'\t' | b'\r') {
        k += 1;
    }
    while k < rest_of_line.len() && rest_of_line[k].is_ascii_digit() {
        k += 1;
    }
    while k < rest_of_line.len() && matches!(rest_of_line[k], b' ' | b'\t' | b'\r') {
        k += 1;
    }
    if k >= rest_of_line.len() {
        return true;
    }
    (rest_of_line[k] == b'-' && rest_of_line.get(k + 1).copied() == Some(b'-'))
        || (rest_of_line[k] == b'/' && rest_of_line.get(k + 1).copied() == Some(b'*'))
}

fn classify_word(
    policy: SqlLexicalPolicy,
    word: &[u8],
    prev_sig: PrevSig,
    first_token_on_line: bool,
    followed_by_paren: bool,
    rest_of_line: &[u8],
    palette: &ResolvedPalette,
) -> (HighlightStyle, PrevSig) {
    // `t.col` / `u.date` / `t.order` 限定列引用保持主标识符颜色；`pkg.func(...)` 则识别为函数调用。
    if matches!(prev_sig, PrevSig::Dot) {
        return if followed_by_paren {
            (palette.function, PrevSig::Other)
        } else {
            (palette.default, PrevSig::ValueOrIdent)
        };
    }

    // `CREATE TABLE public.orders (...)` 或 `INSERT INTO app.users (...)` 目标对象名不染成函数色。
    if matches!(prev_sig, PrevSig::ObjectTarget | PrevSig::ObjectTargetDot) {
        if word.eq_ignore_ascii_case(b"IF")
            || word.eq_ignore_ascii_case(b"NOT")
            || word.eq_ignore_ascii_case(b"EXISTS")
            || word.eq_ignore_ascii_case(b"OR")
            || word.eq_ignore_ascii_case(b"REPLACE")
            || word.eq_ignore_ascii_case(b"TEMPORARY")
            || word.eq_ignore_ascii_case(b"TEMP")
            || word.eq_ignore_ascii_case(b"UNIQUE")
            || word.eq_ignore_ascii_case(b"MATERIALIZED")
            || word.eq_ignore_ascii_case(b"RECURSIVE")
            || word.eq_ignore_ascii_case(b"ONLY")
        {
            return (palette.keyword, PrevSig::ObjectTarget);
        }
        return (palette.default, PrevSig::ObjectTarget);
    }

    // SQL Server 独立批处理指令 `GO [count]`
    if policy.tsql_batch_go
        && first_token_on_line
        && word.eq_ignore_ascii_case(b"GO")
        && is_tsql_standalone_go(rest_of_line)
    {
        return (palette.keyword, PrevSig::Other);
    }

    // 布尔字面量与 NULL / 伪列常量
    if word.eq_ignore_ascii_case(b"TRUE") || word.eq_ignore_ascii_case(b"FALSE") {
        return (palette.boolean, PrevSig::ValueOrIdent);
    }
    if word.eq_ignore_ascii_case(b"NULL") || word.eq_ignore_ascii_case(b"UNKNOWN") {
        return (palette.constant, PrevSig::ValueOrIdent);
    }

    // 数据类型（包括带长度参数的 `VARCHAR(255)` / `DECIMAL(10, 2)`，始终渲染为类型色）
    if sorted_words_contains(SQL_DATA_TYPES, word) {
        return (palette.type_, PrevSig::Other);
    }

    // 无括号内置时间/会话伪函数
    if sorted_words_contains(SQL_NILADIC_FUNCTIONS, word) {
        return (palette.function, PrevSig::ValueOrIdent);
    }

    // 括号前瞻识别函数调用（排除 `IN (...)`、`VALUES (...)`、`OVER (...)` 等语法子句关键字）
    if followed_by_paren && !sorted_words_contains(NON_FUNCTION_PAREN_WORDS, word) {
        return (palette.function, PrevSig::Other);
    }

    if sorted_words_contains(SQL_KEYWORDS, word) {
        let next_sig = if sorted_words_contains(OBJECT_TARGET_KEYWORDS, word) {
            PrevSig::ObjectTarget
        } else {
            PrevSig::Other
        };
        return (palette.keyword, next_sig);
    }

    (palette.default, PrevSig::ValueOrIdent)
}

#[inline]
fn scan_number_end(bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    if bytes[start] == b'0'
        && let Some(&next) = bytes.get(start + 1)
    {
        if matches!(next, b'x' | b'X') {
            let mut j = start + 2;
            while j < len && (bytes[j].is_ascii_hexdigit() || bytes[j] == b'_') {
                j += 1;
            }
            return j;
        }
        if matches!(next, b'b' | b'B') {
            let mut j = start + 2;
            while j < len && matches!(bytes[j], b'0' | b'1' | b'_') {
                j += 1;
            }
            return j;
        }
    }

    let mut j = start;
    let mut saw_dot = bytes[start] == b'.';
    if saw_dot {
        j += 1;
    }
    while j < len && (bytes[j].is_ascii_digit() || bytes[j] == b'_') {
        j += 1;
    }
    if !saw_dot && j < len && bytes[j] == b'.' && bytes.get(j + 1) != Some(&b'.') {
        saw_dot = true;
        j += 1;
        while j < len && (bytes[j].is_ascii_digit() || bytes[j] == b'_') {
            j += 1;
        }
    }
    let _ = saw_dot;
    if j < len && matches!(bytes[j], b'e' | b'E') {
        let mut exp = j + 1;
        if exp < len && matches!(bytes[exp], b'+' | b'-') {
            exp += 1;
        }
        if exp < len && bytes[exp].is_ascii_digit() {
            while exp < len && (bytes[exp].is_ascii_digit() || bytes[exp] == b'_') {
                exp += 1;
            }
            j = exp;
        }
    }
    j
}

#[inline]
fn scan_operator_end(bytes: &[u8], start: usize) -> usize {
    let mut j = start;
    while j < bytes.len()
        && matches!(
            bytes[j],
            b'=' | b'<'
                | b'>'
                | b'!'
                | b'+'
                | b'-'
                | b'*'
                | b'/'
                | b'%'
                | b'|'
                | b'&'
                | b'^'
                | b'~'
                | b'?'
                | b'@'
                | b'#'
                | b':'
        )
    {
        // 不吞掉紧随运算符之后的注释或绑定参数起始符。
        if j > start {
            if bytes[j] == b'-' && bytes.get(j + 1) == Some(&b'-') {
                break;
            }
            if bytes[j] == b'/' && bytes.get(j + 1) == Some(&b'*') {
                break;
            }
            if matches!(bytes[j], b':' | b'@' | b'#') {
                break;
            }
        }
        j += 1;
    }
    j
}

#[inline]
fn cmp_ascii_upper_word(table_upper: &[u8], probe: &[u8]) -> std::cmp::Ordering {
    for (&a, &b) in table_upper.iter().zip(probe.iter()) {
        match a.cmp(&b.to_ascii_uppercase()) {
            std::cmp::Ordering::Equal => {}
            non_eq => return non_eq,
        }
    }
    table_upper.len().cmp(&probe.len())
}

#[inline]
fn sorted_words_contains(table: &[&str], word: &[u8]) -> bool {
    table
        .binary_search_by(|entry| cmp_ascii_upper_word(entry.as_bytes(), word))
        .is_ok()
}

// ======================= 代码折叠扫描（Bounded Fold Ranges） =======================

#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockFoldKind {
    Begin,
    Case,
    If,
    Loop,
}

fn compute_sql_fold_ranges(
    policy: SqlLexicalPolicy,
    db_type: Option<DbType>,
    text: &Rope,
) -> Vec<FoldRange> {
    compute_sql_fold_ranges_with_meta(policy, db_type, text).0
}

fn compute_sql_fold_ranges_with_meta(
    policy: SqlLexicalPolicy,
    db_type: Option<DbType>,
    text: &Rope,
) -> (Vec<FoldRange>, Vec<u64>, bool) {
    if text.len() > FOLD_SCAN_MAX_BYTES {
        return (Vec::new(), Vec::new(), false);
    }
    let num_lines = text.lines_len();
    if num_lines < 2 {
        let mut sigs = Vec::with_capacity(num_lines);
        for row in 0..num_lines {
            let line_slice = text.slice_line(row);
            let sig = match line_slice.as_str() {
                Some(s) => compute_line_fold_sig(policy, db_type, LineState::Normal, s.as_bytes()),
                None => {
                    let owned = line_slice.to_string();
                    compute_line_fold_sig(policy, db_type, LineState::Normal, owned.as_bytes())
                }
            };
            sigs.push(sig);
        }
        return (Vec::new(), sigs, false);
    }

    let mut candidates: Vec<FoldRange> = Vec::new();
    let mut sigs: Vec<u64> = Vec::with_capacity(num_lines);
    let mut paren_stack: Vec<usize> = Vec::new();
    let mut block_stack: Vec<(BlockFoldKind, usize)> = Vec::new();
    let mut region_stack: Vec<usize> = Vec::new();
    let mut comment_open_line: Option<usize> = None;
    let mut state = LineState::Normal;

    for row in 0..num_lines {
        let line_slice = text.slice_line(row);
        let owned;
        let bytes = match line_slice.as_str() {
            Some(s) => s.as_bytes(),
            None => {
                owned = line_slice.to_string();
                owned.as_bytes()
            }
        };
        sigs.push(compute_line_fold_sig(policy, db_type, state, bytes));
        state = scan_line_folds(
            policy,
            db_type,
            row,
            bytes,
            state,
            &mut comment_open_line,
            &mut paren_stack,
            &mut block_stack,
            &mut region_stack,
            &mut candidates,
        );
    }

    let has_unclosed = !paren_stack.is_empty()
        || !block_stack.is_empty()
        || !region_stack.is_empty()
        || comment_open_line.is_some();

    // 保留有效折叠区间（`FoldMap` 隐藏 `(start_line + 1)..=(end_line - 1)`，故要求 `end_line >= start_line + 2`）。
    candidates.retain(|r| r.end_line >= r.start_line + 2 && r.end_line <= num_lines);
    // 同一起始行优先保留跨度更大的外层折叠块。
    candidates.sort_by(|a, b| {
        a.start_line
            .cmp(&b.start_line)
            .then_with(|| b.end_line.cmp(&a.end_line))
    });
    candidates.dedup_by_key(|r| r.start_line);
    (candidates, sigs, has_unclosed)
}

/// 计算单行结构折叠事件签名（O(line_len)）：覆盖 `scan_line_folds` 中所有可影响折叠起止的事件序列。
fn compute_line_fold_sig(
    policy: SqlLexicalPolicy,
    db_type: Option<DbType>,
    mut state: LineState,
    bytes: &[u8],
) -> u64 {
    let mut h = DefaultHasher::new();
    state.hash(&mut h);
    let len = bytes.len();
    let mut i = 0usize;
    let mut prev_end_kw = false;

    while i < len {
        match state {
            LineState::BlockComment { mut depth } => {
                if policy.nested_block_comments
                    && bytes[i] == b'/'
                    && i + 1 < len
                    && bytes[i + 1] == b'*'
                {
                    depth = depth.saturating_add(1);
                    state = LineState::BlockComment { depth };
                    1u8.hash(&mut h);
                    depth.hash(&mut h);
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    i += 2;
                    if policy.nested_block_comments && depth > 1 {
                        depth -= 1;
                        state = LineState::BlockComment { depth };
                        2u8.hash(&mut h);
                        depth.hash(&mut h);
                    } else {
                        state = LineState::Normal;
                        let trailing_empty = trim_ascii_ws(&bytes[i..]).is_empty();
                        3u8.hash(&mut h);
                        trailing_empty.hash(&mut h);
                    }
                } else {
                    i += 1;
                }
            }
            LineState::SingleQuote { backslash_escape } => {
                if backslash_escape && bytes[i] == b'\\' {
                    i = if i + 1 < len {
                        next_utf8_char_end(bytes, i + 1)
                    } else {
                        len
                    };
                } else if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                    } else {
                        state = LineState::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            LineState::DollarQuote { tag_hash, tag_len } => {
                if matches_dollar_quote_close(bytes, i, tag_hash, tag_len) {
                    i += (tag_len as usize) + 2;
                    state = LineState::Normal;
                } else {
                    i += 1;
                }
            }
            LineState::OracleQQuote { close_byte } => {
                if bytes[i] == close_byte && i + 1 < len && bytes[i + 1] == b'\'' {
                    i += 2;
                    state = LineState::Normal;
                } else {
                    i += 1;
                }
            }
            LineState::DoubleQuoteIdent => {
                if policy.backslash_escapes && bytes[i] == b'\\' {
                    i = if i + 1 < len {
                        next_utf8_char_end(bytes, i + 1)
                    } else {
                        len
                    };
                } else if bytes[i] == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                    } else {
                        state = LineState::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            LineState::BacktickIdent => {
                if bytes[i] == b'`' {
                    if i + 1 < len && bytes[i + 1] == b'`' {
                        i += 2;
                    } else {
                        state = LineState::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            LineState::BracketIdent => {
                if bytes[i] == b']' {
                    if i + 1 < len && bytes[i + 1] == b']' {
                        i += 2;
                    } else {
                        state = LineState::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            LineState::Normal => {
                let b = bytes[i];
                if b.is_ascii_whitespace() {
                    i += 1;
                    continue;
                }
                if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
                    if let Some(is_open) = parse_region_directive(&bytes[(i + 2)..]) {
                        4u8.hash(&mut h);
                        is_open.hash(&mut h);
                    }
                    break;
                }
                if policy.hash_comments && b == b'#' {
                    break;
                }
                if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    state = LineState::BlockComment { depth: 1 };
                    5u8.hash(&mut h);
                    i += 2;
                    continue;
                }
                if b == b'\'' {
                    state = LineState::SingleQuote {
                        backslash_escape: policy.backslash_escapes,
                    };
                    prev_end_kw = false;
                    i += 1;
                    continue;
                }
                if b == b'"' {
                    state = LineState::DoubleQuoteIdent;
                    prev_end_kw = false;
                    i += 1;
                    continue;
                }
                if policy.backtick_identifiers && b == b'`' {
                    state = LineState::BacktickIdent;
                    prev_end_kw = false;
                    i += 1;
                    continue;
                }
                if policy.bracket_identifiers && b == b'[' {
                    let mut j = i + 1;
                    let mut closed = false;
                    while j < len {
                        if bytes[j] == b']' {
                            if j + 1 < len && bytes[j + 1] == b']' {
                                j += 2;
                            } else {
                                closed = true;
                                j += 1;
                                break;
                            }
                        } else {
                            j += 1;
                        }
                    }
                    prev_end_kw = false;
                    if closed {
                        i = j;
                    } else if db_type == Some(DbType::SqlServer) {
                        state = LineState::BracketIdent;
                        i = len;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                if policy.dollar_quotes
                    && b == b'$'
                    && let Some((delim_len, tag_hash, tag_len)) = match_dollar_quote_open(bytes, i)
                {
                    state = LineState::DollarQuote { tag_hash, tag_len };
                    prev_end_kw = false;
                    i += delim_len;
                    continue;
                }
                if b == b'(' {
                    6u8.hash(&mut h);
                    prev_end_kw = false;
                    i += 1;
                    continue;
                }
                if b == b')' {
                    7u8.hash(&mut h);
                    prev_end_kw = false;
                    i += 1;
                    continue;
                }
                if is_ident_start(b) {
                    if let Some((prefix_len, next_state)) =
                        match_prefixed_string_open(policy, bytes, i)
                    {
                        state = next_state;
                        prev_end_kw = false;
                        i += prefix_len;
                        continue;
                    }
                    let mut j = i + 1;
                    while j < len && is_ident_continue(bytes[j]) {
                        j += 1;
                    }
                    let word = &bytes[i..j];
                    let rest = &bytes[j..];
                    if prev_end_kw {
                        prev_end_kw = false;
                        let code: u8 = if word.eq_ignore_ascii_case(b"IF") {
                            11
                        } else if word.eq_ignore_ascii_case(b"LOOP") {
                            12
                        } else if word.eq_ignore_ascii_case(b"CASE") {
                            13
                        } else {
                            10
                        };
                        code.hash(&mut h);
                    } else if word.eq_ignore_ascii_case(b"END") {
                        prev_end_kw = true;
                    } else if word.eq_ignore_ascii_case(b"BEGIN") {
                        let next = next_word_on_line(rest);
                        let is_tx = rest_first_non_ws_is_semicolon(rest)
                            || next.is_some_and(|w| {
                                w.eq_ignore_ascii_case(b"TRANSACTION")
                                    || w.eq_ignore_ascii_case(b"TRAN")
                                    || w.eq_ignore_ascii_case(b"WORK")
                                    || w.eq_ignore_ascii_case(b"DEFERRED")
                                    || w.eq_ignore_ascii_case(b"IMMEDIATE")
                                    || w.eq_ignore_ascii_case(b"EXCLUSIVE")
                            });
                        if !is_tx {
                            20u8.hash(&mut h);
                        }
                    } else if word.eq_ignore_ascii_case(b"CASE") {
                        21u8.hash(&mut h);
                    } else if word.eq_ignore_ascii_case(b"IF") {
                        if line_ends_with_word(rest, b"THEN") {
                            22u8.hash(&mut h);
                        }
                    } else if word.eq_ignore_ascii_case(b"LOOP") {
                        23u8.hash(&mut h);
                    }
                    i = j;
                    continue;
                }
                if prev_end_kw {
                    10u8.hash(&mut h);
                    prev_end_kw = false;
                    i += 1;
                    continue;
                }
                i = next_utf8_char_end(bytes, i);
            }
        }
    }

    if prev_end_kw {
        10u8.hash(&mut h);
    }
    let exit_state =
        if matches!(state, LineState::BracketIdent) && db_type != Some(DbType::SqlServer) {
            LineState::Normal
        } else {
            state
        };
    exit_state.hash(&mut h);
    h.finish()
}

#[allow(clippy::too_many_arguments)]
fn scan_line_folds(
    policy: SqlLexicalPolicy,
    db_type: Option<DbType>,
    row: usize,
    bytes: &[u8],
    mut state: LineState,
    comment_open_line: &mut Option<usize>,
    paren_stack: &mut Vec<usize>,
    block_stack: &mut Vec<(BlockFoldKind, usize)>,
    region_stack: &mut Vec<usize>,
    candidates: &mut Vec<FoldRange>,
) -> LineState {
    let len = bytes.len();
    let mut i = 0usize;
    let mut prev_end_kw = false;

    while i < len {
        match state {
            LineState::BlockComment { mut depth } => {
                if policy.nested_block_comments
                    && bytes[i] == b'/'
                    && i + 1 < len
                    && bytes[i + 1] == b'*'
                {
                    depth = depth.saturating_add(1);
                    state = LineState::BlockComment { depth };
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    i += 2;
                    if policy.nested_block_comments && depth > 1 {
                        depth -= 1;
                        state = LineState::BlockComment { depth };
                    } else {
                        state = LineState::Normal;
                        if let Some(open_row) = comment_open_line.take()
                            && row > open_row
                        {
                            let rest_trimmed = trim_ascii_ws(&bytes[i..]);
                            let end_line = if rest_trimmed.is_empty() {
                                row + 1
                            } else {
                                row
                            };
                            if end_line >= open_row + 2 {
                                candidates.push(FoldRange::new(open_row, end_line));
                            }
                        }
                    }
                } else {
                    i += 1;
                }
            }
            LineState::SingleQuote { backslash_escape } => {
                if backslash_escape && bytes[i] == b'\\' {
                    i = if i + 1 < len {
                        next_utf8_char_end(bytes, i + 1)
                    } else {
                        len
                    };
                } else if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                    } else {
                        state = LineState::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            LineState::DollarQuote { tag_hash, tag_len } => {
                if matches_dollar_quote_close(bytes, i, tag_hash, tag_len) {
                    i += (tag_len as usize) + 2;
                    state = LineState::Normal;
                } else {
                    i += 1;
                }
            }
            LineState::OracleQQuote { close_byte } => {
                if bytes[i] == close_byte && i + 1 < len && bytes[i + 1] == b'\'' {
                    i += 2;
                    state = LineState::Normal;
                } else {
                    i += 1;
                }
            }
            LineState::DoubleQuoteIdent => {
                if policy.backslash_escapes && bytes[i] == b'\\' {
                    i = if i + 1 < len {
                        next_utf8_char_end(bytes, i + 1)
                    } else {
                        len
                    };
                } else if bytes[i] == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                    } else {
                        state = LineState::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            LineState::BacktickIdent => {
                if bytes[i] == b'`' {
                    if i + 1 < len && bytes[i + 1] == b'`' {
                        i += 2;
                    } else {
                        state = LineState::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            LineState::BracketIdent => {
                if bytes[i] == b']' {
                    if i + 1 < len && bytes[i + 1] == b']' {
                        i += 2;
                    } else {
                        state = LineState::Normal;
                        i += 1;
                    }
                } else {
                    i += 1;
                }
            }
            LineState::Normal => {
                let b = bytes[i];
                if b.is_ascii_whitespace() {
                    i += 1;
                    continue;
                }
                if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
                    match parse_region_directive(&bytes[(i + 2)..]) {
                        Some(true) => region_stack.push(row),
                        Some(false) => {
                            if let Some(open_row) = region_stack.pop()
                                && row > open_row
                            {
                                candidates.push(FoldRange::new(open_row, row + 1));
                            }
                        }
                        None => {}
                    }
                    break;
                }
                if policy.hash_comments && b == b'#' {
                    break;
                }
                if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    *comment_open_line = Some(row);
                    state = LineState::BlockComment { depth: 1 };
                    i += 2;
                    continue;
                }
                if b == b'\'' {
                    state = LineState::SingleQuote {
                        backslash_escape: policy.backslash_escapes,
                    };
                    prev_end_kw = false;
                    i += 1;
                    continue;
                }
                if b == b'"' {
                    state = LineState::DoubleQuoteIdent;
                    prev_end_kw = false;
                    i += 1;
                    continue;
                }
                if policy.backtick_identifiers && b == b'`' {
                    state = LineState::BacktickIdent;
                    prev_end_kw = false;
                    i += 1;
                    continue;
                }
                if policy.bracket_identifiers && b == b'[' {
                    let mut j = i + 1;
                    let mut closed = false;
                    while j < len {
                        if bytes[j] == b']' {
                            if j + 1 < len && bytes[j + 1] == b']' {
                                j += 2;
                            } else {
                                closed = true;
                                j += 1;
                                break;
                            }
                        } else {
                            j += 1;
                        }
                    }
                    prev_end_kw = false;
                    if closed {
                        i = j;
                    } else if db_type == Some(DbType::SqlServer) {
                        state = LineState::BracketIdent;
                        i = len;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                if policy.dollar_quotes
                    && b == b'$'
                    && let Some((delim_len, tag_hash, tag_len)) = match_dollar_quote_open(bytes, i)
                {
                    state = LineState::DollarQuote { tag_hash, tag_len };
                    prev_end_kw = false;
                    i += delim_len;
                    continue;
                }
                if b == b'(' {
                    paren_stack.push(row);
                    prev_end_kw = false;
                    i += 1;
                    continue;
                }
                if b == b')' {
                    if let Some(open_row) = paren_stack.pop()
                        && row >= open_row + 2
                    {
                        candidates.push(FoldRange::new(open_row, row));
                    }
                    prev_end_kw = false;
                    i += 1;
                    continue;
                }
                if is_ident_start(b) {
                    if let Some((prefix_len, next_state)) =
                        match_prefixed_string_open(policy, bytes, i)
                    {
                        state = next_state;
                        prev_end_kw = false;
                        i += prefix_len;
                        continue;
                    }
                    let mut j = i + 1;
                    while j < len && is_ident_continue(bytes[j]) {
                        j += 1;
                    }
                    let word = &bytes[i..j];
                    handle_fold_keyword(
                        word,
                        &bytes[j..],
                        row,
                        &mut prev_end_kw,
                        block_stack,
                        candidates,
                    );
                    i = j;
                    continue;
                }
                if b == b';' && prev_end_kw {
                    // `END;` 闭合栈顶 `BEGIN` 或 `CASE`
                    if let Some((_, open_row)) = pop_matching_block(block_stack, None)
                        && row >= open_row + 2
                    {
                        candidates.push(FoldRange::new(open_row, row));
                    }
                    prev_end_kw = false;
                    i += 1;
                    continue;
                }
                if prev_end_kw {
                    if let Some((_, open_row)) = pop_matching_block(block_stack, None)
                        && row >= open_row + 2
                    {
                        candidates.push(FoldRange::new(open_row, row));
                    }
                    prev_end_kw = false;
                }
                i = next_utf8_char_end(bytes, i);
            }
        }
    }

    if prev_end_kw
        && let Some((_, open_row)) = pop_matching_block(block_stack, None)
        && row >= open_row + 2
    {
        candidates.push(FoldRange::new(open_row, row));
    }

    if matches!(state, LineState::BracketIdent) && db_type != Some(DbType::SqlServer) {
        LineState::Normal
    } else {
        state
    }
}

fn handle_fold_keyword(
    word: &[u8],
    rest_of_line: &[u8],
    row: usize,
    prev_end_kw: &mut bool,
    block_stack: &mut Vec<(BlockFoldKind, usize)>,
    candidates: &mut Vec<FoldRange>,
) {
    if *prev_end_kw {
        *prev_end_kw = false;
        let specific = if word.eq_ignore_ascii_case(b"IF") {
            Some(BlockFoldKind::If)
        } else if word.eq_ignore_ascii_case(b"LOOP") {
            Some(BlockFoldKind::Loop)
        } else if word.eq_ignore_ascii_case(b"CASE") {
            Some(BlockFoldKind::Case)
        } else {
            None
        };
        if let Some((_, open_row)) = pop_matching_block(block_stack, specific)
            && row >= open_row + 2
        {
            candidates.push(FoldRange::new(open_row, row));
        }
        return;
    }

    if word.eq_ignore_ascii_case(b"END") {
        *prev_end_kw = true;
        return;
    }

    if word.eq_ignore_ascii_case(b"BEGIN") {
        // 排除事务控制单句 `BEGIN;` / `BEGIN TRANSACTION` / `BEGIN WORK` / `BEGIN DEFERRED`
        let next = next_word_on_line(rest_of_line);
        let is_tx = rest_first_non_ws_is_semicolon(rest_of_line)
            || next.is_some_and(|w| {
                w.eq_ignore_ascii_case(b"TRANSACTION")
                    || w.eq_ignore_ascii_case(b"TRAN")
                    || w.eq_ignore_ascii_case(b"WORK")
                    || w.eq_ignore_ascii_case(b"DEFERRED")
                    || w.eq_ignore_ascii_case(b"IMMEDIATE")
                    || w.eq_ignore_ascii_case(b"EXCLUSIVE")
            });
        if !is_tx {
            block_stack.push((BlockFoldKind::Begin, row));
        }
    } else if word.eq_ignore_ascii_case(b"CASE") {
        block_stack.push((BlockFoldKind::Case, row));
    } else if word.eq_ignore_ascii_case(b"IF") {
        // 仅在行末带 `THEN`（PL/SQL / MySQL 块级 `IF ... THEN`）时压栈，排除 `IF EXISTS` / `IF(a,b,c)`
        if line_ends_with_word(rest_of_line, b"THEN") {
            block_stack.push((BlockFoldKind::If, row));
        }
    } else if word.eq_ignore_ascii_case(b"LOOP") {
        block_stack.push((BlockFoldKind::Loop, row));
    }
}

fn pop_matching_block(
    stack: &mut Vec<(BlockFoldKind, usize)>,
    specific: Option<BlockFoldKind>,
) -> Option<(BlockFoldKind, usize)> {
    match specific {
        Some(target) => {
            let pos = stack.iter().rposition(|(k, _)| *k == target)?;
            let item = stack[pos];
            stack.truncate(pos);
            Some(item)
        }
        None => {
            let pos = stack
                .iter()
                .rposition(|(k, _)| matches!(k, BlockFoldKind::Begin | BlockFoldKind::Case))?;
            let item = stack[pos];
            stack.truncate(pos);
            Some(item)
        }
    }
}

#[inline]
fn trim_ascii_ws(mut bytes: &[u8]) -> &[u8] {
    while let Some(&first) = bytes.first() {
        if first.is_ascii_whitespace() {
            bytes = &bytes[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = bytes.last() {
        if last.is_ascii_whitespace() {
            bytes = &bytes[..bytes.len() - 1];
        } else {
            break;
        }
    }
    bytes
}

#[inline]
fn rest_first_non_ws_is_semicolon(bytes: &[u8]) -> bool {
    trim_ascii_ws(bytes).first().copied() == Some(b';')
}

#[inline]
fn next_word_on_line(bytes: &[u8]) -> Option<&[u8]> {
    let trimmed = trim_ascii_ws(bytes);
    let first = *trimmed.first()?;
    if !is_ident_start(first) {
        return None;
    }
    let mut end = 1;
    while end < trimmed.len() && is_ident_continue(trimmed[end]) {
        end += 1;
    }
    Some(&trimmed[..end])
}

#[inline]
fn line_ends_with_word(bytes: &[u8], expected_upper: &[u8]) -> bool {
    let mut code = bytes;
    // 剥离行尾 `--` 注释
    for idx in 0..code.len().saturating_sub(1) {
        if code[idx] == b'-' && code[idx + 1] == b'-' {
            code = &code[..idx];
            break;
        }
    }
    let trimmed = trim_ascii_ws(code);
    if trimmed.len() < expected_upper.len() {
        return false;
    }
    let start = trimmed.len() - expected_upper.len();
    if start > 0 && is_ident_continue(trimmed[start - 1]) {
        return false;
    }
    trimmed[start..].eq_ignore_ascii_case(expected_upper)
}

/// 解析 `-- region` / `-- #region`（返回 `Some(true)`）或 `-- endregion` / `-- #endregion`（返回 `Some(false)`）。
fn parse_region_directive(comment_body: &[u8]) -> Option<bool> {
    let mut s = trim_ascii_ws(comment_body);
    if s.first().copied() == Some(b'#') {
        s = trim_ascii_ws(&s[1..]);
    }
    if s.len() >= 6
        && s[..6].eq_ignore_ascii_case(b"REGION")
        && s.get(6).is_none_or(|b| b.is_ascii_whitespace())
    {
        return Some(true);
    }
    if s.len() >= 9
        && s[..9].eq_ignore_ascii_case(b"ENDREGION")
        && s.get(9).is_none_or(|b| b.is_ascii_whitespace())
    {
        return Some(false);
    }
    None
}

// ======================= 静态有序词表（严格按 ASCII 大写字典序排列） =======================

/// 后接目标对象标识符（即使后接 `(` 也不作为函数调用染色）的前导关键字。
static OBJECT_TARGET_KEYWORDS: &[&str] = &[
    "INDEX", "INTO", "TABLE", "TRIGGER", "UPDATE", "VIEW", "WITH",
];

/// 无参内置函数与会话时间伪列。
static SQL_NILADIC_FUNCTIONS: &[&str] = &[
    "CURRENT_DATE",
    "CURRENT_SCHEMA",
    "CURRENT_TIME",
    "CURRENT_TIMESTAMP",
    "CURRENT_USER",
    "LOCALTIME",
    "LOCALTIMESTAMP",
    "ROWNUM",
    "SESSION_USER",
    "SQLCODE",
    "SQLERRM",
    "SYSDATE",
    "SYSTEM_USER",
    "SYSTIMESTAMP",
];

/// SQL 数据类型词表（严格按 ASCII 大写字典序）。
static SQL_DATA_TYPES: &[&str] = &[
    "BIGINT",
    "BIGSERIAL",
    "BINARY",
    "BIT",
    "BLOB",
    "BOOL",
    "BOOLEAN",
    "BPCHAR",
    "BYTEA",
    "CHAR",
    "CHARACTER",
    "CITEXT",
    "CLOB",
    "DATE",
    "DATETIME",
    "DATETIME2",
    "DATETIME64",
    "DATETIMEOFFSET",
    "DEC",
    "DECIMAL",
    "DOUBLE",
    "ENUM",
    "ENUM16",
    "ENUM8",
    "FIXED",
    "FIXEDSTRING",
    "FLOAT",
    "FLOAT32",
    "FLOAT4",
    "FLOAT64",
    "FLOAT8",
    "GEOGRAPHY",
    "GEOMETRY",
    "HSTORE",
    "INET",
    "INT",
    "INT1",
    "INT128",
    "INT16",
    "INT2",
    "INT256",
    "INT32",
    "INT4",
    "INT64",
    "INT8",
    "INTEGER",
    "INTERVAL",
    "IPV4",
    "IPV6",
    "JSON",
    "JSONB",
    "LONGBLOB",
    "LONGTEXT",
    "LOWCARDINALITY",
    "MACADDR",
    "MEDIUMBLOB",
    "MEDIUMINT",
    "MEDIUMTEXT",
    "MONEY",
    "NCHAR",
    "NCLOB",
    "NESTED",
    "NTEXT",
    "NULLABLE",
    "NUMBER",
    "NUMERIC",
    "NVARCHAR",
    "NVARCHAR2",
    "OID",
    "PLS_INTEGER",
    "RAW",
    "REAL",
    "ROWID",
    "ROWVERSION",
    "SERIAL",
    "SERIAL2",
    "SERIAL4",
    "SERIAL8",
    "SMALLDATETIME",
    "SMALLINT",
    "SMALLMONEY",
    "SMALLSERIAL",
    "STRING",
    "SYS_REFCURSOR",
    "TEXT",
    "TIME",
    "TIMESTAMP",
    "TIMESTAMPTZ",
    "TIMETZ",
    "TINYBLOB",
    "TINYINT",
    "TINYTEXT",
    "TSQUERY",
    "TSVECTOR",
    "TUPLE",
    "UINT128",
    "UINT16",
    "UINT256",
    "UINT32",
    "UINT64",
    "UINT8",
    "UNIQUEIDENTIFIER",
    "UROWID",
    "UUID",
    "VARBINARY",
    "VARCHAR",
    "VARCHAR2",
    "VARYING",
    "XML",
    "XMLTYPE",
    "YEAR",
];

/// 后接 `(` 但属于 SQL 语法子句而非函数调用的关键字（严格按 ASCII 大写字典序）。
static NON_FUNCTION_PAREN_WORDS: &[&str] = &[
    "ADD",
    "ALL",
    "ALTER",
    "ALWAYS",
    "AND",
    "ANY",
    "ARRAY",
    "AS",
    "ASC",
    "BETWEEN",
    "BY",
    "CASE",
    "CHECK",
    "CLUSTER",
    "COLLATE",
    "COLUMN",
    "COLUMNS",
    "CONFLICT",
    "CONSTRAINT",
    "CREATE",
    "CROSS",
    "CUBE",
    "DEFAULT",
    "DELETE",
    "DESC",
    "DISTINCT",
    "DISTRIBUTED",
    "DO",
    "DROP",
    "ELSE",
    "ELSEIF",
    "ELSIF",
    "END",
    "ENGINE",
    "EXCEPT",
    "EXCLUDE",
    "EXISTS",
    "EXPLAIN",
    "FETCH",
    "FILTER",
    "FOR",
    "FOREIGN",
    "FORMAT",
    "FROM",
    "FULL",
    "FUNCTION",
    "GENERATED",
    "GRANT",
    "GROUP",
    "GROUPING",
    "HAVING",
    "IDENTIFIED",
    "IN",
    "INCLUDE",
    "INDEX",
    "INNER",
    "INSERT",
    "INTERSECT",
    "INTO",
    "IS",
    "JOIN",
    "KEY",
    "LATERAL",
    "LEFT",
    "LIKE",
    "LIMIT",
    "LOOP",
    "MAP",
    "MATCHED",
    "MERGE",
    "MODIFY",
    "NATURAL",
    "NOT",
    "OFFSET",
    "ON",
    "ONLY",
    "OPEN",
    "OR",
    "ORDER",
    "OUTER",
    "OVER",
    "OVERLAPS",
    "PARTITION",
    "PIVOT",
    "POLICY",
    "PRAGMA",
    "PREWHERE",
    "PRIMARY",
    "PROCEDURE",
    "REFERENCES",
    "RENAME",
    "RETURN",
    "RETURNING",
    "RETURNS",
    "REVOKE",
    "RIGHT",
    "ROLLUP",
    "ROW",
    "ROWS",
    "SAMPLE",
    "SELECT",
    "SET",
    "SETTINGS",
    "SIMILAR",
    "SOME",
    "STORED",
    "STRUCT",
    "TABLE",
    "TABLESAMPLE",
    "TABLESPACE",
    "THEN",
    "TO",
    "TOP",
    "TRIGGER",
    "UNION",
    "UNIQUE",
    "UNPIVOT",
    "UNTIL",
    "UPDATE",
    "USING",
    "VALUES",
    "VIEW",
    "VIRTUAL",
    "WHEN",
    "WHERE",
    "WHILE",
    "WINDOW",
    "WITH",
    "WITHIN",
    "XOR",
];

/// 覆盖 11 方言（ANSI SQL / PostgreSQL / MySQL / MariaDB / Oracle PL/SQL / 达梦 /
/// OceanBase / SQL Server T-SQL / SQLite / ClickHouse / H2）的核心关键字表（严格按 ASCII 大写字典序）。
static SQL_KEYWORDS: &[&str] = &[
    "ABORT",
    "ACTION",
    "ADD",
    "ADMIN",
    "AFTER",
    "ALL",
    "ALTER",
    "ALWAYS",
    "ANALYZE",
    "AND",
    "ANTI",
    "ANY",
    "ARRAY",
    "AS",
    "ASC",
    "ASOF",
    "ASSERTION",
    "ATTACH",
    "AUTHORIZATION",
    "AUTOINCREMENT",
    "AUTO_INCREMENT",
    "BACKUP",
    "BEFORE",
    "BEGIN",
    "BETWEEN",
    "BODY",
    "BOTH",
    "BREAK",
    "BULK",
    "BY",
    "CACHE",
    "CALL",
    "CASCADE",
    "CASCADED",
    "CASE",
    "CAST",
    "CATALOG",
    "CATCH",
    "CHANGE",
    "CHARSET",
    "CHECK",
    "CHECKPOINT",
    "CLOSE",
    "CLUSTER",
    "CLUSTERED",
    "CODEC",
    "COLLATE",
    "COLLATION",
    "COLLECT",
    "COLUMN",
    "COLUMNS",
    "COMMENT",
    "COMMIT",
    "COMMITTED",
    "CONCURRENTLY",
    "CONFLICT",
    "CONNECT",
    "CONNECTION",
    "CONSTANT",
    "CONSTRAINT",
    "CONSTRAINTS",
    "CONTINUE",
    "COPY",
    "CREATE",
    "CROSS",
    "CUBE",
    "CURRENT",
    "CURSOR",
    "CYCLE",
    "DATA",
    "DATABASE",
    "DATABASES",
    "DEALLOCATE",
    "DECLARE",
    "DEFAULT",
    "DEFERRABLE",
    "DEFERRED",
    "DEFINER",
    "DELAYED",
    "DELETE",
    "DELIMITER",
    "DESC",
    "DESCRIBE",
    "DETACH",
    "DETERMINISTIC",
    "DISABLE",
    "DISCARD",
    "DISTINCT",
    "DISTINCTROW",
    "DISTRIBUTED",
    "DO",
    "DOMAIN",
    "DROP",
    "DUPLICATE",
    "EACH",
    "ELSE",
    "ELSEIF",
    "ELSIF",
    "ENABLE",
    "ENCLOSED",
    "ENCODING",
    "END",
    "ENGINE",
    "ENGINES",
    "ESCAPE",
    "ESCAPED",
    "EVENT",
    "EXCEPT",
    "EXCEPTION",
    "EXCLUDE",
    "EXCLUSIVE",
    "EXEC",
    "EXECUTE",
    "EXISTS",
    "EXIT",
    "EXPLAIN",
    "EXTENSION",
    "EXTERNAL",
    "EXTRACT",
    "FETCH",
    "FIELDS",
    "FILE",
    "FILLFACTOR",
    "FILTER",
    "FINAL",
    "FIRST",
    "FLUSH",
    "FOLLOWING",
    "FOR",
    "FORCE",
    "FOREIGN",
    "FORMAT",
    "FREEZE",
    "FROM",
    "FULL",
    "FULLTEXT",
    "FUNCTION",
    "FUNCTIONS",
    "GENERATED",
    "GLOBAL",
    "GOTO",
    "GRANT",
    "GRANTS",
    "GROUP",
    "GROUPING",
    "GROUPS",
    "HANDLER",
    "HAVING",
    "HIGH_PRIORITY",
    "IDENTITY",
    "IF",
    "IGNORE",
    "ILIKE",
    "IMMEDIATE",
    "IMMUTABLE",
    "IN",
    "INCLUDE",
    "INCREMENT",
    "INDEX",
    "INDEXES",
    "INFILE",
    "INHERIT",
    "INHERITS",
    "INITIALLY",
    "INNER",
    "INOUT",
    "INSENSITIVE",
    "INSERT",
    "INSTEAD",
    "INTERSECT",
    "INTO",
    "INVOKER",
    "IS",
    "ISOLATION",
    "ITERATE",
    "JOIN",
    "KEY",
    "KEYS",
    "KILL",
    "LANGUAGE",
    "LAST",
    "LATERAL",
    "LEADING",
    "LEAVE",
    "LEFT",
    "LEVEL",
    "LIKE",
    "LIMIT",
    "LINES",
    "LISTEN",
    "LOAD",
    "LOCAL",
    "LOCK",
    "LOCKED",
    "LOGGED",
    "LOGIN",
    "LOOP",
    "LOW_PRIORITY",
    "MAP",
    "MASTER",
    "MATCH",
    "MATCHED",
    "MATERIALIZED",
    "MAXVALUE",
    "MERGE",
    "MINUS",
    "MINVALUE",
    "MODE",
    "MODIFIES",
    "MODIFY",
    "MOVE",
    "MUTATION",
    "NATURAL",
    "NEXT",
    "NO",
    "NOCACHE",
    "NOCYCLE",
    "NOLOCK",
    "NOMAXVALUE",
    "NOMINVALUE",
    "NONCLUSTERED",
    "NONE",
    "NOT",
    "NOTHING",
    "NOTIFY",
    "NOWAIT",
    "NULLS",
    "OBJECT",
    "OF",
    "OFF",
    "OFFSET",
    "OIDS",
    "ON",
    "ONLINE",
    "ONLY",
    "OPEN",
    "OPTIMIZE",
    "OPTION",
    "OPTIONS",
    "OR",
    "ORDER",
    "ORDINALITY",
    "OUT",
    "OUTER",
    "OUTFILE",
    "OUTPUT",
    "OVER",
    "OVERLAPS",
    "OVERLAY",
    "OVERRIDING",
    "OWNED",
    "OWNER",
    "PACKAGE",
    "PARALLEL",
    "PARTITION",
    "PARTITIONS",
    "PASSWORD",
    "PERCENT",
    "PIVOT",
    "PLACING",
    "PLAN",
    "POLICY",
    "PRAGMA",
    "PRECEDING",
    "PRECISION",
    "PREPARE",
    "PRESERVE",
    "PREWHERE",
    "PRIMARY",
    "PRINT",
    "PRIOR",
    "PRIVILEGES",
    "PROC",
    "PROCEDURE",
    "PROCEDURES",
    "PUBLIC",
    "PUBLICATION",
    "PURGE",
    "QUALIFY",
    "QUERY",
    "RAISE",
    "RAISERROR",
    "RANGE",
    "READ",
    "READS",
    "REASSIGN",
    "REBUILD",
    "RECORD",
    "RECURSIVE",
    "REINDEX",
    "RELEASE",
    "RENAME",
    "REORGANIZE",
    "REPAIR",
    "REPEAT",
    "REPEATABLE",
    "REPLACE",
    "REPLICA",
    "REPLICATION",
    "RESET",
    "RESTART",
    "RESTORE",
    "RESTRICT",
    "RETURN",
    "RETURNING",
    "RETURNS",
    "REVOKE",
    "RIGHT",
    "RLIKE",
    "ROLE",
    "ROLES",
    "ROLLBACK",
    "ROLLUP",
    "ROUTINE",
    "ROW",
    "ROWS",
    "ROWTYPE",
    "RULE",
    "SAMPLE",
    "SAVEPOINT",
    "SCHEMA",
    "SCHEMAS",
    "SCROLL",
    "SEARCH",
    "SECURITY",
    "SELECT",
    "SEMI",
    "SENSITIVE",
    "SEPARATOR",
    "SEQUENCE",
    "SEQUENCES",
    "SERIALIZABLE",
    "SERVER",
    "SESSION",
    "SET",
    "SETOF",
    "SETS",
    "SETTINGS",
    "SHARE",
    "SHOW",
    "SIMILAR",
    "SKIP",
    "SNAPSHOT",
    "SOME",
    "SPATIAL",
    "SQL",
    "STABLE",
    "START",
    "STARTING",
    "STATEMENT",
    "STATISTICS",
    "STATUS",
    "STDIN",
    "STDOUT",
    "STORAGE",
    "STORED",
    "STRAIGHT_JOIN",
    "STRICT",
    "STRUCT",
    "SUBSCRIPTION",
    "SUBTYPE",
    "SYMMETRIC",
    "SYNONYM",
    "SYSTEM",
    "TABLE",
    "TABLES",
    "TABLESAMPLE",
    "TABLESPACE",
    "TEMP",
    "TEMPLATE",
    "TEMPORARY",
    "TERMINATED",
    "THEN",
    "THROW",
    "TIES",
    "TO",
    "TOP",
    "TOTALS",
    "TRAILING",
    "TRAN",
    "TRANSACTION",
    "TRIGGER",
    "TRIGGERS",
    "TRUNCATE",
    "TRY",
    "TTL",
    "TYPE",
    "TYPES",
    "UNBOUNDED",
    "UNCOMMITTED",
    "UNION",
    "UNIQUE",
    "UNLISTEN",
    "UNLOCK",
    "UNLOGGED",
    "UNPIVOT",
    "UNSIGNED",
    "UNTIL",
    "UPDATE",
    "USE",
    "USER",
    "USERS",
    "USING",
    "VACUUM",
    "VALID",
    "VALIDATE",
    "VALUE",
    "VALUES",
    "VARIABLE",
    "VARIABLES",
    "VERBOSE",
    "VIEW",
    "VIEWS",
    "VIRTUAL",
    "VOLATILE",
    "WAIT",
    "WHEN",
    "WHENEVER",
    "WHERE",
    "WHILE",
    "WINDOW",
    "WITH",
    "WITHIN",
    "WITHOUT",
    "WORK",
    "WRAPPER",
    "WRITE",
    "XOR",
    "ZEROFILL",
    "ZONE",
];

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::input::Point;
    use gpui_kit::{FontStyle, FontWeight, Hsla, hsla};

    struct TestResolver;

    impl TestResolver {
        const KW: Hsla = hsla(0.60, 0.80, 0.50, 1.0);
        const FN: Hsla = hsla(0.75, 0.80, 0.50, 1.0);
        const STR: Hsla = hsla(0.35, 0.80, 0.45, 1.0);
        const ESC: Hsla = hsla(0.08, 0.85, 0.50, 1.0);
        const NUM: Hsla = hsla(0.12, 0.80, 0.50, 1.0);
        const BOOL: Hsla = hsla(0.58, 0.90, 0.55, 1.0);
        const CONST: Hsla = hsla(0.10, 0.70, 0.50, 1.0);
        const TYP: Hsla = hsla(0.50, 0.75, 0.45, 1.0);
        const VAR: Hsla = hsla(0.05, 0.80, 0.55, 1.0);
        const OP: Hsla = hsla(0.00, 0.00, 0.55, 1.0);
        const CMT: Hsla = hsla(0.00, 0.00, 0.45, 1.0);
    }

    impl HighlightStyleResolver for TestResolver {
        fn style(&self, name: &str) -> Option<HighlightStyle> {
            let color = match name {
                "keyword" => Self::KW,
                "function" => Self::FN,
                "string" => Self::STR,
                "string.escape" => Self::ESC,
                "number" => Self::NUM,
                "boolean" => Self::BOOL,
                "constant" => Self::CONST,
                "type" => Self::TYP,
                "variable" | "variable.special" => Self::VAR,
                "operator" | "punctuation" | "punctuation.bracket" | "punctuation.delimiter" => {
                    Self::OP
                }
                "comment" => {
                    return Some(HighlightStyle {
                        color: Some(Self::CMT),
                        font_style: Some(FontStyle::Italic),
                        ..Default::default()
                    });
                }
                _ => return None,
            };
            Some(HighlightStyle {
                color: Some(color),
                font_weight: (name == "keyword").then_some(FontWeight::SEMIBOLD),
                ..Default::default()
            })
        }
    }

    fn style_color_at(
        runs: &[(Range<usize>, HighlightStyle)],
        source: &str,
        needle: &str,
    ) -> Option<Hsla> {
        let start = source
            .find(needle)
            .unwrap_or_else(|| panic!("未找到片段 {needle:?}"));
        let end = start + needle.len();
        let (_, style) = runs
            .iter()
            .find(|(r, _)| r.start <= start && end <= r.end)
            .unwrap_or_else(|| {
                panic!("片段 {needle:?} ({start}..{end}) 未被单一样式覆盖: {runs:?}")
            });
        style.color
    }

    fn assert_full_contiguous_coverage(
        runs: &[(Range<usize>, HighlightStyle)],
        range: Range<usize>,
        source: &str,
    ) {
        assert!(!runs.is_empty(), "样式区间列表不能为空");
        assert_eq!(runs.first().unwrap().0.start, range.start);
        assert_eq!(runs.last().unwrap().0.end, range.end);
        for pair in runs.windows(2) {
            assert_eq!(pair[0].0.end, pair[1].0.start, "相邻样式区间必须无缝衔接");
            assert!(pair[0].0.start < pair[0].0.end, "非空请求不应产出空区间");
        }
        for (r, _) in runs {
            if r.start <= source.len() && r.end <= source.len() {
                assert!(
                    source.is_char_boundary(r.start) && source.is_char_boundary(r.end),
                    "样式边界必须对齐 UTF-8 字符边界: {r:?}"
                );
            }
        }
    }

    #[test]
    fn static_word_tables_are_strictly_sorted_uppercase() {
        for (table_name, table) in [
            ("OBJECT_TARGET_KEYWORDS", OBJECT_TARGET_KEYWORDS),
            ("SQL_NILADIC_FUNCTIONS", SQL_NILADIC_FUNCTIONS),
            ("SQL_DATA_TYPES", SQL_DATA_TYPES),
            ("NON_FUNCTION_PAREN_WORDS", NON_FUNCTION_PAREN_WORDS),
            ("SQL_KEYWORDS", SQL_KEYWORDS),
        ] {
            for entry in table {
                assert!(
                    !entry.is_empty()
                        && entry
                            .bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'),
                    "{table_name} 包含非大写 ASCII 词条: {entry:?}"
                );
            }
            for pair in table.windows(2) {
                assert!(
                    pair[0] < pair[1],
                    "{table_name} 顺序错误或重复: {:?} >= {:?}",
                    pair[0],
                    pair[1]
                );
            }
        }
    }

    #[test]
    fn dialect_backslash_escape_distinguishes_mysql_from_postgres_and_mssql() {
        let sql = "SELECT 'C:\\temp\\', COUNT(*) FROM users WHERE active = TRUE;";
        let rope = Rope::from(sql);

        // PostgreSQL / SQL Server 默认不把 `\` 当作普通单引号转义，`COUNT(*)` 与 `FROM` 必须正常着色。
        for db in [Some(DbType::PostgreSql), Some(DbType::SqlServer)] {
            let mut hl = ZqlSqlHighlighter::new(db);
            hl.rebuild_all(&rope);
            let runs = hl.styles(&(0..sql.len()), &TestResolver);
            assert_full_contiguous_coverage(&runs, 0..sql.len(), sql);
            assert_eq!(style_color_at(&runs, sql, "SELECT"), Some(TestResolver::KW));
            assert_eq!(
                style_color_at(&runs, sql, "'C:\\temp\\'"),
                Some(TestResolver::STR)
            );
            assert_eq!(style_color_at(&runs, sql, "COUNT"), Some(TestResolver::FN));
            assert_eq!(style_color_at(&runs, sql, "FROM"), Some(TestResolver::KW));
            assert_eq!(style_color_at(&runs, sql, "TRUE"), Some(TestResolver::BOOL));
        }

        // MySQL 中 `\'` 是转义单引号，字符串会延续到行末未闭合。
        let mut mysql_hl = ZqlSqlHighlighter::new(Some(DbType::MySql));
        mysql_hl.rebuild_all(&rope);
        let mysql_runs = mysql_hl.styles(&(0..sql.len()), &TestResolver);
        assert_full_contiguous_coverage(&mysql_runs, 0..sql.len(), sql);
        assert_eq!(
            style_color_at(&mysql_runs, sql, "COUNT"),
            Some(TestResolver::STR),
            "MySQL 中 \\' 转义未闭合引号后，后续文本应处于字符串状态"
        );

        // PostgreSQL 显式 `E'...'` 前缀开启反斜杠转义。
        let pg_e_sql = "SELECT E'it\\'s ok', MAX(id) FROM items;";
        let pg_e_rope = Rope::from(pg_e_sql);
        let mut pg_hl = ZqlSqlHighlighter::new(Some(DbType::PostgreSql));
        pg_hl.rebuild_all(&pg_e_rope);
        let pg_runs = pg_hl.styles(&(0..pg_e_sql.len()), &TestResolver);
        assert_full_contiguous_coverage(&pg_runs, 0..pg_e_sql.len(), pg_e_sql);
        assert_eq!(
            style_color_at(&pg_runs, pg_e_sql, "\\'"),
            Some(TestResolver::ESC)
        );
        assert_eq!(
            style_color_at(&pg_runs, pg_e_sql, "MAX"),
            Some(TestResolver::FN)
        );
    }

    #[test]
    fn quoted_identifiers_parameters_casts_and_functions_are_disambiguated() {
        let sql = concat!(
            "INSERT INTO public.users (id, \"select\", email)\n",
            "VALUES (:user_id, $1, COALESCE(pkg.format_mail(u.date), 'a@b.c'::varchar(64)));\n"
        );
        let rope = Rope::from(sql);
        let mut hl = ZqlSqlHighlighter::new(Some(DbType::PostgreSql));
        hl.rebuild_all(&rope);
        let runs = hl.styles(&(0..sql.len()), &TestResolver);
        assert_full_contiguous_coverage(&runs, 0..sql.len(), sql);

        // `INSERT INTO public.users (...)` 中的 `users` 是目标表名而非函数。
        assert_eq!(style_color_at(&runs, sql, "users"), None);
        // 双引号引用标识符 `"select"` 必须保持普通标识符色，不能染成字符串或关键字。
        assert_eq!(style_color_at(&runs, sql, "\"select\""), None);
        // `VALUES (` 是语法子句关键字而非函数。
        assert_eq!(style_color_at(&runs, sql, "VALUES"), Some(TestResolver::KW));
        // `:user_id` 与 `$1` 是绑定参数，而 `::` 是类型强转运算符、`varchar` 是数据类型。
        assert_eq!(
            style_color_at(&runs, sql, ":user_id"),
            Some(TestResolver::VAR)
        );
        assert_eq!(style_color_at(&runs, sql, "$1"), Some(TestResolver::VAR));
        assert_eq!(style_color_at(&runs, sql, "::"), Some(TestResolver::OP));
        assert_eq!(
            style_color_at(&runs, sql, "varchar"),
            Some(TestResolver::TYP)
        );
        // `COALESCE(...)` 与限定函数 `pkg.format_mail(...)` 为函数色，而限定列 `u.date` 为普通标识符色。
        assert_eq!(
            style_color_at(&runs, sql, "COALESCE"),
            Some(TestResolver::FN)
        );
        assert_eq!(
            style_color_at(&runs, sql, "format_mail"),
            Some(TestResolver::FN)
        );
        assert_eq!(style_color_at(&runs, sql, "date"), None);
    }

    #[test]
    fn incremental_line_state_early_stops_on_single_line_edit_and_converges_on_multiline_open_close()
     {
        let mut lines = Vec::new();
        for idx in 0..200 {
            lines.push(format!(
                "SELECT id, '中文名称_{idx}' FROM table_{idx} WHERE id = {idx};"
            ));
        }
        let initial = lines.join("\n");
        let mut rope = Rope::from(initial.as_str());
        let mut hl = ZqlSqlHighlighter::new(Some(DbType::PostgreSql));
        assert_eq!(hl.rebuild_all(&rope), 200);

        // 1. 在第 10 行做单行普通编辑：状态未跨行变化，应仅重扫 1 行即立刻早停！
        let line10_start = rope.line_start_offset(10);
        rope.replace(line10_start..(line10_start + 6), "select");
        let single_line_edit = InputEdit {
            start_byte: line10_start,
            old_end_byte: line10_start + 6,
            new_end_byte: line10_start + 6,
            start_position: Point::new(10, 0),
            old_end_position: Point::new(10, 6),
            new_end_position: Point::new(10, 6),
        };
        let scanned = hl.apply_edit(Some(single_line_edit), &rope);
        assert_eq!(scanned, 1, "单行无跨行状态变化的击键必须只扫描 1 行");

        // 2. 在第 50 行粘贴一个 4 行闭合 `$$ ... $$` 块：仅扫描新增的 4 行并在第 54 行立刻早停！
        let line50_start = rope.line_start_offset(50);
        let pasted = "SELECT $$\nline_a\nline_b\n$$;\n";
        rope.replace(line50_start..line50_start, pasted);
        let paste_block = InputEdit {
            start_byte: line50_start,
            old_end_byte: line50_start,
            new_end_byte: line50_start + pasted.len(),
            start_position: Point::new(50, 0),
            old_end_position: Point::new(50, 0),
            new_end_position: Point::new(54, 0),
        };
        let scanned_block = hl.apply_edit(Some(paste_block), &rope);
        assert_eq!(
            scanned_block, 5,
            "粘贴覆盖 50..=54 共 5 行的闭合 $$ 块应仅扫描这 5 行后立即早停"
        );
        assert!(matches!(
            hl.line_states()[51],
            LineState::DollarQuote { .. }
        ));
        assert!(matches!(
            hl.line_states()[53],
            LineState::DollarQuote { .. }
        ));
        assert_eq!(hl.line_states()[54], LineState::Normal);

        // 3. 在已闭合的多行块内部修改单行文本：依然 1 行早停！
        let line51_start = rope.line_start_offset(51);
        rope.replace(line51_start..(line51_start + 6), "edited");
        let inside_block_edit = InputEdit {
            start_byte: line51_start,
            old_end_byte: line51_start + 6,
            new_end_byte: line51_start + 6,
            start_position: Point::new(51, 0),
            old_end_position: Point::new(51, 6),
            new_end_position: Point::new(51, 6),
        };
        assert_eq!(hl.apply_edit(Some(inside_block_edit), &rope), 1);

        // 验证 UTF-8 视口切片覆盖完整性
        let sub_start = rope.line_start_offset(10);
        let sub_end = rope.line_start_offset(15);
        let runs = hl.styles(&(sub_start..sub_end), &TestResolver);
        assert_full_contiguous_coverage(&runs, sub_start..sub_end, &rope.to_string());
    }

    #[test]
    fn oracle_q_quote_tsql_go_and_hash_temp_tables_respect_dialect_rules() {
        // Oracle q'[...]' 内的未转义单引号不会提前截断字符串
        let oracle_sql = "SELECT q'[it's Bob's book]', SYSDATE FROM dual;";
        let oracle_rope = Rope::from(oracle_sql);
        let mut oracle_hl = ZqlSqlHighlighter::new(Some(DbType::Oracle));
        oracle_hl.rebuild_all(&oracle_rope);
        let oracle_runs = oracle_hl.styles(&(0..oracle_sql.len()), &TestResolver);
        assert_full_contiguous_coverage(&oracle_runs, 0..oracle_sql.len(), oracle_sql);
        assert_eq!(
            style_color_at(&oracle_runs, oracle_sql, "q'[it's Bob's book]'"),
            Some(TestResolver::STR)
        );
        assert_eq!(
            style_color_at(&oracle_runs, oracle_sql, "SYSDATE"),
            Some(TestResolver::FN)
        );

        // SQL Server: `[Order Details]`、`#temp`、`@uid` 与独立 `GO 2` 批处理行
        let tsql = "SELECT [Order Details].id FROM #temp WHERE id = @uid;\nGO 2\n";
        let tsql_rope = Rope::from(tsql);
        let mut tsql_hl = ZqlSqlHighlighter::new(Some(DbType::SqlServer));
        tsql_hl.rebuild_all(&tsql_rope);
        let tsql_runs = tsql_hl.styles(&(0..tsql.len()), &TestResolver);
        assert_full_contiguous_coverage(&tsql_runs, 0..tsql.len(), tsql);
        assert_eq!(style_color_at(&tsql_runs, tsql, "[Order Details]"), None);
        assert_eq!(style_color_at(&tsql_runs, tsql, "#temp"), None);
        assert_eq!(
            style_color_at(&tsql_runs, tsql, "@uid"),
            Some(TestResolver::VAR)
        );
        assert_eq!(
            style_color_at(&tsql_runs, tsql, "GO"),
            Some(TestResolver::KW)
        );
    }

    #[test]
    fn fold_ranges_cover_parens_blocks_comments_and_regions() {
        let sql = [
            "-- #region 用户表结构",        // 0
            "/* 多行说明",                  // 1
            "   第二行",                    // 2
            "*/",                           // 3
            "CREATE TABLE users (",         // 4
            "    id BIGINT PRIMARY KEY,",   // 5
            "    status VARCHAR(32)",       // 6
            ");",                           // 7
            "-- #endregion",                // 8
            "BEGIN",                        // 9
            "    SELECT CASE",              // 10
            "        WHEN 1 = 1 THEN 'ok'", // 11
            "    END;",                     // 12
            "END;",                         // 13
        ]
        .join("\n");
        let rope = Rope::from(sql.as_str());
        let hl = ZqlSqlHighlighter::new(Some(DbType::PostgreSql));
        let folds: Vec<(usize, usize)> = hl
            .fold_ranges(&rope)
            .into_iter()
            .map(|r| (r.start_line, r.end_line))
            .collect();
        assert_eq!(
            folds,
            vec![
                (0, 9),   // -- #region .. -- #endregion
                (1, 4),   // /* .. */
                (4, 7),   // CREATE TABLE users ( .. );
                (9, 13),  // BEGIN .. END;
                (10, 12)  // CASE .. END;
            ]
        );
    }

    #[test]
    fn fold_ranges_for_edit_fast_path_and_local_window_match_full_scan_on_200kib_script() {
        use gpui_kit::component::input::Point;

        let block = "CREATE TABLE t_item (\n    id BIGINT PRIMARY KEY,\n    name VARCHAR(64),\n    status INT\n);\n";
        // 构造 ~200 KiB SQL 脚本（约 2,100 个可折叠 CREATE TABLE 块）
        let mut script = String::with_capacity(210 * 1024);
        while script.len() < 195 * 1024 {
            script.push_str(block);
        }
        assert!(script.len() <= FOLD_SCAN_MAX_BYTES);

        let mut rope = Rope::from(script.as_str());
        let mut hl = ZqlSqlHighlighter::new(Some(DbType::PostgreSql));
        hl.apply_edit_with_folding(None, &rope, true);
        assert_eq!(hl.fold_full_rebuilds(), 1);
        let initial_expected = compute_sql_fold_ranges(hl.policy, hl.db_type, &rope);
        assert_eq!(hl.fold_ranges(&rope), initial_expected);

        // 1. 单行普通字符编辑（落在某块起始行上）：零全量重算，且不丢失编辑行折叠标记
        let edit_row = 500usize; // 某个 `CREATE TABLE t_item (` 起始行
        let line_start = rope.line_start_offset(edit_row);
        let insert_at = line_start + "CREATE TABLE t_item".len();
        rope.replace(insert_at..insert_at, "_v2");
        let edit_1 = InputEdit {
            start_byte: insert_at,
            old_end_byte: insert_at,
            new_end_byte: insert_at + 3,
            start_position: Point::new(edit_row, 19),
            old_end_position: Point::new(edit_row, 19),
            new_end_position: Point::new(edit_row, 22),
        };
        hl.apply_edit_with_folding(Some(edit_1), &rope, true);
        assert_eq!(
            hl.fold_full_rebuilds(),
            1,
            "单行非结构输入必须命中 O(line_len) 快路径，不得触发全量重算"
        );
        let touched = hl.fold_ranges_for_edit(insert_at..(insert_at + 3), &rope);
        assert!(
            touched
                .iter()
                .any(|r| r.start_line == edit_row && r.end_line == edit_row + 4),
            "编辑行起点上的既有折叠标记必须完整保留返回，防止 merge_candidates_for_edit 误删"
        );
        assert_eq!(
            hl.fold_ranges(&rope),
            compute_sql_fold_ranges(hl.policy, hl.db_type, &rope)
        );

        // 2. 局部块内新增 2 行列定义：走局部窗口重算并平移下游全部行号，仍零全量重算
        let body_row = edit_row + 2;
        let body_start = rope.line_start_offset(body_row);
        let inserted_lines = "    extra_a TEXT,\n    extra_b TEXT,\n";
        rope.replace(body_start..body_start, inserted_lines);
        let edit_2 = InputEdit {
            start_byte: body_start,
            old_end_byte: body_start,
            new_end_byte: body_start + inserted_lines.len(),
            start_position: Point::new(body_row, 0),
            old_end_position: Point::new(body_row, 0),
            new_end_position: Point::new(body_row + 2, 0),
        };
        hl.apply_edit_with_folding(Some(edit_2), &rope, true);
        assert_eq!(
            hl.fold_full_rebuilds(),
            1,
            "顶层闭合块内的增行编辑应由局部窗口重算+行号平移完成，无需全量扫描"
        );
        let expected_after_insert = compute_sql_fold_ranges(hl.policy, hl.db_type, &rope);
        assert_eq!(hl.fold_ranges(&rope), expected_after_insert);
        let touched_after_insert =
            hl.fold_ranges_for_edit(body_start..(body_start + inserted_lines.len()), &rope);
        assert!(
            touched_after_insert
                .iter()
                .any(|r| r.start_line == edit_row && r.end_line == edit_row + 6),
            "跨编辑行的外层折叠范围新 end_line 必须包含在 fold_ranges_for_edit 返回中"
        );

        // 3. 引入未闭合块注释，再闭合：自动回退全量重算并保持 100% 等价
        let comment_at = rope.line_start_offset(edit_row + 1);
        rope.replace(comment_at..comment_at, "/* ");
        let edit_3 = InputEdit {
            start_byte: comment_at,
            old_end_byte: comment_at,
            new_end_byte: comment_at + 3,
            start_position: Point::new(edit_row + 1, 0),
            old_end_position: Point::new(edit_row + 1, 0),
            new_end_position: Point::new(edit_row + 1, 3),
        };
        hl.apply_edit_with_folding(Some(edit_3), &rope, true);
        assert_eq!(
            hl.fold_ranges(&rope),
            compute_sql_fold_ranges(hl.policy, hl.db_type, &rope)
        );
    }
}
