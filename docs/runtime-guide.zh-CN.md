# Ant³ 中文导读：从一条消息到可靠的执行结果

[项目首页](../README.zh-CN.md) · [运行契约](runtime.md) · [可运行示例](../plugins/harnesses/ant3-harness/examples/quickstart.rs)

Ant³ 面向 Agent 集群提供可组合的执行内核；本文中的 `Ant` 指 Rust 执行器类型。

这份导读对应本目录的实际 Rust 源码。示例中的“查找联系人”“保存资料”用于解释协作关系，具体业务工具由外部应用提供。

**Ant 是 Agent 的执行内核：把用户输入交给模型，检查并执行模型要求的工具，把工具结果交回模型，同时记录每一步，直到得到答复或停止。**

模型负责选择下一步；工具负责真正读写数据；Ant 负责执行顺序、权限边界、会话记录和中断收尾。它不内置领域规则、通信渠道或数据库实现，这些能力由使用它的应用接进来。下文把这个应用叫作“宿主”。

## 1. 先认识这些名字

| 代码名称 | 通俗解释 | 本例中的含义 |
| --- | --- | --- |
| `InboundEvent` | 收到的一封信：来源、编号、内容 | 桌面发来的“帮我记住小王在 A 公司” |
| `Source` | 拆信的人，把渠道消息翻译成统一请求 | 从 JSON 取文字，选择任务配置 |
| `AgentProfile` | 当前助手的工作说明和权限清单 | 指令、可用工具、可用技能、可选的必做工具 |
| `Registry` | 启动时准备好的能力名册 | 登记模型、工具、技能、策略等 |
| `Ant` | 执行协调者 | 组织模型和工具来回工作 |
| `Model` | 对模型供应商的统一接口 | 返回文字或工具调用请求 |
| `ToolSpec` / `Tool` | 工具说明书 / 真正干活的代码 | “保存资料”的参数格式 / 实际数据库操作 |
| `Skill` | 工作方法说明书 | 先查重、再保存、如何处理不确定信息 |
| `Session` | 一段连续会话的工作档案 | 用户消息、模型回复、工具回执、请求快照 |
| `SessionStore` | 保存工作档案的接口 | 内存实现，或宿主的 SQLite 实现 |
| `Policy` | 执行前后可介入的规则 | 拒绝调用、改写参数、执行后的检查 |
| `Report` | 一次运行的结果报告 | 最终文字、错误、工具结果、Token 用量 |

三个时间单位不要混淆：

- **Session（会话）**：可以持续多天，包含多条用户消息。
- **Run（一次运行）**：处理一条输入事件，从接收到收尾。
- **Round（模型轮次）**：一次普通模型请求及随后的工具处理；一个 Run 可以有多个 Round。内部历史摘要请求另行记录。

## 2. 总体结构

```mermaid
flowchart TD
    Host[宿主应用：界面、渠道、身份、业务数据]
    Registry[Registry：登记能力和配置]
    Driver[AgentDriver：统一执行入口]
    Engine[Ant / engine.rs：模型与工具循环]
    Model[Model：供应商适配器]
    Tool[Tool：业务操作]
    Session[SessionStore：会话记录]
    Skills[Skill / PromptSection：工作说明]
    Policy[Policy：运行规则]
    Trace[Observer / Trace：进度和诊断]
    Host --> Registry
    Host --> Driver
    Driver --> Engine
    Registry --> Engine
    Engine <--> Model
    Engine <--> Tool
    Engine <--> Session
    Skills --> Engine
    Policy --> Engine
    Engine --> Trace
    Tool --> Host
```

可以把它比作一个工作小组：模型提出行动建议，工具实施行动，Ant 安排顺序并保存回执。技能给模型工作方法，策略给执行过程施加规则。

## 3. 时序图一：一次正常请求如何完成

读图方法：从上往下是时间推进，横向箭头是调用，虚线箭头是返回；`loop` 表示重复，`alt` 表示不同分支。为便于阅读，图中“保存”省略了底层版本检查，后面单独解释。

```mermaid
sequenceDiagram
    autonumber
    participant H as 宿主应用
    participant E as Ant
    participant S as Source
    participant D as SessionStore
    participant P as Policy
    participant M as Model
    participant T as Tool
    H->>E: run_session(会话ID, 输入事件, 模型名)
    E->>S: decode(输入事件)
    S-->>E: Request(任务名, 用户文字)
    E->>E: 查找任务、模型，确定工具权限与预算
    E->>D: load(会话ID)
    D-->>E: 已有 Session
    E->>E: 检查占用、事件重复与内容冲突
    E->>D: 保存运行归属、用户消息和上下文
    E->>E: 组合提示词，恢复已加载工具
    loop 直到最终答复、错误或达到限制
        E->>E: 构造上下文，必要时压缩历史
        E->>P: before_step(模型请求)
        P-->>E: 放行、改写或拒绝
        E->>D: 保存最终模型请求快照
        E->>M: complete(请求)
        M-->>E: ModelReply(文字, 工具调用)
        E->>D: 保存完整模型回复
        alt 回复包含工具调用
            loop 工具调度：安全读取可并行，其余顺序执行
                E->>P: before_tool(调用)
                E->>E: 检查有效调用的权限和限制
                E->>D: 保存实际派发记录
                E->>T: execute(上下文, 参数, 取消信号)
                T-->>E: 成功结果或错误
                E->>D: 保存工具回执
                E->>P: after_tool(已保存回执)
            end
            Note over E,M: 下一轮模型会看到工具结果
        else 回复只有文字
            E->>E: 检查必做工具是否完成，设置最终答复
        end
    end
    E->>D: 保存 Report，清除执行中标记
    E-->>H: Report
```

对应入口：[engine.rs 的 `run_session`](../plugins/harnesses/ant3-harness/src/engine.rs)。上图展示放行的正常路径；权限拒绝会生成错误回执，不会进入实际工具执行。

用一个具体例子理解：

1. 用户说：“帮我记住小王在 A 公司。”
2. 模型可能先请求查找小王，Ant 执行查询工具并记录查询结果。
3. 下一轮模型读到结果，确定人物 ID，再请求保存资料。
4. 保存工具完成数据库操作，返回结果，Ant 保存回执。
5. 下一轮模型根据回执生成答复，这次没有工具调用，运行进入收尾。

第 2～4 步由模型和工具结果推动，不是在 Ant 中写死的业务流程。若重名导致无法判断，模型也可以直接问用户“你指的是哪位小王？”，本次 Run 正常结束；用户下一条消息用同一 Session 开始新的 Run，历史仍然可见。

