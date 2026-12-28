# 阶段 3：Storage 数据库边界

状态：**代码迁移完成，进入阶段 14 运行复核**

非 `ant3-platform` crate 的直接 SQLite 边界已经收口。Platform 的 SQL 文本、SQLite 类型引用和裸事务入口也已经移除，业务规则继续留在 Platform，持久化命令和 Repository 继续由 Storage 负责。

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

## 客户端和运维

macOS 的 Rust 客户端与 SwiftUI 共用 Storage 的 desktop repository。桌面设置、配对环境、导入会话、任务待发队列和旧数据迁移继续使用本机 `ant3.db`。SwiftUI 通过打包内的 `ant3-desktop --desktop-storage` 经父进程管道执行领域命令。该进程随管道结束退出，独立于本机 daemon 的启停。

`scripts/tool-usage.py` 调用 `ant3 tool-usage`。Storage 以只读方式扫描事件，CLI 只返回聚合的工具计数和耗时。可通过 `ANT3_BIN` 指定包含该命令的本机可执行文件。内核边界检查覆盖工具脚本，客户端检查覆盖 macOS 两套源码。iOS 的设备端离线缓存位于客户端沙盒，与本机内核数据库分开。

Workshop 的 Platform 同步服务根据一次 Storage 快照计算合并。Storage 检查记录及其本地来源是否仍与快照一致，然后在同一事务写入业务状态和版本记录，冲突时 Platform 重新读取并决策。

Board 结算在写入前检查任务、Run、待结算成员和邀请状态。子任务进度和经验写入结算事务，待审计结果以 Run 为键保存在数据库。审计创建、该 Run 的经验记账和清除待办在同一事务完成。

## 本阶段的 SQL 分类

| SQL 类型 | 所有者 | 适配层允许的形式 |
| --- | --- | --- |
| `CREATE TABLE`、`CREATE INDEX`、`CREATE VIEW`、`ALTER TABLE` | Storage migrations | 不允许在其他 crate 出现 |
| schema version 和版本条件 | Storage | 不允许 Platform 注入版本迁移闭包 |
| 业务查询、插入、更新、删除 | Storage repository/API | 业务层只能调用类型化方法 |
| 临时表和请求级临时数据 | 发起该请求的业务模块 | 仅限 `TEMP`，不能改变持久 schema |
| 外部数据库导入 | Storage migration/import API | Link 只提供旧文件路径和协议数据 |
| SQLite 连接、事务和锁 | Storage | 上层不得取得裸连接或裸事务 |

“把 SQL 收进 Storage”包含业务 SQL。只迁 DDL 会留下另一种边界泄漏，因此本阶段采用先建 API、再按域迁移查询的方式。迁移期间保留的兼容性事务入口已经删除，上层调用者只能使用按领域划分的 typed Storage API 或 Repository 结果类型。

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
| `ant3-platform/src` SQLite API、Connection 和 Transaction 引用 | 0 行，0 个文件 |
| `ant3-server`、`ant3-telemetry`、`ant3-cli`、`ant3-link` 直接 SQLite API | 0 |
| Storage 之外的独立 `.sql` 文件 | 0 |

Platform 的 SQL 字符串已经迁入 Storage Repository。当前 Platform 不再声明 `rusqlite`，源码中也不再出现 `rusqlite`、`Connection` 或 `Transaction`。Board 审计的 terminal、pending、verdict 三个 prepass 统一调用 Storage command，旧 `audit::reconcile` 和 `Store::board_transaction` 已删除。业务编排仍由 Platform 负责，Storage 只承担持久化、事务和事件写入。

Self-select enabled sweep 已接入 standalone `Store::self_select_sweep`，Storage 负责候选任务/实例快照、Trace 原始强度、Crowd、Required tools、经验统计、Agent 绑定、闲置实例淘汰、Fleet 创建及 wandering 标记、Fleet / operation / `swarm.peer_spawned` 事件的同一事务写入，以及 Run、Board member、实例状态和能量可用性。Board settlement 已在自身事务提交后调用 standalone 入口。Platform 继续负责概率抽样、Capability 判断、经验阈值、reproduction target 和 Demand / Workshop 机会决策，这些属于业务编排，不构成 SQL 边界遗留。

