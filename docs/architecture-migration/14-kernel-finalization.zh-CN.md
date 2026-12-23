# 阶段 14 · 内核最终收口与迁移复核

状态为进行中。该阶段完成后才进入阶段 15 的 macOS App 和 iOS App 接入。

## 目标

对 ant3-src 的全部内核代码做一次迁移后审计，确认目标架构已经成为实际依赖图、源码目录、公开 API、文档和构建入口的共同状态。阶段 14 负责收口遗留问题，不引入新的业务功能。

## 审计范围

- workspace members、Cargo 依赖和传递依赖
- ant3-plugin-api、Plugin Host、HarnessBackend、ModelBackend、Core Orchestrator
- ant3-storage 的 SQL、DDL、迁移和 Repository 边界
- Server、CLI、Link、SSH transport 和 MCP 入口
- 分布式 crate 的隔离状态及默认链路排除情况
- 旧兼容导出、旧路径、临时适配器和重复协议定义
- 环境变量、数据库 settings、文件配置和 precedence
- 公开 HTTP、CLI、MCP、设备连接和插件配置契约
- 文档、架构图、能力索引、实现状态和源码路径
- macOS App / iOS App 将要依赖的最终服务接口

配置 precedence 见[配置来源与 precedence](14-config-precedence.zh-CN.md)，真实入口验收见[Runtime 验收矩阵](14-runtime-acceptance-matrix.zh-CN.md)。

## 完成条件

- 依赖图没有未计划的上行依赖和循环。
- 所有生产 SQL 仍只位于 Storage。
- 所有旧迁移路径和兼容导出都有明确去留。
- 阶段报告中的路径和计数与当前源码一致。
- 公开契约具有版本标识或明确的稳定边界。
- Direct Run、Core Run、ACP Run、CLI、MCP 和设备连接完成真实 daemon 验收。
- 原生 Cargo check、严格 Clippy、quickstart、边界检查和 progress 检查通过。
- App 接入所需的 import、HTTP route、配置和设备协议清单已经固定。

阶段 15 只接入阶段 14 固定后的宿主接口，不再追随内核迁移中的临时模块。

## 后续重构待办 · 已审批，暂不执行

本节记录阶段 14 复核后得到的后续架构调整意见。用户已经批准这些方向，但明确要求当前先保留待办，不继续重构改革。后续重新启动时，应逐项建立独立阶段、提交和真实验收证据。

### 1. `ant3-core` 可替换编排边界

当前审计判断为“有条件合理”。Core 是可选编排插件，Platform 直接绑定具体 Core 会削弱插件可替换性。用户审批意见原文为：

> core 只做了通用的提取，未来可能新增其他的协作模式。

后续待办是继续保持通用 `Orchestrator` 契约，收窄 Platform 对内置 Core 的绑定，并为其他协作模式保留独立的能力和状态模型。

### 2. `ant3-harness` 执行域收窄

当前审计判断为“偏宽”。Harness 执行循环属于 Worker 执行域，Platform 直接了解它会把控制面和执行实现绑在一起。用户审批意见原文为：

> 是的，优化。

后续待办是把 Harness 执行循环、会话恢复、流式输出和具体执行实现继续收拢到 Worker/Harness 边界。

### 3. `ant3-models` Provider 实现下沉

当前审计判断为“偏宽”。模型选择可以属于控制面，具体 Provider、流式协议和请求实现应由 Worker/Harness 管理。用户审批意见原文为：

> 改

后续待办是让 Platform 只保留模型选择和配置决策，Provider、流式协议、请求重试和响应适配由 Worker/Harness 负责。

### 4. `ant3-plugin-host` 宿主装配收口

当前审计判断为“偏宽”。插件装配属于宿主层，Platform 直接操作 Host，说明控制面还承担了部分运行时组合职责。用户审批意见原文为：

> 改

后续待办是将 daemon 级插件注册、启停、状态共享、授权撤销和运行时组合继续归入 Plugin Host。

### 5. `ant3-ssh` 传输实现收窄

当前审计判断为“偏宽”。SSH 是设备传输实现，主要应该由 Link、Server 和 transport 装配层持有。用户审批意见原文为：

> 改

2026-12-23 用户确认收拢，独立 Link 与 SSH crate 已合并到 `ant3-server::link`，Gateway 与传输装配在 Server 内部完成。Platform 的 SSH 依赖已移除。

### 6. `ant3-workspace` 运行时收窄

当前审计判断为“需要收窄”。Platform 可以决定工作区策略，具体文件执行和工作区运行时属于 Worker 或工具插件。用户审批意见原文为：

> 改

后续待办是让 Platform 只决定工作区策略和授权，把文件读写、锁、摘要、运行时实例和执行资源适配继续下沉到 Worker 或工具插件。

