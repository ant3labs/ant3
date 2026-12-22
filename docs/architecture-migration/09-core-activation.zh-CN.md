# 阶段 9 · Core 可停用

状态：**代码迁移完成，Native / ACP 直接执行、在途收尾与持久恢复验收通过**

Core 作为可选蚁群编排插件，由当前 daemon 的宿主级 Plugin Host 注册和管理。关闭 Core 后保留手动选择实例、工作区、Harness 与模型的执行路径。用户可以继续使用原生 Harness 或外部 ACP Harness，以及获授权的通用工具。

## 生命周期及持久状态

```mermaid
stateDiagram-v2
    [*] --> Ready: 默认启用
    [*] --> Stopped: 读取已停用设置
    Ready --> Draining: 用户停用且存在在途协作
    Ready --> Stopped: 用户停用且没有在途协作
    Draining --> Stopped: 在途 Run、路由及已接纳操作均结算
    Draining --> Ready: 用户重新启用
    Stopped --> Ready: 用户重新启用
```

- `core_enabled` 是设备本地的持久设置，默认 true，保存在现有 `ant3.db` 的 settings 表。Workshop 不同步该开关。
- `ant3-platform/src/core_host.rs` 中的 CoreRuntime 生命周期由 Store 及其克隆共享。daemon 只注册一次 Core Orchestrator，路由、Workshop 派发及 Board 回执结算从该宿主取得授权。
- 启停状态包括 `ready`、`draining`、`stopped`。停用后通过 Storage 的事务检查阻止新的 Board 发布、续作、定时释放和选型派发，暂停自选认领、新审查分配、消息队列消费及 Workshop 协作请求。已有租约、审批、回答、取消和结算继续运行。
- 尚未派发的任务及计划保留原状态。重新启用时恢复调度，等待中的审查作业保留停用期间的剩余时间；以前的结果、审查、事件、工作区和交付可历史查询。
- CoreRuntime 同时记录新工作之外的在途路由、标题生成、Workshop 同步、交付、远程领取等已接纳操作，完成后释放 CoreOperation。Worker 及状态接口对账后启动或停止实际 Plugin Host 注册项。
- Core 工具仍按已有 Run 绑定宿主能力并构造授权注册表；本阶段统一的是 Core 的宿主级启停与准入。其他类别插件的通用宿主级目录、授权撤销扩展继续遵循阶段 6 遗留安排。

## 调用关系

```mermaid
flowchart TB
    CLI["CLI / App / HTTP"]
    subgraph host["Ant³ Host"]
        S["Server · API / 设备服务"]
        ST["Storage · ant3.db / core_enabled"]
        PH["共享 CoreRuntime / Plugin Host"]
        P["Platform · 准入 / Run 事务"]
        W["Worker · 领取 / 生命周期 / 授权"]
        S --> P --> ST
        P --> PH
        P --> W
    end
    CLI --> S
    subgraph plugin["可停用 ant3-core"]
        C["Orchestrator"]
        B["Board / Workshop / 协作工具"]
        C --> B
    end
    PH -. "仅启用或在途排空" .-> C
    B -. "执行申请" .-> P
    B -. "Run 级协作授权" .-> W
    subgraph harness["独立执行能力"]
        HB["HarnessBackend"]
        N["ant3-harness"]
        A["ant3-acp"]
        T["通用工具 / 模型 / 工作区"]
        HB --> N & A
        N --> T
    end
    W --> HB
    CLI -->|"direct Run · 用户选择 Profile"| P
```

直接 Run 使用独立的入队接口。Worker 在 direct 模式中不创建 Core 工具插件，不使用协作阶段提示词，不注册 Board、协作消息和 Board 定时任务能力。会话、工作区、原生 Harness、ACP、模型服务和通用工具继续由宿主管理。用户 Skill 列表和保存通过直接 Run 的持久入队回执及活跃状态校验授权，使用同一 Storage Repository 管理技能定义。

在 Core 已停用的 daemon 中，启动和 Worker 执行不需要初始化 Core 专属的路由分类器。启用后按现有模型配置装配路由器。

## 控制入口

以下接口使用既有本机 Bearer token 授权。

```http
GET /api/v1/plugins/ant3-core
PUT /api/v1/plugins/ant3-core
Content-Type: application/json

{"enabled":false}
```

状态响应提供 enabled、state、active_executions、active_routing、active_operations、pending_tasks 以及 Plugin Host 描述。宿主列表、设置目录和快照中提供 Core 状态。

CLI 可使用现有 Settings 命令和启动参数：

```sh
ant3 settings show --json
printf '%s\n' '{"core_enabled":false}' | ant3 settings update --file -
printf '%s\n' '{"core_enabled":true}' | ant3 settings update --file -
ant3 up --kernel core_enabled=false
```

