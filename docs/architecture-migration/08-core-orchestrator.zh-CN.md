# 阶段 8 · ant3-core 编排插件

状态：**代码迁移完成，单设备编排闭环验收通过**

在目标目录 `plugins/orchestrators/ant3-core/` 建立官方蚁群编排插件。Core 拥有协作协议、协作工具、群体决策算法与 Workshop 编排策略。宿主提供设备事实、运行授权、业务执行和持久化服务。原生单 Agent 执行继续归 `ant3-harness`，外部 Harness 通过 ACP 执行后端接入。

## 当前目录

```text
plugins/orchestrators/ant3-core/
├── Cargo.toml
└── src/
    ├── lib.rs                  CorePlugin，插件清单及 Orchestrator 实现
    ├── algorithms/
    │   ├── division.rs         响应阈值、分工、拥挤规避、群体比例、自选与冷却
    │   ├── traces.rs           信息素衰减、强化、惩罚和排序
    │   ├── notes.rs            共享黑板证据冲突裁决
    │   └── energy.rs           能量消耗计算
    ├── protocol/
    │   ├── board.rs            SwarmAction、CoverageStatus、Area、工具需求
    │   ├── board.txt           任务板协作指令
    │   └── execution.rs        执行阶段、任务上下文与回执投影
    ├── scheduling/
    │   ├── routing.rs          Preset 选型计划、模型判定与执行申请
    │   ├── decision.rs         System One 候选和概率验证
    │   ├── board.rs            发布、认领、拆分、人工审查、取消与路由规则
    │   ├── settlement.rs       Run 回执、失败重派、父任务与评审状态决策
    │   ├── selfselect.rs       自选认领请求及响应采样
    │   └── audit.rs            独立审查选型
    ├── tools/
    │   ├── mod.rs              CoreHost、Command、能力注册
    │   ├── access.rs           按 Run 角色和协作阶段筛选能力
    │   ├── board.rs            任务板工具
    │   ├── notes.rs            共享黑板工具
    │   ├── audit.rs            审查读取与结论提交
    │   └── messaging.rs        同伴交接与消息
    └── workshop/
        ├── coverage.rs         覆盖度验证与压缩投影
        ├── demand.rs           招募信号和需求判断
        ├── dispatch.rs         设备选型、提案与投票规则
        ├── projection.rs       参与者及任务公共视图聚合
        ├── swarm.rs            协作招募、收敛与等待/唤醒规则
        ├── mirrors.rs          镜像增量编码、还原及合并
        ├── deliveries.rs       交付目录排序和游标分页
        ├── transfers.rs        分块保存、恢复、完整性验证
        ├── checkpoints.rs      接力证据、续作任务、运行身份投影
        └── records.rs          复制记录排序、冲突处理及变更计划
```

Core 的 workspace 依赖仅为 `ant3-plugin-api` 。依赖检查禁止 Core 触及 Storage、Platform、Worker、Server 及具体 Harness/Model 插件，同时禁止 Storage 反向依赖 Core。

Platform 的路由入口现在通过 `ant3-plugin-api::orchestrator::Orchestrator` 获取普通工具目录、Preset catalog 过滤和默认路由判断。Core 提供这些方法的实现，Platform 路由器不再直接调用 Core 的 routing/board 具体函数。Platform 其余 Core 依赖仍包含角色、能量、痕迹、任务板状态和协作算法，后续按相同契约继续收窄。

任务容量、消息、审查、能量、会话和分页限制已提升到 `ant3-plugin-api::orchestrator::limits`。Core 保留同名重导出，Platform 不再从 Core 实现读取这组稳定参数。

角色身份、角色权限、ReviewLevel 和协作偏好也已提升到 `ant3-plugin-api::orchestrator::{roles,collaboration}`。Core 保留重导出，配置和控制面直接使用公共契约对象。

能量预算、痕迹数据和蒸发/强化/排序算法已提升到 `ant3-plugin-api::orchestrator::{energy,traces,algorithms}`。Core 继续重导出，Platform 不再从 Core 实现读取这些共享纯规则。

任务板发布、拆分、审查、任务引用、SwarmAction、笔记和消息输入对象已提升到 `ant3-plugin-api::orchestrator::{board,protocol::board,notes,messaging}`。Core 继续重导出，Platform 处理业务事务时使用公共数据契约。

