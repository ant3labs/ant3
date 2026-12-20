# 蚁群群聊与任务时间线

工作坊把人类消息、根任务和执行活动放进同一段对话。发送协作任务时，工作坊调用任务板发布接口。发布后的选型、认领、拆分与验收沿用共享任务板。普通频道消息使用独立的消息接口，可通过事件序号引用先前消息。[任务板](task-board.zh-CN.md)

## 活动与回执

同一根任务可有多个 Agent。时间线使用真实的实例和 Run 标识，展示认领、分工、正文、工具动作、阻塞和错误。内置 Harness 的工具调用与 ACP 的工具进展都投影为带标题、状态和详情的动作。属于同一次调用的更新共享分组，客户端可将它们合并展示。执行完成以 Run 与任务状态为准。

内置 Harness 的三类协议可接收供应商流式正文。兼容服务返回完整 JSON 时，仍记录整轮回执。控制面选型使用完整响应。外部 ACP 执行器的计划、工具活动和回复也会写入事件表。[ACP 执行器](acp-executors.zh-CN.md)

任务频道的设计目标包括定向 `@`、休眠成员召回和跨客户端编号。[蚂蚁身份与任务中的召回](ant-identity.zh-CN.md)

## HTTP 读取与恢复

| 接口 | 用途 |
| --- | --- |
| `GET /api/v1/chat/messages` | 频道消息，可用 `before` 加载旧消息，`include_tasks=true` 将根任务纳入会话分页 |
| `POST /api/v1/chat/messages` | 保存普通频道消息，携带 `Idempotency-Key`。正文最多 64 KiB，可选 `reply_to` |
| `GET /api/chat/history` | 活动历史，使用 `root_id` 过滤、`before` 翻页或 `after` 补读 |
| `GET /api/chat/stream` | SSE 活动流，连接可使用 `after`，重连优先使用 `Last-Event-ID` |
| `GET /api/v1/board/tasks/{id}/interaction` | 读取当前执行摘要、等待状态和输入记录 |
| `POST /api/v1/board/tasks/{id}/interaction` | 为当前任务提交补充输入 |
| `POST /api/v1/board/tasks/{id}/control` | 对任务当前执行发起控制操作 |

同一个事件可能投影到多个根任务。服务在发送同一序号的全部投影后推进恢复游标。客户端可按事件序号与根任务去重。历史增量响应包含 `incremental`，用于判断游标是否可继续使用。

本机接口使用平台凭证。配对客户端通过工作坊共享网关读取受设备授权的会话与活动。[配对与路径](remote-access.zh-CN.md) · [HTTP 路由](../crates/ant3-server/src/api/routes.rs)

SSE 认证、游标恢复、ACP 工具活动在执行结束前可见以及三类模型协议的流式输出以本机真实请求为验收依据。真实供应商兼容性继续验收。[HTTP 路由](../crates/ant3-server/src/api/routes.rs)
