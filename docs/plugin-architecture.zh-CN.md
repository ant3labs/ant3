# Ant³ 插件化目标架构

[文档首页](README.md) · [打开可缩放总图（SVG）](images/plugin-architecture.zh-CN.svg) · [现有 Workspace](workspace.zh-CN.md) · [已实现能力](capabilities.zh-CN.md)

**设计稿 · 2026-12-21**　本文描述最终形态。图中的包名、目录、接口和工具归属是设计约定。实际支持范围见[平台状态](status.zh-CN.md)。总图可独立打开，在浏览器中放大、搜索包名或打印。下面的 Mermaid 图分别解释运行路径和编译依赖。

用户可以手选设备、工作区与执行器，直接对话。启用蚁群后，编排器也能代表用户申请多次执行。**两条路径共用执行接口，直接会话不需要创建任务板、蚁种或虚拟任务。**

![Ant³ 全景图。七个宿主包分担系统服务和插件装配。可选 Core 和手动选择共用 HarnessBackend。下方列出预制工具、记忆、知识、集成和观测插件。](images/plugin-architecture.zh-CN.svg)

| 组成 | 决定什么 | 独立性 |
| --- | --- | --- |
| Ant³ Host | 在哪台设备、哪个工作区、以谁的权限执行，怎样记录结果 | 没有 Core 仍能管理设备、会话、执行和交付物 |
| Ant³ Plugin System | 能力如何声明、注册、组合、授权和撤销 | 只识别契约和版本，宿主业务代码不枚举具体实现 |
| Ant³ Core | 多个 Agent 如何分工、认领、交换证据、审查和收敛 | 可停用的编排插件，可只调度外部执行器 |
| Ant³ Harness | 单个 Agent 如何组织上下文、调用模型与工具、持久化检查点 | 可停用的原生执行器，与外部 Harness 平级，也可通过 ACP 对外服务 |

