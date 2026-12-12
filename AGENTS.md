# AGENTS.md

面向 AI 编码代理的项目说明书.人类读者请看 [README.md](./README.md), 设计依据看
[docs/tauri-to-gpui-migration.md](./docs/tauri-to-gpui-migration.md).

> 校准时间: 2026-12-05 · 基线提交 `1efe7c0`(toast 加宽)+ 未提交的「`connector` → `crates/datasource`」「`duckling-gpui` → `crates/folio`」两次改名
> + 未提交的「按 `docs/design/0004` 重做标签条与查询面板」+ 未提交的「按 `docs/design/0006` 落地 i18n 全部五步(地基 / 数据侧 / 视图 / 切换按钮 / 门禁与回归)」
> + 未提交的「按 `docs/design/0007` 落地自动更新(服务层 / 标题栏面板 / 下载验签安装 / 自动检查节流)」
> + 未提交的「侧栏与工作区之间改成可拖动的分隔线, 宽度落盘记忆」+ 未提交的「结果表头改成两行: 列名 + 类型」+ 未提交的「结果表多选与 Ctrl-C 复制 CSV」
> + 未提交的「结果表选区改成铺满单元格的铜色薄罩 + 1 px 框, 并关掉 Kit 的单元格覆盖层(右键改为跟手选中)」
> + 未提交的「关掉结果表的焦点环(按 Ctrl-C 时整张表外会闪一圈铜色框)」
> + 未提交的「整列/整页选中时表头一起被选中并随 Ctrl-C 复制列名(选区多一个 `header` 位)」
> + 未提交的「选区去掉铜色边框, 只留底色」+ 未提交的「表头带改成多列选择(横向拖选/Shift 扩展), 列序固定不再可拖拽」·
> `cargo check --workspace --all-targets`、`cargo clippy --workspace --all-targets -- -D warnings`、`cargo fmt --check`、
> `cargo test --workspace -j 2` 均已本地跑通(271 条, `tests/tab_drag.rs` 仍有 2 条 `#[ignore]`, 原因见 §9).
> 修改本文件时请同步更新这三行, 否则下次阅读者会按过期信息动手.

## 1. 这是什么

