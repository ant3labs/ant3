# 能力与源码索引

本表与 `ant3 debug capabilities` 共享 `docs/implementation-status.json`。能力按涌现路径分类：涌现机制是北极星目标路径，运行底座支撑个体执行，证据与验证保证可信交付，显式编排脚手架提供确定性协作路径，支撑能力与治理/规模化按需推进。状态描述已提供的功能与缺口；验证列仅适用于该行已提供的部分。平台概览见[当前平台状态](status.zh-CN.md)，分层与约束见[架构设计](managed-agents.zh-CN.md)。

## 涌现机制

| 能力 | 状态 | 验证范围 | 当前行为与限制 |
| --- | --- | --- | --- |
| 对等 Agent 共享任务板 | 已实现 | 本机运行验收 | 发布任务无需绑定实例。Core 定义任务板协议、协作工具、路由和回执决策，Platform 注入 Run 作用域下的业务操作，Storage 管理账本和状态操作。控制面最多并行执行 8 项选型，Agent 原子认领、上报进度并可拆分。子任务全部完成后原任务可重新认领以整合。根任务由人类验收，可启用新实例审计冻结结果并有界返工。已知失败按预算重试，结果未知交回操作者。支持任务附件、同根消息和不可变文件快照。 |
| 信息素痕迹场 | 已实现 | 本机运行验收 | 完成、验收、复用和招募增强根任务痕迹，明确失败降权。默认半衰期 30 分钟、浓度上限 100、感知阈值 1.0。Agent 自建痕迹每 Run 最多 512 次、每根 8,192 条。连续返工冷却从 60 秒起步、最高 900 秒，链长上限 8。 |
| 根任务黑板与冲突裁决 | 已实现 | 本机运行验收 | 根任务黑板以稳定键和 CAS 修订发布发现。每 Run 最多 32 次，单根最多 256 键，每项可引用最多 16 个痕迹键。冲突按证据强度裁决，旧修订与裁决事件可追溯。操作员通过 ant3 debug board TASK_ID 查看。 |
| 响应阈值分工与拥挤规避 | 已实现 | 本机运行验收 | Preset 经验自适应响应阈值（成功×1/1.25、确定失败×1.25，夹[0.05,0.95]基线0.5；结果未知与取消不计经验），并按能量效率缩放（每成功均耗能/预留单位，夹0.25–4）：便宜专家响应更弱刺激，昂贵 Preset 需更强收益证据，经验统计随能力目录进入选型证据，操作员可查 /api/v1/presets/experience。任务供给刺激=浓度/(1+同根活跃工作者数)，拥挤分支降权、跨分支分散；可选种子化概率探索（splitmix64）按刺激+1 抽样防锁死。选型接收最强 8 条痕迹的稀释刺激与拥挤数。阈值是证据不是权威，能力匹配优先。 |
| 个体自选认领（选型下沉） | 已实现 | 本机运行验收 | 默认关闭。启用后待命实例按阈值响应并原子竞争认领，池按 Preset 经验繁殖。待命上限默认 64，群体预算默认 20 万，空闲消耗默认 0。环境变量可用于初始化，持久化设置在后续调度生效。通过 ant3 debug colony 检查成员与预算。 |
| 预算即能量 | 已实现 | 本机运行验收 | 根任务默认 1 亿能量，子任务共享。派工预留默认为 0，每 token 结算 1 能量并计入缓存输入。余额耗尽暂停后续模型请求，已发出的请求继续结算。通过 ant3 debug board TASK_ID 查询流水。 |
| 可靠协作消息 | 已实现 | 本机运行验收 | 持久 Outbox/Inbox、稳定消息 ID、幂等去重、投递与消费分离、暂停积压和未知结果人工处置；Agent 使用 platform.messaging 直接交接。作用域为同一 Agent 池或同一根任务；任务板 Agent 可向任意活跃同伴发起交接，接受时把发送者根任务传播给收件人（招募台账 board_peer_roots），回复保持作用域内。当前范围是本地单 daemon；远程投递与细粒度 Grant 授权不在范围内。 |
| 实例工作区与文件/JSON交接 | 已实现 | 本机运行验收 | 每个实例有私有工作区，可向同根成员发布不可变构件。文本读写和 JSON 快照每份最多 8 MiB，文件快照最多 512 MiB 并支持二进制。CLI 可读取私有工作区，Mac 成果库分页读取已完成工作与交付文件。跨轮次可写工作区分支仍在设计中。 |
| 涌现评估基线 | 规划中 | 待验证 | 单/多 Agent 同任务同验收对照尚无实现。原评测 harness 属测试代码已移除，后续以任务板的真实运行记录、能量账本和人工验收结果作为对照数据来源，不预设多 Agent 更优。 |

## 运行底座

| 能力 | 状态 | 验证范围 | 当前行为与限制 |
| --- | --- | --- | --- |
| Ant 执行循环 | 已实现 | 本机运行验收 | 模型→工具→模型循环、独立会话、观察与持久回执；运行内核可脱离平台使用。 |
| 不可变 Preset 发布 | 已实现 | 本机运行验收 | 用途、目标、指令、模型协议与插件按版本锁定；保存原始发布定义、单继承来源和能力摘要。 |
| Preset 继承与参数化 | 部分实现 | 本机运行验收 | 固定版本单继承最多 16 层，参数 schema/默认值与创建时模板展开，最多 16 个插件的能力锁及冲突校验。没有主体权限收窄、预算/资源锁或在线升级。 |
| 有限批量实例化 | 已实现 | 本机运行验收 | HTTP 以 202 接纳创建 Operation。协调器分批创建实例，1,024 个实例的全局容量计入待创建预留。默认同时执行 16 个 Run，单根任务默认 4 只蚂蚁，自选待命池默认 16 个实例，均可通过 settings 调高到各自硬上限。幂等重试复用原回执。 |
| 实例生命周期与 TTL | 部分实现 | 本机运行验收 | 支持暂停、恢复、终止、排空和 TTL，Agent 池支持 finite/maintain 扩缩容。没有空闲策略、stop/start、配置升级或单实例 Operation。 |
| Agent 池与异步 Operation | 部分实现 | 本机运行验收 | Agent 池提供异步创建/扩缩容/终止、持久槽位与代际、容量预留和重启协调；没有排空期限、Operation 单独取消或远程执行配置。 |
| 受限子任务拆分 | 已实现 | 本机运行验收 | Agent 只能拆分自己已认领且正在运行的任务；子任务只提交标题、目标与验收标准，平台在来源 Run 成功后激活并交给共享任务板，由后续选型决定执行实例，拆分者不能指定身份。限制：单次最多 8 项、层级最多 6 层、每个根任务树最多 64 项（含根任务）；每轮人工评审周期只能拆一次，失败或取消会连带取消未启动的子任务。 |
| 持久队列与取消 | 已实现 | 本机运行验收 | 持久 Run 队列提供 8 个并发槽、单实例串行、幂等提交与协作取消。已配对的远程 Worker 可领取纯文本叶子任务，结果回到原工作坊。失联时可交回本机，附件和依赖本机工具的任务由本机执行。 |
| SQLite 与恢复 | 部分实现 | 本机运行验收 | SQLite 持久化业务状态、检查点、事件和设备授权；插件通过 manifest 声明的数据域由 Storage 生成命名空间表、迁移、配额与只读视图。daemon 对数据目录持有独占锁，恢复时保留已知回执并将未知结果标为中断。备份需包含实例工作区文件，外部效果由操作者核对。 |
| 三类模型协议 | 部分实现 | 本机运行验收 | 支持 Chat Completions、Responses 和 Anthropic 工具循环与 Worker 流式正文。ant3-models 已迁为 ModelBackend 插件，协议分别维护请求、响应和流式解码；模型服务设置可持久化，实际供应商兼容性见阶段 7 报告。 |
| 内置工具与提示词包 | 已实现 | 本机运行验收 | 消息与工作区是系统能力。蚁后、工蚁和兵蚁预设默认使用内置 Harness。外部智能体通过 ACP 注册。本机 Worker 默认提供 read、write、edit、bash；bash 使用 daemon 账户及其环境运行本机 CLI。 |
| ACP 外部执行器 | 已实现 | 本机运行验收 | ACP v1 stdio 作为可选 Harness 后端执行整次 Run。显式清单可加载，macOS daemon 可读取桌面设置更新。官方 Codex ACP 的 Board Run、权限审批、取消、失败结算和 Timeline 事件已用独立 daemon 真实验收。session 句柄及最近 prompt/response 摘要已写入通用 Harness Session checkpoint，同一 daemon 跨 Run 复用 session，daemon 重启时先尝试 session/load，执行器不支持时通过历史摘要新建 session 并标记 session_recreated。[注册与调用](acp-executors.zh-CN.md)。 |