自选认领和分工阈值算法已提升到 `ant3-plugin-api::orchestrator::algorithms::division`。Core 继续重导出，Platform 的 self-select 和重工冷却逻辑不再直接引用 Core 的 division 实现。

## 第一批运行路径

```mermaid
flowchart TB
    subgraph host["Ant³ Host"]
        W["Worker · 本机 Run"]
        S["Server · Workshop / 远程 Run"]
        H["Plugin Host · 注册 / 启动 / 授权"]
        P["Platform · BoardHost / Store"]
        D["Storage · ant3.db"]
        W --> H
        S --> H
        P --> D
    end
    subgraph api["Plugin API"]
        O["Orchestrator::select_device"]
        T["Capability · 工具调用 / completion"]
    end
    subgraph core["plugins/orchestrators/ant3-core"]
        C["CorePlugin"]
        DP["Workshop dispatch"]
        CT["14 个协作工具"]
        R["协议 / 算法 / 公共视图"]
        CH["CoreHost::execute(Command)"]
        C --> DP
        C --> CT
        CT --> CH
        DP --- R
        CT --- R
    end
    H --> O --> C
    H --> T --> C
    CH -.宿主注入.-> P
    S -.设备能力快照.-> O
    P -.事务内规则调用.-> R
    W -.上下文投影.-> R
    N["Native Harness"] --> T
```

- `ant3-plugin-api/src/orchestrator.rs` 增加类型化 Orchestrator 契约，当前实际入口为设备选择。Server 收集在线设备能力快照，使用 Plugin Host 激活 Core，再由 Core 进行匹配与排序。
- Core 工具统一以 `ant3-core` 插件身份注册。Worker 用 RunTools 和宿主权限共同筛选工具。Server 的远程 Workshop 操作使用已有执行租约，授权限定为原有七项能力。
- `ant3-platform/src/core_host.rs` 提供绑定 Run 的 CoreHost 实现，将 Command 映射至既有 Store 操作。审查完成信号经 Plugin API Capability 的 completion 传递给 Harness。
- Workshop 投票收集、网络通信及持久归属由 Server 负责，提案验证、候选排序、投票多数规则和公共投影由 Core 处理。
- 任务板分工、痕迹、黑板、能量、覆盖度与招募的纯规则由 Core 提供。Platform 在原有业务事务中调用这些规则。Core 中无 SQLite 连接、SQL 或 DDL。

## 协作工具清单

| 能力 | 具体工具 |
| --- | --- |
| 任务板 | `platform.board.read`、`claim`、`split`、`result`、`progress`、`traces`、`trace`、`delivery`、`swarm` |
| 黑板 | `platform.board.note`、`platform.board.notes` |
| 审查 | `platform.board.audit.evidence`、`platform.board.audit.report` |
| 消息 | `platform.messaging.send` |

第一行的简写均使用 `platform.board.` 前缀。原 Platform 中的任务板及消息工具定义和 Worker 的任务板提示文件已移除。

## 第二批 · 编排契约及宿主业务收口

```mermaid
flowchart TB
    subgraph host["Host"]
        R["Platform Router · 任务快照 / 能力目录 / 路由租约"]
        P["Platform · BoardHost / 原子业务事务"]
        W["Worker · 执行及 Run 回执"]
        S["Server · 认证、连接、HTTP、网络传输"]
        PH["Plugin Host"]
        DB["Storage · typed repositories / ant3.db"]
        R --> PH
        W --> P
        P --> PH
        S --> PH
        P --> DB
        S --> DB
    end
    subgraph contract["Plugin API"]
        O["Orchestrator"]
        EP["RoutePlan / ExecutionRequest"]
        RP["RunDisposition"]
        O --- EP & RP
    end
    subgraph plugin["ant3-core"]
        C["CorePlugin"]
        SCH["Preset 路由 / Board / 审查 / 自选 / 结算"]
        WK["Workshop 设备选型 / 镜像 / 交付 / 接力 / 同步 / 招募"]
        CH["CoreHost / TransferHost"]
        C --> SCH & WK
        WK --> CH
    end
    PH --> O --> C
    EP -.执行申请.-> P
    RP -.终态决策.-> P
    CH -.宿主注入.-> P & S
```

