# ZQL 通用 JDBC 驱动代理（`zql-jdbc-agent`）

本模块为 ZQL 分层驱动架构中的 **Tier 3 通用可选 JDBC 代理进程**，与 ZQL 主程序（纯 Rust 构建）完全解耦。主进程通过 `stdin`/`stdout` 上的换行分隔 **JSON-RPC 2.0** 协议与其通信。

## 核心特点

- **零第三方运行时依赖**：仅使用 Java 21 标准库与虚拟线程，打包产物 `target/zql-jdbc-agent.jar` 体积仅数十 KB。
- **不污染主程序构建**：未纳入根目录 `Cargo.toml`，Rust 主程序依旧保持 100% 纯 Rust 零 JVM 构建依赖。
- **动态加载厂商驱动 JAR**：运行时自动扫描 `<ZQL_HOME>/drivers/jdbc/*.jar`（及 `--extra-jars`），支持 Oracle（`ojdbc11.jar`）、OceanBase-Oracle（`oceanbase-client-*.jar`）、达梦 DM8（`DmJdbcDriver18.jar`）、嵌入式 H2（`h2-*.jar`）以及 SQL Server 旧版兼容降级（`mssql-jdbc` / `jtds`）。
- **防污染 stdout**：启动时将 `System.out` 重定向至 `System.err`，避免厂商驱动打印日志破坏 JSON-RPC 帧协议。
- **并发与真取消**：基于 Java 21 虚拟线程并发处理请求，`session.cancel` 直接触发 `Statement.cancel()`。

## 构建方式

推荐使用零网络秒级脚本（仅依赖 JDK 21）：

```sh
./agents/jdbc-agent/build.sh
```

或使用 Maven 构建：

```sh
cd agents/jdbc-agent
mvn -q -DskipTests package
```

构建完成后，产物位于 `agents/jdbc-agent/target/zql-jdbc-agent.jar`。ZQL 在开发模式下会自动识别该产物，生产部署时可将其放入 `<ZQL_HOME>/drivers/agents/zql-jdbc-agent.jar`（或通过环境变量 `ZQL_JDBC_AGENT_JAR` 指定）。
