use crate::enums::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;

pub const PASSWORD_MASK: &str = "******";

fn redact_opt(value: &Option<String>) -> Option<&'static str> {
    value.as_ref().map(|_| "<redacted>")
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_mode: SshAuthMode,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub passphrase: Option<String>,
    pub server_fingerprint: Option<String>,
    pub skip_host_key_check: bool,
}

impl fmt::Debug for SshTunnelConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshTunnelConfig")
            .field("enabled", &self.enabled)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("auth_mode", &self.auth_mode)
            .field("password", &redact_opt(&self.password))
            .field("private_key", &redact_opt(&self.private_key))
            .field("passphrase", &redact_opt(&self.passphrase))
            .field("server_fingerprint", &self.server_fingerprint)
            .field("skip_host_key_check", &self.skip_host_key_check)
            .finish()
    }
}

impl Default for SshTunnelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: String::new(),
            port: 22,
            username: String::new(),
            auth_mode: SshAuthMode::Password,
            password: None,
            private_key: None,
            passphrase: None,
            server_fingerprint: None,
            skip_host_key_check: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct SshTunnelSummary {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub auth_mode: SshAuthMode,
    pub has_password: bool,
    pub has_private_key: bool,
    pub has_passphrase: bool,
    pub server_fingerprint: Option<String>,
    pub skip_host_key_check: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionProfile {
    pub id: i64,
    pub name: String,
    pub db_type: DbType,
    pub jdbc_url: String,
    pub username: String,
    pub environment: Environment,
    pub readonly: bool,
    #[serde(default)]
    pub driver_mode: DriverMode,
    pub group_name: Option<String>,
    pub tags: Vec<String>,
    pub default_schema: Option<String>,
    pub init_sql: Option<String>,
    pub description: Option<String>,
    pub ssh: SshTunnelSummary,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionRequest {
    pub name: String,
    pub db_type: DbType,
    pub jdbc_url: String,
    pub username: String,
    /// `None` or `PASSWORD_MASK` preserves existing stored password on update.
    pub password: Option<String>,
    pub environment: Environment,
    pub readonly: bool,
    #[serde(default)]
    pub driver_mode: DriverMode,
    pub group_name: Option<String>,
    pub tags: Option<String>,
    pub default_schema: Option<String>,
    pub init_sql: Option<String>,
    pub description: Option<String>,
    pub ssh: Option<SshTunnelConfig>,
}

impl fmt::Debug for ConnectionRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionRequest")
            .field("name", &self.name)
            .field("db_type", &self.db_type)
            .field("jdbc_url", &redact_url_credentials(&self.jdbc_url))
            .field("username", &self.username)
            .field("password", &redact_opt(&self.password))
            .field("environment", &self.environment)
            .field("readonly", &self.readonly)
            .field("driver_mode", &self.driver_mode)
            .field("group_name", &self.group_name)
            .field("tags", &self.tags)
            .field("default_schema", &self.default_schema)
            .field("init_sql", &self.init_sql)
            .field("description", &self.description)
            .field("ssh", &self.ssh)
            .finish()
    }
}

/// Redact inline password components in connection URLs (e.g. `scheme://user:pass@host` or
/// `password=secret` query/semicolon parameters) before emitting in debug output.
fn redact_url_credentials(url: &str) -> String {
    let mut out = url.to_string();
    // 1. Redact `://user:pass@host` userinfo password
    if let Some(scheme_pos) = out.find("://") {
        let after = scheme_pos + 3;
        let authority_end = out[after..]
            .find(['/', '?', ';'])
            .map(|p| after + p)
            .unwrap_or(out.len());
        if let Some(at_rel) = out[after..authority_end].rfind('@') {
            let at_pos = after + at_rel;
            if let Some(colon_rel) = out[after..at_pos].find(':') {
                let pass_start = after + colon_rel + 1;
                out.replace_range(pass_start..at_pos, "<redacted>");
            }
        }
    }
    // 2. Redact `password=...` / `pwd=...` parameters delimited by `;`, `&`, or `?`
    let lower = out.to_ascii_lowercase();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for key in ["password=", "pwd="] {
        let mut search_from = 0;
        while let Some(rel) = lower[search_from..].find(key) {
            let pos = search_from + rel;
            let at_boundary =
                pos == 0 || matches!(lower.as_bytes()[pos - 1], b'?' | b'&' | b';' | b' ');
            let val_start = pos + key.len();
            if at_boundary && val_start <= out.len() {
                let val_end = out[val_start..]
                    .find([';', '&', ' '])
                    .map(|p| val_start + p)
                    .unwrap_or(out.len());
                if val_end > val_start {
                    ranges.push((val_start, val_end));
                }
            }
            search_from = val_start;
        }
    }
    ranges.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (s, e) in ranges {
        out.replace_range(s..e, "<redacted>");
    }
    out
}

/// Runtime readiness and tier metadata for a single `DbType`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriverMatrixEntry {
    pub db_type: DbType,
    pub label: String,
    pub tier: DriverTier,
    pub native_builtin: bool,
    pub effective_mode: DriverMode,
    pub supported_modes: Vec<DriverMode>,
    pub status: DriverRuntimeStatus,
    pub external_agent_path: Option<String>,
    pub matched_jdbc_jars: Vec<String>,
    pub recommended_jar_hint: Option<String>,
    pub summary: String,
    pub action_hint: Option<String>,
}

/// Workspace-wide runtime overview of tiered drivers, external agents, and JDBC assets.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriverRuntimeOverview {
    pub drivers_dir: String,
    pub agents_dir: String,
    pub jdbc_drivers_dir: String,
    #[serde(default)]
    pub managed_jre_dir: String,
    pub java_bin: Option<String>,
    pub java_version: Option<String>,
    #[serde(default)]
    pub java_source: Option<JavaRuntimeSource>,
    pub jdbc_agent_jar: Option<String>,
    pub jdbc_agent_ready: bool,
    pub installed_jdbc_jars: Vec<String>,
    pub installed_external_agents: Vec<String>,
    pub entries: Vec<DriverMatrixEntry>,
}

/// Signed registry entry describing one downloadable or importable component.
/// `manifest_signature` is retained for the signed-registry rollout. The current
/// local installer always requires and verifies `sha256`, and must not treat an
/// unsigned remote manifest as trusted.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriverComponentSpec {
    pub component_id: String,
    pub version: String,
    pub kind: DriverComponentKind,
    pub url: Option<String>,
    pub sha256: String,
    pub license: Option<String>,
    pub db_types: Vec<DbType>,
    #[serde(default)]
    pub manifest_signature: Option<String>,
}

/// Local state of an installed component.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DriverComponentState {
    pub component_id: String,
    pub version: Option<String>,
    pub kind: DriverComponentKind,
    pub status: DriverComponentStatus,
    pub path: Option<String>,
    pub sha256: Option<String>,
    pub detail: Option<String>,
}