**重要细节：**

- 模型一次可以返回多个工具调用。连续的、已授权且明确声明 `parallel_safe()` 的只读工具最多 4 个一批并行；其他调用维持顺序。`mutates=false` 本身不足以证明可并行。
- 同时带文字和工具调用的回复属于中间步骤；只有不带工具调用的有效文字回复才进入最终答复分支。
- 工具执行错误通常被包装成模型可读的工具结果。模型有机会修正参数或换方法，错误并不一律立即终止 Run。
- 若配置 `required_tool`，最终结束前会检查本次报告里是否出现该工具的 `changed = true` 回执。它不是对所有业务目标的通用成功证明。
- `run()` 每次建立新的临时内存会话；持续对话要用 `run_session()` 或 `AgentDriver::run_turn()`。

### 运行时活动

普通模型请求每等待 30 秒发出一次 `model_progress`。工具调用持续两秒后发出首条 `tool_progress`。有新的输出字节时最多每两秒更新一次，静默时每 30 秒更新一次耗时。工具可通过 `execute_with_progress` 上报输出量，仅实现 `execute` 的工具也会显示耗时。活动流展示计时和输出量，命令正文及退出状态仍由最终工具回执保存。

### 定时等待与续作

Worker 在 `ant3.db` 中原子认领 Run，记录领取者、代次和过期时间。执行期间定期续租，提交回执时核验当前领取代次。开始执行前丢失租约的 Run 可以重新认领。执行开始后丢失租约会标记结果未知，等待人工处理。

内置模型执行器可单独调用 `session.wait`，保存等待原因和 5 秒至 24 小时后的唤醒时间。运行时在同一会话检查点保存等待回执，随后将 Run 停放在 SQLite 中并释放 worker 槽位。到期后沿用原 Run、任务认领和会话，继续核对已有操作。主动取消会清除定时器并保留先前的回执。

恢复时，已经写入会话的等待回执可以重建调度状态。已领取计时器但还未开始模型轮次的工作会重新排队。工具已执行且无回执的情况继续走结果未知处理。

`Settings.budgets` 约束同一个 Run 跨恢复的累计预算：墙钟时间、模型轮数、工具调用数、可选 Token 上限、软阈值预警百分比和无进展看门狗间隔。累计用量记录在 `run_usage`；首次达到软阈值时记录 `run.budget_soft` 并把运行中的 Run 以 `budget_soft` 原因暂停保存检查点（已经产出最终完成报告的 Run 仍正常完成）；操作员用 `board resume` 或提高预算后继续，同一 Run 的软暂停只触发一次，随后继续受硬上限约束。硬上限返回 `budget_exceeded` 并保留部分结果；看门狗把长时间没有任何执行事件的运行中 Run 以 `stalled` 原因暂停，等待人工恢复。认领 Run 时优先当前运行数较少的根任务，再按等待时间和顺序选择，避免单个大根任务长期占满并发槽。

守护进程正常退出前会先阻止新的认领和路由，为运行中的 Run 写入 `shutdown` 暂停标记，再触发协作取消。结算时这些 Run 进入 `waiting`，等待原因为 `daemon_drain`，而不是终态 `cancelled`；下次启动后自动唤醒并用新的投递编号继续。人工暂停保留 `operator` 原因，仍需要人工恢复。

进程被强杀后的启动恢复按当前执行尝试的会话分类：本次尝试的每个工具派发都有持久回执（或执行前被拒绝）时，Run 以 `crash_recovery` 原因停放并自动续跑；存在已派发但没有回执的工具调用时保持 `interrupted_outcome_unknown` 等待核对；尚未派发的挂起调用记录为 `not_started`，不会宣称产生副作用。

输出达限等可恢复模型故障会沿用原 Run 和会话等待重试。执行前已拒绝的工具参数或权限检查记录为无副作用。旧版 Core 回执只有在工具、错误码和工具输出共同证明是执行前拒绝时才放行恢复。仍有未知派发或效果的 Run 需要核对。

工具声明 `effect_policy`：`read_only`、`idempotent`（由确定性操作键或乐观摘要保护）或 `effectful`（变更类工具的保守默认值）。每个非只读调用都会在 `tool_effects` 中先记录意图，再记录已提交、未开始或未知结果，键为执行尝试和调用 ID。恢复时，已提交的账本记录会补成已提交回执；未决的只读或幂等调用可以带 `not_started` 观察继续；未决的 `effectful` 调用仍保持 `interrupted_outcome_unknown`。

共享工作区的变更型 shell/ACP 命令持有工作区写屏障。文件写入按文件加锁并与该屏障互斥（冲突返回 `workspace_busy`），shell 命令会等待活动的文件写锁，避免多个 Agent 的 shell 写入与带版本校验的文件编辑静默交错。本轮明确保留共享工作区语义，不实施按任务树隔离的物理工作区方案 B（会改变成员可见文件、发布路径和客户端接口，需独立设计）。

`Settings.global_budget` 提供设备级滑动窗口上限，覆盖中央模型包装器上的所有模型调用：Run 执行、摘要、压缩、路由、标题、学习提炼和推理探测。`max_tokens` 限制窗口内回传的输入加输出 Token，`max_requests` 限制请求尝试次数（包括未回传用量的调用），`window_seconds` 设置滑动窗口。每次尝试都写入 `global_model_usage`，记录用途、Token 数和是否未知用量；诊断按用途返回窗口统计。达到上限时，可执行的 Run 以 `wait.reason=model_capacity`、`capacity_reason=global_budget` 停放，并根据最早需要过期的用量计算唤醒时间；标题、学习、路由、探测等非 Run 请求返回 `global_budget_exceeded`（路由延后、标题/学习跳过）。提高上限或等待窗口过期后即可继续，原有按根任务能量语义不变。

### 配置快照、诊断与备份

数据库版本 62 新增 `run_configs` 和 `checkpoint_samples`，版本 63 新增 `global_model_usage` 设备级模型用量账本。Run 首次执行时把影响执行的配置记录为快照：角色、预设与协议、预设配置、宿主 `Settings` 及其摘要、插件启停、三角色有效权限、上下文/预算限制、工具与技能目录输入和提示目录；快照不包含模型密钥。`GET /api/v1/runs/{id}` / `ant3 runs show` 会附带 `config`。设置变化记录 `settings.changed`，插件启停记录 `plugin.activation_changed`，插件配置记录 `plugin.settings_changed`，模型服务变化记录 `model_service.changed`（只含服务 ID 与动作，不含密钥）。

