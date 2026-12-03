⚠️正在开发中, 目前不稳定⚠️

# Duckling

[English](./README.md) | 中文

Duckling 是使用 Rust 编写、通过 `gpui-kit` 基于 [GPUI](https://github.com/zed-industries/zed) 在 GPU 上直接绘制的轻量级桌面应用, 用于快速浏览 `parquet`/`csv` 文件数据和各种数据库数据, 
支持 [DuckDB](https://github.com/duckdb/duckdb)

注意: 本项目当前的目标不是构建一个全功能的数据库管理工具, 只是为了方便的快速浏览各种类型的数据.

## 仓库结构

| 路径 | 内容 |
| --- | --- |
| `crates/datasource/` | 数据层: DuckDB、CSV、Parquet、Excel 的读写 |
| `crates/folio/` | GPUI 桌面界面(当前为 P0 可行性验证骨架) |
| `docs/` | 迁移方案与 P0 验证报告 |
| `scripts/verify-probes.sh` | 四个可行性探针一键复现 |

## 构建

```bash
cargo build -p folio --profile spike
```

`spike` profile 让依赖保持全量优化、自身保持增量编译, 避免 debug 构建下的性能假阴性.

## 使用

直接运行二进制.`FOLIO_PROBE` 会把界面换成某个可行性探针(见 `scripts/verify-probes.sh`):

```bash
FOLIO_PROBE=hello   # 空窗口(默认)
FOLIO_PROBE=table   # 10 万行虚拟表格
FOLIO_PROBE=ime     # 中文输入法
FOLIO_PROBE=duckdb  # DuckDB 异步查询
```

验证结论见 [docs/p0-report.md](./docs/p0-report.md), 迁移方案见 [docs/tauri-to-gpui-migration.md](./docs/tauri-to-gpui-migration.md).

## Q&A

在 Windows 上, DuckDB 需要 [Microsoft Visual C++ Redistributable](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist?view=msvc-170) 包作为构建时和**运行时**依赖项.如果 duckdb 相关功能异常, 可能就是此依赖项的问题, 需要自行下载安装修复.详见 [《构建 DuckDB》](https://duckdb.org/docs/stable/dev/building/windows).