- Router 通过激活 Core 的 Orchestrator 取得 RoutePlan，Core 决定默认角色、单蚁任务、外部 Agent 或模型分类路径；分类输入和响应验证归 Core。宿主运行 ModelBackend，收到 ExecutionRequest 后校验与提交实际 Run，维持路由租约和事务。
- Core 的 RunDisposition 处理明确失败、取消、结果未知、模型故障及会话故障；Core 决定认领后重派、未认领邀请处置、任务完成类型、父任务等待/继续/阻断。Platform 继续把决策变成有序事务操作和事件，保持持久化原子性。
- Core 包含发布预处理、认领授权前提、拆分约束、分支能量估算、人工审查、自动审查角色选择、自选认领采样与协作招募/收敛策略。宿主提供实时能力和配额事实以及具备租约校验的执行服务。
- Workshop 分块恢复与整件摘要验证移入 Core，通过 TransferHost 注入缓存读写、网络获取、丢弃和副本完成操作。Server 保留 HTTP 响应、认证和网络错误转换。
- 镜像增量编码/还原、成员池和任务归并、交付目录分页、接力证据与续作、同步记录冲突排序及变更类型迁入 Core。Server 提供远端快照、网络通信和实际数据更新。

## Storage 修复与收口

阶段 5 和阶段 8 第一批在全新数据库复现的 Board 发布故障来自历史升级与初始 schema 的差异。`upgrade-33.sql` 创建的 `energy_entries`、`trace_entries` 视图在全新库中缺失，任务投影执行复用统计时即返回 SQLite 错误 1，能量结算也依赖同一账本视图。

- 新增 `crates/ant3-storage/migrations/sqlite/post_schema.sql`，在 Storage::Database 的原子升级事务中加载，无论数据库来自全新初始化或历史版本。补齐两个账本视图、账本及审查索引，以及初始 schema 遗漏的 12 个既有升级索引。
- 新任务尚无 routing_order，首次派发读取 routing_retry_at 时不能附加已排序条件。routing Repository 改为直接对可派发任务读取可空重试时间，避免将未开始路由的任务误判为缺失行（storage_row_missing）。
- 账本读取与写入由 energy、traces Repository 管理；经验读写移入 experience Repository；任务插入、根策略、认领、幂等回执、审查写入、自选认领及部分终态持久化操作集中于 board_transitions Repository。
- 所有本批新增 SQL 和 DDL 均位于 Storage；Core 无 SQLite 代码及持久化依赖。Platform 既有事务内的部分查询仍属阶段 3 暂停项，继续通过类型化 Repository 替换，禁止将其搬入 Core。

## 当前迁移范围与后续事项

| 工作 | 当前状态 |
| --- | --- |
| 协作协议、14 项工具及纯决策算法 | 第一批已迁入 |
| Workshop 设备选择、提案校验、投票和公共投影 | 第一批已迁入 |
| 类型化 Orchestrator 选型、执行申请与 Run 回执 | 第二批已接入真实 Router 与 Board 结算 |
| Board 发布、认领、拆分、招募、审查、取消与父子状态规则 | 核心规则移入 Core，Platform 执行原子宿主事务 |
| Preset 路由、System One 选型、自选认领策略 | 第二批已迁入；实时队列消费由 Worker 执行 |
| Workshop 镜像、交付、分块、同步、检查点和交接 | 核心策略移入 Core，Server 保留传输、认证与宿主适配 |
| Platform 遗留持久化访问 | 阶段 3 的遗留工作；本批涉及的数据库变更已归 Storage |
| 宿主级插件目录、生命周期与 Core 停用/恢复 | 阶段 9 |
| 原生单设备编排、自动设备选型、拆分整合、独立审查、自选认领 | 本轮真实 daemon 验收通过 |
| 多设备 Workshop 传输与同步、ACP 独立运行验收 | 代码已编译，跨设备真实运行和阶段 5 的 ACP 遗留验收单列 |

## 验收结果 · 第一批

