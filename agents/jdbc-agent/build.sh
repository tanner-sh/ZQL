#!/usr/bin/env sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
SRC_DIR="$SCRIPT_DIR/src/main/java"
OUT_CLASSES="$SCRIPT_DIR/target/classes"
OUT_JAR="$SCRIPT_DIR/target/zql-jdbc-agent.jar"

rm -rf "$OUT_CLASSES"
mkdir -p "$OUT_CLASSES"

javac --release 17 -encoding UTF-8 -d "$OUT_CLASSES" \
  "$SRC_DIR/dev/zql/agent/I18n.java" \
  "$SRC_DIR/dev/zql/agent/JsonCodec.java" \
  "$SRC_DIR/dev/zql/agent/DriverLoader.java" \
  "$SRC_DIR/dev/zql/agent/JdbcSessionManager.java" \
  "$SRC_DIR/dev/zql/agent/Main.java"

jar --create --file "$OUT_JAR" --main-class dev.zql.agent.Main -C "$OUT_CLASSES" .
printf 'Built %s\n' "$OUT_JAR"
