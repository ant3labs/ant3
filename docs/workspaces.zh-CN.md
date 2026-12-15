# 任务工作区与共享文件产物

认领后，文件、命令、浏览器和 ACP 在同一设备使用 `workspaces/task-<task_id>/`。同任务的追问、重试和换人保留工作文件。已有任务优先使用本机最近一个可用的旧实例目录，不移动或合并其他目录。独立子任务各自有目录，未认领的实例仍按实例隔离。工作区是实时文件，发布后保存的快照不随工作文件变化。

跨任务只复用已交付成果，不开放其他任务的草稿目录。见[跨轮次工作区续接](workspace-continuation.zh-CN.md)。

## 文件交接流程

1. 使用绑定 `platform.workspace@1.0.0` 的 Preset 创建两个或更多实例。
2. 研究 Agent 用 `platform.workspace.write` 写入 `research/evidence.md`。
3. 用 `platform.workspace.publish` 发布该文件，获得稳定的 `fileartifact_...` ID，并在任务输出或消息里引用这个 ID。
4. 同一个根任务 Agent 用 `platform.workspace.artifacts` 查找文件产物，用 `platform.workspace.read_artifact` 读取原文和来源状态。
5. 后续修改原工作区文件不会改变已发布的快照。汇总任务仍需返回最终文本结果，按任务板评审流程交付。

工作区工具也适用于普通独立 Run；没有共享根任务时，工具只能读取本实例发布的文件快照。本机操作者可通过 CLI 或 HTTP 查看实例文件，原生客户端成果库可读取已交付的文件。

## Preset 绑定与工具

```json
{
  "name": "file-researcher",
  "version": "1.0.0",
  "purpose": "研究资料并交付文件",
  "objective": "为同一个根任务内的成员发布可追溯的研究证据",
  "instructions": "把关键发现保存到 research/evidence.md，发布文件快照，在最终输出中引用快照 ID。使用其他成员证据时检查 source_state。",
  "protocol": "openai-responses",
  "plugins": [
    {"id": "platform.workspace", "version": "1.0.0"},
    {"id": "platform.messaging", "version": "1.0.0"}
  ]
}
```

示例使用 Responses。发布前先配置相应的模型服务。[模型配置](getting-started.zh-CN.md#配置模型)

| 工具 | 输入 | 作用 |
|---|---|---|
| `platform.workspace.list` | `path`，根目录为 `""` | 浏览当前工作目录 |
| `platform.workspace.read` | `path` | 读取 UTF-8 文件 |
| `platform.workspace.write` | `path`、`content`、`command_key` | 创建或替换文件，自动创建父目录 |
| `platform.workspace.publish` | `name`、`command_key`，以及 `path` / `value` 二选一 | 发布文件或结构化 JSON 快照 |
| `platform.workspace.artifacts` | 空对象或 `history_query`、`offset` | 默认查询本实例产物，提供检索词时分页查找已完成任务和交付物 |
| `platform.workspace.read_artifact` | `artifact_id` | 读取不可变原文、摘要、来源 Run 与状态 |

工作区文本与 JSON 原文每份最多 8 MiB，文件快照每份最多 256 MiB，列表每次最多 200 项（Agent 共享产物查询为最近 100 项）。写入采用完整替换，不提供删除和追加。相同 `command_key` 与相同输入重放取得原回执，改变输入返回冲突；发布回执重放不会重新读取已改变的原文件。

工作区工具只接受相对路径，拒绝 `..`、绝对路径和符号链接。此约束仅限定这些文件工具的路径解析；ACP 执行器以 daemon 所在操作系统用户权限执行，当前没有操作系统沙箱。

## 来源与验证

快照保留 `instance_id`、`run_id`、格式、名称、原路径、SHA-256、大小和创建时间。`source_state` 来自真实 Run：运行中发布的文件是临时证据；来源失败、取消或结果未知时，不得把其文字当成已验证结论。读取会显示摘要是否匹配，下载保存原文且不执行 HTML。

文件快照使用独立的 `workspace_artifacts` 存储，最终文本产物与文件快照分别保存。启用独立验证时，本轮成功任务 Run 发布的文件与 JSON 快照会进入冻结证据清单，与最终文本产物一同供验证 Agent 读取和引用；旧轮次被替换的 Run 所发布文件不会混入新清单，沿用任务的原始成功 Run 快照可继续纳入。验证仍依赖给定证据，不会主动联网核对外部事实。人工验收清单固定最终文本产物，文件快照由对应验证清单和发布记录追溯。

## 蚁群目录与历史资料

宿主可登记共享目录。daemon 为选定目录建立文件名和路径索引，跳过常见的依赖与构建目录。有权限的运行可通过 `platform.colony_environment.search` 查找索引项。蚁群记忆文档可单独保存和修订。用户已导入的历史对话可按需只读查询。[目录与记忆接口](../crates/ant3-server/src/api/colony_environment.rs) · [历史查询](../crates/ant3-platform/src/imported_history.rs)

## CLI、HTTP 与成果库

用 `ant3 debug workspace INSTANCE_ID --path reports` 浏览相对目录，也可用 `ant3 debug workspace INSTANCE_ID --path reports/summary.md --file` 查看文本。Mac 成果库分页读取已完成的任务和公开交付的文件。实例私有目录与已发布快照使用各自的读取接口。

| HTTP | 内容 |
|---|---|
| `GET /api/v1/workspaces` | 工作区配置与实例目录 |
| `GET /api/v1/agent-instances/{id}/workspace?path=` | 实例相对目录 |
| `GET /api/v1/agent-instances/{id}/workspace/file?path=` | 文本文件预览 |
| `GET /api/v1/workspace-artifacts` | 不可变文件 / JSON 产物 |
| `GET /api/v1/workspace-artifacts/{id}` | 快照原文与来源 |
| `GET /api/v1/deliveries/work` | 分页查询已完成的工作 |
| `GET /api/v1/deliveries/files` | 分页查询交付文件 |

平台身份来自当前 Run，工具参数不能伪造其他实例或来源 Run。HTTP 操作者使用既有本地认证，工作区文件操作暂未增加独立 CLI/MCP 写入口。

数据库使用 `workspace_artifacts` 和 `workspace_commands` 保存快照与幂等回执；实例文件位于独立数据目录，不随 SQLite 备份自动打包。工作区提供 UTF-8 文件与 JSON 操作，不包含通用 shell、二进制文件编辑或代码执行环境。
