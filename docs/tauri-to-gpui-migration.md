# Folio(原 Duckling): Tauri → GPUI 迁移方案

> 文档版本: v1.3(2026-12-01, 按 P0 实测修正 `DataTable` / `TextareaState` / 阻塞卸载三处)
> 适用代码基线: `main` @ `36b8abd`(feat: 添加 AI 助手功能)
> 目标技术栈: GPUI + `gpui-kit` **0.11.0**(`gpui-base` 0.11 / `gpui-component` 0.11 / `gpui-kit-assets` 0.11)
> 底层绑定: `gpui-pre =0.3.14`(Zed GPUI 快照, 由 `gpui-kit` 精确锁定)

---

## 0. 阅读指引

| 章节 | 读者 | 说明 |
| --- | --- | --- |
| 第 1 章 | 全体 | 迁移目标、范围与成功判据 |
| 第 2 章 | 开发 / 评审 | 迁移前基线, 所有数字均可对照仓库复核 |
| 第 3 章 | 决策者 | 迁移动机与代价, 决定是否推进 |
| 第 4-5 章 | 开发 | 目标架构与逐项能力映射, 实施依据 |
| 第 6 章 | 项目管理 | 分阶段任务、产出与验收标准 |
| 第 7-9 章 | 开发 | 代码骨架、风险登记、回滚策略 |
| 附录 | 开发 | 命令对照、依赖对照、参考资料 |

**术语约定**

- **Tauri 侧**: 当前 `src-tauri/` + `src/`(React)实现的版本.
- **GPUI 侧**: 迁移后完全由 Rust 实现 UI 的版本.
- **datasource**: 仓库内既有 crate, 负责 DuckDB / Parquet / CSV 数据访问, **本次迁移不改动其职责边界**.
  2026-12-03 从仓库根的 `connector/` 迁入 `crates/datasource/` 并改名为 `datasource`;
  本文其余章节里出现的 `connector` 字样都是这一层(§2 基线描述保留改名前的仓库原貌).
- **Kit**: 指 `gpui-kit` 及其分层 crate(`gpui-base`、`gpui-component`、`gpui-kit-assets`).

---

## 1. 目标与范围

### 1.1 迁移目标

1. **移除 WebView 与前端构建链**: 彻底去掉 React / Vite / Tailwind / Monaco / vtable 等 105 个前端依赖(76 运行 + 29 开发), UI 由 Rust + GPUI 在 GPU 上直接绘制.
2. **消除 IPC 序列化开销**: 当前 `query` 类命令把 Arrow `RecordBatch` 序列化为 IPC 字节(`Vec<u8>`)穿过 IPC 边界, 再由 JS 侧 `tableFromIPC` 反序列化.迁移后 `RecordBatch` 在进程内直接交给表格组件渲染, 去掉一次编解码.
3. **保持功能对等**: 数据浏览、SQL 编辑、导出、AI 助手、文件关联、主题切换、多标签页等功能在迁移后不减少.
4. **统一语言与类型系统**: 数据层、UI 层、命令层全部为 Rust, 错误类型与数据模型只定义一次.

### 1.2 范围内

- `src/` 全量前端代码(123 个文件、15,215 行 TS/TSX/CSS)由 Rust 重写.
- `src-tauri/src/` 的 14 个 `#[tauri::command]`(450 行 Rust)改造为进程内服务层.
- `tauri.conf.json`、`capabilities/app.json`、`build.rs` 描述的能力改由平台代码直接实现.
- 构建、打包、自动更新链路重建.

### 1.3 范围外(本次不做)

| 项目 | 说明 |
| --- | --- |
| `connector/` 内部实现 | 1,604 行数据访问代码保持原样, 仅补充少量 `pub` 可见性与必要适配 |
| `duckdb` / `arrow` / `parquet` 版本升级 | 迁移期锁定现有版本, 避免双重变更 |
| 新增数据库方言(MySQL / PostgreSQL 等) | 属于功能演进, 不进入迁移范围 |
| 移动端 / Web 端(wasm) | Kit 支持 wasm, 但本项目为桌面工具, 暂不规划 |
| 插件系统 / 脚本扩展 | `gpui-shell` 能力暂不引入 |
| **转置视图 / 交叉表** | vtable 专属能力, **产品决定删除**, 不迁移、不自建等价实现(见 §5.5) |

### 1.4 成功判据

| 编号 | 判据 | 验证方式 |
| --- | --- | --- |
| AC-1 | 打开 `.duckdb` / 文件夹 / `parquet` / `csv`, 树形结构与表格数据与 Tauri 版一致 | 同一批测试数据双版本比对 |
| AC-2 | 10 万行结果集滚动帧率 ≥ 60 FPS, 无白屏 | GPUI 内置 profiler 采样 |
| AC-3 | SQL 编辑器支持中文输入法(IME)与语法高亮 | 手工验收(Windows 微软拼音、macOS 拼音) |
| AC-4 | 导出 CSV / Parquet / XLSX 产物与 Tauri 版逐字节可接受差异 | 产物 diff |
| AC-5 | 安装包体积与冷启动时间不劣于 Tauri 版 | 打包产物测量 |
| AC-6 | 主题(明/暗)切换、跟随系统正常 | 手工验收 |
| AC-7 | 双击 `.duckdb` 文件可启动并加载 | 安装后验收 |

---

## 2. 现状基线

### 2.1 仓库与构建

```
duckling2/
├── Cargo.toml              # workspace: members = ["src-tauri", "connector"]
├── package.json            # 105 个前端依赖(76 运行 + 29 开发)
├── vite.config.ts          # 前端构建(含 tree-sitter wasm 拷贝)
├── index.html              # WebView 入口
├── src/                    # React 前端, 123 文件 / 15,215 行
├── src-tauri/              # Tauri 壳, 450 行 Rust
│   ├── Cargo.toml          # tauri 2.10 + 8 个插件
│   ├── tauri.conf.json     # 窗口/打包/更新/文件关联
│   ├── capabilities/app.json
│   ├── build.rs            # tauri_build::build()
│   └── src/{main.rs, cmd.rs, api.rs}
└── connector/              # 数据访问层, 1,604 行 Rust
```

### 2.2 Rust 侧现状

**`src-tauri/src/main.rs`(148 行)** 承担了应用装配职责: 

- 窗口与菜单: `MenuBuilder` / `SubmenuBuilder` / `CheckMenuItem`, 菜单项 `open-file`、`open-directory`、`exit`、`Toggle`、`Help`.
- 插件注册: `clipboard-manager`、`dialog`、`shell`、`process`、`window-state`、`store`、`log`、`updater`.
- 启动参数解析: `std::env::args()` 中识别 `file://` URL 与裸路径, 写入 `OpenedFiles(Mutex<Option<Vec<String>>>)` 状态.
- 前端命令注册: 14 个命令(见 §5.2).
- 事件循环: `RunEvent::Opened` 处理 macOS 文件打开事件.

**`src-tauri/src/cmd.rs`(248 行)** 是命令层核心: 

- `get_dialect(DialectPayload) -> Option<Box<dyn Connection>>` 按 `dialect` 字符串(`folder` / `file` / `duckdb`)构造连接.
- 每个命令体为「构造连接 → 调用 `connector` trait 方法 → 包装 `ArrowResponse`」.
- `export` 内含一条正则剥离分页包装: `select * from \((.*?)\) ____ limit 500 offset 0`.

**`src-tauri/src/api.rs`(54 行)** 定义 `ArrowResponse`: 

```rust
pub struct ArrowResponse {
  pub total: usize,
  pub data: Vec<u8>,          // Arrow IPC 序列化后的字节
  pub titles: Option<Vec<Title>>,
  pub sql: Option<String>,
  pub code: i32,              // 0 = 成功, 401 = 失败
  pub message: String,
  pub elapsed: Option<u128>,
}
```

> **关键观察**: `data` 为 `Vec<u8>` 完全是为了跨 IPC 传输.GPUI 侧可以直接持有 `RecordBatch`, 此结构体应作为「边界适配层」被淘汰, 而非照搬.

**`crates/datasource/src/dialect/mod.rs`(184 行)** 定义统一抽象: 

```rust
#[async_trait]
pub trait Connection: Sync + Send {
  async fn get_db(&self) -> Result<TreeNode>;
  async fn query(&self, sql: &str, limit: usize, offset: usize) -> Result<RawArrowData>;
  async fn paging_query(&self, sql: &str, limit: Option<usize>, offset: Option<usize>) -> Result<RawArrowData>;
  async fn query_table(&self, table: &str, limit: usize, offset: usize, where_: &str, order_by: &str) -> Result<RawArrowData>;
  async fn show_schema(&self, schema: &str) -> Result<RawArrowData>;
  async fn show_column(&self, schema: Option<&str>, table: &str) -> Result<RawArrowData>;
  async fn all_columns(&self) -> Result<Vec<Metadata>>;
  async fn drop_table(&self, schema: Option<&str>, table: &str) -> Result<String>;
  async fn table_row_count(&self, table: &str, where_: &str) -> Result<usize>;
  async fn export(&self, sql: &str, file: &str, format: &str, separator: Option<&str>) -> Result<()>;
  async fn find(&self, value: &str, path: &str) -> Result<RawArrowData>;
  // ...
}
```

实现方: `DuckDbConnection`(154 行)、`FolderConnection`(283 行)、`FileConnection`(57 行).

### 2.3 前端侧现状

