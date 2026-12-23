# 阶段 14 · Runtime 验收矩阵

本矩阵汇总当前 `main` 的真实 daemon 验收记录。每一行都保留入口、响应、回执或事件证据。旧阶段记录的 Run ID 仍然对应已提交的源码基线，当前 ACP 场景使用阶段 5 的最新隔离 daemon 结果。

| 场景 | 入口 | 结果 | 证据 |
| --- | --- | --- | --- |
| daemon 健康 | `GET /health` | 通过 | 返回 `200`、`status=ok`、`product=Ant³`、`stage=kernel-preview` |
| Native Direct Run | HTTP Direct Run | 通过 | 阶段 9 Run `12c963126a4c4b4fbb8e25d11cfa4430` completed，`harness_backend=ant3-harness`，输出 `42` |
| ACP Direct Run（2026-12-23 隔离 daemon） | `POST /api/v1/direct/runs` + `agent_only=true` + `codex` executor | 通过 | 隔离端口 `51239`，实例 `cb1ff880544f4c449c1163b34f7f09f3`，Run `f0fa1f1c3f1b4fa8afc5217e19389802` 使用官方 `@agentclientprotocol/codex-acp@2.12.0` 完成，报告为 `executor=codex`、`harness_backend=ant3-acp`、`stop_reason=end_turn`、`session_recreated=false`，输出 `ACP_DEPENDENCY_SMOKE`。事件依次含 `execution.profile`、`execution.acp_started`、`execution.acp_result`、`execution.text_end` 和 `run.settled(state=completed)`，ACP 返回的模型为 `gpt-6.3-astra` |
| ACP Direct Run 取消（2026-12-23 隔离 daemon） | `POST /api/v1/runs/{id}/cancel` + 运行中的 ACP executor | 修复前复验通过，首次竞态失败 | 隔离端口 `51240`，实例 `5ce682f080df45d297fd4e1d2909221b`，Run `e74fecdc3e08438b96921e3c09135c99` 在执行器运行 `sleep 30` 时收到取消。第一次请求处于 queued → running 竞态时返回 `500 storage_column_type`，重试立即返回 `200` 和 `cancel_requested=true`，最终事件含 `run.cancel_requested`、`execution.acp_result(stopReason=cancelled)`、`execution.acp_failed(error=cancelled)` 和 `run.settled(state=cancelled)`。该问题已由后续 `report_tx` NULL 修复覆盖，ACP 回执模型为 `gpt-6.3-astra` |
| ACP 取消 queued 回归修复（2026-12-23） | queued Direct Run + `POST /api/v1/runs/{id}/cancel` | 通过 | 修复 `runs::report_tx` 对 NULL report 的读取后，隔离端口 `51242` 的 Run `9776a532e11e42e08fe8a3f3a21bc2a0` 在请求前为 `queued`，取消接口返回 `200`、`state=running`、`cancel_requested=true`，随后最终结算为 `cancelled`。同一端口的运行中 ACP Run `d696bd1073a843659b13f75f6b2b08ef` 取消也返回 `200` 并结算为 `cancelled` |
| Core Run | Board / Core Orchestrator | 通过 | 阶段 10 Task `a6282a76e0b54dcb8c297d7f323975fe`，Run `a66bd159f2f6443398738068ba03adb4` completed，输出 `13`，事件含 `execution.model_started` |
| Core 工具编排 | Board / Core tool | 通过 | 阶段 8 Run `04bbacb4a25b41fe91488cf5393bf286` 使用 `platform.board.progress`，输出 `17`，Task 与 Run 均 completed |
| ACP Board Run | Board HTTP + 官方 Codex ACP | 通过 | Task `b95e5f412c414897ac16eb0161527fa5`，Run `6395a81a72ca402fac0eb6601a6c7003`，输出 `ACP_BOARD_OK`，`stop_reason=end_turn` |
| ACP 权限审批 | Board approval callback | 通过 | Run `494402503c274dc88f15a936847f4c26` 的事件含 `execution.acp_request`、`run.question`、`run.approval_decided` 和 ACP 回执 |
| ACP 权限拒绝 | Direct Run + 临时 ACP executor | 通过 | Run `1343f31b3d914f5ebde5f88205afd4d7` 记录 `execution.acp_request(session/request_permission)`、`execution.acp_result(stopReason=end_turn)`、输出 `REJECTED_PERMISSION` 并正常 completed |
| ACP Board 权限拒绝 | Board Run + `ApprovalMode::Ask` | 通过拒绝分支 | Task `90f3c6ce838a4de28aa9cf4202cbc6bf`、Run `00aa4fc4cf61440988d6342e33f5661b` 记录 `execution.acp_request`、`run.question`、`run.approval_closed`、`execution.acp_result` 和 `run.settled`，输出 `REJECTED_PERMISSION`。本次策略自动关闭拒绝选项，没有生成 `run.approval_decided(allowed=false)` |
| ACP Board 结构化审查 | Board Run + ACP audit executor | 通过 | Task `d0172e03603d426f99beb61779498710`、执行 Run `5703169f02d44c02a3632a68098bfa51` 完成，审查 Run `a68400928c5f465dae3277f2e2da2f2c` 返回结构化 verdict `status=passed`，事件包含 `board.audit_verdict_submitted(status=passed)` 和 `board.audit_settled(state=passed)` |
| 官方 Codex ACP Board 审查 | Board Run + `@agentclientprotocol/codex-acp@2.12.0` | 通过 | Task `49eec805a0674543816a8cb5c2ba1d91`、执行 Run `7043d8175ac24fbd892db03a63e339b6` 使用模型 `gpt-6.3-astra` 返回 `OFFICIAL_ACP_OK`，审查 Run `d9a522a561c74ae289422da490339ad7` 返回结构化 `status=passed`，事件含 `board.audit_verdict_submitted(status=passed)` 和 `board.audit_settled(state=passed)` |
| ACP 取消 | `POST /api/v1/runs/{id}/cancel` | 通过 | Run `fe174f4c6eb54a919d61489b242c7e7a` 返回 `200`，最终 Run/Task 为 `cancelled` |
| ACP 失败结算 | 已注册但退出的 ACP executor | 通过 | Run `9a3dc10373bc4e6291176532f5c92b8d` 记录 `execution.acp_failed(acp_disconnected)`、`run.settled(failed)` 和 Board 重排 |
| ACP 同 daemon 跨 Run 续接 | 两次 Direct Run，共享 ACP executor | 通过 | Run `59ee371fc1e94fca80b8afe3fccbdafc` 与 `1d9a51aa0b044dcbbb03753f4cea168c` 返回 `FALLBACK_ONE`、`FALLBACK_TWO`，两次报告复用同一 ACP session 句柄 |
| ACP 同 daemon 跨 Run 续接（2026-12-23 复验） | 同一实例的两次 Direct Run | 通过 | 实例 `fdf2592d36f9477a9b631629275731d3` 的 Run `dfc83940ed4149cbaec063345d7e1611` 与 `12431c9e3c3049fea4a1d0fb381a4858` 返回 `CROSS_RUN_ONE`、`CROSS_RUN_TWO`，两次报告复用 `session_id=62a427ae-60df-431f-8df9-50af1ba0cafc` |
| ACP daemon 重启恢复 | 重启后 Direct Run | 通过回退恢复 | Run `259f658427be4c6b9c7c7300874a65dd` 返回 `FALLBACK_THREE`，报告标记 `session_recreated=true`。Codex ACP 不接受 `session/load`，宿主使用 checkpoint 历史摘要新建 session 继续执行 |
| ACP daemon 重启 `session/load`（2026-12-23 复验） | 同一数据目录重启后 Direct Run | 通过 | Run `0019ab7beeab4bc8ae43f07ef53d84f1` 返回 `RESTART_THREE`，报告复用 `session_id=62a427ae-60df-431f-8df9-50af1ba0cafc` 且 `session_recreated=false` |
| ACP Board 暂停恢复 | Board control pause/resume | 通过 | Task `53b76a4e6a7648a1af02a856b7d82da2`、Run `baa029a850444fcdbe2d1b5e9802c8b2` 事件依次包含 `run.pause_requested`、`execution.acp_result(stopReason=cancelled)`、`run.paused`、`run.resume_requested`、`run.resumed(resume_count=1)`、第二轮 `execution.acp_started` 和 `run.settled(state=completed)`，最终输出 `PAUSE_RESUME_OK` |
| ACP Board 暂停恢复（2026-12-23 复验） | Board control pause/resume | 通过 | Task `dc801154d9e84e9d828521b1a575a581`、Run `cc7177b08b8747a08d31257bcd4e67f9` 记录暂停、恢复和第二轮 ACP 结算，最终输出 `PAUSE_RESUME_OK` |
| ACP 同 daemon 跨 Run 续接（独立端口 7471 再验收） | 同一实例的两次 Direct Run | 通过 | 实例 `dea037ab477645c994da8f513729b1c9` 的 Run `bd7d844389f74ee5a7f58b8181748a29` 与 `cfc5fb85f8e04c02ad32676cb0d279bb` 返回 `CROSS_RUN_ONE`、`CROSS_RUN_TWO`，两次报告共用 `session_id=38c9b807-0b7d-4f74-9715-8862995e0044`，`session_recreated=false` |
| ACP daemon 重启 `session/load`（独立端口 7471 再验收） | 同一数据目录重启后 Direct Run | 通过 | Run `b9d533cccdc64062a1e0b4fd0e4867ec` 返回 `RESTART_THREE`，报告复用 `session_id=38c9b807-0b7d-4f74-9715-8862995e0044` 且 `session_recreated=false` |
| ACP Board 暂停恢复（独立端口 7471 再验收） | Board control pause/resume | 通过 | Task `16ba0f2677794a199445cd52ddf25546`、Run `48c997699f954fb0bf90d25628bbc9e6` 事件依次包含 `run.pause_requested`、`execution.acp_result(stopReason=cancelled)`、`run.paused`、`run.resume_requested`、`run.resumed(resume_count=1)`、第二轮 `execution.acp_result(stopReason=end_turn)` 和 `run.settled(state=completed)`，输出 `PAUSE_RESUME_OK` |
| ACP Board `session/load` 拒绝后的失败结算（2026-12-23） | Board pause → daemon restart → resume + executor rejects `session/load` and fallback `session/new` | 通过 | 隔离端口 `51245`，Task `60569c73cac549b88e8cdd1d3a2b184f`、Run `e82cc814502e45afa9ef9d8de930b5f2`。首轮事件含 `run.pause_requested`、`execution.acp_result(stopReason=cancelled)`、`run.paused`。重启后恢复事件含 `run.resume_requested`、`run.resumed(resume_count=1)`、`execution.acp_started`、`execution.acp_failed(error=acp_remote_error)` 和 `run.settled(state=failed)`，Run report 为 `acp_remote_error`。控制面将任务重新置为 `pending` 以保留重试语义。 |
| CLI | `ant3 board publish`、`ant3 board show` | 通过 | 阶段 11 CLI 发布返回任务，任务最终 completed，重复幂等请求复用同一任务 |
| MCP stdio | `ant3 mcp serve --transport stdio` | 通过 | 当前 `main` 的 initialize 返回 MCP `2026-07-28`，`tools/list` 返回只读工具目录，入口复用本机 HTTP 和 token |
| 外部 MCP Server 导入 | `ExternalMcpPlugin::connect` + stdio Server | 通过 | 隔离 fake MCP Server 完成 `server/discover`、`tools/list` 和 `tools/call`。Ant³ 导入工具 `mcp.external.fake.echo_remote`，调用返回 `{"remote":true,"echo":"hello"}` |
| MCP 写权限 | `--allow-write` | 状态变更和 ACP 执行通过，审查格式待补 | 隔离 daemon `7462` 上 `tools/call(instances_action)` 成功把实例 `58e4ad07f1234b8f941cde29c27bfc22` 从 `ready` 变为 `terminated`。隔离 daemon `7463` 上 `tools/call(board_publish)` 返回 Task `9edf90c5889143d6a714ef3e9d1245df`，Run `174d3468d2c347b7a00667ebd00e0eea` 通过 `mcp-board` ACP 返回 `MCP_BOARD_EXECUTED`，事件含 `execution.acp_started`、`execution.acp_result`、`execution.text_end` 和 `run.settled(completed)`。fake ACP 没有返回审查器要求的结构化 verdict，随后 audit Run 以 `audit_run_incomplete` 结束 |
| Link / Gateway | 配对、Worker Connector、共享 Gateway | 通过 | 阶段 10 普通设备 Board 查询 `200`，Worker-only 端点按权限返回 `403`，撤销后 session 返回 `401` |
| SSH transport（2026-12-23） | OpenSSH 正向隧道 + 反向 relay + Worker join | 正反向通过 | 隔离 daemon 使用 sharing listener 和 SSH 反向 relay，远端共享身份端点返回有效 `host_id`。Worker 通过 SSH 路由 join 成功，`worker status` 返回 `session=accepted` 和同一候选路由。停止 daemon 后 relay 连接关闭。设备网络切换仍待验收 |
| SSH 候选路由 failover（2026-12-23） | Worker invitation with unavailable route followed by working SSH route | 通过 | 邀请中的第一条 SSH 路由不可用，第二条路由由反向 relay 提供。Worker join 成功，`worker status` 返回 `session=accepted` 和完整候选路由列表。该证据覆盖连接建立时的路由切换，活动连接中的网络切换仍待验收 |
| 多设备分布式协作 | `ant3-distributed` | 开发中 | 契约 crate 已隔离，未进入 Core、Platform、Worker、Server 或 Link 默认依赖，生产 Workshop 尚未接入 |

## 当前缺口

- MCP 的只读 stdio 入口、外部 MCP Server 导入、`--allow-write` 的实例状态变更、Board ACP 执行和官方 Codex ACP 审查已经在当前 `main` 复核。
- 设备连接的 HTTP Gateway、配对、撤销、Worker Connector、SSH 正反向隧道和候选路由 failover 已有真实证据。活动连接中的设备网络切换、多设备运行和跨设备 Workshop 仍未完成。
- ACP 跨 Run、daemon 重启、Board 暂停恢复、Board 权限拒绝，以及执行器拒绝 `session/load` 后的 Board 失败结算均已有真实记录。失败任务回到 `pending` 是当前控制面的重试语义。
- App 接入前需要把上述矩阵的入口和回执字段固定成公开服务契约。
