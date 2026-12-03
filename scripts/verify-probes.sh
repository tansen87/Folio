#!/usr/bin/env bash
# 可行性探针一键复现脚本(Windows / Git Bash)
#
# 用法:
#   bash scripts/verify-probes.sh         # 跑可自动化的 hello / table / duckdb
#   bash scripts/verify-probes.sh ime     # 打开 ime 探针, 需人工观察
#   bash scripts/verify-probes.sh all     # 全部(ime 仍需人工)
#
# 判定标准见 docs/p0-report.md; 那份报告跑出来的历史日志在 docs/p0-logs/,
# 本脚本新产生的日志写 docs/probe-logs/.

set -uo pipefail

BIN="target/spike/folio.exe"
LOG_DIR="docs/probe-logs"
mkdir -p "$LOG_DIR"

require_bin() {
  if [[ ! -f "$BIN" ]]; then
    echo "[build] 未找到 $BIN, 先编译 spike profile…"
    cargo build -p folio --profile spike || exit 1
  fi
}

probe_hello() {
  echo "=== probe:hello 空窗口 ==="
  FOLIO_PROBE=hello RUST_LOG=info timeout 6 "$BIN" 2>&1 | tee "$LOG_DIR/hello.log" | grep -E "GPU|probe:" || true
  echo "(进程被超时终止属预期: 说明窗口事件循环在正常运行)"
}

probe_table() {
  echo "=== probe:table DataTable 10 万行 ==="
  FOLIO_PROBE=table FOLIO_PROBE_ROWS=100000 FOLIO_PROBE_BENCH=600 \
    FOLIO_PROBE_WARM=30 RUST_LOG=info timeout 120 "$BIN" 2>&1 \
    | tee "$LOG_DIR/table.log" | grep -E "generated|BENCH"
}

probe_ime() {
  echo "=== probe:ime 中文输入法(需人工)==="
  echo "在打开的窗口里用中文输入法打字, 点「记录结果」, 然后看日志中的 probe:ime 行."
  FOLIO_PROBE=ime RUST_LOG=info "$BIN" 2>&1 | tee "$LOG_DIR/ime.log"
}

probe_duckdb() {
  echo "=== probe:duckdb 后台线程 vs 主线程 ==="
  FOLIO_PROBE=duckdb FOLIO_PROBE_AUTO=offload RUST_LOG=info timeout 60 "$BIN" 2>&1 \
    | tee "$LOG_DIR/duckdb-offload.log" | grep -E "probe:duckdb"
  FOLIO_PROBE=duckdb FOLIO_PROBE_AUTO=inline RUST_LOG=info timeout 60 "$BIN" 2>&1 \
    | tee "$LOG_DIR/duckdb-inline.log" | grep -E "probe:duckdb"
  echo "判定: offload 的 heartbeat_delta 应 > 0, inline 应为 0"
}

case "${1:-auto}" in
  ime) probe_ime ;;
  all) require_bin; probe_hello; probe_table; probe_duckdb; probe_ime ;;
  *)   require_bin; probe_hello; probe_table; probe_duckdb ;;
esac
