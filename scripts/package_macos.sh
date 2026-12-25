#!/usr/bin/env bash
# ZQL macOS 应用打包脚本（生成 ZQL.app、DMG、可选 ZIP 及 SHA256SUMS.txt）
# 用法：
#   ./scripts/package_macos.sh [选项]
# 选项：
#   --target <triple>       指定 Rust 目标三元组（默认当前宿主机架构）
#   --profile <name>        指定 Cargo 构建配置（默认读取 ZQL_RELEASE_PROFILE，缺省 dist）
#   --out-dir <dir>         输出目录（默认 dist/macos）
#   --dmg-format <fmt>      DMG 压缩格式：ULMO（默认，LZMA，macOS 10.15+）或 UDZO（zlib）
#   --without-cli           仅打包桌面端 zql-app，不附带 zql CLI
#   --zip                   同时生成 ditto ZIP 归档
#   --skip-build            复用已有 target/<profile> 二进制，跳过 cargo build
#   --no-export-trim        禁用 macOS 链接期符号导出表裁剪（排障用）
# 环境变量：
#   ZQL_RELEASE_PROFILE     Cargo 发行配置名（默认 dist，可覆盖为 release 等）
#   ZQL_JDBC_AGENT_JAR      已构建的通用 JDBC Agent，默认由 agents/jdbc-agent/build.sh 预先生成
#   ZQL_CODESIGN_IDENTITY   代码签名证书名；未设置时执行 ad-hoc 签名（`-`）

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "错误：scripts/package_macos.sh 仅支持在 macOS 上运行。" >&2
  exit 1
fi

RUST_TARGET=""
ZQL_RELEASE_PROFILE="${ZQL_RELEASE_PROFILE:-dist}"
OUT_DIR="dist/macos"
DMG_FORMAT="ULMO"
INCLUDE_CLI=1
CREATE_ZIP=0
SKIP_BUILD=0
TRIM_EXPORTS=1

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      RUST_TARGET="$2"
      shift 2
      ;;
    --profile)
      ZQL_RELEASE_PROFILE="$2"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="$2"
      shift 2
      ;;
    --dmg-format)
      DMG_FORMAT="$2"
      shift 2
      ;;
    --without-cli)
      INCLUDE_CLI=0
      shift
      ;;
    --zip)
      CREATE_ZIP=1
      shift
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    --no-export-trim)
      TRIM_EXPORTS=0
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

# Cargo 自定义 profile 输出至 target[/<triple>]/<profile>；内置 dev 输出至 debug
if [[ "$ZQL_RELEASE_PROFILE" == "dev" ]]; then
  PROFILE_OUT_DIR="debug"
else
  PROFILE_OUT_DIR="$ZQL_RELEASE_PROFILE"
fi

if [[ -n "$RUST_TARGET" ]]; then
  BIN_DIR="target/${RUST_TARGET}/${PROFILE_OUT_DIR}"
  case "$RUST_TARGET" in
    aarch64-*) ARCH_LABEL="arm64" ;;
    x86_64-*)  ARCH_LABEL="x64" ;;
    *)         ARCH_LABEL="$RUST_TARGET" ;;
  esac
  TARGET_ARGS=(--target "$RUST_TARGET")
else
  BIN_DIR="target/${PROFILE_OUT_DIR}"
  case "$(uname -m)" in
    arm64)  ARCH_LABEL="arm64" ;;
    x86_64) ARCH_LABEL="x64" ;;
    *)      ARCH_LABEL="$(uname -m)" ;;
  esac
  TARGET_ARGS=()
fi

ICON_SRC="assets/icons/zql.icns"
if [[ ! -f "$ICON_SRC" ]]; then
  echo "错误：缺少图标文件 $ICON_SRC（可先运行 python3 scripts/generate_icons.py 生成）。" >&2
  exit 1
fi

# 打包只消费独立构建的代理产物，无需在 Rust 构建机安装 Java。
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