| 模块 | 文件数 | 行数 | 技术 |
| --- | --- | --- | --- |
| `src/components/ui/` | 29 | 3,129 | shadcn/ui(new-york 风格, Radix 原语) |
| `src/components/custom/` | 13 | 1,021 | 基于 `@headless-tree/react` 等自建 |
| `src/components/views/` | 6 | 864 | 数据视图(Table / Query / Schema / ValueViewer) |
| `src/components/tables/` | 3 | 597 | `@visactor/vtable` Canvas 表格 |
| `src/components/editor/` | 5 | 520 | Monaco 封装与补全注册 |
| `src/stores/` | 10 | 1,093 | jotai + zustand + `idb-keyval` 持久化 |
| `src/pages/` | 20 | 3,159 | 页面、侧边栏、对话框、设置 |
| `src/sql/` + `src/languages/` | 5 | 2,154 | Monaco 的 DuckDB 语法、补全与高亮定义 |
| `src/ast/` | 2 | 448 | `web-tree-sitter` SQL 解析 |
| 其他 | 30 | ~1,000 | 主题、工具、AI、Hook、入口 |

**状态管理现状(混合栈)**: 

- `zustand` + `persist` + `createComputed` 管业务状态(`dbList`、`tabs`、`dataset`、`notifications`).
- `jotai` + `atomWithStore`(`jotai-zustand`)做桥接, 以 `focusAtom` / `splitAtom` 派生子 atom.
- 持久化介质是浏览器 **IndexedDB**(`idb-keyval`), 键名 `dbListStore`.**这是 WebView 专属实现, 迁移后必须换成文件持久化.**

**表格现状**: `CanvasTable.tsx`(445 行)封装 `@visactor/vtable`, 已实现虚拟滚动、左右冻结列(pin)、列宽拖拽、右键菜单(复制字段名 / 复制选区 / 复制为 CSV)、行号列、单元格类型格式化(Decimal 补零、Date/Timestamp 按 `dayjs` 格式化、Float 精度).

> 现有代码另有转置(`transpose`)与交叉表(`cross`)两个视图开关, **产品决定在本次迁移中删除, 不做等价实现**, 详见 §5.5.

**编辑器现状**: `MonacoEditor.tsx` + `shiki`(`vitesse-light` / `vitesse-dark`)+ 自定义补全(`useRegister.tsx`)+ `web-tree-sitter` 做 SQL 结构分析(`src/ast/analyze.ts`, 412 行).

**AI 助手现状**: `src/ai/index.ts` 通过 `fetch` 直连 GLM / Qwen 的 OpenAI 兼容端点(`{baseUrl}/chat/completions`), 配置存于 `setting` store.

### 2.4 运行时能力依赖

`capabilities/app.json` 声明了 24 项权限, 可归为 9 类能力: 

| 能力 | Tauri 插件 | 使用位置 |
| --- | --- | --- |
| 剪贴板(文本/图像) | `clipboard-manager` | `CanvasTable` 复制、`AiPanel` 复制代码 |
| 文件/文件夹选择 | `dialog` | 打开目录、导出、加载 CSV |
| 外部链接打开 | `shell` | 帮助链接 |
| 进程重启/退出 | `process` | 更新后重启 |
| 窗口尺寸记忆 | `window-state` | 启动恢复 |
| 键值存储 | `store` | 设置持久化 |
| 日志 | `log` | 写入 `LogDir/db.log`, 同时镜像到 Webview 控制台 |
| 自动更新 | `updater` | `latest.json` 端点 + minisign 公钥 |
| 文件关联 | `bundle.fileAssociations` | `.duckdb`、`.parquet` |

---

## 3. 迁移决策

### 3.1 预期收益

| 维度 | 迁移前(Tauri) | 迁移后(GPUI) |
| --- | --- | --- |
| UI 渲染 | 系统 WebView(Windows: WebView2 / macOS: WKWebView / Linux: WebKitGTK) | GPUI + GPU(wgpu) |
| 语言栈 | Rust + TypeScript | 仅 Rust |
| 数据通路 | `RecordBatch` → Arrow IPC → `Vec<u8>` → JS 反序列化 | `RecordBatch` 进程内直接引用 |
| 大表渲染 | vtable Canvas 自绘 | Kit `Table` 虚拟行/列 |
| 运行依赖 | 需 WebView2 运行时(Windows) | 无额外运行时 |
| 安装包 | 含 WebView2 引导与前端产物 | 单一可执行文件 |

### 3.2 代价与风险(决策前必读)

1. **UI 代码 100% 重写**: 15,215 行前端无法复用, 只能「看行为重写」, 不能「翻译代码」.
2. **`gpui-kit` 处于 1.0 之前**: 本项目基线为 `0.11.0`(2026-11-23 发布).截至编写时该系列 16 个版本中有 6 个 breaking, `gpui-component` 34 个版本中有 10 个 breaking;0.6 → 0.7 曾更改窗口入口 API(`cx.open_window` → `gpui_kit::open_window` + 强约束 `Root`).**必须用 `=0.11.0` 精确锁定并在 `Cargo.lock` 中固化.**
3. **打包链路需自建**: Tauri 内置的 MSI/NSIS/DMG/AppImage 打包与签名、更新清单生成全部失效, 需改用 `cargo-bundle` / `cargo-wix` / 平台脚本自行实现.
4. **编辑器能力需自建**: Monaco 的补全、悬停、诊断在 Kit 中为 `InputState::CodeEditor` + tree-sitter 高亮, **补全 provider 与 LSP 客户端需自行实现**(`src/languages/duckdb/duckdb.ts` 1,048 行 + `src/sql/duckdb/duckdb.ts` 1,007 行的补全数据需移植为 Rust 数据).
5. **中文输入法(IME)风险为最高优先级**: GPUI 的 IME 支持在各平台成熟度不一, SQL 编辑器与搜索框是必经路径, **必须在 P0 阶段做最小验证, 验证不通过则整体重新评估**.
6. **团队技能切换**: 现有 TS 经验无法直接迁移, GPUI 的 `Entity` / `Context` / `Window` 生命周期模型有学习曲线.

### 3.3 决策建议

**建议按「分层迁移、双轨并存」推进**: 

- `connector` 作为唯一数据层完全保留, 它是本次迁移的**稳定锚点**, 保证数据行为不变.
- 新增 `gpui-app` crate 与 `src-tauri` 并行存在, 通过 feature 或独立二进制切换, **不删除 Tauri 版**, 直到 AC-1 ~ AC-7 全部通过.
- 先做只读浏览(覆盖 80% 使用场景), 再补写入、导出、AI、系统集成.

---

## 4. 目标架构

### 4.1 分层

```
┌──────────────────────────────────────────────────┐
│  folio(bin)                             │
│  main.rs: application() → init(cx) → open_window │
└───────────────────────┬──────────────────────────┘
                        │
┌───────────────────────▼──────────────────────────┐
│  ui 层(crates/app-ui)                            │
│  views / widgets / theme / keymap / actions       │
│  依赖: gpui-kit(component + base)                │
└───────────────────────┬──────────────────────────┘
                        │ 持有 Entity / 调用 service
┌───────────────────────▼──────────────────────────┐
│  service 层(crates/app-service)                  │
│  DbService / ExportService / SettingsService      │
│  把「命令」改为「方法」, 返回 Result<RecordBatch>  │
└───────────────────────┬──────────────────────────┘
                        │
┌───────────────────────▼──────────────────────────┐
│  datasource(crates/datasource)   │
│  dialect::{duckdb, folder, file} · writer · utils │
└──────────────────────────────────────────────────┘
```

**关键约束**

- `ui` 层**不得**直接依赖 `connector`, 只能通过 `app-service` 暴露的 DTO 交互.这保证 UI 可以独立做快照测试(Kit 提供 headless window 测试).
- `app-service` 层**不得**依赖 `gpui`, 保持可单元测试.
- `ArrowResponse` 在迁移中**被移除**: 它在 Tauri 侧存在的唯一理由是跨 IPC 传输, 迁移后由 `RecordBatch + total + sql + elapsed` 的结构体替代.

### 4.2 目录规划

```
duckling2/
├── Cargo.toml                    # workspace 增加新成员
├── crates/
│   ├── app-service/              # 新增: 命令层改造
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── dialect.rs        # 迁移 get_dialect + DialectPayload
│   │       ├── db_service.rs     # 迁移 14 个命令
│   │       ├── export.rs
│   │       ├── settings.rs       # 替代 tauri-plugin-store
│   │       └── error.rs          # 统一错误类型
│   ├── app-ui/                   # 新增: GPUI 视图层
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs            # init(cx) 汇总
│   │       ├── theme.rs          # 替代 globals.css 变量
│   │       ├── actions.rs        # 全局 action 定义
│   │       ├── keymap.rs
│   │       ├── app.rs            # 根视图: TitleBar + Sidebar + Main + StatusBar
│   │       ├── views/
│   │       │   ├── database_tree.rs
│   │       │   ├── table_view.rs
│   │       │   ├── query_view.rs
│   │       │   ├── schema_view.rs
│   │       │   ├── value_viewer.rs
│   │       │   └── ai_panel.rs
│   │       ├── components/
│   │       │   ├── data_table.rs     # 替代 CanvasTable
│   │       │   ├── sql_editor.rs     # 替代 MonacoEditor
│   │       │   ├── page_tabs.rs
│   │       │   ├── status_bar.rs
│   │       │   └── ...
│   │       └── dialogs/
│   │           ├── database.rs
│   │           ├── export.rs
│   │           ├── load_csv.rs
│   │           └── settings.rs
│   └── folio/            # 新增: 二进制入口
│       ├── Cargo.toml
│       ├── build.rs              # 生成 Windows 资源 / 图标
│       └── src/main.rs
│   └── datasource/               # 既有数据层, 原名 connector
│       ├── Cargo.toml
│       └── src/
│           ├── dialect/{duckdb, folder, file}/
│           ├── types.rs
│           ├── writer.rs
│           └── utils.rs
├── src-tauri/                    # 保留至 P5 结束
└── src/                          # 保留至 P5 结束
```

