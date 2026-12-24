# Ant³ 工具名称基线

本页保留阶段 0 的名称基线。现行契约和阶段 10 验收记录见[工具调用契约设计](tool-contract-design.zh-CN.md#阶段-10--删除旧协议和收尾)。

基线日期：2026-12-24

内核基线：`20a05d4a`（阶段 0 开始前的仓库提交）

关联设计：[工具调用契约与低门槛 Agent 设计](tool-contract-design.zh-CN.md)

## 1. 改名规则

本项目采用一次性改名策略。可改名工具直接切换到目标名称，四个固定入口保持原名称。

- 可改名工具的旧名称不作为运行时输入继续接受。
- 不注册旧名和新名两套 Capability。
- 不在 Worker、Server、MCP、ACP 或 App 中建立旧名别名。
- 新事件只写目标名称。
- 历史事件、历史文档和本基线可以保留旧名作为事实记录，运行代码只读取目标名称。
- 改名提交必须同时更新 ToolSpec、Plugin manifest、权限、Preset、Remote Worker、Storage 查询、Prompt、Skill、MCP、ACP、macOS 和 iOS 展示。

## 2. Agent Run 工具基线

### 2.1 Core 工具

来源目录为 `plugins/orchestrators/ant3-core/src/tools/`。

| 当前名称 | 目标名称 | 模型可见性 | 主要文件 | 备注 |
| --- | --- | --- | --- | --- |
| `platform.board.read` | `core.board.list` | Board Run | `tools/board.rs` | 读取任务板分页和邻域视图 |
| `platform.board.claim` | `core.board.claim` | Host 内部 | `tools/board.rs`、`tools/access.rs` | 保留业务命令名，普通模型目录不注册 |
| `platform.board.split` | `core.board.split` | Board Run | `tools/board.rs` | 发布独立子任务 |
| `platform.board.progress` | `core.board.progress` | Board Run | `tools/board.rs` | 记录过程进展 |
| `platform.board.traces` | `core.trace.list` | Board Run | `tools/board.rs` | 读取 Trace |
| `platform.board.trace` | `core.trace.add` | Board Run | `tools/board.rs` | 写入 Trace |
| `platform.board.delivery` | `core.delivery.submit` | Root Run | `tools/board.rs` | 提交 delivery 或 review |
| `platform.board.swarm` | `core.swarm.manage` | 协作 Run | `tools/board.rs` | 保留 action 状态机 |
| `platform.board.result` | `core.board.result` | Board Run | `tools/board.rs` | 读取已结算结果 |
| `platform.board.note` | `core.note.save` | Board Run | `tools/notes.rs` | 写入黑板笔记 |
| `platform.board.notes` | `core.note.list` | Board Run | `tools/notes.rs` | 读取黑板笔记 |
| `platform.board.audit.evidence` | `core.audit.read` | Audit Run | `tools/audit.rs` | 读取冻结证据 |
| `platform.board.audit.report` | `core.audit.submit` | Audit Run | `tools/audit.rs` | 提交审查结论 |
| `platform.messaging.send` | `core.message.send` | 协作 Run | `tools/messaging.rs` | 发送 Agent 消息 |

### 2.2 文件、Shell 和 Workspace 工具

| 当前名称 | 目标名称 | Owner | 主要文件 | 备注 |
| --- | --- | --- | --- | --- |
| `read` | `file.read` | `ant3-filesystem` | `plugins/tools/ant3-filesystem/src/text.rs` | 文件和文档文本读取 |
| `write` | `file.write` | `ant3-filesystem` | `plugins/tools/ant3-filesystem/src/text.rs` | 完整写入 |
| `edit` | `file.edit` | `ant3-filesystem` | `plugins/tools/ant3-filesystem/src/text.rs` | 精确替换 |
| `apply_patch` | `file.patch` | `ant3-filesystem` | `plugins/tools/ant3-filesystem/src/text.rs` | Hunk 修改 |
| `find` | `file.find` | `ant3-filesystem` | `plugins/tools/ant3-filesystem/src/search.rs` | 文件查找 |
| `grep` | `file.grep` | `ant3-filesystem` | `plugins/tools/ant3-filesystem/src/search.rs` | 内容查找 |
| `bash` | `shell.run` | `ant3-shell` | `plugins/tools/ant3-shell/src/bash.rs` | 单次命令 |
| `exec_command` | `shell.start` | `ant3-shell` | `plugins/tools/ant3-shell/src/sessions.rs` | 启动命令会话 |
| `write_stdin` | `shell.session` | `ant3-shell` | `plugins/tools/ant3-shell/src/sessions.rs` | 控制后台会话 |
| `platform.workspace.list` | `workspace.file.list` | `ant3-workspace` | `plugins/tools/ant3-workspace/src/lib.rs` | 列出文件 |
| `platform.workspace.read` | `workspace.file.read` | `ant3-workspace` | `plugins/tools/ant3-workspace/src/lib.rs` | 读取工作区文件 |
| `platform.workspace.write` | `workspace.file.write` | `ant3-workspace` | `plugins/tools/ant3-workspace/src/lib.rs` | 只保留文本写入 |
| 新入口 | `workspace.artifact.import` | `ant3-workspace` | `plugins/tools/ant3-workspace/src/lib.rs` | 从 Artifact 导入到新路径 |
| `platform.workspace.publish` | `workspace.artifact.publish` | `ant3-workspace` | `plugins/tools/ant3-workspace/src/lib.rs` | 发布不可变 Artifact |
| `platform.workspace.artifacts` | `workspace.artifact.list` | `ant3-workspace` | `plugins/tools/ant3-workspace/src/lib.rs` | 列出 Artifact 和历史 |
| `platform.workspace.read_artifact` | `workspace.artifact.read` | `ant3-workspace` | `plugins/tools/ant3-workspace/src/lib.rs` | 读取 Artifact |
| `publish_file` | `workspace.temporary.publish` | `ant3-workspace` | `plugins/tools/ant3-workspace/src/lib.rs` | 仅临时工作区 Worker 可见 |

### 2.3 Web、Browser、内容和分析工具

| 当前名称 | 目标名称 | Owner | 主要文件 | 备注 |
| --- | --- | --- | --- | --- |
| `browser` | `browser` | `ant3-browser` | `plugins/tools/ant3-browser/src/lib.rs` | 固定名称，有状态标签页和网页交互 |
| `web_search` | `web.search` | `ant3-search` | `plugins/tools/ant3-search/src/lib.rs` | 搜索线索 |
| `web_fetch` | `web.read` | `ant3-search` | `plugins/tools/ant3-search/src/lib.rs`、`web/mod.rs` | 读取网页和 PDF |
| `information_sources` | `source.catalog` | `ant3-search` | `plugins/tools/ant3-search/src/lib.rs` | 查询来源目录 |
| `information_source_record` | 无模型名称 | Runtime | `ant3-search`、Worker、Platform | `web.read` 成功后自动登记 |
| `render_preview` | `document.preview` | `ant3-documents` | `plugins/tools/ant3-documents/src/lib.rs` | 离线预览 |
| `document_read` | `document.read` | `ant3-documents` | `plugins/tools/ant3-documents/src/lib.rs` | 读取 PDF、Office 文档 |
| `document_export` | `document.export` | `ant3-documents` | `plugins/tools/ant3-documents/src/lib.rs` | 导出文档 |
| `media_inspect` | `media.inspect` | `ant3-media` | `plugins/tools/ant3-media/src/lib.rs` | 检查和转写 |
| `media_export` | `media.export` | `ant3-media` | `plugins/tools/ant3-media/src/lib.rs` | 导出媒体 |
| `visual_inspect` | `image.inspect` | `ant3-image` | `plugins/tools/ant3-image/src/lib.rs` | 检查图片 |
| `image_create` | `image.create` | `ant3-image` | `plugins/tools/ant3-image/src/lib.rs` | 创建或编辑图片 |
| `data_analysis` | `data.analyze` | `ant3-analysis` | `plugins/tools/ant3-analysis/src/lib.rs` | 分析 CSV、JSON、SQLite 快照 |
| `computer_use` | `computer_use` | `ant3-computer-use` | `plugins/tools/ant3-computer-use/src/tool.rs` | 固定名称，macOS 窗口和输入控制 |

### 2.4 Session、Automation、Knowledge 和 History 工具

| 当前名称 | 目标名称 | Owner | 主要文件 | 备注 |
| --- | --- | --- | --- | --- |
| `update_plan` | `session.plan.update` | `ant3-session` | `plugins/tools/ant3-session/src/lib.rs` | 修改当前可见计划 |
| `platform.run.ask_user` | `session.ask_user` | `ant3-session` | `plugins/tools/ant3-session/src/control.rs` | 请求用户输入 |
| `platform.run.wait` | `session.wait` | `ant3-session` | `plugins/tools/ant3-session/src/control.rs` | 进入等待和恢复 |
| `platform.schedule.list` | `schedule.list` | `ant3-automation` | `plugins/tools/ant3-automation/src/lib.rs` | 读取计划 |
| `platform.schedule.change` | `schedule.change` | `ant3-automation` | `plugins/tools/ant3-automation/src/lib.rs` | 改变计划 |
| `platform.skill.list` | `skill.list` | `ant3-automation` | `plugins/tools/ant3-automation/src/lib.rs` | 读取技能 |
| `platform.skill.save` | `skill.save` | `ant3-automation` | `plugins/tools/ant3-automation/src/lib.rs` | 保存技能 |
| `tool_load` | `tool_load` | Harness | `plugins/harnesses/ant3-harness/src/engine.rs` | 固定名称，渐进加载已授权工具 |
| `skill_load` | `skill_load` | Harness | `plugins/harnesses/ant3-harness/src/engine.rs` | 固定名称，渐进加载已授权技能 |
| `skill_read_*_resource` | `skill.<领域>.read`（阶段 3 后续缩短） | Harness | `plugins/harnesses/ant3-harness/src/skills.rs` | 按 Skill bundle 动态提供已授权资源 |
| `platform.colony_environment.search` | `knowledge.search` | Knowledge plugin | `plugins/knowledge/ant3-knowledge`，Worker adapter 位于 `crates/ant3-worker/src/tool_assembly/hosts.rs` | 搜索外部工作区索引 |
| `platform.imported_history.lookup` | `history.lookup` | Memory plugin | `plugins/memory/ant3-memory`，Worker adapter 位于 `crates/ant3-worker/src/tool_assembly/hosts.rs` | 查询导入历史 |

## 3. Operator MCP 工具基线

这些工具由 `crates/ant3-cli/src/mcp.rs` 暴露，属于管理端 MCP 目录，不进入 Agent Run Registry。目标名称增加 `operator.` 前缀，避免和 Agent 工具目录混淆。

| 当前名称 | 目标名称 |
| --- | --- |
| `snapshot` | `operator.snapshot` |
| `presets_list` | `operator.preset.list` |
| `presets_publish` | `operator.preset.publish` |
| `fleets_list` | `operator.fleet.list` |
| `fleets_create` | `operator.fleet.create` |
| `fleets_show` | `operator.fleet.read` |
| `fleets_scale` | `operator.fleet.scale` |
| `fleets_terminate` | `operator.fleet.terminate` |
| `operations_show` | `operator.operation.read` |
| `instances_list` | `operator.instance.list` |
| `instances_action` | `operator.instance.control` |
| `instances_session` | `operator.instance.session.read` |
| `board_publish` | `operator.board.publish` |
| `runs_show` | `operator.run.read` |
| `runs_cancel` | `operator.run.cancel` |
| `messages_list` | `operator.message.list` |
| `messages_show` | `operator.message.read` |
| `messages_send` | `operator.message.send` |
| `messages_action` | `operator.message.resolve` |
| `events_list` | `operator.event.list` |

## 4. 全量改名影响面

阶段 0 记录的工具名称还会出现在以下非实现位置，改名提交必须同步搜索和更新。

| 影响面 | 关键路径 | 当前作用 |
| --- | --- | --- |
| Worker 装配 | `crates/ant3-worker/src/runner.rs`、`tool_assembly/`、`remote.rs` | 选择、授权、包装和远程传递工具 |
| Core 权限 | `plugins/orchestrators/ant3-core/src/tools/access.rs` | 角色和阶段过滤 |
| Platform 路由 | `crates/ant3-platform/src/scheduling/`、`control/presets/`、`worker_runtime.rs` | Preset、设备、权限和远程工具目录 |
| Plugin 契约 | `crates/ant3-plugin-api/src/tool.rs`、`execution.rs`、`permissions.rs` | ToolSpec 和权限名称 |
| Plugin Host | `crates/ant3-plugin-host/src/lib.rs` | capability 注册和授权 |
| Harness | `plugins/harnesses/ant3-harness/src/engine.rs`、`registry.rs`、`prompts.rs` | 模型目录、加载工具和事件 |
| 模型 Provider | `plugins/models/ant3-models/src/` | ToolSpec 编码、工具调用和回执解码 |
| MCP/ACP | `plugins/integrations/ant3-mcp/`、`plugins/harnesses/ant3-acp/` | 外部协议目录和调用 |
| Server/CLI | `crates/ant3-server/src/api/`、`crates/ant3-cli/src/mcp.rs` | HTTP、远程 Worker 和 Operator MCP |
| Storage/Telemetry | `crates/ant3-storage/src/repositories/`、`migrations/sqlite/tool_executions.sql`、`plugins/observers/ant3-telemetry/` | 工具事件、回执和历史查询 |
| Prompt/Skill | `crates/ant3-worker/src/prompts.rs`、`plugins/skills/`、`docs/` | 模型可见说明 |
| App 展示 | `../ant3-app/apps/macos/`、`../ant3-app/apps/ios/` | 工具活动、审批和能力选择 |

## 5. 阶段 0 至阶段 4 交付状态

阶段 0 已完成源码扫描和名称基线固定。

阶段 1 已完成 Knowledge、Memory 工具和 Workspace package 的归属收拢。

已完成：

- 记录 Agent Run 工具的当前名称、目标名称、Owner、来源文件和可见性。
- 记录 Operator MCP 工具的当前名称和目标名称。
- 确认 `tool_load`、`skill_load`、`browser`、`computer_use` 为固定名称，不纳入改名。
- 明确 `information_source_record` 没有新的模型工具名称，由 Runtime 自动登记。
- 明确 `workspace.artifact.import` 是唯一首批新增模型入口。
- 固定全量改名规则，可改名工具不保留旧名称，四个固定入口继续使用原名称。
- 新增 `plugins/knowledge/ant3-knowledge` 和 `plugins/memory/ant3-memory` workspace 包。
- Worker 只保留知识/历史 Host adapter、Run 装配和 ACP/MCP 入口。
- Workspace package 位于 `plugins/tools/ant3-workspace/src/package.rs`。

阶段 2 已将 Worker 工具装配、Host adapter 和 ACP 上下文导出集中到 `crates/ant3-worker/src/tool_assembly/`。

阶段 3 已完成本表 50 个 Agent 工具的直接改名、Skill 动态资源读取工具、20 个 Operator MCP 入口和相关调用引用的同步。四个固定名称继续沿用，`information_source_record` 的退役和 `workspace.artifact.import` 的新增留给阶段 5。实际 Run 与 MCP 验收记录见[工具调用契约设计的阶段 3](tool-contract-design.zh-CN.md#阶段-3--建立-canonical-工具名称)。

阶段 4 按 Worker 实际插件工厂、Core 工具授权策略及公共权限契约统一路由、Preset、远程临时工作区与设备能力目录，对 `required_tools` 使用 canonical 名称验证，并同步自选池空闲实例的执行配置。验收记录见[工具调用契约设计的阶段 4](tool-contract-design.zh-CN.md#阶段-4--同步能力目录权限和-preset)。
