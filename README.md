# MyDataDev (Rust + GPUI)

Pure-Rust, GPU-accelerated native desktop database workbench, CLI (`mdd`), and embedded Streamable HTTP MCP Server — a ground-up rewrite of MyDataDev v1.0.3 in **Rust (Edition 2024) + GPUI (`gpui-kit 1.0.0`)** with zero JVM, zero Node.js/Electron, and zero OpenSSL native dependencies.

---

## Features

- **Multi-Database Engine & 11 SQL Dialects**: PostgreSQL, MySQL, MariaDB, Oracle, Dameng (DM8), OceanBase (MySQL & Oracle modes), SQL Server, SQLite, ClickHouse, and H2, with built-in SSH tunneling (`russh`), pooled sessions, and `ExecutionGuard` safety gates (read-only blocking, exact-name `prod` confirmation, unscoped `UPDATE`/`DELETE` confirmation).
- **SQL Workbench**: Tree-sitter SQL editor with metadata-driven autocomplete, 4-tier smart `JOIN` inference, unknown-table diagnostics, `:param` binding, manual transactions (`BEGIN`/`COMMIT`/`ROLLBACK` with schema lock), multi-result grids, pushdown paging/sort/filter, inline cell editing, 8-slot colorblind-safe Bar/Line/Pie result charts, `EXPLAIN` insights, Command Window (`STOP`/`CONTINUE`), SQL History/Stats, Snippets, and streaming multi-GB SQL file execution.
- **Table Data, Visual Designer & Schema Objects**: Keyset-paginated editable table grid (explicit `NULL` vs `""`, optimistic concurrency conflict resolution modal, batch edit, undo/redo, 6-format export, streaming import), 7-tab Object Detail & visual Table Designer, programmable schema objects (Views, Materialized Views, Sequences, Triggers, Procedures, Functions) with Oracle `ALL_ERRORS` & `DBMS_OUTPUT`, Routine invocation, and native GPUI Canvas ER Diagram with SVG export.
- **Operations & Governance (18-Section Unified Management Drawer)**:
  - *Operations*: Connections CRUD + PBKDF2/AES-GCM encrypted config archive, Backups (logical SQL + native `mysqldump`/`pg_dump`/`exp`, Local/SFTP/FTP/FTPS/SMB/NFS, SHA-256 verification), Streaming Restore Center, Sessions & Blocking/Deadlock Chain analysis, Server Info & Capabilities, Pool Monitor.
  - *Data & Schema*: Schema Diff, Deduplicated Schema Snapshots & Drift, PK-Hash Data Diff (no `DELETE` by default), FK-Topological Schema Export, Cron Scheduled Exports, Cross-Connection Data Transfer, Full-Schema Data Search, Table Relations, and 11-Dialect Heterogeneous Database Migration (Direct Online + `.mddpkg` v1 binary archive + `L1`/`L2`/`L3_FULL_HASH` verification + Markdown reports).
  - *External Integrations & Security*: Embedded Streamable HTTP MCP Server (`/mcp`, 20 tools, per-agent access levels & resource caps), Tamper-Evident SHA-256 Audit Hash Chain + Webhook notifications, Local Users (Argon2id + lockout), User Groups, Connection Access Policies, and Personal Access Tokens (`mdd_pat_*`).

---

## Workspace Architecture (12 Crates)

