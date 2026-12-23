# 阶段 5：ACP 统一接入

状态：**运行验收完成，session 恢复、Board 交互控制和执行器拒绝 `session/load` 时的 Board 失败结算均有真实证据**

本阶段把外部 Codex、Claude Code、Gemini CLI 等 ACP Agent 作为 Harness 插件接入。Worker 保留运行调度、授权工具、工作区和 Storage 资源，ACP 插件负责 ACP v1 stdio 会话、JSON-RPC 帧、模型选择、会话句柄、取消、权限请求和执行时间线。

## 目标落点

```text
plugins/harnesses/
├── ant3-harness/       # 原生单 Agent Harness
└── ant3-acp/           # ACP Client / 外部 Agent Harness 适配器
```

`ant3-harness` 和 `ant3-acp` 都直接实现 `ant3-plugin-api::harness::HarnessBackend`。`ant3-acp` 只依赖公共 Harness 契约、`ant3-mcp` 的只读 MCP Bridge，以及自己的 ACP 传输实现，不依赖内置 Harness。审批、时间线、工作区和执行配置通过 `AcpHost` 注入，因此插件不再依赖 Platform 或 Worker。

## 已完成的迁移

| 内容 | 新位置 | 责任 |
| --- | --- | --- |
| `AcpExecutors`、`AcpSource`、`SelectedRequest` | `plugins/harnesses/ant3-acp/src/lib.rs` | 执行器注册、快照、选择与 Harness 工具入口 |
| ACP stdio JSON-RPC | `plugins/harnesses/ant3-acp/src/transport.rs` | `initialize`、认证、`session/new`、`session/load`、`session/prompt`、配置模型、取消和权限请求 |
| 活动时间线 | `plugins/harnesses/ant3-acp/src/timeline.rs` | ACP update、文本增量、请求、结果和失败事件 |
| 外部环境 MCP | `crates/ant3-worker/src/acp_host.rs` | Host 将已授权的目录索引和导入历史以 MCP Bridge 提供给外部 Agent |
| 工作区变更跟踪 | `crates/ant3-worker/src/acp_host.rs` + `crates/ant3-worker/src/workspaces/changes.rs` | Host 注入 ACP 会话声明的文件变更和临时目录 |
| 子进程组回收 | `plugins/harnesses/ant3-acp/src/process.rs` | Unix process group 与 Windows Job Object 的生命周期 |

Worker 现在通过 `ant3_acp::AcpHarnessBackend` 实现统一的 `HarnessBackend`。`AcpExecutors`、`AcpSource` 和 `approve` 仍由 Worker 用于注册、路由和授权。原 `crates/ant3-worker/src/acp/` 已删除，ACP 专用常量也从 Worker limits 移除。原生 Harness 主动委派外部 ACP 的工具已移除，外部 ACP 只作为用户选择的整次 Run Harness 后端存在。

## 统一执行路径

```mermaid
flowchart LR
    W[ant3-worker\nRun 调度 / 授权 / Store] --> H{Harness 选择}
    H --> API[ant3-plugin-api\nHarnessBackend 契约]
    API --> N[ant3-harness\nNativeHarnessBackend]
    API --> A[ant3-acp\nAcpHarnessBackend]
    A --> P[外部 ACP Agent\nCodex / Claude Code / Gemini CLI]
    A --> B[ant3-mcp\n只读 MCP Bridge]
    A --> T[AcpHost 注入\n审批 / 事件 / 工作区变更]
    N --> S[SessionStore]
    P --> R[统一 Run 回执]
    N --> R
    R --> W
    style N fill:#eaf5f0,stroke:#137464
    style A fill:#fff3e8,stroke:#b55c2e
    style P fill:#eef4f8,stroke:#366489
```

Ant³ 作为 ACP Client 时，插件驱动外部执行器。需要向外部执行器提供已授权的只读宿主能力时，插件启动 MCP Bridge 并把 Bridge 地址交给 ACP Agent。MCP 仍是能力暴露和服务集成协议，ACP 仍是 Agent 会话协议。