/// Typed cell value that distinguishes `NULL` from empty string `""`.
///
/// Uses `Box<str>` instead of `String` so `size_of::<CellValue>()` shrinks from 32B to 24B
/// on 64-bit targets (-25%) while eliminating excess `String` capacity per string cell.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(untagged)]
pub enum CellValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(Box<str>),
}

impl CellValue {
    #[inline]
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Construct `CellValue::String` from any `String`, `&str`, `Cow<'_, str>`, or `Box<str>`.
    #[inline]
    pub fn from_string(s: impl Into<Box<str>>) -> Self {
        Self::String(s.into())
    }

    /// Borrow the inner string slice if this cell is `CellValue::String`.
    #[inline]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_display_string(&self) -> String {
        match self {
            Self::Null => String::new(),
            Self::Bool(b) => b.to_string(),
            Self::Int(n) => n.to_string(),
            Self::Float(n) => n.to_string(),
            Self::String(s) => s.to_string(),
        }
    }

    /// Estimated heap bytes owned directly by this cell (excluding `size_of::<CellValue>()`).
    #[inline]
    pub fn heap_bytes(&self) -> usize {
        match self {
            Self::String(s) => s.len(),
            _ => 0,
        }
    }
}

impl From<String> for CellValue {
    #[inline]
    fn from(s: String) -> Self {
        Self::String(s.into_boxed_str())
    }
}

impl From<&str> for CellValue {
    #[inline]
    fn from(s: &str) -> Self {
        Self::String(Box::from(s))
    }
}

impl From<Box<str>> for CellValue {
    #[inline]
    fn from(s: Box<str>) -> Self {
        Self::String(s)
    }
}

impl fmt::Display for CellValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => f.write_str("NULL"),
            Self::Bool(b) => write!(f, "{b}"),
            Self::Int(n) => write!(f, "{n}"),
            Self::Float(n) => write!(f, "{n}"),
            Self::String(s) => f.write_str(s),
        }
    }
}

/// Compact contiguous row storage for SQL query results and table pages.
///
/// Stores all cells in a single flat `Vec<CellValue>` buffer instead of `Vec<Vec<CellValue>>`,
/// eliminating per-row heap allocations and per-row vector capacity slack.
///
/// - **Uniform fast path (`row_offsets.is_empty()`)**: every row shares `col_count` cells with
///   zero offset table overhead (`row i == &cells[i * col_count .. (i + 1) * col_count]`).
/// - **Ragged fallback**: if rows of differing widths are pushed, transparently materializes
///   `row_offsets` (`row_count + 1` offsets) so arbitrary ragged inputs stay lossless.
/// - **JSON compatibility**: serializes/deserializes identically to `Vec<Vec<CellValue>>`
///   (`[[cell, ...], ...]`), streaming straight into the flat buffer on deserialization.
#[derive(Clone, Debug, Default)]
pub struct CellRows {
    cells: Vec<CellValue>,
    col_count: usize,
    row_count: usize,
    row_offsets: Vec<usize>,
}

impl CellRows {
    #[inline]
    pub fn new() -> Self {
        Self::default()
    }

    /// Pre-allocate a single contiguous buffer for `row_cap` rows of `col_count` columns.
    #[inline]
    pub fn with_capacity(row_cap: usize, col_count: usize) -> Self {
        Self {
            cells: Vec::with_capacity(row_cap.saturating_mul(col_count)),
            col_count,
            row_count: 0,
            row_offsets: Vec::new(),
        }
    }

    /// Wrap an already-flat cell vector with uniform row width `col_count` (zero-copy).
    pub fn from_flat(cells: Vec<CellValue>, col_count: usize) -> Self {
        if cells.is_empty() {
            return Self {
                cells,
                col_count,
                row_count: 0,
                row_offsets: Vec::new(),
            };
        }
        if col_count == 0 {
            let len = cells.len();
            return Self {
                cells,
                col_count: len,
                row_count: 1,
                row_offsets: Vec::new(),
            };
        }
        let full_rows = cells.len() / col_count;
        let rem = cells.len() % col_count;
        if rem == 0 {
            Self {
                cells,
                col_count,
                row_count: full_rows,
                row_offsets: Vec::new(),
            }
        } else {
            let mut offsets = Vec::with_capacity(full_rows + 2);
            for i in 0..=full_rows {
                offsets.push(i * col_count);
            }
            offsets.push(cells.len());
            Self {
                cells,
                col_count: 0,
                row_count: full_rows + 1,
                row_offsets: offsets,
            }
        }
    }

    /// Build a contiguous `CellRows` from `Vec<Vec<CellValue>>` with a single cell allocation.
    pub fn from_rows(rows: Vec<Vec<CellValue>>) -> Self {
        let total: usize = rows.iter().map(Vec::len).sum();
        let initial_cols = rows.first().map_or(0, Vec::len);
        let mut out = Self {
            cells: Vec::with_capacity(total),
            col_count: initial_cols,
            row_count: 0,
            row_offsets: Vec::new(),
        };
        for row in rows {
            out.push_row(row);
        }
        out
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.row_count
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.row_count == 0
    }

    /// Uniform column width when `is_contiguous_uniform()` is true; `0` when empty or ragged.
    #[inline]
    pub fn col_count(&self) -> usize {
        if self.row_offsets.is_empty() {
            self.col_count
        } else {
            0
        }
    }

    #[inline]
    pub fn total_cells(&self) -> usize {
        self.cells.len()
    }

    #[inline]
    pub fn cell_capacity(&self) -> usize {
        self.cells.capacity()
    }

    #[inline]
    pub fn flat_cells(&self) -> &[CellValue] {
        &self.cells
    }

    #[inline]
    pub fn flat_cells_mut(&mut self) -> &mut [CellValue] {
        &mut self.cells
    }

    #[inline]
    pub fn is_contiguous_uniform(&self) -> bool {
        self.row_offsets.is_empty()
    }

    /// Estimated heap bytes owned by this matrix (flat cell buffer + offsets + boxed string payloads).
    pub fn heap_bytes(&self) -> usize {
        let buf_bytes = self
            .cells
            .capacity()
            .saturating_mul(std::mem::size_of::<CellValue>())
            .saturating_add(
                self.row_offsets
                    .capacity()
                    .saturating_mul(std::mem::size_of::<usize>()),
            );
        let str_bytes: usize = self.cells.iter().map(CellValue::heap_bytes).sum();
        buf_bytes.saturating_add(str_bytes)
    }

    #[inline]
    fn row_range(&self, row: usize) -> Option<std::ops::Range<usize>> {
        if row >= self.row_count {
            return None;
        }
        if self.row_offsets.is_empty() {
            let start = row * self.col_count;
            Some(start..start + self.col_count)
        } else {
            Some(self.row_offsets[row]..self.row_offsets[row + 1])
        }
    }

    #[inline]
    pub fn get(&self, row: usize) -> Option<&[CellValue]> {
        self.row_range(row).map(|r| &self.cells[r])
    }

    #[inline]
    pub fn get_mut(&mut self, row: usize) -> Option<&mut [CellValue]> {
        self.row_range(row).map(|r| &mut self.cells[r])
    }

