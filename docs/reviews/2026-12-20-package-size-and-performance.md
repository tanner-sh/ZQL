# ZQL 产品安装包体积构成分析与全栈性能测试报告

> 测试日期：2026-12-20 · 对照基线提交：`1c0da29`（分支 `test/package-size-and-perf`）
> 测试环境：macOS 27.3（arm64 Apple Silicon）、`rustc 1.100.1`、`cargo 1.100.1`
> 隔离说明：全部运行时测试均使用临时隔离目录与独立 `ZQL_MASTER_KEY` / `ZQL_PORT=0`，未触碰本机默认 `ZQL_HOME`。

---

## 一、核心结论摘要

1. **安装包体积极具优化空间**：当前仓库根 `Cargo.toml` 尚未配置 `[profile.release]`，默认编译生成的 `zql-app` 为 **114.48 MiB**，`ZQL.app`（含 `zql` CLI）达 **124.27 MiB**。仅通过 Release 编译选项（`opt-level="z" + lto="thin" + codegen-units=1 + strip="symbols" + panic="abort"`）即可将 `zql-app` 压缩至 **46.53 MiB（-59.4%）**，最终 macOS 安装包 `DMG (ULMO/LZMA)` 仅为 **13.38 MiB（仅桌面端）** / **14.84 MiB（含 CLI）**。
2. **体积构成的三大主要来源**：
   - **未裁剪符号与重复单态化**（默认构建特有）：`__LINKEDIT` 符号表占 **24.14 MiB**，异常展开表占 **12.32 MiB**，`core`/`alloc` 泛型单态化占 **16.02 MiB**；开启 LTO + `strip` + `panic="abort"` 后基本消除。
   - **`tree-sitter-sequel` 静态解析状态机表（最大硬底）**：单独占用 `__TEXT,__const` **12.67 MiB**（占常量段 69.6%），在体积优化构建后已接近整个代码段（17.21 MiB）的 74%，是后续进一步瘦身的头号瓶颈。
   - **隐性依赖膨胀**：`tiberius v0.13.0` 默认开启 `tokio-rustls/default` 触发 Cargo 特性统一，向全仓（含 `zql-cli`）额外拉入了 `aws-lc-rs` / `aws-lc-sys`（与既有的 `ring` 形成双套 TLS 加密原语，`zql-app` 中甚至出现两份 148 KiB 的 `_ecp_nistz256_precomputed` 表）；另 `gpui -> image` 默认引入了 `zune_jpeg` / `exr` / `gif` / `webp` 图像解码器，`gpui-kit` 的 `assets` 特性内嵌了约 807 KiB SVG 图标资源。
   - **纯 Rust 零外部原生依赖合规**：`otool -L` 验证 `zql-app` 与 `zql` 均仅链接 macOS 系统框架与 `libSystem`/`libobjc`/`libiconv`，零 OpenSSL / JVM / Node 依赖。
   - **ZQL 自研代码极为精简**：全部 11 个桌面工作区 crate 的代码与常量合计仅 **6.08 MiB**（占默认二进制核心段的 7.9%）。
3. **全栈性能表现优异**：
   - **桌面启动与内存**：`size-z-abort` 构建下，桌面端从冷启动到 SQLite WAL（34 表）初始化完成且嵌入式 HTTP/MCP 服务返回 `200 OK` 仅需 **195.7 ms**（比默认构建快 **34.4%**），常驻内存 **RSS 仅 100.5 MiB**；`zql` CLI 热缓存启动仅 **5.6–6.5 ms**。
   - **核心计算与安全门禁**：`ExecutionGuard` 校验约 **0.01–0.02 µs**（>5700 万次/秒），复杂 CTE+JOIN SQL 分类 **20.1 µs**，格式化 **8.7 µs**，5,000 语句脚本拆分 **2.73 ms**，50 表 120 外键 ER 布局 **138 µs**。
   - **导出与迁移吞吐（`opt-level=3`）**：10,000 行×8 列导出 CSV **1.97 ms（508 万行/秒）**、SQL INSERT **1.64 ms（608 万行/秒）**、JSON **4.55 ms**、XLSX **35.13 ms**；`.zqlpkg` v1 写入 50,000 行仅 **11.85 ms（422 万行/秒）**，SHA-256 校验 **9.06 ms**。
   - **嵌入式 HTTP & MCP 并发（16 并发）**：`/api/metadata/objects`（`moka` 命中）达 **98,675 req/s**，`/api/system/info` 达 **72,202 req/s**，`/api/sql/query`（50 行 SQLite 查询）达 **10,034 req/s**，MCP `/mcp` `tools/call db_query` 达 **7,694 req/s**（p50 = 1.64 ms）。

