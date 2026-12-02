#!/usr/bin/env bash
# P0 可行性验证一键复现脚本(Windows / Git Bash)
#
# 用法: 
#   bash scripts/p0-verify.sh            # 跑可自动化的 P0-2 / P0-4
#   bash scripts/p0-verify.sh ime        # 打开 P0-3, 需人工观察
#   bash scripts/p0-verify.sh all        # 全部(P0-3 仍需人工)
#
# 判定标准见 docs/p0-report.md.

set -uo pipefail

BIN="target/spike/duckling-gpui.exe"
LOG_DIR="docs/p0-logs"
mkdir -p "$LOG_DIR"

require_bin() {
  if [[ ! -f "$BIN" ]]; then
    echo "[build] 未找到 $BIN, 先编译 spike profile…"
    cargo build -p duckling-gpui --profile spike || exit 1
  fi
}

p0_1() {
  echo "=== P0-1 空窗口 ==="
  DUCKLING_P0=hello RUST_LOG=info timeout 6 "$BIN" 2>&1 | tee "$LOG_DIR/p0-1.log" | grep -E "GPU|P0" || true
  echo "(进程被超时终止属预期: 说明窗口事件循环在正常运行)"
}

p0_2() {
  echo "=== P0-2 DataTable 10 万行 ==="
  DUCKLING_P0=table DUCKLING_P0_ROWS=100000 DUCKLING_P0_BENCH=600 \
    DUCKLING_P0_WARM=30 RUST_LOG=info timeout 120 "$BIN" 2>&1 \
    | tee "$LOG_DIR/p0-2.log" | grep -E "generated|BENCH"
}

p0_3() {
  echo "=== P0-3 中文输入法(需人工)==="
  echo "在打开的窗口里用中文输入法打字, 然后看日志中的 COMMITTED 行."
  DUCKLING_P0=ime RUST_LOG=info "$BIN" 2>&1 | tee "$LOG_DIR/p0-3.log"
}

p0_4() {
  echo "=== P0-4 DuckDB 异步查询 ==="
  DUCKLING_P0=duckdb DUCKLING_P0_AUTO=offload RUST_LOG=info timeout 60 "$BIN" 2>&1 \
    | tee "$LOG_DIR/p0-4-offload.log" | grep -E "P0-4"
  DUCKLING_P0=duckdb DUCKLING_P0_AUTO=inline RUST_LOG=info timeout 60 "$BIN" 2>&1 \
    | tee "$LOG_DIR/p0-4-inline.log" | grep -E "P0-4"
  echo "判定: offload 的 heartbeat_delta 应 > 0, inline 应为 0"
}

case "${1:-auto}" in
  ime) p0_3 ;;
  all) require_bin; p0_1; p0_2; p0_4; p0_3 ;;
  *)   require_bin; p0_1; p0_2; p0_4 ;;
esac
