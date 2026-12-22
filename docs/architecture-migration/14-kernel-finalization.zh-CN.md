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

## 2026-12-22 首轮复核

本轮以提交 `2c4629d` 为审计基线。工作区没有未提交修改。审计脚本使用当前源码重新计算，报告中的行数是源码行数，不等同于 SQL 语句数，也没有把 `tests/` 目录计入。

### 已通过的项目

- Workspace 元数据中的插件路径与目标架构一致。`ant3-core` 位于 `plugins/orchestrators/ant3-core`，`ant3-harness` 与 `ant3-acp` 位于 `plugins/harnesses/`，`ant3-models` 位于 `plugins/models/`，`ant3-mcp` 位于 `plugins/integrations/`，`ant3-telemetry` 位于 `plugins/observers/`，工具插件位于 `plugins/tools/`。
- `ant3-domain` 已从 workspace 和源码目录删除。依赖边界脚本通过，没有发现 workspace 依赖环，`ant3-distributed` 没有被 Core、Platform、Worker、Server 或 Link 的生产依赖闭包带入。
- `ant3-plugin-api` 提供 `API_VERSION = "1"`，`PluginManifest` 携带插件版本、API 版本和种类，Plugin Host 会拒绝不兼容的 API 版本。原生 Harness 另有 `HARNESS_API_VERSION = "1.0.0"`。
- HTTP 路由和 Link 的公开入口继续使用 `/api/v1`。MCP 仍是 `plugins/integrations/ant3-mcp` 的外部 MCP Server 适配器，CLI 的 MCP stdio 入口经本机 HTTP 访问宿主。
- `python3 .github/scripts/check-boundaries.py` 通过。`python3 .github/scripts/render-progress.py --check` 通过。

### 阻塞项

#### 1. Storage 仍不是全部生产 SQL 的唯一所有者

阶段 3 的 Platform SQL 下沉已完成 SQL 文本迁移，但事务类型边界仍未收口。按当前工作区重新扫描，`crates/ant3-platform/src` 的 SQL 语句关键字行已为 0，仍有 67 行 `rusqlite`、`Connection` 或 `Transaction` 相关引用，分布在 17 个文件，事务封装调用点已从 10 个降为 1 个。Board 操作者取消、普通 root publish（含 inline / preserved attachment、引用任务 context、无 reply route 的 provision publish、无 lineage participation 与 checkpoint lineage successor）、Schedule create/cancel/title/acceptance/reminder/rule/instructions update、clarification transfer、无 reply continuation（含 attachments）、Board task read view 和 Board provision 已改为 Storage-owned typed command。Direct Run、Preset experience、Run 只读查询、Fleet/Schedule 只读模型、Trace 只读模型、Audit read models、Energy commands、Board routing admission、Colony memory commands、Knowledge read queries、Preset configuration reads、Self-select pool reads、Chat reads、Channel message publishing、direct approval commands、Learning reads、Preset deletion commands、Workshop knowledge projection reads、private learning writes、approval request commands、Note CAS persistence、Interaction commands、Delivery preflight、Chat conversation、Preset model reads、Reminder completion、Workshop signal、Messaging send、Builtin preset compatibility migration、手动 Lifecycle drain、Audit verdict persistence、Workspace artifact signal 和 Trace deposit、本批本地、远程 Lease 结算和 Runs startup recovery、Board execution prompt 只读装配、Preset publish、remote tool permit、Lease claim recovery、Lease candidate claim、standalone self-select candidate read / claim、Board settlement 后置 self-select 调用、assistance claim plan、wandering pool preparation、wandering fleet creation、typed Core enabled read 和 Schedule list/pause/resume 已改为 Storage-owned command 或 repository API。Server 当前没有发现直接 SQL 字符串。Platform 的 `Cargo.toml` 仍直接声明 `rusqlite`，并且以下目录仍直接接收或传递数据库事务：

```text
crates/ant3-platform/src/control/
crates/ant3-platform/src/collaboration/
crates/ant3-platform/src/colony_knowledge/
crates/ant3-platform/src/scheduling/
crates/ant3-platform/src/workspaces/
crates/ant3-platform/src/storage/
```

