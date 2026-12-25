#!/usr/bin/env sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

ZQL_HOME_DIR="${ZQL_HOME:-$HOME/.zql}"
PROFILE="release"
FEATURES=""
NO_DEFAULT_FEATURES=0
SKIP_JDBC=0
SKIP_NATIVE=0

usage() {
    cat <<'EOF'
用法：./agents/install_agents.sh [选项]

一键构建 ZQL 外置数据库驱动代理并安装至 <ZQL_HOME>/drivers/agents/ 与 <ZQL_HOME>/drivers/jdbc/。
Tier 2 原生代理已合并为单一二进制 `zql-native-agent`，并按启用特性创建兼容软链
`zql-agent-oracle` / `zql-agent-dm` / `zql-agent-h2`（通过 `argv[0]` 自动路由）。

选项：
  --zql-home <dir>       指定 ZQL_HOME 根目录（默认读取 $ZQL_HOME，否则 $HOME/.zql）
  --features <list>      传给 agents/native-agent 的 Cargo features（例如 oci、dpi、h2、full）
  --no-default-features  关闭 agents/native-agent 默认特性（例如仅编译 --features oci 时不拉取 tokio-postgres）
  --dist                 使用 dist 配置（fat LTO）构建最小体积原生代理
  --debug                使用 debug 配置构建原生代理（默认 release）
  --skip-jdbc            跳过构建与安装 zql-jdbc-agent.jar
  --skip-native          跳过构建与安装 Tier 2 原生二进制代理
  -h, --help             显示本帮助
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --zql-home)
            shift
            [ "$#" -gt 0 ] || { printf '错误：--zql-home 需要路径参数\n' >&2; exit 2; }
            ZQL_HOME_DIR="$1"
            ;;
        --features)
            shift
            [ "$#" -gt 0 ] || { printf '错误：--features 需要特性名称\n' >&2; exit 2; }
            FEATURES="$1"
            ;;
        --no-default-features)
            NO_DEFAULT_FEATURES=1
            ;;
        --dist)
            PROFILE="dist"
            ;;
        --debug)
            PROFILE="debug"
            ;;
        --skip-jdbc)
            SKIP_JDBC=1
            ;;
        --skip-native)
            SKIP_NATIVE=1
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            printf '未知参数：%s\n' "$1" >&2
            usage >&2
            exit 2
            ;;
    esac
    shift
done

AGENTS_DIR="$ZQL_HOME_DIR/drivers/agents"
JDBC_DIR="$ZQL_HOME_DIR/drivers/jdbc"
mkdir -p "$AGENTS_DIR" "$JDBC_DIR"

if [ "$SKIP_JDBC" -eq 0 ]; then
    if command -v javac >/dev/null 2>&1 && command -v jar >/dev/null 2>&1; then
        printf '[1/2] 构建 Tier 3 通用 JDBC 代理（Java 17 目标）...\n'
        sh "$SCRIPT_DIR/jdbc-agent/build.sh"
        cp "$SCRIPT_DIR/jdbc-agent/target/zql-jdbc-agent.jar" "$AGENTS_DIR/zql-jdbc-agent.jar"
        printf '  已安装：%s\n' "$AGENTS_DIR/zql-jdbc-agent.jar"
    else
        printf '[1/2] 跳过 zql-jdbc-agent：未检测到 javac/jar（需要 JDK 17+）\n' >&2
    fi
fi