### 4.3 依赖基线

**选定版本: `gpui-kit` 0.11.0**(2026-11-23 发布).这是本项目的技术基线, 所有示例代码、组件名与初始化顺序均以该版本为准.

```toml
# crates/folio/Cargo.toml
[package]
name = "folio"
version = "0.1.0"
edition = "2024"

[dependencies]
gpui-kit = { version = "=0.11.0", features = ["component", "assets", "decimal"] }
anyhow = { workspace = true }
log = { workspace = true }
env_logger = "0.11"
arrow = { workspace = true }
app-service = { path = "../app-service" }
app-ui = { path = "../app-ui" }
```

#### 4.3.1 `gpui-kit` 0.11.0 的实际依赖拓扑

`gpui-kit` 本身只有 629 行, 是纯门面 crate, 真正的工作由它锁定的同级 crate 与 GPUI 快照承担.核对 crates.io 元数据得到的依赖关系: 

| 依赖 | 版本约束 | 说明 |
| --- | --- | --- |
| `gpui-base` | `0.11` | 无样式行为层(交互、状态、基础设施) |
| `gpui-component` | `0.11` | 带样式组件层(60+ 组件) |
| `gpui-kit-assets` | `0.11` | 默认资源(Lucide 图标集、字体) |
| `gpui-pre` | `=0.3.14` | GPUI 快照, **精确锁定** |
| `gpui-pre-macros` | `=0.3.14` | 快照配套宏 |
| `gpui-pre-platform` | `=0.3.14` | 平台后端(`font-kit` / `wayland` / `runtime_shaders`) |
| `gpui-pre-web` | `=0.3.14` | wasm 后端(本项目不启用) |

> **关键含义**: `gpui-pre` 系列是 Zed 的 GPUI **快照**, 不是稳定版.`gpui-kit` 用 `=` 把它钉死, 因此**不能单独升级 `gpui`**, 否则会出现两组不兼容的快照同时存在.所有 GPUI 层的类型也都要从 `gpui_kit::*` 引入, 不要在 `Cargo.toml` 里另加 `gpui` 依赖.

#### 4.3.2 版本策略

