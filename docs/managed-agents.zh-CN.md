# Ant³ Managed Agents 架构设计

本文定义平台的目标架构、领域边界、状态约束和模块布局。可用能力与限制见[当前平台状态](status.zh-CN.md)，运行步骤和接口用法见[平台使用指南](getting-started.zh-CN.md)。文中的扩展接口和目标目录用于架构约束，不表示对应能力均已提供。

## 1. 产品目标与交付边界

Ant³ 的目标是让用户发布任务后，由平台按需组织对等 Agent 工作。用户通过控制面将工作要求和验收标准写入共享任务板，无需预选 Agent 或 Preset。控制面扫描任务、选择适合的已发布 Preset、启动独立实例并管理生命周期；实例启动后认领任务，执行或拆分，再把细分任务投回任务板。新任务进入同一循环。

Ant 是包含模型 / 工具循环、会话和回执的标准运行件；Preset 为它注入指令、模型协议与工具能力，形成不同用途的 Agent。全部 Agent 使用同一协作协议，系统没有固定 leader。规划、研究、评审和整合可以是任务内容，不能成为内核强制的身份等级。

每个 Agent 拥有独立的配置、会话、能力权限和工作区；平台提供共享任务上下文、可靠消息、任务认领、产物验证与整合。首次体验应能解释“哪个 Agent 因为什么在做什么、交付了什么、结果如何验证、发生故障后如何处理”。

平台交付涵盖运行时、控制面、存储、Worker、模型适配器、四类入口和可操作的协作演示。演示必须产生真实调度、工具回执与产物证据。

品牌中的 ³ 表达认领、贡献与接力的组合。架构不预设三个 Agent 或固定角色数量；实例规模由控制面按配额、预算与 Worker 容量管理。无限衍生表达开放的组合空间，实际实例创建、派生深度、并发和存续时间都受显式资源约束。

平台采用“一切能力皆插件”的扩展范式：模型、工具、外部工具连接器、技能、提示词、渠道与策略通过统一插件描述、安装、绑定和版本管理。核心保留不可绕过的状态、权限、回执和生命周期契约。官方模型接入范围限定为 OpenAI-compatible Chat Completions、OpenAI Responses、Anthropic Messages 三类协议。

## 2. 领域边界

| 层 | 负责 | 不承担 |
| --- | --- | --- |
| Ant 内核 | 单次模型/工具循环、会话、观察与回执、取消 | 团队规划、实例数量、跨 Agent 任务所有权 |
| 控制面 | Preset 发布与动态选型、容量、Agent 池与实例生命周期、能力绑定 | 将选型模型变成指挥其他 Agent 的永久 leader |
| 组织服务 | 共享任务板、原子认领、任务来源与结果；根任务内的消息、痕迹、工作区快照与验收 | 直接读写模型私有推理、跳过平台状态校验 |
| 调度与执行 | 持久队列、执行容量、所有权、等待/恢复 | 将进程或 Worker 身份等同于 Agent 身份 |
| 插件宿主 | 包校验、版本快照、装配、调用、健康与撤销 | 允许外部代码自行声明平台权限 |
| 入口适配器 | 原生 App、HTTP、CLI 和 MCP 的命令与查询映射 | 各自创建数据库、执行循环或独立状态 |

领域中立的运行内核保留独立使用方式。平台协调逻辑通过应用服务和端口组合，不进入单 Agent 执行循环。

## 3. 理论基础如何落实

平台采用“观察模型输出 → 执行工具 → 返回观察”的交互循环，以明确的系统模型描述多 Agent 身份、协作、执行与验证。理论基础用于形成可审查契约，不承担正确性证明。

| 基础 | 用途 | 需要写成的工程契约 |
| --- | --- | --- |
| 部分可观测决策、ReAct 式观察/行动循环 | 模型只掌握有限历史和工具观察，必须区分事实、推测与结果 | Observation、证据引用、工具回执、终止条件；不能用自述的成功代替工具证据 |
| Actor 模型 | Agent 具有独立身份、局部状态，通过消息协作 | 每个会话的有效写入者、持久 Inbox、消息 envelope、监督与唤醒；Agent 不等于常驻进程 |
| 共享任务板与组织协作协议 | 让多个 Agent 围绕共同任务发布证据与贡献 | 共享任务/结果的版本、可见范围、认领规则、冲突裁决；无需共享所有私有思考历史 |
| 状态机与持久执行 | 把意图、认领、执行、回执和结算连接起来 | 转移前置条件、事务边界、幂等键、检查点、恢复路径、结果未知的处置 |
| 分布式系统的租约与 fencing | Worker 断连后可能仍在运行，旧所有者不能继续提交有效状态 | 单调 generation、存储写入校验、执行端凭证或隔离；仅有超时或心跳缺失不足以证明旧进程已停止 |
| 最小权限与能力委派 | 工具调用与 Agent 消息不能自行扩大权限 | Principal、scope、凭证引用、预算上限；子任务的有效权限不得超过委派者和目标 Agent 权限的交集 |
| 反馈控制与评估 | 让系统依据外部结果修正执行，而非只累积文字 | 明确验收标准、独立验证、有限重做、停止/升级条件；比较单 Agent 与协作系统的质量、成本和耗时 |

