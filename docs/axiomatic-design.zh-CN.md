# Ant³ 功能需求与 MIT 公理设计审查

本文保留 2026-12-23 收拢前的设计矩阵。此后 Link 与 SSH 已迁入 `ant3-server/src/link/`，Server Gateway 与传输装配归入同一 crate，Platform 已移除 SSH 依赖。当前目录和依赖以[工作区边界](workspace.zh-CN.md)为准。

状态：**发布前审查，尚未批准 CLI 发布**  
审查基线：`main`，`e93a14e8` 及其工作区状态。  
审查方法：从当前 Server、Platform、Worker、Storage、Plugin API、Harness、工具插件、Link、Core、Telemetry 和 Distributed 的源码与 Cargo 直接依赖提取功能需求（FR）与设计参数（DP），再构造设计矩阵。

本文使用 MIT 公理设计的两个基本判断。

- **独立公理**：功能需求应尽可能独立。设计矩阵可以是对角矩阵，或经过明确排序后成为三角矩阵。
- **信息公理**：在满足独立性的候选设计中，优先选择成功概率高、状态和行为不确定性低的设计。

当前仓库没有足够的同条件运行数据来计算信息量，因此本文只对独立公理做源码级审查，并把信息公理所缺的数据列为发布前缺口。

## 1. 审查范围和事实口径

依赖事实来自以下来源。

- workspace `Cargo.toml`、`Cargo.lock` 和 `cargo metadata --locked --no-deps`
- `.github/scripts/check-boundaries.py` 的正常 workspace 依赖登记
- 各宿主和插件的公开模块、Host trait、Repository 和运行入口
- `docs/architecture-migration/` 中保留的迁移验收记录

当前 Git 状态已确认 `main` 与 `origin/main` 指向同一提交。现有 `architecture/serial-migration` 分支的提交已包含在 `main` 历史中，没有发现尚未合入 `main` 的普通开发分支提交。T3 checkpoint refs 不属于待合并产品分支，不纳入代码合并清单。

## 2. 功能需求 FR

这些 FR 描述用户和系统必须获得的行为，不把 crate 名称直接写进需求。

| 编号 | 功能需求 | 验收结果 |
| --- | --- | --- |
| FR-01 | 接受来自 App、HTTP、CLI 和 MCP 的请求，并返回稳定的状态、结果和错误 | 入口能完成鉴权、幂等、响应和事件投影 |
| FR-02 | 识别调用者、设备和 Run，并施加配对、权限、审批和撤销约束 | 未授权请求被拒绝，授权不能跨 Run 扩大 |
| FR-03 | 持久保存配置、任务、实例、Run、会话、插件状态、设备状态和升级信息 | 所有持久 SQLite 读写经过统一迁移和类型化 Repository |
| FR-04 | 根据任务、Preset、能力、容量和协作状态做控制面决策 | 任务发布、选型、认领、拆分、审查和结算可追溯 |
| FR-05 | 调度已批准的 Run，管理租约、工作区、取消、恢复、超时和失败结算 | 每个 Run 有明确所有权和最终状态，结果未知不会被伪装成确定失败 |
| FR-06 | 在批准的模型、Harness、工具和工作区上下文中执行 Run | Native Harness 与 ACP Harness 走统一入口，工具调用和会话检查点可恢复 |
| FR-07 | 注册、授权、调用、撤销和观测可扩展插件与工具 | 工具、模型、Harness、Core、Transport 和 Observer 具有版本化能力边界 |
| FR-08 | 对外提供 HTTP、CLI、MCP、ACP、设备 Gateway 和 SSH 传输能力 | 协议适配不复制控制面、执行循环或持久化实现 |
| FR-09 | 保存执行事件、时间线、报告、工具观察、来源和交付物证据 | 用户可以从 Run、Task 和事件游标复核结果 |
| FR-10 | Core 可选启停，停用 Core 后 Direct Run 和手动 Harness 仍可运行 | Core 是可选编排能力，不成为单 Agent 执行的硬依赖 |
| FR-11 | 为未来多设备 Workshop 提供隔离的协议和迁移边界 | 分布式代码不进入默认依赖闭包，主链路行为不被开发中能力改变 |

FR-01 到 FR-09 是当前产品链路的运行需求。FR-10 是插件化目标架构的不变量。FR-11 当前只要求隔离，不要求多设备 Workshop 已经可用。

## 3. 设计参数 DP

DP 描述当前实际承担这些功能的物理设计单元。这里按依赖方向排序，顺序用于矩阵判断，不代表目录必须物理合并。

