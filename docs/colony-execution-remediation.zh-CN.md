# Ant³ 蚁群执行稳定性整改方案

2026-12-24 · 第一、二、三批已实现

## 1. 目标与事故基线

用户发出「尽可能多启动蚂蚁」的任务时，Ant³ 可以提前拆出独立专题，让已经具备条件的工作并行推进。每次模型请求按实际服务容量入队。模型缓慢、暂时过载或单个专题失败时，已完成证据应持续可见，最后能汇总可交付结果并说明缺项。

下表取两次 Rattle 调研的**首个执行轮次**。Luna 在 13:33 另有一次续办，其用量和结果归入续办轮次。时间为北京时间。

| 观察项 | Mac Studio Qwen3.8-Flash-Next | gpt-6-luna |
| --- | --- | --- |
| 首轮时段和结果 | 11:29:47–11:55:48，主任务失败 | 12:22:31–12:46:55，主任务阻塞 |
| 执行与交付 | 10 个 Run，峰值 9 只同时执行。子任务 1 完成、3 失败、5 连带取消，留下两条共享笔记 | 14 个 Run。9 个子任务完成，1 个阻塞、1 个失败、3 个尚未开始即取消，留下六条共享笔记 |
| 直接触发 | 主蚁和三个专题收到 `prefill_memory_exceeded`。oMLX 预计预填充峰值 65.58–67.68 GB，当时允许上限约 64.6 GB | 「学术提及与同名歧义核查」第 44 轮以 `provider_incomplete` 结束，回执缺少供应商原因 |
| 故障传播 | 主蚁结算失败后取消 5 个已在执行的子任务，事件原因是 `goal_owner_stopped` | 失败专题下由该 Run 暂存的 3 个任务因 `source_run_failed` 取消。上一级专题和根任务先后以 `board_child_failed` 阻塞，已经完成的结果未进入最终汇总 |
| 用量记录 | 83 轮模型请求开始，74 轮回传用量，合计 2,264,363 Token，输入缓存命中率 76.40%。183 次工具调用，27 次错误 | 184 轮模型请求开始，181 轮回传用量，合计 7,054,262 Token，输入缓存命中率 90.46%。174 次工具调用 |