## 历史迁移记录（已归档）

以下内容保留迁移过程中的阶段快照。当前状态以本文上方的“当前实测状态”和下方的“最终事务边界收口”为准，历史快照中的旧数字不再代表当前工作区。

- 当前分支：`main`
- 最新迁移提交：`f27ea5b refactor: remove task ids wrapper`
- 远端已推送：`origin/main`
- 原生工作区检查：`/opt/homebrew/bin/cargo check --locked --workspace --all-targets` 通过
- 严格 Clippy：`cargo clippy --locked --workspace --all-targets -- -D warnings` 通过
- 边界检查：`python3 .github/scripts/check-boundaries.py` 通过
- 能力索引检查：`python3 .github/scripts/render-progress.py --check` 通过
- 本次未运行 quickstart 或独立 daemon 验收。恢复阶段完成全部 SQL 收口后再按阶段验收口径执行。

历史恢复迁移阶段优先处理 Workshop Open / Assess / Converge 以及 Board 主编排的 typed Storage API，再按剩余域拆分 Repository。该阶段遵循的边界约束仍然有效，Platform 业务编排不进入 Storage，实现也不集中到 `repositories/mod.rs`。

## 历史后续 Repository 收口（已完成）

### 历史记录：2026-12-23 本轮进度

提交 `bad7b3c` 已推送到 `origin/main`。本轮完成了三组改动。

- 回复续接和所有 Board root publish 统一调用 Storage 的 typed command，删除了 Platform 中对应的回退事务、旧的 prompt 装配和附件写入适配器。
- Demand 的读取、Trace 写入、Assist offer、Workshop signal 和事件写入改为 Database API，Platform 不再把 `Transaction` 传入 Demand 计算。
- 删除迁移后已无调用方的事务辅助函数，并重新统计 Platform 的持久化耦合。

当时实测为 Platform 只剩 1 个 `Store::board_transaction` 调用点，`rusqlite`、`Connection` 和 `Transaction` 相关引用共 56 行，分布在 16 个文件。后续批次已将这些剩余入口全部删除，当前数字见本文上方的最终状态表。

当时 `HEAD` 为 `f6a6798`，quickstart 已在那组迁移上重新运行并通过。审计 reconcile 后续已按 Fleet allocation、reviewer dispatch、verdict settlement 和 auto-rework 拆分完成，当前源码不再保留该入口。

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

### 2026-12-23 最终事务边界收口

本轮删除旧 `audit::reconcile`、`Store::board_transaction` 和仅供兼容路径使用的 Platform 事务辅助函数。审计结算的 Preset experience、Fleet/instance 收尾和 `board.audit_settled` 事件已经并入 `Database::apply_audit_verdict`，自动返工反馈也由同一 typed command 写入。

当前源码扫描结果如下。

| 范围 | 结果 |
| --- | ---: |
| `ant3-platform/src` SQL 关键字行 | 0 |
| `ant3-platform/src` `rusqlite`、`Connection`、`Transaction` 引用 | 0 |
| `ant3-platform/Cargo.toml` 直接 `rusqlite` 依赖 | 无 |
| `ant3-server`、`ant3-worker`、`ant3-cli`、`ant3-link`、`ant3-telemetry` 直接 SQLite API | 0 |
| Storage 之外的独立 `.sql` 文件 | 0 |

原生 workspace check 和严格 Clippy 已通过。真实 daemon 验收、ACP session 恢复和阶段 14 的统一运行矩阵仍按阶段 14 计划继续执行。

```sh
/opt/homebrew/bin/cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo run --locked --example quickstart
python3 .github/scripts/render-progress.py --check
python3 .github/scripts/check-boundaries.py
git diff --check
```

阶段完成前还要使用独立端口启动真实 daemon，确认现有 `ant3.db` 可以打开、旧 Link 状态可以导入、CLI 状态可以读取、Workshop 请求可以访问既有表，且 `/health` 返回正常。阶段 3 不新增测试代码，也不以测试目录或 mock 代替真实运行验收。
