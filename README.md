⚠️ Actively in Development and currently unstable ⚠️

# Duckling

English | [中文](./README.zh.md)

Duckling is a lightweight desktop application for quickly browsing `parquet`/`csv` file data and various databases, written in Rust and rendered with [GPUI](https://github.com/zed-industries/zed) through `gpui-kit`.
It supports [DuckDB](https://github.com/duckdb/duckdb)

Note: The current objective of this project is not to develop a fully functional database management tool, but rather to facilitate quick browsing of various types of data.

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/datasource/` | Data layer - DuckDB, CSV, Parquet and Excel read/write |
| `crates/folio/` | GPUI desktop UI (currently a P0 feasibility scaffold) |
| `docs/` | Migration plan and P0 verification report |
| `scripts/verify-probes.sh` | One-shot run of the four feasibility probes |

## Build

```bash
cargo build -p folio --profile spike
```

The `spike` profile keeps dependencies fully optimized while the binary itself stays incrementally compilable, so performance checks are not distorted by debug builds.

## Usage

Run the binary directly. `FOLIO_PROBE` swaps the app for one of the feasibility probes (see
`scripts/verify-probes.sh`):

```bash
FOLIO_PROBE=hello   # empty window (default)
FOLIO_PROBE=table   # 100k-row virtualized table
FOLIO_PROBE=ime     # IME input fields
FOLIO_PROBE=duckdb  # DuckDB async query
```

See [docs/p0-report.md](./docs/p0-report.md) for the verification results and [docs/tauri-to-gpui-migration.md](./docs/tauri-to-gpui-migration.md) for the migration plan.

## Windows note

On Windows, DuckDB requires the [Microsoft Visual C++ Redistributable](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist?view=msvc-170) as both a build-time and **runtime** dependency. If DuckDB-related functionality fails, this dependency is the likely cause.