# 蚁群群聊与任务时间线

工作坊是可以持续多轮的独立会话。Agent 根据当前消息与此前对话判断是否需要协作，需要时在原会话生成可编辑的 OpenUI 提案。原生客户端在用户确认后调用内核创建协作任务。HTTP 接口校验协作已启用及来源为已完成的工作坊轮次，不要求原回复含 OpenUI。发布后的选型、认领、拆分与验收沿用共享任务板。客户端可以在同一条时间线展示工作坊消息和任务入口。[任务板](task-board.zh-CN.md)

文字、图片和文件都随对话消息发送。Agent 可以在本轮读取附件，用户可从历史消息打开原件。确认创建协作任务或调用 `workshop.background_task` 派发后台任务时，该轮附件随任务一起提交。`workshop.background_task` 是工作坊主对话的内建能力：Worker 负责按工作坊轮次装配与幂等键生成，Platform 复用任务板发布流程，Storage 原子写入任务、来源关联与幂等回执；即使关闭多蚂蚁协作，工作坊主对话仍可通过该入口把耗时任务转入后台独立并发执行，前台立即释放继续对话。

## 工作坊存储与任务来源

| `ant3.db` 中的记录 | 用途 |
| --- | --- |
| `workshop_turns` | 一条用户消息对应一个工作坊 Run。保留用户消息的时间线序号，历史读取从 Run 投影状态和回复。 |
| `workshop_sessions`、`workshop_session_events` | 保存工作坊 Agent 的 Harness 会话头、修订号和续聊事件。工作坊接受首轮消息时登记会话归属，后续读写和恢复沿用 Harness 的修订与租约约束。 |
| `workshop_task_origins` | 记录工作坊来源任务（用户确认的协作提案，或工作坊主对话内建 `workshop.background_task` 派发的后台任务）与来源轮次。任务、附件继承、来源引用与幂等回执在同一事务提交。任务响应的 `workshop_origin` 提供用户轮次的 `seq` 和回复的 `run_id`。客户端用 `run_id` 关联原回复。 |

任务自己的会话仍用 `session_headers`、`session_events`，任务跟进走任务和实例的时间线。工作坊读取时按原公开事件序号合并消息与任务入口，消息正文从 `workshop_turns` 读取。普通频道消息、对设备同步的消息与任务回执继续通过原频道投影读取。

工作坊主会话的身份独立于模型选择。切换模型服务或模型后，下一轮沿用原实例、会话修订和历史消息。内核把此前轮次按通用格式交给新模型，保留用户消息、回复正文、工具调用和结果，过滤旧模型专属的续接状态与推理字段。再次切回时也从最新一轮交接。原始检查点和旧请求记录继续保留，已执行的工具沿用原回执。

工作坊表与任务来源由 [schema.sql](../crates/ant3-storage/migrations/sqlite/schema.sql) 直接创建。现有第 64 版数据库原地使用，保留消息序号和 Run ID。打开或恢复其他版本会返回 `database_version_unsupported`。

概念边界：`workshop_turns`、`workshop_sessions`、`workshop_task_origins` 与 `/api/v1/chat/workshop*` 属于本机主聊天「工作坊会话」；`/api/v1/workshop*`、`workshop_members`、`workshop_knowledge` 属于多设备共享网络层，两者彼此独立。`/api/chat/stream` 与 `/api/chat/history`（未指定 `root_id` 时）同时投影协作任务与工作坊主会话的实时文本和工具活动，其中工作坊主会话活动的 `root_id` 为 `null`。

## 活动与回执

同一根任务可有多个 Agent。时间线使用真实的实例和 Run 标识，展示认领、分工、正文、工具动作、阻塞和错误。内置 Harness 的工具调用投影为带标题、状态和详情的动作；开发中的 ACP 适配器也实现了工具活动投影。属于同一次调用的更新共享分组，客户端可将它们合并展示。执行完成以 Run 与任务状态为准。

内置 Harness 的三类协议可接收供应商流式正文。兼容服务返回完整 JSON 时，仍记录整轮回执。控制面选型使用完整响应。ACP 适配器的计划、工具活动与回复投影属于暂停前设计，不是当前可用入口。[ACP 执行器](acp-executors.zh-CN.md)

任务频道的设计目标包括定向 `@`、休眠成员召回和跨客户端编号。[蚂蚁身份与任务中的召回](ant-identity.zh-CN.md)

## HTTP 读取与恢复

| 接口 | 用途 |
| --- | --- |
| `POST /api/v1/chat/workshop` | 通过 `Idempotency-Key` 发送主会话文字，复用工作坊长驻 Harness 会话 |
| `POST /api/v1/chat/workshop/with-attachments` | 主会话 multipart 上传，`workshop` 字段为包含 `text` 的 JSON，每个文件使用一个 `attachment` 字段。重试复用相同的幂等键、文字和附件 |
| `GET /api/v1/chat/workshop/attachments/{seq}?attachment=0` | 按原消息序号和从零开始的位置读取文件 |
| `POST /api/v1/chat/workshop/confirm` | 提交工作坊回复的 `run_id` 和用户确认后的 `text`，携带该轮附件与最近工作坊上下文创建协作任务。相同回复和内容重试返回原任务 |
| `POST /api/v1/chat/workshop/runs/{run}/cancel` | 停止指定工作坊回复。排队或等待的轮次立即取消，执行中的轮次收到停止信号后结算 |
| `POST /api/v1/chat/workshop/runs/{run}/steer` | 为指定工作坊 Run 补充输入，JSON 为 `{"text":"…"}`，须带 `Idempotency-Key` |
| `POST /api/v1/chat/workshop/runs/{run}/promote` | 将指定的排队轮次转为另一个工作坊 Run 的补充输入，JSON 为 `{"target_run_id":"…"}`，须带 `Idempotency-Key` |
| `GET /api/v1/chat/messages` | 频道消息，可用 `before` 加载旧消息，`include_tasks=true` 将根任务纳入会话分页 |
| `POST /api/v1/chat/messages` | 保存普通频道消息，携带 `Idempotency-Key`。正文最多 64 KiB，可选 `reply_to` |
| `GET /api/chat/history` | 活动历史，使用 `root_id` 过滤、`before` 翻页或 `after` 补读 |
| `GET /api/chat/stream` | SSE 活动流，连接可使用 `after`，重连优先使用 `Last-Event-ID` |
| `GET /api/v1/board/tasks/{id}/interaction` | 读取当前执行摘要、等待状态和输入记录 |
| `POST /api/v1/board/tasks/{id}/interaction` | 为当前任务提交补充输入 |
| `POST /api/v1/board/tasks/{id}/control` | 对任务当前执行发起控制操作 |

同一个事件可能投影到多个根任务。服务在发送同一序号的全部投影后推进恢复游标。客户端可按事件序号与根任务去重。历史增量响应包含 `incremental`，用于判断游标是否可继续使用。

本机接口使用平台凭证。配对客户端通过工作坊共享网关读取受设备授权的会话与活动。[配对与路径](remote-access.zh-CN.md) · [HTTP 路由](../crates/ant3-server/src/api/routes.rs)

通过本机真实请求复验 SSE 认证、游标恢复和三类模型协议的流式输出。ACP 执行结束前的工具活动可见性，待恢复迭代后复验。真实供应商兼容性继续验收。[HTTP 路由](../crates/ant3-server/src/api/routes.rs)
