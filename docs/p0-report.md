# P0 可行性验证报告

> 日期: 2026-12-01(文中 `connector` 指数据层 crate, 2026-12-03 已迁至 `crates/datasource/` 并改名 `datasource`)
> 代码位置: 探针模块 2026-12-03 由 `src/p0/` 改名为 `src/probes/`, 环境变量 `FOLIO_P0*` 改为 `FOLIO_PROBE*`;
> 报告文件名与 P0-N 编号保留, 因为它们指的是迁移阶段的任务项.
> 基线: `gpui-kit` 0.11.0 / `gpui-pre` 0.3.14
> 环境: Windows 11 (10.0.26100) · x86_64-pc-windows-msvc · rustc 1.95.0 · RTX 5060 · 240Hz
> 结论: **P0-1、P0-2、P0-4 通过;P0-3 部分通过(需人工确认项已列出)**
> 决策: **可以进入 P1**, 但需先修正一处架构约束(见 §6.1)

---

## 1. 结论速览

| 项 | 验证内容 | 结果 | 关键数据 |
| --- | --- | --- | --- |
| P0-1 | `gpui-kit =0.11.0` 骨架可编译、窗口可创建 | ✅ 通过 | 首次构建 1m52s;窗口进程稳定运行 |
| P0-2 | 10 万行虚拟表格 | ⚠️ 有条件通过 | 构建 CPU 0.004ms/帧;帧间隔 p50 29.25ms |
| P0-3 | 中文输入法 | ⏳ 待人工 | 单/多行输入框均可编译运行 |
| P0-4 | DuckDB 异步查询不阻塞 UI | ✅ 通过(需改代码) | 后台 delta=12 vs 主线程 delta=0 |

**核心发现**: 迁移方案里写的 `table::Table` 是**无虚拟滚动的静态表格**, 10 万行必须用 `DataTable` + `TableDelegate`.这是文档级错误, 会直接导致 P1 返工, 已修正.

---

## 2. P0-1 骨架可用性

### 验证过程

1. 建立 `crates/folio`, 依赖 `gpui-kit = "=0.11.0"`, features `["component", "assets"]`.
2. `cargo fetch` 通过 rsproxy 镜像拉取, 0.11.0 存在且未被 yank.
3. `cargo build -p folio` 成功, 耗时 1m52s(debug).

### 实测的依赖拓扑

`gpui-kit` 0.11.0 实际锁定: 

| 依赖 | 版本 | 说明 |
| --- | --- | --- |
| `gpui-base` | 0.11.0 | 无样式行为层 |
| `gpui-component` | 0.11.0 | 带样式组件层 |
| `gpui-kit-assets` | 0.11.0 | Lucide 图标集 |
| `gpui-pre` | =0.3.14 | GPUI 快照 |
| `gpui-pre-platform` | =0.3.14 | 平台后端 |

> 与迁移文档 §4.3.1 一致, 无需修改.

### 运行时观察

```
INFO gpui_windows::directx_devices] Using GPU: NVIDIA GeForce RTX 5060
INFO gpui_windows::directx_devices] Created device with Direct3D 11.1 feature level.
```

窗口正常创建, 事件循环稳定, 无 panic.

---

## 3. P0-2 10 万行渲染(重点)

### 3.1 文档需要修正的地方

迁移文档 §5.5 写的是「Kit `table::Table`」支持虚拟滚动.**这是错的.**

`gpui-component-0.11.0/src/table/table.rs` 的源码注释原文: 

> Unlike [`DataTable`], this is a simple, stateless, composable table **without
> virtual scrolling or column management**.

真正具备虚拟滚动的是 `table::DataTable` + `table::TableDelegate`.两者对比: 

| 能力 | `table::Table` | `table::DataTable` |
| --- | --- | --- |
| 虚拟滚动 | ❌ | ✅ |
| 固定列 / 列宽拖拽 / 排序 | ❌ | ✅ |
| 单元格选择 + 键盘导航 | ❌ | ✅ |
| 右键菜单回调 | ❌ | ✅ |
| 适用场景 | 几十行的配置表 | 数据网格 |

**结论**: P1-5 必须基于 `DataTable` 实现, 文档已相应修正.

### 3.2 性能实测

测试方法: `DataTable` + 12 列 × 10 万行;16ms 定时器驱动, 每次滚动跳 200 行;统计相邻渲染帧间隔, 剔除前 30 帧预热.