| 事项 | 要求 |
| --- | --- |
| 版本写法 | 必须用 `=0.11.0` 精确锁定, 不用 `^0.11` |
| 升级节奏 | 每次升级单独 PR, 禁止与业务改动混提 |
| 升级验证 | `cargo fmt` + `cargo clippy` + UI 快照测试(`test-support`)+ 手工冒烟 |
| 上游跟踪 | 关注 [gpui-kit releases](https://github.com/longbridge/gpui-kit/releases), 其 `breaking` 标记需逐条比对 |

**为什么必须锁死**: `gpui-kit` 自 2026-09-03 首发至 0.11.0 共 16 个版本, 其中 **6 个标记为 breaking**;`gpui-component` 34 个版本中 **10 个 breaking**.0.6 → 0.7 就曾把窗口入口从 `cx.open_window(...)` + 手动包 `Root` 改为 `gpui_kit::open_window(...)` 并强制挂载 Base `Root`.这类改动会直接打断编译, 必须由升级 PR 统一处理.

#### 4.3.3 版本演进参考

| 版本 | 发布日期 | 备注 |
| --- | --- | --- |
| 0.11.0 | 2026-11-23 | **本项目基线** |
| 0.12.0 | 2026-11-30 | 晚于基线 7 天发布, 未纳入本方案 |

> **说明**: 编写本文档时 crates.io 上 `gpui-kit` 的最新版本为 0.12.0.本项目按团队决定以 0.11.0 为基线, 原因是 0.11 已包含本方案所需的全部能力(`table` / `tree` / `dock` / `CodeEditor` / `notification`), 且社区示例与文档更充分.若后续决定采用 0.12, 需重新核对 §5.4 的组件清单与 §7 的代码骨架, 并重跑 P0 全部验证项.

**tree-sitter 语法(SQL 高亮)**

```toml
# crates/app-ui/Cargo.toml 片段
[dependencies]
gpui-kit = { version = "=0.11.0", features = [
  "component",
  "assets",
  "decimal",
  "tree-sitter",
  "tree-sitter-sql",
] }
```

> `decimal` 特性让 `gpui-component` 支持 `rust_decimal::Decimal` 的直接渲染, 与 `connector` 中已有的 `rust_decimal` 依赖(`workspace.dependencies`)对齐, 可省掉一层字符串转换.

---

## 5. 能力映射

### 5.1 运行时能力映射

| 当前实现 | 目标实现 | 迁移要点 |
| --- | --- | --- |
| `tauri::Builder::default()` | `gpui_kit::application().with_assets(assets::Assets).run(...)` | 必须先调用 `gpui_kit::init(cx)` 再开窗 |
| `app.manage(State)` | `cx.new(...)` 创建 `Entity<T>`, 存入根视图字段或 `Global` | 无全局 DI 容器, 靠 `Entity` 句柄传递 |
| `WindowBuilder`(`tauri.conf.json` 窗口配置) | `WindowOptions { title, window_bounds, .. }` | 默认尺寸 1000×800 需显式设置 |
| `MenuBuilder` / `SubmenuBuilder` | `gpui-component::menu` + `AppMenuBar`, 或 `native_menu` | 自定义菜单用 `menu` 模块;系统菜单用 `native_menu` |
| `CheckMenuItem` | 菜单项携带 `checked` 状态, 操作后 `cx.notify()` | 状态驱动, 非控件自持 |
| `app.on_menu_event` | `action` 体系 + `KeyBinding` | 从「事件 id 字符串匹配」改为「强类型 `Action`」 |
| `tauri_plugin_clipboard_manager` | `cx.write_to_clipboard(ClipboardItem::new_string(...))` | GPUI 内建, 无需插件 |
| `tauri_plugin_dialog`(`blocking_pick_folder`) | `gpui-component` 的文件选择 / `rfd` crate | **注意**: `blocking_*` 在 GPUI 主线程会死锁, 必须用异步回调 |
| `tauri_plugin_shell`(`open`) | `open` crate 或平台 API | 仅用于打开外部链接 |
| `tauri_plugin_process`(`restart`) | 自行实现: `std::process::Command` 重启子进程 | 更新后重启逻辑需重写 |
| `tauri_plugin_window_state` | 自定义: 窗口几何写入设置文件, 启动时读回 | 无现成插件, 约 80 行 |
| `tauri_plugin_store` | `app_service::settings`: `serde_json` 写 `dirs::config_dir()/folio/settings.json` | **IndexedDB 不可用**, 键值存储改为 JSON 文件 |
| `tauri_plugin_log`(`LogDir` + `Webview` target) | `env_logger` + `tracing-appender` 写文件 | Webview target 随 WebView 一起消失 |
| `tauri_plugin_updater` | `gpui-updater-pre` / 自建检查器 | 需重新生成签名密钥对与清单 |
| `bundle.fileAssociations` | Windows 注册表 + macOS `Info.plist`(`CFBundleDocumentTypes`) | 打包脚本负责注入 |
| `RunEvent::Opened`(macOS) | `Application::on_open_urls` 等价回调 | 平台差异需分别处理 |
| `std::env::args()` 解析 | 保留 `main.rs` 中现有实现 | 逻辑可原样迁移, `url` 依赖已在 workspace |

### 5.2 命令层映射

14 个命令的归属与签名变化: 

| # | 当前命令 | 参数 | 返回 | 目标方法 | 变化 |
| --- | --- | --- | --- | --- | --- |
| 1 | `query` | `sql, limit, offset, dialect` | `ArrowResponse` | `DbService::query` | 返回 `QueryResult { batch, total, sql, elapsed }` |
| 2 | `paging_query` | 同上 | `ArrowResponse` | `DbService::paging_query` | 同上 |
| 3 | `query_table` | `table, limit, offset, orderBy, where, dialect` | `ArrowResponse` | `DbService::query_table` | 去除 `#[allow(non_snake_case)]`, 统一 `snake_case` |
| 4 | `table_row_count` | `table, condition, dialect` | `usize` | `DbService::table_row_count` | 无 |
| 5 | `export` | `sql, file, format, separator, dialect` | `()` | `DbService::export` | 正则剥离逻辑迁入 service |
| 6 | `opened_files` | `State<OpenedFiles>` | `Vec<String>` | `AppState::opened_files` | 改为 `Entity` 字段读取 |
| 7 | `get_db` | `dialect` | `TreeNode` | `DbService::get_db` | 无 |
| 8 | `show_schema` | `schema, dialect` | `ArrowResponse` | `DbService::show_schema` | 同 #1 |
| 9 | `show_column` | `schema, table, dialect` | `ArrowResponse` | `DbService::show_column` | 同 #1 |
| 10 | `drop_table` | `schema, table, dialect` | `String` | `DbService::drop_table` | 无 |
| 11 | `format_sql` | `sql` | `String` | `SqlFormatter::format`(纯函数) | 无 |
| 12 | `find` | `value, path, dialect` | `ArrowResponse` | `DbService::find` | 同 #1 |
| 13 | `all_columns` | `dialect` | `Vec<Metadata>` | `DbService::all_columns` | 无 |
| 14 | `load_csv` | `path, quote, table_name, all_varchar, chunk_size` | `String` | `DbService::load_csv` | 无 |

**改造示例**(`cmd.rs` → `app-service/src/db_service.rs`): 

```rust
// 迁移前: tauri 命令 + IPC 序列化
#[tauri::command]
pub async fn query(
  sql: String,
  limit: usize,
  offset: usize,
  dialect: DialectPayload,
) -> Result<ArrowResponse, String> {
  let d = get_dialect(dialect.clone()).await.ok_or_else(|| dialect_err(&dialect.dialect))?;
  let start = Instant::now();
  let res = d.query(&sql, limit, offset).await;
  Ok(ArrowResponse::from_raw_data(res, Some(start.elapsed().as_millis())))
}

// 迁移后: 普通异步方法, 返回强类型错误 + 原始 RecordBatch
pub struct QueryResult {
  pub batch: RecordBatch,
  pub total: usize,
  pub sql: Option<String>,
  pub elapsed_ms: u128,
}

impl DbService {
  pub async fn query(
    &self,
    sql: String,
    limit: usize,
    offset: usize,
    dialect: DialectPayload,
  ) -> Result<QueryResult> {
    let conn = self.connection(&dialect)?;       // 缓存连接, 见 §8.3
    let start = Instant::now();
    let raw = conn.query(&sql, limit, offset).await?;
    Ok(QueryResult {
      batch: raw.batch,
      total: raw.total,
      sql: raw.sql,
      elapsed_ms: start.elapsed().as_millis(),
    })
  }
}
```

**`api.rs` 的处置**: `ArrowResponse` 与 `from_raw_data` 整体删除.错误码 `code: 401` 改为 `thiserror` 枚举, UI 层通过 `match` 分支渲染不同错误态.

### 5.3 状态管理映射

| 当前(TS) | 目标(GPUI) | 说明 |
| --- | --- | --- |
| `create(() => ({...}))`(zustand) | `cx.new(\|cx\| MyView::new(cx))` 返回 `Entity<MyView>` | 状态即视图结构体字段 |
| `set((s) => ({ ...s, x }))` | 直接改字段 + `cx.notify()` | 无 reducer, 无不可变快照 |
| `useAtomValue(atom)` | `view.read(cx).field` 或 `entity.read(cx)` | `Entity` 句柄可跨视图共享 |
| `focusAtom` / `splitAtom` | 拆成独立 `Entity`, 或派生方法 | 建议按域拆 `Entity`, 避免巨型结构体 |
| `createComputed`(`dbMap` / `tableMap`) | `impl DbList { fn db_map(&self) -> HashMap<&str, &Db> }` | 按需计算, 或加缓存字段 |
| `createJSONStorage(persist)` | `app_service::settings` 读写 JSON 文件 | 落盘时机: `on_app_quit` / 变更防抖 |
| `idb-keyval`(IndexedDB) | 同上, **无浏览器存储可用** | 首次启动需迁移旧数据(见 §9.2) |
| `atomStore.sub(...)` 全局副作用 | `cx.observe(&entity, ...)` | 订阅式, 需 `Subscription` 句柄保活 |
| `useState` / `useEffect` | 结构体字段 + `cx.on_next_frame` / `cx.spawn` | `spawn` 返回 `Task<T>`, drop 即取消 |

**建议的 `Entity` 划分**(对应现有 10 个 store 文件): 

```rust
pub struct AppState {
  pub db_list: Entity<DbList>,        // ← stores/dbList.ts
  pub tabs: Entity<TabManager>,       // ← stores/tabs.ts
  pub settings: Entity<Settings>,      // ← stores/setting.ts
  pub notifications: Entity<Notifications>, // ← stores/notifications.ts
}

pub struct DbList {
  pub items: Vec<DatabaseEntry>,
  pub active_id: Option<SharedString>,
}

pub struct TabManager {
  pub tabs: Vec<Tab>,
  pub active_id: Option<TabId>,
}

// 每个数据视图自持分页/排序状态
pub struct TableViewState {
  db_id: String,
  table_name: String,
  page: usize,
  per_page: usize,
  total: usize,
  order_by: Option<OrderBy>,
  where_sql: String,
  batch: Option<RecordBatch>,
  loading: bool,
}
```

### 5.4 UI 组件映射

`src/components/ui/` 29 个 shadcn 组件 → Kit 组件: 

| 当前(shadcn / Radix) | 目标(gpui-component) | 备注 |
| --- | --- | --- |
| `button.tsx` | `button::Button` | `variant` → `.primary()` / `.ghost()` / `.danger()` |
| `input.tsx` | `input::Input` + `InputState` | 受控: 状态在 `Entity<InputState>` |
| `select.tsx` | `select::Select` / `combobox::Combobox` | 可搜索用 `Combobox` |
| `checkbox.tsx` | `checkbox::Checkbox` | `on_change` 回传 |
| `switch.tsx` | `switch::Switch` | 同上 |
| `label.tsx` | `label::Label` | - |
| `dialog.tsx` | `dialog::Dialog` + `WindowExt::open_dialog` | 由 `Root` 承载 |
| `alert-dialog.tsx` | `alert::Alert` 或 `dialog` + 按钮行 | 删除确认 |
| `sheet.tsx` | `sheet::Sheet` | 侧滑面板 |
| `dropdown-menu.tsx` | `menu::PopupMenu` | - |
| `context-menu.tsx` | `menu::PopupMenu`(右键触发) | - |
| `tooltip.tsx` / `hover-card.tsx` | `tooltip::Tooltip` / `hover_card::HoverCard` | - |
| `tabs.tsx` | `tab::TabBar` + `tab::Tab` | - |
| `accordion.tsx` | `accordion::Accordion` | - |
| `progress.tsx` | `progress::Progress` | - |
| `skeleton.tsx` | `skeleton::Skeleton` | - |
| `separator.tsx` | `separator::Separator` | - |
| `scroll-area.tsx` | `scroll::Scrollable` | - |
| `resizable.tsx` | `resizable::{h_resizable, v_resizable, ResizablePanel}` | - |
| `table.tsx`(简单表格) | `table::Table` | - |
| `pagination.tsx` | `pagination::Pagination` | - |
| `toast.tsx` / `sonner.tsx` / `toaster.tsx` | `notification::Notification` | 现 `notifications` store 的历史列表需自建 |
| `sidebar.tsx`(724 行) | `sidebar::Sidebar` + 自建布局 | 现版本是 shadcn 侧边栏, 逻辑复杂, **需重点重写** |
| `card.tsx` | `group_box::GroupBox` 或 `v_flex` + 样式 | - |
| `form.tsx`(react-hook-form + zod) | 自建 `FormState` + 校验函数 | **无对应组件**, 见 §8.4 |
| `toggle.tsx` | `switch` / `button` 的 selected 态 | - |
| `Icons.tsx`(lucide-react + tabler) | `gpui_kit_assets::IconName`(Lucide 全集) | 图标名映射表见 §8.5 |

`src/components/custom/` 13 个自建组件: 

| 当前 | 目标 | 说明 |
| --- | --- | --- |
| `TreeView.tsx`(366 行, headless-tree) | `tree::Tree` | 展开/折叠/搜索/拖拽排序需核对 API |
| `pagination.tsx`(119 行) | `pagination::Pagination` | - |
| `Dialog.tsx` / `use-dialog.tsx` | `WindowExt::open_dialog` | 命令式弹窗改为 `cx` 上调用 |
| `hidden.tsx` | `.when_some()` / `.invisible()` | 条件渲染 |
| `search.tsx` | `InputState` + 防抖 | - |
| `siderbar-nav.tsx` | 自建(图标按钮列) | - |
| `tabs.tsx` | `tab` 模块 | - |
| `button.tsx` / `tooltip.tsx` / `context-menu.tsx` / `dropdown-menu.tsx` | 同 §5.4 主表 | 属薄封装, 直接替换 |

### 5.5 数据表格(重点)

> **P0 实测修正(2026-12-01)**: 本节原写的 `table::Table` 是**无虚拟滚动的静态表格**
> (源码注释原文: *"a simple, stateless, composable table without virtual scrolling or
> column management"*).10 万行场景必须用 **`table::DataTable` + `TableDelegate`**.
> 下表列名已按实际组件修正.详见 `docs/p0-report.md` §3.1.

`CanvasTable.tsx` 的 10 项能力对照(目标组件: `DataTable`): 

| 能力 | 当前实现 | Kit `DataTable` | 处置 |
| --- | --- | --- | --- |
| 虚拟滚动(行) | vtable 内建 | ✅ 支持 | 直接使用 |
| 虚拟滚动(列) | vtable 内建 | ✅ 支持 | 直接使用 |
| 固定列(左/右 pin) | `frozenColCount` / `rightFrozenColCount` | ✅ 支持 | 状态驱动 |
| 列宽拖拽 | `dragHeader: true` | ✅ 支持 | - |
| 排序 | `sort: true` | ✅ 支持 | 需接回 `orderBy` 状态 |
| 单元格/区域选择 | vtable 内建 | ✅ 支持 | 复制逻辑重写 |
| 右键菜单 | `contextMenuItems` 回调 | ✅ 支持 | 4 个菜单项需重写 |
| 行号列 | `rowSeriesNumber` | ✅ 支持 | - |
| 类型格式化(Decimal / Date / Float 精度) | `fieldFormat` 回调 + `dayjs` | 需自建 | **用 `chrono` 替换 `dayjs`**, Decimal 补零逻辑照搬 |
| 空值灰显 | `style` 回调 | 需自建 | - |

**删除项: 转置视图与交叉表**

现有 `CanvasTable.tsx` 支持两个由 vtable 内建、Kit 无对应实现的视图开关: 

| 功能 | 现状实现 | 决定 |
| --- | --- | --- |
| 转置视图 `transpose` | vtable `transpose: true`, 整表行列互换 | **删除** |
| 交叉表 `cross` | vtable `highlightMode: 'cross'`, 高亮整行 + 整列 | **删除** |

处理要求: 

1. **不迁移、不自建**: 不为这两项功能编写「转置数据源」层或自定义高亮实现.
2. **UI 入口一并移除**: `DataViewToolbar.tsx` 中对应的两个切换按钮(约第 89-95 行)不重建到新工具栏.
3. **状态字段不进入新模型**: `stores/dataset.ts` 中的 `transpose` / `cross` 字段(含 `setTranspose` / `setCross` 两个 action)不搬到 `TableViewState`.
4. **不保留降级路径**: 不设「后续再补」的待办, 避免在 P3/P4 被重新提起.

> **由此产生的影响**: 本方案原先记录的「唯一明确的功能回退点」随之消失--迁移后表格能力是 Tauri 版的子集, 但子集边界由产品显式划定, 而非技术能力不足导致.风险登记中原 R3 相应关闭(见 §9).

**`DataTable` 的实现代价(P0 实测补充)**

`DataTable` 是「状态 + 委托」模式, 写起来比声明式表格重, 但不难: 

```rust
// 1) 实现委托: 告诉表格有多少行列、怎样渲染单元格
impl TableDelegate for MyDelegate {
  fn columns_count(&self, _: &App) -> usize { n }
  fn rows_count(&self, _: &App) -> usize { m }
  fn column(&self, ix: usize, _: &App) -> Column { Column::new(key, name) }
  fn render_td(&mut self, r: usize, c: usize, _: &mut Window, cx: &mut Context<TableState<Self>>)
    -> impl IntoElement { ... }
}

// 2) 建 state 并渲染
let state = cx.new(|cx| TableState::new(delegate, window, cx).cell_selectable(true));
div().child(DataTable::new(&state))
```

已验证的能力与对应开关: `cell_selectable(true)`、`col_resizable(true)`、`col_movable(true)`、
`Column::fixed_left()/fixed_right()`(pin)、`Column::sortable()`、`Context::context_menu`(右键)、
`TableState::row_header(true)`(行号列).转置与交叉表按上文决定删除.

> **工期影响**: P1-5 由 6 人日调整为 **7 人日**(增加委托层实现与单元格格式化).

### 5.6 SQL 编辑器(重点)

| 能力 | 当前 | 目标 | 处置 |
| --- | --- | --- | --- |
| 文本编辑 + 撤销 | Monaco | `EditorState`(代码编辑器模式) | 直接替换 |
| 语法高亮 | shiki(`vitesse-light/dark`) | tree-sitter + Kit 主题 `SyntaxColors` | 需把 shiki 主题色映射到 Kit 的语法色板 |
| 行号 | Monaco 内建 | `CodeEditor` 模式支持 | - |
| 代码折叠 | Monaco 内建 | `CodeEditor` 支持(tree-sitter) | 需 `tree-sitter-sql` |
| 自动补全 | `useRegister.tsx` + `duckdb.ts` 2,154 行 | **需自建** provider | 补全数据转为 Rust 静态表 |
| 悬停提示 | Monaco 内建 | 已移除 | **需求变更**: 编辑器不再安装 `HoverProvider`, 见下 |
| SQL 格式化 | `sqlformat` crate(后端) | 保持不变 | 无变化 |
| SQL 结构分析 | `web-tree-sitter` + `analyze.ts`(412 行) | `tree_sitter::Parser` 原生 | **性能提升**: 去掉 wasm 边界 |

**三种输入态的区分(P0 实测确认)**

0.11.0 把输入拆成三个模式标记, **方法集互不相同, 用错会编译失败**: 

| 类型 | 别名 | 适用 | 渲染组件 |
| --- | --- | --- | --- |
| `InputState` | `InputBaseState<InputMode>` | 单行输入(where / order by / 搜索) | `input::Input` |
| `TextareaState` | `InputBaseState<TextareaMode>` | 多行纯文本(CSV 参数、AI 提问) | `input::Textarea` |
| `EditorState` | `InputBaseState<EditorMode>` | 代码编辑(SQL 编辑器) | `input::Editor` |

`SingleLineEditor.tsx`(159 行)→ `InputState`;SQL 编辑器 → `EditorState`, 配合 `tree-sitter-sql`.

**悬停提示(已移除)**

P2 曾按本文档实现过 `HoverProvider`(列类型、表列清单、函数、关键字四类内容,
`app_service::sql_completion::hover` 纯函数).后续按需求变更**整体删除**:
`sql_editor.rs` 不再给 `lsp_mut().hover_provider` 赋值, `sql_completion/hover.rs`
与 `HoverInfo` / `HoverKind` 一并移除.

如果将来要恢复, 注意 `EditorState` 已自带 150ms 防抖、弹层定位、符号下划线与
移出取消, **不要再自己挂 `on_mouse_move`** 做防抖, 只需提供 `HoverProvider` 内容源.

**`Ctrl-Enter` 的派发路径(P2 用无头窗口实测确认)**

这里存在一个很容易判断错的地方, 值得写清楚: 

- `gpui-base` 在 `Input` 上下文里把 `ctrl-enter`(macOS 为 `cmd-enter`)
  绑定成 `Enter { secondary: true }`;
- `app_ui::init` 又把同一个键绑成 `RunQuery`(视图根元素上的 `on_action`).

直觉会认为「更具体的 `Input` 绑定会覆盖根元素的动作」, 但 **不是**.
`keymap::resolve_bindings_for_input` 会把**所有**匹配的绑定按上下文深度
降序返回;`RunQuery` 没有上下文谓词, `binding_enabled` 直接返回
`contexts.len()`(最深), 因此它排在 `Enter` 前面.`window.rs` 逐条派发, 
`RunQuery` 执行完即消费按键, 编辑器连 `InputEvent::PressEnter` 都发不出来.

结论: **执行动作只挂在视图根上就够了, 不要额外订阅编辑器的 `PressEnter`**
--那样写看起来更「精确」, 实际是永远不触发的死代码(作者最初按错误推理
加过订阅, 被下面的测试判否后已删除).

回归测试: `crates/app-ui/tests/ctrl_enter.rs`, 用 `gpui_kit::test` 的
无头窗口真实派发键位, 断言 `RunQuery` 计数 1、`secondary PressEnter` 计数 0.
需要在 `Cargo.toml` 的 `[dev-dependencies]` 打开 `test-support` 特性.

**`TabBar::last_empty_space` 的隐藏前提(P2 实测修正)**

`TabBar` 只在设置了 `suffix` 或 `menu` 时才渲染 `last_empty_space`
(`tab_bar.rs` 里 `has_suffix_or_menu.then(...)`).本项目的标签栏两者都
没设, 塞进 `last_empty_space` 的「拖到末尾」落点会被**静默丢弃**--元素
存在、编译通过、运行时却永远收不到 `on_drop`.

因此拖拽重排的末尾落点放在 `TabBar` 外侧: 标签栏 `flex_1`, 右侧留一个
带 `id` 的占位块挂 `drag_over` / `on_drop`.任何依赖 `last_empty_space` 的
布局都要先确认这两项的设置情况.

### 5.7 主题与样式

**现状**: `src/app/globals.css`(213 行)以 CSS 变量定义设计令牌, Tailwind v4 `@theme` 映射为工具类;`src/styles.css`(94 行)补充滚动条与细节.

**目标**: Kit 的 `Theme` + `ThemeColor`.映射关系: 

```css
/* 现状: CSS 变量 */
--background: ...;   --foreground: ...;
--card: ...;         --card-foreground: ...;
--primary: ...;      --primary-foreground: ...;
--muted: ...;        --muted-foreground: ...;
--border: ...;       --input: ...;      --ring: ...;
--radius: ...;
```

```rust
// 目标: Theme 令牌(gpui-component::theme)
Theme::global_mut(cx).colors = ThemeColor {
  background: hsla(...),
  foreground: hsla(...),
  primary: hsla(...),
  // ...
};
```

**实施要点**

1. 先从 Tauri 版 `globals.css` 的 `:root` / `.dark` 中导出实际色值, 生成两份 Rust 常量(`light_theme()` / `dark_theme()`), **不要凭感觉配色**.
2. 现有 `tableFontFamily` / `main_fontFamily` 设置项映射到 `Theme.font_family` 与表格的 `font_family`.
3. 明暗切换: `Theme::global_mut(cx).mode = ThemeMode::Dark` + `cx.refresh_windows()`.
4. 跟随系统: 监听平台外观变更事件(Windows 注册表 / macOS `NSAppearance`), Kit 的 `Theme::sync_system_appearance` 若可用优先使用.
5. 圆角: `--radius` 单值 → Kit 的 `radius` 令牌(`sm/md/lg` 派生).

### 5.8 打包与分发

| 项目 | Tauri 方案 | GPUI 方案 |
| --- | --- | --- |
| Windows 安装包 | `tauri build` → NSIS / MSI | `cargo wix` 或 `cargo-bundle`, 或 Inno Setup 脚本 |
| macOS | `.app` + `.dmg` | `cargo-bundle` → `.app`, `create-dmg` 制作 |
| Linux | `.deb` / `.AppImage` | `cargo-deb` / `appimagetool` |
| 代码签名 | Tauri 内置 | 平台工具链(`signtool` / `codesign` / `notarytool`) |
| 自动更新 | `tauri-plugin-updater` + `latest.json` + minisign | `gpui-updater-pre`, 或自建: HTTP 拉清单 → 校验签名 → 替换二进制 → 重启 |
| 文件关联 | `bundle.fileAssociations` 自动注入 | Windows: 安装器写 `HKCU\Software\Classes\.duckdb`;macOS: `Info.plist` 的 `CFBundleDocumentTypes` |
| 图标 | `src-tauri/icons/*` | `build.rs` 用 `winres` 生成 `.rc`;macOS 用 `iconutil` |
| 环境依赖 | 需 WebView2 | 无(DuckDB 需 VC++ 运行时, 与现状一致) |

**注意**: 现有 `build.rs` 中 `cargo:rustc-link-search=./libduckdb`(非 bundled 构建)需一并迁移到新 crate 的 `build.rs`.

---

## 6. 分阶段实施计划

> 工时为人日粗估, 含自测, 不含评审与返工;1 人全职投入为基准.

### P0: 可行性验证(Spike)- 3 人日

**目标**: 在投入大量重写前, 验证 4 个高风险点.

| 任务 | 产出 | 验收 |
| --- | --- | --- |
| P0-1 建立 `folio` 骨架, 依赖 `gpui-kit =0.11.0` | 可运行的空窗口 | `cargo run` 出窗口 |
| P0-2 验证 `RecordBatch` 渲染 10 万行 | 最小表格 demo | 滚动 ≥ 60 FPS |
| P0-3 **验证中文输入法**(`InputState` + 微软拼音) | 可输入中文的输入框 | 候选词框位置正确、上屏正常 |
| P0-4 验证 DuckDB 在 GPUI 事件循环下的异步查询 | 查询按钮 + 结果 | 不阻塞 UI 线程 |

> **决策点 D1**: P0-3 若不通过且无可行 workaround, **暂停迁移**, 回到 Tauri 继续演进.

### P1: 只读浏览(核心可用)- 26 人日

| 任务 | 对应现有文件 | 人日 |
| --- | --- | --- |
| P1-1 `app-service`: 迁移 `get_dialect` + 7 个只读命令 | `cmd.rs` | 4 |
| P1-2 `app-service::settings`: JSON 文件持久化 | `stores/indexdb.ts` + `setting.ts` | 2 |
| P1-3 根视图布局: ASide + Sidebar + Content + StatusBar | `Home.tsx`、`Layout.tsx` | 3 |
| P1-4 数据库树(含搜索、展开/折叠、右键菜单) | `TreeView.tsx`、`sidebar/index.tsx` | 5 |
| P1-5 数据表格(`DataTable` + `TableDelegate`: 虚拟滚动、pin、排序、格式化、右键复制;**不含转置/交叉表**) | `CanvasTable.tsx` | 7 |
| P1-6 表格视图(分页、工具栏、单元格值查看器) | `TableView.tsx`、`DataViewToolbar.tsx`、`ValueViewer.tsx` | 3 |
| P1-7 主题(明/暗 + 跟随系统) | `globals.css`、`theme-provider.tsx` | 2 |

**验收**: AC-1、AC-6 通过;能用 GPUI 版打开 `.duckdb` 与文件夹并浏览数据.

### P2: SQL 编辑与写入 - 22 人日

| 任务 | 对应现有文件 | 人日 | 状态 |
| --- | --- | --- | --- |
| P2-1 SQL 编辑器(`InputState::CodeEditor` + tree-sitter-sql 高亮) | `MonacoEditor.tsx`、`init-theme.ts` | 5 | 已完成 |
| P2-2 补全 provider(DuckDB 关键字/函数/表名) | `useRegister.tsx`、`duckdb.ts` ×2 | 6 | 已完成 |
| P2-3 查询视图(执行、错误展示、结果表格复用) | `QueryView.tsx` | 3 | 已完成 |
| P2-4 导出(CSV / Parquet / XLSX, 含分隔符选择) | `ExportFileDialog.tsx`、`writer.rs` 调用 | 3 | 已完成 |
| P2-5 CSV 加载(分块、引号、全 VARCHAR 选项) | `LoadCsvDialog.tsx`、`csv.rs` 调用 | 3 | 已完成 |
| P2-6 多标签页(新建/关闭/切换/拖拽重排) | `PageTabs.tsx`、`tabs.ts` | 2 | 已完成 |

**落地位置**

| 能力 | 代码 |
| --- | --- |
| SQL 编辑器 / 补全 | `crates/app-ui/src/components/sql_editor.rs`、`crates/app-service/src/sql_completion{,/data}.rs` |
| 查询视图、`Ctrl-Enter` 执行 | `crates/app-ui/src/views/query_view.rs` |
| 导出对话框 + 三种格式 | `crates/app-ui/src/views/table_view.rs`、`crates/app-service/src/export.rs` |
| CSV 导入 | `crates/app-ui/src/dialogs/load_csv.rs`、`app-service::DbService::load_csv` |
| 标签栏 + 拖拽重排 | `crates/app-ui/src/app.rs`、`crates/app-ui/src/state.rs`(`TabManager::move_tab`) |

**验收**: AC-3、AC-4 通过.

**P2 的工程门禁**(§11.3 前两项)已实际执行: 

```bash
cargo clippy --workspace --all-targets -- -D warnings   # 通过
cargo fmt --check                                       # 通过(2 空格 / 100 列)
cargo test --workspace                                  # 119 passed
```

> `clippy -D warnings` 之前会先在 `connector` 上失败 11 处(`trim_end_matches`
> 手写字符比较、多余的 `&`、可合并的 `if`、无意义的 `enumerate` 等).
> 这些都是迁移期遗留、与 P2 功能无关的噪音, 已一并清理--否则 §11.3 的
> 门禁在本仓库根本无法执行.

**P2 的集成测试**(`crates/app-service/tests/`)

| 文件 | 覆盖 |
| --- | --- |
| `integration_duckdb.rs` | 结构树 / 查询 / 分页 / 排序过滤(P1 既有);**新增** CSV 导出(自定义分隔符、分页包装剥离)、Parquet(读回行数与列数)、XLSX(OOXML zip 容器)、CSV 分块导入(25 行切 3 块后行数不丢不重)、不切块导入、`all_varchar` 强制文本类型 |
| `probe_export.rs` | 失败路径: 无扩展名/未知格式/多字符分隔符必须报错且不留半个产物;空分隔符回落默认值而不是 panic;CSV 路径不存在、空表名、多字符引号在启动后台任务前同步报错 |

> `probe_export.rs` 的文件名沿用 P2 期间的临时探针名.它现在是一组正式的
> 失败路径回归测试, `Cargo.toml` 未为其单独声明 `[[test]]`, 因此可执行
> 文件名不变.

**仍未覆盖的验收项**: AC-3(中文输入法)与 AC-4(产物与 Tauri 版逐字节
比对)都需要人工/双版本比对, 自动化测试只能证明「产物可被 DuckDB 读回且
行列数正确」.

### P3: 增强功能 - 15 人日

| 任务 | 对应现有文件 | 人日 |
| --- | --- | --- |
| P3-1 AI 助手面板(流式响应、Markdown 渲染、历史) | `AiPanel.tsx`、`ai/index.ts` | 6 |
| P3-2 设置页(AI 配置、字体、精度、CSV 参数) | `AppSetting.tsx`(577 行) | 5 |
| P3-3 收藏 / 历史 / 通知中心 | `Favorite.tsx`、`notifications.ts` | 3 |
| P3-4 Schema 视图(数据库/表/列级联浏览) | `SchemaView.tsx` | 1 |

> AI 面板的 Markdown 渲染用 Kit 的 `content` 模块(原生 Markdown), 无需引入 JS 渲染器.

### P4: 系统集成 - 12 人日

| 任务 | 人日 |
| --- | --- |
| P4-1 应用菜单 + 快捷键(强类型 `Action` + `KeyBinding`) | 3 |
| P4-2 窗口几何记忆 | 1 |
| P4-3 文件关联(安装器 + 启动参数 → 打开) | 3 |
| P4-4 剪贴板(文本 / 图像 / 复制为 CSV) | 1 |
| P4-5 自动更新(清单 + 签名校验 + 重启) | 4 |

**验收**: AC-7 通过.

### P5: 打包与收尾 - 10 人日

| 任务 | 人日 |
| --- | --- |
| P5-1 三平台打包脚本 + 图标 | 4 |
| P5-2 性能基线与优化(AC-2、AC-5) | 3 |
| ~~P5-3 删除 `src-tauri/` 与 `src/`, 更新 README~~ **已完成**: Tauri 侧与 WebView 前端已整体移除 | - |
| P5-4 回归测试 + 内部试用 | 2 |

**合计**: 约 **88 人日**(P0 3 + P1 26 + P2 22 + P3 15 + P4 12 + P5 10).

---

## 7. 代码骨架

### 7.1 入口

```rust
// crates/folio/src/main.rs
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use app_ui::AppRoot;
use gpui_kit::*;

fn main() {
  env_logger::init();

  gpui_kit::application()
    .with_assets(gpui_kit::assets::Assets)
    .run(|cx| {
      // 必须在打开任何窗口之前调用
      app_ui::init(cx);

      let bounds = WindowBounds::Windowed(Bounds::centered(None, size(px(1000.), px(800.)), cx));
      gpui_kit::open_window(
        WindowOptions {
          titlebar: Some(TitlebarOptions {
            title: Some("Folio".into()),
            ..Default::default()
          }),
          window_bounds: Some(bounds),
          ..Default::default()
        },
        cx,
        |_, cx| cx.new(|cx| AppRoot::new(cx)),
      )
      .expect("failed to open window");
    });
}
```

### 7.2 根视图

```rust
// crates/app-ui/src/app.rs
use gpui_kit::prelude::*;

pub struct AppRoot {
  state: Entity<AppState>,
  sidebar: Entity<SidebarView>,
  main: Entity<MainView>,
  status_bar: Entity<StatusBar>,
}

impl AppRoot {
  pub fn new(cx: &mut Context<Self>) -> Self {
    let state = cx.new(|cx| AppState::load(cx));
    Self {
      sidebar: cx.new(|cx| SidebarView::new(state.clone(), cx)),
      main: cx.new(|cx| MainView::new(state.clone(), cx)),
      status_bar: cx.new(|cx| StatusBar::new(state.clone(), cx)),
      state,
    }
  }
}

impl Render for AppRoot {
  fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
    v_flex()
      .size_full()
      .child(
        h_flex()
          .flex_1()
          .min_h_0()
          .child(div().w(px(36.)).h_full().border_r_1().child(SideRail::new(self.state.clone())))
          .child(self.sidebar.clone())
          .child(self.main.clone()),
      )
      .child(self.status_bar.clone())
  }
}
```

### 7.3 异步查询 + 状态更新

```rust
// crates/app-ui/src/views/table_view.rs
impl TableViewState {
  fn refresh(&mut self, cx: &mut Context<Self>) {
    if self.loading { return; }
    self.loading = true;
    cx.notify();

    let service = self.service.clone();
    let (db_id, table, page, per_page) = (
      self.db_id.clone(), self.table_name.clone(), self.page, self.per_page,
    );
    let where_sql = self.where_sql.clone();
    let order_by = self.order_by.clone();

    cx.spawn(async move |this, cx| {
      let result = service
        .query_table(&table, per_page, (page - 1) * per_page, &where_sql, &order_by, &db_id)
        .await;

      let _ = this.update(cx, |state, cx| {
        state.loading = false;
        match result {
          Ok(res) => {
            state.total = res.total;
            state.batch = Some(res.batch);
            state.elapsed_ms = res.elapsed_ms;
            state.error = None;
          }
          Err(err) => state.error = Some(err.to_string()),
        }
        cx.notify();
      });
    })
    .detach();
  }
}
```

### 7.4 强类型 Action(替代菜单字符串事件)

```rust
// crates/app-ui/src/actions.rs
use gpui_kit::*;

#[derive(Clone, PartialEq, Action)]
#[action(namespace = folio)]
pub struct OpenFile;

#[derive(Clone, PartialEq, Action)]
#[action(namespace = folio)]
pub struct OpenDirectory;

#[derive(Clone, PartialEq, Action)]
#[action(namespace = folio)]
pub struct Quit;

// crates/app-ui/src/lib.rs
pub fn init(cx: &mut App) {
  gpui_kit::init(cx);
  theme::install(cx);

  cx.bind_keys([
    KeyBinding::new("ctrl-o", OpenFile, None),
    KeyBinding::new("ctrl-shift-o", OpenDirectory, None),
    #[cfg(target_os = "macos")]
    KeyBinding::new("cmd-q", Quit, None),
    #[cfg(not(target_os = "macos"))]
    KeyBinding::new("alt-f4", Quit, None),
  ]);
}
```

---

## 8. 关键实现细节

### 8.1 连接生命周期

**现状问题**: `get_dialect()` 每次命令调用都新建连接.`DuckDbConnection` 打开的是数据库文件, 重复打开有开销, 且内存库(`:memory:`)每次新建会丢数据.

**迁移要求**: 在 `DbService` 内维护连接缓存: 

```rust
pub struct DbService {
  conns: Mutex<HashMap<ConnectionKey, Arc<dyn Connection>>>,
}

#[derive(Hash, Eq, PartialEq, Clone)]
pub struct ConnectionKey {
  dialect: String,
  path: Option<String>,
  cwd: Option<String>,
}
```

> 这是**行为修正**而非纯迁移, 需在 P1 阶段与产品确认 `:memory:` 语义(当前 `duckdb` 不传 `path` 时默认 `:memory:`, 若每次新建则每次都是空库).

#### 8.1.1 阻塞调用的卸载(P0 实测确认的硬约束)

`connector` 的 `Connection` trait 方法虽然标了 `async fn`, 但 `DuckDbConnection` 内部是**纯同步**的: 

```rust
async fn query(&self, sql: &str, _limit: usize, _offset: usize) -> Result<RawArrowData> {
  let (titles, batch) = self.connect()?.query(sql)?;   // 没有任何 .await
```

在 Tauri 里这没问题(命令跑在 tokio 线程池), 但在 GPUI 里**必须显式卸载**, 否则 UI 冻结.

实测(200 万行, 16ms 心跳): 

| 执行方式 | 耗时 | 查询期间心跳 |
| --- | --- | --- |
| `background_executor().spawn(...)` | 366ms | **+12**(UI 正常) |
| 主线程直接执行 | 300ms | **+0**(UI 卡死) |

因此 `DbService` 的所有数据方法统一包一层: 

```rust
impl DbService {
  async fn run_blocking<T, F>(&self, cx: &App, f: F) -> Result<T>
  where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
  {
    cx.background_executor().spawn(async move { f() }).await
  }
}
```

**不要在 `ui` 层直接 `.await` `connector` 的方法.** 这一层封装必须在 P1-1 就位, 否则后续每个命令都会重复踩坑.

### 8.2 错误类型

```rust
// crates/app-service/src/error.rs
#[derive(Debug, thiserror::Error)]
pub enum ServiceError {
  #[error("不支持的数据源类型: {0}")]
  UnsupportedDialect(String),
  #[error("查询失败: {0}")]
  Query(String),
  #[error("导出失败: {0}")]
  Export(String),
  #[error("文件读写失败: {0}")]
  Io(#[from] std::io::Error),
  #[error("序列化失败: {0}")]
  Serde(#[from] serde_json::Error),
}
```

UI 层按变体渲染不同提示, 替代现有 `code: 401` + `message` 的字符串判定.

### 8.3 大结果集的渲染

- `RecordBatch` 到表格的行访问应为**零拷贝**: 使用 `batch.column(i).as_any().downcast_ref::<StringArray>()` 直接读取, 不要先转 `Vec<Vec<String>>`.
- 单元格格式化(Decimal 补零、时间格式化)走惰性函数, 只对可见行调用.
- 分页上限沿用 `per_page = 500` 默认值.

### 8.4 表单校验

`src/components/ui/form.tsx`(165 行)基于 `react-hook-form` + `zod`.GPUI 无对应库, 建议: 

- 定义 `trait Validate { fn validate(&self) -> Vec<FieldError>; }`.
- 每个对话框自持 `Entity<XxxFormState>`, `Save` 按钮的 `disabled` 由 `form.read(cx).errors().is_empty()` 驱动.
- 校验时机: 失焦 + 提交前, 与现状一致.

### 8.5 图标映射

`lucide-react` 的图标名与 Kit 的 `IconName` 变体名需逐项核对.建议做法: 

1. 从现有代码中提取全部使用到的图标名(`grep -o "from 'lucide-react'"` 反查导入).
2. 生成对照表(约 40-60 个).
3. 缺失的图标用 `icon_named!` 宏或直接把 SVG 放入 assets 目录.

### 8.6 旧数据迁移

现有用户数据存在 **IndexedDB**(`dbListStore` / 设置), 迁移后不可访问.方案: 

- P1 阶段: GPUI 版首次启动时, 若检测到 Tauri 版配置目录存在 `WebView2` 数据, 提示「请先在旧版本中导出配置」.
- 提供一次性导出: Tauri 版(保留期间)增加「导出配置为 JSON」按钮, GPUI 版提供「导入配置」.
- **不要**尝试解析 IndexedDB 的 LevelDB 文件(格式脆弱, 收益低).

---

## 9. 风险登记

| ID | 风险 | 概率 | 影响 | 应对 |
| --- | --- | --- | --- | --- |
| R1 | 中文输入法在 GPUI 下不可用或候选框错位 | 中 | 致命 | P0-3 先验证;不通过则暂停 |
| R2 | `gpui-kit` 次版本升级破坏 API | 高 | 中 | 锁定 `=0.11.0`;升级走独立 PR + 快照测试(0.11 自身即为 6 个 breaking 版本之一) |
| ~~R3~~ | ~~表格转置/交叉表能力回退~~ | - | - | **已关闭**: 两项功能由产品决定删除, 不存在回退问题(§5.5) |
| R4 | 打包/签名/更新链路工期超预期 | 中 | 中 | P5 前先做一次 Windows 打包预演 |
| R5 | SQL 补全需从 2,154 行 TS 移植 | 高 | 中 | 先做关键字+函数级补全, 表名补全放 P3 |
| R6 | 团队 GPUI 熟练度不足 | 中 | 中 | P0 阶段做内部技术分享;`Entity`/`Context` 模型重点讲 |
| R7 | Linux 字体与渲染差异 | 低 | 低 | 明确 Linux 为二级支持平台 |
| R8 | 编译时间与二进制体积增加 | 中 | 低 | `profile.release` 已设 `lto`/`opt-level="s"`, 沿用 |
| R9 | 双轨期同步成本 | 中 | 中 | Tauri 版进入维护模式, 只修 bug 不加功能 |
| R10 | 中文输入法候选框不跟随光标 | 中 | 致命 | P0-3 待人工验证;不通过则按 D1 暂停 |
| R11 | 本机帧调度退化导致性能无法判定 | 高 | 中 | 本机 `DwmGetCompositionTimingInfo` 失败(虚拟显示适配器);需在干净物理机/macOS 复测 AC-2 |

---

## 10. 回滚策略

1. **分支隔离**: 迁移在 `feat/gpui-migration` 分支进行, `main` 保持可发布.
2. **共存期**: `crates/folio` 与 `src-tauri` 并行存在, 两条构建链互不干扰(workspace 同时包含两者).
3. **回滚触发条件**(任一满足即暂停并评估): 
   - P0-3 输入法验证失败且无 workaround.
   - P1 结束时 AC-1 未通过.
   - 累计投入超过 40 人日后, 性能仍不达 AC-2.
4. **回滚动作**: 删除 `crates/` 新增目录与 workspace 成员声明, `main` 不受影响.

---

## 11. 验收清单

### 11.1 功能

- [ ] 打开 `.duckdb` 文件, 树形结构完整(库 / Schema / 表 / 列)
- [ ] 打开文件夹, 列出 `parquet` / `csv` 文件
- [ ] 打开单个 `parquet` / `csv` 文件
- [ ] 表格: 滚动、pin 列、排序、列宽、右键复制、类型格式化;表头两行显示「列名 / 字段类型」(如 `created_time` / `VARCHAR`)
- [ ] 选区与复制: 拖选多格 / Shift 扩选 / 点行号选整行 / 点表头选整列 / 点 `#` 角标选整页;
      `Ctrl-C` 单格取原文、多格按逗号分隔 CSV(不含行号列, 含逗号的值加引号)
- [ ] 转置/交叉表入口已移除: 工具栏无对应按钮, 表格右键菜单无相关项
- [ ] 分页: 翻页、每页条数切换、总数正确
- [ ] SQL 编辑: 高亮、补全、格式化、执行、错误提示(P2 已接线;悬停提示已移除;待手工验收)
- [ ] SQL 执行快捷键 `Ctrl-Enter`(P2 已接线, 待手工验收)
- [ ] 导出: CSV(自定义分隔符)/ Parquet / XLSX(产物正确性有集成测试;与 Tauri 版的逐字节比对待人工)
- [ ] CSV 加载: 分块导入、引号配置(分块后行数有集成测试)
- [ ] 多标签页: 新建、关闭、切换、拖拽重排(拖拽交互待手工验收)
- [ ] 侧栏与工作区之间的分隔线可左右拖动(200–520 px), 松手后宽度写进设置并在重启后保持
- [ ] AI 助手: 配置、对话、流式输出、复制代码
- [ ] 设置: AI、字体、精度、CSV 参数, 重启后保持
- [ ] 主题: 明/暗切换、跟随系统
- [ ] 窗口: 自绘标题栏(P3 壳层, 见 `docs/design/0002_titlebar.html`)的拖拽、双击最大化、最小化/最大化/关闭正常, 四边无系统焦点蓝边且可拖边缩放
- [ ] 通知: 打开 / 查询 / 导入 / 导出的错误进入底部 toast, 5 秒后收进状态栏铃铛;面板可清空
- [ ] 双击文件启动并加载

### 11.2 非功能

- [ ] 10 万行滚动 ≥ 60 FPS
- [ ] 冷启动 ≤ Tauri 版
- [ ] 安装包 ≤ Tauri 版
- [ ] 中文输入法正常(Windows / macOS)
- [ ] 高 DPI 屏幕 UI 不模糊
- [ ] 内存占用无持续增长(连续翻页 200 次)

### 11.3 工程

- [x] `cargo clippy --workspace --all-targets -- -D warnings` 通过(P2 收尾时执行;此前在 `connector` 上有 11 处历史告警)
- [x] `cargo fmt --check` 通过(沿用根目录 `rustfmt.toml`: 2 空格缩进、100 列)
- [x] `app-service` 有单元测试(不依赖 `gpui`): 50 条 lib 测试 + 24 条集成测试
- [x] 关键视图有 Kit 的无头窗口测试(已引入 `test-support`;`crates/app-ui/tests/ctrl_enter.rs` 验证键位派发顺序)
- [ ] CI 覆盖三平台构建(尚未配置)

> **已验证的部分**: `app-ui` 有 45 条不依赖窗口的单元测试(状态机、
> 格式化、树过滤、补全的纯函数部分、`move_tab` 的索引语义).
> 需要真实帧的交互(拖拽重排、`Ctrl-Enter` 派发)只能靠
> 手工冒烟--`cargo run` 启窗后按 §11.1 逐条确认.

---

## 附录 A: 命令对照速查

| Tauri command | GPUI 方法 | 返回类型变化 |
| --- | --- | --- |
| `query` | `DbService::query` | `ArrowResponse` → `QueryResult` |
| `paging_query` | `DbService::paging_query` | 同上 |
| `query_table` | `DbService::query_table` | 同上 |
| `table_row_count` | `DbService::table_row_count` | 不变 |
| `export` | `DbService::export` | 不变 |
| `opened_files` | `AppState::opened_files` | 不变 |
| `get_db` | `DbService::get_db` | 不变 |
| `show_schema` | `DbService::show_schema` | `ArrowResponse` → `QueryResult` |
| `show_column` | `DbService::show_column` | 同上 |
| `drop_table` | `DbService::drop_table` | 不变 |
| `format_sql` | `SqlFormatter::format` | 不变 |
| `find` | `DbService::find` | `ArrowResponse` → `QueryResult` |
| `all_columns` | `DbService::all_columns` | 不变 |
| `load_csv` | `DbService::load_csv` | 不变 |

## 附录 B: 依赖对照

**移除**(前端, 共 105 个包, 仅列主要类别)

- 框架: `react`、`react-dom`、`react-router-dom`
- 状态: `jotai`(含 `jotai-optics`、`jotai-zustand`、`jotai-scope`)、`zustand`、`immer`、`optics-ts`、`idb-keyval`
- UI: `@radix-ui/*`(19 个包)、`tailwindcss`、`tailwind-merge`、`clsx`、`class-variance-authority`、`sonner`、`lucide-react`、`@tabler/icons-react`
- 表格: `@visactor/vtable`、`@visactor/react-vtable`、`@visactor/vtable-export`、`@tanstack/react-table`、`@tanstack/react-virtual`
- 编辑器: `monaco-editor`、`@monaco-editor/react`、`shiki`、`@shikijs/monaco`
- 解析: `web-tree-sitter`、`@l1xnan/tree-sitter-sql`
- 表单: `react-hook-form`、`@hookform/resolvers`、`zod`
- 其他: `dayjs`、`radash`、`deepmerge`、`es-toolkit`、`nanoid`、`react-resizable-panels`、`react-hotkeys-hook`、`react-horizontal-scrolling-menu`、`@headless-tree/*`、`use-resize-observer`、`next-themes`
- 工具链: `vite`、`@vitejs/plugin-react*`、`typescript`、`eslint`、`prettier`、`vitest`、`@tauri-apps/*`(9 个包)

**移除**(Rust)

- `tauri`、`tauri-build`、`tauri-plugin-{shell, dialog, log, process, window-state, clipboard-manager, store, updater}`

**新增**(Rust)

| 依赖 | 用途 | 替代 |
| --- | --- | --- |
| `gpui-kit` `=0.11.0` | UI 框架 | React + Radix + Tailwind |
| `env_logger` / `tracing-appender` | 日志 | `tauri-plugin-log` |
| `directories` 或 `dirs` | 配置目录 | Tauri 路径 API |
| `open` | 打开外部链接 | `tauri-plugin-shell` |
| `rfd`(可选) | 原生文件对话框 | `tauri-plugin-dialog` |
| `thiserror` | 错误类型 | - |
| `chrono`(workspace 已有) | 日期格式化 | `dayjs` |
| `tree-sitter` + `tree-sitter-sql` | SQL 高亮 | `web-tree-sitter` |
| `gpui-updater-pre`(可选) | 自动更新 | `tauri-plugin-updater` |

**保留不变**

`anyhow`、`arrow`、`duckdb`、`parquet`、`sqlparser`、`sqlformat`、`regex`、`serde`、`serde_json`、`url`、`uuid`、`walkdir`、`itertools`、`rust_xlsxwriter`、`rust_decimal`、`chrono-tz`、`time`、`tokio`、`futures-util`、`glob`、`log`、`async-trait`、`nanoid`

## 附录 C: 参考资料

- GPUI Kit 官网与文档: <https://gpui-kit.com>
- `gpui-kit` crate(版本历史): <https://crates.io/crates/gpui-kit/versions>
- `gpui-kit` 0.11.0 API 文档: <https://docs.rs/gpui-kit/0.11.0/gpui_kit/>
- `gpui-component` 0.11.0 API 文档: <https://docs.rs/gpui-component/0.11.0/gpui_component/>
- `gpui-kit` 0.11.0 发布页: <https://crates.io/crates/gpui-kit/0.11.0>
- GPUI Kit 仓库(含 releases 与 breaking 标记): <https://github.com/longbridge/gpui-kit>
- GPUI(Zed Industries): <https://github.com/zed-industries/zed>
- 迁移背景与对比(含与 Tauri/Electron 的差异说明): <https://blog.openreplay.com/zh/桌面应用-rust-gpui-kit/>
- GPUI Kit 官方 AI 技能(可选, 用于辅助编码): `npx skills add longbridge/gpui-kit`

> **版本核实说明**
>
> 1. 本文档的 `gpui-kit` 分层结构(`gpui-kit` / `gpui-base` / `gpui-component` / `gpui-kit-assets`)、依赖拓扑与版本约束(`gpui-pre =0.3.14`)、初始化顺序(`init` 必须先于开窗)、`open_window` 入口与 Base `Root` 强约束, 已对照 0.11.0 的 crates.io 元数据与 docs.rs 核实.
> 2. 组件模块清单(`button` / `input` / `table` / `tree` / `dock` / `dialog` / `sheet` / `notification` / `resizable` / `pagination` / `scroll` / `accordion` / `combobox` / `tab` / `menu` / `native_menu` / `status_bar` / `sidebar` / `command` 等)已对照 `gpui-component` 0.11.0 的模块列表核实, 均真实存在.
> 3. **具体类型签名**(如 `Table` 的构造参数、`InputState` 的方法名、`Tree` 的回调签名)本文档不作为 API 契约.实施时以锁定版本下的 `cargo doc --open -p gpui-component` 为准复核.
> 4. 版本信息采集于 2026-12-01.Kit 发版频繁, 开工前请重新确认 0.11.0 是否为仍受支持的版本.