    #[inline]
    pub fn get_cell(&self, row: usize, col: usize) -> Option<&CellValue> {
        self.get(row).and_then(|r| r.get(col))
    }

    #[inline]
    pub fn get_cell_mut(&mut self, row: usize, col: usize) -> Option<&mut CellValue> {
        self.get_mut(row).and_then(|r| r.get_mut(col))
    }

    #[inline]
    pub fn first(&self) -> Option<&[CellValue]> {
        self.get(0)
    }

    #[inline]
    pub fn last(&self) -> Option<&[CellValue]> {
        self.row_count.checked_sub(1).and_then(|i| self.get(i))
    }

    #[inline]
    pub fn iter(&self) -> CellRowsIter<'_> {
        CellRowsIter {
            rows: self,
            front: 0,
            back: self.row_count,
        }
    }

    #[inline]
    pub fn reserve_rows(&mut self, additional_rows: usize, col_count: usize) {
        self.cells
            .reserve(additional_rows.saturating_mul(col_count));
        if !self.row_offsets.is_empty() {
            self.row_offsets.reserve(additional_rows);
        }
    }

    #[inline]
    fn finish_pushed_row(&mut self, width: usize) {
        if self.row_offsets.is_empty() {
            if self.row_count == 0 {
                self.col_count = width;
                self.row_count = 1;
                return;
            }
            if width == self.col_count {
                self.row_count += 1;
                return;
            }
            self.row_offsets.reserve(self.row_count + 2);
            for i in 0..=self.row_count {
                self.row_offsets.push(i * self.col_count);
            }
            self.col_count = 0;
        }
        self.row_offsets.push(self.cells.len());
        self.row_count += 1;
    }

    /// Append a row from any iterator of `CellValue` directly into the flat buffer.
    #[inline]
    pub fn push_row<I: IntoIterator<Item = CellValue>>(&mut self, row: I) {
        let start = self.cells.len();
        self.cells.extend(row);
        let width = self.cells.len() - start;
        self.finish_pushed_row(width);
    }

    /// Append a cloned slice row directly into the flat buffer.
    #[inline]
    pub fn push_row_slice(&mut self, row: &[CellValue]) {
        let start = self.cells.len();
        self.cells.extend_from_slice(row);
        let width = self.cells.len() - start;
        self.finish_pushed_row(width);
    }

    /// Append one row by writing directly into the flat cell buffer with zero intermediate `Vec`.
    #[inline]
    pub fn push_row_with(&mut self, fill: impl FnOnce(&mut Vec<CellValue>)) {
        let start = self.cells.len();
        fill(&mut self.cells);
        let width = self.cells.len() - start;
        self.finish_pushed_row(width);
    }

    /// Append one row using a fallible decoder directly into the flat cell buffer.
    /// If `fill` returns `Err`, any partially pushed cells from the failed row are rolled back.
    #[inline]
    pub fn try_push_row_with<E>(
        &mut self,
        fill: impl FnOnce(&mut Vec<CellValue>) -> Result<(), E>,
    ) -> Result<(), E> {
        let start = self.cells.len();
        if let Err(err) = fill(&mut self.cells) {
            self.cells.truncate(start);
            return Err(err);
        }
        let width = self.cells.len() - start;
        self.finish_pushed_row(width);
        Ok(())
    }

    pub fn shrink_to_fit(&mut self) {
        self.cells.shrink_to_fit();
        self.row_offsets.shrink_to_fit();
    }

    pub fn clear(&mut self) {
        self.cells.clear();
        self.row_offsets.clear();
        self.row_count = 0;
        self.col_count = 0;
    }

    pub fn truncate(&mut self, new_row_count: usize) {
        if new_row_count >= self.row_count {
            return;
        }
        if new_row_count == 0 {
            self.cells.clear();
            self.row_offsets.clear();
            self.row_count = 0;
            return;
        }
        if self.row_offsets.is_empty() {
            self.cells.truncate(new_row_count * self.col_count);
            self.row_count = new_row_count;
        } else {
            let new_cell_len = self.row_offsets[new_row_count];
            self.cells.truncate(new_cell_len);
            self.row_offsets.truncate(new_row_count + 1);
            self.row_count = new_row_count;
        }
    }

    pub fn pop(&mut self) -> Option<Vec<CellValue>> {
        if self.row_count == 0 {
            return None;
        }
        let last = self.row_count - 1;
        let range = self.row_range(last)?;
        let out = self.cells.split_off(range.start);
        self.row_count = last;
        if !self.row_offsets.is_empty() {
            self.row_offsets.pop();
            if self.row_count == 0 {
                self.row_offsets.clear();
            }
        }
        Some(out)
    }

    /// Remove column `col_idx` from every row in place (used to strip dialect pagination
    /// helper columns such as Oracle's `__ZQL_ROWNUM__` without reallocating).
    pub fn remove_column(&mut self, col_idx: usize) {
        if self.row_count == 0 {
            return;
        }
        if self.row_offsets.is_empty() {
            if col_idx >= self.col_count {
                return;
            }
            let old_w = self.col_count;
            let new_w = old_w - 1;
            let mut write = 0usize;
            for r in 0..self.row_count {
                let row_start = r * old_w;
                for c in 0..old_w {
                    if c == col_idx {
                        continue;
                    }
                    let read = row_start + c;
                    if write != read {
                        self.cells.swap(write, read);
                    }
                    write += 1;
                }
            }
            self.cells.truncate(write);
            self.col_count = new_w;
        } else {
            let mut new_cells = Vec::with_capacity(self.cells.len());
            let mut new_offsets = Vec::with_capacity(self.row_count + 1);
            new_offsets.push(0);
            for i in 0..self.row_count {
                let start = self.row_offsets[i];
                let end = self.row_offsets[i + 1];
                let width = end - start;
                if col_idx < width {
                    new_cells.extend_from_slice(&self.cells[start..start + col_idx]);
                    new_cells.extend_from_slice(&self.cells[start + col_idx + 1..end]);
                } else {
                    new_cells.extend_from_slice(&self.cells[start..end]);
                }
                new_offsets.push(new_cells.len());
            }
            self.cells = new_cells;
            self.row_offsets = new_offsets;
        }
    }

    /// Remove the trailing column from every row in place.
    pub fn drop_last_column(&mut self) {
        if self.row_count == 0 {
            return;
        }
        if self.row_offsets.is_empty() {
            if let Some(last) = self.col_count.checked_sub(1) {
                self.remove_column(last);
            }
        } else {
            let mut new_cells = Vec::with_capacity(self.cells.len().saturating_sub(self.row_count));
            let mut new_offsets = Vec::with_capacity(self.row_count + 1);
            new_offsets.push(0);
            for i in 0..self.row_count {
                let start = self.row_offsets[i];
                let end = self.row_offsets[i + 1];
                let keep_end = end.saturating_sub(1).max(start);
                new_cells.extend_from_slice(&self.cells[start..keep_end]);
                new_offsets.push(new_cells.len());
            }
            self.cells = new_cells;
            self.row_offsets = new_offsets;
        }
    }

    /// Reverse row order in place (O(1) extra memory for uniform result matrices).
    pub fn reverse(&mut self) {
        if self.row_count <= 1 {
            return;
        }
        if self.row_offsets.is_empty() {
            let w = self.col_count;
            if w == 0 {
                return;
            }
            let half = self.row_count / 2;
            for i in 0..half {
                let j = self.row_count - 1 - i;
                let left_start = i * w;
                let right_start = j * w;
                let (left_part, right_part) = self.cells.split_at_mut(right_start);
                left_part[left_start..left_start + w].swap_with_slice(&mut right_part[..w]);
            }
        } else {
            let mut reversed = CellRows {
                cells: Vec::with_capacity(self.cells.len()),
                col_count: 0,
                row_count: 0,
                row_offsets: Vec::with_capacity(self.row_count + 1),
            };
            reversed.row_offsets.push(0);
            for i in (0..self.row_count).rev() {
                let r = self.row_offsets[i]..self.row_offsets[i + 1];
                reversed.cells.extend_from_slice(&self.cells[r]);
                reversed.row_offsets.push(reversed.cells.len());
                reversed.row_count += 1;
            }
            *self = reversed;
        }
    }

    /// Append all rows from `other` into `self`.
    pub fn extend_rows(&mut self, other: CellRows) {
        if other.is_empty() {
            return;
        }
        if self.is_empty() {
            *self = other;
            return;
        }
        if self.row_offsets.is_empty()
            && other.row_offsets.is_empty()
            && self.col_count == other.col_count
        {
            self.cells.extend(other.cells);
            self.row_count += other.row_count;
            return;
        }
        for row in other {
            self.push_row(row);
        }
    }

    pub fn to_vec_rows(&self) -> Vec<Vec<CellValue>> {
        self.iter().map(|r| r.to_vec()).collect()
    }

    pub fn into_vec_rows(self) -> Vec<Vec<CellValue>> {
        self.into_iter().collect()
    }
}

