# 阶段 8 · ant3-core 编排插件

状态：**进行中，第一批代码迁移完成**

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
        └── projection.rs       参与者及任务公共视图聚合
```

Core 的 workspace 依赖仅为 `ant3-plugin-api` 与阶段 11 待移除的 `ant3-domain`。依赖检查禁止 Core 触及 Storage、Platform、Worker、Server 及具体 Harness/Model 插件，同时禁止 Storage 反向依赖 Core。

## 本批实际运行路径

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

## 后续迁移

| 工作 | 当前状态 |
| --- | --- |
| 协作协议、工具及纯决策算法 | 本批已迁入 |
| Workshop 设备选择、提案校验、投票和公共投影 | 本批已迁入 |
| 类型化 Orchestrator 执行申请、排程、接收 Run 回执与结算 | 目前仅设备选择通过该接口，待扩展 |
| Board 发布、认领、拆分、招募、审查与取消状态编排 | 事务仍位于 Platform；需要类型化宿主命令与一致性保障 |
| Preset 路由、System One 选型、调度恢复与自选认领 | 决策流程仍位于 Platform，Worker 继续消费执行队列 |
| Workshop 镜像、交付、分块、同步、检查点和交接 | Server 仍承担传输与部分业务编排，需要继续分离 |
| Platform 遗留持久化访问 | 阶段 3 按用户要求暂停；后续 Storage 收口时处理，禁止迁入 Core |
| 宿主级统一插件目录、生命周期与 Core 停用/恢复 | 阶段 9，当前仍按 Run 或派发请求装配 |

## 验收结果 · 第一批

- 原生 Cargo workspace check、严格 Clippy、CLI 无默认特性 check、CLI build 均通过。依赖边界检查通过；Core 源码无 SQLite 或 SQL，其他 crate 没有新增数据库访问语句。
- 离线 quickstart 输出 `Ant³: 4 characters.` 和 `Duplicate delivery reused the settled run: true`。
- 使用独立临时数据目录 `/var/folders/9c/b7hfm_8n4111hq65659s64yc0000gn/T/ant3-stage8-core.7klgf1_j`、端口 52456 启动真实 daemon，关闭记忆学习，加载既有 Codex Responses Provider（gpt-6.3-astra）。`GET /health` 返回 HTTP 200 和 `status=ok`；快照包含三类内置 Preset。
- 创建 worker-ant Fleet 返回 HTTP 202，实例进入 ready。direct Run `ce653c4acc924fa9bec5c3e9a23a289a` 返回 HTTP 202，随后查询为 completed，模型实际输出 `42`，usage input=5197、output=17。事件链包含入队、领取、执行、模型请求和完成结算。
- 全新数据库发布 Board 任务仍返回 HTTP 500、`storage_sqlite_1`，复现阶段 5 已记录的阻塞。Core 协作工具、审查完成信号及跨设备 Workshop 的运行闭环尚待独立验收；本批依赖检查和编译通过。
- 已停止临时 daemon、确认端口关闭并清理独立数据目录。App 接入安排在阶段 13。