“收集 → 认领 → 行动 → 验证 → 整合”适合作为组织协作的逻辑阶段。阶段允许回退和并发，不能强制所有任务按固定五步选择工具。工具策略与任务分解可由模型决定，权限、状态转移、费用边界和证据校验由平台执行。

规格覆盖 Preset/实例对象与状态、插件与三类模型协议、消息与委派、故障与恢复、权限/预算与评估。任务分配算法、复杂规划和长期记忆应作为可替换策略，与平台状态约束分离。

参考入口：[ReAct](https://arxiv.org/abs/2210.03629)、[Actor Model of Computation](https://arxiv.org/abs/1008.1459)、[Lamport：Time, Clocks, and the Ordering of Events](https://lamport.azurewebsites.net/pubs/time-clocks.pdf)。这些是设计背景，不构成对 Ant³ 正确性或性能的证明。

持久编排与协作领域的边界及 Temporal 概念对照见[多 Agent 协作与 Durable Workflow](durable-workflows.zh-CN.md)。

### 3.1 群体涌现机制路线

北极星目标是让对等 Agent 像蚁群一样，通过环境中的信息交换涌现群体智能：个体只依据局部规则行动，全局秩序从痕迹的正反馈与蒸发中长出，而不是由中央规划者预先安排。控制面保留容量、权限、预算与状态契约，不成为事实 leader。

| 机制 | 蚁群对应 | 设计 |
| --- | --- | --- |
| 信息素痕迹场：浓度、固定权重增强、半衰期蒸发、饱和 | 信息素沉积与蒸发 | [痕迹场](traces.zh-CN.md) |
| 已验证事件驱动增强：完成、人类验收、同级复用 | 成功觅食路径的正反馈 | [痕迹场](traces.zh-CN.md) |
| 招募放大：成功 Run 放大其留下的路径信号 | 串联奔跑与招募 | [痕迹场](traces.zh-CN.md) |
| 痕迹加权供给与可选概率探索（种子化、底部概率） | 分支概率选择，防锁死 | [痕迹场](traces.zh-CN.md) |
| 选型接入痕迹证据（不可信、能力匹配优先） | 环境梯度引导 | [自选](selfselect.zh-CN.md) |
| 单/多 Agent 同任务对照与信息复用度量 | 群体收益的科学验证 | [评估](evaluation.zh-CN.md) |
| 局部感知：Agent 默认只见邻域（目标/认领/祖先/子任务），scope=all 可选退出 | 蚂蚁的局部视野 | [任务板](task-board.zh-CN.md) |
| 响应阈值分工：Preset 经验自适应阈值（成功降/失败升），选型按刺激-阈值响应 | 分工的响应阈值模型 | [自选](selfselect.zh-CN.md) |
| 负反馈：失败路径降权、黑板冲突裁决、振荡抑制 | 死路放弃与反振荡 | [痕迹场](traces.zh-CN.md) |
| 个体损失鲁棒性：有界重试、新个体接手 | 蚁群损失个体后仍收敛 | [任务板](task-board.zh-CN.md) |
| 拥挤规避：同根活跃工作者稀释任务刺激，供给跨分支分散 | 拥挤与路径放弃 | [痕迹场](traces.zh-CN.md) |
| 预算作为能量与选择压力 | 能量约束驱动高效觅食 | [能量](energy.zh-CN.md) |
| 个体自选认领：选型下沉，游走池按经验繁殖 | 蚂蚁没有调度员 | [自选](selfselect.zh-CN.md) |

各机制的实现范围与缺口以[能力索引](capabilities.zh-CN.md)为准；实验性开关（自选、探索）默认关闭。

任务分配算法始终是可替换策略；涌现机制以策略与痕迹场实现，不改变平台强制的状态、权限与证据契约。

## 4. 目标架构

```mermaid
flowchart TB
    User[用户发布任务] --> API[控制面入口]
    API --> Board[共享任务板：待认领 / 执行 / 等待 / 结果]
    Board --> Router[控制面选型策略]
    Catalog[已发布 Preset 与能力目录] --> Router
    Model[可替换的低延迟选型模型] --> Router
    Router --> Lifecycle[容量与实例生命周期管理]
    Lifecycle --> A[Agent A：Preset + 独立 Ant]
    Lifecycle --> B[Agent B：Preset + 独立 Ant]
    Lifecycle --> C[Agent C：Preset + 独立 Ant]
    A -->|认领 / 拆分 / 结果| Board
    B -->|认领 / 拆分 / 结果| Board
    C -->|认领 / 拆分 / 结果| Board
    Board <--> DB[(SQLite：任务 / 认领 / Run / 事件)]
    A --> CapA[模型与绑定工具]
    B --> CapB[模型与绑定工具]
    C --> CapC[模型与绑定工具]
```

入口通过同一控制面服务，共用应用命令、权限检查、对象 ID、幂等和错误语义。原生 App 与 CLI 使用同一宿主的 HTTP 接口。MCP stdio 复用 HTTP 客户端与 daemon 的持久状态。

控制面负责“按当前任务需要启动哪些能力”；组织服务负责“工作如何被认领、拆分、共享和结算”；Ant 负责“一次执行如何与模型和工具交互并留下可信回执”。选型模型输出已发布 Preset 的名称、版本和理由，平台校验后才创建实例。模型决定不能绕过容量、权限与状态检查。

集中式控制面与 SQLite 提供公共基础设施；Agent 的对等地位由统一协作协议保证。任务父子关系只表达拆分来源和结果依赖，不能推出 Agent 的上下级关系。Rust 的并发运行时可降低实例装配和调度开销，模型推理与外部工具延迟仍由对应服务决定。

本地部署将控制面、组织服务、调度器和嵌入式 Worker pool 装配在一个守护进程中，使用 SQLite 与本地文件存储。进程内分层保留多进程 Worker、PostgreSQL、多机器与容器后端的适配边界。可信进程内/本地插件运行与容器级安全隔离属于不同执行模式。

## 5. 核心对象与不变量

| 对象 | 职责 |
| --- | --- |
| AgentPreset / PresetVersion | 用户定义的 Preset Agent：主要功能、默认目标、指令、模型、插件、权限和资源配置；发布版本不可变，可有显式继承关系 |
| SpawnOperation / AgentFleet | 一次批量创建的进度与结果，以及持续管理 N 个同类实例的实例组；记录期望数量、当前数量和扩缩容策略 |
| AgentInstance | PresetVersion 的独立实例，含唯一 ID、实例参数、工作区、身份、生命周期与派生来源；不可变 Preset 快照不与兄弟实例共享可变会话 |
| PluginPackage / PluginVersion / PluginBinding | 外部插件包、内容寻址的不可变版本，以及某 Preset/实例获准使用的能力和配置绑定 |
| Worker / WorkerSlot | 执行容量与所有者身份；一个 Worker 可执行多个 Agent 的不同会话，不能把 Worker ID 当作 Agent ID |
| BoardTask | 发布时无实例绑定的任务，包含要求、验收标准、根任务和拆分来源；选型、实例启动和认领分别留痕 |
| Session / Run | 会话历史与单次输入执行；调度重试不能覆盖旧 Run 结果 |
| Message / Inbox / Outbox | 消息内容、待消费状态、待可靠发送状态；统一 message_id、causation_id、correlation_id、作用域与权限 |
| Artifact / Contribution / Review | 版本化输出、某次尝试的提交、基于指定版本和标准的验收证据 |
| Principal / Grant / BudgetReservation | 谁在操作、获准做什么、执行前预留的额度；密钥本体不进入消息或日志 |
| PlatformEvent / AuditRecord | 可重放的平台事实与权限操作记录；与可丢失的调试 Trace 分开存储 |

目标系统遵循以下不变量；具体部署支持的约束由其执行后端和能力声明确定：

1. 同一会话只有一个有效写入所有者；旧 Worker 的 generation 不能写入新所有者状态。存储 fencing 不会撤销已经发出的外部请求，外部效果还需执行端的幂等、凭证撤销或隔离。
2. BoardTask 的认领、Run 创建、预算预留和相关 Outbox 记录在可证明的事务边界内提交；跨存储操作通过可恢复协议衔接。
3. 消息默认至少一次投递，消费者以稳定键去重。应用命令另有作用域内幂等键与内容指纹，不把不同入口的同一请求当作不同任务。
4. 宿主身份从认证上下文取得；不能信任客户端填入 `InboundEvent.payload.context` 的 principal、权限或预算。Source 适配层负责显式映射与保留字段过滤。
5. 共享任务板与工作区快照保存版本化事实、证据与产物引用；Agent 私有会话不自动广播，任务数据和检索文本不获得指令权限。
6. 模型提出“完成”只会提交待验收结果；根任务成功需要满足验收标准的人类评审或独立验证，以及已持久化的整合结果。
7. 预算预留在调用前原子检查，调用后按供应商 usage 对账；缺失 usage 标记未知并保守处理。费用硬上限需要明确提供商限价、单次输出限制及进行中请求的结算边界，不能仅靠事后累计。
8. 取消停止新增工作并向子任务传播，已开始的操作进入收尾。无法证实外部结果时保留 outcome-unknown，不能把它展示为已回滚或可安全重试。
9. 发布任务无需实例或 Preset 身份。启动实例不构成认领，任务所有权必须经过原子认领；同一任务同时至多有一个有效执行者。
10. 任务拆分由 Agent 提出，子任务的 Preset 选型由控制面处理。拆分记录保留来源，不能授予来源 Agent 管理新实例的权力。

## 6. 状态与协作闭环

BoardTask 主路径：

```mermaid
stateDiagram-v2
    [*] --> staged: 拆分接纳，等待来源结算
    staged --> pending: 来源 Run 成功
    [*] --> pending: 根任务发布
    pending --> running: 选型、启动实例并原子认领
    running --> waiting: 拆分子任务
    waiting --> pending: 子任务完成，重新可认领整合
    running --> completed: 执行成功
    completed --> pending: 评审退回，有界返工
    completed --> [*]: 评审通过归档
    running --> interrupted: 无法确认外部效果
    running --> failed: 确定失败且不能继续
    pending --> cancelled: 取消
    waiting --> cancelled: 取消
    running --> cancelled: 协作收尾
```

图展示主路径；实施前还需转移表，定义各状态的超时、取消、权限撤销与预算耗尽行为。例如待评审任务的取消必须处理已存在的结果，不能抹去历史。任务状态与 Run 状态分别保存：任务被退回重排队，旧 Run 的结算事实仍然存在。

默认任务流：用户发布工作 → 任务板持久接纳 → 控制面按任务与能力目录选型 → 启动 Preset 实例 → Agent 原子认领 → 工具行动或拆分子任务 → 子任务回板触发新一轮选型 → 收齐子任务结果后，原任务重新可认领 → 普通实例整合结果。

任务板不要求固定规划 / 研究 / 汇总角色，后续整合也不要求原实例继续执行。拆分需要最大深度、最大子任务数和总任务数限制；启用费用治理时还需限定总预算，防止循环拆分和消息风暴。

上面的状态图描述包含预算的目标契约。任务板当前保存认领、Run、拆分与结果，根任务支持独立验证与人工评审；任务 `completed` 表示已知执行成功，不代表验收标准已经自动证明。具体状态与接口见[共享任务板](task-board.zh-CN.md)。

等待应当是持久状态：记录等待条件、释放 Worker，唤醒时生成后续执行尝试和输入事件。保持一个异步 future 挂起无法代替持久等待协议，会占用执行容量且无法独立处理进程重启。

恢复至少区分三种情况：尚未开始的工作可重新认领；有完整回执的操作复用证据；已开始且结果未知的操作先对账或等待人工裁决。中断结算只是恢复协议的一步：宿主先证明旧运行已停止，再结算中断记录，之后显式创建续行事件。恢复记录与自动断点续跑需要分别定义。

## 7. Preset Agent、批量实例化与生命周期

### 7.1 Preset 是可发布的 Preset 定义

Preset Agent 用 `AgentPreset` 表达，是用户可维护的定义；`PresetVersion` 是校验后发布的不可变版本。定义包含主要功能、适用范围、预期目标/验收模板、系统指令、模型引用、插件依赖、工具与资源权限、默认预算以及实例参数 schema。Preset 与实例是定义和运行的关系；任务拆分来源保存在任务记录中，不定义平台通用的 Agent 权限等级。

Preset 可以基于一个已发布版本衍生：发布时解析继承与参数，生成完整快照与依赖锁，保留 `extends` 来源以便比较。采用固定版本单继承，禁止循环；衍生版本只能在发布者获准的权限内调整能力。升级 Preset 不自动改写既有实例的版本。实例化默认不复制 Preset 作者或父实例的私有会话、凭证和外部操作身份；需要种子上下文时，必须显式提供获准的数据快照及来源。

下面的声明式结构表达目标配置关系；具体可执行 JSON 格式见[Preset 定义](presets.zh-CN.md)：

```yaml
api_version: ant3/v1
kind: AgentPreset
metadata:
  name: researcher
  version: 1.0.0
spec:
  purpose: 从给定资料中提取有来源的研究结论
  objective_template: 回答指定主题，所有主要结论附来源，并满足提交时的验收标准
  instructions_file: ./instructions.md
  model:
    profile: research-default  # 引用平台中按三类协议之一配置的模型
  plugins:
    - id: community.research-tools
      version: 1.2.0
      capabilities: [tools.read_document, tools.submit_contribution]
  parameters_schema:
    type: object
    properties:
      topic: {type: string}
    required: [topic]
    additionalProperties: false
  permissions:
    workspace: private
    shared_resources: [board-evidence]
    delegation:
      allowed: false
  limits:
    max_concurrent_runs: 1
    max_output_tokens_per_call: 4096
    max_tool_calls_per_run: 32
  lifecycle:
    idle_policy: suspend
    ttl_seconds: 86400
```

默认目标是可参数化的任务意图，实例创建不会自动宣告正在处理某项任务。调用者可以只创建待命实例，由任务板选型与认领绑定实际工作。平台将实例参数、实际目标与最终配置快照记录下来；具体任务的验收标准可以比 Preset 模板更严格。

### 7.2 控制面对外提供 N 实例启动 API

```http
POST /v1/agent-fleets
Idempotency-Key: research-batch-001
Content-Type: application/json

{
  "preset": {"name": "researcher", "version": "1.0.0"},
  "count": 20,
  "mode": "finite",
  "parameters": {"topic": "给定资料的观点比较"},
  "allocation": "shared-work-queue",
  "lifecycle": {"ttl_seconds": 3600}
}
```

响应为 202，返回 `operation_id`、`fleet_id`、期望实例数、操作状态和查询链接。实例列表分页读取，创建进度通过平台事件观察；不能在一次请求中阻塞到 N 个模型调用完成。批量创建表示实例从共享任务板认领各自工作，不代表向 20 个实例广播同一任务。

控制面先校验 Preset 与插件锁、参数、调用者权限、实例数配额和预算范围，持久化 SpawnOperation/AgentFleet 与实例槽位，再由协调循环逐步创建实例。幂等键约束请求作用域与内容指纹，`(fleet_id, slot, generation)` 唯一键避免重试时重复创建。大批量创建按有界批次推进，API 必须暴露部分就绪、失败原因和当前数量。

`desired_count` 表示用户希望保有的非终结实例数量；实际正在执行的数量还受 Worker 容量和队列限制。实例参数和生命周期覆盖项只能在 Preset 允许的范围内收窄权限与资源，不能借创建请求扩大能力。实例创建后处于待命，不强制常驻模型连接或占用 Worker。扩容调整 desired_count；缩容先标记选中实例 drain，停止派发新工作，按可配置期限等待收尾，必要时进入取消/未知结果处理，随后退休。缩容到零仍保留实例组、历史与产物。

实例组策略区分 `maintain` 与 `finite`，创建请求显式选择，交互界面默认 finite：maintain 持续补足非终结实例数量；finite 只创建本批指定数量，完成或 TTL 到期后不补建，报告批次终态。显式终止整个实例组会停止其协调循环；单独终止 maintain 组中的实例会触发补建，必须在 API/UI 明示。实例初始化失败按有界重试处理，权限不足或配置错误不会无限补建。

### 7.3 实例生命周期由控制面协调

实例同时保存 desired state、observed state、generation 和状态原因。生命周期与单次 Run/任务状态分离，建议至少包含 provisioning、ready、busy、suspended、draining、stopped、failed、terminated；ready/busy 是 Worker 反馈的观测状态，用户不能通过 PATCH 任意填写。

- `suspend`：暂停派发，当前运行按声明策略收尾，保留工作区、会话与 Inbox；恢复后继续消费授权消息。
- `stop/start`：释放/重新建立执行资源，保留持久身份与历史；重启先处理旧运行所有权及未知结果。
- `terminate`：进入终结状态，禁止新运行；审计、回执和产物按保留策略保存，工作区清理由独立 GC 执行。
- `upgrade`：显式创建新的实例配置 revision，在可接受边界切换 Preset/插件锁；默认不继承旧供应商的 opaque continuation，必要时从可移植历史新建会话。

控制面通过 desired/observed 协调循环、Worker 心跳、租约与 generation 管理这些动作，服务重启后可继续协调。暂停、缩容、重启与终止各自有可查询的 Operation，不能只更新数据库中的显示标签。

### 7.4 运行中 Agent 的衍生

Agent 可通过获准的组织插件调用 `agents.spawn`，引用允许的 PresetVersion 并请求 N 个子实例。请求仍进入相同控制面路径，模型不能直接启动进程、修改实例数据库或获得管理员凭证。记录根任务、父实例、父 Operation 和谱系；总实例配额、最大派生深度、预算、TTL 与委派 scope 逐层收窄，循环引用和超额请求在创建前拒绝。

父实例终止时如何处理子实例由预先授权的 `cascade` 或 `detach` 策略决定，detach 需要新的明确责任者和预算归属。子实例创建必须有明确的任务来源和授权，不引入脱离任务的自动繁殖。

## 8. 一切能力皆插件：契约与热加载

### 8.1 扩展面与核心边界

插件统一安装与管理，可以贡献 Model、Tool、Skill、PromptSection、Source、Transport、Policy、Observer/TraceSink，以及组织工具和验证器。存储、Worker 执行环境等基础设施后端也通过受控 Provider 接口注册，正在使用的数据库迁移需要独立维护流程，不纳入能力热加载。

插件声明“提供什么能力、需要什么权限”；平台决定“哪些能力可以绑定给哪些实例”。组织消息、任务认领、产物提交可以由第一方插件暴露给 Agent，底层事务、状态校验与身份检查仍由组织服务执行。策略插件可以进一步收窄权限，不能关闭平台强制授权、预算、fencing 与审计。

插件包不要求 Rust 编写。外部作者可提供声明式资源、实现版本化 RPC 的独立进程，或声明远程 MCP/HTTP 服务。官方内置 Rust 能力也经过相同 manifest、版本与绑定目录，以便用户理解统一的发现和权限模型。技能包允许只包含资源，无需可执行文件。

### 8.2 包格式与运行方式

插件 manifest 至少包含 ID、不可变版本、插件协议版本、宿主兼容范围、入口/运行方式、能力与输入输出 schema、配置 schema、权限需求、依赖、内容摘要及健康检查约定。名字以发布者命名空间限定，能力以 `plugin_id/capability` 引用，避免不同作者的工具重名。

```yaml
api_version: ant3.plugins/v1
id: community.research-tools
version: 1.2.0
host_compatibility: ">=0.3,<1.0"
runtime:
  type: process
  command: ./bin/research-tools
  protocol: ant3-plugin-rpc/v1
capabilities:
  - name: tools.read_document
    kind: tool
    schema: ./schemas/read_document.json
  - name: tools.submit_contribution
    kind: tool
    schema: ./schemas/submit_contribution.json
config_schema: ./schemas/config.json
permissions:
  workspace: read
  services: [artifacts.read, contributions.submit]
```

上例表达插件包的完整目标结构；可执行进程包格式见[进程插件规范](process-plugins.zh-CN.md)。安装时对完整包计算 digest 并写入依赖锁；配置与密钥使用引用，密钥本体不写入插件锁或会话快照。安装包、启动插件进程和给 Agent 授权是不同操作，安装完成不自动产生实例调用权限。

| 运行方式 | 用途 | 热加载与隔离边界 |
| --- | --- | --- |
| 声明式资源包 | Presets、技能、提示词、schema | 校验并生成不可变资源快照，新绑定引用新版本 |
| 独立插件进程 | 外部工具、服务与可执行能力 | 建立新版本进程与版本化 RPC，旧调用排空后回收；仅分进程不等于沙箱 |
| 远程 MCP / HTTP | 外部工具目录与服务 | 固定发现的 schema/能力快照，连接和凭证由平台托管；远端代码不可由平台锁定，需记录服务版本或标记版本保证范围 |
| 内置 Rust Provider | 三类模型协议、存储与核心运行集成 | 随宿主二进制发布；配置和绑定可热更新，变更编译代码需要升级宿主 |

外部代码热加载采用独立进程/远程协议。Rust 动态库缺少可依赖的稳定 Rust ABI，运行中卸载也有 future、线程与资源生命周期风险，因此不把 `dlopen/dlclose` 作为默认插件机制。将来如引入 Wasm 或稳定 C ABI 插件，应有独立适配器和契约测试。

进程插件 RPC 至少定义握手/能力发现、调用、进度、取消、健康检查与关闭，以及 invocation_id、deadline、授权上下文、schema 版本和错误分类。每项外部能力另声明副作用类别、幂等与对账支持、并行安全性，默认按有副作用且不可安全重放处理；声明不能代替平台授权或工具自身验证。重连后的查询/对账是独立能力；RPC 中断不会自动意味着远端工具没有执行。插件使用平台下发的最小能力凭证，不能自行声称调用者身份。

### 8.3 热加载、切换与回滚

热加载表示 daemon 无需重启即可安装、激活和绑定新的外部插件版本。推荐流程为：发现文件变化/收到安装命令 → 暂存不可变包 → 校验 manifest、digest、schema 与依赖 → 启动并检查健康 → 构建候选注册快照 → 原子发布新版本 → 对获准实例显式切换 → 排空旧调用 → 回收无引用运行资源。

开发模式可 watch 插件目录并发布候选版本；发布失败保留旧快照。生产实例默认固定 PresetVersion 与插件锁，安装新版本不会自动修改全部实例。用户通过 activate/rollout 选择新实例默认版本或指定实例组升级，状态与进度由控制面暴露。

一次 Run 固定使用同一注册与 schema 快照。跨 Run 的 Session 默认保留绑定，切换前检查已加载工具定义、历史回执与供应商 continuation 的兼容性；不兼容时创建新的会话 revision/新 Session，保留旧历史。Registry 与资源内容都必须在绑定层物化为不可变版本，不能让一次运行前后读到不同文件内容。

旧插件进程在最后一个调用/引用释放后退出，但插件包、schema、digest 和历史绑定按保留策略保存，以支持请求重建。回滚恢复旧版本绑定，只影响后续运行，不能撤销新版本已产生的外部效果。禁用/撤销权限属于紧急控制：先阻止新调用，再取消或隔离进行中的调用，保留已发生或未知的结果；不能等待下一次常规 rollout 才生效。

远程服务重新发现时若 schema 或服务版本与绑定不符，应阻止不兼容调用并生成候选绑定，不能静默覆盖实例使用的工具目录；保存本地快照不能保证第三方远端行为永远不变。

版本发布本身原子完成，大规模实例 rollout 可分批并有部分成功，不能宣称同时切换全部实例。平台应显示期望版本、实际版本、健康、失败原因和可回滚范围。

## 9. 模型接入范围：三类协议

官方模型接入只实现以下三类；模型 ID、base URL、密钥引用与能力配置由用户提供，不按供应商品牌重复开发适配器。

| 配置标识 | 协议 | 必需行为 |
| --- | --- | --- |
| `openai-compatible` | OpenAI-compatible Chat Completions | 消息与工具调用映射、流式输出、工具结果关联、usage/finish reason 与错误映射；兼容服务按能力探测，不默认全量等价 |
| `openai-responses` | OpenAI Responses | 输入/输出 item、工具调用与回传、流式事件、usage、continuation 及可移植历史边界；不作为 Chat Completions 的简单 URL 替换 |
| `anthropic` | Anthropic Messages | system/messages、content blocks、tool_use/tool_result、流式块与增量 JSON、usage/stop reason 与错误映射 |

统一 `Model` 端口保留三类协议的必要信息；不支持的能力显式拒绝，避免静默降级。官方适配器按插件 Provider 注册，Preset 引用平台模型 profile；实例化时解析为非秘密配置快照与密钥引用。供应商 continuation 只能由对应适配器解释，不能直接跨协议/模型重用。

共同契约覆盖工具 schema 支持范围、tool call ID、流式中断、取消、输出上限、上下文窗口、缓存用量、超时与错误分类。usage 缺失保持未知，脱敏的 provider metadata 与可重建输入分开处理。重试采用明确的分层策略，工具外部效果与结果未知不会因为模型适配器存在重试能力而被自动重放。

三类协议都需要契约测试与可配置适配器。CI 默认用协议 fixture 覆盖成功、错误、流式分片和中断；真实服务 smoke test 由显式密钥配置启用，不让社区测试依赖付费账号。本地模型服务只要通过其中一类协议的兼容性检查即可使用，不增加第四套官方协议。

## 10. 统一入口与协议映射

原生工作坊、CLI 与 MCP stdio 通过同一个 daemon 操作任务和实例。Linux 可独立运行服务，macOS App 也可启动本机 daemon。配对客户端通过共享网关访问获授权的工作坊功能。macOS 和 iOS App 正在开发中。[配对与路径](remote-access.zh-CN.md)

| 操作 | HTTP | CLI |
| --- | --- | --- |
| 发布 Preset | `POST /api/v1/presets` | `ant3 presets publish --file preset.json` |
| 创建 Agent 池 | `POST /api/v1/agent-fleets` | `ant3 fleets create --file fleet.json --key KEY` |
| 发布任务 | `POST /api/v1/board/tasks` | `ant3 board publish --file task.json --key KEY` |
| 查看任务与执行证据 | `GET /api/v1/board/tasks/{id}` | `ant3 board show ID`、`ant3 debug board ID` |
| 提交验收 | `POST /api/v1/board/tasks/{id}/review` | `ant3 board review ID --file review.json --key KEY` |
| 按游标读取事件 | `GET /api/v1/events?after=CURSOR` | `ant3 events --after CURSOR` |
| 读取工作坊时间线 | `GET /api/chat/history`、`GET /api/chat/stream` | `ant3 debug events` 查看持久事件 |
| 浏览实例文件 | `GET /api/v1/agent-instances/{id}/workspace` | `ant3 debug workspace ID` |

创建或扩缩容 Agent 池的接纳回执包含 Operation ID。用 `ant3 operations show ID` 或 `GET /api/v1/operations/{id}` 查询进度。Run、任务和 Operation 各自保存执行或接纳状态。工作坊时间线通过 SSE 续读，跨资源的统一订阅仍待设计。[群聊与时间线](chat.zh-CN.md) · [HTTP 路由](../crates/ant3-server/src/api/routes.rs)

MCP stdio 用本地平台 token 访问 daemon，默认开放查询，`--allow-write` 开放已注册的写工具。远程 MCP 工具加载、插件 rollout、细粒度授权与审批是后续设计。[MCP 入口实现](../crates/ant3-server/src/mcp.rs) · [路线图](roadmap.zh-CN.md)

## 11. 本地启动与首次体验

daemon 装配 SQLite、进程内 Worker 池、执行适配器与内置 Preset。独立启动时默认监听 loopback，使用数据目录内的平台 token 和长久状态。模型服务凭证与平台访问凭证承担不同职责。[启动与模型配置](getting-started.zh-CN.md)

内置 Harness 支持三类模型协议。外部智能体通过 ACP v1 stdio 接入，原生客户端的任务时间线可读取两类执行方式的活动及来源。确定性测试验证任务拆分、证据交接和验收契约，真实供应商与设备场景按各自环境继续验收。[ACP 执行器](acp-executors.zh-CN.md) · [当前状态](status.zh-CN.md)

## 12. 源码结构与模块职责

Workspace 包含 13 个 crate。独立运行时 `ant3` 处理模型/工具循环与会话，`ant3-cli` 构建名为 `ant3` 的命令。领域类型与运行时状态约束、平台业务事务、SQLite 机制和应用入口各有落点。[完整依赖表](workspace.zh-CN.md)

| 源码落点 | 职责 |
| --- | --- |
| [ant3-core](../crates/ant3-core/) | 单 Agent 模型/工具循环、策略、会话和检查点 |
| [ant3-domain](../crates/ant3-domain/) · [ant3-platform](../crates/ant3-platform/) | 领域契约、控制面、业务事务、任务板、痕迹与能量 |
| [ant3-storage](../crates/ant3-storage/) | SQLite、schema、事务与会话存储 |
| [ant3-worker](../crates/ant3-worker/) · [ant3-models](../crates/ant3-models/) | 运行调度、恢复、模型协议、内置工具和 ACP |
| [ant3-plugin-protocol](../crates/ant3-plugin-protocol/) · [ant3-plugin-sdk](../crates/ant3-plugin-sdk/) · [ant3-plugins](../crates/ant3-plugins/) | 插件协议、作者 SDK、进程宿主 |
| [ant3-server](../crates/ant3-server/) · [ant3-client](../crates/ant3-client/) · [ant3-cli](../crates/ant3-cli/) · [ant3-link](../crates/ant3-link/) | 本地服务、HTTP 客户端、命令、设备配对与共享网关 |

逐项能力的当前源码、后续落点与验证范围见[能力与源码索引](capabilities.zh-CN.md)。列表由能力 JSON 和源码目录生成。

## 13. 验证策略与质量约束

工程正确性和协作收益分别衡量。确定性模型验证状态、调度与回执契约；真实模型评估任务效果。单/多 Agent 对照使用相同模型、资料、验收器和总预算，报告任务通过率、引用正确率、工具错误率、Token/费用、耗时与返工次数，不预设多 Agent 更优。

| 验证面 | 质量约束 |
| --- | --- |
| 可复现交付 | 干净环境可构建和启动；离线演示无需账号；三类模型有协议 fixture，真实服务检查通过显式配置启用 |
| 版本与入口 | Preset/插件版本不可变；升级不静默修改旧实例；原生 App、CLI 与 MCP 使用同一服务的对象、幂等和错误语义 |
| 调度与生命周期 | 单一有效所有者、原子认领、代际校验、取消传播及重启协调；批量创建和扩缩容不重复生成实例 |
| 外部效果与恢复 | 已知回执保留，未知结果显式对账；在派发、执行、回执与结算边界注入中断，不把回滚平台状态当作撤销外部操作 |
| 权限与资源 | 工作区、消息和凭证不越权；委派不能扩大能力；启用预算治理的后端在并发预留及未知 usage 时保留明确费用边界 |
| 证据与验收 | 贡献有来源和固定版本，失败验收不标为成功；模型中断、评审失败和取消具有可追溯状态 |

验证结论注明配置、执行后端和限制。隔离、跨机器执行及网络分区需要对应故障测试；单机演示与能力条目数量不构成集群容量或项目完成百分比的依据。