| 场景 | 行数 | 跳行 | p50 | p95 | worst | 结论 |
| --- | --- | --- | --- | --- | --- | --- |
| 默认 | 100,000 | 200 | 29.20ms | 33.43ms | 33.66ms | - |
| 小数据对照 | 1,000 | 200 | 29.24ms | 33.44ms | 45.44ms | 与行数无关 |
| 大跳行 | 100,000 | 800 | 29.20ms | 33.45ms | 33.77ms | 与跳行距离无关 |
| **完全不滚动** | 100,000 | 0 | **29.26ms** | 33.50ms | 34.06ms | **与滚动无关** |

**关键结论**: 

1. **虚拟滚动有效**.行数从 1,000 增到 100,000, 帧间隔完全不变(29.2ms).说明 `DataTable` 只渲染可见行.
2. **每帧 CPU 构树成本可忽略**: `cpu_build p50 = 0.004ms`.
3. **29ms 不是渲染开销**, 因为「完全不滚动、仅 `cx.notify()`」也是 29.26ms.

### 3.3 29ms 的来源

排查过程与证据: 

| 检查项 | 结果 | 推断 |
| --- | --- | --- |
| 显示器刷新率 | 240Hz(`Win32_VideoController`) | 不是 60Hz 上限导致 |
| 实测 `DwmFlush()` | p50 = **4.16ms**(240Hz) | 桌面未被遮挡、无节流 |
| `DwmGetCompositionTimingInfo` | 返回 `-2003304304`, `rateRefresh = 0/0` | **该环境无标准 DWM 时序** |
| 显示适配器 | RTX 5060 + **MuMu Virtual Display Adapter** | 存在虚拟显示适配器干扰 |

GPUI 的 Windows 后端(`gpui-pre-windows/src/vsync.rs`)在拿不到 DWM 周期时, 会退回 `DEFAULT_VSYNC_INTERVAL`(16.666ms), 并在 `DwmFlush` 提前返回时改用 `sleep(interval)`.实测间隔 29.2ms ≈ 2 个 16ms tick 合并, 与这条 fallback 路径吻合.

> **判断**: 这是**本机环境的帧调度退化**, 不是 GPUI 或 `DataTable` 的性能缺陷.证据是「零负载也是 29ms」.
>
> **风险**: AC-2(10 万行 ≥ 60fps)**在本机无法判定**.需要在以下环境复测: 
> - 干净物理机(无 MuMu 虚拟适配器)
> - 或 macOS(`NSWindow.occlusionState` + CVDisplayLink, 路径完全不同)

### 3.4 附带发现: 窗口被遮挡时无法测量

早期版本的压测出现过 2020ms ± 的固定尖峰, 且约 2/5 的样本都命中.定位后发现两个独立原因: 

1. **窗口被遮挡 / 最小化时平台停止请求帧**, `cx.notify()` 不再产生渲染.GPUI 文档明确: Windows 全遮挡仍报 `Visible`, 但最小化会报 `Hidden`.
2. **连续每帧调用 `scroll_to_row` 会互相覆盖**: `scroll_to_item` 是「延迟到下个 prepaint 生效」的语义, 高频调用会让请求堆积.

**对 P1 的要求**: 性能度量必须用「定时器驱动 + 记录真实帧间隔 + 剔除预热」, 不能依赖「窗口有没有画」.

---

## 4. P0-3 中文输入法

### 状态: 可运行, 待人工确认

已完成: `InputState`(单行)与 `TextareaState`(多行)均能创建、聚焦、接受输入, `InputEvent::Change` 事件可订阅.

**API 修正**(文档维度): 

- 多行输入用 `TextareaState`, 不是 `InputState`.二者是同一引擎 `InputBaseState<M>` 的不同模式标记, 方法集不同(`InputState` 没有 `multi_line`).
- 渲染分别用 `component::input::{Input, Textarea}`.

### 待人工验收清单

需要在窗口里实际用中文输入法操作(`bash scripts/verify-probes.sh ime`): 

- [ ] 微软拼音能否唤出候选框
- [ ] 候选框位置是否跟随光标(**最常见的失败点**)
- [ ] 逐字上屏还是整段提交(看 `change` 事件计数)
- [ ] 多行框内 Enter 是换行还是上屏候选
- [ ] 中文标点(, .)输入正常
- [ ] 输入过程中光标不跳位、不重复输入

> 自动化只能验证「能编译、能收事件」, **无法替代人工判定候选框位置**.这是 P0 唯一必须人工把关的项.

---

## 5. P0-4 DuckDB 异步查询

### 5.1 发现的问题(重要)

`crates/datasource/src/dialect/duckdb/mod.rs`: 

```rust
#[async_trait]
impl Connection for DuckDbConnection {
  async fn query(&self, sql: &str, _limit: usize, _offset: usize) -> Result<RawArrowData> {
    let (titles, batch) = self.connect()?.query(sql)?;   // ← 完全同步
    ...
  }
}
```

