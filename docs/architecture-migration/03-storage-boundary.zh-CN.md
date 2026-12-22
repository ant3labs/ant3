# 阶段 3：Storage 数据库边界

状态：**进行中，Platform SQL 逐域迁移已恢复**

非 `ant3-platform` crate 的直接 SQLite 边界已经收口。Platform SQL 已从 Board 读模型、附件、Fleet/Preset 读模型和部分 Fleet 写入开始逐域迁移，后续继续直到 Platform 不再声明 `rusqlite`，上层也不再接收裸 `Transaction`。

本阶段把设备上的 `ant3.db` 定义为一个由 `ant3-storage` 统一管理的持久化边界。边界包含四个层次。

1. `ant3-storage` 唯一拥有 SQLite schema、DDL、schema version、结构迁移和迁移事务。
2. `ant3-storage` 唯一拥有持久化 SQL。业务模块通过按领域划分的 Storage API 或 Repository 读写数据，不能自行创建表、升级列、打开另一份产品数据库或拼接跨域 SQL。
3. CLI、Link、Server、Telemetry 和 Platform 可以拥有业务流程、协议适配和内存模型，但不能拥有数据库结构知识。
4. 所有设备继续使用现有的 `ant3.db`。本阶段不会建立 `link.db`、`cli.db`、`telemetry.db` 或其他产品数据目录。

## 目标边界

```mermaid
flowchart TB
    subgraph adapters[适配层与业务流程]
        CLI[ant3-cli\n命令行与进程控制]
        LINK[ant3-link\n配对协议与连接器]
        SERVER[ant3-server\nHTTP 路由与请求编排]
        TELEMETRY[ant3-telemetry\n遥测导出循环]
        PLATFORM[ant3-platform\n控制面业务流程]
    end

    subgraph storage[ant3-storage · 唯一数据库边界]
        API[Typed Storage API\n按 cli/link/workshop/telemetry/board 分域]
        REPO[Domain Repositories\n查询、更新、事务命令]
        MIG[Schema migrations\n版本、DDL、数据修复]
        DB[(ant3.db\nSQLite/WAL/事务)]
    end

    CLI --> API
    LINK --> API
    SERVER --> API
    TELEMETRY --> API
    PLATFORM --> API
    API --> REPO --> DB
    MIG --> DB
    CLI -.禁止直接 rusqlite SQL.-> DB
    LINK -.禁止现场 CREATE/ALTER.-> DB
    SERVER -.禁止请求路径建表.-> DB
    TELEMETRY -.禁止自建 otel 表.-> DB
```

## 本阶段的 SQL 分类

| SQL 类型 | 所有者 | 适配层允许的形式 |
| --- | --- | --- |
| `CREATE TABLE`、`CREATE INDEX`、`CREATE VIEW`、`ALTER TABLE` | Storage migrations | 不允许在其他 crate 出现 |
| schema version 和版本条件 | Storage | 不允许 Platform 注入版本迁移闭包 |
| 业务查询、插入、更新、删除 | Storage repository/API | 业务层只能调用类型化方法 |
| 临时表和请求级 scratch 数据 | 发起该请求的业务模块 | 仅限 `TEMP`，不能改变持久 schema |
| 外部数据库导入 | Storage migration/import API | Link 只提供旧文件路径和协议数据 |
| SQLite 连接、事务和锁 | Storage | 上层不得取得裸连接或裸事务 |

“把 SQL 收进 Storage”包含业务 SQL。只迁 DDL 会留下另一种边界泄漏，因此本阶段采用先建 API、再按域迁移查询的方式。为了避免一次性重写 Platform 的全部调度逻辑，迁移期间会保留少量兼容性事务入口，但每个入口都必须标明所属 Repository 和迁移截止阶段。

## 已完成的第一批收口