| Crate | Responsibility |
| --- | --- |
| [`crates/mdd-core`](crates/mdd-core) | Domain models, ~90 `ErrorCode`s, `ExecutionGuard`, HMAC row-locator/cursor codecs, FK topological sort, JOIN inference, ER layout, chart model, CSV/JSON/XML/Markdown/SQL/XLSX export |
| [`crates/mdd-dialects`](crates/mdd-dialects) | 11 database dialects + `DefaultDialect`, AST/lexical SQL classifier, splitter, formatter, `:param` binder, pushdown rewriter, JOIN miner, canonical cross-dialect type mapping |
| [`crates/mdd-store`](crates/mdd-store) | Bundled SQLite WAL repository (34 tables), AES-256-GCM + OS Keychain master key, PBKDF2 encrypted config archive, SHA-256 audit hash chain, RBAC/PAT/MCP stores, user preferences |
| [`crates/mdd-engine`](crates/mdd-engine) | Async drivers (SQLite, PostgreSQL, MySQL/MariaDB, MSSQL, ClickHouse), `russh` SSH tunnels, connection pool, `moka` metadata cache, SQL/tx/data-edit/import/design/routines/sessions services |
| [`crates/mdd-ops`](crates/mdd-ops) | `AppServices` & `OpsHub`, `BackgroundTaskCoordinator` (RAII guards), storage adapters, Backup/Restore, streaming SQL file runner, Diff, Snapshots, Search, Transfer, `.mddpkg` v1 Migration Engine |
| [`crates/mdd-server`](crates/mdd-server) | Embedded Axum HTTP REST (`/api/*`) + Streamable HTTP MCP Server (`/mcp`, 20 tools), session/PAT/MCP-key auth, `cli-endpoint.json` discovery |
| [`crates/mdd-cli`](crates/mdd-cli) | Standalone `mdd` CLI & REPL (`connections`, `query`, `exec`, `explain`, `format`, `tx`, `script`, `schema`, `export`, `repl`, `config`, `status`) |
| [`crates/mdd-ui-shell`](crates/mdd-ui-shell) | Light/Dark theme tokens, `AppState`, header bar, resource explorer tree, document tab strip, status bar, command palette (`⌘K`), object search (`⌘P`), confirmation & error modals |
| [`crates/mdd-ui-sql`](crates/mdd-ui-sql) | SQL Workbench, Tree-sitter editor, virtualized result grid, GPUI Canvas charts, Explain panel, Command Console, parameter/export modals, History/Snippets/SQL-file drawers |
| [`crates/mdd-ui-table`](crates/mdd-ui-table) | Editable Table Data grid, query builder drawer, conflict resolution modal, Object Detail & visual Table Designer, Schema Object manager, Routine invoke modal, GPUI Canvas ER Diagram |
| [`crates/mdd-ui-mgmt`](crates/mdd-ui-mgmt) | Unified 1100px Management Drawer covering all 18 operational, data, MCP, and governance panels + PAT modal |
| [`crates/mdd-app`](crates/mdd-app) | Native desktop binary: GPUI bootstrap, macOS/OS menus, single-instance lock, quit guard, embedded `MddServer`, 30s cron scheduler, full workbench composition |

---

## Prerequisites

- **Rust toolchain**: Rust `1.85+` (Edition 2024; verified on `rustc 1.100.1` / macOS arm64)
- **No external C/OpenSSL/Node/Java dependencies**: TLS uses pure-Rust `rustls` + `ring`, SQLite is bundled via `rusqlite`, and GPUI assets/shaders are bundled via `gpui-kit`.

---

## Build, Run & Test

```bash
# Run all tests across all 12 workspace crates
cargo test --workspace

# Run strict Clippy lints across all 12 workspace crates
cargo clippy --workspace --all-targets -- -D warnings

# Build & launch the native GPUI desktop workbench
cargo run -p mdd-app

# Build & run the standalone `mdd` CLI
cargo run -p mdd-cli -- --help
cargo run -p mdd-cli -- status
```

---

## Embedded MCP Server & Environment Variables

When `mdd-app` starts, it automatically boots the embedded Axum server on loopback (`127.0.0.1`) and writes `<home>/runtime/cli-endpoint.json` so `mdd` CLI connects automatically. The Streamable HTTP MCP endpoint is served at `http://127.0.0.1:<port>/mcp` (configure MCP agents, allowed origins, and per-connection permissions inside **Management Drawer → 外部集成 → MCP Server**).

| Environment Variable | Default | Description |
| --- | --- | --- |
| `MYDATADEV_DESKTOP_HOME` | OS app data dir (`~/Library/Application Support/MyDataDev`) | Overrides the data directory (SQLite metadata DB, backups, exports, migrations, logs, runtime) |
| `MYDATADEV_MASTER_KEY` | OS Keychain / generated key | Explicit master encryption key (useful for CI/headless smoke tests without OS Keychain prompt) |
| `MYDATADEV_PORT` | `5173` (fallback `0`) | Port for the embedded HTTP/MCP server (`0` selects an ephemeral loopback port) |
| `MYDATADEV_THEME` | Persisted preference | Force initial theme (`light` or `dark`) |
| `MYDATADEV_OPEN_MGMT` | *(unset)* | Auto-open a specific management drawer section on startup (e.g. `connections`, `mcp`, `audit`) |
| `MYDATADEV_ALLOW_MULTI_INSTANCE` | `0` | Set to `1` to bypass the per-home single-instance lock |
| `MYDATADEV_QUIT_AFTER_MS` | *(unset)* | Auto-exit after N milliseconds (automated launch smoke testing) |