Token 为供应商回传的输入与输出之和，缓存输入包含在输入内。Qwen 记录到的两次独立 DeepSeek 搜索按公开单价约 ¥0.01，自托管算力和电费未计。Luna 实际账单未核实。两轮的拆题结构和输入不同，数字用于建立各自基线，模型效率与价格应通过同条件对照评估。[DeepSeek 计价说明](https://api-docs.deepseek.com/zh-cn/guides/search/)

Qwen 的应用内子任务调度低于 0.4 秒。专题并发启动后，已完成模型请求的中位耗时由 21 秒增至 131 秒，P90 由 86 秒增至 340 秒。模型服务独立的排队和推理耗时在这次记录里缺失。工具列表稳定的续轮缓存命中 83.49%，工具列表变更的续轮命中 18.10%，后一组仅 7 轮。Luna 在整体高命中率下仍因单个末级专题阻塞交付，因此恢复、容量和上下文各有独立的验收指标。

### Luna 续办 · 汇总结果提交后反复派发

13:33:06 发起续办，只补查失败的学术与同名分支。13:34:37 工作坊已确认唯一补查项有证据支持，覆盖缺口清零。首个根任务 Run 于 13:34:53 完成并提交汇总，但任务板随后记录「已结算 0 项」并转入等待，唤醒阶段又读到「已结算 1 项、待处理 0 项」，随即派发同一根任务。

同一轮续办累计出现 **99 次等待、99 次重新就绪**。首份汇总之后又完成 **98 个根任务 Run**，重复部分已回传 **7,114,136 Token**，最后一个在途 Run 于 14:05:39 随用户取消结束。截图中的工蚁 2402、2403 对应两个独立的 Luna Run，均有模型调用及成功的交付回执。

复核时按根任务、执行轮次与 Run 关联 `ant3.db` 中的任务板、模型事件、运行报告、工具回执及共享笔记。已开始但缺用量的请求单独计数，包含失败或取消前可能消耗的计算。

## 2. P0 · 先修故障分类和任务结算

### 修正等待计数，完成汇总后结算

- **统一计数口径。** [Platform 的 `park_mutations` 与 `wake_mutations`](../crates/ant3-platform/src/scheduling/board/mod.rs#L1544) 都以 [`settled_count`](../plugins/orchestrators/ant3-core/src/workshop/swarm.rs#L81) 作为已结算数，再用总数减去已结算数得到待处理数。当前等待分支把两者算反，导致已完成专题被当成待处理专题。
- **按工作是否推进决定派发。** 当待处理数和覆盖缺口均为零、汇总回执已提交时，进入正常结算或既定验收流程。等待期间，以当前执行轮次的等待位置和可推进的专题、证据或用户输入变化为依据唤醒。覆盖缺口检查和模型恢复仍走各自受限的重试路径。
- **重复投递只推进一次。** 复用 [任务板结算事务](../crates/ant3-storage/src/repositories/board_reconcile.rs)，检查当轮任务状态与来源 Run。在并发调度、事件重放或进程恢复时，同一批可用结果只触发一次汇总。历史卡片仍能追溯到各自的 Run。

### 保留模型服务送回的原因

| 错误类别 | 处理方式 |
| --- | --- |
| 过载或限流 | 识别结构化信号，例如 oMLX 的预填充内存拒绝、服务限流和 `Retry-After`。按服务冷却，允许在恢复预算内重试。单个请求持续被拒时检查是否能缩短输入，或让用户调整服务 |
| 明确的上下文或输出上限 | 按供应商原因处理。输入超限优先压缩历史或按证据引用分页。输出达限时从已保存内容继续，或重做尚未被接纳的一轮 |
| 响应未完成 | 保留 Responses 的终止事件类型、`incomplete_details.reason` 和原始错误码。流提前结束、供应商主动拒绝和输出达限分别处理。原因缺失时，按未知终止标记，只有能确认该轮未接纳需执行的工具且满足重试条件时才做有限恢复 |
| 认证、配置、权限或内容限制 | 停在需要用户处理或任务受限的状态，显示经脱敏的原因。恢复以凭据、授权或实际输入有变化为前提 |

在 [ModelBackend 契约](../crates/ant3-plugin-api/src/model.rs)、[供应商错误映射](../plugins/models/ant3-models/src/errors.rs)、[Responses 流解码](../plugins/models/ant3-models/src/openai_responses/streaming.rs) 和[通用流接收](../plugins/models/ant3-models/src/streaming.rs) 处理协议差异。Harness、Core 和客户端读取同一结构化分类。兼容旧的 `provider_http_400` 和 `provider_incomplete` 记录。容量事件进入模型服务统计，执行质量和信息素评分使用经归因的执行结果。

### 按任务依赖决定失败影响

1. **主蚁遇到可恢复故障**。先持久化当前 Run 的检查点与恢复原因，进入等待。已授权且依赖齐备的独立专题继续，完成结果直接进入工作坊。恢复后从原轮次的检查点汇总；超过恢复预算时用现有材料收尾，或明确指出还需用户决定的缺项。
2. **末级专题遇到可恢复故障**。仅接续该专题，保留同级成果。重试耗尽后，根据实际依赖传播状态。可独立验收的调研项记为缺项并汇总其余结果；必须完成的前置项才阻塞依赖它的后续工作。依赖关系复用工作坊与任务板的结构化记录；若现有记录缺少必要性字段，在生成分工时显式声明并校验。旧任务沿用原有验收约束。
3. **已暂存但依赖来源尚未提交的子任务**。保留暂存语义，来源 Run 安全恢复并提交后才激活。来源终止或授权撤销时收回这些子任务。
4. **显式取消和副作用不明**。用户取消整项任务时沿用整树取消。已提交的写入和外部操作通过回执去重。只有能确认未执行，或已有受支持的幂等方式时才自动重试；结果未知时等待核对。恢复动作绑定 Run、检查点和当前租约代次，事务内核验抢占、取消及重复结算。

在 [Core 结算策略](../plugins/orchestrators/ant3-core/src/scheduling/settlement.rs) 和 [Platform 父子任务结算](../crates/ant3-platform/src/scheduling/board/mod.rs) 修改两条故障传播路径。使用 [Run 等待与结算](../crates/ant3-storage/src/repositories/runs/settlement.rs)、[任务板事务](../crates/ant3-storage/src/repositories/board_reconcile.rs)、[执行租约](../crates/ant3-storage/src/repositories/leases.rs) 和 [Harness 会话检查点](../plugins/harnesses/ant3-harness/src/session.rs) 持久化恢复条件与证据。已有终态的历史任务可通过继续入口处理，当次恢复的来源在历史里可追溯。

## 3. P0 · 按模型服务调度请求

任务板并发用于限制工作项与 Worker 生命周期，模型服务并发用于保护推理队列。抓取、读文件及本地计算结束后，只有在下一次模型请求发送前才占用模型名额。流结束、请求终止或取消后释放本地名额；如果供应商未确认远端请求结束，容量管理以可观测反馈为准。

- **集中入口。** 在宿主授权后的 ModelBackend 调用处接入同一套容量管理，覆盖同进程内使用同一服务的主任务、子任务、路由、标题与记忆提炼。不同模型别名若共用后端，可通过模型服务设置归到同一容量组。优先让已有证据的汇总请求得到执行机会，同时保证其他任务能轮到。低优先级辅助请求在容量紧张时让位。
- **动态退避。** 每个服务从配置或已验证的并发起点开始。收到明确的过载、限流或服务可用性信号时暂缓新请求，成功回执恢复后逐步回升。模型耗时增加时照常上报等待和输出。长退避沿用可持久化的 Run 等待状态，释放 Worker 执行名额，唤醒后重新认领。
- **执行范围。** 首版以一个 Ant³ 宿主可见的模型调用为范围。多个 Worker 或其他应用直连共享后端时，由共同网关或推理服务统一执行总额度。外部 ACP 的模型队列和会话恢复使用执行器声明的能力。自动切模型或改用付费服务需要符合已有配置和授权。

服务配置由 [Platform 模型服务](../crates/ant3-platform/src/storage/model_services.rs) 装配。宿主级队列由 [Plugin Host](../crates/ant3-plugin-host/src/lib.rs) 在授权之后接入，同时覆盖 Run 内激活与 `HostedModel` 两条路径。[Worker](../crates/ant3-worker/src/runner.rs) 传入任务与调用用途，[模型插件](../plugins/models/ant3-models/src/transport.rs) 提供结构化容量反馈。配置、可跨进程恢复的等待与凭证继续由 Storage 写入 `ant3.db`；单进程请求队列使用内存状态。

## 4. P1 · 缩短编排与上下文，补齐运行信息

| 整改项 | 实施内容 | 代码落点 |
| --- | --- | --- |
| 分工一次提交 | 批量校验任务、执行环境和必需工具。逐项回执包含已创建、已有同项、待认领或具体参数错误。已有同项返回其稳定任务标识，后续跟踪同一条记录。Qwen 首批八次开题因可跨环境标记与网页工具冲突被拒，随后又有八次无新增的重复招募 | [工具定义](../plugins/orchestrators/ant3-core/src/tools/board.rs) · [工作坊编排](../crates/ant3-platform/src/scheduling/board/workshop.rs) · [工作坊存储](../crates/ant3-storage/src/repositories/board_workshop.rs) |
| 证据逐段交付 | 专题先保存可核验结论、来源和未核实项。汇总优先拉取短结果，需要原文时按引用和页码读取。保留已有授权校验，回执区分取回内容、结果为空、截断和外部失败 | [工作坊存储](../crates/ant3-storage/src/repositories/board_workshop.rs) · [搜索与读取](../plugins/tools/ant3-search/src/web/mod.rs) · [会话历史](../plugins/harnesses/ant3-harness/src/session.rs) |
| 工具定义与前缀稳定 | 首轮准备已声明且已授权的必需工具列表，按确定顺序编码，后续需要新能力时再加载。上下文增长时复用现有历史裁剪或压缩，并记录工具目录变化。将正在维护的工具名、参数和回执契约作为唯一来源 | [Harness 执行](../plugins/harnesses/ant3-harness/src/engine.rs) · [模型请求编码](../plugins/models/ant3-models/src/wire.rs) · [工具契约设计](tool-contract-design.zh-CN.md) |
| 运行进度和真实成本 | 按根任务、轮次、Run、请求和尝试关联事件。记录 Run 排队、等待模型容量、请求发出、首个输出、终止原因及 Token 回执。使用 HTTP 发出到首个输出的时间衡量端到端等待，仅在服务回传时显示其内部排队和预填充。区分未知用量、预算能量和实际费用；按首轮、稳定续轮、工具变更与请求用途分组看缓存 | [事件契约](../crates/ant3-plugin-api/src/execution.rs) · [Worker](../crates/ant3-worker/src/runner.rs) · [遥测插件](../plugins/observers/ant3-telemetry/src/lib.rs) |
| 让用户看见下一步 | Mac 与 iOS 使用同一套状态原因，时间线显示「等待模型容量」「部分结果已保留」「等待必要专题」「可继续补查」以及真实终态。最终状态从结算事件投影。可选的记忆提炼在主任务结果持久化后安排，单列用量和失败 | [执行事件投影](../crates/ant3-platform/src/collaboration/chat_execution.rs) · [记忆提炼](../crates/ant3-worker/src/learning.rs) · `ant3-app/apps/macos-rust/src/chat.rs` · `ant3-app/apps/ios/Ant3/Runtime/Activity.swift` |

## 5. 实施与发布顺序

| 批次 | 交付物 | 通过条件 |
| --- | --- | --- |
| 1 · 故障分类与结算 | 修正等待计数与重复汇总，保留供应商原因和部分结果，限制自动重试与故障传播 | Luna 续办提交汇总后新增派发为 0。重现 Qwen 容量故障和 Luna 响应不完整时，已提交结果仍可阅读，独立分支可继续，必需依赖失败和用户取消均有准确提示 |
| 2 · 模型服务容量 | 宿主队列、按服务退避、长等待重新认领、恢复与取消事件 | 同服务请求服从额度；其他服务和工具工作继续；取消、重启、服务恢复后租约和名额可回收 |
| 3 · 编排、上下文与客户端 | 批量分工、短证据回执、工具前缀稳定、用量和状态投影 | 完成相同范围与验收口径的任务，能比较端到端耗时、完成率、Token 和缓存阶段。Mac、iOS 对同一任务展示相同结果与缺项 |

先提交内核契约，再由客户端消费新增字段。读取缺字段的旧事件时沿用现有状态展示，历史账本保留原始事实。若需要存储迁移，由 `ant3-storage` 在现有数据库内执行，通过升级前数据库副本验证旧事件、已完成证据和待恢复 Run。按服务配置逐步开启容量策略，回退时保留用于人工接续的状态和操作回执。

## 6. 改动内容、文件与 Cargo crate

以下路径以各自仓库为根。内核落点按 `ant3` 的 Cargo package 名标注，macOS 对应 `ant3-app` 的 `ant3-desktop`，iOS 对应 Xcode 的 `Ant3` target。表中列出当前源码入口及计划改动，涉及持久化或接口扩展的文件按触发条件纳入当批。

### 6.1 第一批 · 结算缺陷与故障恢复

第一批实现采用同 Run 恢复。原生 Harness 在失败的模型轮次接纳任何工具调用前结束该轮，并确认会话已保存；Storage 在现有等待表中最多安排两次恢复，基础延时为 5 秒和 20 秒。按供应商 `Retry-After` 延长，超过 120 秒留待人工处理。模型输出达限时接续已保存的内容，明确的输入超限允许走一次已有上下文压缩路径。可选专题通过分工工具的 `optional` 声明，数据库版本 48 为历史分工保留必需语义。主蚁耗尽恢复预算时，已启动的独立专题继续。它们结算后将已有证据和缺项保存到根任务结果，保留模型失败原因。用户可以基于这份材料继续。

| 改动 | Cargo crate 与文件 | 要改的行为 |
| --- | --- | --- |
| **P0，可独立提交 · 修正 Luna 重复汇总的计数** | `ant3-platform` · [crates/ant3-platform/src/scheduling/board/mod.rs](../crates/ant3-platform/src/scheduling/board/mod.rs#L1544)。复用 `ant3-core` · [plugins/orchestrators/ant3-core/src/workshop/swarm.rs](../plugins/orchestrators/ant3-core/src/workshop/swarm.rs#L81) 的 `settled_count` | 在 `park_mutations` 直接取 `settled_count(&items)`，只计算一次 `open = items.len() - settled`。`wake_mutations` 已使用正确的已结算数。核对两边的事件字段含义一致。待处理数和覆盖缺口均为零时，`reconcile_with_policy` 继续走既有任务结算或验收路径。该补丁只改 Platform 的计数调用点，可先用实际任务验收。 |
| **P0 · 防止同一批结果重复唤醒** | `ant3-platform` · [board/mod.rs](../crates/ant3-platform/src/scheduling/board/mod.rs#L1586)；`ant3-core` · [workshop/swarm.rs](../plugins/orchestrators/ant3-core/src/workshop/swarm.rs#L97)；`ant3-storage` · [board_reconcile.rs](../crates/ant3-storage/src/repositories/board_reconcile.rs)、[board_transitions.rs](../crates/ant3-storage/src/repositories/board_transitions.rs)、[board_workshop.rs](../crates/ant3-storage/src/repositories/board_workshop.rs) | Platform 按工作坊轮次读取等待位置，Core 的 `should_wake` 用同一轮次的状态判断是否产生可推进结果。Storage 在写入 `ResumeParent` 和相应事件的同一事务中核对根任务仍在等待、等待记录及来源 Run 仍有效，只有实际推进才记就绪事件。优先复用现有轮次、等待事件序号与 Run 标识；需要新持久字段时才扩展 Storage。 |
| 保留供应商错误并用于重试决策 | `ant3-models` · [plugins/models/ant3-models/src/errors.rs](../plugins/models/ant3-models/src/errors.rs)、[openai_responses/streaming.rs](../plugins/models/ant3-models/src/openai_responses/streaming.rs)、[openai_responses/response.rs](../plugins/models/ant3-models/src/openai_responses/response.rs)、[streaming.rs](../plugins/models/ant3-models/src/streaming.rs)；`ant3-plugin-api` · [crates/ant3-plugin-api/src/model.rs](../crates/ant3-plugin-api/src/model.rs)、[tool.rs](../crates/ant3-plugin-api/src/tool.rs) | 在 HTTP、Responses 流式与非流式以及提前断流的入口保留结构化原因，复用现有错误载体的 `code` 与 `details` 表达可判定的类别、原始状态和原因。Worker 和 Core 读取相同的模型错误语义；既有工具回执的副作用字段沿用原语义。 |
| 保存并接续失败点 | `ant3-harness` · [plugins/harnesses/ant3-harness/src/engine.rs](../plugins/harnesses/ant3-harness/src/engine.rs)、[session.rs](../plugins/harnesses/ant3-harness/src/session.rs)；`ant3-worker` · [crates/ant3-worker/src/runner.rs](../crates/ant3-worker/src/runner.rs)；`ant3-storage` · [runs/settlement.rs](../crates/ant3-storage/src/repositories/runs/settlement.rs)、[leases.rs](../crates/ant3-storage/src/repositories/leases.rs) | Harness 区分尚未接纳的模型轮次、已经确认的工具结果与副作用未知的调用。Worker 将允许恢复的失败转成带原因的等待。Storage 持久化等待和检查点关联，重新认领及完成时检查租约代次、取消状态和已有回执。 |
| 按依赖传播失败并保留可交付成果 | `ant3-core` · [plugins/orchestrators/ant3-core/src/scheduling/settlement.rs](../plugins/orchestrators/ant3-core/src/scheduling/settlement.rs)、[protocol/board.rs](../plugins/orchestrators/ant3-core/src/protocol/board.rs)；`ant3-platform` · [board/mod.rs](../crates/ant3-platform/src/scheduling/board/mod.rs#L1757)；`ant3-storage` · [board_transitions.rs](../crates/ant3-storage/src/repositories/board_transitions.rs)、[board_reconcile.rs](../crates/ant3-storage/src/repositories/board_reconcile.rs) | 修改 `retry_claimed`、`parent_action` 及其 Platform 调用，按可恢复性、依赖必要性和已保存成果决定等待、部分交付或阻塞。退避类容量错误从执行质量扣分中排除。只有现有分工契约无法表达依赖必要性时，才扩展 Core 协议与 Storage 读写；显式取消与暂存任务仍走其既有状态转换。 |

### 6.2 第二批 · 模型服务容量

所有模型服务共用现有的「蚁群并发槽」配置，默认 16。内核以服务地址作为默认容量组，也接受服务级 `capacity.group` 和 `capacity.max_concurrent`，用于控制该组最多占用多少并发槽。容量不足和限流按组退避，成功后逐步恢复。等待超过 5 秒的原生 Run 使用持久化等待和原租约恢复路径。时间线展示持久化等待，运行事件记录获得名额时的队列耗时和额度。

| 改动 | Cargo crate 与文件 | 要改的行为 |
| --- | --- | --- |
| 宿主统一申请和释放模型名额 | `ant3-plugin-host` · [crates/ant3-plugin-host/src/lib.rs](../crates/ant3-plugin-host/src/lib.rs)；`ant3-worker` · [runner.rs](../crates/ant3-worker/src/runner.rs)、[titles.rs](../crates/ant3-worker/src/titles.rs)、[learning.rs](../crates/ant3-worker/src/learning.rs)；`ant3-platform` · [scheduling/routing.rs](../crates/ant3-platform/src/scheduling/routing.rs) | 在已授权的 `ModelBackend` 层接入共享队列，覆盖 `activate_model` 返回的后端与 `HostedModel` 的普通、流式推理。当前 Run 与 `HostedModel::new` 各自创建 Host，队列须由宿主进程共享。调用者传入任务标识和请求用途，覆盖执行、标题、路由及记忆提炼。 |
| 配置容量组、消费退避信号 | `ant3-platform` · [crates/ant3-platform/src/storage/model_services.rs](../crates/ant3-platform/src/storage/model_services.rs)；`ant3-storage` · [crates/ant3-storage/src/repositories/models.rs](../crates/ant3-storage/src/repositories/models.rs)、[migrations/sqlite/](../crates/ant3-storage/migrations/sqlite/)；`ant3-models` · [transport.rs](../plugins/models/ant3-models/src/transport.rs)、[errors.rs](../plugins/models/ant3-models/src/errors.rs) | 用稳定的服务标识归并共享后端的模型配置，配置或验证所得的并发额度由宿主执行。传输层转交供应商限流、容量拒绝与 `Retry-After`，宿主据此退避和恢复。服务设置通过 Storage 保存至 `ant3.db`，有新增持久字段时由 SQLite 迁移补齐。 |
| 长等待释放 Worker 执行名额 | `ant3-worker` · [runner.rs](../crates/ant3-worker/src/runner.rs)、[scheduler.rs](../crates/ant3-worker/src/scheduler.rs)；`ant3-storage` · [runs/settlement.rs](../crates/ant3-storage/src/repositories/runs/settlement.rs)、[leases.rs](../crates/ant3-storage/src/repositories/leases.rs) | 接入第一批的等待与恢复路径，记录服务与等待原因。长退避后释放执行租约，达到恢复条件时重新认领，取消时退出等待并清理模型名额。 |

### 6.3 第三批 · 分工、上下文与客户端

工作坊通过 `open_batch` 在同一事务中开放独立专题和保存逐项回执。汇总默认读取短结论与证据引用，可按页回查原始报告。Harness 按工具名固定请求中定义的顺序，按 Run 区分首轮、稳定续轮、工具变化和压缩。模型请求事件保留获得容量、HTTP 发送、首次输出及供应商用量。Mac 和 iOS 使用共享活动项呈现等待、部分产出、依赖失败和已回传用量。

| 改动 | Cargo crate 或客户端与文件 | 要改的行为 |
| --- | --- | --- |
| 批量分工与短证据回执 | `ant3-core` · [tools/board.rs](../plugins/orchestrators/ant3-core/src/tools/board.rs)、[protocol/board.rs](../plugins/orchestrators/ant3-core/src/protocol/board.rs)；`ant3-platform` · [scheduling/board/workshop.rs](../crates/ant3-platform/src/scheduling/board/workshop.rs)、[board/mod.rs](../crates/ant3-platform/src/scheduling/board/mod.rs#L1002)；`ant3-storage` · [board_workshop.rs](../crates/ant3-storage/src/repositories/board_workshop.rs)；`ant3-search` · [plugins/tools/ant3-search/src/web/mod.rs](../plugins/tools/ant3-search/src/web/mod.rs) | Core 声明批量工具参数和逐项回执；Platform 复用 `swarm_open`、`swarm_recruit` 与环境工具校验，并按需分页提供专题原文；Storage 提供稳定任务标识、证据引用和重复提交处理。只有网页工具现有回执无法区分空结果、截断和外部失败时，才在 `ant3-search` 补齐。 |
| 工具清单与输入前缀 | `ant3-worker` · [crates/ant3-worker/src/tool_assembly/mod.rs](../crates/ant3-worker/src/tool_assembly/mod.rs)、[runner.rs](../crates/ant3-worker/src/runner.rs)；`ant3-harness` · [engine.rs](../plugins/harnesses/ant3-harness/src/engine.rs)、[session.rs](../plugins/harnesses/ant3-harness/src/session.rs)；`ant3-models` · [wire.rs](../plugins/models/ant3-models/src/wire.rs) | Worker 装配已授权工具与首轮必需工具；Harness 管理初始暴露顺序、`tool_load` 及历史裁剪，记录清单变化。模型编码层核对各协议请求对工具顺序和缓存用量的表达。 |
| 运行事件、用量与辅助请求 | `ant3-plugin-api` · [model.rs](../crates/ant3-plugin-api/src/model.rs)、[harness.rs](../crates/ant3-plugin-api/src/harness.rs)；`ant3-plugin-host` · [lib.rs](../crates/ant3-plugin-host/src/lib.rs)；`ant3-worker` · [runner.rs](../crates/ant3-worker/src/runner.rs)、[learning.rs](../crates/ant3-worker/src/learning.rs)；`ant3-telemetry` · [plugins/observers/ant3-telemetry/src/lib.rs](../plugins/observers/ant3-telemetry/src/lib.rs) | Host 记录模型容量等待和发送，Worker 关联 Run、请求尝试及首个输出，Telemetry 按阶段与用途汇总回执，保留未知用量。记忆提炼由 Worker 在主结果持久化后调度，单列用量与失败。 |
| 用户可见状态 | `ant3-platform` · [crates/ant3-platform/src/collaboration/chat_execution.rs](../crates/ant3-platform/src/collaboration/chat_execution.rs)；`ant3-app` · `ant3-desktop` 的 `apps/macos-rust/src/chat.rs`、iOS `Ant3` target 的 `apps/ios/Ant3/Runtime/Activity.swift` | Platform 的 `project` 将共享状态原因转换成活动项。macOS 的 `execution_activity` 与 iOS 的 `visibleText` 等现有投影读取相同事件，兼容旧记录。若需扩展活动接口，再调整 `ant3-server` 的 [crates/ant3-server/src/api/chat.rs](../crates/ant3-server/src/api/chat.rs) 和两端活动数据类型。 |

以上方案沿用现有 Cargo workspace 和数据库。第一批的计数补丁先在隔离 daemon 中走一次真实结算，查根任务状态与后续认领。其余改动按下表分别验收，以实际 API、事件及已保存成果为依据。

## 7. 验收矩阵

| 实际场景 | 应核对的结果 |
| --- | --- |
| Qwen 同类过载 | 使用独立验证环境，在实际模型服务上逐档增加同时推理请求。模型拒绝触发该服务退避；主蚁可以恢复，独立专题可完成，其他服务的任务仍有进展 |
| Luna 不完整响应 | 已知原因保留在事件与运行报告中，未知原因明确标记。可恢复的叶节点从确认点接续；无法恢复的可选专题标为缺项，父任务使用其余结果完成交付 |
| Luna 续办重复汇总 | 唯一子任务完成、覆盖缺口清零、汇总成功提交后，根任务正常结算或进入既定验收，后续新增汇总 Run 为 0。对照任务板状态、`board.swarm_wait`、`board.swarm_ready` 和认领事件 |
| 等待、唤醒与重放 | 分别走无子任务、全部进行中、部分完成、全部已结算的实际执行路径。全部进行中时保持等待，可推进的结果到达时正常唤醒。重复投递同一份结果或重启宿主后，同一次推进产生的汇总 Run 数仍为 1 |
| 必需依赖失败 | 只阻塞确实依赖该前置结果的分支，用户能从任务详情定位该专题和恢复动作 |
| 文件写入后掉线、重复认领及取消 | 对照实际文件、工具回执、Run 与租约。已确认写入只有一次，结果未知会等待核对，旧租约无法结算，用户取消后待发请求退出 |
| 成功与低速对照 | 使用同一模型、资料范围、参数、工具配置与验收标准，比较不同推理并发下的完成率、总耗时、P50/P90、用量及缺项；分别记录冷启动、热缓存和工具变更。任何目标并发数由实测确定 |
| 升级与双端展示 | 现有数据库升级后能读历史任务，恢复后的报告保留证据来源。macOS 与 iOS 上的等待、失败、部分结果和终态含义一致 |

实现阶段使用仓库原生 Cargo 工作区检查、严格 Clippy、离线 quickstart 和真实任务验收。每个批次记录内核与客户端版本、模型服务、任务和 Run 标识、关键回执、成果链接和未验证项。用户日常运行的 daemon 继续由 macOS App 管理。
