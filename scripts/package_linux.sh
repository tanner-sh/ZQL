#!/usr/bin/env bash
# ZQL Linux 应用打包脚本（生成 tar.gz 便携包及 SHA256SUMS.txt）
# 用法：
#   ./scripts/package_linux.sh [选项]
# 选项：
#   --target <triple>       指定 Rust 目标三元组（默认当前宿主机架构）
#   --profile <name>        指定 Cargo 构建配置（默认读取 ZQL_RELEASE_PROFILE，缺省 dist）
#   --out-dir <dir>         输出目录（默认 dist/linux）
#   --without-cli           仅打包桌面端 zql-app，不附带 zql CLI
#   --skip-build            复用已有 target/<profile> 二进制，跳过 cargo build
# 环境变量：
#   ZQL_RELEASE_PROFILE     Cargo 发行配置名（默认 dist，可覆盖为 release 等）
#   ZQL_JDBC_AGENT_JAR      已构建的通用 JDBC Agent，默认由 agents/jdbc-agent/build.sh 预先生成

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

if [[ "$(uname -s)" != "Linux" ]]; then
  echo "错误：scripts/package_linux.sh 仅支持在 Linux 上运行。" >&2
  exit 1
fi

RUST_TARGET=""
ZQL_RELEASE_PROFILE="${ZQL_RELEASE_PROFILE:-dist}"
OUT_DIR="dist/linux"
INCLUDE_CLI=1
SKIP_BUILD=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      [[ $# -ge 2 ]] || { echo "错误：--target 需要目标三元组参数" >&2; exit 2; }
      RUST_TARGET="$2"
      shift 2
      ;;
    --profile)
      [[ $# -ge 2 ]] || { echo "错误：--profile 需要配置名参数" >&2; exit 2; }
      ZQL_RELEASE_PROFILE="$2"
      shift 2
      ;;
    --out-dir)
      [[ $# -ge 2 ]] || { echo "错误：--out-dir 需要输出目录参数" >&2; exit 2; }
      OUT_DIR="$2"
      shift 2
      ;;
    --without-cli)
      INCLUDE_CLI=0
      shift
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    -h|--help)
      sed -n '2,/^$/p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "未知参数：$1" >&2
      exit 1
      ;;
  esac
done

# 从根 Cargo.toml 的 [workspace.package] 唯一事实源读取版本号
VERSION="$(awk '
  /^\[workspace\.package\]/ { in_ws = 1; next }
  /^\[/ { in_ws = 0 }
  in_ws && /^version[[:space:]]*=/ {
    gsub(/.*=[[:space:]]*"/, "")
    gsub(/".*/, "")
    print
    exit
  }
' Cargo.toml)"

if [[ -z "$VERSION" ]]; then
  echo "错误：无法从 Cargo.toml 解析 [workspace.package].version" >&2
  exit 1
fi

if [[ "$ZQL_RELEASE_PROFILE" == "dev" ]]; then
  PROFILE_OUT_DIR="debug"
else
  PROFILE_OUT_DIR="$ZQL_RELEASE_PROFILE"
fi

CARGO_TARGET_BASE="${CARGO_TARGET_DIR:-target}"
if [[ -n "$RUST_TARGET" ]]; then
  BIN_DIR="${CARGO_TARGET_BASE}/${RUST_TARGET}/${PROFILE_OUT_DIR}"
  case "$RUST_TARGET" in
    aarch64-*) ARCH_LABEL="arm64" ;;
    x86_64-*)  ARCH_LABEL="x64" ;;
    *)         ARCH_LABEL="$RUST_TARGET" ;;
  esac
  TARGET_ARGS=(--target "$RUST_TARGET")
else
  BIN_DIR="${CARGO_TARGET_BASE}/${PROFILE_OUT_DIR}"
  case "$(uname -m)" in
    aarch64|arm64) ARCH_LABEL="arm64" ;;
    x86_64|amd64)  ARCH_LABEL="x64" ;;
    *)             ARCH_LABEL="$(uname -m)" ;;
  esac
  TARGET_ARGS=()
fi

JDBC_AGENT_JAR="${ZQL_JDBC_AGENT_JAR:-agents/jdbc-agent/target/zql-jdbc-agent.jar}"
if [[ ! -f "$JDBC_AGENT_JAR" ]]; then
  if [[ -z "${ZQL_JDBC_AGENT_JAR:-}" ]] && command -v javac >/dev/null 2>&1 && command -v jar >/dev/null 2>&1; then
    echo "==> 未发现通用 JDBC Agent，使用本机 JDK 17+ 自动构建..."
    sh agents/jdbc-agent/build.sh
  fi