## 支撑能力

| 能力 | 状态 | 验证范围 | 当前行为与限制 |
| --- | --- | --- | --- |
| 内部工具扩展 | 已实现 | 本机运行验收 | Plugin API 定义清单、能力和调用输出，Plugin Host 负责注册、按 Run 授权、生命周期和调用。Worker 通过 tool_assembly 集中按 Run 装配工具与技能，统一插件工厂、权限过滤、Host adapter 和 ACP MCP 导出。目录搜索与导入历史分别由 ant3-knowledge 和 ant3-memory 插件提供。12 个通用工具族均已迁入 plugins/tools 并通过按 Run 授权接入；实际交互验收与宿主级插件目录改进见阶段 6 报告。Core 插件提供 14 项协作工具及类型化 Orchestrator，Workshop 设备选择、Preset 选型与执行申请、Run 回执决策通过 Plugin Host 激活。Core 的宿主级注册、设备本地启停状态、在途排空与暂停恢复已落实。Core 停用后 Native 和官方 Codex ACP 的直接 Run 及通用技能管理真实验收通过。MCP integrations 插件连接外部 MCP Server 导入 Tools，也能通过 Bridge 导出本次 Run 的只读能力。通用 Contribution 阶段已实现 actions/jobs/events 运行时：支持 interval、calendar、file、event、daemon 触发与事件游标、过滤、重试和幂等键；定时任务的规则、日历、消息解析与列表视图归入 ant3-automation 并由 interval job 驱动，遥测由 daemon job 管理并移除 Server 特判。记忆与知识策略已迁入插件：私有记忆召回/TTL/学习策略和手动文档规则位于 ant3-memory，知识收割、冲突投影、FTS 排名与环境搜索策略位于 ant3-knowledge；Storage 通过类型化端口提供给插件，索引扫描由 knowledge.indexer daemon job 管理，Platform/Worker 通过 Contribution 激活控制入口。Storage Domain Host API 已支持 manifest 声明插件自有数据域、命名空间 DDL 与增量迁移、CRUD/过滤排序分页、事务回滚、配额和宿主批准的只读视图；ant3-snippets 试点验证工作坊数据域与停用保留、卸载清理。 |
| 命令行运行诊断 | 已实现 | 本机运行验收 | ant3 debug 默认以可读格式显示，支持 --json 输出结构化数据，包括待处理事项、蚁群预算、蚁种经验、任务机制、执行证据、原始事件、实例与池、消息和私有工作区。Mac 成果库通过分页接口读取已完成工作与共享文件。 |
| API / CLI / MCP 入口 | 部分实现 | 本机运行验收 | 原生客户端、CLI 与 MCP stdio 共用 HTTP 接口和持久状态。ant3-mcp 使用官方 rmcp SDK 支持 MCP 2026-07-28 的 Streamable HTTP、stdio、server/discover、按请求 _meta 和工具 resultType，当前只提供按 Run 授权的只读 Tools。MCP resources、Prompts、Tasks、OAuth 业务能力和 CLI --wait 仍待扩展。 |
| 实时事件与查询 | 部分实现 | 本机运行验收 | 通用 CLI 查询使用持久事件游标。工作坊 SSE 支持按根任务过滤、历史分页与游标补读，并投影 ACP 和内置 Harness 的任务动作。跨资源统一订阅仍待扩展。 |
| 工作坊配对与备用路径 | 已实现 | 本机运行验收 | 共享网关支持设备配对、路径发现与撤销。启用新的路径后，客户端可用原授权重连同一工作坊。宿主仍负责运行任务与 Worker。[跨设备访问](remote-access.zh-CN.md)。 |
| 发行、生态与验收套件 | 部分实现 | 本机运行验收 | 包含项目文档、GitHub Actions、源码和 Linux 二进制安装入口。macOS 和 iOS App 正在开发中，容器交付和插件分发生态仍待扩展。 |
| 运行时机制参数 | 已实现 | 本机运行验收 | 痕迹半衰期、上限与感知阈值，探索排序，自选池容量与待命消耗，能量默认值与回充等参数持久化；保存后从下一次调度、沉积或结算生效。 |

## 治理与规模化

| 能力 | 状态 | 验证范围 | 当前行为与限制 |
| --- | --- | --- | --- |
| 预算预留与账本 | 规划中 | 待实现 | 能量账本已落地（见预算即能量条目）：预留/结算/回充/淘汰。尚未提供：跨根团队费用硬上限、供应商限价对账、进行中请求的结算边界。 |
| 身份、授权与审批 | 部分实现 | 本机运行验收 | 本机管理接口使用 loopback 与平台 token，配对客户端经共享网关以设备凭证访问授权接口。细粒度 Principal/Grant、持久审批与多租户隔离仍待实现。 |
| 监督 Worker 与所有权 fencing | 规划中 | 待实现 | 使用嵌入式本地 Worker；没有独立进程、所有权 fencing 或跨进程租约。 |
| 远程控制面与 PostgreSQL | 规划中 | 待实现 | 没有多机器 Worker、网络分区对账、分布式背压或滚动升级兼容契约。 |
| 多设备协作隔离契约 | 部分实现 | 待验证 | ant3-distributed 已建立拓扑、成员、调度、镜像复制、租约 fencing、分块、交付、交接和远程 Worker 的隔离契约。生产 Workshop、Server、Worker 和 Link 实现仍未接入该 crate，分布式一致性与网络分区处理继续单独研发。 |
| 宿主工具执行隔离 | 规划中 | 待实现 | 本机工具与 ACP 执行器按宿主用户权限执行。按平台接入操作系统级沙箱为后续工作。 |

## 当前模块 → 目标目录