## 当前边界

- ACP 插件不领取 Run Lease、不创建实例、不提交业务状态，也不直接访问 SQLite。
- 外部进程使用当前 daemon 用户和显式继承的环境变量，工作区与临时目录由插件注入。
- `ant3-worker` 继续负责把 `Store`、工作区路径、Preset 选择和审批模式传入插件，并通过同一个 `HarnessRequest` 调用原生与 ACP 后端。
- ACP 的工作区跟踪和上下文 MCP 装配已经改为 Host 注入。`ant3-acp` 只依赖 `AcpHost`、`AcpContextProvider`、`AcpWorkspaceProvider` 和 `AcpWorkspaceChange`，不再包含 `colony_memory.rs` 或 `workspace/changes.rs`。Worker 在 [acp_host.rs](../../crates/ant3-worker/src/acp_host.rs) 中把 Storage-backed 工作区变更跟踪、目录索引、导入历史和 MCP Bridge 装配成 Provider，再传给 ACP Harness。

## 真实 daemon 验收记录

本轮使用独立 `/tmp/ant3-stage5-acp` 数据目录启动 daemon，监听 `127.0.0.1:7455`。外部 Codex 场景使用官方 `@agentclientprotocol/codex-acp@2.12.0`，模型配置为 `gpt-6.1-terra`。权限审批场景使用临时 ACP v1 适配器主动发送 `session/request_permission`，只用于验证 Ant³ 的审批回调链路。

| 检查项 | 结果 | 证据 |
| --- | --- | --- |
| daemon 健康 | 通过 | `GET /health` 返回 `200` 和 `{"status":"ok","product":"Ant³","stage":"kernel-preview"}` |
| 全新数据库 Board 回执 | 通过 | Board 发布返回 `201`，任务读取返回 `200`，`storage_sqlite_1` 未复现 |
| Board ACP 执行 | 通过 | Task `b95e5f412c414897ac16eb0161527fa5`，Run `6395a81a72ca402fac0eb6601a6c7003`，报告含 `harness_backend=ant3-acp`、`executor=codex`、`output=ACP_BOARD_OK`、`stop_reason=end_turn` |
| Board ACP Timeline | 通过 | 同一 Run 的事件包含 `execution.acp_started`、`execution.acp_update`、`execution.text_delta`、`execution.acp_result`、`execution.text_end` 和 `run.settled` |
| ACP 权限审批允许 | 通过 | Task `788f8b4094574cceb062d991b7aecabb`，Run `494402503c274dc88f15a9368471fc26`。事件依次包含 `execution.acp_request`、`run.question`、`run.approval_decided(allowed=true)`、`execution.acp_result` 和 `execution.text_end`，最终输出为 `MOCK_PERMISSION_ALLOWED` |
| ACP 取消 | 通过 | Task `67b06991f1334155a968bf57083264c7`，Run `fe174f4c6eb54a919d61489b242c7e7a`。取消接口返回 `200`，Run 和 Task 最终为 `cancelled`，报告错误码为 `cancelled` |
| ACP 启动失败结算 | 通过 | 失败注入使用已注册但退出的 `bad-acp`。Run `9a3dc10373bc4e6291176532f5c92b8d` 事件含 `execution.acp_failed(error=acp_disconnected)` 和 `run.settled(state=failed)`，随后 Board 按现有策略记录 `settle_unknown` 并重排任务 |
| ACP 失败后的实例处理 | 通过 | 失败 Run 的实例随后出现 `instance.transitioned(from=ready,to=terminated,reason=drain)`。当前 Board 失败策略会重排任务并新建实例，未把失败执行继续留在原实例上 |
| ACP 失败时间线保留 | 通过 | 失败 Run 保留 `execution.profile`、`execution.acp_started`、`execution.acp_failed`、`run.settled` 和 Board 重排事件 |

`task()` 投影问题已经在当前 `main` 基线关闭。阶段 5 的 Board ACP 执行、权限审批、Timeline 游标、取消和启动失败结算现在都有真实 daemon 证据。

