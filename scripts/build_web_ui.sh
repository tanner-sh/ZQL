#!/usr/bin/env bash
# 纯 Rust ZQL GPUI-on-WASM Web UI 构建脚本（零 Node / 零 npm）
# 输出目录默认 dist/web/（已由 .gitignore 忽略），可直接传入 `zql-web --static-dir dist/web`

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
OUT_DIR="${ZQL_WEB_OUT_DIR:-$REPO_ROOT/dist/web}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --out-dir)
      [[ $# -ge 2 ]] || { echo "Error: --out-dir requires a directory argument." >&2; exit 2; }
      OUT_DIR="$2"
      shift 2
      ;;
    -h|--help)
      cat <<'EOF'
Usage: scripts/build_web_ui.sh [--out-dir <DIR>]

Builds crates/zql-web-app to wasm32-unknown-unknown using --profile wasm-release,
runs wasm-bindgen + wasm-opt -Oz --strip-debug, copies static OFL fonts, stamps
8-hex content-hashed filenames under <OUT_DIR>/assets/, and generates .br and .gz
precompressed companions for every served artifact.

Environment:
  ZQL_WEB_OUT_DIR  Override default output directory (default: dist/web)
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

sha256_8() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print substr($1, 1, 8)}'
  elif command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print substr($1, 1, 8)}'
  else
    echo "Error: neither shasum nor sha256sum is installed." >&2
    exit 1
  fi
}

file_bytes() {
  wc -c < "$1" | tr -d '[:space:]'
}

fmt_human() {
  local bytes="$1"
  awk -v b="$bytes" 'BEGIN {
    if (b >= 1048576) printf "%.2f MiB", b / 1048576.0;
    else if (b >= 1024) printf "%.1f KiB", b / 1024.0;
    else printf "%d B", b;
  }'
}

# 1. Toolchain & version alignment checks
for bin in cargo rustup wasm-bindgen gzip; do
  if ! command -v "$bin" >/dev/null 2>&1; then
    echo "Error: required tool '$bin' not found in PATH." >&2
    if [[ "$bin" == "wasm-bindgen" ]]; then
      echo "Install with: cargo install wasm-bindgen-cli --locked --version <matching Cargo.lock>" >&2
    fi
    exit 1
  fi
done

if ! rustup target list --installed | grep -qx "wasm32-unknown-unknown"; then
  echo "Error: Rust target 'wasm32-unknown-unknown' is not installed." >&2
  echo "Install with: rustup target add wasm32-unknown-unknown" >&2
  exit 1
fi

CLI_WBG_VER="$(wasm-bindgen --version | awk '{print $2}')"
LOCK_WBG_VER="$(awk '
  /^name = "wasm-bindgen"$/ { found=1; next }
  found && /^version = "/ { gsub(/"/, "", $3); print $3; exit }
' "$REPO_ROOT/Cargo.lock")"

if [[ -z "$LOCK_WBG_VER" ]]; then
  echo "Error: could not read wasm-bindgen version from Cargo.lock." >&2
  exit 1
fi

if [[ "$CLI_WBG_VER" != "$LOCK_WBG_VER" ]]; then
  echo "Error: wasm-bindgen version mismatch: CLI=$CLI_WBG_VER vs Cargo.lock=$LOCK_WBG_VER" >&2
  echo "Align with either:" >&2
  echo "  cargo install wasm-bindgen-cli --locked --version $LOCK_WBG_VER" >&2
  echo "  or cargo update -p wasm-bindgen --precise $CLI_WBG_VER" >&2
  exit 1
fi

echo "==> Toolchain verified: wasm-bindgen $CLI_WBG_VER (matches Cargo.lock)"

# 2. Build zql-web-app with wasm-release profile
echo "==> Building zql-web-app (target=wasm32-unknown-unknown, profile=wasm-release)..."
cargo build \
  --locked \
  --manifest-path "$REPO_ROOT/Cargo.toml" \
  -p zql-web-app \
  --target wasm32-unknown-unknown \
  --profile wasm-release

CARGO_TARGET_BASE="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
RAW_WASM="$CARGO_TARGET_BASE/wasm32-unknown-unknown/wasm-release/zql_web_app.wasm"
if [[ ! -f "$RAW_WASM" ]]; then
  echo "Error: expected compiled WASM at $RAW_WASM" >&2
  exit 1
fi

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT

# 3. Run wasm-bindgen
echo "==> Running wasm-bindgen..."
wasm-bindgen "$RAW_WASM" \
  --out-dir "$STAGE_DIR" \
  --out-name zql_web_app \
  --target web \
  --no-typescript

RAW_BG_BYTES="$(file_bytes "$STAGE_DIR/zql_web_app_bg.wasm")"

# 4. Run wasm-opt -Oz --strip-debug when available
if command -v wasm-opt >/dev/null 2>&1; then
  echo "==> Running wasm-opt -Oz --strip-debug ($(wasm-opt --version))..."
  wasm-opt -Oz --strip-debug \
    -o "$STAGE_DIR/zql_web_app_bg.opt.wasm" \
    "$STAGE_DIR/zql_web_app_bg.wasm"
  mv "$STAGE_DIR/zql_web_app_bg.opt.wasm" "$STAGE_DIR/zql_web_app_bg.wasm"
else
  echo "Warning: wasm-opt not found in PATH; skipping binaryen size optimization." >&2
fi