impl PartialEq for CellRows {
    fn eq(&self, other: &Self) -> bool {
        self.row_count == other.row_count && self.iter().eq(other.iter())
    }
}

impl std::ops::Index<usize> for CellRows {
    type Output = [CellValue];

    #[inline]
    fn index(&self, index: usize) -> &Self::Output {
        self.get(index).expect("CellRows index out of bounds")
    }
}

impl std::ops::IndexMut<usize> for CellRows {
    #[inline]
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        self.get_mut(index).expect("CellRows index out of bounds")
    }
}

impl From<Vec<Vec<CellValue>>> for CellRows {
    fn from(rows: Vec<Vec<CellValue>>) -> Self {
        Self::from_rows(rows)
    }
}

impl From<CellRows> for Vec<Vec<CellValue>> {
    fn from(rows: CellRows) -> Self {
        rows.into_vec_rows()
    }
}

impl FromIterator<Vec<CellValue>> for CellRows {
    fn from_iter<T: IntoIterator<Item = Vec<CellValue>>>(iter: T) -> Self {
        let mut out = Self::new();
        for row in iter {
            out.push_row(row);
        }
        out
    }
}

pub struct CellRowsIter<'a> {
    rows: &'a CellRows,
    front: usize,
    back: usize,
}

impl<'a> Iterator for CellRowsIter<'a> {
    type Item = &'a [CellValue];

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        let idx = self.front;
        self.front += 1;
        self.rows.get(idx)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = self.back.saturating_sub(self.front);
        (rem, Some(rem))
    }
}

impl<'a> DoubleEndedIterator for CellRowsIter<'a> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        self.back -= 1;
        self.rows.get(self.back)
    }
}

impl ExactSizeIterator for CellRowsIter<'_> {}
impl std::iter::FusedIterator for CellRowsIter<'_> {}

impl<'a> IntoIterator for &'a CellRows {
    type Item = &'a [CellValue];
    type IntoIter = CellRowsIter<'a>;

    #[inline]
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

pub struct CellRowsIntoIter {
    cells: std::vec::IntoIter<CellValue>,
    col_count: usize,
    row_offsets: Vec<usize>,
    row_index: usize,
    row_count: usize,
}

impl Iterator for CellRowsIntoIter {
    type Item = Vec<CellValue>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.row_index >= self.row_count {
            return None;
        }
        let width = if self.row_offsets.is_empty() {
            self.col_count
        } else {
            self.row_offsets[self.row_index + 1] - self.row_offsets[self.row_index]
        };
        self.row_index += 1;
        let mut row = Vec::with_capacity(width);
        row.extend(self.cells.by_ref().take(width));
        Some(row)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let rem = self.row_count.saturating_sub(self.row_index);
        (rem, Some(rem))
    }
}

impl ExactSizeIterator for CellRowsIntoIter {}
impl std::iter::FusedIterator for CellRowsIntoIter {}

impl IntoIterator for CellRows {
    type Item = Vec<CellValue>;
    type IntoIter = CellRowsIntoIter;

    fn into_iter(self) -> Self::IntoIter {
        CellRowsIntoIter {
            cells: self.cells.into_iter(),
            col_count: self.col_count,
            row_offsets: self.row_offsets,
            row_index: 0,
            row_count: self.row_count,
        }
    }
}

impl Serialize for CellRows {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.collect_seq(self.iter())
    }
}

impl<'de> Deserialize<'de> for CellRows {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct RowSeed<'a>(&'a mut CellRows);

        impl<'de> serde::de::DeserializeSeed<'de> for RowSeed<'_> {
            type Value = ();

            fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
            where
                D: serde::Deserializer<'de>,
            {
                struct SingleRowVisitor<'a>(&'a mut CellRows);

                impl<'de> serde::de::Visitor<'de> for SingleRowVisitor<'_> {
                    type Value = ();

                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str("a sequence of cell values")
                    }

                    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
                    where
                        A: serde::de::SeqAccess<'de>,
                    {
                        let start = self.0.cells.len();
                        if let Some(hint) = seq.size_hint() {
                            self.0.cells.reserve(hint);
                        }
                        while let Some(cell) = seq.next_element::<CellValue>()? {
                            self.0.cells.push(cell);
                        }
                        let width = self.0.cells.len() - start;
                        self.0.finish_pushed_row(width);
                        Ok(())
                    }
                }

                deserializer.deserialize_seq(SingleRowVisitor(self.0))
            }
        }

        struct RowsVisitor;

        impl<'de> serde::de::Visitor<'de> for RowsVisitor {
            type Value = CellRows;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a 2D sequence of cell rows")
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                let mut rows = CellRows::new();
                while seq.next_element_seed(RowSeed(&mut rows))?.is_some() {}
                Ok(rows)
            }
        }

        deserializer.deserialize_seq(RowsVisitor)
    }
}

/// Zero-copy row container abstraction accepted by export and formatting helpers, supporting
/// `&CellRows`, `&[Vec<CellValue>]`, `&Vec<Vec<CellValue>>`, and `&[&[CellValue]]`.
pub trait CellRowSource {
    fn row_len(&self) -> usize;
    fn row_at(&self, index: usize) -> Option<&[CellValue]>;