停止时持久化的偏好在后续 daemon 重启时生效。无需修改 Core 原有协作配置或清空任务。

## Storage 边界

- `crates/ant3-storage/src/repositories/plugin_state.rs` 集中管理启停设置、停用时刻、待处理状态计数和恢复审查截止时间。路由和 Board 事务内调用 typed Repository 检查准入。
- 用户 Skill 持久化统一归 `user_skills.rs`。直接 Run 活跃校验归 `direct.rs`。既有通用技能逻辑不依赖 Board 成员关系。
- 本阶段无新增数据库文件、数据目录或 Core 专用 SQLite schema。所有新增 SQL 位于 Storage。阶段 3 的 Platform 遗留 SQL 迁移仍单列。

## 真实运行验收

独立临时目录 `/var/folders/9c/b7hfm_8n4111hq65659s64yc0000gn/T/ant3-stage9-a342qodk`，daemon HTTP 端口 54293。使用 Codex Responses Provider、gpt-6.3-astra，以及临时安装的官方 `@agentclientprotocol/codex-acp@2.12.0`。ACP 使用既有 Codex 配置，未使用 mock 或自定义 ACP 适配器。关闭记忆学习。

| 场景 | 实际结果 |
| --- | --- |
| 冷启动时 Core 停止 | /health HTTP 200；插件状态 stopped、enabled=false；新 Board 发布 HTTP 409，code=core_plugin_disabled |
| 原生直接执行 | Run `12c963126a4c4b4fbb8e25d11cfa4430` completed，output=42，execution.profile 的 harness_backend=ant3-harness，工具目录无 Board、协作消息及 Board 定时任务能力 |
| 官方 Codex ACP 直接执行 | Run `0315c19c66834ec096838caba4e79988` completed，output=17，harness_backend=ant3-acp、executor=codex、stop_reason=end_turn；事件含 execution.acp_started、execution.acp_update、execution.acp_result；Core 保持 stopped |
| 启用 Core | PUT 返回 ready，成功发布 Board 任务 `3d6b7d6541c24e1b8749bfdc05ee6c3f`，实际调用 ask_user 进入等待 |
| 有在途 Run 时停用 | PUT 返回 draining、active_executions=1，新增 Board 发布返回 409；提交真实回答 7 返回 200，原任务完成输出 17，随后 Core stopped、active_executions=0 |
| 暂停定时任务 | 定时任务 `9c42f75143ba4beea208e03e7d409a23` 已到执行时间，Core 停止后仍为 scheduled，pending_tasks=1 |
| 状态重启恢复 | 重启 daemon，Core 仍为 enabled=false / stopped，定时任务仍为 scheduled。启用后任务派发，Run `e1286122acbe40ffa5ae5a4d944d1210` 完成，output=9 |
| 无 Core 路由器配置依赖 | 使用无效 ANT3_ROUTER_PROTOCOL 和 Core 停用状态启动 daemon，/health=200 |
| 直接模式通用技能管理 | Run `6234b68853244a7c85776d7cb263cd7d` completed，实际调用 platform.skill.list 和 platform.skill.save，保存用户 Skill arithmetic-check，revision=1，Core 保持 stopped |

已停止隔离 daemon 并确认端口关闭，临时数据库、工作区和官方 ACP 安装均已移除。正式 App 数据和客户端更新留到阶段 13。

原生 workspace check、严格 Clippy、CLI build、无默认特性 check、离线 quickstart、依赖边界、能力索引检查通过。多设备 Workshop 的实际停用和恢复网络交互以及 ACP 主动权限审批仍待独立验收。阶段 10 继续处理设备连接边界。

## gpt-6.1-terra 复验

按用户指定模型，在阶段 10 开始前使用 495a5c0 构建产物、独立数据目录和端口 56700 复验。Core 初始状态 stopped，原生 Responses Provider 显式配置 `gpt-6.1-terra`，官方 Codex ACP 2.12.0 的 Preset 同样显式选择该模型。

| 执行路径 | Run | 实际结果与模型证据 |
| --- | --- | --- |
| 原生 Harness | `e4e8b5b54e484398a383e3894147cc7d` | completed，output=42；execution.model_started 的 model=gpt-6.1-terra、protocol=openai-responses |
| Codex ACP | `cab303360ed240cb90f4c84437be1ae0` | completed，output=17，stop_reason=end_turn；execution.acp_result 的 _meta.quota.model_usage 明确返回 gpt-6.1-terra |

两条直接路径均在 Core 停止状态下提交并结算。此前的在途排空、定时恢复和技能管理验收记录继续见上文。