- 新增 `migrations/sqlite/cli.sql`、`link.sql`、`workshop.sql`、`remote_worker.sql` 和 `telemetry.sql`。
- `Database::open` 统一加载这些 schema，旧 `pairing_links.url` 和 `paired_clients.device_type` 列也由 Storage 负责兼容升级。
- CLI 的 daemon 注册、请求投递、状态查询和输出模式使用 `Database` 的类型化状态 API。
- Link 的 host identity 和 route identity 使用 Storage API，Link 不再现场 `CREATE TABLE` 或 `ALTER TABLE`。
- Server 不再在 Workshop 请求路径创建持久表，Remote Worker 状态通过 Storage API 保存和读取。
- Telemetry 不再执行 `otel.sql` 或创建导出索引，Exporter 只负责导出循环。
- 版本升级脚本已统一放在 `crates/ant3-storage/migrations/sqlite/upgrade-XX.sql`，Rust 代码只负责按 `user_version` 顺序调度 SQL，不再保留 `src/migrations/*.rs` 迁移实现。

## 当前迁移进度

### 非 Platform crate

以下 crate 已完成直接持久化边界迁移。它们不再包含 `rusqlite`、SQLite 连接、裸事务或持久化 SQL，数据库实现集中在 `ant3-storage`。

- `ant3-server`
- `ant3-telemetry`
- `ant3-cli`
- `ant3-link`

当前工作区没有 Storage 之外的独立 `.sql` 文件。`ant3-storage` 保留全部 schema、迁移和 Repository SQL，这是目标边界的一部分。

### Platform 已完成的域

Platform 的迁移已经按 Repository 分域推进，已完成的主要域包括：

- Model Services
- Information Sources
- Events、Trace、Board Notes 和 Energy
- Settings、Presets 和 Routing State
- Direct Run、Run Queue、Run State、Checkpoint、Wait、Recovery 和 Lease
- Lifecycle、Remote Worker、Web Pages
- Board Title Jobs

最近完成的提交如下：

| 提交 | 范围 |
| --- | --- |
| `2433c7f` | Board Title Jobs 查询、更新和标题事件迁入 `repositories/board_titles.rs` |
| `99c7784` | Board Web Page scope 和 recovery 查询迁入 `repositories/web_pages.rs` |
| `8ab323a` 及其后续提交 | Run、Lease、Lifecycle、Routing、Preset、Settings、Source、Trace 等 Repository 收口 |
| `a963cca` | Knowledge 用户编辑的写入、revision CAS、history 和 FTS 索引事务迁入 `repositories/knowledge.rs` |
| `fd46fe2` | Messaging reconcile 的投递、结算和收件箱 Run 创建事务迁入 `repositories/messages.rs` |
| `b02aa93` | Lifecycle 公共协调、TTL 取消、Parked Run 结算和能量事件迁入 `repositories/lifecycle.rs` |
| `fb13827` | Fleet reconcile 的实例补足、退休、状态转换和操作结算迁入 `repositories/fleets.rs` |
| `355e557` | Fleet action 的幂等、扩缩容意图、配额和操作回执迁入 `repositories/fleets.rs` |
| `7569e96` | 修复严格 Clippy 告警并重新生成 `docs/capabilities.zh-CN.md` |

### 当前实测状态

以下数字由当前工作区重新扫描得到。SQL 扫描只统计源码中作为 SQL 语句出现的 `SELECT`、`INSERT`、`UPDATE`、`DELETE FROM`、DDL 和 `REPLACE INTO` 大写关键字行。数据库 API 扫描统计 Platform 中的 `rusqlite`、连接和 `Transaction` 引用。两项分别表示 SQL 文本位置和事务类型耦合，不能合并成一个完成比例。

| 范围 | 结果 |
| --- | ---: |
| `ant3-platform/src` SQL 语句关键字行 | 0 |
| `ant3-platform/src` SQLite API、Connection 和 Transaction 引用 | 67 行，17 个文件 |
| `ant3-server`、`ant3-telemetry`、`ant3-cli`、`ant3-link` 直接 SQLite API | 0 |
| Storage 之外的独立 `.sql` 文件 | 0 |

