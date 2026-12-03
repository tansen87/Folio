//! Feasibility probes: the checks that decided whether GPUI could replace Tauri at all.
//!
//! Each probe is its own view, selected with `FOLIO_PROBE`:
//!   - `hello`   empty window (default) - can the shell start at all
//!   - `table`   100k-row virtual grid - is scrolling fast enough
//!   - `ime`     Chinese IME - the veto item, needs a human
//!   - `duckdb`  async query - does the UI stay responsive
//!
//! One binary hosts every probe so "does it run" depends on a single build; later probes
//! never require rebuilding the whole dependency tree.
//!
//! These were the P0 items of the Tauri → GPUI migration; numbers and verdicts live in
//! `docs/p0-report.md`, and `scripts/verify-probes.sh` re-runs them after a `gpui-kit` upgrade.

pub mod big_table;
pub mod duck_probe;
pub mod ime_probe;