    #[inline]
    fn is_empty_rows(&self) -> bool {
        self.row_len() == 0
    }
}

impl CellRowSource for CellRows {
    #[inline]
    fn row_len(&self) -> usize {
        self.len()
    }

    #[inline]
    fn row_at(&self, index: usize) -> Option<&[CellValue]> {
        self.get(index)
    }
}

impl CellRowSource for [Vec<CellValue>] {
    #[inline]
    fn row_len(&self) -> usize {
        self.len()
    }

    #[inline]
    fn row_at(&self, index: usize) -> Option<&[CellValue]> {
        self.get(index).map(Vec::as_slice)
    }
}

impl CellRowSource for Vec<Vec<CellValue>> {
    #[inline]
    fn row_len(&self) -> usize {
        self.len()
    }

    #[inline]
    fn row_at(&self, index: usize) -> Option<&[CellValue]> {
        self.get(index).map(Vec::as_slice)
    }
}

impl CellRowSource for [&[CellValue]] {
    #[inline]
    fn row_len(&self) -> usize {
        self.len()
    }

    #[inline]
    fn row_at(&self, index: usize) -> Option<&[CellValue]> {
        self.get(index).copied()
    }
}

impl CellRowSource for Vec<&[CellValue]> {
    #[inline]
    fn row_len(&self) -> usize {
        self.len()
    }

    #[inline]
    fn row_at(&self, index: usize) -> Option<&[CellValue]> {
        self.get(index).copied()
    }
}

impl<const N: usize> CellRowSource for [Vec<CellValue>; N] {
    #[inline]
    fn row_len(&self) -> usize {
        N
    }

    #[inline]
    fn row_at(&self, index: usize) -> Option<&[CellValue]> {
        self.get(index).map(Vec::as_slice)
    }
}

impl<const N: usize> CellRowSource for [&[CellValue]; N] {
    #[inline]
    fn row_len(&self) -> usize {
        N
    }

    #[inline]
    fn row_at(&self, index: usize) -> Option<&[CellValue]> {
        self.get(index).copied()
    }
}

impl<T: CellRowSource + ?Sized> CellRowSource for &T {
    #[inline]
    fn row_len(&self) -> usize {
        (**self).row_len()
    }

    #[inline]
    fn row_at(&self, index: usize) -> Option<&[CellValue]> {
        (**self).row_at(index)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ResultColumn {
    pub key: String,
    pub label: String,
    pub type_name: Option<String>,
    pub nullable: bool,
    pub source_table: Option<String>,
    pub source_column: Option<String>,
    pub editable: bool,
    #[serde(default)]
    pub remarks: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CompilationError {
    pub line: i32,
    pub position: i32,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SqlResult {
    pub columns: Vec<ResultColumn>,
    pub rows: CellRows,
    pub row_locators: Vec<Option<String>>,
    /// 主键列在 `columns` 中的名称与列下标；桌面端启用按需定位时用于仅对被编辑行即时签发 `RowLocator`。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edit_pk_columns: Vec<(String, usize)>,
    pub affected_rows: i64,
    pub elapsed_ms: u64,
    pub has_more: bool,
    pub offset: usize,
    pub page_size: usize,
    pub pageable: bool,
    pub editable: bool,
    pub edit_schema: Option<String>,
    pub edit_table: Option<String>,
    pub warnings: Vec<String>,
    pub compilation_errors: Vec<CompilationError>,
    /// Optional row-major bitset marking cells whose underlying driver storage value is real
    /// binary/BLOB. `Some(Vec::new())` means tracked with zero binary cells (zero heap allocation);
    /// `None` means untracked/unavailable (e.g. after serde deserialization).
    #[serde(skip)]
    pub binary_cells: Option<Vec<u8>>,
}

impl SqlResult {
    #[inline]
    pub fn is_binary_cell(&self, row_idx: usize, col_idx: usize) -> bool {
        binary_cell_bit_get(
            self.binary_cells.as_deref(),
            self.columns.len(),
            row_idx,
            col_idx,
        )
    }
}

fn default_true() -> bool {
    true
}

/// 存储过程/函数参数元数据（通过方言字典表或 JDBC `DatabaseMetaData` 自省获得）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RoutineParameterMeta {
    pub name: String,
    #[serde(default)]
    pub mode: RoutineParameterMode,
    pub data_type: String,
    #[serde(default = "default_true")]
    pub nullable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<String>,
    #[serde(default)]
    pub ordinal_position: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specific_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remarks: Option<String>,
}

/// 附加结果集（用于多结果集查询、存储过程 `CALL`/`EXEC` 或 Oracle `SYS_REFCURSOR`）。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ExtraResultSet {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub columns: Vec<ResultColumn>,
    pub rows: CellRows,
    #[serde(default)]
    pub affected_rows: i64,
    #[serde(default)]
    pub has_more: bool,
}

/// 兼容单结果集与多结果集的 SQL 执行响应包装器。
/// 序列化时将 `SqlResult` 全部字段扁平保留，并在存在附加结果集时附加 `extraResultSets`。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MultiSqlResult {
    #[serde(flatten)]
    pub primary: SqlResult,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_result_sets: Vec<ExtraResultSet>,
}

impl MultiSqlResult {
    pub fn new(primary: SqlResult) -> Self {
        Self {
            primary,
            extra_result_sets: Vec::new(),
        }
    }

    pub fn with_extra_result_sets(mut self, extra: Vec<ExtraResultSet>) -> Self {
        self.extra_result_sets = extra;
        self
    }