echo "==> ZQL macOS 打包开始：版本 ${VERSION}，架构 ${ARCH_LABEL}，构建配置 ${ZQL_RELEASE_PROFILE}，DMG 格式 ${DMG_FORMAT}"

if [[ "$SKIP_BUILD" -eq 0 ]]; then
  RUSTC_EXTRA_ARGS=()
  if [[ "$TRIM_EXPORTS" -eq 1 ]]; then
    # 仅向最终二进制目标传入链接参数（不污染 proc-macro dylib），
    # 仅保留 _main 导出符号并启用 dead_strip，收敛 opt-level="z" 下的 Mach-O export_trie 体积
    RUSTC_EXTRA_ARGS=(-- -C link-arg=-Wl,-exported_symbol,_main -C link-arg=-Wl,-dead_strip)
  fi

  # 动态重映射本机 HOME、CARGO_HOME 及工作区根路径，同时收敛 panic/tracing 路径字面量体积并避免泄露本机路径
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
    # 兼容调用方已传入的空白分隔 RUSTFLAGS
    # shellcheck disable=SC2206
    EXISTING_FLAGS=(${RUSTFLAGS})
    for flag in "${EXISTING_FLAGS[@]}"; do
      ENCODED_FLAGS="${ENCODED_FLAGS:+${ENCODED_FLAGS}${ENCODED_SEP}}${flag}"
    done
  fi
  for flag in "${REMAP_FLAGS[@]}"; do
    ENCODED_FLAGS="${ENCODED_FLAGS:+${ENCODED_FLAGS}${ENCODED_SEP}}${flag}"
  done

  echo "==> 编译 zql-app（profile=${ZQL_RELEASE_PROFILE}）..."
  CARGO_ENCODED_RUSTFLAGS="${ENCODED_FLAGS}" \
    cargo rustc --profile "${ZQL_RELEASE_PROFILE}" -p zql-app --bin zql-app ${TARGET_ARGS[@]+"${TARGET_ARGS[@]}"} ${RUSTC_EXTRA_ARGS[@]+"${RUSTC_EXTRA_ARGS[@]}"}

  if [[ "$INCLUDE_CLI" -eq 1 ]]; then
    # 独立编译 zql-cli，避免工作区联合编译触发 tiberius -> tokio-rustls/aws_lc_rs 或宽特性污染
    echo "==> 独立编译 zql CLI（profile=${ZQL_RELEASE_PROFILE}，避免跨 crate 特性污染）..."
    CARGO_ENCODED_RUSTFLAGS="${ENCODED_FLAGS}" \
      cargo rustc --profile "${ZQL_RELEASE_PROFILE}" -p zql-cli --bin zql ${TARGET_ARGS[@]+"${TARGET_ARGS[@]}"} ${RUSTC_EXTRA_ARGS[@]+"${RUSTC_EXTRA_ARGS[@]}"}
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

STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/zql-macos-pkg.XXXXXX")"
trap 'rm -rf "$STAGE_DIR"' EXIT

APP_BUNDLE="${STAGE_DIR}/ZQL.app"
mkdir -p \
  "${APP_BUNDLE}/Contents/MacOS" \
  "${APP_BUNDLE}/Contents/Resources" \
  "${APP_BUNDLE}/Contents/Resources/zh-Hans.lproj" \
  "${APP_BUNDLE}/Contents/Resources/zh-Hant.lproj" \
  "${APP_BUNDLE}/Contents/Resources/en.lproj"

cat > "${APP_BUNDLE}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>zh_CN</string>
  <key>CFBundleDisplayName</key>
  <string>ZQL</string>
  <key>CFBundleExecutable</key>
  <string>zql-app</string>
  <key>CFBundleIconFile</key>
  <string>zql</string>
  <key>CFBundleIdentifier</key>
  <string>dev.zql.desktop</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleLocalizations</key>
  <array>
    <string>zh_CN</string>
    <string>zh_TW</string>
    <string>en</string>
  </array>
  <key>CFBundleName</key>
  <string>ZQL</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
