//! P0 feasibility probes.
//!
//! Each probe is its own view, selected with `DUCKLING_P0`:
//!   - `hello`     P0-1 empty window (default)
//!   - `table`     P0-2 100k-row virtual grid
//!   - `ime`       P0-3 Chinese IME
//!   - `duckdb`    P0-4 async DuckDB query
//!
//! One binary hosts every probe so "does it run" depends on a single build; later probes
//! never require rebuilding the whole dependency tree.

pub mod big_table;
pub mod duck_probe;
pub mod ime_probe;
