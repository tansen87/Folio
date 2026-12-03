# Folio

English | [中文](./README.zh.md)

Folio is a lightweight local data browser for DuckDB databases and `csv` / `parquet` / `xlsx` files,
written in Rust and rendered with [GPUI](https://github.com/zed-industries/zed) through `gpui-kit`.
There is no web frontend: the whole interface is drawn on the GPU.

The goal is fast browsing of local data, not a full database management tool - open a source, look at
the data, run an ad-hoc query, export a slice, then get out of the way.

> **Status**: P1 (read-only browsing) and P2 (SQL editing, export, CSV import) are complete.
> Packaging, file associations and the AI panel are still on the roadmap.

## Screenshots

Light theme:

![Folio, light theme](./docs/img/folio-light.png)

Dark theme:

![Folio, dark theme](./docs/img/folio-dark.png)

## Features

- **Data sources** - DuckDB databases, folders, and single `csv` / `parquet` / `xlsx` files. Every
  source goes into one merged sidebar tree with cross-source search and per-source close.
- **Data grid** - paging (500 rows per page), header sorting, and column widths measured from the
  actual text instead of guessed from Arrow types.
- **SQL editor** - syntax highlighting, completion for tables / columns / file paths, formatter,
  `Ctrl`-`Enter` to run, and export of the current statement to `csv` / `parquet` / `xlsx`.
- **CSV import** - chunked import into DuckDB with configurable delimiter / quote / escape.
- **Tabs** - multiple tables and queries open side by side, drag to reorder.
- **Session restore** - reopens the sources and tabs from the last run, including SQL text; query
  results are intentionally not stored.
- **Themes** - light / dark / follow-system with a hand-drawn 36 px title bar and a notification
  centre in the status bar.

## Repository layout

| Path | Contents |
| --- | --- |
| `crates/datasource/` | Data layer: `duckdb` / `file` / `folder` dialects, SQL generation, export writers, shared DTOs |
| `crates/app-service/` | Service layer: queries, export/import, settings, error classification, SQL completion - no `gpui` dependency |
| `crates/app-ui/` | Views: root app, state, source tree, data grid, SQL editor, dialogs, theme |
| `crates/folio/` | Binary entry point: window creation and the feasibility probes |
| `docs/` | Design and migration documents, UI prototypes |
| `scripts/verify-probes.sh` | Reproduces the four feasibility probes |

Dependencies flow one way: `folio → app-ui → app-service → datasource`.

## Build

```bash
cargo build -p folio --profile spike
```

The `spike` profile keeps dependencies fully optimized while the binary itself stays incrementally
compilable, so performance checks are not distorted by debug builds.

## Run

```bash
cargo run -p folio
```

Environment variables:

| Variable | Effect |
| --- | --- |
| *(unset)* | Normal app |
| `FOLIO_OPEN=<path>` | Open a `.duckdb` database, a folder or a single file at startup |
| `FOLIO_PROBE=hello\|table\|ime\|duckdb` | Swap the window for one of the feasibility probes |
| `RUST_LOG=info` | Logging via `env_logger` |

## Test and lint

```bash
cargo test --workspace
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
```

## Documentation

- [Migration plan and architecture](./docs/tauri-to-gpui-migration.md) - the authoritative design document
- [P0 feasibility report](./docs/p0-report.md) - measured performance, IME and blocking behaviour
- [Title bar prototype](./docs/design/0003_titlebar_menu.html) - the HTML design study behind the current bar

## Windows note

DuckDB requires the [Microsoft Visual C++ Redistributable](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist)
as both a build-time and a **runtime** dependency. If DuckDB-backed features fail unexpectedly, this
dependency is the first thing to check.