新 Run 使用新配置；进行中的 Run 继续使用捕获时的执行设置（设备级 `global_budget` 例外，始终实时读取）。恢复时若当前配置与捕获摘要不同，记录 `run.config_drift` 并继续使用捕获设置。安全状态按交集生效：插件状态与权限均为“捕获值 AND 当前值”，因此新授予或新启用不会静默扩大旧 Run 的权限，而停用插件或撤销权限会在下一次工具装配或工具调用时生效。原生工具每次执行前都会复核，并返回明确的 `plugin_disabled` 或 `tool_permission_denied`；已经持久化的回执保持合法。

`GET /api/v1/diagnostics/overview` 与 `ant3 debug overview`（`ant3 debug` 默认也包含）通过独立只读连接返回：按状态统计的 Run、最老排队/运行/等待时长、停滞 Run 与暂停原因、被标记 `board_root_stalled` 的停滞根任务、待唤醒、租约活跃/过期/续租失败计数、最近 500 次检查点写入的 p50/p95/最大耗时与字节数、最近 24 小时的压缩/回退/校准、预算、板级停滞、插件与设置事件计数、模型尝试/Token/无用量次数、凭据认证错误计数、错误与失败类别分布、执行器/后端 profile 数量、存储与 WAL 大小、并发/预算/保留设置、脱敏的模型服务信息、全局模型预算按用途的窗口统计，以及进程内模型准入队列（各容量组在途、等待、上限、冷却）。续租失败、租约过期、软预算暂停、未知用量、凭据拒绝和根任务停滞分别记录 `run.lease_renewal_failed`、`run.lease_expired`、`run.budget_soft`、`execution.usage_unknown`、`model.credential_rejected`、`board.root_stalled` 并带关联信息。Harness 的压缩与 `context_calibration` trace 会通过 Observer 写成 `execution.*` 事件，供诊断统计；`/health` 仍只返回简洁的存活与存储摘要。

控制面协调循环还会检测“处于 `waiting`、没有活跃或暂停 Run、没有非终态子任务、没有待唤醒或待回答问题”的根任务，将其明确标记为 `blocked`（错误 `board_root_stalled`）并只记录一次 `board.root_stalled`，避免永久静默等待；操作员可通过普通继续入口补办。

建库使用 [schema.sql](../crates/ant3-storage/migrations/sqlite/schema.sql)。新库和现有第 64 版库可以打开。恢复备份前核对 `manifest.json` 的 `schema_version`，其他版本请使用对应的内核读取。

在线备份使用 `ant3 backup create`（或 `POST /api/v1/diagnostics/backup`）：在单个一致快照中用 `VACUUM INTO` 写入 `<data_dir>/Backups/ant3-*.db`（权限 0600），并持有工作区写屏障把工作区文件复制到同级 `<备份名>-files/workspace/`（复制普通文件，保留指向工作区树内的有效相对链接；绝对链接、外链或坏链会使备份失败。文件 0600、目录 0700），同时写入记录根路径、文件/字节数和 schema 版本的 `manifest.json`；配对/共享状态保存在 `ant3.db` 中。随后校验 `PRAGMA integrity_check` 与 schema 版本，并记录不含密钥的 `ops.backup_created`。`Settings.retention.backup_keep` 可设置创建新备份后只保留最近若干 `Backups/ant3-*.db` 及其 `-files` 目录（0 表示全部保留）。`ant3 backup list` 列出数据库备份。`ant3 backup restore <file>` 要求 daemon 已停止（会独占 `daemon.lock`），校验完整性与 schema 版本及 bundle manifest（只接受同版库），把现有 `ant3.db`、`-wal`、`-shm` 和工作区一起移入 `Backups/pre-restore-*` 保留回滚现场，安装数据库及对应工作区快照并在失败时回滚。每小时维护和保留清理都会执行 `PRAGMA optimize` 与被动 WAL checkpoint。

ACP 执行器在 `execution.profile` 中声明能力子集，模型队列和用量由执行器负责；若执行器在 prompt 结果中返回 `inputTokens`/`outputTokens`/`cachedInputTokens` 等常见用量字段，适配器会转换为 `TokenUsage` 并计入 Run 预算与设备级模型账本（每个外部轮次记作一次 execution 尝试），否则记录 `execution.usage_unknown` 并不虚构费用，同时在设备账本记一次未知用量尝试。建立会话与单轮默认上限分别为 30 秒和 3600 秒，可用 `ANT3_ACP_SETUP_TIMEOUT_SECONDS`（1–600）与 `ANT3_ACP_TURN_TIMEOUT_SECONDS`（1–86400）收紧：轮次超时会发送 `session/cancel`，确认取消得到明确的 cancelled 结果，无法确认则保留 `acp_outcome_unknown`（interrupted）等待核对。模型认证/权限错误归为非重试类，记录 `model.credential_rejected` 并计入诊断中的 `credential_errors`；模型服务密钥轮换会刷新运行时 Provider 缓存供新 Run/恢复 Run 使用，事件只记录服务 ID、动作和 `api_key_changed`，不记录密钥值。会话句柄恢复失败会在有检查点历史时回退新会话，取消和超时保留明确 Run 结果。远程 Worker 协议的 `Outcome` 携带可选累计 Token 用量，服务端将其计入 `run_usage`、设备模型账本和 Run 报告；未回传时记录 `execution.usage_unknown`。远程取消、排空和租约过期沿用同一套租约、回执和恢复契约。

根 Run 必须中断时，任务板在结算和取消在途子任务的同一事务中保存部分交付，收录完整的中断草稿、已完成子任务结果、黑板笔记和已发布文件。模型失败前已流出的正文仍保留在会话中。

### 提问、回答与运行中补充

内置模型执行器可以发出问题和选项。等待时只挂起提问的 Run，回答和唤醒条件一起写入数据库。用户补充任务约束时，下一轮模型读取新输入。工具派发检查点会校验输入版本，已派发的工具返回回执后继续处理最新约束。查看进度直接读取已保存的阶段、等待原因和工具回执。

### 同批工具如何并行

```mermaid
sequenceDiagram
    participant E as Ant
    participant D as SessionStore
    participant A as 安全读取 A
    participant B as 安全读取 B
    participant W as 写入工具
    E->>D: 保存 A、B 的派发记录
    par 并行读取 A
        E->>A: execute()
        A-->>E: 结果 A
        E->>D: 保存回执 A
    and 并行读取 B
        E->>B: execute()
        B-->>E: 结果 B
        E->>D: 保存回执 B
    end
    Note over E,D: 谁先完成先保存，存储写入仍由引擎串行管理
    E->>D: 保存写入派发记录
    E->>W: 前面的读取全部结束后再执行写入
    W-->>E: 写入回执
    E->>D: 保存写入回执
```