---

## 二、产品安装包体积对比（macOS arm64）

打包结构采用标准 macOS 应用包：`ZQL.app/Contents/{Info.plist, MacOS/zql-app, [MacOS/zql], Resources/zql.icns}`，对比 3 种 Release 构建配置：

- **default**：当前仓库默认 `cargo build --release`（`opt-level=3`，无 LTO，`codegen-units=16`，未 strip）
- **thin-strip**：`opt-level=3`、`lto="thin"`、`codegen-units=1`、`strip="symbols"`
- **size-z-abort**：`opt-level="z"`、`lto="thin"`、`codegen-units=1`、`strip="symbols"`、`panic="abort"`

### 2.1 可执行文件与资源体积

| 构建配置 | 冷编译耗时 | `zql-app` 二进制 | `zql` CLI 二进制 | `zql.icns` | 相对 default 缩减 (`zql-app`) |
| --- | --- | --- | --- | --- | --- |
| `default` | 1m 27s | **114.48 MiB** (120,042,064 B) | 8.63 MiB (9,046,496 B) | 1.16 MiB | 基线 |
| `thin-strip` | 2m 17s | **73.37 MiB** (76,935,344 B) | 5.17 MiB (5,425,936 B) | 1.16 MiB | **-35.9%** (-41.11 MiB) |
| `size-z-abort` | 1m 12s | **46.53 MiB** (48,789,152 B) | 3.64 MiB (3,811,968 B) | 1.16 MiB | **-59.4%** (-67.95 MiB) |

### 2.2 完整 macOS 安装包分发体积

| 构建配置 | 打包模式 | `ZQL.app` 解压后 | `DMG (UDZO / zlib)` | `DMG (ULMO / LZMA)` | `ZIP (ditto)` |
| --- | --- | --- | --- | --- | --- |
| `default` | 仅桌面端 | 115.64 MiB | 43.06 MiB | 26.89 MiB | 37.96 MiB |
| `default` | 桌面端 + CLI | 124.27 MiB | 46.63 MiB | 29.28 MiB | 41.33 MiB |
| `thin-strip` | 仅桌面端 | 74.53 MiB | 31.53 MiB | 22.04 MiB | 27.86 MiB |
| `thin-strip` | 桌面端 + CLI | 79.70 MiB | 34.46 MiB | 23.18 MiB | 30.28 MiB |
| `size-z-abort` | 仅桌面端 | **47.69 MiB** | **19.05 MiB** | **13.38 MiB** | **16.94 MiB** |
| `size-z-abort` | 桌面端 + CLI | **51.32 MiB** | **20.90 MiB** | **14.84 MiB** | **18.69 MiB** |

> 说明：`ULMO`（LZMA 压缩 DMG）自 macOS 10.15 起原生支持，契合 `LSMinimumSystemVersion >= 13.0`，相比传统 `UDZO` 可再省约 29%–37% 下载体积。

---

## 三、安装包体积构成深度拆解

### 3.1 `zql-app` Mach-O 段构成演进

| Mach-O 段 / 节 | `default` (MiB) | `thin-strip` (MiB) | `size-z-abort` (MiB) | 构成与变化说明 |
| --- | ---: | ---: | ---: | --- |
| `__TEXT,__text`（代码段） | 55.18 | 43.94 | **17.21** | `opt=z + thin LTO` 缩减 68.8% |
| `__TEXT,__const`（只读常量） | 18.19 | 16.99 | **16.58** | **硬底**：含 12.67 MiB `tree-sitter-sequel` 表 |
| `__TEXT,__eh_frame + __gcc_except_tab + __unwind_info` | 12.32 | 7.05 | **0.33** | `panic="abort"` 消除 97.3% 异常展开表 |
| `__DATA_CONST,__const`（重定位常量/虚表） | 3.70 | 3.02 | 3.07 | vtable 与静态结构体数组 |
| `__TEXT,__cstring` + `__DATA,__data` | 0.90 | 0.78 | 0.84 | 字符串字面量与静态可变数据 |
| `__LINKEDIT`（符号表 / 导出树 / 签名） | 24.14 | **1.53** | 8.45* | *见下方 `export_trie` 异常发现 |
| **总计（磁盘文件）** | **114.48** | **73.37** | **46.53** | — |

