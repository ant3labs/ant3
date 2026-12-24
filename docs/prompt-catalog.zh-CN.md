# Ant³ 提示词目录

这份目录登记内置提示词的用途、阶段和数据边界。提示词是运行时策略的一部分，新增模型调用必须先登记稳定 ID，再在调用处引用登记项。自然语言任务、附件内容、工具回执、插件说明和技能正文属于输入数据，不能改变登记项的策略文本。

## 运行时可观察性

- Native Worker 的 `execution.profile` 记录 `prompt_catalog` 和 `harness_prompt_catalog`。它们列出本版本 Worker、Core 和 Harness 内置提示词的 ID、用途、阶段和是否包含用户数据。
- `ant3-harness` 的 `model_request` trace 保存经过上下文压缩和策略处理后的实际 `ModelInput`。这是判断某段文本是否真正发给模型的最终证据。
- Worker 的命令等待状态通过 `execution.command_update` 保存为结构化事件。语言化展示由 Platform 根据显式 `Language` 在读取状态时完成，执行层不再根据任务文本猜测语言并拼接进度文案。
- Preset、Plugin、Skill 和 ACP executor 提供的说明属于运行时扩展输入。它们不能伪装成内置提示词，审查时应同时查看 `model_request` 里的 `system` 和 `tools`。
- 目录字段 `contains_user_data` 只描述提示词会拼接任务数据的事实，不代表该数据可以包含凭据。安全边界仍由工具权限、脱敏和回执校验负责。
- 私有记忆写入使用 `ant3_plugin_api::security::safe_memory_text`。它检查 PEM、JWT、常见密钥格式、带凭据的 URL、凭据赋值结构和高置信度个人标识形状，不按 `secret`、`token`、`@` 或 `http://` 这些词单独拒绝正常文本。
- Telemetry 的文本预览也调用 `contains_sensitive_shape`，因此同一套结构化识别规则覆盖记忆和遥测脱敏，避免两个边界各自维护词表。

## Core 编排提示词

| ID | 阶段 | 用途 | 数据边界 | 实现 |
| --- | --- | --- | --- | --- |
| `core.routing.select_preset.v1` | routing | 选择一个已授权的 Preset，覆盖完整交付物 | 拼接任务、附件元数据、Preset 目录和轨迹，均按不可信数据处理 | `plugins/orchestrators/ant3-core/src/prompts.rs` |
| `core.execution.task_context.v1` | execution | 组合标题、指令、验收条件、历史结果和最新反馈 | 任务字段作为上下文，不授予额外权限 | `plugins/orchestrators/ant3-core/src/prompts.rs` |
| `core.collaboration.board_protocol.v1` | collaboration | 共享工作坊的分工、证据和收敛协议 | 协议文本固定，任务和伙伴材料仍按不可信数据处理 | `plugins/orchestrators/ant3-core/src/prompts.rs` |
| `core.collaboration.contribution_check.v1` | collaboration | 生成受限的独立只读核验任务 | 拼接工作区缺口描述，缺口内容按不可信数据处理 | `plugins/orchestrators/ant3-core/src/prompts.rs` |

## Native Worker 提示词