这些代码包含 Board、Runs、Fleet、Preset、能量、痕迹、工作区历史、知识和协作消息等域。SQL 已按 Repository 域下沉到 `crates/ant3-storage/src/repositories/`，下一步必须继续移除上层的裸事务参数、`Store::transaction` 和 `Store::board_transaction`。`Store::lock` 与上层 `Connection` 入口已在本批移除。DDL 与迁移继续只放在 `crates/ant3-storage/migrations/sqlite/`。业务规则仍保留在 Platform，不把事务收口误写成业务规则迁移。

#### 2. ACP 遗留运行验收尚未清零

阶段 5 的全新数据库 Board `task()` 回执投影、真实 Board ACP、权限审批、Timeline 游标、取消和启动失败结算已经完成验收。Board ACP Run `6395a81a72ca402fac0eb6601a6c7003` 使用官方 Codex ACP 完成，权限 Run `494402503c274dc88f15a936847f4c` 的 `run.question`、`run.approval_decided` 和 ACP 回执均已记录，取消 Run `fe174f4c6eb54a919d61489b242c7e7a` 最终为 `cancelled`，失败 Run `9a3dc10373bc4e6291176532f5c92b8d` 保留 `execution.acp_failed` 和 `run.settled(state=failed)`。跨 Run、暂停恢复和 daemon 重启后的 ACP session 恢复仍未实现。

#### 3. 配置来源已形成公开 precedence 契约

配置入口已经按配置族记录实际 precedence、密钥来源和例外。当前规则见[配置来源与 precedence](14-config-precedence.zh-CN.md)。Board legacy 开关、managed model service、Search 凭证和 ACP executor 清单各自保留明确例外，阶段 15 只调用 daemon 配置接口，不直接读取数据库或配置文件。

#### 4. 真实 daemon 验收矩阵已建立

Direct Run、Core Run、ACP Run、CLI、MCP、HTTP Gateway、配对撤销和 SSH transport 的现有真实验收已经汇总到[Runtime 验收矩阵](14-runtime-acceptance-matrix.zh-CN.md)。MCP stdio 已在当前 `main` 复核到 `2026-07-28` 协议协商。多设备分布式协作继续按阶段 13 标记为开发中，SSH 正反向隧道和写入型 MCP 场景仍是矩阵缺口。

### 阶段 14 的收口顺序

1. 先保持本报告中的 SQL 阻塞项为未完成，按 Board、Runs、Fleets、Presets、Workspace、Knowledge、Telemetry 和协作消息的 Repository 域继续迁移。每个域都必须移除上层 `rusqlite` 类型、连接和 SQL 字符串，再进入下一个域。
2. 阶段 5 的 Board ACP、审批、取消、时间线和失败结算已经完成记录。后续只需处理跨 Run、暂停恢复和 daemon 重启后的 ACP session 恢复。
3. 按配置 precedence 文档收口新增配置键，新增入口必须加入配置表和对应服务 API。
4. 更新旧路径文档。迁移历史中的 `ant3-domain` 文本可以保留作为历史记录，当前源码结构和操作入口不得继续链接到已删除的 `crates/ant3-domain`。
5. 只有上述阻塞项有证据闭环后，才把阶段状态改为已完成，并开始阶段 15 的 App 接入。App 阶段不承担内核迁移和兼容清理。

### 当前结论

阶段 14 已开始，依赖图、插件目录、版本标识和 ACP Board 运行闭环审计通过。Storage SQL 文本边界已经完成，事务类型边界、ACP session 恢复和统一 daemon 验收矩阵仍未完成，因此阶段 14 暂不能关闭，阶段 15 暂不启动。

## 2026-12-23 增量

提交 `bad7b3c` 之后的迁移仍在 `main` 上继续。Board root publish、Board reply continuation、Demand sweep、Board settlement 和审计启动的数据库调用继续收敛到 Storage typed API，Platform 的 `Store::board_transaction` 调用点从 4 个降为 1 个，SQLite API、Connection 和 Transaction 相关引用从 99 行降为 56 行，涉及文件从 19 个降为 16 个。

本轮仍未完成审计 reconcile 的最后事务入口迁移。Demand 已经移除裸事务参数，且 Trace、Assist、Workshop signal 和事件已收进 `DemandSweepCommand` 的单一 Storage 事务。Board settlement 的成员结算和审计启动已改用 Storage Repository command。回复续接、全量 root publish、Demand sweep、settlement 和审计启动代码检查通过，独立 daemon 运行验收尚未在本轮重跑。