> **关键发现（`size-z-abort` 中 `__LINKEDIT` 膨胀 7 MiB 原因）**：通过 `otool -l` 检查 `LC_DYLD_INFO_ONLY` 发现，`thin-strip` 的 `export_size` 仅 **0.75 MiB**，而 `size-z-abort` 暴涨至 **7.78 MiB**（8,154,072 B），原因是 `opt-level="z"` 抑制内联导致大量小函数保留跨单元导出符号。在 macOS 发行构建中配合 `lto = "fat"` 或链接参数 `-Wl,-exported_symbol,_main` 裁剪非入口导出表，预计可再直接回收约 **7 MiB**（使 `zql-app` 降至 **~39 MiB**）。

### 3.2 按依赖与功能域拆解（基于 `default` 未裁剪符号表统计）

在 `__TEXT,__text + __TEXT,__const + __DATA_CONST,__const + __DATA,__data` 合计 77.30 MiB 核心内容中：

| 来源模块 / Top Crate | 占用体积 | 占核心段比例 | 说明 |
| --- | ---: | ---: | --- |
| `core` + `alloc` + `std`（泛型单态化） | 16.45 MiB | 21.3% | 未开 LTO 时跨 CGU 大量重复生成，开 LTO+`opt=z` 大幅下降 |
| `tree-sitter-sequel`（C 解析表） | **12.84 MiB** | **16.6%** | 仅 `_ts_parse_table` (9.75 MiB) + `_ts_small_parse_table` (2.13 MiB) 等静态数组即占 12.67 MiB |
| GPUI 图形与组件栈（`gpui` 4.19 + `gpui_base` 1.83 + `gpui_component` 1.33 + 字体/SVG/图片等） | ~10.50 MiB | 13.6% | 含 `gpui-kit-assets` 约 807 KiB Lucide SVG、`zune_jpeg` 768 KiB、`harfrust` 397 KiB、`read_fonts` 375 KiB、`exr` 260 KiB |
| **ZQL 自研 11 个桌面 Crate 合计** | **6.08 MiB** | **7.9%** | `zql-engine` 1.72 / `zql-ops` 0.87 / `zql-ui-mgmt` 0.69 / `zql-server` 0.63 / `zql-ui-table` 0.62 / `zql-store` 0.39 / `zql-ui-shell` 0.36 / `zql-ui-sql` 0.35 / `zql-core` 0.20 / `zql-dialects` 0.14 / `zql-app` 0.10 MiB |
| SQL 解析与异构数据库驱动 | 5.25 MiB | 6.8% | `sqlparser` 2.48 / `tiberius` 1.20 / `tokio-postgres` 0.74 / `mysql_async` 0.62 MiB |
| 网络、异步与 HTTP 栈 | 4.63 MiB | 6.0% | `tokio` 1.39 / `axum` 1.17 / `h2` 0.44 / `hyper` / `reqwest` / `icu_*` |
| 缓存与序列化 | 3.16 MiB | 4.1% | `moka` 1.20 / `serde_json` 0.84 / `serde_path_to_error` 0.49 MiB |
| TLS / SSH / 密码学 | 2.56 MiB | 3.3% | `aws-lc-sys` 0.71 MiB（冗余）/ `russh` 0.56 / `rustls` 0.45 / `ring` |
| 内嵌 SQLite (`libsqlite3-sys` + `rusqlite`) | 0.70 MiB | 0.9% | 零外部依赖的完整 SQLite 引擎，体积非常克制 |

### 3.3 发现的冗余依赖与优化机会