本轮在 `/tmp/ant3-stage5-acp` 的真实 daemon 上又验证了 direct ACP session。Run `59ee371fc1e94fca80b8afe3fccbdafc` 首次创建 session 并返回 `FALLBACK_ONE`，同一 daemon 的 Run `1d9a51aa0b044dcbbb03753f4cea168c` 复用相同 session 句柄并返回 `FALLBACK_TWO`。daemon 重启后，Run `259f658427be4c6b9c7c7300874a65dd` 在 `session/load` 不兼容时创建新 session，使用 checkpoint 中的历史摘要继续执行并返回 `FALLBACK_THREE`，报告标记 `session_recreated=true`。当前 Codex ACP 已通过同 daemon 跨 Run 和重启后的可审计恢复回退。

Board ACP 的暂停和恢复也已在隔离 daemon 上完成。Task `53b76a4e6a7648a1af02a856b7d82da2`、Run `baa029a850444fcdbe2d1b5e9802c8b2` 先收到 `run.pause_requested`，第一轮 ACP 返回 `stopReason=cancelled` 后产生 `run.paused`，随后 `run.resume_requested`、`run.resumed(resume_count=1)` 和第二轮 `execution.acp_started` 依次出现，最终返回 `PAUSE_RESUME_OK` 并写入 `run.settled(state=completed)`。

## 2026-12-23 重新验收

本次按同一实例和同一 `/tmp/ant3-stage5-acp` 数据目录重新启动 daemon，监听 `127.0.0.1:7461`。使用隔离 fake ACP executor 验证协议和 checkpoint 行为，`GET /health` 返回 `200`、`status=ok`。

| 场景 | 证据 |
| --- | --- |
| 同一实例跨 Run | 实例 `fdf2592d36f9477a9b631629275731d3` 的 Run `dfc83940ed4149cbaec063345d7e1611` 返回 `CROSS_RUN_ONE`，Run `12431c9e3c3049fea4a1d0fb381a4858` 返回 `CROSS_RUN_TWO`，两次报告共用 `session_id=62a427ae-60df-431f-8df9-50af1ba0cafc` |
| Board 暂停恢复 | Task `dc801154d9e84e9d828521b1a575a581`、Run `cc7177b08b8747a08d31257bcd4e67f9` 记录 `run.pause_requested`、`run.paused`、`run.resume_requested`、`run.resumed(resume_count=1)`，第二轮返回 `PAUSE_RESUME_OK` 并完成结算 |
| daemon 重启后 `session/load` | 重启同一 daemon 后，Run `0019ab7beeab4bc8ae43f07ef53d84f1` 返回 `RESTART_THREE`，报告仍为 `session_id=62a427ae-60df-431f-8df9-50af1ba0cafc`，`session_recreated=false`，说明 checkpoint 句柄被读取并成功恢复 |

隔离 daemon 已停止，`/tmp/ant3-stage5-acp` 已在验收结束后删除。

## 2026-12-23 再验收（独立端口 7471）

按同一数据目录重新创建 `/tmp/ant3-stage5-acp`，启动隔离 daemon 监听 `127.0.0.1:7471`，注册临时 stdio ACP executor `fake-acp`，完成后停止 daemon 并删除目录。`GET /health` 返回 `200`、`status=ok`、`product=Ant³`、`stage=kernel-preview`。