**读图索引**　[宿主](#host) · [装配与依赖](#composition) · [执行路径](#execution) · [Harness 与 ACP](#acp) · [Core](#core) · [工具与插件](#catalog) · [设备和存储](#storage) · [独立部署](#profiles)

**名称对照**　单 Agent 循环位于 [plugins/harnesses/ant3-harness](../plugins/harnesses/ant3-harness/)。目标包 `plugins/orchestrators/ant3-core` 专指蚁群编排。插件契约和 Host 位于 [crates/ant3-plugin-api](../crates/ant3-plugin-api/) 与 [crates/ant3-plugin-host](../crates/ant3-plugin-host/)，MCP 适配器位于 `plugins/integrations/ant3-mcp`，模型插件位于 [plugins/models/ant3-models](../plugins/models/ant3-models/)。

<a id="host"></a>
## 1. 宿主边界

总图用实线框标识宿主职责，虚线框标识可选插件域。实线箭头表示调用或交接，橙色虚线表示按需启用的路径，紫色点线表示回执和事件。图中 `ExecutionRequest` 是一次执行的上下文，`Workshop` 是 Core 内部的协作模块。它们都不单独建包。

**`crates/` 下的七个包**按下表划分。发行入口负责将具体实现注入宿主。移动客户端仅需设备连接和获授权的服务接口。

| 包 | 内部模块 | 与其他模块的边界 |
| --- | --- | --- |
| `ant3-platform` | `sessions` 对话与历史、`executions` 执行记录、`profiles` 设备与执行配置、`workspaces` 授权目录、`artifacts` 附件与交付、`approvals` 用户决定、`settings` 配置和凭据引用、`events` 事件 | 校验用户意图、创建执行、提交结果。向插件提供限定范围的操作接口。蚁种、信息素和任务板状态由 Core 解释 |
| `ant3-plugin-api` | `manifest` 标识及版本、`capabilities` 九类接口、`invocation` 请求与回执、`permissions` 权限描述、`events` 进度与错误 | 只定义跨边界类型。具体网络协议、框架和 SQLite 均在实现侧 |
| `ant3-plugin-host` | `discovery` 发现、`registry` 分类注册、`resolver` 依赖与版本、`policy` 授权、`dispatch` 调用、`lifecycle` 启停、`health` 故障隔离 | 计算每次执行实际可见的能力。向 Platform 请求审批，向 Worker 请求执行资源 |
| `ant3-worker` | `leases` 领取与续租、`resources` 并发与限额、`process` 子进程、`isolation` 工作区和系统隔离、`cancel` 取消、`recovery` 恢复与对账 | 每次只绑定一个 Harness。按授权调用后端，负责超时、终止、回执和释放资源 |
| `ant3-server` | `bootstrap` daemon 装配、`api` 路由和响应、`auth` 身份验证、`gateway` 共享监听与转发、`link` 配对、路由与设备传输、`remote_worker` 远程执行端点、`streams` 事件流 | 适配 HTTP 与设备协议并装配 SSH Connector。远端授权、消息转交和断连处理留在入口，协作冲突裁决归 Core |
| `ant3-cli` | `commands` 命令、`client` 本地 HTTP、`mcp` 对外 stdio、`lifecycle` 启停、`output` 展示偏好 | 业务请求走服务。独立二进制启动、代际检查、离线输出偏好使用 Storage 的本机接口 |
| `ant3-storage` | `connection` 连接、`migrations` 升级与旧库归并、`transactions` 原子提交、`repositories` 分域读写、`state` 插件状态 | 唯一拥有 SQL、DDL、迁移版本和 SQLite 事务的包。禁止向上层返回裸连接和裸事务 |

**取消独立的 已删除的 ant3-domain。** 蚁种、编制、角色 Preset、任务、消息、黑板、协作参数校验归 Core。`ApprovalMode`、`ExecutionPermissions` 等跨插件类型归 Plugin API，宿主执行授权，Core 只能按角色进一步收紧权限。模型协议归 Models，HTTP 和 MCP 限制归对应适配器。客户端通过轻量服务契约与插件配置描述呈现设置。蚁群专属视图随 Core 启停，宿主历史和交付界面始终保留。

<a id="composition"></a>
## 2. 构建、装配与插件契约

下图**只表示代码依赖**。箭头从使用方指向依赖方，虚线表示某个发行版本选择编译的实现。运行时调用通过接口回到宿主，插件无须反向依赖平台或服务端。

```mermaid
flowchart TB
    dist["发行装配入口<br/>CLI / 桌面 / 无头节点"]
    subgraph host["宿主 crates/"]
        cli["CLI 前端"] --> server["Server · daemon"]
        server --> platform["Platform"]
        server --> ph
        platform --> worker["Worker"]
        cli --> storage["Storage"]
        platform --> storage
        platform --> ph["Plugin Host"]
        worker --> ph
        ph --> api["Plugin API<br/>类型与受限宿主接口"]
        storage --> api
    end
    subgraph ext["预制插件 plugins/ · 可裁剪"]
        core["Core"]
        exec["Harness / ACP"]
        other["Models / 工具 / 数据<br/>通信 / 观测"]
    end
    dist --> cli
    dist --> server
    dist -.-> core
    dist -.-> exec
    dist -.-> other
    core --> api
    exec --> api
    other --> api
    style host fill:#EDF4FA,stroke:#366489,color:#1E4566
    style ext fill:#FFF3E8,stroke:#B55C2E,stroke-dasharray:7 5,color:#813E1B
    style api fill:#D8F2E6,stroke:#17735F,color:#104E40
```

设备连接与传输由 Server 的 `link` 模块统一装配。内置 SSH Connector 在 `link/transport/ssh/` 实现正向隧道、反向中继和重连，并通过 TransportProvider 契约接受授权。

发行入口是最终二进制或桌面应用的装配代码。它把具体插件工厂、设备连接、执行节点、事件接收器及持久化实现传给相应接口。进程内用 Rust trait。外部执行器用 ACP，外部工具用 MCP，设备间用受认证的宿主协议。这些协议各有职责，插件 API 不要求每个实现都支持全部协议。

| `plugins/` 下的目录 | 主接口 | 插件包及内部职责 |
| --- | --- | --- |
| `orchestrators/` | `Orchestrator` | `ant3-core` 提交执行申请、处理回执、维护协作状态 |
| `harnesses/` | `HarnessBackend` | `ant3-harness` 管理原生循环，`ant3-acp` 适配外部 Agent 和原生执行器的 ACP 入口 |
| `models/` | `ModelBackend` | `ant3-models` 管理服务发现、协议编解码、流式输出与计量 |
| `tools/` | `tools` 等 Contribution | 12 个工具包，见[工具清单](#catalog) |
| `memory/` | `tools`、`settings`、`jobs`、`events` 等 Contribution | `ant3-memory`、`ant3-semantica` 管理本地和外部记忆 |
| `knowledge/` | `tools`、`settings`、`jobs`、`events` 等 Contribution | `ant3-knowledge`、`ant3-indexer` 管理证据及目录索引，Semantica 也可提供对应贡献 |
| `integrations/` | `routes`、`events`、`settings` 等 Contribution | `ant3-mcp` 管理外部工具连接、会话桥接、名称和参数映射 |
| `observers/` | `events`、`jobs` 等 Contribution | `ant3-telemetry`（位于 `plugins/observers/ant3-telemetry`）从已提交事件生成 OpenTelemetry 数据，按游标导出 |

一个包可以同时实现多类接口。官方插件随发行版本静态注册，运行时可停用。外部进程只获得协商过的调用接口。插件清单声明 ID、版本、API 范围、支持平台、依赖、所需权限、配置结构和运行方式。**已安装、已启用、已授权、本次可用**是四个独立状态。

预制插件的源码目录包含 `Cargo.toml`、`plugin.toml`、`src/lib.rs` 和按能力划分的实现。插件清单随产品分发，用户设置与启停状态保存在现有 `ant3.db`。注册时按插件 ID 与接口版本检查冲突，启用时检查当前设备依赖，调用时再次检查授权。

```mermaid
stateDiagram-v2
    state "发现清单" as Found
    state "已注册，未启用" as Registered
    state "等待依赖或权限" as Blocked
    state "就绪" as Ready
    state "停止接收新调用" as Drain
    state "隔离故障" as Failed
    [*] --> Found
    Found --> Registered: 版本兼容且标识唯一
    Registered --> Blocked: 启用时缺少前提
    Registered --> Ready: 启用并通过检查
    Blocked --> Ready: 能力恢复
    Blocked --> Registered: 用户停用
    Ready --> Drain: 停用或升级
    Drain --> Registered: 在途执行收尾并释放资源
    Ready --> Failed: 进程异常或失联
    Failed --> Registered: 对账并解除隔离
```

<a id="execution"></a>
## 3. 两种模式，一条执行路径

```mermaid
sequenceDiagram
    actor U as 用户
    participant P as Platform
    participant C as Core（可选）
    participant H as Plugin Host
    participant W as 目标设备 Worker
    participant E as Harness
    alt 直接模式
        U->>P: 选定设备、工作区、Harness 和可用模型
    else 蚁群模式
        U->>P: 提交目标、预算和验收要求
        P->>C: 交给已启用的编排器
        C->>P: 按角色申请一次或多次执行
    end
    loop 每次执行各自绑定设备、权限、会话和租约
        P->>H: 解析 Profile，协商能力并生成授权范围
        H-->>P: 返回可执行配置或缺失能力
        P->>W: 已获准的 ExecutionRequest（远端经 Link）
        W->>E: 通过注册的后端启动或恢复会话
        E-->>W: 流式输出、工具活动、权限请求
        W-->>P: 进度与待审批操作
        opt 需要人工决定
            P->>U: 展示动作与影响范围
            U-->>P: 批准或拒绝
            P-->>W: 返回限定范围的决定
            W-->>E: 继续或拒绝该动作
        end
        E-->>W: 结果、错误或结果未知
        W-->>P: 提交回执、用量和交付物引用
        opt 来自蚁群
            P-->>C: 已提交事件，触发整合、复核或返工
        end
    end
    P-->>U: 会话历史、执行状态及交付物
```

直接模式下每次执行只绑定一台设备和一个 Harness。若能力缺失，宿主在派发前停止并展示缺项。用户能保存多个配置并在会话间切换。跨设备或跨 Harness 续接时，先核实目标是否能恢复原会话。缺少恢复能力时，由用户确认新建会话并交接可导出的内容。禁止把失联执行直接当成失败重跑。

<a id="acp"></a>
## 4. Harness 与 ACP 双向接入

**统一执行语义，按部署方式选择传输。** 本机 Ant³ Harness 与 ACP 外部 Harness 适配器都直接实现 `ant3-plugin-api::harness::HarnessBackend`。Ant³ 作为 ACP Client 时由 ACP 插件驱动外部 Harness。宿主只绑定一次执行，禁止将本机 ACP 出口递归指回同一会话。

```mermaid
flowchart TB
    W["Worker · 已授权请求"] --> B["HarnessBackend<br/>建连与会话恢复<br/>输入 / 更新 / 取消"]
    X["第三方 ACP Client"] -. ACP .-> A["ant3-acp · Agent 入口<br/>验证宿主授权与工作区"]
    A -->|宿主选定原生后端| W
    subgraph native["原生执行域 · 可选"]
        N["ant3-harness<br/>会话投影 · 上下文预算<br/>技能与提示段"]
        E["engine<br/>模型循环 · 工具编排<br/>取消与检查点"]
        N --> E
        E --> M["ModelBackend"]
        M --> P["ant3-models<br/>Responses / Chat Completions / Anthropic"]
    end
    subgraph remote["外部执行域 · 可选"]
        C["ant3-acp · Client<br/>配置 · 进程 · 会话映射"]
        R["ACP Agent 或适配器<br/>Codex / Claude Code / Gemini CLI"]
        C -->|ACP stdio| R
        R --> D["执行器自有模型与工具"]
    end
    B -->|公共 HarnessBackend 契约| N
    B -->|公共 HarnessBackend 契约| C
    E --> T["Plugin Host · 本次工具目录"]
    R -. 显式导出的工具 .-> G["会话级 MCP Bridge"]
    G --> T
    style native fill:#EAF5F0,stroke:#137464,stroke-dasharray:7 4,color:#064B3B
    style remote fill:#F5F1F8,stroke:#775694,stroke-dasharray:7 4,color:#523468
```

| 包 | 内部划分 | 责任终点 |
| --- | --- | --- |
| `ant3-harness` | `driver` 执行入口、`engine` 模型与工具循环、`context` 压缩预算、`session` 历史投影与恢复、`registry` 已授权工具视图、`prompt` 和 `skills` 按需加载、`policy` 执行限制、`trace` 诊断 | 保存后端私有检查点，经宿主提交执行结果。`tool_load`、`skill_load`（正文与参考资料按需读取）只能加载已授权资源，内置 `session.ask_user`、`session.wait` 会话控制工具 |
| `ant3-acp` | ACP `client` 适配、`transport` stdio、session 句柄映射、capabilities 协商、权限回调和外部命令 | 直接实现 `ant3-plugin-api::harness::HarnessBackend`，协商会话恢复、审批、模型切换、取消和 MCP 支持。它与 `ant3-harness` 并列实现公共契约，外部 Agent 自带工具的访问范围还受进程隔离和自身权限约束 |
| `ant3-models` | `lib.rs` 仅声明与重导出。`config`、`catalog`、`discovery`、`provider`、`transport`、`errors` 共享。`openai_responses/`、`openai_compatible/`、`anthropic/` 各含 `request`、`response`、`streaming` | 处理推理等级映射、图片、工具别名、续接内容、SSE、用量和脱敏错误。读取 Codex 配置连接 Responses 属于模型调用，启动 Codex 自行执行属于 Harness |

**三条容易混淆的路径**　用户直接选 Codex 时由 Worker 调用 ACP 后端。向外部 Agent 提供工具时由 MCP Bridge 导出允许的子集，默认只读，会话结束即撤销。CLI 的 `ant3 mcp serve` 另行面向外部客户端提供平台管理命令，其调用经本地 HTTP 和服务端鉴权。

<a id="core"></a>
## 5. Core 内部协作

```mermaid
flowchart TB
    goal["Platform · 目标与资源"] --> role
    subgraph core["plugins/orchestrators/ant3-core · 可停用"]
        role["colony / roles / presets<br/>角色、编制、权限上限"] --> board["board / division<br/>目标、依赖、拆分、认领"]
        board --> route["recruitment / routing / scheduling<br/>自选择、招募、设备与成本匹配"]
        route -. 跨设备 .-> ws["workshop<br/>成员、投票、幂等归属<br/>镜像与交接"]
        subgraph signals["共享协作状态"]
            black["blackboard / messaging<br/>版本、证据与消息处置"]
            trail["pheromones / energy<br/>衰减、强化、预算、结算"]
        end
        black --> review["review / convergence<br/>审查、覆盖度与终止"]
        trail --> route
        review -->|返工或补证| board
        review -->|通过| done["交付提案与经验更新"]
    end
    route --> port["Platform · 执行与回执"]
    ws --> port
    port -. 成果与证据 .-> black
    port -. 用量与反馈 .-> trail
    done --> result["宿主 · 交付记录与人工验收"]
    style core fill:#FFF5EA,stroke:#B55C2E,stroke-dasharray:8 5,color:#823715
    style signals fill:#FFFDF8,stroke:#A7734F,stroke-dasharray:4 4,color:#70452F
```

- `domain/` 管理蚁种、角色配置、编制、任务输入和校验。`algorithms/` 计算响应阈值、拥挤规避、信息素、能量、证据裁决与收敛条件。`settings/` 和 `protocol/` 向客户端提供配置与版本化事件。
- `workshop/` 决定跨设备任务归属、镜像合并、接力条件和缺块重传。Link 传输，Worker 校验并落盘，Platform 管理交付权限。复制记忆也调用原领域的写入接口，共享名称、容量、删除与纠正规则。
- `tools/` 从同一份定义生成参数、调用说明及按角色过滤的工具目录。`recovery/` 依据租约、幂等键和已记录回执恢复。`learning/` 用经过验证的结果更新经验。

| 能力 | 工具名 | 语义 |
| --- | --- | --- |
| 任务板 | `ant3.board.list`、`ant3.board.claim`、`ant3.board.split`、`ant3.board.progress` | 认领可由宿主代办，按阶段控制拆分权限 |
| 协作 | `ant3.swarm.manage`、`ant3.message.send` | 招募、报告覆盖、评估缺口、收敛、消息交接 |
| 证据 | `ant3.note.save`、`ant3.note.list`、`ant3.trace.add`、`ant3.trace.list` | 版本化黑板、证据引用、痕迹写入与可见范围 |
| 交付 | `ant3.delivery.submit`、`ant3.board.result` | 提交交付引用、读取结算后的完整结果 |
| 审查 | `ant3.audit.read`、`ant3.audit.submit` | 读取冻结证据并提交审查结论，限审查执行使用 |

**停用语义**　先停止新调度和招募，等待已派发执行收尾，或按用户决定取消。保存未完成工作的检查点，撤销协作工具和专属视图。普通会话、执行历史与已发布文件仍可访问。重新启用时校验数据和协议版本，对账后再恢复。停用不触发删表、数据降级或强制清除历史。

<a id="catalog"></a>
## 6. 插件和工具清单

宿主提供权限、工作区句柄、进程与存储服务。所有面向 Agent 的工具均由插件声明。下表给出目标包名及对外标识，已有 `platform.*` 名称作为兼容协议保留。一个包可包含多个工具。

| `plugins/tools/` | 导出工具 | 主要内部职责 |
| --- | --- | --- |
| `ant3-filesystem` | `file.read`、`file.write`、`file.edit`、`file.patch`、`file.find`、`file.grep` | 路径解析、分页、摘要冲突、原子写入、变更记录 |
| `ant3-shell` | `shell.run`、`shell.output`、`shell.input`、`shell.stop` | 模型使用 `bash` 或 `powershell` 执行前台及后台命令。后台命令返回 ID 后加载输出、输入和停止工具。 |
| `ant3-workspace` | `workspace.file.list`、`workspace.file.read`、`workspace.file.write`、`workspace.artifact.import`、`workspace.artifact.publish`、`workspace.artifact.list`、`workspace.artifact.read`、`workspace.temporary.publish` | 工作区授权、快照和不可变交付物，临时工作区的发布入口保留独立作用域 |
| `ant3-browser` | `browser` | 标签页、导航、快照、交互、提取、验证、上传下载 |
| `ant3-computer-use` | `computer_use` | 驱动发现、系统授权、应用与窗口、截屏、键鼠和释放。原生依赖按平台裁剪 |
| `ant3-search` | `web.search`、`source.catalog` | 搜索供应商、浏览器搜索适配、来源和引用记录；web.read 由 Browser 注册 |
| `ant3-documents` | `document.read`、`document.export`、`document.preview` | 解析、渲染预览、转换及导出 |
| `ant3-media` | `media.inspect`、`media.export` | 媒体检查、转码和导出 |
| `ant3-image` | `image.inspect`、`image.create` | 图像检查、生成与编辑 |
| `ant3-analysis` | `data.analyze` | 结构化数据读取、计算与结果文件 |
| `ant3-automation` | `schedule.list`、`schedule.change` | 日程、提醒和触发。 |
| `ant3-skill-management` | `skill.list`、`skill.save` | 自定义技能管理。普通执行由 Harness 加载技能。 |

| 其他预制插件 | 内部模块与边界 |
| --- | --- |
| `ant3-memory` | 已实现 `plugins/memory/ant3-memory`，提供 `history.lookup`、记忆召回/学习策略、owner 文档规则与 `memory.learning` daemon job；通过注入的 `MemoryStore` 端口读写 Storage |
| `ant3-semantica` | 连接配置、授权空间、记忆与知识检索、素材提交、纠正和遗忘。外发内容服从会话与数据范围授权 |
| `ant3-knowledge` | 已实现 `plugins/knowledge/ant3-knowledge`，提供 `knowledge.search`、知识收割与冲突投影、FTS 排名召回、环境搜索策略与 `knowledge.indexer` daemon job；通过注入的 `KnowledgeHost` 端口读写 Storage |
| `ant3-indexer` | 目录登记、排除策略、增量扫描、游标和索引更新。只处理已授权目录 |
| `ant3-mcp` | Client 接入第三方 `tools/list`、`tools/call`，按命名空间注册。Bridge 向单次 ACP 会话反向提供获准的宿主工具 |
| `ant3-telemetry` | 订阅标准化执行事件、脱敏、生成 Trace 与指标、批量发送、失败重试。通过宿主读写导出游标，不联查任务板和 Run 表 |

```mermaid
flowchart TB
    A["设备与系统授权<br/>用户授权 · Profile · 角色上限"] --> B["Plugin Host<br/>与 Harness 能力求交"]
    B --> C["本次工具目录<br/>参数、变更与并行约束"]
    C --> D{"调用时校验<br/>作用域与租约"}
    D -->|无权| reject["拒绝并记录"]
    D -->|须批准| ask["Platform 审批"]
    ask -->|拒绝| reject
    ask -->|同意| E["分派至插件"]
    D -->|已授权| E
    E --> F["记录回执与变更<br/>成功 / 失败 / 结果未知"]
    F -. 已提交事件 .-> G["只读观测器"]
    style B fill:#EAF5F0,stroke:#137464,color:#064B3B
    style G fill:#F5F1F8,stroke:#775694,stroke-dasharray:6 4,color:#523468
```

插件注册校验重名、版本和依赖。工具规格声明输入约束、是否修改状态与并行安全性。发生写操作后丢失回执时，保留调用 ID 和未知状态，先对账再决定能否重试。工具目录只约束由宿主调度的能力，外部进程仍须单独执行系统级隔离。

<a id="storage"></a>
## 7. 设备互联与持久化

```mermaid
flowchart TB
    subgraph local["发起设备 · 本地身份"]
        U["桌面 / 移动端 / CLI"] --> L["Server::link · 配对与路由"]
        L --> TP["Plugin API · TransportProvider"]
        HOST["宿主 · Plugin Host"] -. 注册与授权 .-> SSH["Server::link::transport::ssh"]
        SSH --> TP
        HOST -. 注入传输 .-> L
    end
    subgraph target["目标设备 · 独立认证与授权"]
        S["Server · 共享网关"] --> A["检查身份和路由权限"]
        A --> P["Platform · 执行与交付"]
        P --> W["Worker · 本地资源与租约"]
        P --> R["类型化接口<br/>版本与幂等键"]
        A --> R
        CLI["本机 CLI · 代际控制与偏好"] --> R
        subgraph store["ant3-storage · 唯一数据库边界"]
            R --> T["事务 · 条件更新 · 事件提交"]
            M["升级器 · 归并和版本"] --> DB[("ant3.db")]
            T --> DB
        end
        T -. 提交后 .-> O["事件订阅 / 遥测"]
    end
    L -->|直连| S
    SSH -. 经中继 .-> S
    S -. 进度与回执 .-> U
    style local fill:#EEF4FA,stroke:#366489,stroke-dasharray:7 5,color:#1E4566
    style target fill:#FAF9F5,stroke:#617071,stroke-dasharray:7 5,color:#263537
    style store fill:#EAF5F0,stroke:#137464,color:#064B3B
```

**每个宿主数据目录保留一个 `ant3.db`。** 设备之间传输命令、事件和授权范围内的文件。远端不共享本机数据库连接。平台负责组织一次业务操作，Storage 执行条件更新、事务与冲突检测。Core 可以在同一个原子操作中提交认领、预算预留、租约和事件，冲突时重新读取并决策。

| Storage 内部领域 | 持久化对象与边界 |
| --- | --- |
| `host/` | 设备、会话、执行、审批、配置、工作区、附件、交付物、事件和凭据引用 |
| `link/` 与 `cli/` | 设备身份、配对、路由身份、会话授权、远程 Worker 连接，独立二进制的服务代际与输出偏好 |
| `plugins/` | 注册信息、启用状态、授权、配置版本、按插件 ID 隔离的状态。第三方插件使用受限读写接口 |
| `swarm/` | 任务、消息、证据、信息素、能量账本、审查、跨设备归属、镜像、交接、分块与游标 |
| `sessions/`、`models/`、`memory/`、`telemetry/` | 后端检查点、模型服务、记忆知识和索引、遥测配置与导出游标，分别授权 |

数据库升级由 Storage 统一排序。版本检查、结构变更、数据修复和版本提交处于同一升级事务。旧文件的归并与归档记录可恢复进度，成功提交后再归档。禁用某个插件不影响打开数据库。插件声明所需数据版本，不能在首次请求时自行建表或更改版本号。

<a id="profiles"></a>
## 8. 可独立部署的组合

| 产品形态 | 启用组合 | 关键边界 |
| --- | --- | --- |
| 直接连接外部 Harness | 宿主 + ACP Client + 已安装的外部执行器 | 不编译 Core、原生 Harness、Models、Computer Use 仍可直接对话，按协商能力审批、取消、查看结果 |
| 原生单 Agent | 宿主 + Ant³ Harness + 模型提供者 + 所需工具 | 无须任务板与蚁种。可按需启用 ACP Agent 入口供其他客户端连接 |
| 外部 Harness 蚁群 | 宿主 + Core + ACP Client | 仅将满足角色要求的工作派给外部执行器，无须原生模型循环 |
| 混合蚁群 | 宿主 + Core + 多种执行器 + 按设备授权的能力 | 每次执行独立绑定设备和后端，跨设备传递命令、结果及交付引用 |
| 无头执行节点 | Worker + 连接与服务入口 + 插件宿主及执行所需实现 | 可裁掉桌面驱动，只接受已配对且有执行权限的请求 |
| 轻量客户端 | 客户端界面 + 连接与服务契约 | 可浏览会话与交付物，按对端声明显示插件专属功能 |

**维护约定**　总图是可直接编辑的[独立 SVG](images/plugin-architecture.zh-CN.svg)，按 `host`、`system`、`core`、`harness`、`catalog` 分组。细节图的 Mermaid 源码内嵌于本文。修改插件边界时同步核对总图、工具清单和独立部署组合。现状文档分别见 [Workspace](workspace.zh-CN.md)、[插件机制](plugins.zh-CN.md)、[ACP 执行器](acp-executors.zh-CN.md)、[跨设备访问](remote-access.zh-CN.md)。