1. **双套 TLS 加密后端冗余（`ring` + `aws-lc-sys`）**：`cargo tree` 追踪显示，全仓已统一选择 `ring`，但 `tiberius v0.13.0` 默认开启了 `tokio-rustls` 的 `default` feature，间接激活了 `rustls/aws_lc_rs -> aws-lc-rs -> aws-lc-sys`。这不仅给 `zql-app` 增加了约 **~1.0 MiB** 冗余代码与重复 NIST P-256 预计算表，还通过 Cargo 工作区特性统一污染了 `zql-cli`（在 `zql` CLI 中占代码段 **9.1% / 454 KiB**）并额外拉入 CMake 编译开销。
2. **`tree-sitter-sequel` 占常量段 69.6%**：在 `size-z-abort` 构建下，`tree-sitter-sequel` 单独占去整个 `zql-app` 文件的 **27.2%**；若后续需要极致瘦身（如将 DMG 压至 <10 MiB），评估更轻量的 SQL Tree-sitter grammar 或词法高亮方案收益最大。
3. **打包图标资产**：`assets/icons/zql.icns` 为 **1.16 MiB**，在整体包体中占比健康（约 2.3%）。

---

## 四、全栈性能测试结果

性能基准源码位于 `crates/zql-server/examples/perf_bench.rs`（可通过 `cargo run --release -p zql-server --example perf_bench` 一键复现），并配合独立进程级启动/内存压测脚本在隔离 `ZQL_HOME` 中实测。

### 4.1 桌面端与 CLI 启动耗时及常驻内存（实测）

| 测试对象与配置 | CLI `--help` p50（热缓存） | 桌面端 `cli-endpoint.json` 就绪 | 桌面端 `/api/system/info` 200 OK | 稳定态 RSS（1.2s） | 退出清理检查 |
| --- | ---: | ---: | ---: | ---: | --- |
| `default` (114.5 MiB) | 5.55 ms | 292.2 ms | 298.3 ms | 105.8 MiB | 3/3 正常退出且清理 |
| `thin-strip` (73.4 MiB) | 6.23 ms | 244.3 ms (-16.4%) | 247.8 ms (-16.9%) | 104.6 MiB | 3/3 正常退出且清理 |
| `size-z-abort` (46.5 MiB) | 6.51 ms | **192.1 ms (-34.3%)** | **195.7 ms (-34.4%)** | **100.5 MiB** | 3/3 正常退出且清理 |

> 说明：首次冷执行新编译二进制时，macOS AMFI/代码签名页校验会带来约 250–285 ms 一次性系统开销；`zql-app` 启动耗时已包含 SQLite WAL 34 表初始化、主密钥加载、单实例锁、嵌入式 Axum HTTP/MCP 服务启动及 GPUI Metal 窗口初始化全过程。

### 4.2 核心计算、存储、引擎、运维与 HTTP/MCP 基准对比（`opt-level=3` vs `opt-level="z"`）