| 能力 | 当前落点 | 目标目录 |
| --- | --- | --- |
| Ant 执行循环 | `plugins/harnesses/ant3-harness/src/engine.rs`<br>`plugins/harnesses/ant3-harness/src/session.rs` | `plugins/harnesses/ant3-harness/src/` |
| 不可变 Preset 发布 | `crates/ant3-platform/src/control/presets/types.rs`<br>`crates/ant3-platform/src/storage/sqlite.rs`<br>`crates/ant3-platform/src/control/presets/mod.rs` | `crates/ant3-platform/src/control/presets/` |
| Preset 继承与参数化 | `crates/ant3-platform/src/control/presets/mod.rs` | `crates/ant3-platform/src/control/presets/` |
| 有限批量实例化 | `crates/ant3-platform/src/control/fleets.rs`<br>`crates/ant3-platform/src/storage/sqlite.rs` | `crates/ant3-platform/src/control/` |
| 实例生命周期与 TTL | `crates/ant3-platform/src/control/lifecycle.rs`<br>`crates/ant3-platform/src/storage/sqlite.rs` | `crates/ant3-platform/src/control/`<br>`crates/ant3-platform/src/control/` |
| Agent 池与异步 Operation | `crates/ant3-platform/src/control/fleets.rs` | `crates/ant3-platform/src/control/`<br>`crates/ant3-platform/src/control/` |
| 受限子任务拆分 | `crates/ant3-platform/src/scheduling/board/mod.rs`<br>`plugins/orchestrators/ant3-core/src/tools/board.rs` | `crates/ant3-platform/src/scheduling/board/` |
| 持久队列与取消 | `crates/ant3-platform/src/scheduling/leases.rs`<br>`crates/ant3-server/src/api/worker.rs`<br>`crates/ant3-worker/src/runner.rs` | `crates/ant3-platform/src/scheduling/` |
| SQLite 与恢复 | `crates/ant3-platform/src/storage/sqlite.rs`<br>`crates/ant3-storage/migrations/sqlite/schema.sql`<br>`crates/ant3-storage/src/lib.rs`<br>`crates/ant3-storage/src/plugin_domains/mod.rs`<br>`crates/ant3-storage/migrations/sqlite/upgrade-55.sql` | `crates/ant3-storage/src/` |
| 三类模型协议 | `crates/ant3-plugin-api/src/model.rs`<br>`plugins/models/ant3-models/src/provider.rs`<br>`plugins/models/ant3-models/src/plugin.rs`<br>`plugins/models/ant3-models/src/transport.rs` | `plugins/models/ant3-models/src/` |
| 内置工具与提示词包 | `crates/ant3-platform/src/control/organization.rs` | `crates/ant3-platform/` |
| ACP 外部执行器 | `crates/ant3-server/src/desktop_acp.rs`<br>`plugins/harnesses/ant3-acp/src/lib.rs`<br>`plugins/harnesses/ant3-acp/src/timeline.rs`<br>`plugins/harnesses/ant3-acp/src/transport.rs` | `plugins/harnesses/ant3-acp/src/` |
| 内部工具扩展 | `crates/ant3-plugin-api/src/lib.rs`<br>`crates/ant3-plugin-api/src/action.rs`<br>`crates/ant3-plugin-api/src/contribution.rs`<br>`crates/ant3-plugin-api/src/storage.rs`<br>`crates/ant3-plugin-api/src/orchestrator.rs`<br>`crates/ant3-plugin-host/src/lib.rs`<br>`crates/ant3-plugin-host/src/contributions.rs`<br>`crates/ant3-plugin-host/src/runtime.rs`<br>`crates/ant3-plugin-host/src/trigger.rs`<br>`plugins/orchestrators/ant3-core/src/lib.rs`<br>`plugins/orchestrators/ant3-core/src/scheduling/routing.rs`<br>`plugins/orchestrators/ant3-core/src/scheduling/settlement.rs`<br>`crates/ant3-platform/src/core_host.rs`<br>`crates/ant3-platform/src/contribution_runtime.rs`<br>`crates/ant3-platform/src/plugin_domains.rs`<br>`crates/ant3-platform/src/learning.rs`<br>`crates/ant3-platform/src/memory_learning.rs`<br>`crates/ant3-platform/src/colony_environment.rs`<br>`crates/ant3-platform/src/colony_knowledge/mod.rs`<br>`crates/ant3-platform/src/scheduling/board/schedules.rs`<br>`crates/ant3-storage/src/repositories/plugin_state.rs`<br>`crates/ant3-storage/src/repositories/contribution_runtime.rs`<br>`crates/ant3-storage/src/plugin_domains/mod.rs`<br>`crates/ant3-storage/src/repositories/user_skills.rs`<br>`plugins/integrations/ant3-mcp/src/mcp.rs`<br>`plugins/integrations/ant3-mcp/src/external.rs`<br>`crates/ant3-worker/src/tool_assembly/mod.rs`<br>`crates/ant3-worker/src/tool_assembly/factories.rs`<br>`crates/ant3-worker/src/tool_assembly/grants.rs`<br>`crates/ant3-worker/src/tool_assembly/context.rs`<br>`plugins/knowledge/ant3-knowledge/src/lib.rs`<br>`plugins/knowledge/ant3-knowledge/src/knowledge.rs`<br>`plugins/knowledge/ant3-knowledge/src/search.rs`<br>`plugins/knowledge/ant3-knowledge/src/harvest.rs`<br>`plugins/knowledge/ant3-knowledge/src/subject.rs`<br>`plugins/memory/ant3-memory/src/lib.rs`<br>`plugins/memory/ant3-memory/src/policy.rs`<br>`crates/ant3-worker/src/learning.rs`<br>`crates/ant3-worker/src/colony_index.rs`<br>`plugins/tools/ant3-browser/src/lib.rs`<br>`plugins/tools/ant3-computer-use/src/tool.rs`<br>`crates/ant3-plugin-api/src/tool.rs`<br>`crates/ant3-worker/src/tool_assembly/hosts.rs`<br>`crates/ant3-worker/src/tool_assembly/interaction.rs`<br>`crates/ant3-worker/src/tool_assembly/local.rs`<br>`plugins/tools/ant3-filesystem/src/lib.rs`<br>`plugins/tools/ant3-shell/src/lib.rs`<br>`plugins/tools/ant3-workspace/src/lib.rs`<br>`plugins/tools/ant3-search/src/lib.rs`<br>`plugins/tools/ant3-documents/src/lib.rs`<br>`plugins/tools/ant3-media/src/lib.rs`<br>`plugins/tools/ant3-image/src/lib.rs`<br>`plugins/tools/ant3-analysis/src/lib.rs`<br>`plugins/tools/ant3-session/src/lib.rs`<br>`plugins/tools/ant3-automation/src/lib.rs`<br>`plugins/tools/ant3-automation/src/schedule.rs`<br>`plugins/tools/ant3-automation/src/runtime.rs`<br>`plugins/observers/ant3-telemetry/src/lib.rs`<br>`plugins/tools/ant3-snippets/src/lib.rs`<br>`crates/ant3-server/src/api/plugin_domains.rs` | `crates/ant3-plugin-api/`<br>`crates/ant3-plugin-host/`<br>`plugins/integrations/ant3-mcp/`<br>`plugins/tools/` |
| 对等 Agent 共享任务板 | `crates/ant3-platform/src/scheduling/board/mod.rs`<br>`plugins/orchestrators/ant3-core/src/tools/board.rs`<br>`crates/ant3-storage/migrations/sqlite/board.sql`<br>`crates/ant3-platform/src/scheduling/routing.rs`<br>`crates/ant3-platform/src/scheduling/decision.rs`<br>`crates/ant3-platform/src/scheduling/audit.rs` | `crates/ant3-platform/src/collaboration/`<br>`crates/ant3-platform/src/scheduling/` |
| 信息素痕迹场 | `plugins/orchestrators/ant3-core/src/traces.rs`<br>`plugins/orchestrators/ant3-core/src/algorithms/traces.rs`<br>`crates/ant3-platform/src/scheduling/traces.rs`<br>`crates/ant3-storage/migrations/sqlite/traces.sql`<br>`plugins/orchestrators/ant3-core/src/tools/board.rs` | `crates/ant3-platform/src/scheduling/` |
| 根任务黑板与冲突裁决 | `plugins/orchestrators/ant3-core/src/notes.rs`<br>`plugins/orchestrators/ant3-core/src/algorithms/notes.rs`<br>`crates/ant3-platform/src/scheduling/notes.rs` | `crates/ant3-platform/src/scheduling/` |
| 响应阈值分工与拥挤规避 | `plugins/orchestrators/ant3-core/src/algorithms/division.rs`<br>`crates/ant3-platform/src/scheduling/division.rs`<br>`crates/ant3-platform/src/scheduling/routing.rs` | `crates/ant3-platform/src/scheduling/` |
| 个体自选认领（选型下沉） | `plugins/orchestrators/ant3-core/src/algorithms/division.rs`<br>`crates/ant3-platform/src/scheduling/selfselect.rs` | `crates/ant3-platform/src/scheduling/` |
| 预算即能量 | `plugins/orchestrators/ant3-core/src/energy.rs`<br>`plugins/orchestrators/ant3-core/src/algorithms/energy.rs`<br>`crates/ant3-platform/src/scheduling/energy.rs` | `crates/ant3-platform/src/scheduling/` |
| 可靠协作消息 | `crates/ant3-platform/src/collaboration/messaging/mod.rs`<br>`plugins/orchestrators/ant3-core/src/tools/messaging.rs` | `crates/ant3-storage/src/inbox_outbox/`<br>`plugins/orchestrators/ant3-core/src/collaboration/` |
| 实例工作区与文件/JSON交接 | `crates/ant3-platform/src/workspaces/mod.rs`<br>`plugins/tools/ant3-workspace/src/package.rs`<br>`crates/ant3-worker/src/workspaces/mod.rs`<br>`crates/ant3-worker/src/tool_assembly/hosts.rs`<br>`plugins/tools/ant3-workspace/src/lib.rs` | `crates/ant3-platform/src/workspaces/`<br>`crates/ant3-worker/src/workspaces/`<br>`crates/ant3-plugin-api/src/workspace.rs` |
| 命令行运行诊断 | `crates/ant3-cli/src/debug.rs`<br>`crates/ant3-server/src/api/handlers.rs` | `crates/ant3-cli/src/debug.rs` |
| API / CLI / MCP 入口 | `crates/ant3-server/src/api/mod.rs`<br>`crates/ant3-cli/src/client.rs`<br>`crates/ant3-cli/src/main.rs`<br>`crates/ant3-cli/src/commands.rs`<br>`crates/ant3-cli/src/mcp.rs`<br>`crates/ant3-cli/examples/mcp.json` | `crates/ant3-cli/src/`<br>`crates/ant3-cli/src/mcp.rs` |
| 实时事件与查询 | `crates/ant3-server/src/api/chat.rs`<br>`crates/ant3-platform/src/collaboration/chat_execution.rs` | `crates/ant3-server/src/events/` |
| 工作坊配对与备用路径 | `crates/ant3-server/src/gateway/listener.rs`<br>`crates/ant3-storage/src/repositories/link.rs`<br>`crates/ant3-server/src/link/client.rs`<br>`crates/ant3-server/src/link/transport/ssh/tunnel.rs` | `crates/ant3-server/src/gateway/`<br>`crates/ant3-server/src/link/` |
| 预算预留与账本 | 尚无实现模块 | `crates/ant3-platform/src/accounting/`<br>`plugins/orchestrators/ant3-core/src/energy.rs` |
| 身份、授权与审批 | `crates/ant3-server/src/api/auth.rs`<br>`crates/ant3-server/src/gateway/listener.rs` | `crates/ant3-platform/src/authorization/`<br>`crates/ant3-plugin-api/src/identity.rs` |
| 监督 Worker 与所有权 fencing | 尚无实现模块 | `crates/ant3-worker/src/` |
| 远程控制面与 PostgreSQL | 尚无实现模块 | `crates/ant3-storage/src/`<br>`crates/ant3-worker/src/backends/` |
| 涌现评估基线 | 尚无实现模块 | `docs/evaluation/` |
| 发行、生态与验收套件 | `.github/workflows/check.yml`<br>`docs/getting-started.zh-CN.md` | `deploy/`<br>`examples/`<br>`docs/` |
| 多设备协作隔离契约 | `crates/ant3-distributed/src/lib.rs`<br>`crates/ant3-distributed/src/protocol.rs`<br>`crates/ant3-distributed/src/topology.rs`<br>`crates/ant3-distributed/src/membership.rs`<br>`crates/ant3-distributed/src/dispatch.rs`<br>`crates/ant3-distributed/src/replication.rs`<br>`crates/ant3-distributed/src/transfers.rs`<br>`crates/ant3-distributed/src/deliveries.rs`<br>`crates/ant3-distributed/src/handoff.rs`<br>`crates/ant3-distributed/src/leases.rs`<br>`crates/ant3-distributed/src/remote_worker.rs` | `crates/ant3-distributed/` |
| 运行时机制参数 | `crates/ant3-platform/src/settings.rs` | `crates/ant3-platform/src/settings.rs` |
| 宿主工具执行隔离 | `crates/ant3-worker/src/tool_assembly/local.rs`<br>`plugins/tools/ant3-shell/src/process.rs` | `crates/ant3-worker/src/` |