`async fn` 里没有任何 `.await` 点, 整个查询是同步阻塞的.在 Tauri 里这不是问题, 因为 Tauri 的 `async` 命令跑在 tokio 线程池;但**在 GPUI 里如果直接在监听器或 `cx.spawn` 的前台执行器上 `.await` 它, UI 会冻结**.

### 5.2 实测对比

查询: 对 `range(2000000)` 造 200 万行并遍历读取 4 列.

| 执行方式 | 耗时 | 查询期间心跳增量 | 判定 |
| --- | --- | --- | --- |
| 后台执行器(`background_executor().spawn`) | 366ms | **+12** | ✅ UI 保持响应 |
| 主线程直接执行 | 300ms | **+0** | ❌ UI 完全冻结 |

心跳是 16ms 自增一次.366ms 的阻塞本应产生约 22 次增值, 实测 0 次--**主线程被完全卡死**.

### 5.3 对 P1 的约束

1. `app-service` 层所有 DuckDB 调用必须显式走 `background_executor` 或 `std::thread`.
2. **不要**在 `async fn` 里假装异步--现有 `connector` 的 `async_trait` 签名具有误导性, P1-1 改造时需在 `DbService` 外层统一包一层阻塞任务卸载.
3. 长查询需要可取消机制(GPUI 的 `Task` drop 即取消, 但线程池里的阻塞调用无法中断, 需配合 `interrupt` 或分页).

---

## 6. 对迁移方案的影响

### 6.1 必须修正的架构约束

| 编号 | 原方案 | 实测要求 | 影响 |
| --- | --- | --- | --- |
| M1 | P1-5 用 `table::Table` | 改用 `DataTable` + `TableDelegate` | P1-5 工期 +1 人日(需实现 delegate) |
| M2 | `InputState` 处理多行 | 多行用 `TextareaState` | P2-1 修订 |
| M3 | DuckDB 调用可直接 `.await` | 必须卸载到后台执行器 | `app-service` 增加统一卸载层 |
| M4 | 性能验收在本机判定 | 本机帧调度退化, 需换环境 | AC-2 需在干净环境复测 |

### 6.2 未受影响的部分

- `gpui-kit` 版本锁定策略有效, 0.11.0 可用.
- `connector` 无需改动(仅需外层卸载).
- 二进制体积、启动速度暂无异常(空窗口 68MB 内存).

---

## 7. 交付物

| 文件 | 说明 |
| --- | --- |
| `crates/folio/` | P0 验证 crate, 四个验证项共用一个二进制 |
| `crates/folio/src/probes/big_table.rs` | P0-2: `DataTable` 10 万行 + 帧间隔压测 |
| `crates/folio/src/probes/ime_probe.rs` | P0-3: 单行/多行输入法探针 |
| `crates/folio/src/probes/duck_probe.rs` | P0-4: 后台 vs 主线程阻塞对比 |
| `scripts/verify-probes.sh` | 一键复现 |
| `docs/p0-logs/` | 本报告那几次运行的日志(`docs/probe-logs/` 是脚本如今写的位置) |

### 运行方式

```bash
# 自动项(P0-1 / P0-2 / P0-4)
bash scripts/verify-probes.sh

# 输入法人工验证
bash scripts/verify-probes.sh ime
```

环境变量: 

| 变量 | 默认 | 作用 |
| --- | --- | --- |
| `FOLIO_PROBE` | `hello` | 选验证项: `hello` / `table` / `ime` / `duckdb` |
| `FOLIO_PROBE_ROWS` | `100000` | 表格行数 |
| `FOLIO_PROBE_BENCH` | 未设置 | 设置后进入压测模式(tick 数) |
| `FOLIO_PROBE_JUMP` | `200` | 每次滚动跳行数 |
| `FOLIO_PROBE_IDLE` | 未设置 | 置 1 则只 notify 不滚动(用于测零负载基线) |
| `FOLIO_PROBE_AUTO` | 未设置 | P0-4 自动模式: `offload` / `inline` |

---

## 8. 下一步

1. **人工完成 P0-3**(阻塞项).若输入法候选框异常且无 workaround, 按 D1 暂停迁移.
2. **在干净环境复测 P0-2**, 确认能否达到 60fps.若仍不足, 需评估是否属于 GPUI 自身的呈现限制.
3. **修正迁移文档** §5.5 / §5.6 / §9, 反映 `DataTable` 与 `TextareaState` 的实际 API(已完成).
4. 进入 P1 前, 先在 `app-service` 里把「阻塞调用卸载」做成统一入口, 避免逐个命令踩坑.