| 层次 | 基准测试项 | `default (opt=3)` 均值 / p95 | `default (opt=3)` 吞吐 | `size-z-abort (opt=z)` 均值 | `opt=z` 相对变化 |
| --- | --- | --- | --- | --- | --- |
| **Core/Dialects** | `SqlSplitter::split` (100 语句 PG) | 82.27 µs / 124.08 µs | 12,156 ops/s | 94.67 µs | +15% 耗时 |
| **Core/Dialects** | `SqlSplitter::split` (5,000 语句 PG) | 2.73 ms / 3.34 ms | 367 ops/s | 4.85 ms | +78% 耗时 |
| **Core/Dialects** | `SqlClassifier::classify` (复杂 CTE+JOIN) | 20.06 µs / 21.21 µs | 49,848 ops/s | 30.95 µs | +54% 耗时 |
| **Core/Dialects** | `SqlClassifier::classify` (无 WHERE DELETE) | 0.73 µs / 0.79 µs | 1,360,470 ops/s | 1.23 µs | +68% 耗时 |
| **Core/Dialects** | `SqlFormatter::format` (复杂 CTE+JOIN) | 8.72 µs / 9.75 µs | 114,659 ops/s | 20.85 µs | +139% 耗时 |
| **Core/Dialects** | `SqlParameters::bind` (3 命名参数) | 0.60 µs / 0.75 µs | 1,668,235 ops/s | 1.85 µs | +208% 耗时 |
| **Core/Dialects** | `SqlResultPushdown::wrap` (PG 分页) | 0.06 µs / 0.08 µs | 15.63M ops/s | 0.07 µs | +17% 耗时 |
| **Core/Dialects** | `ExecutionGuard::check_execution` | 0.01 µs / 0.04 µs | 67.33M ops/s | 0.02 µs | 基本持平 |
| **Core/Dialects** | `RowLocatorCodec` HMAC 编解码 | 1.93 µs / 2.04 µs | 518,500 ops/s | 4.33 µs | +124% 耗时 |
| **Core/Dialects** | `er_layout::build_er_model` (50 表 120 FK) | 138.17 µs / 144.08 µs | 7,238 ops/s | 188.12 µs | +36% 耗时 |
| **导出 (10k×8)** | CSV (BOM, 1.07 MiB) | 1.97 ms / 2.18 ms | 5.08M rows/s (542.5 MiB/s) | 5.12 ms | +160% 耗时 |
| **导出 (10k×8)** | JSON pretty (2.36 MiB) | 4.55 ms / 5.08 ms | 2.20M rows/s (519.7 MiB/s) | 10.51 ms | +131% 耗时 |
| **导出 (10k×8)** | SQL INSERT (2.26 MiB) | 1.64 ms / 1.70 ms | 6.08M rows/s (1376.7 MiB/s) | 3.06 ms | +87% 耗时 |
| **导出 (10k×8)** | XML (2.95 MiB) | 8.87 ms / 9.01 ms | 1.13M rows/s (332.5 MiB/s) | 13.72 ms | +55% 耗时 |
| **导出 (10k×8)** | Markdown (1.21 MiB) | 5.10 ms / 5.29 ms | 1.96M rows/s (237.9 MiB/s) | 8.14 ms | +60% 耗时 |
| **导出 (10k×8)** | XLSX OOXML zip (0.39 MiB) | 35.13 ms / 35.65 ms | 284.6k rows/s | 46.24 ms | +32% 耗时 |
| **本地存储/安全** | `Store::open` (WAL + 34 表迁移) | 2.09 ms / 3.04 ms | 478 ops/s | 2.25 ms | +8% 耗时 |
| **本地存储/安全** | `CryptoService` AES-256-GCM 加解密 | 2.92 µs / 3.08 µs | 342,653 ops/s | 4.02 µs | +38% 耗时 |
| **本地存储/安全** | `ConfigArchiveCrypto` PBKDF2 210k 加密/解密 | 46.21 / 48.29 ms | 21.6 ops/s | 109.26 / 109.32 ms | +136% 耗时 |
| **本地存储/安全** | `append_audit_log` (1,000 条哈希链写入) | 35.11 µs / 42.88 µs | 28,483 ops/s (总 35.1 ms) | 43.35 µs | +23% 耗时 |
| **本地存储/安全** | `verify_audit_chain` (1,000 条验链) | 781.09 µs / 806.12 µs | 1,280 ops/s | 1.66 ms | +113% 耗时 |
| **Engine (SQLite)** | 批量写入 50,000 行 (100×500) + 20 DDL | 353.82 ms | 141,317 rows/s | 506.78 ms | +43% 耗时 |
| **Engine (SQLite)** | `SqlService::execute` 主键点查 | 93.28 µs / 98.25 µs | 10,720 ops/s | 127.32 µs | +36% 耗时 |
| **Engine (SQLite)** | `SqlService::execute` 500 行查询 | 561.49 µs / 586.42 µs | 1,781 ops/s | 1.17 ms | +108% 耗时 |
| **Engine (SQLite)** | `SqlService::execute` 10,000 行上限查询 | 9.04 ms / 9.40 ms | 1.11M rows/s | 20.73 ms | +129% 耗时 |
| **Engine (SQLite)** | `Metadata::list_all_objects` 冷查 vs `moka` 命中 | 22.49 µs vs **0.47 µs** | **47.9× 缓存加速** (2.13M ops/s) | 76.39 µs vs 0.52 µs | 命中几乎无损 |
| **Engine (SQLite)** | `DataEdit::browse_table` Keyset 200 行分页 | 287.25 µs / 353.17 µs | 3,481 ops/s | 603.65 µs | +110% 耗时 |
| **Engine (SQLite)** | `DataEdit::commit_changes` 100 行乐观锁更新 | 1.48 ms | 67.6k rows/s | 3.09 ms | +109% 耗时 |
| **Ops / 迁移** | `SchemaSnapshot::capture` / `drift` (20 表) | 203.0 µs / 133.8 µs | 4,925 / 7,477 ops/s | 383.4 / 200.0 µs | +89% / +50% |
| **Ops / 迁移** | `.zqlpkg` v1 写 50,000 行 (4.82 MiB) | 11.85 ms | **4.22M rows/s** | 28.82 ms | +143% 耗时 |
| **Ops / 迁移** | `.zqlpkg` v1 SHA-256 校验 / 全量读回 50k 行 | 9.06 ms / 16.31 ms | **3.07M rows/s** | 19.86 ms / 44.89 ms | +119% / +175% |
| **HTTP / MCP** | `GET /api/system/info` (串行 / c=16) | 84.1 µs / 218.9 µs | 11,885 / **72,202 req/s** | 103.6 µs / 217.5 µs | c=16 持平 |
| **HTTP / MCP** | `POST /api/sql/query` 50 行 (串行 / c=16) | 228.9 µs / 1.54 ms | 4,368 / **10,034 req/s** | 542.7 µs / 2.89 ms | -47% QPS |
| **HTTP / MCP** | `GET /api/metadata/objects` (c=16) | 158.3 µs / p95=214 µs | **98,675 req/s** | 209.8 µs | -24% QPS |
| **HTTP / MCP** | `POST /mcp` `tools/list` (c=16) | 563.1 µs / p95=1.37 ms | **26,485 req/s** | 792.0 µs | -29% QPS |
| **HTTP / MCP** | `POST /mcp` `tools/call db_query` (c=16) | 1.95 ms / p95=4.59 ms | **7,694 req/s** | 3.32 ms | -39% QPS |