OPT_BG_BYTES="$(file_bytes "$STAGE_DIR/zql_web_app_bg.wasm")"

# 5. Compute deterministic 8-hex content hash across optimized .wasm + .js
cat "$STAGE_DIR/zql_web_app_bg.wasm" "$STAGE_DIR/zql_web_app.js" > "$STAGE_DIR/bundle.combined"
BUNDLE_HASH="$(sha256_8 "$STAGE_DIR/bundle.combined")"

JS_NAME="zql_web_app.${BUNDLE_HASH}.js"
WASM_NAME="zql_web_app.${BUNDLE_HASH}_bg.wasm"

# Rewrite default internal wasm reference inside generated JS so relative fallback matches hashed name
sed "s|zql_web_app_bg\.wasm|${WASM_NAME}|g" "$STAGE_DIR/zql_web_app.js" > "$STAGE_DIR/${JS_NAME}"
mv "$STAGE_DIR/zql_web_app_bg.wasm" "$STAGE_DIR/${WASM_NAME}"

# 6. Assemble output directory
rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR/assets/fonts"

cp "$STAGE_DIR/${JS_NAME}" "$OUT_DIR/assets/${JS_NAME}"
cp "$STAGE_DIR/${WASM_NAME}" "$OUT_DIR/assets/${WASM_NAME}"

FONT_FILES=(
  "Inter-Regular.ttf"
  "NotoSans-Regular.ttf"
  "FiraMono-Medium.ttf"
)
for font in "${FONT_FILES[@]}"; do
  src="$REPO_ROOT/assets/fonts/$font"
  if [[ ! -f "$src" ]]; then
    echo "Error: missing required font asset: assets/fonts/$font" >&2
    exit 1
  fi
  cp "$src" "$OUT_DIR/assets/fonts/$font"
done

sed \
  -e "s|__ZQL_WEB_JS_PATH__|/assets/${JS_NAME}|g" \
  -e "s|__ZQL_WEB_WASM_PATH__|/assets/${WASM_NAME}|g" \
  "$REPO_ROOT/crates/zql-web-app/web/index.html" > "$OUT_DIR/index.html"

# 7. Generate precompressed .gz and .br companions for all served artifacts
HAS_BROTLI=0
if command -v brotli >/dev/null 2>&1; then
  HAS_BROTLI=1
else
  echo "Warning: brotli not found in PATH; skipping .br precompression." >&2
fi

SERVED_FILES=(
  "$OUT_DIR/index.html"
  "$OUT_DIR/assets/${JS_NAME}"
  "$OUT_DIR/assets/${WASM_NAME}"
  "$OUT_DIR/assets/fonts/Inter-Regular.ttf"
  "$OUT_DIR/assets/fonts/NotoSans-Regular.ttf"
  "$OUT_DIR/assets/fonts/FiraMono-Medium.ttf"
)

echo "==> Generating .gz and .br precompressed companions..."
for f in "${SERVED_FILES[@]}"; do
  gzip -9 -k -f "$f"
  if [[ "$HAS_BROTLI" -eq 1 ]]; then
    brotli -q 11 -k -f "$f"
  fi
done

# 8. Print exact artifact size table
echo ""
echo "ZQL Web UI build complete: $OUT_DIR"
echo "  wasm-bindgen output (pre wasm-opt): $(fmt_human "$RAW_BG_BYTES") ($RAW_BG_BYTES B)"
echo "  wasm-opt -Oz --strip-debug output : $(fmt_human "$OPT_BG_BYTES") ($OPT_BG_BYTES B)"
echo ""
printf "%-42s %12s %12s %12s\n" "Artifact" "Raw" "Gzip (-9)" "Brotli (-11)"
printf "%-42s %12s %12s %12s\n" "------------------------------------------" "------------" "------------" "------------"

TOTAL_RAW=0
TOTAL_GZ=0
TOTAL_BR=0

for f in "${SERVED_FILES[@]}"; do
  rel="${f#"$OUT_DIR"/}"
  raw_b="$(file_bytes "$f")"
  gz_b="$(file_bytes "${f}.gz")"
  TOTAL_RAW=$((TOTAL_RAW + raw_b))
  TOTAL_GZ=$((TOTAL_GZ + gz_b))
  if [[ "$HAS_BROTLI" -eq 1 ]]; then
    br_b="$(file_bytes "${f}.br")"
    TOTAL_BR=$((TOTAL_BR + br_b))
    br_str="$(fmt_human "$br_b")"
  else
    br_str="n/a"
  fi
  printf "%-42s %12s %12s %12s\n" "$rel" "$(fmt_human "$raw_b")" "$(fmt_human "$gz_b")" "$br_str"
done

printf "%-42s %12s %12s %12s\n" "------------------------------------------" "------------" "------------" "------------"
if [[ "$HAS_BROTLI" -eq 1 ]]; then
  printf "%-42s %12s %12s %12s\n" "TOTAL" "$(fmt_human "$TOTAL_RAW")" "$(fmt_human "$TOTAL_GZ")" "$(fmt_human "$TOTAL_BR")"
else
  printf "%-42s %12s %12s %12s\n" "TOTAL" "$(fmt_human "$TOTAL_RAW")" "$(fmt_human "$TOTAL_GZ")" "n/a"
fi
echo ""
echo "Serve with:"
echo "  cargo run -p zql-server --bin zql-web -- --static-dir dist/web"