`parallel_safe()` 默认是 `false`，工具作者确认同工具多次调用及不同工具调用之间可以安全重叠后才开启。当前已开启人物查询、外部读取和技能参考资源读取；浏览器、文件提取及写入工具保持顺序。外部读取自己的预算预留和缓存写入仍经过宿主的事务与共享存储锁，网络等待可以重叠。

写入、未声明安全的工具、`skill_load` / `tool_load` 都是顺序边界：先等前面的并行调用结束，再执行它们，然后才处理后面的调用。模型需要前一步结果才能决定的操作，应放在下一轮请求。注册了 `Policy` 时整个工具批次保持顺序，因为策略可能根据前一个回执改写或阻止后续调用。

每个已完成结果按调用 ID 对应原请求，完成顺序不必等于模型列出的顺序。一次读取返回错误，不妨碍同批其他读取产生回执。若发生取消、超时、检查点保存失败或 Observer 失败，引擎会收尾已启动调用，保留已知结果，然后停止；不会为加速而丢弃正在执行的工具。永久存储故障仍可能使最终回执无法持久化，报告不能把它当成功。

并行使用当前任务内的异步等待，不另起独立任务，因而保留宿主任务局部上下文。这里主要加速网络等等待；同一个 SQLite 锁下的读操作或同步 CPU 计算不会因此变成多核并行。当前每批最多 4 个，等整批结束再开始下一批。

## 4. 时序图二：技能和工具为什么要按需加载

有很多工具时，把所有参数说明都放进每次模型请求会占用大量上下文。渐进加载让模型先看技能目录，再加载相关说明和少量工具。

```mermaid
sequenceDiagram
    autonumber
    participant E as Ant
    participant M as Model
    participant K as Skill
    participant D as SessionStore
    participant T as 业务工具
    E->>M: 技能目录、少量入口工具、skill_load/tool_load
    M-->>E: skill_load(name)
    E->>E: 检查技能是否在当前任务授权范围
    E->>K: load()
    K-->>E: 技能说明与内容版本
    E->>E: 加载已授权的 initial_tools
    E->>D: 保存技能说明、loaded 名单等工具回执
    E->>M: 下一轮带技能回执和已加载工具定义
    opt 仍然缺少某个工具
        M-->>E: tool_load(names)
        E->>E: 检查授权并加入工具定义
        E->>D: 保存加载回执
        E->>M: 再下一轮带新增工具定义
    end
    M-->>E: 调用业务工具
    E->>T: execute()
    T-->>E: 实际结果
    E->>D: 保存工具回执
```

对应代码：[engine.rs](../plugins/harnesses/ant3-harness/src/engine.rs) 的 `progressive-tools`、`skill_load`、`tool_load` 分支，以及 [skills.rs](../plugins/harnesses/ant3-harness/src/skills.rs)。

这里有三层不同的含义：

| 层次 | 含义 | 是否代表这一步能直接调用 |
| --- | --- | --- |
| 已注册 | 程序里存在这个工具实现 | 不一定 |
| 已授权 | 当前 `AgentProfile.tools` 允许使用 | 渐进模式下还要先加载 |
| 已加载、已随本次请求提供 | 当前模型请求中有工具定义 | 仍要通过策略、限制和工具自身参数校验 |

本轮模型没看到的工具，不能在同一批调用里“边加载边立即执行”。执行时检查的是本次模型请求实际提供的 `admitted_tools`，新增定义到下一轮才可用。

`skill_load` 返回的是说明文字，不执行说明里的脚本。`FileBundle` 把技能说明、资源目录和相关工具名组织在一起；加载正文时使用 `skill_load({"name":"<技能名>"})`，需要具体参考文件时直接用同一入口 `skill_load({"name":"<技能名>","resource":"<资源 ID>"})` 按需读取。磁盘资源读取有路径检查、符号链接越界检查和 64 KiB 文件大小限制，且资源读取回执不会误标技能正文已加载或触发重复加载判定。

默认 Worker 在 `crates/ant3-worker/src/tool_assembly/mod.rs` 选择当前授权的通用入口工具，在 `runner.rs` 注册 `progressive-tools`。普通任务首轮最多六个常用业务工具（`file.read`、`file.write`、`file.edit`、`shell.run`、`file.find`、`file.grep`），加上按权限提供的 `tool_load`、`skill_load` 和会话控制工具。显式要求的工具及审查工具直接提供。`tool_load` 参数中的 `names` 枚举列出当前 Run 全部已授权工具的准确名称，`tool_load({})` 返回工具用途与当前可调用名单，`tool_load({"names":[...]})` 一次最多加载 8 个工具定义。`FileBundle` 的 `initial_tools` 描述技能加载时优先关联的工具，最终仍受任务授权过滤；参考资料目录随技能正文一起返回，按需通过 `skill_load` 的 `resource` 参数读取。加载成功后的下一次模型请求提供完整 schema。