---

## 五、优化落地实现与最终复测对比

基于上述分析，已在本分支完成以下落地改动：

1. **根 [Cargo.toml](../../Cargo.toml) 落地分层 `[profile.release]`**：
   - 全局：`opt-level = "z"`、`lto = "thin"`、`codegen-units = 1`、`strip = "symbols"`、`panic = "abort"`（已确认工作区与 `gpui` 生产代码均不依赖 `catch_unwind`，仅测试代码使用）。
   - 核心热路径 crate 单独覆写 `opt-level = 3`：`zql-core`、`zql-dialects`、`zql-store`、`zql-engine`、`zql-ops`、`zql-server`、`sha2`、`pbkdf2`、`aes-gcm`、`flate2`、`miniz_oxide`、`rusqlite`、`libsqlite3-sys`、`serde_json`、`sqlparser`。
2. **新增 macOS 发行打包脚本 [scripts/package_macos.sh](../../scripts/package_macos.sh)**：
   - 从根 `Cargo.toml` 的 `[workspace.package].version` 自动同步版本；
   - 通过 `cargo rustc -- -C link-arg=-Wl,-exported_symbol,_main -C link-arg=-Wl,-dead_strip` 仅对最终可执行目标裁剪非入口导出表（不污染 proc-macro dylib），将 `zql-app` 的 `export_size` 由 **7.78 MiB 压降至 24 B**、`__LINKEDIT` 由 **24.14 MiB 压降至 0.38 MiB**；
   - 独立编译 `zql-cli`，彻底阻断工作区联合编译时 `tiberius -> tokio-rustls/aws_lc_rs` 的特性污染，使 `zql` CLI 从 8.63 MiB 降至 **2.76 MiB（-68.0%）**；
   - 自动组装 `ZQL.app`、执行 ad-hoc（或 `ZQL_CODESIGN_IDENTITY` 证书）签名、生成 `ULMO (LZMA)` DMG、可选 ZIP 与 `SHA256SUMS.txt`；并将 `/dist` 加入 [.gitignore](../../.gitignore)。
3. **关于 `tiberius -> aws-lc-sys` 的上游约束说明**：核查 `tiberius v0.13.0` 的 `Cargo.toml` 确认其对 `tokio-rustls` 未配置 `default-features = false`，故只要启用 MSSQL TLS（`rustls-webpki-roots`），`zql-app` 仍会随 `tiberius` 引入 `aws-lc-sys`；在不 fork 第三方驱动的前提下暂保留上游行为，而 `zql-cli` 通过独立编译已完全消除该冗余。

### 5.1 落地前后终版体积与启动对比（macOS arm64，含 CLI）

