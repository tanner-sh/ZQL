# ZQL 本地补丁说明：`tiberius 0.13.0` 统一至 `rustls` + `ring`

## 变更动机

上游 `tiberius 0.13.0` 在启用 `rustls` 特性时依赖默认特性的 `tokio-rustls`，从而默认启用 `aws_lc_rs` 并在 `resolve_crypto_provider` 中硬编码回退至 `aws_lc_rs::default_provider()`。这会导致 ZQL 同时静态链接 `ring` 与 `aws-lc-sys` 两套加密后端，额外增加约 1.2–1.8 MiB 体积并违背项目统一 `rustls` + `ring` 的纯 Rust 基线。

## 最小改动清单

仅保留最小必要编译集（`Cargo.toml`、`LICENSE-APACHE.txt`、`LICENSE-MIT.txt`、`README.md`、`ZQL_PATCH.md`、`src/**`），剔除上游非编译所需的测试/示例/Docker/CI 附件（含 `docker/certs/*.key` 假密钥夹具以避免安全扫描误报）。核心改动仅涉及 2 个上游文件（相对于仓库根目录）：

1. `patches/tiberius/Cargo.toml`：
   - `[dependencies.tokio-rustls]` 增加 `default-features = false` 并显式启用 `features = ["logging", "ring", "tls12"]`；
   - 同步移除指向已裁剪 `examples/` 与 `tests/` 目录的 `[[example]]` / `[[test]]` 声明。
2. `patches/tiberius/src/client/tls_stream/rustls_tls_stream.rs`：
   - 将 `tokio_rustls::rustls::crypto::aws_lc_rs` 替换为 `ring`；
   - `resolve_crypto_provider` 在未安装进程级默认 `CryptoProvider` 时回退至 `ring::default_provider()`（仍优先尊重已安装的 `CryptoProvider::get_default()`）；
   - 同步更新对应单元测试。

## 上游移除条件

待上游 `tiberius` 提供独立 `rustls-ring` 特性且不强制依赖 `aws_lc_rs` 后，可移除 `Cargo.toml` 中的 `[patch.crates-io]` 项与本目录。