## 当前源码目录

以下从实际文件生成，列出 workspace 各 crate 与顶层插件目录，不包含构建产物。架构设计中的目标树表达职责拆分，尚未迁移的分类只保留边界说明。

```text
crates/
├── ant3-cli/
│   ├── examples/
│   │   ├── README.md
│   │   ├── board-task.json
│   │   ├── composed-preset.json
│   │   ├── fleet.json
│   │   ├── mcp.json
│   │   └── parameterized-fleet.json
│   ├── src/
│   │   ├── backup.rs
│   │   ├── client.rs
│   │   ├── commands.rs
│   │   ├── debug.rs
│   │   ├── install.rs
│   │   ├── lib.rs
│   │   ├── lifecycle.rs
│   │   ├── main.rs
│   │   ├── mcp.rs
│   │   ├── output.rs
│   │   ├── sharing.rs
│   │   ├── task_output.rs
│   │   └── tool_usage.rs
│   ├── Cargo.toml
│   └── build.rs
├── ant3-distributed/
│   ├── src/
│   │   ├── deliveries.rs
│   │   ├── dispatch.rs
│   │   ├── handoff.rs
│   │   ├── leases.rs
│   │   ├── lib.rs
│   │   ├── membership.rs
│   │   ├── protocol.rs
│   │   ├── remote_worker.rs
│   │   ├── replication.rs
│   │   ├── topology.rs
│   │   └── transfers.rs
│   ├── Cargo.toml
│   └── README.zh-CN.md
├── ant3-platform/
│   ├── src/
│   │   ├── collaboration/
│   │   │   ├── messaging/
│   │   │   │   └── mod.rs
│   │   │   ├── workshop/
│   │   │   │   └── records.rs
│   │   │   ├── chat.rs
│   │   │   ├── chat_execution.rs
│   │   │   ├── mod.rs
│   │   │   └── workshop.rs
│   │   ├── colony_knowledge/
│   │   │   └── mod.rs
│   │   ├── control/
│   │   │   ├── presets/
│   │   │   │   ├── config.rs
│   │   │   │   ├── mod.rs
│   │   │   │   ├── schema.rs
│   │   │   │   └── types.rs
│   │   │   ├── fleets.rs
│   │   │   ├── lifecycle.rs
│   │   │   ├── mod.rs
│   │   │   └── organization.rs
│   │   ├── scheduling/
│   │   │   ├── board/
│   │   │   │   ├── attachments.rs
│   │   │   │   ├── conversation.rs
│   │   │   │   ├── coverage.rs
│   │   │   │   ├── delivery.rs
│   │   │   │   ├── demand.rs
│   │   │   │   ├── handoff.rs
│   │   │   │   ├── management.rs
│   │   │   │   ├── mod.rs
│   │   │   │   ├── schedules.rs
│   │   │   │   ├── titles.rs
│   │   │   │   ├── web_pages.rs
│   │   │   │   └── workshop.rs
│   │   │   ├── audit.rs
│   │   │   ├── decision.rs
│   │   │   ├── direct.rs
│   │   │   ├── division.rs
│   │   │   ├── energy.rs
│   │   │   ├── interaction.rs
│   │   │   ├── leases.rs
│   │   │   ├── mod.rs
│   │   │   ├── notes.rs
│   │   │   ├── routing.rs
│   │   │   ├── runs.rs
│   │   │   ├── selfselect.rs
│   │   │   └── traces.rs
│   │   ├── settings/
│   │   │   └── tuning.rs
│   │   ├── storage/
│   │   │   ├── ids.rs
│   │   │   ├── mod.rs
│   │   │   ├── model_services.rs
│   │   │   ├── plugins.rs
│   │   │   └── sqlite.rs
│   │   ├── workspaces/
│   │   │   ├── history.rs
│   │   │   └── mod.rs
│   │   ├── builtin_manifests.rs
│   │   ├── colony_environment.rs
│   │   ├── contribution_runtime.rs
│   │   ├── control_tick.rs
│   │   ├── core_host.rs
│   │   ├── diagnostics.rs
│   │   ├── global_budget.rs
│   │   ├── identity.rs
│   │   ├── imported_history.rs
│   │   ├── language.rs
│   │   ├── learning.rs
│   │   ├── lib.rs
│   │   ├── limits.rs
│   │   ├── memory_learning.rs
│   │   ├── messages.json
│   │   ├── plugin_domains.rs
│   │   ├── plugin_fault.rs
│   │   ├── plugin_settings.rs
│   │   ├── runtime_config.rs
│   │   ├── settings.rs
│   │   ├── sources.rs
│   │   ├── worker_host.rs
│   │   └── worker_runtime.rs
│   └── Cargo.toml
├── ant3-plugin-api/
│   ├── src/
│   │   ├── action.rs
│   │   ├── contribution.rs
│   │   ├── environment.rs
│   │   ├── error.rs
│   │   ├── execution.rs
│   │   ├── harness.rs
│   │   ├── history.rs
│   │   ├── identity.rs
│   │   ├── learning.rs
│   │   ├── lease.rs
│   │   ├── lib.rs
│   │   ├── model.rs
│   │   ├── orchestrator.rs
│   │   ├── permissions.rs
│   │   ├── runtime.rs
│   │   ├── security.rs
│   │   ├── source.rs
│   │   ├── storage.rs
│   │   ├── tool.rs
│   │   ├── tool_receipt.rs
│   │   ├── transport.rs
│   │   └── workspace.rs
│   └── Cargo.toml
├── ant3-plugin-host/
│   ├── src/
│   │   ├── contributions.rs
│   │   ├── lib.rs
│   │   ├── model_budget.rs
│   │   ├── model_capacity.rs
│   │   ├── runtime.rs
│   │   ├── transport.rs
│   │   ├── trigger.rs
│   │   └── workspace_lock.rs
│   └── Cargo.toml
├── ant3-server/
│   ├── src/
│   │   ├── api/
│   │   │   ├── workshop/
│   │   │   │   ├── capabilities.rs
│   │   │   │   ├── checkpoints.rs
│   │   │   │   ├── deliveries.rs
│   │   │   │   ├── dispatch.rs
│   │   │   │   ├── knowledge.rs
│   │   │   │   ├── participation.rs
│   │   │   │   ├── relay.rs
│   │   │   │   ├── sync.rs
│   │   │   │   └── transfers.rs
│   │   │   ├── auth.rs
│   │   │   ├── chat.rs
│   │   │   ├── colony_environment.rs
│   │   │   ├── diagnostics.rs
│   │   │   ├── handlers.rs
│   │   │   ├── mod.rs
│   │   │   ├── plugin_domains.rs
│   │   │   ├── plugins.rs
│   │   │   ├── routes.rs
│   │   │   ├── status.rs
│   │   │   ├── worker.rs
│   │   │   └── workshop.rs
│   │   ├── gateway/
│   │   │   ├── listener/
│   │   │   │   └── forward.rs
│   │   │   ├── access.rs
│   │   │   ├── catalog.rs
│   │   │   ├── listener.rs
│   │   │   └── mod.rs
│   │   ├── link/
│   │   │   ├── transport/
│   │   │   │   ├── ssh/
│   │   │   │   │   ├── mod.rs
│   │   │   │   │   └── tunnel.rs
│   │   │   │   └── mod.rs
│   │   │   ├── client.rs
│   │   │   ├── device.rs
│   │   │   ├── discovery.rs
│   │   │   ├── limits.rs
│   │   │   ├── mod.rs
│   │   │   └── routes.rs
│   │   ├── bootstrap.rs
│   │   ├── contracts.rs
│   │   ├── desktop_acp.rs
│   │   ├── desktop_runtime.rs
│   │   ├── lib.rs
│   │   ├── limits.rs
│   │   ├── remote_worker.rs
│   │   └── workspace_root.rs
│   └── Cargo.toml
├── ant3-storage/
│   ├── migrations/
│   │   └── sqlite/
│   │       ├── board.sql
│   │       ├── cli.sql
│   │       ├── desktop.sql
│   │       ├── desktop_client.sql
│   │       ├── link.sql
│   │       ├── post_schema.sql
│   │       ├── remote_worker.sql
│   │       ├── schema.sql
│   │       ├── sources.sql
│   │       ├── telemetry.sql
│   │       ├── tool_executions.sql
│   │       ├── traces.sql
│   │       ├── upgrade-20.sql
│   │       ├── upgrade-22.sql
│   │       ├── upgrade-30.sql
│   │       ├── upgrade-31.sql
│   │       ├── upgrade-32.sql
│   │       ├── upgrade-33.sql
│   │       ├── upgrade-34.sql
│   │       ├── upgrade-38.sql
│   │       ├── upgrade-40.sql
│   │       ├── upgrade-43.sql
│   │       ├── upgrade-45.sql
│   │       ├── upgrade-46.sql
│   │       ├── upgrade-47.sql
│   │       ├── upgrade-48.sql
│   │       ├── upgrade-49.sql
│   │       ├── upgrade-51.sql
│   │       ├── upgrade-52.sql
│   │       ├── upgrade-53.sql
│   │       ├── upgrade-54.sql
│   │       ├── upgrade-55.sql
│   │       ├── upgrade-56.sql
│   │       ├── upgrade-57.sql
│   │       ├── upgrade-58.sql
│   │       ├── upgrade-59.sql
│   │       ├── upgrade-60.sql
│   │       ├── upgrade-61.sql
│   │       ├── upgrade-62.sql
│   │       ├── upgrade-63.sql
│   │       ├── upgrade-64.sql
│   │       ├── workshop.sql
│   │       └── workshop_conversation.sql
│   ├── src/
│   │   ├── plugin_domains/
│   │   │   ├── mod.rs
│   │   │   ├── records.rs
│   │   │   ├── registry.rs
│   │   │   └── schema.rs
│   │   ├── registry/
│   │   │   ├── board.rs
│   │   │   ├── mod.rs
│   │   │   ├── plugins.rs
│   │   │   └── resources.rs
│   │   ├── repositories/
│   │   │   ├── desktop/
│   │   │   │   └── migration.rs
│   │   │   ├── runs/
│   │   │   │   ├── claims.rs
│   │   │   │   ├── mod.rs
│   │   │   │   ├── read_models.rs
│   │   │   │   ├── settlement.rs
│   │   │   │   ├── startup.rs
│   │   │   │   └── state.rs
│   │   │   ├── workshop/
│   │   │   │   ├── activity.rs
│   │   │   │   ├── artifacts.rs
│   │   │   │   ├── commands.rs
│   │   │   │   ├── conversation.rs
│   │   │   │   ├── coordination.rs
│   │   │   │   ├── knowledge.rs
│   │   │   │   ├── memory.rs
│   │   │   │   ├── mod.rs
│   │   │   │   └── participation.rs
│   │   │   ├── audit.rs
│   │   │   ├── backup.rs
│   │   │   ├── board.rs
│   │   │   ├── board_continuation.rs
│   │   │   ├── board_provision.rs
│   │   │   ├── board_publish.rs
│   │   │   ├── board_reconcile.rs
│   │   │   ├── board_titles.rs
│   │   │   ├── board_transfer.rs
│   │   │   ├── board_transitions.rs
│   │   │   ├── board_view.rs
│   │   │   ├── board_workshop.rs
│   │   │   ├── budgets.rs
│   │   │   ├── chat.rs
│   │   │   ├── claims.rs
│   │   │   ├── cli.rs
│   │   │   ├── collections.rs
│   │   │   ├── colony_environment.rs
│   │   │   ├── commands.rs
│   │   │   ├── contribution_runtime.rs
│   │   │   ├── conversation.rs
│   │   │   ├── coverage.rs
│   │   │   ├── delivery.rs
│   │   │   ├── demand.rs
│   │   │   ├── desktop.rs
│   │   │   ├── diagnostics.rs
│   │   │   ├── direct.rs
│   │   │   ├── effects.rs
│   │   │   ├── energy.rs
│   │   │   ├── events.rs
│   │   │   ├── experience.rs
│   │   │   ├── fleets.rs
│   │   │   ├── global_budget.rs
│   │   │   ├── imported_history.rs
│   │   │   ├── interaction.rs
│   │   │   ├── knowledge.rs
│   │   │   ├── leases.rs
│   │   │   ├── lifecycle.rs
│   │   │   ├── link.rs
│   │   │   ├── mcp_connections.rs
│   │   │   ├── messages.rs
│   │   │   ├── mod.rs
│   │   │   ├── models.rs
│   │   │   ├── notes.rs
│   │   │   ├── plugin_config.rs
│   │   │   ├── plugin_settings.rs
│   │   │   ├── plugin_state.rs
│   │   │   ├── presets.rs
│   │   │   ├── remote_worker.rs
│   │   │   ├── resource_ids.rs
│   │   │   ├── reviews.rs
│   │   │   ├── routing.rs
│   │   │   ├── runtime_config.rs
│   │   │   ├── schedules.rs
│   │   │   ├── selfselect.rs
│   │   │   ├── settings.rs
│   │   │   ├── snapshot.rs
│   │   │   ├── sources.rs
│   │   │   ├── splits.rs
│   │   │   ├── telemetry.rs
│   │   │   ├── telemetry_export.rs
│   │   │   ├── tool_usage.rs
│   │   │   ├── traces.rs
│   │   │   ├── transactions.rs
│   │   │   ├── types.rs
│   │   │   ├── user_skills.rs
│   │   │   ├── web_pages.rs
│   │   │   ├── workspace.rs
│   │   │   └── workspace_history.rs
│   │   ├── database.rs
│   │   ├── error.rs
│   │   ├── lib.rs
│   │   └── source_terms.rs
│   └── Cargo.toml
└── ant3-worker/
    ├── src/
    │   ├── tool_assembly/
    │   │   ├── context.rs
    │   │   ├── factories.rs
    │   │   ├── grants.rs
    │   │   ├── hosts.rs
    │   │   ├── interaction.rs
    │   │   ├── local.rs
    │   │   └── mod.rs
    │   ├── workspaces/
    │   │   ├── changes.rs
    │   │   └── mod.rs
    │   ├── acp_host.rs
    │   ├── colony_index.rs
    │   ├── harness.rs
    │   ├── harness_directory.rs
    │   ├── host.rs
    │   ├── learning.rs
    │   ├── lib.rs
    │   ├── mcp_connections.rs
    │   ├── observations.rs
    │   ├── prompts.rs
    │   ├── recovery.rs
    │   ├── remote.rs
    │   ├── runner.rs
    │   ├── scheduler.rs
    │   ├── self_check.rs
    │   └── titles.rs
    └── Cargo.toml
plugins/
├── harnesses/
│   ├── ant3-acp/
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── process.rs
│   │   │   ├── timeline.rs
│   │   │   └── transport.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-harness/
│   │   ├── examples/
│   │   │   └── quickstart.rs
│   │   ├── src/
│   │   │   ├── context.rs
│   │   │   ├── driver.rs
│   │   │   ├── engine.rs
│   │   │   ├── interaction.md
│   │   │   ├── lib.rs
│   │   │   ├── limits.rs
│   │   │   ├── policy.rs
│   │   │   ├── prompt.rs
│   │   │   ├── prompts.rs
│   │   │   ├── registry.rs
│   │   │   ├── session.rs
│   │   │   ├── skills.rs
│   │   │   ├── trace.rs
│   │   │   ├── transport.rs
│   │   │   └── work.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   └── README.zh-CN.md
├── integrations/
│   ├── ant3-mcp/
│   │   ├── src/
│   │   │   ├── external.rs
│   │   │   ├── lib.rs
│   │   │   └── mcp.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   └── README.zh-CN.md
├── knowledge/
│   ├── ant3-knowledge/
│   │   ├── src/
│   │   │   ├── harvest.rs
│   │   │   ├── knowledge.rs
│   │   │   ├── lib.rs
│   │   │   ├── search.rs
│   │   │   └── subject.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   └── README.zh-CN.md
├── memory/
│   ├── ant3-memory/
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   └── policy.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   └── README.zh-CN.md
├── models/
│   ├── ant3-models/
│   │   ├── src/
│   │   │   ├── anthropic/
│   │   │   │   ├── mod.rs
│   │   │   │   ├── request.rs
│   │   │   │   ├── response.rs
│   │   │   │   └── streaming.rs
│   │   │   ├── openai_compatible/
│   │   │   │   ├── mod.rs
│   │   │   │   ├── request.rs
│   │   │   │   ├── response.rs
│   │   │   │   └── streaming.rs
│   │   │   ├── openai_responses/
│   │   │   │   ├── mod.rs
│   │   │   │   ├── request.rs
│   │   │   │   ├── response.rs
│   │   │   │   └── streaming.rs
│   │   │   ├── bailian_decision.rs
│   │   │   ├── catalog.rs
│   │   │   ├── config.rs
│   │   │   ├── discovery.rs
│   │   │   ├── errors.rs
│   │   │   ├── lib.rs
│   │   │   ├── limits.rs
│   │   │   ├── plugin.rs
│   │   │   ├── protocol.rs
│   │   │   ├── provider.rs
│   │   │   ├── streaming.rs
│   │   │   ├── transport.rs
│   │   │   └── wire.rs
│   │   └── Cargo.toml
│   └── README.zh-CN.md
├── observers/
│   ├── ant3-telemetry/
│   │   ├── src/
│   │   │   └── lib.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   └── README.zh-CN.md
├── orchestrators/
│   ├── ant3-core/
│   │   ├── src/
│   │   │   ├── algorithms/
│   │   │   │   ├── division.rs
│   │   │   │   ├── energy.rs
│   │   │   │   ├── mod.rs
│   │   │   │   ├── notes.rs
│   │   │   │   └── traces.rs
│   │   │   ├── protocol/
│   │   │   │   ├── board.rs
│   │   │   │   ├── board.txt
│   │   │   │   ├── execution.rs
│   │   │   │   └── mod.rs
│   │   │   ├── scheduling/
│   │   │   │   ├── audit.rs
│   │   │   │   ├── board.rs
│   │   │   │   ├── decision.rs
│   │   │   │   ├── mod.rs
│   │   │   │   ├── routing.rs
│   │   │   │   ├── selfselect.rs
│   │   │   │   └── settlement.rs
│   │   │   ├── tools/
│   │   │   │   ├── access.rs
│   │   │   │   ├── audit.rs
│   │   │   │   ├── board.rs
│   │   │   │   ├── messaging.rs
│   │   │   │   ├── mod.rs
│   │   │   │   └── notes.rs
│   │   │   ├── workshop/
│   │   │   │   ├── checkpoints.rs
│   │   │   │   ├── coverage.rs
│   │   │   │   ├── deliveries.rs
│   │   │   │   ├── demand.rs
│   │   │   │   ├── dispatch.rs
│   │   │   │   ├── mirrors.rs
│   │   │   │   ├── mod.rs
│   │   │   │   ├── projection.rs
│   │   │   │   ├── records.rs
│   │   │   │   ├── swarm.rs
│   │   │   │   └── transfers.rs
│   │   │   ├── board.rs
│   │   │   ├── collaboration.rs
│   │   │   ├── energy.rs
│   │   │   ├── lib.rs
│   │   │   ├── limits.rs
│   │   │   ├── messaging.rs
│   │   │   ├── notes.rs
│   │   │   ├── prompts.rs
│   │   │   ├── research.rs
│   │   │   ├── roles.rs
│   │   │   └── traces.rs
│   │   └── Cargo.toml
│   └── README.zh-CN.md
├── skills/
│   ├── ant3-automation/
│   │   ├── assets/
│   │   │   ├── skills/
│   │   │   │   ├── skill_creator.md
│   │   │   │   └── task_scheduling.md
│   │   │   └── manifest.json
│   │   ├── src/
│   │   │   └── lib.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-collaboration/
│   │   ├── assets/
│   │   │   ├── guides/
│   │   │   │   ├── coordination.md
│   │   │   │   └── verdict.md
│   │   │   ├── skills/
│   │   │   │   ├── collaboration.md
│   │   │   │   └── review.md
│   │   │   └── manifest.json
│   │   ├── src/
│   │   │   └── lib.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-development/
│   │   ├── assets/
│   │   │   ├── guides/
│   │   │   │   ├── acceptance.md
│   │   │   │   ├── inventory.md
│   │   │   │   ├── processes.md
│   │   │   │   ├── repair.md
│   │   │   │   └── shipment.md
│   │   │   ├── skills/
│   │   │   │   ├── file_management.md
│   │   │   │   ├── programming.md
│   │   │   │   └── verification.md
│   │   │   └── manifest.json
│   │   ├── src/
│   │   │   └── lib.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-documents/
│   │   ├── assets/
│   │   │   ├── guides/
│   │   │   │   ├── metrics.md
│   │   │   │   ├── pdf.md
│   │   │   │   ├── sheets.md
│   │   │   │   ├── slides.md
│   │   │   │   └── word.md
│   │   │   ├── skills/
│   │   │   │   ├── data_analysis.md
│   │   │   │   └── documents.md
│   │   │   └── manifest.json
│   │   ├── src/
│   │   │   └── lib.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-research/
│   │   ├── assets/
│   │   │   ├── guides/
│   │   │   │   ├── evidence.md
│   │   │   │   └── transfers.md
│   │   │   ├── skills/
│   │   │   │   ├── browser_operation.md
│   │   │   │   └── deep_research.md
│   │   │   └── manifest.json
│   │   ├── src/
│   │   │   └── lib.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-visual/
│   │   ├── assets/
│   │   │   ├── guides/
│   │   │   │   ├── frames.md
│   │   │   │   ├── inspection.md
│   │   │   │   ├── layout.md
│   │   │   │   ├── motion.md
│   │   │   │   └── windows.md
│   │   │   ├── skills/
│   │   │   │   ├── animation.md
│   │   │   │   ├── desktop_operation.md
│   │   │   │   └── visual_design.md
│   │   │   └── manifest.json
│   │   ├── src/
│   │   │   └── lib.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   └── README.zh-CN.md
├── tools/
│   ├── ant3-analysis/
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   └── operations.py
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-automation/
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── runtime.rs
│   │   │   └── schedule.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-browser/
│   │   ├── src/
│   │   │   ├── action.js
│   │   │   ├── lib.rs
│   │   │   └── snapshot.js
│   │   ├── vendor/
│   │   │   └── obscura/
│   │   │       ├── crates/
│   │   │       │   ├── obscura-browser/
│   │   │       │   │   ├── src/
│   │   │       │   │   │   ├── context.rs
│   │   │       │   │   │   ├── fork_virtual_url.rs
│   │   │       │   │   │   ├── lib.rs
│   │   │       │   │   │   ├── lifecycle.rs
│   │   │       │   │   │   ├── page.rs
│   │   │       │   │   │   ├── pdf.rs
│   │   │       │   │   │   └── profiles.rs
│   │   │       │   │   ├── tests/
│   │   │       │   │   │   ├── binary_fetch_body.rs
│   │   │       │   │   │   ├── input_accept.rs
│   │   │       │   │   │   └── unhandled_rejection.rs
│   │   │       │   │   └── Cargo.toml
│   │   │       │   ├── obscura-dom/
│   │   │       │   │   ├── src/
│   │   │       │   │   │   ├── lib.rs
│   │   │       │   │   │   ├── selector.rs
│   │   │       │   │   │   ├── serialize.rs
│   │   │       │   │   │   ├── tree.rs
│   │   │       │   │   │   └── tree_sink.rs
│   │   │       │   │   └── Cargo.toml
│   │   │       │   ├── obscura-js/
│   │   │       │   │   ├── js/
│   │   │       │   │   │   └── bootstrap.js
│   │   │       │   │   ├── src/
│   │   │       │   │   │   ├── cdp_watchdog.rs
│   │   │       │   │   │   ├── frame.rs
│   │   │       │   │   │   ├── import_map.rs
│   │   │       │   │   │   ├── lib.rs
│   │   │       │   │   │   ├── markdown.rs
│   │   │       │   │   │   ├── module_loader.rs
│   │   │       │   │   │   ├── ops.rs
│   │   │       │   │   │   ├── runtime.rs
│   │   │       │   │   │   ├── v8_flags.rs
│   │   │       │   │   │   └── write_stream.rs
│   │   │       │   │   ├── tests/
│   │   │       │   │   │   └── multi_isolate_teardown.rs
│   │   │       │   │   ├── Cargo.toml
│   │   │       │   │   └── build.rs
│   │   │       │   ├── obscura-net/
│   │   │       │   │   ├── src/
│   │   │       │   │   │   ├── blocklist.rs
│   │   │       │   │   │   ├── client.rs
│   │   │       │   │   │   ├── cookies.rs
│   │   │       │   │   │   ├── encoding.rs
│   │   │       │   │   │   ├── interceptor.rs
│   │   │       │   │   │   ├── lib.rs
│   │   │       │   │   │   ├── macos_proxy.rs
│   │   │       │   │   │   ├── pgl_domains.txt
│   │   │       │   │   │   ├── robots.rs
│   │   │       │   │   │   └── wreq_client.rs
│   │   │       │   │   └── Cargo.toml
│   │   │       │   └── obscura-render/
│   │   │       │       ├── assets/
│   │   │       │       │   ├── FONT-PROVENANCE.md
│   │   │       │       │   ├── LICENSE-NOTO-COLOR-EMOJI.txt
│   │   │       │       │   ├── dejavu-sans-bold.ttf
│   │   │       │       │   ├── dejavu-sans-boldoblique.ttf
│   │   │       │       │   ├── dejavu-sans-oblique.ttf
│   │   │       │       │   ├── dejavu-sans.ttf
│   │   │       │       │   ├── liberation-mono-bold.ttf
│   │   │       │       │   ├── liberation-mono-boldoblique.ttf
│   │   │       │       │   ├── liberation-mono-oblique.ttf
│   │   │       │       │   ├── liberation-mono.ttf
│   │   │       │       │   ├── liberation-sans-bold.ttf
│   │   │       │       │   ├── liberation-sans-boldoblique.ttf
│   │   │       │       │   ├── liberation-sans-oblique.ttf
│   │   │       │       │   ├── liberation-sans.ttf
│   │   │       │       │   ├── liberation-serif-bold.ttf
│   │   │       │       │   ├── liberation-serif-boldoblique.ttf
│   │   │       │       │   ├── liberation-serif-oblique.ttf
│   │   │       │       │   ├── liberation-serif.ttf
│   │   │       │       │   └── noto-color-emoji.ttf
│   │   │       │       ├── src/
│   │   │       │       │   ├── bin/
│   │   │       │       │   │   └── paint_file.rs
│   │   │       │       │   ├── border.rs
│   │   │       │       │   ├── css.rs
│   │   │       │       │   ├── dom.rs
│   │   │       │       │   ├── inline.rs
│   │   │       │       │   ├── lib.rs
│   │   │       │       │   ├── paint.rs
│   │   │       │       │   └── style.rs
│   │   │       │       ├── tests/
│   │   │       │       │   ├── fonts/
│   │   │       │       │   │   ├── LICENSE-OFL-1.1.txt
│   │   │       │       │   │   ├── PROVENANCE.txt
│   │   │       │       │   │   └── obscura-vf-test.woff2.b64
│   │   │       │       │   ├── layout_test.rs
│   │   │       │       │   └── text_decoration.rs
│   │   │       │       └── Cargo.toml
│   │   │       ├── vendor/
│   │   │       │   ├── cosmic-text/
│   │   │       │   │   ├── fonts/
│   │   │       │   │   │   ├── NotoSans-LICENSE
│   │   │       │   │   │   ├── NotoSans-Regular.ttf
│   │   │       │   │   │   ├── NotoSansArabic.ttf
│   │   │       │   │   │   └── NotoSansHebrew.ttf
│   │   │       │   │   ├── src/
│   │   │       │   │   │   ├── edit/
│   │   │       │   │   │   │   ├── editor.rs
│   │   │       │   │   │   │   ├── mod.rs
│   │   │       │   │   │   │   ├── syntect.rs
│   │   │       │   │   │   │   └── vi.rs
│   │   │       │   │   │   ├── font/
│   │   │       │   │   │   │   ├── fallback/
│   │   │       │   │   │   │   │   ├── macos.rs
│   │   │       │   │   │   │   │   ├── mod.rs
│   │   │       │   │   │   │   │   ├── other.rs
│   │   │       │   │   │   │   │   └── unix.rs
│   │   │       │   │   │   │   ├── mod.rs
│   │   │       │   │   │   │   └── system.rs
│   │   │       │   │   │   ├── attrs.rs
│   │   │       │   │   │   ├── bidi_para.rs
│   │   │       │   │   │   ├── buffer.rs
│   │   │       │   │   │   ├── buffer_line.rs
│   │   │       │   │   │   ├── cached.rs
│   │   │       │   │   │   ├── cursor.rs
│   │   │       │   │   │   ├── glyph_cache.rs
│   │   │       │   │   │   ├── layout.rs
│   │   │       │   │   │   ├── lib.rs
│   │   │       │   │   │   ├── line_ending.rs
│   │   │       │   │   │   ├── math.rs
│   │   │       │   │   │   ├── shape.rs
│   │   │       │   │   │   ├── shape_run_cache.rs
│   │   │       │   │   │   └── swash.rs
│   │   │       │   │   ├── Cargo.toml
│   │   │       │   │   ├── Cargo.toml.orig
│   │   │       │   │   ├── LICENSE-APACHE
│   │   │       │   │   ├── LICENSE-MIT
│   │   │       │   │   └── README.md
│   │   │       │   └── taffy/
│   │   │       │       ├── src/
│   │   │       │       │   ├── compute/
│   │   │       │       │   │   ├── common/
│   │   │       │       │   │   │   ├── alignment.rs
│   │   │       │       │   │   │   ├── content_size.rs
│   │   │       │       │   │   │   └── mod.rs
│   │   │       │       │   │   ├── grid/
│   │   │       │       │   │   │   ├── types/
│   │   │       │       │   │   │   │   ├── cell_occupancy.rs
│   │   │       │       │   │   │   │   ├── coordinates.rs
│   │   │       │       │   │   │   │   ├── grid_item.rs
│   │   │       │       │   │   │   │   ├── grid_track.rs
│   │   │       │       │   │   │   │   ├── grid_track_counts.rs
│   │   │       │       │   │   │   │   ├── mod.rs
│   │   │       │       │   │   │   │   └── named.rs
│   │   │       │       │   │   │   ├── util/
│   │   │       │       │   │   │   │   ├── mod.rs
│   │   │       │       │   │   │   │   └── test_helpers.rs
│   │   │       │       │   │   │   ├── alignment.rs
│   │   │       │       │   │   │   ├── explicit_grid.rs
│   │   │       │       │   │   │   ├── implicit_grid.rs
│   │   │       │       │   │   │   ├── mod.rs
│   │   │       │       │   │   │   ├── placement.rs
│   │   │       │       │   │   │   └── track_sizing.rs
│   │   │       │       │   │   ├── block.rs
│   │   │       │       │   │   ├── flexbox.rs
│   │   │       │       │   │   ├── float.rs
│   │   │       │       │   │   ├── leaf.rs
│   │   │       │       │   │   └── mod.rs
│   │   │       │       │   ├── style/
│   │   │       │       │   │   ├── alignment.rs
│   │   │       │       │   │   ├── available_space.rs
│   │   │       │       │   │   ├── block.rs
│   │   │       │       │   │   ├── compact_length.rs
│   │   │       │       │   │   ├── dimension.rs
│   │   │       │       │   │   ├── flex.rs
│   │   │       │       │   │   ├── float.rs
│   │   │       │       │   │   ├── grid.rs
│   │   │       │       │   │   └── mod.rs
│   │   │       │       │   ├── tree/
│   │   │       │       │   │   ├── cache.rs
│   │   │       │       │   │   ├── layout.rs
│   │   │       │       │   │   ├── mod.rs
│   │   │       │       │   │   ├── node.rs
│   │   │       │       │   │   ├── taffy_tree.rs
│   │   │       │       │   │   └── traits.rs
│   │   │       │       │   ├── util/
│   │   │       │       │   │   ├── debug.rs
│   │   │       │       │   │   ├── math.rs
│   │   │       │       │   │   ├── mod.rs
│   │   │       │       │   │   ├── parse.rs
│   │   │       │       │   │   ├── print.rs
│   │   │       │       │   │   ├── resolve.rs
│   │   │       │       │   │   └── sys.rs
│   │   │       │       │   ├── geometry.rs
│   │   │       │       │   ├── lib.rs
│   │   │       │       │   ├── prelude.rs
│   │   │       │       │   ├── style_helpers.rs
│   │   │       │       │   └── test.rs
│   │   │       │       ├── Cargo.toml
│   │   │       │       ├── LICENSE
│   │   │       │       └── README.md
│   │   │       ├── Cargo.toml
│   │   │       └── LICENSE
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-computer-use/
│   │   ├── src/
│   │   │   ├── native/
│   │   │   │   └── exploration.rs
│   │   │   ├── guarded.rs
│   │   │   ├── lib.rs
│   │   │   ├── native.rs
│   │   │   └── tool.rs
│   │   ├── Cargo.toml
│   │   ├── build.rs
│   │   └── plugin.json
│   ├── ant3-documents/
│   │   ├── src/
│   │   │   ├── extract.rs
│   │   │   ├── lib.rs
│   │   │   ├── operations.py
│   │   │   ├── pdf.rs
│   │   │   ├── runtime.rs
│   │   │   ├── runtime_common.py
│   │   │   └── runtime_main.py
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-filesystem/
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   ├── search.rs
│   │   │   └── text.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-image/
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   └── operations.py
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-media/
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   └── operations.py
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-search/
│   │   ├── src/
│   │   │   ├── web/
│   │   │   │   ├── api.rs
│   │   │   │   ├── extract.rs
│   │   │   │   ├── mod.rs
│   │   │   │   └── search.rs
│   │   │   └── lib.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-session/
│   │   ├── src/
│   │   │   ├── control.rs
│   │   │   └── lib.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-shell/
│   │   ├── src/
│   │   │   ├── bash.rs
│   │   │   ├── lib.rs
│   │   │   ├── limits.rs
│   │   │   ├── process.rs
│   │   │   └── sessions.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   ├── ant3-snippets/
│   │   ├── src/
│   │   │   └── lib.rs
│   │   ├── Cargo.toml
│   │   ├── README.zh-CN.md
│   │   └── plugin.json
│   ├── ant3-workspace/
│   │   ├── src/
│   │   │   ├── lib.rs
│   │   │   └── package.rs
│   │   ├── Cargo.toml
│   │   └── plugin.json
│   └── README.zh-CN.md
└── README.zh-CN.md
```

维护方式：修改能力 JSON 或源码目录后运行 `python3 .github/scripts/render-progress.py`；CI 使用 `--check` 检查文档同步与来源路径。