| 指标 | 优化前 `default` | 纯体积 `size-z-abort` | **落地终版（分层 Profile + `package_macos.sh`）** | 相对 `default` 变化 |
| --- | ---: | ---: | ---: | ---: |
| `zql-app` 二进制 | 114.48 MiB | 46.53 MiB | **44.35 MiB** (46,499,888 B) | **-61.3%** |
| `zql` CLI 二进制 | 8.63 MiB | 3.64 MiB | **2.76 MiB** (2,895,120 B) | **-68.0%** |
| `ZQL.app`（含 CLI + 图标 + 签名） | 124.27 MiB | 51.32 MiB | **48.27 MiB** (50,612,456 B) | **-61.2%** |
| `DMG (ULMO / LZMA)` | 29.28 MiB | 14.84 MiB | **14.46 MiB** (15,161,432 B) | **-50.6%** |
| `ZIP (ditto)` | 41.33 MiB | 18.69 MiB | **18.47 MiB** (19,368,078 B) | **-55.3%** |
| `zql-app` `export_size` / `__LINKEDIT` | 0.75 / 24.14 MiB | 7.78 / 8.45 MiB | **24 B / 0.38 MiB** | **-98.4% LINKEDIT** |
| 桌面端就绪 / HTTP 200 / RSS@1.2s | 292.2 / 298.3 ms / 105.8 MiB | 192.1 / 195.7 ms / 100.5 MiB | **195.1 / 201.1 ms / 101.0 MiB** | **-32.6% 启动耗时** |
| 签名与 CLI 自动发现联调 | — | — | `codesign --verify --deep --strict` 通过；内置 `zql status` 3/3 通过 | — |

### 5.2 落地终版核心吞吐对比（验证热路径零退化）

| 基准测试项 | 原始 `default (opt=3)` | 纯 `size-z-abort (opt=z)` | **落地终版（分层 Profile）** |
| --- | ---: | ---: | ---: |
| `SqlClassifier::classify` (复杂 CTE+JOIN) | 20.06 µs | 30.95 µs | **19.03 µs**（快 5.1%） |
| `SqlFormatter::format` (复杂 CTE+JOIN) | 8.72 µs | 20.85 µs | **8.17 µs**（快 6.3%） |
| `export_result` CSV / JSON / SQL / XLSX (10k×8) | 1.97 / 4.55 / 1.64 / 35.13 ms | 5.12 / 10.51 / 3.06 / 46.24 ms | **1.97 / 4.22 / 1.61 / 34.68 ms** |
| `ConfigArchiveCrypto` PBKDF2 210k 加密 | 46.21 ms | 109.26 ms | **47.86 ms**（恢复 97%） |
| `append_audit_log` / `verify_audit_chain` (1k) | 35.11 µs / 781.1 µs | 43.35 µs / 1.66 ms | **34.56 µs / 781.0 µs** |
| Engine SQLite 批量写入 50k 行 / 查询 10k 行 | 353.8 ms / 9.04 ms | 506.8 ms / 20.73 ms | **342.7 ms / 9.33 ms** |
| `Metadata::list_all_objects` (`moka` 命中) | 0.47 µs | 0.52 µs | **0.40 µs**（247 万 ops/s） |
| `.zqlpkg` v1 写 / 校验 / 读 50k 行 | 11.85 / 9.06 / 16.31 ms | 28.82 / 19.86 / 44.89 ms | **12.86 / 9.63 / 16.76 ms** |
| `GET /api/system/info` (c=16) | 72,202 req/s | 71,962 req/s | **81,013 req/s**（+12.2%） |
| `POST /api/sql/query` 50 行 (c=16) | 10,034 req/s | 5,318 req/s | **9,599 req/s**（+80.5% vs `opt=z`） |
| `POST /mcp` `tools/call db_query` (c=16) | 7,694 req/s | 4,723 req/s | **7,645 req/s**（+61.9% vs `opt=z`） |

---

## 六、测试覆盖边界说明

- **已覆盖**：macOS arm64 本地 Release 编译与打包、Mach-O 段/符号构成分析、`codesign` 校验、`ZQL.app` 打包产物冷启动/RSS/退出清理/内置 `zql` CLI 自动发现联调、全链路 CPU/存储/加密/审计/SQLite 驱动/运维/HTTP REST & MCP 压测。
- **未覆盖**：macOS x64 交叉打包、Windows / Linux 跨平台安装包体积；GPUI 图形界面在高帧率滚动 10,000 行网格或渲染复杂 ER 图时的 GPU 帧时间（FPS / frame time）；外部真库（PostgreSQL、MySQL/MariaDB、SQL Server、ClickHouse 及 SSH 隧道）网络往返与大结果集流式吞吐。