| 编号 | 设计参数 | 当前实现 | 主要责任 |
| --- | --- | --- | --- |
| DP-01 | Plugin API 与 Plugin Host | `crates/ant3-plugin-api`、`crates/ant3-plugin-host` | 插件清单、通用 Orchestrator 生命周期、能力授权、调用和撤销。PresetRouter、Board、Workshop 和蚁群规则属于可选编排扩展 |
| DP-02 | Storage | `crates/ant3-storage` | `ant3.db`、DDL、SQL、迁移、事务、Repository 和持久状态读写 |
| DP-03 | Entry Host | `crates/ant3-server`、`crates/ant3-cli` | HTTP、认证、daemon 装配、本机 CLI、对外 MCP 入口和 transport composition |
| DP-04 | Platform Control Plane | `crates/ant3-platform` | Preset、任务板、容量、控制面决策、业务编排和 Worker 装配入口 |
| DP-05 | Worker Runtime | `crates/ant3-worker` | Run 执行、租约、取消、恢复、工作区、Harness 选择和工具授权装配 |
| DP-06 | Harness 与 Model Plugins | `plugins/harnesses/ant3-harness`、`plugins/harnesses/ant3-acp`、`plugins/models/ant3-models` | 模型循环、ACP 会话、模型协议、上下文、检查点和统一 HarnessBackend |
| DP-07 | Tool 与 Skill Plugins | `plugins/tools/*`、`plugins/skills/*` | 文件、Shell、Browser、Search、Computer Use、Documents、Workspace 和技能实现 |
| DP-08 | Link 与 SSH Transport | `crates/ant3-server/src/link`、`crates/ant3-server/src/gateway` | 设备身份、配对、路由证明、Connector、SSH 隧道和中继 |
| DP-09 | Core Orchestrator | `plugins/orchestrators/ant3-core` | 蚁群协作协议、任务板决策、Workshop 策略、协作工具和 Core 启停 |
| DP-10 | Telemetry Observer | `plugins/observers/ant3-telemetry` | 事件导出、Trace 投影和观测后端适配 |
| DP-11 | Distributed Isolation | `crates/ant3-distributed` | 多设备 Workshop 的未来协议和隔离实现，当前不接入主链路 |

## 4. 实际依赖方向

下图按 Cargo 的正常 workspace 依赖和宿主装配关系绘制。实线表示当前代码中的正常依赖，虚线表示运行时注入或开发中隔离关系。

```mermaid
flowchart TB
    API[DP-01 Plugin API / Host]
    STORAGE[DP-02 Storage]
    ENTRY[DP-03 Server / CLI]
    PLATFORM[DP-04 Platform]
    WORKER[DP-05 Worker]
    HARNESS[DP-06 Harness / Models]
    TOOLS[DP-07 Tools / Skills]
    LINK[DP-08 Link / SSH]
    CORE[DP-09 Core]
    TELEMETRY[DP-10 Telemetry]
    DISTRIBUTED[DP-11 Distributed]

    ENTRY --> PLATFORM
    ENTRY --> STORAGE
    ENTRY --> LINK
    ENTRY --> TELEMETRY
    ENTRY --> API
    PLATFORM --> WORKER
    PLATFORM --> STORAGE
    PLATFORM --> HARNESS
    PLATFORM --> CORE
    PLATFORM --> LINK
    PLATFORM --> API
    WORKER --> STORAGE
    WORKER --> HARNESS
    WORKER --> CORE
    WORKER --> TOOLS
    WORKER --> API
    WORKER -. runtime host injection .-> PLATFORM
    HARNESS --> API
    TOOLS --> API
    CORE --> API
    LINK --> API
    TELEMETRY --> STORAGE
    TELEMETRY --> API
    DISTRIBUTED -. isolated development contract .-> API

    classDef contract fill:#eef4f8,stroke:#366489;
    classDef storage fill:#fff4df,stroke:#a86b00;
    classDef host fill:#eaf5f0,stroke:#137464;
    classDef plugin fill:#f5f1f8,stroke:#775694;
    class API contract;
    class STORAGE storage;
    class ENTRY,PLATFORM,WORKER host;
    class HARNESS,TOOLS,LINK,CORE,TELEMETRY,DISTRIBUTED plugin;
```

图中有三处需要单独看待。

1. `ant3-plugin-api` 是当前唯一没有 workspace 依赖的契约底座。
2. Storage 的 SQL、revision fencing 和 JSON session 持久化已经脱离 Harness 的 Rust 类型。Platform 在边界处把 JSON session 转为 Native Harness 的 typed Session，Storage 不再反向依赖执行内核。
3. `ant3-platform` 直接依赖 Worker、Harness、Models、Core、Plugin Host、SSH、Workspace 和 Storage。它已经承担控制面与 Worker 装配，但仍然拥有较宽的实现依赖面，不能描述成纯粹的薄控制面。

## 5. 设计矩阵