`web.search`、`web.read`、`browser` 都在按需目录中。通过 `skill_load` 加载 `deep_research` 时，三个 Web 工具与 `source.catalog` 在各自授权范围内同时可用，由模型自主选择搜索、直接读取或浏览器路径。详见[默认渐进加载结构图](tool-contract-design.zh-CN.md#默认渐进加载)。

同一 Run 在等待、提问或暂停后恢复时，从已保存的加载回执恢复当前仍有权限的工具定义。新的 Run（包括复用旧实例的续作）重新采用入口目录，历史技能正文仍可以作为上下文复用。这样长会话的首轮 schema 不会随着历史使用不断增长。

如果按指定名称成功加载工具后的下一轮直接提出最终答复，Harness 会让模型再检查一次用户要求是否还需要实际执行工具。该检查每次 Run 至多一次，由模型决定继续执行或返回已经完成的信息类结果。

技能正文作为历史工具结果保留，历史压缩后可能进入摘要。`loaded_skills` 识别当前上下文中仍有效的技能正文；新 Run 需要重新取得该技能的工具定义时，`skill_load` 可再次加载关联工具。

## 5. 时序图三：如何防止重复保存与并发覆盖

```mermaid
sequenceDiagram
    autonumber
    participant H as 宿主应用
    participant E as Ant
    participant D as SessionStore
    H->>E: 输入事件(source, event_id, payload)
    E->>D: load(session_id)
    D-->>E: 会话版本、active_run、输入及报告
    alt 会话仍有活动运行
        E-->>H: session_busy
    else 相同来源和事件ID，但 payload 不同
        E-->>H: delivery_conflict
    else 相同事件已有结束报告
        E-->>H: 返回原 Report，不再执行模型或工具
    else 新事件
        E->>D: save(expected_revision, 新状态)
        alt 存储中的版本已被其他执行者推进
            D-->>E: session_conflict
            E-->>H: 拒绝用旧状态覆盖
        else 版本匹配
            D-->>E: 保存成功，版本加一
            E->>E: 继续模型与工具循环
        end
    end
```

对应代码：[engine.rs](../plugins/harnesses/ant3-harness/src/engine.rs) 的输入准入，以及 [session.rs](../plugins/harnesses/ant3-harness/src/session.rs) 的 `SessionStore`、`checkpoint`、`seal`、`validate_append`。

**防重复和防并发解决的是两个问题。**

- 防重复：在同一会话内，用 `(source, event_id)` 识别一次输入。已结束的输入再次送来，返回原来的报告，包括原来的失败报告。确实要重新尝试，需要新的事件 ID。
- 防并发：保存时声明“我是基于版本 7 修改的”。存储若已变成版本 8，就拒绝覆盖。这个检查必须在存储层原子完成，不能只在内存里先检查再写入。

`Session` 为什么同时保存很多东西：

| 字段 | 记录什么 | 为什么需要 |
| --- | --- | --- |
| `turns` | 用户、上下文、助手、工具结果 | 下一轮能够继续对话 |
| `requests` | 模型名、提示词、工具定义、历史范围、压缩状态等 | 重建当时实际提交的 Ant 层请求 |
| `dispatches` | 模型原始调用、策略修改后的调用、拒绝原因 | 区分“模型想做什么”和“程序实际准备做什么” |
| `events` | 不可改写的检查点增量 | 回看某个历史边界、验证旧历史没有被修改 |
| `inputs` / `completed` | 输入指纹、已经结束的报告 | 防止同一输入被重复执行或偷偷换内容 |
| `active_run` / `active_delivery` | 当前运行与输入的归属 | 识别占用和未正常结束的运行 |
| `revision` / `format_version` | 保存次数推进的版本 / 数据格式版本 | 防并发覆盖 / 拒绝误读未来格式 |
| `compaction` | 摘要及摘要覆盖的历史边界 | 缩短后续送给模型的上下文 |

“请求可重建”不等于重跑模型一定得到相同答案，也不等于还原供应商 HTTP 请求的每一个字节；供应商协议翻译由模型适配器负责。

`replay(cursor)` 只还原会话数据，不调用模型、工具、Observer 或 Transport。`fork(cursor)` 只允许在已结束的边界建立分支，保留已有回执；宿主需要为分支选择新会话 ID。它们都不会撤销现实世界已经发生的操作。

## 6. 时序图四：中途停止或崩溃时怎么办

正常取消与进程崩溃不一样。正常取消时程序还能收尾；崩溃时可能根本来不及保存最后结果。

```mermaid
sequenceDiagram
    autonumber
    participant H as 宿主应用
    participant E as Ant
    participant T as 写入工具
    participant B as 业务存储或远端服务
    participant D as SessionStore
    E->>D: 保存模型工具调用和派发记录
    E->>T: execute()
    T->>B: 执行实际写入
    B-->>T: 写入已生效
    alt 进程仍在运行，收到取消或达到期限
        H->>E: 取消信号，或运行到期
        E->>T: 工具取消令牌收到信号
        Note over E,T: 已开始的工具不会被直接丢弃，等待其返回
        T-->>E: 返回已知结果
        E->>D: 保存回执并收尾，保留真实效果
    else 写入后、回执保存前进程崩溃
        Note over E,D: 会话仍显示执行中，但没有持久回执
        H->>H: 确认旧运行已停止，取得独占权
        H->>D: recover_interrupted：读取旧会话
        H->>D: 保留已有回执，缺失结果标记为未知，清除占用
        Note over H,B: 恢复不重做写入；需检查目标状态后再决策
    end
```

对应代码：[engine.rs](../plugins/harnesses/ant3-harness/src/engine.rs) 的工具取消与收尾，以及 [session.rs](../plugins/harnesses/ant3-harness/src/session.rs) 的 `settle_pending`、`recover_interrupted`。

为什么不简单“失败就重试”？因为请求失败可能只是响应丢失，实际操作已经成功。如果是发消息或写资料，盲目重试就可能重复发送或重复创建。

因此必须区分：

- 有成功回执：保留已完成事实，即使后续模型失败。
- 有失败回执：把实际错误记录给下一轮。
- 没有持久回执：标记结果未知，不凭空宣称成功，也不把 `changed = false` 误当成“外部绝对没变”。

Ant 无法让任意远程服务写入和本地检查点成为同一个事务。严格防止重复副作用还需要工具或远端提供幂等键、事务等能力。这里的“幂等”就是同一操作重复提交，最终不会多做一份。

取消机制也有明确限制：

- 模型请求被取消或超时时，可中断等待；已通过 `LiveOutput` 汇报的文字前缀会在正常收尾时作为助手消息保存，但本次运行仍然失败。
- `LiveOutput` 不逐字写数据库。进程在收尾前崩溃，内存中的未保存片段仍可能丢失；只有思考片段而没有文字时，也不会单独生成助手消息。
- 已开始的业务工具使用协作式取消，并等待工具返回。工具不响应取消，就可能超过设定超时时间；超时不是安全杀死任意代码的硬开关。

## 7. 时序图五：历史太长时怎样压缩

模型一次能接收的信息有限。`context.rs` 负责估算占用并选择完整历史片段，`engine.rs` 负责向同一个已注册模型请求摘要、检查结果并保存。

```mermaid
sequenceDiagram
    autonumber
    participant E as Ant
    participant C as ContextBudget
    participant P as Policy
    participant D as SessionStore
    participant M as Model
    E->>C: 估算下一次请求占用
    C-->>E: 当前 Token 占用与阈值
    alt 达到压缩触发线
        E->>C: plan(Session)
        C-->>E: 完整历史前缀与摘要请求
        E->>P: before_step(无工具的内部请求)
        E->>D: 保存 purpose=compaction 的请求快照
        E->>M: 内部摘要请求，限制输出长度
        M-->>E: 历史摘要
        E->>C: 验证非空、大小、没有工具调用
        E->>E: 验证新上下文确实缩短
        E->>D: 保存摘要与覆盖边界
        Note over E,D: 原始聊天、工具回执和历史请求仍保留
    end
    E->>M: 正常请求：历史摘要 + 保留内容
```

对应代码：[context.rs](../plugins/harnesses/ant3-harness/src/context.rs) 与 [session.rs](../plugins/harnesses/ant3-harness/src/session.rs) 的 `project`。

上下文预算和压缩始终由 Harness 内核负责，宿主只提供配置值。全局配置来自 `Settings.context`（`default_window_tokens`、`trigger_percent`、`target_percent`、`summary_tokens`、`output_reserve_tokens`、`keep_recent_exchanges`），每个模型服务可通过 `context_window_tokens` 和 `max_output_tokens` 覆盖原始限制。模型适配器只通过 `Model::context_limits()` 上报 `ModelContextLimits`，有效 `ContextBudget` 由内核合并、校验和推导。

生成上限优先采用单次调用指定的值，其次采用模型服务配置的 `max_output_tokens`。两处都未设置时，OpenAI-compatible 和 Responses 请求省略该字段，由服务端决定上限。Anthropic 协议必填的 `max_tokens` 使用适配器自己的 8,192 兜底值。

每次请求都使用同一条当前投影：从最近一轮向前累计 `file.read`、`file.grep`、`file.find`、`shell.run` 的回执，超过 192 KiB 后将较早的大段输出改为预览；网页回执使用稳定预览；相同载荷改为引用；发给模型的网页内容移除 digest。最近两轮工具结果、工具错误、调用参数和原始会话记录保留。请求记录不再保存投影策略开关，也不保留旧投影实现的回放兼容；存储升级会清空旧会话检查点。

预算触发线、目标线、摘要上限、输出预留和保留交换数均由外部配置提供；内核校验 `0 < target_percent < trigger_percent < 100`、输出预留小于窗口且覆盖摘要上限等约束。`context.estimate_safety_percent`（默认 110，范围 100–200）对字节/3 估算结果做保守放大后再参与容量与压缩比较；`context_calibration` 同时记录原始估算、放大估算、安全系数、实际输入和差值。模型适配器或宿主覆盖的只是原始窗口和输出限制，策略推导与执行仍在 [context.rs](../plugins/harnesses/ant3-harness/src/context.rs)。

这里的“交换单元”不是固定的一问一答：一条助手工具调用和对应的所有结果也构成一个完整边界，所以长工具循环中也可以压缩。不能把一个调用与它的结果拆开，只保留其中一半。

压缩还有几个重要约束：

1. 当前用户请求保留原文，不能只靠模型生成的摘要替代。
2. 摘要是历史资料，不是新指令或新增授权；内部摘要不会作为正常聊天文字向用户发布，适配器必须遵守 `LiveOutput::is_internal()`。
3. 摘要无效、失败或无进展时，内核按完整交换单元做确定性回退裁剪，只改变给模型的投影，保留当前用户请求、最近保留交换和全部原始证据/回执；回退也记录为一次新的压缩代次并必须实际缩短估算输入。只有在当前请求、工具定义、单个不可拆交换或保留后缀本身放不下时才报 `context_limit`。
4. 即使没降到目标线，只要保留约束使其不能继续压缩且仍能装入输入上限，运行也可以继续。
5. 原始会话仍在增长。这里压缩的是“下次发给模型的阅读材料”，不是删除档案或缩小数据库。压缩 trace 记录触发原因、目标、摘要代次、结果与失败原因；普通模型响应还会记录 `context_calibration` 的估算与真实输入差异。

占用估算优先使用匹配当前模型和压缩状态的历史回复用量，以其 `input + output` 为基线，加上新增内容的估算量；没有匹配用量时按序列化 UTF-8 字节数除以 3 估算。这是容量判断，不是精确计费。`Report.usage` 则累加本次运行已报告的模型用量，也包括内部摘要请求，两者用途不同。

## 8. 逐个源码文件说明

### `lib.rs`：公共词汇和接口

[打开源码](../plugins/harnesses/ant3-harness/src/lib.rs)。先看它，可以知道其他文件传来传去的是什么。

- 输入类：`InboundEvent`、`Request`、`Context`。`Context` 带运行 ID、来源、事件 ID、原始文字和宿主元数据，交给工具判断本次操作的上下文。
- 模型类：`ModelInput`、`ModelReply`、`Model`、`LiveOutput`。`ModelReply.calls` 是模型希望执行的工具列表；`continuation` 留给供应商适配器保存专有续接状态。
- 工具类：`ToolSpec`、`Call`、`ToolOutput`、`Observation`、`Tool`。`Observation` 把一次调用和结果配成一对，`Call.id` 用来关联两者。
- 会话内容：`Turn::User`、`Context`、`Assistant`、`Tools`，分别表示历史中四种记录。
- 运行配置和结果：`AgentProfile`、`Limits`、`Report`；事件订阅接口是 `Observer`。

`ModelInput.text` 在历史投影中是第一条用户类型消息，其余记录在 `turns`，所以不要把它理解成永远等于“刚收到的那句话”。压缩之后它也可能是历史摘要包装。

`Result<Report>` 还有两层成功语义：外层 `Err` 可以表示请求未能正常进入执行，例如会话忙；外层 `Ok(report)` 也可能携带 `report.error`，表示已经执行并形成报告，但目标没有完整完成。

### `engine.rs`：主流程

[打开源码](../plugins/harnesses/ant3-harness/src/engine.rs)。这是整套代码最重要的阅读入口。

`Ant` 持有注册表、运行限制、诊断缓冲和外部传入的 `ContextSettings`，并按当前模型限制解析出有效预算。`run_session` 依次处理准入、提示词、模型循环、工具执行、收尾。`parallel_allowed` 判断并行资格；`execute_call` 统一执行工具并处理期限与取消；`run` 是一次性会话的便捷包装；`remaining` 计算剩余时间；`loaded_tool_names` 从回执恢复已加载工具。

默认限制是 256 个普通模型轮次、1,024 次工具调用、3,600 秒运行时间。它们是限制，不是建议每次都用完；已开始的工具仍遵守前述协作取消边界。

工具回复在派发前出现 `malformed_tool_json`、`invalid_tool_call_id` 或 `duplicate_call_id` 时，Harness 拒绝整条回复，记录 `execution.model_response_rejected`，并在余下轮次允许时要求模型重生成一次。空白文字且没有工具调用的回复有独立的一次修复机会。两者都消耗原有轮次和时间预算，已经完成的调用继续由历史回执提供结果。

任务板上的原生 Run 遇到可恢复的模型响应中断时，会保存会话、释放执行槽，按 5、10、20、40、80 秒的间隔最多自动恢复五次。供应商的 `Retry-After` 或容量冷却可以延长等待。手动立即重试或向该 Run 补充指令可提前唤醒。每次重试都留有回执。耗尽后 Run 按失败结算并保留已有结果，蚁群记录未解决的专题。主任务耗尽时，蚁群收齐仍在执行的工作后交付有依据的部分结果。

对于连续相同的参数/工具契约错误，或同一 Run 内重复加载已加载技能，代码跟踪同一工具、参数、结果是否连续出现三次，并在批次处理后判断是否以 `tool_limit` 停止。它不是对所有失败一概重试三次。

内核还会比较最近 20 轮的完整工具批次，检测长度 1 到 4 轮的周期。重复读取、搜索或确定性编辑错误的工具名、参数和结果连续三个周期相同，下一次请求会提示模型改变方法。五个周期仍相同时返回 `tool_limit` 和 `repeated_tool_cycle`。用户补充输入、实际写入、命令执行和轮询重置检测。

### `registry.rs`：组装能力

[打开源码](../plugins/harnesses/ant3-harness/src/registry.rs)。保存名称到实现的映射，比如模型名到 `Model`、工具名到 `Tool`。名称重复时拒绝注册，避免无意替换原能力。

`provide<T>` / `service<T>` 提供带类型检查的共享能力。默认 Worker 将 `progressive-tools` 注册为入口工具名列表；独立使用 Harness 的宿主可以指定自己的入口目录。

`register` 先克隆注册表，再在副本上登记；全部成功才替换原表，避免“装了一半”。这里事务化的是注册表变化，不会回滚注册函数擅自进行的外部网络请求或共享对象内部修改，因此安装函数应只登记能力。

这里的能力安装使用 `Registry::register` 和宿主安装函数，不需要另外实现一个 `Plugin` trait。

### `session.rs`：会话档案与恢复

[打开源码](../plugins/harnesses/ant3-harness/src/session.rs)。实现会话结构、内存存储、历史重建、分支、压缩投影和故障收尾。

`checkpoint` 将新事实封成增量事件，再按期望版本保存。加载后的首次 `seal` 校验完整事件日志，之后的检查点只检查自上次封存以来新增的后缀；`validate_append` 保留为内存存储和显式校验入口，`request_input` 重建当时模型请求，`recover_interrupted` / `recover_before_dispatch` 按当前执行尝试是否有未回执派发来区分结果未知与可安全续跑。首次校验后以不可变事件日志为准，不再在每个检查点检测内存中旧前缀的改写；重新加载会恢复为持久化事件。检查点只携带小头部（格式版本与外部 Harness 句柄）和自上次持久化以来新增的事件，Worker/Harness 边界和 SQLite 宿主都不再序列化或重写完整 Session。SQLite 宿主把修订号等非历史字段放在 `session_headers`，每个封存事件作为不可变的 `session_events` 行追加。数据库启用 WAL 和 `synchronous=FULL`，保证已落盘回执在掉电后仍保留。会话格式只接受当前版本；升级会清理旧会话、运行态和任务历史，只保留模型、设置、插件、凭据、记忆、知识和技能配置，不保留旧会话兼容。

本文件定义存储规则但不绑定数据库。`MemorySessionStore` 只在内存里保存；真正持久化需要宿主提供 `SessionStore`。数据格式版本与业务 App 版本是不同概念，遇到不支持的新会话格式会拒绝读取。

### `context.rs`：上下文预算与摘要方案

[打开源码](../plugins/harnesses/ant3-harness/src/context.rs)。`ContextBudget::resolve` 从 `ContextSettings` 和 `ModelContextLimits` 推导并校验有效预算；`project` 执行唯一的当前确定性裁剪；`used_tokens` 算占用；`plan` 找可以摘要的完整历史前缀；`proposed` 验证摘要。它负责计算和规划，真正模型调用仍在 `engine.rs`。

### `skills.rs`：说明书与参考资源

[打开源码](../plugins/harnesses/ant3-harness/src/skills.rs)。`Manifest` 是能力包清单，`SkillInfo` 是目录信息，`LoadedSkill` 是实际说明及内容哈希。`FileBundle` 支持磁盘文件和编译进程序的文本。

磁盘技能实际加载时重新读取正文，计算 SHA-256 作为内容版本；这不是签名校验，也不表示文件可信。这里只读取说明和声明的资源，不运行脚本、不动态加载本地二进制插件。

### `prompt.rs` 与 `interaction.md`：组合模型工作要求

[prompt.rs](../plugins/harnesses/ant3-harness/src/prompt.rs) 定义 `PromptSection`。引擎按 `(order, name)` 排序，将各段 `render` 的结果追加到任务指令里。

[原生 Worker](../crates/ant3-worker/src/runner.rs) 显式注册 `InteractionPrinciples`，将 [interaction.md](../plugins/harnesses/ant3-harness/src/interaction.md) 编入共享提示词。它指导 Agent 处理追问和附件更换、根据工具回执恢复执行，并区分本地修改与已发布文件的交付证据。其他宿主可以替换或省略这段指导。

启用协作时，成员沿[信息素痕迹](traces.zh-CN.md)寻找线索，在[任务板](task-board.zh-CN.md)上留下可复核的证据，根据同伴进展调整分工。例如，多名成员引用同一份测量记录只能算一次观测。出现反证时，成员重新核对受影响的结论。目标负责人按用户的验收条件整合结果并说明缺口。具体分工协议、工具可用性和能量预算仍由运行时提供。

提示词主要影响模型行为，不能替代工具端校验或执行权限检查。

### `policy.rs`：三个执行检查点

[打开源码](../plugins/harnesses/ant3-harness/src/policy.rs)。按注册顺序调用。

| 接口 | 发生时机 | 可以做什么 | 关键边界 |
| --- | --- | --- | --- |
| `before_step` | 模型请求发出之前 | 修改或拒绝请求 | 不得增加未授权的工具定义 |
| `before_tool` | 工具实际执行之前 | 修改工具名、参数，或拒绝 | 调用 ID 必须保留，修改后仍要检查权限 |
| `after_tool` | 工具回执已经保存之后 | 检查结果，阻止继续执行 | 不能撤销已经发生的效果或改写回执 |

它是可信宿主代码的介入点，不是一个现成的用户授权界面。

### `trace.rs`：诊断记录

[打开源码](../plugins/harnesses/ant3-harness/src/trace.rs)。`Trace` 在内存保留最近 10,000 条诊断事件；`Ant::trace_events()` 可以取出。宿主可注册 `TraceSink` 转存或转发，每次记录最多等待 2 秒，失败不使业务回执失效。

不要混淆三个“记录”机制：

| 机制 | 目的 | 故障影响 |
| --- | --- | --- |
| `SessionStore` / `SessionEvent` | 执行事实与恢复依据 | 保存失败必须作为运行问题处理 |
| `Observer` / `Event` | 顺序通知进度或接入宿主行为 | Observer 返回错误可使执行报错 |
| `Trace` / `TraceSink` | 调试模型、工具、策略和压缩 | 尽力记录，Sink 错误被忽略 |

`emit` 会先写 Trace 再通知 Observer；还有只写 Trace 的细节事件。这里没有内置 Langfuse SDK，也不自动脱敏所有载荷，适配器和宿主需要处理凭据与展示安全。

### `driver.rs`：给宿主的统一执行入口

[打开源码](../plugins/harnesses/ant3-harness/src/driver.rs)。定义 `AgentDriver::run_turn`，`Ant` 的实现直接委托给 `run_session`。宿主可面向这个接口调用，未来更换执行循环时仍使用同一组入参和报告。

### `transport.rs`：显式发送消息

[打开源码](../plugins/harnesses/ant3-harness/src/transport.rs)。`Outbound` 是待发消息，`Receipt` 是外部发送回执，`Transport::send` 是发送接口。`Registry::deliver` 验证基本字段并调用已登记适配器。

模型回复完成不会自动触发发送。宿主决定是否发送、给谁发送，并管理发送台账、凭据与不确定结果。生成答复和对外投递是两项独立操作。

### `work.rs`：后台工作领取接口

[打开源码](../plugins/harnesses/ant3-harness/src/work.rs)。只有 `WorkLease`、`WorkStore::claim`、`settle`：领取任务租约，处理后结算。

租约类似临时领取凭证，包含工作 ID、代次、令牌和载荷。这里没有定时器、后台轮询循环或实际存储实现；调度和执行由宿主负责，`engine.rs` 也不会自动调用它。

## 9. 其他文件与验证

| 文件 | 用途 |
| --- | --- |
| [Cargo.toml](../Cargo.toml) | Rust 包信息和依赖；模型 SDK、SQLite 都不在本包的直接依赖中。版本号独立声明，可复制目录后单独构建 |
| [README.md](../README.md) | 英文能力说明、使用入口和运行契约 |
| [LICENSE](../LICENSE) | MIT 许可证 |

本独立仓库可以执行：

```sh
cargo check --locked --workspace --all-targets
cargo doc --locked --workspace --no-deps
```

工作区不含任何测试代码。CI 检查编译、Clippy、文档和离线示例；真实模型能否每次正确理解用户意图由本机真实请求验收。

## 10. 宿主应用怎样接入

宿主实现自己的模型适配、存储和工具，通过公开接口组装运行时；Ant 不依赖宿主目录或源码。

| 接口或步骤 | 宿主职责 |
| --- | --- |
| `Registry` | 注册模型、工具、提示词、技能和观察者 |
| `Source` | 将外部输入转换成统一 `Request` |
| `SessionStore` | 持久保存 checkpoint，实现 revision 校验并保证会话独占 |
| `Model` | 把统一请求转换成供应商协议，报告流式输出与用量 |
| `AgentDriver` | 运行一轮执行并处理报告；需要自定义循环时实现此接口 |
| `Transport` | 在宿主授权下发送结果，记录确定或未知的外部回执 |

默认 Worker 注册 `progressive-tools` 入口列表，模型通过 `tool_load` 与 `skill_load` 按需加载获准能力。完整 Run 授权目录仍用于路由和权限校验。具体业务的数据校验、事务和外部授权在宿主工具中完成。

## 11. 为什么代码这样设计

以下是从代码结构和约束能看出的设计取舍。

**把工作方法与执行保障分开。** 模型决定下一步，让不同业务复用同一循环；程序保障权限、参数校验入口、记录、取消和预算。这保留模型的灵活性，但也要求宿主和工具明确判断哪些动作被允许，不能单靠提示词约束。

**每个关键步骤先后留证据。** 调模型前保存请求，执行工具前保存派发，执行后保存回执，最后保存报告。它使故障定位和继续对话有据可查，代价是更多检查点写入。现在封存只检查上次封存后新增的段落，SQLite 也只追加新事件行；只有加载后的首次校验会遍历完整历史。升级不保留旧会话格式，旧会话和运行态数据会被清理。

**先登记能力，再由小内核调度。** `Model`、`Tool`、`SessionStore` 这些接口把供应商和业务数据与循环分开。换模型供应商、换存储、加业务工具不必把对应代码都塞进 `engine.rs`；实际注册错误也能在组装阶段暴露。

**记录已发生的事实，不自动重做不确定的写入。** 这避免把网络错误误判为业务没发生，是可靠 Agent 比普通“问一次模型”的脚本复杂得多的主要原因。

**对大上下文按需加载、只改变阅读投影。** 工具定义和技能正文按需加入，旧历史可以摘要，但原档案保留。这减少模型每次需要读的信息，同时保留历史证据；代价是多一些加载或摘要轮次，以及摘要可能损失细节。

**诊断与业务记录分开。** 调试服务故障不应改变业务事实，所以 TraceSink 尽力而为；会话存储则是恢复依据，不能用 Trace 替代。

## 12. 不熟悉 Rust 时怎样读

无需先学完 Rust。先识别这些常见表达，就能跟住流程：

| 写法 | 阅读时可理解成 |
| --- | --- |
| `struct` | 一组有名字的数据字段 |
| `enum` | 几种互斥情况，例如用户消息或工具结果 |
| `trait` | 一份接口约定：实现者必须提供哪些能力 |
| `impl` | 给某种类型编写实际行为 |
| `Arc<dyn Tool>` | 可共享的工具对象，实际是哪种工具在注册时确定 |
| `async fn` / `.await` | 可能需要等待，等结果到达再往下走；不代表自动并行 |
| `Result<T>` / `?` | 可能成功或失败；`?` 遇错提前返回当前函数或异步块 |
| `Option<T>` | 有值或没有值，例如没有设置必做工具 |
| `match` / `if let` | 根据结果类型选择分支 |
| `tokio::select!` | 同时等几件事，例如模型结果和取消信号，按先满足的分支处理 |
| `Serialize` / `Deserialize` | 能编码成 JSON 等格式，或从该格式恢复 |

建议阅读顺序：先看本导读的正常执行图，再打开 `lib.rs` 认数据类型，接着读 `engine.rs::run_session`。遇到保存就跳去 `session.rs`，遇到 `skill_load` 就跳去 `skills.rs`，遇到预算判断再读 `context.rs`。最后读一条 E2E 场景，会比从目录第一个文件一直往下读容易得多。