Platform 的 SQL 字符串已经迁入 Storage Repository。Direct Run、Preset experience、Run 只读查询和 SAVEPOINT 控制已改为 Storage-owned command 或 repository API。最近又完成了 Interaction、Delivery preflight、Chat conversation、Preset model read、Reminder completion、Workshop signal、Messaging send、Messaging reconcile、公共 Lifecycle reconcile、Fleet reconcile、Fleet action、Builtin preset compatibility migration、手动 Lifecycle drain、Audit verdict persistence、Workspace artifact signal、Trace deposit、Knowledge 用户编辑写入，以及本批本地和远程 Lease 结算、Runs startup recovery、Board execution prompt 只读装配、Preset publish、remote tool permit、Lease claim recovery、Lease candidate claim、standalone self-select candidate read / claim、Board settlement 后置 self-select 调用、assistance claim plan、wandering pool preparation、wandering fleet creation、typed Core enabled read、self-select assistance read model、Workshop Offer / Take / Release、Workshop Recruit / Challenge / Open / Converge / Assess、Workshop goal view、Workshop gap projection、Workshop signal、Board progress、Schedule list/pause/resume、旧 Settings shared-section API 清理、Workshop goal Platform wrapper 清理、Workshop cycle / active / closing wrapper 清理、Board signal call-site 清理、Web page recovery wrapper 清理、Coverage current / view wrapper 清理、Board task view wrapper 清理、task tools wrapper 清理、task ids wrapper 清理、用户技能 automation 授权与 revision CAS、资源 ID 解析类型归 Storage registry、Parked Run 取消结算和实例 Lifecycle drain / reconcile、schedule_board_task 原子创建、Board review 原子结算、Board claim 原子认领、Board result page 的 Trace reuse、due schedule release、Board snapshot、completed_work、routing_pending、Board split 原子写入、read_board_view 归 Storage typed read / command 接口。Platform 仍未完成的主要是事务类型收口，当前有 1 个 `Store::board_transaction` 调用点，另有 67 行 SQLite/`Transaction` 相关引用，涉及 17 个文件。Board 操作者取消、普通 root publish（含 inline / preserved attachment、引用任务 context、无 reply route 的 provision publish、无 lineage participation 与 checkpoint lineage successor）、Schedule create/cancel/title/acceptance/reminder/rule/instructions update、clarification transfer、无 reply continuation（含 attachments）、Board task read view 和 Board provision 已改为 Storage-owned typed command。剩余入口集中在 Board 主编排、Fleets 创建和 Spawn、Coverage、Colony Environment、Knowledge harvest、Learning 和 Preset 写入。它们仍通过 `Store::board_transaction` 或裸 `Transaction` 参数访问 Repository，不能把 SQL 字符串清零描述成最终边界完成。`Store::lock` 和上层 `Connection` 入口已移除。

Self-select enabled sweep 暂不作为单一 Repository 搬迁。候选 read model、typed self-selected claim、assistance claim plan、wandering pool preparation 和 wandering fleet creation 已接入 standalone `Store::self_select_sweep`，Storage 现在负责候选任务/实例快照、Trace 原始强度、Crowd、Required tools、经验统计、Agent 绑定、闲置实例淘汰、Fleet 创建及 wandering 标记、Fleet / operation / `swarm.peer_spawned` 事件的同一事务写入，以及 Run、Board member、实例状态和能量可用性。Board settlement 已在自身事务提交后调用 standalone 入口。Platform 继续负责概率抽样、Capability 判断、经验阈值、reproduction target 和 Demand / Workshop 机会决策。其他 Fleet / Spawn 业务仍按独立域继续迁移。

## 本次暂停的提交与验证

- 当前分支：`main`
- 最新迁移提交：`f27ea5b refactor: remove task ids wrapper`
- 远端已推送：`origin/main`
- 原生工作区检查：`/opt/homebrew/bin/cargo check --locked --workspace --all-targets` 通过
- 严格 Clippy：`cargo clippy --locked --workspace --all-targets -- -D warnings` 通过
- 边界检查：`python3 .github/scripts/check-boundaries.py` 通过
- 能力索引检查：`python3 .github/scripts/render-progress.py --check` 通过
- 本次未运行 quickstart 或独立 daemon 验收。恢复阶段完成全部 SQL 收口后再按阶段验收口径执行。

恢复迁移时，优先处理 Workshop Open / Assess / Converge 以及 Board 主编排的 typed Storage API，再按剩余域拆分 Repository。不得把 Platform 的业务编排整体搬进 Storage，也不得把实现重新集中到 `repositories/mod.rs`。