fi
if [[ ! -f "$JDBC_AGENT_JAR" ]]; then
  echo "错误：缺少通用 JDBC Agent。请提供预构建产物或在发行构建环境安装 JDK 17+。" >&2
  exit 1
fi
if ! unzip -tq "$JDBC_AGENT_JAR" >/dev/null ||
   ! unzip -p "$JDBC_AGENT_JAR" dev/zql/agent/Main.class >/dev/null ||
   ! unzip -p "$JDBC_AGENT_JAR" META-INF/MANIFEST.MF | grep -Eq '^Main-Class: dev\.zql\.agent\.Main[[:space:]]*$'; then
  echo "错误：通用 JDBC Agent 的 JAR 无效或缺少入口类，请重新构建。" >&2
  exit 1
fi

echo "==> ZQL Linux 打包开始：版本 ${VERSION}，架构 ${ARCH_LABEL}，构建配置 ${ZQL_RELEASE_PROFILE}"

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  CARGO_HOME_DIR="${CARGO_HOME:-${HOME}/.cargo}"
  REMAP_FLAGS=()
  [[ -n "${HOME:-}" ]] && REMAP_FLAGS+=("--remap-path-prefix=${HOME}=~")
  [[ -n "${CARGO_HOME_DIR}" ]] && REMAP_FLAGS+=("--remap-path-prefix=${CARGO_HOME_DIR}=/cargo")
  [[ -n "${CARGO_HOME_DIR}" ]] && REMAP_FLAGS+=("--remap-path-prefix=${CARGO_HOME_DIR}/registry/src=/cargo/src")
  REMAP_FLAGS+=("--remap-path-prefix=${ROOT_DIR}=.")

  ENCODED_SEP=$'\x1f'
  ENCODED_FLAGS=""
  if [[ -n "${CARGO_ENCODED_RUSTFLAGS:-}" ]]; then
    ENCODED_FLAGS="${CARGO_ENCODED_RUSTFLAGS}"
  elif [[ -n "${RUSTFLAGS:-}" ]]; then
    # shellcheck disable=SC2206
    EXISTING_FLAGS=(${RUSTFLAGS})
    for flag in "${EXISTING_FLAGS[@]}"; do
      ENCODED_FLAGS="${ENCODED_FLAGS:+${ENCODED_FLAGS}${ENCODED_SEP}}${flag}"
    done
  fi
  for flag in "${REMAP_FLAGS[@]}"; do
    ENCODED_FLAGS="${ENCODED_FLAGS:+${ENCODED_FLAGS}${ENCODED_SEP}}${flag}"
  done

  echo "==> 编译 zql-app（profile=${ZQL_RELEASE_PROFILE}，--locked）..."
  CARGO_ENCODED_RUSTFLAGS="${ENCODED_FLAGS}" \
    cargo rustc --locked --profile "${ZQL_RELEASE_PROFILE}" -p zql-app --bin zql-app ${TARGET_ARGS[@]+"${TARGET_ARGS[@]}"}

  if [[ "$INCLUDE_CLI" -eq 1 ]]; then
    echo "==> 独立编译 zql CLI（profile=${ZQL_RELEASE_PROFILE}，--locked）..."
    CARGO_ENCODED_RUSTFLAGS="${ENCODED_FLAGS}" \
      cargo rustc --locked --profile "${ZQL_RELEASE_PROFILE}" -p zql-cli --bin zql ${TARGET_ARGS[@]+"${TARGET_ARGS[@]}"}
  fi
fi

APP_BIN="${BIN_DIR}/zql-app"
CLI_BIN="${BIN_DIR}/zql"

if [[ ! -f "$APP_BIN" ]]; then
  echo "错误：未找到桌面二进制 ${APP_BIN}" >&2
  exit 1
fi
if [[ "$INCLUDE_CLI" -eq 1 && ! -f "$CLI_BIN" ]]; then
  echo "错误：未找到 CLI 二进制 ${CLI_BIN}" >&2
  exit 1
fi

mkdir -p "$OUT_DIR"
OUT_ABS="$(cd "$OUT_DIR" && pwd)"

STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/zql-linux-pkg.XXXXXX")"
trap 'rm -rf "$STAGE_DIR"' EXIT

ARTIFACT_BASE="ZQL-${VERSION}-linux-${ARCH_LABEL}"
BUNDLE_DIR="${STAGE_DIR}/${ARTIFACT_BASE}"

