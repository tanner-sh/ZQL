# ZQL (Rust + GPUI)

Pure-Rust, GPU-accelerated native desktop database workbench, CLI (`zql`), and embedded Streamable HTTP MCP Server — built from the ground up in **Rust (Edition 2024) + GPUI (`gpui-kit 1.0.0`)** with zero JVM, zero Node.js/Electron, and zero OpenSSL native dependencies.

---

## Features

- **Multi-Database Engine & 11 SQL Dialects**: PostgreSQL, MySQL, MariaDB, Oracle, Dameng (DM8), OceanBase (MySQL & Oracle modes), SQL Server, SQLite, ClickHouse, and H2, with built-in SSH tunneling (`russh`), pooled sessions, and `ExecutionGuard` safety gates (read-only blocking, exact-name `prod` confirmation, unscoped `UPDATE`/`DELETE` confirmation).
- **SQL Workbench**: Tree-sitter SQL editor with metadata-driven autocomplete, 4-tier smart `JOIN` inference, unknown-table diagnostics, `:param` binding, manual transactions (`BEGIN`/`COMMIT`/`ROLLBACK` with schema lock), multi-result grids, pushdown paging/sort/filter, inline cell editing, 8-slot colorblind-safe Bar/Line/Pie result charts, `EXPLAIN` insights, Command Window (`STOP`/`CONTINUE`), SQL History/Stats, Snippets, and streaming multi-GB SQL file execution.
- **Table Data, Visual Designer & Schema Objects**: Keyset-paginated editable table grid (explicit `NULL` vs `""`, optimistic concurrency conflict resolution modal, batch edit, undo/redo, 6-format export, streaming import), 7-tab Object Detail & visual Table Designer, programmable schema objects (Views, Materialized Views, Sequences, Triggers, Procedures, Functions) with Oracle `ALL_ERRORS` & `DBMS_OUTPUT`, Routine invocation, and native GPUI Canvas ER Diagram with SVG export.
- **Operations & Governance (18-Section Unified Management Drawer)**:
  - *Operations*: Connections CRUD + PBKDF2/AES-GCM encrypted config archive (`zql-config-archive` / `zql-connections.zql.json`), Backups (logical SQL + native `mysqldump`/`pg_dump`/`exp`, Local/SFTP/FTP/FTPS/SMB/NFS, SHA-256 verification), Streaming Restore Center, Sessions & Blocking/Deadlock Chain analysis, Server Info & Capabilities, Pool Monitor.
  - *Data & Schema*: Schema Diff, Deduplicated Schema Snapshots & Drift, PK-Hash Data Diff (no `DELETE` by default), FK-Topological Schema Export, Cron Scheduled Exports, Cross-Connection Data Transfer, Full-Schema Data Search, Table Relations, and 11-Dialect Heterogeneous Database Migration (Direct Online + `.zqlpkg` v1 binary archive + `L1`/`L2`/`L3_FULL_HASH` verification + Markdown reports).
  - *External Integrations & Security*: Embedded Streamable HTTP MCP Server (`/mcp`, 20 tools, per-agent access levels & resource caps), Tamper-Evident SHA-256 Audit Hash Chain + Webhook notifications (`X-ZQL-Signature`), Local Users (Argon2id + lockout), User Groups, Connection Access Policies, and Personal Access Tokens (`zql_pat_*`).

---

## Workspace Architecture (12 Crates)

