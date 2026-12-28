# 内核开关与调参清单

## 如何确认实际生效值

「设置 → 模型」右上角的「上下文压缩设置」可修改全局 `context.*` 参数；「设置 → 蚁群 → 协作」显示并发槽、单任务上限、待命池和内核容量边界。Mac Debug 的「设置 → 开发者 → 内核参数」提供其他本机参数。修改后点「保存」，失败时整批不写入。点「重新读取」放弃编辑，点「恢复默认」先填入出厂值，保存后生效。OpenObserve 另有独立页面和 Debug、Release 两份配置。

在 Mac 上退出图形应用后，可从终端带参数打开 Debug 应用。保持应用管理本机 daemon 的方式。

```sh
open /Applications/Ant3.app --args --kernel concurrency.max_concurrent_runs=16 --kernel concurrency.max_agents_per_root=null --kernel self_select.enabled=true --kernel self_select.pool_max=16
```

独立 CLI 部署可在启动命令后增加同名参数，例如 `ant3 up --kernel traces.half_life_minutes=15 --kernel traces.exploration=true`。独立 CLI 在工作线程启动前写入，Mac 应用在首次连接本机内核后写入一次，不会因重连反复覆盖。Mac 参数不可和外部运行时或自选数据目录混用。

每个 `--kernel` 接受一个 `键=JSON数字或布尔值`。未知项、重复键、越界或类型错误会拒绝整批。参数和界面保存都写入当前数据库，下次启动仍保留。通过 `ant3 debug settings` 或经过鉴权的 `GET /api/v1/settings` 查看，`POST /api/v1/settings` 接受嵌套的局部更新。已保存值优先于环境默认值。界面和启动参数共用[字段表](../crates/ant3-platform/src/settings/tuning.rs)及[校验](../crates/ant3-platform/src/settings.rs)。

## 开发者可调项