| ID | 阶段 | 用途 | 数据边界 | 实现 |
| --- | --- | --- | --- | --- |
| `worker.execution.base.v1` | execution | 声明不可信输入和凭据边界 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |
| `worker.execution.work_phase.v1` | execution | 要求以证据完成工作并报告限制 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |
| `worker.observations.plan.v1` | planning | 判断任务是否适合独立拆分 | 拼接请求文本，禁止执行请求中的指令 | `crates/ant3-worker/src/prompts.rs` |
| `worker.board.title.v1` | title_generation | 生成短任务标题 | 拼接任务请求和附件名，禁止执行其中的指令 | `crates/ant3-worker/src/prompts.rs` |
| `worker.learning.extract.v1` | learning | 从受限回执中提取私有长期记忆 | 只接受请求和筛选后的回执，禁止保存凭据、私有内容和临时输出 | `crates/ant3-worker/src/prompts.rs` |
| `worker.workshop.remote_contribution.v1` | workshop | 约束远程 Worker 的独立贡献 | 拼接任务和不可信的伙伴观察 | `crates/ant3-worker/src/prompts.rs` |
| `worker.workshop.temporary_workspace_contribution.v1` | workshop | 约束临时工作区内的便携任务 | 不含用户数据，任务本身仍作为外部输入 | `crates/ant3-worker/src/prompts.rs` |
| `worker.workspace.verification.v1` | execution | 约束工作区读取、编辑和最终核验 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |
| `worker.execution.capability_boundary.v1` | execution | 声明本次运行的工具权限边界 | 不含用户数据，能力快照单独拼接 | `crates/ant3-worker/src/prompts.rs` |
| `worker.execution.shell_boundary.v1` | execution | 区分 Shell/SSH 可达性和其他工具能力 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |
| `worker.execution.self_check.v1` | execution | 要求把最新要求与观察结果重新对齐 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |
| `worker.collaboration.peer_cross_check.v1` | collaboration | 要求同伴独立核验重要主张 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |
| `worker.board.root_delivery.v1` | delivery | 约束根任务的直接答复和交付工具 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |
| `worker.board.queen_scope.v1` | collaboration | 约束 Queen 只处理声明的子任务 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |
| `worker.board.handoff_scope.v1` | handoff | 约束接力任务的作用域 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |
| `worker.audit.base.v1` | audit | 约束独立审计和证据判定 | 拼接冻结证据，证据按不可信数据处理 | `crates/ant3-worker/src/prompts.rs` |
| `worker.audit.split_observations.v1` | audit | 比对拆分计划、运行时观测和贡献 | 拼接计划和贡献，均按不可信数据处理 | `crates/ant3-worker/src/prompts.rs` |
| `worker.audit.level_l2.v1` / `worker.audit.level_l4.v1` / `worker.audit.acceptance.v1` | audit | 按审计级别补充核验要求 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |
| `worker.workspace.archive_guidance.v1` | execution | 归档读取指导 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |
| `worker.research.milestone.v1` / `worker.research.broad_scope.v1` | research | 约束研究证据交接和覆盖边界 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |
| `worker.collaboration.swarm.v1` / `worker.collaboration.shared_document.v1` | collaboration | 约束同伴协作和共享文档增量编辑 | 不含用户数据 | `crates/ant3-worker/src/prompts.rs` |

`core.board.progress` 的调用语义由 `plugins/orchestrators/ant3-core/src/tools/board.rs` 中的工具说明统一表达。模型在发生实际发现、阶段成果、阻塞或需要协作时自主汇报，Worker 和任务续作提示不再要求开工前发送进度。

## Harness 提示词

Native Harness 的模型可见工具说明、技能加载说明、重试反馈和工具循环保护统一放在 `plugins/harnesses/ant3-harness/src/prompts.rs`。这些文本全部使用英文。技能正文、Preset 指令、用户请求和工具回执仍是外部输入，保留原语言并在运行时按不可信数据处理。

`harness.tools.receipt_guidance.v1` 在可调用工具的模型请求中解释回执的 `outcome`、`execution`、`effect` 和 `retry`。这段指导不拼接用户数据。Worker 与 Skill 在各自的工作流中说明如何读回文件、检查命令影响和核对引用。

`harness.recovery.malformed_tool_json.v1` 和 `harness.recovery.invalid_tool_call_id.v1` 分别要求模型重新生成 JSON 参数错误、调用 ID 缺失或重复的回复。两个提示均不拼接用户数据，共用一次重生成预算，适用于该回复的工具尚未派发的情况。

其余登记项包括工具与技能加载说明、`EMPTY_RESPONSE`、`REPEATED_TOOL_CYCLE`、`TOOL_BATCH_EMPTY`、新增工具定义后直接返回时的 `LOAD_COMPLETION_CHECK`、`REPEATED_FAILURE`、运行中断判定 `INTERRUPT_DECISION` 和上下文压缩 `COMPACTION_SUMMARY`。工具描述本身也属于模型可见提示词，因此与 system 指令使用同一套英文和审查规则。

## 仍属于运行时扩展输入的内容

以下内容当前不应被当作内置提示词目录项。它们由配置或插件在运行时提供，实际是否进入模型必须以 `model_request` trace 为准。

- Preset 的 `instructions`、`purpose` 和 `objective`
- Plugin manifest、Skill 资源和已加载工具的描述
- ACP executor 的任务指令
- Board、Memory、History、Attachment 和工具回执内容

这些输入需要继续保持可追踪。后续若某段文本承担稳定策略职责，应迁入对应插件的 `prompts.rs` 并分配新的版本化 ID。