mkdir -p \
  "${BUNDLE_DIR}/bin" \
  "${BUNDLE_DIR}/agents" \
  "${BUNDLE_DIR}/share/applications" \
  "${BUNDLE_DIR}/share/icons/hicolor/256x256/apps" \
  "${BUNDLE_DIR}/share/icons/hicolor/scalable/apps"

cp "$APP_BIN" "${BUNDLE_DIR}/bin/zql-app"
chmod +x "${BUNDLE_DIR}/bin/zql-app"

if [[ "$INCLUDE_CLI" -eq 1 ]]; then
  cp "$CLI_BIN" "${BUNDLE_DIR}/bin/zql"
  chmod +x "${BUNDLE_DIR}/bin/zql"
fi

cp "$JDBC_AGENT_JAR" "${BUNDLE_DIR}/agents/zql-jdbc-agent.jar"
cp "assets/icons/zql-256.png" "${BUNDLE_DIR}/share/icons/hicolor/256x256/apps/zql.png"
cp "assets/icons/zql.svg" "${BUNDLE_DIR}/share/icons/hicolor/scalable/apps/zql.svg"
cp "LICENSE" "${BUNDLE_DIR}/LICENSE"

cat > "${BUNDLE_DIR}/share/applications/zql.desktop" <<'EOF'
[Desktop Entry]
Type=Application
Name=ZQL
GenericName=Database Workbench
Comment=Native multi-database workbench built with Rust and GPUI
Exec=zql-app
Icon=zql
Terminal=false
Categories=Development;Database;
StartupWMClass=zql-app
EOF

cat > "${BUNDLE_DIR}/install.sh" <<'EOF'
#!/usr/bin/env sh
# 将 ZQL 安装至当前用户目录（~/.local）
set -eu

SRC_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PREFIX="${PREFIX:-$HOME/.local}"
APP_DIR="${PREFIX}/share/zql-app"

mkdir -p "${APP_DIR}/bin" "${APP_DIR}/agents" \
  "${PREFIX}/bin" \
  "${PREFIX}/share/applications" \
  "${PREFIX}/share/icons/hicolor/256x256/apps" \
  "${PREFIX}/share/icons/hicolor/scalable/apps"

cp -f "${SRC_DIR}/bin/zql-app" "${APP_DIR}/bin/zql-app"
chmod +x "${APP_DIR}/bin/zql-app"
ln -sf "${APP_DIR}/bin/zql-app" "${PREFIX}/bin/zql-app"

if [ -f "${SRC_DIR}/bin/zql" ]; then
  cp -f "${SRC_DIR}/bin/zql" "${APP_DIR}/bin/zql"
  chmod +x "${APP_DIR}/bin/zql"
  ln -sf "${APP_DIR}/bin/zql" "${PREFIX}/bin/zql"
fi

cp -f "${SRC_DIR}/agents/zql-jdbc-agent.jar" "${APP_DIR}/agents/zql-jdbc-agent.jar"
cp -f "${SRC_DIR}/share/icons/hicolor/256x256/apps/zql.png" "${PREFIX}/share/icons/hicolor/256x256/apps/zql.png"
cp -f "${SRC_DIR}/share/icons/hicolor/scalable/apps/zql.svg" "${PREFIX}/share/icons/hicolor/scalable/apps/zql.svg"
sed "s|^Exec=zql-app$|Exec=${APP_DIR}/bin/zql-app|" \
  "${SRC_DIR}/share/applications/zql.desktop" > "${PREFIX}/share/applications/zql.desktop"

printf 'ZQL 已安装至 %s（可执行文件链接于 %s/bin）\n' "${APP_DIR}" "${PREFIX}"
EOF
chmod +x "${BUNDLE_DIR}/install.sh"

TAR_NAME="${ARTIFACT_BASE}.tar.gz"
TAR_PATH="${OUT_ABS}/${TAR_NAME}"
rm -f "$TAR_PATH"

echo "==> 生成 tar.gz 归档：${TAR_NAME}..."
tar -C "$STAGE_DIR" -czf "$TAR_PATH" "$ARTIFACT_BASE"

(
  cd "$OUT_ABS"
  sha256sum "$TAR_NAME" > SHA256SUMS.txt
)

echo ""
echo "==> 打包完成，产物清单："
ls -lh "$APP_BIN"
if [[ "$INCLUDE_CLI" -eq 1 ]]; then
  ls -lh "$CLI_BIN"
fi
ls -lh "$TAR_PATH"
echo "SHA-256 校验文件：${OUT_DIR}/SHA256SUMS.txt"
cat "${OUT_ABS}/SHA256SUMS.txt"