</dict>
</plist>
EOF

cp "$ICON_SRC" "${APP_BUNDLE}/Contents/Resources/zql.icns"
cp "$APP_BIN" "${APP_BUNDLE}/Contents/MacOS/zql-app"
chmod +x "${APP_BUNDLE}/Contents/MacOS/zql-app"

mkdir -p "${APP_BUNDLE}/Contents/Resources/agents"
cp "$JDBC_AGENT_JAR" "${APP_BUNDLE}/Contents/Resources/agents/zql-jdbc-agent.jar"

if [[ "$INCLUDE_CLI" -eq 1 ]]; then
  cp "$CLI_BIN" "${APP_BUNDLE}/Contents/MacOS/zql"
  chmod +x "${APP_BUNDLE}/Contents/MacOS/zql"
fi

# 代码签名（默认 ad-hoc，提供 ZQL_CODESIGN_IDENTITY 时启用 Hardened Runtime）
if [[ -n "${ZQL_CODESIGN_IDENTITY:-}" ]]; then
  echo "==> 使用开发者证书签名：${ZQL_CODESIGN_IDENTITY}"
  codesign --force --deep --options runtime --timestamp --sign "$ZQL_CODESIGN_IDENTITY" "$APP_BUNDLE"
else
  echo "==> 执行 ad-hoc 签名..."
  codesign --force --deep --sign - "$APP_BUNDLE"
fi

# 输出 ZQL.app 副本到输出目录
rm -rf "${OUT_ABS}/ZQL.app"
ditto "$APP_BUNDLE" "${OUT_ABS}/ZQL.app"

# 准备 DMG 根目录（含 /Applications 拖拽快捷方式）
DMG_ROOT="${STAGE_DIR}/dmg-root"
mkdir -p "$DMG_ROOT"
ditto "$APP_BUNDLE" "${DMG_ROOT}/ZQL.app"
ln -s /Applications "${DMG_ROOT}/Applications"

ARTIFACT_BASE="ZQL-${VERSION}-macos-${ARCH_LABEL}"
DMG_PATH="${OUT_ABS}/${ARTIFACT_BASE}.dmg"
rm -f "$DMG_PATH"

echo "==> 生成 DMG（格式：${DMG_FORMAT}）..."
hdiutil create \
  -volname "ZQL ${VERSION}" \
  -srcfolder "$DMG_ROOT" \
  -ov \
  -format "$DMG_FORMAT" \
  "$DMG_PATH" >/dev/null

CHECKSUM_TARGETS=("${ARTIFACT_BASE}.dmg")

if [[ "$CREATE_ZIP" -eq 1 ]]; then
  ZIP_PATH="${OUT_ABS}/${ARTIFACT_BASE}.zip"
  rm -f "$ZIP_PATH"
  echo "==> 生成 ZIP 归档..."
  ditto -c -k --sequesterRsrc --keepParent "$APP_BUNDLE" "$ZIP_PATH"
  CHECKSUM_TARGETS+=("${ARTIFACT_BASE}.zip")
fi

(
  cd "$OUT_ABS"
  shasum -a 256 "${CHECKSUM_TARGETS[@]}" > SHA256SUMS.txt
)

echo ""
echo "==> 打包完成，产物清单："
ls -lh "$APP_BIN"
if [[ "$INCLUDE_CLI" -eq 1 ]]; then
  ls -lh "$CLI_BIN"
fi
du -sh "${OUT_ABS}/ZQL.app"
for item in "${CHECKSUM_TARGETS[@]}"; do
  ls -lh "${OUT_ABS}/${item}"
done
echo "SHA-256 校验文件：${OUT_DIR}/SHA256SUMS.txt"
cat "${OUT_ABS}/SHA256SUMS.txt"
