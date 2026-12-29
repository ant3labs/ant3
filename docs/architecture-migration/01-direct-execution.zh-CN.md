# 阶段 1 · 无任务板的直接执行闭环

状态：**已完成**

本阶段为宿主增加一条不创建任务板、不创建蚁群成员、不调用路由器的本机直接执行路径。请求绑定一个已经就绪的实例 Profile。该 Profile 同时确定当前设备、工作区和执行配置，现有原生 Harness 或 ACP 配置由 Profile 决定。

## 新增入口

```http
POST /api/v1/direct/runs
Authorization: Bearer <token>
Idempotency-Key: <unique-key>
Content-Type: application/json

{
  "instance_id": "<ready-instance>",
  "input": "请直接完成这项工作"
}
```

响应返回 `202 Accepted`，包含 `run_id`、`instance_id`、`mode=direct` 和实例的 Preset 名称与版本。幂等键保存在现有 `commands` 表的 `direct` 作用域中，同键同内容重放原响应，改内容返回冲突。

直接执行复用现有接口读取状态和取消执行。

```http
GET  /api/v1/runs/{id}
POST /api/v1/runs/{id}/cancel
GET  /api/v1/events?after=<sequence>
```

直接执行的审批回调不依赖任务板。

```http
POST /api/v1/runs/{id}/approval
Authorization: Bearer <token>
Idempotency-Key: <unique-key>
Content-Type: application/json

{
  "id": "approval:<id>",
  "allow": true
}
```

## 内核改动

| 位置 | 改动 |
| --- | --- |
| `ant3-platform/src/scheduling/direct.rs` | 创建 direct run，校验实例状态，绑定现有 Profile，写入幂等回执和 `run.queued` 事件 |
| `ant3-platform/src/scheduling/runs.rs` | 允许本地租约领取没有 `board_members` 的 Run，任务 ID 以可选值进入 payload |
| `ant3-platform/src/scheduling/interaction.rs` | 直接 Run 可以创建审批并使用单次审批回调，任务板审批逻辑保持原状 |
| `ant3-worker/src/runner.rs` | 允许 `board_run` 为空时执行，关闭协作提示和任务板工具，保留工作区、模型、工具、取消、检查点和执行事件 |
| `ant3-server/src/api/*` | 增加 direct run 和 boardless approval HTTP 路由 |

任务板路径仍然走原有 `board_members`、路由、拆分、认领、交付和审查流程。直接路径只把一次用户请求映射为一个 Run，`run.claimed` 事件的 `task_id` 为 `null`。

## 工作坊对话和单蚁续聊

- `POST /api/v1/chat/workshop` 接收 `{"text":"…"}` 和 `Idempotency-Key`。同一个工作坊在当前 daemon 上复用持久执行实例和 Harness 会话。请求和运行在同一事务接纳，`GET /api/v1/chat/messages?include_tasks=true` 返回用户消息、运行状态与已完成回复。一次只接受一轮执行。首次发送时，最近 12 条旧消息或已完成任务的摘录作为背景导入。
- 用户可以在对话里请助手拟定协作草稿，客户端在原对话中用现有 OpenUI 卡片渲染。用户确认后，`POST /api/v1/chat/workshop/confirm` 接收 `{"run_id":"…","text":"…"}`，验证工作坊回复已完成。相同回复的重复确认复用同一个任务发布键。
- `POST /api/v1/board/tasks/{id}/ant-conversation` 接收 `{"instance_id":"…","input":"…"}` 和 `Idempotency-Key`。内核核对实例属于原任务，执行只使用这个实例的快照与已有会话。消息和回复投影到原任务的时间线。已终止实例可临时唤醒一轮，结算后回到终止态。

## 验收记录

验证使用本轮临时目录 `/tmp/ant3-stage1-direct`，daemon 端口为 `54427`。目录仅用于本次验收，未写入主工作区数据库。

| 检查项 | 结果 | 证据 |
| --- | --- | --- |
| 原生 workspace check | 通过 | `/opt/homebrew/bin/cargo check --locked --workspace --all-targets` |
| 严格 Clippy | 通过 | `cargo clippy --locked --workspace --all-targets -- -D warnings` |
| 离线 quickstart | 通过 | 输出 `Ant³: 4 characters.` 和幂等回执确认 |
| daemon 健康检查 | 通过 | `GET /health` 返回 `{"status":"ok","product":"Ant³","stage":"kernel-preview"}` |
| direct run 入队 | 通过 | 返回 `202`，`mode=direct`，获得 run ID |
| 本机 worker 领取 | 通过 | `run.claimed` 中 `remote=false`，`task_id=null` |
| 原生 Harness 执行 | 通过 | 输入 `2+2`，Run 报告 `output=4`，状态 `completed`。验收使用回环地址上的本地 OpenAI Responses mock，未调用外部模型服务 |
| 事件与回执 | 通过 | `run.queued`、`run.started`、`execution.profile`、`execution.model_started`、`execution.text_end`、`run.settled` |
| 幂等重放 | 通过 | 同一 `Idempotency-Key` 返回同一 run ID |
| 取消 | 通过 | queued Run 取消后状态为 `cancelled`，实例回到 `ready` |

## 本阶段边界

本阶段用实例 Profile 选择设备和 Harness，保持现有 Fleet 与 Preset 作为 Profile 来源。自定义 HarnessBackend、外部 ACP 的统一能力协商、工具插件契约和模型后端接口分别在后续阶段处理。工作区仍由实例绑定的宿主工作区提供，工作区选择器与设备连接层不在本阶段扩展。

下一阶段建立 Plugin API 与 Plugin Host，direct run 将保留这条稳定入口并改为从 Host 获取本次执行的能力目录。