矩阵元素含义如下。

- `X` 表示该 DP 对实现该 FR 有直接或不可替代的影响。
- 空白表示当前源码中没有发现该 DP 对该 FR 的直接职责。
- 列顺序采用 `DP-01 → DP-11` 的契约、持久化、入口、控制面、执行、插件、连接、观测和隔离顺序。
- 为了检验下三角性质，行顺序采用 `FR-01 → FR-11` 的用户入口到未来分布式能力顺序。

| FR \ DP | 01 API/Host | 02 Storage | 03 Entry | 04 Platform | 05 Worker | 06 Harness/Model | 07 Tools/Skills | 08 Link/SSH | 09 Core | 10 Telemetry | 11 Distributed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| FR-01 请求入口 | X |  | X |  |  |  |  |  |  |  |  |
| FR-02 身份授权 | X | X | X |  |  |  |  | X |  |  |  |
| FR-03 持久状态 |  | X |  |  |  |  |  |  |  |  |  |
| FR-04 控制决策 |  | X |  | X |  |  |  |  | X |  |  |
| FR-05 Run 调度 |  | X |  | X | X |  |  |  |  |  |  |
| FR-06 Run 执行 | X | X |  |  | X | X | X |  |  |  |  |
| FR-07 插件扩展 | X |  |  |  | X | X | X |  |  |  |  |
| FR-08 外部协议 | X | X | X |  |  | X |  | X |  |  |  |
| FR-09 证据观测 |  | X | X |  | X |  |  |  |  | X |  |
| FR-10 Core 可选 | X | X |  | X | X |  |  |  | X |  |  |
| FR-11 分布式隔离 | X |  |  |  |  |  |  | X |  |  | X |

## 6. 下三角判断

**当前矩阵不是下三角矩阵。** 按上面的实际职责排序，矩阵中有 6 个上三角非零项。

| 上三角项 | 事实含义 |
| --- | --- |
| FR-01 → DP-03 | 最外层请求入口在第一个功能需求中直接承担入口物理实现，入口层没有被推迟到矩阵末端的独立适配位置 |
| FR-02 → DP-03 | 身份和配对仍由 Entry Host 直接持有，授权边界没有完全抽象到 Plugin Host 或 Link |
| FR-02 → DP-08 | 身份授权同时依赖 Link/SSH，设备连接和业务授权存在跨域耦合 |
| FR-04 → DP-09 | 控制决策直接依赖 Core，Core 的可选性影响控制面功能矩阵 |
| FR-06 → DP-07 | Run 执行直接依赖具体工具和技能族，Worker 的执行边界仍带有工具装配知识 |
| FR-09 → DP-10 | 证据观测在较晚的物理层出现，Telemetry 仍是运行结果链路的横切依赖 |

这 6 项不是排版问题。它们反映当前实现中的真实职责交叉。更严重的耦合还没有完全出现在单个上三角格子里，因为矩阵把若干物理模块合并成了 DP。例如：

- `Platform` 同时依赖 Worker、Storage、Harness、Models、Core、Plugin Host、SSH 和 Workspace。
- `Server` 同时依赖 Platform、Storage、Link、Models、Telemetry 和 Plugin API。
- `Worker` 同时依赖 Core、Storage、Harness、Plugin Host 和所有主要工具插件。
- `Storage` 只依赖 Plugin API，typed Harness Session 由 Platform 在边界处适配。

因此，当前设计更接近**带有多个共享服务和横切适配器的耦合分层系统**，不满足严格的独立设计判断。把图强行重排成下三角只能隐藏依赖，不能改变这些 Cargo 边和运行时调用关系。

## 7. 信息公理所缺的数据

当前无法对第二公理给出数值判断。至少缺少以下同条件数据。

- Direct Run、Core Run、ACP Run 在相同任务和模型下的成功概率
- 取消、恢复、重启、结果未知和失败结算的状态转移成功率
- CLI、MCP、Link 和 SSH 路径在不同网络条件下的可达率和恢复时间
- 工具插件授权失败、调用失败和撤销生效的延迟分布
- Storage 迁移在旧数据库、全新数据库和中断重启下的成功率
- 发布版本在不同平台上的启动、健康检查和首个请求成功率

当前文档中的“已通过”多为场景级证据，不等同于概率模型。没有这些数据，不能用信息公理证明当前架构优于另一个候选架构。

## 8. 发布前结论

当前不建议直接发布下一个 CLI 版本。发布前至少需要用户确认以下判断。