| 键 | 出厂值 | 范围和作用 |
| --- | --- | --- |
| core_enabled | true | 蚁群编排总开关。关闭后停止接收新的蚁群工作，在途执行收尾，直接执行保持可用。 |
| collaboration | true | 新任务发布时记录协作意愿。关闭后新任务单兵执行，已认领任务保留。 |
| self_select.enabled | false | 协作任务由待命池竞争认领。关闭时走默认工蚁和候选选型，回收空闲待命实例。 |
| concurrency.max_concurrent_runs | 16 | 1–256。限制本机同时执行的 Run 和宿主管理的并发模型请求，设置变更从下一轮调度生效。 |
| concurrency.max_agents_per_root | 随全局 | 可选 1–256。显式设置时，单个根任务最多使用该值和全局并发槽中较小的数量。设为 `null` 恢复跟随。已保存的数字仍按显式上限读取。 |
| self_select.pool_max | 16 | 1–256。按经验分配待命实例份额，实际数量受容量和候选限制。 |
| self_select.poor_failures | 3 | 1–100。预设无成功记录且失败累计达到阈值时退出待命池。 |
| traces.exploration | false | 在常规候选排序中加入探索。自选模式有独立响应概率。 |
| traces.half_life_minutes | 30 | 1–1440。读取和续写时计算衰减。 |
| traces.max_strength | 100 | 1–10000。限制信息素累积浓度。 |
| traces.perception_threshold | 1 | 0 到浓度上限。控制默认可见性及受阻缺口提示。 |
| energy.default_budget | 100000000 | 1–1000000000000。新根任务未指定预算时使用。 |
| energy.unknown_cost | 1500 | 0–1000000。没有用量时的结算值，也供新协作检查估算成本。 |
| energy.complete_refund | 500 | 0–1000000。完成贡献的返还。 |
| energy.accept_refund | 4000 | 0–1000000。独立验收通过的返还。 |
| context.default_window_tokens | 128000 | 模型未配置 `context_window_tokens` 时的默认上下文窗口，按 Token 计。 |
| context.trigger_percent | 80 | 1–99。占用达到窗口的该百分比时触发摘要压缩，必须高于目标线。 |
| context.target_percent | 60 | 压缩后的目标百分比，必须低于触发线。 |
| context.summary_tokens | 8192 | 单次摘要输出上限，不超过输出预留。 |
| context.output_reserve_tokens | 8192 | 模型未配置 `max_output_tokens` 时的输出预留，受触发线约束。 |
| context.keep_recent_exchanges | 2 | 最近保留不摘要的完整交换单元数量。 |
| context.estimate_safety_percent | 110 | 100–200；对字节/3 Token 估算值应用的保守安全系数，用于容量与压缩判断。 |
| budgets.wall_clock_seconds | 86400 | 0–31536000 秒；单 Run 从首次执行开始的墙钟上限，0 关闭。 |
| budgets.max_rounds | 2048 | 0–1000000；单 Run 跨恢复累计的模型轮数上限，0 关闭。 |
| budgets.max_tool_calls | 8192 | 0–10000000；单 Run 跨恢复累计的工具调用上限，0 关闭。 |
| budgets.max_tokens | 0 | 0–1000000000000；单 Run 跨恢复累计的输入加输出 Token 上限，0 关闭。 |
| budgets.no_progress_seconds | 900 | 0–86400 秒；运行中的 Run 超过该时间没有任何执行事件时暂停等待人工恢复，0 关闭。 |
| budgets.soft_percent | 80 | 1–99；累计用量达到各限制的该百分比时记录一次 `run.budget_soft` 并以 `budget_soft` 原因暂停运行中的 Run（每 Run 一次），操作员恢复后继续到硬上限。 |
| global_budget.max_tokens | 0 | 0–1000000000000000；设备级时间窗口内所有模型请求的输入加输出 Token 上限，0 关闭。 |
| global_budget.max_requests | 0 | 0–100000000；设备级时间窗口内所有模型请求尝试上限（含未回传用量），0 关闭。 |
| global_budget.window_seconds | 86400 | 1–31536000；全局模型预算滑动窗口长度。 |
| retention.stream_event_days | 0 | 0–3650 天；0 表示永久保留。大于 0 时清理已终态 Run 超过该天数的 `execution.text_delta` 流式片段。 |
| retention.terminal_session_days | 0 | 0–3650 天；0 表示永久保留。大于 0 时清理已终止实例超过该天数的会话日志。 |
| retention.database_warn_bytes | 1073741824 | 0–1000000000000 字节；数据库与 WAL 超过该值时 `/health` 的存储统计标记 `over_warn_bytes`，0 关闭告警。 |
| retention.backup_keep | 0 | 0–1000；创建新在线备份后只保留最近该数量的 `Backups/ant3-*.db` 及其同名 `-files` 工作区快照目录，0 表示全部保留。 |

**配置变更只影响新 Run。** 已开始的 Run 使用首次执行捕获的 `Settings`、上下文/预算限制和工具策略快照；恢复时若当前配置变化，会记录 `run.config_drift` 并继续使用捕获设置。插件停用与权限撤销例外地立即参与交集生效，并在下一次工具调用返回明确的 `plugin_disabled` 或 `tool_permission_denied`。`settings.changed`、`plugin.activation_changed`、`plugin.settings_changed`、`model_service.changed` 记录配置变化，不记录密钥值。

**备份与诊断。** `ant3 debug overview` 查看运行、租约、检查点、容量、压缩、错误与模型服务健康摘要；`GET /health` 保留简洁存活与存储计数。`ant3 backup create` 在运行中通过 `VACUUM INTO` 创建并校验 `Backups/ant3-*.db`；`ant3 backup restore FILE` 必须停机执行，会先保留 `Backups/pre-restore-*` 现场。`retention` 清理和每小时维护都会运行 `PRAGMA optimize` 与被动 WAL checkpoint，即使保留策略关闭。

