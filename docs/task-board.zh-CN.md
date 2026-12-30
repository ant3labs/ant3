# 共享任务板：发布、选型、认领与拆分

任务板接纳工作要求与验收标准，人类作为 super Agent 发布目标并保留最终评审权。控制面根据待处理任务和已发布的能力目录选择 Preset，创建执行实例。运行时在模型请求前为 Run 原子认领任务。

## 一次工作如何推进

1. 用户发布 `title`、`instructions`、`acceptance`。接纳事务保存任务与幂等回执，任务尚无执行者。
2. 控制面扫描可执行任务，根据内容和 Preset 能力选型，并在容量允许时创建独立实例。选型结果记录名称、版本和理由；启动本身不取得任务所有权。
3. 运行时为启动的 Run 原子认领其目标任务，再把任务要求、验收标准和任务板邻域交给模型。Agent 可以调用 `core.board.list` 读取更多上下文。
4. Agent 可以直接完成，也可以调用 `core.board.split` 提交更细的工作要求。子任务输入同样不含 Preset 或实例选择，控制面负责后续选型。分工时可用 `optional: true` 声明可缺省的专题。各项都已结算后，可选专题的失败作为缺项随成果交接，必需前置失败会阻塞父任务。历史分工和省略此字段的分工按必需前置处理。

工作坊可用 `core.swarm.manage` 的 `open_batch` 一次开放多个独立专题。按输入顺序返回每一项的状态和任务 ID。返回 `created` 或 `existing` 的同项已有任务可跟踪，`rejected` 会携带该项校验错误。已结算专题的 `core.board.result` 默认给出短结论和证据摘要，`full_report=true` 通过 `next_offset` 分页读取原始报告。
5. 拆分请求的来源 Run 成功后，子任务才进入可执行状态；来源失败、取消或结果未知时不继续激活子任务。等待子任务期间释放执行容量。
6. 执行器自动发布开工和运行状态。Agent 在实际取得有意义的发现、完成阶段性成果、遇到阻塞或需要协作时，自主选择是否通过 `core.board.progress` 汇报；简单任务直接返回结果。记录绑定当前认领和 Run，最多 8,000 个 UTF-8 字节。
7. 子任务结算且必需前置成功后，父任务重新可认领。控制面为整合工作重新选型。汇总者按原任务验收要求查看已有证据，可用 `open_batch` 把新发现的独立缺口交给工蚁补查。任务板保留首轮结果，并在补查完成后唤醒汇总。
8. 根任务执行成功后按回复、交付或评审结算。进入人工评审的任务通过后归档；退回时必须填写意见，任务重新等待选型，下一轮 Agent 读取评审意见、旧成果和子任务贡献后修改。

父子任务记录用于表达拆分来源和结果依赖。创建子任务不会给来源 Agent 增加管理其他实例的权限；实例生命周期由控制面管理。

2026-12-24 使用隔离 Server、L1 验收及 `gpt-6-luna` 通过实际任务接口核验进度行为。以下顺序来自 Run 的工具执行记录，四个 Run 均已完成。

| 场景 | 实际工具调用顺序与结果 | Run ID |
| --- | --- | --- |
| 简单计算 | 无工具调用，直接回答 1517 | `ff0f3f61523d4700bdbc7e720c861d57` |
| 读取库存并求和 | `workspace.file.list` → `workspace.file.read`，得到 52 | `e13972862f88496692a309babd56bf00` |
| 续作并核对库存 | `workspace.file.list` → 两次 `workspace.file.read`，得到 43 | `4ce97426eee248a59a12ffb731613c6a` |
| 核实差异并同步给同事 | `workspace.file.list` → `workspace.file.read` → `core.board.progress`，任务板记录已核实的差值 −2，最终计算出 −6.45% | `d83aa01488df457da37f0f398812e6bc` |

实际模型请求包含统一的进度工具描述，续作输入包含直接执行并核验结果的指导。Server 事件中仍有 `execution.started`、`execution.model_progress` 及工具启动和完成事件。上述记录用于核验提示词调整在该模型和配置上的实际效果。

`core.board.list` 默认返回局部邻域（目标任务、已认领任务及其祖先与直接子任务），体现蚂蚁的局部视野；传 `scope:"all"` 可显式读取整根任务板。控制面与操作员视图不受此限制。

