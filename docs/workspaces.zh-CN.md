# 设备工作区与共享文件产物

macOS App 默认直接使用 `~/.ant3/`。数据库、令牌和内核状态仍在 `~/Library/Application Support/Ant3/`。本机工作区路径保存在 `ant3.db` 的 `settings` 表，键为 `workspace_root`。独立实例未配置时使用 `<data-dir>/workspaces/`。

用 `ant3 settings workspace` 查看配置。用 `ant3 settings workspace "$HOME/Projects/Ant3"` 切换到已存在的目录，或用 `ant3 settings workspace '~/.ant3'` 恢复默认路径。修改后在 Mac App 的「设置 → 设备 → 重启 Daemon」生效。切换路径只修改本机设置，文件保留在原位置。独立实例可用 `--data-dir` 指定数据库目录。

首次升级时，Mac App 将原工作区和数据库能识别的实例、任务目录里的内容移入根目录，保留项目内部结构。重名时停止迁移，避免覆盖。数据目录下的 `workspaces` 兼容链接指向默认根目录。旧的实例和任务子路径不再保留。

所有获准使用本机工作区的 Agent 共用根目录，按项目和用途整理文件。跨设备不会自动复制工作区，交付快照独立保存。交付快照和历史查询以任务板与 Storage 的当前契约为准。

附件和临时文件使用 `.tmp/task-<id>/`，独立运行使用 `.tmp/agent-<id>/`。Shell 与 ACP 的 TMPDIR、TMP、TEMP 指向该目录。根目录列表和默认文件搜索跳过 `.tmp`。临时目录保留供重试使用，文件工具限制跨任务临时路径。Shell 和 ACP 仍按系统账户权限运行，目录约定没有提供系统级隔离。

共享文本默认只创建新文件。修改已有文件时先读取并传入 `expected_digest`，遇到 `edit_conflict` 须重新读取。不同路径可同时写入，重复提交同一运行的同一命令只执行一次。

Shell、后台命令和 ACP 默认直接使用设备工作区，`ANT3_WORKSPACE` 指向真实目录。指定的外部工作目录仍然有效。命令不会复制工作区或合并分支，文件直接写入共享目录；宿主的有界历史扫描见下文。ACP 为当前不可启用的开发适配器。其他任务能立即看到已经写入的内容，包括写到一半的文件。写重要文件时优先用带摘要校验的文件工具。直接运行的命令可能互相覆盖，取消命令也不会撤销已经写入的文件。

内核在 `ant3.db` 记录文件工具写入的路径、任务、运行、时间和内容摘要，历史版本按摘要去重。在默认工作区启动的 `shell.run`、`shell.start` 由宿主在执行前后记录有界快照。每次快照最多遍历 4096 个目录项，读取最多 64 MiB 的内容，每个文件最多 8 MiB；排除 `.tmp`、依赖目录及符号链接。后台会话通过 `shell.session` 结束或查询退出状态后记录变化。超限、读取失败和宿主内重叠写入记录 `workspace.tracking_failed`，命令仍正常执行。外部进程并发修改无法仅凭前后快照判断写入归属。

## 文件交接流程

1. 使用绑定 `platform.workspace@1.0.0` 的 Preset 创建两个或更多实例。
2. 研究 Agent 用 `workspace.file.write` 写入 `research/evidence.md`。
3. 用 `workspace.artifact.publish` 发布该文件，获得稳定的 `fileartifact_...` ID，并在任务输出或消息里引用这个 ID。
4. 同一个根任务 Agent 用 `workspace.artifact.list` 查找文件产物，用 `workspace.artifact.read` 读取原文和来源状态。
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
| `workspace.file.list` | `path`，根目录为 `""` | 按名称排序，每页 200 项，传入上页的 `next_offset` 作为 `offset` |
| `workspace.file.read` | `path` | 读取 UTF-8 文件 |
| `workspace.file.write` | `path`、`content` | 新建文件，替换共享文件需 `expected_digest` |
| `workspace.artifact.import` | `artifact_id`、`path` | 将完成 Run 的可读快照复制到默认工作区新路径，支持二进制 |
| `workspace.artifact.publish` | `name`，以及 `path` / `value` 二选一 | 发布文件或结构化 JSON 快照 |
| `workspace.artifact.list` | 空对象或 `history_query`、`offset` | 默认查询本实例产物，提供检索词时分页查找已完成任务和交付物 |
| `workspace.artifact.read` | `artifact_id` | 读取不可变原文、摘要、来源 Run 与状态 |

