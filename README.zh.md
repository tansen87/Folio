# Folio

[English](./README.md) | 中文

Folio 是一个轻量级本地数据浏览器, 用于快速查看 DuckDB 数据库以及 `csv` / `parquet` / `xlsx` 文件.
使用 Rust 编写, 通过 `gpui-kit` 基于 [GPUI](https://github.com/zed-industries/zed) 在 GPU 上直接绘制,
**没有任何 Web 前端**.

它的目标是"快速看一眼本地数据", 而不是完整的数据库管理工具: 打开数据源、浏览数据、顺手跑一条 SQL、
导出一段结果, 然后结束.

> **状态**: P1(只读浏览)与 P2(SQL 编辑、导出、CSV 导入)已完成;
> 打包、文件关联、AI 面板仍在计划中.

## 截图

浅色主题:

![Folio 浅色主题](./docs/img/folio-light.png)

深色主题:

![Folio 深色主题](./docs/img/folio-dark.png)

## 功能

- **多数据源** - DuckDB 数据库、文件夹, 以及单个 `csv` / `parquet` / `xlsx` 文件.
  所有数据源合并进侧栏的一棵树, 支持跨源搜索与单独关闭.
- **数据表格** - 分页(每页 500 行)、表头排序; 列宽按真实文本测量, 而不是按 Arrow 类型估算.
- **SQL 编辑器** - 语法高亮, 表名 / 列名 / 文件路径补全, 格式化, `Ctrl`-`Enter` 执行,
  当前语句可导出为 `csv` / `parquet` / `xlsx`.
- **CSV 导入** - 分块导入 DuckDB, 分隔符 / 引号 / 转义符可配置.
- **多标签** - 多个表与查询标签并存, 支持拖拽重排.
- **会话恢复** - 重开上次的数据源与标签(含 SQL 文本); 查询结果不落盘.
- **主题** - 浅色 / 深色 / 跟随系统, 自绘 36 px 标题栏, 状态栏右侧带通知中心.

## 仓库结构

| 路径 | 内容 |
| --- | --- |
| `crates/datasource/` | 数据层: `duckdb` / `file` / `folder` 三种方言、SQL 生成、导出写入、共享 DTO |
| `crates/app-service/` | 服务层: 查询、导出 / 导入、设置持久化、错误分类、SQL 补全 -- 不依赖 `gpui` |
| `crates/app-ui/` | 视图层: 根视图、状态、数据源树、表格、SQL 编辑器、对话框、主题 |
| `crates/folio/` | 二进制入口: 建窗口与可行性探针 |
| `docs/` | 设计与迁移文档、UI 原型 |
| `scripts/verify-probes.sh` | 四个可行性探针一键复现 |

依赖只能单向流动: `folio → app-ui → app-service → datasource`.

## 构建

```bash
cargo build -p folio --profile spike
```

`spike` profile 让依赖保持全量优化、自身保持增量编译, 避免 debug 构建下的性能假阴性.

## 运行

```bash
cargo run -p folio
```

启动时的环境变量:

| 变量 | 作用 |
| --- | --- |
| (不设) | 正常启动主界面 |
| `FOLIO_OPEN=<path>` | 启动时直接打开 `.duckdb` 数据库、文件夹或单个文件 |
| `FOLIO_PROBE=hello\|table\|ime\|duckdb` | 把界面换成对应的可行性探针 |
| `RUST_LOG=info` | 日志(`env_logger`) |

## 测试与检查

```bash
cargo test --workspace
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
```

## 文档

- [迁移方案与架构](./docs/tauri-to-gpui-migration.md) -- 唯一权威设计文档
- [P0 可行性报告](./docs/p0-report.md) -- 性能、输入法、阻塞卸载的实测结论
- [标题栏原型](./docs/design/0003_titlebar_menu.html) -- 当前标题栏对应的设计稿

## Windows 说明

在 Windows 上, DuckDB 需要 [Microsoft Visual C++ Redistributable](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist)
作为构建时**以及运行时**依赖. 如果 DuckDB 相关功能异常, 先检查这一条.