除已收拢的 SSH 传输项外，其余项目保留为迁移待办。macOS App 兼容随本次内核变更同步完成。

## 2026-12-22 首轮复核

本轮以提交 `2c4629d` 为审计基线。工作区没有未提交修改。审计脚本使用当前源码重新计算，报告中的行数是源码行数，不等同于 SQL 语句数，也没有把 `tests/` 目录计入。

### 已通过的项目

- Workspace 元数据中的插件路径与目标架构一致。`ant3-core` 位于 `plugins/orchestrators/ant3-core`，`ant3-harness` 与 `ant3-acp` 位于 `plugins/harnesses/`，`ant3-models` 位于 `plugins/models/`，`ant3-mcp` 位于 `plugins/integrations/`，`ant3-telemetry` 位于 `plugins/observers/`，工具插件位于 `plugins/tools/`。
- `ant3-domain` 已从 workspace 和源码目录删除。依赖边界脚本通过，没有发现 workspace 依赖环，`ant3-distributed` 没有被 Core、Platform、Worker、Server 或 Link 的生产依赖闭包带入。
- `ant3-plugin-api` 提供 `API_VERSION = "1"`，`PluginManifest` 携带插件版本、API 版本和种类，Plugin Host 会拒绝不兼容的 API 版本。原生 Harness 另有 `HARNESS_API_VERSION = "1.0.0"`。
- HTTP 路由和 Link 的公开入口继续使用 `/api/v1`。MCP 仍是 `plugins/integrations/ant3-mcp` 的外部 MCP Server 适配器，CLI 的 MCP stdio 入口经本机 HTTP 访问宿主。
- `python3 .github/scripts/check-boundaries.py` 通过。`python3 .github/scripts/render-progress.py --check` 通过。

### 收口项

#### 1. Storage 生产边界已收口

本轮已完成 Platform 最后事务边界迁移。`crates/ant3-platform/src` 的 SQL 关键字、`rusqlite`、`Connection` 和 `Transaction` 引用均为 0，`ant3-platform/Cargo.toml` 也不再声明 `rusqlite`。旧 `audit::reconcile`、`Store::board_transaction` 和仅供兼容路径使用的事务辅助函数已经删除。审计 terminal、pending、verdict 三个 prepass 通过 `Database` typed command 完成分配、派发、结算、自动返工、经验统计、Fleet/instance 收尾和事件写入。

Storage 边界的代码验收已完成。剩余工作属于真实 daemon 运行复核和 ACP 恢复语义，不再继续把 Platform 业务规则整体搬进 Storage。

#### 2. ACP 运行边界复核

阶段 5 的全新数据库 Board `task()` 回执投影、真实 Board ACP、权限审批、Timeline 游标、取消、启动失败结算、暂停恢复、权限拒绝和 `session/load` 拒绝后的失败结算已经完成验收。Board ACP Run `6395a81a72ca402fac0eb6601a6c7003` 使用官方 Codex ACP 完成，权限 Run `494402503c274dc88f15a936847f4c26` 的 `run.question`、`run.approval_decided` 和 ACP 回执均已记录，取消 Run `fe174f4c6eb54a919d61489b242c7e7a` 最终为 `cancelled`，失败 Run `9a3dc10373bc4e6291176532f5c92b8d` 保留 `execution.acp_failed` 和 `run.settled(state=failed)`。Board 恢复失败 Run `e82cc814502e45afa9ef9d8de930b5f2` 的 `run.resumed`、`execution.acp_failed` 和 `run.settled(state=failed)` 记录见 Runtime 矩阵。

#### 3. 配置来源已形成公开 precedence 契约

配置入口已经按配置族记录实际 precedence、密钥来源和例外。当前规则见[配置来源与 precedence](14-config-precedence.zh-CN.md)。Board legacy 开关、managed model service、Search 凭证和 ACP executor 清单各自保留明确例外，阶段 15 只调用 daemon 配置接口，不直接读取数据库或配置文件。

#### 4. 真实 daemon 验收矩阵已建立

Direct Run、Core Run、ACP Run、CLI、MCP、HTTP Gateway、配对撤销和 SSH provider 的现有真实验收已经汇总到[Runtime 验收矩阵](14-runtime-acceptance-matrix.zh-CN.md)。MCP stdio 已在当前 `main` 复核到 `2026-07-28` 协议协商，外部 MCP 导入、写入型 MCP 和官方 Codex ACP Board 审查也已有记录。多设备分布式协作继续按阶段 13 标记为开发中，SSH 正反向隧道和设备网络切换仍是矩阵缺口。

### 阶段 14 的收口顺序