| Crate | Responsibility |
| --- | --- |
| [`crates/zql-core`](crates/zql-core) | Domain models, ~90 `ErrorCode`s, `ZqlError`/`ZqlResult`, `ExecutionGuard`, HMAC row-locator/cursor codecs, FK topological sort, JOIN inference, ER layout, chart model, CSV/JSON/XML/Markdown/SQL/XLSX export |
| [`crates/zql-dialects`](crates/zql-dialects) | 11 database dialects + `DefaultDialect`, AST/lexical SQL classifier, splitter, formatter, `:param` binder, pushdown rewriter, JOIN miner, canonical cross-dialect type mapping |
| [`crates/zql-store`](crates/zql-store) | Bundled SQLite WAL repository (`data/zql.db`, 34 tables), AES-256-GCM + OS Keychain (`"ZQL"`) master key, PBKDF2 encrypted config archive, SHA-256 audit hash chain, RBAC/PAT/MCP stores, user preferences |
| [`crates/zql-engine`](crates/zql-engine) | Async drivers (SQLite, PostgreSQL, MySQL/MariaDB, MSSQL, ClickHouse), `russh` SSH tunnels, connection pool, `moka` metadata cache, SQL/tx/data-edit/import/design/routines/sessions services |
| [`crates/zql-ops`](crates/zql-ops) | `AppServices` & `OpsHub`, `BackgroundTaskCoordinator` (RAII guards), storage adapters, Backup/Restore, streaming SQL file runner, Diff, Snapshots, Search, Transfer, `.zqlpkg` v1 Migration Engine |
| [`crates/zql-server`](crates/zql-server) | Embedded Axum HTTP REST (`/api/*`) + Streamable HTTP MCP Server (`/mcp`, 20 tools), `ZqlServer`/`ZqlServerConfig`, session (`zql_session`)/PAT (`zql_pat_*`)/MCP-key (`zql_mcp_*`) auth, `cli-endpoint.json` discovery |
| [`crates/zql-cli`](crates/zql-cli) | Standalone `zql` CLI & REPL (`connections`, `query`, `exec`, `explain`, `format`, `tx`, `script`, `schema`, `export`, `repl`, `config`, `status`), installed to `~/.local/bin/zql` |
| [`crates/zql-ui-shell`](crates/zql-ui-shell) | Light/Dark theme tokens, `AppState`, header bar, resource explorer tree, document tab strip, status bar, command palette (`⌘K`), object search (`⌘P`), confirmation & error modals |
| [`crates/zql-ui-sql`](crates/zql-ui-sql) | SQL Workbench, Tree-sitter editor, virtualized result grid, GPUI Canvas charts, Explain panel, Command Console, parameter/export modals, History/Snippets/SQL-file drawers |
| [`crates/zql-ui-table`](crates/zql-ui-table) | Editable Table Data grid, query builder drawer, conflict resolution modal, Object Detail & visual Table Designer, Schema Object manager, Routine invoke modal, GPUI Canvas ER Diagram |
| [`crates/zql-ui-mgmt`](crates/zql-ui-mgmt) | Unified 1100px Management Drawer covering all 18 operational, data, MCP, and governance panels + PAT modal |
| [`crates/zql-app`](crates/zql-app) | Native desktop binary: GPUI bootstrap, macOS/OS menus, single-instance lock, quit guard, embedded `ZqlServer`, 30s cron scheduler, full workbench composition |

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
cargo run -p zql-app

# Build & run the standalone `zql` CLI
cargo run -p zql-cli -- --help
cargo run -p zql-cli -- status
```

---

## Embedded MCP Server & Environment Variables

When `zql-app` starts, it automatically boots the embedded Axum server on loopback (`127.0.0.1:15173` by default) and writes `<home>/runtime/cli-endpoint.json` so the `zql` CLI connects automatically. The Streamable HTTP MCP endpoint is served at `http://127.0.0.1:<port>/mcp` (configure MCP agents, allowed origins, and per-connection permissions inside **Management Drawer → 外部集成 → MCP Server**).

| Environment Variable | Default | Description |
| --- | --- | --- |
| `ZQL_HOME` | OS app data dir (macOS `~/Library/Application Support/ZQL`, Windows `%LOCALAPPDATA%\ZQL`, Linux `$XDG_DATA_HOME/zql` or `~/.local/share/zql`) | Overrides the data directory (SQLite metadata DB `data/zql.db`, backups, exports, migrations, logs `logs/zql.log`, runtime) |
| `ZQL_MASTER_KEY` | OS Keychain (`"ZQL"`) / `secrets/zql-master.key` | Explicit master encryption key (useful for CI/headless smoke tests without OS Keychain prompt) |
| `ZQL_PORT` | `15173` (fallback `0`) | Port for the embedded HTTP/MCP server (`0` selects an ephemeral loopback port) |
| `ZQL_LOG` | *(unset)* | Tracing log filter override (e.g. `debug,zql_app=trace`) |
| `ZQL_THEME` | Persisted preference | Force initial theme (`light` or `dark`) |
| `ZQL_OPEN_MGMT` | *(unset)* | Auto-open a specific management drawer section on startup (e.g. `connections`, `mcp`, `audit`) |
| `ZQL_ALLOW_MULTI_INSTANCE` | `0` | Set to `1` to bypass the per-home single-instance lock |
| `ZQL_QUIT_AFTER_MS` | *(unset)* | Auto-exit after N milliseconds (automated launch smoke testing) |
| `ZQL_SERVER` | Auto-discovered desktop endpoint / active profile | Override target server URL for the `zql` CLI |
| `ZQL_TOKEN` | Active profile PAT | Override Personal Access Token (`zql_pat_*`) for the `zql` CLI |
| `ZQL_CONFIG` | `~/.config/zql/profiles.json` | Override CLI profile configuration file path |