if [ "$SKIP_NATIVE" -eq 0 ]; then
    if command -v cargo >/dev/null 2>&1; then
        printf '[2/2] 构建 Tier 2 单一原生代理 zql-native-agent（profile=%s%s%s）...\n' \
            "$PROFILE" \
            "$([ "$NO_DEFAULT_FEATURES" -eq 1 ] && printf ', no-default-features' || true)" \
            "${FEATURES:+, features=$FEATURES}"
        NATIVE_MANIFEST="$SCRIPT_DIR/native-agent/Cargo.toml"
        set -- cargo build --manifest-path "$NATIVE_MANIFEST" --bin zql-native-agent
        case "$PROFILE" in
            release) set -- "$@" --release ;;
            dist) set -- "$@" --profile dist ;;
            debug) ;;
        esac
        if [ "$NO_DEFAULT_FEATURES" -eq 1 ]; then
            set -- "$@" --no-default-features
        fi
        if [ -n "$FEATURES" ]; then
            set -- "$@" --features "$FEATURES"
        fi
        "$@"

        BIN_SRC_DIR="$SCRIPT_DIR/native-agent/target/$PROFILE"
        EXT=""
        if [ -f "$BIN_SRC_DIR/zql-native-agent" ]; then
            SRC_BIN="$BIN_SRC_DIR/zql-native-agent"
        elif [ -f "$BIN_SRC_DIR/zql-native-agent.exe" ]; then
            SRC_BIN="$BIN_SRC_DIR/zql-native-agent.exe"
            EXT=".exe"
        else
            printf '错误：未找到构建产物 %s/zql-native-agent\n' "$BIN_SRC_DIR" >&2
            exit 1
        fi

        BASE_NAME="zql-native-agent$EXT"
        cp "$SRC_BIN" "$AGENTS_DIR/$BASE_NAME"
        chmod +x "$AGENTS_DIR/$BASE_NAME"
        printf '  已安装主二进制：%s\n' "$AGENTS_DIR/$BASE_NAME"

        # 不将仅提供诊断的程序安装到自动路由目录，以免遮蔽可用的 JDBC 驱动。
        enabled=$(printf '%s' "$FEATURES" | tr ' ' ',')
        for bin in zql-agent-oracle zql-agent-dm zql-agent-h2; do
            case "$bin" in
                zql-agent-oracle)
                    required=oci
                    is_enabled=0
                    case ",$enabled," in
                        *,full,*|*,oci,*) is_enabled=1 ;;
                    esac
                    ;;
                zql-agent-dm)
                    required=dpi
                    is_enabled=0
                    case ",$enabled," in
                        *,full,*|*,dpi,*) is_enabled=1 ;;
                    esac
                    ;;
                zql-agent-h2)
                    required=h2
                    is_enabled=0
                    if [ "$NO_DEFAULT_FEATURES" -eq 0 ]; then
                        is_enabled=1
                    else
                        case ",$enabled," in
                            *,full,*|*,h2,*) is_enabled=1 ;;
                        esac
                    fi
                    ;;
            esac

            if [ "$is_enabled" -eq 0 ]; then
                printf '  跳过仅诊断模式的 %s，启用 %s 特性后可安装。\n' "$bin" "$required"
                continue
            fi

            TARGET_PATH="$AGENTS_DIR/$bin$EXT"
            if [ -z "$EXT" ]; then
                rm -f "$TARGET_PATH"
                if ln -s "$BASE_NAME" "$TARGET_PATH" 2>/dev/null; then
                    printf '  已安装兼容软链：%s -> %s\n' "$TARGET_PATH" "$BASE_NAME"
                else
                    cp "$AGENTS_DIR/$BASE_NAME" "$TARGET_PATH"
                    chmod +x "$TARGET_PATH"
                    printf '  已安装（回退拷贝）：%s\n' "$TARGET_PATH"
                fi
            else
                cp "$AGENTS_DIR/$BASE_NAME" "$TARGET_PATH"
                printf '  已安装：%s\n' "$TARGET_PATH"
            fi
        done
    else
        printf '[2/2] 跳过原生代理构建：未检测到 cargo\n' >&2
    fi
fi

printf '\n安装完成！目录摘要：\n'
printf '  代理目录：%s\n' "$AGENTS_DIR"
printf '  JDBC 驱动目录：%s\n' "$JDBC_DIR"
printf '  按需将厂商 JDBC JAR 放入 %s：\n' "$JDBC_DIR"
printf '    - Oracle: ojdbc11.jar / ojdbc8.jar（ZHS16GBK 等非 UTF-8 字符集需搭配 orai18n.jar）\n'
printf '    - OceanBase-Oracle: oceanbase-client-*.jar 或 ojdbc11.jar\n'
printf '    - 达梦 DM8: DmJdbcDriver18.jar\n'
printf '    - 嵌入式 H2: h2-*.jar\n'
printf '    - 老旧 SQL Server 降级: mssql-jdbc-*.jar / jtds-1.3.1.jar\n'