1. Storage 代码边界已经收口。后续只对 `ant3-storage` Repository API 做回归核对，禁止在 Platform、Server、Worker、CLI、Link、Telemetry 或插件中新增 SQLite 类型、SQL 字符串和事务入口。
2. 阶段 5 的 Board ACP、审批、取消、时间线、失败结算、跨 Run、daemon 重启、暂停恢复、权限拒绝和 `session/load` 拒绝后的 Board 失败结算已经有记录。失败任务回到 `pending` 是控制面的重试语义。
3. 按配置 precedence 文档收口新增配置键，新增入口必须加入配置表和对应服务 API。
4. 更新旧路径文档。迁移历史中的 `ant3-domain` 文本可以保留作为历史记录，当前源码结构和操作入口不得继续链接到已删除的 `crates/ant3-domain`。
5. 只有上述阻塞项有证据闭环后，才把阶段状态改为已完成，并开始阶段 15 的 App 接入。App 阶段不承担内核迁移和兼容清理。

### 当前结论

阶段 14 已完成 Storage 代码边界、依赖图、插件目录、版本标识和 ACP Board 主要运行闭环审计。ACP 同 daemon 跨 Run、daemon 重启、Board 暂停恢复、权限拒绝、官方 Codex ACP 结构化审查以及 SSH 正反向隧道已经有真实证据。设备网络切换和多设备运行矩阵仍未完成，因此阶段 14 暂不能关闭，阶段 15 暂不启动。

### 2026-12-23 · 隔离 daemon 复核

本轮使用用户已批准的临时目录 `/tmp/ant3-stage5-acp` 和端口 `51238`，未读取或修改正式 `ant3.db`。不带 Codex 配置启动 daemon 成功，实际观察到：

- `GET /health` 返回 `200`，响应为 `status=ok`、`product=Ant³`、`stage=kernel-preview`。
- 使用临时 token 请求 `GET /api/v1/settings` 返回 `200`，Core、并发和权限配置可以从 daemon 读取。
- 使用临时 token 请求 `GET /api/v1/diagnostics/capabilities` 返回 `200`，能力索引可以从 daemon 读取。
- 未提供 `instance_id` 的 Direct Run 请求由 HTTP 层返回 `422`，路由和结构化请求反序列化正常。

使用 `--codex-config-dir ~/.codex --model gpt-6.2-sol` 启动时在 Responses Provider 装配阶段返回 `codex_provider_missing`。当前 Codex 配置没有 Ant³ 需要的 `model_provider` 节点，Responses Provider 依赖的 Direct Run 和 Core Run 仍未在本轮执行。随后使用官方 `@agentclientprotocol/codex-acp@2.12.0` 作为显式 ACP executor，在同一隔离 daemon 上完成了 ACP Direct Run `f0fa1f1c3f1b4fa8afc5217e19389802`，输出 `ACP_DEPENDENCY_SMOKE`，报告为 `executor=codex`、`harness_backend=ant3-acp`、`stop_reason=end_turn`，对应事件已写入[Runtime 验收矩阵](14-runtime-acceptance-matrix.zh-CN.md)。daemon 已停止，临时目录已经删除。

本轮还修复了 queued Run 取消时的 Storage 类型错误。初始 `runs.report` 为 SQL `NULL`，旧读取路径按 `String` 解码会返回 `storage_column_type`。`crates/ant3-storage/src/repositories/runs/read_models.rs` 现在按 `Option<String>` 读取并展平空值。修复后的 queued ACP Run `9776a532e11e42e08fe8a3f3a21bc2a0` 和运行中 ACP Run `d696bd1073a843659b13f75f6b2b08ef` 都通过取消接口完成 `cancelled` 结算，详见运行矩阵。

## 历史记录：2026-12-23 增量（事务收口前）

提交 `bad7b3c` 之后的迁移仍在 `main` 上继续。Board root publish、Board reply continuation、Demand sweep、Board settlement 和审计启动的数据库调用继续收敛到 Storage typed API，Platform 的 `Store::board_transaction` 调用点从 4 个降为 1 个，SQLite API、Connection 和 Transaction 相关引用从 99 行降为 56 行，涉及文件从 19 个降为 16 个。

本轮仍未完成审计 reconcile 的最后事务入口迁移。Demand 已经移除裸事务参数，且 Trace、Assist、Workshop signal 和事件已收进 `DemandSweepCommand` 的单一 Storage 事务。Board settlement 的成员结算和审计启动已改用 Storage Repository command。回复续接、全量 root publish、Demand sweep、settlement 和审计启动代码检查通过，独立 daemon 运行验收尚未在本轮重跑。