Folio(工程与 crate 名均为 `folio`;2026-12-03 由 `duckling` / `duckling-gpui` 改名)是一个**轻量本地数据浏览器**: 快速查看 DuckDB / parquet / csv / xlsx, 不做完整的数据库管理工具.
Rust + [GPUI](https://github.com/zed-industries/zed)(经 `gpui-kit` 封装)渲染, **没有任何 Web 前端**.

当前处于 **Tauri → GPUI 迁移**的中段: P0(可行性)、P1(只读浏览)、P2(SQL 编辑 + 写入)已完成, 
P3(增强功能)/ P4(系统集成)/ P5(打包)未做.仓库里 `src/`、`src-tauri/` 已被移除, 
README 已按 P1/P2 现状重写(含截图), 但验收与架构仍**以代码和 `docs/` 为准**.

关键含义: 这不是"随便加功能的普通 Rust 项目", **每个模块都对应迁移文档的某一节**.
动手前先找到对应章节, 读它的约束, 比读代码更快.

## 2. 目录地图

| 路径 | 职责 | 什么时候看 |
| --- | --- | --- |
| `crates/datasource/` | 数据层(原 `connector`,`2026-12-03` 迁入 `crates/` 并改名).`dialect::{duckdb,file,folder}` 三种数据源 + `writer`(导出)+ `types`(DTO)+ `utils` | 要改 SQL 生成、读文件、写 CSV/Parquet/XLSX |
| `crates/app-service/` | 服务层.原 14 个 Tauri command 改成普通方法, **不依赖 gpui** | 要加数据操作、改设置持久化、改错误分类、改 SQL 补全 |
| `crates/app-ui/` | 视图层.`app.rs` 根视图、`state.rs` 状态、`views/`、`components/`、`dialogs/`、`theme.rs` | 几乎所有 UI 改动 |
| `crates/folio/` | 二进制入口.`main.rs` 建窗口 + `probes/` 可行性探针 | 改启动流程、环境变量、窗口参数 |
| `docs/tauri-to-gpui-migration.md` | **唯一权威设计文档**(1300 行), 含分层、命令映射、组件映射、风险、验收 | 做任何非琐碎改动前 |
| `docs/p0-report.md` | P0 实测结论(性能、IME、阻塞卸载) | 怀疑性能/输入法问题时 |
| `scripts/verify-probes.sh` | 四个可行性探针一键复现 | 升级 `gpui-kit` 后回归 |
| `scripts/check-ui-strings.sh` | 用户可见文案必须走 `Text` 目录, 硬编码中文即失败 | 加/改 UI 文案后 |

`app-service` 内部按域拆分, 改哪块一目了然: `db_service.rs`(查询/导出/CSV 导入)、`dialect.rs`
(数据源描述 + 连接构造 + 缓存键)、`settings.rs`(JSON 配置)、`history.rs`(执行历史, 独立
`folio_execute_history.json`)、`sql_completion.rs`(补全, 纯函数, 922 行是最大单文件)、`sql_format.rs`
(格式化 + 剥离分页包装)、`export.rs`(格式与分隔符校验)、`error.rs`(`ServiceError`)、
`i18n/`(语言解析 + 文案表, 见 `docs/design/0006_i18n.html`).

`app-ui` 内部: `state.rs` 是状态中心(`AppState` / `DbList` / `TabManager` / `locale`),
`table_data.rs` 管 `RecordBatch` 与分页簿记, `tree_data.rs` 是树的数据模型(可无窗口单测),
`failure.rs` 是查询失败的结构化形态(错误块与结果条共用), 
`components/data_grid.rs` 与 `components/sql_editor.rs` 是两个重组件;
`app.rs` 里标题栏 = `render_title_bar`(打开 / 新建 / 导入 / 主题), 侧栏 = `DbTreeView` 的多源合并树, 
切换逻辑在 `activate_source` / `close_source` / `open_node`.

## 3. 硬约束(违反即返工)

**3.1 依赖只能单向**

```
folio → app-ui → app-service → datasource
```

- `app-service` 不得依赖 `gpui`(否则失去无窗口单测能力).
- `app-ui` 不得直接调用 `datasource` 的**逻辑**, 只消费 `app-service` 暴露的 DTO.
  唯一现存例外: `app-ui/src/tree_data.rs` 引入 `datasource::types::TreeNode` 作为入参类型
  (理由见该文件头注释).**不要扩大这个例外**.

**3.2 阻塞调用必须离开 UI 线程**

`datasource` 的 `async fn` 内部是**纯同步**的 DuckDB 调用(`Connection` trait 上的 `async` 只是历史包袱).
在主线程 `.await` 会冻结窗口--P0 实测: 200 万行查询主线程 300ms 内心跳 +0, 卸载后同期心跳 +12.

现有写法(照抄即可, `app.rs` 的 `open_payload`、`table_view.rs` 的 `reload` 都是这个形状): 

```rust
cx.spawn(async move |this, cx| {
  let result = cx
    .background_executor()
    .spawn(async move { pollster::block_on(service.query(sql, 0, 0, &payload)) })
    .await;

  let _ = this.update(cx, |root, cx| { /* 用 result 更新状态 + cx.notify() */ });
})
.detach();
```

注意: 文档 §8.1.1 设想的 `DbService::run_blocking` 辅助方法**并未实现**, 实际是各调用点内联
`background_executor().spawn` + `pollster::block_on`.新增调用点沿用内联写法, 不要臆造 API.

**3.3 不要让 panic 逃逸**

在 `background_executor` 上 panic 表现为"任务静默消失", UI 只会一直转圈, 且没有堆栈到用户.
新增代码不写 `unwrap()` / `expect()`(除测试), 错误用 `?` 或 `Result` 传播;
历史提交 `fix: 替换所有可能panic的unwrap()调用` 就是为此.

**3.4 外部输入先校验再进服务层**

`datasource::dialect::duckdb::csv::csv2duckdb` 内部对 `Path::parent()` 直接 `unwrap()`.
空路径会在后台线程 panic.所以对话框必须走 `LoadCsvOptions::normalized_path()`
(校验空路径、文件存在、表名、引号长度)再调用 `DbService::load_csv`.
同类问题: 导出格式与分隔符要先经 `ExportFormat::resolve` / `normalize_separator` 校验.

**3.5 `gpui-kit` 锁死在 `=0.11.0`**

用到 `gpui-kit` 的两个 crate(`app-ui`、`folio`)都精确锁版本.升级必须独立 PR, 并复跑
`scripts/verify-probes.sh` 的 IME / 性能项--0.11 自身就是 6 个 breaking 版本之一.

**3.6 代码风格**

- 2 空格缩进、100 列、Unix 换行(根 `rustfmt.toml`), `cargo fmt` 直接生效.
- edition 2024, 代码里大量使用 let-chains(`if let Some(x) = a && let Some(y) = b`), 这是允许的.
- **代码注释一律英文**(精简、保留 `§x.y` 引用和关键约束, 不加废话);**字符串字面量
  仍用中文**--UI 文案、错误提示、断言消息不要翻译.模块顶部写 `//!` 说明"为什么这么设计", 
  并标注对应迁移文档章节(`§8.1.1` 这种引用随处可见, 请延续).

**3.7 `h_flex()` 会在交叉轴居中, 不是 `flex_row()` 的简写**

`gpui-base` 的 `h_flex()` 是「交叉轴居中」的行容器(`styled.rs` 开头的注释写明了, 
与 `v_flex()` 的拉伸不对称).把一个需要撑满高度的子树(表格、编辑器、滚动区)
直接放进 `h_flex()`, 它只会有内容高度--`DataTable` 于是只画出表头, 数据行一行都不显示, 
而工具栏、表头、行数统计全都正常, 看上去像「查询没返回数据」.

规则: 需要横排又要撑满, 用 `div().flex().flex_row()`;若坚持用 `h_flex()`, 
子元素必须自带 `h_full()`(`AppRoot` 的主内容区就是这么写的).

`tests/query_grid_render.rs` 在无头窗口里真的画一帧, 断言 `table-inner` 远高于表头带, 
改布局前先跑它.

**3.8 UI 文案必须走 `Text` 目录, 不许在视图里写字面量**

用户可见的中/英文字符串只能出现在 `crates/app-service/src/i18n/text.rs`(目录本身)与
`i18n/format.rs`(带参函数).加一条文案的步骤: ① `Text` 枚举加变体 → ② `Text::get` 的
`match (self, locale)` 两行都补上(漏一个语言编译失败, 这是选枚举而非资源文件的全部理由)
→ ③ `ALL` 数组同步(完整性测试靠它遍历) → ④ 视图里 `locale.text(Text::X)` 或
`i18n/format.rs` 的带参函数.带参数的文案**写成函数而不是占位符表**——中英语序不同
(`第 1-500 行 · 共 1204 行` vs `1-500 of 1204`), 占位符表表达不了, 且少传参数会留下
`{total}` 在界面上.

语言解析只有一处 owner: `AppState.locale`(启动时从 `settings.language` resolve 一次),
**没有全局 locale**, 测试才敢并行.切换要能到达每个视图靠 `cx.observe(&app, |_, _, cx|
cx.notify())`(父重绘不重绘子, 新视图构造时必须挂), 常驻组件内部持有的字符串(如
`InputState` 的 placeholder)没有 setter, 参照 `DbTreeView::sync_locale` 重建.

`scripts/check-ui-strings.sh` 是门禁: 视图/服务层里出现硬编码中文(日志、断言说明、
`#[cfg(test)]`、`i18n/` 目录豁免)即失败.`tests/i18n_switch.rs` 在无头窗口里真画一帧,
断言切到英文后标题栏动作变宽——快照只给几何不给文本, 宽度是"label 确实换了"的代理.

## 4. 命令

```bash
# 编译检查(最先跑, 快)
cargo check --workspace --all-targets

# 日常运行(dev profile, 编译快、运行慢)
cargo run -p folio

# 性能相关必须用 spike profile: 依赖全优化、自身增量编译, 避免 debug 下的假阴性
cargo build -p folio --profile spike
./target/spike/folio         # Windows 下带 .exe

# 测试
cargo test --workspace
cargo test -p app-service            # 数据链路, 最有价值
cargo test -p app-ui                 # 纯逻辑单测 + 无头窗口测试(Ctrl-Enter 派发、拖拽落点)

# 提交前门禁(CI 未配置, 必须本地执行)
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
```

工具链由 `rust-toolchain.toml` 选 `stable`, **必须 ≥ 1.100**: `gpui-kit 0.13` 依赖的
`gpui-pre-macros 0.3.16` 用了 `str::trim_prefix`, 老编译器会在 proc-macro 里报 E0658,
连 Folio 自己的代码都轮不到编译(`rustup update stable` 即可)。

两条依赖约束不要顺手放开, 否则编译期就失败: `arrow`/`parquet` 必须跟着 `duckdb`(它读
arrow 58, 装成 60 会出现两个 `RecordBatch` 类型, E0271); `ureq` 固定在 `=3.5.2`, 3.6 的
`rustls` 特性改用 aws-lc-rs, 而在 Windows 上编 `aws-lc-sys` 需要 NASM。

启动时的环境变量: 

| 变量 | 作用 |
| --- | --- |
| (不设) | 正常启动 P1/P2 主界面 |
| `FOLIO_OPEN=<path>` | 直接打开 .duckdb / 文件夹 / 单文件(文件关联会复用这条路径) |
| `FOLIO_PROBE=hello\|table\|ime\|duckdb` | 进入可行性探针视图(见 `probes/`), 用于回归 |
| `RUST_LOG=info` | 日志(`env_logger`) |

**Windows**: DuckDB 需要 [VC++ Redistributable](https://learn.microsoft.com/en-us/cpp/windows/latest-supported-vc-redist), 
构建期与运行期都需要.DuckDB 相关功能莫名失败先查这一条.

## 5. 架构不变量

- **状态只有一份**: `AppState` 是唯一 `Entity`, 各视图持句柄而非复制数据.改状态必须同时 `cx.notify()`.
- **标签的唯一事实来源是 `TabManager`**: 顺序、激活项、查询文本都在 `tabs: Vec<Tab>` 里;
  `AppRoot` 只维护 `tab_id → Entity` 的映射, 视图随标签关闭一起丢弃, 不需要额外清理路径.
- **主标签条是自绘的, 不是 `TabBar`**(0004): 36 px 纸色带 + 30 px 标签, 图标/铜刻线/悬停才出现的
  ✕/未执行铜点同时在位, Kit 的 `Tab` 只能二选一(设了 icon 就只画图标).
  激活标签靠"上、左、右三条描边 + 底色等于画布"接进内容区, 条的下边线是一条**先画的 1 px 绝对定位线**,
  被后面的标签盖住--不能用容器 `border_b_1` 加标签负 margin, 滚动视口会把那 1 px 裁掉.
  `hovered_tab: Option<String>` 驱动悬停底色和关闭键, 不用 `group_hover`(0.11 在自绘 div 上没有覆盖).
- **查询结果只有一条栏**(0004): 结果标签(32)+表格工具栏(36)合并成 38 px 的 `QueryView::render_result_bar`.
  `TableView` 因此有 `Chrome::{Full, Bare}`: 作为查询结果显示时用 `Bare`(不画自己的工具栏/错误行),
  独立打开的表仍是 `Full`. 改 `Bare` 时注意 `tests/query_grid_render.rs` 对 `table-inner` 高度的断言.
- **结果区一次只呈现一种状态**(0005): 失败 / 空 / 有数据由 `QueryView::render` 里一处
  `if-else` 决定, **出错时不挂 `TableView`** —— 一旦挂了, Kit 的"没有数据"就会和错误块同时说话.
  错误块在内容区左上(2 px 竖线 + 24 px 内缩, 宽度 hug 内容 ≤ 640), 高度由内容决定;
  不要再用"固定 32 px 的条 + 居中", DuckDB 的消息是多行的, 会直接溢出到上面那条栏.
  `error_lines()` 负责去掉 `查询失败: ` 前缀和空行, 最多 4 行.
  **查询失败不推 `push_notice`**: `AppRoot` 会把任何新 notice 变成底部 toast, 于是同一句话
  在错误块和 toast 上说两遍. notice 只留给没有就地展示面的失败(打开数据源/导入/导出),
  它们没有别的地方可说.
- **运行计时只显示、不负责总时长**: 跑的时候用 `TableView.started_at` + 100 ms 心跳([`loading`] 为循环条件,
  结束自退)显示 `format_elapsed`; 落地后换成服务层回报的 `elapsed_ms`, 两者不能混.
- **连接按 `DialectPayload::key()`(方言|路径|cwd)缓存**在 `DbService`, 缓存的**是连接对象而非句柄**;
  `:memory:` 因此同一 key 共享同一份内存库(这是行为修正, 文档 §8.1 要求与产品确认语义).
  关闭数据源本应调 `evict()`, 但 UI 侧目前**没有"关闭数据源"入口**(`db_list.remove` / `evict` 都没被调用).
  接线时要同时清 `DbService` 连接缓存与 `AppState.cache`.
- **数据流**: UI → `DbService` 方法 → `Connection` trait → `RawArrowData` → `QueryResult`
  (`batch + total + sql + elapsed_ms`).`ArrowResponse` 已删除, 不要复活.
- **排序加在分页包装上, 不塞进用户语句**: 表视图把 `order_by` 交给 `query_table`; 语句结果交给
  `paging_query`, 它把 `order by` 拼在包装层
  (`select * from (<用户语句>) ____ order by … limit … offset …`). 这样用户语句自带的 order by /
  聚合不影响表头排序, 计算列也能按输出名引用. `limit: None` 表示"不限行": 语句原样执行、不发 count.
  `SqlFormatter::strip_paging_wrapper` 必须同时剥掉 `order by` 尾巴, 否则导出退化成"只导当前页".
  `crates/app-ui/tests/query_sort.rs` 用真实 DuckDB 钉住"点表头真的换顺序"(去掉传参就会红).
- **渲染零拷贝**: `RecordBatch` 的列直接 `downcast_ref::<StringArray>()` 读, 禁止先转
  `Vec<Vec<String>>`;单元格格式化(Decimal 补零、时间、浮点精度)只对可见行调用.
  默认每页 500 行.
  唯一例外是**列宽测量**: `DataGridDelegate::measure_column` 会采样每列前 64 行, 
  用 `WindowTextSystem::layout_line` 量真实文本宽度(结果缓存在委托里, `set_data` 时清空).
  不要退回「按 Arrow 类型给常数」--`VARCHAR` 里的 `2004-01-23 06:39:30 +08:00`
  会被 170px 截断, 这正是「最右边的数据查看不全」的成因.`tests/query_grid_render.rs`
  的两条用例分别钉住「量得准」与「横向滚得到」.
- **表头是两行: 列名在上、类型在下**(DataGrip 式): `DataGridDelegate::render_th` 把列名和一条
  10.5 px 的弱色类型行堆成两行(`created_time` / `VARCHAR`), 词汇用 DuckDB 的(`Int32` →
  `INTEGER`, `Utf8` → `VARCHAR`, 见 `format::type_label`). 两行必须同时满足两个条件:
  ①`TableView` 要把 `DataTable::header_row_height(HEADER_ROW_HEIGHT)`(46 px, 两行 line box
  加 4 px)传给表格——漏了就只能拿到 body 行高 32, 类型行会被裁掉; ②`measure_column` 要按
  **更宽的那一行**算列宽(不是两行相加). 类型**不进** `Column::name`——无障碍 label、排序键、
  pin 集合与「复制字段名」都要裸名字. 注意 `measure_column` 拿的是**数据列**下标, `render_th`
  拿的是**委托列**下标(差一个 `#` 列). 嵌套类型只显示容器名(`LIST`), 表头没地方放类型表达式.
- **选区是一个矩形 + Ctrl-C 自己实现**: Kit 0.11 的 `DataTable` **只有单选**(行/列/单元格三选一),
  没有区间选择、也没有复制键, 所以多选与剪贴板是本仓库自己做的: `DataGridDelegate` 里一个
  `GridSelection { rows, cols, header }`(委托坐标, 含 `#` 列)同时表达拖选块、整行、整列、整页.
  `header` 只有「点表头」(整列)和「点 `#` 角标」(整页)两个手势置 true: 它**不能**由
  「矩形是否铺满」推出来——拖到最底一行同样是满高但不选表头, 而单行结果里点一格和选中整列
  在坐标上完全一样(用行数推会把 `select count(*)` 的结果复制成「列名 + 数字」). 手势: 单元格内
  按下 = 起点, `on_mouse_move` 只在 `pressed_button == Some(Left)` 时扩张, 行号列 = 整行,
  表头带 = 选列(在表头按下即选中该列, 横向拖到相邻表头 = 多列, Shift 点 = 从上一个锚点扩展,
  从表头往下拖仍保持整列; `#` 角标 = 整页). 表头带既然是选列面, 列序就固定了
  (`TableView` 用 `col_movable(false)`): 同一条横向拖动不能既选列又搬列. 排序只走表头右侧那个
  箭头图标(点列名不排序). **列拖拽禁用无法在无头窗口里验证**——Kit 的列拖动走 GPUI 的 DnD,
  `simulate_mouse_move` 驱动不了(与 `tests/tab_drag.rs` 同因), 改这块要手工冒烟.
  复制时 `copy_rect` 丢掉 `#` 列,
  否则粘贴到表格里会多一列行号; 单格复制原文, 多格按 RFC 4180 逗号分隔(带逗号/引号/换行的字段加引号),
  `header` 为真时首行是列名(`TableData::selection_as_csv(.., include_header)`), 列名同样过 CSV 引号.
  `Ctrl-C` **只能**绑在 Kit 的 `DataTable` key context 上(`lib.rs`): 全局无谓词绑定会盖过
  编辑器自己的 Ctrl-C(与 `Ctrl-Enter` 同一个道理), 所以单元格按下时必须
  `window.focus(table.focus_handle(cx))`, 否则表格没焦点、按键不生效.
  选区底色是**画在文字下面**的(第一个子节点), 与 Kit 自己那层盖在文字上面的覆盖层相反——所以
  Kit 的单元格覆盖层被彻底关掉了(`table_active` / `table_active_border` 全透明, 见 §7.11):
  它还只在「最后一次点过的那一格」上画一个框, 整列/整页选中之后那个孤立的框就成了画面里最刺眼的东西.
  底色是 `theme::selection_fill`(同一支铜色, 浅色 10% / 深色 16% 的薄罩), **没有边框**: 给每次
  点选/框选描 1 px 铜框, 等于在表头带和行线旁边再加一套边, 而底色本身已经说清楚了
  (Excel / DataGrip 也是只上底色). 底色必须**铺满整个单元格**: 它画在单元格的内容盒里, 要用
  `top/bottom(px(-CELL_PAD_Y))`、`left/right(px(-CELL_PAD_X))` 往外长回内边距, 否则一格一块、
  格间露出纸色(这就是「选中时和界面不协调」的根因). 表头底色同样往外铺(左边 8 px, 右边还要盖过
  排序箭头那条道), 由单元格的 `overflow_hidden` 收边; `selection.header` 为真时表头带一起上色,
  一整块从表头带顶端一路到底, 中间不断开.
  右键会把选区挪到指针所在的那一格(已在选区内则保持整块): Kit 原本用 `right_clicked_cell` 画的那圈
  淡框随覆盖层一起没了, 而菜单必须让人看见它要对哪一格动手.
  回归用例: `tests/grid_copy.rs`(真实指针 + 真实按键 + 读剪贴板: 底色铺满/相邻格无缝已挪到
  `grid_selection.rs`, 复制侧钉「表头点选带列名、拖到底不带、单行不带」)与
  `tests/grid_selection.rs`(底色铺满单元格 / 相邻格无缝 / 表头铺满整列 / 右键跟手).
- **错误分类在类型上**: `datasource` 用 `anyhow`, 跨层统一由 `ServiceError::query()` 收敛到
  `Query`;UI 按变体 `match` 渲染, **不要解析错误字符串**.
- **快捷键**: action 用 `gpui_kit::actions!` 定义在 `app_ui/src/lib.rs`, `init()` 里 `cx.bind_keys`.
  根元素上的无谓词绑定优先级高于 `Input` 内部的绑定--`Ctrl-Enter` 靠这一点抢在编辑器换行之前执行, 
  `tests/ctrl_enter.rs` 钉住了该顺序, 别把它挪进编辑器内部.
- **会话只存配置, 不存结果**: `AppSettings.session`(`SessionState`)记数据源与标签, 
  标签用「数据源下标」而不是 `db_id`(后者是运行期编号, 重启会重排).写盘点是打开数据源、
  开关/重排/切换标签、以及 `on_app_quit` / `on_window_closed` 的兜底;启动时
  `AppRoot::restore_session` 先 `normalized()` 再 `retain_existing()`, 缺文件的条目静默剔除.
  恢复出来的非激活标签不立即查询, 交给 `pending_refresh` 在首次选中时补查.
- **侧栏是一棵多源合并树(v2)**: 数据源列表已并入树, 每个文件的根节点就是切换入口.
  `DbTreeView` 持有 `Vec<SourceTree>`, 节点在 `TreeState` 里的 id 是 `db_id + \u{1f} + TreeNode.path`
  (不同库可能有同名表, 直接用 path 会撞);渲染与右键菜单靠 `index: HashMap<view_id,(db_id,DbNode)>` 回查.
  点根 = `activate_source`(切当前源 + 展开), 双击表 = `open_node(db_id, node)`(先激活源再开标签), 
  点标签 = `select_tab` 里把 `db_list.active` 跟着改.**新增的切换入口必须维持这三条的一致性**.
- **侧栏宽度可拖, 并且记得住**: 侧栏与工作区之间是 Kit 的 `h_resizable` 组(`shell-split`), 
  分隔线由 handle 自己画(静止是一条 1 px 细线, 悬停/拖拽变成一根变长变实的药丸 + `col-resize` 光标), 
  因此侧栏**没有** `border_r_1`——再加一条边会和 handle 的线并成 2 px 双线.
  宽度存 `AppSettings.sidebar_width`(默认 272, 即旧的固定值), 松手时 `on_resize` 落盘;
  读回来一律过 `state::clamp_sidebar_width`(200–520, 非有限值回默认), 因为 `settings.json` 是用户会手改的文件.
  `tests/sidebar_split.rs` 用真实指针派发钉住「拖得动 / 拖过头会停 / 松手写盘」; 侧栏宽度变了不要退回写死常量.
- **搜索与过滤是纯数据层**: `SourceTree::filtered` / `count_matches`(根名命中保留整棵, 否则留命中分支), 
  `DbTreeView::rebuild` 只负责摊平成 `TreeItem`.列表头的「N 个数据源 / N 个匹配」来自这两个数.
- **单文件数据源的根节点就是文件**: `SourceTree.openable_root` 存文件自身(`File(ext)`), 双击根打开;
  它的字段(csv / parquet / xlsx 由 `describe_file_columns` 的 `DESCRIBE` 得到)挂在该根节点的 children 上.
  不要为了「有子节点」再造一个同名节点.
- **dash 层级在数据层拍平**: DuckDB 的 datasource 返回 `root → database → schema`, 数据源根已经代表
  那个 database, `SourceTree::new` 会跳过这一层, 否则侧栏出现「G10.duckdb > G10」的重复.
- **数据源 id 必须是自增计数器**(`DbList::new_id`): 支持关闭数据源后, `items.len() + 1`
  会产生重复 id, 标签与表缓存都会指错库.
- **全局动作只有标题栏一份**: 打开 / 新建 / 导入 / 主题都在 `AppRoot::render_title_bar`
  (Kit `TitleBar`); 窗口必须用 `TitleBar::window_options()` 创建, 侧栏及其它位置不要再加入口,
  主题也只保留标题栏那一个开关.
- **更新入口只有标题栏一个**: 右上角 28×28 的 `title-update` 打开 320 px 面板, 七档状态都在这一个面板里;
  不在侧栏 / 菜单加第二个入口, 也不弹全局对话框. `app-service/src/update.rs` 负责 HTTPS 清单、
  minisign 验签与安装器交接(不依赖 gpui), `app-ui/src/update_panel.rs` 只管状态与绘制.
  安装器启动成功才 `persist_session` + `save_settings` 后 `cx.quit()`;起不来就留在"已就绪"并打开所在文件夹.
  自动检查默认关闭(`AppSettings.auto_update`), 开启后启动 30 s 查一次、此后每 24 h;手动检查 30 s 内复用结果,
  失败 10 min 内不自动重试. `UPDATE_PUBKEY` 是编译期常量且已生成本仓库发布密钥;对应私钥只放 CI secret,
  轮换密钥时要同步替换它并重签 `update.rs` 里的发布链路测试夹具. 发布由 `.github/workflows/release.yml`
  在推送 `v*` tag 时完成: NSIS 逐用户安装包 → minisign 签名(签名后用源码里的 `UPDATE_PUBKEY` 反验) →
  `latest.json` → GitHub Release.
- **通知只存运行期**: 错误与结果统一 `state.push_notice(level, message)`, 进 `AppState.notices`
  (新→旧, 最多 50 条); `AppRoot` 的状态观察者负责弹 5 秒底部 toast, 状态栏右侧铃铛打开历史面板.
  不要再调 Kit 的 `window.push_notification`, 也不要把通知写进 session.
- **执行历史是侧栏的第二页(0008)**: 侧栏顶部一个 `数据源 | 历史` 分段(`DbTreeView::panel`,
  切换时按面板重建搜索框换占位符, 输入内容保留). 历史行 44 px 两行: 等宽 SQL 首行(空白折成
  一个空格) + `时间 · 耗时 · 行数`, 失败行用红字「失败」而不是红底; 铜刻线只有一个含义——
  「你正在看的那一行」: 与编辑器当前语句相同的**最新**一条挂 2×18 铜刻线, 预览卡片打开时被点的那一行
  也挂同一根(标记由根视图 `DbTreeView::set_previewed` 下发, 关闭卡片即撤). 手势只读不跑: **单击 = 查看**(浮层显示完整 SQL + 元信息, 可复制,
  Esc/点空白/✕ 关闭), **双击 = 回填**(填当前查询标签; 活动标签是表或没有标签时开新标签).
  执行仍然是显式动作(执行按钮 / Ctrl-Enter)——浏览列表里的双击不该对用户的库执行 SQL.
  列表头 `⋯` 是历史级动作: 清空(二次确认, `confirm_clear_history`)与导出
  `folio_history_<时间戳>.sql` 到**程序所在目录**(`current_exe().parent()`, 成功走
  `StatusLine::Exported`). 预览卡的「复制 SQL」只弹 1.5 s 的底部小胶囊(`copied_sql`), **不进**通知中心.
  预览卡顶边与**被点的那一行**齐平(它的 hover 带上沿), 左缘几乎贴住侧栏分隔线(`left = 侧栏宽 + 2`). 位置不能算: 行在滚动容器里、
  日期头高度不固定, 所以每行包一层 `on_children_prepainted` 报出自己的窗口坐标 `top`, 随 `Preview`
  请求传给根视图, 再夹在工具栏底(112)与视口底之间.
  浮层的写法: 外层 `div().absolute().inset_0()` 自己负责"点空白关闭", 卡片 `cx.stop_propagation()`
  挡住自己的按下事件; **不要**再加一个全屏兄弟 `div` 当背景板——鼠标命中按 z-index 走, 那个兄弟会把
  卡片上的点击先吃掉(按钮点不动、卡片一点就关). 另外, 包一层的普通 `div` 零高度、不是定位祖先,
  卡片会落到窗口外, 所以外层必须也是 `absolute().inset_0()`.
  数据在 `app-service/src/history.rs`: 独立 `folio_execute_history.json`(**程序所在目录**,
  与导出 `.sql` 同一处, 不是 `%APPDATA%`; 上限 500,
  超限丢最旧), **每次执行落地后**写盘(不是退出时), 失败记录保留. 目录只在 `AppState::new`
  里取 `HistoryService::app_dir()`, `with_settings_service`(测试入口)改放设置文件旁边, 否则
  headless 测试会往 `target/debug` 里写; 装到只读目录时保存失败只记日志, 面板当次会话照常可用.
  记录点是 `QueryView` 订阅
  `TableViewEvent::Loaded`(事件带 `elapsed_ms` / `rows`, 失败用墙钟补耗时); SQL 取发起执行时
  捕获的 `last_run`, 不读完成后可能已被改过的编辑器. `QueryView::set_sql` 必须同时写 `Tab.sql`:
  `SqlEditor::set_value` 会先把值标成"已同步", 编辑器的 Change 回调因此跳过, 只改编辑器会让
  session 与铜刻线都停在旧语句.

## 6. 常见改动配方

| 想做什么 | 动哪里 | 注意 |
| --- | --- | --- |
| 加一个数据操作 | `app-service/src/db_service.rs` 加 `async fn` + `Connection` 已有方法 | 参数用 DTO, 返回值别泄漏 `datasource` 私有类型;错误走 `ServiceError` |
| 加一种数据源方言 | `dialect.rs::build_connection` + `datasource/src/dialect/<new>/` 实现 `Connection` | 缓存键已含 dialect, 无需改 `key()` |
| 加视图/标签类型 | `state.rs` 的 `TabKind` + `TabManager` + `app.rs` 的 `TabView` 枚举与分派 | 三处必须同步, 否则标签打开后空白 |
| 加对话框 | `app-ui/src/dialogs/`, 参考 `load_csv.rs`(持久 `Entity` + 校验 + 后台任务 + 成功后回调) | 关闭再打开要保留上次输入, 所以对话框实体挂在 `AppRoot` 上而不是临时 `cx.new` |
| 加快捷键 | `lib.rs` 的 `actions!` + `init()` 的 `bind_keys` + 在根视图 `on_action` 处理 | 先确认不与 Kit 内置绑定冲突 |
| 改配色 | `app-ui/src/theme.rs`, 只改 `light_colors()` / `dark_colors()` | 色值必须逐条抄旧版 `globals.css`, 不做"凭感觉重设计" |
| 改表结构索引/补全 | `app-service/src/sql_completion.rs`(纯函数, 先写测试) | `SchemaMap` 用 `BTreeMap` 是为补全顺序稳定, 别换成 `HashMap` |
| 改导出/CSV 参数 | `export.rs` / `load_csv` 对话框 + `LoadCsvOptions` | 见 3.4, 校验先于执行 |
| 改「上次会话」 | `settings.rs::SessionState`(DTO + 归一化)· `state.rs::session_snapshot`(快照)· `app.rs::restore_session`(恢复) | 三处字段要一起加;下标语义见 §5 |
| 改侧栏树 / 多数据源 | `views/database_tree.rs`(面板、行、搜索、右键)· `tree_data.rs::SourceTree`(过滤与计数)· `app.rs::activate_source / close_source / open_node` | 树里所有节点 id 都带 db_id 前缀, 别退回裸 path |
| 改标题栏 / 全局动作 | `app.rs::render_title_bar` + `folio/src/main.rs` 的 `WindowOptions` | 窗口必须走 `TitleBar::window_options()`(透明标题栏 + `app_owns_titlebar_drag`);标题栏本身是自绘 36 px 行, 只有空白区标 `WindowControlArea::Drag`(标在祖先上会吞掉按钮与窗口按钮的命中) |

## 7. 陷阱清单(都真实踩过)

1. **`use gpui_kit::*` 会遮蔽 `#[test]`**: Kit 导出了 `test` 宏, glob 引入后测试模块编译期递归展开失败.
   测试模块里用显式 `use gpui_kit::{App, Context, ...}`(`theme.rs` 顶部有注释说明).
2. **`hsl()` 必须除以 360**: `theme.rs` 的 `hsl(h, s, l)` 里 `h/360.`.GPUI 的 `hsla` 取 0-1 并把越界值
   clamp 成 1, 漏除会让所有颜色变成 360° 红色.
3. **`blocking_*` 文件对话框在 GPUI 主线程会死锁**: 用 `cx.prompt_for_paths(...)` 拿 oneshot 通道, 
   在 `cx.spawn` 里 `.await` 结果再 `this.update(...)`(`app.rs::pick_source`).
4. **`language("sql")` 不报错也不高亮**: `gpui-kit` 关闭 `tree-sitter-sql` 特性时会静默退化为纯文本.
   改 `Cargo.toml` 特性时保留 `tree-sitter` + `tree-sitter-sql`.
5. **标签拖拽的落点是"目标当前位置"**: `move_tab(id, to)` 语义是"把元素挪到这个下标", 
   目标在右侧时删除会使其前移一位.`state.rs` 的测试锁住该语义, 改之前先读它.
6. **`TableData` 缓存 key 是 `db_id::target`**, 切标签不重查;而 DROP 表 / CSV 重新导入后**没有**
   自动失效逻辑.新增这类操作时必须同时清 `AppState.cache`, 否则用户看到的是旧数据.
7. **分页包装要从导出 SQL 里剥掉**: `SqlFormatter::strip_paging_wrapper` 带 `(?s)`;
   历史上用不带该标志的正则, 多行 SQL 会静默导出外层 select 而不是用户语句.
8. **`QueryResult::total` 不等于 `batch.num_rows()`**: 分页时是满足条件的总行数, UI 分页依赖它.
9. **无头窗口测试只能覆盖"派发顺序"这类东西**: 真实帧交互(拖拽重排等)仍需手工冒烟, 
   按文档 §11.1 逐条确认.
10. **`persist_session` 是按「当前界面快照」回写的**: 在 `db_list` 还空着的时候调用它, 
    会把刚修剪好的会话抹成空.启动恢复阶段修剪缺失文件后要直接 `settings_service.save(...)`, 
    不要走 `persist_session`.
11. **改 `theme.colors` 不会自动更新 `theme.tokens`**: TabBar、按钮等组件读的是 token, 改完颜色必须
    `theme.tokens = ThemeTokens::from(&theme.colors)`; 另外 `ThemeConfig` 的颜色只认十六进制/命名色, 
    写成 `hsl(...)` 会被 `try_parse_color` 静默拒绝并回退到 Kit 默认主题(深色会变成近黑).
    **`list_active` / `selection` 必须是半透明的**: Kit 会把 `list_active` 当底色铺在条目上,
    实色会盖掉内容. 而 `table_active` / `table_active_border` 在本仓库是**全透明**的: Kit 把它画成
    盖在单元格文字**上面**的绝对定位覆盖层, 且只画「最后一次点过的那一格」, 与我们的矩形选区
    天然冲突(锚点格叠出第二层底色 + 整列/整页选中后还留一个孤立的框). 选区真正用的颜色在
    `theme::selection_fill`(铜色 10% / 深色 16% 的薄罩, 无边框), 由 `data_grid` 自绘.
    回归用例: `theme::tests::kit_cell_overlay_is_switched_off`、
    `the_live_tokens_keep_the_kit_overlay_off`(查 `apply()` 之后真正生效的 token)与
    `the_selection_wash_is_a_tint`.
12. **Kit 的 `DataTable` 没有多选、没有 Ctrl-C**: `TableSelection` 只有 `Row/Column/Cell` 三选一,
    也没有区间选择与剪贴板动作, `cell_selectable` 只负责「一格」和它的键盘导航. 多选/复制必须自己
    实现(见 §5 的选区那条); 另外 Kit 的选中单元格是**盖在内容上面**画的, 所以它的那套 token 在本仓库
    是全透明的, 我们自己的选区底色画在文字下面.
13. **`gpui-kit` 0.11 的 `Tab` 有 `icon` 时只画图标**: `label` 会被丢掉, 标签变成无名方块;要文字就不要设 icon.
14. **Windows 10 的焦点蓝边是 DWM 非客户区边框**: GPUI 的 `WM_NCCALCSIZE` 只折叠顶部, 左/右/下仍是系统缩放边框.
    `folio` 在窗口创建后子类化 WndProc: 全边折叠 + 自算 `WM_NCHITTEST` 缩放区, 并把 sizing 的
    `WM_NCLBUTTONDOWN` 转给 `DefWindowProc`(GPUI 会吞掉), 否则窗口没法拖边缩放. `WS_THICKFRAME` 要保留.
    计算客户区必须用 `NCCALCSIZE_PARAMS.rgrc[0]`(进入消息时的拟议新窗口矩形) 并在转调 GPUI 之前读出;
    `GetWindowRect` 此刻仍是**旧**矩形, 用它会让最大化保留旧客户区、还原时又塞进最大化矩形, 表现为"没法全屏".
15. **同一个 DuckDB 文件不能同时有两个活句柄**: `DuckDbConnection::connect()` 每次操作都新开一个句柄,
    DuckDB 对同一文件拒绝第二个(`IO Error ... File is already open in ... (PID)`, 报的还是自己进程的 PID;
    实例缓存只在 open 返回后才登记, 挡不住并发). 会话恢复时"侧栏结构加载"与"激活表查询"并发正是这种情形.
    现由 `DuckDbConnection::op_lock` 串行化同一数据源的每次操作, `DbService::connection` 在缓存锁内完成
    "查 + 建 + 插"(否则同一 key 会拿到两个对象、两把锁). 别把锁挪进 `connect()`, 也别在持锁时再调
    `self.query`(`show_column` 就是为此刻意内联查询的). 回归用例: `app-service/tests/integration_duckdb.rs`
    的 `concurrent_readers_share_one_file`.
16. **Kit 的 `DataTable` 默认会画焦点环**: 条件是「表格有焦点 + 上一次输入是键盘」(`window.last_input_was_keyboard()`),
    画法是在表格外面再贴一圈 `theme.ring` 的 3 px 带子(`styled::focus_ring`), 也就是结果表按一下
    `Ctrl-C` 就整张表外面闪一圈铜色框——看着像动效故障. 结果表的唯一键盘手势就是 Ctrl-C, 而选区矩形
    已经说明了它要对哪里动手, 所以 `TableView::grid()` 统一 `.focus_ring(false)`. 回归用例
    `tests/grid_copy.rs::ctrl_c_does_not_frame_the_table`(焦点环只活在 Kit 自己的 render 里,
    无 id 可查, 所以钉的是那个 flag).

## 8. 文档地图(按需读, 不要通读 1300 行)

| 你要做的事 | 读迁移文档 |
| --- | --- |
| 理解分层与目录 | §4.1 分层、§4.2 目录规划、§4.3 依赖基线 |
| 找某个 Tauri 命令现在叫什么 | §5.2 命令层映射、附录 A 对照速查 |
| 状态管理怎么迁 | §5.3;实现见 `app-ui/src/state.rs` |
| 表格性能/渲染 | §5.5、§8.3 |
| SQL 编辑器(高亮/补全) | §5.6;实现见 `components/sql_editor.rs` |
| 主题色值来源 | §5.7;实现见 `theme.rs` |
| 异步/阻塞/错误类型 | §8.1、§8.1.1、§8.2 |
| 验收标准 | §11.1 功能、§11.2 非功能、§11.3 工程 |
| 风险与回滚 | §9、§10 |

## 9. 当前进度与已知缺口

**已完成**: P0 四项验证、P1(数据源树、表格、分页、排序、列宽、主题)、P2(SQL 编辑与执行、
补全、格式化、导出 CSV/Parquet/XLSX、CSV 分块导入、多标签与拖拽重排)、
会话恢复(重开上次的数据源与标签, SQL 文本一并带回;结果不恢复)、
侧栏 v2(数据源并入树根: 多库结构同屏、搜索跨源、点根切换、X 关库连带标签;
暖纸色 + 铜色刻度的主题令牌)、
标题栏 v4(自绘 36 px 行, 不再用 Kit `TitleBar` 容器: 文字品牌 Folio(无图标)、打开 / 新建 / 导入在左、
主题单入口在右、三个 44×36 贴边方角窗口按钮; 只把空白区标成 `WindowControlArea::Drag`, 否则拖拽祖先会
吃掉按钮与窗口按钮的点击; 去掉 36 px 图标栏;去掉 Windows 焦点蓝边;状态栏右侧通知铃铛 + 5 秒底部 toast;
原型见 `docs/design/0003_titlebar_menu.html`)、
自动更新 0007(标题栏入口 + 320 px 七档面板、HTTPS 清单与 semver 比较、流式下载 + minisign 验签、
安装器交接与退出前落盘、启动 30 s / 每 24 h 的自动检查与失败退避)、
侧栏分隔线可拖动(200–520 px, 松手把宽度写进 `settings.json`, 重启保持)、
执行历史 0008(侧栏 `数据源 | 历史` 分段、44 px 两行行、单击查看/双击回填、失败留痕、
独立 `folio_execute_history.json` 上限 500、每次执行落盘、导出到程序目录).

**未实现(文档已规划, 代码里没有, 别以为是自己漏看)**: 

- `schema_view`(独立 Schema 视图, P3)
- AI 助手面板(旧 Tauri 版有, GPUI 版未移植;`AppSettings.ai` 字段已保留)
- 值查看器 `value_viewer`
- 文件关联 / 双击启动(P4, `FOLIO_OPEN` 已铺好路)
- 打包、签名(P5;自动检查更新已落地, 见 §5, 发布密钥待替换)
- **CI 未配置**: 三平台构建与 lint 全靠本地执行

**已知脏点**: `app-ui` 对 `datasource` 有一处类型级依赖(见 3.1);`datasource` 曾有 11 处历史 clippy 告警, 
已在 P2 收尾时清零--新增告警不要靠 `allow` 压掉, 修掉或用 `#[expect]` 并写明原因.
`tests/tab_drag.rs` 的 2 条拖拽用例被 `#[ignore]`: `drag_to` 通过 `gpui_base::test_support` 的
元素注册表解析目标, 而该表只收录 Kit 自己的组件;主标签条自 0004 起是自绘的普通 `div`
(见 §5), 于是 `registered_paths` 为空, 定位不到.
拖拽语义本身有 `state.rs::move_tab` 的单测兜底, 丢掉的是「真实指针派发」这一层验证.

## 10. 提交与自检

提交信息用 Conventional Commits 前缀(`feat:` / `fix:` / `refactor:` / `chore:` / `style:`), 
正文说清"为什么";迁移相关提交标注阶段号(如 `(P2-6)`), 便于与文档章节对齐.

交付前自检: 

- [ ] `cargo fmt --check` 与 `cargo clippy --workspace --all-targets -- -D warnings` 通过
- [ ] 改动的 crate 单测通过;改了 `app-service` 就至少跑 `cargo test -p app-service`
- [ ] 没有新增 `unwrap()` / `expect()`
- [ ] 没有在主线程 `.await` 数据库调用
- [ ] 没有让 `app-ui` 直接调用 `datasource` 逻辑, 或让 `app-service` 依赖 `gpui`
- [ ] 新模块顶部有中文 `//!` 说明 + 文档章节引用
- [ ] 若改变验收行为, 同步更新 `docs/tauri-to-gpui-migration.md` §11 与本文档 §9