当前 `HEAD` 为 `f6a6798`。本轮重新执行了 quickstart，实际输出为 `Ant³: 4 characters.` 和 `Duplicate delivery reused the settled run: true`。原生 check、严格 Clippy、边界检查、progress 检查和 diff 检查均通过。最后的 `audit::reconcile` 仍保留 Platform 事务，阶段 14 不能据此关闭。

随后新增了 `reconcile_terminal_storage` 和 `Database::settle_audit`。审计任务被取消、结果过期、结果摘要变更或 reviewer Run 已确认失败时，verification 结算、Fleet 完成、instance drain 和 `board.audit_settled` 事件现在先走 Storage typed command。reviewer dispatch、verdict/rework 和剩余的 audit coordinator 事务仍待迁移。

Pending audit 的 Fleet 创建、reviewer instance 检查和 reviewer Run dispatch 也已接入 `reconcile_pending_storage` 与 `Database::dispatch_audit`。剩余事务主要集中在已 dispatch reviewer 的 verdict、auto-rework 和 knowledge settlement。

已 dispatch reviewer 的 completed / failed Run 现在会先经过 `reconcile_verdict_storage`，accepted、changes-requested、inconclusive、review record、rework state、energy 和 Trace 的持久化由 `AuditVerdictCommand` 处理。剩余旧 coordinator 主要保留 knowledge settlement 和与旧 verdict 流程的兼容路径。

Accepted verdict 的 energy refund 和 accepted Trace 已纳入 `AuditVerdictCommand`。Knowledge settlement 仍依赖旧的 `colony_knowledge::settled` 事务函数，属于当前最后一组业务写入缺口。

Accepted verdict 的 knowledge settlement 现在经过 `settled_storage`，候选事实、coverage gap 和 source counts 通过 Storage typed read/write API 落库。旧 `colony_knowledge::settled` 仅保留给未经过 verdict prepass 的兼容路径。

## Platform SQL 迁移进度

迁移已恢复并按域提交到 `main`。当前完成的批次包括 Board task 投影、Board scope、required tools、pending questions、run control/wait、progress、reviews、verification、notes、energy、rework state、附件内联写入、保留附件 Blob 完整性复核、workshop source 登记、Fleet/Preset 读模型和写入、Chat/Workshop、Conversation、Workspace、Board transfer、Interaction commands、Delivery preflight、Chat conversation、Preset model reads、Reminder completion、Workshop signal、Messaging send、Messaging reconcile、公共 Lifecycle reconcile、Fleet reconcile、Fleet action、手动 Lifecycle drain、Audit verdict persistence、Workspace artifact signal、Trace deposit 和 Knowledge 用户编辑写入。最近提交为 `b30dcaf`、`82e5cad`、`6b647b9`、`2c4629d`、`88e90d5`、`00b0005`、`a71659f`、`a27a9e8`、`f91dfc6`、`40c928b`、`b25017a`、`a963cca`、`fd46fe2`、`b02aa93`、`fb13827`、`355e557`。所有这些批次均已推送到 `main`。

Platform 仍保留直接 `rusqlite` 和事务入口。下一批处理裸事务入口的类型化替换，重点是 `Store::board_transaction` 以及 Board、Runs、Fleets 创建和 Spawn、Schedules、Demand、Coverage、Colony Environment、Knowledge harvest、Learning 和 Preset 模块的 `Transaction` 参数。Self-select enabled sweep 已按域拆分，候选 read model、typed claim、assistance claim plan、wandering pool preparation、wandering fleet creation、typed Core enabled read 和 assistance read model 已迁入 Storage，Board settlement 已移除旧 sweep 事务调用。Workshop Offer / Take / Release / Recruit / Challenge / Open / Converge / Assess、Workshop goal view、Workshop gap projection、Workshop signal、Board signal call-site、Web page recovery wrapper、Coverage current / view wrapper、Board task view wrapper、task tools wrapper、task ids wrapper、Workshop goal Platform wrapper、Workshop cycle / active / closing wrappers、Board progress 以及旧 Settings shared-section transaction API 清理已完成，Platform 保留概率抽样、Capability 判断、预算决策、required tools 校验和机会决策。Fleet / Spawn 业务仍按独立域继续迁移。阶段 3 和阶段 14 继续保持进行中，SQL 文本清零不等于 Storage 边界最终完成。