1. 接受 `Platform` 对 Worker、Harness、Models、Core 和 Storage 的宽依赖面，还是先继续拆出更窄的控制面契约。
2. 确认 JSON session 持久化与 Platform typed Session 适配的职责分配，并补充恢复和并发写入的真实 daemon 证据。
3. 接受 Entry Host 直接承担身份和设备授权，还是把授权决策进一步拆到 Link、Plugin Host 和 Platform。
4. 接受 Core 作为控制决策的直接物理参数，还是让 Platform 只依赖 Orchestrator 契约。
5. 为第二公理补充同条件运行数据，或者把下一版本明确标为内核预览版并声明缺少统计稳定性证明。

这份审查没有把矩阵绘成理想下三角形。当前源码证据支持的结论是：**依赖方向已经比迁移前清晰，插件和 Storage 的主要边界已建立，但整体设计仍存在可见的跨层耦合，尚未达到严格独立设计。**

## 9. 模块边界与特性状态

| 模块 | 应承担的职责 | 当前实际特性 | 边界判断 |
| --- | --- | --- | --- |
| Server / CLI | HTTP、认证、daemon 组合、本机命令和协议入口 | Server 仍包含 Workshop dispatch、relay、transfers 等业务适配，CLI 通过 HTTP 工作但仍参与 daemon 生命周期 | 入口层已成形，Workshop 适配尚未完全薄化 |
| Platform | 控制面决策、Preset、任务板业务编排、Worker 装配 | Core 具体实现集中由 `core_host.rs` 装配，业务模块通过宿主边界访问 | 控制面仍包含默认 Board 扩展，通用编排契约已收窄 |
| Worker | Run、租约、取消、恢复、工作区和 Harness 调用 | Core 扩展通过 `worker/src/orchestration.rs` 集中适配 | 执行边界清楚，插件装配还未完全上移 Host |
| Storage | SQLite、SQL、DDL、事务、迁移和 Repository | SQL 所有权和 JSON session 持久化由 Storage 负责，Platform 在边界处适配 typed Session | 数据库与执行内核的直接依赖已解除 |
| Plugin API / Host | 版本化契约、能力授权、生命周期和撤销 | API 无 workspace 依赖，Host 提供进程内注册和授权，daemon 级全局生命周期尚未完成 | 契约边界稳定，Host 运行时收口未完成 |
| Native / ACP Harness | 单 Agent 循环、ACP 会话、模型请求和会话恢复 | Native 与 ACP 并列实现公共 HarnessBackend | 依赖方向已修正，当前边界清楚 |
| Tool / Skill Plugins | 文件、Shell、Browser、Search、Documents、Computer Use 等具体能力 | 主要工具已进入 `plugins/`，Worker 仍负责装配和授权 | 实现已插件化，宿主目录仍偏 Worker |
| Core Orchestrator | 蚁群协作协议、任务板决策、Workshop 策略 | Core 无 SQL，Core 可停用，Preset 路由通过可选 `PresetRouter` 扩展提供 | Core 作为可选编排插件成立，其他编排模式不需要实现 Board |
| Link / SSH | 设备身份、配对、路由证明、Connector、SSH 隧道和中继 | Link 保留协议，SSH 已独立为 transport plugin | 设备协议与传输边界基本清楚，活动网络切换尚未验收 |
| Telemetry | 事件导出和观测投影 | 通过 Storage 读取结构化数据并导出 | 观察器仍横切读取多个业务结果，需继续维持只读接口 |
| Distributed | 多设备 Workshop 未来实现 | crate 已存在但没有进入默认依赖闭包 | 隔离正确，功能仍开发中 |

### 当前主要模块特性

| 特性 | 当前承载模块 | 状态 |
| --- | --- | --- |
| Direct Run | Server → Platform → Worker → Native/ACP Harness | 已有真实运行证据 |
| Core Run | Platform → Core Orchestrator → Worker | 已有单设备运行证据 |
| 工具调用 | Worker 授权 → Plugin Host → Tool Plugin → Harness | 已完成主要工具族迁移 |
| MCP Client | `ant3-mcp` → 外部 MCP Server | 已支持工具发现和调用 |
| MCP Bridge | `ant3-mcp` → 外部 ACP 或 MCP Client | 已支持会话级只读能力导出 |
| ACP Harness | Worker → `ant3-acp` → 外部 ACP Agent | 已通过 Direct、Board、审批、取消和恢复验收 |
| 设备连接 | Server Gateway → Link → SSH/HTTP transport | SSH 正反向和候选路由已有证据，活动网络切换待验收 |
| 持久化 | 各业务层 → Storage Repository → `ant3.db` | SQL 和 DDL 已收口，SessionStore 契约仍需解耦 |
| 遥测 | Telemetry Observer → Storage 读取和事件导出 | 已有导出能力，跨域读取仍需保持只读稳定接口 |
| 多设备 Workshop | `ant3-distributed` | 开发中，不进入默认执行链路 |
