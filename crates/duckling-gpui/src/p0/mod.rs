//! P0 可行性验证入口。
//!
//! 每个验证项独立成一个 view，用环境变量 `DUCKLING_P0` 选择：
//!   - `hello`     P0-1 空窗口（默认）
//!   - `table`     P0-2 10 万行虚拟表格
//!   - `ime`       P0-3 中文输入法
//!   - `duckdb`    P0-4 DuckDB 异步查询
//!
//! 之所以用同一个二进制承载全部验证项，是为了让「能否跑起来」这件事
//! 只依赖一次编译，后续每项验证不需要重新构建整棵依赖树。

pub mod big_table;
pub mod duck_probe;
pub mod ime_probe;