**协作、认领、探索分别控制三个环节。** 可以只开协作。模型仍能在共享工作坊发布、认领和释放缺口。自选开启时，未分派的协作任务由待命实例按经验、成本、信息素和拥挤程度竞争。自选没有合适实例时任务可能等待，检查 `GET /api/v1/swarm/pool`、模型和工具权限。待命上限不等于实际启动的模型请求数。无需为自选同时开启探索。

[调研缺口](../crates/ant3-platform/src/scheduling/board/demand.rs)按当前任务周期关联已登记的开放目标。弱匹配、重复结果等受阻回执增强相关线索，匹配的正文读取降低强度。单纯增加调用次数不会创建任务。在线同伴可 take 或 release，需要独立复核时可 recruit。待命实例只在自选模式下响应，按实例与信号版本抽样。目标关闭、已有认领、收敛、取消和预算不足会限制招募。没有登记目标或没有匹配到目标时，仍可单兵完成。模型未启用工作坊工具的轻量阶段不产生这种自动提示。

## 已有专用入口

| 入口 | 字段与生效条件 |
| --- | --- |
| 协作 | default_work_ant 默认 worker-ant，选项包括 queen-ant、soldier-ant。默认分派路径使用。collaboration_preferences 默认空，由模型按任务选择。 |
| 角色与授权 | ant_permissions.{queen,worker,soldier} 各自有 mode、workspace_write、shell、external。默认三个能力为 true，未设 mode 时根据能力解析，全部允许时为 auto。审批模式有 ask、accept_edits、auto、full_access。浏览器和电脑操作还要求三个能力均启用。 |
| 模型与预设 | 服务 protocol、is_default、default_model、models。每个预设可覆盖 instructions、model、agent、agent_only、tools、skills、plugins。默认无覆盖，agent_only 为 false。工具还受角色、权限和执行阶段过滤。 |
| 外部智能体 | acp_providers 每个执行器有 enabled、disabled_models、command、args、inherit_env、auth_method 等，acp_default_models 按执行器保存默认模型。enabled 默认 false（禁用），禁用的执行器不进入可用列表。 |
| 内置插件与 MCP | `/api/v1/plugins` 按目录列出内置插件并读写启停状态。`ant3-harness` 固定启用，`ant3-acp` 默认关闭；只有存在可用 ACP 提供方时才能启用 ACP，启用后自动关闭内置 Harness。`/api/v1/mcp/connections` 管理多个外部 MCP Server 连接并支持连通性测试。详见[内部工具扩展](plugins.zh-CN.md#内置插件启停与外部-mcp-连接)。 |
| 个人记忆 | 个人偏好和约定由本人管理，沿用受信工作坊的同步机制。接口为 `/api/v1/memory/personal`，无需指定设备。 |
| 蚁群记忆 | 每个工作坊共用一份视图，接口为 `/api/v1/memory/colony`。可更正、复核或遗忘有写权限的记录。仅获读取授权的项目结论随共享状态展示，相同结论合并，冲突标为待复核。 |
| 环境 | 工作区目录由各执行内核管理。 |
| 设备与共享 | linked_environments.enabled、路由、配对授权 client、worker、worker_only、有效期和撤销；连接与执行授权分离。任务可移植性还受 portable 约束。 |
| 开发者 → OpenObserve | otel_export.enabled、endpoints、ca_pem、ingest_key。Debug 未配置时默认开启并尝试读取 ~/.config/ant3/openobserve.json，Release 未配置时默认关闭。地址、证书、密钥独立保存。 |
| 任务和执行 | 发布可指定 energy_budget、verification 的 preset_name、preset_version、max_auto_reworks。定时任务使用 due_at、interval_ms。批准请求可按本次或本任务授权。执行可暂停、恢复、取消。 |
| 工具参数 | 工作坊读取范围、full_report、分页、搜索 engine 和站点、网页 refresh、expected_digest、find 等随调用指定，不影响其他任务。 |

协作偏好共有 24 个维度，可多选或留空。大部分通过提示影响决策，单选单兵或串行还会抑制自动调研邀请。具体选项见[共享词表](../plugins/orchestrators/ant3-core/src/collaboration.rs)。

| 维度 | 配置键 | 可选值 |
| --- | --- | --- |
| 目标组织 | goals | 共同目标 (shared)、子目标 (subgoals)、局部目标 (local)、多目标权衡 (tradeoffs) |
| 目标分解 | decomposition | 自顶向下 (top_down)、自底向上 (bottom_up)、递归分解 (recursive)、动态发现 (dynamic) |
| 环境感知 | perception | 主动探索 (explore)、被动感知 (observe)、事件触发 (events)、痕迹感知 (traces) |
| 认知协调 | understanding | 独立认知 (independent)、共享事实 (facts)、假设对齐 (align)、分歧保留 (dissent) |
| 群体规模 | size | 单兵 (solo)、双人 (pair)、小组 (team)、大规模集群 (swarm)、动态伸缩 (elastic) |
| 组织结构 | structure | 星型 (star)、树型 (tree)、网状 (mesh)、分组 (groups)、临时联盟 (alliance) |
| 权力分布 | authority | 集中式 (central)、分布式 (distributed)、自治式 (autonomous)、混合式 (hybrid) |
| 角色形成 | roles | 固定角色 (fixed)、能力匹配 (match)、动态角色 (dynamic)、角色轮换 (rotate)、自发形成 (emergent) |
| 任务分配 | allocation | 指派 (assign)、认领 (claim)、竞标 (bid)、推荐 (recommend)、工作窃取 (steal) |
| 成员调度 | staffing | 固定编制 (fixed)、动态招募 (recruit)、弹性扩缩 (elastic)、临时集结 (rally)、退出 (exit) |
| 执行依赖 | dependencies | 独立 (independent)、串行 (serial)、并行 (parallel)、流水线 (pipeline)、依赖图 (graph)、循环迭代 (iterate) |
| 行动协调 | coordination | 异步自主 (async)、同步屏障 (barrier)、互斥 (exclusive)、租约 (lease)、交接 (handoff)、协同操作 (joint) |
| 通信方式 | communication | 点对点 (direct)、广播 (broadcast)、发布订阅 (pubsub)、间接通信 (indirect) |
| 共享环境 | environment | 私有上下文 (private)、共享黑板 (blackboard)、共享文档 (document)、知识图谱 (graph)、工作坊 (workshop) |
| 知识组织 | knowledge | 事实 (facts)、证据 (evidence)、假设 (hypotheses)、结论 (conclusions)、冲突 (conflicts)、来源 (sources)、置信度 (confidence) |
| 记忆管理 | memory | 个体记忆 (individual)、任务记忆 (task)、群体记忆 (group)、长期记忆 (long_term)、遗忘与衰减 (decay) |
| 决策机制 | decisions | 独立决策 (independent)、领导决策 (lead)、协商 (negotiate)、投票 (vote)、共识 (consensus)、仲裁 (arbitrate) |
| 探索策略 | exploration | 广度优先 (breadth)、深度优先 (depth)、并行探索 (parallel)、探索与利用 (balance)、主动寻找反例 (counterexamples) |
| 质量控制 | quality | 自检 (self)、结对 (pair)、互审 (peer)、独立验证 (verify)、辩论 (debate)、对抗测试 (adversarial) |
| 资源分配 | resources | 固定预算 (fixed)、动态预算 (dynamic)、优先级 (priority)、边际收益 (marginal)、资源竞争 (compete)、预留资源 (reserve) |
| 反馈与适应 | feedback | 正反馈 (positive)、负反馈 (negative)、信息素强化 (reinforce)、衰减 (decay)、动态重规划 (replan) |
| 容错与恢复 | recovery | 重试 (retry)、接管 (takeover)、替补 (replace)、降级 (degrade)、回滚 (rollback)、重新分配 (reassign) |
| 收敛与终止 | termination | 目标达成 (goal)、覆盖充分 (coverage)、边际收益降低 (marginal)、预算耗尽 (budget)、外部中止 (external) |
| 群体学习 | learning | 经验沉淀 (experience)、能力评估 (evaluate)、策略优化 (optimize)、信誉更新 (reputation)、跨任务迁移 (transfer) |

## 启动环境与编译边界

| 位置 | 参数和默认行为 |
| --- | --- |
| 首次配置 | ANT3_SELF_SELECT、ANT3_BOARD_EXPLORATION 只有值 1 开启。已保存的同组设置优先。 |
| CLI 运行时 | --data-dir、ANT3_DATA_DIR、--port（默认 7333）、--codex-config-dir、--model、--acp-executors、--share-bind、--share-relay、--share-route。MCP 单独使用 --allow-write 授权。 |
| 模型环境 | ANT3_{OPENAI_COMPATIBLE,OPENAI_RESPONSES,ANTHROPIC}_{MODEL,BASE_URL,API_KEY}，按协议展开为九项。Codex 可从配置指定的环境变量读取凭据。 |
| 选型 | ANT3_ROUTER_PROTOCOL、ANT3_ROUTER_MODEL、ANT3_ROUTER_BASE_URL、ANT3_ROUTER_API_KEY、ANT3_ROUTER_MIN_CONFIDENCE。未指定独立服务时使用默认模型。bailian-decision 可回退到 DASHSCOPE_API_KEY，最低置信度默认 0。 |
| 检索与命令 | ANT3_SEARCH_URL、ANT3_SEARCH_API_URL、ANT3_SEARCH_API_KEY、ANT3_WEB_PROXY、ANT3_SHELL_CWD。未设置 `ANT3_SEARCH_API_URL` 时，已保存的 DeepSeek 官方模型服务密钥供显式 `engine="deepseek"`（旧 `engine="api"` 仍兼容）调用 `/v1/tools/search`；`ANT3_SEARCH_API_KEY` 优先。ANT3_WORKSPACE 是命令运行时提供的工作目录。外部执行器环境按继承名单传递。 |
| 运行阶段 | Query、Web、Full 影响初始工具集，允许按需加载。交互执行启用计时等待与用户输入。上下文预算、确定性历史裁剪和摘要压缩统一由 Harness 内核执行；全局参数来自 `Settings.context`，可在客户端「设置 → 模型 → 上下文压缩设置」或通过 `--kernel context.default_window_tokens=...` 等键和设置 API 修改，模型服务 `options.context_window_tokens` / `options.max_output_tokens` 提供每模型原始限制。 |
| 编译特性 | ant3-computer-use/native、ant3-mcp/mcp 提供平台能力。debug_assertions 区分开发者页面和遥测配置。 |
| 固定边界 | 实例配额、分解深度、单次工作坊容量和重试上限见[内核常量](../plugins/orchestrators/ant3-core/src/limits.rs)。执行并发、单根协作宽度和待命池使用 settings，可通过 `--kernel` 或设置 API 修改。审批、凭据、授权、编译特性和工具参数均不接受 --kernel 覆盖。 |

## 升级与检查

数据库版本 44 移除 self_select.idle_burn_per_min、self_select.colony_budget、energy.reserve、energy.tokens_per_energy。待命不计费，派发检查可用余额，模型按输入加输出 Token 计费。历史结算保留。写入已删除的字段会报错。旧程序无法打开升级后的数据库，回滚需要对应备份。

数据库版本 56 清理旧会话检查点和运行态数据（sessions、runs、instances、任务板、事件、消息、工作区版本记录等），以移除旧上下文投影格式且不保留回放兼容；模型服务、设置、插件、凭据、记忆、知识和技能等配置保留。

数据库版本 57 增加 `session_headers` / `session_events` 增量会话日志和 `events(kind, at)` 索引。版本 58 清理旧会话、运行态和任务历史并移除旧 `sessions` 表，不保留旧会话兼容；模型服务、设置、插件、凭据、记忆、知识和技能等配置保留。保留清理按小批次执行，清理后运行 `PRAGMA optimize` 与被动 WAL checkpoint；`/health` 通过独立只读连接返回数据库、WAL、会话与事件计数和大小告警状态，默认关闭清理。版本 59 为 `run_pauses` 增加 `reason`：人工暂停为 `operator`，守护进程正常退出时的排空暂停为 `shutdown`；重启后自动恢复 `daemon_drain` 等待，强制崩溃后无未回执派发的 Run 以 `crash_recovery` 续跑。版本 60 增加 `tool_effects` 工具副作用账本，记录每次非只读调用的声明策略、参数摘要、状态与结果摘要，用于崩溃恢复时核对已提交副作用和区分只读/幂等工具的安全重试。版本 61 增加 `run_usage` 累计预算用量表和 `events(subject, at)` 索引；调度器按预算限制模型轮数、工具调用、Token 与墙钟，并在无执行进展时暂停 Run。版本 62 增加 `run_configs` 每个 Run 的宿主配置快照和 `checkpoint_samples` 有界检查点写入采样；首次执行记录配置摘要，恢复时比较漂移，安全权限/插件状态按捕获值与当前值取交集，并支持 `/api/v1/diagnostics/overview`、`ant3 debug overview` 以及 `ant3 backup create/list/restore` 在线备份与离线恢复。版本 63 增加 `global_model_usage` 设备级模型用量账本，配合 `global_budget.*` 滑动窗口限制全部模型请求；同时加入压缩估算安全系数、软预算暂停、根任务停滞检测与备份保留数量。

调参后对照 swarm.self_selected、board.trace_deposited、research.demand 事件。OpenObserve 可查 ant3.knowledge.recall.hits、ant3.knowledge.write.items、ant3.research.demand.offers、ant3.web.relevant_results、ant3.web.attempts。零命中和未发起检索分开看。监控只为这些字段添加计数，不把整条记忆写入新属性。

### 主动记忆

内置执行器在主任务返回最终报告时，使用本次模型做一次不带工具的提取，最多等待 8 秒，最多输出 640 token。此次调用会消耗模型额度，使用原有能量记账。提取超时、格式不符或无可记内容时照常交付。设置宿主环境变量 `ANT3_DISABLE_MEMORY_LEARNING=1` 可停用新增提取，保留历史记忆的使用。等待答复、取消、子任务、审核和外接 ACP 不触发该调用。

| 类型 | 写入依据 | 默认保留或复核 |
|---|---|---|
| 偏好 | 本轮请求和已接收补充中的用户原话 | 180 天 |
| 环境 | 成功的工具回执 | 30 天 |
| 方法 | 正常结束的任务中退出码为零的命令 | 90 天 |
| 失败 | 工具报错、非零退出码或明确失败状态 | 7 天 |
| 公共事实 | 独立审核通过后由工作坊知识库核验引文，保留来源和待复核状态 | 按证据复核期限 |

前四类保存在执行设备的 `ant3.db`，通过已有个人记忆设置管理。手动文档独立维护。自动记录按类别、范围和记忆键合并，手动更正后不再自动覆盖或过期。删除后保留该键的摘要以阻止重放，原始会话和回执仍按原策略保留。最多保留 256 条未经人工更正的有效自动记录。

内置任务最多带入 10 条、约 4 KiB 的个人经验，除全局偏好外需匹配项目或主题原词。历史内容仅供参考，不能代替当次授权。提取时提供用户请求、已有匹配标签及有限的工具元数据，可包含命令和工作目录，不传网页正文和命令输出。使用 `memory.extracted`、`memory.recall` 和 `knowledge.recall` 区分写入、私有召回和公共知识召回。