工作区文本与 JSON 原文每份最多 8 MiB，文件快照每份最多 512 MiB，列表每次最多 200 项（Agent 共享产物查询为最近 100 项）。写入采用完整替换，不提供删除和追加。同一 Run 的实际工具 Call 由运行时生成幂等操作键。同一操作与相同输入重放取得原回执，改变输入返回冲突；发布回执重放不会重新读取已改变的原文件。

工作区工具只接受相对路径，拒绝 `..`、绝对路径和符号链接。此约束仅限定这些文件工具的路径解析；ACP 执行器以 daemon 所在操作系统用户权限执行，当前没有操作系统沙箱。

## 来源与验证

快照保留 `instance_id`、`run_id`、格式、名称、原路径、SHA-256、大小和创建时间。`source_state` 来自真实 Run：运行中发布的文件是临时证据；来源失败、取消或结果未知时，不得把其文字当成已验证结论。读取会显示摘要是否匹配，下载保存原文且不执行 HTML。

文件快照使用独立的 `workspace_artifacts` 存储，最终文本产物与文件快照分别保存。启用独立验证时，本轮成功任务 Run 发布的文件与 JSON 快照会进入冻结证据清单，与最终文本产物一同供验证 Agent 读取和引用；旧轮次被替换的 Run 所发布文件不会混入新清单，沿用任务的原始成功 Run 快照可继续纳入。验证仍依赖给定证据，不会主动联网核对外部事实。人工验收清单固定最终文本产物，文件快照由对应验证清单和发布记录追溯。

## 蚁群目录与历史资料

宿主可登记共享目录。daemon 为选定目录建立文件名和路径索引，跳过常见的依赖与构建目录。有权限的运行可通过 `knowledge.search` 查找索引项。蚁群记忆文档可单独保存和修订。用户已导入的历史对话可按需只读查询。[目录与记忆接口](../crates/ant3-server/src/api/colony_environment.rs) · [历史查询](../crates/ant3-platform/src/imported_history.rs)

## CLI、HTTP 与成果库

用 `ant3 debug workspace INSTANCE_ID --path reports` 浏览相对目录，也可用 `ant3 debug workspace INSTANCE_ID --path reports/summary.md --file` 查看文本。Mac 成果库分页读取已完成的任务和公开交付的文件。实时工作区与已发布快照使用各自的读取接口。

| HTTP | 内容 |
|---|---|
| `GET /api/v1/workspaces` | 工作区配置与实例列表 |
| `GET /api/v1/agent-instances/{id}/workspace?path=&offset=0` | 工作区相对目录 |
| `GET /api/v1/workspaces/changes` | 按 `task_id`、`path` 筛选，传 `before=上页的 next_before` 继续 |
| `GET /api/v1/workspaces/changes/{seq}/previous` | 取回修改或删除前的原始文件，另存后核对 |
| `GET /api/v1/agent-instances/{id}/workspace/file?path=` | 文本文件预览 |
| `GET /api/v1/workspace-artifacts` | 不可变文件 / JSON 产物 |
| `GET /api/v1/workspace-artifacts/{id}` | 快照原文与来源 |
| `GET /api/v1/deliveries/work` | 分页查询已完成的工作 |
| `GET /api/v1/deliveries/files` | 分页查询交付文件 |

平台身份来自当前 Run，工具参数不能伪造其他实例或来源 Run。HTTP 操作者使用既有本地认证，工作区文件操作暂未增加独立 CLI/MCP 写入口。

数据库使用 `workspace_artifacts` 和 `commands` 保存快照与幂等回执；实时文件位于设备工作区，裸 SQLite 备份不包含实时文件；产品命令 `ant3 backup create` 在工作区可用时将快照放在数据库备份旁的 `-files` 目录。工作区提供 UTF-8 文件与 JSON 操作，不包含通用 shell、二进制文件编辑或代码执行环境。