| 场景 | 证据 |
| --- | --- |
| 同一实例跨 Run | 实例 `dea037ab477645c994da8f513729b1c9` 的 Direct Run `bd7d844389f74ee5a7f58b8181748a29` 返回 `CROSS_RUN_ONE`，Run `cfc5fb85f8e04c02ad32676cb0d279bb` 返回 `CROSS_RUN_TWO`，两次报告共用 `session_id=38c9b807-0b7d-4f74-9715-8862995e0044`，均为 `session_recreated=false`。 |
| daemon 重启后的 `session/load` | 停止并重新启动同一数据目录两次后，Run `b9d533cccdc64062a1e0b4fd0e4867ec` 返回 `RESTART_THREE`，仍复用 `session_id=38c9b807-0b7d-4f74-9715-8862995e0044`，`session_recreated=false`。 |
| Board ACP 暂停恢复 | Task `16ba0f2677794a199445cd52ddf25546`、Run `48c997699f954fb0bf90d25628bbc9e6` 记录 `run.pause_requested`、`execution.acp_result(stopReason=cancelled)`、`run.paused`、`run.resume_requested`、`run.resumed(resume_count=1)`，第二轮返回 `PAUSE_RESUME_OK`，最终 `run.settled(state=completed)`。 |
| Board 恢复失败结算 | Task `60569c73cac549b88e8cdd1d3a2b184f`、Run `e82cc814502e45afa9ef9d8de930b5f2` 使用一次性 ACP executor。首轮暂停后重启 daemon，恢复阶段的 `session/load` 和回退 `session/new` 均被执行器拒绝。事件含 `run.resume_requested`、`run.resumed(resume_count=1)`、`execution.acp_started`、`execution.acp_failed(error=acp_remote_error)` 和 `run.settled(state=failed)`，Run report 为 `acp_remote_error`。控制面随后将任务重新置为 `pending`，保留重试语义。 |

本轮验收使用隔离 fake ACP executor 验证宿主的协议和持久化路径，不能替代官方供应商 ACP 的模型质量验收。跨 Run、daemon 重启 `session/load`、Board 暂停恢复和执行器拒绝 `session/load` 时的 Board 失败结算均已通过，临时 daemon 和数据目录均已清理。

## 当前阶段 5 剩余问题

### 1. 跨 Run ACP session 恢复

当前 `AcpHarnessBackend::capabilities()` 已声明：

```json
{"session_resume":true}
```

ACP session 句柄和最近 16 轮 prompt/response 摘要现在按 executor 写入通用 Harness Session checkpoint。下一次 Run 会从 checkpoint 读取句柄，同一 daemon 优先复用保持存活的 ACP 子进程。daemon 重启后先尝试 `session/load`，外部执行器不支持时新建 session，并把已保存摘要作为恢复上下文注入。报告保留 `session_recreated=true`，新协议 session ID 也会回写 checkpoint。Worker 在 `resume_count > 0` 时继续使用原先选择的 ACP 后端。

### 2. 权限拒绝分支

本轮已用临时 ACP executor 真实触发 `session/request_permission` 的拒绝路径。Run `1343f31b3d914f5ebde5f88205afd4d7` 保留 `execution.acp_request` 和 `execution.acp_result`，输出为 `REJECTED_PERMISSION`，最终 Run 正常 completed。Board approval callback 的 `allow_once` 证据仍见阶段 5 上方记录。

Board 权限拒绝使用 Task `90f3c6ce838a4de28aa9cf4202cbc6bf`、Run `00aa4fc4cf61440988d6342e33f5661b` 复验。事件包含 `execution.acp_request`、`run.question`、`run.approval_closed`、`execution.acp_result` 和 `run.settled`，最终输出为 `REJECTED_PERMISSION`。本次 Worker 权限策略为 `ask`，ACP 拒绝选项由宿主自动关闭，因而没有单独的 `run.approval_decided(allowed=false)` 事件。

## 已通过的检查

cargo check --locked --workspace --all-targets
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo run --locked --example quickstart --offline
python3 .github/scripts/check-boundaries.py
python3 .github/scripts/render-progress.py --check
git diff --check

quickstart：

Ant³: 4 characters.
Duplicate delivery reused the settled run: true

边界检查：

Workspace dependency boundaries PASS

阶段 6 整理工具目录时，已将路由器的执行器可用性输入改为注册 ACP 执行器 ID 集合，解除原先对委派工具参数 schema 的依赖。

## 下一步

1. 将本次重新验收的 Run、Task 和 session 句柄同步到阶段 14 Runtime 矩阵。
2. 继续补齐外部 MCP Server 导入、写入型 MCP 实际执行和设备连接矩阵。
