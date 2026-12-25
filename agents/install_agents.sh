#!/usr/bin/env sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

resolve_default_zql_home() {
    trimmed_env=$(printf '%s' "${ZQL_HOME:-}" | sed 's/^[[:space:]]*//;s/[[:space:]]*$//')
    if [ -n "$trimmed_env" ]; then
        printf '%s' "$trimmed_env"
        return
    fi
    case "$(uname -s)" in
        Darwin)
            printf '%s/Library/Application Support/ZQL' "$HOME"
            ;;
        MINGW*|MSYS*|CYGWIN*)
            printf '%s/ZQL' "${LOCALAPPDATA:-${USERPROFILE:-$HOME}}"
            ;;
        *)
            if [ -n "${XDG_DATA_HOME:-}" ]; then
                printf '%s/zql' "$XDG_DATA_HOME"
            else
                printf '%s/.local/share/zql' "$HOME"
            fi
            ;;
    esac
}

ZQL_HOME_DIR=$(resolve_default_zql_home)
PROFILE="release"
FEATURES=""
SKIP_JDBC=0
SKIP_NATIVE=0
CURRENT_TMP=""

cleanup_tmp() {
    if [ -n "$CURRENT_TMP" ] && [ -e "$CURRENT_TMP" ]; then
        rm -f "$CURRENT_TMP"
    fi
}
trap cleanup_tmp EXIT INT TERM

atomic_install() {
    src="$1"
    dst="$2"
    mode="${3:-}"
    dst_dir=$(dirname -- "$dst")
    dst_base=$(basename -- "$dst")
    tmp="$dst_dir/.${dst_base}.tmp.$$"
    CURRENT_TMP="$tmp"
    rm -f "$tmp"
    cp "$src" "$tmp"
    if [ -n "$mode" ]; then
        chmod "$mode" "$tmp"
    fi
    mv -f "$tmp" "$dst"
    CURRENT_TMP=""
}

usage() {
    cat <<'EOF'
用法：./agents/install_agents.sh [选项]

一键构建 ZQL 外置数据库驱动代理并安装至 <ZQL_HOME>/drivers/agents/ 与 <ZQL_HOME>/drivers/jdbc/。

选项：
  --zql-home <dir>   指定 ZQL_HOME 根目录（默认读取 $ZQL_HOME，否则按平台自动对齐：
                     macOS: ~/Library/Application Support/ZQL
                     Linux: ${XDG_DATA_HOME:-~/.local/share}/zql
                     Windows: %LOCALAPPDATA%\ZQL）
  --features <list>  传给 agents/native-agent 的 Cargo features（例如 oci、dpi、full）
  --debug            使用 debug 配置构建原生代理（默认 release）
  --skip-jdbc        跳过构建与安装 zql-jdbc-agent.jar
  --skip-native      跳过构建与安装 Tier 2 原生二进制代理
  -h, --help         显示本帮助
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
        atomic_install "$SCRIPT_DIR/jdbc-agent/target/zql-jdbc-agent.jar" "$AGENTS_DIR/zql-jdbc-agent.jar"
        printf '  已安装：%s\n' "$AGENTS_DIR/zql-jdbc-agent.jar"
    else
        printf '[1/2] 跳过 zql-jdbc-agent：未检测到 javac/jar（需要 JDK 17+）\n' >&2
    fi
fi

if [ "$SKIP_NATIVE" -eq 0 ]; then
    if command -v cargo >/dev/null 2>&1; then
        printf '[2/2] 构建 Tier 2 独立原生代理（profile=%s%s）...\n' \
            "$PROFILE" "${FEATURES:+, features=$FEATURES}"
        NATIVE_MANIFEST="$SCRIPT_DIR/native-agent/Cargo.toml"
        set -- cargo build --manifest-path "$NATIVE_MANIFEST" --locked --bins
        if [ "$PROFILE" = "release" ]; then
            set -- "$@" --release
        fi
        if [ -n "$FEATURES" ]; then
            set -- "$@" --features "$FEATURES"
        fi
        "$@"

        NATIVE_TARGET_DIR="${CARGO_TARGET_DIR:-$SCRIPT_DIR/native-agent/target}"
        BIN_SRC_DIR="$NATIVE_TARGET_DIR/$PROFILE"
        # 不将仅提供诊断的程序安装到自动路由目录，以免遮蔽可用的 JDBC 驱动。
        enabled=$(printf '%s' "$FEATURES" | tr ' ' ',')
        for bin in zql-agent-oracle zql-agent-dm zql-agent-h2; do
            case "$bin" in
                zql-agent-oracle) required=oci ;;
                zql-agent-dm) required=dpi ;;
                *) required="" ;;
            esac
            if [ -n "$required" ]; then
                case ",$enabled," in
                    *,full,*|*,"$required",*) ;;
                    *) printf '  跳过仅诊断模式的 %s，启用 %s 特性后可安装。\n' "$bin" "$required"; continue ;;
                esac
            fi
            if [ -f "$BIN_SRC_DIR/$bin" ]; then
                atomic_install "$BIN_SRC_DIR/$bin" "$AGENTS_DIR/$bin" "0755"
                printf '  已安装：%s\n' "$AGENTS_DIR/$bin"
            elif [ -f "$BIN_SRC_DIR/$bin.exe" ]; then
                atomic_install "$BIN_SRC_DIR/$bin.exe" "$AGENTS_DIR/$bin.exe"
                printf '  已安装：%s\n' "$AGENTS_DIR/$bin.exe"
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
