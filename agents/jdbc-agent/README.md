# ZQL 通用 JDBC 驱动代理（`zql-jdbc-agent`）

本模块为 ZQL 分层驱动架构中的 **Tier 3 通用可选 JDBC 代理进程**，与 ZQL 主程序（纯 Rust 构建）完全解耦。主进程通过 `stdin`/`stdout` 上的换行分隔 **JSON-RPC 2.0** 协议与其通信。

## 核心特点

- **Java 17+ 零第三方运行时依赖**：编译目标与 ZQL 运行时提示一致（Java 17，字节码 major version 61），采用守护线程池（`Executors.newCachedThreadPool` + daemon `ThreadFactory`）并发处理请求，打包产物 `target/zql-jdbc-agent.jar` 体积仅数十 KB。
- **不污染主程序构建**：未纳入根目录 `Cargo.toml`，Rust 主程序依旧保持 100% 纯 Rust 零 JVM 构建依赖。
- **动态加载厂商驱动 JAR**：运行时自动扫描 `<ZQL_HOME>/drivers/jdbc/*.jar`（及 `--extra-jars`），支持 Oracle（`ojdbc11.jar` + `orai18n.jar`）、OceanBase-Oracle（`oceanbase-client-*.jar`）、达梦 DM8（`DmJdbcDriver18.jar`）、嵌入式 H2（`h2-*.jar`）以及 SQL Server 旧版兼容降级（`mssql-jdbc` / `jtds`），并自动开启 `remarksReporting=true` / `remarks=true`。
- **完整协议能力**：
  - 多结果集读取（`session.query` / `session.multi_query` 循环 `getMoreResults()`，最多返回 20 个额外结果集与完整 `SQLWarning`）；
  - 例程参数化调用（`session.invoke_routine` 基于 `CallableStatement`，支持 `IN`/`OUT`/`INOUT`/`RETURN`、`SYS_REFCURSOR` 游标结果集、多结果集、`SQLWarning` 及 Oracle/DM `DBMS_OUTPUT` 采集且采集失败不中断成功调用）；
  - 例程参数元数据自省（`session.inspect_routine_parameters` 基于 `getProcedureColumns`/`getFunctionColumns`，支持 `specificName` 重载过滤）；
  - 完整结构元数据（`inspect_columns`、`inspect_indexes`、`inspect_foreign_keys`、`inspect_ddl`，含 `sourceTable`/`sourceColumn`/`remarks` 与 Oracle/DM 注释字典回退）。
- **防污染 stdout 与真取消**：启动时将 `System.out` 重定向至 `System.err`，`session.cancel` 直接触发 `Statement.cancel()`。

## 构建与测试

使用零网络秒级脚本（仅依赖 JDK 17+）：

```sh
./agents/jdbc-agent/build.sh
```

或使用 Maven 运行单元测试与打包：

```sh
cd agents/jdbc-agent
mvn test
mvn -q -DskipTests package
```

构建完成后，产物位于 `agents/jdbc-agent/target/zql-jdbc-agent.jar`。可使用根目录的一键脚本安装至 `<ZQL_HOME>/drivers/agents/`：

```sh
./agents/install_agents.sh
```