    pub fn total_result_set_count(&self) -> usize {
        let primary_has_set = !self.primary.columns.is_empty() || !self.primary.rows.is_empty();
        usize::from(primary_has_set) + self.extra_result_sets.len()
    }
}

impl From<SqlResult> for MultiSqlResult {
    fn from(primary: SqlResult) -> Self {
        Self::new(primary)
    }
}

/// Oracle / OceanBase-Oracle / 达梦表存储与分区参数摘要。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct OracleTableStorageInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub table_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tablespace_name: Option<String>,
    #[serde(default)]
    pub partitioned: bool,
    #[serde(default)]
    pub temporary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compression: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pct_free: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initial_extent: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_extent: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub num_rows: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocks: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partitioning_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subpartitioning_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partition_count: Option<i64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableFilterRule {
    pub column: String,
    pub operator: FilterOperator,
    pub value: Option<String>,
    pub second_value: Option<String>,
    #[serde(default)]
    pub values: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableSortRule {
    pub column: String,
    pub direction: SortDirection,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct TableQuery {
    #[serde(default)]
    pub filters: Vec<TableFilterRule>,
    #[serde(default)]
    pub sorts: Vec<TableSortRule>,
    #[serde(default)]
    pub filter_logic: FilterLogic,
}

impl TableQuery {
    pub fn rule_count(&self) -> usize {
        self.filters.len() + self.sorts.len()
    }
}

/// Read bit `(row_idx * col_count + col_idx)` from a row-major compact bitset.
#[inline]
pub fn binary_cell_bit_get(
    bitset: Option<&[u8]>,
    col_count: usize,
    row_idx: usize,
    col_idx: usize,
) -> bool {
    let Some(bits) = bitset else {
        return false;
    };
    if col_count == 0 || col_idx >= col_count {
        return false;
    }
    let Some(cell_idx) = row_idx
        .checked_mul(col_count)
        .and_then(|v| v.checked_add(col_idx))
    else {
        return false;
    };
    let byte_idx = cell_idx >> 3;
    let mask = 1u8 << (cell_idx & 7);
    bits.get(byte_idx).is_some_and(|b| (b & mask) != 0)
}

/// Set bit `(row_idx * col_count + col_idx)` in an on-demand row-major bitset.
#[inline]
pub fn binary_cell_bit_set(
    bitset: &mut Option<Vec<u8>>,
    col_count: usize,
    row_idx: usize,
    col_idx: usize,
) {
    if col_count == 0 || col_idx >= col_count {
        return;
    }
    let Some(cell_idx) = row_idx
        .checked_mul(col_count)
        .and_then(|v| v.checked_add(col_idx))
    else {
        return;
    };
    let byte_idx = cell_idx >> 3;
    let mask = 1u8 << (cell_idx & 7);
    let bits = bitset.get_or_insert_with(Vec::new);
    if bits.len() <= byte_idx {
        bits.resize(byte_idx + 1, 0);
    }
    bits[byte_idx] |= mask;
}

/// Clear bit `(row_idx * col_count + col_idx)` in a row-major compact bitset if present.
#[inline]
pub fn binary_cell_bit_clear(
    bitset: &mut Option<Vec<u8>>,
    col_count: usize,
    row_idx: usize,
    col_idx: usize,
) {
    let Some(bits) = bitset.as_mut() else {
        return;
    };
    if col_count == 0 || col_idx >= col_count {
        return;
    }
    let Some(cell_idx) = row_idx
        .checked_mul(col_count)
        .and_then(|v| v.checked_add(col_idx))
    else {
        return;
    };
    let byte_idx = cell_idx >> 3;
    let mask = 1u8 << (cell_idx & 7);
    if let Some(byte) = bits.get_mut(byte_idx) {
        *byte &= !mask;
    }
}

/// Remove column `col_idx` from a row-major bitset covering `row_count` rows of `col_count` columns.
pub fn binary_cell_bits_remove_column(
    bitset: &mut Option<Vec<u8>>,
    row_count: usize,
    col_count: usize,
    col_idx: usize,
) {
    let Some(old_bits) = bitset.as_deref() else {
        return;
    };
    if col_count == 0 || col_idx >= col_count || row_count == 0 {
        return;
    }
    let new_col_count = col_count - 1;
    let mut rebuilt: Option<Vec<u8>> = Some(Vec::new());
    if new_col_count > 0 {
        for r in 0..row_count {
            let mut dst_c = 0usize;
            for c in 0..col_count {
                if c == col_idx {
                    continue;
                }
                if binary_cell_bit_get(Some(old_bits), col_count, r, c) {
                    binary_cell_bit_set(&mut rebuilt, new_col_count, r, dst_c);
                }
                dst_c += 1;
            }
        }
    }
    *bitset = rebuilt;
}

/// Truncate a row-major bitset to `new_row_count` rows of `col_count` columns.
pub fn binary_cell_bits_truncate_rows(
    bitset: &mut Option<Vec<u8>>,
    new_row_count: usize,
    col_count: usize,
) {
    let Some(bits) = bitset.as_mut() else {
        return;
    };
    let keep_bits = new_row_count.saturating_mul(col_count);
    if keep_bits == 0 {
        bits.clear();
        bits.shrink_to_fit();
        return;
    }
    let keep_bytes = keep_bits.div_ceil(8);
    if bits.len() > keep_bytes {
        bits.truncate(keep_bytes);
    }
    let rem = keep_bits & 7;
    if rem != 0
        && let Some(last) = bits.get_mut(keep_bytes - 1)
    {
        *last &= (1u8 << rem) - 1;
    }
    if bits.iter().all(|&b| b == 0) {
        bits.clear();
        bits.shrink_to_fit();
    }
}

/// Reverse row order in a row-major bitset covering `row_count` rows of `col_count` columns.
pub fn binary_cell_bits_reverse_rows(
    bitset: &mut Option<Vec<u8>>,
    row_count: usize,
    col_count: usize,
) {
    let Some(old_bits) = bitset.as_deref() else {
        return;
    };
    if row_count <= 1 || col_count == 0 {
        return;
    }
    let mut rebuilt: Option<Vec<u8>> = Some(Vec::new());
    for r in 0..row_count {
        let dst_r = row_count - 1 - r;
        for c in 0..col_count {
            if binary_cell_bit_get(Some(old_bits), col_count, r, c) {
                binary_cell_bit_set(&mut rebuilt, col_count, dst_r, c);
            }
        }
    }
    *bitset = rebuilt;
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ColumnInfo {
    pub name: String,
    pub type_name: String,
    pub column_size: Option<i32>,
    pub decimal_digits: Option<i32>,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub primary_key: bool,
    pub auto_increment: bool,
    pub remarks: Option<String>,
    pub extra: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_expression: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IndexInfo {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
    pub index_type: Option<String>,
    pub primary_key_backing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_condition: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_expressions: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub definition_sql: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ForeignKeyInfo {
    pub name: Option<String>,
    pub column: String,
    pub referenced_schema: Option<String>,
    pub referenced_table: String,
    pub referenced_column: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ObjectDetail {
    pub schema_name: Option<String>,
    pub name: String,
    pub object_type: String,
    pub remarks: Option<String>,
    pub columns: Vec<ColumnInfo>,
    pub primary_keys: Vec<String>,
    pub indexes: Vec<IndexInfo>,
    pub foreign_keys: Vec<ForeignKeyInfo>,
    pub incoming_foreign_keys: Vec<ForeignKeyInfo>,
    pub structure_version: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TablePage {
    pub schema_name: Option<String>,
    pub table_name: String,
    pub columns: Vec<ColumnInfo>,
    pub rows: CellRows,
    pub row_locators: Vec<Option<String>>,
    pub primary_keys: Vec<String>,
    pub editable: bool,
    pub edit_disabled_reason: Option<String>,
    pub next_cursor: Option<String>,
    pub prev_cursor: Option<String>,
    pub has_more: bool,
    pub elapsed_ms: u64,
    #[serde(skip)]
    pub binary_cells: Option<Vec<u8>>,
}

impl TablePage {
    #[inline]
    pub fn is_binary_cell(&self, row_idx: usize, col_idx: usize) -> bool {
        binary_cell_bit_get(
            self.binary_cells.as_deref(),
            self.columns.len(),
            row_idx,
            col_idx,
        )
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ColumnDesign {
    pub original_name: Option<String>,
    pub name: String,
    pub type_name: String,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub primary_key: bool,
    pub auto_increment: bool,
    /// `None` means "do not modify comment"; `Some("")` means "clear comment".
    pub remarks: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct IndexDesign {
    pub original_name: Option<String>,
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableDesignRequest {
    pub schema_name: Option<String>,
    pub table_name: String,
    pub columns: Vec<ColumnDesign>,
    pub indexes: Vec<IndexDesign>,
    pub expected_structure_version: Option<String>,
    pub production_confirmation: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagramKeyColumn {
    pub name: String,
    pub type_name: Option<String>,
    pub primary_key: bool,
    pub foreign_key: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagramTable {
    pub name: String,
    pub schema_name: String,
    pub key_columns: Vec<DiagramKeyColumn>,
    pub column_count: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiagramRelation {
    pub constraint_name: Option<String>,
    pub from_table: String,
    pub from_column: String,
    pub to_table: String,
    pub to_column: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SchemaDiagram {
    pub schema_name: Option<String>,
    pub tables: Vec<DiagramTable>,
    pub relations: Vec<DiagramRelation>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseSession {
    pub session_id: Option<String>,
    pub user: Option<String>,
    pub host: Option<String>,
    pub database: Option<String>,
    pub state: Option<String>,
    pub command: Option<String>,
    pub duration_seconds: Option<i64>,
    pub sql: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SessionBlock {
    pub blocked_session_id: String,
    pub blocking_session_id: String,
    pub wait_object: Option<String>,
    pub wait_seconds: Option<i64>,
    pub blocked_sql: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DatabaseSessionPage {
    pub supported: bool,
    pub can_kill: bool,
    pub sessions: Vec<DatabaseSession>,
    pub message: Option<String>,
    pub blocking_supported: bool,
    pub blocks: Vec<SessionBlock>,
    pub blocking_message: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BackupTask {
    pub id: i64,
    pub name: String,
    pub connection_id: i64,
    pub scope: String,
    pub schema_name: Option<String>,
    pub table_name: Option<String>,
    pub table_names: Vec<String>,
    pub backup_method: String,
    pub tool_path: Option<String>,
    pub extra_args: Option<String>,
    pub native_connect_name: Option<String>,
    pub cron: Option<String>,
    pub schedule_zone: Option<String>,
    pub retention_count: Option<i32>,
    #[serde(default)]
    pub retention_days: Option<i32>,
    pub storage_profile_id: Option<i64>,
    pub remote_path: Option<String>,
    pub enabled: bool,
    pub last_status: Option<String>,
    pub last_message: Option<String>,
    pub last_file_path: Option<String>,
    pub last_file_size: Option<i64>,
    pub last_run_at: Option<String>,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MigrationOptions {
    pub identifier_case_policy: String,
    pub conflict_mode: String,
    pub include_data: bool,
    pub include_indexes: bool,
    pub include_foreign_keys: bool,
    pub include_check_constraints: bool,
    pub include_comments: bool,
    pub include_sequences: bool,
    pub include_program_objects: bool,
    pub create_target_schema_if_missing: bool,
    pub case_sensitive_collation: bool,
    pub timezone_policy: String,
    pub empty_string_to_oracle_policy: String,
    pub pg_nul_byte_policy: String,
    pub unbounded_number_precision: i32,
    pub unbounded_number_scale: i32,
    pub use_oracle_scn_snapshot: bool,
    pub verify_after_migration: bool,
    pub verify_level: String,
    pub concurrency: usize,
    pub selected_tables: Vec<String>,
    pub selected_program_objects: Vec<String>,
    pub column_type_overrides: HashMap<String, String>,
    pub program_object_overrides: HashMap<String, String>,
    pub table_name_mapping: HashMap<String, String>,
    pub storage_profile_id: Option<i64>,
    pub artifact_name: Option<String>,
}

impl Default for MigrationOptions {
    fn default() -> Self {
        Self {
            identifier_case_policy: "PRESERVE".into(),
            conflict_mode: "FAIL".into(),
            include_data: true,
            include_indexes: true,
            include_foreign_keys: true,
            include_check_constraints: true,
            include_comments: true,
            include_sequences: true,
            include_program_objects: false,
            create_target_schema_if_missing: true,
            case_sensitive_collation: true,
            timezone_policy: "UTC".into(),
            empty_string_to_oracle_policy: "FAIL".into(),
            pg_nul_byte_policy: "FAIL".into(),
            unbounded_number_precision: 38,
            unbounded_number_scale: 10,
            use_oracle_scn_snapshot: true,
            verify_after_migration: true,
            verify_level: "L3_FULL_HASH".into(),
            concurrency: 4,
            selected_tables: Vec::new(),
            selected_program_objects: Vec::new(),
            column_type_overrides: HashMap::new(),
            program_object_overrides: HashMap::new(),
            table_name_mapping: HashMap::new(),
            storage_profile_id: None,
            artifact_name: None,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditLogEntry {
    pub id: i64,
    pub actor: String,
    pub action: String,
    pub connection_id: Option<i64>,
    pub target: Option<String>,
    pub detail: Option<String>,
    pub remote_address: Option<String>,
    pub forwarded_for: Option<String>,
    pub user_agent: Option<String>,
    pub request_id: Option<String>,
    pub prev_hash: Option<String>,
    pub event_hash: Option<String>,
    pub created_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TableRelationPair {
    pub left_table: String,
    pub left_column: String,
    pub right_table: String,
    pub right_column: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MinedTableRelation {
    pub left_table: String,
    pub left_column: String,
    pub right_table: String,
    pub right_column: String,
    pub hits: usize,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StatusKind {
    Info,
    Success,
    Loading,
    Error,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceStatus {
    pub kind: StatusKind,
    pub text: String,
    pub detail: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routine_parameter_meta_and_multi_sql_result_backwards_compat() {
        let param_json = r#"{"name":"p_id","mode":"INOUT","dataType":"BIGINT","defaultValue":"0","ordinalPosition":1}"#;
        let param: RoutineParameterMeta = serde_json::from_str(param_json).unwrap();
        assert_eq!(param.name, "p_id");
        assert_eq!(param.mode, RoutineParameterMode::InOut);
        assert!(param.nullable);
        assert_eq!(param.default_value.as_deref(), Some("0"));

        let base = SqlResult {
            columns: vec![ResultColumn {
                key: "id".into(),
                label: "id".into(),
                type_name: Some("INT".into()),
                nullable: false,
                source_table: None,
                source_column: None,
                editable: false,
                remarks: None,
            }],
            rows: CellRows::from(vec![vec![CellValue::Int(1)]]),
            row_locators: vec![None],
            edit_pk_columns: Vec::new(),
            affected_rows: 0,
            elapsed_ms: 5,
            has_more: false,
            offset: 0,
            page_size: 100,
            pageable: false,
            editable: false,
            edit_schema: None,
            edit_table: None,
            warnings: vec![],
            compilation_errors: vec![],
            binary_cells: None,
        };

        // 旧 SqlResult JSON 可直接反序列化为 MultiSqlResult
        let base_json = serde_json::to_string(&base).unwrap();
        let multi_from_legacy: MultiSqlResult = serde_json::from_str(&base_json).unwrap();
        assert!(multi_from_legacy.extra_result_sets.is_empty());
        assert_eq!(multi_from_legacy.total_result_set_count(), 1);

        // 带 extraResultSets 的 MultiSqlResult 也可被旧客户端按 SqlResult 反序列化
        let multi =
            MultiSqlResult::from(base.clone()).with_extra_result_sets(vec![ExtraResultSet {
                name: Some("cursor_1".into()),
                columns: base.columns.clone(),
                rows: CellRows::from(vec![vec![CellValue::Int(2)]]),
                affected_rows: 0,
                has_more: false,
            }]);
        assert_eq!(multi.total_result_set_count(), 2);
        let multi_json = serde_json::to_string(&multi).unwrap();
        assert!(multi_json.contains("\"extraResultSets\""));
        let downgraded: SqlResult = serde_json::from_str(&multi_json).unwrap();
        assert_eq!(downgraded, base);
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn cell_value_size_is_24_bytes_on_64_bit() {
        assert_eq!(std::mem::size_of::<CellValue>(), 24);
    }

    #[test]
    fn cell_rows_json_roundtrip_contiguous_layout_and_mutations() {
        let mut rows = CellRows::with_capacity(3, 3);
        rows.push_row([CellValue::Int(1), CellValue::from("alpha"), CellValue::Null]);
        rows.push_row([
            CellValue::Int(2),
            CellValue::Bool(true),
            CellValue::Float(3.5),
        ]);
        rows.push_row_with(|out| {
            out.push(CellValue::Int(3));
            out.push(CellValue::from_string(String::new()));
            out.push(CellValue::Bool(false));
        });

        assert!(rows.is_contiguous_uniform());
        assert_eq!(rows.len(), 3);
        assert_eq!(rows.col_count(), 3);
        assert_eq!(rows.total_cells(), 9);
        assert_eq!(rows.flat_cells().len(), 9);
        assert_eq!(rows[0][1].as_str(), Some("alpha"));
        assert_eq!(rows[2][1].as_str(), Some(""));

        // JSON wire format must be byte-identical to Vec<Vec<CellValue>>
        let legacy: Vec<Vec<CellValue>> = rows.to_vec_rows();
        let compact_json = serde_json::to_string(&rows).unwrap();
        let legacy_json = serde_json::to_string(&legacy).unwrap();
        assert_eq!(compact_json, legacy_json);

        let decoded: CellRows = serde_json::from_str(&compact_json).unwrap();
        assert_eq!(decoded, rows);
        assert!(decoded.is_contiguous_uniform());

        // In-place reverse & mutation
        let mut rev = rows.clone();
        rev.reverse();
        assert_eq!(rev[0][0], CellValue::Int(3));
        assert_eq!(rev[2][0], CellValue::Int(1));
        rev[0][1] = CellValue::from("updated");
        assert_eq!(
            rev.get_cell(0, 1).and_then(CellValue::as_str),
            Some("updated")
        );

        // Truncate and pop
        rev.truncate(2);
        assert_eq!(rev.len(), 2);
        let popped = rev.pop().unwrap();
        assert_eq!(popped[0], CellValue::Int(2));
        assert_eq!(rev.len(), 1);

        // Ragged fallback remains lossless
        let mut ragged = CellRows::new();
        ragged.push_row([CellValue::Int(1), CellValue::Int(2)]);
        ragged.push_row([CellValue::Int(3)]);
        assert!(!ragged.is_contiguous_uniform());
        assert_eq!(ragged.len(), 2);
        assert_eq!(
            ragged.get(0),
            Some(&[CellValue::Int(1), CellValue::Int(2)][..])
        );
        assert_eq!(ragged.get(1), Some(&[CellValue::Int(3)][..]));
        let ragged_json = serde_json::to_string(&ragged).unwrap();
        assert_eq!(ragged_json, "[[1,2],[3]]");
        let ragged_back: CellRows = serde_json::from_str(&ragged_json).unwrap();
        assert_eq!(ragged_back, ragged);
    }

    #[test]
    fn cell_rows_large_matrix_is_single_contiguous_allocation() {
        let row_count = 10_000usize;
        let col_count = 8usize;
        let mut rows = CellRows::with_capacity(row_count, col_count);
        for i in 0..row_count as i64 {
            rows.push_row_with(|buf| {
                buf.push(CellValue::Int(i));
                buf.push(CellValue::Bool(i % 2 == 0));
                buf.push(CellValue::Float(i as f64 * 0.5));
                buf.push(CellValue::Null);
                buf.push(CellValue::Int(i * 10));
                buf.push(CellValue::Int(i * 100));
                buf.push(CellValue::Null);
                buf.push(CellValue::Int(i));
            });
        }
        assert!(rows.is_contiguous_uniform());
        assert_eq!(rows.len(), row_count);
        assert_eq!(rows.total_cells(), row_count * col_count);
        assert_eq!(rows.cell_capacity(), row_count * col_count);
        // Contiguous storage: adjacent rows sit strictly back-to-back in memory
        let p0 = rows[0].as_ptr();
        let p1 = rows[1].as_ptr();
        assert_eq!(unsafe { p1.offset_from(p0) }, col_count as isize);
    }

    #[test]
    fn p1_7_credential_structs_redact_secrets_in_debug() {
        let ssh = SshTunnelConfig {
            enabled: true,
            host: "bastion.internal".into(),
            port: 22,
            username: "ops".into(),
            auth_mode: SshAuthMode::PrivateKey,
            password: Some("ssh-secret-pw".into()),
            private_key: Some("-----BEGIN OPENSSH PRIVATE KEY-----\nTOPSECRET".into()),
            passphrase: Some("key-passphrase-123".into()),
            server_fingerprint: Some("SHA256:abc".into()),
            skip_host_key_check: false,
        };
        let ssh_dbg = format!("{ssh:?}");
        assert!(!ssh_dbg.contains("ssh-secret-pw"));
        assert!(!ssh_dbg.contains("TOPSECRET"));
        assert!(!ssh_dbg.contains("key-passphrase-123"));
        assert!(ssh_dbg.contains("<redacted>"));
        assert!(ssh_dbg.contains("bastion.internal"));

        let req = ConnectionRequest {
            name: "prod-pg".into(),
            db_type: DbType::PostgreSql,
            jdbc_url: "postgresql://admin:inline-url-pw@db.example:5432/app?password=qsecret"
                .into(),
            username: "admin".into(),
            password: Some("db-super-secret".into()),
            environment: Environment::Prod,
            readonly: false,
            driver_mode: DriverMode::Auto,
            group_name: None,
            tags: None,
            default_schema: None,
            init_sql: None,
            description: None,
            ssh: Some(ssh),
        };
        let req_dbg = format!("{req:?}");
        assert!(!req_dbg.contains("db-super-secret"));
        assert!(!req_dbg.contains("inline-url-pw"));
        assert!(!req_dbg.contains("qsecret"));
        assert!(!req_dbg.contains("TOPSECRET"));
        assert!(req_dbg.contains("prod-pg"));
        assert!(req_dbg.contains("<redacted>"));
    }
}