## 后续 Repository 收口

### 2026-12-23 本轮进度

提交 `bad7b3c` 已推送到 `origin/main`。本轮完成了三组改动。

- 回复续接和所有 Board root publish 统一调用 Storage 的 typed command，删除了 Platform 中对应的回退事务、旧的 prompt 装配和附件写入适配器。
- Demand 的读取、Trace 写入、Assist offer、Workshop signal 和事件写入改为 Database API，Platform 不再把 `Transaction` 传入 Demand 计算。
- 删除迁移后已无调用方的事务辅助函数，并重新统计 Platform 的持久化耦合。

当前实测为 Platform 只剩 1 个 `Store::board_transaction` 调用点，`rusqlite`、`Connection` 和 `Transaction` 相关引用共 56 行，分布在 16 个文件。Demand sweep 的 Trace、Assist、Workshop signal 和事件已经由 `DemandSweepCommand` 在 Storage 的单一事务中提交。Board settlement 的成员结算、Trace、Workshop signal、能量、邀请、生命周期、父任务状态转换和审计启动已经由 Storage typed API 承担，剩余事务入口只服务于审计 reconcile。

当前 `HEAD` 为 `f6a6798`，quickstart 已在这组迁移上重新运行并通过。审计 reconcile 仍需要按 Fleet allocation、reviewer dispatch、verdict settlement 和 auto-rework 继续拆分，不能把该入口视为已收口。

审计推进的终态分支已经开始使用 `reconcile_terminal_storage`。取消、过期、结果变化和 reviewer Run 失败的 verification 写入由 `Database::settle_audit` 处理，正常 reviewer dispatch 和 verdict/rework 仍在剩余事务链中。

Pending audit 的 Fleet allocation、reviewer instance 检查和 Run dispatch 已经迁入 `reconcile_pending_storage` 与 `Database::dispatch_audit`，剩余审计 SQL 集中在 verdict、auto-rework 和 knowledge settlement。

Completed reviewer Run 的 verdict 预处理已经迁入 `reconcile_verdict_storage`，`AuditVerdictCommand` 负责 verification settle、review record、rework state、energy 和 Trace。旧事务链目前主要剩 knowledge settlement 和兼容收尾。

Accepted verdict 的 refund 和 accepted Trace 已经由 `AuditVerdictCommand` 提交，剩余知识提炼仍在 Platform 的旧 harvest 事务中。

Accepted verdict 的知识提炼已改走 `settled_storage`，候选知识、coverage gap 和 `knowledge.write` 事件使用 Storage typed API，旧 harvest 事务只保留兼容路径。

本轮已经通过原生 `cargo check --locked --workspace --all-targets`、严格 Clippy、边界检查、progress 检查和 `git diff --check`。本轮没有启动独立 daemon，因此 Board reply continuation、全量 root publish 和 Demand 的真实运行响应仍待下一轮验收。

数据库边界已经归 Storage。以下是把现有业务查询逐步改成类型化 Repository 的后续工作，禁止在这些工作中新增上层 SQL。

1. Workshop 的镜像、分块、交付、参与和聊天查询按 Repository 迁入 Storage，Server 只保留 HTTP 参数和响应适配。
2. Telemetry 的导出游标改为 Storage 提供的只读导出批次 API，消除跨域 JOIN。
3. Platform 的调度、Preset、Workspace、Knowledge 和消息模块按 `board`、`runs`、`presets`、`workspace`、`knowledge` 分区建立 Repository，不把它们集中到单一 `lib.rs`。
4. 所有调用者迁移后删除 `Store::transaction`、`Store::lock` 和裸 `rusqlite::Connection` 入口。

## 验收口径

```sh
/opt/homebrew/bin/cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo run --locked --example quickstart
python3 .github/scripts/render-progress.py --check
python3 .github/scripts/check-boundaries.py
git diff --check
```

阶段完成前还要使用独立端口启动真实 daemon，确认现有 `ant3.db` 可以打开、旧 Link 状态可以导入、CLI 状态可以读取、Workshop 请求可以访问既有表，且 `/health` 返回正常。阶段 3 不新增测试代码，也不以测试目录或 mock 代替真实运行验收。