- 原生 Cargo workspace check、严格 Clippy、CLI 无默认特性 check、CLI build 均通过。依赖边界检查通过；Core 源码无 SQLite 或 SQL，其他 crate 没有新增数据库访问语句。
- 离线 quickstart 输出 `Ant³: 4 characters.` 和 `Duplicate delivery reused the settled run: true`。
- 使用独立临时数据目录 `/var/folders/9c/b7hfm_8n4111hq65659s64yc0000gn/T/ant3-stage8-core.7klgf1_j`、端口 52456 启动真实 daemon，关闭记忆学习，加载既有 Codex Responses Provider（gpt-6.3-astra）。`GET /health` 返回 HTTP 200 和 `status=ok`；快照包含三类内置 Preset。
- 创建 worker-ant Fleet 返回 HTTP 202，实例进入 ready。direct Run `ce653c4acc924fa9bec5c3e9a23a289a` 返回 HTTP 202，随后查询为 completed，模型实际输出 `42`，usage input=5197、output=17。事件链包含入队、领取、执行、模型请求和完成结算。
- 全新数据库发布 Board 任务仍返回 HTTP 500、`storage_sqlite_1`，复现阶段 5 已记录的阻塞。Core 协作工具、审查完成信号及跨设备 Workshop 的运行闭环尚待独立验收；本批依赖检查和编译通过。
- 已停止临时 daemon、确认端口关闭并清理独立数据目录。App 接入安排在阶段 15。

## 验收结果 · 第二批

- 原生 workspace check、严格 Clippy、CLI 无默认特性 check、CLI build、离线 quickstart、依赖边界及能力索引检查均通过。SQLite 初始结构与全部历史升级 SQL 的索引/视图清单比对结果无遗漏，foreign_key_check 无异常。Core 源码及本批其他非 Storage 文件新增行没有 SQL。
- 独立数据目录 `/var/folders/9c/b7hfm_8n4111hq65659s64yc0000gn/T/ant3-stage8b.0fh6f9jm`，本机 HTTP 端口 53575，Workshop 端口 53577。配置一个设备、零远端成员，使用现有 Codex Responses Provider（gpt-6.3-astra），关闭记忆学习。`/health` 返回 HTTP 200。
- `POST /api/v1/board/tasks` 使用 `execution_device=auto` 与 macOS 设备要求，经过 Core 的设备选择及单成员多数派发，返回 HTTP 201、任务 `1fa9c49cf6d54e9dad2b129f88bf96b2`；重复相同幂等键返回同一任务。首次派发一度复现 storage_row_missing，修正 routing Repository 后重启隔离 daemon，原待派发任务恢复，Core 默认选型为 worker-ant。
- Run `04bbacb4a25b41fe91488cf5393bf286` 经真实模型调用 Core 的 `platform.board.progress`，持久进度为“已计算 9 + 8 = 17”，返回 `17`。Run 和 Board 均 completed，能量 spent=19133、refunded=500，事件包含 task_claimed、tool_completed、run.settled、task_settled 与账本记录。此前全新库发布和结算阻塞均已修复。
- 拆分任务 `c1fc151f9fe34849ac350c1a00610e99` 实际调用 platform.board.split，生成两个子任务 `9bbd2be25a944c92b54f77d52aa8299f` 与 `dac6552a8bba4dc68c0d59cc9232a4d3`。父任务进入 waiting，两子任务通过真实模型分类选择 queen-ant，独立完成 42 和 20。Core 父任务决策使父任务恢复 pending，重新模型选型 worker-ant 并执行整合，最终完整输出为两行 42 和 20。事件包含 board.task_split、board.children_activated、board.continuation_ready、各任务独立路由及结算。
- 上述拆分任务触发独立审查 `4ab00d1391154ef2bbfd94c3e5a621c4`，审查 Run `96f5af301ab84aecbc01ed6827cf31c7`，verdict=passed。冻结证据及实际工具回执确认两个贡献有独立 Run，整合 Run 读取两项完整结果，审查结论与最终答案匹配。
- 在同一隔离数据库将 self_select.enabled 设为 true、pool_max=2 后发布任务 `ddc1a1c8b2094408b78da30db4b40226`；Run `388610897bff4754a3e0436aa684fefb` 由 worker-ant 自选认领，route_state=self-selected，最终输出 13，任务 completed。池维持两个可用实例。
- 隔离 daemon 已停止，确认本机 HTTP 和 Workshop 两个监听均关闭，临时数据目录已移除。未进行真实多设备连接、分块传输或 ACP 权限交互验收。阶段 9 负责宿主级 Core 启停和直接模式独立性；阶段 15 负责 App 更新。