当时 `HEAD` 为 `f6a6798`。本轮重新执行了 quickstart，实际输出为 `Ant³: 4 characters.` 和 `Duplicate delivery reused the settled run: true`。原生 check、严格 Clippy、边界检查、progress 检查和 diff 检查均通过。后续批次已删除最后的 `audit::reconcile` 事务入口，当前源码扫描结果见本文“2026-12-23 最新收口”。

随后新增了 `reconcile_terminal_storage` 和 `Database::settle_audit`。审计任务被取消、结果过期、结果摘要变更或 reviewer Run 已确认失败时，verification 结算、Fleet 完成、instance drain 和 `board.audit_settled` 事件现在先走 Storage typed command。reviewer dispatch、verdict/rework 和剩余的 audit coordinator 事务仍待迁移。

Pending audit 的 Fleet 创建、reviewer instance 检查和 reviewer Run dispatch 也已接入 `reconcile_pending_storage` 与 `Database::dispatch_audit`。剩余事务主要集中在已 dispatch reviewer 的 verdict、auto-rework 和 knowledge settlement。

已 dispatch reviewer 的 completed / failed Run 现在会先经过 `reconcile_verdict_storage`，accepted、changes-requested、inconclusive、review record、rework state、energy 和 Trace 的持久化由 `AuditVerdictCommand` 处理。剩余旧 coordinator 主要保留 knowledge settlement 和与旧 verdict 流程的兼容路径。

Accepted verdict 的 energy refund 和 accepted Trace 已纳入 `AuditVerdictCommand`。Knowledge settlement 仍依赖旧的 `colony_knowledge::settled` 事务函数，属于当前最后一组业务写入缺口。

Accepted verdict 的 knowledge settlement 现在经过 `settled_storage`，候选事实、coverage gap 和 source counts 通过 Storage typed read/write API 落库。旧 `colony_knowledge::settled` 仅保留给未经过 verdict prepass 的兼容路径。

## 历史记录：Platform SQL 迁移进度

迁移已恢复并按域提交到 `main`。当前完成的批次包括 Board task 投影、Board scope、required tools、pending questions、run control/wait、progress、reviews、verification、notes、energy、rework state、附件内联写入、保留附件 Blob 完整性复核、workshop source 登记、Fleet/Preset 读模型和写入、Chat/Workshop、Conversation、Workspace、Board transfer、Interaction commands、Delivery preflight、Chat conversation、Preset model reads、Reminder completion、Workshop signal、Messaging send、Messaging reconcile、公共 Lifecycle reconcile、Fleet reconcile、Fleet action、手动 Lifecycle drain、Audit verdict persistence、Workspace artifact signal、Trace deposit 和 Knowledge 用户编辑写入。最近提交为 `b30dcaf`、`82e5cad`、`6b647b9`、`2c4629d`、`88e90d5`、`00b0005`、`a71659f`、`a27a9e8`、`f91dfc6`、`40c928b`、`b25017a`、`a963cca`、`fd46fe2`、`b02aa93`、`fb13827`、`355e557`。所有这些批次均已推送到 `main`。

该历史阶段 Platform 仍保留直接 `rusqlite` 和事务入口，后续按域完成类型化替换。Self-select、Workshop、Board settlement、Fleet/Spawn 和审计协调器的迁移顺序与边界记录保留在本节，当前源码扫描结果以本文“2026-12-23 最新收口”表为准。Platform 的概率抽样、Capability 判断、预算决策、required tools 校验和机会决策继续属于业务编排职责，未整体搬入 Storage。

## 2026-12-23 最新收口

本轮已经完成上段所列的最后事务入口迁移。旧 `audit::reconcile`、`Store::board_transaction`、Platform 事务辅助函数及其 `rusqlite` 依赖已删除。审计 verdict command 现在同时负责审计状态、review record、自动返工、Preset experience、能量、Trace、Fleet/instance 收尾和 `board.audit_settled` 事件。

当前工作区重新扫描结果如下。

| 项目 | 当前结果 |
| --- | ---: |
| Platform SQL 关键字行 | 0 |
| Platform `rusqlite`、`Connection`、`Transaction` 引用 | 0 |
| Platform 直接 `rusqlite` Cargo 依赖 | 无 |
| Server、Worker、CLI、Link、Telemetry 直接 SQLite API | 0 |
| Storage 之外独立 `.sql` 文件 | 0 |
| `Store::board_transaction` 调用点 | 0 |

验证已通过 `/opt/homebrew/bin/cargo check --locked --workspace --all-targets`、`cargo clippy --locked --workspace --all-targets -- -D warnings`、`python3 .github/scripts/check-boundaries.py` 和 `python3 .github/scripts/render-progress.py --check`。阶段 14 仍需补齐真实 SSH 隧道、设备网络切换和多设备运行矩阵，不能因为代码检查通过就关闭阶段。