在「设置 → 协作 → 验收模式」选择新任务的默认档位（\`review_level\`）。同一根任务及其子任务沿用发布时的档位。关闭协作时只做 L1，重新开启后恢复已保存的选择。普通回复不额外启动审查。

| 档位 | 执行方式 |
| --- | --- |
| L1 自我反思与核验 | 执行者对照请求和证据检查结果，不另派审核者。 |
| L2 同伴交叉核验 | 协作中可邀请同伴核查关键结论，交付时另派工蚁对照同伴贡献和工具记录复核。 |
| L3 独立验收（默认） | 交付时优先创建全新兵蚁，调度时不可用则创建全新工蚁。 |
| L4 专业审计 | 只派兵蚁，需逐项提交目标和证据才能通过。缺少兵蚁时保留未完成审计的原因。 |

自动验收查阅交付时冻结的证据，不直接执行命令或修改作品。无法核验时记为未判定。遇到阻断问题或可据证纠正的错误，每轮最多自动返工一次。自动通过仍保留用户最终评审权。

发布根任务时可选启用优先于上述默认档位的**独立验证**：指定验证器 Preset 与自动返工上限（0–4）。根任务执行成功后，平台冻结结果并启动一个全新实例（绝不复用产出者）按验收标准审计：验证器只能分页读取冻结结果（不可信证据）并提交一次不可变裁决。`passed` 须完整读完证据，自动写入验证器署名的通过评审并归档、沉积验收痕迹；`failed` 附结构化意见退回任务板，在预算内有界返工；`unknown` 与验证器失败/超时不算通过，预算耗尽交回人类评审。人类随时保留最终评审权。审计历史见任务详情与 `ant3 debug board TASK_ID`。

任务板同时维护[信息素痕迹场](traces.zh-CN.md)：完成、验收与复用自动增强任务痕迹，Agent 可沉积有界的 finding/path/blocker 信号，浓度随时间蒸发，供后来者按浓度分配注意力。痕迹场、能量账本与黑板裁决历史不内嵌于任务详情，通过 `ant3 debug board TASK_ID` 查看。

## 附件

`POST /api/v1/board/tasks/with-attachments` 使用 multipart，`task` 字段为任务 JSON，每个文件使用一个名为 `attachment` 的带文件名字段。请求携带 `Idempotency-Key`。单个任务最多 32 个附件，总计最多 256 MiB。定时任务目前不接受附件。Worker 将附件准备到当前实例工作区，已发布的交付文件由相应的文件接口读取。[实例工作区](workspaces.zh-CN.md)

## 原生任务默认值

工作坊发任务时，从正文生成标题，使用内置验收标准与运行时默认能量预算。单独填写验收要求、设置或追加预算、指定独立质检蚁种和自动返工上限列为后续开放项。任务存在质检结果时，Mac 成果库显示质检状态，完整记录可用 `ant3 debug board TASK_ID` 查询。

## 发布与查询

原生工作坊和 CLI 提供任务入口。使用 `ant3 board publish`、`list`、`show` 或 `cancel` 进行对应操作。HTTP 使用本地平台认证，创建请求需要 `Idempotency-Key`：同键同内容重放原回执，改内容返回冲突。

| 操作 | HTTP |
| --- | --- |
| 发布任务 | `POST /api/v1/board/tasks` |
| 查看任务板与路由信息 | `GET /api/v1/board` |
| 查看任务详情 | `GET /api/v1/board/tasks/{id}` |
| 取消任务 | `POST /api/v1/board/tasks/{id}/cancel` |
| 人类评审根任务 | `POST /api/v1/board/tasks/{id}/review` |

CLI 共用 `--port`、`--data-dir` 配置，输出 JSON：

```sh
./target/debug/ant3 board publish --file crates/ant3-cli/examples/board-task.json --key study-1
./target/debug/ant3 board list
./target/debug/ant3 board show TASK_ID
./target/debug/ant3 board cancel TASK_ID
./target/debug/ant3 board review TASK_ID --file review.json --key review-1
```

通过 `ant3 mcp serve --allow-write` 启用 Operator MCP 的 `operator.board.publish`。发布回执给出任务 ID，后续可用 `operator.event.list` 查看调度事件、用 `operator.run.read` 查看具体 Run，或通过上面的 CLI 与 HTTP 查询任务。

`board pause` 使用 `operator` 暂停原因，暂停后的 Run 进入等待并保留会话，重启后仍等待人工 `board resume`。守护进程正常退出使用独立的 `shutdown` 排空原因，不视为人工暂停：运行中的 Run 保存当前会话并以 `daemon_drain` 等待，重启后自动续跑。进程崩溃后的安全续跑依据当前执行尝试是否存在未回执的工具派发；仍有未知副作用的 Run 保持 `interrupted` 等待检查。

请求示例见 [board-task.json](../crates/ant3-cli/examples/board-task.json)：

```json
{
  "title": "分析本地任务板的并发约束",
  "instructions": "分析并发认领和失败恢复。必要时拆分独立子任务，最后整合结果。",
  "acceptance": "给出状态变化和失败处理，标明未验证的假设。"
}
```

详情中的任务来源、选型、实例、Run 和结果可以追溯。“已启动”与“已认领”是两个不同阶段；模型生成完成文本也不能替代有效认领和成功 Run 结算。Agent 通过 `core.board.result` 分页读取同一个根任务的完整执行报告，任务板预览不能替代完整证据。返工新成果尚未产生时，`previous_result` 提供上轮预览，完整报告工具返回 `previous_result=true` 与原始 `run_id`，避免把旧成果归属到新 Run。

## Preset 选型模型

选型属于控制面。它接收任务与可用 Preset 目录，输出结构化的 Preset 名称、版本和理由。平台校验选择后才启动实例，选型模型不能执行任意命令或修改实例权限。

可以单独配置轻量、低延迟模型，独立于 Agent 实际执行使用的模型：

| 环境变量 | 用途 |
| --- | --- |
| `ANT3_ROUTER_PROTOCOL` | 显式配置时必需；`openai-compatible`、`openai-responses`、`anthropic` 或 `bailian-decision` |
| `ANT3_ROUTER_MODEL` | 通用协议显式配置时必需；百炼决策模型默认 `decision-model-preview` |
| `ANT3_ROUTER_BASE_URL` | 显式配置时必需；对应协议的服务根路径 |
| `ANT3_ROUTER_API_KEY` | 选型服务凭证；通用协议可省，百炼可回退到 `DASHSCOPE_API_KEY` |
| `ANT3_ROUTER_MIN_CONFIDENCE` | 仅百炼决策模型；0–1，默认 0，可显式调高 |

示例配置接入兼容 Chat Completions 的服务，模型名与地址按实际服务填写；凭证通过自己的密钥加载方式提供：

```sh
export ANT3_ROUTER_PROTOCOL=openai-compatible
export ANT3_ROUTER_MODEL=your-routing-model
export ANT3_ROUTER_BASE_URL=http://127.0.0.1:8000/v1
cargo run --locked -p ant3-cli -- up
```

未单独配置时，优先复用已配置的 Responses、OpenAI-compatible 或 Anthropic 服务。可用 ACP 执行器能直接承担符合条件的任务。缺少可用配置时，检查任务的选型状态。daemon 初始化蚁后、工蚁和兵蚁的内置 Preset，其他 Preset 可按需发布。

候选目录只包含能够使用默认参数实例化、具备模型或 ACP 执行器的 Preset。任务板的 `file.read`、`claim`、`split`、`result`、`progress` 工具由运行时统一注入，无需在 Preset 中额外绑定。

专用 Preset 发布后，符合可用条件的版本会进入选型范围。选型输入包含祖先材料与人类评审意见，Agent 通过任务板读取旧成果。

控制面最多并行处理 8 项选型决策。超时、无效响应或目录之外的选择会保留任务，并按退避计划重试。使用 `ant3 debug board TASK_ID` 查询选型状态和原因。

### 百炼 decision-model-preview

百炼决策模型使用 TypeSafe System One 的 `POST /compatible-mode/v1/systemone` 接口，返回结构化选择。适配器将可用 Preset 映射为一个 `choice` 问题的选项，另加 `no_suitable_preset`，每次选出一项适合当前任务的 Preset。不同待处理任务可以选中不同 Preset。

用实际业务空间 ID 替换下面的 `{WorkspaceId}`，并在本机凭证环境中提供 `ANT3_ROUTER_API_KEY` 或 `DASHSCOPE_API_KEY`：

```sh
export ANT3_ROUTER_PROTOCOL=bailian-decision
export ANT3_ROUTER_BASE_URL='https://{WorkspaceId}.cn-beijing.maas.aliyuncs.com/compatible-mode/v1'
export ANT3_ROUTER_MODEL=decision-model-preview
export ANT3_ROUTER_MIN_CONFIDENCE=0
cargo run --locked -p ant3-cli -- up
```

`BASE_URL` 也接受以 `/systemone` 结尾的完整地址。该配置只负责选型，执行 Agent 仍需自己的模型服务配置和对应 Preset；配置选型密钥不会自动提供业务工具。

适配器校验 `answers.preset` 的选择、置信度和概率字段。默认阈值为 0，接受模型选出的合法候选；显式提高阈值后，低于阈值的结果保留为待路由。选择 `no_suitable_preset` 同样保留待路由。

多个 Preset 的能力接近时，模型的置信度可能分散。阈值用于调整选型策略，不承担权限授权；即使阈值为 0，候选目录、字段校验、容量限制与原子认领仍须通过。调高阈值可能让已有可用执行者的任务持续等待，应结合实际选项和决策记录调整。

成功决策的选项映射、请求 ID、概率、服务返回的延迟和输入 Token 数保存在 `board.routing_decided` 事件中，API Key 不写入事件。这些返回值用于排查一次决策，不构成端到端性能保证。

预设分类等待模型名额或供应商响应时，控制面照常回收过期租约和结算任务。分类结果只有在任务版本和路由尝试仍有效时才能创建 Run，校验与创建在同一事务内完成。

## 生命周期与当前边界

任务板使用本地 SQLite 事务保护认领，记录来源 Run 并收敛执行状态。Agent 可以认领同一个根任务中已选定相同 Preset 名称和版本的待执行工作，同一 Run 认领一项；并发竞争只允许一个成功者。

本机默认有 16 个并发槽，通过 `concurrency.max_concurrent_runs` 可设为 1 至 256。槽位限制同时执行的 Run 和宿主管理的并发模型请求。单个根任务默认随全局槽位，`concurrency.max_agents_per_root` 可以进一步收紧。全局允许 1,024 个活跃实例及预留，任务板最多容纳 256 项开放根任务，待人类评审也计入。自选待命池默认 16 个实例，`self_select.pool_max` 可调至 256。单次拆分最多 128 项，深度最多 6 层，每项任务每轮评审可以拆分一次。执行结束后控制面回收对应实例，保留任务、Run、结果与选型记录。

取消停止新增派发，并处理任务范围内的待运行与活动 Run。已发生的工具副作用无法通过取消撤销；中断结果未知时不自动重试外部动作。

同一个根任务内的成员通过[点对点消息](messaging.zh-CN.md)与[工作区快照](workspaces.zh-CN.md)交接证据。子任务成功后可直接参与父任务整合。根任务执行成功后，`completion_kind` 决定呈现方式。

- `reply` 为普通回复，保留会话正文，跳过交付报告、兵蚁验收和用户确认。
- `delivery` 展示独立成果。发布文件或汇总子任务时自动识别，也可由内置引擎通过 `core.delivery.submit` 标记。可进行独立审查，无需用户确认。
- `review` 表示请求验收。用户明确要求最终确认时由内置引擎标记。配置了验证策略或退回返工时由内核强制保留验收流程。

前两类的 `review_state` 为空，完成后释放活跃任务名额。只有 `review_state=pending` 才展示验收入口。执行权限审批独立生效。

## 人类评审与返工

原生客户端的根任务详情提供评审入口。HTTP 与 CLI 沿用本地认证，评审必须携带 `Idempotency-Key`，请求绑定当前成果的 `run_id`，旧 Run 返回冲突，避免过期页面批准新结果。Agent 工具不提供评审操作。通过示例：

```json
{"run_id":"run-...","decision":"accepted","feedback":"证据完整，符合验收标准"}
```

退回使用 `decision=changes_requested`，`feedback` 必填且最多 64 KiB UTF-8 正文。事务保存当前结果快照、Run、意见和评审事件，再把根任务恢复为未选型待执行状态。通过后也保留评审记录，同一 Run 只能评审一次；网络重试使用原命令键可重放回执。退回会重新调用模型，可能产生费用。

任务详情和 Agent 上下文显示最近 16 次评审摘要，旧 Run 和完整评审快照仍保存在 SQLite。无 `completion_kind` 的旧记录继续沿用原来的评审状态，不追认历史结果已被人类批准。

本次 schema 从 15 升至 16，启动会新增进度和评审表并保留旧任务、Run 与结果；升级后旧二进制会拒绝打开该库。需要回退时应使用升级前的数据库副本，不应把新库直接交给旧版本。

## 在对话里安排任务和保存技能

内置 Harness 可以按需加载 `task_scheduling` 和 `skill_creator`。只有领取用户根任务的执行者可以管理计划和技能，定时执行本身不允许再创建计划。工具仍受预设的技能名单、读写权限和审批模式约束。

- 「每周一到周五早上九点整理晨报」按 IANA 时区和星期运行。夏令时跳过不存在的时间，重复时间只取第一次。也支持带时区的一次性时间、延时、固定间隔和已登记文件夹内的文件变化。
- 「下午三点提醒我开会」使用纯提醒，到期直接交付，不再发起模型调用。手机在 Ant³ 任务列表中显示待办。系统通知依赖客户端同步和设备授权。
- 「把刚才的方法保存成晨报技能」将文本工作流写入现有数据库。新执行可以加载它。修改需提供当前版本，不能覆盖内置技能。计划可在执行指令中引用技能名。

`schedule.list` 和 `skill.list` 可查询列表或详情。`schedule.change` 支持 create、update、pause、resume、cancel，`skill.save` 支持创建与更新。每次调用由运行时生成幂等操作键。结果不明确时先查询实际日程或技能版本。恢复周期任务会跳过暂停期间的次数，过期的一次性任务需先修改时间。
